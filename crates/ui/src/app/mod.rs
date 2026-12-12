use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use adw::prelude::*;
use clap::Parser;
use gtk::glib;
use nix::sys::signal::Signal;
use relm4::adw;
use relm4::prelude::*;

use crate::cli::CliArgs;
use crate::i18n::tr;
use v2ray_rs_core::cli::PathOverrides;
use v2ray_rs_core::config::{ConfigWriter, ResolvedNodeSet};
use v2ray_rs_core::geodata::GeodataManager;
use v2ray_rs_core::instance::{
    CompatibilityResult, InstanceError, InstanceLock, InstanceStamp, check_compatibility,
};
use v2ray_rs_core::models::{
    AppSettings, AutoResolveStrategy, BackendType, ConnectionMetadata, ConnectionNodeRef,
    DnsConfig, DnsRuleMatch, HostOverride, LastSuccessMetadata, ManualNode, RoutingRule,
    RoutingRuleSet, RuleMatch, Subscription, SubscriptionSource, TunConfig,
    resolve_effective_config, uses_imported_profile,
};
use v2ray_rs_core::persistence::{AppPaths, TunSession};
use v2ray_rs_core::profile::{AppProfile, StdEnv};
use v2ray_rs_core::resolve::{
    ConnectionCandidate, ConnectionPlanner, LatencySnapshot, resolve_candidate,
};
use v2ray_rs_core::rotating_log::{DEFAULT_MAX_BYTES, RotatingFileWriter};
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_process::{PidFile, ProcessState, StopReason};
use v2ray_rs_tray::{TrayAction, TrayHandle, TraySnapshot};

static TRAY_HANDLE: Mutex<Option<TrayHandle>> = Mutex::new(None);
static TRAY_SNAPSHOT_TX: Mutex<Option<tokio::sync::watch::Sender<TraySnapshot>>> = Mutex::new(None);

const DEFAULT_WINDOW_WIDTH: i32 = 900;
const DEFAULT_WINDOW_HEIGHT: i32 = 650;
const MAX_AUTO_RECONNECTS: u32 = 3;
const AUTO_RECONNECT_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

