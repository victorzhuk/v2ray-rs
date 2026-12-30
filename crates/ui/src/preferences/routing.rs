use adw::prelude::*;
use ipnet::IpNet;
use relm4::adw;
use relm4::gtk;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use v2ray_rs_core::geodata_index::GeodataIndexManager;
use v2ray_rs_core::models::{
    AppSettings, ConnectionNodeRef, Preset, RoutingRule, RoutingRuleSet, RuleAction, RuleMatch,
    builtin_presets, validate_rule_match,
};
use v2ray_rs_core::persistence::AppPaths;

use crate::desktop::bridge::DaemonBridge;
use crate::i18n::tr;

use super::{RoutingCallback, RoutingObservers, RoutingResetCallback, RoutingResetReceipt};

/// Shared routing editor state.
///
/// Row widgets render the draft; the app only receives drafts. A draft is
/// published to `committed` (the effective-DNS preview and any other observer)
/// after the app confirms its durable write, so the dialog never presents an
/// unacknowledged edit as stored.
pub(super) struct RoutingEditor {
    committed: Rc<RefCell<RoutingRuleSet>>,
    draft: Rc<RefCell<RoutingRuleSet>>,
    /// Base the next submitted draft expects the daemon to hold: the last
    /// committed set, then each optimistic draft while earlier writes resolve.
    optimistic: RefCell<RoutingRuleSet>,
    revision: Cell<u64>,
    pending: Cell<Option<u64>>,
    on_changed: RoutingCallback,
    committed_observers: RoutingObservers,
    row_renderers: RefCell<Vec<Rc<dyn Fn()>>>,
}

impl RoutingEditor {
    pub(super) fn new(
        committed: Rc<RefCell<RoutingRuleSet>>,
        on_changed: RoutingCallback,
        committed_observers: RoutingObservers,
    ) -> Rc<Self> {
        let draft = Rc::new(RefCell::new(committed.borrow().clone()));
        let optimistic = RefCell::new(committed.borrow().clone());
        Rc::new(Self {
            committed,
            draft,
            optimistic,
            revision: Cell::new(0),
            pending: Cell::new(None),
            on_changed,
            committed_observers,
            row_renderers: RefCell::new(Vec::new()),
        })
    }

    fn draft(&self) -> Rc<RefCell<RoutingRuleSet>> {
        self.draft.clone()
    }

    /// Registers the row renderer the editor refreshes after a rollback. The
    /// editor owns it strongly, so the page must hold the editor weakly.
    fn register_rows(&self, render: impl Fn() + 'static) {
        self.row_renderers.borrow_mut().push(Rc::new(render));
    }

    fn submit(&self) {
        let revision = self.revision.get().wrapping_add(1);
        self.revision.set(revision);
        self.pending.set(Some(revision));
        let expected = self.optimistic.borrow().clone();
        let draft = self.draft.borrow().clone();
        *self.optimistic.borrow_mut() = draft.clone();
        (self.on_changed)(revision, expected, draft);
    }

    pub(super) fn acknowledge(&self, revision: u64) -> bool {
        if self.pending.get() != Some(revision) {
            return false;
        }
        self.pending.set(None);
        true
    }

    /// Clears a rejected submission while keeping the draft rows and the
    /// optimistic base at the last committed set. The next edit is compared
    /// against committed rules instead of retrying the rejected draft.
    pub(super) fn reject(&self, revision: u64) -> bool {
        if self.pending.get() != Some(revision) {
            return false;
        }
        self.pending.set(None);
        let committed = self.committed.borrow().clone();
        *self.optimistic.borrow_mut() = committed;
        true
    }

    pub(super) fn apply_committed(&self, rules: &RoutingRuleSet) {
        *self.committed.borrow_mut() = rules.clone();
        if self.pending.get().is_none() {
            *self.optimistic.borrow_mut() = rules.clone();
            if *self.draft.borrow() != *rules {
                *self.draft.borrow_mut() = rules.clone();
                let renderers: Vec<_> = self.row_renderers.borrow().iter().cloned().collect();
                for render in renderers {
                    render();
                }
            }
        }
        let observers: Vec<_> = self.committed_observers.borrow().iter().cloned().collect();
        for observer in observers {
            observer();
        }
    }
}

pub(super) fn build_routing_page(
    bridge: Arc<DaemonBridge>,
    paths: &AppPaths,
    settings_state: &Rc<RefCell<AppSettings>>,
    editor: &Rc<RoutingEditor>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(tr("Routing"))
        .icon_name("network-workgroup-symbolic")
        .build();

    let paths = Rc::new(paths.clone());

    let toolbar_group = adw::PreferencesGroup::new();

    let toolbar_row = adw::ActionRow::builder().activatable(false).build();

    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::End)
        .hexpand(true)
        .build();

    let presets_btn = gtk::Button::builder()
        .label(tr("Presets"))
        .css_classes(["flat"])
        .build();
    toolbar.append(&presets_btn);

    let add_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("Add Rule"))
        .css_classes(["flat"])
        .build();
    toolbar.append(&add_btn);

    toolbar_row.add_suffix(&toolbar);
    toolbar_group.add(&toolbar_row);
    page.add(&toolbar_group);

    let ctx = RenderCtx {
        page: page.clone(),
        settings_state: settings_state.clone(),
        draft: editor.draft(),
        editor: Rc::downgrade(editor),
        paths: paths.clone(),
        bridge: bridge.clone(),
        added_groups: Rc::new(RefCell::new(Vec::new())),
    };

    render_routing_rules(&ctx);
    {
        let ctx = ctx.clone();
        editor.register_rows(move || render_routing_rules(&ctx));
    }

    {
        let ctx = ctx.clone();
        add_btn.connect_clicked(move |_| {
            show_routing_rule_dialog(None, &ctx);
        });
    }
    {
        let ctx = ctx.clone();
        presets_btn.connect_clicked(move |_| {
            show_routing_presets_dialog(&ctx);
        });
    }

    page
}

