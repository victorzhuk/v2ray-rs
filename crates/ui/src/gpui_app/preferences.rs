//! Interactive GPUI Preferences modal covering all 6 configuration sections:
//! System, Network, Routing, DNS, TUN, and Anti-DPI.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::{ActiveTheme, ThemeMode};
use gpui_kit::component::{Disableable, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;
use v2ray_rs_core::backend::install_guidance;
use v2ray_rs_core::config::effective_dns::effective_dns;
use v2ray_rs_core::models::{
    AUTO_SPLIT_DOMESTIC_TAG, AUTO_SPLIT_REMOTE_TAG, AppSettings, AutoResolveStrategy,
    BackendLogLevel, BackendType, ConnectionNodeRef, DnsConfig, DnsHijackMode, DnsProtocol,
    DnsRule, DnsRuleMatch, DnsServerConfig, DnsStrategy, DnsValidationError, Language, ManualNode,
    RoutingRule, RoutingRuleSet, RuleAction, RuleMatch, Subscription, ThemePreference, TunStack,
    builtin_dns_presets, builtin_presets, validate_dns_rule_match,
};

use crate::gpui_app::shell::{
    DnsEditKey, DnsEditKind, DnsEditTarget, ModalView, PreferencesSection, ShellView,
};
use crate::gpui_app::theme;
use crate::gpui_app::workflows::{
    DnsDetourChoice, PreferencesWorkflow, dns_detour_choice, dns_detour_note, dns_port_display,
    dns_server_rule_reference_count, dns_strategy_family_note, parse_dns_port,
    remove_dns_host_exact, remove_dns_rule, remove_dns_server, upsert_dns_host, upsert_dns_rule,
    upsert_dns_server,
};
use crate::i18n::tr;

const PRIVATE_DNS_WARNING: &str = "Queries to this private address go through the proxy and reach the proxy server's network, not yours. Set Detour to 'direct' if this resolver is on your network.";

fn add_antidpi_domain(domains: &mut Vec<String>, raw: &str) -> Result<(), String> {
    let mut candidate = domains.clone();
    candidate.push(raw.to_string());
    *domains = v2ray_rs_core::models::normalize_inline_domains(&candidate)?;
    Ok(())
}

fn dns_validation_message(err: DnsValidationError) -> String {
    let prefix = match &err {
        DnsValidationError::InvalidClientSubnet(_) => "DNS: Client Subnet: ",
        DnsValidationError::InvalidFakeIpCidr { .. } => "DNS: FakeIP range: ",
        _ => "DNS: ",
    };
    format!("{prefix}{err}")
}

#[derive(Debug, PartialEq, Eq)]
enum RealDelayError {
    InvalidUrl,
    TimeoutTooShort,
}

fn apply_real_delay(
    settings: &AppSettings,
    url: &str,
    timeout: u32,
) -> Result<AppSettings, RealDelayError> {
    if timeout < 500 {
        return Err(RealDelayError::TimeoutTooShort);
    }
    if AppSettings::validate_real_delay_url(url).is_err() {
        return Err(RealDelayError::InvalidUrl);
    }
    let mut next = settings.clone();
    next.real_delay.test_url = url.to_string();
    next.real_delay.timeout_ms = timeout;
    Ok(next)
}

fn validate_changed_servers(next: &DnsConfig) -> Result<(), DnsValidationError> {
    DnsConfig {
        enabled: next.enabled,
        servers: next.servers.clone(),
        ..DnsConfig::default()
    }
    .validate()
}

fn validate_changed_hosts(next: &DnsConfig) -> Result<(), DnsValidationError> {
    DnsConfig {
        hosts: next.hosts.clone(),
        ..DnsConfig::default()
    }
    .validate()
}

fn validate_changed_fakeip(next: &DnsConfig) -> Result<(), DnsValidationError> {
    if !next.fakeip.enabled {
        return Ok(());
    }
    DnsConfig {
        fakeip: next.fakeip.clone(),
        ..DnsConfig::default()
    }
    .validate()
}

fn dns_change_is_valid(saved: &AppSettings, next: &AppSettings) -> Result<(), String> {
    if saved.dns == next.dns {
        return Ok(());
    }
    let saved = &saved.dns;
    let next = &next.dns;
    let servers_changed = next.servers != saved.servers;
    let rules_changed = next.rules != saved.rules;
    let enabled_changed = next.enabled != saved.enabled;

    if (servers_changed || enabled_changed) && next.enabled && next.servers.is_empty() {
        return Err(dns_validation_message(DnsValidationError::NoServers));
    }
    if servers_changed {
        validate_changed_servers(next).map_err(dns_validation_message)?;
    }
    if servers_changed || rules_changed {
        for rule in &next.rules {
            if !next
                .servers
                .iter()
                .any(|server| server.tag == rule.server_tag)
            {
                return Err(dns_validation_message(
                    DnsValidationError::InvalidRuleServerTag(rule.server_tag.clone()),
                ));
            }
        }
    }
    if rules_changed {
        for rule in &next.rules {
            validate_dns_rule_match(&rule.match_condition).map_err(|err| {
                dns_validation_message(DnsValidationError::InvalidRuleMatch(err.to_string()))
            })?;
        }
    }
    if next.client_subnet != saved.client_subnet
        && let Some(subnet) = &next.client_subnet
        && subnet.parse::<std::net::IpAddr>().is_err()
    {
        return Err(dns_validation_message(
            DnsValidationError::InvalidClientSubnet(subnet.clone()),
        ));
    }
    if next.hosts != saved.hosts {
        validate_changed_hosts(next).map_err(dns_validation_message)?;
    }
    if next.fakeip != saved.fakeip {
        validate_changed_fakeip(next).map_err(dns_validation_message)?;
    }
    Ok(())
}

fn collect_enabled_node_addresses(
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
) -> Vec<String> {
    let mut addresses = Vec::new();
    for subscription in subscriptions.iter().filter(|sub| sub.enabled) {
        for node in subscription.nodes.iter().filter(|node| node.enabled) {
            addresses.push(node.node.address().to_string());
        }
    }
    for manual in manual_nodes.iter().filter(|node| node.enabled) {
        addresses.push(manual.node.address().to_string());
    }
    addresses
}

fn dns_profile_subscription_names(subscriptions: &[Subscription]) -> Vec<String> {
    subscriptions
        .iter()
        .filter(|sub| {
            sub.enabled
                && sub.use_imported_profile
                && sub
                    .imported_profile
                    .as_ref()
                    .is_some_and(|profile| profile.dns.is_some())
        })
        .map(|sub| sub.name.clone())
        .collect()
}

pub(crate) fn format_dns_protocol(protocol: DnsProtocol) -> &'static str {
    match protocol {
        DnsProtocol::Udp => "UDP",
        DnsProtocol::Tcp => "TCP",
        DnsProtocol::Doh => "DoH",
        DnsProtocol::Dot => "DoT",
        DnsProtocol::Doq => "DoQ",
        DnsProtocol::H3 => "H3",
    }
}

pub(crate) fn dns_server_notes(
    server: &DnsServerConfig,
    backend: BackendType,
    tun_enabled: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(fallback) = server.protocol.fallback_protocol_for_backend(backend) {
        notes.push(format!(
            "Downgraded to {} on {}",
            format_dns_protocol(fallback),
            backend
        ));
    }
    if server.resolves_via_proxy_private(backend, tun_enabled) {
        notes.push(PRIVATE_DNS_WARNING.to_string());
    }
    notes
}

pub(crate) fn dns_provider_apply_line(name: &str) -> String {
    format!("Apply provider \"{name}\"? This replaces your DNS servers.")
}

pub(crate) fn fakeip_visible(backend: BackendType) -> bool {
    matches!(backend, BackendType::SingBox)
}

pub(crate) fn dns_primary_rows(
    settings: &AppSettings,
    routing: &RoutingRuleSet,
) -> [(String, Option<String>); 2] {
    let _ = routing;
    let backend = settings.backend.backend_type;
    let tun_enabled = settings.tun.enabled;
    let find = |tag: &str| settings.dns.servers.iter().find(|server| server.tag == tag);
    let remote = find(AUTO_SPLIT_REMOTE_TAG)
        .map(|server| dns_primary_row_subtitle(server, backend, tun_enabled));
    let domestic = find(AUTO_SPLIT_DOMESTIC_TAG)
        .map(|server| dns_primary_row_subtitle(server, backend, tun_enabled));
    [
        ("Remote".to_string(), remote),
        ("Domestic".to_string(), domestic),
    ]
}

fn dns_primary_row_subtitle(
    server: &DnsServerConfig,
    backend: BackendType,
    tun_enabled: bool,
) -> String {
    let mut subtitle = format!(
        "{}://{}:{}",
        format_dns_protocol(server.protocol).to_lowercase(),
        server.address,
        server
            .port
            .unwrap_or_else(|| server.protocol.default_port())
    );
    if let Some(fallback) = server.protocol.fallback_protocol_for_backend(backend) {
        subtitle.push_str(&format!(
            "\nDowngraded to {} on {}",
            format_dns_protocol(fallback),
            backend
        ));
    }
    if server.resolves_via_proxy_private(backend, tun_enabled) {
        subtitle.push('\n');
        subtitle.push_str(PRIVATE_DNS_WARNING);
    }
    subtitle
}

fn dns_primary_row_missing_note(tag: &str, use_custom_rules: bool) -> &'static str {
    if use_custom_rules {
        "Not configured - set up in Advanced"
    } else if tag == AUTO_SPLIT_REMOTE_TAG {
        "Not configured - routing-derived DNS rules for proxied domains are skipped"
    } else {
        "Not configured - routing-derived DNS rules for direct traffic are skipped"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleMatchKind {
    Domain,
    DomainKeyword,
    DomainFull,
    GeoSite,
    GeoIp,
    IpCidr,
    Protocol,
    Port,
    Network,
}

impl RuleMatchKind {
    pub const ALL: [Self; 9] = [
        Self::Domain,
        Self::DomainKeyword,
        Self::DomainFull,
        Self::GeoSite,
        Self::GeoIp,
        Self::IpCidr,
        Self::Protocol,
        Self::Port,
        Self::Network,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Domain => "Domain",
            Self::DomainKeyword => "Keyword",
            Self::DomainFull => "Full Domain",
            Self::GeoSite => "GeoSite",
            Self::GeoIp => "GeoIP",
            Self::IpCidr => "IP CIDR",
            Self::Protocol => "Protocol",
            Self::Port => "Port",
            Self::Network => "Network",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsRuleMatchKind {
    DomainSuffix,
    DomainKeyword,
    DomainFull,
    GeoSite,
}

impl DnsRuleMatchKind {
    pub const ALL: [Self; 4] = [
        Self::DomainSuffix,
        Self::DomainKeyword,
        Self::DomainFull,
        Self::GeoSite,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DomainSuffix => "Suffix",
            Self::DomainKeyword => "Keyword",
            Self::DomainFull => "Full",
            Self::GeoSite => "GeoSite",
        }
    }
}

pub(crate) const KEY_SCROLL_HOME: f32 = f32::MIN;
pub(crate) const KEY_SCROLL_END: f32 = f32::MAX;

pub(crate) fn reveal_delta(
    viewport_top: f32,
    viewport_bottom: f32,
    child_top: f32,
    child_bottom: f32,
) -> f32 {
    if child_top < viewport_top {
        child_top - viewport_top
    } else if child_bottom > viewport_bottom {
        child_bottom - viewport_bottom
    } else {
        0.0
    }
}

pub(crate) fn key_scroll_delta(key: &str, viewport_height: f32) -> Option<f32> {
    match key {
        "pagedown" | "page_down" => Some(0.9 * viewport_height),
        "pageup" | "page_up" => Some(-0.9 * viewport_height),
        "down" => Some(40.0),
        "up" => Some(-40.0),
        "home" => Some(KEY_SCROLL_HOME),
        "end" => Some(KEY_SCROLL_END),
        _ => None,
    }
}

type FocusRegion = (FocusHandle, Bounds<Pixels>);

pub(crate) struct PrefFocusState {
    pub(crate) handles: RefCell<HashMap<String, FocusHandle>>,
    pub(crate) registry: Rc<RefCell<HashMap<String, FocusRegion>>>,
    pub(crate) scroll: Entity<ScrollHandle>,
    pub(crate) pending_reveal: Cell<bool>,
}

impl Global for PrefFocusState {}

struct RoutingPrefsState {
    workflow: PreferencesWorkflow,
    save_error: Option<String>,
}

impl Global for RoutingPrefsState {}

#[derive(Default)]
struct DnsRuleEditorUi {
    server_menu_open: bool,
}

impl Global for DnsRuleEditorUi {}

struct DnsRuleDraftWatch;

impl Global for DnsRuleDraftWatch {}

const DNS_RULES_LIST_FOCUS_KEY: &str = "dns-rules-list";

fn dns_rule_match_from_kind(kind: DnsRuleMatchKind, value: String) -> DnsRuleMatch {
    match kind {
        DnsRuleMatchKind::DomainSuffix => DnsRuleMatch::DomainSuffix { suffix: value },
        DnsRuleMatchKind::DomainKeyword => DnsRuleMatch::DomainKeyword { keyword: value },
        DnsRuleMatchKind::DomainFull => DnsRuleMatch::DomainFull { domain: value },
        DnsRuleMatchKind::GeoSite => DnsRuleMatch::GeoSite { category: value },
    }
}

fn dns_rule_focus_key(rule: &DnsRule) -> String {
    format!(
        "dns-rule-focus:{}:{}",
        rule.server_tag,
        format_dns_rule_match(&rule.match_condition)
    )
}

fn focus_dns_rule_return(
    view: &mut ShellView,
    return_focus: Option<&str>,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) {
    let Some(key) = return_focus else {
        view.focus_dns_return(Some(DNS_RULES_LIST_FOCUS_KEY), window, cx);
        return;
    };
    if key.starts_with("dns-rule-focus:") {
        let exists = view
            .state
            .desktop
            .settings
            .dns
            .rules
            .iter()
            .any(|rule| dns_rule_focus_key(rule) == key);
        let target = if exists {
            key
        } else {
            DNS_RULES_LIST_FOCUS_KEY
        };
        view.focus_dns_return(Some(target), window, cx);
        return;
    }
    view.focus_dns_return(Some(key), window, cx);
}

fn routing_focus_id(key: &str) -> Option<(bool, u128)> {
    if let Some(rest) = key.strip_prefix("routing:rule:") {
        let id = rest.split(':').next()?;
        return id.parse::<u128>().ok().map(|id| (true, id));
    }
    if let Some(rest) = key.strip_prefix("routing:rule-") {
        let (_, id_part) = rest.split_once(':')?;
        let id = id_part.split(':').next()?;
        return id.parse::<u128>().ok().map(|id| (true, id));
    }
    for prefix in [
        "routing:run:",
        "routing:run-up:",
        "routing:run-down:",
        "routing:group-remove:",
    ] {
        if let Some(rest) = key.strip_prefix(prefix) {
            let id = rest.split(':').next()?;
            return id.parse::<u128>().ok().map(|id| (false, id));
        }
    }
    None
}

fn prune_routing_focus(
    cx: &mut Context<ShellView>,
    rule_ids: &HashSet<Uuid>,
    run_ids: &HashSet<Uuid>,
) {
    let state = cx.global::<PrefFocusState>();
    let is_valid = |key: &str| match routing_focus_id(key) {
        Some((true, id)) => rule_ids.contains(&Uuid::from_u128(id)),
        Some((false, id)) => run_ids.contains(&Uuid::from_u128(id)),
        None => true,
    };
    state.handles.borrow_mut().retain(|key, _| is_valid(key));
    let mut registry = state.registry.borrow_mut();
    registry.retain(|key, _| is_valid(key) && !key.starts_with("routing:"));
}

thread_local! {
    static ACTIVE_ROUTING_SAVE_REQUEST: Cell<Option<(u64, RoutingRuleSet)>> =
        const { Cell::new(None) };
}

pub(crate) struct RoutingSaveCompletion {
    pub(crate) error: Option<String>,
    pub(crate) cleared_error: Option<String>,
}

fn set_routing_save_request(request: (u64, RoutingRuleSet)) {
    ACTIVE_ROUTING_SAVE_REQUEST.with(|slot| slot.set(Some(request)));
}

pub(crate) fn take_routing_save_request() -> Option<(u64, RoutingRuleSet)> {
    ACTIVE_ROUTING_SAVE_REQUEST.with(|slot| slot.take())
}

pub(crate) fn complete_routing_save(
    cx: &mut App,
    revision: u64,
    result: Result<(), String>,
) -> RoutingSaveCompletion {
    if !cx.has_global::<RoutingPrefsState>() {
        return RoutingSaveCompletion {
            error: result.err(),
            cleared_error: None,
        };
    }
    let state = cx.global_mut::<RoutingPrefsState>();
    let outcome = state.workflow.on_routing_saved(revision, result);
    let cleared_error = if outcome.error.is_none() {
        state.save_error.take()
    } else {
        state.save_error = outcome.error.clone();
        None
    };
    RoutingSaveCompletion {
        error: outcome.error,
        cleared_error,
    }
}

pub(crate) fn invalidate_routing_saves(cx: &mut App, routing: &RoutingRuleSet) {
    if !cx.has_global::<RoutingPrefsState>() {
        return;
    }
    let state = cx.global_mut::<RoutingPrefsState>();
    state.save_error = None;
    let workflow = &mut state.workflow;
    workflow.routing = routing.clone();
    workflow.committed_routing = routing.clone();
    workflow.pending_routing_saves.clear();
    workflow.routing_clear_pending = None;
    workflow.routing_revision = workflow.routing_revision.wrapping_add(1);
}

fn save_routing_rules(view: &mut ShellView, cx: &mut Context<ShellView>) {
    if !view.state.mutations_enabled() {
        view.state.preferences_error = Some(tr("Daemon unavailable; changes are disabled"));
        cx.notify();
        return;
    }
    sync_routing_prefs(cx, &view.state.routing_rules);
    let (revision, snapshot) = cx
        .global_mut::<RoutingPrefsState>()
        .workflow
        .begin_routing_save(view.state.routing_rules.clone());
    set_routing_save_request((revision, snapshot));
    (view.callbacks.on_save_routing_rules)(&mut view.state);
}

#[derive(Clone)]
enum RoutingDragKind {
    Row { row: Uuid, run: Vec<Uuid> },
    Run { source: Vec<Uuid> },
}

#[derive(Clone)]
struct RoutingDragPayload {
    kind: RoutingDragKind,
    revision: u64,
}

struct RoutingDragPreview {
    label: SharedString,
}

impl Render for RoutingDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_sm()
            .shadow_md()
            .child(Label::new(self.label.clone()))
    }
}

fn sync_routing_prefs(cx: &mut App, routing: &RoutingRuleSet) {
    if !cx.has_global::<RoutingPrefsState>() {
        cx.set_global(RoutingPrefsState {
            workflow: PreferencesWorkflow::open(AppSettings::default(), routing.clone(), 0),
            save_error: None,
        });
        return;
    }
    let changed = cx.global::<RoutingPrefsState>().workflow.routing != *routing;
    if changed {
        cx.global_mut::<RoutingPrefsState>()
            .workflow
            .sync_routing_rules(routing.clone());
    }
}

