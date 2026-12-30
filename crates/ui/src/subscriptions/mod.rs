use adw::prelude::*;
use gtk::gdk;
use relm4::adw;
use relm4::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use uuid::Uuid;

use v2ray_rs_core::geo_probe::{AvailabilityVerdict, builtin_service_checks};
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, EgressSample, RealDelayCapability,
    RealDelaySettings, Subscription, SubscriptionSource, VerdictRecord,
};
use v2ray_rs_core::persistence::{AppPaths, PersistenceError};
use v2ray_rs_core::resolve::LatencySnapshot;
use v2ray_rs_protocol::SubscriptionRefreshResult;

use crate::desktop::ProbeKind;
use crate::desktop::bridge::DaemonBridge;
use crate::i18n::tr;

pub struct SubscriptionsPage {
    bridge: Arc<DaemonBridge>,
    subscriptions: Vec<Subscription>,
    list_container: gtk::ListBox,
    load_error: Option<String>,
    testing_latency: HashSet<Uuid>,
    probe_generation: u64,
    refreshing: HashSet<Uuid>,
    writes: VecDeque<SubEdit>,
    write_in_flight: bool,
    write_epoch: u64,
    pending_runtime_change: bool,
    reload_pending: bool,
    imports_generation: u64,
    onboarding_import: Option<u64>,
    load_generation: u64,
    reset_pending: bool,
    rendered_revision: u64,
    active_nodes_reported: bool,
    testing_real_delay: HashMap<Uuid, u64>,
    testing_availability: HashMap<Uuid, u64>,
    egress_samples: HashMap<(Uuid, Uuid), EgressSample>,
    verdicts: HashMap<(Uuid, Uuid), HashMap<String, VerdictRecord>>,
    expanded_subs: HashSet<Uuid>,
    sub_expanders: HashMap<Uuid, adw::ExpanderRow>,
    node_widgets: HashMap<(Uuid, Uuid), NodeWidgets>,
    active_node: Option<(Uuid, Uuid)>,
    tun_active: bool,
    backend_type: BackendType,
    real_delay_settings: RealDelaySettings,
    real_delay_capability: RealDelayCapability,
}

mod dialogs;
mod rows;
pub(crate) use dialogs::subscription_source_from_inputs;
use dialogs::*;
use rows::*;

/// Static host policy shared by the subscription form and the wizard: only
/// literals, numeric forms that normalize to an IPv4 address, and local host
/// names are classified. DNS names stay allowed and private literals cannot
/// masquerade as one.
pub(crate) fn subscription_url_is_public(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if authority.is_empty() {
        return false;
    }
    let host = if let Some(inner) = authority.strip_prefix('[') {
        let Some(end) = inner.find(']') else {
            return false;
        };
        let after = &inner[end + 1..];
        if !after.is_empty() && !after.starts_with(':') {
            return false;
        }
        &inner[..end]
    } else if let Some((name, port)) = authority.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        name
    } else {
        authority
    };
    !host.is_empty() && !host_is_private_or_local(host)
}

fn host_is_private_or_local(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let literal = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = literal.parse::<std::net::IpAddr>() {
        return ip_is_private_or_local(ip);
    }
    if let Some(ip) = parse_numeric_ipv4(literal) {
        return ip_is_private_or_local(std::net::IpAddr::V4(ip));
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(
        name.as_str(),
        "localhost" | "localdomain" | "ip6-localhost" | "ip6-loopback"
    ) || name.ends_with(".localhost")
        || name.ends_with(".localdomain")
        || name.ends_with(".ip6-localhost")
        || name.ends_with(".ip6-loopback")
}

fn ip_is_private_or_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.octets()[0] == 0
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| ip_is_private_or_local(v4.into()))
        }
    }
}

fn parse_numeric_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
    let host = host.strip_suffix('.').unwrap_or(host);
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let nums: Vec<u64> = parts
        .iter()
        .map(|part| parse_ipv4_part(part))
        .collect::<Option<_>>()?;
    let value = match nums.as_slice() {
        [n] => *n,
        [a, b] if *a <= 0xff && *b <= 0xff_ffff => (a << 24) | b,
        [a, b, c] if *a <= 0xff && *b <= 0xff && *c <= 0xffff => (a << 24) | (b << 16) | c,
        [a, b, c, d] if [a, b, c, d].iter().all(|&&n| n <= 0xff) => {
            (a << 24) | (b << 16) | (c << 8) | d
        }
        _ => return None,
    };
    if value > u64::from(u32::MAX) {
        return None;
    }
    let value = value as u32;
    Some(std::net::Ipv4Addr::new(
        (value >> 24) as u8,
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
    ))
}

fn parse_ipv4_part(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) =
        if let Some(rest) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if rest.is_empty() {
                return Some(0);
            }
            (rest, 16)
        } else if part.len() > 1 && part.starts_with('0') {
            (&part[1..], 8)
        } else {
            (part, 10)
        };
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

enum RenderHint {
    Full,
    NodeToggle(Uuid, Uuid),
    SubscriptionToggle(Uuid),
    SubscriptionRename(Uuid),
}

/// Widgets owned by one rendered subscription node, indexed by its stable
/// `NodeId` so updates never walk private `AdwExpanderRow` children.
struct NodeWidgets {
    row: adw::ActionRow,
    toggle: gtk::Switch,
    latency: gtk::Label,
}

struct RenderState<'a> {
    expanded_subs: &'a HashSet<Uuid>,
    testing_latency: &'a HashSet<Uuid>,
    testing_real_delay: &'a HashMap<Uuid, u64>,
    real_delay_available: bool,
    real_delay_capability: &'a RealDelayCapability,
    locked: bool,
    active_node: Option<(Uuid, Uuid)>,
    tun_active: bool,
    egress_samples: &'a HashMap<(Uuid, Uuid), EgressSample>,
    verdicts: &'a HashMap<(Uuid, Uuid), HashMap<String, VerdictRecord>>,
    testing_availability: &'a HashMap<Uuid, u64>,
}

#[derive(Debug, Clone, Copy)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug)]
pub enum SubscriptionsOutput {
    ActiveNodesChanged,
    SubscriptionsChanged,
    SubscriptionsPersisted,
    ConnectNode(Uuid, Uuid),
    Notice(String),
    OnboardingImportSettled(Result<(), String>),
    WritesSettled { pending: bool },
}