pub(super) fn build_routing_error_page(
    on_reset: &RoutingResetCallback,
    error: String,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Routing")
        .icon_name("network-workgroup-symbolic")
        .build();

    let group = adw::PreferencesGroup::builder()
        .title("Routing Rules Need Repair")
        .description("The stored routing rules could not be loaded")
        .build();

    let row = adw::ActionRow::builder()
        .title("Load failed")
        .subtitle(error)
        .build();

    let status = gtk::Label::builder()
        .label("Reset the broken routing rules file to continue editing.")
        .xalign(1.0)
        .build();
    row.add_suffix(&status);

    let reset_btn = gtk::Button::builder()
        .label("Reset Data")
        .css_classes(["destructive-action"])
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&reset_btn);

    let on_reset = on_reset.clone();
    reset_btn.connect_clicked(move |button| {
        button.set_sensitive(false);
        status.set_label("Resetting routing rules...");
        let receipt = on_reset();
        let status = status.clone();
        let button = button.clone();
        gtk::glib::spawn_future_local(async move {
            match await_routing_reset(receipt).await {
                Ok(()) => {
                    status.set_label("Routing rules reset. Reopen Preferences to continue.");
                }
                Err(err) => {
                    status.set_label(&format!("Reset failed: {err}"));
                    button.set_sensitive(true);
                }
            }
        });
    });

    group.add(&row);
    page.add(&group);
    page
}

async fn await_routing_reset(receipt: RoutingResetReceipt) -> Result<(), String> {
    receipt
        .await
        .unwrap_or_else(|_| Err("routing reset request was not delivered".to_string()))
}

#[derive(Clone)]
struct RenderCtx {
    page: adw::PreferencesPage,
    settings_state: Rc<RefCell<AppSettings>>,
    /// Draft the rows render and mutate.
    draft: Rc<RefCell<RoutingRuleSet>>,
    /// Weak so the editor's row renderer does not form an ownership cycle
    /// through the page widgets.
    editor: Weak<RoutingEditor>,
    paths: Rc<AppPaths>,
    bridge: Arc<DaemonBridge>,
    added_groups: Rc<RefCell<Vec<adw::PreferencesGroup>>>,
}

fn emit_routing_change(ctx: &RenderCtx) {
    if let Some(editor) = ctx.editor.upgrade() {
        editor.submit();
    }
}

fn render_routing_rules(ctx: &RenderCtx) {
    for g in ctx.added_groups.borrow().iter() {
        ctx.page.remove(g);
    }
    ctx.added_groups.borrow_mut().clear();

    let rs = ctx.draft.borrow();
    let rules = rs.rules();

    if rules.is_empty() {
        return;
    }

    let total = rules.len();
    let mut added = ctx.added_groups.borrow_mut();
    for run_ids in rs.runs() {
        let group_rules: Vec<(usize, &RoutingRule)> = run_ids
            .iter()
            .filter_map(|id| rules.iter().enumerate().find(|(_, r)| r.id == *id))
            .collect();
        if group_rules.is_empty() {
            continue;
        }
        let group_name = group_rules[0].1.group.clone();
        let title = group_name.as_deref().unwrap_or("Custom Rules");
        let pref_group = adw::PreferencesGroup::builder().title(title).build();

        if group_name.is_some() {
            let remove_btn = gtk::Button::builder()
                .label("Remove")
                .css_classes(["destructive-action"])
                .valign(gtk::Align::Center)
                .build();
            let ids = run_ids.clone();
            let ctx = ctx.clone();
            remove_btn.connect_clicked(move |_| {
                {
                    let mut rs = ctx.draft.borrow_mut();
                    for id in &ids {
                        rs.remove(id);
                    }
                }
                emit_routing_change(&ctx);
                render_routing_rules(&ctx);
            });
            pref_group.set_header_suffix(Some(&remove_btn));
        }

        for (idx, rule) in group_rules {
            let row = build_routing_rule_row(rule, idx, total, ctx);
            pref_group.add(&row);
        }

        ctx.page.add(&pref_group);
        added.push(pref_group);
    }
}

