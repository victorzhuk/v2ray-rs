use crate::desktop::tun_recovery::{
    OperatorRecoveryOutcome, OperatorRecoveryTargetError, RecoveryOutcome,
    foreign_controller_notice, operator_recovery_target,
};
use crate::desktop::*;
use std::sync::{Arc, Mutex};

use adw::prelude::*;
use gtk::glib;
use nix::sys::signal::Signal;
use relm4::adw;
use relm4::prelude::*;

use crate::desktop::runner::{ServiceRunner, TrayInput};
use crate::i18n::tr;
use v2ray_rs_core::config::{ConfigWriter, ResolvedNodeSet};
use v2ray_rs_core::instance::{CompatibilityResult, InstanceStamp, check_compatibility};
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionMetadata, ConnectionNodeRef, HostOverride, ManualNode,
    RoutingRuleSet, Subscription, SubscriptionSource, resolve_effective_config,
    uses_imported_profile,
};
use v2ray_rs_core::persistence::AppPaths;
#[cfg(test)]
use v2ray_rs_core::persistence::TunSession;
#[cfg(test)]
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_core::resolve::{ConnectionCandidate, ConnectionPlanner, LatencySnapshot};
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
#[cfg(test)]
use v2ray_rs_process::PidFile;
use v2ray_rs_process::{ProcessState, StopReason};
use v2ray_rs_tray::{TrayHandle, TraySnapshot};

static TRAY_HANDLE: Mutex<Option<TrayHandle>> = Mutex::new(None);
static TRAY_SNAPSHOT_TX: Mutex<Option<tokio::sync::watch::Sender<TraySnapshot>>> = Mutex::new(None);

const DEFAULT_WINDOW_WIDTH: i32 = 900;
const DEFAULT_WINDOW_HEIGHT: i32 = 650;
pub struct AppInit {
    pub paths: AppPaths,
    /// The warmed workspace store. Bootstrap creates it after the instance
    /// lock and publishes every store snapshot before the app starts.
    pub store: WorkspaceStore,
    /// Startup load results, already published into `store`.
    pub warm: WarmResult,
    pub runner: ServiceRunner,
}

use v2ray_rs_process::session::Health;

use crate::config_preview::{ConfigPreviewDialog, ConfigPreviewInput};
use crate::connection::{ConnectionHandle, ConnectionRequest, HealthTiming};
use crate::geodata_service::{GeodataRefreshConfig, GeodataRefreshService};
use crate::logs::{LogsMsg, LogsPage};
use crate::nodes::{NodesMsg, NodesOutput, NodesPage};
use crate::subscriptions::{
    SubscriptionSourceInput, SubscriptionsMsg, SubscriptionsOutput, SubscriptionsPage,
};
use crate::wizard::OnboardingWizard;
use crate::workspace::{SettingsBaseline, WarmResult, WorkspaceStore};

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
    store: WorkspaceStore,
    subscriptions_page: Controller<SubscriptionsPage>,
    nodes_page: Controller<NodesPage>,
    logs_page: Controller<LogsPage>,
    show_wizard: bool,
    settings_load_error: Option<String>,
    wizard: Controller<OnboardingWizard>,
    onboarding_import: Option<AppSettings>,
    onboarding_imported: bool,
    window: adw::ApplicationWindow,
    process_handle: Option<Arc<ConnectionHandle>>,
    tun_lifecycle: crate::connection::TunLifecycle,
    status_label: gtk::Label,
    status_details: gtk::Label,
    toast_overlay: adw::ToastOverlay,
    preferences_dialog: Option<crate::preferences::PreferencesHandle>,
    config_preview: Option<Controller<ConfigPreviewDialog>>,
    current_view: usize,
    geodata_service: Option<GeodataRefreshService>,
    settings_debounce: Option<tokio::task::JoinHandle<()>>,
    regen: RegenScheduler,
    regen_parked: bool,
    connect_flush_in_flight: bool,
    connect_after_flush: Option<DeferredConnect>,
    _signal_sources: Vec<glib::SourceId>,
}

#[cfg(test)]
/// The message a terminal state reconnects with: an anchored session goes
/// back to its own node; a plan without a target replans.
fn reconnect_msg(target: Option<SessionTarget>, origin: ConnectOrigin) -> AppMsg {
    DeferredConnect::for_session(target, origin).into_msg()
}