#[derive(Debug)]
pub enum SubscriptionsMsg {
    ToggleSubscription(Uuid),
    ToggleUseImportedProfile(Uuid),
    ToggleNode(Uuid, Uuid),
    DeleteSubscription(Uuid),
    RenameSubscription(Uuid, String),
    MoveSubscription(Uuid, Direction),
    MoveNode(Uuid, Uuid, Direction),
    AddSubscription(String, SubscriptionSourceInput),
    ImportForOnboarding(String, SubscriptionSourceInput),
    UpdateSubscription(Uuid),
    TestLatency(Uuid),
    SortByLatency(Uuid),
    TestRealDelay(Uuid),
    SortByRealDelay(Uuid),
    CheckAvailability(Uuid),
    ShowAvailability(Uuid),
    EnableAllNodes(Uuid),
    DisableAllNodes(Uuid),
    DragDropSubscription(usize, usize),
    DragDropNode(Uuid, usize, usize),
    ConnectNode(Uuid, Uuid),
    SyncSettings {
        auto_update_enabled: bool,
        auto_update_interval_secs: u64,
        backend_type: BackendType,
        binary_path: Option<std::path::PathBuf>,
        real_delay_settings: RealDelaySettings,
    },
    ResetStorage,
    Reload,
    SetActiveNode(Option<(Uuid, Uuid)>),
    SetTunActive(bool),
    ExpanderToggled(Uuid, bool),
    QualProbeUpdate {
        sub_id: Uuid,
        node_id: Uuid,
        latency_ms: u64,
        delivery: Arc<crate::qual_workload::WorkloadDelivery>,
    },
}

#[derive(Clone, Debug)]
enum SubEdit {
    ToggleEnabled(Uuid),
    ToggleUseImportedProfile(Uuid),
    ToggleNodeEnabled {
        subscription: Uuid,
        node: Uuid,
    },
    Rename {
        subscription: Uuid,
        name: String,
    },
    Delete {
        subscription: Uuid,
    },
    MoveSubscription {
        subscription: Uuid,
        target: Uuid,
        expected_revision: u64,
    },
    MoveNode {
        subscription: Uuid,
        node: Uuid,
        target: Uuid,
        expected_revision: u64,
    },
    SortByLatency(Uuid),
    SortByRealDelay(Uuid),
    SetNodesEnabled {
        subscription: Uuid,
        enabled: bool,
    },
}

impl SubEdit {
    fn target(&self) -> Option<Uuid> {
        match self {
            Self::ToggleEnabled(id) | Self::SortByLatency(id) | Self::SortByRealDelay(id) => {
                Some(*id)
            }
            Self::ToggleUseImportedProfile(id) => Some(*id),
            Self::ToggleNodeEnabled { subscription, .. }
            | Self::Rename { subscription, .. }
            | Self::MoveSubscription { subscription, .. }
            | Self::MoveNode { subscription, .. }
            | Self::SetNodesEnabled { subscription, .. } => Some(*subscription),
            Self::Delete { subscription } => Some(*subscription),
        }
    }

    fn runtime_changed(&self) -> bool {
        !matches!(self, Self::Rename { .. })
    }