fn build_routing_rule_row(
    rule: &RoutingRule,
    idx: usize,
    total: usize,
    ctx: &RenderCtx,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(format_match(&rule.match_condition))
        .subtitle(format_action(&rule.action))
        .build();
    if let Some(msg) = rule_row_validation_error(rule) {
        row.set_subtitle(&msg);
        row.add_css_class("error");
    }

    let switch = gtk::Switch::builder()
        .active(rule.enabled)
        .valign(gtk::Align::Center)
        .build();
    {
        let id = rule.id;
        let ctx = ctx.clone();
        switch.connect_active_notify(move |_| {
            let mut rs = ctx.draft.borrow_mut();
            if let Some(r) = rs.rules_mut().iter_mut().find(|r| r.id == id) {
                r.enabled = !r.enabled;
            }
            drop(rs);
            emit_routing_change(&ctx);
        });
    }
    row.add_suffix(&switch);

    let menu_btn = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .valign(gtk::Align::Center)
        .has_frame(false)
        .css_classes(["flat"])
        .build();

    let popover = gtk::Popover::new();
    let popover_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();

    if idx > 0 {
        let btn = gtk::Button::builder()
            .label("Move Up")
            .has_frame(false)
            .build();
        let ctx = ctx.clone();
        let pop = popover.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            ctx.draft.borrow_mut().move_rule(idx, idx - 1);
            emit_routing_change(&ctx);
            render_routing_rules(&ctx);
        });
        popover_box.append(&btn);
    }

    if idx < total - 1 {
        let btn = gtk::Button::builder()
            .label("Move Down")
            .has_frame(false)
            .build();
        let ctx = ctx.clone();
        let pop = popover.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            ctx.draft.borrow_mut().move_rule(idx, idx + 1);
            emit_routing_change(&ctx);
            render_routing_rules(&ctx);
        });
        popover_box.append(&btn);
    }

    let edit_btn = gtk::Button::builder()
        .label("Edit")
        .has_frame(false)
        .build();
    {
        let id = rule.id;
        let ctx = ctx.clone();
        let pop = popover.clone();
        edit_btn.connect_clicked(move |_| {
            pop.popdown();
            let rule = ctx
                .draft
                .borrow()
                .rules()
                .iter()
                .find(|r| r.id == id)
                .cloned();
            if let Some(r) = rule {
                show_routing_rule_dialog(Some(r), &ctx);
            }
        });
    }
    popover_box.append(&edit_btn);

    let delete_btn = gtk::Button::builder()
        .label("Delete")
        .has_frame(false)
        .css_classes(["destructive-action"])
        .build();
    {
        let id = rule.id;
        let ctx = ctx.clone();
        let pop = popover.clone();
        delete_btn.connect_clicked(move |_| {
            pop.popdown();
            ctx.draft.borrow_mut().remove(&id);
            emit_routing_change(&ctx);
            render_routing_rules(&ctx);
        });
    }
    popover_box.append(&delete_btn);

    popover.set_child(Some(&popover_box));
    menu_btn.set_popover(Some(&popover));
    row.add_suffix(&menu_btn);

    let drag_source = gtk::DragSource::new();
    drag_source.set_actions(gtk::gdk::DragAction::MOVE);

    let drag_idx = idx as u32;
    drag_source.connect_prepare(move |_, _, _| {
        let value = gtk::glib::Value::from(drag_idx);
        let content_provider = gtk::gdk::ContentProvider::for_value(&value);
        Some(content_provider)
    });

    drag_source.connect_drag_begin(|_, _| {});

    row.add_controller(drag_source);

    let drop_target = gtk::DropTarget::new(gtk::glib::Type::U32, gtk::gdk::DragAction::MOVE);

    let ctx_drop = ctx.clone();
    let drop_idx_target = idx;
    drop_target.connect_drop(
        move |target: &gtk::DropTarget, value: &gtk::glib::Value, _, _| {
            let Some(drop_idx) = value.get::<u32>().ok().map(|v| v as usize) else {
                return false;
            };

            if drop_idx == drop_idx_target {
                return false;
            }

            ctx_drop
                .draft
                .borrow_mut()
                .move_rule(drop_idx, drop_idx_target);

            emit_routing_change(&ctx_drop);
            render_routing_rules(&ctx_drop);

            if let Some(w) = target.widget() {
                w.remove_css_class("drop-target");
            }
            true
        },
    );

    drop_target.connect_enter(|target, _, _| {
        if let Some(w) = target.widget() {
            w.add_css_class("drop-target");
        }
        gtk::gdk::DragAction::MOVE
    });

    drop_target.connect_leave(|target: &gtk::DropTarget| {
        if let Some(w) = target.widget() {
            w.remove_css_class("drop-target");
        }
    });

    row.add_controller(drop_target);

    row
}

/// Nodes a rule can be pinned to. Useful when one provider tears down idle
/// streams sooner than another and only some destinations can afford it.
fn via_node_choices_from(
    subscriptions: &[v2ray_rs_core::models::Subscription],
    manual_nodes: &[v2ray_rs_core::models::ManualNode],
) -> Vec<(ConnectionNodeRef, String)> {
    let mut choices = Vec::new();

    for sub in subscriptions.iter().filter(|s| s.enabled) {
        for node in sub.nodes.iter().filter(|n| n.enabled) {
            let label = node.node.remark().unwrap_or_else(|| node.node.address());
            choices.push((
                ConnectionNodeRef::Subscription {
                    subscription_id: sub.id,
                    node_id: node.id,
                },
                format!("{} — {label}", sub.name),
            ));
        }
    }

    for manual in manual_nodes.iter().filter(|n| n.enabled) {
        let label = manual
            .node
            .remark()
            .unwrap_or_else(|| manual.node.address());
        choices.push((
            ConnectionNodeRef::Manual { node_id: manual.id },
            format!("Manual — {label}"),
        ));
    }

    choices
}

fn snapshot_or_default<T: Default + Clone>(
    result: Result<Arc<T>, v2ray_rs_core::persistence::PersistenceError>,
    name: &str,
) -> T {
    match result {
        Ok(value) => (*value).clone(),
        Err(err) if err.to_string().contains("snapshot has not been received") => T::default(),
        Err(err) => {
            log::warn!("load {name} snapshot: {err}");
            T::default()
        }
    }
}

fn via_node_choices(bridge: &DaemonBridge) -> Vec<(ConnectionNodeRef, String)> {
    let subscriptions = snapshot_or_default(bridge.subscriptions_snapshot(), "subscriptions");
    let manual_nodes = snapshot_or_default(bridge.manual_nodes_snapshot(), "manual nodes");
    via_node_choices_from(&subscriptions, &manual_nodes)
}

