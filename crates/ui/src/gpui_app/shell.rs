#![allow(dead_code)]
//! GPUI shell view and presentation state built on `gpui-kit`.

use std::collections::HashSet;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, ManualNode, Subscription,
};
use v2ray_rs_process::ProcessState;

use crate::desktop::{ConnectOrigin, Desktop};
use crate::gpui_app::lifecycle::{BoundedLogView, WindowLifecycle};
use crate::i18n::tr;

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
    pub expanded_subs: HashSet<Uuid>,
    pub logs: BoundedLogView,
    pub config_preview_json: String,
    pub config_preview_path: String,
    pub repair_error: Option<String>,
    pub status_notice: Option<String>,
    pub discard_confirmed: bool,
    pub persisted_log_lines: Vec<String>,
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
            expanded_subs: HashSet::new(),
            logs: BoundedLogView::default(),
            config_preview_json: "{}".to_string(),
            config_preview_path: "/run/v2ray-rs/generated/xray.json".to_string(),
            repair_error: None,
            status_notice: None,
            discard_confirmed: false,
            persisted_log_lines: Vec::new(),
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
        self.modal = ModalView::Preferences(section);
    }

    pub fn open_config_preview(&mut self) {
        self.menu_open = false;
        self.lifecycle.drafts.preview_revealed = false;
        self.modal = ModalView::ConfigPreview;
    }

    pub fn close_modal(&mut self) {
        self.lifecycle.drafts.preview_revealed = false;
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
pub type ConnectNodeCallback =
    Box<dyn Fn(&mut ShellState, ConnectionNodeRef, ConnectOrigin) + 'static>;

pub struct ShellCallbacks {
    pub on_toggle_connect: StateCallback,
    pub on_connect_node: ConnectNodeCallback,
    pub on_apply_restart: StateCallback,
    pub on_discard_restart: StateCallback,
    pub on_retry_cleanup: StateCallback,
    pub on_reset_settings: StateCallback,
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
        }
    }
}

pub struct ShellView {
    pub state: ShellState,
    callbacks: ShellCallbacks,
    focus_handle: FocusHandle,
    modal_focus: FocusHandle,
}