    fn apply(self, subscriptions: &mut Vec<Subscription>) {
        match self {
            Self::ToggleEnabled(id) => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == id) {
                    sub.enabled = !sub.enabled;
                }
            }
            Self::ToggleUseImportedProfile(id) => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == id) {
                    sub.use_imported_profile = !sub.use_imported_profile;
                }
            }
            Self::ToggleNodeEnabled { subscription, node } => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == subscription)
                    && let Some(node) = sub.nodes.iter_mut().find(|n| n.id == node)
                {
                    node.enabled = !node.enabled;
                }
            }
            Self::Rename { subscription, name } => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == subscription) {
                    sub.name = name;
                }
            }
            Self::Delete { subscription } => {
                subscriptions.retain(|s| s.id != subscription);
            }
            Self::MoveSubscription {
                subscription,
                target,
                ..
            } => {
                move_item(subscriptions, subscription, target, |s| s.id);
            }
            Self::MoveNode {
                subscription,
                node,
                target,
                ..
            } => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == subscription) {
                    move_item(&mut sub.nodes, node, target, |n| n.id);
                }
            }
            Self::SortByLatency(id) => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == id) {
                    sub.nodes.sort_by_key(|node| match node.last_latency_ms {
                        Some(ms) => (0u8, ms),
                        None => (1u8, u64::MAX),
                    });
                }
            }
            Self::SortByRealDelay(id) => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == id) {
                    sub.nodes.sort_by_key(|node| match node.last_real_delay_ms {
                        Some(ms) => (0u8, ms),
                        None => (1u8, u64::MAX),
                    });
                }
            }
            Self::SetNodesEnabled {
                subscription,
                enabled,
            } => {
                if let Some(sub) = subscriptions.iter_mut().find(|s| s.id == subscription) {
                    for node in &mut sub.nodes {
                        node.enabled = enabled;
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
pub enum SubscriptionsCmdOutput {
    AddDone {
        generation: u64,
        onboarding: bool,
        name: String,
        result: Result<SubscriptionRefreshResult, String>,
    },
    EditSettled {
        epoch: u64,
        edit_label: &'static str,
        result: Result<Arc<Vec<Subscription>>, String>,
        revision: Option<u64>,
    },
    RefreshDone {
        generation: u64,
        id: Uuid,
        result: Result<SubscriptionRefreshResult, String>,
    },
    ProbeDone {
        id: Uuid,
        kind: ProbeKind,
        generation: u64,
        result: Result<(), String>,
        diagnostic: Option<String>,
    },
    ResetSaved {
        result: Result<(), String>,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum SubscriptionSourceInput {
    Url(String),
    File(String),
    Paste(String),
}

fn snapshot_not_ready(error: &PersistenceError) -> bool {
    error.to_string().contains("snapshot has not been received")
}

fn load_subscriptions(bridge: &DaemonBridge) -> Result<Vec<Subscription>, String> {
    match bridge.subscriptions_snapshot() {
        Ok(subs) => Ok((*subs).clone()),
        Err(err) if snapshot_not_ready(&err) => Ok(Vec::new()),
        Err(err) => Err(err.to_string()),
    }
}

type LatencyMaps = (
    HashMap<(Uuid, Uuid), EgressSample>,
    HashMap<(Uuid, Uuid), HashMap<String, VerdictRecord>>,
);

fn hydrate_latency_state(
    subscriptions: &mut [Subscription],
    snapshot: &LatencySnapshot,
) -> LatencyMaps {
    let mut egress_samples = HashMap::new();
    let mut verdicts = HashMap::new();
    for subscription in subscriptions.iter_mut() {
        for node in &mut subscription.nodes {
            let node_ref = ConnectionNodeRef::Subscription {
                subscription_id: subscription.id,
                node_id: node.id,
            };
            if let Some(sample) = snapshot.get(node_ref) {
                node.last_latency_ms = sample.latency_ms;
                node.last_real_delay_ms = sample.real_delay_ms;
                if let Some(egress) = sample.egress.clone() {
                    egress_samples.insert((subscription.id, node.id), egress);
                }
                if !sample.verdicts.is_empty() {
                    verdicts.insert((subscription.id, node.id), sample.verdicts.clone());
                }
            }
        }
    }
    (egress_samples, verdicts)
}

fn format_refresh_summary(name: &str, action: &str, result: &SubscriptionRefreshResult) -> String {
    format!(
        "{action} {name}: +{} -{} unchanged {} ({} nodes)",
        result.added, result.removed, result.unchanged, result.node_count
    )
}

#[cfg(test)]
fn redact_uri(uri: &str) -> String {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return "unrecognized entry".to_string();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };
    if host.is_empty() {
        "unrecognized entry".to_string()
    } else {
        format!("{scheme}://{host}")
    }
}

fn subscriptions_active(subscriptions: &[Subscription]) -> bool {
    subscriptions
        .iter()
        .any(|sub| sub.enabled && sub.has_enabled_nodes())
}

#[relm4::component(pub)]
impl Component for SubscriptionsPage {
    type Init = (Arc<DaemonBridge>, AppPaths, AppSettings);
    type Input = SubscriptionsMsg;
    type Output = SubscriptionsOutput;
    type CommandOutput = SubscriptionsCmdOutput;

    view! {
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 0,

            gtk::Revealer {
                #[watch]
                set_reveal_child: model.load_error.is_some(),

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_margin_top: 6,
                    set_margin_bottom: 6,
                    set_margin_start: 12,
                    set_margin_end: 12,

                    gtk::Label {
                        set_xalign: 0.0,
                        set_hexpand: true,
                        add_css_class: "warning",
                        #[watch]
                        set_label: model
                            .load_error
                            .as_deref()
                            .unwrap_or(&tr("Failed to load subscriptions")),
                    },

                    gtk::Button {
                        set_label: &tr("Reset Data"),
                        add_css_class: "destructive-action",
                        connect_clicked => SubscriptionsMsg::ResetStorage,
                    },
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_halign: gtk::Align::End,
                set_margin_top: 6,
                set_margin_end: 6,

                gtk::Button {
                    set_icon_name: "list-add-symbolic",
                    set_tooltip_text: Some(&tr("Add Subscription")),
                    add_css_class: "flat",
                    #[watch]
                    set_sensitive: model.load_error.is_none(),
                    connect_clicked[sender] => move |_| {
                        show_add_dialog(sender.clone());
                    },
                },
            },

            gtk::ScrolledWindow {
                set_vexpand: true,
                set_hexpand: true,

                #[wrap(Some)]
                set_child = &model.list_container.clone(),
            },
        }
    }

    fn init(
        init: Self::Init,
        _root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let (bridge, _paths, settings) = init;
        let list_container = gtk::ListBox::builder()
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();

        let (mut subscriptions, load_error) = match load_subscriptions(&bridge) {
            Ok(subs) => (subs, None),
            Err(err) => (
                Vec::new(),
                Some(format!("Subscriptions are read-only: {err}")),
            ),
        };
        let (egress_samples, verdicts) = match bridge.latency_snapshot() {
            Ok(snapshot) => hydrate_latency_state(&mut subscriptions, &snapshot),
            Err(_) => (HashMap::new(), HashMap::new()),
        };
        let rendered_revision = bridge
            .subscriptions_view()
            .map(|(revision, _)| revision)
            .unwrap_or(0);

        let model = SubscriptionsPage {
            bridge,
            subscriptions,
            list_container: list_container.clone(),
            load_error,
            testing_latency: HashSet::new(),
            probe_generation: 0,
            refreshing: HashSet::new(),
            writes: VecDeque::new(),
            write_in_flight: false,
            write_epoch: 0,
            pending_runtime_change: false,
            reload_pending: false,
            imports_generation: 0,
            onboarding_import: None,
            load_generation: 0,
            reset_pending: false,
            rendered_revision,
            active_nodes_reported: false,
            testing_real_delay: HashMap::new(),
            testing_availability: HashMap::new(),
            egress_samples,
            verdicts,
            expanded_subs: HashSet::new(),
            sub_expanders: HashMap::new(),
            node_widgets: HashMap::new(),
            active_node: None,
            tun_active: false,
            backend_type: settings.backend.backend_type,
            real_delay_settings: settings.real_delay.clone(),
            real_delay_capability: settings
                .backend
                .backend_type
                .default_real_delay_capability(),
        };

        let widgets = view_output!();
        render_list(
            &model.subscriptions,
            &list_container,
            &sender,
            &mut HashMap::new(),
            &mut HashMap::new(),
            RenderState {
                expanded_subs: &model.expanded_subs,
                testing_latency: &model.testing_latency,
                testing_real_delay: &model.testing_real_delay,
                real_delay_available: model.real_delay_settings.enabled
                    && model.backend_type.supports_real_delay(),
                real_delay_capability: &model.real_delay_capability,
                locked: model.load_error.is_some(),
                active_node: model.active_node,
                tun_active: model.tun_active,
                egress_samples: &model.egress_samples,
                verdicts: &model.verdicts,
                testing_availability: &model.testing_availability,
            },
        );
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        if self.load_error.is_some()
            && !matches!(
                msg,
                SubscriptionsMsg::ResetStorage
                    | SubscriptionsMsg::Reload
                    | SubscriptionsMsg::SetActiveNode(_)
                    | SubscriptionsMsg::SetTunActive(_)
                    | SubscriptionsMsg::SyncSettings { .. }
            )
        {
            return;
        }

        if self.reset_pending
            && !matches!(
                msg,
                SubscriptionsMsg::ResetStorage
                    | SubscriptionsMsg::SetActiveNode(_)
                    | SubscriptionsMsg::SetTunActive(_)
                    | SubscriptionsMsg::SyncSettings { .. }
                    | SubscriptionsMsg::ExpanderToggled(..)
            )
        {
            return;
        }

        let mut render_hint = RenderHint::Full;
        let mut runtime_changed = false;

        match msg {
            SubscriptionsMsg::ToggleSubscription(id) => {
                runtime_changed = true;
                self.queue_edit(SubEdit::ToggleEnabled(id), &sender);
                render_hint = RenderHint::SubscriptionToggle(id);
            }
            SubscriptionsMsg::ToggleUseImportedProfile(id) => {
                runtime_changed = true;
                self.queue_edit(SubEdit::ToggleUseImportedProfile(id), &sender);
            }
            SubscriptionsMsg::ToggleNode(sub_id, node_id) => {
                runtime_changed = true;
                self.queue_edit(
                    SubEdit::ToggleNodeEnabled {
                        subscription: sub_id,
                        node: node_id,
                    },
                    &sender,
                );
                render_hint = RenderHint::NodeToggle(sub_id, node_id);
            }
            SubscriptionsMsg::RenameSubscription(id, new_name) => {
                self.queue_edit(
                    SubEdit::Rename {
                        subscription: id,
                        name: new_name,
                    },
                    &sender,
                );
                render_hint = RenderHint::SubscriptionRename(id);
            }
            SubscriptionsMsg::DeleteSubscription(id) => {
                runtime_changed = true;
                self.queue_edit(SubEdit::Delete { subscription: id }, &sender);
            }
            SubscriptionsMsg::MoveSubscription(id, direction) => {
                let Some(position) = self.subscriptions.iter().position(|s| s.id == id) else {
                    return;
                };
                let target_position = match direction {
                    Direction::Up => position.checked_sub(1),
                    Direction::Down => {
                        (position + 1 < self.subscriptions.len()).then_some(position + 1)
                    }
                };
                let Some(target_position) = target_position else {
                    return;
                };
                let target = self.subscriptions[target_position].id;
                runtime_changed = true;
                let expected_revision = self.rendered_revision;
                self.queue_edit(
                    SubEdit::MoveSubscription {
                        subscription: id,
                        target,
                        expected_revision,
                    },
                    &sender,
                );
            }
            SubscriptionsMsg::MoveNode(sub_id, node_id, direction) => {
                let Some(nodes) = self
                    .subscriptions
                    .iter()
                    .find(|s| s.id == sub_id)
                    .map(|s| s.nodes.as_slice())
                else {
                    return;
                };
                let Some(position) = nodes.iter().position(|n| n.id == node_id) else {
                    return;
                };
                let target_position = match direction {
                    Direction::Up => position.checked_sub(1),
                    Direction::Down => (position + 1 < nodes.len()).then_some(position + 1),
                };
                let Some(target_position) = target_position else {
                    return;
                };
                let target = nodes[target_position].id;
                runtime_changed = true;
                let expected_revision = self.rendered_revision;
                self.queue_edit(
                    SubEdit::MoveNode {
                        subscription: sub_id,
                        node: node_id,
                        target,
                        expected_revision,
                    },
                    &sender,
                );
            }
            SubscriptionsMsg::AddSubscription(name, source_input) => {
                self.start_import(&sender, name, source_input, false);
            }
            SubscriptionsMsg::ImportForOnboarding(name, source_input) => {
                self.start_import(&sender, name, source_input, true);
            }
            SubscriptionsMsg::UpdateSubscription(id) => {
                if !self.refreshing.insert(id) {
                    return;
                }
                let generation = self.load_generation;
                let bridge = self.bridge.clone();
                sender.oneshot_command(async move {
                    let result = match bridge.subscription_refresh(id.to_string()).await {
                        Ok(Ok(result)) => Ok(result),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    SubscriptionsCmdOutput::RefreshDone {
                        generation,
                        id,
                        result,
                    }
                });
                return;
            }
            SubscriptionsMsg::TestLatency(id) => {
                if self.tun_active {
                    let _ = sender.output(SubscriptionsOutput::Notice(
                        "Latency testing is unavailable while TUN is active".to_string(),
                    ));
                    return;
                }
                if self.testing_latency.contains(&id) {
                    return;
                }
                let Some(sub) = self.subscriptions.iter().find(|s| s.id == id) else {
                    return;
                };
                let nodes = node_refs(sub);
                self.testing_latency.insert(id);
                let generation = self.next_probe_generation();
                let bridge = self.bridge.clone();
                sender.oneshot_command(async move {
                    let result = bridge
                        .probe_ping(nodes)
                        .await
                        .map(|_| ())
                        .map_err(|err| format!("Latency probe failed: {err}"));
                    SubscriptionsCmdOutput::ProbeDone {
                        id,
                        kind: ProbeKind::Latency,
                        generation,
                        result,
                        diagnostic: None,
                    }
                });
                return;
            }
            SubscriptionsMsg::SortByLatency(id) => {
                runtime_changed = true;
                self.queue_edit(SubEdit::SortByLatency(id), &sender);
            }
            SubscriptionsMsg::TestRealDelay(id) => {
                if self.testing_real_delay.contains_key(&id) {
                    return;
                }
                if !self.real_delay_settings.enabled {
                    let _ = sender.output(SubscriptionsOutput::Notice(
                        "Real Delay testing is disabled in Preferences".to_string(),
                    ));
                    return;
                }
                let Some(sub) = self.subscriptions.iter().find(|s| s.id == id) else {
                    return;
                };
                let nodes = node_refs(sub);
                let generation = self.next_probe_generation();
                self.testing_real_delay.insert(id, generation);
                let bridge = self.bridge.clone();
                sender.oneshot_command(async move {
                    let (result, diagnostic) = match bridge.probe_real_delay(nodes).await {
                        Ok(report) => (Ok(()), report.diagnostic),
                        Err(err) => (Err(format!("Real Delay probe failed: {err}")), None),
                    };
                    SubscriptionsCmdOutput::ProbeDone {
                        id,
                        kind: ProbeKind::RealDelay,
                        generation,
                        result,
                        diagnostic,
                    }
                });
                return;
            }
            SubscriptionsMsg::SortByRealDelay(id) => {
                runtime_changed = true;
                self.queue_edit(SubEdit::SortByRealDelay(id), &sender);
            }
            SubscriptionsMsg::CheckAvailability(id) => {
                if self.tun_active {
                    let _ = sender.output(SubscriptionsOutput::Notice(
                        "Availability checks are unavailable while TUN is active".to_string(),
                    ));
                    return;
                }
                if self.testing_availability.contains_key(&id) {
                    return;
                }
                if !self.real_delay_settings.enabled {
                    let _ = sender.output(SubscriptionsOutput::Notice(
                        "Real Delay testing is disabled in Preferences".to_string(),
                    ));
                    return;
                }
                let Some(sub) = self.subscriptions.iter().find(|s| s.id == id) else {
                    return;
                };
                let nodes = node_refs(sub);
                let generation = self.next_probe_generation();
                self.testing_availability.insert(id, generation);
                let bridge = self.bridge.clone();
                sender.oneshot_command(async move {
                    let (result, diagnostic) = match bridge.probe_geo_availability(nodes).await {
                        Ok(report) => (Ok(()), report.diagnostic),
                        Err(err) => (Err(format!("Availability probe failed: {err}")), None),
                    };
                    SubscriptionsCmdOutput::ProbeDone {
                        id,
                        kind: ProbeKind::Availability,
                        generation,
                        result,
                        diagnostic,
                    }
                });
                return;
            }
            SubscriptionsMsg::ShowAvailability(id) => {
                let Some(sub) = self.subscriptions.iter().find(|s| s.id == id) else {
                    return;
                };
                show_availability_dialog(sub, &self.verdicts, &self.egress_samples);
                return;
            }
            SubscriptionsMsg::EnableAllNodes(id) => {
                runtime_changed = true;
                self.queue_edit(
                    SubEdit::SetNodesEnabled {
                        subscription: id,
                        enabled: true,
                    },
                    &sender,
                );
            }
            SubscriptionsMsg::DisableAllNodes(id) => {
                runtime_changed = true;
                self.queue_edit(
                    SubEdit::SetNodesEnabled {
                        subscription: id,
                        enabled: false,
                    },
                    &sender,
                );
            }
            SubscriptionsMsg::DragDropSubscription(from, to) => {
                let Some((subscription, target)) =
                    drag_targets(&self.subscriptions, from, to, |s| s.id)
                else {
                    return;
                };
                runtime_changed = true;
                let expected_revision = self.rendered_revision;
                self.queue_edit(
                    SubEdit::MoveSubscription {
                        subscription,
                        target,
                        expected_revision,
                    },
                    &sender,
                );
            }
            SubscriptionsMsg::DragDropNode(sub_id, from, to) => {
                let Some(nodes) = self
                    .subscriptions
                    .iter()
                    .find(|s| s.id == sub_id)
                    .map(|s| s.nodes.as_slice())
                else {
                    return;
                };
                let Some((node, target)) = drag_targets(nodes, from, to, |n| n.id) else {
                    return;
                };
                runtime_changed = true;
                let expected_revision = self.rendered_revision;
                self.queue_edit(
                    SubEdit::MoveNode {
                        subscription: sub_id,
                        node,
                        target,
                        expected_revision,
                    },
                    &sender,
                );
            }
            SubscriptionsMsg::SetActiveNode(active) => {
                if self.active_node == active {
                    return;
                }
                self.active_node = active;
            }
            SubscriptionsMsg::SetTunActive(active) => {
                if self.tun_active == active {
                    return;
                }
                self.tun_active = active;
            }
            SubscriptionsMsg::ConnectNode(sub_id, node_id) => {
                let _ = sender.output(SubscriptionsOutput::ConnectNode(sub_id, node_id));
            }
            SubscriptionsMsg::ResetStorage => {
                if self.reset_pending {
                    return;
                }
                self.reset_pending = true;
                self.imports_generation = self.imports_generation.wrapping_add(1);
                self.load_generation = self.load_generation.wrapping_add(1);
                self.write_epoch = self.write_epoch.wrapping_add(1);
                self.writes.clear();
                self.write_in_flight = false;
                self.pending_runtime_change = false;
                self.reload_pending = false;
                self.refreshing.clear();
                if self.onboarding_import.take().is_some() {
                    let _ = sender.output(SubscriptionsOutput::OnboardingImportSettled(Err(
                        "subscriptions were reset".to_string(),
                    )));
                }
                let _ = sender.output(SubscriptionsOutput::WritesSettled { pending: true });
                let bridge = self.bridge.clone();
                sender.oneshot_command(async move {
                    let receipt = bridge.enqueue_reset_subscriptions();
                    let result = match receipt.await {
                        Ok(Ok(_)) => Ok(()),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    SubscriptionsCmdOutput::ResetSaved { result }
                });
                return;
            }
            SubscriptionsMsg::Reload => {
                if self.write_in_flight || !self.writes.is_empty() || self.reset_pending {
                    self.reload_pending = true;
                    return;
                }
                self.reload_from_bridge(&sender);
                return;
            }
            SubscriptionsMsg::SyncSettings {
                auto_update_enabled,
                auto_update_interval_secs,
                backend_type,
                binary_path,
                real_delay_settings,
            } => {
                let _ = (auto_update_enabled, auto_update_interval_secs, binary_path);
                let backend_changed = self.backend_type != backend_type;
                let real_delay_changed = self.real_delay_settings != real_delay_settings;
                self.backend_type = backend_type;
                self.real_delay_settings = real_delay_settings;
                if backend_changed || real_delay_changed {
                    self.testing_latency.clear();
                    self.testing_real_delay.clear();
                    self.testing_availability.clear();
                    self.real_delay_capability = backend_type.default_real_delay_capability();
                    render_hint = RenderHint::Full;
                }
            }
            SubscriptionsMsg::ExpanderToggled(id, expanded) => {
                if expanded {
                    self.expanded_subs.insert(id);
                } else {
                    self.expanded_subs.remove(&id);
                }
                return;
            }
            SubscriptionsMsg::QualProbeUpdate {
                sub_id,
                node_id,
                latency_ms,
                delivery,
            } => {
                let applied = if let Some(sub) =
                    self.subscriptions.iter_mut().find(|s| s.id == sub_id)
                    && let Some(node) = sub.nodes.iter_mut().find(|n| n.id == node_id)
                {
                    node.last_latency_ms = Some(latency_ms);
                    true
                } else {
                    false
                };
                if applied {
                    if let Some(widgets) = self.node_widgets.get(&(sub_id, node_id)) {
                        update_latency_label(&widgets.latency, Some(latency_ms));
                    }
                    delivery.stats().record_probes(1);
                }
                delivery.consume();
                return;
            }
        }

        if runtime_changed {
            self.pending_runtime_change = true;
        }

        match render_hint {
            RenderHint::NodeToggle(sub_id, idx) => {
                if update_node_switch(&self.node_widgets, sub_id, idx, &self.subscriptions) {
                    self.report_active_nodes(&sender);
                    return;
                }
            }
            RenderHint::SubscriptionToggle(id) => {
                if update_subscription_toggle(&self.sub_expanders, id, &self.subscriptions) {
                    self.report_active_nodes(&sender);
                    return;
                }
            }
            RenderHint::SubscriptionRename(id) => {
                if update_subscription_title(&self.sub_expanders, id, &self.subscriptions) {
                    return;
                }
            }
            RenderHint::Full => {}
        }

        self.render_all(&sender);
        self.report_active_nodes(&sender);
    }

    fn update_cmd(
        &mut self,
        msg: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match msg {
            SubscriptionsCmdOutput::AddDone {
                generation,
                onboarding,
                name,
                result,
            } => {
                if generation != self.imports_generation {
                    log::info!("discarding a subscription import that a reset invalidated");
                    return;
                }
                let onboarding_pending = self.onboarding_import == Some(generation);
                if onboarding_pending {
                    self.onboarding_import = None;
                }
                match result {
                    Ok(summary) => {
                        self.load_error = None;
                        let notice = format_refresh_summary(&name, "Imported", &summary);
                        self.reload_from_bridge(&sender);
                        self.pending_runtime_change = true;
                        if onboarding_pending || onboarding {
                            let _ =
                                sender.output(SubscriptionsOutput::OnboardingImportSettled(Ok(())));
                        } else {
                            let _ = sender.output(SubscriptionsOutput::Notice(notice));
                        }
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsPersisted);
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsChanged);
                    }
                    Err(err) => {
                        log::error!("failed to add subscription: {err}");
                        if onboarding_pending || onboarding {
                            let _ = sender
                                .output(SubscriptionsOutput::OnboardingImportSettled(Err(err)));
                        } else {
                            let _ = sender.output(SubscriptionsOutput::Notice(format!(
                                "Subscription import failed: {err}"
                            )));
                        }
                    }
                }
            }
            SubscriptionsCmdOutput::EditSettled {
                epoch,
                edit_label,
                result,
                revision,
            } => {
                if epoch != self.write_epoch {
                    return;
                }
                self.write_in_flight = false;
                let Some(front) = self.writes.pop_front() else {
                    let pending =
                        self.write_in_flight || !self.writes.is_empty() || self.reset_pending;
                    let _ = sender.output(SubscriptionsOutput::WritesSettled { pending });
                    return;
                };
                let runtime = front.runtime_changed();
                match result {
                    Ok(committed) => {
                        let _ = edit_label;
                        if runtime {
                            self.pending_runtime_change = true;
                        }
                        self.adopt_committed((*committed).clone());
                        if let Some(revision) = revision {
                            self.rendered_revision = self.rendered_revision.max(revision);
                        }
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsPersisted);
                    }
                    Err(err) => {
                        log::error!("save subscriptions: {err}");
                        let _ = sender.output(SubscriptionsOutput::Notice(format!(
                            "Failed to save subscriptions: {err}"
                        )));
                        self.reseed_committed();
                    }
                }
                if self.writes.is_empty() {
                    if self.pending_runtime_change {
                        self.pending_runtime_change = false;
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsChanged);
                    }
                    if self.reload_pending {
                        self.reload_pending = false;
                        self.reload_from_bridge(&sender);
                    } else {
                        self.render_all(&sender);
                    }
                    self.report_active_nodes(&sender);
                } else {
                    self.start_next_write(&sender);
                }
                let pending = self.write_in_flight || !self.writes.is_empty() || self.reset_pending;
                let _ = sender.output(SubscriptionsOutput::WritesSettled { pending });
            }
            SubscriptionsCmdOutput::RefreshDone {
                generation,
                id,
                result,
            } => {
                self.refreshing.remove(&id);
                if generation != self.load_generation {
                    log::info!("discarding a subscription refresh that a reset invalidated");
                    return;
                }
                let name = self
                    .subscriptions
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| "unknown".to_string());
                match result {
                    Ok(summary) => {
                        log::info!(
                            "updated subscription {name}: +{} -{} ={}",
                            summary.added,
                            summary.removed,
                            summary.unchanged
                        );
                        self.reload_from_bridge(&sender);
                        self.pending_runtime_change = true;
                        let _ = sender.output(SubscriptionsOutput::Notice(format_refresh_summary(
                            &name, "Updated", &summary,
                        )));
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsPersisted);
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsChanged);
                    }
                    Err(err) => {
                        log::error!("failed to update subscription {name}: {err}");
                        let _ = sender.output(SubscriptionsOutput::Notice(format!(
                            "Failed to update {name}: {err}"
                        )));
                    }
                }
                self.render_all(&sender);
            }
            SubscriptionsCmdOutput::ProbeDone {
                id,
                kind,
                generation,
                result,
                diagnostic,
            } => {
                match kind {
                    ProbeKind::Latency => {
                        self.testing_latency.remove(&id);
                    }
                    ProbeKind::RealDelay => {
                        if self.testing_real_delay.get(&id).copied() == Some(generation) {
                            self.testing_real_delay.remove(&id);
                        } else {
                            return;
                        }
                    }
                    ProbeKind::Availability => {
                        if self.testing_availability.get(&id).copied() == Some(generation) {
                            self.testing_availability.remove(&id);
                        } else {
                            return;
                        }
                    }
                }
                match result {
                    Ok(()) => {
                        self.reload_from_bridge(&sender);
                        if kind == ProbeKind::RealDelay
                            && matches!(self.backend_type, BackendType::Xray | BackendType::V2ray)
                        {
                            let any_delay = self
                                .subscriptions
                                .iter()
                                .find(|s| s.id == id)
                                .is_some_and(|sub| {
                                    sub.nodes.iter().any(|n| n.last_real_delay_ms.is_some())
                                });
                            if any_delay {
                                self.real_delay_capability = RealDelayCapability::Supported;
                            } else if let Some(reason) = diagnostic
                                .as_ref()
                                .filter(|reason| reason.contains("ObservatoryService"))
                            {
                                self.real_delay_capability = RealDelayCapability::Unsupported {
                                    reason: reason.clone(),
                                };
                            }
                        }
                        if kind == ProbeKind::Availability
                            && let Some(sub) = self.subscriptions.iter().find(|s| s.id == id)
                        {
                            show_availability_dialog(sub, &self.verdicts, &self.egress_samples);
                        }
                    }
                    Err(err) => {
                        let _ = sender.output(SubscriptionsOutput::Notice(err));
                    }
                }
                if let Some(diagnostic) = diagnostic {
                    let _ = sender.output(SubscriptionsOutput::Notice(diagnostic));
                }
                self.render_all(&sender);
            }
            SubscriptionsCmdOutput::ResetSaved { result } => {
                self.reset_pending = false;
                match result {
                    Ok(()) => {
                        self.load_error = None;
                        self.pending_runtime_change = false;
                        self.reload_from_bridge(&sender);
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsPersisted);
                        let _ = sender.output(SubscriptionsOutput::SubscriptionsChanged);
                    }
                    Err(err) => {
                        let _ = sender.output(SubscriptionsOutput::Notice(format!(
                            "Failed to reset subscriptions: {err}"
                        )));
                    }
                }
                self.render_all(&sender);
                self.report_active_nodes(&sender);
                let pending = self.write_in_flight || !self.writes.is_empty() || self.reset_pending;
                let _ = sender.output(SubscriptionsOutput::WritesSettled { pending });
            }
        }
    }
}

