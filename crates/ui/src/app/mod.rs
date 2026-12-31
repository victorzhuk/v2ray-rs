use crate::desktop::bridge::DaemonBridge;
use crate::desktop::*;
use std::sync::{Arc, Mutex};

use adw::prelude::*;
use gtk::glib;
use nix::sys::signal::Signal;
use relm4::adw;
use relm4::prelude::*;

use crate::desktop::runner::{ServiceRunner, TrayInput};
use crate::i18n::tr;
use v2ray_rs_core::models::{
    AppSettings, ConnectionMetadata, ConnectionNodeRef, RoutingRuleSet, SubscriptionSource,
};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::resolve::{ConnectionPlanner, LatencySnapshot};
use v2ray_rs_tray::{TrayHandle, TraySnapshot};

static TRAY_HANDLE: Mutex<Option<TrayHandle>> = Mutex::new(None);
static TRAY_SNAPSHOT_TX: Mutex<Option<tokio::sync::watch::Sender<TraySnapshot>>> = Mutex::new(None);

const DEFAULT_WINDOW_WIDTH: i32 = 900;
const DEFAULT_WINDOW_HEIGHT: i32 = 650;

pub struct AppInit {
    pub paths: AppPaths,
    pub target: crate::platform::DaemonTarget,
    pub runner: ServiceRunner,
}

use crate::config_preview::{ConfigPreviewDialog, ConfigPreviewInput};
use crate::logs::{LogsMsg, LogsPage};
use crate::nodes::{NodesMsg, NodesOutput, NodesPage};
use crate::subscriptions::{
    SubscriptionSourceInput, SubscriptionsMsg, SubscriptionsOutput, SubscriptionsPage,
};
use crate::wizard::OnboardingWizard;
use crate::workspace::SettingsBaseline;

mod bootstrap;
mod config_regen;
mod dialogs;
pub use bootstrap::run;
use bootstrap::*;
use config_regen::*;
use dialogs::*;

pub struct App {
    desktop: Desktop,
    runtime: tokio::runtime::Handle,
    runner: ServiceRunner,
    paths: AppPaths,
    bridge: Arc<DaemonBridge>,
    subscriptions_page: Controller<SubscriptionsPage>,
    nodes_page: Controller<NodesPage>,
    logs_page: Controller<LogsPage>,
    show_wizard: bool,
    qual_workload_started: bool,
    settings_load_error: Option<String>,
    wizard: Controller<OnboardingWizard>,
    onboarding_import: Option<AppSettings>,
    onboarding_imported: bool,
    window: adw::ApplicationWindow,
    status_label: gtk::Label,
    status_details: gtk::Label,
    toast_overlay: adw::ToastOverlay,
    preferences_dialog: Option<crate::preferences::PreferencesHandle>,
    preferences_action: gtk::gio::SimpleAction,
    config_preview: Option<Controller<ConfigPreviewDialog>>,
    current_view: usize,
    settings_debounce: Option<tokio::task::JoinHandle<()>>,
    connect_flush_in_flight: bool,
    connect_after_flush: Option<ConnectRequest>,
    pending_routing_expected: Option<RoutingRuleSet>,
    subscriptions_writes_pending: bool,
    nodes_writes_pending: bool,
    collection_barrier: Option<PersistenceKind>,
    _signal_sources: Vec<glib::SourceId>,
}

#[derive(Debug, Clone, Copy)]
enum ConnectRequest {
    Plan,
    Node(ConnectionNodeRef),
}

#[derive(Debug)]
pub enum RoutingWrite {
    Draft {
        dialog_id: u64,
        revision: u64,
    },
    Reset {
        dialog_id: u64,
        reply: crate::preferences::RoutingResetReply,
    },
}

#[derive(Debug)]
pub enum AppMsg {
    BridgeEvent(BridgeEvent),
    DaemonStatusFetched {
        attachment: u64,
        result: Result<DaemonStatus, String>,
    },
    SessionSettled(Result<SessionStatus, String>),
    RecoverySettled(Result<RecoveryState, String>),
    OnboardingComplete(AppSettings, Option<(String, SubscriptionSource)>),
    SettingsChanged(u64, u64, AppSettings, SettingsBaseline),
    SettingsCommitted {
        seq: u64,
        dialog: Option<(u64, u64)>,
        result: Result<Arc<AppSettings>, String>,
    },
    OnboardingCommitted {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    OnboardingImportSettled(Result<(), String>),
    SettingsReset {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    RoutingPersisted {
        seq: u64,
        write: RoutingWrite,
        result: Result<Arc<RoutingRuleSet>, String>,
    },
    RoutingResetRequested(u64, crate::preferences::RoutingResetReply),
    RoutingChanged(u64, u64, RoutingRuleSet, RoutingRuleSet),
    PersistenceFlushed {
        kind: PersistenceKind,
        awaiting: Option<u64>,
        error: Option<String>,
    },
    FlushSettings(u64, u64),
    ToggleConnection,
    ConnectToNode(ConnectionNodeRef),
    ApplyAndRestart,
    CloseRequested,
    QuitSignal,
    QuitAfterSettingsError,
    TrayReady,
    OpenPreferences(Option<&'static str>),
    PreferencesClosed(u64),
    ViewGeneratedConfig,
    ResetBrokenSettings,
    ShowToast(String),
    RefreshSubscription(uuid::Uuid),
    CleanupBannerAction,
    RecoverTunOperator,
    RetryBridge,
    ActiveNodesChanged,
    ManualNodesChanged,
    SubscriptionsChanged,
    SubscriptionsPersisted,
    SubscriptionsWritesSettled {
        pending: bool,
    },
    NodesWritesSettled {
        pending: bool,
    },
    SwitchView(usize),
    QualWorkloadTick(
        crate::qual_workload::WorkloadTick,
        Arc<crate::qual_workload::WorkloadDelivery>,
    ),
}

impl App {
    fn mutations_enabled(&self) -> bool {
        self.desktop.can_mutate()
    }

    fn sync_offline_gating(&self) {
        let enabled = self.mutations_enabled();
        self.preferences_action.set_enabled(enabled);
        self.subscriptions_page.widget().set_sensitive(enabled);
        self.nodes_page.widget().set_sensitive(enabled);
    }

    fn show_toast(&self, msg: &str) {
        self.toast_overlay.add_toast(adw::Toast::new(msg));
    }

    fn sync_tray_snapshot(&self) {
        if let Ok(guard) = TRAY_SNAPSHOT_TX.lock()
            && let Some(tx) = guard.as_ref()
        {
            tx.send_replace(self.desktop.tray_snapshot());
        }
    }

    fn notify_tray_transition(&self, from: &ProcessState, to: &ProcessState) {
        if let Ok(guard) = TRAY_HANDLE.lock()
            && let Some(handle) = guard.as_ref()
        {
            handle.notify_state_change(&from.clone().into(), &to.clone().into());
        }
    }

    fn update_status_labels(&self) {
        let (primary, details) = status_texts(&StatusView {
            state: &self.desktop.process_state,
            prev_state: &self.desktop.status_prev,
            meta: self.desktop.connection_status.as_ref(),
            health: self.desktop.health.as_ref(),
            dns_failing: self.desktop.dns_failing,
            phase: self.desktop.phase,
            bridge_error: self.desktop.bridge_error.as_deref(),
        });
        self.status_label.set_text(&primary);
        self.status_details.set_text(&details);
    }

    fn phase_banner_visible(&self) -> bool {
        !matches!(self.desktop.phase, BridgePhase::Ready)
    }

    fn phase_banner_title(&self) -> String {
        match self.desktop.phase {
            BridgePhase::Connecting => tr("Connecting to v2ray-rsd…"),
            BridgePhase::Syncing => tr("Loading workspace…"),
            BridgePhase::Ready => String::new(),
            BridgePhase::Reconnecting { attempt } => {
                format!("{} ({attempt})", tr("Reconnecting to v2ray-rsd…"))
            }
            BridgePhase::Failed { .. } => self
                .desktop
                .bridge_error
                .clone()
                .unwrap_or_else(|| tr("Cannot reach v2ray-rsd")),
        }
    }

    fn phase_retry_label(&self) -> Option<String> {
        matches!(
            self.desktop.phase,
            BridgePhase::Failed { manual_retry: true }
        )
        .then(|| tr("Retry"))
    }

    fn restart_banner_visible(&self) -> bool {
        restart_banner_visible_for_state(self.desktop.restart_required, &self.desktop.process_state)
    }

    fn connected_tun_active(&self) -> bool {
        matches!(
            self.desktop.process_state,
            ProcessState::Starting | ProcessState::Running | ProcessState::Stopping
        ) && self
            .desktop
            .launched
            .as_ref()
            .is_some_and(|launched| launched.tun_enabled)
    }

    fn sync_tun_probe_gate(&mut self) {
        let tun_active = self.connected_tun_active() || self.desktop.cleanup_pending;
        self.subscriptions_page
            .emit(SubscriptionsMsg::SetTunActive(tun_active));
    }

    fn present_recovery(&self) {
        self.window.set_visible(true);
        self.window.present();
    }

    fn apply_transition(&mut self, transition: Transition) {
        if let Some(message) = transition.error.as_deref() {
            self.show_toast(&format!("Error: {message}"));
        }
        let node_ref = transition.active;
        let (sub_active, manual_active) = match node_ref {
            Some(ConnectionNodeRef::Subscription {
                subscription_id,
                node_id,
            }) => (Some((subscription_id, node_id)), None),
            Some(ConnectionNodeRef::Manual { node_id }) => (None, Some(node_id)),
            None => (None, None),
        };
        self.subscriptions_page
            .emit(SubscriptionsMsg::SetActiveNode(sub_active));
        self.nodes_page.emit(NodesMsg::SetActiveNode(manual_active));
        self.sync_tun_probe_gate();
        if transition.notify {
            self.notify_tray_transition(&self.desktop.status_prev, &self.desktop.process_state);
        }
        self.logs_page.emit(LogsMsg::SetRunning(matches!(
            self.desktop.process_state,
            ProcessState::Starting | ProcessState::Running
        )));
        self.sync_tray_snapshot();
        self.update_status_labels();
    }

    fn apply_recovery_continuation(
        &mut self,
        continuation: RecoveryContinuation,
        sender: &ComponentSender<Self>,
    ) {
        match continuation {
            RecoveryContinuation::Await => {}
            RecoveryContinuation::PresentRecovery => {
                self.present_recovery();
                self.sync_tray_snapshot();
            }
            RecoveryContinuation::FinishQuit => self.finish_quit(sender),
        }
    }

    fn request_daemon_status(&mut self, sender: &ComponentSender<Self>) {
        let attachment = self.desktop.attachment;
        let bridge = self.bridge.clone();
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = bridge.daemon_status().await.map_err(|err| err.to_string());
            s.emit(AppMsg::DaemonStatusFetched { attachment, result });
        });
    }

    fn refresh_snapshot(&mut self, sender: &ComponentSender<Self>) {
        self.refresh_has_active_nodes();
        self.subscriptions_page.emit(SubscriptionsMsg::Reload);
        self.nodes_page.emit(NodesMsg::Reload);

        match self.bridge.settings_snapshot() {
            Ok(settings) => {
                let recovery_error = self.settings_load_error.take();
                if recovery_error.is_some() {
                    log::info!("settings snapshot recovered");
                }
                if self.desktop.apply_snapshot_settings(&settings) {
                    self.sync_settings_dependents();
                }
                if !self.desktop.settings.onboarding_complete && !self.show_wizard {
                    self.show_wizard = true;
                }
                self.settings_load_error = None;
            }
            Err(err) => {
                log::error!("load settings snapshot: {err}");
                if !self.desktop.settings_writes_in_flight.is_empty()
                    || self.desktop.has_unflushed_edits()
                    || self.collections_pending()
                {
                    return;
                }
                self.settings_load_error = Some(err.to_string());
                self.show_wizard = false;
            }
        }
        if let Some(prefs) = &self.preferences_dialog {
            prefs.refresh_nodes();
        }
        if !self.qual_workload_started
            && crate::qual_workload::is_enabled(self.paths.profile())
            && let Ok(subscriptions) = self.bridge.subscriptions_snapshot()
        {
            let keys = crate::qual_workload::collect_keys(&subscriptions);
            if !keys.is_empty() {
                self.qual_workload_started = true;
                let stats = crate::qual_workload::WorkloadStats::from_env();
                let s = sender.input_sender().clone();
                crate::qual_workload::spawn(&self.runtime, keys, stats, move |tick, stats| {
                    let delivery = crate::qual_workload::WorkloadDelivery::new(stats);
                    let sent = s.send(AppMsg::QualWorkloadTick(tick, delivery)).is_ok();
                    if !sent {
                        log::warn!("qualification workload stopped: application channel closed");
                    }
                    sent
                });
            }
        }
        if self.desktop.pending_exit && self.desktop.cleanup_pending {
            self.present_recovery();
        }
        self.sync_tray_snapshot();
        self.update_status_labels();
        let _ = sender;
    }

    fn refresh_has_active_nodes(&mut self) {
        let subscriptions = self
            .bridge
            .subscriptions_snapshot()
            .map(|items| (*items).clone())
            .unwrap_or_default();
        let manual_nodes = self
            .bridge
            .manual_nodes_snapshot()
            .map(|items| (*items).clone())
            .unwrap_or_default();
        self.desktop.has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);
        self.desktop.refresh_controls();
    }

