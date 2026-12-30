//! GPUI shell view and presentation state built on `gpui-kit`.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    Disableable, IconName, Sizable as _, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;
use v2ray_rs_core::backend::DetectedBackend;
use v2ray_rs_core::geo_probe::AvailabilityVerdict;
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, DnsProtocol, EgressSample, ManualNode, Preset,
    ProxyNode, RoutingRuleSet, RuleAction, Subscription, SubscriptionNode, SubscriptionSource,
    ThemePreference, VerdictRecord,
};
use v2ray_rs_core::resolve::LatencySnapshot;

use crate::desktop::bridge::{BridgePhase, RECONNECT_MAX_ATTEMPTS};
use crate::desktop::privileges::{BYPASS_USER, BypassProbe};
use crate::desktop::{
    Desktop, LatencyWriteState, ProbeKind, ProbeSample, ProbeTarget, ProcessState,
    current_probe_targets,
};
use crate::gpui_app::lifecycle::{BoundedLogView, WindowLifecycle};
use crate::gpui_app::preferences::{DnsRuleMatchKind, RuleMatchKind, render_preferences_modal};
use crate::gpui_app::theme;
use crate::gpui_app::workflows::{DnsDetourChoice, SourcesWorkflow};
use crate::i18n::tr;
use crate::workspace::SettingsBaseline;

gpui_kit::actions!(
    v2ray_rs_ui,
    [
        CloseModalOrForm,
        OpenPreferences,
        QuitApp,
        SubListTabNext,
        SubListTabPrev
    ]
);