impl SubscriptionsPage {
    fn next_probe_generation(&mut self) -> u64 {
        self.probe_generation = self.probe_generation.wrapping_add(1);
        self.probe_generation
    }

    fn queue_edit(&mut self, edit: SubEdit, sender: &ComponentSender<Self>) {
        edit.clone().apply(&mut self.subscriptions);
        self.writes.push_back(edit);
        if !self.write_in_flight {
            self.start_next_write(sender);
        }
        let pending = self.write_in_flight || !self.writes.is_empty() || self.reset_pending;
        let _ = sender.output(SubscriptionsOutput::WritesSettled { pending });
    }

    fn start_next_write(&mut self, sender: &ComponentSender<Self>) {
        let Some(edit) = self.writes.front().cloned() else {
            return;
        };
        self.write_in_flight = true;
        let epoch = self.write_epoch;
        let bridge = self.bridge.clone();
        let label = match &edit {
            SubEdit::Rename { .. } => "rename",
            SubEdit::Delete { .. } => "delete",
            _ => "edit",
        };
        sender.oneshot_command(async move {
            let result = write_edit(&bridge, edit).await;
            let revision = bridge
                .subscriptions_view()
                .ok()
                .map(|(revision, _)| revision);
            SubscriptionsCmdOutput::EditSettled {
                epoch,
                edit_label: label,
                result,
                revision,
            }
        });
    }