fn invalidate_routing_confirmation(cx: &mut App) {
    if !cx.has_global::<RoutingPrefsState>() {
        return;
    }
    let pending = cx
        .global::<RoutingPrefsState>()
        .workflow
        .routing_clear_pending
        .is_some();
    if pending {
        cx.global_mut::<RoutingPrefsState>()
            .workflow
            .invalidate_routing_confirmation();
    }
}

fn pref_focus_handle(key: &str, cx: &Context<ShellView>) -> FocusHandle {
    let state = cx.global::<PrefFocusState>();
    if let Some(handle) = state.handles.borrow().get(key) {
        return handle.clone();
    }
    let handle = cx.focus_handle();
    state
        .handles
        .borrow_mut()
        .insert(key.to_string(), handle.clone());
    handle
}

fn tracked_focus_region(key: String, child: impl IntoElement, cx: &Context<ShellView>) -> Div {
    let handle = pref_focus_handle(&key, cx);
    let tracked = handle.clone();
    div()
        .track_focus(&handle)
        .tab_stop(false)
        .on_children_prepainted(move |bounds, window, cx| {
            let Some(bounds) = bounds.first().copied() else {
                return;
            };
            cx.global::<PrefFocusState>()
                .registry
                .borrow_mut()
                .insert(key.clone(), (tracked.clone(), bounds));
            if !tracked.contains_focused(window, cx) {
                return;
            }
            let state = cx.global::<PrefFocusState>();
            if state.pending_reveal.replace(true) {
                return;
            }
            window.on_next_frame(|window, cx| {
                cx.global::<PrefFocusState>().pending_reveal.set(false);
                let best = {
                    let state = cx.global::<PrefFocusState>();
                    let registry = state.registry.borrow();
                    registry
                        .values()
                        .filter(|(handle, _)| handle.contains_focused(window, cx))
                        .map(|(_, bounds)| *bounds)
                        .min_by(|a, b| {
                            let area_a = a.size.width.as_f32() * a.size.height.as_f32();
                            let area_b = b.size.width.as_f32() * b.size.height.as_f32();
                            area_a.total_cmp(&area_b)
                        })
                };
                let Some(bounds) = best else {
                    return;
                };
                let scroll_handle = cx.global::<PrefFocusState>().scroll.read(cx).clone();
                let viewport = scroll_handle.bounds();
                let delta = reveal_delta(
                    viewport.top().as_f32(),
                    viewport.bottom().as_f32(),
                    bounds.top().as_f32(),
                    bounds.bottom().as_f32(),
                );
                if delta == 0.0 {
                    return;
                }
                let current = scroll_handle.offset();
                let max = scroll_handle.max_offset();
                let y = (current.y.as_f32() - delta).clamp(-max.y.as_f32(), 0.0);
                scroll_handle.set_offset(point(current.x, px(y)));
                window.refresh();
            });
        })
        .child(child)
}

pub(crate) fn render_preferences_modal(
    view: &mut ShellView,
    section: PreferencesSection,
    modal_focus: &FocusHandle,
    return_focus: &FocusHandle,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    if section != PreferencesSection::Routing {
        invalidate_routing_confirmation(cx);
    }
    let bg = cx.theme().background;
    let sidebar_bg = cx.theme().secondary.opacity(0.45);
    let border = cx.theme().border;
    let danger_bg = cx.theme().danger.opacity(0.14);
    let success_bg = cx.theme().success.opacity(0.14);
    let return_focus = return_focus.clone();
    let scroll_handle = view.pref_scroll.read(cx).clone();
    let key_scroll = scroll_handle.clone();

    let mut nav = v_flex()
        .id("preferences-sidebar")
        .flex_none()
        .w(px(200.))
        .h_full()
        .min_h_0()
        .overflow_y_scrollbar()
        .bg(sidebar_bg)
        .p_3()
        .gap_1()
        .border_r_1()
        .border_color(border);

    for page in PreferencesSection::ALL {
        nav = nav.child(
            Button::new(("pref-nav", page as usize))
                .w_full()
                .justify_start()
                .when(page == section, |b| b.primary())
                .when(page != section, |b| b.ghost())
                .icon(page.icon())
                .label(page.label())
                .on_click(cx.listener(move |this, _, window, cx| {
                    invalidate_routing_confirmation(cx);
                    this.inputs
                        .sync_from_settings(&this.state.desktop.settings, window, cx);
                    this.discard_dns_draft(window, cx);
                    this.state.preferences_error = None;
                    this.state.preferences_feedback = None;
                    this.state.modal = ModalView::Preferences(page);
                    cx.notify();
                })),
        );
    }

    let page_body: AnyElement = match section {
        PreferencesSection::System => render_system_page(view, cx).into_any_element(),
        PreferencesSection::Network => render_network_page(view, cx).into_any_element(),
        PreferencesSection::Routing => render_routing_page(view, cx).into_any_element(),
        PreferencesSection::Dns => render_dns_page(view, cx).into_any_element(),
        PreferencesSection::Tun => render_tun_page(view, cx).into_any_element(),
        PreferencesSection::AntiDpi => render_antidpi_page(view, cx).into_any_element(),
    };

    v_flex()
        .id("preferences-modal")
        .track_focus(modal_focus)
        .on_key_down(move |event, window, cx| {
            let key = event.keystroke.key.as_str();
            if key == "escape" {
                invalidate_routing_confirmation(cx);
                return;
            }
            if matches!(key, "up" | "down" | "home" | "end") && window.has_focused_input(cx) {
                return;
            }
            let viewport_height = key_scroll.bounds().size.height.as_f32();
            let Some(delta) = key_scroll_delta(key, viewport_height) else {
                return;
            };
            let current = key_scroll.offset();
            let max = key_scroll.max_offset();
            let new_y = if delta == KEY_SCROLL_HOME {
                px(0.0)
            } else if delta == KEY_SCROLL_END {
                -max.y
            } else {
                px((current.y.as_f32() - delta).clamp(-max.y.as_f32(), 0.0))
            };
            if new_y != current.y {
                key_scroll.set_offset(point(current.x, new_y));
                window.refresh();
            }
            cx.stop_propagation();
        })
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .bg(bg)
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .px_4()
                .py_2()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(border)
                .child(Label::new(tr("Preferences")).font_semibold())
                .child(
                    Button::new("preferences-close")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .label(tr("Close"))
                        .accessibility_label(tr("Close"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            invalidate_routing_confirmation(cx);
                            this.close_modal(window, cx);
                            return_focus.focus(window, cx);
                            cx.notify();
                        })),
                ),
        )
        .when_some(view.state.preferences_error.clone(), |col, err| {
            col.child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .px_4()
                    .py_2()
                    .bg(danger_bg)
                    .border_b_1()
                    .border_color(border)
                    .child(Label::new(err).text_sm()),
            )
        })
        .when_some(view.state.preferences_feedback.clone(), |col, msg| {
            col.child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .px_4()
                    .py_2()
                    .bg(success_bg)
                    .border_b_1()
                    .border_color(border)
                    .child(Label::new(msg).text_sm()),
            )
        })
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(nav)
                .child(
                    v_flex()
                        .id("preferences-page-scroll")
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .h_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll_handle)
                        .p_6()
                        .gap_5()
                        .child(page_body),
                ),
        )
        .into_any_element()
}

fn section_card(title: String, subtitle: Option<String>, cx: &Context<ShellView>) -> Div {
    section_card_with_action(title, subtitle, None, cx)
}

fn section_card_with_action(
    title: String,
    subtitle: Option<String>,
    action: Option<AnyElement>,
    cx: &Context<ShellView>,
) -> Div {
    let border = cx.theme().border;
    let card_bg = cx.theme().secondary.opacity(0.35);
    let muted = cx.theme().muted_foreground;

    v_flex()
        .w_full()
        .min_w_0()
        .p_4()
        .gap_3()
        .rounded_lg()
        .bg(card_bg)
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(Label::new(title).font_semibold())
                        .when_some(subtitle, |col, sub| {
                            col.child(Label::new(sub).text_xs().text_color(muted))
                        }),
                )
                .when_some(action, |row, action| {
                    row.child(div().flex_none().child(action))
                }),
        )
}

fn setting_row(
    title: impl Into<SharedString>,
    description: Option<&str>,
    control: impl IntoElement,
    cx: &Context<ShellView>,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let title = title.into();
    let key = format!("setting:{title}:{description:?}");
    h_flex()
        .w_full()
        .min_w_0()
        .gap_4()
        .items_center()
        .justify_between()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(Label::new(title).text_sm())
                .when_some(description, |col, desc| {
                    col.child(Label::new(desc.to_string()).text_xs().text_color(muted))
                }),
        )
        .child(tracked_focus_region(key, div().flex_none().child(control), cx).flex_none())
}

fn stacked_setting_row(
    title: impl Into<SharedString>,
    description: Option<&str>,
    control: impl IntoElement,
    cx: &Context<ShellView>,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let title = title.into();
    let key = format!("stacked:{title}:{description:?}");
    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(2.))
                .child(Label::new(title).text_sm())
                .when_some(description, |col, desc| {
                    col.child(Label::new(desc.to_string()).text_xs().text_color(muted))
                }),
        )
        .child(
            tracked_focus_region(
                key,
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(control),
                cx,
            )
            .w_full()
            .min_w_0(),
        )
}

pub(crate) fn compact_backend_version(raw: &str) -> String {
    for token in raw.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        if token.is_empty() {
            continue;
        }
        let candidate = token.strip_prefix('v').unwrap_or(token);
        let segments: Vec<&str> = candidate.split('.').collect();
        if !(2..=3).contains(&segments.len()) {
            continue;
        }
        if segments
            .iter()
            .all(|segment| !segment.is_empty() && segment.chars().all(|c| c.is_ascii_digit()))
        {
            return candidate.to_string();
        }
    }
    String::new()
}

pub(crate) fn connection_log_state(backend: BackendType, enabled: bool) -> (bool, &'static str) {
    match backend {
        BackendType::SingBox => (
            enabled,
            "sing-box writes connection lines at the info and debug levels",
        ),
        _ => (
            enabled,
            "Log per-connection routing decisions in xray/v2ray",
        ),
    }
}

pub(crate) fn format_dns_scopes(list: &str) -> String {
    list.replace(',', ", ")
}

