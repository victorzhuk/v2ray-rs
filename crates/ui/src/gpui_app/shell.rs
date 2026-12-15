#![allow(dead_code)]
//! GPUI shell view and presentation state built on `gpui-kit`.

use std::collections::{HashMap, HashSet};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;
use v2ray_rs_core::backend::DetectedBackend;
use v2ray_rs_core::geo_probe::AvailabilityVerdict;
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, DnsProtocol, EgressSample, ManualNode, Preset,
    ProxyNode, RoutingRuleSet, RuleAction, Subscription, SubscriptionSource, ThemePreference,
    VerdictRecord,
};
use v2ray_rs_process::ProcessState;

use crate::desktop::{ConnectOrigin, Desktop};
use crate::gpui_app::lifecycle::{BoundedLogView, WindowLifecycle};
use crate::gpui_app::preferences::{DnsRuleMatchKind, RuleMatchKind, render_preferences_modal};
use crate::gpui_app::theme;
use crate::gpui_app::workflows::strip_v2raytun_import_prefix;
use crate::i18n::tr;

gpui_kit::actions!(v2ray_rs_ui, [CloseModalOrForm, OpenPreferences, QuitApp]);

/// Registers global GPUI keybindings (`Esc`, `Ctrl+,`, `Ctrl+Q`).
pub fn bind_global_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseModalOrForm, None),
        KeyBinding::new("ctrl-,", OpenPreferences, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTab {
    Subscriptions,
    Nodes,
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
    pub status_notice: Option<String>,
    pub discard_confirmed: bool,
    pub persisted_log_lines: Vec<String>,
    pub detected_backends: Vec<DetectedBackend>,
    pub tun_net_admin_ready: bool,
    pub antidpi_caps_ready: bool,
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
    pub node_verdicts: HashMap<ConnectionNodeRef, HashMap<String, VerdictRecord>>,
    pub active_node: Option<ConnectionNodeRef>,
    pub add_rule_match_kind: RuleMatchKind,
    pub add_rule_action: RuleAction,
    pub add_dns_protocol: DnsProtocol,
    pub add_dns_rule_kind: DnsRuleMatchKind,
    pub add_dns_detour_direct: bool,
    pub preferences_feedback: Option<String>,
    pub preferences_error: Option<String>,
    pub confirming_operator_recovery: bool,
    pub missing_geodata_notice: bool,
    pub downloading_geodata: bool,
}

impl ShellState {
    pub fn new(settings: AppSettings) -> Self {
        let mut desktop = Desktop::new(settings);
        desktop.has_active_nodes = true;
        Self {
            desktop,
            lifecycle: WindowLifecycle::default(),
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
            status_notice: None,
            discard_confirmed: false,
            persisted_log_lines: Vec::new(),
            detected_backends: Vec::new(),
            tun_net_admin_ready: false,
            antidpi_caps_ready: false,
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
            node_verdicts: HashMap::new(),
            active_node: None,
            add_rule_match_kind: RuleMatchKind::Domain,
            add_rule_action: RuleAction::Proxy,
            add_dns_protocol: DnsProtocol::Doh,
            add_dns_rule_kind: DnsRuleMatchKind::DomainSuffix,
            add_dns_detour_direct: false,
            preferences_feedback: None,
            preferences_error: None,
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
            ProcessState::Stopped | ProcessState::Error(_) => tr("Connect"),
        }
    }

    pub fn connect_button_is_destructive(&self) -> bool {
        matches!(
            self.desktop.process_state,
            ProcessState::Running | ProcessState::Starting | ProcessState::Stopping
        )
    }

    pub fn connect_button_enabled(&self) -> bool {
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
        if self.desktop.reconnect_pending {
            return format!(
                "{} ({}/{})",
                tr("Reconnecting"),
                self.desktop.auto_reconnect_attempts,
                crate::desktop::MAX_AUTO_RECONNECTS
            );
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
            ProcessState::Error(msg) => format!("{}: {msg}", tr("Error")),
        }
    }

    pub fn toggle_source_tab(&mut self, tab: SourceTab) {
        self.active_tab = tab;
    }

    pub fn open_preferences(&mut self, section: PreferencesSection) {
        self.menu_open = false;
        self.preferences_feedback = None;
        self.preferences_error = None;
        self.modal = ModalView::Preferences(section);
    }

    pub fn open_config_preview(&mut self) {
        self.menu_open = false;
        self.lifecycle.drafts.preview_revealed = false;
        self.modal = ModalView::ConfigPreview;
    }

    pub fn close_modal(&mut self) {
        self.lifecycle.drafts.preview_revealed = false;
        self.preferences_feedback = None;
        self.preferences_error = None;
        self.modal = ModalView::None;
    }

    pub fn clear_logs(&mut self) {
        self.logs.clear();
    }

    pub fn append_log_batch(&mut self, batch: Vec<String>) {
        self.persisted_log_lines.extend(batch.iter().cloned());
        self.logs.append_batch(batch);
    }

    pub fn request_discard_restart(&mut self) {
        if self.desktop.restart_required {
            self.desktop.restart_required = false;
            self.discard_confirmed = true;
            self.status_notice = Some(tr("Pending runtime changes discarded"));
        }
    }

    pub fn complete_onboarding(&mut self, backend: BackendType) {
        self.desktop.settings.backend.backend_type = backend;
        self.desktop.settings.onboarding_complete = true;
        self.surface = PrimarySurface::Workspace;
    }

    pub fn confirm_settings_repair(&mut self) {
        self.desktop.settings = AppSettings::default();
        self.repair_error = None;
        self.surface = PrimarySurface::Workspace;
        self.status_notice = Some(tr("Settings reset to defaults"));
    }

    pub fn toggle_subscription_expanded(&mut self, id: Uuid) {
        if !self.expanded_subs.remove(&id) {
            self.expanded_subs.insert(id);
        }
    }

    pub fn toggle_subscription_enabled(&mut self, id: Uuid) {
        if let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == id) {
            sub.enabled = !sub.enabled;
        }
        self.recompute_active_nodes();
    }

    pub fn toggle_subscription_node_enabled(&mut self, sub_id: Uuid, node_id: Uuid) {
        if let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == sub_id)
            && let Some(node) = sub.nodes.iter_mut().find(|n| n.id == node_id)
        {
            node.enabled = !node.enabled;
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
        let Some(pos) = self.subscriptions.iter().position(|s| s.id == id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.subscriptions.len() {
            return false;
        }
        self.subscriptions.swap(pos, target as usize);
        true
    }

    pub fn delete_subscription(&mut self, id: Uuid) -> bool {
        let before = self.subscriptions.len();
        self.subscriptions.retain(|s| s.id != id);
        self.expanded_subs.remove(&id);
        self.recompute_active_nodes();
        self.subscriptions.len() != before
    }

    pub fn sort_subscription_by_latency(&mut self, id: Uuid) -> bool {
        let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        sub.nodes.sort_by_key(|n| {
            n.last_real_delay_ms
                .or(n.last_latency_ms)
                .unwrap_or(u64::MAX)
        });
        true
    }

    pub fn delete_manual_node(&mut self, id: Uuid) -> bool {
        let before = self.manual_nodes.len();
        self.manual_nodes.retain(|n| n.id != id);
        self.recompute_active_nodes();
        self.manual_nodes.len() != before
    }

    pub fn move_manual_node(&mut self, id: Uuid, delta: isize) -> bool {
        let Some(pos) = self.manual_nodes.iter().position(|n| n.id == id) else {
            return false;
        };
        let target = pos as isize + delta;
        if target < 0 || target as usize >= self.manual_nodes.len() {
            return false;
        }
        self.manual_nodes.swap(pos, target as usize);
        true
    }

    pub fn recompute_active_nodes(&mut self) {
        let any_sub = self
            .subscriptions
            .iter()
            .any(|s| s.enabled && s.nodes.iter().any(|n| n.enabled));
        let any_manual = self.manual_nodes.iter().any(|n| n.enabled);
        self.desktop.has_active_nodes = any_sub || any_manual;
    }

    pub fn cycle_theme_preference(&mut self) -> ThemePreference {
        let next = match self.desktop.settings.appearance.theme_mode {
            ThemePreference::System => ThemePreference::Dark,
            ThemePreference::Dark => ThemePreference::Light,
            ThemePreference::Light => ThemePreference::System,
        };
        self.desktop.settings.appearance.theme_mode = next;
        next
    }
}

pub type StateCallback = Box<dyn Fn(&mut ShellState) + 'static>;
pub type ConnectNodeCallback =
    Box<dyn Fn(&mut ShellState, ConnectionNodeRef, ConnectOrigin) + 'static>;
pub type SaveSettingsCallback = Box<dyn Fn(&mut ShellState, AppSettings) + 'static>;
pub type UuidCallback = Box<dyn Fn(&mut ShellState, Uuid) + 'static>;
pub type StringCallback = Box<dyn Fn(&mut ShellState, String) + 'static>;
pub type BackendCallback = Box<dyn Fn(&mut ShellState, BackendType) + 'static>;

pub struct ShellCallbacks {
    pub on_toggle_connect: StateCallback,
    pub on_connect_node: ConnectNodeCallback,
    pub on_apply_restart: StateCallback,
    pub on_discard_restart: StateCallback,
    pub on_retry_cleanup: StateCallback,
    pub on_reset_settings: StateCallback,
    pub on_save_settings: SaveSettingsCallback,
    pub on_save_subscriptions: StateCallback,
    pub on_save_manual_nodes: StateCallback,
    pub on_save_routing_rules: StateCallback,
    pub on_save_custom_preset: StringCallback,
    pub on_delete_custom_preset: StringCallback,
    pub on_refresh_subscription: UuidCallback,
    pub on_ping_subscription: UuidCallback,
    pub on_real_delay_subscription: UuidCallback,
    pub on_availability_subscription: UuidCallback,
    pub on_ping_manual_node: UuidCallback,
    pub on_refresh_config_preview: StateCallback,
    pub on_grant_privileges: StateCallback,
    pub on_run_with_bypass: StringCallback,
    pub on_complete_onboarding: BackendCallback,
    pub on_operator_recover: StateCallback,
    pub on_download_geodata: StateCallback,
    pub on_quit_app: StateCallback,
}

impl Default for ShellCallbacks {
    fn default() -> Self {
        Self {
            on_toggle_connect: Box::new(|_| {}),
            on_connect_node: Box::new(|_, _, _| {}),
            on_apply_restart: Box::new(|_| {}),
            on_discard_restart: Box::new(|state| state.request_discard_restart()),
            on_retry_cleanup: Box::new(|_| {}),
            on_reset_settings: Box::new(|state| state.confirm_settings_repair()),
            on_save_settings: Box::new(|state, settings| {
                state.desktop.settings = settings;
            }),
            on_save_subscriptions: Box::new(|_| {}),
            on_save_manual_nodes: Box::new(|_| {}),
            on_save_routing_rules: Box::new(|_| {}),
            on_save_custom_preset: Box::new(|_, _| {}),
            on_delete_custom_preset: Box::new(|_, _| {}),
            on_refresh_subscription: Box::new(|_, _| {}),
            on_ping_subscription: Box::new(|_, _| {}),
            on_real_delay_subscription: Box::new(|_, _| {}),
            on_availability_subscription: Box::new(|_, _| {}),
            on_ping_manual_node: Box::new(|_, _| {}),
            on_refresh_config_preview: Box::new(|_| {}),
            on_grant_privileges: Box::new(|_| {}),
            on_run_with_bypass: Box::new(|_, _| {}),
            on_complete_onboarding: Box::new(|state, backend| {
                state.complete_onboarding(backend);
            }),
            on_operator_recover: Box::new(|_| {}),
            on_download_geodata: Box::new(|_| {}),
            on_quit_app: Box::new(|_| {}),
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
    pub dns_rule_value: Entity<InputState>,
    pub dns_rule_server: Entity<InputState>,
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
            dns_rule_value: make("geosite category or domain", String::new(), window, cx),
            dns_rule_server: make("server tag (e.g. cloudflare)", String::new(), window, cx),
            dns_client_subnet: make(
                "Optional EDNS Client Subnet (e.g. 1.2.3.0/24)",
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

pub struct ShellView {
    pub state: ShellState,
    pub(crate) callbacks: ShellCallbacks,
    pub(crate) inputs: ShellInputs,
    focus_handle: FocusHandle,
    modal_focus: FocusHandle,
}

impl ShellView {
    pub fn new(
        state: ShellState,
        callbacks: ShellCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let inputs = ShellInputs::new(&state.desktop.settings, window, cx);
        cx.subscribe(&inputs.node_filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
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
        Self {
            state,
            callbacks,
            inputs,
            focus_handle,
            modal_focus: cx.focus_handle(),
        }
    }

    pub(crate) fn commit_settings(
        &mut self,
        settings: AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let appearance_changed = self.state.desktop.settings.appearance != settings.appearance;
        self.state.desktop.settings = settings.clone();
        if appearance_changed {
            theme::apply_theme_preference(&settings.appearance, Some(window), cx);
        }
        (self.callbacks.on_save_settings)(&mut self.state, settings);
        cx.notify();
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
                let retry_allowed = !needs_operator && !self.state.desktop.cleanup_retry_in_flight;
                let operator_busy = self.state.desktop.tun_operator_in_flight;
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
                                            (this.callbacks.on_operator_recover)(&mut this.state);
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
                                        .disabled(busy)
                                        .label(if busy {
                                            tr("Downloading...")
                                        } else {
                                            tr("Download Geodata")
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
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
                                    .label(full_label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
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
        let detail = self
            .state
            .repair_error
            .clone()
            .unwrap_or_else(|| tr("settings.toml could not be parsed"));
        v_flex()
            .id("settings-repair-view")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_4()
            .child(
                Label::new(tr("Settings file is damaged"))
                    .text_lg()
                    .font_semibold(),
            )
            .child(Label::new(detail))
            .child(
                Button::new("repair-reset-settings")
                    .danger()
                    .label(tr("Reset Settings to Defaults"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        (this.callbacks.on_reset_settings)(&mut this.state);
                        this.inputs
                            .sync_from_settings(&this.state.desktop.settings, window, cx);
                        cx.notify();
                    })),
            )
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
                            .child(match active_tab {
                                SourceTab::Subscriptions => Button::new("page-add-subscription")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label(tr("Add Subscription"))
                                    .accessibility_label(tr("Add Subscription"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.adding_subscription =
                                            !this.state.adding_subscription;
                                        cx.notify();
                                    })),
                                SourceTab::Nodes => Button::new("page-add-node")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label(tr("Add Node"))
                                    .accessibility_label(tr("Add Node"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.adding_manual_node =
                                            !this.state.adding_manual_node;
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
                    .flatten(),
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
                            .label(tr("Add"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let name = this.inputs.sub_name.read(cx).value().trim().to_string();
                                let raw_url = strip_v2raytun_import_prefix(
                                    this.inputs.sub_url.read(cx).value().trim(),
                                );
                                if raw_url.is_empty() {
                                    this.state.status_notice =
                                        Some(tr("Enter a subscription URL or local file path"));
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
                                let sub = if raw_url.starts_with("http://")
                                    || raw_url.starts_with("https://")
                                {
                                    Subscription::new_from_url(sub_name, raw_url)
                                } else {
                                    Subscription::new_from_file(sub_name, raw_url)
                                };
                                let sub_id = sub.id;
                                this.state.subscriptions.push(sub);
                                this.state.adding_subscription = false;
                                this.inputs
                                    .sub_name
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                                this.inputs
                                    .sub_url
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                                (this.callbacks.on_save_subscriptions)(&mut this.state);
                                (this.callbacks.on_refresh_subscription)(&mut this.state, sub_id);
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
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(slot) = this
                                                .state
                                                .subscriptions
                                                .iter_mut()
                                                .find(|s| s.id == edit_id)
                                            {
                                                slot.use_imported_profile =
                                                    !slot.use_imported_profile;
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
                            .label(tr("Save"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = this
                                    .inputs
                                    .edit_sub_name
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                let raw_url = strip_v2raytun_import_prefix(
                                    this.inputs.edit_sub_url.read(cx).value().trim(),
                                );
                                if name.is_empty() || raw_url.is_empty() {
                                    this.state.status_notice =
                                        Some(tr("Subscription name and source are required"));
                                    cx.notify();
                                    return;
                                }
                                if let Some(slot) = this
                                    .state
                                    .subscriptions
                                    .iter_mut()
                                    .find(|s| s.id == edit_id)
                                {
                                    slot.name = name;
                                    slot.source = if raw_url.starts_with("http://")
                                        || raw_url.starts_with("https://")
                                    {
                                        SubscriptionSource::Url { url: raw_url }
                                    } else {
                                        SubscriptionSource::File { path: raw_url }
                                    };
                                    this.state.editing_subscription = None;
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
                    .label(tr("Import URI"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this.inputs.manual_uri.read(cx).value().trim().to_string();
                        if raw.is_empty() {
                            this.state.status_notice = Some(tr("Paste a proxy URI first"));
                            cx.notify();
                            return;
                        }
                        match v2ray_rs_subscription::parse_uri(&raw) {
                            Ok(node) => {
                                this.state.manual_nodes.push(ManualNode::new(node));
                                this.state.recompute_active_nodes();
                                this.state.adding_manual_node = false;
                                this.inputs
                                    .manual_uri
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                                (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                this.state.status_notice = Some(tr("Manual node added"));
                            }
                            Err(err) => {
                                this.state.status_notice =
                                    Some(format!("{}: {err}", tr("Invalid proxy URI")));
                            }
                        }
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
                    .label(tr("Save"))
                    .on_click(cx.listener(move |this, _, window, cx| {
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
                        match v2ray_rs_subscription::parse_uri(&raw) {
                            Ok(parsed) => {
                                if let Some(slot) =
                                    this.state.manual_nodes.iter_mut().find(|n| n.id == node_id)
                                {
                                    slot.node = parsed;
                                    this.state.editing_manual_node = None;
                                    this.inputs
                                        .edit_manual_uri
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                    this.state.status_notice = Some(tr("Manual node updated"));
                                }
                            }
                            Err(err) => {
                                this.state.status_notice =
                                    Some(format!("{}: {err}", tr("Invalid proxy URI")));
                            }
                        }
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

    fn render_subscription_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let card_bg = cx.theme().secondary.opacity(0.35);
        let active_bg = cx.theme().primary.opacity(0.12);
        let success_fg = cx.theme().success;
        let sub_count = self.state.subscriptions.len();

        let mut container = v_flex()
            .id("subscriptions-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .p_3()
            .gap_2();

        if self.state.subscriptions.is_empty() {
            return container.child(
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
            );
        }

        let query = self
            .inputs
            .node_filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let info_fg = cx.theme().info;

        for (index, sub) in self.state.subscriptions.iter().enumerate() {
            let sub_id = sub.id;
            let expanded = self.state.expanded_subs.contains(&sub_id) || !query.is_empty();
            let is_refreshing = self.state.refreshing_subs.contains(&sub_id);
            let is_pinging = self.state.pinging_subs.contains(&sub_id);
            let is_real_delay = self.state.real_delay_subs.contains(&sub_id);
            let is_availability = self.state.availability_subs.contains(&sub_id);
            let enabled_count = sub.nodes.iter().filter(|n| n.enabled).count();
            let source_hint = match &sub.source {
                SubscriptionSource::Url { url } => url.clone(),
                SubscriptionSource::File { path } => path.clone(),
            };
            let edit_name = sub.name.clone();
            let edit_src = source_hint.clone();
            let matching_nodes: Vec<_> = sub
                .nodes
                .iter()
                .filter(|n| query.is_empty() || node_matches_query(&n.node, &query))
                .collect();
            if !query.is_empty()
                && matching_nodes.is_empty()
                && !sub.name.to_lowercase().contains(&query)
            {
                continue;
            }

            let mut group = v_flex()
                .w_full()
                .border_1()
                .border_color(border)
                .rounded_md()
                .bg(card_bg)
                .p_2()
                .gap_1()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(("sub-expand", sub_id.as_u128() as u64))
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
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.toggle_subscription_expanded(sub_id);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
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
                                    Button::new(("sub-refresh", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::RefreshCw)
                                        .disabled(is_refreshing)
                                        .accessibility_label(tr("Refresh Subscription"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            (this.callbacks.on_refresh_subscription)(
                                                &mut this.state,
                                                sub_id,
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("sub-ping", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .label(if is_pinging { "..." } else { "Ping" })
                                        .disabled(is_pinging || sub.nodes.is_empty())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            (this.callbacks.on_ping_subscription)(
                                                &mut this.state,
                                                sub_id,
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("sub-real-delay", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .label(if is_real_delay { "..." } else { "Delay" })
                                        .disabled(
                                            is_real_delay
                                                || sub.nodes.is_empty()
                                                || !self.state.desktop.settings.real_delay.enabled,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            (this.callbacks.on_real_delay_subscription)(
                                                &mut this.state,
                                                sub_id,
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("sub-availability", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .label(if is_availability { "..." } else { "Check" })
                                        .disabled(is_availability || sub.nodes.is_empty())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            (this.callbacks.on_availability_subscription)(
                                                &mut this.state,
                                                sub_id,
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("sub-edit", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Settings2)
                                        .accessibility_label(tr("Edit Subscription"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.state.editing_subscription = Some(sub_id);
                                            let n = edit_name.clone();
                                            let s = edit_src.clone();
                                            this.inputs
                                                .edit_sub_name
                                                .update(cx, |inp, cx| inp.set_value(n, window, cx));
                                            this.inputs
                                                .edit_sub_url
                                                .update(cx, |inp, cx| inp.set_value(s, window, cx));
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("sub-sort", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::SortAscending)
                                        .disabled(sub.nodes.len() < 2)
                                        .accessibility_label(tr("Sort by Latency"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.state.sort_subscription_by_latency(sub_id) {
                                                (this.callbacks.on_save_subscriptions)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new(("sub-up", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::ArrowUp)
                                        .disabled(index == 0)
                                        .accessibility_label(tr("Move Up"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.state.move_subscription(sub_id, -1) {
                                                (this.callbacks.on_save_subscriptions)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new(("sub-down", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::ArrowDown)
                                        .disabled(index + 1 >= sub_count)
                                        .accessibility_label(tr("Move Down"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.state.move_subscription(sub_id, 1) {
                                                (this.callbacks.on_save_subscriptions)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new(("sub-delete", sub_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Delete)
                                        .accessibility_label(tr("Delete Subscription"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.state.delete_subscription(sub_id) {
                                                (this.callbacks.on_save_subscriptions)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Switch::new(("sub-toggle", sub_id.as_u128() as u64))
                                        .checked(sub.enabled)
                                        .accessibility_label(format!(
                                            "{} {}",
                                            tr("Enable"),
                                            sub.name
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.toggle_subscription_enabled(sub_id);
                                            (this.callbacks.on_save_subscriptions)(&mut this.state);
                                            cx.notify();
                                        })),
                                ),
                        ),
                );

            if expanded {
                for node in matching_nodes {
                    let node_id = node.id;
                    let name = node.node.remark().unwrap_or("Unnamed Node").to_string();
                    let subtitle = format_node_subtitle(&node.node);
                    let latency =
                        format_latency_pill(node.last_latency_ms, node.last_real_delay_ms);
                    let target = ConnectionNodeRef::Subscription {
                        subscription_id: sub_id,
                        node_id,
                    };
                    let egress_pill = self.state.node_egress.get(&target).map(|e| {
                        if e.location.is_empty() {
                            e.address.clone()
                        } else {
                            e.location.clone()
                        }
                    });
                    let verdict_pill = self
                        .state
                        .node_verdicts
                        .get(&target)
                        .and_then(format_verdict_pill);
                    let is_active = self.state.active_node == Some(target);

                    group = group.child(
                        h_flex()
                            .w_full()
                            .pl_6()
                            .pr_2()
                            .py_1()
                            .rounded_sm()
                            .when(is_active, |row| row.bg(active_bg))
                            .items_center()
                            .justify_between()
                            .gap_2()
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
                                        Switch::new(("sub-node-enable", node_id.as_u128() as u64))
                                            .checked(node.enabled)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.toggle_subscription_node_enabled(
                                                    sub_id, node_id,
                                                );
                                                (this.callbacks.on_save_subscriptions)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new(("node-connect", node_id.as_u128() as u64))
                                            .ghost()
                                            .small()
                                            .icon(IconName::Play)
                                            .label(tr("Connect"))
                                            .disabled(
                                                !sub.enabled
                                                    || !node.enabled
                                                    || !self.state.connect_button_enabled(),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                (this.callbacks.on_connect_node)(
                                                    &mut this.state,
                                                    target,
                                                    ConnectOrigin::User,
                                                );
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    );
                }
            }
            container = container.child(group);
        }
        container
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

        let query = self
            .inputs
            .node_filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let manual_count = self.state.manual_nodes.len();

        for (index, node) in self.state.manual_nodes.iter().enumerate() {
            if !query.is_empty() && !node_matches_query(&node.node, &query) {
                continue;
            }
            let node_id = node.id;
            let name = node.node.remark().unwrap_or("Unnamed Node").to_string();
            let subtitle = format_node_subtitle(&node.node);
            let target = ConnectionNodeRef::Manual { node_id };
            let is_active = self.state.active_node == Some(target);

            container = container.child(
                h_flex()
                    .w_full()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .bg(if is_active { active_bg } else { card_bg })
                    .p_2()
                    .gap_2()
                    .items_center()
                    .justify_between()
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
                            .child(
                                Button::new(("manual-up", node_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .disabled(index == 0)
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
                                    .disabled(index + 1 >= manual_count)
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
                                    .accessibility_label(tr("Edit Node URI"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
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
                                    .on_click(cx.listener(move |this, _, _, cx| {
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
                                    .accessibility_label(tr("Delete Node"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.state.delete_manual_node(node_id) {
                                            (this.callbacks.on_save_manual_nodes)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Switch::new(("manual-enable", node_id.as_u128() as u64))
                                    .checked(node.enabled)
                                    .on_click(cx.listener(move |this, _, _, cx| {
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
                                    .disabled(!node.enabled || !self.state.connect_button_enabled())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        (this.callbacks.on_connect_node)(
                                            &mut this.state,
                                            target,
                                            ConnectOrigin::User,
                                        );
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
        let log_query = self
            .inputs
            .log_filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let total_logs = self.state.logs.len();
        let mut tail_preview: Vec<String> = self
            .state
            .logs
            .lines()
            .iter()
            .rev()
            .filter(|line| log_query.is_empty() || line.to_lowercase().contains(&log_query))
            .take(500)
            .cloned()
            .collect();
        tail_preview.reverse();
        let shown_count = tail_preview.len();
        let copy_logs_text = tail_preview.join("\n");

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
                        Label::new(if log_query.is_empty() {
                            format!("{} ({total_logs})", tr("Logs"))
                        } else {
                            format!("{} ({shown_count}/{total_logs})", tr("Logs"))
                        })
                        .text_xs()
                        .text_color(muted),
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
                                    .disabled(copy_logs_text.is_empty())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_logs_text.clone(),
                                        ));
                                        this.state.status_notice =
                                            Some(tr("Logs copied to clipboard"));
                                        cx.notify();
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
                                        this.state.clear_logs();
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
                v_flex()
                    .id("logs-content")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .px_4()
                    .py_2()
                    .gap(px(2.))
                    .font_family(mono_font)
                    .text_xs()
                    .children(tail_preview.into_iter().map(Label::new)),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let dot_color = match self.state.desktop.process_state {
            ProcessState::Running => cx.theme().success,
            ProcessState::Starting | ProcessState::Stopping => cx.theme().warning,
            ProcessState::Error(_) => cx.theme().danger,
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
            )
    }

    fn render_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bg = cx.theme().background;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let mono_font = cx.theme().mono_font_family.clone();

        match self.state.modal {
            ModalView::None => None,
            ModalView::Preferences(section) => Some(render_preferences_modal(
                self,
                section,
                &self.modal_focus,
                &self.focus_handle,
                cx,
            )),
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
                                                    this.state.close_modal();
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let fg = cx.theme().foreground;

        if let Some(modal) = self.render_modal(cx) {
            return v_flex()
                .id("gpui-shell-root")
                .track_focus(&self.focus_handle)
                .on_action(cx.listener(|this, _: &CloseModalOrForm, window, cx| {
                    this.state.close_modal();
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
                    (this.callbacks.on_quit_app)(&mut this.state);
                    cx.quit();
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
                (this.callbacks.on_quit_app)(&mut this.state);
                cx.quit();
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