fn rule_match_from_input(type_idx: u32, value: &str) -> Result<RuleMatch, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("A match value is required".to_string());
    }

    let match_condition = match type_idx {
        0 => RuleMatch::GeoIp {
            country_code: value.to_uppercase(),
        },
        1 => RuleMatch::GeoSite {
            category: value.to_lowercase(),
        },
        2 => RuleMatch::Domain {
            pattern: value.to_string(),
        },
        3 => RuleMatch::IpCidr {
            cidr: IpNet::from_str(value).map_err(|e| format!("Invalid IP CIDR: {e}"))?,
        },
        4 => RuleMatch::DomainKeyword {
            keyword: value.to_string(),
        },
        5 => RuleMatch::DomainFull {
            domain: value.to_string(),
        },
        6 => RuleMatch::Protocol {
            name: value.to_string(),
        },
        7 => RuleMatch::Port {
            spec: value.to_string(),
        },
        8 => RuleMatch::Network {
            spec: value.to_string(),
        },
        _ => return Err("Unknown rule type".to_string()),
    };

    validate_rule_match(&match_condition).map_err(|e| e.to_string())?;
    Ok(match_condition)
}

fn build_saved_routing_rule(
    existing: Option<&RoutingRule>,
    match_condition: RuleMatch,
    action: RuleAction,
    via_node: Option<ConnectionNodeRef>,
) -> RoutingRule {
    RoutingRule {
        id: existing.map_or_else(Uuid::new_v4, |r| r.id),
        match_condition,
        action,
        enabled: existing.is_none_or(|r| r.enabled),
        group: existing.and_then(|r| r.group.clone()),
        via_node: if action == RuleAction::Proxy {
            via_node
        } else {
            None
        },
    }
}