    fn adopt_committed(&mut self, mut committed: Vec<Subscription>) {
        for edit in &self.writes {
            edit.clone().apply(&mut committed);
        }
        self.apply_snapshot(committed);
    }

    fn apply_snapshot(&mut self, mut committed: Vec<Subscription>) {
        if let Ok((revision, _)) = self.bridge.subscriptions_view() {
            self.rendered_revision = revision;
        }
        let (egress_samples, verdicts) = match self.bridge.latency_snapshot() {
            Ok(snapshot) => hydrate_latency_state(&mut committed, &snapshot),
            Err(_) => (HashMap::new(), HashMap::new()),
        };
        self.subscriptions = committed;
        self.egress_samples = egress_samples;
        self.verdicts = verdicts;
    }

    fn reseed_committed(&mut self) {
        match load_subscriptions(&self.bridge) {
            Ok(committed) => {
                let mut display = committed;
                for edit in &self.writes {
                    edit.clone().apply(&mut display);
                }
                self.apply_snapshot(display);
            }
            Err(err) => {
                self.load_error = Some(format!("Subscriptions are read-only: {err}"));
            }
        }
    }

    fn reload_from_bridge(&mut self, sender: &ComponentSender<Self>) {
        match load_subscriptions(&self.bridge) {
            Ok(mut committed) => {
                for edit in &self.writes {
                    edit.clone().apply(&mut committed);
                }
                self.apply_snapshot(committed);
                self.load_error = None;
            }
            Err(err) => {
                self.load_error = Some(format!("Subscriptions are read-only: {err}"));
            }
        }
        let _ = sender;
    }