fn render_system_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let muted = cx.theme().muted_foreground;
    let theme_mode = settings.appearance.theme_mode;
    let light_themes = theme::registered_theme_choices(ThemeMode::Light, cx);
    let dark_themes = theme::registered_theme_choices(ThemeMode::Dark, cx);
    let active_light = settings
        .appearance
        .light_theme
        .clone()
        .unwrap_or_else(|| "Default Light".to_string());
    let active_dark = settings
        .appearance
        .dark_theme
        .clone()
        .unwrap_or_else(|| "Default Dark".to_string());
    let border = cx.theme().border;
    let theme_errors = theme::theme_load_errors(cx);
    let themes_dir_path = PathBuf::from(&view.state.themes_dir_display);
    let language = settings.language;
    let selected_backend = settings.backend.backend_type;
    let log_level = settings.logging.backend_level;
    let sub_interval = settings.subscription_update_interval_secs;
    let geo_interval = settings.geodata_update_interval_secs;
    let conn_log_disabled = selected_backend == BackendType::SingBox;
    let (conn_log_enabled, conn_log_note) =
        connection_log_state(selected_backend, settings.logging.connection_log);

    let selected_detected = view
        .state
        .detected_backends
        .iter()
        .find(|b| b.backend_type == selected_backend);
    let install_hint = if selected_detected.is_none() {
        Some(install_guidance(selected_backend).to_string())
    } else {
        None
    };

    v_flex()
        .w_full()
        .gap_4()
        // Appearance & Theming
        .child(
            section_card(
                tr("Appearance & Theme"),
                Some(format!(
                    "{}: {}",
                    tr("Custom themes directory (Zed/GPUI JSON)"),
                    view.state.themes_dir_display
                )),
                cx,
            )
            .child(setting_row(
                tr("Color Scheme"),
                Some("Follow desktop portal preference or pin Light / Dark"),
                h_flex()
                    .gap_1()
                    .children(ThemePreference::ALL.into_iter().map(|pref| {
                        let label = match pref {
                            ThemePreference::System => tr("System"),
                            ThemePreference::Light => tr("Light"),
                            ThemePreference::Dark => tr("Dark"),
                        };
                        Button::new(("pref-theme-mode", pref as usize))
                            .small()
                            .when(pref == theme_mode, |b| b.primary())
                            .when(pref != theme_mode, |b| b.ghost())
                            .disabled(!view.state.mutations_enabled())
                            .label(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut next = this.state.desktop.settings.clone();
                                next.appearance.theme_mode = pref;
                                this.commit_settings(next, window, cx);
                            }))
                    })),
                cx,
            ))
            .when(!light_themes.is_empty(), |card| {
                card.child(stacked_setting_row(
                    tr("Light Theme"),
                    Some("Used in Light mode and when System reports a light desktop"),
                    h_flex().w_full().min_w_0().gap_1().flex_wrap().children(
                        light_themes.into_iter().enumerate().map(|(idx, choice)| {
                            let selected = active_light == choice.name;
                            let name_for_cb = choice.name.clone();
                            Button::new(("pref-light-theme", idx))
                                .xsmall()
                                .when(selected, |b| b.primary())
                                .when(!selected, |b| b.ghost())
                                .disabled(!view.state.mutations_enabled())
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.background)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.secondary)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div().size(px(10.)).rounded_full().bg(choice.primary),
                                        )
                                        .child(Label::new(choice.name).text_xs()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.appearance.light_theme = Some(name_for_cb.clone());
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
            })
            .when(!dark_themes.is_empty(), |card| {
                card.child(stacked_setting_row(
                    tr("Dark Theme"),
                    Some("Used in Dark mode and when System reports a dark desktop"),
                    h_flex().w_full().min_w_0().gap_1().flex_wrap().children(
                        dark_themes.into_iter().enumerate().map(|(idx, choice)| {
                            let selected = active_dark == choice.name;
                            let name_for_cb = choice.name.clone();
                            Button::new(("pref-dark-theme", idx))
                                .xsmall()
                                .when(selected, |b| b.primary())
                                .when(!selected, |b| b.ghost())
                                .disabled(!view.state.mutations_enabled())
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.background)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.secondary)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div().size(px(10.)).rounded_full().bg(choice.primary),
                                        )
                                        .child(Label::new(choice.name).text_xs()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.appearance.dark_theme = Some(name_for_cb.clone());
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
            })
            .child(setting_row(
                tr("Custom Theme Files"),
                Some("Drop Zed/GPUI JSON theme files here for instant hot-reload"),
                Button::new("pref-open-themes-dir")
                    .ghost()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label(tr("Open Themes Folder"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match theme::open_user_themes_dir(&themes_dir_path) {
                            Ok(()) => {
                                this.state.preferences_error = None;
                                this.state.preferences_feedback = Some(format!(
                                    "{}: {}",
                                    tr("Opened themes directory"),
                                    themes_dir_path.display()
                                ));
                            }
                            Err(err) => {
                                this.state.preferences_error = Some(err);
                            }
                        }
                        cx.notify();
                    })),
                cx,
            ))
            .when(!theme_errors.is_empty(), |card| {
                card.child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .pt_2()
                        .children(theme_errors.into_iter().map(|(file, msg)| {
                            Label::new(format!("{file}: {msg}"))
                                .text_xs()
                                .text_color(cx.theme().danger)
                        })),
                )
            }),
        )
        // Language & Backend
        .child(
            section_card(tr("Backend & Language"), None, cx)
                .child(setting_row(
                    tr("Language"),
                    Some("Restart app to reload all translated strings"),
                    h_flex().gap_1().children(
                        [
                            (Language::English, "English"),
                            (Language::Russian, "Русский"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (lang, label))| {
                            Button::new(("pref-lang", idx))
                                .small()
                                .when(lang == language, |b| b.primary())
                                .when(lang != language, |b| b.ghost())
                                .disabled(!view.state.mutations_enabled())
                                .label(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.language = lang;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Proxy Backend"),
                    None,
                    h_flex().w_full().min_w_0().gap_1().flex_wrap().children(
                        [
                            (BackendType::Xray, "Xray"),
                            (BackendType::SingBox, "sing-box"),
                            (BackendType::V2ray, "V2Ray"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (bt, label))| {
                            let version = view
                                .state
                                .detected_backends
                                .iter()
                                .find(|b| b.backend_type == bt)
                                .and_then(|b| b.version.as_deref())
                                .map(compact_backend_version)
                                .filter(|version| !version.is_empty());
                            let caption = match version {
                                Some(version) => format!("{label} {version}"),
                                None => label.to_string(),
                            };
                            Button::new(("pref-backend", idx))
                                .small()
                                .when(bt == selected_backend, |b| b.primary())
                                .when(bt != selected_backend, |b| b.ghost())
                                .disabled(!view.state.mutations_enabled())
                                .label(caption)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.backend.backend_type = bt;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .when_some(selected_detected, |card, detected| {
                    let version = detected
                        .version
                        .clone()
                        .unwrap_or_else(|| tr("unknown version"));
                    card.child(
                        div().w_full().min_w_0().child(
                            Label::new(format!(
                                "{} {version} — {}",
                                tr("Detected:"),
                                detected.binary_path.display()
                            ))
                            .text_xs()
                            .text_color(muted),
                        ),
                    )
                })
                .when_some(install_hint, |card, hint| {
                    card.child(
                        div().w_full().min_w_0().child(
                            Label::new(format!("{}: {hint}", tr("Backend not found on PATH")))
                                .text_xs()
                                .text_color(muted),
                        ),
                    )
                })
                .child(stacked_setting_row(
                    tr("Custom Binary Path"),
                    Some("Override PATH detection for the selected backend"),
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .w(px(280.))
                                .child(Input::new(&view.inputs.custom_binary_path)),
                        )
                        .child(
                            Button::new("pref-apply-binary-path")
                                .small()
                                .disabled(!view.state.mutations_enabled())
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let raw = this
                                        .inputs
                                        .custom_binary_path
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let mut next = this.state.desktop.settings.clone();
                                    next.backend.binary_path = if raw.is_empty() {
                                        None
                                    } else {
                                        Some(PathBuf::from(raw))
                                    };
                                    this.state.preferences_feedback = Some(tr("Binary path saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Config Output Directory"),
                    Some("Optional directory where generated backend JSON files are written"),
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .w(px(280.))
                                .child(Input::new(&view.inputs.config_output_dir)),
                        )
                        .child(
                            Button::new("pref-apply-config-dir")
                                .small()
                                .disabled(!view.state.mutations_enabled())
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let raw = this
                                        .inputs
                                        .config_output_dir
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let mut next = this.state.desktop.settings.clone();
                                    next.backend.config_output_dir = if raw.is_empty() {
                                        None
                                    } else {
                                        Some(PathBuf::from(raw))
                                    };
                                    this.state.preferences_feedback =
                                        Some(tr("Config output directory saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
        // Desktop & Auto-update
        .child(
            section_card(tr("Desktop & Updates"), None, cx)
                .child(setting_row(
                    tr("Minimize to Tray"),
                    Some("Closing the window hides it when a StatusNotifier tray host is active"),
                    Switch::new("pref-minimize-tray")
                        .checked(settings.minimize_to_tray)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.minimize_to_tray = !next.minimize_to_tray;
                            this.state.lifecycle.minimize_to_tray = next.minimize_to_tray;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Desktop Notifications"),
                    Some("Notify on connect, disconnect, and error state transitions"),
                    Switch::new("pref-notifications")
                        .checked(settings.notifications_enabled)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.notifications_enabled = !next.notifications_enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Auto-update Subscriptions"),
                    None,
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .children(
                            [
                                (3600_u64, "1h"),
                                (21600, "6h"),
                                (43200, "12h"),
                                (86400, "24h"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (secs, lbl))| {
                                Button::new(("pref-sub-interval", idx))
                                    .xsmall()
                                    .when(sub_interval == secs, |b| b.primary())
                                    .when(sub_interval != secs, |b| b.ghost())
                                    .disabled(!view.state.mutations_enabled())
                                    .label(lbl)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        next.subscription_update_interval_secs = secs;
                                        this.commit_settings(next, window, cx);
                                    }))
                            }),
                        )
                        .child(
                            Switch::new("pref-auto-update-subs")
                                .checked(settings.auto_update_subscriptions)
                                .disabled(!view.state.mutations_enabled())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.auto_update_subscriptions =
                                        !next.auto_update_subscriptions;
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Auto-update Geodata"),
                    None,
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .children(
                            [(86400_u64, "24h"), (604800, "7d"), (2592000, "30d")]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (secs, lbl))| {
                                    Button::new(("pref-geo-interval", idx))
                                        .xsmall()
                                        .when(geo_interval == secs, |b| b.primary())
                                        .when(geo_interval != secs, |b| b.ghost())
                                        .disabled(!view.state.mutations_enabled())
                                        .label(lbl)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let mut next = this.state.desktop.settings.clone();
                                            next.geodata_update_interval_secs = secs;
                                            this.commit_settings(next, window, cx);
                                        }))
                                }),
                        )
                        .child(
                            Switch::new("pref-auto-update-geo")
                                .checked(settings.auto_update_geodata)
                                .disabled(!view.state.mutations_enabled())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.auto_update_geodata = !next.auto_update_geodata;
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
        // Logging & Maintenance
        .child(
            section_card(tr("Logging & Maintenance"), None, cx)
                .child(stacked_setting_row(
                    tr("Backend Log Level"),
                    None,
                    h_flex().w_full().min_w_0().flex_wrap().gap_1().children(
                        BackendLogLevel::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(idx, lvl)| {
                                Button::new(("pref-log-level", idx))
                                    .small()
                                    .when(lvl == log_level, |b| b.primary())
                                    .when(lvl != log_level, |b| b.ghost())
                                    .disabled(!view.state.mutations_enabled())
                                    .label(lvl.as_str())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        next.logging.backend_level = lvl;
                                        this.commit_settings(next, window, cx);
                                    }))
                            }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    tr("Connection Access Log"),
                    Some(conn_log_note),
                    Switch::new("pref-conn-log")
                        .checked(conn_log_enabled)
                        .disabled(conn_log_disabled || !view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.logging.connection_log = !next.logging.connection_log;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Reset Settings"),
                    Some("Restore default settings.toml (keeps subscriptions and routing rules)"),
                    Button::new("pref-reset-defaults")
                        .danger()
                        .small()
                        .disabled(!view.state.mutations_enabled())
                        .label(tr("Reset to Defaults"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !this.state.mutations_enabled() {
                                return;
                            }
                            let fresh = AppSettings {
                                onboarding_complete: true,
                                ..Default::default()
                            };
                            this.inputs.sync_from_settings(&fresh, window, cx);
                            this.state.preferences_feedback =
                                Some(tr("Settings reset to defaults"));
                            this.commit_settings(fresh, window, cx);
                        })),
                    cx,
                )),
        )
}

fn render_network_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let strategy = settings.auto_resolve_strategy;

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("Local Proxy Listeners"), None, cx)
                .child(setting_row(
                    tr("Listen Address"),
                    Some("IPv4/IPv6 literal (e.g. 127.0.0.1 or 0.0.0.0)"),
                    div()
                        .w(px(200.))
                        .child(Input::new(&view.inputs.listen_address)),
                    cx,
                ))
                .child(setting_row(
                    tr("SOCKS5 Port"),
                    None,
                    div().w(px(140.)).child(Input::new(&view.inputs.socks_port)),
                    cx,
                ))
                .child(setting_row(
                    tr("HTTP Port"),
                    None,
                    div().w(px(140.)).child(Input::new(&view.inputs.http_port)),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Idle Timeout / Keepalive / WS Heartbeat (s)"),
                    Some("Seconds; 0 disables WS heartbeat"),
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .child(Input::new(&view.inputs.idle_timeout).w_full().min_w_0())
                        .child(Input::new(&view.inputs.tcp_keepalive).w_full().min_w_0())
                        .child(Input::new(&view.inputs.ws_heartbeat).w_full().min_w_0()),
                    cx,
                ))
                .child(
                    h_flex().w_full().justify_end().child(tracked_focus_region(
                        "net:apply".to_string(),
                        Button::new("pref-apply-network")
                            .primary()
                            .small()
                            .disabled(!view.state.mutations_enabled())
                            .label(tr("Apply Network Settings"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let listen = this
                                    .inputs
                                    .listen_address
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                if let Err(err) = AppSettings::validate_listen_address(&listen) {
                                    this.state.preferences_error = Some(err.to_string());
                                    this.state.preferences_feedback = None;
                                    cx.notify();
                                    return;
                                }
                                let Ok(socks) = this
                                    .inputs
                                    .socks_port
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u16>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("SOCKS port must be 1..=65535"));
                                    cx.notify();
                                    return;
                                };
                                let Ok(http) =
                                    this.inputs.http_port.read(cx).value().trim().parse::<u16>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("HTTP port must be 1..=65535"));
                                    cx.notify();
                                    return;
                                };
                                if socks == 0 || http == 0 || socks == http {
                                    this.state.preferences_error = Some(tr(
                                        "SOCKS and HTTP ports must be non-zero and distinct",
                                    ));
                                    cx.notify();
                                    return;
                                }
                                let Ok(idle) = this
                                    .inputs
                                    .idle_timeout
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u32>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("Idle timeout must be a valid integer"));
                                    cx.notify();
                                    return;
                                };
                                let Ok(keepalive) = this
                                    .inputs
                                    .tcp_keepalive
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u32>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("TCP keepalive must be a valid integer"));
                                    cx.notify();
                                    return;
                                };
                                let Ok(ws_hb) = this
                                    .inputs
                                    .ws_heartbeat
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u32>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("WS heartbeat must be a valid integer"));
                                    cx.notify();
                                    return;
                                };

                                let mut next = this.state.desktop.settings.clone();
                                next.listen_address = listen;
                                next.socks_port = socks;
                                next.http_port = http;
                                next.idle_timeout_secs = idle;
                                next.tcp_keepalive_secs = keepalive;
                                next.ws_heartbeat_secs = ws_hb;
                                if let Err(err) = next.validate_tcp_keepalive() {
                                    this.state.preferences_error = Some(err.to_string());
                                    cx.notify();
                                    return;
                                }
                                this.state.preferences_error = None;
                                this.state.preferences_feedback =
                                    Some(tr("Network settings saved"));
                                this.commit_settings(next, window, cx);
                            })),
                        cx,
                    )),
                ),
        )
        .child(
            section_card(tr("Node Selection & Health"), None, cx)
                .child(stacked_setting_row(
                    tr("Auto-Resolve Strategy"),
                    None,
                    h_flex().w_full().min_w_0().flex_wrap().gap_1().children(
                        [
                            (AutoResolveStrategy::ListOrder, "List Order"),
                            (AutoResolveStrategy::LowestLatency, "Lowest Latency"),
                            (AutoResolveStrategy::Random, "Random"),
                            (AutoResolveStrategy::LastSuccessful, "Last Successful"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (st, label))| {
                            Button::new(("pref-resolve-strategy", idx))
                                .xsmall()
                                .when(st == strategy, |b| b.primary())
                                .when(st != strategy, |b| b.ghost())
                                .disabled(!view.state.mutations_enabled())
                                .label(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.auto_resolve_strategy = st;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    tr("Connection Health Check"),
                    Some("Periodically probe proxy liveness while connected"),
                    Switch::new("pref-health-enabled")
                        .checked(settings.health_check.enabled)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.health_check.enabled = !next.health_check.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Automatic Failover"),
                    Some("Switch to the next candidate node when health checks fail"),
                    Switch::new("pref-health-failover")
                        .checked(settings.health_check.failover)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.health_check.failover = !next.health_check.failover;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        )
        .child(
            section_card(tr("Real Delay Probe"), None, cx)
                .child(setting_row(
                    tr("Enable Real Delay"),
                    Some("Measure end-to-end HTTP delay through an ephemeral backend"),
                    Switch::new("pref-real-delay-enabled")
                        .checked(settings.real_delay.enabled)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.real_delay.enabled = !next.real_delay.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Prefer Real Delay for Lowest Latency"),
                    None,
                    Switch::new("pref-real-delay-lowest")
                        .checked(settings.real_delay.use_for_lowest_latency)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.real_delay.use_for_lowest_latency =
                                !next.real_delay.use_for_lowest_latency;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Test URL & Timeout (ms)"),
                    None,
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .child(Input::new(&view.inputs.real_delay_url).w_full().min_w_0())
                        .child(
                            Input::new(&view.inputs.real_delay_timeout)
                                .w_full()
                                .min_w_0(),
                        )
                        .child(
                            Button::new("pref-apply-real-delay")
                                .small()
                                .disabled(!view.state.mutations_enabled())
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let url = this
                                        .inputs
                                        .real_delay_url
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let Ok(timeout) = this
                                        .inputs
                                        .real_delay_timeout
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .parse::<u32>()
                                    else {
                                        this.state.preferences_error =
                                            Some(tr("Timeout must be a positive integer (ms)"));
                                        cx.notify();
                                        return;
                                    };
                                    let next = match apply_real_delay(
                                        &this.state.desktop.settings,
                                        &url,
                                        timeout,
                                    ) {
                                        Ok(next) => next,
                                        Err(RealDelayError::InvalidUrl) => {
                                            this.state.preferences_error = Some(tr(
                                                "Test URL must be an http:// or https:// URL",
                                            ));
                                            cx.notify();
                                            return;
                                        }
                                        Err(RealDelayError::TimeoutTooShort) => {
                                            this.state.preferences_error =
                                                Some(tr("Timeout must be at least 500 ms"));
                                            cx.notify();
                                            return;
                                        }
                                    };
                                    this.state.preferences_error = None;
                                    this.state.preferences_feedback =
                                        Some(tr("Real Delay settings saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
}

fn render_routing_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    sync_routing_prefs(cx, &view.state.routing_rules);
    let online = view.state.mutations_enabled();
    let border = cx.theme().border;
    let accent = cx.theme().primary;
    let muted = cx.theme().muted_foreground;
    let dragging = cx.has_active_drag();
    let match_kind = view.state.add_rule_match_kind;
    let action_kind = view.state.add_rule_action;
    let rules = view.state.routing_rules.rules();
    let rule_count = rules.len();
    let runs = view.state.routing_rules.runs();
    let rule_by_id: HashMap<Uuid, &RoutingRule> =
        rules.iter().map(|rule| (rule.id, rule)).collect();
    {
        let valid_rule_ids: HashSet<Uuid> = rule_by_id.keys().copied().collect();
        let valid_run_ids: HashSet<Uuid> =
            runs.iter().filter_map(|run| run.first().copied()).collect();
        prune_routing_focus(cx, &valid_rule_ids, &valid_run_ids);
    }
    let (routing_revision, clear_pending) = {
        let state = cx.global::<RoutingPrefsState>();
        (
            state.workflow.routing_revision,
            state.workflow.routing_clear_pending,
        )
    };
    let clear_bound_revision = routing_revision;
    let clear_action: AnyElement = if clear_pending == Some(routing_revision) && rule_count > 0 {
        h_flex()
            .gap_1()
            .items_center()
            .child(tracked_focus_region(
                "routing:clear-confirm".to_string(),
                Button::new("routing-clear-confirm")
                    .danger()
                    .small()
                    .disabled(!online)
                    .label(tr("Confirm Clear All"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.state.mutations_enabled() {
                            return;
                        }
                        sync_routing_prefs(cx, &this.state.routing_rules);
                        let result = cx
                            .global_mut::<RoutingPrefsState>()
                            .workflow
                            .confirm_clear_routing_rules(clear_bound_revision);
                        if result.is_ok() {
                            let routing = cx.global::<RoutingPrefsState>().workflow.routing.clone();
                            this.state.routing_rules = routing;
                            this.state.preferences_feedback = Some(tr("Routing rules cleared"));
                            save_routing_rules(this, cx);
                            cx.notify();
                        }
                    })),
                cx,
            ))
            .child(tracked_focus_region(
                "routing:clear-cancel".to_string(),
                Button::new("routing-clear-cancel")
                    .ghost()
                    .small()
                    .label(tr("Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this;
                        cx.global_mut::<RoutingPrefsState>()
                            .workflow
                            .cancel_clear_routing_rules();
                        cx.notify();
                    })),
                cx,
            ))
            .into_any_element()
    } else {
        tracked_focus_region(
            "routing:clear-all".to_string(),
            Button::new("routing-clear-all")
                .danger()
                .small()
                .disabled(rule_count == 0 || !online)
                .label(tr("Clear All"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.state.mutations_enabled() {
                        return;
                    }
                    sync_routing_prefs(cx, &this.state.routing_rules);
                    let begun = cx
                        .global_mut::<RoutingPrefsState>()
                        .workflow
                        .begin_clear_routing_rules();
                    if begun.is_some() {
                        cx.notify();
                    }
                })),
            cx,
        )
        .into_any_element()
    };
    let detour_targets: Vec<(Option<ConnectionNodeRef>, String)> = {
        let mut list = vec![(None, tr("Default"))];
        for manual in &view.state.manual_nodes {
            if manual.enabled {
                let label = manual.node.remark().unwrap_or("Manual Node").to_string();
                list.push((
                    Some(ConnectionNodeRef::Manual { node_id: manual.id }),
                    label,
                ));
            }
        }
        for sub in &view.state.subscriptions {
            if !sub.enabled {
                continue;
            }
            for node in &sub.nodes {
                if node.enabled {
                    let label = node.node.remark().unwrap_or("Node");
                    list.push((
                        Some(ConnectionNodeRef::Subscription {
                            subscription_id: sub.id,
                            node_id: node.id,
                        }),
                        format!("{} / {}", sub.name, label),
                    ));
                }
            }
        }
        list
    };

    let mut rules_card = section_card_with_action(
        format!("{} ({})", tr("Routing Rules"), rule_count),
        Some(tr("Rules are evaluated top-to-bottom; first match wins.")),
        Some(clear_action),
        cx,
    );

    if rules.is_empty() {
        rules_card = rules_card.child(
            Label::new(tr(
                "No routing rules configured. Apply a preset or add a rule above.",
            ))
            .text_sm()
            .text_color(muted),
        );
    } else {
        for (run_idx, run_ids) in runs.iter().enumerate() {
            let first_id = run_ids[0];
            let group = rule_by_id
                .get(&first_id)
                .and_then(|rule| rule.group.clone());
            let header_label = group
                .clone()
                .map(SharedString::from)
                .unwrap_or_else(|| SharedString::from(tr("Custom Rules")));
            let header_focus_key = format!("routing:run:{}", first_id.as_u128());
            let header_drag = RoutingDragPayload {
                kind: RoutingDragKind::Run {
                    source: run_ids.clone(),
                },
                revision: routing_revision,
            };
            let header_preview_label =
                SharedString::from(format!("{} ({})", header_label, run_ids.len()));
            let drop_target_run = run_ids.clone();
            let header_drop_focus = header_focus_key.clone();
            let header = h_flex()
                .id(("routing-run-header", first_id.as_u128() as u64))
                .w_full()
                .min_w_0()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if dragging { accent } else { border })
                .items_center()
                .justify_between()
                .gap_2()
                .on_drop(
                    cx.listener(move |this, drag: &RoutingDragPayload, window, cx| {
                        if !this.state.mutations_enabled() {
                            return;
                        }
                        let RoutingDragKind::Run { source } = &drag.kind else {
                            return;
                        };
                        let source = source.clone();
                        let target = drop_target_run.clone();
                        sync_routing_prefs(cx, &this.state.routing_rules);
                        let before = {
                            let runs = this.state.routing_rules.runs();
                            let source_idx = runs.iter().position(|run| *run == source);
                            let target_idx = runs.iter().position(|run| *run == target);
                            match (source_idx, target_idx) {
                                (Some(source_idx), Some(target_idx)) => source_idx > target_idx,
                                _ => true,
                            }
                        };
                        let result = cx
                            .global_mut::<RoutingPrefsState>()
                            .workflow
                            .move_routing_run(&source, &target, before, drag.revision);
                        if result.is_ok() {
                            let routing = cx.global::<RoutingPrefsState>().workflow.routing.clone();
                            this.state.routing_rules = routing;
                            save_routing_rules(this, cx);
                            pref_focus_handle(&header_drop_focus, cx).focus(window, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .items_center()
                        .child(tracked_focus_region(
                            header_focus_key.clone(),
                            div()
                                .id(("routing-run-grip", first_id.as_u128() as u64))
                                .cursor_move()
                                .child(Label::new("⋮⋮").text_sm())
                                .on_drag(header_drag, move |_, _, _, cx| {
                                    let label = header_preview_label.clone();
                                    cx.new(|_| RoutingDragPreview { label })
                                }),
                            cx,
                        ))
                        .child(Label::new(header_label.clone()).font_semibold())
                        .when_some(group.clone(), |row, group_name| {
                            let total = view.state.routing_rules.group_rule_count(&group_name);
                            row.child(tracked_focus_region(
                                format!("routing:group-remove:{}", first_id.as_u128()),
                                Button::new(("routing-group-remove", first_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .disabled(!online)
                                    .label(format!("{} ({})", tr("Remove"), total))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        sync_routing_prefs(cx, &this.state.routing_rules);
                                        let removed = cx
                                            .global_mut::<RoutingPrefsState>()
                                            .workflow
                                            .remove_routing_group(&group_name);
                                        if removed > 0 {
                                            let routing = cx
                                                .global::<RoutingPrefsState>()
                                                .workflow
                                                .routing
                                                .clone();
                                            this.state.routing_rules = routing;
                                            this.state.preferences_feedback = Some(format!(
                                                "{}: {group_name}",
                                                tr("Removed preset rules")
                                            ));
                                            save_routing_rules(this, cx);
                                            cx.notify();
                                        }
                                    })),
                                cx,
                            ))
                        }),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .items_center()
                        .child({
                            let source = run_ids.clone();
                            let target = run_idx.checked_sub(1).map(|idx| runs[idx].clone());
                            let focus_key = format!("routing:run-up:{}", first_id.as_u128());
                            let button_focus_key = format!("{focus_key}:button");
                            let moved_first_id = source.first().copied();
                            let source_group = rule_by_id
                                .get(&first_id)
                                .and_then(|rule| rule.group.clone());
                            let target_group = target
                                .as_ref()
                                .and_then(|target| target.first())
                                .and_then(|id| rule_by_id.get(id))
                                .and_then(|rule| rule.group.clone());
                            let merges = target.is_some() && source_group == target_group;
                            tracked_focus_region(
                                focus_key.clone(),
                                Button::new(("routing-run-up", first_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .track_focus(&pref_focus_handle(&button_focus_key, cx))
                                    .disabled(target.is_none() || !online)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        let Some(target) = target.as_ref() else {
                                            return;
                                        };
                                        sync_routing_prefs(cx, &this.state.routing_rules);
                                        let revision = cx
                                            .global::<RoutingPrefsState>()
                                            .workflow
                                            .routing_revision;
                                        let result = cx
                                            .global_mut::<RoutingPrefsState>()
                                            .workflow
                                            .move_routing_run(&source, target, true, revision);
                                        if result.is_ok() {
                                            let routing = cx
                                                .global::<RoutingPrefsState>()
                                                .workflow
                                                .routing
                                                .clone();
                                            this.state.routing_rules = routing;
                                            save_routing_rules(this, cx);
                                            if merges && let Some(id) = moved_first_id {
                                                pref_focus_handle(
                                                    &format!("routing:rule:{}", id.as_u128()),
                                                    cx,
                                                )
                                                .focus(window, cx);
                                            } else {
                                                pref_focus_handle(&button_focus_key, cx)
                                                    .focus(window, cx);
                                            }
                                            cx.notify();
                                        }
                                    })),
                                cx,
                            )
                        })
                        .child({
                            let source = run_ids.clone();
                            let target = runs.get(run_idx + 1).cloned();
                            let focus_key = format!("routing:run-down:{}", first_id.as_u128());
                            let button_focus_key = format!("{focus_key}:button");
                            let moved_first_id = source.first().copied();
                            let source_group = rule_by_id
                                .get(&first_id)
                                .and_then(|rule| rule.group.clone());
                            let target_group = target
                                .as_ref()
                                .and_then(|target| target.first())
                                .and_then(|id| rule_by_id.get(id))
                                .and_then(|rule| rule.group.clone());
                            let merges = target.is_some() && source_group == target_group;
                            tracked_focus_region(
                                focus_key.clone(),
                                Button::new(("routing-run-down", first_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowDown)
                                    .track_focus(&pref_focus_handle(&button_focus_key, cx))
                                    .disabled(target.is_none() || !online)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        let Some(target) = target.as_ref() else {
                                            return;
                                        };
                                        sync_routing_prefs(cx, &this.state.routing_rules);
                                        let revision = cx
                                            .global::<RoutingPrefsState>()
                                            .workflow
                                            .routing_revision;
                                        let result = cx
                                            .global_mut::<RoutingPrefsState>()
                                            .workflow
                                            .move_routing_run(&source, target, false, revision);
                                        if result.is_ok() {
                                            let routing = cx
                                                .global::<RoutingPrefsState>()
                                                .workflow
                                                .routing
                                                .clone();
                                            this.state.routing_rules = routing;
                                            save_routing_rules(this, cx);
                                            if merges && let Some(id) = moved_first_id {
                                                pref_focus_handle(
                                                    &format!("routing:rule:{}", id.as_u128()),
                                                    cx,
                                                )
                                                .focus(window, cx);
                                            } else {
                                                pref_focus_handle(&button_focus_key, cx)
                                                    .focus(window, cx);
                                            }
                                            cx.notify();
                                        }
                                    })),
                                cx,
                            )
                        }),
                );
            rules_card = rules_card.child(header);
            for (pos_in_run, rule_id) in run_ids.iter().enumerate() {
                let Some(rule) = rule_by_id.get(rule_id).copied() else {
                    continue;
                };
                let rule_id = *rule_id;
                let match_desc = format_rule_match(&rule.match_condition);
                let action_label = match rule.action {
                    RuleAction::Proxy => "Proxy",
                    RuleAction::Direct => "Direct",
                    RuleAction::Block => "Block",
                };
                let is_proxy_rule = rule.action == RuleAction::Proxy;
                let via_label = detour_targets
                    .iter()
                    .find(|(target, _)| *target == rule.via_node)
                    .map(|(_, lbl)| lbl.clone())
                    .unwrap_or_else(|| {
                        if rule.via_node.is_some() {
                            tr("Missing node")
                        } else {
                            tr("Default")
                        }
                    });
                let next_via = {
                    let pos = detour_targets
                        .iter()
                        .position(|(target, _)| *target == rule.via_node);
                    let next_idx = match pos {
                        Some(i) => (i + 1) % detour_targets.len(),
                        None => 0,
                    };
                    detour_targets[next_idx].0
                };
                let row_focus_key = format!("routing:rule:{}", rule_id.as_u128());
                let row_drag = RoutingDragPayload {
                    kind: RoutingDragKind::Row {
                        row: rule_id,
                        run: run_ids.clone(),
                    },
                    revision: routing_revision,
                };
                let row_preview_label = SharedString::from(match_desc.clone());
                let row_drop_focus = row_focus_key.clone();
                rules_card = rules_card.child(
                    h_flex()
                        .id(("routing-rule-row", rule_id.as_u128() as u64))
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(if dragging { accent } else { border })
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_drop(
                            cx.listener(move |this, drag: &RoutingDragPayload, window, cx| {
                                if !this.state.mutations_enabled() {
                                    return;
                                }
                                let RoutingDragKind::Row { row, run } = &drag.kind else {
                                    return;
                                };
                                let row = *row;
                                let run = run.clone();
                                let target = rule_id;
                                sync_routing_prefs(cx, &this.state.routing_rules);
                                let before = {
                                    let rules = this.state.routing_rules.rules();
                                    let row_pos = rules.iter().position(|rule| rule.id == row);
                                    let target_pos =
                                        rules.iter().position(|rule| rule.id == target);
                                    match (row_pos, target_pos) {
                                        (Some(row_pos), Some(target_pos)) => row_pos > target_pos,
                                        _ => true,
                                    }
                                };
                                let result = cx
                                    .global_mut::<RoutingPrefsState>()
                                    .workflow
                                    .move_routing_row(row, &run, target, before, drag.revision);
                                if result.is_ok() {
                                    let routing =
                                        cx.global::<RoutingPrefsState>().workflow.routing.clone();
                                    this.state.routing_rules = routing;
                                    save_routing_rules(this, cx);
                                    pref_focus_handle(&row_drop_focus, cx).focus(window, cx);
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .flex_wrap()
                                .child(tracked_focus_region(
                                    row_focus_key,
                                    div()
                                        .id(("routing-rule-grip", rule_id.as_u128() as u64))
                                        .cursor_move()
                                        .child(Label::new("⋮⋮").text_sm())
                                        .on_drag(row_drag, move |_, _, _, cx| {
                                            let label = row_preview_label.clone();
                                            cx.new(|_| RoutingDragPreview { label })
                                        }),
                                    cx,
                                ))
                                .child(tracked_focus_region(
                                    format!("routing:rule-action-cycle:{}", rule_id.as_u128()),
                                    Button::new(("rule-action-cycle", rule_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .disabled(!online)
                                        .label(action_label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.state.mutations_enabled() {
                                                return;
                                            }
                                            if let Some(r) = this
                                                .state
                                                .routing_rules
                                                .rules_mut()
                                                .iter_mut()
                                                .find(|r| r.id == rule_id)
                                            {
                                                r.action = match r.action {
                                                    RuleAction::Proxy => RuleAction::Direct,
                                                    RuleAction::Direct => RuleAction::Block,
                                                    RuleAction::Block => RuleAction::Proxy,
                                                };
                                                if r.action != RuleAction::Proxy {
                                                    r.via_node = None;
                                                }
                                                save_routing_rules(this, cx);
                                                cx.notify();
                                            }
                                        })),
                                    cx,
                                ))
                                .when(is_proxy_rule && detour_targets.len() > 1, |row| {
                                    row.child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(tracked_focus_region(
                                                format!(
                                                    "routing:rule-via-cycle:{}",
                                                    rule_id.as_u128()
                                                ),
                                                Button::new((
                                                    "rule-via-cycle",
                                                    rule_id.as_u128() as u64,
                                                ))
                                                .ghost()
                                                .xsmall()
                                                .flex_none()
                                                .disabled(!online)
                                                .label(tr("Set Detour"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.state.mutations_enabled() {
                                                        return;
                                                    }
                                                    if let Some(r) = this
                                                        .state
                                                        .routing_rules
                                                        .rules_mut()
                                                        .iter_mut()
                                                        .find(|r| r.id == rule_id)
                                                    {
                                                        r.via_node = next_via;
                                                        save_routing_rules(this, cx);
                                                        cx.notify();
                                                    }
                                                })),
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(SharedString::from(via_label)),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(Label::new(match_desc).text_sm()),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_1()
                                .items_center()
                                .child({
                                    let row = rule_id;
                                    let run = run_ids.clone();
                                    let target = pos_in_run.checked_sub(1).map(|idx| run_ids[idx]);
                                    let focus_key =
                                        format!("routing:rule-up:{}", rule_id.as_u128());
                                    let button_focus_key = format!("{focus_key}:button");
                                    tracked_focus_region(
                                        focus_key.clone(),
                                        Button::new(("rule-up", rule_id.as_u128() as u64))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::ArrowUp)
                                            .track_focus(&pref_focus_handle(&button_focus_key, cx))
                                            .disabled(target.is_none() || !online)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if !this.state.mutations_enabled() {
                                                    return;
                                                }
                                                let Some(target) = target else {
                                                    return;
                                                };
                                                sync_routing_prefs(cx, &this.state.routing_rules);
                                                let revision = cx
                                                    .global::<RoutingPrefsState>()
                                                    .workflow
                                                    .routing_revision;
                                                let result = cx
                                                    .global_mut::<RoutingPrefsState>()
                                                    .workflow
                                                    .move_routing_row(
                                                        row, &run, target, true, revision,
                                                    );
                                                if result.is_ok() {
                                                    let routing = cx
                                                        .global::<RoutingPrefsState>()
                                                        .workflow
                                                        .routing
                                                        .clone();
                                                    this.state.routing_rules = routing;
                                                    save_routing_rules(this, cx);
                                                    pref_focus_handle(&button_focus_key, cx)
                                                        .focus(window, cx);
                                                    cx.notify();
                                                }
                                            })),
                                        cx,
                                    )
                                })
                                .child({
                                    let row = rule_id;
                                    let run = run_ids.clone();
                                    let target = run_ids.get(pos_in_run + 1).copied();
                                    let focus_key =
                                        format!("routing:rule-down:{}", rule_id.as_u128());
                                    let button_focus_key = format!("{focus_key}:button");
                                    tracked_focus_region(
                                        focus_key.clone(),
                                        Button::new(("rule-down", rule_id.as_u128() as u64))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::ArrowDown)
                                            .track_focus(&pref_focus_handle(&button_focus_key, cx))
                                            .disabled(target.is_none() || !online)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if !this.state.mutations_enabled() {
                                                    return;
                                                }
                                                let Some(target) = target else {
                                                    return;
                                                };
                                                sync_routing_prefs(cx, &this.state.routing_rules);
                                                let revision = cx
                                                    .global::<RoutingPrefsState>()
                                                    .workflow
                                                    .routing_revision;
                                                let result = cx
                                                    .global_mut::<RoutingPrefsState>()
                                                    .workflow
                                                    .move_routing_row(
                                                        row, &run, target, false, revision,
                                                    );
                                                if result.is_ok() {
                                                    let routing = cx
                                                        .global::<RoutingPrefsState>()
                                                        .workflow
                                                        .routing
                                                        .clone();
                                                    this.state.routing_rules = routing;
                                                    save_routing_rules(this, cx);
                                                    pref_focus_handle(&button_focus_key, cx)
                                                        .focus(window, cx);
                                                    cx.notify();
                                                }
                                            })),
                                        cx,
                                    )
                                })
                                .child(tracked_focus_region(
                                    format!("routing:rule-enable:{}", rule_id.as_u128()),
                                    Switch::new(("rule-enable", rule_id.as_u128() as u64))
                                        .checked(rule.enabled)
                                        .disabled(!online)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.state.mutations_enabled() {
                                                return;
                                            }
                                            if let Some(r) = this
                                                .state
                                                .routing_rules
                                                .rules_mut()
                                                .iter_mut()
                                                .find(|r| r.id == rule_id)
                                            {
                                                r.enabled = !r.enabled;
                                                save_routing_rules(this, cx);
                                                cx.notify();
                                            }
                                        })),
                                    cx,
                                ))
                                .child(tracked_focus_region(
                                    format!("routing:rule-delete:{}", rule_id.as_u128()),
                                    Button::new(("rule-delete", rule_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Delete)
                                        .disabled(!online)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.state.mutations_enabled() {
                                                return;
                                            }
                                            if this.state.routing_rules.remove(&rule_id).is_some() {
                                                save_routing_rules(this, cx);
                                                cx.notify();
                                            }
                                        })),
                                    cx,
                                )),
                        ),
                );
            }
        }
    }

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("Presets"), None, cx)
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex().min_w_0().gap_1().flex_wrap().children(
                                builtin_presets()
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, preset)| {
                                        let name = preset.name.clone();
                                        tracked_focus_region(
                                            format!("routing:preset:{idx}"),
                                            Button::new(("routing-preset", idx))
                                                .small()
                                                .ghost()
                                                .disabled(!online)
                                                .label(name.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.state.mutations_enabled() {
                                                        return;
                                                    }
                                                    if let Err(err) = this
                                                        .state
                                                        .routing_rules
                                                        .apply_preset(&preset)
                                                    {
                                                        this.state.preferences_error =
                                                            Some(err.to_string());
                                                        cx.notify();
                                                        return;
                                                    }
                                                    this.state.preferences_error = None;
                                                    this.state.preferences_feedback = Some(
                                                        format!("{}: {name}", tr("Applied preset")),
                                                    );
                                                    save_routing_rules(this, cx);
                                                    cx.notify();
                                                })),
                                            cx,
                                        )
                                    }),
                            ),
                        )
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .flex_wrap()
                                .child(tracked_focus_region(
                                    "routing:update-geodata".to_string(),
                                    Button::new("routing-update-geodata")
                                        .ghost()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .disabled(view.state.downloading_geodata || !online)
                                        .label(if view.state.downloading_geodata {
                                            tr("Updating Geodata...")
                                        } else {
                                            tr("Update Geodata")
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.state.mutations_enabled() {
                                                return;
                                            }
                                            (this.callbacks.on_download_geodata)(&mut this.state);
                                            cx.notify();
                                        })),
                                    cx,
                                )),
                        ),
                )
                .when(!view.state.custom_presets.is_empty(), |card| {
                    card.child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .items_center()
                            .children(view.state.custom_presets.iter().cloned().enumerate().map(
                                |(idx, preset)| {
                                    let apply_name = preset.name.clone();
                                    let del_name = preset.name.clone();
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .px_2()
                                        .py(px(2.))
                                        .rounded_md()
                                        .border_1()
                                        .border_color(border)
                                        .child(tracked_focus_region(
                                            format!("routing:custom-preset-apply:{idx}"),
                                            Button::new(("custom-preset-apply", idx))
                                                .ghost()
                                                .xsmall()
                                                .disabled(!online)
                                                .label(apply_name.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.state.mutations_enabled() {
                                                        return;
                                                    }
                                                    if let Err(err) = this
                                                        .state
                                                        .routing_rules
                                                        .apply_preset(&preset)
                                                    {
                                                        this.state.preferences_error =
                                                            Some(err.to_string());
                                                        cx.notify();
                                                        return;
                                                    }
                                                    this.state.preferences_error = None;
                                                    this.state.preferences_feedback =
                                                        Some(format!(
                                                            "{}: {apply_name}",
                                                            tr("Applied preset")
                                                        ));
                                                    save_routing_rules(this, cx);
                                                    cx.notify();
                                                })),
                                            cx,
                                        ))
                                        .child(tracked_focus_region(
                                            format!("routing:custom-preset-delete:{idx}"),
                                            Button::new(("custom-preset-delete", idx))
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Delete)
                                                .disabled(!online)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.state.mutations_enabled() {
                                                        return;
                                                    }
                                                    (this.callbacks.on_delete_custom_preset)(
                                                        &mut this.state,
                                                        del_name.clone(),
                                                    );
                                                    cx.notify();
                                                })),
                                            cx,
                                        ))
                                },
                            )),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .flex_wrap()
                        .items_center()
                        .child(
                            tracked_focus_region(
                                "routing:custom-preset-name".to_string(),
                                Input::new(&view.inputs.custom_preset_name),
                                cx,
                            )
                            .w_full()
                            .min_w_0(),
                        )
                        .child(tracked_focus_region(
                            "routing:save-custom-preset".to_string(),
                            Button::new("routing-save-custom-preset")
                                .small()
                                .ghost()
                                .disabled(rule_count == 0 || !online)
                                .label(tr("Save Current as Preset"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if !this.state.mutations_enabled() {
                                        return;
                                    }
                                    let name = this
                                        .inputs
                                        .custom_preset_name
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    if name.is_empty() {
                                        this.state.preferences_error =
                                            Some(tr("Enter a preset name"));
                                        cx.notify();
                                        return;
                                    }
                                    (this.callbacks.on_save_custom_preset)(&mut this.state, name);
                                    this.inputs
                                        .custom_preset_name
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    cx.notify();
                                })),
                            cx,
                        )),
                ),
        )
        .child(
            section_card(tr("Add Routing Rule"), None, cx)
                .child(
                    h_flex().w_full().min_w_0().gap_1().flex_wrap().children(
                        RuleMatchKind::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(idx, kind)| {
                                tracked_focus_region(
                                    format!("routing:match-kind:{idx}"),
                                    Button::new(("rule-match-kind", idx))
                                        .xsmall()
                                        .when(kind == match_kind, |b| b.primary())
                                        .when(kind != match_kind, |b| b.ghost())
                                        .label(kind.label())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.add_rule_match_kind = kind;
                                            cx.notify();
                                        })),
                                    cx,
                                )
                            }),
                    ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .flex_wrap()
                        .items_center()
                        .child(
                            tracked_focus_region(
                                "routing:rule-value".to_string(),
                                Input::new(&view.inputs.rule_value),
                                cx,
                            )
                            .w_full()
                            .min_w_0(),
                        )
                        .child(
                            h_flex().min_w_0().gap_1().flex_wrap().children(
                                [
                                    (RuleAction::Proxy, "Proxy"),
                                    (RuleAction::Direct, "Direct"),
                                    (RuleAction::Block, "Block"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (act, lbl))| {
                                    tracked_focus_region(
                                        format!("routing:rule-action:{idx}"),
                                        Button::new(("rule-action-kind", idx))
                                            .xsmall()
                                            .when(act == action_kind, |b| b.primary())
                                            .when(act != action_kind, |b| b.ghost())
                                            .label(lbl)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.add_rule_action = act;
                                                cx.notify();
                                            })),
                                        cx,
                                    )
                                }),
                            ),
                        )
                        .child(tracked_focus_region(
                            "routing:add-rule".to_string(),
                            Button::new("routing-add-rule")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .disabled(!online)
                                .label(tr("Add Rule"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if !this.state.mutations_enabled() {
                                        return;
                                    }
                                    let val =
                                        this.inputs.rule_value.read(cx).value().trim().to_string();
                                    if val.is_empty() {
                                        this.state.preferences_error =
                                            Some(tr("Enter a rule match value"));
                                        cx.notify();
                                        return;
                                    }
                                    let match_condition = match this.state.add_rule_match_kind {
                                        RuleMatchKind::Domain => RuleMatch::Domain { pattern: val },
                                        RuleMatchKind::DomainKeyword => {
                                            RuleMatch::DomainKeyword { keyword: val }
                                        }
                                        RuleMatchKind::DomainFull => {
                                            RuleMatch::DomainFull { domain: val }
                                        }
                                        RuleMatchKind::GeoSite => {
                                            RuleMatch::GeoSite { category: val }
                                        }
                                        RuleMatchKind::GeoIp => {
                                            RuleMatch::GeoIp { country_code: val }
                                        }
                                        RuleMatchKind::IpCidr => match val.parse() {
                                            Ok(cidr) => RuleMatch::IpCidr { cidr },
                                            Err(err) => {
                                                this.state.preferences_error =
                                                    Some(format!("Invalid CIDR: {err}"));
                                                cx.notify();
                                                return;
                                            }
                                        },
                                        RuleMatchKind::Protocol => {
                                            RuleMatch::Protocol { name: val }
                                        }
                                        RuleMatchKind::Port => RuleMatch::Port { spec: val },
                                        RuleMatchKind::Network => RuleMatch::Network { spec: val },
                                    };
                                    let rule = RoutingRule {
                                        id: Uuid::new_v4(),
                                        match_condition,
                                        action: this.state.add_rule_action,
                                        enabled: true,
                                        group: None,
                                        via_node: None,
                                    };
                                    match this.state.routing_rules.add_validated(rule) {
                                        Ok(()) => {
                                            this.state.preferences_error = None;
                                            this.state.preferences_feedback =
                                                Some(tr("Routing rule added"));
                                            this.inputs
                                                .rule_value
                                                .update(cx, |s, cx| s.set_value("", window, cx));
                                            save_routing_rules(this, cx);
                                        }
                                        Err(err) => {
                                            this.state.preferences_error = Some(err.to_string());
                                        }
                                    }
                                    cx.notify();
                                })),
                            cx,
                        )),
                ),
        )
        .child(rules_card)
}