impl DeferredConnect {
    fn into_msg(self) -> AppMsg {
        match self {
            Self::Plan(origin) => AppMsg::Connect(origin),
            Self::Node(target, origin) => AppMsg::ConnectToNode(target, origin),
        }
    }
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
    ConfigRegenerated(Result<std::path::PathBuf, String>),
    OnboardingComplete(AppSettings, Option<(String, SubscriptionSource)>),
    /// Accepted preferences edit tagged with the dialog identity and its
    /// monotonic revision, so a failed write reconciles only when it is that
    /// dialog's latest accepted edit.
    SettingsChanged(u64, u64, AppSettings, SettingsBaseline),
    /// A queued settings transaction finished. Only a newer submission order
    /// may replace the applied snapshot.
    SettingsCommitted {
        seq: u64,
        dialog: Option<(u64, u64)>,
        result: Result<Arc<AppSettings>, String>,
    },
    /// The connection metadata write finished; its commit carries the latest
    /// committed settings, including any edit queued before it.
    LastSuccessCommitted {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    /// The onboarding save finished; the wizard closes only on success.
    OnboardingCommitted {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    /// The onboarding subscription import settled; a durable import starts the
    /// settings save, and a failure re-enables the wizard.
    OnboardingImportSettled(Result<(), String>),
    /// The corrupt-settings reset finished.
    SettingsReset {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    /// A serialized routing-rules write finished.
    RoutingPersisted {
        seq: u64,
        write: RoutingWrite,
        result: Result<Arc<RoutingRuleSet>, String>,
    },
    /// The writer barrier resolves after disk work, even if an earlier job failed.
    PersistenceFlushed {
        kind: PersistenceKind,
        /// Highest accepted write covered by the barrier.
        awaiting: Option<u64>,
        error: Option<String>,
    },
    ToggleConnection,
    Connect(ConnectOrigin),
    ConnectToNode(ConnectionNodeRef, ConnectOrigin),
    Disconnect,
    CloseRequested,
    TrayReady,
    SessionControl(Box<AppMsg>),
    QuitSignal,
    ActiveNodesChanged(bool),
    ProcessStateConnection(u64, ProcessState, Option<ConnectionMetadata>),
    SessionToast(u64, String),
    ConnectionHealth(u64, Health),
    DnsHealth(u64, bool),
    OpenPreferences(Option<&'static str>),
    ViewGeneratedConfig,
    PreferencesClosed,
    ResetBrokenSettings,
    QuitAfterSettingsError,
    RoutingResetRequested(u64, crate::preferences::RoutingResetReply),
    RoutingChanged(u64, u64, RoutingRuleSet),
    ManualNodesChanged,
    SubscriptionsChanged,
    SubscriptionsPersisted,
    ApplyAndRestart,
    SwitchView(usize),
    ShowToast(String),
    FlushSettings(u64, u64),
    AutoReconnect(u32),
    /// Startup TUN recovery finished; the outcome decides connect gating and notice.
    StartupRecoveryFinished(Result<crate::desktop::tun_recovery::RecoveryOutcome, String>),
    /// Route release finished. A failed release keeps its journal; a foreign
    /// owner keeps Connect gated and names the live instance.
    TunReleased(Result<crate::desktop::tun_recovery::RecoveryOutcome, String>),
    TunGrantRequired(u64),
    /// A manager's cleanup failed: the session holds it parked for a retry,
    /// so rules may remain and no terminal state arrives until then.
    CleanupPending(u64, String),
    /// The anti-DPI engine's exit could be neither observed nor confirmed:
    /// rules may remain, no retry can fix it, and only operator recovery
    /// can. The banner presents the detail without a Retry action.
    CleanupRecoveryRequired(u64, String),
    /// The anti-DPI engine died after readiness: DPI interception is degraded
    /// but the proxy connection stays up. Non-fatal, one notice per
    /// generation.
    EngineDegraded(u64, String),
    /// The user activated the offered retry for a failed cleanup.
    RetryCleanup,
    CleanupBannerAction,
    NodePins(u64, Vec<HostOverride>),
    DownloadGeodata,
    /// A classified connect failure offers a refresh of the subscription that
    /// owns the failed node; the refresh itself stays user-initiated.
    OfferSubscriptionRefresh {
        generation: u64,
        subscription_id: uuid::Uuid,
        message: String,
    },
    /// The user activated the offered refresh action.
    RefreshSubscription(uuid::Uuid),
    /// The user activated the offered operator recovery action.
    ConfirmRecoverTunOperator,
    /// The confirmed dialog handed off: run the elevated recovery helper.
    RecoverTunOperator,
    /// The confirmed operator recovery finished; a foreign owner keeps the
    /// journal and Connect gated.
    TunOperatorRecovered(Result<crate::desktop::tun_recovery::OperatorRecoveryOutcome, String>),
    QualWorkloadTick(
        crate::qual_workload::WorkloadTick,
        Arc<crate::qual_workload::WorkloadDelivery>,
    ),
}

impl App {
    fn show_toast(&self, msg: &str) {
        self.toast_overlay.add_toast(adw::Toast::new(msg));
    }

    /// The dead-end recovery toast carries the operator recovery action: a
    /// plain toast would leave the leaked TUN state unfixable from the app.
    fn show_recovery_toast(&self, message: &str, sender: &ComponentSender<Self>) {
        if let Some(pid) = self.desktop.foreign_tun_owner {
            self.show_toast(&foreign_controller_notice(pid));
            return;
        }
        let toast = adw::Toast::builder()
            .title(message)
            .button_label("Recover TUN routes")
            .build();
        let s = sender.input_sender().clone();
        toast.connect_button_clicked(move |_| {
            s.emit(AppMsg::ConfirmRecoverTunOperator);
        });
        self.toast_overlay.add_toast(toast);
    }

    fn apply_state(&mut self, state: &ProcessState) {
        let transition = self.desktop.project(state);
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
            self.notify_tray_transition(&self.desktop.status_prev, state);
        }
        self.sync_tray_snapshot();
        self.update_status_labels();
    }

    /// The one authoritative tray view, published on every applied state and
    /// cleanup-flag change. The tray converges on this latest snapshot; it
    /// never reads a `StateManager` it does not own.
    fn sync_tray_snapshot(&self) {
        if let Ok(guard) = TRAY_SNAPSHOT_TX.lock()
            && let Some(tx) = guard.as_ref()
        {
            tx.send_replace(self.desktop.tray_snapshot());
        }
    }

    /// Desktop transition notifications are produced here, on the app's
    /// accepted `apply_state` transitions: the tray's snapshot watch
    /// coalesces intermediates by design, so a notification must never
    /// depend on what the tray happens to observe. Only the desktop error
    /// duplicating the pending-cleanup recovery banner is suppressed; the
    /// notification setting stays with the notifier.
    fn notify_tray_transition(&self, from: &ProcessState, to: &ProcessState) {
        if let Ok(guard) = TRAY_HANDLE.lock()
            && let Some(handle) = guard.as_ref()
        {
            handle.notify_state_change(from, to);
        }
    }

    fn update_status_labels(&self) {
        let (primary, details) = status_texts(&StatusView {
            state: &self.desktop.process_state,
            prev_state: &self.desktop.status_prev,
            meta: self.desktop.connection_status.as_ref(),
            health: self.desktop.health.as_ref(),
            dns_failing: self.desktop.dns_failing,
            origin: self.desktop.connection_origin,
            attempt: self.desktop.auto_reconnect_attempts,
        });
        self.status_label.set_text(&primary);
        self.status_details.set_text(&details);
    }

    fn restart_banner_visible(&self) -> bool {
        restart_banner_visible_for_state(self.desktop.restart_required, &self.desktop.process_state)
    }

    /// Stops the running session without touching the health failover, which
    /// relies on its exclusion and budget surviving into the reconnect.
    fn stop_session(&mut self, sender: &ComponentSender<Self>) {
        let marker_present = self.tun_marker_present();
        let effect = self
            .desktop
            .stop_effect(self.process_handle.is_some(), marker_present);
        if stop_cancels_queued_connect(&effect) {
            self.cancel_queued_connect();
        }
        match effect {
            StopEffect::Stop(reason) => {
                self.apply_state(&ProcessState::Stopping);
                if let Err(err) = self.runner.stop(self.desktop.connection_generation, reason) {
                    log::warn!("stop request not delivered: {err:?}");
                }
            }
            StopEffect::Release => {
                self.release_tun_session(sender);
                self.apply_state(&ProcessState::Stopped);
            }
            StopEffect::Idle => self.show_toast("Not connected"),
        }
    }

    fn connect_blocked_by_setup(&self) -> bool {
        setup_blocks_connect(self.show_wizard, self.settings_load_error.as_deref())
    }

    fn cancel_queued_connect(&mut self) {
        cancel_queued_connect_starts(
            &mut self.connect_after_flush,
            &mut self.regen,
            &mut self.desktop,
        );
    }

    fn connect(&mut self, request: DeferredConnect, sender: &ComponentSender<Self>) {
        if self.quit_or_restart_flush_active() || self.connect_blocked_by_setup() {
            return;
        }
        if !self
            .desktop
            .admit_connect(&request, self.process_handle.is_some())
        {
            return;
        }
        if self.connect_flush_in_flight {
            hold_queued_connect(&mut self.connect_after_flush, request);
            return;
        }
        if self.runner.cleanup_blocks_connect() {
            return;
        }
        let Some(request) = self.regen.gate_connect(request) else {
            return;
        };
        self.start_connect_barrier(request, sender);
    }

    fn resume_connect(&mut self, request: DeferredConnect, sender: &ComponentSender<Self>) {
        if self.quit_or_restart_flush_active() || self.connect_blocked_by_setup() {
            return;
        }
        if !self
            .desktop
            .admit_connect(&request, self.process_handle.is_some())
        {
            return;
        }
        if self.runner.cleanup_blocks_connect() {
            return;
        }
        let Some(request) = self.regen.gate_connect(request) else {
            return;
        };
        if self.desktop.has_unflushed_edits() {
            self.start_connect_barrier(request, sender);
            return;
        }
        self.launch_connect(request, sender);
    }

    fn start_connect_barrier(&mut self, request: DeferredConnect, sender: &ComponentSender<Self>) {
        self.connect_flush_in_flight = true;
        self.connect_after_flush = Some(request);
        self.begin_persistence_flush(sender, PersistenceKind::Connect);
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

    fn launch_connect(&mut self, request: DeferredConnect, sender: &ComponentSender<Self>) {
        if self.runner.cleanup_blocks_connect() {
            return;
        }
        let direct = matches!(request, DeferredConnect::Node(..));
        if !self
            .desktop
            .admit_connect(&request, self.process_handle.is_some())
        {
            return;
        }
        if !direct && self.release_before_connect(&request, sender) {
            return;
        }
        let subscriptions = match self.store.load_subscriptions() {
            Ok(subscriptions) => subscriptions,
            Err(err) => {
                self.show_toast(&format!("Failed to load subscriptions: {err}"));
                self.release_parked_tun_if_idle(sender);
                return;
            }
        };
        let manual_nodes = match self.store.load_manual_nodes() {
            Ok(manual_nodes) => manual_nodes,
            Err(err) => {
                self.show_toast(&format!("Failed to load manual nodes: {err}"));
                self.release_parked_tun_if_idle(sender);
                return;
            }
        };
        let (snapshot, _) = self.load_pruned_latency_snapshot(&subscriptions, &manual_nodes);
        let candidates = match self.desktop.prepare_connect(
            &request,
            &subscriptions,
            &manual_nodes,
            snapshot,
            self.process_handle.is_some(),
        ) {
            ConnectPreparation::Start(candidates) => candidates,
            ConnectPreparation::SwitchNode => {
                sender.input(AppMsg::Disconnect);
                return;
            }
            ConnectPreparation::UsePlanner => {
                self.show_toast(
                    "Chosen node is unavailable, reconnecting with the configured strategy",
                );
                self.resume_connect(DeferredConnect::Plan(request.origin()), sender);
                return;
            }
            ConnectPreparation::UnavailableNode => {
                self.show_toast("Node not available or disabled");
                self.release_parked_tun_if_idle(sender);
                return;
            }
            ConnectPreparation::NoEnabledNodes => {
                self.show_toast("No enabled proxy nodes — add a subscription or manual node first");
                self.release_parked_tun_if_idle(sender);
                return;
            }
        };
        if direct && self.release_before_connect(&request, sender) {
            return;
        }
        let started = self
            .start_connection(
                request.origin(),
                direct,
                candidates,
                subscriptions,
                manual_nodes,
                sender,
            )
            .is_ok();
        if !started {
            self.release_parked_tun_if_idle(sender);
        }
        self.desktop.connection_start_result(request, started);
    }

    fn release_before_connect(
        &mut self,
        request: &DeferredConnect,
        sender: &ComponentSender<Self>,
    ) -> bool {
        if !self.parked_tun_idle() {
            return false;
        }
        let journal = if connect_carries_tun(&self.desktop.settings) {
            v2ray_rs_core::persistence::load_tun_session(&self.paths)
        } else {
            None
        };
        if !self.desktop.defer_for_parked_tun(request, journal.as_ref()) {
            return false;
        }
        self.release_tun_session(sender);
        true
    }

    fn schedule_auto_reconnect(&self, timer: ReconnectTimer, sender: &ComponentSender<Self>) {
        log::info!(
            "{}",
            auto_reconnect_line(timer.attempt, MAX_AUTO_RECONNECTS)
        );
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(timer.delay).await;
            s.emit(AppMsg::AutoReconnect(timer.generation));
        });
    }

    fn tun_marker_present(&self) -> bool {
        v2ray_rs_core::persistence::tun_session_pending(&self.paths).unwrap_or_else(|error| {
            log::warn!("inspect TUN recovery journal: {error}");
            true
        })
    }

    /// Iface and backend an operator recovery must clear: the journal records
    /// what leaked; without one the current settings name the target. A live
    /// foreign controller is refused before any elevation.
    fn operator_recovery_target(
        &self,
    ) -> Result<(String, BackendType), crate::desktop::tun_recovery::OperatorRecoveryTargetError>
    {
        crate::desktop::tun_recovery::operator_recovery_target(
            &self.paths,
            &self.desktop.settings.tun.interface_name,
            self.desktop.settings.backend.backend_type,
        )
    }

    /// Releases TUN routes left installed by a session that ended without a
    /// clean stop. Takes the lifecycle lock like the startup pass so it cannot
    /// flush routes from under a connection that is starting.
    fn release_tun_session(&mut self, sender: &ComponentSender<Self>) {
        if !self.desktop.begin_tun_release() {
            return;
        }
        self.sync_tun_probe_gate();
        let paths = self.paths.clone();
        let lifecycle = self.tun_lifecycle.clone();
        let s = sender.input_sender().clone();
        tokio::spawn(async move {
            let _lifecycle = lifecycle.lock().await;
            let outcome = recover_tun_session(&paths, &v2ray_rs_process::helper_path())
                .await
                .map_err(|failure| recovery_failure_toast(&failure));
            s.emit(AppMsg::TunReleased(outcome));
        });
    }

    /// True while leftover fail-closed routes are parked with no live
    /// session: the only state where a declined or aborted connect may
    /// release them.
    fn parked_tun_idle(&self) -> bool {
        parked_tun_release(&self.desktop.process_state, self.tun_marker_present())
    }

    fn release_parked_tun_if_idle(&mut self, sender: &ComponentSender<Self>) {
        if self.parked_tun_idle() {
            self.release_tun_session(sender);
        }
    }

    fn sync_tun_probe_gate(&mut self) {
        let tun_active = tun_active_for(
            &self.desktop.process_state,
            self.desktop.runtime_snapshot.as_ref(),
            self.desktop.tun_release_in_flight || self.desktop.tun_operator_in_flight,
            self.tun_marker_present(),
        );
        self.subscriptions_page
            .emit(SubscriptionsMsg::SetTunActive(tun_active));
    }

    fn park_recovery(&mut self, detail: &str) {
        self.desktop.park_local_cleanup(detail);
        self.present_recovery();
        self.sync_tray_snapshot();
    }

    fn present_recovery(&self) {
        self.window.set_visible(true);
        self.window.present();
    }

    fn quit(&mut self, sender: &ComponentSender<Self>, signal: bool) {
        let request = self.desktop.request_quit(signal);
        if !matches!(request, QuitRequest::Force) {
            self.cancel_queued_connect();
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
        let marker_present = self.tun_marker_present();
        let effect = self
            .desktop
            .finish_quit(self.process_handle.is_some(), marker_present);
        let plan = match effect {
            QuitEffect::PresentRecovery => {
                self.present_recovery();
                return;
            }
            QuitEffect::ReportUnsavedSettings(error) => {
                self.report_unsaved_settings(&error);
                return;
            }
            QuitEffect::ReportUnsavedRouting(error) => {
                self.report_unsaved_routing(&error);
                return;
            }
            QuitEffect::Proceed(plan) => plan,
        };
        log::info!("{}", quit_line(&plan));
        match plan {
            QuitPlan::Stop => {
                if let Err(err) = self
                    .runner
                    .stop(self.desktop.connection_generation, StopReason::AppQuit)
                {
                    log::warn!("stop request not delivered: {err:?}");
                    self.park_recovery(&tr(
                        "the session task has exited; the stop request could not be delivered",
                    ));
                    self.show_toast(&tr("Quit failed: the connection could not be stopped"));
                }
            }
            QuitPlan::AwaitStopped => {}
            QuitPlan::Release => self.release_tun_session(sender),
            QuitPlan::Exit => {
                if let Some(service) = self.geodata_service.take() {
                    tokio::spawn(service.shutdown());
                }
                self.window.destroy();
            }
        }
    }

    fn apply_recovery_continuation(
        &mut self,
        continuation: RecoveryContinuation,
        sender: &ComponentSender<Self>,
    ) {
        match continuation {
            RecoveryContinuation::Await => {}
            RecoveryContinuation::PresentRecovery => self.present_recovery(),
            RecoveryContinuation::FinishQuit => {
                let decision = self.desktop.resume_flush(PersistenceKind::Quit, None);
                self.run_persistence_decision(sender, decision);
            }
            RecoveryContinuation::Replay(connect) => sender.input(connect.into_msg()),
        }
    }

    fn apply_cleanup_failure(&mut self, generation: u64, message: String, recovery_required: bool) {
        if self
            .desktop
            .accept_cleanup_failure(generation, &message, recovery_required)
        {
            if self.desktop.pending_exit {
                self.present_recovery();
            }
            self.apply_state(&ProcessState::Error(message));
        }
    }

    fn take_pending_settings(&mut self) -> Option<PendingSettings> {
        if let Some(id) = self.settings_debounce.take() {
            id.abort();
        }
        self.desktop.pending_settings.take()
    }

    /// The rules the store last published. Used to settle the editor after a
    /// rejected write, so a draft is never shown as persisted.
    fn last_committed_routing(&self) -> RoutingRuleSet {
        self.store
            .routing_rules_snapshot()
            .map(|rules| (*rules).clone())
            .unwrap_or_default()
    }

    fn settle_routing_editor(&self, rules: &RoutingRuleSet) {
        if let Some(prefs) = &self.preferences_dialog {
            prefs.apply_committed_routing(rules);
        }
    }

    /// Applies one durably committed routing set to everything that depends
    /// on it. Called only from a write receipt or a reset that already
    /// persisted, never on submission.
    fn apply_routing_commit(&mut self, rules: &RoutingRuleSet, sender: &ComponentSender<Self>) {
        self.settle_routing_editor(rules);
        let subscriptions = self
            .store
            .subscriptions_snapshot()
            .map(|subscriptions| (*subscriptions).clone())
            .unwrap_or_default();
        if let Some(service) = &self.geodata_service {
            service.update(GeodataRefreshConfig::from_settings(
                &self.paths,
                &self.desktop.settings,
                rules,
                &subscriptions,
                crate::geodata_service::backend_available(&self.desktop.settings),
            ));
        }
        self.desktop.restart_required = self.check_restart_required();
        if self.process_handle.is_none() && !self.desktop.pending_exit {
            self.regenerate_config_disconnected(sender);
        }
    }

    /// Enqueues the pending settings edit followed by a barrier, then resumes
    /// `kind` after the writer resolves both. The GTK loop stays free while
    /// the disk operation runs.
    fn begin_persistence_flush(&mut self, sender: &ComponentSender<Self>, kind: PersistenceKind) {
        if let Some(pending) = self.take_pending_settings() {
            self.commit_settings(pending, sender);
        }
        // A routing draft staged behind an in-flight write would otherwise be
        // enqueued after this barrier and lost with the window. Queue it now,
        // in submission order, so the barrier covers it.
        if let Some(rules) = self.desktop.pending_routing.take() {
            self.enqueue_routing_save(rules, sender);
        }
        let awaiting = self.desktop.begin_workspace_barrier(kind);
        let barrier = self.store.enqueue_barrier();
        let s = sender.input_sender().clone();
        self.runtime.spawn(async move {
            let error = match barrier.await {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(err.to_string()),
                Err(_) => Some("workspace writer stopped".to_string()),
            };
            s.emit(AppMsg::PersistenceFlushed {
                kind,
                awaiting,
                error,
            });
        });
    }

    /// Reports an accepted settings edit that could not be persisted and keeps
    /// the interactive window in front of the user.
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
                    self.resume_connect(request, sender);
                }
            }
            FlushDecision::Unsaved {
                workspace,
                settings,
                routing,
            } => {
                self.connect_flush_in_flight = false;
                self.cancel_queued_connect();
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
                    self.show_toast(&format!(
                        "Failed to save routing rules: {error}. Your edits were not saved"
                    ));
                    self.window.set_visible(true);
                    self.window.present();
                }
            }
            FlushDecision::FlushAgain => {
                self.connect_flush_in_flight = false;
                self.cancel_queued_connect();
                self.begin_persistence_flush(sender, PersistenceKind::Quit);
            }
            FlushDecision::Quit => {
                self.connect_flush_in_flight = false;
                self.cancel_queued_connect();
                self.finish_quit(sender);
            }
            FlushDecision::Restart => {
                self.connect_flush_in_flight = false;
                self.cancel_queued_connect();
                sender.input(AppMsg::Disconnect);
            }
        }
    }

    fn reconcile_rejected_edit(&self, dialog: Option<(u64, u64)>) {
        if let Some(revision) = self.desktop.rejected_edit_revision(dialog)
            && let Some(prefs) = &self.preferences_dialog
        {
            // The writer may already have published a newer snapshot whose
            // receipt is still queued in the GTK event loop.
            let current = self.store.settings_snapshot().ok();
            prefs.reconcile_settings_if_current(
                current.as_deref().unwrap_or(&self.desktop.settings),
                revision,
            );
        }
    }

    fn commit_onboarding_settings(
        &mut self,
        settings: AppSettings,
        sender: &ComponentSender<Self>,
    ) {
        let seq = self.desktop.begin_settings_write();
        let receipt = self.store.enqueue_save_settings(settings);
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
        let receipt = self
            .store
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
                dialog: Some((pending.dialog_id, pending.revision)),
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

    fn sync_settings_dependents(&mut self) {
        update_tray_notification_setting(self.desktop.settings.notifications_enabled);
        if let Some(service) = &self.geodata_service {
            service.update(GeodataRefreshConfig::from_settings(
                &self.paths,
                &self.desktop.settings,
                &self.store.load_routing_rules().unwrap_or_default(),
                &self.store.load_subscriptions().unwrap_or_default(),
                crate::geodata_service::backend_available(&self.desktop.settings),
            ));
        }
        self.subscriptions_page
            .emit(SubscriptionsMsg::SyncSettings {
                auto_update_enabled: self.desktop.settings.auto_update_subscriptions,
                auto_update_interval_secs: self.desktop.settings.subscription_update_interval_secs,
                backend_type: self.desktop.settings.backend.backend_type,
                binary_path: self.desktop.settings.backend.binary_path.clone(),
                real_delay_settings: self.desktop.settings.real_delay.clone(),
            });
        self.desktop.restart_required = self.check_restart_required();
    }

    fn enqueue_routing_save(&mut self, draft: RoutingDraft, sender: &ComponentSender<Self>) {
        let receipt = self.store.enqueue_save_routing_rules(draft.rules);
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
            let result = Self::routing_write_result(receipt).await;
            s.emit(AppMsg::RoutingPersisted { seq, write, result });
        });
    }

    pub(crate) async fn routing_write_result(
        receipt: crate::workspace::PersistenceReceipt<Arc<RoutingRuleSet>>,
    ) -> Result<Arc<RoutingRuleSet>, String> {
        match receipt.await {
            Ok(Ok(rules)) => Ok(rules),
            Ok(Err(err)) => Err(err.to_string()),
            Err(_) => Err("workspace writer stopped".to_string()),
        }
    }

    fn acknowledge_routing_draft(&self, dialog_id: u64, revision: u64) -> bool {
        self.desktop.preferences_dialog_id == dialog_id
            && self
                .preferences_dialog
                .as_ref()
                .is_some_and(|prefs| prefs.acknowledge_routing_edit(revision))
    }

    fn load_latency_snapshot_or_default(&self) -> LatencySnapshot {
        match self.store.load_latency_snapshot() {
            Ok(snapshot) => snapshot,
            Err(err) => {
                log::warn!("load latency snapshot: {err}");
                LatencySnapshot::default()
            }
        }
    }

    fn handle_manual_node_changed(&mut self, sender: &ComponentSender<Self>) {
        if runtime_process_active(&self.desktop.process_state) {
            self.desktop.restart_required = self.check_restart_required();
        } else {
            self.regenerate_config_disconnected(sender);
        }
    }

    fn handle_subscription_changed(&mut self, sender: &ComponentSender<Self>) {
        let subscriptions = match self.store.load_subscriptions() {
            Ok(s) => s,
            Err(err) => {
                log::warn!("load subscriptions: {err}");
                self.desktop.has_active_nodes = false;
                return;
            }
        };
        let manual_nodes = self.store.load_manual_nodes_or_default();

        self.desktop.has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);

        if let Some(service) = &self.geodata_service {
            service.update(GeodataRefreshConfig::from_settings(
                &self.paths,
                &self.desktop.settings,
                &self.store.load_routing_rules().unwrap_or_default(),
                &subscriptions,
                crate::geodata_service::backend_available(&self.desktop.settings),
            ));
        }

        if runtime_process_active(&self.desktop.process_state) {
            self.desktop.restart_required =
                self.check_restart_required_with(&subscriptions, &manual_nodes);
        } else {
            self.regenerate_config_with(&subscriptions, &manual_nodes, sender);
        }
    }

    fn check_restart_required(&self) -> bool {
        let subscriptions = match self.store.load_subscriptions() {
            Ok(s) => s,
            Err(_) => return false,
        };
        let manual_nodes = self.store.load_manual_nodes_or_default();
        self.check_restart_required_with(&subscriptions, &manual_nodes)
    }

    fn check_restart_required_with(
        &self,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
    ) -> bool {
        if !runtime_process_active(&self.desktop.process_state) {
            return false;
        }
        let Some(snapshot) = &self.desktop.runtime_snapshot else {
            return false;
        };

        let current_rules = match self.store.load_routing_rules() {
            Ok(rules) => rules,
            Err(_) => return false,
        };

        snapshot.diverges_from(
            &self.desktop.settings,
            &current_rules,
            manual_nodes,
            subscriptions,
        )
    }

    fn refresh_has_active_nodes(&mut self) {
        let subscriptions = match self.store.load_subscriptions() {
            Ok(subscriptions) => subscriptions,
            Err(err) => {
                log::warn!("load subscriptions for active state: {err}");
                self.desktop.has_active_nodes = false;
                return;
            }
        };
        let manual_nodes = match self.store.load_manual_nodes() {
            Ok(manual_nodes) => manual_nodes,
            Err(err) => {
                log::warn!("load manual nodes for active state: {err}");
                self.desktop.has_active_nodes =
                    subscriptions.iter().any(Subscription::has_enabled_nodes);
                return;
            }
        };
        self.desktop.has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);
    }

    fn regenerate_config_disconnected(&mut self, sender: &ComponentSender<Self>) {
        let subscriptions = match self.store.load_subscriptions() {
            Ok(s) => s,
            Err(err) => {
                self.show_toast(&format!("Failed to load subscriptions: {err}"));
                return;
            }
        };
        let manual_nodes = self.store.load_manual_nodes_or_default();
        self.regenerate_config_with(&subscriptions, &manual_nodes, sender);
    }

    fn regenerate_config_with(
        &mut self,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
        sender: &ComponentSender<Self>,
    ) {
        if self.process_handle.is_some() {
            // The launch file belongs to the live session until its backend exits.
            self.regen_parked = true;
            return;
        }
        let planner = ConnectionPlanner::new(
            self.desktop.settings.auto_resolve_strategy,
            self.desktop.settings.last_success.clone(),
            self.load_latency_snapshot_or_default(),
        )
        .with_real_delay_for_lowest_latency(
            self.desktop.settings.real_delay.use_for_lowest_latency,
        );
        let Some(candidate) = planner.runtime_candidate(subscriptions, manual_nodes) else {
            log::debug!("No enabled nodes, skipping config regeneration");
            return;
        };

        let rules = match regeneration_rules(&self.store) {
            Ok(rules) => rules,
            Err(message) => {
                log::error!("{message}");
                self.show_toast(&message);
                return;
            }
        };
        let enabled_rules: Vec<_> = rules.enabled_rules().cloned().collect();
        let (mut effective_rules, effective_settings) = resolve_effective_config(
            &candidate.node_ref,
            subscriptions,
            &enabled_rules,
            &self.desktop.settings,
        );
        let mut nodes = vec![candidate.node.clone()];
        nodes.extend(v2ray_rs_core::resolve::resolve_via_nodes(
            &mut effective_rules,
            subscriptions,
            manual_nodes,
        ));

        let tun_enabled = self.desktop.settings.backend.backend_type == BackendType::SingBox
            && effective_settings.tun.enabled;
        let tun_iface = effective_settings.tun.interface_name.clone();
        if !self.regen.request() {
            log::debug!("config regeneration already in flight, coalescing request");
            return;
        }

        let settings = self.desktop.settings.clone();
        let paths = self.paths.clone();
        let nodes = nodes.clone();
        let rules = effective_rules.clone();
        let effective_settings = effective_settings.clone();
        let s = sender.input_sender().clone();
        tokio::spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let connected: Vec<ipnet::IpNet> = if tun_enabled {
                    v2ray_rs_process::connected_subnets(&tun_iface)
                        .map_err(|err| format!("Collect connected subnets: {err}"))?
                } else {
                    Vec::new()
                };
                ConfigWriter::new(&settings, &paths)
                    .write_config(
                        &ResolvedNodeSet::from_nodes(&nodes).map_err(|err| err.to_string())?,
                        &rules,
                        &effective_settings,
                        &connected,
                    )
                    .map_err(|err| err.to_string())
            })
            .await
            .unwrap_or_else(|err| Err(format!("regeneration task failed: {err}")));
            s.emit(AppMsg::ConfigRegenerated(outcome));
        });
    }

    fn load_pruned_latency_snapshot(
        &self,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
    ) -> (LatencySnapshot, bool) {
        let known = v2ray_rs_core::resolve::all_node_refs(subscriptions, manual_nodes);
        pruned_latency_snapshot(&self.store, &known)
    }

    fn start_connection(
        &mut self,
        origin: ConnectOrigin,
        direct: bool,
        candidates: Vec<ConnectionCandidate>,
        subscriptions: Vec<Subscription>,
        manual_nodes: Vec<ManualNode>,
        sender: &ComponentSender<Self>,
    ) -> Result<(), String> {
        let rules = match self.store.load_routing_rules() {
            Ok(rules) => rules,
            Err(err) => {
                self.show_toast(&format!("Failed to load routing rules: {err}"));
                return Err(err.to_string());
            }
        };

        let host_has_ipv6 = v2ray_rs_process::host_has_ipv6();
        let binary_path = match check_connect_prerequisites(&ConnectPreflight {
            settings: &self.desktop.settings,
            rules: &rules,
            subscriptions: &subscriptions,
            candidates: &candidates,
            host_has_ipv6,
            paths: &self.paths,
        }) {
            Ok(binary_path) => binary_path,
            Err(failure) => match failure {
                PreflightFailure::BackendMissing => {
                    if let Some(p) = &self.desktop.settings.backend.binary_path {
                        self.show_toast(&format!(
                            "Backend binary not found at {} — check Preferences",
                            p.display()
                        ));
                        return Err("backend binary missing".into());
                    }
                    self.show_toast("No backend binary configured — check Preferences");
                    return Err("no backend binary configured".into());
                }
                PreflightFailure::TunIpv6Unavailable => {
                    self.show_toast(TUN_IPV6_DISABLED);
                    return Err(TUN_IPV6_DISABLED.into());
                }
                PreflightFailure::GeodataMissing => {
                    let toast = adw::Toast::builder()
                        .title("GeoIP/GeoSite rules need geodata that has not been downloaded")
                        .button_label("Download geodata")
                        .build();
                    let s = sender.input_sender().clone();
                    toast.connect_button_clicked(move |_| s.emit(AppMsg::DownloadGeodata));
                    self.toast_overlay.add_toast(toast);
                    return Err("geodata not downloaded".into());
                }
            },
        };

        if let Some(warning) = crate::connection::v2ray_tun_warning(&self.desktop.settings) {
            self.show_toast(&warning);
        }
        let enabled_rules: Vec<_> = rules.enabled_rules().cloned().collect();

        log::info!(
            "{}",
            connect_line(
                origin,
                direct,
                self.desktop.settings.auto_resolve_strategy,
                candidates.len(),
                candidates
                    .iter()
                    .any(|c| uses_imported_profile(&c.node_ref, &subscriptions)),
            )
        );

        let connection_subscriptions = subscriptions.clone();
        let connection_manual_nodes = manual_nodes.clone();
        let generation = self.desktop.begin_session();

        self.desktop.runtime_snapshot = Some(RuntimeConfigSnapshot {
            backend_type: self.desktop.settings.backend.backend_type,
            binary_path: self.desktop.settings.backend.binary_path.clone(),
            config_output_dir: self.desktop.settings.backend.config_output_dir.clone(),
            socks_port: self.desktop.settings.socks_port,
            http_port: self.desktop.settings.http_port,
            listen_address: self.desktop.settings.listen_address.clone(),
            dns: self.desktop.settings.dns.clone(),
            routing: rules,
            manual_nodes,
            subscriptions,
            auto_resolve_strategy: self.desktop.settings.auto_resolve_strategy,
            use_real_delay_for_lowest_latency: self
                .desktop
                .settings
                .real_delay
                .use_for_lowest_latency,
            tun: self.desktop.settings.tun.clone(),
            antidpi: self.desktop.settings.antidpi.clone(),
            idle_timeout_secs: self.desktop.settings.idle_timeout_secs,
            ws_heartbeat_secs: self.desktop.settings.ws_heartbeat_secs,
            tcp_keepalive_secs: self.desktop.settings.tcp_keepalive_secs,
            logging: self.desktop.settings.logging,
            timestamp: chrono::Utc::now().timestamp(),
        });

        let writer = ConfigWriter::new(&self.desktop.settings, &self.paths);
        let pid_path = self.paths.pid_file_path();
        let geodata_dir = self.paths.geodata_dir();

        self.desktop.connection_origin = origin;
        self.apply_state(&ProcessState::Starting);
        // A fresh connect replacing a live session is not a crash respawn.
        if matches!(self.desktop.status_prev, ProcessState::Running) {
            self.desktop.status_prev = ProcessState::Stopped;
            self.update_status_labels();
        }
        self.logs_page.emit(LogsMsg::SetRunning(true));

        let settings = self.desktop.settings.clone();
        let handle = crate::connection::spawn(
            &self.runtime,
            &self.runner,
            ConnectionRequest {
                binary_path,
                candidates,
                writer,
                paths: self.paths.clone(),
                pid_path,
                geodata_dir,
                settings,
                enabled_rules,
                subscriptions: connection_subscriptions,
                manual_nodes: connection_manual_nodes,
                lifecycle: self.tun_lifecycle.clone(),
                generation,
                host_has_ipv6,
                health_timing: HealthTiming::default(),
                health_prober: Some(Arc::new(v2ray_rs_subscription::HttpHealthProber::new())),
                last_good_pins: self.desktop.last_good_pins.clone(),
            },
            sender.input_sender().clone(),
            self.logs_page.sender().clone(),
        );
        self.process_handle = Some(handle);
        Ok(())
    }
}