pub struct AppInit {
    pub paths: AppPaths,
    /// The warmed workspace store. Bootstrap creates it after the instance
    /// lock and publishes every store snapshot before the app starts.
    pub store: WorkspaceStore,
    /// Startup load results, already published into `store`.
    pub warm: WarmResult,
    pub tray_action_rx: Option<tokio::sync::mpsc::UnboundedReceiver<TrayAction>>,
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
use crate::workspace::{WarmResult, WorkspaceStore};

mod bootstrap;
mod config_regen;
mod dialogs;
mod session_bridge;
pub use bootstrap::run;
use bootstrap::*;
use config_regen::*;
use dialogs::*;
use session_bridge::*;

pub struct App {
    settings: AppSettings,
    paths: AppPaths,
    store: WorkspaceStore,
    subscriptions_page: Controller<SubscriptionsPage>,
    nodes_page: Controller<NodesPage>,
    logs_page: Controller<LogsPage>,
    show_wizard: bool,
    settings_load_error: Option<String>,
    wizard: Controller<OnboardingWizard>,
    window: adw::ApplicationWindow,
    process_handle: Option<ConnectionHandle>,
    tun_lifecycle: crate::connection::TunLifecycle,
    connection_generation: u64,
    grant_generation: Option<u64>,
    last_good_pins: Vec<HostOverride>,
    process_state: ProcessState,
    health: Option<Health>,
    dns_failing: bool,
    reconnect_pending: bool,
    connected: bool,
    button_sensitive: bool,
    has_active_nodes: bool,
    connection_status: Option<ConnectionMetadata>,
    status_label: gtk::Label,
    status_details: gtk::Label,
    toast_overlay: adw::ToastOverlay,
    preferences_dialog: Option<crate::preferences::PreferencesHandle>,
    config_preview: Option<Controller<ConfigPreviewDialog>>,
    runtime_snapshot: Option<RuntimeConfigSnapshot>,
    restart_required: bool,
    current_view: usize,
    geodata_service: GeodataRefreshService,
    pending_exit: bool,
    pending_direct_target: Option<ConnectionNodeRef>,
    deferred_connect: Option<DeferredConnect>,
    session_target: Option<SessionTarget>,
    settings_debounce: Option<glib::SourceId>,
    pending_settings: Option<PendingSettings>,
    /// Monotonic submission order for settings transactions. Completions can
    /// arrive in any GLib poll order, so only a newer sequence may replace the
    /// applied snapshot.
    settings_seq: u64,
    settings_applied_seq: u64,
    /// The newest accepted settings edit whose write failed, keyed by
    /// submission order. A quit or restart barrier must not report success
    /// while such an edit is still unsaved; a newer successful transaction
    /// that carries the same dialog state clears it.
    settings_save_error: Option<(u64, String)>,
    /// Submission order of accepted settings edits whose receipts the app has
    /// not observed yet. A no-op barrier reports its own success even when an
    /// earlier accepted edit failed, so a quit or restart waits for these
    /// receipts before it treats the barrier as durable.
    settings_writes_in_flight: BTreeSet<u64>,
    /// A quit or restart whose barrier resolved while accepted settings edits
    /// were still unresolved. The continuation resumes when the last covered
    /// receipt lands.
    settings_flush_wait: Option<SettingsFlushWait>,
    /// Identity of the open preferences dialog. Revision counters restart at
    /// zero per dialog, so rollback needs this identity as well.
    preferences_dialog_id: u64,
    /// The quit or restart continuation waiting behind the writer barrier.
    persistence_flush: Option<PersistenceKind>,
    /// A teardown that failed while the quit was flushing has already
    /// presented its recovery control; the flush completion must not retry it.
    quit_flush_abandoned: bool,
    routing_save_in_flight: bool,
    pending_routing: Option<RoutingRuleSet>,
    auto_reconnect_attempts: u32,
    status_prev: ProcessState,
    connection_origin: ConnectOrigin,
    health_failover: HealthFailover,
    reconnect_generation: u32,
    tun_release_in_flight: bool,
    tun_operator_in_flight: bool,
    cleanup_pending: bool,
    /// Set with `cleanup_pending` when the failure is operator recovery:
    /// the banner stays, but Retry is disabled by contract.
    cleanup_recovery: bool,
    /// The parked cleanup failure the cleanup banner owns; its error toast
    /// stays suppressed while pending, and other errors keep toasting.
    cleanup_error: Option<String>,
    degraded_generation: Option<u64>,
    regen: RegenScheduler,
    _signal_sources: Vec<glib::SourceId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectOrigin {
    /// Started by the user: cancels a pending auto-reconnect.
    User,
    /// Fired by the reconnect timer: keeps the attempt budget intact.
    AutoReconnect,
    /// Applies-and-restarts the anchored session: keeps the chosen node and
    /// falls back to the configured strategy when it no longer resolves.
    Restart,
}

/// A connect request received while the previous session is still tearing
/// down. Replaying it on `Stopped` keeps a stop and a start from overlapping.
#[derive(Debug, Clone)]
enum DeferredConnect {
    Plan(ConnectOrigin),
    Node(ConnectionNodeRef, ConnectOrigin),
}

impl DeferredConnect {
    fn into_msg(self) -> AppMsg {
        match self {
            Self::Plan(origin) => AppMsg::Connect(origin),
            Self::Node(target, origin) => AppMsg::ConnectToNode(target, origin),
        }
    }
}

/// One accepted preferences edit waiting for the debounce or a flush.
#[derive(Debug, Clone)]
struct PendingSettings {
    dialog_id: u64,
    revision: u64,
    settings: AppSettings,
}

/// A quit or restart whose barrier resolved while accepted settings edits were
/// still unresolved. The continuation resumes when the last covered receipt
/// lands, so a failed edit is never hidden behind the barrier's own success.
struct SettingsFlushWait {
    kind: PersistenceKind,
    /// Highest submission order the barrier covers.
    through: u64,
}

/// The action that resumes once the writer barrier resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistenceKind {
    Quit,
    Restart,
}

#[derive(Debug)]
pub enum AppMsg {
    ConfigRegenerated(Result<std::path::PathBuf, String>),
    OnboardingComplete(AppSettings, Option<(String, SubscriptionSource)>),
    /// Accepted preferences edit tagged with the dialog identity and its
    /// monotonic revision, so a failed write reconciles only when it is that
    /// dialog's latest accepted edit.
    SettingsChanged(u64, u64, AppSettings),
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
        subscription: Option<(String, SubscriptionSource)>,
        result: Result<Arc<AppSettings>, String>,
    },
    /// The corrupt-settings reset finished.
    SettingsReset {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    /// A serialized routing-rules write finished.
    RoutingPersisted(Result<Arc<RoutingRuleSet>, String>),
    /// The writer barrier behind a quit or restart resolved. `committed` is
    /// the settings snapshot the flush persisted, when it had a pending edit.
    PersistenceFlushed {
        kind: PersistenceKind,
        committed: Option<Arc<AppSettings>>,
        seq: Option<u64>,
        dialog: Option<(u64, u64)>,
        /// Highest accepted settings submission the barrier covers. The flush
        /// waits for these receipts instead of trusting the barrier's own
        /// success.
        awaiting: Option<u64>,
        error: Option<String>,
    },
    ToggleConnection,
    Connect(ConnectOrigin),
    ConnectToNode(ConnectionNodeRef, ConnectOrigin),
    Disconnect,
    CloseRequested,
    TrayShowWindow,
    TrayQuit,
    QuitSignal,
    ActiveNodesChanged(bool),
    ProcessStateConnection(u64, ProcessState, Option<ConnectionMetadata>),
    ProcessLogLines(u64, Vec<String>),
    ConnectionHealth(u64, Health),
    DnsHealth(u64, bool),
    OpenPreferences(Option<&'static str>),
    ViewGeneratedConfig,
    PreferencesClosed,
    ResetBrokenSettings,
    QuitAfterSettingsError,
    /// The preferences routing page reset the broken rules file itself; the
    /// committed empty set arrives through this notification, which must not
    /// enqueue a second write.
    RoutingResetCommitted(RoutingRuleSet),
    RoutingChanged(RoutingRuleSet),
    ManualNodesChanged,
    SubscriptionsChanged,
    SubscriptionsPersisted,
    ApplyAndRestart,
    SwitchView(usize),
    ShowToast(String),
    FlushSettings(u64, u64, AppSettings),
    AutoReconnect(u32),
    /// Route release finished; the flag reports whether routes and the
    /// recovery journal were cleared. A failed release keeps its journal.
    TunReleased(bool),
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
    NodePins(u64, Vec<HostOverride>),
    DownloadGeodata,
    /// A classified connect failure offers a refresh of the subscription that
    /// owns the failed node; the refresh itself stays user-initiated.
    OfferSubscriptionRefresh {
        subscription_id: uuid::Uuid,
        message: String,
    },
    /// The user activated the offered refresh action.
    RefreshSubscription(uuid::Uuid),
    /// A failed TUN release or startup recovery offers the operator recovery
    /// action instead of only naming the CLI escape hatch.
    ShowRecoveryToast(String),
    /// The user activated the offered operator recovery action.
    ConfirmRecoverTunOperator,
    /// The confirmed dialog handed off: run the elevated recovery helper.
    RecoverTunOperator,
    /// The confirmed operator recovery finished; the flag reports whether the
    /// journal was cleared.
    TunOperatorRecovered(bool),
}

impl App {
    fn show_toast(&self, msg: &str) {
        self.toast_overlay.add_toast(adw::Toast::new(msg));
    }

    /// The dead-end recovery toast carries the operator recovery action: a
    /// plain toast would leave the leaked TUN state unfixable from the app.
    fn show_recovery_toast(&self, message: &str, sender: &ComponentSender<Self>) {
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
        let from = self.process_state.clone();
        self.status_prev = from.clone();
        (self.connected, self.button_sensitive) = connect_toggle(state);
        if let ProcessState::Error(msg) = state {
            // An armed TUN grant is consumed here; the caller replaces the
            // plain toast with the actionable one while the sender is alive.
            // A pending cleanup failure is the banner's message instead.
            if error_toast_action(self.connection_generation, self.grant_generation.take())
                .is_none()
                && !cleanup_error_toast_suppressed(
                    self.cleanup_pending,
                    self.cleanup_error.as_deref(),
                    msg,
                )
            {
                self.show_toast(&format!("Error: {msg}"));
            }
        }
        self.process_state = state.clone();
        if !matches!(state, ProcessState::Running) {
            self.health = None;
            self.dns_failing = false;
        }

        let node_ref = if matches!(state, ProcessState::Running) {
            self.connection_status.as_ref().map(|meta| meta.node_ref)
        } else {
            None
        };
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

        self.sync_tray_snapshot();
        self.notify_tray_transition(&from, state);
        self.update_status_labels();
    }

    /// The one authoritative tray view, published on every applied state and
    /// cleanup-flag change. The tray converges on this latest snapshot; it
    /// never reads a `StateManager` it does not own.
    fn sync_tray_snapshot(&self) {
        if let Ok(guard) = TRAY_SNAPSHOT_TX.lock()
            && let Some(tx) = guard.as_ref()
        {
            tx.send_replace(TraySnapshot {
                state: self.process_state.clone(),
                connection: self.connection_status.clone(),
                cleanup_pending: self.cleanup_pending,
            });
        }
    }

    /// Desktop transition notifications are produced here, on the app's
    /// accepted `apply_state` transitions: the tray's snapshot watch
    /// coalesces intermediates by design, so a notification must never
    /// depend on what the tray happens to observe. Only the desktop error
    /// duplicating the pending-cleanup recovery banner is suppressed; the
    /// notification setting stays with the notifier.
    fn notify_tray_transition(&self, from: &ProcessState, to: &ProcessState) {
        if !transition_notification_allowed(from, to, self.cleanup_pending) {
            return;
        }
        if let Ok(guard) = TRAY_HANDLE.lock()
            && let Some(handle) = guard.as_ref()
        {
            handle.notify_state_change(from, to);
        }
    }

    fn update_status_labels(&self) {
        let (primary, details) = status_texts(&StatusView {
            state: &self.process_state,
            prev_state: &self.status_prev,
            meta: self.connection_status.as_ref(),
            health: self.health.as_ref(),
            dns_failing: self.dns_failing,
            origin: self.connection_origin,
            attempt: self.auto_reconnect_attempts,
        });
        self.status_label.set_text(&primary);
        self.status_details.set_text(&details);
    }

    fn restart_banner_visible(&self) -> bool {
        restart_banner_visible_for_state(self.restart_required, &self.process_state)
    }

    /// Stops the running session without touching the health failover, which
    /// relies on its exclusion and budget surviving into the reconnect.
    fn stop_session(&mut self, sender: &ComponentSender<Self>) {
        let reconnect_pending = self.reconnect_pending;
        self.session_target = session_target_after_stop(self.session_target, reconnect_pending);
        // Keep the launched snapshot until the terminal state applies: the
        // probe gate reads it while the backend tears the TUN routes down.
        self.restart_required = false;
        self.cancel_auto_reconnect();
        match disconnect_plan(self.process_handle.is_some(), self.tun_marker_present()) {
            DisconnectPlan::Stop => {
                self.apply_state(&ProcessState::Stopping);
                // The handle stays: a failed cleanup keeps the session task
                // parked on this generation, and the retry must reach it
                // without minting a new session identity.
                if let Some(handle) = self.process_handle.as_ref()
                    && let Err(err) = handle.stop(stop_reason_for(
                        self.pending_exit,
                        self.health_failover.reconnect_pending,
                        reconnect_pending,
                        self.pending_direct_target.is_some(),
                    ))
                {
                    log::warn!("stop request not delivered: {err:?}");
                }
            }
            DisconnectPlan::Release => {
                self.reconnect_pending = false;
                self.health_failover.reconnect_pending = false;
                // Release first: the probe gate must report an owned state
                // straight through Stopped while routes are still parked.
                self.release_tun_session(sender);
                self.apply_state(&ProcessState::Stopped);
            }
            DisconnectPlan::Nothing => {
                self.reconnect_pending = false;
                self.health_failover.reconnect_pending = false;
                self.show_toast("Not connected");
            }
        }
    }

    // Deliberately leaves `reconnect_pending` alone: restart flows set it right
    // before dispatching Disconnect, and the stopped-state handler runs this
    // cleanup before the flag is consumed. It runs only on terminal states so
    // probes stay gated while routes tear down.
    fn clear_restart_flow(&mut self) {
        self.runtime_snapshot = None;
        self.restart_required = false;
    }

    /// Cancels any pending auto-reconnect and resets the attempt budget. Bumping
    /// the generation invalidates timers that were already scheduled.
    fn cancel_auto_reconnect(&mut self) {
        self.auto_reconnect_attempts = 0;
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
    }

    /// Schedules a bounded retry after the backend gives up (terminal Error),
    /// so a flaky upstream reconnects on its own and can pick a fresh candidate.
    fn schedule_auto_reconnect(&mut self, sender: &ComponentSender<Self>) -> bool {
        if !auto_reconnect_allowed(self.pending_exit, self.auto_reconnect_attempts) {
            log::info!("{}", auto_reconnect_exhausted_line());
            return false;
        }
        self.auto_reconnect_attempts += 1;
        log::info!(
            "{}",
            auto_reconnect_line(self.auto_reconnect_attempts, MAX_AUTO_RECONNECTS)
        );
        let generation = self.reconnect_generation;
        let s = sender.clone();
        glib::timeout_add_local_once(AUTO_RECONNECT_DELAY, move || {
            s.input(AppMsg::AutoReconnect(generation));
        });
        true
    }

    fn tun_marker_present(&self) -> bool {
        v2ray_rs_core::persistence::tun_session_pending(&self.paths).unwrap_or_else(|error| {
            log::warn!("inspect TUN recovery journal: {error}");
            true
        })
    }

    /// Iface and backend an operator recovery must clear: the journal records
    /// what leaked; without one the current settings name the target.
    fn operator_recovery_target(&self) -> (String, BackendType) {
        match v2ray_rs_core::persistence::load_tun_session(&self.paths) {
            Some(session) => (session.iface, session.backend),
            None => (
                self.settings.tun.interface_name.clone(),
                self.settings.backend.backend_type,
            ),
        }
    }

    /// Releases TUN routes left installed by a session that ended without a
    /// clean stop. Takes the lifecycle lock like the startup pass so it cannot
    /// flush routes from under a connection that is starting.
    fn release_tun_session(&mut self, sender: &ComponentSender<Self>) {
        if self.tun_release_in_flight {
            return;
        }
        self.tun_release_in_flight = true;
        self.sync_tun_probe_gate();
        let paths = self.paths.clone();
        let lifecycle = self.tun_lifecycle.clone();
        let s = sender.input_sender().clone();
        tokio::spawn(async move {
            let _lifecycle = lifecycle.lock().await;
            let released = recover_tun_session(&paths, &v2ray_rs_process::helper_path()).await;
            if let Err(failure) = &released {
                s.emit(AppMsg::ShowRecoveryToast(failure.toast()));
            }
            s.emit(AppMsg::TunReleased(released.is_ok()));
        });
    }

    /// True while leftover fail-closed routes are parked with no live
    /// session: the only state where a declined or aborted connect may
    /// release them.
    fn parked_tun_idle(&self) -> bool {
        parked_tun_release(&self.process_state, self.tun_marker_present())
    }

    fn release_parked_tun_if_idle(&mut self, sender: &ComponentSender<Self>) {
        if self.parked_tun_idle() {
            self.release_tun_session(sender);
        }
    }

    fn sync_tun_probe_gate(&mut self) {
        let tun_active = tun_active_for(
            &self.process_state,
            self.runtime_snapshot.as_ref(),
            self.tun_release_in_flight || self.tun_operator_in_flight,
            self.tun_marker_present(),
        );
        self.subscriptions_page
            .emit(SubscriptionsMsg::SetTunActive(tun_active));
    }

    /// Parks the UI in non-retryable recovery: admission stays closed, the
    /// banner carries the detail, and a pending quit is presented its
    /// recovery control instead of closing. Only an explicit force exit
    /// closes from here.
    fn park_recovery(&mut self, detail: &str) {
        self.cleanup_pending = true;
        self.cleanup_recovery = true;
        self.cleanup_error = Some(detail.to_string());
        self.window.set_visible(true);
        self.window.present();
        self.sync_tray_snapshot();
    }

    fn quit(&mut self, sender: &ComponentSender<Self>, signal: bool) {
        if force_exit(self.pending_exit, signal) || (signal && self.persistence_flush.is_some()) {
            log::warn!("quit signal received again while exit is pending, exiting now");
            std::process::exit(1);
        }
        if self.persistence_flush.is_some() || self.settings_flush_wait.is_some() {
            // A quit wins over an in-flight restart flush, but neither
            // continuation may enqueue a second barrier behind this one.
            self.pending_exit = true;
            return;
        }
        self.cancel_auto_reconnect();
        self.pending_exit = true;
        self.quit_flush_abandoned = false;
        self.begin_persistence_flush(sender, PersistenceKind::Quit);
    }

    /// Runs the quit state machine once every earlier workspace transaction
    /// and the pending settings edit are durable.
    fn finish_quit(&mut self, sender: &ComponentSender<Self>) {
        if self.quit_flush_abandoned {
            // A teardown failed while this quit was flushing; it already
            // presented the recovery control. The next ordinary quit retries.
            self.quit_flush_abandoned = false;
            self.window.set_visible(true);
            self.window.present();
            return;
        }
        if self.cleanup_pending {
            // A pending quit waits with the session's recovery control, not a
            // second stop: the parked cleanup owns this state, and repeated
            // ordinary quits only re-present it.
            self.window.set_visible(true);
            self.window.present();
            return;
        }
        if let Some((_, error)) = self.settings_save_error.take() {
            // An earlier asynchronous write failed after the barrier was
            // queued: closing now would hide an unsaved edit. Report once;
            // the next quit is not blocked by a failure already surfaced.
            self.pending_exit = false;
            self.show_toast(&format!(
                "Failed to save settings: {error}. Your edits were not saved"
            ));
            self.window.set_visible(true);
            self.window.present();
            return;
        }
        if self.tun_release_in_flight || self.tun_operator_in_flight {
            return;
        }
        let plan = quit_plan(
            self.process_handle.is_some(),
            &self.process_state,
            self.tun_marker_present(),
        );
        log::info!("{}", quit_line(&plan));
        match plan {
            QuitPlan::Stop => {
                // Borrowed like Disconnect: a parked-cleanup retry still
                // needs this handle, and only a terminal state clears it.
                if let Some(handle) = self.process_handle.as_ref()
                    && let Err(err) = handle.stop(StopReason::AppQuit)
                {
                    log::warn!("stop request not delivered: {err:?}");
                    // An undeliverable first stop is loss of the
                    // controller, not a successful quit: no terminal
                    // event will arrive. Park in non-retryable recovery
                    // with the quit still pending — only an explicit
                    // force exit closes now.
                    self.park_recovery(&tr(
                        "the session task has exited; the stop request could not be delivered",
                    ));
                    self.show_toast(&tr("Quit failed: the connection could not be stopped"));
                }
            }
            QuitPlan::AwaitStopped => {}
            QuitPlan::Release => self.release_tun_session(sender),
            QuitPlan::Exit => self.window.destroy(),
        }
    }

    fn take_pending_settings(&mut self) -> Option<PendingSettings> {
        if let Some(id) = self.settings_debounce.take() {
            id.remove();
        }
        self.pending_settings.take()
    }

    fn next_settings_seq(&mut self) -> u64 {
        self.settings_seq = self.settings_seq.wrapping_add(1);
        self.settings_seq
    }

    /// Records the newest failed settings transaction. Only a newer one may
    /// replace the detail an unsaved edit still owns.
    fn note_settings_failed(&mut self, seq: u64, error: &str) {
        if self
            .settings_save_error
            .as_ref()
            .is_none_or(|(failed, _)| *failed <= seq)
        {
            self.settings_save_error = Some((seq, error.to_string()));
        }
    }

    /// Clears the failure clock when a transaction that carries the same or
    /// newer dialog state becomes durable.
    fn note_settings_saved(&mut self, seq: u64) {
        if self
            .settings_save_error
            .as_ref()
            .is_some_and(|(failed, _)| *failed <= seq)
        {
            self.settings_save_error = None;
        }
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
        self.geodata_service
            .update(GeodataRefreshConfig::from_settings(
                &self.paths,
                &self.settings,
                rules,
                &subscriptions,
            ));
        self.restart_required = self.check_restart_required();
        if self.process_handle.is_none() && !self.pending_exit {
            self.regenerate_config_disconnected(sender);
        }
    }

    /// Enqueues the pending settings edit followed by a barrier, then resumes
    /// `kind` after the writer resolves both. The GTK loop stays free while
    /// the disk operation runs.
    fn begin_persistence_flush(&mut self, sender: &ComponentSender<Self>, kind: PersistenceKind) {
        let pending = self.take_pending_settings().map(|pending| {
            let seq = self.next_settings_seq();
            let PendingSettings {
                dialog_id,
                revision,
                settings,
            } = pending;
            let receipt = self.store.enqueue_update_settings(move |committed| {
                *committed = keep_last_success(settings, committed);
            });
            (seq, dialog_id, revision, receipt)
        });
        // A routing draft staged behind an in-flight write would otherwise be
        // enqueued after this barrier and lost with the window. Queue it now,
        // in submission order, so the barrier covers it.
        if let Some(rules) = self.pending_routing.take() {
            self.enqueue_routing_save(rules, sender);
        }
        // A barrier is a no-op transaction: it reports its own success even
        // when an earlier accepted edit failed. Carry that failure into the
        // quit so a save error never hides behind a later write.
        let earlier_error = if pending.is_some() {
            // The pending transaction carries the same dialog state and its
            // own receipt reports the outcome.
            None
        } else {
            self.settings_save_error.clone()
        };
        let barrier = self.store.enqueue_barrier();
        // Accepted edits still in flight resolve after this barrier's job but
        // may report their result in a later GLib poll. Remember the highest
        // covered order so the flush waits for those receipts instead of
        // treating the no-op barrier's own success as durability.
        let awaiting = self.settings_writes_in_flight.iter().next_back().copied();
        self.persistence_flush = Some(kind);
        let s = sender.input_sender().clone();
        glib::spawn_future_local(async move {
            let mut committed = None;
            let mut seq = None;
            let mut dialog = None;
            let mut error = None;
            if let Some((order, dialog_id, revision, receipt)) = pending {
                seq = Some(order);
                dialog = Some((dialog_id, revision));
                match receipt.await {
                    Ok(Ok(((), settings))) => committed = Some(settings),
                    Ok(Err(err)) => error = Some(err.to_string()),
                    Err(_) => error = Some("workspace writer stopped".to_string()),
                }
            }
            match barrier.await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if error.is_none() {
                        error = Some(err.to_string());
                    }
                }
                Err(_) => {
                    if error.is_none() {
                        error = Some("workspace writer stopped".to_string());
                    }
                }
            }
            if error.is_none()
                && let Some((_, earlier)) = earlier_error
            {
                error = Some(earlier);
            }
            s.emit(AppMsg::PersistenceFlushed {
                kind,
                committed,
                seq,
                dialog,
                awaiting,
                error,
            });
        });
    }