    fn sync_settings_dependents(&mut self) {
        update_tray_notification_setting(self.desktop.settings.notifications_enabled);
        self.subscriptions_page
            .emit(SubscriptionsMsg::SyncSettings {
                auto_update_enabled: self.desktop.settings.auto_update_subscriptions,
                auto_update_interval_secs: self.desktop.settings.subscription_update_interval_secs,
                backend_type: self.desktop.settings.backend.backend_type,
                binary_path: self.desktop.settings.backend.binary_path.clone(),
                real_delay_settings: self.desktop.settings.real_delay.clone(),
            });
        self.sync_tun_probe_gate();
    }

    fn connect_blocked_by_setup(&self) -> bool {
        setup_blocks_connect(self.show_wizard, self.settings_load_error.as_deref())
    }

    fn quit_or_restart_flush_active(&self) -> bool {
        self.desktop.pending_exit
            || matches!(
                self.desktop.persistence_flush,
                Some(PersistenceKind::Quit | PersistenceKind::Restart)
            )
            || self
                .desktop
                .settings_flush_wait
                .as_ref()
                .is_some_and(|wait| wait.kind != PersistenceKind::Connect)
    }

    fn connect_plan(&mut self, sender: &ComponentSender<Self>) {
        self.connect_request(ConnectRequest::Plan, sender);
    }

    fn connect_node(&mut self, node_ref: ConnectionNodeRef, sender: &ComponentSender<Self>) {
        self.connect_request(ConnectRequest::Node(node_ref), sender);
    }

    fn connect_request(&mut self, request: ConnectRequest, sender: &ComponentSender<Self>) {
        if self.quit_or_restart_flush_active()
            || self.connect_blocked_by_setup()
            || !self.desktop.can_mutate()
            || self.desktop.cleanup_pending
            || self.runner.cleanup_blocks_connect()
        {
            return;
        }
        if self.connect_flush_in_flight {
            self.connect_after_flush = Some(request);
            return;
        }
        if self.desktop.has_unflushed_edits() || self.collections_pending() {
            self.start_connect_barrier(request, sender);
            return;
        }
        self.launch_connect(request, sender);
    }

    fn start_connect_barrier(&mut self, request: ConnectRequest, sender: &ComponentSender<Self>) {
        self.connect_flush_in_flight = true;
        self.connect_after_flush = Some(request);
        self.begin_persistence_flush(sender, PersistenceKind::Connect);
    }