    fn start_import(
        &mut self,
        sender: &ComponentSender<Self>,
        name: String,
        source_input: SubscriptionSourceInput,
        onboarding: bool,
    ) {
        let generation = self.imports_generation;
        if onboarding {
            self.onboarding_import = Some(generation);
        }
        let bridge = self.bridge.clone();
        match source_input {
            SubscriptionSourceInput::Url(url) => {
                sender.oneshot_command(async move {
                    let source = SubscriptionSource::Url { url };
                    let result = add_and_refresh(&bridge, name.clone(), source).await;
                    SubscriptionsCmdOutput::AddDone {
                        generation,
                        onboarding,
                        name,
                        result,
                    }
                });
            }
            SubscriptionSourceInput::File(path) => {
                sender.oneshot_command(async move {
                    let source = SubscriptionSource::File { path };
                    let result = add_and_refresh(&bridge, name.clone(), source).await;
                    SubscriptionsCmdOutput::AddDone {
                        generation,
                        onboarding,
                        name,
                        result,
                    }
                });
            }
            SubscriptionSourceInput::Paste(content) => {
                sender.oneshot_command(async move {
                    let result = import_pasted_subscription(&bridge, name.clone(), content).await;
                    SubscriptionsCmdOutput::AddDone {
                        generation,
                        onboarding,
                        name,
                        result,
                    }
                });
            }
        }
    }