    /// Reports an accepted settings edit that could not be persisted and keeps
    /// the interactive window in front of the user.
    fn report_unsaved_settings(&mut self, error: &str) {
        log::error!("save settings: {error}");
        self.pending_exit = false;
        self.show_toast(&format!(
            "Failed to save settings: {error}. Your edits were not saved"
        ));
        self.window.set_visible(true);
        self.window.present();
    }

    /// Resumes quit or restart work once its barrier and every accepted
    /// settings receipt it covers have resolved.
    fn resume_persistence_flush(&mut self, sender: &ComponentSender<Self>, kind: PersistenceKind) {
        if let Some((_, error)) = self.settings_save_error.take() {
            self.report_unsaved_settings(&error);
            return;
        }
        match kind {
            PersistenceKind::Quit => self.quit_after_flush(sender),
            PersistenceKind::Restart => {
                if self.pending_exit {
                    self.quit_after_flush(sender);
                    return;
                }
                self.restart_required = false;
                self.reconnect_pending = true;
                sender.input(AppMsg::Disconnect);
            }
        }
    }

    fn quit_after_flush(&mut self, sender: &ComponentSender<Self>) {
        // Edits accepted while the barrier was in flight still belong to
        // this quit, and their receipts must resolve before it closes.
        if self.pending_settings.is_some()
            || self.settings_debounce.is_some()
            || !self.settings_writes_in_flight.is_empty()
        {
            self.begin_persistence_flush(sender, PersistenceKind::Quit);
        } else {
            self.finish_quit(sender);
        }
    }

    /// Continues a quit or restart whose barrier resolved early, once the
    /// accepted settings receipts it covers are observed.
    fn resume_deferred_flush(&mut self, sender: &ComponentSender<Self>) {
        let Some(wait) = self.settings_flush_wait.as_ref() else {
            return;
        };
        if self
            .settings_writes_in_flight
            .iter()
            .any(|seq| *seq <= wait.through)
        {
            return;
        }
        let kind = wait.kind;
        self.settings_flush_wait = None;
        self.resume_persistence_flush(sender, kind);
    }

    fn commit_settings(
        &mut self,
        dialog_id: u64,
        revision: u64,
        settings: AppSettings,
        sender: &ComponentSender<Self>,
    ) {
        let seq = self.next_settings_seq();
        self.settings_writes_in_flight.insert(seq);
        let receipt = self.store.enqueue_update_settings(move |committed| {
            *committed = keep_last_success(settings, committed);
        });
        let s = sender.input_sender().clone();
        glib::spawn_future_local(async move {
            let result = match receipt.await {
                Ok(Ok(((), settings))) => Ok(settings),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("workspace writer stopped".to_string()),
            };
            s.emit(AppMsg::SettingsCommitted {
                seq,
                dialog: Some((dialog_id, revision)),
                result,
            });
        });
    }

    fn flush_pending_settings(&mut self, sender: &ComponentSender<Self>) {
        if self.persistence_flush.is_some() {
            // The quit or restart flush re-checks pending edits when it
            // finishes; a second writer barrier would only delay it.
            return;
        }
        if let Some(pending) = self.take_pending_settings() {
            self.commit_settings(
                pending.dialog_id,
                pending.revision,
                pending.settings,
                sender,
            );
        }
    }