    fn launch_connect(&mut self, request: ConnectRequest, sender: &ComponentSender<Self>) {
        if !self.desktop.can_mutate()
            || self.desktop.cleanup_pending
            || self.runner.cleanup_blocks_connect()
        {
            return;
        }
        if self.collections_pending() {
            self.connect_after_flush = Some(request);
            self.connect_flush_in_flight = true;
            self.collection_barrier = Some(PersistenceKind::Connect);
            return;
        }
        let receipt = match request {
            ConnectRequest::Plan => self.runner.connect(None),
            ConnectRequest::Node(node_ref) => self.runner.connect(Some(node_ref)),
        };
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(status)) => Ok(status),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("daemon bridge is unavailable".to_string()),
            };
            s.emit(AppMsg::SessionSettled(result));
        });
    }

    fn disconnect(&mut self, sender: &ComponentSender<Self>) {
        if !self.desktop.can_mutate() || !self.desktop.may_stop_from_tray() {
            return;
        }
        self.connect_after_flush = None;
        self.connect_flush_in_flight = false;
        let receipt = self.runner.disconnect();
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(status)) => Ok(status),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("daemon bridge is unavailable".to_string()),
            };
            s.emit(AppMsg::SessionSettled(result));
        });
    }

    fn apply_and_restart(&mut self, sender: &ComponentSender<Self>) {
        if !self.desktop.can_restart() {
            return;
        }
        self.begin_persistence_flush(sender, PersistenceKind::Restart);
    }

    fn launch_restart(&mut self, sender: &ComponentSender<Self>) {
        if !self.desktop.can_restart() {
            return;
        }
        if self.collections_pending() {
            self.collection_barrier = Some(PersistenceKind::Restart);
            return;
        }
        let receipt = self.runner.apply_and_restart(None, None);
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(status)) => Ok(status),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("daemon bridge is unavailable".to_string()),
            };
            s.emit(AppMsg::SessionSettled(result));
        });
    }

    fn retry_cleanup(&mut self, operator_release: bool, sender: &ComponentSender<Self>) {
        let Some(kind) = self.desktop.pending_recovery_kind() else {
            return;
        };
        let started = if operator_release {
            self.desktop.begin_recovery()
        } else {
            self.desktop.request_cleanup_retry()
        };
        if !started {
            return;
        }
        let receipt = self.runner.recover_pending(kind, operator_release);
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(state)) => Ok(state),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("daemon bridge is unavailable".to_string()),
            };
            s.emit(AppMsg::RecoverySettled(result));
        });
    }

    fn take_pending_settings(&mut self) -> Option<PendingSettings> {
        if let Some(task) = self.settings_debounce.take() {
            task.abort();
        }
        self.desktop.pending_settings.take()
    }

    fn last_committed_routing(&self) -> RoutingRuleSet {
        self.bridge
            .routing_rules_snapshot()
            .map(|rules| (*rules).clone())
            .unwrap_or_default()
    }

    fn settle_routing_editor(&self, rules: &RoutingRuleSet) {
        if let Some(prefs) = &self.preferences_dialog {
            prefs.apply_committed_routing(rules);
        }
    }

    fn apply_routing_commit(&mut self, rules: &RoutingRuleSet, sender: &ComponentSender<Self>) {
        self.settle_routing_editor(rules);
        self.request_daemon_status(sender);
    }

    fn collections_pending(&self) -> bool {
        self.subscriptions_writes_pending || self.nodes_writes_pending
    }

    fn resume_collection_barrier(&mut self, sender: &ComponentSender<Self>) {
        if !self.collections_pending()
            && let Some(kind) = self.collection_barrier.take()
        {
            self.begin_persistence_flush(sender, kind);
        }
    }

    fn begin_persistence_flush(&mut self, sender: &ComponentSender<Self>, kind: PersistenceKind) {
        if let Some(pending) = self.take_pending_settings() {
            self.commit_settings(pending, sender);
        }
        if let Some((expected, draft)) = self.take_pending_routing() {
            self.enqueue_routing_save(expected, draft, sender);
        }
        if self.collections_pending() {
            self.collection_barrier = Some(kind);
            return;
        }
        self.collection_barrier = None;
        let awaiting = self.desktop.begin_workspace_barrier(kind);
        let bridge = self.bridge.clone();
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let error = match bridge.flush().await {
                Ok(()) => None,
                Err(err) => Some(err.to_string()),
            };
            s.emit(AppMsg::PersistenceFlushed {
                kind,
                awaiting,
                error,
            });
        });
    }

    fn report_unsaved_settings(&mut self, error: &str) {
        log::error!("save settings: {error}");
        self.show_toast(&format!(
            "Failed to save settings: {error}. Your edits were not saved"
        ));
        self.window.set_visible(true);
        self.window.present();
    }

    fn report_unsaved_routing(&mut self, error: &str) {
        log::error!("save routing rules: {error}");
        self.show_toast(&format!(
            "Failed to save routing rules: {error}. Your edits were not saved"
        ));
        self.window.set_visible(true);
        self.window.present();
    }

    fn run_persistence_decision(
        &mut self,
        sender: &ComponentSender<Self>,
        decision: FlushDecision,
    ) {
        match decision {
            FlushDecision::Wait => {}
            FlushDecision::Connect => {
                self.connect_flush_in_flight = false;
                if let Some(request) = self.connect_after_flush.take() {
                    self.launch_connect(request, sender);
                }
            }
            FlushDecision::Unsaved {
                workspace,
                settings,
                routing,
            } => {
                self.connect_flush_in_flight = false;
                self.connect_after_flush = None;
                if let Some(error) = workspace {
                    self.show_toast(&format!(
                        "Failed to save workspace changes: {error}. Your edits were not saved"
                    ));
                    self.window.set_visible(true);
                    self.window.present();
                }
                if let Some(error) = settings {
                    self.report_unsaved_settings(&error);
                }
                if let Some(error) = routing {
                    self.report_unsaved_routing(&error);
                }
            }
            FlushDecision::FlushAgain => {
                self.connect_flush_in_flight = false;
                self.connect_after_flush = None;
                self.begin_persistence_flush(sender, PersistenceKind::Quit);
            }
            FlushDecision::Quit => {
                self.connect_flush_in_flight = false;
                self.connect_after_flush = None;
                self.finish_quit(sender);
            }
            FlushDecision::Restart => {
                self.connect_flush_in_flight = false;
                self.connect_after_flush = None;
                self.launch_restart(sender);
            }
        }
    }

    fn commit_onboarding_settings(
        &mut self,
        settings: AppSettings,
        sender: &ComponentSender<Self>,
    ) {
        let seq = self.desktop.begin_settings_write();
        let receipt = self.bridge.enqueue_save_settings(settings);
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(settings)) => Ok(settings),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("workspace writer stopped".to_string()),
            };
            s.emit(AppMsg::OnboardingCommitted { seq, result });
        });
    }

    fn commit_settings(&mut self, pending: PendingSettings, sender: &ComponentSender<Self>) {
        let seq = self.desktop.begin_settings_write();
        let dialog = Some((pending.dialog_id, pending.revision));
        let receipt = self
            .bridge
            .enqueue_preferences(pending.baseline, pending.settings);
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(settings)) => Ok(settings),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("workspace writer stopped".to_string()),
            };
            s.emit(AppMsg::SettingsCommitted {
                seq,
                dialog,
                result,
            });
        });
    }

    fn flush_pending_settings(&mut self, sender: &ComponentSender<Self>) {
        if self.desktop.settings_ready_to_flush()
            && let Some(pending) = self.take_pending_settings()
        {
            self.commit_settings(pending, sender);
        }
    }

    fn take_pending_routing(&mut self) -> Option<(RoutingRuleSet, RoutingDraft)> {
        let draft = self.desktop.pending_routing.take()?;
        Some((self.take_pending_routing_expected(), draft))
    }

    fn take_pending_routing_expected(&mut self) -> RoutingRuleSet {
        match self.pending_routing_expected.take() {
            Some(expected) => expected,
            None => self.last_committed_routing(),
        }
    }

    fn enqueue_routing_save(
        &mut self,
        expected: RoutingRuleSet,
        draft: RoutingDraft,
        sender: &ComponentSender<Self>,
    ) {
        let receipt = self
            .bridge
            .enqueue_routing_rules_update(expected, draft.rules);
        self.observe_routing_write(
            receipt,
            RoutingWrite::Draft {
                dialog_id: draft.dialog_id,
                revision: draft.revision,
            },
            sender,
        );
    }

    fn observe_routing_write(
        &mut self,
        receipt: crate::workspace::PersistenceReceipt<Arc<RoutingRuleSet>>,
        write: RoutingWrite,
        sender: &ComponentSender<Self>,
    ) {
        let seq = self.desktop.begin_routing_write();
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let result = match receipt.await {
                Ok(Ok(rules)) => Ok(rules),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("workspace writer stopped".to_string()),
            };
            s.emit(AppMsg::RoutingPersisted { seq, write, result });
        });
    }

    fn acknowledge_routing_draft(&self, dialog_id: u64, revision: u64) -> bool {
        self.desktop.preferences_dialog_id == dialog_id
            && self
                .preferences_dialog
                .as_ref()
                .is_some_and(|prefs| prefs.acknowledge_routing_edit(revision))
    }

    fn reject_routing_draft(&self, dialog_id: u64, revision: u64) {
        if self.desktop.preferences_dialog_id == dialog_id
            && let Some(prefs) = &self.preferences_dialog
        {
            prefs.reject_routing_edit(revision);
        }
    }

    /// A failed write from a dialog that has already closed must not leave a
    /// permanent failure marker with no editor left to retry. Ignore synthetic
    /// or newer dialog ids so a newer dialog keeps its own rejected draft.
    fn discard_closed_dialog_settings(&mut self, dialog: Option<(u64, u64)>, seq: u64) -> bool {
        let Some((dialog_id, _)) = dialog else {
            return false;
        };
        if dialog_id == 0 || dialog_id > self.desktop.preferences_dialog_id {
            return false;
        }
        let current = self.desktop.preferences_dialog_id == dialog_id;
        if current && self.preferences_dialog.is_some() {
            return false;
        }
        if !self.desktop.discard_settings_failure(seq) {
            return false;
        }
        if current {
            let committed = self
                .bridge
                .settings_snapshot()
                .map(|settings| (*settings).clone())
                .unwrap_or_else(|_| self.desktop.settings.clone());
            if self.desktop.apply_snapshot_settings(&committed) {
                self.sync_settings_dependents();
            }
        }
        true
    }

    fn preview_node_ref(&self) -> Option<ConnectionNodeRef> {
        if let Some(meta) = &self.desktop.connection_status {
            return Some(meta.node_ref);
        }
        let subscriptions = self.bridge.subscriptions_snapshot().ok()?;
        let manual_nodes = self.bridge.manual_nodes_snapshot().ok()?;
        let latency = self
            .bridge
            .latency_snapshot()
            .map(|snapshot| (*snapshot).clone())
            .unwrap_or_else(|_| LatencySnapshot::default());
        let planner = ConnectionPlanner::new(
            self.desktop.settings.auto_resolve_strategy,
            self.desktop.settings.last_success.clone(),
            latency,
        )
        .with_real_delay_for_lowest_latency(
            self.desktop.settings.real_delay.use_for_lowest_latency,
        );
        planner
            .runtime_candidate(&subscriptions, &manual_nodes)
            .map(|candidate| candidate.node_ref)
    }

    fn retry_recovery_ui(&mut self) {
        self.sync_tun_probe_gate();
        if self.desktop.pending_exit && self.desktop.cleanup_pending {
            self.present_recovery();
        }
        self.sync_tray_snapshot();
        self.update_status_labels();
    }

    fn handle_bridge_event(&mut self, event: BridgeEvent, sender: &ComponentSender<Self>) {
        let is_error = matches!(&event, BridgeEvent::Error(_));
        let error_message = match &event {
            BridgeEvent::Error(message) => Some(message.clone()),
            _ => None,
        };
        let effects = self.desktop.apply_bridge_event(event);
        if is_error && let Some(message) = error_message {
            log::warn!("daemon bridge error: {message}");
        }
        if effects.paint_logs {
            self.logs_page.emit(LogsMsg::Paint);
        }
        if effects.refresh_snapshot {
            self.refresh_snapshot(sender);
        }
        if effects.refresh_status {
            self.request_daemon_status(sender);
        }
        if let Some(transition) = effects.transition {
            self.apply_transition(transition);
        }
        if let Some(change) = effects.state_change {
            if let (Some(ToastAction::GrantTun), ProcessState::Error { message }) =
                (change.grant, &self.desktop.process_state)
            {
                let toast = adw::Toast::builder()
                    .title(format!("Error: {message}"))
                    .button_label("Grant TUN privileges")
                    .build();
                let s = sender.input_sender().clone();
                toast.connect_button_clicked(move |_| {
                    s.emit(AppMsg::OpenPreferences(Some(
                        crate::preferences::TUN_PAGE_NAME,
                    )));
                });
                self.toast_overlay.add_toast(toast);
            }
            if change.stopped && self.desktop.pending_exit {
                let continuation = self.desktop.after_session_terminal();
                self.apply_recovery_continuation(continuation, sender);
            }
        }
        if let Some(reason) = effects.health_announce {
            self.show_toast(&format!("Proxy not responding: {reason}"));
            if self.desktop.settings.notifications_enabled {
                notify_tray("Proxy not responding", &reason);
            }
            self.update_status_labels();
        }
        if let Some(detail) = effects.degraded_notice {
            self.show_toast(&degraded_notice(&detail));
        }
        if effects.recovery_changed {
            self.retry_recovery_ui();
        }
        if effects.geodata_changed {
            log::info!("geodata status changed");
        }
        if effects.shutdown.is_some() {
            log::warn!("daemon reported shutdown");
            self.show_toast(&tr("v2ray-rsd is shutting down"));
        }
        if let Some(session_event) = effects.session_event {
            self.handle_session_event(session_event, sender);
        }
        self.sync_tray_snapshot();
        self.update_status_labels();
    }

    fn handle_session_event(&mut self, event: SessionEvent, sender: &ComponentSender<Self>) {
        match event {
            SessionEvent::Toast(message) => self.show_toast(&message),
            SessionEvent::OfferSubscriptionRefresh {
                subscription_id,
                message,
            } => {
                let toast = adw::Toast::builder()
                    .title(&message)
                    .button_label("Refresh subscription")
                    .build();
                let s = sender.input_sender().clone();
                toast.connect_button_clicked(move |_| {
                    s.emit(AppMsg::RefreshSubscription(subscription_id));
                });
                self.toast_overlay.add_toast(toast);
            }
            SessionEvent::CleanupPending(_, _) | SessionEvent::CleanupRecoveryRequired(_, _) => {
                self.retry_recovery_ui();
            }
            _ => {}
        }
    }

    fn handle_session_status(&mut self, status: &SessionStatus) {
        if let Some(transition) = self.desktop.apply_session_status(status) {
            self.apply_transition(transition);
        } else {
            self.sync_tray_snapshot();
            self.update_status_labels();
        }
    }

    fn handle_daemon_status(&mut self, status: &DaemonStatus, sender: &ComponentSender<Self>) {
        let transition = self.desktop.apply_daemon_status(status);
        self.sync_tun_probe_gate();
        if let Some(transition) = transition {
            self.apply_transition(transition);
        } else {
            self.sync_tray_snapshot();
            self.update_status_labels();
        }
        if self.desktop.pending_exit && self.desktop.cleanup_pending {
            self.present_recovery();
        }
        let _ = sender;
    }

    fn handle_recovery_settled(
        &mut self,
        result: Result<RecoveryState, String>,
        sender: &ComponentSender<Self>,
    ) {
        match result {
            Ok(state) => {
                let recovered = matches!(state, RecoveryState::Clean);
                self.desktop.apply_recovery(state);
                self.sync_tun_probe_gate();
                if !recovered {
                    self.show_toast("Cleanup recovery is still required");
                }
                let continuation = self.desktop.recovery_finished(recovered);
                self.sync_tray_snapshot();
                self.update_status_labels();
                self.apply_recovery_continuation(continuation, sender);
            }
            Err(err) => {
                self.desktop.recovery_retry_failed();
                log::error!("cleanup recovery failed: {err}");
                self.show_toast(&format!("Cleanup recovery failed: {err}"));
                self.sync_tray_snapshot();
                if self.desktop.pending_exit && self.desktop.cleanup_pending {
                    self.present_recovery();
                }
            }
        }
    }

    fn quit(&mut self, sender: &ComponentSender<Self>, signal: bool) {
        let request = self.desktop.request_quit(signal);
        if !matches!(request, QuitRequest::Force) {
            self.connect_after_flush = None;
            self.connect_flush_in_flight = false;
        }
        match request {
            QuitRequest::Await => {}
            QuitRequest::Flush => self.begin_persistence_flush(sender, PersistenceKind::Quit),
            QuitRequest::Force => {
                log::warn!("quit signal received again while exit is pending, exiting now");
                std::process::exit(1);
            }
        }
    }

    fn finish_quit(&mut self, sender: &ComponentSender<Self>) {
        if self.collections_pending() {
            self.collection_barrier = Some(PersistenceKind::Quit);
            return;
        }
        let effect = self.desktop.finish_quit();
        match effect {
            QuitEffect::PresentRecovery => self.present_recovery(),
            QuitEffect::ReportUnsavedSettings(error) => self.report_unsaved_settings(&error),
            QuitEffect::ReportUnsavedRouting(error) => self.report_unsaved_routing(&error),
            QuitEffect::Proceed(QuitPlan::Wait) => {}
            QuitEffect::Proceed(QuitPlan::Exit) => {
                log::info!("quitting GUI; daemon session stays running");
                self.window.set_visible(false);
                relm4::main_application().quit();
            }
        }
        let _ = sender;
    }
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = AppInit;
    type Input = AppMsg;
    type Output = ();

    view! {
        adw::ApplicationWindow {
            set_default_width: DEFAULT_WINDOW_WIDTH,
            set_default_height: DEFAULT_WINDOW_HEIGHT,
            set_title: Some(&tr("V2Ray Manager")),
            set_icon_name: Some(&model.paths.profile().app_id()),

            connect_close_request[sender] => move |_| {
                sender.input(AppMsg::CloseRequested);
                gtk::glib::Propagation::Stop
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_margin_top: 6,
                    set_margin_start: 6,
                    set_margin_end: 6,
                    #[watch]
                    set_visible: model.phase_banner_visible(),

                    adw::Banner {
                        set_hexpand: true,
                        #[watch]
                        set_title: &model.phase_banner_title(),
                        #[watch]
                        set_button_label: model.phase_retry_label().as_deref(),
                        #[watch]
                        set_revealed: model.phase_banner_visible(),

                        connect_button_clicked[sender] => move |_| {
                            sender.input(AppMsg::RetryBridge);
                        },
                    },
                },

                if model.settings_load_error.is_some() {
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_vexpand: true,
                        set_valign: gtk::Align::Center,

                        adw::StatusPage {
                            set_icon_name: Some("dialog-warning-symbolic"),
                            set_title: &tr("Settings File Needs Repair"),
                            set_description: model.settings_load_error.as_deref(),
                            set_vexpand: true,
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_halign: gtk::Align::Center,
                            set_spacing: 12,
                            set_margin_all: 24,

                            gtk::Button {
                                set_label: &tr("Quit"),
                                add_css_class: "pill",
                                connect_clicked => AppMsg::QuitAfterSettingsError,
                            },

                            gtk::Button {
                                set_label: &tr("Reset Settings"),
                                add_css_class: "pill",
                                add_css_class: "destructive-action",
                                connect_clicked => AppMsg::ResetBrokenSettings,
                            },
                        },
                    }
                } else {
                    #[local_ref]
                    toast_overlay -> adw::ToastOverlay {
                        set_vexpand: true,

                        if model.show_wizard {
                            model.wizard.widget().clone() {}
                        } else {
                            gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,

                                adw::HeaderBar {
                                    #[wrap(Some)]
                                    set_title_widget = &adw::WindowTitle {
                                        set_title: &tr("V2Ray Manager"),
                                    },

                                    pack_end = &gtk::MenuButton {
                                        set_icon_name: "open-menu-symbolic",
                                        set_tooltip_text: Some(&tr("Main Menu")),
                                        #[wrap(Some)]
                                        set_popover = &gtk::PopoverMenu::from_model(Some(&{
                                            let menu = gtk::gio::Menu::new();
                                            menu.append(Some(&tr("View Generated Config")), Some("win.view-generated-config"));
                                            menu.append(Some(&tr("Preferences")), Some("win.preferences"));
                                            menu
                                        })) {},
                                    },
                                },

                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_vexpand: true,

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 12,
                                        set_margin_top: 6,
                                        set_margin_start: 6,
                                        set_margin_end: 6,
                                        #[watch]
                                        set_visible: model.restart_banner_visible(),

                                        adw::Banner {
                                            set_hexpand: true,
                                            set_title: &tr("Configuration changed"),
                                            set_button_label: Some(&tr("Apply & Restart")),
                                            #[watch]
                                            set_revealed: model.restart_banner_visible(),

                                            connect_button_clicked[sender] => move |_| {
                                                sender.input(AppMsg::ApplyAndRestart);
                                            },
                                        },
                                    },

                                    gtk::Box {
                                        set_orientation: gtk::Orientation::Horizontal,
                                        set_spacing: 12,
                                        set_margin_top: 6,
                                        set_margin_start: 6,
                                        set_margin_end: 6,
                                        #[watch]
                                        set_visible: model.desktop.cleanup_pending,

                                        adw::Banner {
                                            set_hexpand: true,
                                            #[watch]
                                            set_title: &cleanup_banner_title(
                                                model.desktop.cleanup_recovery,
                                                model.desktop.cleanup_error.as_deref(),
                                            ),
                                            #[watch]
                                            set_button_label: cleanup_banner_button_label(
                                                model.desktop.cleanup_recovery,
                                                model.desktop.cleanup_retry_in_flight,
                                                model.desktop.recovery_in_flight,
                                            )
                                            .as_deref(),
                                            #[watch]
                                            set_revealed: model.desktop.cleanup_pending,

                                            connect_button_clicked[sender] => move |_| {
                                                sender.input(AppMsg::CleanupBannerAction);
                                            },
                                        },
                                    },

                                    gtk::Paned {
                                        set_orientation: gtk::Orientation::Vertical,
                                        set_vexpand: true,
                                        set_position: 380,
                                        set_shrink_start_child: false,
                                        set_shrink_end_child: false,

                                        #[wrap(Some)]
                                        set_start_child = &gtk::Box {
                                            set_orientation: gtk::Orientation::Vertical,
                                            set_vexpand: true,

                                            gtk::Box {
                                                set_orientation: gtk::Orientation::Horizontal,
                                                set_halign: gtk::Align::Center,
                                                set_margin_top: 6,
                                                set_margin_bottom: 6,

                                                gtk::ToggleButton {
                                                    set_label: &tr("Subscriptions"),
                                                    #[watch]
                                                    set_active: model.current_view == 0,
                                                    #[watch]
                                                    set_sensitive: model.mutations_enabled(),
                                                    connect_clicked => AppMsg::SwitchView(0),
                                                },

                                                gtk::ToggleButton {
                                                    set_label: &tr("Nodes"),
                                                    #[watch]
                                                    set_active: model.current_view == 1,
                                                    #[watch]
                                                    set_sensitive: model.mutations_enabled(),
                                                    connect_clicked => AppMsg::SwitchView(1),
                                                },
                                            },

                                            #[name = "pane_stack"]
                                            gtk::Stack {
                                                set_hexpand: true,
                                                set_vexpand: true,

                                                #[watch]
                                                set_visible_child_name: if model.current_view == 0 {
                                                    "subscriptions"
                                                } else {
                                                    "nodes"
                                                },
                                            },
                                        },

                                        #[wrap(Some)]
                                        set_end_child = model.logs_page.widget(),
                                    },

                                    gtk::ActionBar {
                                        set_hexpand: true,

                                        pack_start = &gtk::Box {
                                            set_orientation: gtk::Orientation::Vertical,
                                            set_spacing: 2,
                                            set_margin_top: 6,
                                            set_margin_bottom: 6,
                                            set_margin_start: 12,

                                            #[local_ref]
                                            status_label -> gtk::Label {
                                                set_xalign: 0.0,
                                                add_css_class: "title-4",
                                            },

                                            #[local_ref]
                                            status_details -> gtk::Label {
                                                set_xalign: 0.0,
                                                add_css_class: "caption",
                                            },
                                        },

                                        pack_end = &gtk::Button {
                                            set_margin_top: 6,
                                            set_margin_bottom: 6,
                                            set_margin_end: 12,
                                            #[wrap(Some)]
                                            set_child = &adw::ButtonContent {
                                                #[watch]
                                                set_icon_name: if model.desktop.connected {
                                                    "network-wired-disconnected-symbolic"
                                                } else {
                                                    "network-wired-symbolic"
                                                },
                                                #[watch]
                                                set_label: &tr(if model.desktop.connected { "Disconnect" } else { "Connect" }),
                                            },
                                            #[watch]
                                            set_sensitive: model.mutations_enabled()
                                                && model.desktop.button_sensitive
                                                && !model.desktop.cleanup_pending
                                                && (model.desktop.connected || model.desktop.has_active_nodes),
                                            #[watch]
                                            set_tooltip_text: Some(&tr(if !model.desktop.connected && !model.desktop.has_active_nodes {
                                                "No enabled proxy nodes"
                                            } else if model.desktop.connected {
                                                "Disconnect from proxy"
                                            } else {
                                                "Connect to proxy"
                                            })),
                                            #[watch]
                                            set_css_classes: &["pill", if model.desktop.connected { "destructive-action" } else { "suggested-action" }],
                                            connect_clicked => AppMsg::ToggleConnection,
                                        },
                                    },
                                },
                            }
                        }
                    }
                }
            }
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let AppInit {
            paths,
            target,
            runner,
        } = init;
        let input = sender.input_sender().clone();
        runner.set_tray_waker(move || input.emit(AppMsg::TrayReady));

        let runtime = tokio::runtime::Handle::current();
        let (bridge, mut bridge_events) = runner.spawn_bridge(runtime.clone(), target);
        let bridge_forwarder = sender.input_sender().clone();
        runtime.spawn(async move {
            while let Some(event) = bridge_events.recv().await {
                if bridge_forwarder.send(AppMsg::BridgeEvent(event)).is_err() {
                    break;
                }
            }
        });

        let startup_settings = bridge
            .settings_snapshot()
            .map(|settings| (*settings).clone())
            .unwrap_or_default();
        let mut desktop = Desktop::new(startup_settings.clone());
        desktop.refresh_controls();

        let signal_sources = [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP]
            .into_iter()
            .map(|signal| {
                let s = sender.input_sender().clone();
                glib::unix_signal_add_local(signal as i32, move || {
                    log::info!("received {}, quitting", signal.as_str());
                    s.emit(AppMsg::QuitSignal);
                    glib::ControlFlow::Continue
                })
            })
            .collect();

        let subscriptions_page = SubscriptionsPage::builder()
            .launch((bridge.clone(), paths.clone(), desktop.settings.clone()))
            .forward(sender.input_sender(), |msg| match msg {
                SubscriptionsOutput::ActiveNodesChanged => AppMsg::ActiveNodesChanged,
                SubscriptionsOutput::SubscriptionsChanged => AppMsg::SubscriptionsChanged,
                SubscriptionsOutput::SubscriptionsPersisted => AppMsg::SubscriptionsPersisted,
                SubscriptionsOutput::WritesSettled { pending } => {
                    AppMsg::SubscriptionsWritesSettled { pending }
                }
                SubscriptionsOutput::ConnectNode(sub_id, node_id) => {
                    AppMsg::ConnectToNode(ConnectionNodeRef::Subscription {
                        subscription_id: sub_id,
                        node_id,
                    })
                }
                SubscriptionsOutput::Notice(message) => AppMsg::ShowToast(message),
                SubscriptionsOutput::OnboardingImportSettled(result) => {
                    AppMsg::OnboardingImportSettled(result)
                }
            });

        let nodes_page = NodesPage::builder()
            .launch((bridge.clone(), desktop.settings.clone()))
            .forward(sender.input_sender(), |msg| match msg {
                NodesOutput::ActiveNodesChanged => AppMsg::ActiveNodesChanged,
                NodesOutput::NodesChanged => AppMsg::ManualNodesChanged,
                NodesOutput::ConnectNode(node_id) => {
                    AppMsg::ConnectToNode(ConnectionNodeRef::Manual { node_id })
                }
                NodesOutput::Notice(message) => AppMsg::ShowToast(message),
                NodesOutput::WritesSettled { pending } => AppMsg::NodesWritesSettled { pending },
            });

        let logs_page = LogsPage::builder().launch(runner.logs()).detach();

        let wizard = OnboardingWizard::builder()
            .launch(desktop.settings.clone())
            .forward(sender.input_sender(), |msg| match msg {
                crate::wizard::WizardOutput::Complete {
                    settings,
                    subscription,
                } => AppMsg::OnboardingComplete(settings, subscription),
            });

        let toast_overlay = adw::ToastOverlay::new();
        let status_label = gtk::Label::new(None);
        let status_details = gtk::Label::new(None);

        desktop.has_active_nodes = active_nodes_available(
            &bridge
                .subscriptions_snapshot()
                .map(|items| (*items).clone())
                .unwrap_or_default(),
            &bridge
                .manual_nodes_snapshot()
                .map(|items| (*items).clone())
                .unwrap_or_default(),
        );

        let preferences_action = gtk::gio::SimpleAction::new("preferences", None);
        {
            let s = sender.input_sender().clone();
            preferences_action.connect_activate(move |_, _| {
                s.emit(AppMsg::OpenPreferences(None));
            });
        }
        root.add_action(&preferences_action);
        relm4::main_application().set_accels_for_action("win.preferences", &["<Primary>comma"]);

        let model = App {
            desktop,
            runtime,
            runner,
            paths,
            bridge,
            subscriptions_page,
            nodes_page,
            logs_page,
            show_wizard: false,
            qual_workload_started: false,
            settings_load_error: None,
            wizard,
            onboarding_import: None,
            onboarding_imported: false,
            window: root.clone(),
            status_label: status_label.clone(),
            status_details: status_details.clone(),
            toast_overlay: toast_overlay.clone(),
            preferences_dialog: None,
            preferences_action,
            config_preview: None,
            current_view: 0,
            settings_debounce: None,
            connect_flush_in_flight: false,
            connect_after_flush: None,
            pending_routing_expected: None,
            subscriptions_writes_pending: false,
            nodes_writes_pending: false,
            collection_barrier: None,
            _signal_sources: signal_sources,
        };

        let toast_overlay = model.toast_overlay.clone();
        let status_label = &model.status_label;
        let status_details = &model.status_details;
        let widgets = view_output!();
        widgets
            .pane_stack
            .add_named(model.subscriptions_page.widget(), Some("subscriptions"));
        widgets
            .pane_stack
            .add_named(model.nodes_page.widget(), Some("nodes"));
        model.update_status_labels();
        model.sync_offline_gating();

        let view_config_action = gtk::gio::SimpleAction::new("view-generated-config", None);
        {
            let s = sender.input_sender().clone();
            view_config_action.connect_activate(move |_, _| {
                s.emit(AppMsg::ViewGeneratedConfig);
            });
        }
        root.add_action(&view_config_action);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.handle_input(msg, sender);
        self.sync_offline_gating();
        let (may_stop, cleanup_blocked, shutting_down) = self.desktop.runner_gate();
        self.runner
            .set_controller_gate(may_stop, cleanup_blocked, shutting_down);
    }
}