/// Prunes the cached snapshot against `known`, enqueueing the write only when
/// something was dropped. The caller keeps the local copy so a stale or failed
/// write never blocks connecting; the receipt reports the failure.
fn pruned_latency_snapshot(
    store: &WorkspaceStore,
    known: &std::collections::HashSet<ConnectionNodeRef>,
) -> (LatencySnapshot, bool) {
    let cached = store.load_latency_snapshot().unwrap_or_default();
    let mut pruned = cached.clone();
    let before = pruned.len();
    pruned.retain_known(known);
    if pruned.len() == before {
        return (cached, false);
    }
    let guard = known.clone();
    let receipt = store.enqueue_update_latency_snapshot(move |snapshot| {
        snapshot.retain_known(&guard);
    });
    glib::spawn_future_local(async move {
        match receipt.await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => log::warn!("failed to persist pruned latency snapshot: {err}"),
            Err(_) => log::warn!("failed to persist pruned latency snapshot: writer stopped"),
        }
    });
    (pruned, true)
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
                gtk::Box {
                    #[local_ref]
                    toast_overlay -> adw::ToastOverlay {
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
                                        model.desktop.tun_operator_in_flight,
                                        model.desktop.foreign_tun_owner.is_some(),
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
                                        connect_clicked => AppMsg::SwitchView(0),
                                    },

                                    gtk::ToggleButton {
                                        set_label: &tr("Nodes"),
                                        #[watch]
                                        set_active: model.current_view == 1,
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
                            set_sensitive: model.desktop.button_sensitive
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
            store,
            warm,
            runner,
        } = init;
        let input = sender.input_sender().clone();
        runner.set_tray_waker(move || input.emit(AppMsg::TrayReady));

        let WarmResult {
            settings,
            subscriptions,
            manual_nodes,
            routing_rules,
            presets,
            latency,
        } = warm;
        let (settings, settings_load_error) = match settings {
            Ok(settings) => ((*settings).clone(), None),
            Err(err) => {
                log::error!("load settings: {err}");
                (AppSettings::default(), Some(err.to_string()))
            }
        };
        let subscriptions = match subscriptions {
            Ok(subscriptions) => (*subscriptions).clone(),
            Err(err) => {
                log::warn!("load subscriptions for init: {err}");
                Vec::new()
            }
        };
        let manual_nodes = match manual_nodes {
            Ok(nodes) => (*nodes).clone(),
            Err(err) => {
                log::warn!("load manual nodes for init: {err}");
                Vec::new()
            }
        };
        let routing_rules = match routing_rules {
            Ok(rules) => (*rules).clone(),
            Err(err) => {
                log::warn!("load routing rules for init: {err}");
                RoutingRuleSet::default()
            }
        };
        if let Err(err) = presets {
            log::warn!("load presets for init: {err}");
        }
        if let Err(err) = latency {
            log::warn!("load latency snapshot for init: {err}");
        }
        let mut desktop = Desktop::new(settings);
        desktop.startup_recovery_pending = true;
        // Off the GTK thread: orphan reaping can wait ~1.5s on a stubborn
        // process and TUN recovery up to HELPER_TIMEOUT. Recovery flushes the
        // tunnel routing table wholesale, so it takes the lifecycle lock: an
        // early Connect must queue behind it rather than have its fresh rules
        // flushed out from under it.
        let tun_lifecycle: crate::connection::TunLifecycle = Default::default();
        {
            let bg_paths = paths.clone();
            let skip_orphans = settings_load_error.is_some();
            let lifecycle = tun_lifecycle.clone();
            let s = sender.input_sender().clone();
            tokio::spawn(async move {
                let _lifecycle = lifecycle.lock().await;
                let orphan_paths = bg_paths.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if !skip_orphans {
                        record_unclean_previous_run(&orphan_paths);
                    }
                })
                .await;
                let outcome = recover_tun_session(&bg_paths, &v2ray_rs_process::helper_path())
                    .await
                    .map_err(|failure| recovery_failure_toast(&failure));
                s.emit(AppMsg::StartupRecoveryFinished(outcome));
            });
        }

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

        let show_wizard = settings_load_error.is_none() && !desktop.settings.onboarding_complete;

        let subscriptions_page = SubscriptionsPage::builder()
            .launch((store.clone(), desktop.settings.clone()))
            .forward(sender.input_sender(), |msg| match msg {
                SubscriptionsOutput::ActiveNodesChanged(has) => AppMsg::ActiveNodesChanged(has),
                SubscriptionsOutput::SubscriptionsChanged => AppMsg::SubscriptionsChanged,
                SubscriptionsOutput::SubscriptionsPersisted => AppMsg::SubscriptionsPersisted,
                SubscriptionsOutput::ConnectNode(sub_id, node_id) => AppMsg::ConnectToNode(
                    ConnectionNodeRef::Subscription {
                        subscription_id: sub_id,
                        node_id,
                    },
                    ConnectOrigin::User,
                ),
                SubscriptionsOutput::Notice(message) => AppMsg::ShowToast(message),
                SubscriptionsOutput::OnboardingImportSettled(result) => {
                    AppMsg::OnboardingImportSettled(result)
                }
            });

        let nodes_page = NodesPage::builder()
            .launch((store.clone(), desktop.settings.clone()))
            .forward(sender.input_sender(), |msg| match msg {
                NodesOutput::ActiveNodesChanged(has) => AppMsg::ActiveNodesChanged(has),
                NodesOutput::NodesChanged => AppMsg::ManualNodesChanged,
                NodesOutput::ConnectNode(node_id) => AppMsg::ConnectToNode(
                    ConnectionNodeRef::Manual { node_id },
                    ConnectOrigin::User,
                ),
                NodesOutput::Notice(message) => AppMsg::ShowToast(message),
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

        desktop.has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);
        let (geodata_toasts, mut geodata_toast_rx) =
            tokio::sync::mpsc::unbounded_channel::<String>();
        let geodata_service = GeodataRefreshService::spawn(
            GeodataRefreshConfig::from_settings(
                &paths,
                &desktop.settings,
                &routing_rules,
                &subscriptions,
                crate::geodata_service::backend_available(&desktop.settings),
            ),
            geodata_toasts,
        );
        let geodata_toast_forwarder = sender.clone();
        tokio::spawn(async move {
            while let Some(toast) = geodata_toast_rx.recv().await {
                geodata_toast_forwarder.input(AppMsg::ShowToast(toast));
            }
        });

        let runtime = tokio::runtime::Handle::current();
        if crate::qual_workload::is_enabled(paths.profile()) {
            let keys = crate::qual_workload::collect_keys(&subscriptions);
            let stats = crate::qual_workload::WorkloadStats::from_env();
            let s = sender.input_sender().clone();
            crate::qual_workload::spawn(&runtime, keys, stats, move |tick, stats| {
                let delivery = crate::qual_workload::WorkloadDelivery::new(stats);
                let sent = s.send(AppMsg::QualWorkloadTick(tick, delivery)).is_ok();
                if !sent {
                    log::warn!("qualification workload stopped: application channel closed");
                }
                sent
            });
        }

        let model = App {
            desktop,
            runtime,
            runner,
            paths,
            store,
            subscriptions_page,
            nodes_page,
            logs_page,
            show_wizard,
            settings_load_error,
            wizard,
            onboarding_import: None,
            onboarding_imported: false,
            window: root.clone(),
            process_handle: None,
            tun_lifecycle,
            status_label: status_label.clone(),
            status_details: status_details.clone(),
            toast_overlay: toast_overlay.clone(),
            preferences_dialog: None,
            config_preview: None,
            current_view: 0,
            geodata_service: Some(geodata_service),
            settings_debounce: None,
            regen: RegenScheduler::default(),
            regen_parked: false,
            connect_flush_in_flight: false,
            connect_after_flush: None,
            _signal_sources: signal_sources,
        };

        let toast_overlay = &model.toast_overlay;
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

        let prefs_action = gtk::gio::SimpleAction::new("preferences", None);
        {
            let s = sender.input_sender().clone();
            prefs_action.connect_activate(move |_, _| {
                s.emit(AppMsg::OpenPreferences(None));
            });
        }
        root.add_action(&prefs_action);
        relm4::main_application().set_accels_for_action("win.preferences", &["<Primary>comma"]);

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
        self.runner.suspend_early_stop();
        self.handle_input(msg, sender);
        let (may_stop, cleanup_blocked, shutting_down) = self.desktop.runner_gate();
        self.runner
            .set_controller_gate(may_stop, cleanup_blocked, shutting_down);
    }
}