    /// Adopts a committed snapshot only when it is newer than the applied
    /// one. Receipts can be polled in any order, but submissions reach the
    /// writer in sequence, so an older completion must never roll back the UI.
    fn adopt_committed_settings(&mut self, seq: u64, committed: &AppSettings) -> bool {
        if seq <= self.settings_applied_seq {
            return false;
        }
        self.settings_applied_seq = seq;
        self.settings = committed.clone();
        true
    }

    fn sync_settings_dependents(&mut self) {
        update_tray_notification_setting(self.settings.notifications_enabled);
        self.geodata_service
            .update(GeodataRefreshConfig::from_settings(
                &self.paths,
                &self.settings,
                &self.store.load_routing_rules().unwrap_or_default(),
                &self.store.load_subscriptions().unwrap_or_default(),
            ));
        self.subscriptions_page
            .emit(SubscriptionsMsg::SyncSettings {
                auto_update_enabled: self.settings.auto_update_subscriptions,
                auto_update_interval_secs: self.settings.subscription_update_interval_secs,
                backend_type: self.settings.backend.backend_type,
                binary_path: self.settings.backend.binary_path.clone(),
                real_delay_settings: self.settings.real_delay.clone(),
            });
        self.restart_required = self.check_restart_required();
    }

    /// Serializes routing edits: only one write is in flight, and the latest
    /// candidate replaces any older pending one, so the final durable rules
    /// match the final editor state.
    fn enqueue_routing_save(&mut self, rules: RoutingRuleSet, sender: &ComponentSender<Self>) {
        self.routing_save_in_flight = true;
        let receipt = self.store.enqueue_save_routing_rules(rules);
        let s = sender.input_sender().clone();
        glib::spawn_future_local(async move {
            let result = match receipt.await {
                Ok(Ok(rules)) => Ok(rules),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("workspace writer stopped".to_string()),
            };
            s.emit(AppMsg::RoutingPersisted(result));
        });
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
        if runtime_process_active(&self.process_state) {
            self.restart_required = self.check_restart_required();
        } else {
            self.regenerate_config_disconnected(sender);
        }
    }

    fn handle_subscription_changed(&mut self, sender: &ComponentSender<Self>) {
        let subscriptions = match self.store.load_subscriptions() {
            Ok(s) => s,
            Err(err) => {
                log::warn!("load subscriptions: {err}");
                self.has_active_nodes = false;
                return;
            }
        };
        let manual_nodes = self.store.load_manual_nodes_or_default();

        self.has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);

        self.geodata_service
            .update(GeodataRefreshConfig::from_settings(
                &self.paths,
                &self.settings,
                &self.store.load_routing_rules().unwrap_or_default(),
                &subscriptions,
            ));

        if runtime_process_active(&self.process_state) {
            self.restart_required = self.check_restart_required_with(&subscriptions, &manual_nodes);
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
        if !runtime_process_active(&self.process_state) {
            return false;
        }
        let Some(snapshot) = &self.runtime_snapshot else {
            return false;
        };

        let current_rules = match self.store.load_routing_rules() {
            Ok(rules) => rules,
            Err(_) => return false,
        };

        snapshot.diverges_from(&self.settings, &current_rules, manual_nodes, subscriptions)
    }