fn render_dns_page(view: &mut ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    if !cx.has_global::<DnsRuleEditorUi>() {
        cx.set_global(DnsRuleEditorUi::default());
    }
    if !cx.has_global::<DnsRuleDraftWatch>() {
        cx.set_global(DnsRuleDraftWatch);
        cx.subscribe(&view.inputs.dns_rule_value, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
    }
    let server_count = view.state.desktop.settings.dns.servers.len();
    let rule_count = view.state.desktop.settings.dns.rules.len();
    let host_count = view.state.desktop.settings.dns.hosts.len();
    let mut server_focus = Vec::with_capacity(server_count);
    for idx in 0..server_count {
        server_focus.push(view.dns_row_focus_handle(&format!("dns-server-edit-{idx}"), cx));
    }
    let rule_focus_keys: Vec<String> = view
        .state
        .desktop
        .settings
        .dns
        .rules
        .iter()
        .map(dns_rule_focus_key)
        .collect();
    let mut rule_focus = Vec::with_capacity(rule_count);
    for key in &rule_focus_keys {
        rule_focus.push(view.dns_row_focus_handle(key, cx));
    }
    let mut host_focus = Vec::with_capacity(host_count);
    for idx in 0..host_count {
        host_focus.push(view.dns_row_focus_handle(&format!("dns-host-edit-{idx}"), cx));
    }
    let add_server_focus = view.dns_row_focus_handle("dns-add-server-open", cx);
    let rules_list_focus = view.dns_row_focus_handle(DNS_RULES_LIST_FOCUS_KEY, cx);

    let settings = &view.state.desktop.settings;
    let dns = &settings.dns;
    let border = cx.theme().border;
    let danger = cx.theme().danger;
    let muted = cx.theme().muted_foreground;
    let backend = settings.backend.backend_type;
    let tun_enabled = settings.tun.enabled;
    let selected_proto = view.state.add_dns_protocol;
    let selected_detour = view.state.add_dns_detour;
    let editing_server = matches!(
        view.state.dns_edit.as_ref(),
        Some(DnsEditTarget {
            kind: DnsEditKind::Server,
            ..
        })
    );
    let editing_rule = matches!(
        view.state.dns_edit.as_ref(),
        Some(DnsEditTarget {
            kind: DnsEditKind::Rule,
            ..
        })
    );
    let editing_host = matches!(
        view.state.dns_edit.as_ref(),
        Some(DnsEditTarget {
            kind: DnsEditKind::Host,
            ..
        })
    );
    let server_form_open = view.state.dns_server_editor_open || editing_server;
    let draft_notes = if server_form_open {
        let draft = DnsServerConfig {
            tag: view.inputs.dns_server_tag.read(cx).value().to_string(),
            protocol: selected_proto,
            address: view.inputs.dns_server_address.read(cx).value().to_string(),
            port: parse_dns_port(view.inputs.dns_server_port_input.read(cx).value().trim())
                .ok()
                .flatten(),
            detour: selected_detour.as_stored().map(|detour| detour.to_string()),
        };
        let mut notes = dns_server_notes(&draft, backend, tun_enabled);
        if let Some(fallback) = selected_proto.fallback_protocol_for_backend(backend) {
            notes.push(format!(
                "Effective protocol on {backend} is {}",
                format_dns_protocol(fallback)
            ));
        }
        notes
    } else {
        Vec::new()
    };

    let enabled_rules: Vec<RoutingRule> =
        view.state.routing_rules.enabled_rules().cloned().collect();
    let node_addresses =
        collect_enabled_node_addresses(&view.state.subscriptions, &view.state.manual_nodes);
    let node_refs: Vec<&str> = node_addresses.iter().map(String::as_str).collect();
    let effective = effective_dns(backend, settings, &enabled_rules, &node_refs);
    let profile_subscriptions = dns_profile_subscription_names(&view.state.subscriptions);

    let dns_presets = builtin_dns_presets();
    let providers_button = tracked_focus_region(
        "dns:providers".to_string(),
        Button::new("pref-dns-providers")
            .ghost()
            .small()
            .disabled(!dns.enabled)
            .label(tr("Providers"))
            .on_click(cx.listener(|this, _, _, cx| {
                let open = !this.state.dns_provider_picker_open;
                this.state.dns_provider_picker_open = open;
                if !open {
                    this.state.dns_pending_provider = None;
                }
                cx.notify();
            }))
            .into_any_element(),
        cx,
    )
    .flex_none()
    .into_any_element();
    let mut servers_card = section_card_with_action(
        format!("{} ({})", tr("DNS Servers"), dns.servers.len()),
        None,
        Some(providers_button),
        cx,
    );

    if view.state.dns_provider_picker_open {
        let mut picker = v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .child(SharedString::from(tr("DNS Providers"))),
            );
        for (idx, preset) in dns_presets.iter().enumerate() {
            let server_summary = preset
                .servers
                .iter()
                .map(|server| {
                    format!(
                        "{} {}",
                        format_dns_protocol(server.protocol),
                        server.address
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let mut provider_text = v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_sm()
                        .child(SharedString::from(preset.name.clone())),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(preset.description.clone())),
                );
            if !server_summary.is_empty() {
                provider_text = provider_text.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(server_summary)),
                );
            }
            picker = picker.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(provider_text)
                    .child(
                        tracked_focus_region(
                            format!("dns:provider-apply:{idx}"),
                            Button::new(("pref-dns-provider", idx))
                                .ghost()
                                .xsmall()
                                .disabled(!view.state.mutations_enabled())
                                .label(tr("Apply"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.dns_pending_provider = Some(idx);
                                    cx.notify();
                                })),
                            cx,
                        )
                        .flex_none(),
                    ),
            );
        }
        if let Some(pending_preset) = view
            .state
            .dns_pending_provider
            .and_then(|idx| dns_presets.get(idx))
            .cloned()
        {
            let pending_name = pending_preset.name.clone();
            picker = picker.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(danger)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(danger)
                            .child(SharedString::from(dns_provider_apply_line(&pending_name))),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(tracked_focus_region(
                                "dns:provider-pending-cancel".to_string(),
                                Button::new("pref-dns-provider-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label(tr("Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.dns_pending_provider = None;
                                        cx.notify();
                                    })),
                                cx,
                            ))
                            .child(tracked_focus_region(
                                "dns:provider-confirm-apply".to_string(),
                                Button::new("pref-dns-provider-apply")
                                    .primary()
                                    .xsmall()
                                    .disabled(!view.state.mutations_enabled())
                                    .label(tr("Confirm Apply"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        next.dns.apply_dns_preset(&pending_preset);
                                        if let Err(err) =
                                            dns_change_is_valid(&this.state.desktop.settings, &next)
                                        {
                                            this.state.preferences_error = Some(err);
                                            cx.notify();
                                            return;
                                        }
                                        this.state.preferences_error = None;
                                        this.state.preferences_feedback = Some(format!(
                                            "{}: {}",
                                            tr("Applied DNS preset"),
                                            pending_preset.name
                                        ));
                                        this.state.dns_provider_picker_open = false;
                                        this.state.dns_pending_provider = None;
                                        this.discard_dns_draft(window, cx);
                                        this.commit_dns_settings(next, window, cx);
                                    })),
                                cx,
                            )),
                    ),
            );
        } else {
            picker =
                picker.child(
                    h_flex().w_full().min_w_0().flex_wrap().justify_end().child(
                        tracked_focus_region(
                            "dns:provider-cancel".to_string(),
                            Button::new("pref-dns-provider-cancel")
                                .ghost()
                                .xsmall()
                                .label(tr("Cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.dns_provider_picker_open = false;
                                    this.state.dns_pending_provider = None;
                                    cx.notify();
                                })),
                            cx,
                        ),
                    ),
                );
        }
        servers_card = servers_card.child(picker);
    }

    for (idx, server) in dns.servers.iter().enumerate() {
        let tag = server.tag.clone();
        let detour_suffix = server
            .detour
            .as_deref()
            .map(|d| format!(" (detour: {d})"))
            .unwrap_or_default();
        let rule_refs = dns_server_rule_reference_count(dns, &tag);
        let mut server_text =
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_sm()
                        .child(SharedString::from(format!(
                            "{} · {} · {}{detour_suffix}",
                            server.tag,
                            format_dns_protocol(server.protocol),
                            server.address
                        ))),
                );
        for note in dns_server_notes(server, backend, tun_enabled) {
            server_text = server_text.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(note)),
            );
        }

        let edit_tag = tag.clone();
        let edit_protocol = server.protocol;
        let edit_address = server.address.clone();
        let edit_port = server.port;
        let edit_detour = dns_detour_choice(server.detour.as_deref(), backend);
        let edit_port_placeholder = dns_port_display(None, edit_protocol);
        let delete_tag = tag.clone();
        let edit_focus_key = format!("dns-server-edit-{idx}");
        let edit_focus = &server_focus[idx];

        let mut server_block = v_flex().w_full().min_w_0().gap_1().child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .gap_2()
                .child(server_text)
                .child(
                    div().flex_none().child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(tracked_focus_region(
                                format!("dns:server-edit:{idx}"),
                                Button::new(("dns-server-edit", idx))
                                    .track_focus(edit_focus)
                                    .ghost()
                                    .xsmall()
                                    .disabled(!view.state.mutations_enabled())
                                    .label(tr("Edit"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.inputs.dns_server_tag.update(cx, |s, cx| {
                                            s.set_value(edit_tag.clone(), window, cx)
                                        });
                                        this.inputs.dns_server_address.update(cx, |s, cx| {
                                            s.set_value(edit_address.clone(), window, cx)
                                        });
                                        let port_text = edit_port
                                            .map(|port| port.to_string())
                                            .unwrap_or_default();
                                        let placeholder = edit_port_placeholder.clone();
                                        this.inputs.dns_server_port_input.update(cx, |s, cx| {
                                            s.set_value(port_text, window, cx);
                                            s.set_placeholder(placeholder, window, cx);
                                        });
                                        this.state.add_dns_protocol = edit_protocol;
                                        this.state.add_dns_detour = edit_detour;
                                        this.state.dns_edit = Some(DnsEditTarget {
                                            kind: DnsEditKind::Server,
                                            key: DnsEditKey::Tag(edit_tag.clone()),
                                            revision: this.state.dns_revision,
                                        });
                                        this.state.dns_return_focus = Some(edit_focus_key.clone());
                                        this.state.dns_server_editor_open = true;
                                        this.state.dns_delete_confirm_tag = None;
                                        this.state.preferences_error = None;
                                        cx.notify();
                                    })),
                                cx,
                            ))
                            .child(tracked_focus_region(
                                format!("dns:server-delete:{idx}"),
                                Button::new(("dns-server-del", idx))
                                    .ghost()
                                    .xsmall()
                                    .disabled(!view.state.mutations_enabled())
                                    .icon(IconName::Delete)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let refs = dns_server_rule_reference_count(
                                            &this.state.desktop.settings.dns,
                                            &delete_tag,
                                        );
                                        if refs == 0 {
                                            let mut next = this.state.desktop.settings.clone();
                                            remove_dns_server(&mut next.dns, &delete_tag);
                                            if let Err(err) = dns_change_is_valid(
                                                &this.state.desktop.settings,
                                                &next,
                                            ) {
                                                this.state.preferences_error = Some(err);
                                                cx.notify();
                                                return;
                                            }
                                            this.state.dns_delete_confirm_tag = None;
                                            this.state.preferences_error = None;
                                            this.commit_dns_settings(next, window, cx);
                                        } else {
                                            this.state.dns_delete_confirm_tag =
                                                Some(delete_tag.clone());
                                            this.state.preferences_error = None;
                                            cx.notify();
                                        }
                                    })),
                                cx,
                            )),
                    ),
                ),
        );

        if view.state.dns_delete_confirm_tag.as_deref() == Some(tag.as_str()) {
            let confirm_tag = tag.clone();
            server_block = server_block.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .child(div().flex_1().min_w_0().text_xs().text_color(danger).child(
                        SharedString::from(format!(
                            "Remove {rule_refs} DNS rules that use this server?"
                        )),
                    ))
                    .child(tracked_focus_region(
                        format!("dns:server-delete-confirm:{idx}"),
                        Button::new(("dns-server-delete-confirm", idx))
                            .danger()
                            .xsmall()
                            .disabled(!view.state.mutations_enabled())
                            .label(tr("Confirm"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut next = this.state.desktop.settings.clone();
                                remove_dns_server(&mut next.dns, &confirm_tag);
                                if let Err(err) =
                                    dns_change_is_valid(&this.state.desktop.settings, &next)
                                {
                                    this.state.preferences_error = Some(err);
                                    cx.notify();
                                    return;
                                }
                                this.state.dns_delete_confirm_tag = None;
                                this.state.preferences_error = None;
                                this.commit_dns_settings(next, window, cx);
                            })),
                        cx,
                    ))
                    .child(tracked_focus_region(
                        format!("dns:server-delete-cancel:{idx}"),
                        Button::new(("dns-server-delete-cancel", idx))
                            .ghost()
                            .xsmall()
                            .label(tr("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.dns_delete_confirm_tag = None;
                                cx.notify();
                            })),
                        cx,
                    )),
            );
        }
        servers_card = servers_card.child(server_block);
    }
    servers_card = servers_card.child(
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_end()
            .child(tracked_focus_region(
                "dns:add-server-open".to_string(),
                Button::new("dns-add-server-open")
                    .track_focus(&add_server_focus)
                    .ghost()
                    .small()
                    .disabled(!view.state.mutations_enabled())
                    .icon(IconName::Plus)
                    .label(tr("Add DNS Server"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.discard_dns_draft(window, cx);
                        this.state.dns_return_focus = Some("dns-add-server-open".to_string());
                        this.state.dns_server_editor_open = true;
                        this.state.add_dns_protocol = DnsProtocol::Doh;
                        this.state.preferences_error = None;
                        this.inputs.dns_server_port_input.update(cx, |s, cx| {
                            s.set_placeholder(dns_port_display(None, DnsProtocol::Doh), window, cx);
                        });
                        cx.notify();
                    })),
                cx,
            )),
    );
    if server_form_open {
        servers_card = servers_card.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(
                    div().w_full().min_w_0().child(
                        Label::new(tr(if editing_server {
                            "Edit DNS Server"
                        } else {
                            "Add DNS Server"
                        }))
                        .font_semibold(),
                    ),
                )
                .child(
                    tracked_focus_region(
                        "dns:server-form-tag".to_string(),
                        Input::new(&view.inputs.dns_server_tag),
                        cx,
                    )
                    .w_full()
                    .min_w_0(),
                )
                .child(
                    h_flex().w_full().min_w_0().flex_wrap().gap_1().children(
                        [
                            DnsProtocol::Udp,
                            DnsProtocol::Tcp,
                            DnsProtocol::Doh,
                            DnsProtocol::Dot,
                            DnsProtocol::Doq,
                            DnsProtocol::H3,
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, proto)| {
                            tracked_focus_region(
                                format!("dns:server-form-proto:{idx}"),
                                Button::new(("dns-proto", idx))
                                    .xsmall()
                                    .when(proto == selected_proto, |b| b.primary())
                                    .when(proto != selected_proto, |b| b.ghost())
                                    .label(format_dns_protocol(proto))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.state.add_dns_protocol = proto;
                                        this.inputs.dns_server_port_input.update(cx, |s, cx| {
                                            s.set_placeholder(
                                                dns_port_display(None, proto),
                                                window,
                                                cx,
                                            );
                                        });
                                        cx.notify();
                                    })),
                                cx,
                            )
                        }),
                    ),
                )
                .child(
                    tracked_focus_region(
                        "dns:server-form-address".to_string(),
                        Input::new(&view.inputs.dns_server_address),
                        cx,
                    )
                    .w_full()
                    .min_w_0(),
                )
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .child(Label::new(tr("Port")).text_xs().text_color(muted))
                        .child(
                            tracked_focus_region(
                                "dns:server-form-port".to_string(),
                                Input::new(&view.inputs.dns_server_port_input),
                                cx,
                            )
                            .w_full()
                            .min_w_0(),
                        ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .child(Label::new(tr("Detour")).text_xs().text_color(muted))
                        .child(
                            h_flex().w_full().min_w_0().flex_wrap().gap_1().children(
                                [
                                    DnsDetourChoice::Default,
                                    DnsDetourChoice::Direct,
                                    DnsDetourChoice::Proxy,
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, choice)| {
                                    tracked_focus_region(
                                        format!("dns:server-form-detour:{idx}"),
                                        Button::new(("dns-detour", idx))
                                            .xsmall()
                                            .when(choice == selected_detour, |b| b.primary())
                                            .when(choice != selected_detour, |b| b.ghost())
                                            .label(choice.label())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.add_dns_detour = choice;
                                                cx.notify();
                                            })),
                                        cx,
                                    )
                                }),
                            ),
                        )
                        .when_some(dns_detour_note(backend), |col, note| {
                            col.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(SharedString::from(note)),
                            )
                        }),
                )
                .when(!draft_notes.is_empty(), |col| {
                    col.child(v_flex().w_full().min_w_0().gap_1().children(
                        draft_notes.iter().cloned().map(|note| {
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(muted)
                                .child(SharedString::from(note))
                        }),
                    ))
                })
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .when(server_form_open, |row| {
                            row.child(tracked_focus_region(
                                "dns:server-form-cancel".to_string(),
                                Button::new("dns-cancel-server")
                                    .ghost()
                                    .small()
                                    .label(tr("Cancel"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let return_focus = this.state.dns_return_focus.clone();
                                        this.discard_dns_draft(window, cx);
                                        this.focus_dns_return(return_focus.as_deref(), window, cx);
                                        cx.notify();
                                    })),
                                cx,
                            ))
                        })
                        .child(tracked_focus_region(
                            "dns:server-form-submit".to_string(),
                            Button::new("dns-submit-server")
                                .primary()
                                .small()
                                .disabled(!view.state.mutations_enabled())
                                .when(!editing_server, |b| b.icon(IconName::Plus))
                                .label(tr(if editing_server { "Save" } else { "Add" }))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let tag = this
                                        .inputs
                                        .dns_server_tag
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let address = this
                                        .inputs
                                        .dns_server_address
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    if tag.is_empty() || address.is_empty() {
                                        this.state.preferences_error =
                                            Some(tr("Enter both DNS server tag and address"));
                                        cx.notify();
                                        return;
                                    }
                                    let port_text = this
                                        .inputs
                                        .dns_server_port_input
                                        .read(cx)
                                        .value()
                                        .to_string();
                                    let port = match parse_dns_port(&port_text) {
                                        Ok(port) => port,
                                        Err(err) => {
                                            this.state.preferences_error = Some(err);
                                            cx.notify();
                                            return;
                                        }
                                    };
                                    let (original_tag, target_revision) =
                                        match this.state.dns_edit.as_ref() {
                                            Some(DnsEditTarget {
                                                kind: DnsEditKind::Server,
                                                key: DnsEditKey::Tag(tag),
                                                revision,
                                            }) => (Some(tag.clone()), *revision),
                                            _ => (None, this.state.dns_revision),
                                        };
                                    let server = DnsServerConfig {
                                        tag,
                                        protocol: this.state.add_dns_protocol,
                                        address,
                                        port,
                                        detour: this
                                            .state
                                            .add_dns_detour
                                            .as_stored()
                                            .map(|detour| detour.to_string()),
                                    };
                                    let mut next = this.state.desktop.settings.clone();
                                    if let Err(err) = upsert_dns_server(
                                        &mut next.dns,
                                        this.state.dns_revision,
                                        original_tag.as_deref(),
                                        server,
                                        target_revision,
                                    ) {
                                        this.state.preferences_error = Some(err);
                                        cx.notify();
                                        return;
                                    }
                                    if let Err(err) =
                                        dns_change_is_valid(&this.state.desktop.settings, &next)
                                    {
                                        this.state.preferences_error = Some(err);
                                        cx.notify();
                                        return;
                                    }
                                    this.state.preferences_error = None;
                                    let return_focus = this.state.dns_return_focus.clone();
                                    let protocol = this.state.add_dns_protocol;
                                    this.commit_dns_settings(next, window, cx);
                                    this.discard_dns_draft(window, cx);
                                    this.inputs.dns_server_port_input.update(cx, |s, cx| {
                                        s.set_placeholder(
                                            dns_port_display(None, protocol),
                                            window,
                                            cx,
                                        );
                                    });
                                    this.focus_dns_return(return_focus.as_deref(), window, cx);
                                    cx.notify();
                                })),
                            cx,
                        )),
                ),
        );
    }

    let selected_dns_rule_kind = view.state.add_dns_rule_kind;
    let custom_rules = dns.use_custom_rules;
    let mut dns_rules_card = section_card(
        if custom_rules {
            format!("{} ({})", tr("DNS Rules"), dns.rules.len())
        } else {
            tr("Rules auto-derived from routing")
        },
        Some(if custom_rules {
            tr("Map domains or GeoSite categories to a specific DNS server tag.")
        } else {
            tr("Enable custom rules to manually configure DNS rules")
        }),
        cx,
    )
    .child(setting_row(
        tr("Use Custom DNS Rules"),
        Some("When off, automatic split-horizon DNS routing is used"),
        Switch::new("pref-dns-custom-rules")
            .checked(dns.use_custom_rules)
            .disabled(!view.state.mutations_enabled())
            .on_click(cx.listener(|this, _, window, cx| {
                let mut next = this.state.desktop.settings.clone();
                next.dns.use_custom_rules = !next.dns.use_custom_rules;
                if let Err(err) = dns_change_is_valid(&this.state.desktop.settings, &next) {
                    this.state.preferences_error = Some(err);
                    cx.notify();
                    return;
                }
                this.state.preferences_error = None;
                this.commit_dns_settings(next, window, cx);
            })),
        cx,
    ));
    if custom_rules {
        for (idx, rule) in dns.rules.iter().enumerate() {
            let desc = format_dns_rule_match(&rule.match_condition);
            let (rule_kind, rule_value) = match &rule.match_condition {
                DnsRuleMatch::DomainSuffix { suffix } => {
                    (DnsRuleMatchKind::DomainSuffix, suffix.clone())
                }
                DnsRuleMatch::DomainKeyword { keyword } => {
                    (DnsRuleMatchKind::DomainKeyword, keyword.clone())
                }
                DnsRuleMatch::DomainFull { domain } => {
                    (DnsRuleMatchKind::DomainFull, domain.clone())
                }
                DnsRuleMatch::GeoSite { category } => (DnsRuleMatchKind::GeoSite, category.clone()),
            };
            let (subtitle_text, subtitle_color) = match dns_rule_row_subtitle(rule) {
                Ok(text) => (text, muted),
                Err(text) => (text, danger),
            };
            let edit_rule_server = rule.server_tag.clone();
            let rule_focus_key = rule_focus_keys[idx].clone();
            let edit_focus = &rule_focus[idx];
            dns_rules_card = dns_rules_card.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_sm()
                                    .child(SharedString::from(desc)),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(subtitle_color)
                                    .child(SharedString::from(subtitle_text)),
                            ),
                    )
                    .child(
                        div().flex_none().child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(tracked_focus_region(
                                    format!("dns:rule-edit:{idx}"),
                                    Button::new(("dns-rule-edit", idx))
                                        .track_focus(edit_focus)
                                        .ghost()
                                        .xsmall()
                                        .disabled(!view.state.mutations_enabled())
                                        .label(tr("Edit"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.state.add_dns_rule_kind = rule_kind;
                                            this.inputs.dns_rule_value.update(cx, |s, cx| {
                                                s.set_value(rule_value.clone(), window, cx)
                                            });
                                            this.state.add_dns_rule_server =
                                                Some(edit_rule_server.clone());
                                            this.state.dns_edit = Some(DnsEditTarget {
                                                kind: DnsEditKind::Rule,
                                                key: DnsEditKey::RuleIndex(idx),
                                                revision: this.state.dns_revision,
                                            });
                                            this.state.dns_return_focus =
                                                Some(rule_focus_key.clone());
                                            this.state.dns_delete_confirm_tag = None;
                                            this.state.preferences_error = None;
                                            cx.notify();
                                        })),
                                    cx,
                                ))
                                .child(tracked_focus_region(
                                    format!("dns:rule-delete:{idx}"),
                                    Button::new(("dns-rule-del", idx))
                                        .ghost()
                                        .xsmall()
                                        .disabled(!view.state.mutations_enabled())
                                        .icon(IconName::Delete)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let mut next = this.state.desktop.settings.clone();
                                            if remove_dns_rule(&mut next.dns, idx) {
                                                if let Err(err) = dns_change_is_valid(
                                                    &this.state.desktop.settings,
                                                    &next,
                                                ) {
                                                    this.state.preferences_error = Some(err);
                                                    cx.notify();
                                                    return;
                                                }
                                                this.state.preferences_error = None;
                                                this.commit_dns_settings(next, window, cx);
                                            }
                                        })),
                                    cx,
                                )),
                        ),
                    ),
            );
        }
        let draft_kind = view.state.add_dns_rule_kind;
        let draft_value = view
            .inputs
            .dns_rule_value
            .read(cx)
            .value()
            .trim()
            .to_string();
        let draft_match_error = if draft_value.is_empty() {
            None
        } else {
            validate_dns_rule_match(&dns_rule_match_from_kind(draft_kind, draft_value.clone()))
                .err()
                .map(|err| err.to_string())
        };
        let selected_rule_server = view.state.add_dns_rule_server.clone();
        let draft_valid = !draft_value.is_empty()
            && draft_match_error.is_none()
            && selected_rule_server
                .as_deref()
                .is_some_and(|tag| dns.servers.iter().any(|server| server.tag == tag));
        let server_menu_open = cx.global::<DnsRuleEditorUi>().server_menu_open;
        dns_rules_card = dns_rules_card.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(
                    h_flex().w_full().min_w_0().flex_wrap().gap_1().children(
                        DnsRuleMatchKind::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(idx, kind)| {
                                tracked_focus_region(
                                    format!("dns:rule-kind:{idx}"),
                                    Button::new(("dns-rule-kind", idx))
                                        .xsmall()
                                        .when(kind == selected_dns_rule_kind, |b| b.primary())
                                        .when(kind != selected_dns_rule_kind, |b| b.ghost())
                                        .label(kind.label())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.add_dns_rule_kind = kind;
                                            cx.notify();
                                        })),
                                    cx,
                                )
                            }),
                    ),
                )
                .child(
                    tracked_focus_region(
                        "dns:rule-value".to_string(),
                        Input::new(&view.inputs.dns_rule_value),
                        cx,
                    )
                    .w_full()
                    .min_w_0(),
                )
                .when_some(draft_match_error.clone(), |col, err| {
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(danger)
                            .child(SharedString::from(err)),
                    )
                })
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .child(Label::new(tr("Target Server")).text_xs().text_color(muted))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("dns-rule-server-dropdown")
                                        .xsmall()
                                        .ghost()
                                        .label(
                                            selected_rule_server
                                                .clone()
                                                .unwrap_or_else(|| tr("Select server")),
                                        )
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            let open =
                                                cx.global::<DnsRuleEditorUi>().server_menu_open;
                                            cx.global_mut::<DnsRuleEditorUi>().server_menu_open =
                                                !open;
                                            cx.notify();
                                        })),
                                )
                                .when(dns.servers.is_empty(), |row| {
                                    row.child(
                                        div().text_xs().text_color(muted).child(
                                            SharedString::from(tr("Add a DNS server first")),
                                        ),
                                    )
                                }),
                        )
                        .when(server_menu_open && !dns.servers.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(border)
                                    .children(dns.servers.iter().enumerate().map(
                                        |(idx, server)| {
                                            let tag = server.tag.clone();
                                            let selected = selected_rule_server.as_deref()
                                                == Some(tag.as_str());
                                            tracked_focus_region(
                                                format!("dns:rule-server:{idx}"),
                                                Button::new(("dns-rule-server", idx))
                                                    .xsmall()
                                                    .when(selected, |b| b.primary())
                                                    .when(!selected, |b| b.ghost())
                                                    .label(tag.clone())
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.state.add_dns_rule_server =
                                                                Some(tag.clone());
                                                            cx.global_mut::<DnsRuleEditorUi>()
                                                                .server_menu_open = false;
                                                            cx.notify();
                                                        },
                                                    )),
                                                cx,
                                            )
                                        },
                                    )),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(tracked_focus_region(
                            "dns:rule-cancel".to_string(),
                            Button::new("dns-cancel-rule")
                                .ghost()
                                .small()
                                .label(tr("Cancel"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let return_focus = this.state.dns_return_focus.clone();
                                    this.discard_dns_draft(window, cx);
                                    if cx.has_global::<DnsRuleEditorUi>() {
                                        cx.global_mut::<DnsRuleEditorUi>().server_menu_open = false;
                                    }
                                    focus_dns_rule_return(
                                        this,
                                        return_focus.as_deref(),
                                        window,
                                        cx,
                                    );
                                    cx.notify();
                                })),
                            cx,
                        ))
                        .child(tracked_focus_region(
                            "dns:rule-submit".to_string(),
                            Button::new("dns-add-rule")
                                .primary()
                                .small()
                                .disabled(!draft_valid || !view.state.mutations_enabled())
                                .when(!editing_rule, |b| b.icon(IconName::Plus))
                                .label(tr(if editing_rule { "Save" } else { "Add" }))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let val = this
                                        .inputs
                                        .dns_rule_value
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let server_tag =
                                        this.state.add_dns_rule_server.clone().unwrap_or_default();
                                    if val.is_empty() || server_tag.is_empty() {
                                        this.state.preferences_error =
                                            Some(tr("Enter both DNS match value and server tag"));
                                        cx.notify();
                                        return;
                                    }
                                    let match_condition =
                                        dns_rule_match_from_kind(this.state.add_dns_rule_kind, val);
                                    if let Err(err) = validate_dns_rule_match(&match_condition) {
                                        this.state.preferences_error = Some(err.to_string());
                                        cx.notify();
                                        return;
                                    }
                                    let (original_index, target_revision, editing) =
                                        match this.state.dns_edit.as_ref() {
                                            Some(DnsEditTarget {
                                                kind: DnsEditKind::Rule,
                                                key: DnsEditKey::RuleIndex(index),
                                                revision,
                                            }) => (Some(*index), *revision, true),
                                            _ => (None, this.state.dns_revision, false),
                                        };
                                    let mut next = this.state.desktop.settings.clone();
                                    if let Err(err) = upsert_dns_rule(
                                        &mut next.dns,
                                        this.state.dns_revision,
                                        original_index,
                                        DnsRule {
                                            match_condition,
                                            server_tag,
                                        },
                                        target_revision,
                                    ) {
                                        this.state.preferences_error = Some(err);
                                        cx.notify();
                                        return;
                                    }
                                    if let Err(err) =
                                        dns_change_is_valid(&this.state.desktop.settings, &next)
                                    {
                                        this.state.preferences_error = Some(err);
                                        cx.notify();
                                        return;
                                    }
                                    this.state.preferences_error = None;
                                    let return_focus = if editing {
                                        let saved_rule_key = original_index
                                            .and_then(|index| next.dns.rules.get(index))
                                            .map(dns_rule_focus_key);
                                        let previous =
                                            this.state.dns_return_focus.clone().filter(|key| {
                                                key.starts_with("dns-rule-focus:")
                                                    && next.dns.rules.iter().any(|rule| {
                                                        dns_rule_focus_key(rule) == *key
                                                    })
                                            });
                                        Some(saved_rule_key.or(previous).unwrap_or_else(|| {
                                            DNS_RULES_LIST_FOCUS_KEY.to_string()
                                        }))
                                    } else {
                                        None
                                    };
                                    this.commit_dns_settings(next, window, cx);
                                    if editing {
                                        this.state.clear_dns_edit();
                                    }
                                    this.state.add_dns_rule_server = None;
                                    if cx.has_global::<DnsRuleEditorUi>() {
                                        cx.global_mut::<DnsRuleEditorUi>().server_menu_open = false;
                                    }
                                    this.clear_dns_draft_inputs(window, cx);
                                    if editing {
                                        focus_dns_rule_return(
                                            this,
                                            return_focus.as_deref(),
                                            window,
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                })),
                            cx,
                        )),
                ),
        );
    }
    let dns_rules_card = dns_rules_card
        .track_focus(&rules_list_focus)
        .tab_stop(false);

    let dns_advanced_card = section_card(tr("Advanced DNS Settings"), None, cx)
        .child(stacked_setting_row(
            tr("Disable DNS Cache"),
            None,
            Switch::new("pref-dns-nocache")
                .checked(dns.disable_cache)
                .disabled(!view.state.mutations_enabled())
                .on_click(cx.listener(|this, _, window, cx| {
                    let mut next = this.state.desktop.settings.clone();
                    next.dns.disable_cache = !next.dns.disable_cache;
                    if let Err(err) = dns_change_is_valid(&this.state.desktop.settings, &next) {
                        this.state.preferences_error = Some(err);
                        cx.notify();
                        return;
                    }
                    this.state.preferences_error = None;
                    this.commit_dns_settings(next, window, cx);
                })),
            cx,
        ))
        .when(fakeip_visible(backend), |card| {
            card.child(stacked_setting_row(
                tr("Enable FakeIP"),
                Some("Synthetic IP pool for TUN/transparent DNS routing"),
                Switch::new("pref-dns-fakeip")
                    .checked(dns.fakeip.enabled)
                    .disabled(!view.state.mutations_enabled())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let mut next = this.state.desktop.settings.clone();
                        next.dns.fakeip.enabled = !next.dns.fakeip.enabled;
                        if let Err(err) = dns_change_is_valid(&this.state.desktop.settings, &next) {
                            this.state.preferences_error = Some(err);
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.commit_dns_settings(next, window, cx);
                    })),
                cx,
            ))
            .child(stacked_setting_row(
                tr("FakeIP IPv4 / IPv6 Ranges"),
                None,
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .child(Input::new(&view.inputs.dns_fakeip_v4)),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .child(Input::new(&view.inputs.dns_fakeip_v6)),
                    ),
                cx,
            ))
        })
        .child(stacked_setting_row(
            tr("Client Subnet (ECS)"),
            Some("Optional IP address sent as EDNS Client Subnet"),
            div()
                .w_full()
                .min_w_0()
                .child(Input::new(&view.inputs.dns_client_subnet)),
            cx,
        ))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .justify_end()
                .child(tracked_focus_region(
                    "dns:save-advanced".to_string(),
                    Button::new("dns-save-advanced")
                        .primary()
                        .small()
                        .disabled(!view.state.mutations_enabled())
                        .label(tr("Save DNS Advanced"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let ecs = this
                                .inputs
                                .dns_client_subnet
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            let v4 = this
                                .inputs
                                .dns_fakeip_v4
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            let v6 = this
                                .inputs
                                .dns_fakeip_v6
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.client_subnet = if ecs.is_empty() { None } else { Some(ecs) };
                            if !v4.is_empty() {
                                next.dns.fakeip.inet4_range = v4;
                            }
                            if !v6.is_empty() {
                                next.dns.fakeip.inet6_range = v6;
                            }
                            if let Err(err) =
                                dns_change_is_valid(&this.state.desktop.settings, &next)
                            {
                                this.state.preferences_error = Some(err);
                                cx.notify();
                                return;
                            }
                            this.state.preferences_error = None;
                            this.state.preferences_feedback =
                                Some(tr("DNS advanced settings saved"));
                            this.commit_dns_settings(next, window, cx);
                        })),
                    cx,
                )),
        );

    let mut hosts_card = section_card(
        format!("{} ({})", tr("Static Host Overrides"), dns.hosts.len()),
        None,
        cx,
    );
    for (idx, host) in dns.hosts.iter().enumerate() {
        let dom = host.domain.clone();
        let ip = host.ip.clone();
        let edit_domain = dom.clone();
        let edit_ip = ip.clone();
        let key_domain = dom.clone();
        let key_ip = ip.clone();
        let host_focus_key = format!("dns-host-edit-{idx}");
        let edit_focus = &host_focus[idx];
        hosts_card = hosts_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(SharedString::from(format!("{} → {}", host.domain, host.ip))),
                )
                .child(
                    div().flex_none().child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(tracked_focus_region(
                                format!("dns:host-edit:{idx}"),
                                Button::new(("dns-host-edit", idx))
                                    .track_focus(edit_focus)
                                    .ghost()
                                    .xsmall()
                                    .disabled(!view.state.mutations_enabled())
                                    .label(tr("Edit"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.inputs.dns_host_domain.update(cx, |s, cx| {
                                            s.set_value(edit_domain.clone(), window, cx)
                                        });
                                        this.inputs.dns_host_ip.update(cx, |s, cx| {
                                            s.set_value(edit_ip.clone(), window, cx)
                                        });
                                        this.state.dns_edit = Some(DnsEditTarget {
                                            kind: DnsEditKind::Host,
                                            key: DnsEditKey::Host {
                                                domain: key_domain.clone(),
                                                ip: key_ip.clone(),
                                            },
                                            revision: this.state.dns_revision,
                                        });
                                        this.state.dns_return_focus = Some(host_focus_key.clone());
                                        this.state.dns_delete_confirm_tag = None;
                                        this.state.preferences_error = None;
                                        cx.notify();
                                    })),
                                cx,
                            ))
                            .child(tracked_focus_region(
                                format!("dns:host-delete:{idx}"),
                                Button::new(("dns-host-del", idx))
                                    .ghost()
                                    .xsmall()
                                    .disabled(!view.state.mutations_enabled())
                                    .icon(IconName::Delete)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        if remove_dns_host_exact(&mut next.dns, &dom, &ip) {
                                            if let Err(err) = dns_change_is_valid(
                                                &this.state.desktop.settings,
                                                &next,
                                            ) {
                                                this.state.preferences_error = Some(err);
                                                cx.notify();
                                                return;
                                            }
                                            this.state.preferences_error = None;
                                            this.commit_dns_settings(next, window, cx);
                                        }
                                    })),
                                cx,
                            )),
                    ),
                ),
        );
    }
    hosts_card = hosts_card.child(
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                tracked_focus_region(
                    "dns:host-domain".to_string(),
                    Input::new(&view.inputs.dns_host_domain),
                    cx,
                )
                .w_full()
                .min_w_0(),
            )
            .child(
                tracked_focus_region(
                    "dns:host-ip".to_string(),
                    Input::new(&view.inputs.dns_host_ip),
                    cx,
                )
                .w_full()
                .min_w_0(),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(editing_host, |row| {
                        row.child(tracked_focus_region(
                            "dns:host-cancel".to_string(),
                            Button::new("dns-cancel-host")
                                .ghost()
                                .small()
                                .label(tr("Cancel"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let return_focus = this.state.dns_return_focus.clone();
                                    this.discard_dns_draft(window, cx);
                                    this.focus_dns_return(return_focus.as_deref(), window, cx);
                                    cx.notify();
                                })),
                            cx,
                        ))
                    })
                    .child(tracked_focus_region(
                        "dns:host-submit".to_string(),
                        Button::new("dns-add-host")
                            .primary()
                            .small()
                            .disabled(!view.state.mutations_enabled())
                            .when(!editing_host, |b| b.icon(IconName::Plus))
                            .label(tr(if editing_host { "Save" } else { "Add" }))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let domain = this
                                    .inputs
                                    .dns_host_domain
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                let ip =
                                    this.inputs.dns_host_ip.read(cx).value().trim().to_string();
                                if domain.is_empty() || ip.is_empty() {
                                    this.state.preferences_error =
                                        Some(tr("Enter both domain and IP address"));
                                    cx.notify();
                                    return;
                                }
                                let (original_host, target_revision, editing) =
                                    match this.state.dns_edit.as_ref() {
                                        Some(DnsEditTarget {
                                            kind: DnsEditKind::Host,
                                            key: DnsEditKey::Host { domain, ip },
                                            revision,
                                        }) => (Some((domain.clone(), ip.clone())), *revision, true),
                                        _ => (None, this.state.dns_revision, false),
                                    };
                                let mut next = this.state.desktop.settings.clone();
                                if let Err(err) = upsert_dns_host(
                                    &mut next.dns,
                                    this.state.dns_revision,
                                    original_host
                                        .as_ref()
                                        .map(|(d, i)| (d.as_str(), i.as_str())),
                                    &domain,
                                    &ip,
                                    target_revision,
                                ) {
                                    this.state.preferences_error = Some(err);
                                    cx.notify();
                                    return;
                                }
                                if let Err(err) =
                                    dns_change_is_valid(&this.state.desktop.settings, &next)
                                {
                                    this.state.preferences_error = Some(err);
                                    cx.notify();
                                    return;
                                }
                                this.state.preferences_error = None;
                                let return_focus = if editing {
                                    this.state.dns_return_focus.clone()
                                } else {
                                    None
                                };
                                this.commit_dns_settings(next, window, cx);
                                if editing {
                                    this.state.clear_dns_edit();
                                }
                                this.clear_dns_draft_inputs(window, cx);
                                if editing {
                                    this.focus_dns_return(return_focus.as_deref(), window, cx);
                                }
                                cx.notify();
                            })),
                        cx,
                    )),
            ),
    );

    let mut effective_card = section_card(
        tr("Effective DNS Summary"),
        Some(format!(
            "Resolved for {} ({} entries)",
            settings.backend.backend_type,
            effective.entries().len()
        )),
        cx,
    );
    for entry in effective.entries().iter() {
        let scope = entry.scope().to_string();
        let transport = entry
            .transport()
            .map(|protocol| format!(" [{}]", format_dns_protocol(protocol)))
            .unwrap_or_default();
        let line = format!(
            "• {}{} [{} / {} / {}]",
            entry.address(),
            transport,
            entry.path().as_str(),
            entry.source().as_str(),
            format_dns_scopes(&scope)
        );
        effective_card = effective_card.child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(line)),
        );
    }
    for name in &profile_subscriptions {
        effective_card =
            effective_card.child(div().w_full().min_w_0().text_xs().text_color(muted).child(
                SharedString::from(format!(
                    "nodes from \"{}\" use the imported profile's DNS instead",
                    name
                )),
            ));
    }

    let mut primary_card = section_card(
        tr("Primary DNS"),
        if dns.use_custom_rules {
            Some(tr("Custom DNS rules active"))
        } else {
            None
        },
        cx,
    );
    let primary_tags = [AUTO_SPLIT_REMOTE_TAG, AUTO_SPLIT_DOMESTIC_TAG];
    for ((label, summary), tag) in dns_primary_rows(settings, &view.state.routing_rules)
        .into_iter()
        .zip(primary_tags)
    {
        let subtitle = summary
            .unwrap_or_else(|| dns_primary_row_missing_note(tag, dns.use_custom_rules).to_string());
        let mut row = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(2.))
            .child(Label::new(label).text_sm());
        for line in subtitle.lines() {
            row = row.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(line.to_string())),
            );
        }
        primary_card = primary_card.child(row);
    }

    let advanced_toggle = tracked_focus_region(
        "dns:advanced-toggle".to_string(),
        Button::new("pref-dns-advanced")
            .ghost()
            .small()
            .disabled(!dns.enabled)
            .label(if view.state.dns_advanced_open {
                tr("Advanced (Hide)")
            } else {
                tr("Advanced (Show)")
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.dns_advanced_open = !this.state.dns_advanced_open;
                if !this.state.dns_advanced_open {
                    this.state.dns_server_editor_open = false;
                    this.state.dns_edit = None;
                }
                cx.notify();
            }))
            .into_any_element(),
        cx,
    )
    .flex_none()
    .into_any_element();
    let mut advanced_card =
        section_card_with_action(tr("Advanced DNS"), None, Some(advanced_toggle), cx);
    if view.state.dns_advanced_open {
        advanced_card = advanced_card
            .child(servers_card)
            .child(dns_rules_card)
            .child(hosts_card)
            .child(dns_advanced_card);
    }

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("DNS Configuration"), None, cx)
                .child(stacked_setting_row(
                    tr("Enable Custom DNS"),
                    None,
                    Switch::new("pref-dns-enabled")
                        .checked(dns.enabled)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.enabled = !next.dns.enabled;
                            if let Err(err) =
                                dns_change_is_valid(&this.state.desktop.settings, &next)
                            {
                                this.state.preferences_error = Some(err);
                                cx.notify();
                                return;
                            }
                            this.state.preferences_error = None;
                            this.commit_dns_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("DNS Strategy"),
                    dns_strategy_family_note(backend),
                    h_flex().w_full().min_w_0().flex_wrap().gap_1().children(
                        [
                            (DnsStrategy::PreferIpv4, "Prefer IPv4"),
                            (DnsStrategy::PreferIpv6, "Prefer IPv6"),
                            (DnsStrategy::Ipv4Only, "IPv4 Only"),
                            (DnsStrategy::Ipv6Only, "IPv6 Only"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (st, lbl))| {
                            Button::new(("pref-dns-strategy", idx))
                                .xsmall()
                                .disabled(!dns.enabled || !view.state.mutations_enabled())
                                .when(st == dns.strategy, |b| b.primary())
                                .when(st != dns.strategy, |b| b.ghost())
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.dns.strategy = st;
                                    if let Err(err) =
                                        dns_change_is_valid(&this.state.desktop.settings, &next)
                                    {
                                        this.state.preferences_error = Some(err);
                                        cx.notify();
                                        return;
                                    }
                                    this.state.preferences_error = None;
                                    this.commit_dns_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                )),
        )
        .child(primary_card)
        .child(advanced_card)
        .child(effective_card)
}

fn render_tun_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let tun = &settings.tun;
    let backend = settings.backend.backend_type;
    let tun_supported = backend != BackendType::V2ray;
    let is_singbox = backend == BackendType::SingBox;
    let is_xray = backend == BackendType::Xray;
    let border = cx.theme().border;
    let ready = view.state.tun_net_admin_ready;
    let cap_message = view
        .state
        .tun_capability_message
        .as_deref()
        .unwrap_or(if ready {
            "Required capabilities detected on backend/helper"
        } else {
            "Grant CAP_NET_ADMIN before enabling TUN mode"
        });
    let grant_visible = view.state.tun_grant_visible;
    let bypass_enabled = is_xray && view.state.bypass_wrapper_ready;
    let bypass_note = if !is_xray {
        tr("Bypass wrapper applies to xray TUN only")
    } else if let Some(note) = &view.state.bypass_wrapper_note {
        note.clone()
    } else {
        tr("Runs a command under v2ray-rs-bypass UID to skip xray TUN")
    };
    let process_note = if !tun_supported {
        tr("TUN requires sing-box or xray")
    } else if !is_singbox {
        tr("xray cannot match TUN traffic by process name")
    } else {
        tr("Exclude processes by executable name or full path")
    };

    let mut exclusions_card = section_card(
        tr("TUN Exclusions"),
        (!tun_supported).then(|| tr("TUN requires sing-box or xray")),
        cx,
    );
    for (idx, route) in tun.exclude_routes.iter().enumerate() {
        let r = route.clone();
        exclusions_card = exclusions_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(format!("CIDR: {route}")).text_sm()),
                )
                .child(tracked_focus_region(
                    format!("tun:exclude-route-del:{idx}"),
                    Button::new(("tun-ex-route-del", idx))
                        .ghost()
                        .xsmall()
                        .disabled(!tun_supported || !view.state.mutations_enabled())
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_routes.retain(|x| x != &r);
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        );
    }
    exclusions_card = exclusions_card.child(
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(
                tracked_focus_region(
                    "tun:exclude-route-input".to_string(),
                    Input::new(&view.inputs.tun_exclude_route),
                    cx,
                )
                .w_full()
                .min_w_0(),
            )
            .child(tracked_focus_region(
                "tun:exclude-route-add".to_string(),
                Button::new("tun-add-exclude-route")
                    .small()
                    .disabled(!tun_supported || !view.state.mutations_enabled())
                    .label(tr("Add Route"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .tun_exclude_route
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.tun.exclude_routes.push(val);
                        if let Err(err) = next.tun.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .tun_exclude_route
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
                cx,
            )),
    );
    for (idx, dom) in tun.exclude_domains.iter().enumerate() {
        let d = dom.clone();
        exclusions_card = exclusions_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(format!("Domain: {dom}")).text_sm()),
                )
                .child(tracked_focus_region(
                    format!("tun:exclude-domain-del:{idx}"),
                    Button::new(("tun-ex-dom-del", idx))
                        .ghost()
                        .xsmall()
                        .disabled(!tun_supported || !view.state.mutations_enabled())
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_domains.retain(|x| x != &d);
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        );
    }
    exclusions_card = exclusions_card.child(
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(
                tracked_focus_region(
                    "tun:exclude-domain-input".to_string(),
                    Input::new(&view.inputs.tun_exclude_domain),
                    cx,
                )
                .w_full()
                .min_w_0(),
            )
            .child(tracked_focus_region(
                "tun:exclude-domain-add".to_string(),
                Button::new("tun-add-exclude-domain")
                    .small()
                    .disabled(!tun_supported || !view.state.mutations_enabled())
                    .label(tr("Add Domain"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .tun_exclude_domain
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.tun.exclude_domains.push(val);
                        if let Err(err) = next.tun.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .tun_exclude_domain
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
                cx,
            )),
    );

    for (idx, proc_name) in tun.exclude_processes.iter().enumerate() {
        let p = proc_name.clone();
        exclusions_card = exclusions_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(format!("Process: {proc_name}")).text_sm()),
                )
                .child(tracked_focus_region(
                    format!("tun:exclude-process-del:{idx}"),
                    Button::new(("tun-ex-proc-del", idx))
                        .ghost()
                        .xsmall()
                        .disabled(!is_singbox || !view.state.mutations_enabled())
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_processes.retain(|x| x != &p);
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        );
    }
    exclusions_card = exclusions_card
        .child(
            Label::new(process_note)
                .text_xs()
                .text_color(cx.theme().muted_foreground),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .flex_wrap()
                .child(
                    tracked_focus_region(
                        "tun:exclude-process-input".to_string(),
                        Input::new(&view.inputs.tun_exclude_process),
                        cx,
                    )
                    .w_full()
                    .min_w_0(),
                )
                .child(tracked_focus_region(
                    "tun:exclude-process-add".to_string(),
                    Button::new("tun-add-exclude-process")
                        .small()
                        .disabled(!is_singbox || !view.state.mutations_enabled())
                        .label(tr("Add Process"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let val = this
                                .inputs
                                .tun_exclude_process
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            if val.is_empty() {
                                return;
                            }
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_processes.push(val);
                            if let Err(err) = next.tun.validate() {
                                this.state.preferences_error = Some(err.to_string());
                                cx.notify();
                                return;
                            }
                            this.state.preferences_error = None;
                            this.inputs
                                .tun_exclude_process
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        );

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("TUN Mode & Privileges"), None, cx)
                .child(stacked_setting_row(
                    tr("CAP_NET_ADMIN Status"),
                    Some(cap_message),
                    Button::new("tun-grant-privs")
                        .when(!ready, |b| b.primary())
                        .when(ready, |b| b.ghost())
                        .small()
                        .disabled(!grant_visible || !view.state.mutations_enabled())
                        .label(if ready {
                            tr("Re-grant Privileges")
                        } else {
                            tr("Grant TUN Privileges")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.state.mutations_enabled() {
                                return;
                            }
                            (this.callbacks.on_grant_privileges)(&mut this.state);
                            cx.notify();
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Enable TUN Mode"),
                    Some(if tun_supported {
                        "Route all system traffic through the virtual interface"
                    } else {
                        "TUN requires sing-box or xray"
                    }),
                    Switch::new("pref-tun-enabled")
                        .checked(tun.enabled)
                        .disabled(!tun_supported || !view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.enabled = !next.tun.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Strict Route"),
                    Some(if tun_supported {
                        "Prevent traffic leaks outside the TUN interface"
                    } else {
                        "TUN requires sing-box or xray"
                    }),
                    Switch::new("pref-tun-strict")
                        .checked(tun.strict_route)
                        .disabled(!tun_supported || !view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.strict_route = !next.tun.strict_route;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("Network Stack"),
                    (!is_singbox).then_some("Stack applies to sing-box only"),
                    h_flex().w_full().min_w_0().gap_1().flex_wrap().children(
                        [
                            (TunStack::System, "System"),
                            (TunStack::Gvisor, "gVisor"),
                            (TunStack::Mixed, "Mixed"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (st, lbl))| {
                            Button::new(("pref-tun-stack", idx))
                                .xsmall()
                                .disabled(!is_singbox || !view.state.mutations_enabled())
                                .when(st == tun.stack, |b| b.primary())
                                .when(st != tun.stack, |b| b.ghost())
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.tun.stack = st;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("DNS Hijack"),
                    (!tun_supported).then_some("TUN requires sing-box or xray"),
                    h_flex().w_full().min_w_0().gap_1().flex_wrap().children(
                        [
                            (DnsHijackMode::Hijack, "Hijack"),
                            (DnsHijackMode::Native, "Native"),
                            (DnsHijackMode::Disabled, "Disabled"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (mode, lbl))| {
                            Button::new(("pref-tun-dns-hijack", idx))
                                .xsmall()
                                .disabled(!tun_supported || !view.state.mutations_enabled())
                                .when(mode == tun.dns_hijack, |b| b.primary())
                                .when(mode != tun.dns_hijack, |b| b.ghost())
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.tun.dns_hijack = mode;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                )),
        )
        .child(
            section_card(tr("Interface & Addressing"), None, cx)
                .child(stacked_setting_row(
                    tr("Interface Name & MTU"),
                    None,
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .child(Input::new(&view.inputs.tun_iface).w_full().min_w_0())
                        .child(Input::new(&view.inputs.tun_mtu).w_full().min_w_0()),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("IPv4 CIDR"),
                    None,
                    Input::new(&view.inputs.tun_v4).w_full().min_w_0(),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("IPv6 CIDR (optional)"),
                    None,
                    Input::new(&view.inputs.tun_v6).w_full().min_w_0(),
                    cx,
                ))
                .child(
                    h_flex().w_full().justify_end().child(tracked_focus_region(
                        "tun:apply".to_string(),
                        Button::new("pref-apply-tun")
                            .primary()
                            .small()
                            .disabled(!tun_supported || !view.state.mutations_enabled())
                            .label(tr("Apply TUN Interface"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let iface =
                                    this.inputs.tun_iface.read(cx).value().trim().to_string();
                                let Ok(mtu) =
                                    this.inputs.tun_mtu.read(cx).value().trim().parse::<u16>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("MTU must be a valid integer"));
                                    cx.notify();
                                    return;
                                };
                                let v4 = this.inputs.tun_v4.read(cx).value().trim().to_string();
                                let v6 = this.inputs.tun_v6.read(cx).value().trim().to_string();
                                let mut next = this.state.desktop.settings.clone();
                                next.tun.interface_name = iface;
                                next.tun.mtu = mtu;
                                next.tun.address_v4 = v4;
                                next.tun.address_v6 = if v6.is_empty() { None } else { Some(v6) };
                                if let Err(err) = next.tun.validate() {
                                    this.state.preferences_error = Some(err.to_string());
                                    cx.notify();
                                    return;
                                }
                                this.state.preferences_error = None;
                                this.state.preferences_feedback = Some(tr("TUN settings saved"));
                                this.commit_settings(next, window, cx);
                            })),
                        cx,
                    )),
                ),
        )
        .child(exclusions_card)
        .child(
            section_card(tr("Run Command with Bypass"), Some(bypass_note), cx).child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        tracked_focus_region(
                            "tun:bypass-input".to_string(),
                            Input::new(&view.inputs.bypass_command),
                            cx,
                        )
                        .w_full()
                        .min_w_0(),
                    )
                    .child(tracked_focus_region(
                        "tun:bypass-run".to_string(),
                        Button::new("tun-run-bypass")
                            .small()
                            .disabled(!bypass_enabled || !view.state.mutations_enabled())
                            .icon(IconName::SquareTerminal)
                            .label(tr("Run"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.state.mutations_enabled() {
                                    return;
                                }
                                let cmd = this
                                    .inputs
                                    .bypass_command
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                if !cmd.is_empty() {
                                    (this.callbacks.on_run_with_bypass)(&mut this.state, cmd);
                                    cx.notify();
                                }
                            })),
                        cx,
                    )),
            ),
        )
}

fn render_antidpi_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let antidpi = &settings.antidpi;
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let ready = view.state.antidpi_caps_ready;

    let mut strategies_card = section_card(
        format!(
            "{} ({})",
            tr("Desync Strategy Chains"),
            antidpi.strategies.len()
        ),
        Some(tr(
            "Empty list uses built-in default desync chains from v2ray-rs-antidpi.",
        )),
        cx,
    );
    if antidpi.strategies.is_empty() {
        strategies_card = strategies_card.child(
            Label::new(tr("Using built-in DEFAULT_CHAINS"))
                .text_xs()
                .text_color(muted),
        );
    } else {
        for (idx, strat) in antidpi.strategies.iter().enumerate() {
            let s = strat.clone();
            strategies_card = strategies_card.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(strat.clone()).text_sm()),
                    )
                    .child(tracked_focus_region(
                        format!("antidpi:strategy-del:{idx}"),
                        Button::new(("antidpi-strat-del", idx))
                            .ghost()
                            .xsmall()
                            .disabled(!view.state.mutations_enabled())
                            .icon(IconName::Delete)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut next = this.state.desktop.settings.clone();
                                next.antidpi.strategies.retain(|x| x != &s);
                                this.commit_settings(next, window, cx);
                            })),
                        cx,
                    )),
            );
        }
    }
    strategies_card = strategies_card.child(
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(
                tracked_focus_region(
                    "antidpi:strategy-input".to_string(),
                    Input::new(&view.inputs.antidpi_strategy),
                    cx,
                )
                .w_full()
                .min_w_0(),
            )
            .child(tracked_focus_region(
                "antidpi:strategy-add".to_string(),
                Button::new("antidpi-add-strategy")
                    .small()
                    .disabled(!view.state.mutations_enabled())
                    .icon(IconName::Plus)
                    .label(tr("Add Chain"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .antidpi_strategy
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.antidpi.strategies.push(val);
                        if let Err(err) = next.antidpi.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .antidpi_strategy
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
                cx,
            )),
    );

    let mut domains_card = section_card(
        format!("{} ({})", tr("Anti-DPI Target Domains"), antidpi.domains.len()),
        Some(tr(
            "Inline domains (and optional hostlist file) to desync; empty matches all outbound TLS/HTTP.",
        )),
        cx,
    )
    .child(stacked_setting_row(
        tr("Hostlist File Path"),
        Some("Optional newline-separated hostlist file passed via --hosts"),
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(Input::new(&view.inputs.antidpi_hostlist_path).w_full().min_w_0())
            .child(
                Button::new("antidpi-save-hostlist")
                    .small()
                    .disabled(!view.state.mutations_enabled())
                    .label(tr("Save"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this
                            .inputs
                            .antidpi_hostlist_path
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let mut next = this.state.desktop.settings.clone();
                        next.antidpi.hostlist_path = if raw.is_empty() { None } else { Some(raw) };
                        if let Err(err) = next.antidpi.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.state.preferences_feedback = Some(tr("Hostlist path saved"));
                        this.commit_settings(next, window, cx);
                    })),
            ),
        cx,
    ));
    for (idx, dom) in antidpi.domains.iter().enumerate() {
        let d = dom.clone();
        domains_card = domains_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(dom.clone()).text_sm()),
                )
                .child(tracked_focus_region(
                    format!("antidpi:domain-del:{idx}"),
                    Button::new(("antidpi-dom-del", idx))
                        .ghost()
                        .xsmall()
                        .disabled(!view.state.mutations_enabled())
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.antidpi.domains.retain(|x| x != &d);
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        );
    }
    domains_card = domains_card.child(
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(
                tracked_focus_region(
                    "antidpi:domain-input".to_string(),
                    Input::new(&view.inputs.antidpi_domain),
                    cx,
                )
                .w_full()
                .min_w_0(),
            )
            .child(tracked_focus_region(
                "antidpi:domain-add".to_string(),
                Button::new("antidpi-add-domain")
                    .small()
                    .disabled(!view.state.mutations_enabled())
                    .icon(IconName::Plus)
                    .label(tr("Add Domain"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .antidpi_domain
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        if let Err(err) = add_antidpi_domain(&mut next.antidpi.domains, &val) {
                            this.state.preferences_error = Some(err);
                            cx.notify();
                            return;
                        }
                        if let Err(err) = next.antidpi.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .antidpi_domain
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
                cx,
            )),
    );

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("Anti-DPI Engine"), None, cx)
                .child(stacked_setting_row(
                    tr("Engine Capabilities"),
                    Some(if ready {
                        "v2ray-rs-antidpi has CAP_NET_ADMIN + CAP_NET_RAW"
                    } else {
                        "Grant helper capabilities to run the NFQUEUE desync engine"
                    }),
                    Button::new("antidpi-grant-privs")
                        .when(!ready, |b| b.primary())
                        .when(ready, |b| b.ghost())
                        .small()
                        .disabled(!view.state.mutations_enabled())
                        .label(tr("Grant Privileges"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.state.mutations_enabled() {
                                return;
                            }
                            (this.callbacks.on_grant_privileges)(&mut this.state);
                            cx.notify();
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Enable Anti-DPI"),
                    Some("Run NFQUEUE DPI circumvention alongside the proxy"),
                    Switch::new("pref-antidpi-enabled")
                        .checked(antidpi.enabled)
                        .disabled(!view.state.mutations_enabled())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.antidpi.enabled = !next.antidpi.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(stacked_setting_row(
                    tr("NFQUEUE Number"),
                    None,
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .flex_wrap()
                        .child(Input::new(&view.inputs.antidpi_queue).w_full().min_w_0())
                        .child(
                            Button::new("antidpi-save-queue")
                                .small()
                                .disabled(!view.state.mutations_enabled())
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let Ok(q) = this
                                        .inputs
                                        .antidpi_queue
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .parse::<u16>()
                                    else {
                                        this.state.preferences_error =
                                            Some(tr("Queue number must be 1..=65535"));
                                        cx.notify();
                                        return;
                                    };
                                    let mut next = this.state.desktop.settings.clone();
                                    next.antidpi.queue = q;
                                    this.state.preferences_error = None;
                                    this.state.preferences_feedback =
                                        Some(tr("Anti-DPI queue saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
        .child(strategies_card)
        .child(domains_card)
}

pub(crate) fn dns_rule_row_subtitle(rule: &DnsRule) -> Result<String, String> {
    validate_dns_rule_match(&rule.match_condition).map_err(|err| err.to_string())?;
    Ok(format!("Server: {}", rule.server_tag))
}

fn format_dns_rule_match(cond: &DnsRuleMatch) -> String {
    match cond {
        DnsRuleMatch::GeoSite { category } => format!("GeoSite: {category}"),
        DnsRuleMatch::DomainSuffix { suffix } => format!("Suffix: {suffix}"),
        DnsRuleMatch::DomainKeyword { keyword } => format!("Keyword: {keyword}"),
        DnsRuleMatch::DomainFull { domain } => format!("Full: {domain}"),
    }
}

fn format_rule_match(cond: &RuleMatch) -> String {
    match cond {
        RuleMatch::GeoIp { country_code } => format!("GeoIP: {country_code}"),
        RuleMatch::GeoSite { category } => format!("GeoSite: {category}"),
        RuleMatch::Domain { pattern } => format!("Domain: {pattern}"),
        RuleMatch::DomainKeyword { keyword } => format!("Keyword: {keyword}"),
        RuleMatch::DomainFull { domain } => format!("Full: {domain}"),
        RuleMatch::IpCidr { cidr } => format!("CIDR: {cidr}"),
        RuleMatch::Protocol { name } => format!("Protocol: {name}"),
        RuleMatch::Port { spec } => format!("Port: {spec}"),
        RuleMatch::Network { spec } => format!("Network: {spec}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RealDelayError, apply_real_delay, dns_change_is_valid, dns_primary_row_missing_note,
        dns_primary_rows, dns_provider_apply_line, dns_rule_row_subtitle, dns_server_notes,
        fakeip_visible, format_dns_protocol,
    };
    use v2ray_rs_core::models::{
        AppSettings, BackendType, DnsProtocol, DnsRule, DnsRuleMatch, DnsServerConfig,
        RoutingRuleSet,
    };

    #[test]
    fn real_delay_apply_rejects_a_bad_url() {
        let settings = AppSettings::default();
        assert_eq!(
            apply_real_delay(&settings, "ftp://x", 700),
            Err(RealDelayError::InvalidUrl)
        );
        assert_eq!(
            apply_real_delay(&settings, "https://example.com", 400),
            Err(RealDelayError::TimeoutTooShort)
        );
        let saved = apply_real_delay(&settings, "https://example.com", 700).unwrap();
        assert_eq!(saved.real_delay.test_url, "https://example.com");
        assert_eq!(saved.real_delay.timeout_ms, 700);
    }

    fn server(protocol: DnsProtocol, address: &str, detour: Option<&str>) -> DnsServerConfig {
        DnsServerConfig {
            tag: "test".to_string(),
            protocol,
            address: address.to_string(),
            port: None,
            detour: detour.map(str::to_string),
        }
    }

    #[test]
    fn format_dns_protocol_labels_all_six_protocols() {
        assert_eq!(format_dns_protocol(DnsProtocol::Udp), "UDP");
        assert_eq!(format_dns_protocol(DnsProtocol::Tcp), "TCP");
        assert_eq!(format_dns_protocol(DnsProtocol::Doh), "DoH");
        assert_eq!(format_dns_protocol(DnsProtocol::Dot), "DoT");
        assert_eq!(format_dns_protocol(DnsProtocol::Doq), "DoQ");
        assert_eq!(format_dns_protocol(DnsProtocol::H3), "H3");
    }

    #[test]
    fn dns_primary_rows_reports_configured_remote_and_domestic() {
        let mut settings = AppSettings::default();
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: "domestic".to_string(),
                protocol: DnsProtocol::Udp,
                address: "223.5.5.5".to_string(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: "extra".to_string(),
                protocol: DnsProtocol::Tcp,
                address: "9.9.9.9".to_string(),
                port: None,
                detour: None,
            },
        ];

        let rows = dns_primary_rows(&settings, &RoutingRuleSet::new());
        assert_eq!(rows[0].0, "Remote");
        assert_eq!(rows[0].1.as_deref(), Some("doh://1.1.1.1:443"));
        assert_eq!(rows[1].0, "Domestic");
        assert_eq!(rows[1].1.as_deref(), Some("udp://223.5.5.5:53"));
    }

    #[test]
    fn dns_primary_rows_missing_uses_gtk_missing_notes() {
        let mut settings = AppSettings::default();
        settings.dns.servers.clear();
        settings.dns.use_custom_rules = false;

        let rows = dns_primary_rows(&settings, &RoutingRuleSet::new());
        assert_eq!(rows[0].1, None);
        assert_eq!(rows[1].1, None);
        assert_eq!(
            dns_primary_row_missing_note("remote", false),
            "Not configured - routing-derived DNS rules for proxied domains are skipped"
        );
        assert_eq!(
            dns_primary_row_missing_note("domestic", false),
            "Not configured - routing-derived DNS rules for direct traffic are skipped"
        );
        assert_eq!(
            dns_primary_row_missing_note("remote", true),
            "Not configured - set up in Advanced"
        );
    }

    #[test]
    fn dns_provider_apply_line_names_provider() {
        assert_eq!(
            dns_provider_apply_line("Cloudflare"),
            "Apply provider \"Cloudflare\"? This replaces your DNS servers."
        );
    }

    #[test]
    fn fakeip_visible_only_for_singbox() {
        assert!(fakeip_visible(BackendType::SingBox));
        assert!(!fakeip_visible(BackendType::Xray));
        assert!(!fakeip_visible(BackendType::V2ray));
    }

    #[test]
    fn dns_server_notes_reports_downgrades() {
        let notes = dns_server_notes(
            &server(DnsProtocol::Dot, "1.1.1.1", None),
            BackendType::Xray,
            false,
        );
        assert_eq!(notes.len(), 1);
        assert!(notes[0].starts_with("Downgraded to DoH on xray"));
    }

    #[test]
    fn dns_server_notes_reports_private_address_proxy_warning() {
        let notes = dns_server_notes(
            &server(DnsProtocol::Udp, "192.168.1.1", Some("proxy")),
            BackendType::SingBox,
            false,
        );
        assert!(
            notes
                .iter()
                .any(|note| note.contains("Set Detour to 'direct'"))
        );
    }

    #[test]
    fn dns_server_notes_empty_for_public_udp_server() {
        let notes = dns_server_notes(
            &server(DnsProtocol::Udp, "1.1.1.1", None),
            BackendType::SingBox,
            false,
        );
        assert!(notes.is_empty());
    }

    #[test]
    fn dns_rule_row_subtitle_reports_server_for_valid_rule() {
        let rule = DnsRule {
            match_condition: DnsRuleMatch::DomainSuffix {
                suffix: "example.com".to_string(),
            },
            server_tag: "remote".to_string(),
        };
        assert_eq!(
            dns_rule_row_subtitle(&rule),
            Ok("Server: remote".to_string())
        );
    }

    #[test]
    fn dns_change_is_valid_accepts_valid_rejects_invalid_and_allows_repair() {
        let saved = AppSettings::default();
        let mut valid = saved.clone();
        valid.dns.enabled = true;
        assert!(dns_change_is_valid(&saved, &valid).is_ok());

        let mut invalid = saved.clone();
        invalid.dns.enabled = true;
        invalid.dns.servers.clear();
        assert_eq!(
            dns_change_is_valid(&saved, &invalid),
            Err("DNS: dns enabled but no servers configured".to_string())
        );

        let mut bad_subnet = saved.clone();
        bad_subnet.dns.client_subnet = Some("not-a-subnet".to_string());
        let err = dns_change_is_valid(&saved, &bad_subnet).unwrap_err();
        assert!(err.starts_with("DNS: Client Subnet: "), "{err}");

        let mut legacy = saved.clone();
        legacy.dns.client_subnet = Some("not-a-subnet".to_string());
        assert!(dns_change_is_valid(&legacy, &legacy).is_ok());
        let mut repaired = legacy.clone();
        repaired.dns.enabled = true;
        assert!(dns_change_is_valid(&legacy, &repaired).is_ok());
        let mut still_invalid = invalid.clone();
        still_invalid.dns.client_subnet = Some("not-a-subnet".to_string());
        assert!(dns_change_is_valid(&invalid, &still_invalid).is_err());
        assert!(dns_change_is_valid(&invalid, &valid).is_ok());
    }

    #[test]
    fn dns_rule_row_subtitle_reports_validation_error() {
        let rule = DnsRule {
            match_condition: DnsRuleMatch::DomainSuffix {
                suffix: "bad domain".to_string(),
            },
            server_tag: "remote".to_string(),
        };
        assert_eq!(
            dns_rule_row_subtitle(&rule),
            Err("invalid domain suffix: bad domain".to_string())
        );
    }

    #[test]
    fn antidpi_domain_add_normalizes_and_rejects_duplicates_and_invalid() {
        let mut domains = vec!["example.com".to_string()];
        let err = super::add_antidpi_domain(&mut domains, "  EXAMPLE.COM.  ").unwrap_err();
        assert!(err.contains("duplicate"), "unexpected error: {err}");
        assert_eq!(domains, vec!["example.com".to_string()]);
        super::add_antidpi_domain(&mut domains, "  Sub.Example.Org. ").unwrap();
        assert_eq!(
            domains,
            vec!["example.com".to_string(), "sub.example.org".to_string()]
        );
        assert!(super::add_antidpi_domain(&mut domains, "bad domain!").is_err());
    }

    #[test]
    fn dns_strategy_change_rejects_invalid_dns_config() {
        let saved = AppSettings::default();
        let mut next = saved.clone();
        next.dns.enabled = true;
        next.dns.servers.clear();
        next.dns.strategy = v2ray_rs_core::models::DnsStrategy::Ipv4Only;
        assert!(dns_change_is_valid(&saved, &next).is_err());
    }
}