    fn render_all(&self, sender: &ComponentSender<Self>) {
        render_list(
            &self.subscriptions,
            &self.list_container,
            sender,
            &mut HashMap::new(),
            &mut HashMap::new(),
            RenderState {
                expanded_subs: &self.expanded_subs,
                testing_latency: &self.testing_latency,
                testing_real_delay: &self.testing_real_delay,
                real_delay_available: self.real_delay_settings.enabled
                    && self.backend_type.supports_real_delay(),
                real_delay_capability: &self.real_delay_capability,
                locked: self.load_error.is_some(),
                active_node: self.active_node,
                tun_active: self.tun_active,
                egress_samples: &self.egress_samples,
                verdicts: &self.verdicts,
                testing_availability: &self.testing_availability,
            },
        );
    }

    fn report_active_nodes(&mut self, sender: &ComponentSender<Self>) {
        let has_active = subscriptions_active(&self.subscriptions);
        if has_active == self.active_nodes_reported {
            return;
        }
        self.active_nodes_reported = has_active;
        let _ = sender.output(SubscriptionsOutput::ActiveNodesChanged);
    }
}

async fn write_edit(
    bridge: &Arc<DaemonBridge>,
    edit: SubEdit,
) -> Result<Arc<Vec<Subscription>>, String> {
    if let SubEdit::Delete { subscription } = &edit {
        let receipt = bridge.subscription_remove(subscription.to_string());
        return match receipt.await {
            Ok(Ok(list)) => Ok(list),
            Ok(Err(err)) => Err(err.to_string()),
            Err(_) => Err("workspace writer stopped".to_string()),
        };
    }
    if let SubEdit::MoveSubscription {
        subscription,
        target,
        expected_revision,
    } = &edit
    {
        let receipt = bridge.subscriptions_move(
            subscription.to_string(),
            target.to_string(),
            *expected_revision,
        );
        return match receipt.await {
            Ok(Ok(list)) => Ok(list),
            Ok(Err(err)) => Err(err.to_string()),
            Err(_) => Err("workspace writer stopped".to_string()),
        };
    }
    if let SubEdit::MoveNode {
        subscription,
        node,
        target,
        expected_revision,
    } = &edit
    {
        let receipt = bridge.subscription_node_move(
            subscription.to_string(),
            node.to_string(),
            target.to_string(),
            *expected_revision,
        );
        return match receipt.await {
            Ok(Ok(list)) => Ok(list),
            Ok(Err(err)) => Err(err.to_string()),
            Err(_) => Err("workspace writer stopped".to_string()),
        };
    }
    let (expected, committed) = bridge.subscriptions_view().map_err(|err| err.to_string())?;
    let target_id = edit
        .target()
        .ok_or_else(|| "unknown subscription".to_string())?;
    let mut next = (*committed).clone();
    edit.apply(&mut next);
    let Some(updated) = next.into_iter().find(|s| s.id == target_id) else {
        return Ok(committed);
    };
    let receipt = bridge.subscription_update(updated, expected);
    match receipt.await {
        Ok(Ok(list)) => Ok(list),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("workspace writer stopped".to_string()),
    }
}