fn show_routing_rule_dialog(existing: Option<RoutingRule>, ctx: &RenderCtx) {
    let is_edit = existing.is_some();

    let dialog = adw::AlertDialog::builder()
        .heading(if is_edit {
            tr("Edit Rule")
        } else {
            tr("Add Rule")
        })
        .build();

    dialog.add_response("cancel", &tr("Cancel"));
    dialog.add_response("save", &tr(if is_edit { "Save" } else { "Add" }));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");

    let (init_type_idx, init_value, init_action_idx) = match &existing {
        Some(rule) => {
            let (ti, val) = match &rule.match_condition {
                RuleMatch::GeoIp { country_code } => (0u32, country_code.clone()),
                RuleMatch::GeoSite { category } => (1, category.clone()),
                RuleMatch::Domain { pattern } => (2, pattern.clone()),
                RuleMatch::IpCidr { cidr } => (3, cidr.to_string()),
                RuleMatch::DomainKeyword { keyword } => (4, keyword.clone()),
                RuleMatch::DomainFull { domain } => (5, domain.clone()),
                RuleMatch::Protocol { name } => (6, name.clone()),
                RuleMatch::Port { spec } => (7, spec.clone()),
                RuleMatch::Network { spec } => (8, spec.clone()),
            };
            let ai = match rule.action {
                RuleAction::Proxy => 0u32,
                RuleAction::Direct => 1,
                RuleAction::Block => 2,
            };
            (ti, val, ai)
        }
        None => (0, String::new(), 0),
    };

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let type_combo = adw::ComboRow::builder()
        .title("Rule Type")
        .model(&gtk::StringList::new(&[
            "GeoIP Country Code",
            "GeoSite Category",
            "Domain Pattern",
            "IP CIDR",
            "Domain Keyword",
            "Domain Full",
            "Protocol",
            "Port",
            "Network",
        ]))
        .selected(init_type_idx)
        .build();

    let value_entry = adw::EntryRow::builder()
        .title("Match Value")
        .text(&init_value)
        .build();

    let action_combo = adw::ComboRow::builder()
        .title("Action")
        .model(&gtk::StringList::new(&["Proxy", "Direct", "Block"]))
        .selected(init_action_idx)
        .build();

    let node_choices = via_node_choices(&ctx.bridge);
    let mut via_labels = vec!["Connected node".to_string()];
    via_labels.extend(node_choices.iter().map(|(_, label)| label.clone()));
    let init_via_idx = existing
        .as_ref()
        .and_then(|rule| rule.via_node)
        .and_then(|node_ref| node_choices.iter().position(|(r, _)| *r == node_ref))
        .map(|i| i as u32 + 1)
        .unwrap_or(0);

    let via_combo = adw::ComboRow::builder()
        .title("Via node")
        .subtitle("Send this rule through a specific node instead of the connected one")
        .model(&gtk::StringList::new(
            &via_labels.iter().map(String::as_str).collect::<Vec<_>>(),
        ))
        .selected(init_via_idx)
        .sensitive(init_action_idx == 0)
        .build();

    {
        let via_combo = via_combo.clone();
        action_combo.connect_selected_notify(move |row| {
            let is_proxy = row.selected() == 0;
            via_combo.set_sensitive(is_proxy);
            if !is_proxy {
                via_combo.set_selected(0);
            }
        });
    }

    let group = adw::PreferencesGroup::new();
    group.add(&type_combo);
    group.add(&value_entry);
    group.add(&action_combo);
    group.add(&via_combo);
    content.append(&group);

    let error_label = gtk::Label::builder()
        .css_classes(["error"])
        .halign(gtk::Align::Start)
        .wrap(true)
        .visible(false)
        .build();
    content.append(&error_label);

    dialog.set_extra_child(Some(&content));

    let update_validity = {
        let dialog = dialog.clone();
        let type_combo = type_combo.clone();
        let value_entry = value_entry.clone();
        let error_label = error_label.clone();
        move || {
            let value = value_entry.text().to_string();
            let result = rule_match_from_input(type_combo.selected(), &value);
            match result {
                Ok(_) => {
                    value_entry.remove_css_class("error");
                    error_label.set_visible(false);
                    dialog.set_response_enabled("save", true);
                }
                Err(message) => {
                    value_entry.add_css_class("error");
                    error_label.set_text(&message);
                    error_label.set_visible(!value.trim().is_empty());
                    dialog.set_response_enabled("save", false);
                }
            }
        }
    };
    {
        let update_validity = update_validity.clone();
        value_entry.connect_changed(move |_| update_validity());
    }
    {
        let update_validity = update_validity.clone();
        type_combo.connect_selected_notify(move |_| update_validity());
    }
    update_validity();

    let type_combo_clone = type_combo.clone();
    let value_entry_clone = value_entry.clone();
    let paths = ctx.paths.clone();
    let settings_state = ctx.settings_state.clone();

    let show_suggestions = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Show suggestions")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();

    {
        let type_combo = type_combo_clone.clone();
        let value_entry = value_entry_clone.clone();
        let paths = paths.clone();

        show_suggestions.connect_clicked(move |_| {
            let rule_type = type_combo.selected();
            let backend_type = settings_state.borrow().backend.backend_type;

            let tags = match rule_type {
                0 => {
                    let manager = GeodataIndexManager::new(&paths);
                    manager
                        .load_index(backend_type)
                        .ok()
                        .flatten()
                        .map(|idx| idx.geoip_tags)
                        .unwrap_or_default()
                }
                1 => {
                    let manager = GeodataIndexManager::new(&paths);
                    manager
                        .load_index(backend_type)
                        .ok()
                        .flatten()
                        .map(|idx| idx.geosite_tags)
                        .unwrap_or_default()
                }
                _ => vec![],
            };

            if tags.is_empty() || (rule_type != 0 && rule_type != 1) {
                return;
            }

            let suggestion_dialog = adw::AlertDialog::builder()
                .heading(match rule_type {
                    0 => "GeoIP Country Codes",
                    1 => "GeoSite Categories",
                    _ => "Suggestions",
                })
                .build();
            suggestion_dialog.add_response("close", "Close");
            suggestion_dialog.set_close_response("close");

            let search_entry = gtk::Entry::builder().placeholder_text("Search...").build();

            let suggestion_list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::Single)
                .css_classes(["navigation-sidebar"])
                .build();

            let suggestion_dialog = Rc::new(suggestion_dialog);
            let tags = Rc::new(tags);
            let value_entry = Rc::new(value_entry.clone());
            let suggestion_list_rc = Rc::new(suggestion_list);

            let list_box_content = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(12)
                .margin_top(12)
                .margin_bottom(12)
                .margin_start(12)
                .margin_end(12)
                .build();
            list_box_content.append(&search_entry);
            list_box_content.append(&*suggestion_list_rc);

            let scrolled = gtk::ScrolledWindow::builder()
                .min_content_height(300)
                .max_content_height(400)
                .child(&list_box_content)
                .build();

            (*suggestion_dialog).set_extra_child(Some(&scrolled));

            let suggestion_dialog_for_list = suggestion_dialog.clone();
            let update_list = {
                let tags = tags.clone();
                let suggestion_list = suggestion_list_rc.clone();
                move |search_text: String| {
                    while let Some(widget) = suggestion_list.first_child() {
                        suggestion_list.remove(&widget);
                    }

                    let filtered: Vec<String> = tags
                        .iter()
                        .filter(|tag| {
                            search_text.is_empty()
                                || tag.to_lowercase().contains(&search_text.to_lowercase())
                        })
                        .cloned()
                        .collect();

                    if filtered.is_empty() {
                        let row = adw::ActionRow::builder()
                            .title("No matching tags")
                            .sensitive(false)
                            .build();
                        suggestion_list.append(&row);
                    } else {
                        for tag in &filtered[..filtered.len().min(20)] {
                            let row = adw::ActionRow::builder()
                                .title(tag)
                                .activatable(true)
                                .build();
                            let tag_clone = tag.clone();
                            let value_entry = value_entry.clone();
                            let suggestion_dialog = suggestion_dialog_for_list.clone();
                            row.connect_activated(move |_| {
                                value_entry.set_text(&tag_clone);
                                suggestion_dialog.close();
                            });
                            suggestion_list.append(&row);
                        }
                        if filtered.len() > 20 {
                            let row = adw::ActionRow::builder()
                                .title(format!("... and {} more", filtered.len() - 20))
                                .sensitive(false)
                                .build();
                            suggestion_list.append(&row);
                        }
                    }
                }
            };

            update_list(String::new());

            search_entry.connect_changed(move |entry| {
                update_list(entry.text().to_string());
            });

            (*suggestion_dialog).present(crate::active_window().as_ref());
        });
    }

    value_entry.add_suffix(&show_suggestions);

    let ctx = ctx.clone();
    let existing_rule = existing.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "save" {
            return;
        }

        let value = value_entry.text().to_string();
        if value.trim().is_empty() {
            return;
        }
        let match_condition = match rule_match_from_input(type_combo.selected(), &value) {
            Ok(match_condition) => match_condition,
            Err(message) => {
                value_entry.add_css_class("error");
                error_label.set_text(&message);
                error_label.set_visible(true);
                log::warn!("invalid rule match: {message}");
                return;
            }
        };

        let action = match action_combo.selected() {
            0 => RuleAction::Proxy,
            1 => RuleAction::Direct,
            _ => RuleAction::Block,
        };

        let via_node = match (action, via_combo.selected()) {
            (RuleAction::Proxy, i) if i > 0 => node_choices
                .get(i as usize - 1)
                .map(|(node_ref, _)| *node_ref),
            _ => None,
        };

        let rule =
            build_saved_routing_rule(existing_rule.as_ref(), match_condition, action, via_node);

        {
            let mut rs = ctx.draft.borrow_mut();
            let existing_idx = rs.rules().iter().position(|r| r.id == rule.id);
            if let Some(idx) = existing_idx {
                rs.rules_mut()[idx] = rule;
            } else if let Err(e) = rs.add_validated(rule) {
                log::error!("add routing rule: {e}");
            }
        }
        emit_routing_change(&ctx);
        render_routing_rules(&ctx);
    });

    dialog.present(crate::active_window().as_ref());
}