impl App {
    fn handle_input(&mut self, msg: AppMsg, sender: ComponentSender<Self>) {
        match msg {
            AppMsg::SessionControl(event) => {
                self.runner.ack_control();
                self.handle_input(*event, sender);
            }
            AppMsg::TrayReady => match self.runner.take_tray_input() {
                Some(TrayInput::ShowWindow) => self.window.present(),
                Some(TrayInput::Quit) => self.quit(&sender, false),
                Some(TrayInput::Connect) => {
                    self.connect(DeferredConnect::Plan(ConnectOrigin::User), &sender)
                }
                Some(TrayInput::Disconnect(generation))
                    if generation
                        .map_or(self.process_handle.is_none(), |id| self.desktop.accepts(id)) =>
                {
                    self.cancel_queued_connect();
                    if self.desktop.stop_requested() {
                        self.stop_session(&sender);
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
                if let Some(id) = self.settings_debounce.take() {
                    id.abort();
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
                            if self.process_handle.is_none() && !self.desktop.pending_exit {
                                self.regenerate_config_disconnected(&sender);
                            }
                        }
                    }
                    Err(err) => {
                        if self.desktop.note_settings_failed(seq, &err) {
                            log::error!("save settings: {err}");
                            if !self.desktop.flush_will_report_failure(seq) {
                                self.show_toast(&format!("Failed to save settings: {err}"));
                            }
                            self.reconcile_rejected_edit(dialog);
                        }
                    }
                }
                let decision = self.desktop.resume_deferred_flush();
                self.run_persistence_decision(&sender, decision);
            }
            AppMsg::LastSuccessCommitted { seq, result } => {
                self.desktop.finish_settings_write(seq);
                match result {
                    Ok(settings) => {
                        if self.desktop.adopt_history(seq, &settings) {
                            self.sync_settings_dependents();
                        }
                    }
                    Err(err) => log::error!("save settings: {err}"),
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
                    } => (self.acknowledge_routing_draft(dialog_id, revision), false),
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
                            let committed = self.store.routing_rules_snapshot().unwrap_or(rules);
                            self.apply_routing_commit(&committed, &sender);
                        }
                        Err(err) => {
                            log::error!("save routing rules: {err}");
                            if !reported_locally && !self.desktop.flush_will_report_failure(seq) {
                                self.show_toast(&format!("Failed to save routing rules: {err}"));
                            }
                            let committed = self.last_committed_routing();
                            self.settle_routing_editor(&committed);
                        }
                    }
                } else if acknowledged {
                    let committed = self.last_committed_routing();
                    self.settle_routing_editor(&committed);
                }
                if let Some(next) = self.desktop.take_ready_routing() {
                    self.enqueue_routing_save(next, &sender);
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
                if let Some(draft) = self.desktop.pending_routing.take() {
                    self.enqueue_routing_save(draft, &sender);
                }
                let receipt = self.store.enqueue_reset_routing_rules();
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
            AppMsg::ActiveNodesChanged(_has) => {
                self.refresh_has_active_nodes();
            }
            AppMsg::ShowToast(message) => {
                self.show_toast(&message);
            }
            AppMsg::SessionToast(generation, message) => {
                if self.desktop.accepts(generation) {
                    self.show_toast(&message);
                }
            }
            AppMsg::OfferSubscriptionRefresh {
                generation,
                subscription_id,
                message,
            } => {
                if !self.desktop.accepts(generation) {
                    return;
                }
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
            AppMsg::RefreshSubscription(subscription_id) => {
                self.subscriptions_page
                    .emit(SubscriptionsMsg::UpdateSubscription(subscription_id));
            }
            AppMsg::ConfirmRecoverTunOperator => {
                if let Some(pid) = self.desktop.foreign_tun_owner {
                    self.desktop.confirm_foreign_owner(pid);
                    self.sync_tray_snapshot();
                    self.show_toast(&foreign_controller_notice(pid));
                    return;
                }
                if self.desktop.tun_release_in_flight
                    || self.desktop.tun_operator_in_flight
                    || self.process_handle.is_some()
                {
                    self.show_toast("Stop the connection before recovering TUN routes");
                    return;
                }
                match self.operator_recovery_target() {
                    Ok((iface, _)) => show_recover_tun_dialog(&self.window, &iface, &sender),
                    Err(OperatorRecoveryTargetError::ForeignControllerAlive { pid }) => {
                        self.desktop.confirm_foreign_owner(pid);
                        self.sync_tray_snapshot();
                        self.show_toast(&foreign_controller_notice(pid));
                    }
                    Err(OperatorRecoveryTargetError::InvalidInterface { iface }) => {
                        self.show_toast(&format!(
                            "refusing operator recovery for invalid interface {iface}"
                        ));
                    }
                }
            }
            AppMsg::RecoverTunOperator => {
                if let Some(pid) = self.desktop.foreign_tun_owner {
                    self.desktop.confirm_foreign_owner(pid);
                    self.sync_tray_snapshot();
                    self.show_toast(&foreign_controller_notice(pid));
                    return;
                }
                if self.desktop.tun_release_in_flight
                    || self.desktop.tun_operator_in_flight
                    || self.process_handle.is_some()
                {
                    self.show_toast("Stop the connection before recovering TUN routes");
                    return;
                }
                if !self.desktop.begin_tun_operator_recovery() {
                    return;
                }
                let fallback_iface = self.desktop.settings.tun.interface_name.clone();
                let fallback_backend = self.desktop.settings.backend.backend_type;
                self.sync_tun_probe_gate();
                let paths = self.paths.clone();
                let lifecycle = self.tun_lifecycle.clone();
                let s = sender.input_sender().clone();
                tokio::spawn(async move {
                    // Operator recovery flushes routing state wholesale, so it
                    // serializes behind any session lifecycle like the startup
                    // recovery pass does.
                    let _lifecycle = lifecycle.lock().await;
                    let result =
                        match operator_recovery_target(&paths, &fallback_iface, fallback_backend) {
                            Ok((iface, backend)) => {
                                let run = v2ray_rs_process::operator_recover(
                                    &v2ray_rs_process::helper_path(),
                                    &iface,
                                    backend,
                                )
                                .await;
                                finish_operator_recovery(&paths, &iface, run)
                                    .map(|()| OperatorRecoveryOutcome::Recovered)
                            }
                            Err(OperatorRecoveryTargetError::ForeignControllerAlive { pid }) => {
                                Ok(OperatorRecoveryOutcome::ForeignControllerAlive { pid })
                            }
                            Err(OperatorRecoveryTargetError::InvalidInterface { iface }) => Err(
                                format!("refusing operator recovery for invalid interface {iface}"),
                            ),
                        };
                    s.emit(AppMsg::TunOperatorRecovered(result));
                });
            }
            AppMsg::TunOperatorRecovered(result) => {
                let (continuation, notice) = complete_operator_recovery(&mut self.desktop, result);
                match notice {
                    OperatorRecoveryNotice::Recovered => {
                        self.show_toast("TUN routes recovered");
                    }
                    OperatorRecoveryNotice::ForeignOwner(pid) => {
                        self.show_toast(&foreign_controller_notice(pid));
                    }
                    OperatorRecoveryNotice::Failed(error) => {
                        self.show_toast(&error);
                    }
                }
                self.sync_tun_probe_gate();
                self.sync_tray_snapshot();
                self.apply_recovery_continuation(continuation, &sender);
            }
            AppMsg::DownloadGeodata => {
                let paths = self.paths.clone();
                let backend = self.desktop.settings.backend.backend_type;
                let s = sender.input_sender().clone();
                tokio::spawn(async move {
                    let message = match tokio::task::spawn_blocking(move || {
                        crate::geodata_service::update_geodata(&paths, backend)
                    })
                    .await
                    {
                        Ok(Ok(())) => "Geodata updated successfully".to_string(),
                        Ok(Err(err)) => err,
                        Err(err) => format!("Geodata download task failed: {err}"),
                    };
                    s.emit(AppMsg::ShowToast(message));
                });
            }
            AppMsg::ToggleConnection => match self.desktop.toggle_effect() {
                Some(ToggleEffect::Connect) => sender.input(AppMsg::Connect(ConnectOrigin::User)),
                Some(ToggleEffect::Disconnect) => sender.input(AppMsg::Disconnect),
                None => {}
            },
            AppMsg::Connect(origin) => self.connect(DeferredConnect::Plan(origin), &sender),
            AppMsg::ConnectToNode(node, origin) => {
                self.connect(DeferredConnect::Node(node, origin), &sender);
            }
            AppMsg::Disconnect => {
                self.cancel_queued_connect();
                if self.desktop.stop_requested() {
                    self.stop_session(&sender);
                }
            }
            AppMsg::ProcessStateConnection(generation, state, connection) => {
                let Some(change) = self.desktop.session_state(generation, &state, connection)
                else {
                    return;
                };
                let was_stopping = change.was_stopping;
                let stopped = change.stopped;
                if stopped {
                    self.process_handle = None;
                    if std::mem::take(&mut self.regen_parked) {
                        self.regenerate_config_disconnected(&sender);
                    }
                    self.logs_page.emit(LogsMsg::SetRunning(false));
                    // Retire the TUN journal only on a clean stop, and only
                    // when it holds no kernel state. On Error the routes stay
                    // installed as a kill switch while a retry follows; the
                    // release pass clears it on give-up. A journal left by a
                    // failed recovery keeps its file here: it is the only
                    // evidence of leaked kernel state, and deleting it would
                    // permanently block later TUN starts.
                    if matches!(state, ProcessState::Stopped) {
                        let _ = retire_stopped_tun_journal(&self.paths);
                    }
                }
                if let Some(meta) = change.last_success {
                    // Computed from the latest committed value inside the
                    // transaction, so a concurrent user edit queued before
                    // this write is never clobbered.
                    let seq = self.desktop.begin_settings_write();
                    let receipt = self.store.enqueue_update_settings(move |settings| {
                        *settings = last_success_settings(settings, &meta);
                    });
                    let s = sender.input_sender().clone();
                    self.runtime.spawn(async move {
                        let result = match receipt.await {
                            Ok(Ok(((), settings))) => Ok(settings),
                            Ok(Err(err)) => Err(err.to_string()),
                            Err(_) => Err("workspace writer stopped".to_string()),
                        };
                        s.emit(AppMsg::LastSuccessCommitted { seq, result });
                    });
                }
                let grant_action = change.grant;
                self.apply_state(&state);
                if let (Some(ToastAction::GrantTun), ProcessState::Error(msg)) =
                    (grant_action, &state)
                {
                    let toast = adw::Toast::builder()
                        .title(format!("Error: {msg}"))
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
                if stopped && self.desktop.pending_exit {
                    let continuation = self.desktop.after_session_terminal();
                    self.apply_recovery_continuation(continuation, &sender);
                    return;
                }
                let continuation = self.desktop.session_continuation(&state, was_stopping);
                if continuation.regenerate {
                    self.regenerate_config_disconnected(&sender);
                }
                match continuation.follow_up {
                    Some(SessionFollowUp::Connect(request)) => sender.input(request.into_msg()),
                    Some(SessionFollowUp::Retry(timer)) => {
                        self.schedule_auto_reconnect(timer, &sender)
                    }
                    Some(SessionFollowUp::ReleaseParkedTun) if self.tun_marker_present() => {
                        self.release_tun_session(&sender);
                    }
                    _ => {}
                }
            }
            AppMsg::AutoReconnect(generation) => {
                if let Some(request) = self
                    .desktop
                    .reconnect_timer_fired(generation, self.process_handle.is_some())
                {
                    self.connect(request, &sender);
                }
            }
            AppMsg::StartupRecoveryFinished(outcome) => {
                let (continuation, notice) = complete_startup_recovery(&mut self.desktop, outcome);
                match notice {
                    StartupRecoveryNotice::ForeignOwner(pid) => {
                        self.show_toast(&foreign_controller_notice(pid));
                    }
                    StartupRecoveryNotice::Failed(message) => {
                        self.present_recovery();
                        self.show_recovery_toast(&message, &sender);
                    }
                    StartupRecoveryNotice::None => {}
                }
                self.sync_tun_probe_gate();
                self.sync_tray_snapshot();
                self.apply_recovery_continuation(continuation, &sender);
            }
            AppMsg::TunReleased(result) => {
                let recovered = match result {
                    Ok(RecoveryOutcome::Clean | RecoveryOutcome::Recovered) => {
                        self.desktop.foreign_tun_owner = None;
                        true
                    }
                    Ok(RecoveryOutcome::ForeignControllerAlive { pid }) => {
                        self.desktop.confirm_foreign_owner(pid);
                        self.show_toast(&foreign_controller_notice(pid));
                        false
                    }
                    Err(message) => {
                        self.desktop.park_recovery(&message);
                        self.present_recovery();
                        self.show_recovery_toast(&message, &sender);
                        false
                    }
                };
                let continuation = self
                    .desktop
                    .recovery_finished(RecoveryKind::Release, recovered);
                self.sync_tun_probe_gate();
                self.sync_tray_snapshot();
                self.apply_recovery_continuation(continuation, &sender);
            }
            AppMsg::TunGrantRequired(generation) => self.desktop.arm_grant(generation),
            AppMsg::CleanupPending(generation, message) => {
                self.apply_cleanup_failure(generation, message, false);
            }
            AppMsg::CleanupRecoveryRequired(generation, message) => {
                self.apply_cleanup_failure(generation, message, true);
            }
            AppMsg::CleanupBannerAction => {
                if self.desktop.cleanup_recovery {
                    sender.input(AppMsg::ConfirmRecoverTunOperator);
                } else {
                    sender.input(AppMsg::RetryCleanup);
                }
            }
            AppMsg::RetryCleanup => {
                if !self
                    .desktop
                    .request_cleanup_retry(self.process_handle.is_some())
                {
                    return;
                }
                if let Err(err) = self
                    .runner
                    .retry_cleanup(self.desktop.connection_generation)
                {
                    log::warn!("cleanup retry stop not delivered: {err:?}");
                    self.park_recovery(&tr(
                        "the session task has exited; the cleanup retry could not be delivered",
                    ));
                }
            }
            AppMsg::EngineDegraded(generation, detail) => {
                if self.desktop.accept_degradation(generation) {
                    self.show_toast(&degraded_notice(&detail));
                }
            }
            AppMsg::NodePins(generation, pins) => self.desktop.node_pins(generation, pins),
            AppMsg::ConnectionHealth(generation, health) => {
                let Some(effect) =
                    self.desktop
                        .observe_health(generation, health, self.process_handle.is_some())
                else {
                    return;
                };
                if let Some(reason) = effect.announce {
                    self.show_toast(&format!("Proxy not responding: {reason}"));
                    if self.desktop.settings.notifications_enabled {
                        notify_tray("Proxy not responding", &reason);
                    }
                }
                self.update_status_labels();
                if effect.failover {
                    let name = self
                        .desktop
                        .connection_status
                        .as_ref()
                        .map_or("unknown", |meta| meta.node_name.as_str());
                    log::info!(
                        "{}",
                        health_failover_line(
                            name,
                            self.desktop.health_failover.count,
                            MAX_AUTO_RECONNECTS
                        )
                    );
                    self.stop_session(&sender);
                }
            }
            AppMsg::DnsHealth(generation, failing) => {
                if self.desktop.observe_dns(generation, failing) {
                    self.update_status_labels();
                }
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
            AppMsg::QuitSignal => {
                self.quit(&sender, true);
            }
            AppMsg::OpenPreferences(page) => {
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
                    &self.store,
                    &settings,
                    move |revision, new_settings, baseline| {
                        s.emit(AppMsg::SettingsChanged(
                            dialog_id,
                            revision,
                            new_settings,
                            baseline,
                        ));
                    },
                    move |revision, rules| {
                        s1.emit(AppMsg::RoutingChanged(dialog_id, revision, rules));
                    },
                    move || {
                        let (reply, receipt) = tokio::sync::oneshot::channel();
                        s2.emit(AppMsg::RoutingResetRequested(dialog_id, reply));
                        receipt
                    },
                    move |msg| {
                        toast_overlay.add_toast(adw::Toast::new(msg));
                    },
                );
                if let Some(name) = page {
                    prefs.dialog.set_visible_page_name(name);
                }
                {
                    let s = sender.input_sender().clone();
                    prefs.dialog.connect_closed(move |_| {
                        s.emit(AppMsg::PreferencesClosed);
                    });
                }
                self.preferences_dialog = Some(prefs);
            }
            AppMsg::PreferencesClosed => {
                self.flush_pending_settings(&sender);
                self.preferences_dialog = None;
            }
            AppMsg::ViewGeneratedConfig => {
                let backend = self.desktop.settings.backend.backend_type;
                let writer = ConfigWriter::new(&self.desktop.settings, &self.paths);
                let path = writer.output_path(backend);
                if let Some(dialog) = &self.config_preview {
                    dialog.emit(ConfigPreviewInput::SetPath(path));
                    dialog.widget().present(Some(&self.window));
                    return;
                }

                let window = self.window.clone();
                let dialog = ConfigPreviewDialog::builder().launch(path).detach();
                dialog.widget().present(Some(&window));
                self.config_preview = Some(dialog);
            }
            AppMsg::ResetBrokenSettings => {
                let seq = self.desktop.begin_settings_write();
                let receipt = self.store.enqueue_reset_settings();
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
            AppMsg::QuitAfterSettingsError => {
                self.quit(&sender, false);
            }
            AppMsg::RoutingChanged(dialog_id, revision, rules) => {
                let draft = RoutingDraft {
                    dialog_id,
                    revision,
                    rules,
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
                    RoutingEdit::Deferred => {}
                    RoutingEdit::Save(draft) => self.enqueue_routing_save(draft, &sender),
                }
            }
            AppMsg::ManualNodesChanged => {
                self.refresh_has_active_nodes();
                self.handle_manual_node_changed(&sender);
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.refresh_nodes();
                }
            }
            AppMsg::SubscriptionsChanged => {
                self.handle_subscription_changed(&sender);
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.refresh_nodes();
                }
            }
            AppMsg::SubscriptionsPersisted => {
                if let Some(prefs) = &self.preferences_dialog {
                    prefs.refresh_nodes();
                }
            }
            AppMsg::ConfigRegenerated(result) => {
                let rerun = self.regen.completed();
                match result {
                    Ok(path) => log::info!("Regenerated config at {path:?}"),
                    Err(err) => {
                        log::error!("Failed to regenerate config: {err}");
                        self.show_toast(&format!("Failed to regenerate config: {err}"));
                    }
                }
                if rerun {
                    self.regenerate_config_disconnected(&sender);
                }
                if let Some(request) = self.regen.take_deferred_connect() {
                    self.connect(request, &sender);
                }
            }
            AppMsg::ApplyAndRestart => {
                if !self.desktop.can_restart() {
                    return;
                }
                // Disconnect only after every earlier write and the pending
                // settings edit are durable; a failed save keeps the window
                // and the live session.
                self.begin_persistence_flush(&sender, PersistenceKind::Restart);
            }
            AppMsg::SwitchView(view_index) => {
                self.current_view = view_index;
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
    origin: ConnectOrigin,
    attempt: u32,
}

/// Health only colours a `Running` session; any other state reads as before
/// even if a stale report is still around.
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
            let primary = match (view.prev_state, view.origin, view.attempt) {
                (ProcessState::Running, _, _) => tr("Restarting after crash"),
                (_, ConnectOrigin::AutoReconnect, n) if n > 0 => {
                    format!("{} ({n}/{MAX_AUTO_RECONNECTS})", tr("Reconnecting"))
                }
                _ => tr("Connecting…"),
            };
            (primary, tr("Resolving nodes"))
        }
        (ProcessState::Stopping, _) => (tr("Disconnecting…"), tr("Stopping backend")),
        (ProcessState::Error(msg), _) => (tr("Error"), msg.clone()),
        _ => (tr("Disconnected"), tr("No active connection")),
    }
}