async fn add_and_refresh(
    bridge: &Arc<DaemonBridge>,
    name: String,
    source: SubscriptionSource,
) -> Result<SubscriptionRefreshResult, String> {
    let receipt = bridge.subscription_add(name, source);
    let id = match receipt.await {
        Ok(Ok(result)) => result.id,
        Ok(Err(err)) => return Err(err.to_string()),
        Err(_) => return Err("workspace writer stopped".to_string()),
    };
    let refresh = bridge.subscription_refresh(id.clone());
    match refresh.await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(err)) => {
            let _ = bridge.subscription_remove(id.clone()).await;
            Err(err.to_string())
        }
        Err(_) => Err("workspace writer stopped".to_string()),
    }
}

async fn import_pasted_subscription(
    bridge: &Arc<DaemonBridge>,
    name: String,
    content: String,
) -> Result<SubscriptionRefreshResult, String> {
    let receipt = bridge.subscription_import(name, content);
    match receipt.await {
        Ok(Ok(result)) => Ok(SubscriptionRefreshResult {
            revision: result.revision,
            node_count: result.node_count,
            added: result.node_count,
            removed: 0,
            unchanged: 0,
        }),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("workspace writer stopped".to_string()),
    }
}

fn node_refs(sub: &Subscription) -> Vec<ConnectionNodeRef> {
    sub.nodes
        .iter()
        .map(|node| ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: node.id,
        })
        .collect()
}

fn move_item<T>(items: &mut Vec<T>, source: Uuid, target: Uuid, id: impl Fn(&T) -> Uuid) {
    let Some(from) = items.iter().position(|item| id(item) == source) else {
        return;
    };
    let Some(to) = items.iter().position(|item| id(item) == target) else {
        return;
    };
    if from == to {
        return;
    }
    let item = items.remove(from);
    items.insert(to, item);
}

fn drag_targets<T>(
    items: &[T],
    from: usize,
    to: usize,
    id: impl Fn(&T) -> Uuid,
) -> Option<(Uuid, Uuid)> {
    if from >= items.len() || to >= items.len() || from == to {
        return None;
    }
    let source = id(&items[from]);
    let target = id(&items[to]);
    Some((source, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_subscription() -> Subscription {
        Subscription::new_from_url("Seed", "https://example.com/seed")
    }

    #[test]
    fn public_url_policy_rejects_private_literals_and_local_names() {
        for url in [
            "http://127.0.0.1:8080/sub",
            "http://169.254.169.254/latest/meta-data/",
            "https://[::1]/sub",
            "https://[::ffff:10.0.0.1]/sub",
            "https://localhost/sub",
            "ftp://example.com/sub",
            "not a url",
        ] {
            assert!(!subscription_url_is_public(url), "{url}");
        }
        assert!(subscription_url_is_public("https://example.com/sub"));
        assert!(subscription_url_is_public("http://example.com:8080/sub"));
    }

    #[test]
    fn rename_edit_changes_only_the_name() {
        let sub = sample_subscription();
        let id = sub.id;
        let mut subs = vec![sub];
        SubEdit::Rename {
            subscription: id,
            name: "Renamed".into(),
        }
        .apply(&mut subs);
        assert_eq!(subs[0].name, "Renamed");
        assert_eq!(
            subs[0].source,
            SubscriptionSource::Url {
                url: "https://example.com/seed".into(),
            }
        );
    }

    #[test]
    fn node_reorder_moves_the_selected_node_to_its_target() {
        let mut sub = sample_subscription();
        let a = v2ray_rs_core::models::SubscriptionNode::new(
            v2ray_rs_core::models::ProxyNode::Shadowsocks(
                v2ray_rs_core::models::ShadowsocksConfig {
                    address: "a.example.com".into(),
                    port: 8388,
                    method: "aes-256-gcm".into(),
                    password: "secret".into(),
                    remark: Some("a".into()),
                },
            ),
        );
        let b = v2ray_rs_core::models::SubscriptionNode::new(
            v2ray_rs_core::models::ProxyNode::Shadowsocks(
                v2ray_rs_core::models::ShadowsocksConfig {
                    address: "b.example.com".into(),
                    port: 8388,
                    method: "aes-256-gcm".into(),
                    password: "secret".into(),
                    remark: Some("b".into()),
                },
            ),
        );
        sub.nodes = vec![a.clone(), b.clone()];
        let sub_id = sub.id;
        let mut subs = vec![sub];
        SubEdit::MoveNode {
            subscription: sub_id,
            node: a.id,
            target: b.id,
            expected_revision: 0,
        }
        .apply(&mut subs);
        assert_eq!(
            subs[0].nodes.iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![b.id, a.id]
        );
        SubEdit::MoveNode {
            subscription: sub_id,
            node: b.id,
            target: a.id,
            expected_revision: 0,
        }
        .apply(&mut subs);
        assert_eq!(
            subs[0].nodes.iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![a.id, b.id]
        );
    }

    #[test]
    fn subscription_reorder_moves_the_selected_subscription_to_its_target() {
        let first = sample_subscription();
        let second = sample_subscription();
        let first_id = first.id;
        let second_id = second.id;
        let mut subs = vec![first, second];
        let (source, target) = drag_targets(&subs, 0, 1, |s| s.id).unwrap();
        assert_eq!((source, target), (first_id, second_id));
        SubEdit::MoveSubscription {
            subscription: source,
            target,
            expected_revision: 0,
        }
        .apply(&mut subs);
        assert_eq!(
            subs.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![second_id, first_id]
        );
    }

    #[test]
    fn redact_uri_removes_credentials_and_paths() {
        assert_eq!(
            redact_uri("vless://user-secret@example.com:443/?key=1"),
            "vless://example.com:443"
        );
        assert_eq!(redact_uri("garbage"), "unrecognized entry");
    }
}