impl App {
    fn handle_input(&mut self, msg: AppMsg, sender: ComponentSender<Self>) {
        match msg {
            AppMsg::BridgeEvent(event) => self.handle_bridge_event(event, &sender),
            AppMsg::DaemonStatusFetched { attachment, result } => {
                if attachment != self.desktop.attachment
                    || !self.desktop.daemon_ready
                    || !matches!(self.desktop.phase, BridgePhase::Ready)
                {
                    log::debug!("ignoring stale daemon status reply");
                    return;
                }
                match result {
                    Ok(status) => self.handle_daemon_status(&status, &sender),
                    Err(err) => log::warn!("fetch daemon status: {err}"),
                }
            }
            AppMsg::SessionSettled(result) => match result {
                Ok(status) => {
                    self.handle_session_status(&status);
                    self.request_daemon_status(&sender);
                }
                Err(err) => {
                    log::error!("session request failed: {err}");
                    self.show_toast(&format!("Connection request failed: {err}"));
                }
            },
            AppMsg::RecoverySettled(result) => self.handle_recovery_settled(result, &sender),
            AppMsg::TrayReady => match self.runner.take_tray_input() {
                Some(TrayInput::ShowWindow) => self.window.present(),
                Some(TrayInput::HostLost) => {
                    if !self.window.is_visible() {
                        self.window.set_visible(true);
                        self.window.present();
                    }
                }
                Some(TrayInput::Quit) => self.quit(&sender, false),
                Some(TrayInput::Connect) => self.connect_plan(&sender),
                Some(TrayInput::Disconnect(generation)) => {
                    let accepted = generation.is_none_or(|id| self.desktop.accepts_generation(id));
                    if accepted && self.desktop.may_stop_from_tray() {
                        self.disconnect(&sender);
                    }
                }
                Some(TrayInput::Saturated) => self.show_toast("Too many tray requests. Try again."),
                _ => {}
            },
            AppMsg::OnboardingComplete(settings, subscription) => match subscription {
                Some((name, source)) if !self.onboarding_imported => {
                    let source_input = match source {
                        SubscriptionSource::Url { url } => SubscriptionSourceInput::Url(url),
                        SubscriptionSource::File { path } => SubscriptionSourceInput::File(path),
                    };
                    self.onboarding_import = Some(settings);
                    self.subscriptions_page
                        .emit(SubscriptionsMsg::ImportForOnboarding(name, source_input));
                }
                _ => self.commit_onboarding_settings(settings, &sender),
            },
            AppMsg::OnboardingImportSettled(result) => match result {
                Ok(()) => {
                    self.onboarding_imported = true;
                    if let Some(settings) = self.onboarding_import.take() {
                        self.commit_onboarding_settings(settings, &sender);
                    }
                }
                Err(message) => {
                    self.onboarding_import = None;
                    self.onboarding_imported = false;
                    self.show_toast(&message);
                    self.wizard.emit(crate::wizard::WizardMsg::FinishRejected);
                }
            },
            AppMsg::OnboardingCommitted { seq, result } => {
                self.desktop.finish_settings_write(seq);
                match result {
                    Ok(settings) => {
                        self.desktop.note_settings_saved(seq);
                        if self.desktop.adopt_committed_settings(seq, &settings) {
                            self.sync_settings_dependents();
                        }
                        self.show_wizard = false;
                        self.settings_load_error = None;
                        self.onboarding_import = None;
                        self.onboarding_imported = false;
                        self.nodes_page.emit(NodesMsg::Reload);
                        self.request_daemon_status(&sender);
                    }
                    Err(err) => {
                        log::error!("save settings: {err}");
                        if self.desktop.note_settings_failed(seq, &err)
                            && !self.desktop.flush_will_report_failure(seq)
                        {
                            self.show_toast(&onboarding_persist_error_message(&err));
                        }
                        self.wizard.emit(crate::wizard::WizardMsg::FinishRejected);
                    }
                }
                let decision = self.desktop.resume_deferred_flush();
                self.run_persistence_decision(&sender, decision);
            }
            AppMsg::SettingsChanged(dialog_id, revision, settings, baseline) => {
                if let Some(task) = self.settings_debounce.take() {
                    task.abort();
                }
                self.desktop.stage_settings(PendingSettings {
                    dialog_id,
                    revision,
                    settings,
                    baseline,
                });
                let s = sender.input_sender().clone();
                self.settings_debounce = Some(self.runtime.spawn(async move {
                    tokio::time::sleep(SETTINGS_DEBOUNCE).await;
                    s.emit(AppMsg::FlushSettings(dialog_id, revision));
                }));
            }
            AppMsg::FlushSettings(dialog_id, revision) => {
                if let Some(pending) = self.desktop.settings_timer_elapsed(dialog_id, revision) {
                    self.settings_debounce = None;
                    self.commit_settings(pending, &sender);
                }
            }
            AppMsg::SettingsCommitted {
                seq,
                dialog,
                result,
            } => {
                self.desktop.finish_settings_write(seq);
                match result {
                    Ok(settings) => {
                        self.desktop.note_settings_saved(seq);
                        if self.desktop.adopt_committed_settings(seq, &settings) {
                            self.sync_settings_dependents();
                            self.request_daemon_status(&sender);
                        }
                    }
                    Err(err) => {
                        if self.desktop.note_settings_failed(seq, &err) {
                            log::error!("save settings: {err}");
                            if !self.desktop.flush_will_report_failure(seq) {
                                self.show_toast(&format!("Failed to save settings: {err}"));
                            }
                            self.discard_closed_dialog_settings(dialog, seq);
                        }
                    }
                }
                let decision = self.desktop.resume_deferred_flush();
                self.run_persistence_decision(&sender, decision);
            }
            AppMsg::SettingsReset { seq, result } => {
                self.desktop.finish_settings_write(seq);
                match result {
                    Ok(settings) => {
                        self.desktop.note_settings_saved(seq);
                        self.desktop.adopt_committed_settings(seq, &settings);
                        self.settings_load_error = None;
                        self.show_wizard = true;
                        self.onboarding_import = None;
                        self.onboarding_imported = false;
                        self.wizard
                            .emit(crate::wizard::WizardMsg::ResetSettings(Box::new(
                                self.desktop.settings.clone(),
                            )));
                        self.sync_settings_dependents();
                        self.refresh_snapshot(&sender);
                    }
                    Err(err) => {
                        if self.desktop.note_settings_failed(seq, &err)
                            && !self.desktop.flush_will_report_failure(seq)
                        {
                            self.show_toast(&format!("Failed to reset settings: {err}"));
                        }
                    }
                }
                let decision = self.desktop.resume_deferred_flush();
                self.run_persistence_decision(&sender, decision);
            }
            AppMsg::RoutingPersisted { seq, write, result } => {
                let (acknowledged, reported_locally) = match write {
                    RoutingWrite::Draft {
                        dialog_id,
                        revision,
                    } => {
                        if result.is_ok() {
                            (self.acknowledge_routing_draft(dialog_id, revision), false)
                        } else {
                            self.reject_routing_draft(dialog_id, revision);
                            (false, false)
                        }
                    }
                    RoutingWrite::Reset { dialog_id, reply } => {
                        let delivered =
                            reply.send(result.as_ref().map(|_| ()).map_err(Clone::clone));
                        (
                            false,
                            delivered.is_ok()
                                && self.desktop.preferences_dialog_id == dialog_id
                                && self.preferences_dialog.is_some(),
                        )
                    }
                };
                if self
                    .desktop
                    .finish_routing_write(seq, result.as_ref().err().map(String::as_str))
                {
                    match result {
                        Ok(rules) => {
                            log::info!("Routing rules changed");
                            let committed = self.bridge.routing_rules_snapshot().unwrap_or(rules);
                            self.apply_routing_commit(&committed, &sender);
                        }
                        Err(err) => {
                            log::error!("save routing rules: {err}");
                            if !reported_locally && !self.desktop.flush_will_report_failure(seq) {
                                self.show_toast(&format!("Failed to save routing rules: {err}"));
                            }
                        }
                    }
                } else if acknowledged {
                    let committed = self.last_committed_routing();
                    self.settle_routing_editor(&committed);
                }
                if let Some(draft) = self.desktop.take_ready_routing() {
                    let expected = self.take_pending_routing_expected();
                    self.enqueue_routing_save(expected, draft, &sender);
                }
                let decision = self.desktop.resume_deferred_flush();
                self.run_persistence_decision(&sender, decision);
            }
            AppMsg::RoutingResetRequested(dialog_id, reply) => {
                if !self.desktop.routing_write_allowed() {
                    let _ = reply.send(Err(tr(
                        "Routing changes are paused while saving before restart or quit.",
                    )));
                    return;
                }
                if let Some((expected, draft)) = self.take_pending_routing() {
                    self.enqueue_routing_save(expected, draft, &sender);
                }
                let receipt = self.bridge.enqueue_reset_routing_rules();
                self.observe_routing_write(
                    receipt,
                    RoutingWrite::Reset { dialog_id, reply },
                    &sender,
                );
            }
            AppMsg::PersistenceFlushed {
                kind,
                awaiting,
                error,
            } => {
                let decision = self
                    .desktop
                    .workspace_barrier_resolved(kind, awaiting, error);
                self.run_persistence_decision(&sender, decision);
            }
            AppMsg::ActiveNodesChanged => self.refresh_has_active_nodes(),
            AppMsg::ShowToast(message) => self.show_toast(&message),
            AppMsg::RefreshSubscription(subscription_id) => {
                if !self.mutations_enabled() {
                    return;
                }
                self.subscriptions_page
                    .emit(SubscriptionsMsg::UpdateSubscription(subscription_id));
            }
            AppMsg::ToggleConnection => match self.desktop.toggle_effect() {
                Some(ToggleEffect::Connect) => self.connect_plan(&sender),
                Some(ToggleEffect::Disconnect) => self.disconnect(&sender),
                None => {}
            },
            AppMsg::ConnectToNode(node_ref) => self.connect_node(node_ref, &sender),
            AppMsg::ApplyAndRestart => self.apply_and_restart(&sender),
            AppMsg::CleanupBannerAction => {
                if self.desktop.cleanup_recovery {
                    if let Some(kind) = self.desktop.pending_recovery_kind() {
                        show_recover_tun_dialog(&self.window, &kind, &sender);
                    }
                } else {
                    self.retry_cleanup(false, &sender);
                }
            }
            AppMsg::RecoverTunOperator => self.retry_cleanup(true, &sender),
            AppMsg::RetryBridge => {
                self.bridge.retry();
            }
            AppMsg::CloseRequested => {
                if self.desktop.settings.minimize_to_tray
                    && tray_available()
                    && status_notifier_host_registered()
                {
                    self.window.set_visible(false);
                } else {
                    self.quit(&sender, false);
                }
            }
            AppMsg::QuitSignal => self.quit(&sender, true),
            AppMsg::QuitAfterSettingsError => self.quit(&sender, false),
            AppMsg::OpenPreferences(page) => {
                if !self.mutations_enabled() {
                    return;
                }
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.dialog.present(Some(&self.window));
                    if let Some(name) = page {
                        prefs.dialog.set_visible_page_name(name);
                    }
                    return;
                }

                self.desktop.preferences_dialog_id =
                    self.desktop.preferences_dialog_id.wrapping_add(1);
                let dialog_id = self.desktop.preferences_dialog_id;
                let settings = self.desktop.settings.clone();
                let window = self.window.clone();
                let s = sender.input_sender().clone();
                let s1 = s.clone();
                let s2 = s.clone();
                let toast_overlay = self.toast_overlay.clone();
                let prefs = crate::preferences::show_preferences(
                    &window,
                    self.bridge.clone(),
                    &self.paths,
                    &settings,
                    crate::preferences::PreferencesCallbacks {
                        on_settings_changed: std::rc::Rc::new(
                            move |revision, new_settings, baseline| {
                                s.emit(AppMsg::SettingsChanged(
                                    dialog_id,
                                    revision,
                                    new_settings,
                                    baseline,
                                ));
                            },
                        ),
                        on_routing_changed: std::rc::Rc::new(move |revision, expected, next| {
                            s1.emit(AppMsg::RoutingChanged(dialog_id, revision, expected, next));
                        }),
                        on_routing_reset: std::rc::Rc::new(move || {
                            let (reply, receipt) = tokio::sync::oneshot::channel();
                            s2.emit(AppMsg::RoutingResetRequested(dialog_id, reply));
                            receipt
                        }),
                        on_toast: std::rc::Rc::new(move |msg| {
                            toast_overlay.add_toast(adw::Toast::new(msg));
                        }),
                    },
                );
                if let Some(name) = page {
                    prefs.dialog.set_visible_page_name(name);
                }
                {
                    let s = sender.input_sender().clone();
                    prefs.dialog.connect_closed(move |_| {
                        s.emit(AppMsg::PreferencesClosed(dialog_id));
                    });
                }
                self.preferences_dialog = Some(prefs);
            }
            AppMsg::PreferencesClosed(dialog_id) => {
                if self.desktop.preferences_dialog_id != dialog_id
                    || self.preferences_dialog.is_none()
                {
                    return;
                }
                self.flush_pending_settings(&sender);
                let rejected_seq = self
                    .desktop
                    .settings_save_error
                    .as_ref()
                    .map(|(seq, _)| *seq);
                if let Some(seq) = rejected_seq
                    && self.desktop.discard_settings_failure(seq)
                {
                    let committed = self
                        .bridge
                        .settings_snapshot()
                        .map(|settings| (*settings).clone())
                        .unwrap_or_else(|_| self.desktop.settings.clone());
                    if let Some(prefs) = &self.preferences_dialog {
                        prefs.reconcile_settings(&committed);
                    }
                    if self.desktop.apply_snapshot_settings(&committed) {
                        self.sync_settings_dependents();
                    }
                }
                self.preferences_dialog = None;
            }
            AppMsg::ViewGeneratedConfig => {
                let Some(node_ref) = self.preview_node_ref() else {
                    self.show_toast(
                        "No enabled proxy nodes — add a subscription or manual node first",
                    );
                    return;
                };
                if let Some(dialog) = &self.config_preview {
                    dialog.emit(ConfigPreviewInput::SetTarget(node_ref));
                    dialog.widget().present(Some(&self.window));
                    return;
                }
                let window = self.window.clone();
                let dialog = ConfigPreviewDialog::builder()
                    .launch((self.bridge.clone(), node_ref))
                    .detach();
                dialog.widget().present(Some(&window));
                self.config_preview = Some(dialog);
            }
            AppMsg::ResetBrokenSettings => {
                let seq = self.desktop.begin_settings_write();
                let receipt = self.bridge.enqueue_reset_settings();
                let s = sender.input_sender().clone();
                self.runtime.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(settings)) => Ok(settings),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    s.emit(AppMsg::SettingsReset { seq, result });
                });
            }
            AppMsg::RoutingChanged(dialog_id, revision, expected, next) => {
                let had_pending = self.desktop.pending_routing.is_some();
                let expected = if had_pending {
                    self.pending_routing_expected.clone().unwrap_or(expected)
                } else {
                    expected
                };
                let draft = RoutingDraft {
                    dialog_id,
                    revision,
                    rules: next,
                };
                match self.desktop.stage_routing(draft) {
                    RoutingEdit::RestoreCommitted => {
                        self.acknowledge_routing_draft(dialog_id, revision);
                        let committed = self.last_committed_routing();
                        self.settle_routing_editor(&committed);
                        self.show_toast(&tr(
                            "Routing changes are paused while saving before restart or quit.",
                        ));
                    }
                    RoutingEdit::Deferred => {
                        self.pending_routing_expected = Some(expected);
                    }
                    RoutingEdit::Save(draft) => {
                        self.pending_routing_expected = None;
                        self.enqueue_routing_save(expected, draft, &sender);
                    }
                }
            }
            AppMsg::ManualNodesChanged => {
                self.refresh_has_active_nodes();
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.refresh_nodes();
                }
            }
            AppMsg::SubscriptionsChanged => {
                self.refresh_has_active_nodes();
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.refresh_nodes();
                }
            }
            AppMsg::SubscriptionsPersisted => {
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.refresh_nodes();
                }
            }
            AppMsg::SubscriptionsWritesSettled { pending } => {
                self.subscriptions_writes_pending = pending;
                self.resume_collection_barrier(&sender);
            }
            AppMsg::NodesWritesSettled { pending } => {
                self.nodes_writes_pending = pending;
                self.resume_collection_barrier(&sender);
            }
            AppMsg::SwitchView(view_index) => {
                if self.mutations_enabled() {
                    self.current_view = view_index;
                }
            }
            AppMsg::QualWorkloadTick(tick, delivery) => {
                let logs_sent = self
                    .logs_page
                    .sender()
                    .send(LogsMsg::QualAppendBatch(
                        tick.lines.into_iter().collect(),
                        Arc::clone(&delivery),
                    ))
                    .is_ok();
                if !logs_sent {
                    log::warn!("qualification workload log consumer unavailable");
                    delivery.consume();
                }
                let probes_sent = self
                    .subscriptions_page
                    .sender()
                    .send(SubscriptionsMsg::QualProbeUpdate {
                        sub_id: tick.sub_id,
                        node_id: tick.node_id,
                        latency_ms: tick.latency_ms,
                        delivery: Arc::clone(&delivery),
                    })
                    .is_ok();
                if !probes_sent {
                    log::warn!("qualification workload probe consumer unavailable");
                    delivery.consume();
                }
            }
        }
    }
}