/// The cleanup banner's title. A retryable failure keeps the canonical
/// warning with its Retry action; a non-retryable recovery names the manual
/// action and appends the reason, because no retry will ever explain it.
fn cleanup_banner_button_label(
    cleanup_recovery: bool,
    retry_in_flight: bool,
    operator_in_flight: bool,
    foreign_owner: bool,
) -> Option<String> {
    if foreign_owner || retry_in_flight || operator_in_flight {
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

/// What the startup recovery handler must surface after resolving the outcome.
enum StartupRecoveryNotice {
    None,
    ForeignOwner(u32),
    Failed(String),
}

/// What the operator recovery handler must surface after resolving the outcome.
enum OperatorRecoveryNotice {
    Recovered,
    ForeignOwner(u32),
    Failed(String),
}

/// Resolves operator TUN recovery through the shared desktop transition so a
/// foreign owner is recorded and the latest failure is parked before its toast.
fn complete_operator_recovery(
    desktop: &mut Desktop,
    result: Result<OperatorRecoveryOutcome, String>,
) -> (RecoveryContinuation, OperatorRecoveryNotice) {
    let (recovered, notice) = match result {
        Ok(OperatorRecoveryOutcome::Recovered) => {
            desktop.foreign_tun_owner = None;
            (true, OperatorRecoveryNotice::Recovered)
        }
        Ok(OperatorRecoveryOutcome::ForeignControllerAlive { pid }) => {
            desktop.confirm_foreign_owner(pid);
            (false, OperatorRecoveryNotice::ForeignOwner(pid))
        }
        Err(error) => {
            desktop.park_recovery(&error);
            (false, OperatorRecoveryNotice::Failed(error))
        }
    };
    let continuation = desktop.recovery_finished(RecoveryKind::Operator, recovered);
    (continuation, notice)
}

/// Resolves startup TUN recovery through the shared desktop transition so the
/// gate clears, a foreign owner stays recorded, and failures park recovery.
fn complete_startup_recovery(
    desktop: &mut Desktop,
    outcome: Result<RecoveryOutcome, String>,
) -> (RecoveryContinuation, StartupRecoveryNotice) {
    let (recovered, notice) = match outcome {
        Ok(RecoveryOutcome::Clean | RecoveryOutcome::Recovered) => {
            desktop.foreign_tun_owner = None;
            (true, StartupRecoveryNotice::None)
        }
        Ok(RecoveryOutcome::ForeignControllerAlive { pid }) => {
            desktop.confirm_foreign_owner(pid);
            (false, StartupRecoveryNotice::ForeignOwner(pid))
        }
        Err(message) => {
            desktop.park_recovery(&message);
            (false, StartupRecoveryNotice::Failed(message))
        }
    };
    let continuation = desktop.recovery_finished(RecoveryKind::Startup, recovered);
    (continuation, notice)
}

/// The one degraded notice, with the engine's failure detail substituted into
/// the translated template.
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

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use crate::workspace::keep_last_success;
    use v2ray_rs_core::instance::{InstanceError, InstanceLock};
    use v2ray_rs_core::models::{
        AntiDpiConfig, AutoResolveStrategy, BackendType, DnsConfig, DnsRuleMatch, ProxyNode,
        RoutingRule, RuleMatch, SubscriptionNode, TransportSettings, TunConfig, VlessConfig,
    };
    use v2ray_rs_core::{models::LastSuccessMetadata, resolve::resolve_candidate};

    #[test]
    fn restart_banner_only_visible_while_runtime_is_active() {
        assert!(restart_banner_visible_for_state(
            true,
            &ProcessState::Starting
        ));
        assert!(restart_banner_visible_for_state(
            true,
            &ProcessState::Running
        ));
        assert!(!restart_banner_visible_for_state(
            true,
            &ProcessState::Stopping
        ));
        assert!(!restart_banner_visible_for_state(
            true,
            &ProcessState::Stopped
        ));
        assert!(!restart_banner_visible_for_state(
            false,
            &ProcessState::Running
        ));
    }

    #[test]
    fn toggle_is_actionable_disconnect_while_starting() {
        assert_eq!(connect_toggle(&ProcessState::Starting), (true, true));
        assert_eq!(connect_toggle(&ProcessState::Running), (true, true));
        assert_eq!(connect_toggle(&ProcessState::Stopped), (false, true));
        assert_eq!(
            connect_toggle(&ProcessState::Error("boom".into())),
            (false, true)
        );
    }

    #[test]
    fn toggle_disabled_while_stopping() {
        let (_, sensitive) = connect_toggle(&ProcessState::Stopping);
        assert!(!sensitive);
    }

    #[test]
    fn cleanup_error_toast_suppressed_only_for_the_pending_failure() {
        assert!(cleanup_error_toast_suppressed(
            true,
            Some("rules remain installed"),
            "rules remain installed"
        ));
        assert!(!cleanup_error_toast_suppressed(
            true,
            Some("rules remain installed"),
            "backend died"
        ));
        assert!(!cleanup_error_toast_suppressed(
            false,
            Some("rules remain installed"),
            "rules remain installed"
        ));
        assert!(!cleanup_error_toast_suppressed(
            true,
            None,
            "rules remain installed"
        ));
    }

    #[test]
    fn recovery_banner_names_the_manual_action_and_its_reason() {
        assert_eq!(
            cleanup_banner_title(false, Some("rules may remain installed")),
            tr("Cleanup failed; session rules may remain installed")
        );
        assert_eq!(
            cleanup_banner_title(true, Some("engine exit could not be verified")),
            format!(
                "{}: engine exit could not be verified",
                tr("Manual recovery required")
            )
        );
        assert_eq!(
            cleanup_banner_title(true, Some("   ")),
            tr("Manual recovery required")
        );
        assert_eq!(
            cleanup_banner_title(true, None),
            tr("Manual recovery required")
        );
    }

    #[test]
    fn cleanup_banner_button_label_tracks_recovery_and_inflight_state() {
        assert_eq!(
            cleanup_banner_button_label(false, false, false, false),
            Some(tr("Retry cleanup"))
        );
        assert_eq!(
            cleanup_banner_button_label(true, false, false, false),
            Some(tr("Operator recovery"))
        );
        assert_eq!(cleanup_banner_button_label(false, true, false, false), None);
        assert_eq!(cleanup_banner_button_label(true, false, true, false), None);
        assert_eq!(cleanup_banner_button_label(true, false, false, true), None);
    }

    #[test]
    fn degraded_notice_substitutes_the_detail_into_the_template() {
        let notice = degraded_notice("helper exited with status 9");
        assert!(notice.contains("helper exited with status 9"));
        assert!(!notice.contains("{detail}"));
    }

    #[test]
    fn transition_notifications_follow_accepted_states_not_snapshots() {
        // A real accepted transition announces.
        assert!(transition_notification_allowed(
            &ProcessState::Starting,
            &ProcessState::Running,
            false
        ));
        // An unchanged state never re-announces, however often it is
        // re-applied.
        assert!(!transition_notification_allowed(
            &ProcessState::Running,
            &ProcessState::Running,
            false
        ));
    }

    #[test]
    fn only_the_cleanup_duplicate_error_is_suppressed() {
        assert!(
            !transition_notification_allowed(
                &ProcessState::Stopping,
                &ProcessState::Error("cleanup failed".into()),
                true
            ),
            "the desktop error duplicating the recovery banner is suppressed"
        );
        assert!(
            transition_notification_allowed(
                &ProcessState::Stopping,
                &ProcessState::Error("boom".into()),
                false
            ),
            "an ordinary error notification is preserved"
        );
    }

    fn snapshot(backend: BackendType, tun_enabled: bool) -> RuntimeConfigSnapshot {
        RuntimeConfigSnapshot {
            backend_type: backend,
            binary_path: None,
            config_output_dir: None,
            socks_port: 1080,
            http_port: 1081,
            listen_address: "127.0.0.1".into(),
            dns: DnsConfig::default(),
            routing: RoutingRuleSet::default(),
            manual_nodes: Vec::new(),
            subscriptions: Vec::new(),
            auto_resolve_strategy: AutoResolveStrategy::default(),
            use_real_delay_for_lowest_latency: false,
            tun: TunConfig {
                enabled: tun_enabled,
                ..TunConfig::default()
            },
            antidpi: AntiDpiConfig::default(),
            idle_timeout_secs: 300,
            ws_heartbeat_secs: 30,
            tcp_keepalive_secs: 30,
            logging: Default::default(),
            timestamp: 0,
        }
    }

    #[test]
    fn tun_active_follows_launched_snapshot() {
        let states = [
            ProcessState::Starting,
            ProcessState::Running,
            ProcessState::Stopping,
        ];
        for state in &states {
            assert!(tun_active_for(
                state,
                Some(&snapshot(BackendType::Xray, true)),
                false,
                false
            ));
            assert!(!tun_active_for(
                state,
                Some(&snapshot(BackendType::Xray, false)),
                false,
                false
            ));
            assert!(!tun_active_for(
                state,
                Some(&snapshot(BackendType::V2ray, true)),
                false,
                false
            ));
            assert!(!tun_active_for(state, None, false, false));
        }
    }

    #[test]
    fn tun_active_covers_release_in_flight_and_parked_journal() {
        let tun_snap = snapshot(BackendType::Xray, true);
        let states = [
            ProcessState::Starting,
            ProcessState::Running,
            ProcessState::Stopping,
            ProcessState::Stopped,
            ProcessState::Error("boom".into()),
        ];
        // A release in flight suppresses probes in every phase.
        for state in &states {
            assert!(tun_active_for(state, Some(&tun_snap), true, false));
            assert!(tun_active_for(state, None, true, false));
        }
        // The marker exists exactly while the journal may hold installed
        // routes, so it gates every state: fail-closed parking in `Error`, a
        // failed release that keeps the journal in `Stopped`, and startup
        // recovery.
        for state in &states {
            assert!(tun_active_for(state, Some(&tun_snap), false, true));
            assert!(tun_active_for(state, None, false, true));
        }
        // Without a marker a plain Error does not own routing.
        assert!(!tun_active_for(
            &ProcessState::Error("boom".into()),
            Some(&tun_snap),
            false,
            false
        ));
        // A clean stop retires the journal; Stopped without it is un-gated.
        assert!(!tun_active_for(
            &ProcessState::Stopped,
            Some(&tun_snap),
            false,
            false
        ));
    }

    #[test]
    fn parked_tun_release_only_from_terminal_idle_states() {
        assert!(parked_tun_release(
            &ProcessState::Error("boom".into()),
            true
        ));
        assert!(parked_tun_release(&ProcessState::Stopped, true));
        assert!(!parked_tun_release(
            &ProcessState::Error("boom".into()),
            false
        ));
        assert!(!parked_tun_release(&ProcessState::Stopped, false));
        for state in [
            ProcessState::Starting,
            ProcessState::Running,
            ProcessState::Stopping,
        ] {
            assert!(!parked_tun_release(&state, true));
        }
    }

    #[test]
    fn parked_tun_conflicts_only_on_backend_or_interface_change() {
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;
        settings.backend.backend_type = BackendType::Xray;
        settings.tun.interface_name = "utun".into();
        let journal = |backend: BackendType, iface: &str| v2ray_rs_core::persistence::TunSession {
            backend,
            iface: iface.to_owned(),
            ownership: None,
        };

        // Same backend and interface reuses the parked session.
        assert!(!parked_tun_conflicts(
            &settings,
            Some(&journal(BackendType::Xray, "utun"))
        ));
        // A different backend or interface cannot reuse it.
        assert!(parked_tun_conflicts(
            &settings,
            Some(&journal(BackendType::SingBox, "utun"))
        ));
        assert!(parked_tun_conflicts(
            &settings,
            Some(&journal(BackendType::Xray, "utun9"))
        ));
        // No journal means nothing is parked to conflict with.
        assert!(!parked_tun_conflicts(&settings, None));
    }

    #[test]
    fn connect_carries_tun_follows_backend_support() {
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;
        settings.backend.backend_type = BackendType::Xray;
        assert!(connect_carries_tun(&settings));
        settings.backend.backend_type = BackendType::SingBox;
        assert!(connect_carries_tun(&settings));
        settings.backend.backend_type = BackendType::V2ray;
        assert!(!connect_carries_tun(&settings));
        settings.backend.backend_type = BackendType::Xray;
        settings.tun.enabled = false;
        assert!(!connect_carries_tun(&settings));
    }

    #[test]
    fn reconnect_pending_consumed_on_stop_or_error() {
        assert!(reconnect_after_stop(&ProcessState::Stopped, true));
        assert!(reconnect_after_stop(
            &ProcessState::Error("boom".into()),
            true
        ));
        assert!(!reconnect_after_stop(&ProcessState::Stopped, false));
        assert!(!reconnect_after_stop(&ProcessState::Running, true));
        assert!(!reconnect_after_stop(&ProcessState::Stopping, true));
    }

    #[test]
    fn stop_reason_for_maps_every_input() {
        use StopReason::*;
        let cases = [
            ((false, false, false, false), UserStop),
            ((false, false, false, true), NodeSwitch),
            ((false, false, true, false), ApplyRestart),
            ((false, false, true, true), ApplyRestart),
            ((false, true, true, false), HealthFailover),
            ((false, true, true, true), HealthFailover),
            ((true, false, false, false), AppQuit),
            ((true, true, true, true), AppQuit),
        ];
        for ((exit, failover, reconnect, direct), expected) in cases {
            assert_eq!(
                stop_reason_for(exit, failover, reconnect, direct),
                expected,
                "exit={exit} failover={failover} reconnect={reconnect} direct={direct}"
            );
        }
    }

    fn session_target_node() -> ConnectionNodeRef {
        ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::nil(),
        }
    }

    #[test]
    fn direct_session_establishment_follows_origin() {
        assert!(!direct_session(session_target_node(), ConnectOrigin::User).established);
        assert!(direct_session(session_target_node(), ConnectOrigin::AutoReconnect).established);
        let session = direct_session(session_target_node(), ConnectOrigin::User);
        assert_eq!(session.node, session_target_node());
    }

    #[test]
    fn running_establishes_the_session_target() {
        let node = session_target_node();
        let target = direct_session(node, ConnectOrigin::User);

        assert_eq!(
            session_target_after_running(Some(target)),
            Some(SessionTarget {
                node,
                established: true
            })
        );
        assert_eq!(session_target_after_running(None), None);
    }

    #[test]
    fn user_disconnect_clears_target_and_restart_keeps_it() {
        let target = direct_session(session_target_node(), ConnectOrigin::User);

        assert_eq!(session_target_after_stop(Some(target), true), Some(target));
        assert_eq!(session_target_after_stop(Some(target), false), None);
        assert_eq!(session_target_after_stop(None, true), None);
    }

    #[test]
    fn error_retry_suppressed_for_unestablished_direct_target() {
        let unestablished = direct_session(session_target_node(), ConnectOrigin::User);
        let established = SessionTarget {
            node: session_target_node(),
            established: true,
        };

        assert!(!retry_after_error(
            Some(unestablished),
            false,
            MAX_AUTO_RECONNECTS
        ));
        assert!(retry_after_error(
            Some(established),
            false,
            MAX_AUTO_RECONNECTS
        ));
        assert!(!retry_after_error(
            Some(established),
            true,
            MAX_AUTO_RECONNECTS
        ));
        assert!(!retry_after_error(Some(established), false, 0));
        assert!(retry_after_error(None, false, MAX_AUTO_RECONNECTS));
        assert!(!retry_after_error(None, true, 0));
    }

    #[test]
    fn error_without_pending_target_replays_nothing() {
        let mut pending = None;

        let replay =
            consume_terminal_direct_state(&ProcessState::Error("boom".into()), &mut pending);

        assert!(replay.is_none());
        assert!(pending.is_none());
    }

    #[test]
    fn error_replays_pending_direct_target_before_any_other_reconnect() {
        let target = session_target_node();
        let mut pending = Some(target);

        let replay =
            consume_terminal_direct_state(&ProcessState::Error("boom".into()), &mut pending);

        assert_eq!(replay, Some(target));
        assert!(pending.is_none());
    }

    #[test]
    fn stopped_without_pending_target_replays_nothing() {
        let mut pending = None;

        let replay = consume_terminal_direct_state(&ProcessState::Stopped, &mut pending);

        assert!(replay.is_none());
        assert!(pending.is_none());
    }

    #[test]
    fn stopped_replays_pending_direct_target_before_any_other_reconnect() {
        let target = session_target_node();
        let mut pending = Some(target);

        let replay = consume_terminal_direct_state(&ProcessState::Stopped, &mut pending);

        assert_eq!(replay, Some(target));
        assert!(pending.is_none());
    }

    #[test]
    fn resolve_candidate_disabled_subscription_with_enabled_node_is_unavailable() {
        let mut subscription = Subscription::new_from_url("DisabledSub", "https://example.com");
        subscription.enabled = false;
        let node_id = uuid::Uuid::new_v4();
        subscription.nodes = vec![SubscriptionNode::with_id(
            node_id,
            ProxyNode::Vless(VlessConfig {
                address: "a.example.com".into(),
                port: 443,
                uuid: "test-uuid".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: Some("A".into()),
            }),
            true,
        )];
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: subscription.id,
            node_id,
        };

        assert!(
            resolve_candidate(node_ref, &[subscription], &[], &LatencySnapshot::default())
                .is_none(),
            "a disabled subscription must make even an enabled node unavailable for direct connect"
        );
    }

    #[test]
    fn active_nodes_include_manual_nodes_and_subscriptions() {
        let mut subscription = Subscription::new_from_url("Test", "https://example.com");
        subscription.enabled = true;
        subscription.nodes.clear();

        let manual_nodes = vec![ManualNode::with_id(
            uuid::Uuid::nil(),
            ProxyNode::Vless(VlessConfig {
                address: "manual.example.com".into(),
                port: 443,
                uuid: "manual-uuid".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: Some("Manual".into()),
            }),
            true,
        )];

        assert!(active_nodes_available(&[subscription], &manual_nodes));
    }

    #[test]
    fn quit_while_stopping_waits_for_stopped() {
        assert_eq!(
            quit_plan(false, &ProcessState::Stopping, false),
            QuitPlan::AwaitStopped
        );
        assert_eq!(
            quit_plan(false, &ProcessState::Stopping, true),
            QuitPlan::AwaitStopped
        );
        assert_eq!(
            quit_plan(true, &ProcessState::Stopping, false),
            QuitPlan::AwaitStopped
        );
        assert_eq!(
            quit_plan(true, &ProcessState::Stopping, true),
            QuitPlan::AwaitStopped
        );
    }

    #[test]
    fn quit_with_handle_stops_first() {
        assert_eq!(
            quit_plan(true, &ProcessState::Running, true),
            QuitPlan::Stop
        );
        assert_eq!(
            quit_plan(true, &ProcessState::Starting, false),
            QuitPlan::Stop
        );
    }

    #[test]
    fn quit_with_leftover_marker_releases_first() {
        assert_eq!(
            quit_plan(false, &ProcessState::Error("boom".into()), true),
            QuitPlan::Release
        );
        assert_eq!(
            quit_plan(false, &ProcessState::Stopped, true),
            QuitPlan::Release
        );
    }

    #[test]
    fn only_repeated_quit_signal_forces_exit() {
        for (pending_exit, signal, expected) in [
            (true, true, true),
            (true, false, false),
            (false, true, false),
            (false, false, false),
        ] {
            assert_eq!(
                force_exit(pending_exit, signal),
                expected,
                "pending_exit={pending_exit} signal={signal}"
            );
        }
    }

    #[test]
    fn stale_pid_file_records_unclean_previous_run() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();
        let config = tmp.path().join("config.json");
        let pid = std::process::id();
        PidFile::new(paths.pid_file_path())
            .write(pid, std::path::Path::new("/bin/sh"), &config)
            .unwrap();

        assert!(!record_unclean_previous_run(&paths));

        let log = std::fs::read_to_string(paths.logs_dir().join("backend.log")).unwrap();
        assert!(
            log.contains(&format!(
                "unclean previous run left backend pid={pid} killed=false"
            )),
            "{log}"
        );
        assert_eq!(log.matches("unclean previous run").count(), 1);
        assert!(!paths.pid_file_path().exists());
    }

    #[test]
    fn no_pid_file_records_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();

        assert!(!record_unclean_previous_run(&paths));

        assert!(!paths.logs_dir().join("backend.log").exists());
    }

    #[test]
    fn quit_idle_exits() {
        assert_eq!(
            quit_plan(false, &ProcessState::Stopped, false),
            QuitPlan::Exit
        );
        assert_eq!(
            quit_plan(false, &ProcessState::Error("boom".into()), false),
            QuitPlan::Exit
        );
    }

    #[test]
    fn auto_reconnect_exhausted_after_three_attempts() {
        let mut attempts = 0;
        while auto_reconnect_allowed(false, attempts) {
            attempts += 1;
        }
        assert_eq!(attempts, 3);
        assert!(!auto_reconnect_allowed(false, MAX_AUTO_RECONNECTS));
    }

    #[test]
    fn decision_lines_carry_key_value_fields() {
        use ConnectOrigin::*;
        let cases = [
            (
                connect_line(User, false, AutoResolveStrategy::ListOrder, 3, false),
                "connect origin=user strategy=list-order candidates=3 profile_override=false",
            ),
            (
                connect_line(User, true, AutoResolveStrategy::LowestLatency, 1, true),
                "connect origin=node strategy=lowest-latency candidates=1 profile_override=true",
            ),
            (
                connect_line(AutoReconnect, false, AutoResolveStrategy::Random, 2, false),
                "connect origin=auto-reconnect strategy=random candidates=2 profile_override=false",
            ),
            (
                connect_line(Restart, true, AutoResolveStrategy::LastSuccessful, 1, false),
                "connect origin=restart strategy=last-successful candidates=1 profile_override=false",
            ),
            (
                auto_reconnect_line(1, MAX_AUTO_RECONNECTS),
                "auto-reconnect scheduled attempt=1/3 delay=5s",
            ),
            (
                auto_reconnect_exhausted_line(),
                "auto-reconnect exhausted max=3",
            ),
            (
                health_failover_line("Frankfurt", 2, MAX_AUTO_RECONNECTS),
                "health failover node=Frankfurt count=2/3",
            ),
            (quit_line(&QuitPlan::Stop), "quit requested plan=stop"),
            (
                quit_line(&QuitPlan::AwaitStopped),
                "quit requested plan=await-stopped",
            ),
            (quit_line(&QuitPlan::Release), "quit requested plan=release"),
            (quit_line(&QuitPlan::Exit), "quit requested plan=exit"),
        ];
        for (line, want) in cases {
            assert_eq!(line, want);
        }
    }

    #[test]
    fn auto_reconnect_suppressed_on_exit() {
        assert!(!auto_reconnect_allowed(true, 0));
    }

    #[test]
    fn user_connect_cancels_pending_auto_reconnect() {
        assert!(cancels_auto_reconnect(ConnectOrigin::User));
    }

    #[test]
    fn auto_reconnect_connect_keeps_budget() {
        assert!(!cancels_auto_reconnect(ConnectOrigin::AutoReconnect));
    }

    #[test]
    fn restart_origin_cancels_like_user() {
        assert!(cancels_auto_reconnect(ConnectOrigin::Restart));
        assert!(!direct_session(session_target_node(), ConnectOrigin::Restart).established);
    }

    #[test]
    fn deferred_connect_replays_the_requested_action() {
        assert!(matches!(
            DeferredConnect::Plan(ConnectOrigin::User).into_msg(),
            AppMsg::Connect(ConnectOrigin::User)
        ));
        let target = session_target_node();
        assert!(matches!(
            DeferredConnect::Node(target, ConnectOrigin::Restart).into_msg(),
            AppMsg::ConnectToNode(node, ConnectOrigin::Restart) if node == target
        ));
    }

    #[test]
    fn reconnect_msg_targets_the_chosen_node_when_set() {
        let target = direct_session(session_target_node(), ConnectOrigin::User);

        assert!(matches!(
            reconnect_msg(Some(target), ConnectOrigin::Restart),
            AppMsg::ConnectToNode(node, ConnectOrigin::Restart) if node == session_target_node()
        ));
        assert!(matches!(
            reconnect_msg(Some(target), ConnectOrigin::AutoReconnect),
            AppMsg::ConnectToNode(node, ConnectOrigin::AutoReconnect)
                if node == session_target_node()
        ));
    }

    #[test]
    fn reconnect_msg_without_target_replans() {
        assert!(matches!(
            reconnect_msg(None, ConnectOrigin::Restart),
            AppMsg::Connect(ConnectOrigin::Restart)
        ));
        assert!(matches!(
            reconnect_msg(None, ConnectOrigin::AutoReconnect),
            AppMsg::Connect(ConnectOrigin::AutoReconnect)
        ));
    }

    #[test]
    fn planner_fallback_skips_user_clicks() {
        assert!(!falls_back_to_planner(ConnectOrigin::User));
        assert!(falls_back_to_planner(ConnectOrigin::Restart));
        assert!(falls_back_to_planner(ConnectOrigin::AutoReconnect));
    }

    #[test]
    fn engine_degraded_notice_fires_only_once_per_live_running_generation() {
        assert!(engine_degraded_notice_fires(
            None,
            7,
            7,
            &ProcessState::Running
        ));
        assert!(!engine_degraded_notice_fires(
            Some(7),
            7,
            7,
            &ProcessState::Running
        ));
        // A queued notice must not claim the proxy stays up after Disconnect
        // or during teardown.
        assert!(!engine_degraded_notice_fires(
            None,
            7,
            7,
            &ProcessState::Stopping
        ));
        assert!(!engine_degraded_notice_fires(
            None,
            7,
            7,
            &ProcessState::Stopped
        ));
        // A superseded session's report never reaches the user.
        assert!(!engine_degraded_notice_fires(
            None,
            6,
            7,
            &ProcessState::Running
        ));
        assert!(!engine_degraded_notice_fires(
            Some(6),
            6,
            7,
            &ProcessState::Running
        ));
    }

    #[test]
    fn auto_reconnect_fires_only_for_current_generation_without_handle() {
        let generation = 7_u32;
        assert!(!auto_reconnect_fires(
            generation,
            generation.wrapping_add(1),
            false
        ));
        assert!(auto_reconnect_fires(generation, generation, false));
        assert!(!auto_reconnect_fires(generation, generation, true));
    }

    #[test]
    fn interleaved_generations_keep_only_current() {
        let lines = [(6, "old"), (7, "new"), (6, "late")];
        let kept: Vec<&str> = lines
            .into_iter()
            .filter(|(generation, _)| is_current_generation(*generation, 7))
            .map(|(_, line)| line)
            .collect();
        assert_eq!(kept, ["new"]);
    }

    #[test]
    fn error_toast_action_arms_only_for_matching_generation() {
        let generation = 7_u64;
        assert_eq!(
            error_toast_action(generation, Some(generation)),
            Some(ToastAction::GrantTun)
        );
        assert_eq!(error_toast_action(generation, Some(generation + 1)), None);
        assert_eq!(error_toast_action(generation, None), None);
    }

    fn pin(domain: &str, ip: &str) -> HostOverride {
        HostOverride {
            domain: domain.to_string(),
            ip: ip.to_string(),
        }
    }

    #[test]
    fn node_pins_from_stale_generation_are_ignored() {
        let mut store = vec![pin("a.example", "192.0.2.1")];
        apply_node_pins(&mut store, 3, 4, vec![pin("a.example", "192.0.2.9")]);
        assert_eq!(store, [pin("a.example", "192.0.2.1")]);

        apply_node_pins(&mut store, 4, 4, vec![pin("a.example", "192.0.2.9")]);
        assert_eq!(store, [pin("a.example", "192.0.2.9")]);
    }

    #[test]
    fn node_pins_replace_only_their_hostnames() {
        let mut store = vec![
            pin("a.example", "192.0.2.1"),
            pin("a.example", "2001:db8::1"),
            pin("b.example", "192.0.2.2"),
        ];
        apply_node_pins(&mut store, 1, 1, vec![pin("a.example", "192.0.2.7")]);
        assert_eq!(
            store,
            [pin("b.example", "192.0.2.2"), pin("a.example", "192.0.2.7")]
        );
    }

    fn routing_rule(match_condition: RuleMatch, enabled: bool) -> RoutingRule {
        RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition,
            action: v2ray_rs_core::models::RuleAction::Proxy,
            enabled,
            group: None,
            via_node: None,
        }
    }

    fn geosite_rule(enabled: bool) -> RoutingRule {
        routing_rule(
            RuleMatch::GeoSite {
                category: "google".into(),
            },
            enabled,
        )
    }

    fn geosite_dns(enabled: bool, use_custom_rules: bool) -> DnsConfig {
        DnsConfig {
            enabled,
            use_custom_rules,
            rules: vec![v2ray_rs_core::models::DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "netflix".into(),
                },
                server_tag: "remote".into(),
            }],
            ..DnsConfig::default()
        }
    }

    fn profile_sub(active: bool, rules: Vec<RoutingRule>, dns: Option<DnsConfig>) -> Subscription {
        let mut sub = Subscription::new_from_url("Provider", "https://example.com/sub");
        sub.use_imported_profile = active;
        sub.imported_profile = Some(v2ray_rs_core::models::ImportedProfile {
            rules,
            dns,
            skipped: Vec::new(),
            imported_at: chrono::Utc::now(),
        });
        sub
    }

    fn subscription_candidate(subscription_id: uuid::Uuid) -> ConnectionCandidate {
        ConnectionCandidate {
            node_ref: ConnectionNodeRef::Subscription {
                subscription_id,
                node_id: uuid::Uuid::nil(),
            },
            ..manual_candidate(uuid::Uuid::nil())
        }
    }

    fn geodata_missing(
        backend: BackendType,
        rules: &[RoutingRule],
        subscriptions: &[Subscription],
        dns: &DnsConfig,
        geoip_exists: bool,
        geosite_exists: bool,
    ) -> bool {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let geodata_dir = paths.geodata_dir();
        std::fs::create_dir_all(&geodata_dir).unwrap();
        if geoip_exists {
            std::fs::write(geodata_dir.join("geoip.dat"), []).unwrap();
        }
        if geosite_exists {
            std::fs::write(geodata_dir.join("geosite.dat"), []).unwrap();
        }
        let mut rule_set = RoutingRuleSet::default();
        for rule in rules {
            rule_set.add_validated(rule.clone()).unwrap();
        }
        let mut settings = AppSettings::default();
        settings.backend.backend_type = backend;
        settings.backend.binary_path = Some(std::env::current_exe().unwrap());
        settings.dns = dns.clone();
        let candidates: Vec<_> = subscriptions
            .iter()
            .map(|sub| subscription_candidate(sub.id))
            .collect();
        let input = ConnectPreflight {
            settings: &settings,
            rules: &rule_set,
            subscriptions,
            candidates: &candidates,
            host_has_ipv6: true,
            paths: &paths,
        };
        check_connect_prerequisites(&input) == Err(PreflightFailure::GeodataMissing)
    }

    #[test]
    fn missing_geodata_xray_geosite_rule_without_file() {
        let rules = [geosite_rule(true)];
        let dns = DnsConfig::default();
        assert!(geodata_missing(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            false,
            false
        ));
        let geoip = [routing_rule(
            RuleMatch::GeoIp {
                country_code: "RU".into(),
            },
            true,
        )];
        assert!(geodata_missing(
            BackendType::V2ray,
            &geoip,
            &[],
            &dns,
            false,
            true
        ));
    }

    #[test]
    fn tun_ipv6_disabled_error_names_kernel_state_and_setting() {
        assert!(TUN_IPV6_DISABLED.contains("kernel has IPv6 disabled"));
        assert!(TUN_IPV6_DISABLED.contains("clear the IPv6 address in TUN settings"));
    }

    #[test]
    fn tun_ipv6_unavailable_table() {
        use BackendType::{SingBox, V2ray, Xray};
        let v6 = Some("fd00::1/126".to_string());
        let cases = [
            (true, SingBox, v6.clone(), false, true),
            (true, SingBox, v6.clone(), true, false),
            (true, SingBox, None, false, false),
            (true, SingBox, None, true, false),
            (true, Xray, v6.clone(), false, true),
            (true, Xray, v6.clone(), true, false),
            (true, Xray, None, false, false),
            (true, Xray, None, true, false),
            (true, V2ray, v6.clone(), false, false),
            (true, V2ray, v6.clone(), true, false),
            (true, V2ray, None, false, false),
            (true, V2ray, None, true, false),
            (false, SingBox, v6.clone(), false, false),
            (false, Xray, v6.clone(), false, false),
        ];
        for (enabled, backend, address_v6, host_has_ipv6, want) in cases {
            let tun = TunConfig {
                enabled,
                address_v6: address_v6.clone(),
                ..TunConfig::default()
            };
            assert_eq!(
                tun_ipv6_unavailable(&tun, backend, host_has_ipv6),
                want,
                "enabled={enabled} backend={backend:?} v6={address_v6:?} host_v6={host_has_ipv6}"
            );
        }
    }

    #[test]
    fn missing_geodata_singbox_is_never_gated() {
        let rules = [geosite_rule(true)];
        let subs = [profile_sub(true, vec![geosite_rule(true)], None)];
        let dns = geosite_dns(true, true);
        assert!(!geodata_missing(
            BackendType::SingBox,
            &rules,
            &subs,
            &dns,
            false,
            false
        ));
    }

    #[test]
    fn missing_geodata_without_geo_rules() {
        let rules = [
            routing_rule(
                RuleMatch::Domain {
                    pattern: "example.com".into(),
                },
                true,
            ),
            routing_rule(
                RuleMatch::IpCidr {
                    cidr: "10.0.0.0/8".parse().unwrap(),
                },
                true,
            ),
        ];
        let dns = DnsConfig::default();
        assert!(!geodata_missing(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            false,
            false
        ));
    }

    #[test]
    fn missing_geodata_imported_profile_geo_rule() {
        let subs = [profile_sub(true, vec![geosite_rule(true)], None)];
        let dns = DnsConfig::default();
        assert!(geodata_missing(
            BackendType::Xray,
            &[],
            &subs,
            &dns,
            false,
            false
        ));
    }

    #[test]
    fn missing_geodata_ignores_disabled_and_inactive_rules() {
        let dns = DnsConfig::default();
        let disabled = [geosite_rule(false)];
        assert!(!geodata_missing(
            BackendType::Xray,
            &disabled,
            &[],
            &dns,
            false,
            false
        ));
        let inactive = [profile_sub(false, vec![geosite_rule(true)], None)];
        assert!(!geodata_missing(
            BackendType::Xray,
            &[],
            &inactive,
            &dns,
            false,
            false
        ));
        let disabled_profile = [profile_sub(true, vec![geosite_rule(false)], None)];
        assert!(!geodata_missing(
            BackendType::Xray,
            &[],
            &disabled_profile,
            &dns,
            false,
            false
        ));
        let mut disabled_sub = profile_sub(true, vec![geosite_rule(true)], None);
        disabled_sub.enabled = false;
        assert!(!geodata_missing(
            BackendType::Xray,
            &[],
            &[disabled_sub],
            &dns,
            false,
            false
        ));
    }

    #[test]
    fn missing_geodata_custom_dns_geosite_rule() {
        let xray = BackendType::Xray;
        assert!(geodata_missing(
            xray,
            &[],
            &[],
            &geosite_dns(true, true),
            false,
            false
        ));
        assert!(!geodata_missing(
            xray,
            &[],
            &[],
            &geosite_dns(true, false),
            false,
            false
        ));
        assert!(!geodata_missing(
            xray,
            &[],
            &[],
            &geosite_dns(false, true),
            false,
            false
        ));
        let subs = [profile_sub(true, Vec::new(), Some(geosite_dns(true, true)))];
        assert!(geodata_missing(
            xray,
            &[],
            &subs,
            &DnsConfig::default(),
            false,
            false
        ));
    }

    #[test]
    fn missing_geodata_both_files_present() {
        let rules = [geosite_rule(true)];
        let dns = geosite_dns(true, true);
        assert!(!geodata_missing(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            true,
            true
        ));
    }

    #[test]
    fn missing_geodata_one_file_missing() {
        let rules = [geosite_rule(true)];
        let dns = DnsConfig::default();
        assert!(geodata_missing(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            true,
            false
        ));
        assert!(geodata_missing(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            false,
            true
        ));
    }

    #[test]
    fn disconnect_without_handle_releases_marker() {
        assert_eq!(disconnect_plan(false, true), DisconnectPlan::Release);
        assert_eq!(disconnect_plan(false, false), DisconnectPlan::Nothing);
        assert_eq!(disconnect_plan(true, true), DisconnectPlan::Stop);
        assert_eq!(disconnect_plan(true, false), DisconnectPlan::Stop);
    }

    #[test]
    fn error_while_stopping_releases_without_retry() {
        assert!(release_on_error(true, MAX_AUTO_RECONNECTS));
        assert!(release_on_error(true, 0));
    }

    #[test]
    fn error_with_reconnects_left_keeps_killswitch() {
        assert!(!release_on_error(false, 1));
        assert!(!release_on_error(false, MAX_AUTO_RECONNECTS));
        assert!(release_on_error(false, 0));
    }

    fn paths_with_marker(tmp: &tempfile::TempDir) -> AppPaths {
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        v2ray_rs_core::persistence::save_tun_session(
            &paths,
            &v2ray_rs_core::persistence::TunSession {
                backend: v2ray_rs_core::models::BackendType::Xray,
                iface: "tun9".into(),
                ownership: Some(v2ray_rs_core::persistence::TunOwnership::new().unwrap()),
            },
        )
        .unwrap();
        paths
    }

    fn stub_helper(tmp: &tempfile::TempDir, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let helper = tmp.path().join("netctl");
        std::fs::write(&helper, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        helper
    }

    #[tokio::test]
    async fn recover_runs_helper_and_clears_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let args = tmp.path().join("args");
        let helper = stub_helper(&tmp, &format!("echo \"$@\" > {}", args.display()));

        let identity = v2ray_rs_core::persistence::load_tun_session(&paths)
            .unwrap()
            .ownership
            .unwrap()
            .session_id;
        assert!(recover_tun_session(&paths, &helper).await.is_ok());

        let recorded = std::fs::read_to_string(&args).unwrap();
        assert_eq!(
            recorded.trim_end(),
            format!(
                "recover --xray --iface tun9 --journal {} --session-id {}",
                paths.tun_session_path().display(),
                identity
            )
        );
        assert!(v2ray_rs_core::persistence::load_tun_session(&paths).is_none());
    }

    #[tokio::test]
    async fn singbox_recovery_never_invokes_destructive_helper() {
        use v2ray_rs_core::persistence::{TunPhase, load_tun_session, save_tun_session};
        for phase in [
            TunPhase::Prepared,
            TunPhase::Reserved,
            TunPhase::Applying,
            TunPhase::Active,
            TunPhase::Cleaning,
            TunPhase::Complete,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let paths = paths_with_marker(&tmp);
            let mut session = load_tun_session(&paths).unwrap();
            session.backend = BackendType::SingBox;
            session.ownership.as_mut().unwrap().phase = phase;
            save_tun_session(&paths, &session).unwrap();
            let called = tmp.path().join("called");
            let helper = stub_helper(&tmp, &format!("touch {}", called.display()));
            // An unstarted sing-box record (Prepared, nothing reserved) and a
            // finished record hold no kernel state and retire without the
            // helper; every unfinished phase is refused and kept for operator
            // recovery.
            let retained = !matches!(phase, TunPhase::Prepared | TunPhase::Complete);
            let result = recover_tun_session(&paths, &helper).await;
            assert_eq!(result.is_err(), retained, "{phase:?}");
            assert_eq!(paths.tun_session_path().exists(), retained, "{phase:?}");
            assert!(!called.exists());
        }
    }

    #[tokio::test]
    async fn operator_recovery_success_clears_marker_and_prepares_fresh_session() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let args = tmp.path().join("args");
        let helper = stub_helper(&tmp, &format!("echo \"$@\" > {}", args.display()));

        let run = v2ray_rs_process::run_helper(
            &helper,
            &v2ray_rs_process::operator_recover_args("tun9", BackendType::Xray),
            v2ray_rs_process::HELPER_TIMEOUT,
        )
        .await;
        assert!(finish_operator_recovery(&paths, "tun9", run).is_ok());

        assert!(v2ray_rs_core::persistence::load_tun_session(&paths).is_none());
        let session =
            v2ray_rs_core::persistence::prepare_tun_session(&paths, BackendType::Xray, "tun9")
                .unwrap();
        assert_eq!(
            session.ownership.unwrap().phase,
            v2ray_rs_core::persistence::TunPhase::Prepared
        );
        let recorded = std::fs::read_to_string(&args).unwrap();
        assert!(recorded.contains("--force-legacy"), "{recorded}");
    }

    #[tokio::test]
    async fn operator_recovery_failure_keeps_marker_and_logs_helper_output() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let helper = stub_helper(&tmp, "echo busy; exit 1");

        let run = v2ray_rs_process::run_helper(
            &helper,
            &v2ray_rs_process::operator_recover_args("tun9", BackendType::Xray),
            v2ray_rs_process::HELPER_TIMEOUT,
        )
        .await;
        assert!(finish_operator_recovery(&paths, "tun9", run).is_err());

        assert!(v2ray_rs_core::persistence::load_tun_session(&paths).is_some());
        let logged = std::fs::read_to_string(paths.logs_dir().join("backend.log")).unwrap();
        assert!(logged.contains("helper busy"), "{logged}");
    }

    #[test]
    fn clean_stop_retires_only_a_finished_empty_journal() {
        use v2ray_rs_core::persistence::{TunPhase, load_tun_session, save_tun_session};

        // A failed recovery leaves a pending, unfinished journal behind; a
        // clean stop of an unrelated session must keep it.
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let mut session = load_tun_session(&paths).unwrap();
        session.ownership.as_mut().unwrap().phase = TunPhase::Applying;
        save_tun_session(&paths, &session).unwrap();
        retire_stopped_tun_journal(&paths).unwrap();
        assert!(paths.tun_session_path().exists());

        // A finished journal with no recorded resources is safe to discard.
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let mut session = load_tun_session(&paths).unwrap();
        session.ownership.as_mut().unwrap().phase = TunPhase::Complete;
        save_tun_session(&paths, &session).unwrap();
        retire_stopped_tun_journal(&paths).unwrap();
        assert!(!paths.tun_session_path().exists());
    }

    #[tokio::test]
    async fn foreign_epoch_finished_journal_is_retired_on_recovery() {
        use v2ray_rs_core::persistence::{TunPhase, load_tun_session, save_tun_session};
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let mut session = load_tun_session(&paths).unwrap();
        let ownership = session.ownership.as_mut().unwrap();
        ownership.phase = TunPhase::Complete;
        ownership.epoch.namespace_inode += 1;
        save_tun_session(&paths, &session).unwrap();

        assert!(
            recover_tun_session(&paths, &stub_helper(&tmp, "exit 0"))
                .await
                .is_ok()
        );
        assert!(load_tun_session(&paths).is_none());
    }

    #[tokio::test]
    async fn foreign_epoch_unfinished_journal_is_refused_and_retained() {
        use v2ray_rs_core::persistence::{
            TunPhase, TunSession, load_tun_session, save_tun_session,
        };
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let mut session: TunSession = load_tun_session(&paths).unwrap();
        let ownership = session.ownership.as_mut().unwrap();
        ownership.phase = TunPhase::Applying;
        ownership.epoch.namespace_inode += 1;
        save_tun_session(&paths, &session).unwrap();
        let helper = stub_helper(&tmp, "exit 0");

        let failure = recover_tun_session(&paths, &helper).await.unwrap_err();

        assert_eq!(failure.journal_file.as_deref(), Some("tun_session.v1.json"));
        assert_eq!(load_tun_session(&paths), Some(session));
    }

    #[tokio::test]
    async fn legacy_recovery_is_refused_without_invoking_the_helper() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let mut session = v2ray_rs_core::persistence::load_tun_session(&paths).unwrap();
        session.ownership = None;
        v2ray_rs_core::persistence::save_tun_session(&paths, &session).unwrap();
        let called = tmp.path().join("called");
        let helper = stub_helper(&tmp, &format!("touch {}", called.display()));
        let failure = recover_tun_session(&paths, &helper).await.unwrap_err();
        assert_eq!(failure.journal_file.as_deref(), Some("tun_session.v1.json"));
        assert!(!called.exists());
        assert!(paths.tun_session_path().exists());
    }

    #[tokio::test]
    async fn recover_retains_marker_when_helper_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let helper = stub_helper(&tmp, "exit 1");

        let failure = recover_tun_session(&paths, &helper).await.unwrap_err();

        assert!(!failure.timed_out);
        assert!(v2ray_rs_core::persistence::load_tun_session(&paths).is_some());
    }

    #[tokio::test]
    async fn recover_logs_helper_output_and_exit_status() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let helper = stub_helper(&tmp, "echo route-busy; exit 1");

        let failure = recover_tun_session(&paths, &helper).await.unwrap_err();

        assert!(!failure.timed_out);
        let log = std::fs::read_to_string(paths.logs_dir().join("backend.log")).unwrap();
        assert!(log.contains(" helper route-busy"), "{log}");
        assert!(
            log.contains(" helper recover exited with exit status: 1"),
            "{log}"
        );
        assert!(v2ray_rs_core::persistence::load_tun_session(&paths).is_some());
    }

    #[tokio::test]
    async fn recover_logs_ok_outcome() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = paths_with_marker(&tmp);
        let helper = stub_helper(&tmp, "exit 0");

        assert!(recover_tun_session(&paths, &helper).await.is_ok());

        let log = std::fs::read_to_string(paths.logs_dir().join("backend.log")).unwrap();
        assert!(log.contains(" helper recover ok"), "{log}");
    }

    #[test]
    fn recovery_hint_names_singbox_flag_and_iface() {
        let session = TunSession {
            backend: BackendType::SingBox,
            iface: "tun0".into(),
            ownership: None,
        };
        assert_eq!(recovery_hint(&session), "singbox interface tun0");
    }

    #[test]
    fn recovery_hint_names_xray_flag_and_iface() {
        let session = TunSession {
            backend: BackendType::Xray,
            iface: "tun9".into(),
            ownership: None,
        };
        assert_eq!(recovery_hint(&session), "xray interface tun9");
    }

    #[test]
    fn recovery_toast_distinguishes_timeout() {
        let session = TunSession {
            backend: BackendType::Xray,
            iface: "tun9".into(),
            ownership: None,
        };
        let failed = RecoveryFailure {
            session: Some(session.clone()),
            timed_out: false,
            journal_file: None,
        };
        let timed_out = RecoveryFailure {
            session: Some(session.clone()),
            timed_out: true,
            journal_file: None,
        };
        let unverifiable = RecoveryFailure {
            session: Some(session),
            timed_out: false,
            journal_file: Some("tun_session.v1.json".into()),
        };
        assert_eq!(
            recovery_failure_toast(&failed),
            "TUN route recovery failed for xray interface tun9. Inspect logs before operator recovery"
        );
        assert_eq!(
            recovery_failure_toast(&timed_out),
            "TUN route recovery timed out for xray interface tun9. Inspect logs before operator recovery"
        );
        assert_eq!(
            recovery_failure_toast(&unverifiable),
            "TUN route recovery failed for xray interface tun9. Inspect logs before operator recovery. Remove tun_session.v1.json only after verified cleanup"
        );
    }

    #[tokio::test]
    async fn recover_without_marker_does_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let args = tmp.path().join("args");
        let helper = stub_helper(&tmp, &format!("echo \"$@\" > {}", args.display()));

        assert!(recover_tun_session(&paths, &helper).await.is_ok());

        assert!(!args.exists());
        assert!(!paths.logs_dir().join("backend.log").exists());
    }
    fn last_success_at(at: chrono::DateTime<chrono::Utc>) -> LastSuccessMetadata {
        LastSuccessMetadata {
            node_ref: session_target_node(),
            connected_at: at,
        }
    }

    #[test]
    fn flush_keeps_current_last_success() {
        let stale_at = chrono::Utc::now() - chrono::Duration::hours(1);
        let fresh_at = chrono::Utc::now();
        let current = AppSettings {
            last_success: Some(last_success_at(fresh_at)),
            ..AppSettings::default()
        };
        let incoming = AppSettings {
            last_success: Some(last_success_at(stale_at)),
            ..AppSettings::default()
        };

        let kept = keep_last_success(incoming, &current);
        assert_eq!(kept.last_success, current.last_success);
    }

    #[test]
    fn flush_does_not_invent_last_success() {
        let incoming = AppSettings {
            last_success: Some(last_success_at(chrono::Utc::now())),
            ..AppSettings::default()
        };

        assert_eq!(
            keep_last_success(incoming, &AppSettings::default()).last_success,
            None
        );
    }

    #[test]
    fn flush_keeps_other_fields() {
        let incoming = AppSettings {
            socks_port: 2080,
            ..AppSettings::default()
        };

        let kept = keep_last_success(incoming, &AppSettings::default());
        assert_eq!(kept.socks_port, 2080);
    }

    #[test]
    fn direct_session_success_records_last_success() {
        let node = session_target_node();
        let now = chrono::Utc::now();
        let connection = ConnectionMetadata {
            node_ref: node,
            source: "manual".into(),
            source_id: String::new(),
            node_name: "node".into(),
            node_address: "127.0.0.1".into(),
            node_port: 1080,
            backend: BackendType::Xray,
            strategy: AutoResolveStrategy::default(),
            latency_ms: None,
            connected_since: now,
        };

        let recorded = last_success_settings(&AppSettings::default(), &connection);

        assert_eq!(
            recorded.last_success,
            Some(LastSuccessMetadata {
                node_ref: node,
                connected_at: now,
            })
        );
    }

    fn failover(count: u32, candidates: usize) -> HealthFailover {
        HealthFailover {
            count,
            candidates,
            ..HealthFailover::default()
        }
    }

    #[test]
    fn health_failover_allowed_rejects_direct_target() {
        let target = direct_session(session_target_node(), ConnectOrigin::User);

        assert!(health_failover_allowed(true, None, &failover(0, 2)));
        assert!(!health_failover_allowed(
            true,
            Some(target),
            &failover(0, 2)
        ));
    }

    #[test]
    fn health_failover_allowed_rejects_exhausted_budget() {
        assert!(health_failover_allowed(
            true,
            None,
            &failover(MAX_AUTO_RECONNECTS - 1, 2)
        ));
        assert!(!health_failover_allowed(
            true,
            None,
            &failover(MAX_AUTO_RECONNECTS, 2)
        ));
    }

    #[test]
    fn health_failover_allowed_rejects_disabled_preference() {
        assert!(!health_failover_allowed(false, None, &failover(0, 2)));
    }

    #[test]
    fn health_failover_allowed_rejects_single_candidate() {
        assert!(!health_failover_allowed(true, None, &failover(0, 1)));
        assert!(!health_failover_allowed(true, None, &failover(0, 0)));
    }

    #[test]
    fn user_action_cancels_pending_health_failover() {
        let node = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::from_u128(1),
        };
        let mut state = failover(0, 2);
        state.begin(Some(node));
        assert!(state.reconnect_pending);
        assert_eq!(state.count, 1);
        assert!(cancels_auto_reconnect(ConnectOrigin::User));
        assert!(!cancels_auto_reconnect(ConnectOrigin::AutoReconnect));

        state.cancel();

        assert!(!state.reconnect_pending);
        assert_eq!(state.count, 0);
        assert_eq!(state.excluded, None);
        assert_eq!(state.candidates, 2);
    }

    fn manual_candidate(node_id: uuid::Uuid) -> ConnectionCandidate {
        ConnectionCandidate {
            node_ref: ConnectionNodeRef::Manual { node_id },
            source_name: "manual".into(),
            node: ProxyNode::Vless(VlessConfig {
                address: "manual.example.com".into(),
                port: 443,
                uuid: "manual-uuid".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: None,
            }),
            latency_ms: None,
            real_delay_ms: None,
        }
    }

    #[test]
    fn exclude_candidate_drops_only_the_named_node() {
        let dead = uuid::Uuid::from_u128(1);
        let alive = uuid::Uuid::from_u128(2);
        let candidates = vec![manual_candidate(dead), manual_candidate(alive)];

        let kept = exclude_candidate(
            candidates.clone(),
            Some(ConnectionNodeRef::Manual { node_id: dead }),
        );
        let untouched = exclude_candidate(candidates.clone(), None);

        let refs = |candidates: Vec<ConnectionCandidate>| {
            candidates
                .into_iter()
                .map(|candidate| candidate.node_ref)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            refs(kept),
            vec![ConnectionNodeRef::Manual { node_id: alive }]
        );
        assert_eq!(refs(untouched), refs(candidates));
    }

    fn status_meta() -> ConnectionMetadata {
        ConnectionMetadata {
            node_ref: session_target_node(),
            source: "manual".into(),
            source_id: String::new(),
            node_name: "node".into(),
            node_address: "127.0.0.1".into(),
            node_port: 1080,
            backend: BackendType::Xray,
            strategy: AutoResolveStrategy::default(),
            latency_ms: Some(42),
            connected_since: chrono::Utc::now(),
        }
    }

    fn running_view<'a>(
        meta: &'a ConnectionMetadata,
        health: Option<&'a Health>,
        dns_failing: bool,
    ) -> StatusView<'a> {
        StatusView {
            state: &ProcessState::Running,
            prev_state: &ProcessState::Starting,
            meta: Some(meta),
            health,
            dns_failing,
            origin: ConnectOrigin::User,
            attempt: 0,
        }
    }

    #[test]
    fn status_texts_unhealthy_says_proxy_not_responding() {
        let meta = status_meta();
        let (_, connected) = status_texts(&running_view(&meta, None, false));
        let health = Health::Unhealthy("connection refused".into());

        let (primary, details) = status_texts(&running_view(&meta, Some(&health), true));

        assert_eq!(primary, "Proxy not responding");
        assert_eq!(
            details,
            format!("{connected} · last probe: connection refused")
        );
    }

    #[test]
    fn status_texts_dns_failing_prefixes_details() {
        let meta = status_meta();
        let (_, connected) = status_texts(&running_view(&meta, None, false));

        let (primary, details) = status_texts(&running_view(&meta, Some(&Health::Healthy), true));

        assert_eq!(primary, "Connected");
        assert_eq!(details, format!("DNS via proxy failing · {connected}"));
    }

    #[test]
    fn status_texts_healthy_matches_todays_connected_text() {
        let meta = status_meta();

        let (primary, details) = status_texts(&running_view(&meta, Some(&Health::Healthy), false));

        assert_eq!(primary, "Connected");
        assert_eq!(
            details,
            format!(
                "manual · node · 42 ms · {} · {} · since {}",
                meta.backend,
                meta.strategy,
                meta.connected_since.format("%Y-%m-%d %H:%M")
            )
        );
    }

    #[test]
    fn status_texts_starting_ignores_stale_health() {
        let meta = status_meta();
        let health = Health::Unhealthy("timeout".into());

        let texts = status_texts(&StatusView {
            state: &ProcessState::Starting,
            prev_state: &ProcessState::Stopped,
            meta: Some(&meta),
            health: Some(&health),
            dns_failing: true,
            origin: ConnectOrigin::User,
            attempt: 0,
        });

        assert_eq!(
            texts,
            ("Connecting…".to_string(), "Resolving nodes".to_string())
        );
    }

    #[test]
    fn status_texts_covers_every_starting_case() {
        let meta = status_meta();
        let starting = |prev: &ProcessState, origin, attempt| {
            status_texts(&StatusView {
                state: &ProcessState::Starting,
                prev_state: prev,
                meta: None,
                health: None,
                dns_failing: false,
                origin,
                attempt,
            })
            .0
        };
        let stopped = ProcessState::Stopped;
        let running = ProcessState::Running;
        let error = ProcessState::Error("boom".into());

        assert_eq!(
            starting(&running, ConnectOrigin::AutoReconnect, 2),
            "Restarting after crash"
        );
        assert_eq!(
            starting(&running, ConnectOrigin::User, 0),
            "Restarting after crash"
        );
        assert_eq!(
            starting(&error, ConnectOrigin::AutoReconnect, 1),
            "Reconnecting (1/3)"
        );
        assert_eq!(
            starting(&error, ConnectOrigin::AutoReconnect, 3),
            "Reconnecting (3/3)"
        );
        assert_eq!(
            starting(&stopped, ConnectOrigin::AutoReconnect, 0),
            "Connecting…"
        );
        assert_eq!(starting(&stopped, ConnectOrigin::User, 2), "Connecting…");
        assert_eq!(starting(&error, ConnectOrigin::Restart, 1), "Connecting…");

        let other = |state: &ProcessState| {
            status_texts(&StatusView {
                state,
                prev_state: &running,
                meta: Some(&meta),
                health: Some(&Health::Unhealthy("stale".into())),
                dns_failing: true,
                origin: ConnectOrigin::AutoReconnect,
                attempt: 2,
            })
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            other(&ProcessState::Stopping),
            pair("Disconnecting…", "Stopping backend")
        );
        assert_eq!(
            other(&stopped),
            pair("Disconnected", "No active connection")
        );
        assert_eq!(other(&error), pair("Error", "boom"));
        assert_eq!(
            status_texts(&running_view(&meta, None, false)),
            status_texts(&StatusView {
                prev_state: &running,
                origin: ConnectOrigin::AutoReconnect,
                attempt: 2,
                ..running_view(&meta, None, false)
            })
        );
    }

    #[test]
    fn should_announce_fires_once_per_unhealthy_streak() {
        let unhealthy = Health::Unhealthy("timeout".into());

        assert!(should_announce(None, &unhealthy));
        assert!(should_announce(Some(&Health::Healthy), &unhealthy));
        assert!(!should_announce(
            Some(&Health::Unhealthy("refused".into())),
            &unhealthy
        ));
        assert!(!should_announce(None, &Health::Healthy));
        assert!(!should_announce(Some(&unhealthy), &Health::Healthy));
    }

    #[test]
    fn records_last_success_only_on_running() {
        let connection = ConnectionMetadata {
            node_ref: session_target_node(),
            source: "manual".into(),
            source_id: String::new(),
            node_name: "node".into(),
            node_address: "127.0.0.1".into(),
            node_port: 1080,
            backend: BackendType::Xray,
            strategy: AutoResolveStrategy::default(),
            latency_ms: None,
            connected_since: chrono::Utc::now(),
        };

        assert!(!records_last_success(
            &ProcessState::Starting,
            Some(&connection)
        ));
        assert!(records_last_success(
            &ProcessState::Running,
            Some(&connection)
        ));
        assert!(!records_last_success(&ProcessState::Running, None));
        assert!(!records_last_success(
            &ProcessState::Stopping,
            Some(&connection)
        ));
    }

    #[test]
    fn regen_scheduler_coalesces_pending_requests() {
        let mut sched = RegenScheduler::default();
        assert!(sched.request());
        assert!(!sched.request(), "in-flight job must coalesce new requests");
        assert!(sched.completed(), "pending request must trigger a rerun");
        assert!(!sched.completed(), "idle completion must not rerun");
        assert!(sched.request());
    }

    #[test]
    fn onboarding_persist_error_message_is_visible() {
        assert_eq!(
            onboarding_persist_error_message("disk full"),
            "Failed to save settings: disk full"
        );
    }

    fn test_instance_paths() -> (tempfile::TempDir, AppPaths) {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        (tmp, paths)
    }

    #[test]
    fn prune_keeps_clean_snapshot_and_leaves_the_file_untouched() {
        let (_tmp, paths) = test_instance_paths();
        paths.ensure_dirs().unwrap();
        let store = WorkspaceStore::new(paths.clone());

        let node_ref = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        };
        let mut snapshot = LatencySnapshot::new();
        snapshot.upsert(node_ref, 120, chrono::Utc::now());
        store.save_latency_snapshot(&snapshot).unwrap();
        let on_disk = std::fs::read(paths.latency_snapshot_path()).unwrap();

        let known = std::collections::HashSet::from([node_ref]);
        let (result, pruned) = pruned_latency_snapshot(&store, &known);

        assert!(!pruned);
        assert_eq!(result.len(), 1);
        assert_eq!(
            std::fs::read(paths.latency_snapshot_path()).unwrap(),
            on_disk,
            "no-op prune must not rewrite latency_snapshot.json"
        );
    }

    #[test]
    fn regeneration_rules_reports_a_corrupt_routing_rules_file() {
        let (_tmp, paths) = test_instance_paths();
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.routing_rules_path(), "{not json").unwrap();
        let store = WorkspaceStore::new(paths.clone());

        let error = regeneration_rules(&store).unwrap_err();
        assert!(
            error.starts_with("Failed to load routing rules: "),
            "{error}"
        );

        // Positive control: without the corrupt file the default set loads.
        std::fs::remove_file(paths.routing_rules_path()).unwrap();
        assert!(regeneration_rules(&store).is_ok());
    }

    #[test]
    fn reset_refuses_production_without_confirm() {
        let (_tmp, paths) = test_instance_paths();
        let err =
            crate::platform::reset_instance_preserving_lock(&paths, &AppProfile::Production, false)
                .unwrap_err();
        assert!(matches!(err, InstanceError::ResetProductionDenied));
    }

    #[test]
    fn reset_is_refused_while_another_instance_holds_the_lock() {
        let (_tmp, paths) = test_instance_paths();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
        assert!(
            matches!(
                InstanceLock::acquire_daemon(&paths),
                Err(InstanceError::LockHeld { .. })
            ),
            "second acquire must fail while the lock is held"
        );
    }

    #[test]
    fn reset_preserves_the_held_lock_file() {
        let (_tmp, paths) = test_instance_paths();
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.config_dir().join("settings.json"), "{}").unwrap();
        std::fs::write(paths.runtime_dir().join("v2ray-rs.pid"), "123").unwrap();
        let lock_path = paths.instance_lock_path();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();

        crate::platform::reset_instance_preserving_lock(&paths, &AppProfile::Test, true).unwrap();

        assert!(lock_path.exists(), "held lock file must survive reset");
        assert!(!paths.config_dir().join("settings.json").exists());
        assert!(!paths.runtime_dir().join("v2ray-rs.pid").exists());
        assert!(
            matches!(
                InstanceLock::acquire_daemon(&paths),
                Err(InstanceError::LockHeld { .. })
            ),
            "lock must still be held after reset"
        );
    }
}

fn recovery_failure_toast(failure: &RecoveryFailure) -> String {
    let Some(session) = &failure.session else {
        return "TUN journal cannot be read. Explicit operator recovery is required".into();
    };
    let hint = recovery_hint(session);
    let base = if failure.timed_out {
        format!("TUN route recovery timed out for {hint}. Inspect logs before operator recovery")
    } else {
        format!("TUN route recovery failed for {hint}. Inspect logs before operator recovery")
    };
    match &failure.journal_file {
        Some(file) => format!("{base}. Remove {file} only after verified cleanup"),
        None => base,
    }
}