fn show_routing_presets_dialog(ctx: &RenderCtx) {
    let dialog = adw::AlertDialog::builder()
        .heading("Routing Presets")
        .build();
    dialog.add_response("close", "Close");
    dialog.set_default_response(Some("close"));
    dialog.set_close_response("close");

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();

    let error_label = gtk::Label::builder()
        .css_classes(["error"])
        .halign(gtk::Align::Start)
        .wrap(true)
        .visible(false)
        .build();
    content.append(&error_label);

    let builtin_group = adw::PreferencesGroup::builder().title("Built-in").build();
    for preset in builtin_presets() {
        let row = adw::ActionRow::builder()
            .title(&preset.name)
            .subtitle(&preset.description)
            .build();
        let apply_btn = gtk::Button::builder()
            .label("Apply")
            .valign(gtk::Align::Center)
            .css_classes(["suggested-action"])
            .build();
        let ctx = ctx.clone();
        let p = preset.clone();
        let error_label = error_label.clone();
        apply_btn.connect_clicked(move |_| {
            if let Err(e) = ctx.draft.borrow_mut().apply_preset(&p) {
                error_label.set_text(&e.to_string());
                error_label.set_visible(true);
                log::warn!("apply preset: {e}");
                return;
            }
            error_label.set_visible(false);
            emit_routing_change(&ctx);
            render_routing_rules(&ctx);
        });
        row.add_suffix(&apply_btn);
        builtin_group.add(&row);
    }
    content.append(&builtin_group);

    let custom: Vec<Preset> = match ctx.bridge.presets_snapshot() {
        Ok(presets) => (*presets).clone(),
        Err(err) if err.to_string().contains("snapshot has not been received") => Vec::new(),
        Err(err) => {
            log::warn!("load custom presets: {err}");
            Vec::new()
        }
    };
    if !custom.is_empty() {
        let custom_group = adw::PreferencesGroup::builder().title("Custom").build();
        for preset in &custom {
            let row = adw::ActionRow::builder()
                .title(&preset.name)
                .subtitle(&preset.description)
                .build();
            let apply_btn = gtk::Button::builder()
                .label("Apply")
                .valign(gtk::Align::Center)
                .css_classes(["suggested-action"])
                .build();
            let apply_ctx = ctx.clone();
            let p = preset.clone();
            let apply_error_label = error_label.clone();
            apply_btn.connect_clicked(move |_| {
                if let Err(e) = apply_ctx.draft.borrow_mut().apply_preset(&p) {
                    apply_error_label.set_text(&e.to_string());
                    apply_error_label.set_visible(true);
                    log::warn!("apply preset: {e}");
                    return;
                }
                apply_error_label.set_visible(false);
                emit_routing_change(&apply_ctx);
                render_routing_rules(&apply_ctx);
            });
            row.add_suffix(&apply_btn);

            let delete_btn = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .valign(gtk::Align::Center)
                .has_frame(false)
                .build();
            let name = preset.name.clone();
            let bridge = ctx.bridge.clone();
            let row_ref = row.clone();
            let custom_group_ref = custom_group.clone();
            let error_label = error_label.clone();
            delete_btn.connect_clicked(move |_| {
                let receipt = bridge.enqueue_delete_preset(name.clone());
                let row_ref = row_ref.clone();
                let custom_group_ref = custom_group_ref.clone();
                let error_label = error_label.clone();
                gtk::glib::spawn_future_local(async move {
                    match receipt.await {
                        Ok(Ok(_)) => custom_group_ref.remove(&row_ref),
                        Ok(Err(err)) => {
                            error_label.set_text(&format!("Delete failed: {err}"));
                            error_label.set_visible(true);
                        }
                        Err(_) => {
                            error_label.set_text("Delete failed: workspace writer stopped");
                            error_label.set_visible(true);
                        }
                    }
                });
            });
            row.add_suffix(&delete_btn);

            custom_group.add(&row);
        }
        content.append(&custom_group);
    }

    let save_group = adw::PreferencesGroup::new();
    let save_row = adw::ActionRow::builder()
        .title("Save Current Rules as Preset")
        .activatable(true)
        .build();
    save_row.add_prefix(
        &gtk::Image::builder()
            .icon_name("document-save-symbolic")
            .build(),
    );
    {
        let rs = ctx.draft.clone();
        let bridge = ctx.bridge.clone();
        save_row.connect_activated(move |_| {
            show_save_preset_dialog(&rs.borrow(), bridge.clone());
        });
    }
    save_group.add(&save_row);
    content.append(&save_group);

    let scrolled = gtk::ScrolledWindow::builder()
        .min_content_height(300)
        .max_content_height(500)
        .child(&content)
        .build();

    dialog.set_extra_child(Some(&scrolled));
    dialog.present(crate::active_window().as_ref());
}