    fn refresh_has_active_nodes(&mut self) {
        let subscriptions = match self.store.load_subscriptions() {
            Ok(subscriptions) => subscriptions,
            Err(err) => {
                log::warn!("load subscriptions for active state: {err}");
                self.has_active_nodes = false;
                return;
            }
        };
        let manual_nodes = match self.store.load_manual_nodes() {
            Ok(manual_nodes) => manual_nodes,
            Err(err) => {
                log::warn!("load manual nodes for active state: {err}");
                self.has_active_nodes = subscriptions.iter().any(Subscription::has_enabled_nodes);
                return;
            }
        };
        self.has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);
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
        let planner = ConnectionPlanner::new(
            self.settings.auto_resolve_strategy,
            self.settings.last_success.clone(),
            self.load_latency_snapshot_or_default(),
        )
        .with_real_delay_for_lowest_latency(self.settings.real_delay.use_for_lowest_latency);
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
            &self.settings,
        );
        let mut nodes = vec![candidate.node.clone()];
        nodes.extend(v2ray_rs_core::resolve::resolve_via_nodes(
            &mut effective_rules,
            subscriptions,
            manual_nodes,
        ));

        let tun_enabled = self.settings.backend.backend_type == BackendType::SingBox
            && effective_settings.tun.enabled;
        let tun_iface = effective_settings.tun.interface_name.clone();
        if !self.regen.request() {
            log::debug!("config regeneration already in flight, coalescing request");
            return;
        }

        let settings = self.settings.clone();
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
        let binary_path = match &self.settings.backend.binary_path {
            Some(p) if p.exists() => p.clone(),
            Some(p) => {
                self.show_toast(&format!(
                    "Backend binary not found at {} — check Preferences",
                    p.display()
                ));
                return Err("backend binary missing".into());
            }
            None => {
                self.show_toast("No backend binary configured — check Preferences");
                return Err("no backend binary configured".into());
            }
        };

        let host_has_ipv6 = v2ray_rs_process::host_has_ipv6();
        if tun_ipv6_unavailable(
            &self.settings.tun,
            self.settings.backend.backend_type,
            host_has_ipv6,
        ) {
            self.show_toast(TUN_IPV6_DISABLED);
            return Err(TUN_IPV6_DISABLED.into());
        }

        if let Some(warning) = crate::connection::v2ray_tun_warning(&self.settings) {
            self.show_toast(&warning);
        }

        let rules = match self.store.load_routing_rules() {
            Ok(rules) => rules,
            Err(err) => {
                self.show_toast(&format!("Failed to load routing rules: {err}"));
                return Err(err.to_string());
            }
        };
        let enabled_rules: Vec<_> = rules.enabled_rules().cloned().collect();

        let candidate_subscriptions: Vec<Subscription> = subscriptions
            .iter()
            .filter(|s| {
                candidates.iter().any(|c| match c.node_ref {
                    ConnectionNodeRef::Subscription {
                        subscription_id, ..
                    } => subscription_id == s.id,
                    ConnectionNodeRef::Manual { .. } => false,
                })
            })
            .cloned()
            .collect();
        let geodata = GeodataManager::new(&self.paths);
        if missing_geodata(
            self.settings.backend.backend_type,
            &enabled_rules,
            &candidate_subscriptions,
            &self.settings.dns,
            geodata.geoip_path().exists(),
            geodata.geosite_path().exists(),
        ) {
            let toast = adw::Toast::builder()
                .title("GeoIP/GeoSite rules need geodata that has not been downloaded")
                .button_label("Download geodata")
                .build();
            let s = sender.input_sender().clone();
            toast.connect_button_clicked(move |_| s.emit(AppMsg::DownloadGeodata));
            self.toast_overlay.add_toast(toast);
            return Err("geodata not downloaded".into());
        }

        log::info!(
            "{}",
            connect_line(
                origin,
                direct,
                self.settings.auto_resolve_strategy,
                candidates.len(),
                candidates
                    .iter()
                    .any(|c| uses_imported_profile(&c.node_ref, &subscriptions)),
            )
        );

        let connection_subscriptions = subscriptions.clone();
        let connection_manual_nodes = manual_nodes.clone();
        self.connection_generation = self.connection_generation.wrapping_add(1);
        self.grant_generation = None;
        self.degraded_generation = None;
        let generation = self.connection_generation;

        self.runtime_snapshot = Some(RuntimeConfigSnapshot {
            backend_type: self.settings.backend.backend_type,
            binary_path: self.settings.backend.binary_path.clone(),
            config_output_dir: self.settings.backend.config_output_dir.clone(),
            socks_port: self.settings.socks_port,
            http_port: self.settings.http_port,
            listen_address: self.settings.listen_address.clone(),
            dns: self.settings.dns.clone(),
            routing: rules,
            manual_nodes,
            subscriptions,
            auto_resolve_strategy: self.settings.auto_resolve_strategy,
            use_real_delay_for_lowest_latency: self.settings.real_delay.use_for_lowest_latency,
            tun: self.settings.tun.clone(),
            antidpi: self.settings.antidpi.clone(),
            idle_timeout_secs: self.settings.idle_timeout_secs,
            ws_heartbeat_secs: self.settings.ws_heartbeat_secs,
            tcp_keepalive_secs: self.settings.tcp_keepalive_secs,
            logging: self.settings.logging,
            timestamp: chrono::Utc::now().timestamp(),
        });

        let writer = ConfigWriter::new(&self.settings, &self.paths);
        let pid_path = self.paths.pid_file_path();
        let geodata_dir = self.paths.geodata_dir();

        self.connection_origin = origin;
        self.apply_state(&ProcessState::Starting);
        // A fresh connect replacing a live session is not a crash respawn.
        if matches!(self.status_prev, ProcessState::Running) {
            self.status_prev = ProcessState::Stopped;
            self.update_status_labels();
        }
        self.logs_page.emit(LogsMsg::SetRunning(true));
        self.logs_page.emit(LogsMsg::Clear);

        let settings = self.settings.clone();
        let handle = crate::connection::spawn(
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
                last_good_pins: self.last_good_pins.clone(),
            },
            sender.input_sender().clone(),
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
                                set_visible: model.cleanup_pending,

                                adw::Banner {
                                    set_hexpand: true,
                                    #[watch]
                                    set_title: &cleanup_banner_title(
                                        model.cleanup_recovery,
                                        model.cleanup_error.as_deref(),
                                    ),
                                    set_button_label: Some(&tr("Retry cleanup")),
                                    #[watch]
                                    set_revealed: model.cleanup_pending,

                                    connect_button_clicked[sender] => move |_| {
                                        sender.input(AppMsg::RetryCleanup);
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
                                set_icon_name: if model.connected {
                                    "network-wired-disconnected-symbolic"
                                } else {
                                    "network-wired-symbolic"
                                },
                                #[watch]
                                set_label: &tr(if model.connected { "Disconnect" } else { "Connect" }),
                            },
                            #[watch]
                            set_sensitive: model.button_sensitive
                                && !model.cleanup_pending
                                && (model.connected || model.has_active_nodes),
                            #[watch]
                            set_tooltip_text: Some(&tr(if !model.connected && !model.has_active_nodes {
                                "No enabled proxy nodes"
                            } else if model.connected {
                                "Disconnect from proxy"
                            } else {
                                "Connect to proxy"
                            })),
                            #[watch]
                            set_css_classes: &["pill", if model.connected { "destructive-action" } else { "suggested-action" }],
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
            tray_action_rx,
        } = init;
        if let Some(mut rx) = tray_action_rx {
            let s = sender.input_sender().clone();
            glib::spawn_future_local(async move {
                while let Some(action) = rx.recv().await {
                    match action {
                        TrayAction::ShowWindow => s.emit(AppMsg::TrayShowWindow),
                        TrayAction::Quit => s.emit(AppMsg::TrayQuit),
                        TrayAction::Connect => s.emit(AppMsg::Connect(ConnectOrigin::User)),
                        TrayAction::Disconnect => s.emit(AppMsg::Disconnect),
                    }
                }
            });
        }

        let WarmResult {
            settings,
            subscriptions,
            manual_nodes,
            routing_rules,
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
        if let Err(err) = latency {
            log::warn!("load latency snapshot for init: {err}");
        }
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
                if let Err(failure) =
                    recover_tun_session(&bg_paths, &v2ray_rs_process::helper_path()).await
                {
                    s.emit(AppMsg::ShowRecoveryToast(failure.toast()));
                }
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

        let show_wizard = settings_load_error.is_none() && !settings.onboarding_complete;

        let subscriptions_page = SubscriptionsPage::builder()
            .launch((store.clone(), settings.clone()))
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
            });

        let nodes_page = NodesPage::builder()
            .launch((store.clone(), settings.clone()))
            .forward(sender.input_sender(), |msg| match msg {
                NodesOutput::ActiveNodesChanged(has) => AppMsg::ActiveNodesChanged(has),
                NodesOutput::NodesChanged => AppMsg::ManualNodesChanged,
                NodesOutput::ConnectNode(node_id) => AppMsg::ConnectToNode(
                    ConnectionNodeRef::Manual { node_id },
                    ConnectOrigin::User,
                ),
                NodesOutput::Notice(message) => AppMsg::ShowToast(message),
            });

        let logs_page = LogsPage::builder().launch(()).detach();

        let wizard = OnboardingWizard::builder()
            .launch(settings.clone())
            .forward(sender.input_sender(), |msg| match msg {
                crate::wizard::WizardOutput::Complete {
                    settings,
                    subscription,
                } => AppMsg::OnboardingComplete(settings, subscription),
            });

        let toast_overlay = adw::ToastOverlay::new();
        let status_label = gtk::Label::new(None);
        let status_details = gtk::Label::new(None);

        let has_active_nodes = active_nodes_available(&subscriptions, &manual_nodes);
        let (geodata_toasts, mut geodata_toast_rx) =
            tokio::sync::mpsc::unbounded_channel::<String>();
        let geodata_service = GeodataRefreshService::spawn(
            GeodataRefreshConfig::from_settings(&paths, &settings, &routing_rules, &subscriptions),
            geodata_toasts,
        );
        let geodata_toast_forwarder = sender.clone();
        tokio::spawn(async move {
            while let Some(toast) = geodata_toast_rx.recv().await {
                geodata_toast_forwarder.input(AppMsg::ShowToast(toast));
            }
        });

        let model = App {
            settings,
            paths,
            store,
            subscriptions_page,
            nodes_page,
            logs_page,
            show_wizard,
            settings_load_error,
            wizard,
            window: root.clone(),
            process_handle: None,
            cleanup_pending: false,
            cleanup_recovery: false,
            cleanup_error: None,
            degraded_generation: None,
            tun_lifecycle,
            connection_generation: 0,
            grant_generation: None,
            last_good_pins: Vec::new(),
            process_state: ProcessState::Stopped,
            health: None,
            dns_failing: false,
            health_failover: HealthFailover::default(),
            reconnect_pending: false,
            connected: false,
            button_sensitive: true,
            has_active_nodes,
            connection_status: None,
            status_label: status_label.clone(),
            status_details: status_details.clone(),
            toast_overlay: toast_overlay.clone(),
            preferences_dialog: None,
            config_preview: None,
            runtime_snapshot: None,
            restart_required: false,
            current_view: 0,
            geodata_service,
            pending_exit: false,
            pending_direct_target: None,
            deferred_connect: None,
            session_target: None,
            settings_debounce: None,
            pending_settings: None,
            settings_seq: 0,
            settings_applied_seq: 0,
            settings_save_error: None,
            settings_writes_in_flight: BTreeSet::new(),
            settings_flush_wait: None,
            preferences_dialog_id: 0,
            persistence_flush: None,
            quit_flush_abandoned: false,
            routing_save_in_flight: false,
            pending_routing: None,
            auto_reconnect_attempts: 0,
            status_prev: ProcessState::Stopped,
            connection_origin: ConnectOrigin::User,
            reconnect_generation: 0,
            tun_release_in_flight: false,
            tun_operator_in_flight: false,
            regen: RegenScheduler::default(),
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
        match msg {
            AppMsg::OnboardingComplete(settings, subscription) => {
                let seq = self.next_settings_seq();
                let receipt = self.store.enqueue_save_settings(settings);
                let s = sender.input_sender().clone();
                glib::spawn_future_local(async move {
                    let result = match receipt.await {
                        Ok(Ok(settings)) => Ok(settings),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    s.emit(AppMsg::OnboardingCommitted {
                        seq,
                        subscription,
                        result,
                    });
                });
            }
            AppMsg::OnboardingCommitted {
                seq,
                subscription,
                result,
            } => match result {
                Ok(settings) => {
                    self.note_settings_saved(seq);
                    if self.adopt_committed_settings(seq, &settings) {
                        self.sync_settings_dependents();
                    }
                    self.show_wizard = false;
                    self.settings_load_error = None;
                    self.nodes_page.emit(NodesMsg::Reload);
                    if let Some((name, source)) = subscription {
                        let source_input = match source {
                            SubscriptionSource::Url { url } => SubscriptionSourceInput::Url(url),
                            SubscriptionSource::File { path } => {
                                SubscriptionSourceInput::File(path)
                            }
                        };
                        self.subscriptions_page
                            .emit(SubscriptionsMsg::AddSubscription(name, source_input));
                    }
                }
                Err(err) => {
                    log::error!("save settings: {err}");
                    self.note_settings_failed(seq, &err);
                    self.show_toast(&onboarding_persist_error_message(&err));
                }
            },
            AppMsg::SettingsChanged(dialog_id, revision, settings) => {
                if let Some(id) = self.settings_debounce.take() {
                    id.remove();
                }
                self.pending_settings = Some(PendingSettings {
                    dialog_id,
                    revision,
                    settings: settings.clone(),
                });
                let s = sender.clone();
                self.settings_debounce = Some(glib::timeout_add_local_once(
                    std::time::Duration::from_millis(300),
                    move || s.input(AppMsg::FlushSettings(dialog_id, revision, settings)),
                ));
            }
            AppMsg::FlushSettings(dialog_id, revision, settings) => {
                self.settings_debounce = None;
                self.pending_settings = None;
                self.commit_settings(dialog_id, revision, settings, &sender);
            }
            AppMsg::SettingsCommitted {
                seq,
                dialog,
                result,
            } => {
                self.settings_writes_in_flight.remove(&seq);
                match result {
                    Ok(settings) => {
                        self.note_settings_saved(seq);
                        if self.adopt_committed_settings(seq, &settings) {
                            self.sync_settings_dependents();
                            if self.process_handle.is_none() {
                                self.regenerate_config_disconnected(&sender);
                            }
                        }
                    }
                    Err(err) => {
                        log::error!("save settings: {err}");
                        self.note_settings_failed(seq, &err);
                        // A pending quit or a flush that is still covering
                        // this receipt reports the unsaved edit once when it
                        // resumes; a second toast here would double-post.
                        let reported_by_flush = self.pending_exit
                            || self.persistence_flush.is_some()
                            || self
                                .settings_flush_wait
                                .as_ref()
                                .is_some_and(|wait| seq <= wait.through);
                        if !reported_by_flush {
                            self.show_toast(&format!("Failed to save settings: {err}"));
                        }
                        // The dialog shows the last committed snapshot again
                        // only when the rejected write is that same dialog's
                        // latest accepted edit. A closed or reopened dialog has
                        // a new identity, so a stale rollback never touches it.
                        if let Some((dialog_id, revision)) = dialog
                            && self.preferences_dialog_id == dialog_id
                            && let Some(prefs) = &self.preferences_dialog
                        {
                            prefs.reconcile_settings_if_current(&self.settings, revision);
                        }
                    }
                }
                self.resume_deferred_flush(&sender);
            }
            AppMsg::LastSuccessCommitted { seq, result } => match result {
                Ok(settings) => {
                    self.adopt_committed_settings(seq, &settings);
                }
                Err(err) => log::error!("save settings: {err}"),
            },
            AppMsg::SettingsReset { seq, result } => match result {
                Ok(settings) => {
                    self.note_settings_saved(seq);
                    self.adopt_committed_settings(seq, &settings);
                    self.settings_load_error = None;
                    self.show_wizard = true;
                    self.wizard
                        .emit(crate::wizard::WizardMsg::ResetSettings(Box::new(
                            self.settings.clone(),
                        )));
                    self.sync_settings_dependents();
                }
                Err(err) => {
                    self.show_toast(&format!("Failed to reset settings: {err}"));
                }
            },
            AppMsg::RoutingPersisted(result) => {
                self.routing_save_in_flight = false;
                match result {
                    Ok(rules) => {
                        log::info!("Routing rules changed");
                        self.apply_routing_commit(&rules, &sender);
                    }
                    Err(err) => {
                        log::error!("save routing rules: {err}");
                        self.show_toast(&format!("Failed to save routing rules: {err}"));
                        // Settle the editor on the last durable set: a draft
                        // must never be presented as persisted.
                        let committed = self.last_committed_routing();
                        self.settle_routing_editor(&committed);
                    }
                }
                if let Some(next) = self.pending_routing.take() {
                    self.enqueue_routing_save(next, &sender);
                }
            }
            AppMsg::RoutingResetCommitted(rules) => {
                // The preferences page already performed the durable reset;
                // this only settles the dependent state.
                self.apply_routing_commit(&rules, &sender);
            }
            AppMsg::PersistenceFlushed {
                kind,
                committed,
                seq,
                dialog,
                awaiting,
                error,
            } => {
                self.persistence_flush = None;
                if let (Some(settings), Some(seq)) = (committed, seq) {
                    self.note_settings_saved(seq);
                    self.adopt_committed_settings(seq, &settings);
                }
                if let Some(error) = error {
                    self.note_settings_failed(seq.unwrap_or(self.settings_seq), &error);
                    if let Some((dialog_id, revision)) = dialog
                        && self.preferences_dialog_id == dialog_id
                        && let Some(prefs) = &self.preferences_dialog
                    {
                        prefs.reconcile_settings_if_current(&self.settings, revision);
                    }
                    self.report_unsaved_settings(&error);
                    return;
                }
                // The barrier is a no-op transaction: it succeeded even when
                // an accepted edit it covers failed. Wait for those receipts
                // before treating the quit or restart as durable.
                if let Some(through) = awaiting
                    && self
                        .settings_writes_in_flight
                        .iter()
                        .any(|in_flight| *in_flight <= through)
                {
                    self.settings_flush_wait = Some(SettingsFlushWait { kind, through });
                    return;
                }
                self.resume_persistence_flush(&sender, kind);
            }
            AppMsg::ActiveNodesChanged(_has) => {
                self.refresh_has_active_nodes();
            }
            AppMsg::ShowToast(message) => {
                self.show_toast(&message);
            }
            AppMsg::OfferSubscriptionRefresh {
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
            AppMsg::RefreshSubscription(subscription_id) => {
                self.subscriptions_page
                    .emit(SubscriptionsMsg::UpdateSubscription(subscription_id));
            }
            AppMsg::ShowRecoveryToast(message) => {
                self.show_recovery_toast(&message, &sender);
            }
            AppMsg::ConfirmRecoverTunOperator => {
                let (iface, _) = self.operator_recovery_target();
                if self.tun_release_in_flight
                    || self.tun_operator_in_flight
                    || self.process_handle.is_some()
                {
                    self.show_toast("Stop the connection before recovering TUN routes");
                    return;
                }
                show_recover_tun_dialog(&self.window, &iface, &sender);
            }
            AppMsg::RecoverTunOperator => {
                if self.tun_release_in_flight
                    || self.tun_operator_in_flight
                    || self.process_handle.is_some()
                {
                    self.show_toast("Stop the connection before recovering TUN routes");
                    return;
                }
                let (iface, backend) = self.operator_recovery_target();
                self.tun_operator_in_flight = true;
                self.sync_tun_probe_gate();
                let paths = self.paths.clone();
                let lifecycle = self.tun_lifecycle.clone();
                let s = sender.input_sender().clone();
                tokio::spawn(async move {
                    // Operator recovery flushes routing state wholesale, so it
                    // serializes behind any session lifecycle like the startup
                    // recovery pass does.
                    let _lifecycle = lifecycle.lock().await;
                    let run = v2ray_rs_process::operator_recover(
                        &v2ray_rs_process::helper_path(),
                        &iface,
                        backend,
                    )
                    .await;
                    let result = finish_operator_recovery(&paths, &iface, run);
                    let recovered = result.is_ok();
                    match result {
                        Ok(()) => s.emit(AppMsg::ShowToast("TUN routes recovered".into())),
                        Err(error) => s.emit(AppMsg::ShowToast(error)),
                    }
                    s.emit(AppMsg::TunOperatorRecovered(recovered));
                });
            }
            AppMsg::TunOperatorRecovered(recovered) => {
                self.tun_operator_in_flight = false;
                self.sync_tun_probe_gate();
                if self.pending_exit {
                    if self.persistence_flush.is_some() {
                        return;
                    }
                    self.pending_exit = false;
                    self.window.destroy();
                    return;
                }
                if recovered {
                    if let Some(deferred) = self.deferred_connect.take() {
                        sender.input(deferred.into_msg());
                    }
                } else {
                    // The journal survives a failed recovery: a queued connect
                    // must not start over the leaked state.
                    self.deferred_connect = None;
                }
            }
            AppMsg::DownloadGeodata => {
                let paths = self.paths.clone();
                let backend = self.settings.backend.backend_type;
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
            AppMsg::ToggleConnection => {
                if self.connected {
                    sender.input(AppMsg::Disconnect);
                } else if cleanup_blocks_new_session(self.cleanup_pending) {
                    // The retry action owns the parked session until its
                    // cleanup succeeds.
                } else {
                    sender.input(AppMsg::Connect(ConnectOrigin::User));
                }
            }
            AppMsg::Connect(origin) => {
                if matches!(self.process_state, ProcessState::Stopping) {
                    self.deferred_connect = Some(DeferredConnect::Plan(origin));
                    return;
                }
                if cleanup_blocks_new_session(self.cleanup_pending) {
                    return;
                }
                if self.process_handle.is_some() {
                    return;
                }
                if self.tun_release_in_flight || self.tun_operator_in_flight {
                    // Route release or operator recovery owns the host right
                    // now; replay the request once it finishes cleanly.
                    if cancels_auto_reconnect(origin) {
                        self.cancel_auto_reconnect();
                    }
                    self.deferred_connect = Some(DeferredConnect::Plan(origin));
                    return;
                }
                // A connect that cannot reuse the parked fail-closed journal
                // must not start over parked routes: a non-TUN connect or a
                // differently configured TUN connect releases first and
                // replays after success.
                if self.parked_tun_idle()
                    && (!connect_carries_tun(&self.settings)
                        || parked_tun_conflicts(
                            &self.settings,
                            v2ray_rs_core::persistence::load_tun_session(&self.paths).as_ref(),
                        ))
                {
                    if cancels_auto_reconnect(origin) {
                        self.cancel_auto_reconnect();
                    }
                    self.deferred_connect = Some(DeferredConnect::Plan(origin));
                    self.release_tun_session(&sender);
                    return;
                }

                let subscriptions = match self.store.load_subscriptions() {
                    Ok(subscriptions) => subscriptions,
                    Err(err) => {
                        self.show_toast(&format!("Failed to load subscriptions: {err}"));
                        self.release_parked_tun_if_idle(&sender);
                        return;
                    }
                };
                let manual_nodes = match self.store.load_manual_nodes() {
                    Ok(manual_nodes) => manual_nodes,
                    Err(err) => {
                        self.show_toast(&format!("Failed to load manual nodes: {err}"));
                        self.release_parked_tun_if_idle(&sender);
                        return;
                    }
                };
                let (snapshot, _pruned) =
                    self.load_pruned_latency_snapshot(&subscriptions, &manual_nodes);

                let planner = ConnectionPlanner::new(
                    self.settings.auto_resolve_strategy,
                    self.settings.last_success.clone(),
                    snapshot,
                )
                .with_real_delay_for_lowest_latency(
                    self.settings.real_delay.use_for_lowest_latency,
                );
                if cancels_auto_reconnect(origin) {
                    self.health_failover.cancel();
                }
                let planned = planner.plan(&subscriptions, &manual_nodes);
                self.health_failover.candidates = planned.len();
                let candidates = exclude_candidate(planned, self.health_failover.excluded.take());

                if candidates.is_empty() {
                    self.show_toast(
                        "No enabled proxy nodes — add a subscription or manual node first",
                    );
                    self.release_parked_tun_if_idle(&sender);
                    return;
                }

                if cancels_auto_reconnect(origin) {
                    self.cancel_auto_reconnect();
                }
                if self
                    .start_connection(
                        origin,
                        false,
                        candidates,
                        subscriptions,
                        manual_nodes,
                        &sender,
                    )
                    .is_err()
                {
                    self.release_parked_tun_if_idle(&sender);
                }
                self.session_target = None;
            }
            AppMsg::ConnectToNode(target, origin) => {
                if cleanup_blocks_new_session(self.cleanup_pending) {
                    return;
                }
                if matches!(self.process_state, ProcessState::Stopping) {
                    self.deferred_connect = Some(DeferredConnect::Node(target, origin));
                    return;
                }
                if self.tun_release_in_flight || self.tun_operator_in_flight {
                    // Route release or operator recovery owns the host right
                    // now; replay the request once it finishes cleanly.
                    if cancels_auto_reconnect(origin) {
                        self.cancel_auto_reconnect();
                    }
                    self.deferred_connect = Some(DeferredConnect::Node(target, origin));
                    return;
                }
                // Resolve the requested node before touching any connection state.
                // An invalid target must toast and exit without canceling reconnects,
                // setting a pending target, or tearing down an existing session.
                let subscriptions = match self.store.load_subscriptions() {
                    Ok(subscriptions) => subscriptions,
                    Err(err) => {
                        self.show_toast(&format!("Failed to load subscriptions: {err}"));
                        self.release_parked_tun_if_idle(&sender);
                        return;
                    }
                };
                let manual_nodes = match self.store.load_manual_nodes() {
                    Ok(manual_nodes) => manual_nodes,
                    Err(err) => {
                        self.show_toast(&format!("Failed to load manual nodes: {err}"));
                        self.release_parked_tun_if_idle(&sender);
                        return;
                    }
                };
                let (snapshot, _) =
                    self.load_pruned_latency_snapshot(&subscriptions, &manual_nodes);

                let Some(candidate) =
                    resolve_candidate(target, &subscriptions, &manual_nodes, &snapshot)
                else {
                    if falls_back_to_planner(origin) {
                        self.show_toast(
                            "Chosen node is unavailable, reconnecting with the configured strategy",
                        );
                        self.session_target = None;
                        sender.input(AppMsg::Connect(origin));
                    } else {
                        self.show_toast("Node not available or disabled");
                        self.release_parked_tun_if_idle(&sender);
                    }
                    return;
                };

                if cancels_auto_reconnect(origin) {
                    self.health_failover.cancel();
                }
                if self.process_handle.is_some() {
                    if cancels_auto_reconnect(origin) {
                        self.cancel_auto_reconnect();
                    }
                    self.reconnect_pending = false;
                    self.pending_direct_target = Some(target);
                    sender.input(AppMsg::Disconnect);
                    return;
                }

                if cancels_auto_reconnect(origin) {
                    self.cancel_auto_reconnect();
                }
                self.reconnect_pending = false;

                // A direct connect that cannot reuse the parked fail-closed
                // journal must not start over parked routes: release first,
                // replay on success.
                if self.parked_tun_idle()
                    && (!connect_carries_tun(&self.settings)
                        || parked_tun_conflicts(
                            &self.settings,
                            v2ray_rs_core::persistence::load_tun_session(&self.paths).as_ref(),
                        ))
                {
                    self.deferred_connect = Some(DeferredConnect::Node(target, origin));
                    self.release_tun_session(&sender);
                    return;
                }
                self.session_target = match self.start_connection(
                    origin,
                    true,
                    vec![candidate],
                    subscriptions,
                    manual_nodes,
                    &sender,
                ) {
                    Ok(()) => Some(direct_session(target, origin)),
                    Err(_) => {
                        self.release_parked_tun_if_idle(&sender);
                        None
                    }
                };
            }
            AppMsg::Disconnect => {
                self.health_failover.cancel();
                if matches!(self.process_state, ProcessState::Stopping) {
                    self.pending_direct_target = None;
                    return;
                }
                self.stop_session(&sender);
            }
            AppMsg::ProcessStateConnection(generation, state, connection) => {
                // A superseded connection keeps reporting until its teardown
                // finishes; acting on its terminal state would clear the handle
                // of the connection that replaced it.
                if !is_current_generation(generation, self.connection_generation) {
                    return;
                }
                let was_stopping = matches!(self.process_state, ProcessState::Stopping);
                let stopped = matches!(state, ProcessState::Stopped | ProcessState::Error(_));
                // A parked cleanup is ending with this terminal event; whether
                // its removal was verified decides what a pending quit may do.
                let cleanup_was_pending = stopped && self.cleanup_pending;
                // A parked cleanup that reports its retained failure as
                // terminal never verified the resources clean: re-arm the
                // recovery surface before the state applies, so the banner
                // carries the message and the duplicate toast stays
                // suppressed. Admission stays closed and a pending quit keeps
                // waiting for an explicit force exit.
                let recovery_terminal = stopped
                    && self.pending_exit
                    && cleanup_was_pending
                    && matches!(state, ProcessState::Error(_));
                if recovery_terminal && let ProcessState::Error(detail) = &state {
                    self.cleanup_pending = true;
                    self.cleanup_recovery = true;
                    self.cleanup_error = Some(detail.clone());
                }
                if stopped {
                    self.process_handle = None;
                    self.cleanup_pending = false;
                    self.cleanup_recovery = false;
                    self.cleanup_error = None;
                    self.logs_page.emit(LogsMsg::SetRunning(false));
                    self.clear_restart_flow();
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
                if connection.is_some() {
                    self.connection_status = connection;
                    let last_success = self
                        .connection_status
                        .clone()
                        .filter(|_| records_last_success(&state, self.connection_status.as_ref()));
                    if let Some(meta) = last_success {
                        // Computed from the latest committed value inside the
                        // transaction, so a concurrent user edit queued before
                        // this write is never clobbered.
                        let seq = self.next_settings_seq();
                        let receipt = self.store.enqueue_update_settings(move |settings| {
                            *settings = last_success_settings(settings, &meta);
                        });
                        let s = sender.input_sender().clone();
                        glib::spawn_future_local(async move {
                            let result = match receipt.await {
                                Ok(Ok(((), settings))) => Ok(settings),
                                Ok(Err(err)) => Err(err.to_string()),
                                Err(_) => Err("workspace writer stopped".to_string()),
                            };
                            s.emit(AppMsg::LastSuccessCommitted { seq, result });
                        });
                    }
                } else if matches!(state, ProcessState::Stopped | ProcessState::Error(_)) {
                    self.connection_status = None;
                }
                let grant_action = error_toast_action(generation, self.grant_generation);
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
                if stopped && self.pending_exit {
                    if self.persistence_flush.is_some() {
                        // The flush continuation closes or presents once the
                        // writer barrier resolves; do not race it.
                        return;
                    }
                    if recovery_terminal {
                        self.window.set_visible(true);
                        self.window.present();
                        return;
                    }
                    if matches!(state, ProcessState::Error(_)) && self.tun_marker_present() {
                        self.release_tun_session(&sender);
                        return;
                    }
                    // Stopped is emitted only after a verified removal, and an
                    // Error without parked cleanup followed a verified
                    // candidate teardown: either way the quit closes here.
                    self.pending_exit = false;
                    self.window.destroy();
                    return;
                }
                if let Some(target) =
                    consume_terminal_direct_state(&state, &mut self.pending_direct_target)
                {
                    self.reconnect_pending = false;
                    self.cancel_auto_reconnect();
                    sender.input(AppMsg::ConnectToNode(target, ConnectOrigin::User));
                    return;
                }
                if stopped && let Some(deferred) = self.deferred_connect.take() {
                    self.reconnect_pending = false;
                    sender.input(deferred.into_msg());
                    return;
                }
                if stopped && !self.reconnect_pending {
                    self.regenerate_config_disconnected(&sender);
                }
                if stopped && self.health_failover.reconnect_pending {
                    self.health_failover.reconnect_pending = false;
                    sender.input(AppMsg::Connect(ConnectOrigin::AutoReconnect));
                    return;
                }
                if reconnect_after_stop(&state, self.reconnect_pending) {
                    self.reconnect_pending = false;
                    sender.input(reconnect_msg(self.session_target, ConnectOrigin::Restart));
                } else {
                    match &state {
                        ProcessState::Running => {
                            self.cancel_auto_reconnect();
                            self.session_target = session_target_after_running(self.session_target);
                        }
                        ProcessState::Error(_) => {
                            let left =
                                MAX_AUTO_RECONNECTS.saturating_sub(self.auto_reconnect_attempts);
                            let retry = retry_after_error(self.session_target, was_stopping, left)
                                && self.schedule_auto_reconnect(&sender);
                            if !retry {
                                self.session_target = None;
                                if self.tun_marker_present() {
                                    self.release_tun_session(&sender);
                                }
                            }
                        }
                        ProcessState::Stopped => {
                            self.session_target = session_target_after_stop(
                                self.session_target,
                                self.reconnect_pending,
                            );
                        }
                        _ => {}
                    }
                }
            }
            AppMsg::AutoReconnect(generation) => {
                if auto_reconnect_fires(
                    generation,
                    self.reconnect_generation,
                    self.process_handle.is_some(),
                ) {
                    sender.input(reconnect_msg(
                        self.session_target,
                        ConnectOrigin::AutoReconnect,
                    ));
                }
            }
            AppMsg::TunReleased(released) => {
                self.tun_release_in_flight = false;
                self.sync_tun_probe_gate();
                if self.pending_exit {
                    if released {
                        if self.persistence_flush.is_some() {
                            // The quit resumes after the barrier; the routes
                            // are verified gone, so it may close then.
                            return;
                        }
                        // The parked routes are confirmed gone: the quit's
                        // cleanup is verified, so the window may close.
                        self.pending_exit = false;
                        self.window.destroy();
                    } else {
                        if self.persistence_flush.is_some() {
                            // This failure already presented the recovery
                            // control; the flush must not auto-retry it.
                            self.quit_flush_abandoned = true;
                        }
                        // The release failed: closing now would abandon
                        // unverified kernel state. The failure toast is
                        // already shown; keep the window and the pending
                        // quit — an ordinary quit re-attempts the release,
                        // a second signal force-exits.
                        self.window.set_visible(true);
                        self.window.present();
                    }
                    return;
                }
                if released {
                    if let Some(deferred) = self.deferred_connect.take() {
                        sender.input(deferred.into_msg());
                    }
                } else {
                    // Parked routes remain: a queued connect must not start
                    // over them, so drop it after the failure toast.
                    self.deferred_connect = None;
                }
            }
            AppMsg::TunGrantRequired(generation) => {
                // A superseded connection's grant report arms nothing.
                if is_current_generation(generation, self.connection_generation) {
                    self.grant_generation = Some(generation);
                }
            }
            AppMsg::CleanupPending(generation, message) => {
                // A superseded session's parked manager arms nothing: its
                // generation no longer owns the handle slot.
                if !is_current_generation(generation, self.connection_generation) {
                    return;
                }
                // The banner carries the warning and the retry action, so the
                // matching error toast stays suppressed in `apply_state`.
                self.cleanup_pending = true;
                self.cleanup_recovery = false;
                self.cleanup_error = Some(message.clone());
                // A pending quit must surface the recovery control even when
                // it was initiated from the tray with the window hidden.
                if self.pending_exit {
                    self.window.set_visible(true);
                    self.window.present();
                }
                self.apply_state(&ProcessState::Error(message.clone()));
            }
            AppMsg::CleanupRecoveryRequired(generation, message) => {
                // Same generation discipline as CleanupPending: a superseded
                // session's report arms nothing.
                if !is_current_generation(generation, self.connection_generation) {
                    return;
                }
                self.cleanup_pending = true;
                self.cleanup_recovery = true;
                self.cleanup_error = Some(message.clone());
                if self.pending_exit {
                    self.window.set_visible(true);
                    self.window.present();
                }
                self.apply_state(&ProcessState::Error(message.clone()));
            }
            AppMsg::RetryCleanup => {
                if !cleanup_retry_available(
                    self.cleanup_pending,
                    self.process_handle.is_some(),
                    self.cleanup_recovery,
                ) {
                    return;
                }
                if let Some(handle) = self.process_handle.as_ref()
                    && let Err(err) = handle.stop(StopReason::UserStop)
                {
                    log::warn!("cleanup retry stop not delivered: {err:?}");
                    // A retry that cannot reach the session task would only
                    // enqueue into the void: park as non-retryable recovery
                    // with admission closed and the pending quit preserved.
                    self.park_recovery(&tr(
                        "the session task has exited; the cleanup retry could not be delivered",
                    ));
                }
            }
            AppMsg::EngineDegraded(generation, detail) => {
                if !engine_degraded_notice_fires(
                    self.degraded_generation,
                    generation,
                    self.connection_generation,
                    &self.process_state,
                ) {
                    return;
                }
                self.degraded_generation = Some(generation);
                self.show_toast(&degraded_notice(&detail));
            }
            AppMsg::NodePins(generation, pins) => {
                apply_node_pins(
                    &mut self.last_good_pins,
                    generation,
                    self.connection_generation,
                    pins,
                );
            }
            AppMsg::ProcessLogLines(generation, lines) => {
                // A superseded connection keeps streaming until its teardown
                // finishes; drop what it logged meanwhile.
                if !is_current_generation(generation, self.connection_generation) {
                    return;
                }
                self.logs_page.emit(LogsMsg::AppendLines(lines));
            }
            AppMsg::ConnectionHealth(generation, health) => {
                if !is_current_generation(generation, self.connection_generation) {
                    return;
                }
                // Captured before the failover's Disconnect clears the status.
                let node = self.connection_status.as_ref().map(|meta| meta.node_ref);
                let unhealthy = matches!(health, Health::Unhealthy(_));
                if !unhealthy {
                    self.health_failover.count = 0;
                }
                if let Health::Unhealthy(reason) = &health
                    && should_announce(self.health.as_ref(), &health)
                {
                    self.show_toast(&format!("Proxy not responding: {reason}"));
                    if self.settings.notifications_enabled {
                        notify_tray("Proxy not responding", reason);
                    }
                }
                self.health = Some(health);
                self.update_status_labels();
                if unhealthy
                    && self.process_handle.is_some()
                    && !cleanup_blocks_new_session(self.cleanup_pending)
                    && health_failover_allowed(
                        self.settings.health_check.failover,
                        self.session_target,
                        &self.health_failover,
                    )
                {
                    self.health_failover.begin(node);
                    let name = self
                        .connection_status
                        .as_ref()
                        .map_or("unknown", |meta| meta.node_name.as_str());
                    log::info!(
                        "{}",
                        health_failover_line(name, self.health_failover.count, MAX_AUTO_RECONNECTS)
                    );
                    self.stop_session(&sender);
                }
            }
            AppMsg::DnsHealth(generation, failing) => {
                if !is_current_generation(generation, self.connection_generation) {
                    return;
                }
                self.dns_failing = failing;
                self.update_status_labels();
            }
            AppMsg::CloseRequested => {
                if self.settings.minimize_to_tray
                    && tray_available()
                    && status_notifier_host_registered()
                {
                    self.window.set_visible(false);
                } else {
                    self.quit(&sender, false);
                }
            }
            AppMsg::TrayShowWindow => {
                self.window.set_visible(true);
                self.window.present();
            }
            AppMsg::TrayQuit => {
                self.quit(&sender, false);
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

                self.preferences_dialog_id = self.preferences_dialog_id.wrapping_add(1);
                let dialog_id = self.preferences_dialog_id;
                let settings = self.settings.clone();
                let window = self.window.clone();
                let s = sender.input_sender().clone();
                let s1 = s.clone();
                let s2 = s.clone();
                let toast_overlay = self.toast_overlay.clone();
                let prefs = crate::preferences::show_preferences(
                    &window,
                    &self.store,
                    &settings,
                    move |revision, new_settings| {
                        s.emit(AppMsg::SettingsChanged(dialog_id, revision, new_settings));
                    },
                    move |rules| {
                        s1.emit(AppMsg::RoutingChanged(rules));
                    },
                    move |rules| {
                        s2.emit(AppMsg::RoutingResetCommitted(rules));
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
                let backend = self.settings.backend.backend_type;
                let writer = ConfigWriter::new(&self.settings, &self.paths);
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
                let seq = self.next_settings_seq();
                let receipt = self.store.enqueue_reset_settings();
                let s = sender.input_sender().clone();
                glib::spawn_future_local(async move {
                    let result = match receipt.await {
                        Ok(Ok(settings)) => Ok(settings),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    s.emit(AppMsg::SettingsReset { seq, result });
                });
            }
            AppMsg::QuitAfterSettingsError => {
                self.window.destroy();
            }
            AppMsg::RoutingChanged(rules) => {
                if self.persistence_flush.is_some() || self.pending_exit {
                    // A write accepted now would land after the quit barrier.
                    // Block the edit and settle the editor on the last
                    // durable set instead of staging it behind the exit.
                    let committed = self.last_committed_routing();
                    self.settle_routing_editor(&committed);
                    return;
                }
                if self.routing_save_in_flight {
                    // Stage the newest editor state; the completion starts the
                    // next write, so the final durable rules are the last ones.
                    self.pending_routing = Some(rules);
                    return;
                }
                self.enqueue_routing_save(rules, &sender);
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
            }
            AppMsg::ApplyAndRestart => {
                if self.persistence_flush.is_some() || self.settings_flush_wait.is_some() {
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
        }
    }
}

const TUN_IPV6_DISABLED: &str = "TUN IPv6 address is set but the kernel has IPv6 disabled (ipv6.disable=1); clear the IPv6 address in TUN settings";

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

/// The one degraded notice, with the engine's failure detail substituted into
/// the translated template.
fn degraded_notice(detail: &str) -> String {
    tr("DPI interception degraded: {detail}. The proxy connection stays up.")
        .replace("{detail}", detail)
}

/// Whether an accepted transition deserves the desktop notification: a real
/// state change from the previously applied state, never a re-announce of
/// an unchanged state, and never the error that duplicates the
/// pending-cleanup recovery banner.
fn transition_notification_allowed(
    from: &ProcessState,
    to: &ProcessState,
    cleanup_pending: bool,
) -> bool {
    from != to && !(cleanup_pending && matches!(to, ProcessState::Error(_)))
}

/// The node the current session attempt is anchored to, and whether it ever
/// reached `Running`. An established target survives backend errors and is
/// retried within the auto-reconnect budget; an unestablished one surfaces
/// the failure immediately. A session the user ended drops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionTarget {
    node: ConnectionNodeRef,
    established: bool,
}

/// Health failover progress for the strategy-picked session. `candidates` is
/// the size of the last plan, before the failed node was excluded.
#[derive(Debug, Default)]
struct HealthFailover {
    count: u32,
    excluded: Option<ConnectionNodeRef>,
    reconnect_pending: bool,
    candidates: usize,
}

impl HealthFailover {
    fn begin(&mut self, node: Option<ConnectionNodeRef>) {
        self.excluded = node;
        self.count += 1;
        self.reconnect_pending = true;
    }

    fn cancel(&mut self) {
        self.count = 0;
        self.excluded = None;
        self.reconnect_pending = false;
    }
}

#[cfg(test)]
#[path = "tests/lifecycle_recovery.rs"]
mod lifecycle_recovery;

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::{
        AntiDpiConfig, AutoResolveStrategy, BackendType, DnsConfig, ProxyNode, SubscriptionNode,
        TransportSettings, TunConfig, VlessConfig,
    };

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

    #[test]
    fn missing_geodata_xray_geosite_rule_without_file() {
        let rules = [geosite_rule(true)];
        let dns = DnsConfig::default();
        assert!(missing_geodata(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            false,
            false
        ));
        let geoip = [routing_rule(
            RuleMatch::GeoIp {
                country_code: "ru".into(),
            },
            true,
        )];
        assert!(missing_geodata(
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
        assert!(!missing_geodata(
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
        assert!(!missing_geodata(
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
        assert!(missing_geodata(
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
        assert!(!missing_geodata(
            BackendType::Xray,
            &disabled,
            &[],
            &dns,
            false,
            false
        ));
        let inactive = [profile_sub(false, vec![geosite_rule(true)], None)];
        assert!(!missing_geodata(
            BackendType::Xray,
            &[],
            &inactive,
            &dns,
            false,
            false
        ));
        let disabled_profile = [profile_sub(true, vec![geosite_rule(false)], None)];
        assert!(!missing_geodata(
            BackendType::Xray,
            &[],
            &disabled_profile,
            &dns,
            false,
            false
        ));
        let mut disabled_sub = profile_sub(true, vec![geosite_rule(true)], None);
        disabled_sub.enabled = false;
        assert!(!missing_geodata(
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
        assert!(missing_geodata(
            xray,
            &[],
            &[],
            &geosite_dns(true, true),
            false,
            false
        ));
        assert!(!missing_geodata(
            xray,
            &[],
            &[],
            &geosite_dns(true, false),
            false,
            false
        ));
        assert!(!missing_geodata(
            xray,
            &[],
            &[],
            &geosite_dns(false, true),
            false,
            false
        ));
        let subs = [profile_sub(true, Vec::new(), Some(geosite_dns(true, true)))];
        assert!(missing_geodata(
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
        assert!(!missing_geodata(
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
        assert!(missing_geodata(
            BackendType::Xray,
            &rules,
            &[],
            &dns,
            true,
            false
        ));
        assert!(missing_geodata(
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
            failed.toast(),
            "TUN route recovery failed for xray interface tun9. Inspect logs before operator recovery"
        );
        assert_eq!(
            timed_out.toast(),
            "TUN route recovery timed out for xray interface tun9. Inspect logs before operator recovery"
        );
        assert_eq!(
            unverifiable.toast(),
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
            reset_instance_preserving_lock(&paths, &AppProfile::Production, false).unwrap_err();
        assert!(matches!(err, InstanceError::ResetProductionDenied));
    }

    #[test]
    fn reset_is_refused_while_another_instance_holds_the_lock() {
        let (_tmp, paths) = test_instance_paths();
        let _lock = InstanceLock::acquire(&paths).unwrap();
        assert!(
            matches!(
                InstanceLock::acquire(&paths),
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
        let _lock = InstanceLock::acquire(&paths).unwrap();

        reset_instance_preserving_lock(&paths, &AppProfile::Test, true).unwrap();

        assert!(lock_path.exists(), "held lock file must survive reset");
        assert!(!paths.config_dir().join("settings.json").exists());
        assert!(!paths.runtime_dir().join("v2ray-rs.pid").exists());
        assert!(
            matches!(
                InstanceLock::acquire(&paths),
                Err(InstanceError::LockHeld { .. })
            ),
            "lock must still be held after reset"
        );
    }
}

impl RecoveryFailure {
    fn toast(&self) -> String {
        let Some(session) = &self.session else {
            return "TUN journal cannot be read. Explicit operator recovery is required".into();
        };
        let hint = recovery_hint(session);
        let base = if self.timed_out {
            format!(
                "TUN route recovery timed out for {hint}. Inspect logs before operator recovery"
            )
        } else {
            format!("TUN route recovery failed for {hint}. Inspect logs before operator recovery")
        };
        match &self.journal_file {
            Some(file) => format!("{base}. Remove {file} only after verified cleanup"),
            None => base,
        }
    }
}