impl ShellView {
    pub fn new(state: ShellState, callbacks: ShellCallbacks, cx: &mut Context<Self>) -> Self {
        Self {
            state,
            callbacks,
            focus_handle: cx.focus_handle(),
            modal_focus: cx.focus_handle(),
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let menu_open = self.state.menu_open;

        h_flex()
            .id("app-header-bar")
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
                    .gap_2()
                    .items_center()
                    .child(Label::new(tr("V2Ray Manager"))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .when(menu_open, |row| {
                        row.child(
                            Button::new("menu-preferences")
                                .ghost()
                                .icon(IconName::Settings)
                                .label(tr("Preferences"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.state.open_preferences(PreferencesSection::System);
                                    this.modal_focus.focus(window, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("menu-view-config")
                                .ghost()
                                .icon(IconName::FileText)
                                .label(tr("View Generated Config"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.state.open_config_preview();
                                    this.modal_focus.focus(window, cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("header-menu-toggle")
                            .ghost()
                            .icon(IconName::Menu)
                            .accessibility_label(tr("Main Menu"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.menu_open = !this.state.menu_open;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let warn_bg = cx.theme().warning.opacity(0.14);
        let danger_bg = cx.theme().danger.opacity(0.14);

        v_flex()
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
                                        .label(tr("Apply & Restart"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            (this.callbacks.on_apply_restart)(&mut this.state);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("banner-discard-restart")
                                        .ghost()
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
                let retry_allowed = !self.state.desktop.cleanup_recovery
                    && !self.state.desktop.cleanup_retry_in_flight;
                col.child(
                    h_flex()
                        .id("cleanup-pending-banner")
                        .w_full()
                        .px_4()
                        .py_2()
                        .items_center()
                        .justify_between()
                        .bg(danger_bg)
                        .border_b_1()
                        .border_color(border)
                        .child(Label::new(message))
                        .child(
                            Button::new("banner-retry-cleanup")
                                .danger()
                                .label(tr("Retry cleanup"))
                                .disabled(!retry_allowed)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    (this.callbacks.on_retry_cleanup)(&mut this.state);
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
        v_flex()
            .id("onboarding-wizard")
            .size_full()
            .p_6()
            .gap_4()
            .child(Label::new(tr("Welcome to V2Ray Manager")))
            .child(Label::new(tr(
                "Select a backend to finish first-run setup.",
            )))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("wizard-select-xray")
                            .primary()
                            .label("Xray")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.complete_onboarding(BackendType::Xray);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("wizard-select-singbox")
                            .secondary()
                            .label("sing-box")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.complete_onboarding(BackendType::SingBox);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("wizard-select-v2ray")
                            .secondary()
                            .label("V2Ray")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.complete_onboarding(BackendType::V2ray);
                                cx.notify();
                            })),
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
            .p_6()
            .gap_4()
            .child(Label::new(tr("Settings file is damaged")))
            .child(Label::new(detail))
            .child(
                Button::new("repair-reset-settings")
                    .danger()
                    .label(tr("Reset Settings to Defaults"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        (this.callbacks.on_reset_settings)(&mut this.state);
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
            .child(
                h_flex()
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
                                    .when(active_tab == SourceTab::Subscriptions, |b| b.primary())
                                    .when(active_tab != SourceTab::Subscriptions, |b| b.ghost())
                                    .label(tr("Subscriptions"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.toggle_source_tab(SourceTab::Subscriptions);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("tab-nodes")
                                    .when(active_tab == SourceTab::Nodes, |b| b.primary())
                                    .when(active_tab != SourceTab::Nodes, |b| b.ghost())
                                    .label(tr("Nodes"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.toggle_source_tab(SourceTab::Nodes);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(match active_tab {
                        SourceTab::Subscriptions => Button::new("page-add-subscription")
                            .ghost()
                            .icon(IconName::Plus)
                            .label(tr("Add Subscription"))
                            .accessibility_label(tr("Add Subscription")),
                        SourceTab::Nodes => Button::new("page-add-node")
                            .ghost()
                            .icon(IconName::Plus)
                            .label(tr("Add Node"))
                            .accessibility_label(tr("Add Node")),
                    }),
            )
            .child(match active_tab {
                SourceTab::Subscriptions => self.render_subscription_list(cx).into_any_element(),
                SourceTab::Nodes => self.render_manual_nodes_list(cx).into_any_element(),
            })
    }

    fn render_subscription_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let mut container = v_flex()
            .id("subscriptions-list")
            .flex_1()
            .w_full()
            .p_3()
            .gap_2();

        if self.state.subscriptions.is_empty() {
            return container.child(Label::new(tr("No Subscriptions")));
        }

        for sub in &self.state.subscriptions {
            let sub_id = sub.id;
            let expanded = self.state.expanded_subs.contains(&sub_id);
            let mut group = v_flex()
                .w_full()
                .border_1()
                .border_color(border)
                .rounded_md()
                .p_2()
                .gap_1()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            Button::new(("sub-expand", sub_id.as_u128() as u64))
                                .ghost()
                                .icon(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .label(format!("{} ({})", sub.name, sub.nodes.len()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.toggle_subscription_expanded(sub_id);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Switch::new(("sub-toggle", sub_id.as_u128() as u64))
                                .checked(sub.enabled)
                                .accessibility_label(format!("{} {}", tr("Enable"), sub.name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.toggle_subscription_enabled(sub_id);
                                    cx.notify();
                                })),
                        ),
                );

            if expanded {
                for node in &sub.nodes {
                    let node_id = node.id;
                    let name = node.node.remark().unwrap_or("Unnamed Node").to_string();
                    let latency = node
                        .last_latency_ms
                        .map(|ms| format!("{ms}ms"))
                        .unwrap_or_default();
                    let target = ConnectionNodeRef::Subscription {
                        subscription_id: sub_id,
                        node_id,
                    };
                    group = group.child(
                        h_flex()
                            .w_full()
                            .pl_6()
                            .py_1()
                            .items_center()
                            .justify_between()
                            .child(Label::new(format!("{name}  {latency}")))
                            .child(
                                Button::new(("node-connect", node_id.as_u128() as u64))
                                    .ghost()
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
                    );
                }
            }
            container = container.child(group);
        }
        container
    }

    fn render_manual_nodes_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let mut container = v_flex()
            .id("manual-nodes-list")
            .flex_1()
            .w_full()
            .p_3()
            .gap_2();

        if self.state.manual_nodes.is_empty() {
            return container.child(Label::new(tr("No Manual Nodes")));
        }

        for node in &self.state.manual_nodes {
            let node_id = node.id;
            let name = node.node.remark().unwrap_or("Unnamed Node").to_string();
            let target = ConnectionNodeRef::Manual { node_id };
            container = container.child(
                h_flex()
                    .w_full()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .p_2()
                    .items_center()
                    .justify_between()
                    .child(Label::new(name))
                    .child(
                        Button::new(("manual-connect", node_id.as_u128() as u64))
                            .ghost()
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
            );
        }
        container
    }

    fn render_logs_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let tail_preview: Vec<String> = self
            .state
            .logs
            .lines()
            .iter()
            .rev()
            .take(200)
            .rev()
            .cloned()
            .collect();

        v_flex()
            .id("logs-pane")
            .size_full()
            .border_t_1()
            .border_color(border)
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_1()
                    .items_center()
                    .justify_between()
                    .child(
                        Label::new(format!("{} ({})", tr("Logs"), self.state.logs.len()))
                            .text_color(muted),
                    )
                    .child(
                        Button::new("logs-clear")
                            .ghost()
                            .icon(IconName::Delete)
                            .label(tr("Clear Logs"))
                            .accessibility_label(tr("Clear Logs"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.clear_logs();
                                cx.notify();
                            })),
                    ),
            )
            .when(self.state.logs.shows_stopped_indicator(), |col| {
                col.child(
                    h_flex().id("logs-stopped-indicator").px_4().py_1().child(
                        Label::new(tr(
                            "Process not running. Showing the most recent logs from this session.",
                        ))
                        .text_color(muted),
                    ),
                )
            })
            .child(
                v_flex()
                    .id("logs-content")
                    .flex_1()
                    .w_full()
                    .px_4()
                    .py_1()
                    .children(tail_preview.into_iter().map(Label::new)),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().secondary;
        let border = cx.theme().border;
        let label = self.state.connect_button_label();
        let destructive = self.state.connect_button_is_destructive();
        let enabled = self.state.connect_button_enabled();
        let icon = if destructive {
            IconName::Square
        } else {
            IconName::Play
        };

        h_flex()
            .id("connection-status-bar")
            .w_full()
            .px_4()
            .py_2()
            .items_center()
            .justify_between()
            .bg(bg)
            .border_t_1()
            .border_color(border)
            .child(Label::new(self.state.status_text()))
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
        match self.state.modal {
            ModalView::None => None,
            ModalView::Preferences(section) => {
                let mut nav = v_flex()
                    .w(px(180.))
                    .p_3()
                    .gap_1()
                    .border_r_1()
                    .border_color(border);
                for page in PreferencesSection::ALL {
                    nav = nav.child(
                        Button::new(("pref-nav", page as usize))
                            .when(page == section, |b| b.primary())
                            .when(page != section, |b| b.ghost())
                            .label(page.label())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.modal = ModalView::Preferences(page);
                                cx.notify();
                            })),
                    );
                }

                let body = v_flex()
                    .flex_1()
                    .p_4()
                    .gap_2()
                    .child(Label::new(section.label()))
                    .when(section == PreferencesSection::Routing, |col| {
                        col.child(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("routing-add-rule")
                                        .ghost()
                                        .label(tr("Add Rule")),
                                )
                                .child(Button::new("routing-presets").ghost().label(tr("Presets"))),
                        )
                    });

                Some(
                    v_flex()
                        .id("preferences-modal")
                        .track_focus(&self.modal_focus)
                        .size_full()
                        .bg(bg)
                        .child(
                            h_flex()
                                .w_full()
                                .px_4()
                                .py_2()
                                .items_center()
                                .justify_between()
                                .border_b_1()
                                .border_color(border)
                                .child(Label::new(tr("Preferences")))
                                .child(
                                    Button::new("preferences-close")
                                        .ghost()
                                        .icon(IconName::Close)
                                        .accessibility_label(tr("Close"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.state.close_modal();
                                            this.focus_handle.focus(window, cx);
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(h_flex().flex_1().w_full().child(nav).child(body))
                        .into_any_element(),
                )
            }
            ModalView::ConfigPreview => {
                let revealed = self.state.lifecycle.drafts.preview_revealed;
                let text = if revealed {
                    self.state.config_preview_json.clone()
                } else {
                    tr("Sensitive credentials redacted — click Reveal to inspect")
                };
                Some(
                    v_flex()
                        .id("config-preview-modal")
                        .track_focus(&self.modal_focus)
                        .size_full()
                        .bg(bg)
                        .p_4()
                        .gap_3()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(Label::new(tr("Generated Configuration")))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            Button::new("preview-toggle-reveal")
                                                .ghost()
                                                .icon(if revealed {
                                                    IconName::EyeOff
                                                } else {
                                                    IconName::Eye
                                                })
                                                .label(if revealed {
                                                    tr("Hide")
                                                } else {
                                                    tr("Reveal")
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
                        .child(Label::new(self.state.config_preview_path.clone()))
                        .child(Label::new(text))
                        .into_any_element(),
                )
            }
        }
    }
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
                .size_full()
                .bg(bg)
                .text_color(fg)
                .child(modal);
        }

        v_flex()
            .id("gpui-shell-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(bg)
            .text_color(fg)
            .child(self.render_header(cx))
            .child(self.render_banners(cx))
            .child(
                v_resizable("main-vertical-split")
                    .child(resizable_panel().child(self.render_upper_pane(cx)))
                    .child(resizable_panel().child(self.render_logs_pane(cx))),
            )
            .child(self.render_status_bar(cx))
    }
}