fn show_save_preset_dialog(rule_set: &RoutingRuleSet, bridge: Arc<DaemonBridge>) {
    let rules: Vec<RoutingRule> = rule_set.rules().to_vec();

    let dialog = adw::AlertDialog::builder()
        .heading("Save as Preset")
        .build();

    dialog.add_response("cancel", "Cancel");
    dialog.add_response("save", "Save");
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let group = adw::PreferencesGroup::new();
    let name_entry = adw::EntryRow::builder().title("Name").build();
    let desc_entry = adw::EntryRow::builder().title("Description").build();
    group.add(&name_entry);
    group.add(&desc_entry);
    content.append(&group);

    dialog.set_extra_child(Some(&content));

    dialog.connect_response(None, move |_, response| {
        if response != "save" {
            return;
        }
        let name = name_entry.text().to_string();
        if name.trim().is_empty() {
            return;
        }
        let description = desc_entry.text().to_string();
        let preset = Preset::from_rules(name.trim(), description.trim(), &rules);
        let receipt = bridge.enqueue_save_preset(preset);
        gtk::glib::spawn_future_local(async move {
            match receipt.await {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => log::error!("save preset: {err}"),
                Err(_) => log::error!("save preset: workspace writer stopped"),
            }
        });
    });

    dialog.present(crate::active_window().as_ref());
}

fn format_action(action: &RuleAction) -> &'static str {
    match action {
        RuleAction::Proxy => "Proxy",
        RuleAction::Direct => "Direct",
        RuleAction::Block => "Block",
    }
}

fn rule_row_validation_error(rule: &RoutingRule) -> Option<String> {
    validate_rule_match(&rule.match_condition)
        .err()
        .map(|e| e.to_string())
}

fn format_match(m: &RuleMatch) -> String {
    match m {
        RuleMatch::GeoIp { country_code } => format!("GeoIP: {country_code}"),
        RuleMatch::GeoSite { category } => format!("GeoSite: {category}"),
        RuleMatch::Domain { pattern } => format!("Domain: {pattern}"),
        RuleMatch::DomainKeyword { keyword } => format!("Domain Keyword: {keyword}"),
        RuleMatch::DomainFull { domain } => format!("Domain Full: {domain}"),
        RuleMatch::IpCidr { cidr } => format!("IP CIDR: {cidr}"),
        RuleMatch::Protocol { name } => format!("Protocol: {name}"),
        RuleMatch::Port { spec } => format!("Port: {spec}"),
        RuleMatch::Network { spec } => format!("Network: {spec}"),
    }
}

#[cfg(test)]
mod routing_row_tests {
    use super::*;

    #[tokio::test]
    async fn routing_reset_reports_only_the_receipt_result() {
        let (reply, receipt) = tokio::sync::oneshot::channel();
        reply.send(Ok(())).unwrap();
        await_routing_reset(receipt).await.unwrap();
    }

    #[tokio::test]
    async fn failed_routing_reset_keeps_the_previous_state_and_does_not_publish() {
        let (reply, receipt) = tokio::sync::oneshot::channel();
        reply.send(Err("reset refused".to_string())).unwrap();
        let error = await_routing_reset(receipt).await.unwrap_err();
        assert_eq!(error, "reset refused");
    }

    #[tokio::test]
    async fn dropped_routing_reset_reply_is_reported() {
        let (reply, receipt) = tokio::sync::oneshot::channel::<Result<(), String>>();
        drop(reply);
        let error = await_routing_reset(receipt).await.unwrap_err();
        assert_eq!(error, "routing reset request was not delivered");
    }

    #[test]
    fn rejection_restores_committed_rules_only_for_the_latest_routing_edit() {
        let committed = RoutingRuleSet::default();
        let editor = RoutingEditor::new(
            Rc::new(RefCell::new(committed.clone())),
            Rc::new(|_, _, _| {}),
            Rc::new(RefCell::new(Vec::new())),
        );
        {
            let mut draft = editor.draft.borrow_mut();
            draft
                .add_validated(rule(RuleMatch::DomainFull {
                    domain: "example.com".into(),
                }))
                .unwrap();
        }
        editor.submit();
        editor.submit();
        assert!(!editor.acknowledge(1));
        editor.apply_committed(&committed);
        assert_eq!(editor.draft.borrow().rules().len(), 1);
        assert!(editor.acknowledge(2));
        editor.apply_committed(&committed);
        assert!(editor.draft.borrow().rules().is_empty());
    }