/// Registers global GPUI keybindings (`Esc`, `Ctrl+,`, `Ctrl+Q`).
pub fn bind_global_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseModalOrForm, None),
        KeyBinding::new("ctrl-,", OpenPreferences, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("tab", SubListTabNext, Some("SubList")),
        KeyBinding::new("shift-tab", SubListTabPrev, Some("SubList")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTab {
    Subscriptions,
    Nodes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NodeFilterMode {
    #[default]
    All,
    Enabled,
    Reachable,
}

impl NodeFilterMode {
    pub const ALL: [Self; 3] = [Self::All, Self::Enabled, Self::Reachable];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Enabled => "Enabled",
            Self::Reachable => "Reachable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferencesSection {
    System,
    Network,
    Routing,
    Dns,
    Tun,
    AntiDpi,
}

impl PreferencesSection {
    pub const ALL: [Self; 6] = [
        Self::System,
        Self::Network,
        Self::Routing,
        Self::Dns,
        Self::Tun,
        Self::AntiDpi,
    ];

    pub fn label(self) -> String {
        match self {
            Self::System => tr("System"),
            Self::Network => tr("Network"),
            Self::Routing => tr("Routing"),
            Self::Dns => tr("DNS"),
            Self::Tun => tr("TUN"),
            Self::AntiDpi => tr("Anti-DPI"),
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::System => IconName::Settings,
            Self::Network => IconName::Network,
            Self::Routing => IconName::Map,
            Self::Dns => IconName::Globe,
            Self::Tun => IconName::Cpu,
            Self::AntiDpi => IconName::Settings2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalView {
    None,
    Preferences(PreferencesSection),
    ConfigPreview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimarySurface {
    Workspace,
    Onboarding,
    SettingsRepair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsEditKind {
    Server,
    Rule,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsEditKey {
    Tag(String),
    RuleIndex(usize),
    Host { domain: String, ip: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsEditTarget {
    pub kind: DnsEditKind,
    pub key: DnsEditKey,
    pub revision: u64,
}

pub(crate) struct ProbeInputs<'a> {
    pub(crate) targets: &'a [ProbeTarget],
    pub(crate) kind: ProbeKind,
    pub(crate) delays: &'a [(Uuid, Option<u64>)],
    pub(crate) egress: &'a [(Uuid, Option<EgressSample>)],
    pub(crate) verdicts: &'a [(Uuid, HashMap<String, VerdictRecord>)],
    pub(crate) revision: u64,
}

#[derive(Debug, Clone)]
pub(crate) enum SubscriptionMutation {
    UpdateMeta {
        id: Uuid,
        name: String,
        source: SubscriptionSource,
    },
    SetUseImportedProfile {
        id: Uuid,
        use_imported_profile: bool,
    },
    SetEnabled {
        id: Uuid,
        enabled: bool,
    },
    SetNodeEnabled {
        sub_id: Uuid,
        node_id: Uuid,
        enabled: bool,
    },
    MoveSubscription {
        source_id: Uuid,
        target_id: Uuid,
        expected_revision: u64,
    },
    MoveSubscriptionStep {
        id: Uuid,
        delta: isize,
        expected_revision: u64,
    },
    MoveNode {
        sub_id: Uuid,
        source_node: Uuid,
        target_node: Uuid,
        expected_revision: u64,
    },
    Delete(Uuid),
    SortByLatency(Uuid),
}

fn reorder_by_id<T>(
    items: &mut Vec<T>,
    id_of: impl Fn(&T) -> Uuid,
    source_id: Uuid,
    target_id: Uuid,
) -> bool {
    if source_id == target_id {
        return false;
    }
    let Some(from) = items.iter().position(|item| id_of(item) == source_id) else {
        return false;
    };
    let Some(to) = items.iter().position(|item| id_of(item) == target_id) else {
        return false;
    };
    let moved = items.remove(from);
    items.insert(to, moved);
    true
}

pub(crate) fn apply_subscription_mutations(
    target: &mut Vec<Subscription>,
    mutations: &[SubscriptionMutation],
) {
    for mutation in mutations {
        match mutation {
            SubscriptionMutation::UpdateMeta { id, name, source } => {
                if let Some(slot) = target.iter_mut().find(|sub| sub.id == *id) {
                    slot.name = name.clone();
                    slot.source = source.clone();
                }
            }
            SubscriptionMutation::SetUseImportedProfile {
                id,
                use_imported_profile,
            } => {
                if let Some(slot) = target.iter_mut().find(|sub| sub.id == *id) {
                    slot.use_imported_profile = *use_imported_profile;
                }
            }
            SubscriptionMutation::SetEnabled { id, enabled } => {
                if let Some(slot) = target.iter_mut().find(|sub| sub.id == *id) {
                    slot.enabled = *enabled;
                }
            }
            SubscriptionMutation::SetNodeEnabled {
                sub_id,
                node_id,
                enabled,
            } => {
                if let Some(node) = target
                    .iter_mut()
                    .find(|sub| sub.id == *sub_id)
                    .and_then(|sub| sub.nodes.iter_mut().find(|node| node.id == *node_id))
                {
                    node.enabled = *enabled;
                }
            }
            SubscriptionMutation::MoveSubscription {
                source_id,
                target_id,
                expected_revision: _,
            } => {
                reorder_by_id(target, |sub| sub.id, *source_id, *target_id);
            }
            SubscriptionMutation::MoveSubscriptionStep {
                id,
                delta,
                expected_revision: _,
            } => {
                if let Some(pos) = target.iter().position(|sub| sub.id == *id) {
                    let next = pos as isize + delta;
                    if next >= 0 && (next as usize) < target.len() {
                        target.swap(pos, next as usize);
                    }
                }
            }
            SubscriptionMutation::MoveNode {
                sub_id,
                source_node,
                target_node,
                expected_revision: _,
            } => {
                if let Some(sub) = target.iter_mut().find(|sub| sub.id == *sub_id) {
                    reorder_by_id(&mut sub.nodes, |node| node.id, *source_node, *target_node);
                }
            }
            SubscriptionMutation::Delete(id) => {
                target.retain(|sub| sub.id != *id);
            }
            SubscriptionMutation::SortByLatency(id) => {
                if let Some(sub) = target.iter_mut().find(|sub| sub.id == *id) {
                    sub.nodes.sort_by_key(|node| {
                        node.last_real_delay_ms
                            .or(node.last_latency_ms)
                            .unwrap_or(u64::MAX)
                    });
                }
            }
        }
    }
}

fn is_http_url(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://")
        || bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://")
}

fn validate_subscription_source(raw_url: &str) -> Result<SubscriptionSource, String> {
    if is_http_url(raw_url) {
        let host = raw_url
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
            .unwrap_or_default();
        if host.trim().is_empty() {
            return Err(tr("Subscription URL is missing a host"));
        }
        Ok(SubscriptionSource::Url {
            url: raw_url.to_string(),
        })
    } else {
        Ok(SubscriptionSource::File {
            path: raw_url.to_string(),
        })
    }
}

/// Complete toolkit-independent state driving [`ShellView`].
pub struct ShellState {
    pub desktop: Desktop,
    pub lifecycle: WindowLifecycle,
    pub surface: PrimarySurface,
    pub active_tab: SourceTab,
    pub modal: ModalView,
    pub menu_open: bool,
    pub subscriptions: Vec<Subscription>,
    pub manual_nodes: Vec<ManualNode>,
    pub routing_rules: RoutingRuleSet,
    pub custom_presets: Vec<Preset>,
    pub expanded_subs: HashSet<Uuid>,
    pub logs: BoundedLogView,
    pub config_preview_json: String,
    pub config_preview_redacted: String,
    pub config_preview_path: String,
    pub repair_error: Option<String>,
    pub routing_repair_error: Option<String>,
    pub subscriptions_repair_error: Option<String>,
    pub manual_nodes_repair_error: Option<String>,
    pub status_notice: Option<String>,
    pub discard_confirmed: bool,
    pub discard_in_flight: bool,
    pub discard_sequence: u64,
    pub detected_backends: Vec<DetectedBackend>,
    pub tun_net_admin_ready: bool,
    pub antidpi_caps_ready: bool,
    pub tun_capability_message: Option<String>,
    pub tun_grant_visible: bool,
    pub bypass_wrapper_ready: bool,
    pub bypass_wrapper_note: Option<String>,
    pub tun_marker_present: bool,
    pub connect_after_flush: bool,
    pub barrier_after_collections: bool,
    pub themes_dir_display: String,
    pub adding_subscription: bool,
    pub adding_manual_node: bool,
    pub editing_subscription: Option<Uuid>,
    pub editing_manual_node: Option<Uuid>,
    pub refreshing_subs: HashSet<Uuid>,
    pub pinging_subs: HashSet<Uuid>,
    pub real_delay_subs: HashSet<Uuid>,
    pub availability_subs: HashSet<Uuid>,
    pub node_egress: HashMap<ConnectionNodeRef, EgressSample>,
    pub node_tcp_latency: HashMap<ConnectionNodeRef, u64>,
    pub node_real_delay: HashMap<ConnectionNodeRef, u64>,
    pub node_verdicts: HashMap<ConnectionNodeRef, HashMap<String, VerdictRecord>>,
    pub active_node: Option<ConnectionNodeRef>,
    pub filter_mode: NodeFilterMode,
    pub filter_query: String,
    pub sources: SourcesWorkflow,
    pub committed_subscriptions: Vec<Subscription>,
    pub subscriptions_committed_revision: u64,
    pub subscriptions_save_revision: u64,
    pub pending_subscriptions_save: Option<u64>,
    pub pending_subscription_saves: HashMap<u64, Vec<Subscription>>,
    pub(crate) pending_subscription_mutations: Vec<SubscriptionMutation>,
    pub(crate) pending_sub_mutation_batches: HashMap<u64, Vec<SubscriptionMutation>>,
    pub subscriptions_rolled_back: bool,
    pub committed_manual_nodes: Vec<ManualNode>,
    pub manual_nodes_committed_revision: u64,
    pub manual_nodes_save_revision: u64,
    pub pending_manual_nodes_save: Option<u64>,
    pub pending_manual_nodes_saves: HashMap<u64, Vec<ManualNode>>,
    pub manual_nodes_rolled_back: bool,
    pub last_save_error: Option<String>,
    pub add_rule_match_kind: RuleMatchKind,
    pub add_rule_action: RuleAction,
    pub add_dns_protocol: DnsProtocol,
    pub add_dns_rule_kind: DnsRuleMatchKind,
    pub add_dns_detour: DnsDetourChoice,
    pub dns_edit: Option<DnsEditTarget>,
    pub dns_return_focus: Option<String>,
    pub dns_delete_confirm_tag: Option<String>,
    pub dns_provider_picker_open: bool,
    pub dns_pending_provider: Option<usize>,
    pub dns_advanced_open: bool,
    pub dns_server_editor_open: bool,
    pub add_dns_rule_server: Option<String>,
    pub dns_revision: u64,
    pub preferences_feedback: Option<String>,
    pub preferences_error: Option<String>,
    pub committed_settings: AppSettings,
    pub settings_baseline: SettingsBaseline,
    pub pending_feedback: HashMap<u64, String>,
    pub settings_receipt_floor: u64,
    pub inputs_stale: bool,
    pub confirming_operator_recovery: bool,
    pub missing_geodata_notice: bool,
    pub downloading_geodata: bool,
}

impl ShellState {
    pub fn new(settings: AppSettings) -> Self {
        let mut desktop = Desktop::new(settings.clone());
        let committed_settings = settings;
        let settings_baseline = SettingsBaseline::new(&committed_settings);
        desktop.has_active_nodes = true;
        Self {
            desktop,
            lifecycle: WindowLifecycle::new(committed_settings.minimize_to_tray, false, false),
            surface: PrimarySurface::Workspace,
            active_tab: SourceTab::Subscriptions,
            modal: ModalView::None,
            menu_open: false,
            subscriptions: Vec::new(),
            manual_nodes: Vec::new(),
            routing_rules: RoutingRuleSet::new(),
            custom_presets: Vec::new(),
            expanded_subs: HashSet::new(),
            logs: BoundedLogView::default(),
            config_preview_json: "{}".to_string(),
            config_preview_redacted: "{}".to_string(),
            config_preview_path: "/run/v2ray-rs/generated/xray.json".to_string(),
            repair_error: None,
            routing_repair_error: None,
            subscriptions_repair_error: None,
            manual_nodes_repair_error: None,
            status_notice: None,
            discard_confirmed: false,
            discard_in_flight: false,
            discard_sequence: 0,
            detected_backends: Vec::new(),
            tun_net_admin_ready: false,
            antidpi_caps_ready: false,
            tun_capability_message: None,
            tun_grant_visible: false,
            bypass_wrapper_ready: false,
            bypass_wrapper_note: None,
            tun_marker_present: false,
            connect_after_flush: false,
            barrier_after_collections: false,
            themes_dir_display: "~/.config/v2ray-rs/themes".to_string(),
            adding_subscription: false,
            adding_manual_node: false,
            editing_subscription: None,
            editing_manual_node: None,
            refreshing_subs: HashSet::new(),
            pinging_subs: HashSet::new(),
            real_delay_subs: HashSet::new(),
            availability_subs: HashSet::new(),
            node_egress: HashMap::new(),
            node_tcp_latency: HashMap::new(),
            node_real_delay: HashMap::new(),
            node_verdicts: HashMap::new(),
            active_node: None,
            filter_mode: NodeFilterMode::All,
            filter_query: String::new(),
            sources: SourcesWorkflow::default(),
            committed_subscriptions: Vec::new(),
            subscriptions_committed_revision: 0,
            subscriptions_save_revision: 0,
            pending_subscriptions_save: None,
            pending_subscription_saves: HashMap::new(),
            pending_subscription_mutations: Vec::new(),
            pending_sub_mutation_batches: HashMap::new(),
            subscriptions_rolled_back: false,
            committed_manual_nodes: Vec::new(),
            manual_nodes_committed_revision: 0,
            manual_nodes_save_revision: 0,
            pending_manual_nodes_save: None,
            pending_manual_nodes_saves: HashMap::new(),
            manual_nodes_rolled_back: false,
            last_save_error: None,
            add_rule_match_kind: RuleMatchKind::Domain,
            add_rule_action: RuleAction::Proxy,
            add_dns_protocol: DnsProtocol::Doh,
            add_dns_rule_kind: DnsRuleMatchKind::DomainSuffix,
            add_dns_detour: DnsDetourChoice::Default,
            dns_edit: None,
            dns_return_focus: None,
            dns_delete_confirm_tag: None,
            dns_provider_picker_open: false,
            dns_pending_provider: None,
            dns_advanced_open: false,
            dns_server_editor_open: false,
            add_dns_rule_server: None,
            dns_revision: 0,
            preferences_feedback: None,
            preferences_error: None,
            committed_settings,
            settings_baseline,
            pending_feedback: HashMap::new(),
            settings_receipt_floor: 0,
            inputs_stale: false,
            confirming_operator_recovery: false,
            missing_geodata_notice: false,
            downloading_geodata: false,
        }
    }

    pub fn connect_button_label(&self) -> String {
        match self.desktop.process_state {
            ProcessState::Running | ProcessState::Starting | ProcessState::Stopping => {
                tr("Disconnect")
            }
            ProcessState::Stopped | ProcessState::Error { .. } => tr("Connect"),
        }
    }

    pub fn connect_button_is_destructive(&self) -> bool {
        matches!(
            self.desktop.process_state,
            ProcessState::Running | ProcessState::Starting | ProcessState::Stopping
        )
    }

    pub fn mutations_enabled(&self) -> bool {
        self.desktop.can_mutate() && !self.discard_in_flight
    }

    pub fn connect_button_enabled(&self) -> bool {
        if !self.desktop.can_mutate() {
            return false;
        }
        if self.desktop.cleanup_pending
            || self.desktop.pending_exit
            || self.desktop.exit_issued
            || matches!(self.desktop.process_state, ProcessState::Stopping)
        {
            return false;
        }
        if matches!(
            self.desktop.process_state,
            ProcessState::Running | ProcessState::Starting
        ) {
            return true;
        }
        self.desktop.has_active_nodes && self.desktop.button_sensitive
    }

    pub fn status_text(&self) -> String {
        if self.desktop.cleanup_pending {
            return if self.desktop.cleanup_recovery {
                tr("Manual recovery required")
            } else {
                tr("Cleanup failed; session rules may remain installed")
            };
        }
        if let Some(error) = &self.desktop.bridge_error {
            return format!("{}: {error}", tr("Daemon error"));
        }
        match self.desktop.phase {
            BridgePhase::Connecting => return tr("Connecting to daemon..."),
            BridgePhase::Syncing => return tr("Syncing workspace..."),
            BridgePhase::Reconnecting { attempt } => {
                return format!(
                    "{} ({}/{})",
                    tr("Reconnecting"),
                    attempt,
                    RECONNECT_MAX_ATTEMPTS
                );
            }
            BridgePhase::Failed { .. } => return tr("Daemon unavailable"),
            BridgePhase::Ready => {}
        }
        match &self.desktop.process_state {
            ProcessState::Stopped => tr("Disconnected"),
            ProcessState::Starting => tr("Starting..."),
            ProcessState::Running => {
                if let Some(meta) = &self.desktop.connection_status {
                    format!("{} — {}", tr("Connected"), meta.node_name)
                } else {
                    tr("Connected")
                }
            }
            ProcessState::Stopping => tr("Stopping..."),
            ProcessState::Error { message } => format!("{}: {message}", tr("Error")),
        }
    }

    pub fn bridge_retry_visible(&self) -> bool {
        !matches!(self.desktop.phase, BridgePhase::Ready) || self.desktop.bridge_error.is_some()
    }

    pub fn toggle_source_tab(&mut self, tab: SourceTab) {
        self.active_tab = tab;
    }

    pub fn open_preferences(&mut self, section: PreferencesSection) {
        self.menu_open = false;
        self.preferences_feedback = None;
        self.preferences_error = self.desktop.routing_save_error.clone();
        self.settings_baseline = SettingsBaseline::new(&self.committed_settings);
        self.modal = ModalView::Preferences(section);
    }

    pub fn open_config_preview(&mut self) {
        self.menu_open = false;
        self.lifecycle.drafts.preview_revealed = false;
        self.modal = ModalView::ConfigPreview;
    }

    pub fn clear_dns_edit(&mut self) {
        self.dns_edit = None;
        self.dns_return_focus = None;
        self.dns_delete_confirm_tag = None;
        self.dns_provider_picker_open = false;
        self.dns_pending_provider = None;
        self.dns_server_editor_open = false;
        self.add_dns_detour = DnsDetourChoice::Default;
        self.add_dns_rule_server = None;
    }

    pub fn close_modal(&mut self) {
        self.lifecycle.drafts.preview_revealed = false;
        self.preferences_feedback = None;
        self.preferences_error = self.desktop.routing_save_error.clone();
        self.clear_dns_edit();
        self.modal = ModalView::None;
    }

    pub fn clear_logs(&mut self) {
        self.logs.clear();
    }

    pub fn append_log_batch(&mut self, batch: Vec<String>) {
        self.logs.append_batch(batch);
    }

    pub fn append_workload_log_batch(&mut self, batch: impl IntoIterator<Item = String>) {
        self.logs.append_batch(batch);
    }

    pub fn request_discard_restart(&mut self) {
        if self.desktop.restart_required && !self.discard_in_flight {
            self.discard_sequence = self.desktop.settings_seq;
            self.discard_confirmed = true;
            self.discard_in_flight = true;
        }
    }

    pub fn complete_discard(&mut self, result: Result<(), String>) {
        self.discard_in_flight = false;
        self.discard_confirmed = false;
        match result {
            Ok(()) => {
                self.desktop.clear_restart_flow();
                self.status_notice = Some(tr("Pending runtime changes discarded"));
            }
            Err(err) => {
                self.preferences_error = Some(err);
            }
        }
    }

    pub fn complete_onboarding(&mut self, backend: BackendType) {
        self.desktop.settings.backend.backend_type = backend;
        self.desktop.settings.onboarding_complete = true;
        self.surface = PrimarySurface::Workspace;
    }

    pub fn confirm_settings_repair(&mut self) {
        self.desktop.settings = AppSettings::default();
        self.desktop.settings_save_error = None;
        self.pending_feedback.clear();
        self.lifecycle.minimize_to_tray = self.desktop.settings.minimize_to_tray;
        self.committed_settings = self.desktop.settings.clone();
        self.settings_baseline = SettingsBaseline::new(&self.committed_settings);
        self.repair_error = None;
        if self.desktop.settings_save_error.is_none() && self.desktop.routing_save_error.is_none() {
            self.lifecycle.drafts.failed_save_error = None;
        }
        if self.routing_repair_error.is_none() {
            self.surface = PrimarySurface::Workspace;
        }
        self.status_notice = Some(tr("Settings reset to defaults"));
    }

    pub fn confirm_routing_repair(&mut self) {
        self.routing_rules = RoutingRuleSet::new();
        if let Some(error) = self.desktop.routing_save_error.take() {
            if self.preferences_error.as_deref() == Some(error.as_str()) {
                self.preferences_error = None;
            }
            if self.status_notice.as_deref() == Some(error.as_str()) {
                self.status_notice = None;
            }
        }
        self.routing_repair_error = None;
        if self.desktop.settings_save_error.is_none() && self.desktop.routing_save_error.is_none() {
            self.lifecycle.drafts.failed_save_error = None;
        }
        if self.repair_error.is_none() {
            self.surface = PrimarySurface::Workspace;
        }
        self.status_notice = Some(tr("Routing rules reset to defaults"));
    }

    pub fn confirm_subscriptions_repair(&mut self) {
        self.subscriptions.clear();
        self.expanded_subs.clear();
        self.subscriptions_repair_error = None;
        self.sync_save_baselines();
        self.recompute_active_nodes();
        self.bump_collection_revision();
        self.status_notice = Some(tr("Subscriptions reset to empty list"));
    }

    pub fn confirm_manual_nodes_repair(&mut self) {
        self.manual_nodes.clear();
        self.manual_nodes_repair_error = None;
        self.sync_save_baselines();
        self.recompute_active_nodes();
        self.bump_collection_revision();
        self.status_notice = Some(tr("Manual nodes reset to empty list"));
    }

    pub(crate) fn apply_bypass_probe(&mut self, probe: BypassProbe) {
        if !probe.wrapper_on_disk {
            self.bypass_wrapper_ready = false;
            self.bypass_wrapper_note = Some(tr(
                "v2ray-rs-run is not installed; install the distribution package to launch bypassed commands",
            ));
        } else if !probe.bypass_user_exists {
            self.bypass_wrapper_ready = false;
            self.bypass_wrapper_note = Some(format!(
                "{} `{}` {}",
                tr("System user"),
                BYPASS_USER,
                tr("is missing; install or repair the distribution package")
            ));
        } else {
            self.bypass_wrapper_ready = true;
            self.bypass_wrapper_note = None;
        }
    }

    pub fn tun_active_for_probes(&self) -> bool {
        self.tun_marker_present
            || (matches!(
                self.desktop.process_state,
                ProcessState::Starting | ProcessState::Running | ProcessState::Stopping
            ) && self
                .desktop
                .launched
                .as_ref()
                .is_some_and(|launched| launched.tun_enabled))
    }

    pub fn real_delay_available(&self) -> bool {
        self.desktop.settings.real_delay.enabled
            && self
                .desktop
                .settings
                .backend
                .backend_type
                .supports_real_delay()
    }

    fn keep_newer_last_success(next: &mut AppSettings, current: &AppSettings) {
        let preserve = match (&current.last_success, &next.last_success) {
            (Some(current), Some(next)) => current.connected_at > next.connected_at,
            (Some(_), None) => true,
            _ => false,
        };
        if preserve {
            next.last_success = current.last_success.clone();
        }
    }

    /// Reconciles one committed settings receipt. Returns true when the
    /// transaction succeeded and dependents of the committed settings should
    /// refresh.
    pub fn on_settings_saved(
        &mut self,
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    ) -> bool {
        self.on_settings_saved_with_committed(seq, result, None)
    }

    pub fn on_settings_saved_with_committed(
        &mut self,
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
        durable_override: Option<AppSettings>,
    ) -> bool {
        self.desktop.finish_settings_write(seq);
        if seq <= self.settings_receipt_floor {
            self.pending_feedback.remove(&seq);
            return false;
        }
        let has_newer_pending = self
            .desktop
            .settings_writes_in_flight
            .last()
            .is_some_and(|&pending| pending > seq);
        match result {
            Ok(committed) => {
                self.desktop.note_settings_saved(seq);
                if self.desktop.settings_save_error.is_none()
                    && self.desktop.routing_save_error.is_none()
                {
                    self.lifecycle.drafts.failed_save_error = None;
                }
                let feedback = self.pending_feedback.remove(&seq).unwrap_or_default();
                if seq == self.desktop.settings_saved_seq {
                    self.committed_settings = (*committed).clone();
                    if !feedback.is_empty() {
                        self.preferences_feedback = Some(feedback);
                    }
                    if !has_newer_pending {
                        let mut adopted = (*committed).clone();
                        Self::keep_newer_last_success(&mut adopted, &self.desktop.settings);
                        self.desktop.adopt_committed_settings(seq, &adopted);
                        self.lifecycle.minimize_to_tray = self.desktop.settings.minimize_to_tray;
                    }
                    if self.desktop.settings_save_error.is_none() {
                        self.preferences_error = None;
                    }
                    true
                } else {
                    false
                }
            }
            Err(err) => {
                let failed_latest = self.desktop.note_settings_failed(seq, &err);
                self.pending_feedback.remove(&seq);
                if failed_latest && !has_newer_pending {
                    let durable =
                        durable_override.unwrap_or_else(|| self.settings_baseline.current());
                    if durable != self.committed_settings {
                        self.committed_settings = durable;
                    }
                    self.lifecycle.minimize_to_tray = self.committed_settings.minimize_to_tray;
                    self.preferences_error =
                        Some(format!("{}: {err}", tr("Failed to save settings")));
                    self.preferences_feedback = None;
                    self.inputs_stale = true;
                }
                false
            }
        }
    }

    pub fn moves_blocked(&self) -> bool {
        !self.filter_query.trim().is_empty() || self.filter_mode != NodeFilterMode::All
    }

    fn node_reachable_with(&self, node_ref: ConnectionNodeRef, stored_sample: bool) -> bool {
        stored_sample
            || self.node_tcp_latency.contains_key(&node_ref)
            || self.node_real_delay.contains_key(&node_ref)
            || self.node_verdicts.get(&node_ref).is_some_and(|verdicts| {
                verdicts
                    .values()
                    .any(|verdict| verdict.result == AvailabilityVerdict::Available)
            })
    }

    #[cfg(test)]
    pub fn node_reachable(&self, node_ref: ConnectionNodeRef) -> bool {
        let stored_sample = match node_ref {
            ConnectionNodeRef::Subscription {
                subscription_id,
                node_id,
            } => self
                .subscriptions
                .iter()
                .find(|sub| sub.id == subscription_id)
                .and_then(|sub| sub.nodes.iter().find(|node| node.id == node_id))
                .is_some_and(|node| {
                    node.last_latency_ms.is_some() || node.last_real_delay_ms.is_some()
                }),
            ConnectionNodeRef::Manual { .. } => false,
        };
        self.node_reachable_with(node_ref, stored_sample)
    }

    fn node_visible_with(
        &self,
        enabled: bool,
        node: &ProxyNode,
        reachable: impl FnOnce() -> bool,
    ) -> bool {
        let query = self.filter_query.trim().to_lowercase();
        if !query.is_empty() && !node_matches_query(node, &query) {
            return false;
        }
        match self.filter_mode {
            NodeFilterMode::All => true,
            NodeFilterMode::Enabled => enabled,
            NodeFilterMode::Reachable => reachable(),
        }
    }

    #[cfg(test)]
    pub fn node_visible(
        &self,
        node_ref: ConnectionNodeRef,
        enabled: bool,
        node: &ProxyNode,
    ) -> bool {
        self.node_visible_with(enabled, node, || self.node_reachable(node_ref))
    }

    pub fn subscription_node_visible(&self, sub_id: Uuid, node: &SubscriptionNode) -> bool {
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: node.id,
        };
        let stored_sample = node.last_latency_ms.is_some() || node.last_real_delay_ms.is_some();
        self.node_visible_with(node.enabled, &node.node, || {
            self.node_reachable_with(node_ref, stored_sample)
        })
    }

    pub fn manual_node_visible(&self, node: &ManualNode) -> bool {
        let node_ref = ConnectionNodeRef::Manual { node_id: node.id };
        self.node_visible_with(node.enabled, &node.node, || {
            self.node_reachable_with(node_ref, false)
        })
    }

    pub fn apply_tcp_probe(&mut self, node_ref: ConnectionNodeRef, latency_ms: Option<u64>) {
        if let Some(ms) = latency_ms {
            self.node_tcp_latency.insert(node_ref, ms);
        } else {
            self.node_tcp_latency.remove(&node_ref);
        }
        if let ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } = node_ref
            && let Some(node) = self
                .subscriptions
                .iter_mut()
                .find(|sub| sub.id == subscription_id)
                .and_then(|sub| sub.nodes.iter_mut().find(|node| node.id == node_id))
        {
            node.last_latency_ms = latency_ms;
        }
    }

    pub(crate) fn apply_probe_results(
        &mut self,
        sub_id: Uuid,
        inputs: ProbeInputs<'_>,
        latency_writes: &Arc<Mutex<LatencyWriteState>>,
    ) -> Vec<(ConnectionNodeRef, ProbeSample)> {
        let ProbeInputs {
            targets,
            kind,
            delays,
            egress,
            verdicts,
            revision,
        } = inputs;
        let delay_by_id: HashMap<Uuid, Option<u64>> = delays.iter().copied().collect();
        let egress_by_id: HashMap<Uuid, &EgressSample> = egress
            .iter()
            .filter_map(|(node_id, sample)| sample.as_ref().map(|sample| (*node_id, sample)))
            .collect();
        let verdicts_by_id: HashMap<Uuid, &HashMap<String, VerdictRecord>> = verdicts
            .iter()
            .map(|(node_id, map)| (*node_id, map))
            .collect();
        let mut accepted = Vec::new();
        {
            let Some(sub) = self.subscriptions.iter().find(|sub| sub.id == sub_id) else {
                return Vec::new();
            };
            let mut writes = latency_writes.lock().unwrap();
            for (_, target) in current_probe_targets(sub, targets) {
                let Some(delay) = delay_by_id.get(&target.node_id).copied() else {
                    continue;
                };
                let key = ConnectionNodeRef::Subscription {
                    subscription_id: sub_id,
                    node_id: target.node_id,
                };
                if !writes.accept(key, revision) {
                    continue;
                }
                accepted.push((
                    key,
                    target.node_id,
                    delay,
                    egress_by_id.get(&target.node_id).cloned().cloned(),
                    verdicts_by_id
                        .get(&target.node_id)
                        .map(|map| (*map).clone())
                        .unwrap_or_default(),
                ));
            }
        }
        let mut samples = Vec::with_capacity(accepted.len());
        for (key, node_id, delay, egress_sample, verdict_map) in accepted {
            match kind {
                ProbeKind::Latency => {
                    self.apply_tcp_probe(key, delay);
                    samples.push((key, ProbeSample::Tcp(delay)));
                }
                ProbeKind::RealDelay | ProbeKind::Availability => {
                    if let Some(ms) = delay {
                        self.node_real_delay.insert(key, ms);
                    } else {
                        self.node_real_delay.remove(&key);
                    }
                    if let Some(node) = self
                        .subscriptions
                        .iter_mut()
                        .find(|sub| sub.id == sub_id)
                        .and_then(|sub| sub.nodes.iter_mut().find(|node| node.id == node_id))
                    {
                        node.last_real_delay_ms = delay;
                    }
                    if let Some(sample) = egress_sample {
                        self.node_egress.insert(key, sample);
                    }
                    if !verdict_map.is_empty() {
                        self.node_verdicts.insert(key, verdict_map);
                    }
                    samples.push((key, ProbeSample::RealDelay { delay_ms: delay }));
                }
            }
        }
        samples
    }

    pub(crate) fn apply_manual_probe_result(
        &mut self,
        target: &ProbeTarget,
        latency_ms: Option<u64>,
        revision: u64,
        latency_writes: &Arc<Mutex<LatencyWriteState>>,
    ) -> Option<(ConnectionNodeRef, ProbeSample)> {
        let current = self
            .manual_nodes
            .iter()
            .find(|node| node.id == target.node_id)
            .is_some_and(|node| target.matches_manual(node));
        if !current {
            return None;
        }
        let key = ConnectionNodeRef::Manual {
            node_id: target.node_id,
        };
        if !latency_writes.lock().unwrap().accept(key, revision) {
            return None;
        }
        self.apply_tcp_probe(key, latency_ms);
        Some((key, ProbeSample::Tcp(latency_ms)))
    }

    pub fn hydrate_latency(&mut self, snapshot: &LatencySnapshot) {
        let valid: HashSet<ConnectionNodeRef> = self
            .subscriptions
            .iter()
            .flat_map(|sub| {
                sub.nodes
                    .iter()
                    .map(move |node| ConnectionNodeRef::Subscription {
                        subscription_id: sub.id,
                        node_id: node.id,
                    })
            })
            .chain(
                self.manual_nodes
                    .iter()
                    .map(|node| ConnectionNodeRef::Manual { node_id: node.id }),
            )
            .collect();
        for key in snapshot.keys() {
            if !valid.contains(&key) {
                continue;
            }
            let Some(sample) = snapshot.get(key) else {
                continue;
            };
            if let Some(ms) = sample.latency_ms {
                self.node_tcp_latency.insert(key, ms);
            }
            if let Some(ms) = sample.real_delay_ms {
                self.node_real_delay.insert(key, ms);
            }
            if let Some(egress) = &sample.egress {
                self.node_egress.insert(key, egress.clone());
            }
            if !sample.verdicts.is_empty() {
                self.node_verdicts.insert(key, sample.verdicts.clone());
            }
            if let ConnectionNodeRef::Subscription {
                subscription_id,
                node_id,
            } = key
                && let Some(node) = self
                    .subscriptions
                    .iter_mut()
                    .find(|sub| sub.id == subscription_id)
                    .and_then(|sub| sub.nodes.iter_mut().find(|node| node.id == node_id))
            {
                if let Some(ms) = sample.latency_ms {
                    node.last_latency_ms = Some(ms);
                }
                if let Some(ms) = sample.real_delay_ms {
                    node.last_real_delay_ms = Some(ms);
                }
            }
        }
    }

    pub fn clear_node_samples(&mut self, node_ref: ConnectionNodeRef) {
        self.node_tcp_latency.remove(&node_ref);
        self.node_real_delay.remove(&node_ref);
        self.node_verdicts.remove(&node_ref);
        self.node_egress.remove(&node_ref);
        if let ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } = node_ref
            && let Some(node) = self
                .subscriptions
                .iter_mut()
                .find(|sub| sub.id == subscription_id)
                .and_then(|sub| sub.nodes.iter_mut().find(|node| node.id == node_id))
        {
            node.last_latency_ms = None;
            node.last_real_delay_ms = None;
        }
    }

    pub fn sync_save_baselines(&mut self) {
        self.committed_subscriptions = self.subscriptions.clone();
        self.committed_manual_nodes = self.manual_nodes.clone();
        self.pending_subscription_saves.clear();
        self.pending_subscription_mutations.clear();
        self.pending_sub_mutation_batches.clear();
        self.pending_manual_nodes_saves.clear();
        self.pending_subscriptions_save = None;
        self.pending_manual_nodes_save = None;
        self.subscriptions_rolled_back = false;
        self.manual_nodes_rolled_back = false;
        self.sources.subscriptions = self.subscriptions.clone();
        self.sources.committed_subscriptions = self.subscriptions.clone();
        self.sources.manual_nodes = self.manual_nodes.clone();
        self.sources.expanded_subs = self.expanded_subs.clone();
    }

    #[cfg(test)]
    pub fn invalidate_pending_receipts(&mut self) -> u64 {
        self.invalidate_pending_receipts_through(self.desktop.settings_seq)
    }

    pub fn invalidate_pending_receipts_through(&mut self, cutoff: u64) -> u64 {
        self.settings_receipt_floor = self.settings_receipt_floor.max(cutoff);
        self.desktop.settings_save_error = None;
        self.pending_feedback.clear();
        self.preferences_error = None;
        self.desktop
            .settings_writes_in_flight
            .retain(|&seq| seq > cutoff);
        self.desktop
            .routing_writes_in_flight
            .retain(|&seq| seq > cutoff);
        self.desktop.pending_routing = None;
        self.desktop.routing_save_error = None;
        self.lifecycle.drafts.failed_save_error = None;
        self.subscriptions_save_revision = self.subscriptions_save_revision.wrapping_add(1);
        self.manual_nodes_save_revision = self.manual_nodes_save_revision.wrapping_add(1);
        self.sync_save_baselines();
        cutoff
    }

    fn sync_sources_workflow(&mut self) {
        self.sources.subscriptions = self.subscriptions.clone();
        self.sources.manual_nodes = self.manual_nodes.clone();
        self.sources.expanded_subs = self.expanded_subs.clone();
    }

    pub fn collections_pending(&self) -> bool {
        self.pending_subscriptions_save.is_some()
            || !self.pending_subscription_saves.is_empty()
            || !self.pending_subscription_mutations.is_empty()
            || !self.pending_sub_mutation_batches.is_empty()
            || self.pending_manual_nodes_save.is_some()
            || !self.pending_manual_nodes_saves.is_empty()
    }

    pub fn collection_revision(&self) -> u64 {
        self.sources.collection_revision
    }

    pub fn bump_collection_revision(&mut self) {
        self.sync_sources_workflow();
        self.sources.collection_revision = self.sources.collection_revision.wrapping_add(1);
    }

    pub fn begin_subscriptions_save(&mut self) -> (u64, Vec<Subscription>) {
        let revision = self.subscriptions_save_revision.wrapping_add(1);
        self.subscriptions_save_revision = revision;
        self.pending_subscriptions_save = Some(revision);
        let snapshot = self.subscriptions.clone();
        self.pending_subscription_saves
            .insert(revision, snapshot.clone());
        (revision, snapshot)
    }

    pub(crate) fn take_pending_subscription_mutations(&mut self) -> Vec<SubscriptionMutation> {
        std::mem::take(&mut self.pending_subscription_mutations)
    }

    pub(crate) fn record_subscription_mutation_batch(
        &mut self,
        revision: u64,
        mutations: Vec<SubscriptionMutation>,
    ) {
        if !mutations.is_empty() {
            self.pending_sub_mutation_batches
                .insert(revision, mutations);
        }
    }

    pub(crate) fn merge_refreshed_subscription(
        &mut self,
        sub_id: Uuid,
        committed: &[Subscription],
    ) -> bool {
        let Some(fresh) = committed.iter().find(|sub| sub.id == sub_id) else {
            return false;
        };
        let mut pending_revisions: Vec<u64> =
            self.pending_sub_mutation_batches.keys().copied().collect();
        pending_revisions.sort_unstable();
        let mut replayed = vec![fresh.clone()];
        for revision in pending_revisions {
            if let Some(batch) = self.pending_sub_mutation_batches.get(&revision) {
                apply_subscription_mutations(&mut replayed, batch);
            }
        }
        apply_subscription_mutations(&mut replayed, &self.pending_subscription_mutations);
        let Some(merged) = replayed.into_iter().find(|sub| sub.id == sub_id) else {
            return false;
        };
        if let Some(slot) = self
            .committed_subscriptions
            .iter_mut()
            .find(|sub| sub.id == sub_id)
        {
            *slot = fresh.clone();
        } else {
            self.committed_subscriptions.push(fresh.clone());
        }
        self.sources.committed_subscriptions = self.committed_subscriptions.clone();
        if let Some(slot) = self.subscriptions.iter_mut().find(|sub| sub.id == sub_id) {
            *slot = merged;
            self.recompute_active_nodes();
            self.bump_collection_revision();
            true
        } else {
            false
        }
    }

    pub fn on_subscriptions_saved(
        &mut self,
        revision: u64,
        result: Result<Arc<Vec<Subscription>>, String>,
    ) -> bool {
        self.pending_sub_mutation_batches.remove(&revision);
        if self.pending_subscription_saves.remove(&revision).is_none() {
            return false;
        }
        let has_newer_pending = self
            .pending_subscription_saves
            .keys()
            .any(|&pending| pending > revision);
        self.pending_subscriptions_save = self.pending_subscription_saves.keys().copied().max();
        match result {
            Ok(committed) => {
                if revision == self.subscriptions_save_revision {
                    self.last_save_error = None;
                }
                if revision >= self.subscriptions_committed_revision {
                    // Keep a fresher SubscriptionRefreshed entry that landed before this save receipt.
                    let merged = committed
                        .iter()
                        .map(|sub| {
                            self.committed_subscriptions
                                .iter()
                                .find(|existing| {
                                    existing.id == sub.id
                                        && existing.source == sub.source
                                        && existing.last_updated > sub.last_updated
                                })
                                .cloned()
                                .unwrap_or_else(|| sub.clone())
                        })
                        .collect();
                    self.committed_subscriptions = merged;
                    self.sources.committed_subscriptions = self.committed_subscriptions.clone();
                    self.subscriptions_committed_revision = revision;
                    if !has_newer_pending && self.subscriptions_rolled_back {
                        self.subscriptions = self.committed_subscriptions.clone();
                        self.subscriptions_rolled_back = false;
                        self.recompute_active_nodes();
                        self.bump_collection_revision();
                    }
                }
                false
            }
            Err(err) => {
                if revision < self.subscriptions_committed_revision || has_newer_pending {
                    return false;
                }
                self.last_save_error = Some(err);
                self.subscriptions = self.committed_subscriptions.clone();
                self.subscriptions_rolled_back = true;
                self.recompute_active_nodes();
                self.bump_collection_revision();
                true
            }
        }
    }

    pub fn begin_manual_nodes_save(&mut self) -> (u64, Vec<ManualNode>) {
        let revision = self.manual_nodes_save_revision.wrapping_add(1);
        self.manual_nodes_save_revision = revision;
        self.pending_manual_nodes_save = Some(revision);
        let snapshot = self.manual_nodes.clone();
        self.pending_manual_nodes_saves
            .insert(revision, snapshot.clone());
        (revision, snapshot)
    }

    pub fn on_manual_nodes_saved(
        &mut self,
        revision: u64,
        result: Result<Arc<Vec<ManualNode>>, String>,
    ) -> bool {
        if self.pending_manual_nodes_saves.remove(&revision).is_none() {
            return false;
        }
        let has_newer_pending = self
            .pending_manual_nodes_saves
            .keys()
            .any(|&pending| pending > revision);
        self.pending_manual_nodes_save = self.pending_manual_nodes_saves.keys().copied().max();
        match result {
            Ok(committed) => {
                if revision == self.manual_nodes_save_revision {
                    self.last_save_error = None;
                }
                if revision >= self.manual_nodes_committed_revision {
                    self.committed_manual_nodes = (*committed).clone();
                    self.manual_nodes_committed_revision = revision;
                    if !has_newer_pending {
                        self.sources.manual_nodes = self.committed_manual_nodes.clone();
                        if self.manual_nodes_rolled_back {
                            self.manual_nodes = self.committed_manual_nodes.clone();
                            self.manual_nodes_rolled_back = false;
                            self.recompute_active_nodes();
                            self.bump_collection_revision();
                        }
                    }
                }
                false
            }
            Err(err) => {
                if revision < self.manual_nodes_committed_revision || has_newer_pending {
                    return false;
                }
                self.last_save_error = Some(err);
                self.manual_nodes = self.committed_manual_nodes.clone();
                self.manual_nodes_rolled_back = true;
                self.recompute_active_nodes();
                self.bump_collection_revision();
                true
            }
        }
    }

    pub fn toggle_subscription_expanded(&mut self, id: Uuid) {
        if !self.expanded_subs.remove(&id) {
            self.expanded_subs.insert(id);
        }
    }

    pub fn toggle_subscription_enabled(&mut self, id: Uuid) {
        if let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == id) {
            sub.enabled = !sub.enabled;
            let enabled = sub.enabled;
            self.pending_subscription_mutations
                .push(SubscriptionMutation::SetEnabled { id, enabled });
        }
        self.recompute_active_nodes();
    }

    pub fn toggle_subscription_node_enabled(&mut self, sub_id: Uuid, node_id: Uuid) {
        if let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == sub_id)
            && let Some(node) = sub.nodes.iter_mut().find(|n| n.id == node_id)
        {
            node.enabled = !node.enabled;
            let enabled = node.enabled;
            self.pending_subscription_mutations
                .push(SubscriptionMutation::SetNodeEnabled {
                    sub_id,
                    node_id,
                    enabled,
                });
        }
        self.recompute_active_nodes();
    }

    pub fn toggle_manual_node_enabled(&mut self, node_id: Uuid) {
        if let Some(node) = self.manual_nodes.iter_mut().find(|n| n.id == node_id) {
            node.enabled = !node.enabled;
        }
        self.recompute_active_nodes();
    }

    pub fn move_subscription(&mut self, id: Uuid, delta: isize) -> bool {
        if self.moves_blocked() {
            return false;
        }
        let Some(pos) = self.subscriptions.iter().position(|s| s.id == id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.subscriptions.len() {
            return false;
        }
        self.subscriptions.swap(pos, target as usize);
        self.pending_subscription_mutations
            .push(SubscriptionMutation::MoveSubscriptionStep {
                id,
                delta,
                expected_revision: self.desktop.snapshot_revision,
            });
        self.bump_collection_revision();
        true
    }

    pub(crate) fn move_subscription_to_rendered(
        &mut self,
        source_id: Uuid,
        target_id: Uuid,
        expected_revision: u64,
        daemon_revision: u64,
    ) -> Result<u64, String> {
        if self.moves_blocked() {
            return Err("moves are disabled while a filter is active".to_string());
        }
        if source_id == target_id {
            return Err("source and target are the same subscription".to_string());
        }
        self.sync_sources_workflow();
        let revision = self
            .sources
            .move_subscription(source_id, target_id, expected_revision)?;
        self.subscriptions = self.sources.subscriptions.clone();
        self.expanded_subs = self.sources.expanded_subs.clone();
        self.pending_subscription_mutations
            .push(SubscriptionMutation::MoveSubscription {
                source_id,
                target_id,
                expected_revision: daemon_revision,
            });
        self.recompute_active_nodes();
        Ok(revision)
    }

    pub fn move_subscription_node(&mut self, sub_id: Uuid, node_id: Uuid, delta: isize) -> bool {
        if self.moves_blocked() {
            return false;
        }
        let Some(sub) = self.subscriptions.iter().find(|s| s.id == sub_id) else {
            return false;
        };
        let Some(pos) = sub.nodes.iter().position(|n| n.id == node_id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= sub.nodes.len() {
            return false;
        }
        let target_id = sub.nodes[target as usize].id;
        let collection_revision = self.sources.collection_revision;
        let daemon_revision = self.desktop.snapshot_revision;
        self.move_subscription_node_to_rendered(
            sub_id,
            node_id,
            sub_id,
            target_id,
            collection_revision,
            daemon_revision,
        )
        .is_ok()
    }

    pub(crate) fn move_subscription_node_to_rendered(
        &mut self,
        source_sub: Uuid,
        source_node: Uuid,
        target_sub: Uuid,
        target_node: Uuid,
        expected_revision: u64,
        daemon_revision: u64,
    ) -> Result<u64, String> {
        if self.moves_blocked() {
            return Err("moves are disabled while a filter is active".to_string());
        }
        if source_sub != target_sub {
            return Err("cannot move node across different subscriptions".to_string());
        }
        if source_node == target_node {
            return Err("source and target are the same node".to_string());
        }
        self.sync_sources_workflow();
        let revision = self.sources.move_node(
            source_sub,
            source_node,
            target_sub,
            target_node,
            expected_revision,
        )?;
        self.subscriptions = self.sources.subscriptions.clone();
        self.expanded_subs = self.sources.expanded_subs.clone();
        self.pending_subscription_mutations
            .push(SubscriptionMutation::MoveNode {
                sub_id: source_sub,
                source_node,
                target_node,
                expected_revision: daemon_revision,
            });
        self.recompute_active_nodes();
        Ok(revision)
    }

    pub fn delete_subscription(&mut self, id: Uuid) -> bool {
        let before = self.subscriptions.len();
        let removed_nodes: Vec<ConnectionNodeRef> = self
            .subscriptions
            .iter()
            .find(|s| s.id == id)
            .map(|sub| {
                sub.nodes
                    .iter()
                    .map(|node| ConnectionNodeRef::Subscription {
                        subscription_id: id,
                        node_id: node.id,
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.subscriptions.retain(|s| s.id != id);
        self.expanded_subs.remove(&id);
        for key in removed_nodes {
            self.clear_node_samples(key);
        }
        if self.subscriptions.len() != before {
            self.pending_subscription_mutations
                .push(SubscriptionMutation::Delete(id));
            self.bump_collection_revision();
            self.recompute_active_nodes();
            true
        } else {
            false
        }
    }

    pub fn sort_subscription_by_latency(&mut self, id: Uuid) -> bool {
        if self.moves_blocked() {
            return false;
        }
        let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        sub.nodes.sort_by_key(|n| {
            n.last_real_delay_ms
                .or(n.last_latency_ms)
                .unwrap_or(u64::MAX)
        });
        self.pending_subscription_mutations
            .push(SubscriptionMutation::SortByLatency(id));
        self.bump_collection_revision();
        true
    }

    pub fn delete_manual_node(&mut self, id: Uuid) -> bool {
        let before = self.manual_nodes.len();
        self.manual_nodes.retain(|n| n.id != id);
        if self.manual_nodes.len() != before {
            self.clear_node_samples(ConnectionNodeRef::Manual { node_id: id });
            self.bump_collection_revision();
            self.recompute_active_nodes();
            true
        } else {
            false
        }
    }

    pub fn move_manual_node(&mut self, id: Uuid, delta: isize) -> bool {
        if self.moves_blocked() {
            return false;
        }
        let Some(pos) = self.manual_nodes.iter().position(|n| n.id == id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.manual_nodes.len() {
            return false;
        }
        self.manual_nodes.swap(pos, target as usize);
        self.bump_collection_revision();
        true
    }

    pub fn move_manual_node_to(
        &mut self,
        source_id: Uuid,
        target_id: Uuid,
        expected_revision: u64,
    ) -> Result<u64, String> {
        if self.moves_blocked() {
            return Err("moves are disabled while a filter is active".to_string());
        }
        if source_id == target_id {
            return Err("source and target are the same node".to_string());
        }
        self.sync_sources_workflow();
        if expected_revision != self.sources.collection_revision {
            return Err("stale drag target: nodes changed during move".to_string());
        }
        let from = self
            .manual_nodes
            .iter()
            .position(|node| node.id == source_id)
            .ok_or_else(|| "source node no longer exists".to_string())?;
        let to = self
            .manual_nodes
            .iter()
            .position(|node| node.id == target_id)
            .ok_or_else(|| "target node no longer exists".to_string())?;
        let item = self.manual_nodes.remove(from);
        self.manual_nodes.insert(to, item);
        self.sources.collection_revision = self.sources.collection_revision.wrapping_add(1);
        let revision = self.sources.collection_revision;
        self.sources.pending_move_revision = Some(revision);
        self.sources.manual_nodes = self.manual_nodes.clone();
        Ok(revision)
    }

    pub fn recompute_active_nodes(&mut self) {
        let any_sub = self
            .subscriptions
            .iter()
            .any(|s| s.enabled && s.nodes.iter().any(|n| n.enabled));
        let any_manual = self.manual_nodes.iter().any(|n| n.enabled);
        self.desktop.has_active_nodes = any_sub || any_manual;
    }
}

pub type StateCallback = Box<dyn Fn(&mut ShellState) + 'static>;
pub type QuitAppCallback = Box<dyn Fn(&mut ShellState, &mut gpui_kit::App) -> bool + 'static>;
pub type ConnectNodeCallback = Box<dyn Fn(&mut ShellState, ConnectionNodeRef) + 'static>;
pub type SaveSettingsCallback = Box<dyn Fn(&mut ShellState, AppSettings, u64) + 'static>;
pub type UuidCallback = Box<dyn Fn(&mut ShellState, Uuid) + 'static>;
pub type StringCallback = Box<dyn Fn(&mut ShellState, String) + 'static>;
pub type BackendCallback = Box<dyn Fn(&mut ShellState, BackendType) + 'static>;
pub type ImportManualUriCallback = Box<dyn Fn(&mut ShellState, Option<Uuid>, String) + 'static>;
pub type ImportSubscriptionCallback = Box<dyn Fn(&mut ShellState, String, String) + 'static>;

pub struct ShellCallbacks {
    pub on_toggle_connect: StateCallback,
    pub on_connect_node: ConnectNodeCallback,
    pub on_apply_restart: StateCallback,
    pub on_discard_restart: StateCallback,
    pub on_retry_cleanup: StateCallback,
    pub on_retry_daemon: StateCallback,
    pub on_reset_settings: StateCallback,
    pub on_reset_routing_rules: StateCallback,
    pub on_reset_subscriptions: StateCallback,
    pub on_reset_manual_nodes: StateCallback,
    pub on_save_settings: SaveSettingsCallback,
    pub on_save_subscriptions: StateCallback,
    pub on_save_manual_nodes: StateCallback,
    pub on_import_manual_uri: ImportManualUriCallback,
    pub on_import_subscription: ImportSubscriptionCallback,
    pub on_save_routing_rules: StateCallback,
    pub on_save_custom_preset: StringCallback,
    pub on_delete_custom_preset: StringCallback,
    pub on_refresh_subscription: UuidCallback,
    pub on_ping_subscription: UuidCallback,
    pub on_real_delay_subscription: UuidCallback,
    pub on_availability_subscription: UuidCallback,
    pub on_ping_manual_node: UuidCallback,
    pub on_clear_manual_node_samples: UuidCallback,
    pub on_refresh_config_preview: StateCallback,
    pub on_grant_privileges: StateCallback,
    pub on_run_with_bypass: StringCallback,
    pub on_complete_onboarding: BackendCallback,
    pub on_operator_recover: StateCallback,
    pub on_download_geodata: StateCallback,
    pub on_clear_logs: StateCallback,
    pub on_quit_app: QuitAppCallback,
}

impl Default for ShellCallbacks {
    fn default() -> Self {
        Self {
            on_toggle_connect: Box::new(|_| {}),
            on_connect_node: Box::new(|_, _| {}),
            on_apply_restart: Box::new(|_| {}),
            on_discard_restart: Box::new(|state| {
                state.request_discard_restart();
                state.complete_discard(Ok(()));
            }),
            on_retry_cleanup: Box::new(|_| {}),
            on_retry_daemon: Box::new(|_| {}),
            on_reset_settings: Box::new(|state| state.confirm_settings_repair()),
            on_reset_routing_rules: Box::new(|state| state.confirm_routing_repair()),
            on_reset_subscriptions: Box::new(|state| state.confirm_subscriptions_repair()),
            on_reset_manual_nodes: Box::new(|state| state.confirm_manual_nodes_repair()),
            on_save_settings: Box::new(|state, settings, seq| {
                state.on_settings_saved(seq, Ok(Arc::new(settings)));
            }),
            on_save_subscriptions: Box::new(|_| {}),
            on_save_manual_nodes: Box::new(|_| {}),
            on_import_manual_uri: Box::new(|_, _, _| {}),
            on_import_subscription: Box::new(|_, _, _| {}),
            on_save_routing_rules: Box::new(|_| {}),
            on_save_custom_preset: Box::new(|_, _| {}),
            on_delete_custom_preset: Box::new(|_, _| {}),
            on_refresh_subscription: Box::new(|_, _| {}),
            on_ping_subscription: Box::new(|_, _| {}),
            on_real_delay_subscription: Box::new(|_, _| {}),
            on_availability_subscription: Box::new(|_, _| {}),
            on_ping_manual_node: Box::new(|_, _| {}),
            on_clear_manual_node_samples: Box::new(|_, _| {}),
            on_refresh_config_preview: Box::new(|_| {}),
            on_grant_privileges: Box::new(|_| {}),
            on_run_with_bypass: Box::new(|_, _| {}),
            on_complete_onboarding: Box::new(|state, backend| {
                state.complete_onboarding(backend);
            }),
            on_operator_recover: Box::new(|_| {}),
            on_download_geodata: Box::new(|_| {}),
            on_clear_logs: Box::new(|state| state.clear_logs()),
            on_quit_app: Box::new(|_, _| true),
        }
    }
}

/// Interactive GPUI text-input entities owned by [`ShellView`].
pub(crate) struct ShellInputs {
    pub sub_name: Entity<InputState>,
    pub sub_url: Entity<InputState>,
    pub edit_sub_name: Entity<InputState>,
    pub edit_sub_url: Entity<InputState>,
    pub node_filter: Entity<InputState>,
    pub log_filter: Entity<InputState>,
    pub manual_uri: Entity<InputState>,
    pub edit_manual_uri: Entity<InputState>,
    pub custom_preset_name: Entity<InputState>,
    pub custom_binary_path: Entity<InputState>,
    pub config_output_dir: Entity<InputState>,
    pub listen_address: Entity<InputState>,
    pub socks_port: Entity<InputState>,
    pub http_port: Entity<InputState>,
    pub idle_timeout: Entity<InputState>,
    pub tcp_keepalive: Entity<InputState>,
    pub ws_heartbeat: Entity<InputState>,
    pub real_delay_url: Entity<InputState>,
    pub real_delay_timeout: Entity<InputState>,
    pub rule_value: Entity<InputState>,
    pub dns_server_tag: Entity<InputState>,
    pub dns_server_address: Entity<InputState>,
    pub dns_server_port_input: Entity<InputState>,
    pub dns_rule_value: Entity<InputState>,
    pub dns_client_subnet: Entity<InputState>,
    pub dns_fakeip_v4: Entity<InputState>,
    pub dns_fakeip_v6: Entity<InputState>,
    pub dns_host_domain: Entity<InputState>,
    pub dns_host_ip: Entity<InputState>,
    pub tun_iface: Entity<InputState>,
    pub tun_mtu: Entity<InputState>,
    pub tun_v4: Entity<InputState>,
    pub tun_v6: Entity<InputState>,
    pub tun_exclude_route: Entity<InputState>,
    pub tun_exclude_domain: Entity<InputState>,
    pub tun_exclude_process: Entity<InputState>,
    pub bypass_command: Entity<InputState>,
    pub antidpi_queue: Entity<InputState>,
    pub antidpi_hostlist_path: Entity<InputState>,
    pub antidpi_domain: Entity<InputState>,
    pub antidpi_strategy: Entity<InputState>,
}

impl ShellInputs {
    fn new(settings: &AppSettings, window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let make =
            |placeholder: &str, value: String, window: &mut Window, cx: &mut Context<ShellView>| {
                let ph = placeholder.to_string();
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx).placeholder(ph);
                    if !value.is_empty() {
                        state.set_value(value, window, cx);
                    }
                    state
                })
            };

        Self {
            sub_name: make("Subscription name", String::new(), window, cx),
            sub_url: make(
                "https://example.com/sub or /path/to/sub.txt",
                String::new(),
                window,
                cx,
            ),
            edit_sub_name: make("Subscription name", String::new(), window, cx),
            edit_sub_url: make(
                "https://example.com/sub or /path/to/sub.txt",
                String::new(),
                window,
                cx,
            ),
            node_filter: make("Filter nodes...", String::new(), window, cx),
            log_filter: make("Filter logs...", String::new(), window, cx),
            manual_uri: make(
                "vless://... | vmess://... | ss://... | trojan://...",
                String::new(),
                window,
                cx,
            ),
            edit_manual_uri: make(
                "Paste replacement vless:// | vmess:// | ss:// | trojan:// URI",
                String::new(),
                window,
                cx,
            ),
            custom_preset_name: make("Custom preset name", String::new(), window, cx),
            custom_binary_path: make(
                "Auto-detect (leave blank)",
                settings
                    .backend
                    .binary_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                window,
                cx,
            ),
            config_output_dir: make(
                "Default runtime generated/ directory",
                settings
                    .backend
                    .config_output_dir
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                window,
                cx,
            ),
            listen_address: make("127.0.0.1", settings.listen_address.clone(), window, cx),
            socks_port: make("1080", settings.socks_port.to_string(), window, cx),
            http_port: make("1081", settings.http_port.to_string(), window, cx),
            idle_timeout: make("600", settings.idle_timeout_secs.to_string(), window, cx),
            tcp_keepalive: make("30", settings.tcp_keepalive_secs.to_string(), window, cx),
            ws_heartbeat: make("0", settings.ws_heartbeat_secs.to_string(), window, cx),
            real_delay_url: make(
                "https://www.gstatic.com/generate_204",
                settings.real_delay.test_url.clone(),
                window,
                cx,
            ),
            real_delay_timeout: make(
                "5000",
                settings.real_delay.timeout_ms.to_string(),
                window,
                cx,
            ),
            rule_value: make("example.com / cn / 10.0.0.0/8", String::new(), window, cx),
            dns_server_tag: make("custom-dns", String::new(), window, cx),
            dns_server_address: make(
                "https://1.1.1.1/dns-query or 1.1.1.1",
                String::new(),
                window,
                cx,
            ),
            dns_server_port_input: make(
                &DnsProtocol::Doh.default_port().to_string(),
                String::new(),
                window,
                cx,
            ),
            dns_rule_value: make("geosite category or domain", String::new(), window, cx),
            dns_client_subnet: make(
                "Optional EDNS Client Subnet IP (e.g. 1.2.3.4)",
                settings.dns.client_subnet.clone().unwrap_or_default(),
                window,
                cx,
            ),
            dns_fakeip_v4: make(
                "198.18.0.0/15",
                settings.dns.fakeip.inet4_range.clone(),
                window,
                cx,
            ),
            dns_fakeip_v6: make(
                "fc00::/18",
                settings.dns.fakeip.inet6_range.clone(),
                window,
                cx,
            ),
            dns_host_domain: make("example.local", String::new(), window, cx),
            dns_host_ip: make("127.0.0.1", String::new(), window, cx),
            tun_iface: make("v2ray0", settings.tun.interface_name.clone(), window, cx),
            tun_mtu: make("9000", settings.tun.mtu.to_string(), window, cx),
            tun_v4: make("172.19.0.1/30", settings.tun.address_v4.clone(), window, cx),
            tun_v6: make(
                "Optional IPv6 CIDR (e.g. fdfe:dcba:9876::1/126)",
                settings.tun.address_v6.clone().unwrap_or_default(),
                window,
                cx,
            ),
            tun_exclude_route: make("192.168.0.0/16", String::new(), window, cx),
            tun_exclude_domain: make("internal.example.com", String::new(), window, cx),
            tun_exclude_process: make("firefox or /usr/bin/app", String::new(), window, cx),
            bypass_command: make("curl https://ifconfig.me", String::new(), window, cx),
            antidpi_queue: make("200", settings.antidpi.queue.to_string(), window, cx),
            antidpi_hostlist_path: make(
                "Optional hostlist file path",
                settings.antidpi.hostlist_path.clone().unwrap_or_default(),
                window,
                cx,
            ),
            antidpi_domain: make("example.com", String::new(), window, cx),
            antidpi_strategy: make(
                "split:2,fake:ttl=5 (empty = built-in defaults)",
                String::new(),
                window,
                cx,
            ),
        }
    }

    pub(crate) fn sync_from_settings(
        &self,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        let set = |entity: &Entity<InputState>,
                   value: String,
                   window: &mut Window,
                   cx: &mut Context<ShellView>| {
            entity.update(cx, |s, cx| s.set_value(value, window, cx));
        };
        set(
            &self.custom_binary_path,
            settings
                .backend
                .binary_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.config_output_dir,
            settings
                .backend
                .config_output_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.dns_client_subnet,
            settings.dns.client_subnet.clone().unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.dns_fakeip_v4,
            settings.dns.fakeip.inet4_range.clone(),
            window,
            cx,
        );
        set(
            &self.dns_fakeip_v6,
            settings.dns.fakeip.inet6_range.clone(),
            window,
            cx,
        );
        set(
            &self.antidpi_hostlist_path,
            settings.antidpi.hostlist_path.clone().unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.listen_address,
            settings.listen_address.clone(),
            window,
            cx,
        );
        set(
            &self.socks_port,
            settings.socks_port.to_string(),
            window,
            cx,
        );
        set(&self.http_port, settings.http_port.to_string(), window, cx);
        set(
            &self.idle_timeout,
            settings.idle_timeout_secs.to_string(),
            window,
            cx,
        );
        set(
            &self.tcp_keepalive,
            settings.tcp_keepalive_secs.to_string(),
            window,
            cx,
        );
        set(
            &self.ws_heartbeat,
            settings.ws_heartbeat_secs.to_string(),
            window,
            cx,
        );
        set(
            &self.real_delay_url,
            settings.real_delay.test_url.clone(),
            window,
            cx,
        );
        set(
            &self.real_delay_timeout,
            settings.real_delay.timeout_ms.to_string(),
            window,
            cx,
        );
        set(
            &self.tun_iface,
            settings.tun.interface_name.clone(),
            window,
            cx,
        );
        set(&self.tun_mtu, settings.tun.mtu.to_string(), window, cx);
        set(&self.tun_v4, settings.tun.address_v4.clone(), window, cx);
        set(
            &self.tun_v6,
            settings.tun.address_v6.clone().unwrap_or_default(),
            window,
            cx,
        );
        set(
            &self.antidpi_queue,
            settings.antidpi.queue.to_string(),
            window,
            cx,
        );
    }
}

#[cfg(test)]
pub(crate) type PrefFocusBounds = Rc<RefCell<HashMap<String, (FocusHandle, Bounds<Pixels>)>>>;

const SUB_CARD_ROW_HEIGHT: Pixels = px(54.);
const SUB_NODE_ROW_HEIGHT: Pixels = px(48.);
const LOG_LINE_ROW_HEIGHT: Pixels = px(18.);
const LOG_TAIL_LIMIT: usize = 500;

fn log_search_indices(
    lines: &std::collections::VecDeque<String>,
    query: &str,
) -> Option<Vec<usize>> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return None;
    }
    let mut indices: Vec<usize> = lines
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, line)| line.to_lowercase().contains(&query))
        .take(LOG_TAIL_LIMIT)
        .map(|(index, _)| index)
        .collect();
    indices.reverse();
    Some(indices)
}

fn should_scroll_logs(
    shown_count: usize,
    at_tail: bool,
    initialized: bool,
    appended: bool,
    shown_changed: bool,
) -> bool {
    shown_count > 0 && at_tail && (!initialized || (appended && shown_changed))
}

fn manual_list_cache_key_for(state: &ShellState) -> u64 {
    let query = state.filter_query.trim().to_lowercase();
    let has_query = !query.is_empty();
    let filtering = has_query || state.filter_mode != NodeFilterMode::All;
    let mut hasher = DefaultHasher::new();
    state.collection_revision().hash(&mut hasher);
    state.filter_mode.label().hash(&mut hasher);
    query.hash(&mut hasher);
    for node in &state.manual_nodes {
        node.id.hash(&mut hasher);
        node.enabled.hash(&mut hasher);
        if filtering {
            state.manual_node_visible(node).hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn format_logs_for_copy(lines: &VecDeque<String>, query: &str) -> String {
    match log_search_indices(lines, query) {
        Some(indices) => indices
            .iter()
            .filter_map(|&index| lines.get(index))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        None => lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[derive(Clone, Copy)]
enum SubListRow {
    Subscription {
        sub_index: usize,
        sub_id: Uuid,
        expanded: bool,
    },
    Node {
        sub_index: usize,
        sub_id: Uuid,
        node_index: usize,
        visible_index: usize,
        visible_count: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum SubFocusRow {
    Subscription(Uuid),
    Node(Uuid, Uuid),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SubFocusControl {
    Expand,
    Refresh,
    Ping,
    RealDelay,
    Availability,
    Edit,
    Sort,
    Up,
    Down,
    Delete,
    Toggle,
    NodeUp,
    NodeDown,
    NodeToggle,
    NodeConnect,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SubFocusKey {
    row: SubFocusRow,
    control: SubFocusControl,
}

#[derive(Default)]
struct SubListFocusState {
    row_handles: HashMap<SubFocusRow, FocusHandle>,
    active: Option<SubFocusKey>,
    active_row: Option<SubFocusRow>,
    active_row_index: Option<usize>,
    last_order: Vec<SubFocusKey>,
}

struct SubListCache {
    key: u64,
    rows: Rc<Vec<SubListRow>>,
    sizes: Rc<Vec<Size<Pixels>>>,
}

#[derive(Default)]
struct LogMatchCache {
    query: String,
    revision: usize,
    indices: Option<Rc<Vec<usize>>>,
    recomputes: u32,
}

impl LogMatchCache {
    fn indices(
        &mut self,
        lines: &VecDeque<String>,
        query: &str,
        revision: usize,
    ) -> Option<Rc<Vec<usize>>> {
        if self.recomputes > 0 && self.query == query && self.revision == revision {
            return self.indices.clone();
        }
        self.query = query.to_string();
        self.revision = revision;
        self.indices = log_search_indices(lines, query).map(Rc::new);
        self.recomputes += 1;
        self.indices.clone()
    }
}

#[derive(Default)]
struct VisibleIndexCache {
    key: u64,
    indices: Rc<Vec<usize>>,
    valid: bool,
}

impl VisibleIndexCache {
    fn indices(&mut self, key: u64, rebuild: impl FnOnce() -> Vec<usize>) -> Rc<Vec<usize>> {
        if self.valid && self.key == key {
            return Rc::clone(&self.indices);
        }
        self.key = key;
        self.indices = Rc::new(rebuild());
        self.valid = true;
        Rc::clone(&self.indices)
    }
}

pub struct ShellView {
    pub state: ShellState,
    pub(crate) callbacks: ShellCallbacks,
    pub(crate) inputs: ShellInputs,
    focus_handle: FocusHandle,
    modal_focus: FocusHandle,
    pub(crate) dns_row_focus: HashMap<String, FocusHandle>,
    pub(crate) pref_scroll: Entity<ScrollHandle>,
    #[cfg(test)]
    pub(crate) pref_focus_bounds: PrefFocusBounds,
    sub_list_scroll: VirtualListScrollHandle,
    sub_list_cache: RefCell<Option<SubListCache>>,
    visible_index_cache: RefCell<VisibleIndexCache>,
    log_match_cache: RefCell<LogMatchCache>,
    sub_focus: RefCell<SubListFocusState>,
    logs_scroll: UniformListScrollHandle,
    last_log_total: Cell<usize>,
    last_log_shown: Cell<usize>,
    logs_initialized: Cell<bool>,
}

impl ShellView {
    pub fn new(
        state: ShellState,
        callbacks: ShellCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let inputs = ShellInputs::new(&state.desktop.settings, window, cx);
        cx.subscribe(&inputs.node_filter, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.state.filter_query = this.inputs.node_filter.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&inputs.log_filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        for input in [
            &inputs.dns_server_tag,
            &inputs.dns_server_address,
            &inputs.dns_server_port_input,
        ] {
            cx.subscribe(input, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        cx.observe_window_appearance(window, |this, window, cx| {
            theme::apply_theme_preference(
                &this.state.desktop.settings.appearance,
                Some(window),
                cx,
            );
            cx.notify();
        })
        .detach();
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let pref_scroll = cx.new(|_| ScrollHandle::new());
        let pref_focus_bounds = Rc::new(RefCell::new(HashMap::new()));
        cx.set_global(crate::gpui_app::preferences::PrefFocusState {
            handles: RefCell::new(HashMap::new()),
            registry: pref_focus_bounds.clone(),
            scroll: pref_scroll.clone(),
            pending_reveal: Cell::new(false),
        });
        let initial_log_total = state.logs.total_appended;
        cx.on_focus_lost(window, |this, window, cx| {
            this.restore_sub_list_focus(window, cx);
        })
        .detach();
        Self {
            state,
            callbacks,
            inputs,
            focus_handle,
            modal_focus: cx.focus_handle(),
            dns_row_focus: HashMap::new(),
            pref_scroll,
            #[cfg(test)]
            pref_focus_bounds,
            sub_list_scroll: VirtualListScrollHandle::new(),
            sub_list_cache: RefCell::new(None),
            visible_index_cache: RefCell::new(VisibleIndexCache::default()),
            log_match_cache: RefCell::new(LogMatchCache::default()),
            sub_focus: RefCell::new(SubListFocusState::default()),
            logs_scroll: UniformListScrollHandle::new(),
            last_log_total: Cell::new(initial_log_total),
            last_log_shown: Cell::new(0),
            logs_initialized: Cell::new(false),
        }
    }

    fn moves_blocked(&self, cx: &mut Context<Self>) -> bool {
        !self.inputs.node_filter.read(cx).value().trim().is_empty()
            || self.state.filter_mode != NodeFilterMode::All
    }

    pub(crate) fn commit_settings(
        &mut self,
        settings: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if settings.antidpi.queue == 0 {
            self.state.preferences_feedback = None;
            self.state.preferences_error = Some(tr("Queue number must be 1..=65535"));
            cx.notify();
            return;
        }
        if !self.state.mutations_enabled() {
            self.state.preferences_feedback = None;
            self.state.preferences_error = Some(tr("Daemon unavailable; changes are disabled"));
            cx.notify();
            return;
        }
        if self.state.discard_in_flight {
            self.state.preferences_feedback = None;
            self.state.preferences_error = Some(tr(
                "Settings are paused while pending changes are discarded.",
            ));
            cx.notify();
            return;
        }
        let appearance_changed = self.state.desktop.settings.appearance != settings.appearance;
        self.state.desktop.settings = settings.clone();
        if appearance_changed {
            theme::apply_theme_preference(&settings.appearance, Some(window), cx);
        }
        let seq = self.state.desktop.begin_settings_write();
        let feedback = self.state.preferences_feedback.take().unwrap_or_default();
        self.state.pending_feedback.insert(seq, feedback);
        (self.callbacks.on_save_settings)(&mut self.state, settings, seq);
        cx.notify();
    }

    pub(crate) fn commit_dns_settings(
        &mut self,
        settings: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.dns_revision = self.state.dns_revision.wrapping_add(1);
        self.commit_settings(settings, window, cx);
    }

    pub(crate) fn clear_dns_draft_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs
            .dns_server_tag
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.inputs
            .dns_server_address
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.inputs
            .dns_server_port_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.inputs
            .dns_rule_value
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.inputs
            .dns_host_domain
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.inputs
            .dns_host_ip
            .update(cx, |state, cx| state.set_value("", window, cx));
    }

    pub(crate) fn discard_dns_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.clear_dns_edit();
        self.clear_dns_draft_inputs(window, cx);
    }

    pub(crate) fn dns_row_focus_handle(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        if let Some(handle) = self.dns_row_focus.get(key) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.dns_row_focus.insert(key.to_string(), handle.clone());
        handle
    }

    pub(crate) fn focus_dns_return(
        &self,
        key: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = key.and_then(|key| self.dns_row_focus.get(key).cloned()) else {
            return;
        };
        handle.focus(window, cx);
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_dns_draft(window, cx);
        self.state.close_modal();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let theme_mode = self.state.desktop.settings.appearance.theme_mode;
        let (theme_icon, theme_label) = match theme_mode {
            ThemePreference::System => (IconName::Palette, tr("System")),
            ThemePreference::Dark => (IconName::Moon, tr("Dark")),
            ThemePreference::Light => (IconName::Sun, tr("Light")),
        };
        let backend_label = self.state.desktop.settings.backend.backend_type.to_string();

        h_flex()
            .id("app-header-bar")
            .flex_none()
            .w_full()
            .px_4()
            .py_2()
            .items_center()
            .justify_between()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(Label::new(tr("V2Ray Manager")).font_semibold())
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .border_1()
                            .border_color(border)
                            .text_xs()
                            .text_color(muted)
                            .child(backend_label),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("header-theme-toggle")
                            .ghost()
                            .small()
                            .icon(theme_icon)
                            .label(theme_label)
                            .accessibility_label(tr("Switch Theme"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let mut next = this.state.desktop.settings.clone();
                                next.appearance.theme_mode = match next.appearance.theme_mode {
                                    ThemePreference::System => ThemePreference::Dark,
                                    ThemePreference::Dark => ThemePreference::Light,
                                    ThemePreference::Light => ThemePreference::System,
                                };
                                this.commit_settings(next, window, cx);
                            })),
                    )
                    .child(
                        Button::new("menu-view-config")
                            .ghost()
                            .small()
                            .icon(IconName::FileText)
                            .label(tr("Config"))
                            .accessibility_label(tr("View Generated Config"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                (this.callbacks.on_refresh_config_preview)(&mut this.state);
                                this.state.open_config_preview();
                                this.modal_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("menu-preferences")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .label(tr("Preferences"))
                            .accessibility_label(tr("Preferences"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.inputs.sync_from_settings(
                                    &this.state.desktop.settings,
                                    window,
                                    cx,
                                );
                                this.state.open_preferences(PreferencesSection::System);
                                this.modal_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let warn_bg = cx.theme().warning.opacity(0.14);
        let danger_bg = cx.theme().danger.opacity(0.14);
        let info_bg = cx.theme().info.opacity(0.14);

        v_flex()
            .flex_none()
            .w_full()
            .when(self.state.desktop.restart_required, |col| {
                col.child(
                    h_flex()
                        .id("restart-required-banner")
                        .w_full()
                        .px_4()
                        .py_2()
                        .items_center()
                        .justify_between()
                        .bg(warn_bg)
                        .border_b_1()
                        .border_color(border)
                        .child(Label::new(tr(
                            "Configuration changed. Restart connection to apply.",
                        )))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("banner-apply-restart")
                                        .primary()
                                        .small()
                                        .disabled(
                                            !self.state.desktop.can_restart()
                                                || self.state.discard_in_flight,
                                        )
                                        .label(tr("Apply & Restart"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            (this.callbacks.on_apply_restart)(&mut this.state);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("banner-discard-restart")
                                        .ghost()
                                        .small()
                                        .disabled(
                                            self.state.discard_in_flight
                                                || self.state.desktop.exit_issued
                                                || !self.state.desktop.routing_write_allowed(),
                                        )
                                        .label(tr("Discard"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            (this.callbacks.on_discard_restart)(&mut this.state);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(self.state.desktop.cleanup_pending, |col| {
                let message =
                    self.state.desktop.cleanup_error.clone().unwrap_or_else(|| {
                        tr("Cleanup failed; session rules may remain installed")
                    });
                let needs_operator = self.state.desktop.cleanup_recovery;
                let confirming = self.state.confirming_operator_recovery;
                let operator_busy = self.state.desktop.recovery_in_flight
                    || self.state.desktop.cleanup_retry_in_flight;
                let retry_allowed = !needs_operator && !operator_busy;
                col.child(
                    h_flex()
                        .id("cleanup-pending-banner")
                        .w_full()
                        .px_4()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .bg(danger_bg)
                        .border_b_1()
                        .border_color(border)
                        .child(Label::new(message).text_sm())
                        .child(if needs_operator && confirming {
                                h_flex()
                                    .flex_none()
                                    .gap_2()
                                    .child(
                                        Button::new("banner-confirm-operator-recover")
                                            .danger()
                                            .small()
                                            .disabled(operator_busy)
                                            .label(tr("Confirm Operator Recovery"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.state.confirming_operator_recovery = false;
                                                (this.callbacks.on_operator_recover)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("banner-cancel-operator-recover")
                                            .ghost()
                                            .small()
                                            .label(tr("Cancel"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.state.confirming_operator_recovery = false;
                                                cx.notify();
                                            })),
                                    )
                                    .into_any_element()
                            } else if needs_operator {
                                Button::new("banner-operator-recover")
                                    .danger()
                                    .small()
                                    .disabled(operator_busy)
                                    .label(if operator_busy {
                                        tr("Recovering...")
                                    } else {
                                        tr("Operator Recover...")
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.confirming_operator_recovery = true;
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                Button::new("banner-retry-cleanup")
                                    .danger()
                                    .small()
                                    .label(tr("Retry cleanup"))
                                    .disabled(!retry_allowed)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        (this.callbacks.on_retry_cleanup)(&mut this.state);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                        }),
                )
            })
            .when(self.state.missing_geodata_notice, |col| {
                let busy = self.state.downloading_geodata;
                col.child(
                    h_flex()
                        .id("missing-geodata-banner")
                        .w_full()
                        .px_4()
                        .py_2()
                        .items_center()
                        .justify_between()
                        .bg(warn_bg)
                        .border_b_1()
                        .border_color(border)
                        .child(
                            Label::new(tr(
                                "GeoIP/GeoSite rules need geodata files that have not been downloaded.",
                            ))
                            .text_sm(),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("banner-download-geodata")
                                        .primary()
                                        .small()
                                        .disabled(busy || !self.state.mutations_enabled())
                                        .label(if busy {
                                            tr("Downloading...")
                                        } else {
                                            tr("Download Geodata")
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.state.mutations_enabled() {
                                                return;
                                            }
                                            (this.callbacks.on_download_geodata)(&mut this.state);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("banner-dismiss-geodata")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.missing_geodata_notice = false;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when_some(self.state.status_notice.clone(), |col, notice| {
                col.child(
                    h_flex()
                        .id("status-notice-banner")
                        .w_full()
                        .px_4()
                        .py_1()
                        .items_center()
                        .justify_between()
                        .bg(info_bg)
                        .border_b_1()
                        .border_color(border)
                        .child(Label::new(notice).text_sm())
                        .child(
                            Button::new("dismiss-status-notice")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .accessibility_label(tr("Dismiss"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.status_notice = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
    }

    fn render_upper_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.state.surface {
            PrimarySurface::Onboarding => self.render_onboarding(cx).into_any_element(),
            PrimarySurface::SettingsRepair => self.render_settings_repair(cx).into_any_element(),
            PrimarySurface::Workspace => self.render_sources_workspace(cx).into_any_element(),
        }
    }

    fn render_onboarding(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let card_bg = cx.theme().secondary;
        let online = self.state.mutations_enabled();

        v_flex()
            .id("onboarding-wizard")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_4()
            .child(
                Label::new(tr("Welcome to V2Ray Manager"))
                    .text_lg()
                    .font_semibold(),
            )
            .child(
                Label::new(tr(
                    "Select an installed proxy backend to finish first-run setup.",
                ))
                .text_color(muted),
            )
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_lg()
                    .bg(card_bg)
                    .border_1()
                    .border_color(border)
                    .child(Label::new(tr("Choose Backend")).font_semibold())
                    .child(
                        h_flex().gap_2().children(
                            [
                                (BackendType::Xray, "Xray", "wizard-select-xray"),
                                (BackendType::SingBox, "sing-box", "wizard-select-singbox"),
                                (BackendType::V2ray, "V2Ray", "wizard-select-v2ray"),
                            ]
                            .into_iter()
                            .map(|(backend, label, id)| {
                                let detected = self
                                    .state
                                    .detected_backends
                                    .iter()
                                    .find(|b| b.backend_type == backend);
                                let full_label = match detected {
                                    Some(info) => format!(
                                        "{label} ({})",
                                        info.version.as_deref().unwrap_or("installed")
                                    ),
                                    None => format!("{label} (not detected)"),
                                };
                                Button::new(id)
                                    .when(detected.is_some(), |b| b.primary())
                                    .when(detected.is_none(), |b| b.ghost())
                                    .disabled(!online)
                                    .label(full_label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        (this.callbacks.on_complete_onboarding)(
                                            &mut this.state,
                                            backend,
                                        );
                                        cx.notify();
                                    }))
                            }),
                        ),
                    ),
            )
    }

    fn render_settings_repair(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let online = self.state.mutations_enabled();
        let settings_error = self.state.repair_error.clone().or_else(|| {
            self.state
                .routing_repair_error
                .is_none()
                .then(|| tr("settings.toml could not be parsed"))
        });
        let routing_error = self.state.routing_repair_error.clone();
        v_flex()
            .id("settings-repair-view")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_4()
            .when_some(settings_error, |col, detail| {
                col.child(
                    Label::new(tr("Settings file is damaged"))
                        .text_lg()
                        .font_semibold(),
                )
                .child(Label::new(detail))
                .child(
                    Button::new("repair-reset-settings")
                        .danger()
                        .disabled(!online)
                        .label(tr("Reset Settings to Defaults"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !this.state.mutations_enabled() {
                                return;
                            }
                            (this.callbacks.on_reset_settings)(&mut this.state);
                            this.inputs.sync_from_settings(
                                &this.state.desktop.settings,
                                window,
                                cx,
                            );
                            cx.notify();
                        })),
                )
            })
            .when_some(routing_error, |col, detail| {
                col.child(
                    Label::new(tr("Routing rules file is damaged"))
                        .text_lg()
                        .font_semibold(),
                )
                .child(Label::new(detail))
                .child(
                    Button::new("repair-reset-routing-rules")
                        .danger()
                        .disabled(!online)
                        .label(tr("Reset routing rules"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.state.mutations_enabled() {
                                return;
                            }
                            (this.callbacks.on_reset_routing_rules)(&mut this.state);
                            cx.notify();
                        })),
                )
            })
    }

    fn render_sources_workspace(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.state.active_tab;
        let border = cx.theme().border;

        v_flex()
            .id("sources-workspace")
            .size_full()
            .min_h_0()
            .overflow_hidden()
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
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("tab-subscriptions")
                                    .small()
                                    .when(active_tab == SourceTab::Subscriptions, |b| b.primary())
                                    .when(active_tab != SourceTab::Subscriptions, |b| b.ghost())
                                    .label(format!(
                                        "{} ({})",
                                        tr("Subscriptions"),
                                        self.state.subscriptions.len()
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.toggle_source_tab(SourceTab::Subscriptions);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("tab-nodes")
                                    .small()
                                    .when(active_tab == SourceTab::Nodes, |b| b.primary())
                                    .when(active_tab != SourceTab::Nodes, |b| b.ghost())
                                    .label(format!(
                                        "{} ({})",
                                        tr("Nodes"),
                                        self.state.manual_nodes.len()
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.toggle_source_tab(SourceTab::Nodes);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .w(px(220.))
                                    .child(Input::new(&self.inputs.node_filter)),
                            )
                            .child(
                                h_flex().id("node-filter-mode").gap_1().children(
                                    NodeFilterMode::ALL.into_iter().enumerate().map(
                                        |(idx, mode)| {
                                            Button::new(("node-filter-mode", idx as u64))
                                                .xsmall()
                                                .when(self.state.filter_mode == mode, |button| {
                                                    button.primary()
                                                })
                                                .when(self.state.filter_mode != mode, |button| {
                                                    button.ghost()
                                                })
                                                .label(mode.label())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.state.filter_mode = mode;
                                                    cx.notify();
                                                }))
                                        },
                                    ),
                                ),
                            )
                            .child(match active_tab {
                                SourceTab::Subscriptions => Button::new("page-add-subscription")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .disabled(
                                        self.state.subscriptions_repair_error.is_some()
                                            || !self.state.mutations_enabled(),
                                    )
                                    .label(tr("Add Subscription"))
                                    .accessibility_label(tr("Add Subscription"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        let opening = !this.state.adding_subscription;
                                        this.state.adding_subscription = opening;
                                        if opening {
                                            this.inputs.sub_name.update(cx, |s, cx| {
                                                s.set_value("", window, cx);
                                            });
                                            this.inputs.sub_url.update(cx, |s, cx| {
                                                s.set_value("", window, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                                SourceTab::Nodes => Button::new("page-add-node")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .disabled(
                                        self.state.manual_nodes_repair_error.is_some()
                                            || !self.state.mutations_enabled(),
                                    )
                                    .label(tr("Add Node"))
                                    .accessibility_label(tr("Add Node"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        let opening = !this.state.adding_manual_node;
                                        this.state.adding_manual_node = opening;
                                        if opening {
                                            this.inputs.manual_uri.update(cx, |s, cx| {
                                                s.set_value("", window, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                            }),
                    ),
            )
            .when(
                active_tab == SourceTab::Subscriptions && self.state.adding_subscription,
                |col| col.child(self.render_add_subscription_bar(cx)),
            )
            .when_some(
                (active_tab == SourceTab::Subscriptions)
                    .then_some(self.state.editing_subscription)
                    .flatten(),
                |col, edit_id| col.child(self.render_edit_subscription_bar(edit_id, cx)),
            )
            .when(
                active_tab == SourceTab::Nodes && self.state.adding_manual_node,
                |col| col.child(self.render_add_manual_node_bar(cx)),
            )
            .when_some(
                (active_tab == SourceTab::Nodes)
                    .then_some(self.state.editing_manual_node)
                    .flatten()
                    .filter(|id| self.state.manual_nodes.iter().any(|n| n.id == *id)),
                |col, edit_id| col.child(self.render_edit_manual_node_bar(edit_id, cx)),
            )
            .child(match active_tab {
                SourceTab::Subscriptions => self.render_subscription_list(cx).into_any_element(),
                SourceTab::Nodes => self.render_manual_nodes_list(cx).into_any_element(),
            })
    }

    fn render_add_subscription_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        v_flex()
            .id("add-subscription-form")
            .flex_none()
            .w_full()
            .px_4()
            .py_3()
            .gap_2()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(200.)).child(Input::new(&self.inputs.sub_name)))
                    .child(div().flex_1().child(Input::new(&self.inputs.sub_url)))
                    .child(
                        Button::new("add-sub-submit")
                            .primary()
                            .small()
                            .disabled(!self.state.mutations_enabled())
                            .label(tr("Add"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let name = this.inputs.sub_name.read(cx).value().trim().to_string();
                                let raw_url = crate::desktop::decode_import_link(
                                    this.inputs.sub_url.read(cx).value().trim(),
                                );
                                if raw_url.is_empty() {
                                    this.state.status_notice =
                                        Some(tr("Enter a subscription URL or local file path"));
                                    cx.notify();
                                    return;
                                }
                                if !this.state.mutations_enabled() {
                                    this.state.status_notice =
                                        Some(tr("Daemon unavailable; changes are disabled"));
                                    cx.notify();
                                    return;
                                }
                                if let Err(msg) = validate_subscription_source(&raw_url) {
                                    this.state.status_notice = Some(msg);
                                    cx.notify();
                                    return;
                                }
                                let sub_name = if name.is_empty() {
                                    raw_url
                                        .split('/')
                                        .rfind(|seg| !seg.is_empty())
                                        .unwrap_or("Subscription")
                                        .to_string()
                                } else {
                                    name
                                };
                                (this.callbacks.on_import_subscription)(
                                    &mut this.state,
                                    sub_name,
                                    raw_url,
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("add-sub-cancel")
                            .ghost()
                            .small()
                            .label(tr("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.adding_subscription = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_edit_subscription_bar(
        &self,
        edit_id: Uuid,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let sub = self.state.subscriptions.iter().find(|s| s.id == edit_id);
        let has_profile = sub.is_some_and(|s| s.imported_profile.is_some());
        let use_profile = sub.is_some_and(|s| s.use_imported_profile);

        v_flex()
            .id("edit-subscription-form")
            .flex_none()
            .w_full()
            .px_4()
            .py_3()
            .gap_2()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(200.))
                            .child(Input::new(&self.inputs.edit_sub_name)),
                    )
                    .child(div().flex_1().child(Input::new(&self.inputs.edit_sub_url)))
                    .when(has_profile, |row| {
                        row.child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(Label::new(tr("Use profile")).text_xs())
                                .child(
                                    Switch::new("edit-sub-use-profile")
                                        .checked(use_profile)
                                        .disabled(!self.state.mutations_enabled())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.state.mutations_enabled() {
                                                return;
                                            }
                                            if let Some(slot) = this
                                                .state
                                                .subscriptions
                                                .iter_mut()
                                                .find(|s| s.id == edit_id)
                                            {
                                                slot.use_imported_profile =
                                                    !slot.use_imported_profile;
                                                let use_imported_profile =
                                                    slot.use_imported_profile;
                                                this.state.pending_subscription_mutations.push(
                                                    SubscriptionMutation::SetUseImportedProfile {
                                                        id: edit_id,
                                                        use_imported_profile,
                                                    },
                                                );
                                                (this.callbacks.on_save_subscriptions)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .child(
                        Button::new("edit-sub-save")
                            .primary()
                            .small()
                            .disabled(!self.state.mutations_enabled())
                            .label(tr("Save"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = this
                                    .inputs
                                    .edit_sub_name
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                let raw_url = crate::desktop::decode_import_link(
                                    this.inputs.edit_sub_url.read(cx).value().trim(),
                                );
                                if name.is_empty() || raw_url.is_empty() {
                                    this.state.status_notice =
                                        Some(tr("Subscription name and source are required"));
                                    cx.notify();
                                    return;
                                }
                                if !this.state.mutations_enabled() {
                                    this.state.status_notice =
                                        Some(tr("Daemon unavailable; changes are disabled"));
                                    cx.notify();
                                    return;
                                }
                                let source = match validate_subscription_source(&raw_url) {
                                    Ok(source) => source,
                                    Err(msg) => {
                                        this.state.status_notice = Some(msg);
                                        cx.notify();
                                        return;
                                    }
                                };
                                if let Some(slot) = this
                                    .state
                                    .subscriptions
                                    .iter_mut()
                                    .find(|s| s.id == edit_id)
                                {
                                    slot.name = name.clone();
                                    slot.source = source.clone();
                                    this.state.pending_subscription_mutations.push(
                                        SubscriptionMutation::UpdateMeta {
                                            id: edit_id,
                                            name,
                                            source,
                                        },
                                    );
                                    this.state.editing_subscription = None;
                                    this.state.bump_collection_revision();
                                    (this.callbacks.on_save_subscriptions)(&mut this.state);
                                    this.state.status_notice = Some(tr("Subscription updated"));
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("edit-sub-cancel")
                            .ghost()
                            .small()
                            .label(tr("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.editing_subscription = None;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_add_manual_node_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        h_flex()
            .id("add-manual-node-form")
            .flex_none()
            .w_full()
            .px_4()
            .py_3()
            .gap_2()
            .items_center()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(div().flex_1().child(Input::new(&self.inputs.manual_uri)))
            .child(
                Button::new("add-node-submit")
                    .primary()
                    .small()
                    .disabled(!self.state.mutations_enabled())
                    .label(tr("Import URI"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let raw = this.inputs.manual_uri.read(cx).value().trim().to_string();
                        if raw.is_empty() {
                            this.state.status_notice = Some(tr("Paste a proxy URI first"));
                            cx.notify();
                            return;
                        }
                        if !this.state.mutations_enabled() {
                            this.state.status_notice =
                                Some(tr("Daemon unavailable; changes are disabled"));
                            cx.notify();
                            return;
                        }
                        (this.callbacks.on_import_manual_uri)(&mut this.state, None, raw);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("add-node-cancel")
                    .ghost()
                    .small()
                    .label(tr("Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.adding_manual_node = false;
                        cx.notify();
                    })),
            )
    }

    fn render_edit_manual_node_bar(
        &self,
        node_id: Uuid,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let current_name = self
            .state
            .manual_nodes
            .iter()
            .find(|n| n.id == node_id)
            .and_then(|n| n.node.remark())
            .unwrap_or("Node")
            .to_string();

        h_flex()
            .flex_none()
            .w_full()
            .px_4()
            .py_2()
            .gap_2()
            .items_center()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(Label::new(format!("{}: {current_name}", tr("Replace URI"))).text_xs())
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&self.inputs.edit_manual_uri)),
            )
            .child(
                Button::new("edit-node-save")
                    .primary()
                    .small()
                    .disabled(!self.state.mutations_enabled())
                    .label(tr("Save"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let raw = this
                            .inputs
                            .edit_manual_uri
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if raw.is_empty() {
                            this.state.status_notice = Some(tr("Paste a proxy URI first"));
                            cx.notify();
                            return;
                        }
                        if !this.state.mutations_enabled() {
                            this.state.status_notice =
                                Some(tr("Daemon unavailable; changes are disabled"));
                            cx.notify();
                            return;
                        }
                        (this.callbacks.on_import_manual_uri)(&mut this.state, Some(node_id), raw);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("edit-node-cancel")
                    .ghost()
                    .small()
                    .label(tr("Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.editing_manual_node = None;
                        cx.notify();
                    })),
            )
    }

    fn sub_row_focus_handle(&self, row: SubFocusRow, cx: &mut Context<Self>) -> FocusHandle {
        if let Some(handle) = self.sub_focus.borrow().row_handles.get(&row) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.sub_focus
            .borrow_mut()
            .row_handles
            .insert(row, handle.clone());
        handle
    }

    fn sub_list_cache_key(&self) -> u64 {
        let query = self.state.filter_query.trim().to_lowercase();
        let has_query = !query.is_empty();
        let filtering = has_query || self.state.filter_mode != NodeFilterMode::All;
        let mut hasher = DefaultHasher::new();
        self.state.collection_revision().hash(&mut hasher);
        self.state.filter_mode.label().hash(&mut hasher);
        query.hash(&mut hasher);
        for sub in &self.state.subscriptions {
            sub.id.hash(&mut hasher);
            (self.state.expanded_subs.contains(&sub.id) || has_query).hash(&mut hasher);
            sub.nodes.len().hash(&mut hasher);
            if has_query {
                sub.name.to_lowercase().contains(&query).hash(&mut hasher);
            }
            if filtering {
                for node in &sub.nodes {
                    node.id.hash(&mut hasher);
                    self.state
                        .subscription_node_visible(sub.id, node)
                        .hash(&mut hasher);
                }
            }
        }
        hasher.finish()
    }

    fn cached_subscription_list_rows(&self) -> (Rc<Vec<SubListRow>>, Rc<Vec<Size<Pixels>>>) {
        let key = self.sub_list_cache_key();
        let cached = {
            let cache = self.sub_list_cache.borrow();
            cache
                .as_ref()
                .filter(|cache| cache.key == key)
                .map(|cache| (Rc::clone(&cache.rows), Rc::clone(&cache.sizes)))
        };
        if let Some(cached) = cached {
            return cached;
        }
        let rows = Rc::new(self.subscription_list_rows());
        let sizes = Rc::new(
            rows.iter()
                .map(|row| match row {
                    SubListRow::Subscription { .. } => size(px(0.), SUB_CARD_ROW_HEIGHT),
                    SubListRow::Node { .. } => size(px(0.), SUB_NODE_ROW_HEIGHT),
                })
                .collect::<Vec<_>>(),
        );
        self.sub_list_cache.borrow_mut().replace(SubListCache {
            key,
            rows: Rc::clone(&rows),
            sizes: Rc::clone(&sizes),
        });
        (rows, sizes)
    }

    fn subscription_list_rows(&self) -> Vec<SubListRow> {
        let query = self.state.filter_query.trim().to_lowercase();
        let has_query = !query.is_empty();
        let status_filtering = self.state.filter_mode != NodeFilterMode::All;
        let mut rows = Vec::with_capacity(self.state.subscriptions.len());
        for (sub_index, sub) in self.state.subscriptions.iter().enumerate() {
            let sub_id = sub.id;
            let expanded = self.state.expanded_subs.contains(&sub_id) || has_query;
            if has_query || status_filtering {
                let matching: Vec<usize> = sub
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| self.state.subscription_node_visible(sub_id, n))
                    .map(|(idx, _)| idx)
                    .collect();
                let query_matches_name = has_query && sub.name.to_lowercase().contains(&query);
                if matching.is_empty() && !query_matches_name {
                    continue;
                }
                rows.push(SubListRow::Subscription {
                    sub_index,
                    sub_id,
                    expanded,
                });
                if expanded {
                    let visible_count = matching.len();
                    for (visible_index, node_index) in matching.into_iter().enumerate() {
                        rows.push(SubListRow::Node {
                            sub_index,
                            sub_id,
                            node_index,
                            visible_index,
                            visible_count,
                        });
                    }
                }
            } else {
                rows.push(SubListRow::Subscription {
                    sub_index,
                    sub_id,
                    expanded,
                });
                if expanded {
                    let visible_count = sub.nodes.len();
                    for node_index in 0..visible_count {
                        rows.push(SubListRow::Node {
                            sub_index,
                            sub_id,
                            node_index,
                            visible_index: node_index,
                            visible_count,
                        });
                    }
                }
            }
        }
        rows
    }

    fn manual_list_cache_key(&self) -> u64 {
        manual_list_cache_key_for(&self.state)
    }

    fn sub_focus_order(&self, rows: &[SubListRow]) -> Vec<(SubFocusKey, usize)> {
        let sub_count = self.state.subscriptions.len();
        let moves_blocked = self.state.moves_blocked();
        let online = self.state.mutations_enabled();
        let tun_active = self.state.tun_active_for_probes();
        let real_delay_available = self.state.real_delay_available();
        let connect_enabled = self.state.connect_button_enabled();
        let mut order = Vec::new();
        for (row_index, row) in rows.iter().enumerate() {
            match *row {
                SubListRow::Subscription {
                    sub_index, sub_id, ..
                } => {
                    let Some(sub) = self.state.subscriptions.get(sub_index) else {
                        continue;
                    };
                    let row = SubFocusRow::Subscription(sub_id);
                    let mut push = |control: SubFocusControl, enabled: bool| {
                        if enabled {
                            order.push((SubFocusKey { row, control }, row_index));
                        }
                    };
                    push(SubFocusControl::Expand, true);
                    push(
                        SubFocusControl::Refresh,
                        online && !self.state.refreshing_subs.contains(&sub_id),
                    );
                    let has_nodes = !sub.nodes.is_empty();
                    push(
                        SubFocusControl::Ping,
                        online
                            && !self.state.pinging_subs.contains(&sub_id)
                            && has_nodes
                            && !tun_active,
                    );
                    push(
                        SubFocusControl::RealDelay,
                        online
                            && !self.state.real_delay_subs.contains(&sub_id)
                            && has_nodes
                            && real_delay_available
                            && !tun_active,
                    );
                    push(
                        SubFocusControl::Availability,
                        online
                            && !self.state.availability_subs.contains(&sub_id)
                            && has_nodes
                            && real_delay_available
                            && !tun_active,
                    );
                    push(SubFocusControl::Edit, online);
                    push(
                        SubFocusControl::Sort,
                        online && !moves_blocked && sub.nodes.len() >= 2,
                    );
                    push(
                        SubFocusControl::Up,
                        online && !moves_blocked && sub_index != 0,
                    );
                    push(
                        SubFocusControl::Down,
                        online && !moves_blocked && sub_index + 1 < sub_count,
                    );
                    push(SubFocusControl::Delete, online);
                    push(SubFocusControl::Toggle, online);
                }
                SubListRow::Node {
                    sub_index,
                    sub_id,
                    node_index,
                    visible_index,
                    visible_count,
                } => {
                    let Some(sub) = self.state.subscriptions.get(sub_index) else {
                        continue;
                    };
                    let Some(node) = sub.nodes.get(node_index) else {
                        continue;
                    };
                    let row = SubFocusRow::Node(sub_id, node.id);
                    let mut push = |control: SubFocusControl, enabled: bool| {
                        if enabled {
                            order.push((SubFocusKey { row, control }, row_index));
                        }
                    };
                    push(
                        SubFocusControl::NodeUp,
                        online && !moves_blocked && visible_index != 0,
                    );
                    push(
                        SubFocusControl::NodeDown,
                        online && !moves_blocked && visible_index + 1 < visible_count,
                    );
                    push(SubFocusControl::NodeToggle, online);
                    push(
                        SubFocusControl::NodeConnect,
                        online && sub.enabled && node.enabled && connect_enabled,
                    );
                }
            }
        }
        order
    }

    fn focused_sub_row(&self, window: &Window, cx: &App) -> Option<SubFocusRow> {
        let state = self.sub_focus.borrow();
        state
            .row_handles
            .iter()
            .find(|(_, handle)| handle.contains_focused(window, cx))
            .map(|(row, _)| *row)
    }

    fn focus_sub_key(
        &mut self,
        target: SubFocusKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (rows, _) = self.cached_subscription_list_rows();
        let order = self.sub_focus_order(&rows);
        let Some((_, row_index)) = order.iter().find(|(key, _)| *key == target).copied() else {
            return false;
        };
        self.sub_list_scroll
            .scroll_to_item(row_index, ScrollStrategy::Nearest);
        {
            let mut state = self.sub_focus.borrow_mut();
            state.active = Some(target);
            state.active_row = Some(target.row);
            state.active_row_index = Some(row_index);
        }
        let handle = self.sub_row_focus_handle(target.row, cx);
        if handle.is_rendered(window) {
            Self::focus_sub_control(target, &order, &handle, window, cx);
            cx.notify();
            return true;
        }
        let entity = cx.entity();
        window.on_next_frame(move |window, cx| {
            entity.update(cx, |this, cx| {
                this.focus_sub_key_pending(target, window, cx);
            });
        });
        cx.notify();
        true
    }

    fn focus_sub_key_pending(
        &mut self,
        target: SubFocusKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rows, _) = self.cached_subscription_list_rows();
        let order = self.sub_focus_order(&rows);
        let Some((_, row_index)) = order.iter().find(|(key, _)| *key == target).copied() else {
            return;
        };
        self.sub_list_scroll
            .scroll_to_item(row_index, ScrollStrategy::Nearest);
        let handle = self.sub_row_focus_handle(target.row, cx);
        if !handle.is_rendered(window) {
            let entity = cx.entity();
            window.on_next_frame(move |window, cx| {
                entity.update(cx, |this, cx| {
                    this.focus_sub_key_pending(target, window, cx);
                });
            });
            cx.notify();
            return;
        }
        Self::focus_sub_control(target, &order, &handle, window, cx);
        cx.notify();
    }

    fn focus_sub_control(
        target: SubFocusKey,
        order: &[(SubFocusKey, usize)],
        handle: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ordinal = order
            .iter()
            .take_while(|(key, _)| *key != target)
            .filter(|(key, _)| key.row == target.row)
            .count();
        handle.focus(window, cx);
        for _ in 0..=ordinal {
            window.focus_next(cx);
        }
    }

    fn adjacent_sub_row_target(
        &self,
        row: SubFocusRow,
        forward: bool,
        order: &[(SubFocusKey, usize)],
    ) -> Option<SubFocusKey> {
        let current_row_index = order.iter().find(|(key, _)| key.row == row)?.1;
        let target_row = if forward {
            order
                .iter()
                .find(|(key, row_index)| *row_index > current_row_index && key.row != row)
                .map(|(key, _)| key.row)?
        } else {
            order
                .iter()
                .rev()
                .find(|(key, row_index)| *row_index < current_row_index && key.row != row)
                .map(|(key, _)| key.row)?
        };
        if forward {
            order
                .iter()
                .find(|(key, _)| key.row == target_row)
                .map(|(key, _)| *key)
        } else {
            order
                .iter()
                .rev()
                .find(|(key, _)| key.row == target_row)
                .map(|(key, _)| *key)
        }
    }

    fn on_sub_list_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (rows, _) = self.cached_subscription_list_rows();
        let order = self.sub_focus_order(&rows);
        if order.is_empty() {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            cx.stop_propagation();
            return;
        }
        let focused_row = self.focused_sub_row(window, cx);
        let active = self.sub_focus.borrow().active;
        if let Some(active) = active.filter(|key| Some(key.row) == focused_row) {
            let target = order
                .iter()
                .position(|(key, _)| *key == active)
                .and_then(|index| {
                    if forward {
                        order.get(index + 1).map(|(key, _)| *key)
                    } else {
                        index
                            .checked_sub(1)
                            .and_then(|index| order.get(index).map(|(key, _)| *key))
                    }
                });
            if let Some(target) = target
                && self.focus_sub_key(target, window, cx)
            {
                cx.stop_propagation();
                return;
            }
            if let Some(row) = focused_row
                && let Some(target) = self.adjacent_sub_row_target(row, forward, &order)
                && self.focus_sub_key(target, window, cx)
            {
                cx.stop_propagation();
                return;
            }
            self.sub_focus.borrow_mut().active = None;
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            cx.stop_propagation();
            return;
        }
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let new_row = self.focused_sub_row(window, cx);
        if new_row == focused_row {
            let row_index = focused_row.and_then(|row| {
                order
                    .iter()
                    .find(|(key, _)| key.row == row)
                    .map(|(_, row_index)| *row_index)
            });
            let mut state = self.sub_focus.borrow_mut();
            state.active = None;
            state.active_row = focused_row;
            state.active_row_index = row_index;
            drop(state);
            cx.stop_propagation();
            return;
        }
        if let Some(row) = focused_row
            && let Some(target) = self.adjacent_sub_row_target(row, forward, &order)
            && self.focus_sub_key(target, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        self.sub_focus.borrow_mut().active = None;
        cx.stop_propagation();
    }

    fn restore_sub_list_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.state.modal != ModalView::None
            || self.state.surface != PrimarySurface::Workspace
            || self.state.active_tab != SourceTab::Subscriptions
        {
            return false;
        }
        let (rows, _) = self.cached_subscription_list_rows();
        let order = self.sub_focus_order(&rows);
        let (active_row, active, last_order, previous_index) = {
            let state = self.sub_focus.borrow();
            (
                state.active_row,
                state.active,
                state.last_order.clone(),
                state.active_row_index,
            )
        };
        let Some(active_row) = active_row else {
            return false;
        };
        if let Some((_, row_index)) = order.iter().find(|(key, _)| key.row == active_row) {
            if previous_index == Some(*row_index) {
                return false;
            }
            let target = active
                .filter(|key| key.row == active_row && order.iter().any(|(k, _)| k == key))
                .or_else(|| {
                    order
                        .iter()
                        .find(|(key, _)| key.row == active_row)
                        .map(|(key, _)| *key)
                });
            return target.is_some_and(|target| self.focus_sub_key(target, window, cx));
        }
        let mut target_row = None;
        if let Some(position) = last_order.iter().position(|key| key.row == active_row) {
            let candidates = last_order[position + 1..]
                .iter()
                .map(|key| key.row)
                .chain(last_order[..position].iter().rev().map(|key| key.row));
            for row in candidates {
                if order.iter().any(|(key, _)| key.row == row) {
                    target_row = Some(row);
                    break;
                }
            }
        }
        let target_row = target_row.or_else(|| order.first().map(|(key, _)| key.row));
        if let Some(target_row) = target_row
            && let Some((target, _)) = order.iter().find(|(key, _)| key.row == target_row)
            && self.focus_sub_key(*target, window, cx)
        {
            return true;
        }
        let mut state = self.sub_focus.borrow_mut();
        state.active = None;
        state.active_row = None;
        state.active_row_index = None;
        false
    }

    fn render_subscription_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        if let Some(detail) = self.state.subscriptions_repair_error.clone() {
            let border = cx.theme().border;
            let danger_bg = cx.theme().danger.opacity(0.14);
            return div()
                .id("subscriptions-repair-banner")
                .flex_1()
                .min_h_0()
                .w_full()
                .p_4()
                .child(
                    h_flex()
                        .w_full()
                        .p_4()
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .bg(danger_bg)
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    Label::new(tr("Subscriptions file is damaged")).font_semibold(),
                                )
                                .child(Label::new(detail).text_sm().text_color(muted)),
                        )
                        .child(
                            Button::new("repair-reset-subscriptions")
                                .danger()
                                .small()
                                .disabled(!self.state.mutations_enabled())
                                .label(tr("Reset Data"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.state.mutations_enabled() {
                                        return;
                                    }
                                    (this.callbacks.on_reset_subscriptions)(&mut this.state);
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element();
        }

        if self.state.subscriptions.is_empty() {
            return div()
                .id("subscriptions-list-empty")
                .flex_1()
                .min_h_0()
                .w_full()
                .p_3()
                .child(
                    v_flex()
                        .p_6()
                        .gap_2()
                        .items_center()
                        .child(Label::new(tr("No Subscriptions")).font_semibold())
                        .child(
                            Label::new(tr("Click 'Add Subscription' to import proxy nodes."))
                                .text_sm()
                                .text_color(muted),
                        ),
                )
                .into_any_element();
        }

        let (rows, item_sizes) = self.cached_subscription_list_rows();
        let order = self.sub_focus_order(&rows);
        let scroll_to = {
            let mut state = self.sub_focus.borrow_mut();
            state.last_order = order.iter().map(|(key, _)| *key).collect();
            let active_row = state.active_row;
            active_row.and_then(|row| {
                let row_index = order
                    .iter()
                    .find(|(key, _)| key.row == row)
                    .map(|(_, row_index)| *row_index)?;
                if state.active_row_index == Some(row_index) {
                    return None;
                }
                state.active_row_index = Some(row_index);
                Some(row_index)
            })
        };
        if let Some(row_index) = scroll_to {
            self.sub_list_scroll
                .scroll_to_item(row_index, ScrollStrategy::Nearest);
        }

        div()
            .id("subscriptions-list-pane")
            .key_context("SubList")
            .on_action(cx.listener(|this, _: &SubListTabNext, window, cx| {
                this.on_sub_list_tab(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SubListTabPrev, window, cx| {
                this.on_sub_list_tab(false, window, cx);
            }))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                v_virtual_list(
                    cx.entity(),
                    "subscriptions-list",
                    item_sizes,
                    move |this, range, _window, cx| {
                        let border = cx.theme().border;
                        let muted = cx.theme().muted_foreground;
                        let card_bg = cx.theme().secondary.opacity(0.35);
                        let active_bg = cx.theme().primary.opacity(0.12);
                        let success_fg = cx.theme().success;
                        let info_fg = cx.theme().info;
                        let sub_count = this.state.subscriptions.len();
                        let online = this.state.mutations_enabled();
                        let moves_blocked = !online || this.state.moves_blocked();
                        let collection_rev = this.state.collection_revision();
                        let rendered_revision = this.state.desktop.snapshot_revision;

                        let mut elements = Vec::with_capacity(range.len());
                        for ix in range {
                            let Some(row) = rows.get(ix) else {
                                continue;
                            };
                            match *row {
                                SubListRow::Subscription {
                                    sub_index,
                                    sub_id,
                                    expanded,
                                } => {
                                    let Some(sub) = this.state.subscriptions.get(sub_index) else {
                                        continue;
                                    };
                                    let is_refreshing =
                                        this.state.refreshing_subs.contains(&sub_id);
                                    let is_pinging = this.state.pinging_subs.contains(&sub_id);
                                    let is_real_delay =
                                        this.state.real_delay_subs.contains(&sub_id);
                                    let is_availability =
                                        this.state.availability_subs.contains(&sub_id);
                                    let tun_active = this.state.tun_active_for_probes();
                                    let real_delay_available = this.state.real_delay_available();
                                    let enabled_count =
                                        sub.nodes.iter().filter(|n| n.enabled).count();
                                    let source_hint = match &sub.source {
                                        SubscriptionSource::Url { url } => url.clone(),
                                        SubscriptionSource::File { path } => path.clone(),
                                    };
                                    let edit_name = sub.name.clone();
                                    let edit_src = source_hint.clone();

                                    elements.push(
                                        div()
                                            .w_full()
                                            .h(SUB_CARD_ROW_HEIGHT)
                                            .pb_2()
                                            .child(
                                                h_flex()
                                                    .id(("sub-group", sub_id.as_u128() as u64))
                                                    .track_focus(
                                                        &this.sub_row_focus_handle(
                                                            SubFocusRow::Subscription(sub_id),
                                                            cx,
                                                        ),
                                                    )
                                                    .tab_stop(false)
                                                    .w_full()
                                                    .h_full()
                                                    .border_1()
                                                    .border_color(border)
                                                    .rounded_md()
                                                    .bg(card_bg)
                                                    .px_2()
                                                    .gap_2()
                                                    .items_center()
                                                    .justify_between()
                                                    .drag_over::<SourceDrag>(|style, _, _, cx| {
                                                        style.bg(cx.theme().drop_target)
                                                    })
                                                    .on_drop(cx.listener(
                                                        move |this, drag: &SourceDrag, _, cx| {
                                                            if !this.state.mutations_enabled()
                                                                || this.moves_blocked(cx)
                                                            {
                                                                return;
                                                            }
                                                            let SourceDrag::Subscription {
                                                                subscription_id: source_id,
                                                                revision,
                                                                daemon_revision,
                                                            } = *drag
                                                            else {
                                                                return;
                                                            };
                                                            if source_id == sub_id {
                                                                return;
                                                            }
                                                            if this
                                                                .state
                                                                .move_subscription_to_rendered(
                                                                    source_id,
                                                                    sub_id,
                                                                    revision,
                                                                    daemon_revision,
                                                                )
                                                                .is_ok()
                                                            {
                                                                (this.callbacks
                                                                    .on_save_subscriptions)(
                                                                    &mut this.state,
                                                                );
                                                                cx.notify();
                                                            }
                                                        },
                                                    ))
                                                    .child(
                                                        h_flex()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .gap_2()
                                                            .items_center()
                                                            .child(
                                                                div()
                                                                    .id((
                                                                        "sub-drag",
                                                                        sub_id.as_u128() as u64,
                                                                    ))
                                                                    .when(!moves_blocked, |grip| {
                                                                        grip.on_drag(
                                                                            SourceDrag::Subscription {
                                                                                subscription_id:
                                                                                    sub_id,
                                                                                revision:
                                                                                    collection_rev,
                                                                                daemon_revision:
                                                                                    rendered_revision,
                                                                            },
                                                                            drag_preview(
                                                                                sub.name.clone(),
                                                                            ),
                                                                        )
                                                                    })
                                                                    .child(
                                                                        Label::new("⋮⋮")
                                                                            .text_xs()
                                                                            .text_color(muted),
                                                                    ),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-expand",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .small()
                                                                .icon(if expanded {
                                                                    IconName::ChevronDown
                                                                } else {
                                                                    IconName::ChevronRight
                                                                })
                                                                .label(format!(
                                                                    "{} ({}/{})",
                                                                    sub.name,
                                                                    enabled_count,
                                                                    sub.nodes.len()
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.state
                                                                            .toggle_subscription_expanded(
                                                                                sub_id,
                                                                            );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .text_xs()
                                                                    .text_color(muted)
                                                                    .child(source_hint),
                                                            ),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .flex_none()
                                                            .gap_1()
                                                            .items_center()
                                                            .child(
                                                                Button::new((
                                                                    "sub-refresh",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::RefreshCw)
                                                                .disabled(is_refreshing || !online)
                                                                .accessibility_label(tr(
                                                                    "Refresh Subscription",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        (this.callbacks
                                                                            .on_refresh_subscription)(
                                                                            &mut this.state,
                                                                            sub_id,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-ping",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(if is_pinging {
                                                                    "..."
                                                                } else {
                                                                    "Ping"
                                                                })
                                                                .disabled(
                                                                    !online
                                                                        || is_pinging
                                                                        || sub.nodes.is_empty()
                                                                        || tun_active,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        (this.callbacks
                                                                            .on_ping_subscription)(
                                                                            &mut this.state,
                                                                            sub_id,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-real-delay",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(if is_real_delay {
                                                                    "..."
                                                                } else {
                                                                    "Delay"
                                                                })
                                                                .disabled(
                                                                    !online
                                                                        || is_real_delay
                                                                        || sub.nodes.is_empty()
                                                                        || !real_delay_available
                                                                        || tun_active,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        (this.callbacks
                                                                            .on_real_delay_subscription)(
                                                                            &mut this.state,
                                                                            sub_id,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-availability",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(if is_availability {
                                                                    "..."
                                                                } else {
                                                                    "Check"
                                                                })
                                                                .disabled(
                                                                    !online
                                                                        || is_availability
                                                                        || sub.nodes.is_empty()
                                                                        || !real_delay_available
                                                                        || tun_active,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        (this.callbacks
                                                                            .on_availability_subscription)(
                                                                            &mut this.state,
                                                                            sub_id,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-edit",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::Settings2)
                                                                .disabled(!online)
                                                                .accessibility_label(tr(
                                                                    "Edit Subscription",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        this.state
                                                                            .editing_subscription =
                                                                            Some(sub_id);
                                                                        let n = edit_name.clone();
                                                                        let s = edit_src.clone();
                                                                        this.inputs
                                                                            .edit_sub_name
                                                                            .update(cx, |inp, cx| {
                                                                                inp.set_value(
                                                                                    n, window, cx,
                                                                                )
                                                                            });
                                                                        this.inputs
                                                                            .edit_sub_url
                                                                            .update(cx, |inp, cx| {
                                                                                inp.set_value(
                                                                                    s, window, cx,
                                                                                )
                                                                            });
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-sort",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::SortAscending)
                                                                .disabled(
                                                                    moves_blocked
                                                                        || sub.nodes.len() < 2,
                                                                )
                                                                .accessibility_label(tr(
                                                                    "Sort by Latency",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if this
                                                                            .state
                                                                            .sort_subscription_by_latency(
                                                                                sub_id,
                                                                            )
                                                                        {
                                                                            (this.callbacks
                                                                                .on_save_subscriptions)(
                                                                                &mut this.state,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-up",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::ArrowUp)
                                                                .disabled(
                                                                    moves_blocked || sub_index == 0,
                                                                )
                                                                .accessibility_label(tr("Move Up"))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if this
                                                                            .state
                                                                            .move_subscription(
                                                                                sub_id, -1,
                                                                            )
                                                                        {
                                                                            (this.callbacks
                                                                                .on_save_subscriptions)(
                                                                                &mut this.state,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-down",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::ArrowDown)
                                                                .disabled(
                                                                    moves_blocked
                                                                        || sub_index + 1
                                                                            >= sub_count,
                                                                )
                                                                .accessibility_label(tr(
                                                                    "Move Down",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if this
                                                                            .state
                                                                            .move_subscription(
                                                                                sub_id, 1,
                                                                            )
                                                                        {
                                                                            (this.callbacks
                                                                                .on_save_subscriptions)(
                                                                                &mut this.state,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "sub-delete",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::Delete)
                                                                .disabled(!online)
                                                                .accessibility_label(tr(
                                                                    "Delete Subscription",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        if this
                                                                            .state
                                                                            .delete_subscription(
                                                                                sub_id,
                                                                            )
                                                                        {
                                                                            (this.callbacks
                                                                                .on_save_subscriptions)(
                                                                                &mut this.state,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Switch::new((
                                                                    "sub-toggle",
                                                                    sub_id.as_u128() as u64,
                                                                ))
                                                                .checked(sub.enabled)
                                                                .disabled(!online)
                                                                .accessibility_label(format!(
                                                                    "{} {}",
                                                                    tr("Enable"),
                                                                    sub.name
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        this.state
                                                                            .toggle_subscription_enabled(
                                                                                sub_id,
                                                                            );
                                                                        (this.callbacks
                                                                            .on_save_subscriptions)(
                                                                            &mut this.state,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            ),
                                                    ),
                                            )
                                            .into_any_element(),
                                    );
                                }
                                SubListRow::Node {
                                    sub_index,
                                    sub_id,
                                    node_index,
                                    visible_index,
                                    visible_count,
                                } => {
                                    let Some(sub) = this.state.subscriptions.get(sub_index) else {
                                        continue;
                                    };
                                    let Some(node) = sub.nodes.get(node_index) else {
                                        continue;
                                    };
                                    let node_id = node.id;
                                    let name =
                                        node.node.remark().unwrap_or("Unnamed Node").to_string();
                                    let subtitle = format_node_subtitle(&node.node);
                                    let latency = format_latency_pill(
                                        node.last_latency_ms,
                                        node.last_real_delay_ms,
                                    );
                                    let target = ConnectionNodeRef::Subscription {
                                        subscription_id: sub_id,
                                        node_id,
                                    };
                                    let egress_pill =
                                        this.state.node_egress.get(&target).map(|e| {
                                            if e.location.is_empty() {
                                                e.address.clone()
                                            } else {
                                                e.location.clone()
                                            }
                                        });
                                    let verdict_pill = this
                                        .state
                                        .node_verdicts
                                        .get(&target)
                                        .and_then(format_verdict_pill);
                                    let is_active = this.state.active_node == Some(target);
                                    let drag_label = name.clone();

                                    elements.push(
                                        div()
                                            .w_full()
                                            .h(SUB_NODE_ROW_HEIGHT)
                                            .pb_1()
                                            .child(
                                                h_flex()
                                                    .id((
                                                        "sub-node-row",
                                                        node_id.as_u128() as u64,
                                                    ))
                                                    .track_focus(
                                                        &this.sub_row_focus_handle(
                                                            SubFocusRow::Node(sub_id, node_id),
                                                            cx,
                                                        ),
                                                    )
                                                    .tab_stop(false)
                                                    .w_full()
                                                    .h_full()
                                                    .pl_6()
                                                    .pr_2()
                                                    .rounded_sm()
                                                    .bg(if is_active {
                                                        active_bg
                                                    } else {
                                                        card_bg.opacity(0.6)
                                                    })
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .drag_over::<SourceDrag>(|style, _, _, cx| {
                                                        style.bg(cx.theme().drop_target)
                                                    })
                                                    .on_drop(cx.listener(
                                                        move |this, drag: &SourceDrag, _, cx| {
                                                            if !this.state.mutations_enabled()
                                                                || this.moves_blocked(cx)
                                                            {
                                                                return;
                                                            }
                                                            match *drag {
                                                                SourceDrag::Node {
                                                                    subscription_id: source_sub,
                                                                    node_id: source_node,
                                                                    revision,
                                                                    daemon_revision,
                                                                } => {
                                                                    if source_sub != sub_id
                                                                        || source_node == node_id
                                                                    {
                                                                        return;
                                                                    }
                                                                    if this
                                                                        .state
                                                                        .move_subscription_node_to_rendered(
                                                                            source_sub,
                                                                            source_node,
                                                                            sub_id,
                                                                            node_id,
                                                                            revision,
                                                                            daemon_revision,
                                                                        )
                                                                        .is_ok()
                                                                    {
                                                                        (this.callbacks
                                                                            .on_save_subscriptions)(
                                                                            &mut this.state,
                                                                        );
                                                                        cx.notify();
                                                                    }
                                                                }
                                                                SourceDrag::Subscription {
                                                                    subscription_id: source_id,
                                                                    revision,
                                                                    daemon_revision,
                                                                } => {
                                                                    if source_id == sub_id {
                                                                        return;
                                                                    }
                                                                    if this
                                                                        .state
                                                                        .move_subscription_to_rendered(
                                                                            source_id,
                                                                            sub_id,
                                                                            revision,
                                                                            daemon_revision,
                                                                        )
                                                                        .is_ok()
                                                                    {
                                                                        (this.callbacks
                                                                            .on_save_subscriptions)(
                                                                            &mut this.state,
                                                                        );
                                                                        cx.notify();
                                                                    }
                                                                }
                                                                SourceDrag::ManualNode { .. } => {}
                                                            }
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .id((
                                                                "node-drag",
                                                                node_id.as_u128() as u64,
                                                            ))
                                                            .when(!moves_blocked, |grip| {
                                                                grip.on_drag(
                                                                    SourceDrag::Node {
                                                                        subscription_id: sub_id,
                                                                        node_id,
                                                                        revision: collection_rev,
                                                                        daemon_revision:
                                                                            rendered_revision,
                                                                    },
                                                                    drag_preview(
                                                                        drag_label.clone(),
                                                                    ),
                                                                )
                                                            })
                                                            .child(
                                                                Label::new("⋮⋮")
                                                                    .text_xs()
                                                                    .text_color(muted),
                                                            ),
                                                    )
                                                    .child(
                                                        v_flex()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .child(Label::new(name).text_sm())
                                                            .child(
                                                                Label::new(subtitle)
                                                                    .text_xs()
                                                                    .text_color(muted),
                                                            ),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .flex_none()
                                                            .gap_2()
                                                            .items_center()
                                                            .when_some(egress_pill, |row, pill| {
                                                                row.child(
                                                                    div()
                                                                        .px_2()
                                                                        .py(px(1.))
                                                                        .rounded_sm()
                                                                        .border_1()
                                                                        .border_color(border)
                                                                        .text_xs()
                                                                        .text_color(info_fg)
                                                                        .child(pill),
                                                                )
                                                            })
                                                            .when_some(verdict_pill, |row, pill| {
                                                                row.child(
                                                                    div()
                                                                        .px_2()
                                                                        .py(px(1.))
                                                                        .rounded_sm()
                                                                        .border_1()
                                                                        .border_color(border)
                                                                        .text_xs()
                                                                        .text_color(muted)
                                                                        .child(pill),
                                                                )
                                                            })
                                                            .when_some(latency, |row, pill| {
                                                                row.child(
                                                                    div()
                                                                        .px_2()
                                                                        .py(px(1.))
                                                                        .rounded_sm()
                                                                        .border_1()
                                                                        .border_color(border)
                                                                        .text_xs()
                                                                        .text_color(success_fg)
                                                                        .child(pill),
                                                                )
                                                            })
                                                            .child(
                                                                Button::new((
                                                                    "node-up",
                                                                    node_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::ArrowUp)
                                                                .disabled(
                                                                    moves_blocked
                                                                        || visible_index == 0,
                                                                )
                                                                .accessibility_label(tr(
                                                                    "Move Node Up",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if this
                                                                            .state
                                                                            .move_subscription_node(
                                                                                sub_id, node_id, -1,
                                                                            )
                                                                        {
                                                                            (this.callbacks
                                                                                .on_save_subscriptions)(
                                                                                &mut this.state,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "node-down",
                                                                    node_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::ArrowDown)
                                                                .disabled(
                                                                    moves_blocked
                                                                        || visible_index + 1
                                                                            >= visible_count,
                                                                )
                                                                .accessibility_label(tr(
                                                                    "Move Node Down",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if this
                                                                            .state
                                                                            .move_subscription_node(
                                                                                sub_id, node_id, 1,
                                                                            )
                                                                        {
                                                                            (this.callbacks
                                                                                .on_save_subscriptions)(
                                                                                &mut this.state,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Switch::new((
                                                                    "sub-node-enable",
                                                                    node_id.as_u128() as u64,
                                                                ))
                                                                .checked(node.enabled)
                                                                .disabled(!online)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this.state.mutations_enabled() {
                                                                            return;
                                                                        }
                                                                        this.state
                                                                            .toggle_subscription_node_enabled(
                                                                                sub_id, node_id,
                                                                            );
                                                                        (this.callbacks
                                                                            .on_save_subscriptions)(
                                                                            &mut this.state,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                Button::new((
                                                                    "node-connect",
                                                                    node_id.as_u128() as u64,
                                                                ))
                                                                .ghost()
                                                                .small()
                                                                .icon(IconName::Play)
                                                                .label(tr("Connect"))
                                                                .disabled(
                                                                    !online
                                                                        || !sub.enabled
                                                                        || !node.enabled
                                                                        || !this
                                                                            .state
                                                                            .connect_button_enabled(),
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        (this.callbacks
                                                                            .on_connect_node)(
                                                                            &mut this.state,
                                                                            target,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            ),
                                                    ),
                                            )
                                            .into_any_element(),
                                    );
                                }
                            }
                        }
                        elements
                    },
                )
                .track_scroll(&self.sub_list_scroll)
                .size_full()
                .p_3(),
            )
            .child(Scrollbar::vertical(&self.sub_list_scroll))
            .into_any_element()
    }

    fn render_manual_nodes_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let card_bg = cx.theme().secondary.opacity(0.35);
        let active_bg = cx.theme().primary.opacity(0.12);

        let mut container = v_flex()
            .id("manual-nodes-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .p_3()
            .gap_2();

        if let Some(detail) = self.state.manual_nodes_repair_error.clone() {
            let danger_bg = cx.theme().danger.opacity(0.14);
            return container.child(
                h_flex()
                    .id("manual-nodes-repair-banner")
                    .w_full()
                    .p_4()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(danger_bg)
                    .child(
                        v_flex()
                            .gap_1()
                            .child(Label::new(tr("Manual nodes file is damaged")).font_semibold())
                            .child(Label::new(detail).text_sm().text_color(muted)),
                    )
                    .child(
                        Button::new("repair-reset-manual-nodes")
                            .danger()
                            .small()
                            .disabled(!self.state.mutations_enabled())
                            .label(tr("Reset Data"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.state.mutations_enabled() {
                                    return;
                                }
                                (this.callbacks.on_reset_manual_nodes)(&mut this.state);
                                cx.notify();
                            })),
                    ),
            );
        }

        if self.state.manual_nodes.is_empty() {
            return container.child(
                v_flex()
                    .p_6()
                    .gap_2()
                    .items_center()
                    .child(Label::new(tr("No Manual Nodes")).font_semibold())
                    .child(
                        Label::new(tr(
                            "Click 'Add Node' to import a VLESS/VMess/SS/Trojan URI.",
                        ))
                        .text_sm()
                        .text_color(muted),
                    ),
            );
        }

        let manual_count = self.state.manual_nodes.len();
        let online = self.state.mutations_enabled();
        let moves_blocked = !online || self.state.moves_blocked();
        let tun_active = self.state.tun_active_for_probes();
        let success_fg = cx.theme().success;
        let visible_indices =
            self.visible_index_cache
                .borrow_mut()
                .indices(self.manual_list_cache_key(), || {
                    self.state
                        .manual_nodes
                        .iter()
                        .enumerate()
                        .filter(|(_, node)| self.state.manual_node_visible(node))
                        .map(|(index, _)| index)
                        .collect()
                });

        for &index in visible_indices.iter() {
            let Some(node) = self.state.manual_nodes.get(index) else {
                continue;
            };
            let node_id = node.id;
            let name = node.node.remark().unwrap_or("Unnamed Node").to_string();
            let drag_label = name.clone();
            let subtitle = format_node_subtitle(&node.node);
            let target = ConnectionNodeRef::Manual { node_id };
            let is_active = self.state.active_node == Some(target);
            let latency = format_latency_pill(
                self.state.node_tcp_latency.get(&target).copied(),
                self.state.node_real_delay.get(&target).copied(),
            );

            container = container.child(
                h_flex()
                    .id(("manual-row", node_id.as_u128() as u64))
                    .w_full()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .bg(if is_active { active_bg } else { card_bg })
                    .p_2()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .drag_over::<SourceDrag>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(move |this, drag: &SourceDrag, _, cx| {
                        if !this.state.mutations_enabled() || this.moves_blocked(cx) {
                            return;
                        }
                        let SourceDrag::ManualNode {
                            node_id: source_id,
                            revision,
                        } = *drag
                        else {
                            return;
                        };
                        if source_id == node_id {
                            return;
                        }
                        if this
                            .state
                            .move_manual_node_to(source_id, node_id, revision)
                            .is_ok()
                        {
                            (this.callbacks.on_save_manual_nodes)(&mut this.state);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .id(("manual-drag", node_id.as_u128() as u64))
                            .when(!moves_blocked, |grip| {
                                grip.on_drag(
                                    SourceDrag::ManualNode {
                                        node_id,
                                        revision: self.state.collection_revision(),
                                    },
                                    drag_preview(drag_label.clone()),
                                )
                            })
                            .child(Label::new("⋮⋮").text_xs().text_color(muted)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(name).text_sm())
                            .child(Label::new(subtitle).text_xs().text_color(muted)),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .items_center()
                            .when_some(latency, |row, pill| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py(px(1.))
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(border)
                                        .text_xs()
                                        .text_color(success_fg)
                                        .child(pill),
                                )
                            })
                            .child(
                                Button::new(("manual-up", node_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .disabled(moves_blocked || index == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.state.move_manual_node(node_id, -1) {
                                            (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(("manual-down", node_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowDown)
                                    .disabled(moves_blocked || index + 1 >= manual_count)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.state.move_manual_node(node_id, 1) {
                                            (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(("manual-edit", node_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Settings2)
                                    .disabled(!online)
                                    .accessibility_label(tr("Edit Node URI"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        this.state.editing_manual_node = Some(node_id);
                                        this.inputs
                                            .edit_manual_uri
                                            .update(cx, |s, cx| s.set_value("", window, cx));
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("manual-ping", node_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .label("Ping")
                                    .disabled(!online || tun_active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        (this.callbacks.on_ping_manual_node)(
                                            &mut this.state,
                                            node_id,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("manual-delete", node_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Delete)
                                    .disabled(!online)
                                    .accessibility_label(tr("Delete Node"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        if this.state.delete_manual_node(node_id) {
                                            (this.callbacks.on_clear_manual_node_samples)(
                                                &mut this.state,
                                                node_id,
                                            );
                                            (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Switch::new(("manual-enable", node_id.as_u128() as u64))
                                    .checked(node.enabled)
                                    .disabled(!online)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        this.state.toggle_manual_node_enabled(node_id);
                                        (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("manual-connect", node_id.as_u128() as u64))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Play)
                                    .label(tr("Connect"))
                                    .disabled(
                                        !online
                                            || !node.enabled
                                            || !self.state.connect_button_enabled(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.state.mutations_enabled() {
                                            return;
                                        }
                                        (this.callbacks.on_connect_node)(&mut this.state, target);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        container
    }

    fn render_logs_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let bg = cx.theme().background;
        let mono_font = cx.theme().mono_font_family.clone();
        let log_filter_value = self.inputs.log_filter.read(cx).value().to_string();
        let log_query = log_filter_value.trim().to_lowercase();
        let total_logs = self.state.logs.len();
        let filtered_indices: Option<Rc<Vec<usize>>> = self.log_match_cache.borrow_mut().indices(
            self.state.logs.lines(),
            &log_filter_value,
            self.state.logs.tail_revision(),
        );
        let shown_count = filtered_indices
            .as_ref()
            .map_or(total_logs, |indices| indices.len());

        let total_appended = self.state.logs.total_appended;
        let dropped_total = self.state.logs.dropped_total;
        let appended = total_appended != self.last_log_total.get();
        self.last_log_total.set(total_appended);
        let shown_changed = shown_count != self.last_log_shown.get();
        self.last_log_shown.set(shown_count);
        let initialized = self.logs_initialized.replace(true);
        let at_tail = self.logs_scroll.is_scrolled_to_end().unwrap_or(true);
        if should_scroll_logs(shown_count, at_tail, initialized, appended, shown_changed) {
            self.logs_scroll
                .scroll_to_item(shown_count - 1, ScrollStrategy::Bottom);
        }

        v_flex()
            .id("logs-pane")
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(bg)
            .border_t_1()
            .border_color(border)
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .px_4()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Label::new(if log_query.is_empty() {
                                    format!("{} ({total_logs})", tr("Logs"))
                                } else {
                                    format!("{} ({shown_count}/{total_logs})", tr("Logs"))
                                })
                                .text_xs()
                                .text_color(muted),
                            )
                            .when(dropped_total > 0, |row| {
                                row.child(
                                    Label::new(
                                        tr("{n} lines dropped")
                                            .replace("{n}", &dropped_total.to_string()),
                                    )
                                    .text_xs()
                                    .text_color(muted),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().w(px(200.)).child(Input::new(&self.inputs.log_filter)))
                            .child(
                                Button::new("logs-copy")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .label(tr("Copy"))
                                    .disabled(shown_count == 0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let query =
                                            this.inputs.log_filter.read(cx).value().to_string();
                                        let copy_text =
                                            format_logs_for_copy(this.state.logs.lines(), &query);
                                        if !copy_text.is_empty() {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_text,
                                            ));
                                            this.state.status_notice =
                                                Some(tr("Logs copied to clipboard"));
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("logs-clear")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Delete)
                                    .label(tr("Clear Logs"))
                                    .accessibility_label(tr("Clear Logs"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        (this.callbacks.on_clear_logs)(&mut this.state);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when(self.state.logs.shows_stopped_indicator(), |col| {
                col.child(
                    h_flex()
                        .id("logs-stopped-indicator")
                        .flex_none()
                        .px_4()
                        .py_1()
                        .child(
                            Label::new(tr(
                                "Process not running. Showing the most recent logs from this session.",
                            ))
                            .text_xs()
                            .text_color(muted),
                        ),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .font_family(mono_font)
                    .text_xs()
                    .child(
                        uniform_list(
                            "logs-content",
                            shown_count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _window, _cx| {
                                let lines = this.state.logs.lines();
                                range
                                    .filter_map(|ix| {
                                        let line_idx = match &filtered_indices {
                                            Some(indices) => *indices.get(ix)?,
                                            None => ix,
                                        };
                                        let line = lines.get(line_idx)?.clone();
                                        Some(
                                            div()
                                                .id(("log-row", line_idx))
                                                .h(LOG_LINE_ROW_HEIGHT)
                                                .w_full()
                                                .px_4()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .tooltip({
                                                    let line = line.clone();
                                                    move |window, cx| {
                                                        Tooltip::new(line.clone())
                                                            .max_w(px(640.))
                                                            .whitespace_normal()
                                                            .build(window, cx)
                                                    }
                                                })
                                                .child(Label::new(line).text_xs())
                                                .into_any_element(),
                                        )
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(&self.logs_scroll)
                        .size_full()
                        .py_2(),
                    )
                    .child(Scrollbar::vertical(&self.logs_scroll)),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let dot_color = match self.state.desktop.process_state {
            ProcessState::Running => cx.theme().success,
            ProcessState::Starting | ProcessState::Stopping => cx.theme().warning,
            ProcessState::Error { .. } => cx.theme().danger,
            ProcessState::Stopped => muted,
        };
        let label = self.state.connect_button_label();
        let destructive = self.state.connect_button_is_destructive();
        let enabled = self.state.connect_button_enabled();
        let icon = if destructive {
            IconName::Square
        } else {
            IconName::Play
        };
        let settings = &self.state.desktop.settings;
        let proxy_summary = if settings.tun.enabled {
            format!(
                "SOCKS :{} · HTTP :{} · TUN {}",
                settings.socks_port, settings.http_port, settings.tun.interface_name
            )
        } else {
            format!(
                "SOCKS :{} · HTTP :{}",
                settings.socks_port, settings.http_port
            )
        };

        h_flex()
            .id("connection-status-bar")
            .flex_none()
            .w_full()
            .px_4()
            .py_2()
            .items_center()
            .justify_between()
            .bg(bg)
            .border_t_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().size(px(10.)).rounded_full().bg(dot_color))
                    .child(Label::new(self.state.status_text()).text_sm().font_medium())
                    .child(Label::new(proxy_summary).text_xs().text_color(muted)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .when(self.state.bridge_retry_visible(), |row| {
                        row.child(
                            Button::new("daemon-retry-btn")
                                .small()
                                .label(tr("Retry daemon"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    (this.callbacks.on_retry_daemon)(&mut this.state);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("connect-toggle-btn")
                            .when(destructive, |b| b.danger())
                            .when(!destructive, |b| b.primary())
                            .icon(icon)
                            .label(label)
                            .disabled(!enabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                (this.callbacks.on_toggle_connect)(&mut this.state);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bg = cx.theme().background;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let mono_font = cx.theme().mono_font_family.clone();

        match self.state.modal {
            ModalView::None => None,
            ModalView::Preferences(section) => {
                let modal_focus = self.modal_focus.clone();
                let return_focus = self.focus_handle.clone();
                Some(render_preferences_modal(
                    self,
                    section,
                    &modal_focus,
                    &return_focus,
                    cx,
                ))
            }
            ModalView::ConfigPreview => {
                let revealed = self.state.lifecycle.drafts.preview_revealed;
                let text = if revealed {
                    self.state.config_preview_json.clone()
                } else {
                    self.state.config_preview_redacted.clone()
                };
                let copy_text = text.clone();
                Some(
                    v_flex()
                        .id("config-preview-modal")
                        .track_focus(&self.modal_focus)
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
                                .child(
                                    v_flex()
                                        .child(
                                            Label::new(tr("Generated Configuration"))
                                                .font_semibold(),
                                        )
                                        .child(
                                            Label::new(self.state.config_preview_path.clone())
                                                .text_xs()
                                                .text_color(muted),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            Button::new("preview-copy")
                                                .ghost()
                                                .small()
                                                .icon(IconName::Copy)
                                                .label(tr("Copy"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            copy_text.clone(),
                                                        ),
                                                    );
                                                    this.state.status_notice = Some(tr(
                                                        "Configuration copied to clipboard",
                                                    ));
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("preview-toggle-reveal")
                                                .ghost()
                                                .small()
                                                .icon(if revealed {
                                                    IconName::EyeOff
                                                } else {
                                                    IconName::Eye
                                                })
                                                .label(if revealed {
                                                    tr("Hide Secrets")
                                                } else {
                                                    tr("Reveal Secrets")
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.state.lifecycle.drafts.preview_revealed =
                                                        !this
                                                            .state
                                                            .lifecycle
                                                            .drafts
                                                            .preview_revealed;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("preview-close")
                                                .ghost()
                                                .small()
                                                .icon(IconName::Close)
                                                .accessibility_label(tr("Close"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_modal(window, cx);
                                                    this.focus_handle.focus(window, cx);
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("config-preview-scroll")
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_y_scrollbar()
                                .p_4()
                                .font_family(mono_font)
                                .text_xs()
                                .child(Label::new(text)),
                        )
                        .into_any_element(),
                )
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceDrag {
    Subscription {
        subscription_id: Uuid,
        revision: u64,
        daemon_revision: u64,
    },
    Node {
        subscription_id: Uuid,
        node_id: Uuid,
        revision: u64,
        daemon_revision: u64,
    },
    ManualNode {
        node_id: Uuid,
        revision: u64,
    },
}

struct DragPreview {
    label: String,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(Label::new(self.label.clone()).text_sm())
    }
}

fn drag_preview(
    label: String,
) -> impl Fn(&SourceDrag, Point<Pixels>, &mut Window, &mut App) -> Entity<DragPreview> {
    move |_, _, _, cx| {
        let label = label.clone();
        cx.new(move |_| DragPreview { label })
    }
}

fn format_node_subtitle(node: &ProxyNode) -> String {
    let proto = match node {
        ProxyNode::Vless(_) => "VLESS",
        ProxyNode::Vmess(_) => "VMess",
        ProxyNode::Shadowsocks(_) => "SS",
        ProxyNode::Trojan(_) => "Trojan",
    };
    format!("{proto} · {}:{}", node.address(), node.port())
}

fn format_latency_pill(tcp_ms: Option<u64>, real_ms: Option<u64>) -> Option<String> {
    match (tcp_ms, real_ms) {
        (Some(t), Some(r)) => Some(format!("{t}ms · real {r}ms")),
        (Some(t), None) => Some(format!("{t}ms")),
        (None, Some(r)) => Some(format!("real {r}ms")),
        (None, None) => None,
    }
}

fn format_verdict_pill(verdicts: &HashMap<String, VerdictRecord>) -> Option<String> {
    if verdicts.is_empty() {
        return None;
    }
    let ok = verdicts
        .values()
        .filter(|v| v.result == AvailabilityVerdict::Available)
        .count();
    Some(format!("{ok}/{} ok", verdicts.len()))
}

fn node_matches_query(node: &ProxyNode, query: &str) -> bool {
    let remark_hit = node
        .remark()
        .is_some_and(|r| r.to_lowercase().contains(query));
    let addr_hit = node.address().to_lowercase().contains(query);
    remark_hit || addr_hit
}

impl Focusable for ShellView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let fg = cx.theme().foreground;

        if self.state.inputs_stale {
            self.inputs
                .sync_from_settings(&self.state.desktop.settings, window, cx);
            self.state.inputs_stale = false;
        }

        if let Some(modal) = self.render_modal(cx) {
            return v_flex()
                .id("gpui-shell-root")
                .track_focus(&self.focus_handle)
                .on_action(cx.listener(|this, _: &CloseModalOrForm, window, cx| {
                    this.close_modal(window, cx);
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
                    if (this.callbacks.on_quit_app)(&mut this.state, cx) {
                        cx.quit();
                    }
                }))
                .size_full()
                .overflow_hidden()
                .bg(bg)
                .text_color(fg)
                .child(modal);
        }

        v_flex()
            .id("gpui-shell-root")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModalOrForm, _, cx| {
                this.state.adding_subscription = false;
                this.state.adding_manual_node = false;
                this.state.editing_subscription = None;
                this.state.editing_manual_node = None;
                this.state.confirming_operator_recovery = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenPreferences, window, cx| {
                this.inputs
                    .sync_from_settings(&this.state.desktop.settings, window, cx);
                this.state.open_preferences(PreferencesSection::System);
                this.modal_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
                if (this.callbacks.on_quit_app)(&mut this.state, cx) {
                    cx.quit();
                }
            }))
            .size_full()
            .overflow_hidden()
            .bg(bg)
            .text_color(fg)
            .child(self.render_header(cx))
            .child(self.render_banners(cx))
            .child(
                div().flex_1().min_h_0().w_full().overflow_hidden().child(
                    v_resizable("main-vertical-split")
                        .child(
                            resizable_panel().size(px(460.)).fixed().child(
                                div()
                                    .size_full()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(self.render_upper_pane(cx)),
                            ),
                        )
                        .child(
                            resizable_panel().child(
                                div()
                                    .size_full()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(self.render_logs_pane(cx)),
                            ),
                        ),
                ),
            )
            .child(self.render_status_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{BoundedLogView, LogMatchCache, NodeFilterMode, ProbeInputs, ShellState};
    use uuid::Uuid;
    use v2ray_rs_core::geo_probe::AvailabilityVerdict;
    use v2ray_rs_core::models::{
        AppSettings, ConnectionNodeRef, ManualNode, ProxyNode, Subscription, SubscriptionNode,
        VerdictRecord, VlessConfig,
    };

    fn proxy_node(remark: &str) -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "192.0.2.1".to_string(),
            port: 443,
            uuid: Uuid::from_u128(99).to_string(),
            encryption: None,
            flow: None,
            transport: Default::default(),
            tls: None,
            remark: Some(remark.to_string()),
        })
    }

    fn subscription_node(id: Uuid, remark: &str, enabled: bool) -> SubscriptionNode {
        SubscriptionNode {
            id,
            node: proxy_node(remark),
            enabled,
            last_latency_ms: None,
            last_real_delay_ms: None,
        }
    }

    fn state_with_subscription(nodes: Vec<SubscriptionNode>) -> (ShellState, Uuid) {
        let mut state = ShellState::new(AppSettings::default());
        let mut sub = Subscription::new_from_file("Test", "test.txt");
        sub.id = Uuid::from_u128(1);
        sub.nodes = nodes;
        let sub_id = sub.id;
        state.subscriptions.push(sub);
        (state, sub_id)
    }

    fn visible_ids(state: &ShellState, sub_id: Uuid) -> Vec<Uuid> {
        state.subscriptions[0]
            .nodes
            .iter()
            .filter(|node| {
                state.node_visible(
                    ConnectionNodeRef::Subscription {
                        subscription_id: sub_id,
                        node_id: node.id,
                    },
                    node.enabled,
                    &node.node,
                )
            })
            .map(|node| node.id)
            .collect()
    }

    fn available_verdicts() -> HashMap<String, VerdictRecord> {
        HashMap::from([(
            "service".to_string(),
            VerdictRecord {
                result: AvailabilityVerdict::Available,
                checked_at: chrono::Utc::now(),
            },
        )])
    }

    #[test]
    fn node_visible_combines_status_filter_and_search() {
        let tcp = Uuid::from_u128(10);
        let real = Uuid::from_u128(11);
        let verdict = Uuid::from_u128(12);
        let none = Uuid::from_u128(13);
        let (mut state, sub_id) = state_with_subscription(vec![
            subscription_node(tcp, "Germany TCP", true),
            subscription_node(real, "Germany Real", false),
            subscription_node(verdict, "France Verdict", true),
            subscription_node(none, "Germany None", true),
        ]);
        let tcp_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: tcp,
        };
        let real_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: real,
        };
        let verdict_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: verdict,
        };
        state.node_tcp_latency.insert(tcp_ref, 42);
        state.node_real_delay.insert(real_ref, 85);
        state
            .node_verdicts
            .insert(verdict_ref, available_verdicts());

        assert_eq!(visible_ids(&state, sub_id), vec![tcp, real, verdict, none]);

        state.filter_mode = NodeFilterMode::Enabled;
        assert_eq!(visible_ids(&state, sub_id), vec![tcp, verdict, none]);

        state.filter_mode = NodeFilterMode::Reachable;
        assert_eq!(visible_ids(&state, sub_id), vec![tcp, real, verdict]);

        state.filter_mode = NodeFilterMode::All;
        state.filter_query = "germany".to_string();
        assert_eq!(visible_ids(&state, sub_id), vec![tcp, real, none]);

        state.filter_mode = NodeFilterMode::Enabled;
        state.filter_query = "  GERMANY  ".to_string();
        assert_eq!(visible_ids(&state, sub_id), vec![tcp, none]);

        state.filter_mode = NodeFilterMode::Reachable;
        state.filter_query = "germany".to_string();
        assert_eq!(visible_ids(&state, sub_id), vec![tcp, real]);
    }

    #[test]
    fn moves_blocked_reflects_search_and_filter_mode() {
        let mut state = ShellState::new(AppSettings::default());
        assert!(!state.moves_blocked());
        state.filter_query = "  ".to_string();
        assert!(!state.moves_blocked());
        state.filter_query = " node ".to_string();
        assert!(state.moves_blocked());
        state.filter_query.clear();
        assert!(!state.moves_blocked());
        state.filter_mode = NodeFilterMode::Enabled;
        assert!(state.moves_blocked());
        state.filter_mode = NodeFilterMode::Reachable;
        assert!(state.moves_blocked());
        state.filter_query = "node".to_string();
        assert!(state.moves_blocked());
        state.filter_query.clear();
        state.filter_mode = NodeFilterMode::All;
        assert!(!state.moves_blocked());
    }

    #[test]
    fn failed_tcp_probe_clears_only_tcp_signal() {
        let real = Uuid::from_u128(20);
        let verdict = Uuid::from_u128(21);
        let only = Uuid::from_u128(22);
        let (mut state, sub_id) = state_with_subscription(vec![
            subscription_node(real, "Real", true),
            subscription_node(verdict, "Verdict", true),
            subscription_node(only, "Only", true),
        ]);
        let real_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: real,
        };
        let verdict_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: verdict,
        };
        let only_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id: only,
        };
        let verdicts = available_verdicts();
        state.subscriptions[0].nodes[0].last_real_delay_ms = Some(111);
        state.node_verdicts.insert(verdict_ref, verdicts.clone());
        state.apply_tcp_probe(real_ref, Some(50));
        state.apply_tcp_probe(verdict_ref, Some(60));
        state.apply_tcp_probe(only_ref, Some(70));
        assert_eq!(state.node_tcp_latency.len(), 3);
        assert!(state.node_reachable(real_ref));
        assert!(state.node_reachable(verdict_ref));
        assert!(state.node_reachable(only_ref));

        state.apply_tcp_probe(real_ref, None);
        state.apply_tcp_probe(verdict_ref, None);
        state.apply_tcp_probe(only_ref, None);
        assert!(state.node_tcp_latency.is_empty());
        assert!(
            state.subscriptions[0]
                .nodes
                .iter()
                .all(|node| node.last_latency_ms.is_none())
        );
        assert_eq!(
            state.subscriptions[0].nodes[0].last_real_delay_ms,
            Some(111)
        );
        assert!(state.node_reachable(real_ref));
        assert!(state.node_reachable(verdict_ref));
        assert!(!state.node_reachable(only_ref));
    }

    #[test]
    fn probe_result_for_an_edited_node_is_rejected() {
        use std::sync::{Arc, Mutex};

        use crate::desktop::{LatencyWriteState, ProbeKind, probe_targets};

        let node_id = Uuid::from_u128(400);
        let (mut state, sub_id) =
            state_with_subscription(vec![subscription_node(node_id, "Before", true)]);
        let targets = probe_targets(&state.subscriptions[0].nodes);
        let mut edited = proxy_node("After");
        if let ProxyNode::Vless(config) = &mut edited {
            config.port = 8443;
        }
        state.subscriptions[0].nodes[0].node = edited;
        let writes = Arc::new(Mutex::new(LatencyWriteState::default()));
        let revision = writes.lock().unwrap().next_revision();
        let accepted = state.apply_probe_results(
            sub_id,
            ProbeInputs {
                targets: &targets,
                kind: ProbeKind::RealDelay,
                delays: &[(node_id, Some(12))],
                egress: &[],
                verdicts: &[],
                revision,
            },
            &writes,
        );
        assert!(accepted.is_empty());
        assert_eq!(state.subscriptions[0].nodes[0].last_real_delay_ms, None);
    }

    #[test]
    fn discard_keeps_the_banner_until_the_writer_commits() {
        let mut state = ShellState::new(AppSettings::default());
        state.desktop.restart_required = true;
        state.request_discard_restart();
        assert!(state.desktop.restart_required);
        assert!(state.discard_in_flight);

        state.complete_discard(Err("disk full".to_string()));
        assert!(state.desktop.restart_required);
        assert_eq!(state.preferences_error.as_deref(), Some("disk full"));

        state.request_discard_restart();
        state.complete_discard(Ok(()));
        assert!(!state.desktop.restart_required);
        assert!(!state.discard_in_flight);
    }

    #[test]
    fn drag_move_rejects_filter_change_and_stale_revision() {
        let first = Uuid::from_u128(30);
        let second = Uuid::from_u128(31);
        let third = Uuid::from_u128(32);
        let (mut state, sub_id) = state_with_subscription(vec![
            subscription_node(first, "A", true),
            subscription_node(second, "B", true),
            subscription_node(third, "C", true),
        ]);
        state.bump_collection_revision();
        let revision = state.collection_revision();
        let node_ids = |state: &ShellState| {
            state.subscriptions[0]
                .nodes
                .iter()
                .map(|node| node.id)
                .collect::<Vec<_>>()
        };
        let initial = node_ids(&state);
        let daemon_revision = state.desktop.snapshot_revision;

        state.filter_mode = NodeFilterMode::Enabled;
        assert!(
            state
                .move_subscription_node_to_rendered(
                    sub_id,
                    first,
                    sub_id,
                    third,
                    revision,
                    daemon_revision,
                )
                .is_err()
        );
        assert_eq!(node_ids(&state), initial);
        assert_eq!(state.collection_revision(), revision);

        state.filter_mode = NodeFilterMode::All;
        state.bump_collection_revision();
        assert!(
            state
                .move_subscription_node_to_rendered(
                    sub_id,
                    first,
                    sub_id,
                    third,
                    revision,
                    daemon_revision,
                )
                .is_err()
        );
        assert_eq!(node_ids(&state), initial);
        assert_eq!(state.collection_revision(), revision.wrapping_add(1));

        let current = state.collection_revision();
        assert!(
            state
                .move_subscription_node_to_rendered(
                    sub_id,
                    first,
                    sub_id,
                    third,
                    current,
                    daemon_revision,
                )
                .is_ok()
        );
        assert_eq!(node_ids(&state), vec![second, third, first]);
    }

    #[test]
    fn failed_edit_retains_the_draft_until_retry_or_discard() {
        let mut state = ShellState::new(AppSettings::default());
        let committed = state.desktop.settings.clone();
        let mut draft = committed.clone();
        draft.http_port = committed.http_port.wrapping_add(1);
        let seq = state.desktop.begin_settings_write();
        state.desktop.settings = draft.clone();
        state.preferences_feedback = Some("Port saved".to_string());

        assert!(!state.on_settings_saved(seq, Err("disk full".to_string())));
        assert_eq!(state.desktop.settings, draft);
        assert_eq!(state.committed_settings, committed);
        assert_eq!(state.lifecycle.minimize_to_tray, committed.minimize_to_tray);
        assert_eq!(
            state.preferences_error.as_deref(),
            Some("Failed to save settings: disk full")
        );
        assert!(state.preferences_feedback.is_none());
        assert!(state.inputs_stale);

        state.lifecycle.drafts.failed_save_error = Some("blocked".to_string());
        let retry = state.desktop.begin_settings_write();
        let mut saved = draft.clone();
        saved.http_port = draft.http_port.wrapping_add(1);
        assert!(state.on_settings_saved(retry, Ok(std::sync::Arc::new(saved.clone()))));
        assert_eq!(state.committed_settings, saved);
        assert_eq!(state.desktop.settings, saved);
        assert!(state.desktop.settings_save_error.is_none());
        assert!(state.lifecycle.drafts.failed_save_error.is_none());
    }

    #[test]
    fn superseded_receipt_does_not_move_the_baseline() {
        let (mut state, _) = state_with_subscription(Vec::new());
        state.subscriptions[0].name = "older".to_string();
        let (older_revision, _) = state.begin_subscriptions_save();
        state.subscriptions[0].name = "newer".to_string();
        let (newer_revision, newer) = state.begin_subscriptions_save();
        assert_eq!((older_revision, newer_revision), (1, 2));

        assert!(
            !state.on_subscriptions_saved(newer_revision, Ok(std::sync::Arc::new(newer.clone())))
        );
        assert_eq!(state.committed_subscriptions, newer);

        let mut older = newer.clone();
        older[0].name = "older".to_string();
        assert!(!state.on_subscriptions_saved(older_revision, Ok(std::sync::Arc::new(older))));
        assert_eq!(state.committed_subscriptions, newer);
    }

    #[test]
    fn failed_edit_keeps_a_newer_error_on_older_receipt_success() {
        let mut state = ShellState::new(AppSettings::default());
        let committed = state.desktop.settings.clone();
        let older = state.desktop.begin_settings_write();
        let newer = state.desktop.begin_settings_write();
        let mut saved = committed.clone();
        saved.http_port = committed.http_port.wrapping_add(2);
        let mut draft = committed.clone();
        draft.http_port = committed.http_port.wrapping_add(1);
        state.desktop.settings = draft.clone();

        assert!(!state.on_settings_saved(newer, Err("disk full".to_string())));
        assert_eq!(state.desktop.settings, draft);
        assert!(state.on_settings_saved(older, Ok(std::sync::Arc::new(saved.clone()))));
        assert_eq!(state.committed_settings, saved);
        assert_eq!(state.desktop.settings, saved);
        assert_eq!(
            state.preferences_error.as_deref(),
            Some("Failed to save settings: disk full")
        );
    }

    #[test]
    fn failed_edit_resyncs_after_a_baseline_conflict() {
        let mut state = ShellState::new(AppSettings::default());
        let stale = state.committed_settings.clone();
        let mut external = stale.clone();
        external.http_port = stale.http_port.wrapping_add(5);
        state.desktop.settings = external.clone();
        state.settings_baseline.restore(&external);
        let seq = state.desktop.begin_settings_write();
        let mut draft = external.clone();
        draft.http_port = external.http_port.wrapping_add(1);
        state.desktop.settings = draft.clone();

        assert!(
            !state.on_settings_saved(seq, Err("Settings changed in another dialog.".to_string()))
        );
        assert_eq!(state.committed_settings, external);
        assert_eq!(state.desktop.settings, draft);
        assert!(state.preferences_error.is_some());
    }

    #[test]
    fn earlier_ok_receipt_preserves_a_newer_draft_and_advances_the_baseline() {
        let (mut state, _) =
            state_with_subscription(vec![subscription_node(Uuid::from_u128(50), "v1", true)]);
        state.subscriptions[0].name = "one".to_string();
        state.sync_save_baselines();
        let (older_revision, one) = state.begin_subscriptions_save();
        state.subscriptions[0].name = "two".to_string();
        let (newer_revision, _) = state.begin_subscriptions_save();

        assert!(
            !state.on_subscriptions_saved(older_revision, Ok(std::sync::Arc::new(one.clone())))
        );
        assert_eq!(state.committed_subscriptions, one);
        assert_eq!(state.subscriptions_committed_revision, older_revision);
        assert_eq!(state.subscriptions[0].name, "two");
        assert_eq!(state.pending_subscriptions_save, Some(newer_revision));

        assert!(state.on_subscriptions_saved(newer_revision, Err("disk full".to_string())));
        assert_eq!(state.subscriptions, one);
        assert_eq!(state.last_save_error.as_deref(), Some("disk full"));
    }

    #[test]
    fn newer_failure_receipt_before_earlier_success_restores_the_durable_collection() {
        let (mut state, _) =
            state_with_subscription(vec![subscription_node(Uuid::from_u128(51), "v1", true)]);
        state.subscriptions[0].name = "base".to_string();
        state.sync_save_baselines();
        state.subscriptions[0].name = "one".to_string();
        let (older_revision, one) = state.begin_subscriptions_save();
        state.subscriptions[0].name = "two".to_string();
        let (newer_revision, _) = state.begin_subscriptions_save();

        assert!(state.on_subscriptions_saved(newer_revision, Err("disk full".to_string())));
        assert_eq!(state.subscriptions[0].name, "base");

        assert!(
            !state.on_subscriptions_saved(older_revision, Ok(std::sync::Arc::new(one.clone())))
        );
        assert_eq!(state.committed_subscriptions, one);
        assert_eq!(state.subscriptions, one);
        assert_eq!(state.last_save_error.as_deref(), Some("disk full"));
    }

    #[test]
    fn manual_node_receipt_restores_the_durable_collection_after_failure() {
        let mut state = ShellState::new(AppSettings::default());
        state.manual_nodes.push(ManualNode::new(proxy_node("base")));
        state.sync_save_baselines();
        state.manual_nodes[0].node = proxy_node("one");
        let (older_revision, one) = state.begin_manual_nodes_save();
        state.manual_nodes[0].node = proxy_node("two");
        let (newer_revision, _) = state.begin_manual_nodes_save();

        assert!(!state.on_manual_nodes_saved(older_revision, Ok(std::sync::Arc::new(one.clone()))));
        assert_eq!(state.committed_manual_nodes, one);
        assert_eq!(state.manual_nodes[0].node, proxy_node("two"));
        assert!(state.on_manual_nodes_saved(newer_revision, Err("disk full".to_string())));
        assert_eq!(state.manual_nodes, one);
        assert_eq!(state.committed_manual_nodes, one);
    }

    #[test]
    fn discard_invalidates_obsolete_receipts() {
        let mut state = ShellState::new(AppSettings::default());
        let mut old_sub = Subscription::new_from_file("Test", "test.txt");
        old_sub.name = "old".to_string();
        state.subscriptions.push(old_sub);
        state.sync_save_baselines();
        let older_settings = state.desktop.begin_settings_write();
        let newer_settings = state.desktop.begin_settings_write();
        let (subscriptions_revision, _) = state.begin_subscriptions_save();
        let (manual_revision, _) = state.begin_manual_nodes_save();
        let routing_seq = state.desktop.begin_routing_write();

        let restored = AppSettings {
            http_port: AppSettings::default().http_port.wrapping_add(7),
            ..AppSettings::default()
        };
        state.desktop.settings = restored.clone();
        state.committed_settings = restored.clone();
        state.settings_baseline = crate::workspace::SettingsBaseline::new(&restored);
        state.subscriptions[0].name = "restored".to_string();
        state.invalidate_pending_receipts();

        assert!(state.pending_subscription_saves.is_empty());
        assert!(state.pending_manual_nodes_saves.is_empty());
        assert!(state.desktop.routing_writes_in_flight.is_empty());
        assert!(
            !state
                .desktop
                .routing_writes_in_flight
                .contains(&routing_seq)
        );

        assert!(!state.on_settings_saved(
            older_settings,
            Ok(std::sync::Arc::new(AppSettings::default()))
        ));
        assert!(!state.on_settings_saved(newer_settings, Err("stale".to_string())));
        assert_eq!(state.committed_settings, restored);
        assert_eq!(state.desktop.settings, restored);
        assert!(state.preferences_error.is_none());

        let mut stale = state.subscriptions.clone();
        stale[0].name = "stale".to_string();
        assert!(
            !state.on_subscriptions_saved(subscriptions_revision, Ok(std::sync::Arc::new(stale)))
        );
        assert_eq!(state.subscriptions[0].name, "restored");
        assert!(!state.on_manual_nodes_saved(manual_revision, Err("stale".to_string())));
        assert!(state.manual_nodes.is_empty());
    }

    #[test]
    fn discard_reconciles_stale_settings_receipts_without_clearing_newer_writes() {
        let mut state = ShellState::new(AppSettings::default());
        state.desktop.restart_required = true;
        let stale = state.desktop.begin_settings_write();
        state.request_discard_restart();
        assert!(state.discard_in_flight);
        assert_eq!(state.discard_sequence, stale);
        let newer = state.desktop.begin_settings_write();
        assert!(newer > stale);

        let restored = AppSettings {
            http_port: AppSettings::default().http_port.wrapping_add(9),
            ..AppSettings::default()
        };
        state.complete_discard(Ok(()));
        state.desktop.settings = restored.clone();
        state.committed_settings = restored.clone();
        state.settings_baseline = crate::workspace::SettingsBaseline::new(&restored);
        let cutoff = state.invalidate_pending_receipts_through(state.discard_sequence);
        assert_eq!(cutoff, stale);
        assert!(!state.desktop.settings_writes_in_flight.contains(&stale));
        assert!(state.desktop.settings_writes_in_flight.contains(&newer));

        assert!(!state.on_settings_saved(stale, Ok(std::sync::Arc::new(AppSettings::default()))));
        assert_eq!(state.desktop.settings, restored);
        assert_eq!(state.committed_settings, restored);
        assert!(state.preferences_error.is_none());

        assert!(!state.on_settings_saved(newer, Err("disk full".to_string())));
        assert!(
            state
                .preferences_error
                .as_deref()
                .is_some_and(|error| error.contains("disk full"))
        );

        let mut saved = AppSettings::default();
        saved.http_port = saved.http_port.wrapping_add(4);
        let next = state.desktop.begin_settings_write();
        assert!(state.on_settings_saved(next, Ok(std::sync::Arc::new(saved.clone()))));
        assert_eq!(state.committed_settings, saved);
        assert_eq!(state.desktop.settings, saved);
    }

    #[test]
    fn log_matches_are_reused_until_the_tail_moves() {
        let mut logs = BoundedLogView::default();
        logs.append_batch([
            "alpha".to_string(),
            "beta".to_string(),
            "alphabet".to_string(),
        ]);
        let revision = logs.tail_revision();
        let mut cache = LogMatchCache::default();

        let first = cache
            .indices(logs.lines(), "alpha", revision)
            .expect("match");
        let second = cache
            .indices(logs.lines(), "alpha", revision)
            .expect("match");
        assert_eq!(cache.recomputes, 1);
        assert!(std::rc::Rc::ptr_eq(&first, &second));
        assert_eq!(*first, vec![0, 2]);

        let moved = cache
            .indices(logs.lines(), "alpha", revision + 1)
            .expect("match");
        assert_eq!(cache.recomputes, 2);
        assert!(!std::rc::Rc::ptr_eq(&first, &moved));

        let mut cache = LogMatchCache::default();
        let revision = logs.tail_revision();
        cache
            .indices(logs.lines(), "alpha", revision)
            .expect("match");
        logs.clear();
        let cleared_revision = logs.tail_revision();
        assert_ne!(cleared_revision, revision);
        let after_clear = cache.indices(logs.lines(), "alpha", cleared_revision);
        assert_eq!(cache.recomputes, 2);
        assert!(after_clear.expect("filter result").is_empty());

        logs.append_batch(["alpha again".to_string()]);
        let replaced_revision = logs.tail_revision();
        assert_ne!(replaced_revision, cleared_revision);
        let after_replace = cache
            .indices(logs.lines(), "alpha", replaced_revision)
            .expect("match");
        assert_eq!(cache.recomputes, 3);
        assert_eq!(*after_replace, vec![0]);
    }

    #[test]
    fn real_delay_probe_populates_node_real_delay_map() {
        use std::sync::{Arc, Mutex};

        use crate::desktop::{LatencyWriteState, ProbeKind, probe_targets};

        let node_id = Uuid::from_u128(500);
        let (mut state, sub_id) =
            state_with_subscription(vec![subscription_node(node_id, "Real", true)]);
        let targets = probe_targets(&state.subscriptions[0].nodes);
        let writes = Arc::new(Mutex::new(LatencyWriteState::default()));
        let revision = writes.lock().unwrap().next_revision();
        let key = ConnectionNodeRef::Subscription {
            subscription_id: sub_id,
            node_id,
        };
        let accepted = state.apply_probe_results(
            sub_id,
            ProbeInputs {
                targets: &targets,
                kind: ProbeKind::RealDelay,
                delays: &[(node_id, Some(77))],
                egress: &[],
                verdicts: &[],
                revision,
            },
            &writes,
        );
        assert_eq!(accepted.len(), 1);
        assert_eq!(state.node_real_delay.get(&key).copied(), Some(77));
        assert_eq!(state.subscriptions[0].nodes[0].last_real_delay_ms, Some(77));
    }

    #[test]
    fn minimize_to_tray_syncs_on_rollback_and_reset() {
        let mut state = ShellState::new(AppSettings::default());
        assert_eq!(
            state.lifecycle.minimize_to_tray,
            state.desktop.settings.minimize_to_tray
        );
        let seq = state.desktop.begin_settings_write();
        state.desktop.settings.minimize_to_tray = !state.committed_settings.minimize_to_tray;
        state.lifecycle.minimize_to_tray = state.desktop.settings.minimize_to_tray;
        assert!(!state.on_settings_saved(seq, Err("disk full".to_string())));
        assert_eq!(
            state.lifecycle.minimize_to_tray,
            state.committed_settings.minimize_to_tray
        );

        state.lifecycle.minimize_to_tray = !AppSettings::default().minimize_to_tray;
        state.confirm_settings_repair();
        assert_eq!(
            state.lifecycle.minimize_to_tray,
            AppSettings::default().minimize_to_tray
        );
    }

    #[test]
    fn subscription_source_validation_checks_http_syntax_only() {
        assert!(super::is_http_url("HTTPS://example.com/sub"));
        assert!(super::is_http_url("Http://example.com/sub"));
        assert!(matches!(
            super::validate_subscription_source("HTTPS://example.com/sub"),
            Ok(v2ray_rs_core::models::SubscriptionSource::Url { .. })
        ));
        assert!(matches!(
            super::validate_subscription_source("HTTP://127.0.0.1/sub"),
            Ok(v2ray_rs_core::models::SubscriptionSource::Url { .. })
        ));
        assert!(matches!(
            super::validate_subscription_source("http://192.168.1.1/sub"),
            Ok(v2ray_rs_core::models::SubscriptionSource::Url { .. })
        ));
        assert!(super::validate_subscription_source("http://").is_err());
        assert!(matches!(
            super::validate_subscription_source("/tmp/sub.txt"),
            Ok(v2ray_rs_core::models::SubscriptionSource::File { .. })
        ));
    }

    #[test]
    fn merge_refreshed_subscription_preserves_pending_node_toggle() {
        let node_id = Uuid::from_u128(601);
        let (mut state, sub_id) =
            state_with_subscription(vec![subscription_node(node_id, "One", true)]);
        let other_id = Uuid::from_u128(602);
        let mut other = Subscription::new_from_file("Other", "other.txt");
        other.id = other_id;
        state.subscriptions.push(other);
        state.sync_save_baselines();

        state.toggle_subscription_node_enabled(sub_id, node_id);
        let (rev, _) = state.begin_subscriptions_save();
        let mutations = state.take_pending_subscription_mutations();
        state.record_subscription_mutation_batch(rev, mutations);

        let mut refreshed = state.committed_subscriptions.clone();
        refreshed[0].nodes[0].enabled = true;
        refreshed[0].last_updated = Some(chrono::Utc::now());
        assert!(state.merge_refreshed_subscription(sub_id, &refreshed));
        assert!(!state.subscriptions[0].nodes[0].enabled);
        assert_eq!(state.subscriptions[1].id, other_id);
        assert!(state.committed_subscriptions[0].nodes[0].enabled);
    }

    #[test]
    fn logs_scroll_on_initial_render_and_copy_keeps_all_unfiltered_lines() {
        assert!(super::should_scroll_logs(5, true, false, false, false));
        assert!(!super::should_scroll_logs(0, true, false, false, false));
        assert!(!super::should_scroll_logs(5, false, false, false, false));
        assert!(!super::should_scroll_logs(5, true, true, false, false));
        assert!(super::should_scroll_logs(5, true, true, true, true));

        let lines: std::collections::VecDeque<String> = (0..(super::LOG_TAIL_LIMIT + 10))
            .map(|i| format!("line-{i}"))
            .collect();
        let copied = super::format_logs_for_copy(&lines, "");
        assert_eq!(copied.lines().count(), super::LOG_TAIL_LIMIT + 10);
        assert!(copied.starts_with("line-0\n"));
        assert!(copied.ends_with(&format!("line-{}", super::LOG_TAIL_LIMIT + 9)));

        let filtered = super::format_logs_for_copy(&lines, "line-50");
        assert!(filtered.contains("line-500"));
        assert!(!filtered.contains("line-0\n"));
    }

    #[test]
    fn manual_list_cache_key_changes_when_manual_node_is_toggled() {
        let mut state = ShellState::new(AppSettings::default());
        let node = ManualNode::new(proxy_node("Manual"));
        let node_id = node.id;
        state.manual_nodes.push(node);
        state.filter_mode = NodeFilterMode::Enabled;
        let before = super::manual_list_cache_key_for(&state);
        state.toggle_manual_node_enabled(node_id);
        let after = super::manual_list_cache_key_for(&state);
        assert_ne!(before, after);
    }
}