struct StatusView<'a> {
    state: &'a ProcessState,
    prev_state: &'a ProcessState,
    meta: Option<&'a ConnectionMetadata>,
    health: Option<&'a Health>,
    dns_failing: bool,
    phase: BridgePhase,
    bridge_error: Option<&'a str>,
}

fn status_texts(view: &StatusView) -> (String, String) {
    match (view.state, view.meta) {
        (ProcessState::Running, Some(meta)) => {
            let latency = meta
                .latency_ms
                .map(|ms| format!("{ms} ms"))
                .unwrap_or_else(|| "n/a".into());
            let details = format!(
                "{} · {} · {} · {} · {} · since {}",
                meta.source,
                meta.node_name,
                latency,
                meta.backend,
                meta.strategy,
                meta.connected_since.format("%Y-%m-%d %H:%M")
            );
            match view.health {
                Some(Health::Unhealthy(reason)) => (
                    tr("Proxy not responding"),
                    format!("{details} · {}: {reason}", tr("last probe")),
                ),
                _ if view.dns_failing => (
                    tr("Connected"),
                    format!("{} · {details}", tr("DNS via proxy failing")),
                ),
                _ => (tr("Connected"), details),
            }
        }
        (ProcessState::Starting, _) => {
            let primary = match (view.prev_state, view.phase) {
                (ProcessState::Running, _) => tr("Restarting after crash"),
                (_, BridgePhase::Reconnecting { attempt }) if attempt > 0 => {
                    format!("{} ({attempt})", tr("Reconnecting"))
                }
                _ => tr("Connecting…"),
            };
            (primary, tr("Resolving nodes"))
        }
        (ProcessState::Stopping, _) => (tr("Disconnecting…"), tr("Stopping backend")),
        (ProcessState::Error { message }, _) => (tr("Error"), message.clone()),
        _ => match view.phase {
            BridgePhase::Failed { .. } => (
                tr("Daemon unavailable"),
                view.bridge_error
                    .map(str::to_owned)
                    .unwrap_or_else(|| tr("Cannot reach v2ray-rsd")),
            ),
            _ => (tr("Disconnected"), tr("No active connection")),
        },
    }
}

fn cleanup_banner_button_label(
    cleanup_recovery: bool,
    retry_in_flight: bool,
    recovery_in_flight: bool,
) -> Option<String> {
    if retry_in_flight || recovery_in_flight {
        return None;
    }
    if cleanup_recovery {
        Some(tr("Operator recovery"))
    } else {
        Some(tr("Retry cleanup"))
    }
}

fn cleanup_banner_title(cleanup_recovery: bool, detail: Option<&str>) -> String {
    if !cleanup_recovery {
        return tr("Cleanup failed; session rules may remain installed");
    }
    match detail.map(str::trim) {
        Some(detail) if !detail.is_empty() => {
            format!("{}: {detail}", tr("Manual recovery required"))
        }
        _ => tr("Manual recovery required"),
    }
}

fn degraded_notice(detail: &str) -> String {
    tr("DPI interception degraded: {detail}. The proxy connection stays up.")
        .replace("{detail}", detail)
}

#[cfg(test)]
#[path = "tests/desktop_reference.rs"]
mod desktop_reference;

#[cfg(test)]
#[path = "tests/lifecycle_recovery.rs"]
mod lifecycle_recovery;