    #[test]
    fn submitted_drafts_carry_their_optimistic_expected_base() {
        let committed = RoutingRuleSet::default();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        let editor = RoutingEditor::new(
            Rc::new(RefCell::new(committed.clone())),
            Rc::new(move |revision, expected, next| {
                sink.borrow_mut().push((revision, expected, next));
            }),
            Rc::new(RefCell::new(Vec::new())),
        );
        {
            let mut draft = editor.draft.borrow_mut();
            draft
                .add_validated(rule(RuleMatch::DomainFull {
                    domain: "first.example".into(),
                }))
                .unwrap();
        }
        editor.submit();
        {
            let mut draft = editor.draft.borrow_mut();
            draft
                .add_validated(rule(RuleMatch::DomainFull {
                    domain: "second.example".into(),
                }))
                .unwrap();
        }
        editor.submit();

        let seen = seen.borrow();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, 1);
        assert!(
            seen[0].1.rules().is_empty(),
            "first draft expects committed"
        );
        assert_eq!(seen[0].2.rules().len(), 1);
        assert_eq!(seen[1].0, 2);
        assert_eq!(
            seen[1].1.rules().len(),
            1,
            "second draft expects the first optimistic draft"
        );
        assert_eq!(seen[1].2.rules().len(), 2);
    }

    fn rule(m: RuleMatch) -> RoutingRule {
        RoutingRule {
            id: Uuid::new_v4(),
            match_condition: m,
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }
    }

    #[test]
    fn rule_input_validation_rejects_empty_and_bad_values() {
        assert!(rule_match_from_input(0, "  ").is_err());
        assert!(rule_match_from_input(3, "192.0.2.0/24").is_ok());
        assert!(rule_match_from_input(3, "not-a-cidr").is_err());
        assert!(rule_match_from_input(1, "not a category").is_err());
        assert!(rule_match_from_input(99, "value").is_err());
    }

    #[test]
    fn rule_input_validation_normalizes_case() {
        assert!(matches!(
            rule_match_from_input(0, "ru"),
            Ok(RuleMatch::GeoIp { country_code }) if country_code == "RU"
        ));
        assert!(matches!(
            rule_match_from_input(1, "GOOGLE"),
            Ok(RuleMatch::GeoSite { category }) if category == "google"
        ));
    }

    #[test]
    fn rule_row_validation_error_flags_wildcard_keyword() {
        let msg = rule_row_validation_error(&rule(RuleMatch::DomainKeyword {
            keyword: "*.ru".to_string(),
        }))
        .expect("wildcard keyword must be flagged");
        assert!(msg.contains("plain substring"), "msg: {msg}");
        assert!(msg.contains("Domain rule type"), "msg: {msg}");
    }

    #[test]
    fn rule_row_validation_error_flags_wildcard_domain_full() {
        let msg = rule_row_validation_error(&rule(RuleMatch::DomainFull {
            domain: "*.example.com".to_string(),
        }))
        .expect("wildcard full domain must be flagged");
        assert!(msg.contains("cannot contain '*'"), "msg: {msg}");

        assert_eq!(
            rule_row_validation_error(&rule(RuleMatch::DomainFull {
                domain: "api.example.com".to_string(),
            })),
            None
        );
    }

    #[test]
    fn rule_row_validation_error_passes_valid_rules() {
        assert_eq!(
            rule_row_validation_error(&rule(RuleMatch::DomainKeyword {
                keyword: "sina".to_string()
            })),
            None
        );
        assert_eq!(
            rule_row_validation_error(&rule(RuleMatch::GeoIp {
                country_code: "RU".to_string()
            })),
            None
        );
    }

    #[test]
    fn editing_rule_preserves_disabled_state_and_group() {
        let id = Uuid::new_v4();
        let via = Some(ConnectionNodeRef::Manual {
            node_id: Uuid::new_v4(),
        });
        let existing = RoutingRule {
            id,
            match_condition: RuleMatch::Domain {
                pattern: "example.com".into(),
            },
            action: RuleAction::Proxy,
            enabled: false,
            group: Some("work".into()),
            via_node: via,
        };

        let updated = build_saved_routing_rule(
            Some(&existing),
            RuleMatch::Domain {
                pattern: "corp.example.com".into(),
            },
            RuleAction::Direct,
            via,
        );
        assert_eq!(updated.id, id);
        assert!(!updated.enabled);
        assert_eq!(updated.group.as_deref(), Some("work"));
        assert_eq!(updated.action, RuleAction::Direct);
        assert_eq!(updated.via_node, None);

        let created = build_saved_routing_rule(
            None,
            RuleMatch::GeoIp {
                country_code: "RU".into(),
            },
            RuleAction::Proxy,
            via,
        );
        assert!(created.enabled);
        assert_eq!(created.group, None);
        assert_eq!(created.via_node, via);
    }

    #[test]
    fn via_node_choices_skips_disabled_subscriptions_and_runs_split_interleaved_groups() {
        let make_node = |remark: &str| {
            v2ray_rs_core::models::ProxyNode::Vless(v2ray_rs_core::models::VlessConfig {
                address: "192.0.2.1".into(),
                port: 443,
                uuid: Uuid::new_v4().to_string(),
                encryption: None,
                flow: None,
                transport: Default::default(),
                tls: None,
                remark: Some(remark.into()),
            })
        };
        let mut enabled_sub =
            v2ray_rs_core::models::Subscription::new_from_file("Enabled", "enabled.txt");
        enabled_sub.enabled = true;
        enabled_sub
            .nodes
            .push(v2ray_rs_core::models::SubscriptionNode {
                id: Uuid::from_u128(1),
                node: make_node("E1"),
                enabled: true,
                last_latency_ms: None,
                last_real_delay_ms: None,
            });
        let mut disabled_sub =
            v2ray_rs_core::models::Subscription::new_from_file("Disabled", "disabled.txt");
        disabled_sub.enabled = false;
        disabled_sub
            .nodes
            .push(v2ray_rs_core::models::SubscriptionNode {
                id: Uuid::from_u128(2),
                node: make_node("D1"),
                enabled: true,
                last_latency_ms: None,
                last_real_delay_ms: None,
            });
        let choices = via_node_choices_from(&[enabled_sub, disabled_sub], &[]);
        assert_eq!(choices.len(), 1);
        assert!(choices[0].1.contains("Enabled"));

        let mut rs = RoutingRuleSet::new();
        for (id, group) in [(1, Some("A")), (2, Some("B")), (3, Some("A"))] {
            rs.add_validated(RoutingRule {
                id: Uuid::from_u128(id),
                match_condition: RuleMatch::Domain {
                    pattern: format!("h{id}.example"),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: group.map(str::to_string),
                via_node: None,
            })
            .unwrap();
        }
        assert_eq!(
            rs.runs(),
            vec![
                vec![Uuid::from_u128(1)],
                vec![Uuid::from_u128(2)],
                vec![Uuid::from_u128(3)],
            ]
        );
    }
}
