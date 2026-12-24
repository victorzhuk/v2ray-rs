//! Production GPUI application entry point.
//!
//! Uses the same early CLI/locale/lock/stamp/workspace sequence, `TrayService`,
//! `PrimaryActivationService`, `ServiceRunner`, `v2ray_rs_process::session::spawn`,
//! and `desktop::Desktop` controller as GTK.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::{AppContext as _, QuitMode, TitlebarOptions, WindowOptions, px, size};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use v2ray_rs_core::backend::detect_all;
use v2ray_rs_core::config::{ConfigWriter, ResolvedNodeSet};
use v2ray_rs_core::geo_probe::builtin_service_checks;
use v2ray_rs_core::instance::{CompatibilityResult, InstanceStamp, check_compatibility};
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, EgressSample, LastSuccessMetadata, ManualNode,
    Preset, Subscription, SubscriptionNode, SubscriptionSource, VerdictRecord,
};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::resolve::ConnectionPlanner;
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_process::session::{
    Health, HealthTiming, SessionEvent, SessionHandle, SessionRequest, SessionStopError,
    TunLifecycle,
};
use v2ray_rs_process::{ProcessState, StopReason};
use v2ray_rs_subscription::{
    SubscriptionService, check_node_availability, measure_real_delay, ping_nodes, same_connection,
};
use v2ray_rs_tray::TraySnapshot;

use crate::desktop::runner::{ServiceRunner, TrayInput};
use crate::desktop::tun_recovery::{
    OperatorRecoveryOutcome, OperatorRecoveryTargetError, RecoveryOutcome,
    finish_operator_recovery, foreign_controller_notice, format_recovery_failure,
    operator_recovery_target, recover_tun_session, retire_stopped_tun_journal,
};
use crate::desktop::{
    ConnectOrigin, ConnectPreflight, DeferredConnect, Desktop, FlushDecision, LatencyWriteState,
    MAX_AUTO_RECONNECTS, PersistenceKind, PreflightFailure, ProbeKind, ProbeSample, ProbeTarget,
    QuitEffect, QuitPlan, ReconnectTimer, RecoveryContinuation, RecoveryKind, RoutingDraft,
    RoutingEdit, SessionFollowUp, SessionTarget, TUN_IPV6_DISABLED, check_connect_prerequisites,
    probe_targets,
};
use crate::geodata_service::{self, GeodataRefreshConfig, GeodataRefreshService};
use crate::gpui_app::lifecycle::{
    CloseDecision, OpenDecision, ReopenFailureDecision, SignalOutcome, WindowPhase,
};
use crate::gpui_app::shell::{
    self, PrimarySurface, ProbeInputs, ShellCallbacks, ShellState, ShellView, clear_tcp_signal,
};
use crate::gpui_app::theme;
use crate::gpui_app::workflows::{
    confirm_discard_runtime_changes, generate_config_preview, parse_bypass_argv,
    preview_error_messages,
};
use crate::i18n::tr;
use crate::platform;
use crate::platform::bounded_activation_token;
use crate::platform::dbus_activation::{
    ActivationInbox, PrimaryActivationService, status_notifier_host_registered,
};
use crate::workspace::{SettingsBaseline, WorkspaceStore};

enum UiEvent {
    Session(u64, SessionEvent),
    LogsPaint,
    TrayWake,
    ActivateWindow,
    QuitSignal,
    WorkspaceFlushed {
        kind: PersistenceKind,
        awaiting: Option<u64>,
        error: Option<String>,
    },
    TunReleaseFinished(Result<RecoveryOutcome, String>),
    StartupRecoveryFinished(Result<RecoveryOutcome, String>),
    OperatorRecoveryFinished(Result<OperatorRecoveryOutcome, String>),
    DiscardFinished {
        result: Box<Result<AppSettings, String>>,
        snapshot: RuntimeConfigSnapshot,
    },
    GeodataFinished(Result<(), String>),
    AutoReconnectFire(u32),
    SubscriptionRefreshed {
        sub_id: Uuid,
        revision: u64,
        result: Result<(usize, Arc<Vec<Subscription>>), String>,
    },
    SubscriptionPinged {
        sub_id: Uuid,
        targets: Vec<ProbeTarget>,
        revision: u64,
        latencies: Vec<(Uuid, Option<u64>)>,
    },
    SubscriptionProbeFinished {
        sub_id: Uuid,
        is_availability: bool,
        targets: Vec<ProbeTarget>,
        revision: u64,
        delays: Vec<(Uuid, Option<u64>)>,
        egress: Vec<(Uuid, Option<EgressSample>)>,
        verdicts: Vec<(Uuid, HashMap<String, VerdictRecord>)>,
        diagnostic: Option<String>,
    },
    SubscriptionsSaved {
        revision: u64,
        result: Result<Arc<Vec<Subscription>>, String>,
    },
    SettingsSaved {
        seq: u64,
        result: Result<Arc<AppSettings>, String>,
    },
    ManualNodesSaved {
        revision: u64,
        result: Result<Arc<Vec<ManualNode>>, String>,
    },
    RoutingRulesSaved {
        seq: Option<u64>,
        revision: u64,
        result: Result<(), String>,
    },
    ManualNodePinged {
        target: ProbeTarget,
        revision: u64,
        latency_ms: Option<u64>,
    },
    PrivilegesFinished {
        result: Result<(), String>,
        tun_ready: bool,
        antidpi_ready: bool,
    },
    QualWorkloadTick(
        crate::qual_workload::WorkloadTick,
        Arc<crate::qual_workload::WorkloadStats>,
    ),
    Notice(String),
}

/// The retained main window pair: the handle dies with the window, the view
/// entity keeps controller state alive across hide and recreate cycles.
#[derive(Clone)]
struct MainWindow {
    handle: gpui_kit::AnyWindowHandle,
    view: gpui_kit::Entity<ShellView>,
}

struct OpenWindowFailure {
    error: String,
}

enum WindowStateSource {
    Initial(Box<ShellState>),
    Retained(gpui_kit::Entity<ShellView>),
}

type RoutingCompletion = (u64, Result<(), String>);

struct LiveRuntime {
    rt: tokio::runtime::Handle,
    paths: AppPaths,
    store: WorkspaceStore,
    runner: ServiceRunner,
    tun_lifecycle: TunLifecycle,
    snapshot_tx: watch::Sender<TraySnapshot>,
    ui_tx: mpsc::UnboundedSender<UiEvent>,
    active_session: Mutex<Option<Arc<SessionHandle>>>,
    geodata_service: Mutex<Option<GeodataRefreshService>>,
    main_window: Arc<Mutex<Option<MainWindow>>>,
    routing_completions: Mutex<HashMap<u64, RoutingCompletion>>,
    latency_writes: Arc<Mutex<LatencyWriteState>>,
    subscriptions_save_revision: Arc<AtomicU64>,
    activation_token: Arc<Mutex<Option<String>>>,
    activation_pending: Arc<AtomicBool>,
    app_id: String,
}

impl LiveRuntime {
    fn next_latency_revision(&self) -> u64 {
        self.latency_writes.lock().unwrap().next_revision()
    }

    fn resolve_backend_binary(&self, settings: &AppSettings) -> Option<PathBuf> {
        geodata_service::resolve_backend_binary(settings)
    }

    fn probe_capabilities(&self, settings: &AppSettings) -> (bool, bool) {
        let backend_ok = self
            .resolve_backend_binary(settings)
            .and_then(|p| v2ray_rs_process::has_net_admin(&p).ok())
            .unwrap_or(false);
        let helper = v2ray_rs_process::helper_path();
        let helper_ok =
            helper.exists() && v2ray_rs_process::has_net_admin(&helper).unwrap_or(false);
        let tun_ready = match settings.backend.backend_type {
            BackendType::Xray => backend_ok && helper_ok,
            BackendType::SingBox | BackendType::V2ray => backend_ok,
        };
        let antidpi = v2ray_rs_process::antidpi_path();
        let antidpi_ready =
            antidpi.exists() && v2ray_rs_process::has_antidpi_caps(&antidpi).unwrap_or(false);
        (tun_ready, antidpi_ready)
    }

    fn refresh_config_preview(&self, shell: &mut ShellState) {
        let settings = &shell.desktop.settings;
        let writer = ConfigWriter::new(settings, &self.paths);
        shell.config_preview_path = writer
            .output_path(settings.backend.backend_type)
            .display()
            .to_string();

        let latency = self.store.load_latency_snapshot().unwrap_or_default();
        let planner = ConnectionPlanner::new(
            settings.auto_resolve_strategy,
            settings.last_success.clone(),
            latency,
        )
        .with_real_delay_for_lowest_latency(settings.real_delay.use_for_lowest_latency);
        let Some(first) = planner.preview_candidate(&shell.subscriptions, &shell.manual_nodes)
        else {
            let msg = tr("No enabled proxy nodes to generate configuration.");
            shell.config_preview_json = msg.clone();
            shell.config_preview_redacted = msg;
            return;
        };

        let mut rules: Vec<_> = shell.routing_rules.enabled_rules().cloned().collect();
        let via_nodes = v2ray_rs_core::resolve::resolve_via_nodes(
            &mut rules,
            &shell.subscriptions,
            &shell.manual_nodes,
        );
        let node_set = ResolvedNodeSet::new(&first.node, &via_nodes);
        match generate_config_preview(&node_set, &rules, settings) {
            Ok(preview) => {
                shell.config_preview_redacted = preview.redacted;
                shell.config_preview_json = preview.raw;
            }
            Err(err) => {
                let (raw, redacted) =
                    preview_error_messages(&err, &tr("Failed to generate preview"));
                shell.config_preview_json = raw;
                shell.config_preview_redacted = redacted;
            }
        }
    }

    fn refresh_routing_dependents(&self, shell: &mut ShellState) {
        self.refresh_config_preview(shell);
        self.update_restart_banner(shell);
        self.sync_geodata_refresh(shell);
    }

    fn start_connection(
        &self,
        shell: &mut ShellState,
        pinned: Option<ConnectionNodeRef>,
        origin: ConnectOrigin,
    ) {
        let request = match pinned {
            Some(node) => DeferredConnect::Node(node, origin),
            None => DeferredConnect::Plan(origin),
        };
        let has_handle = self.active_session.lock().unwrap().is_some();
        if !shell.desktop.admit_connect(&request, has_handle) {
            self.publish_tray(shell);
            return;
        }
        let settings = shell.desktop.settings.clone();
        let latency = self.store.load_latency_snapshot().unwrap_or_default();
        let planner = ConnectionPlanner::new(
            settings.auto_resolve_strategy,
            settings.last_success.clone(),
            latency,
        )
        .with_real_delay_for_lowest_latency(settings.real_delay.use_for_lowest_latency);
        let mut candidates = planner.plan(&shell.subscriptions, &shell.manual_nodes);

        if let Some(target) = pinned
            && let Some(pos) = candidates.iter().position(|c| c.node_ref == target)
        {
            let chosen = candidates.remove(pos);
            candidates.insert(0, chosen);
        }

        if candidates.is_empty() {
            shell.status_notice = Some(tr("No enabled proxy nodes available to connect"));
            return;
        }

        let host_has_ipv6 = v2ray_rs_process::host_has_ipv6();
        let binary_path = match check_connect_prerequisites(&ConnectPreflight {
            settings: &settings,
            rules: &shell.routing_rules,
            subscriptions: &shell.subscriptions,
            candidates: &candidates,
            host_has_ipv6,
            paths: &self.paths,
        }) {
            Ok(binary_path) => binary_path,
            Err(failure) => {
                match failure {
                    PreflightFailure::BackendMissing => {
                        shell.status_notice = Some(tr(
                            "Selected backend binary not found — configure it in Preferences → System",
                        ));
                    }
                    PreflightFailure::TunIpv6Unavailable => {
                        shell.status_notice = Some(tr(TUN_IPV6_DISABLED));
                    }
                    PreflightFailure::GeodataMissing => {
                        shell.missing_geodata_notice = true;
                        shell.status_notice = Some(tr(
                            "GeoIP/GeoSite rules require geodata files — click Download Geodata",
                        ));
                    }
                }
                return;
            }
        };
        shell.missing_geodata_notice = false;
        let enabled_rules: Vec<_> = shell.routing_rules.enabled_rules().cloned().collect();

        if origin == ConnectOrigin::User {
            shell.desktop.health_failover.cancel();
        }
        if let Some(excluded) = shell.desktop.health_failover.excluded
            && candidates.len() > 1
        {
            candidates.retain(|c| c.node_ref != excluded);
        }
        shell.desktop.health_failover.candidates = candidates.len();
        if origin != ConnectOrigin::AutoReconnect {
            shell.desktop.cancel_auto_reconnect();
            shell.desktop.auto_reconnect_attempts = 0;
        }
        shell.desktop.reconnect_pending = false;

        let generation = shell.desktop.begin_session();

        shell.desktop.runtime_snapshot = Some(RuntimeConfigSnapshot {
            backend_type: settings.backend.backend_type,
            binary_path: settings.backend.binary_path.clone(),
            config_output_dir: settings.backend.config_output_dir.clone(),
            socks_port: settings.socks_port,
            http_port: settings.http_port,
            listen_address: settings.listen_address.clone(),
            dns: settings.dns.clone(),
            routing: shell.routing_rules.clone(),
            manual_nodes: shell.manual_nodes.clone(),
            subscriptions: shell.subscriptions.clone(),
            auto_resolve_strategy: settings.auto_resolve_strategy,
            use_real_delay_for_lowest_latency: settings.real_delay.use_for_lowest_latency,
            tun: settings.tun.clone(),
            antidpi: settings.antidpi.clone(),
            idle_timeout_secs: settings.idle_timeout_secs,
            ws_heartbeat_secs: settings.ws_heartbeat_secs,
            tcp_keepalive_secs: settings.tcp_keepalive_secs,
            logging: settings.logging,
            timestamp: chrono::Utc::now().timestamp(),
        });

        shell.desktop.connection_origin = origin;
        shell.desktop.restart_required = false;
        let _ = shell
            .desktop
            .session_state(generation, &ProcessState::Starting, None);
        let _ = shell.desktop.project(&ProcessState::Starting);
        shell.logs.set_running(true);
        shell.status_notice = None;
        self.publish_tray(shell);

        let writer = ConfigWriter::new(&settings, &self.paths);
        let pid_path = self.paths.pid_file_path();
        let geodata_dir = self.paths.geodata_dir();

        let ui_tx_paint = self.ui_tx.clone();
        let ui_tx_ctrl = self.ui_tx.clone();
        let events = self.runner.session_events(
            &self.rt,
            generation,
            move || {
                let _ = ui_tx_paint.send(UiEvent::LogsPaint);
            },
            move |source, event| {
                let _ = ui_tx_ctrl.send(UiEvent::Session(source, event));
            },
        );

        let _rt_guard = self.rt.enter();
        let handle = Arc::new(v2ray_rs_process::session::spawn(
            SessionRequest {
                binary_path,
                candidates,
                writer,
                paths: self.paths.clone(),
                pid_path,
                geodata_dir,
                settings,
                enabled_rules,
                subscriptions: shell.subscriptions.clone(),
                manual_nodes: shell.manual_nodes.clone(),
                lifecycle: self.tun_lifecycle.clone(),
                generation,
                host_has_ipv6,
                health_timing: HealthTiming::default(),
                last_good_pins: shell.desktop.last_good_pins.clone(),
            },
            events,
        ));
        let stop_ref = Arc::downgrade(&handle);
        self.runner.set_stop_handler(generation, move |reason| {
            stop_ref
                .upgrade()
                .ok_or(SessionStopError::SessionGone)?
                .stop(reason)
        });
        *self.active_session.lock().unwrap() = Some(handle);
    }

    fn stop_connection(&self, shell: &mut ShellState, reason: StopReason) {
        let generation = shell.desktop.connection_generation;
        if let Err(err) = self.runner.stop(generation, reason) {
            log::debug!("stop session {generation} skipped: {err:?}");
            let _ = shell
                .desktop
                .session_state(generation, &ProcessState::Stopped, None);
            let _ = shell.desktop.project(&ProcessState::Stopped);
            shell.active_node = None;
            shell.logs.set_running(false);
        } else {
            let _ = shell
                .desktop
                .session_state(generation, &ProcessState::Stopping, None);
            let _ = shell.desktop.project(&ProcessState::Stopping);
        }
        self.publish_tray(shell);
    }

    fn sync_geodata_refresh(&self, shell: &ShellState) {
        let cfg = GeodataRefreshConfig::from_settings(
            &self.paths,
            &shell.desktop.settings,
            &shell.routing_rules,
            &shell.subscriptions,
            self.resolve_backend_binary(&shell.desktop.settings)
                .is_some(),
        );
        if let Some(svc) = self.geodata_service.lock().unwrap().as_ref() {
            svc.update(cfg);
        }
    }

    fn flush_workspace(&self, shell: &mut ShellState, kind: PersistenceKind) {
        if let Some(draft) = shell.desktop.pending_routing.take() {
            start_routing_write(self, &mut shell.desktop, draft);
        }
        let awaiting = shell.desktop.begin_workspace_barrier(kind);
        let barrier = self.store.enqueue_barrier();
        let ui_tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let error = match barrier.await {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(err.to_string()),
                Err(_) => Some("workspace writer stopped".to_string()),
            };
            let _ = ui_tx.send(UiEvent::WorkspaceFlushed {
                kind,
                awaiting,
                error,
            });
        });
        self.publish_tray(shell);
    }

    fn release_tun_session(&self, shell: &mut ShellState) {
        if !shell.desktop.begin_tun_release() {
            return;
        }
        let paths = self.paths.clone();
        let lifecycle = self.tun_lifecycle.clone();
        let ui_tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let _lifecycle = lifecycle.lock().await;
            let outcome = recover_tun_session(&paths, &v2ray_rs_process::helper_path())
                .await
                .map_err(|failure| format_recovery_failure(&failure));
            let _ = ui_tx.send(UiEvent::TunReleaseFinished(outcome));
        });
        self.publish_tray(shell);
    }

    fn start_deferred_connection(&self, shell: &mut ShellState, request: DeferredConnect) {
        match request {
            DeferredConnect::Plan(origin) => self.start_connection(shell, None, origin),
            DeferredConnect::Node(node, origin) => self.start_connection(shell, Some(node), origin),
        }
    }

    fn schedule_auto_reconnect(&self, timer: ReconnectTimer) {
        let ui_tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(timer.delay).await;
            let _ = ui_tx.send(UiEvent::AutoReconnectFire(timer.generation));
        });
    }

    fn publish_tray(&self, shell: &ShellState) {
        let (may_stop, cleanup_blocked, shutting_down) = shell.desktop.runner_gate();
        self.runner
            .set_controller_gate(may_stop, cleanup_blocked, shutting_down);
        let snapshot = shell.desktop.tray_snapshot();
        let _ = self.snapshot_tx.send_replace(snapshot);
    }

    fn update_restart_banner(&self, shell: &mut ShellState) {
        if !matches!(
            shell.desktop.process_state,
            ProcessState::Running | ProcessState::Starting
        ) {
            shell.desktop.restart_required = false;
            return;
        }
        let Some(snap) = &shell.desktop.runtime_snapshot else {
            return;
        };
        let s = &shell.desktop.settings;
        shell.desktop.restart_required = snap.diverges_from(
            s,
            &shell.routing_rules,
            &shell.manual_nodes,
            &shell.subscriptions,
        );
    }
}

pub fn run_production_gpui() -> Result<(), String> {
    let ctx = platform::init_early_context()?;

    let rt = tokio::runtime::Runtime::new()
        .map_err(|err| format!("failed to create tokio runtime: {err}"))?;
    let _rt_guard = rt.enter();

    let activation_token = std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .or_else(|| std::env::var("DESKTOP_STARTUP_ID").ok())
        .and_then(|token| bounded_activation_token(&token));

    let _lock = if ctx.cli_args.reset_instance || ctx.overrides.has_directory_overrides() {
        platform::acquire_lock_or_exit(&ctx.paths)?
    } else {
        match platform::acquire_lock_or_activate(
            rt.handle(),
            &ctx.paths,
            &ctx.app_id,
            activation_token.as_deref(),
        )? {
            platform::LockOutcome::Acquired(lock) => lock,
            platform::LockOutcome::Activated => return Ok(()),
        }
    };
    if platform::handle_reset_if_requested(&ctx)? {
        return Ok(());
    }

    let _display = platform::check_graphical_display_env()?;

    let mut stamp = InstanceStamp::load_or_create(&ctx.paths)
        .map_err(|e| format!("failed to load instance stamp: {e}"))?;
    match check_compatibility(&stamp, &ctx.profile) {
        CompatibilityResult::Match => log::info!("Instance stamp is compatible"),
        CompatibilityResult::NeedsForwardMigration => {
            log::warn!(
                "Instance stamp needs forward migration (schema version {} < {}), continuing",
                stamp.schema_version,
                v2ray_rs_core::instance::CURRENT_SCHEMA_VERSION
            );
        }
        CompatibilityResult::IncompatibleProfile => {
            return Err(format!(
                "Instance profile '{}' is incompatible with current profile '{}'. Reset instance with --reset-instance to continue.",
                stamp.profile,
                ctx.profile.qualifier()
            ));
        }
        CompatibilityResult::IncompatibleAppId => {
            return Err(format!(
                "Instance app_id '{}' is incompatible with current app_id '{}'. Reset instance with --reset-instance to continue.",
                stamp.app_id,
                ctx.profile.app_id()
            ));
        }
        CompatibilityResult::TooNew => {
            return Err(format!(
                "Instance schema version {} is newer than current {}. Downgrade the application or reset instance with --reset-instance to continue.",
                stamp.schema_version,
                v2ray_rs_core::instance::CURRENT_SCHEMA_VERSION
            ));
        }
    }
    stamp
        .update_started(&ctx.paths)
        .map_err(|e| format!("failed to update instance stamp: {e}"))?;

    let store = WorkspaceStore::new(ctx.paths.clone());
    let warm = store
        .warm()
        .map_err(|err| format!("failed to load the workspace store: {err}"))?;
    let (startup_settings, repair_error) = match &warm.settings {
        Ok(settings) => ((**settings).clone(), None),
        Err(err) => {
            log::warn!("load settings during startup: {err}");
            (AppSettings::default(), Some(err.to_string()))
        }
    };

    if let Err(err) = rustls::crypto::ring::default_provider().install_default() {
        log::debug!("rustls crypto provider already installed or unavailable: {err:?}");
    }

    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiEvent>();

    let (activation_wake_tx, mut activation_wake_rx) = mpsc::channel::<()>(1);
    let activation_inbox = ActivationInbox::new(activation_wake_tx);
    let activation_token = Arc::new(Mutex::new(None::<String>));
    let activation_pending = Arc::new(AtomicBool::new(false));
    let activation_service = if !ctx.overrides.has_directory_overrides() {
        match rt.block_on(PrimaryActivationService::register(
            &ctx.app_id,
            activation_inbox.clone(),
        )) {
            Ok(service) => Some(service),
            Err(err) => {
                log::warn!("session D-Bus primary registration unavailable: {err}");
                None
            }
        }
    } else {
        None
    };

    if activation_service.is_some() {
        let tx = ui_tx.clone();
        let latest = Arc::clone(&activation_token);
        let pending = Arc::clone(&activation_pending);
        rt.spawn(async move {
            while activation_wake_rx.recv().await.is_some() {
                while let Some(token) = activation_inbox.take() {
                    *latest.lock().unwrap() = token;
                    if !pending.swap(true, Ordering::AcqRel) {
                        let _ = tx.send(UiEvent::ActivateWindow);
                    }
                }
            }
        });
    }

    // Route POSIX quit signals (SIGTERM/SIGINT/SIGHUP) through the GPUI loop so
    // active proxy sessions stop cleanly and exit status stays 0.
    {
        use tokio::signal::unix::{SignalKind, signal};
        for (kind, name) in [
            (SignalKind::terminate(), "SIGTERM"),
            (SignalKind::interrupt(), "SIGINT"),
            (SignalKind::hangup(), "SIGHUP"),
        ] {
            match signal(kind) {
                Ok(mut stream) => {
                    let tx = ui_tx.clone();
                    rt.spawn(async move {
                        while stream.recv().await.is_some() {
                            log::info!("received {name}, quitting");
                            if tx.send(UiEvent::QuitSignal).is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(err) => {
                    log::warn!("failed to install {name} handler: {err}");
                }
            }
        }
    }

    let should_install = platform::should_install_icons(&ctx.profile, &ctx.overrides);
    if should_install {
        platform::install_embedded_icons_for_compositor(&ctx.profile);
    }

    let (snapshot_tx, snapshot_rx) = watch::channel(TraySnapshot::initial());
    let runner = ServiceRunner::default();
    {
        let tx = ui_tx.clone();
        runner.set_tray_waker(move || {
            let _ = tx.send(UiEvent::TrayWake);
        });
    }
    let tray_handle = if should_install {
        let tray_runner = runner.clone();
        let notifier = v2ray_rs_tray::Notifier::new(startup_settings.notifications_enabled);
        let tray_id = platform::tray_id(
            &ctx.profile,
            ctx.overrides.has_directory_overrides(),
            ctx.paths.runtime_dir(),
        );
        match rt.block_on(v2ray_rs_tray::TrayService::spawn(
            snapshot_rx,
            notifier,
            move |action| {
                tray_runner.submit_tray(action);
            },
            tray_id,
        )) {
            Ok(handle) => Some(handle),
            Err(err) => {
                log::warn!("failed to start tray service: {err}");
                None
            }
        }
    } else {
        None
    };

    let live = Arc::new(LiveRuntime {
        rt: rt.handle().clone(),
        paths: ctx.paths.clone(),
        store: store.clone(),
        runner: runner.clone(),
        tun_lifecycle: TunLifecycle::default(),
        snapshot_tx,
        ui_tx: ui_tx.clone(),
        active_session: Mutex::new(None),
        geodata_service: Mutex::new(None),
        main_window: Arc::new(Mutex::new(None)),
        routing_completions: Mutex::new(HashMap::new()),
        latency_writes: Arc::new(Mutex::new(LatencyWriteState::default())),
        subscriptions_save_revision: Arc::new(AtomicU64::new(0)),
        activation_token,
        activation_pending,
        app_id: ctx.app_id.clone(),
    });

    // Startup TUN recovery pass: clears stale journals or parks operator recovery.
    {
        let paths_rec = ctx.paths.clone();
        let ui_tx_rec = ui_tx.clone();
        let lifecycle = live.tun_lifecycle.clone();
        rt.spawn(async move {
            let _lifecycle = lifecycle.lock().await;
            let helper = v2ray_rs_process::helper_path();
            let outcome = match recover_tun_session(&paths_rec, &helper).await {
                Ok(outcome) => Ok(outcome),
                Err(failure) => Err(format_recovery_failure(&failure)),
            };
            let _ = ui_tx_rec.send(UiEvent::StartupRecoveryFinished(outcome));
        });
    }

    // Background geodata auto-update service.
    {
        let (geo_toast_tx, mut geo_toast_rx) = mpsc::unbounded_channel();
        let ui_tx_geo = ui_tx.clone();
        rt.spawn(async move {
            while let Some(msg) = geo_toast_rx.recv().await {
                let _ = ui_tx_geo.send(UiEvent::Notice(msg));
            }
        });
        let initial_rules = warm
            .routing_rules
            .as_ref()
            .map(|r| (**r).clone())
            .unwrap_or_default();
        let initial_subs = warm
            .subscriptions
            .as_ref()
            .map(|s| (**s).clone())
            .unwrap_or_default();
        let cfg = GeodataRefreshConfig::from_settings(
            &ctx.paths,
            &startup_settings,
            &initial_rules,
            &initial_subs,
            live.resolve_backend_binary(&startup_settings).is_some(),
        );
        let svc = GeodataRefreshService::spawn(cfg, geo_toast_tx);
        *live.geodata_service.lock().unwrap() = Some(svc);
    }

    // Background subscription auto-update ticker (checks overdue subscriptions every 15m).
    let (ticker_shutdown_tx, mut ticker_shutdown) = watch::channel(false);
    let ticker_handle = {
        let store_auto = store.clone();
        let ui_tx_auto = ui_tx.clone();
        let revision_auto = Arc::clone(&live.subscriptions_save_revision);
        rt.spawn(async move {
            tokio::select! {
                _ = ticker_shutdown.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
            let mut ticker = tokio::time::interval(Duration::from_secs(900));
            loop {
                tokio::select! {
                    _ = ticker_shutdown.changed() => return,
                    _ = ticker.tick() => {}
                }
                let Ok(settings) = store_auto.load_settings() else {
                    continue;
                };
                if !settings.auto_update_subscriptions {
                    continue;
                }
                let Ok(subs) = store_auto.load_subscriptions() else {
                    continue;
                };
                if subs.is_empty() {
                    continue;
                }
                let svc = SubscriptionService::new();
                let refresh_revision = revision_auto.load(Ordering::Acquire);
                let outcomes = tokio::select! {
                    _ = ticker_shutdown.changed() => return,
                    outcomes = svc.refresh_all_overdue(subs, settings.subscription_update_interval_secs) => outcomes,
                };
                for (sub_id, res) in outcomes {
                    match res {
                        Ok((updated, _)) => {
                            let expected_source = updated.source.clone();
                            let result = commit_refreshed_subscription(
                                &store_auto,
                                updated,
                                expected_source,
                            )
                            .await;
                            let _ = ui_tx_auto.send(UiEvent::SubscriptionRefreshed {
                                sub_id,
                                revision: refresh_revision,
                                result,
                            });
                        }
                        Err(err) => {
                            log::warn!("auto-update subscription {sub_id} failed: {err}");
                        }
                    }
                }
            }
        })
    };

    let mut state = ShellState::new(startup_settings.clone());
    state.desktop.startup_recovery_pending = true;
    if let Ok(subs) = &warm.subscriptions {
        state.subscriptions = (**subs).clone();
    }
    if let Ok(nodes) = &warm.manual_nodes {
        state.manual_nodes = (**nodes).clone();
    }
    if let Ok(rules) = &warm.routing_rules {
        state.routing_rules = (**rules).clone();
    } else if let Err(err) = &warm.routing_rules {
        log::warn!("load routing rules during startup: {err}");
        state.routing_repair_error = Some(err.to_string());
    }
    state.custom_presets =
        v2ray_rs_core::persistence::load_custom_presets(&ctx.paths).unwrap_or_default();
    if let Ok(latency) = &warm.latency {
        state.hydrate_latency(latency);
    }
    state.sync_save_baselines();
    state.detected_backends = detect_all();
    let (tun_ready, antidpi_ready) = live.probe_capabilities(&startup_settings);
    state.tun_net_admin_ready = tun_ready;
    state.antidpi_caps_ready = antidpi_ready;
    state.themes_dir_display = theme::user_themes_dir(&ctx.paths).display().to_string();
    state.recompute_active_nodes();
    live.refresh_config_preview(&mut state);

    if let Some(err) = repair_error {
        state.repair_error = Some(err);
    }
    if state.repair_error.is_some() || state.routing_repair_error.is_some() {
        state.surface = PrimarySurface::SettingsRepair;
    } else if !startup_settings.onboarding_complete {
        state.surface = PrimarySurface::Onboarding;
    }
    state.lifecycle.minimize_to_tray = startup_settings.minimize_to_tray;
    state.lifecycle.tray_service_active = tray_handle.is_some();
    state.lifecycle.tray_host_registered = status_notifier_host_registered(rt.handle());

    let rt_handle = rt.handle().clone();
    let paths_for_theme = ctx.paths.clone();
    let live_for_loop = Arc::clone(&live);
    let qual_keys = if crate::qual_workload::is_enabled(&ctx.profile) {
        Some(crate::qual_workload::collect_keys(&state.subscriptions))
    } else {
        None
    };

    let startup_error = Arc::new(Mutex::new(None::<String>));
    let startup_error_for_window = Arc::clone(&startup_error);

    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            shell::bind_global_keys(cx);
            theme::load_builtin_themes(cx);
            theme::init_user_theme_watcher(&paths_for_theme, cx);

            let live_for_open = Arc::clone(&live_for_loop);
            let rt_for_open = rt_handle.clone();
            cx.spawn(async move |cx| {
                if let Err(failure) = open_main_window(
                    WindowStateSource::Initial(Box::new(state)),
                    &live_for_open,
                    &rt_for_open,
                    cx,
                )
                .await
                {
                    log::error!("{}; giving up on the first window", failure.error);
                    if let Ok(mut slot) = startup_error_for_window.lock() {
                        *slot = Some(failure.error);
                    }
                    cx.update(|cx| cx.quit());
                    return;
                }
                if let Some(keys) = qual_keys {
                    let stats = crate::qual_workload::WorkloadStats::from_env();
                    let tx = live_for_open.ui_tx.clone();
                    crate::qual_workload::spawn(&rt_for_open, keys, stats, move |tick, stats| {
                        tx.send(UiEvent::QualWorkloadTick(tick, stats)).is_ok()
                    });
                }
                while let Some(event) = ui_rx.recv().await {
                    let live_ref = Arc::clone(&live_for_loop);
                    cx.update(|cx| handle_ui_event(event, &live_ref, cx));
                }
            })
            .detach();
        });

    ticker_shutdown_tx.send_replace(true);
    let _ = rt.block_on(tokio::time::timeout(Duration::from_secs(5), ticker_handle));

    if let Some(handle) = tray_handle {
        rt.block_on(handle.shutdown());
    }
    if let Some(service) = activation_service {
        rt.block_on(service.shutdown());
    }
    if let Some(service) = live.geodata_service.lock().unwrap().take() {
        rt.block_on(service.shutdown());
    }

    drop(_rt_guard);
    drop(rt);

    if let Some(error) = startup_error.lock().ok().and_then(|mut slot| slot.take()) {
        return Err(error);
    }

    Ok(())
}

async fn open_main_window(
    state_source: WindowStateSource,
    live: &Arc<LiveRuntime>,
    rt_handle: &tokio::runtime::Handle,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<MainWindow, OpenWindowFailure> {
    let (initial_state, retained_view) = match state_source {
        WindowStateSource::Initial(state) => (Some(*state), None),
        WindowStateSource::Retained(view) => (None, Some(view)),
    };
    let pending_state = Rc::new(RefCell::new(initial_state));
    let live_for_window = Arc::clone(live);
    let rt_for_open = rt_handle.clone();
    let holder_for_window = Rc::clone(&pending_state);
    let retained_for_window = retained_view.clone();

    let open_task = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(
                gpui_kit::Bounds::centered(None, size(px(1080.0), px(760.0)), cx),
            )),
            titlebar: Some(TitlebarOptions {
                title: Some("V2Ray Manager".into()),
                ..TitlebarOptions::default()
            }),
            app_id: Some(live.app_id.clone()),
            window_min_size: Some(size(px(640.0), px(480.0))),
            ..WindowOptions::default()
        };

        gpui_kit::open_window(options, cx, move |window, cx| {
            let state = match retained_for_window {
                Some(view) => view.update(cx, |shell, _| {
                    let settings = shell.state.desktop.settings.clone();
                    std::mem::replace(&mut shell.state, ShellState::new(settings))
                }),
                None => holder_for_window
                    .borrow_mut()
                    .take()
                    .expect("the window build closure receives the pending state"),
            };
            theme::apply_theme_preference(&state.desktop.settings.appearance, Some(window), cx);
            let view = cx.new(|cx| {
                ShellView::new(
                    state,
                    build_live_callbacks(Arc::clone(&live_for_window)),
                    window,
                    cx,
                )
            });

            let view_for_close = view.clone();
            let rt_for_close = rt_for_open.clone();
            let live_for_close = Arc::clone(&live_for_window);
            window.on_window_should_close(cx, move |_window, cx| {
                let host_registered = status_notifier_host_registered(&rt_for_close);
                let decision = view_for_close.update(cx, |shell, _| {
                    let desktop = &shell.state.desktop;
                    shell
                        .state
                        .lifecycle
                        .on_close_requested(desktop, host_registered)
                });
                match decision {
                    CloseDecision::Hide => true,
                    CloseDecision::StartQuit => {
                        let now = view_for_close.update(cx, |shell, cx| {
                            request_quit(&live_for_close, &mut shell.state, cx)
                        });
                        if now {
                            cx.quit();
                        }
                        now
                    }
                    CloseDecision::KeepVisibleForAttention => false,
                }
            });
            *live_for_window.main_window.lock().unwrap() = Some(MainWindow {
                handle: window.window_handle(),
                view: view.clone(),
            });
            view
        })
    });

    let (handle, view) = open_task.await.map_err(|err| OpenWindowFailure {
        error: err.to_string(),
    })?;

    let main = MainWindow { handle, view };
    *live.main_window.lock().unwrap() = Some(main.clone());
    main.view
        .update(cx, |shell, _| shell.state.lifecycle.on_window_opened());
    let _ = main
        .handle
        .update(cx, |_, window, _| window.activate_window());
    Ok(main)
}

/// Presents the main window: activates the live window, or consults the
/// lifecycle on the retained view when only the window was lost.
fn present_main_window(
    live: &Arc<LiveRuntime>,
    activation_token: Option<String>,
    cx: &mut gpui_kit::App,
) {
    let Some(main) = live.main_window.lock().unwrap().clone() else {
        log::warn!("present requested before any main window opened");
        return;
    };
    if main.view.update(cx, |shell, _| shell.state.lifecycle.phase) == WindowPhase::Quitting {
        return;
    }
    if main
        .handle
        .update(cx, |_, window, _| window.activate_window())
        .is_ok()
    {
        main.view
            .update(cx, |shell, _| shell.state.lifecycle.on_window_activated());
        return;
    }
    main.view
        .update(cx, |shell, _| shell.state.lifecycle.on_window_lost());
    match main.view.update(cx, |shell, _| {
        shell.state.lifecycle.request_present(activation_token)
    }) {
        OpenDecision::SpawnOpenWindow(_) => spawn_reopen_main_window(live, main.view, cx),
        OpenDecision::CoalesceInFlight => log::debug!("main window reopen already in flight"),
        OpenDecision::FocusExisting(_) | OpenDecision::IgnoreQuitting => {}
    }
}

fn spawn_reopen_main_window(
    live: &Arc<LiveRuntime>,
    view: gpui_kit::Entity<ShellView>,
    cx: &mut gpui_kit::App,
) {
    let live_for_reopen = Arc::clone(live);
    cx.spawn(async move |cx| {
        reopen_main_window(live_for_reopen, view, cx).await;
    })
    .detach();
}

/// Recreates the main window from the state parked in the retained view. The
/// lifecycle bounds the automatic retries; renewed activation or a restored
/// tray host restarts presentation after a retained failure.
async fn reopen_main_window(
    live: Arc<LiveRuntime>,
    view: gpui_kit::Entity<ShellView>,
    cx: &mut gpui_kit::AsyncApp,
) {
    loop {
        let failure = match open_main_window(
            WindowStateSource::Retained(view.clone()),
            &live,
            &live.rt,
            cx,
        )
        .await
        {
            Ok(_) => return,
            Err(failure) => failure,
        };
        let decision = view.update(cx, |shell, _| {
            let ShellState {
                lifecycle, desktop, ..
            } = &mut shell.state;
            lifecycle.on_reopen_failed(&failure.error, desktop)
        });
        match decision {
            ReopenFailureDecision::RetryOnce { diagnostic } => {
                log::warn!("{diagnostic}; retrying once in 2s");
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
            ReopenFailureDecision::RetainForRenewedActivation { diagnostic } => {
                log::warn!("{diagnostic}; keeping the app alive for renewed activation");
                return;
            }
            ReopenFailureDecision::OrderlyShutdown { diagnostic } => {
                log::warn!("{diagnostic}; requesting orderly shutdown");
                let now = view.update(cx, |shell, cx| request_quit(&live, &mut shell.state, cx));
                if now {
                    cx.update(|cx| cx.quit());
                }
                return;
            }
        }
    }
}

async fn discard_runtime_changes(
    store: &WorkspaceStore,
    snapshot: &RuntimeConfigSnapshot,
    baseline: SettingsBaseline,
) -> Result<AppSettings, String> {
    let settings = confirm_discard_runtime_changes(store, snapshot, baseline).await?;
    let subscriptions = snapshot.restore_subscriptions();
    let restored = store
        .enqueue_update_subscriptions(move |target| {
            *target = subscriptions;
        })
        .await;
    let barrier = store.enqueue_barrier().await;
    match restored {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => return Err(format!("restore subscriptions failed: {err}")),
        Err(_) => return Err("workspace writer stopped".to_string()),
    }
    match barrier {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return Err(format!("discard writes did not commit: {err}")),
        Err(_) => return Err("workspace writer stopped".to_string()),
    }
    Ok(settings)
}

pub(crate) async fn commit_refreshed_subscription(
    store: &WorkspaceStore,
    fetched: Subscription,
    expected_source: SubscriptionSource,
) -> Result<(usize, Arc<Vec<Subscription>>), String> {
    let count = fetched.nodes.len();
    let sub_id = fetched.id;
    let receipt = store.enqueue_guarded_refresh_subscriptions(move |subscriptions| {
        let Some(slot) = subscriptions.iter_mut().find(|s| s.id == sub_id) else {
            return Err("Subscription source changed during the refresh".to_string());
        };
        if slot.source != expected_source {
            return Err("Subscription source changed during the refresh".to_string());
        }
        let Subscription {
            mut nodes,
            last_updated,
            imported_profile,
            ..
        } = fetched;
        for node in &mut nodes {
            if let Some(existing) = slot
                .nodes
                .iter()
                .find(|old| old.id == node.id && same_connection(&old.node, &node.node))
            {
                node.enabled = existing.enabled;
                node.last_latency_ms = existing.last_latency_ms;
                node.last_real_delay_ms = existing.last_real_delay_ms;
            }
        }
        slot.nodes = nodes;
        slot.last_updated = last_updated;
        slot.imported_profile = imported_profile;
        Ok(count)
    });
    match receipt.await {
        Ok(Ok(Ok(pair))) => Ok(pair),
        Ok(Ok(Err(err))) => Err(err),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("workspace writer stopped".to_string()),
    }
}

fn start_routing_write(live: &LiveRuntime, desktop: &mut Desktop, draft: RoutingDraft) -> u64 {
    let seq = desktop.begin_routing_write();
    let revision = draft.revision;
    let receipt = live.store.enqueue_save_routing_rules(draft.rules);
    let ui_tx = live.ui_tx.clone();
    live.rt.spawn(async move {
        let result = match receipt.await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(format!("Failed to save routing rules: {err}")),
            Err(_) => Err("Failed to save routing rules: workspace writer stopped".to_string()),
        };
        let _ = ui_tx.send(UiEvent::RoutingRulesSaved {
            seq: Some(seq),
            revision,
            result,
        });
    });
    seq
}

fn build_live_callbacks(live: Arc<LiveRuntime>) -> ShellCallbacks {
    ShellCallbacks {
        on_toggle_connect: {
            let live = Arc::clone(&live);
            Box::new(move |shell| match shell.desktop.process_state {
                ProcessState::Stopped | ProcessState::Error(_) => {
                    live.start_connection(shell, None, ConnectOrigin::User);
                }
                ProcessState::Starting | ProcessState::Running => {
                    live.stop_connection(shell, StopReason::UserStop);
                }
                ProcessState::Stopping => {}
            })
        },
        on_connect_node: {
            let live = Arc::clone(&live);
            Box::new(move |shell, target, origin| {
                live.start_connection(shell, Some(target), origin);
            })
        },
        on_apply_restart: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if !shell.desktop.can_restart() || shell.discard_in_flight {
                    return;
                }
                live.flush_workspace(shell, PersistenceKind::Restart);
            })
        },
        on_discard_restart: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if shell.discard_in_flight
                    || !shell.desktop.restart_required
                    || !shell.desktop.routing_write_allowed()
                    || shell.desktop.exit_issued
                {
                    return;
                }
                let Some(snapshot) = shell.desktop.runtime_snapshot.clone() else {
                    return;
                };
                let baseline = SettingsBaseline::new(&shell.desktop.settings);
                shell.preferences_error = None;
                shell.request_discard_restart();
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = discard_runtime_changes(&store, &snapshot, baseline).await;
                    let _ = ui_tx.send(UiEvent::DiscardFinished {
                        result: Box::new(result),
                        snapshot,
                    });
                });
            })
        },
        on_retry_cleanup: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let generation = shell.desktop.connection_generation;
                let has_handle = live.active_session.lock().unwrap().is_some();
                if !shell.desktop.request_cleanup_retry(has_handle) {
                    return;
                }
                if let Err(err) = live.runner.retry_cleanup(generation) {
                    shell.desktop.cleanup_retry_in_flight = false;
                    shell.status_notice = Some(format!("Retry cleanup failed: {err:?}"));
                }
            })
        },
        on_reset_settings: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.store.enqueue_reset_settings();
                match live.rt.block_on(receipt) {
                    Ok(Ok(_)) => shell.confirm_settings_repair(),
                    Ok(Err(err)) => {
                        shell.status_notice =
                            Some(format!("{}: {err}", tr("Failed to reset settings")));
                    }
                    Err(_) => {
                        shell.status_notice = Some(format!(
                            "{}: workspace writer stopped",
                            tr("Failed to reset settings")
                        ));
                    }
                }
            })
        },
        on_reset_routing_rules: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.store.enqueue_reset_routing_rules();
                match live.rt.block_on(receipt) {
                    Ok(Ok(_)) => shell.confirm_routing_repair(),
                    Ok(Err(err)) => {
                        shell.status_notice =
                            Some(format!("{}: {err}", tr("Failed to reset routing rules")));
                    }
                    Err(_) => {
                        shell.status_notice = Some(format!(
                            "{}: workspace writer stopped",
                            tr("Failed to reset routing rules")
                        ));
                    }
                }
            })
        },
        on_save_settings: {
            let live = Arc::clone(&live);
            Box::new(move |shell, settings, seq| {
                let baseline = shell.settings_baseline.clone();
                let receipt = live.store.enqueue_preferences(baseline, settings);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(committed)) => Ok(committed),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    let _ = ui_tx.send(UiEvent::SettingsSaved { seq, result });
                });
            })
        },
        on_save_subscriptions: {
            let live = Arc::clone(&live);
            let applied_revision = Arc::new(Mutex::new(0u64));
            Box::new(move |shell| {
                if shell.discard_in_flight {
                    return;
                }
                let (revision, subs) = shell.begin_subscriptions_save();
                live.subscriptions_save_revision
                    .store(revision, Ordering::Release);
                live.update_restart_banner(shell);
                live.refresh_config_preview(shell);
                live.sync_geodata_refresh(shell);
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                let applied = Arc::clone(&applied_revision);
                live.rt.spawn(async move {
                    let result =
                        match store
                            .enqueue_update_subscriptions(move |target| {
                                let mut applied = applied.lock().unwrap();
                                if revision > *applied {
                                    *applied = revision;
                                    *target = subs;
                                }
                            })
                            .await
                        {
                            Ok(Ok(((), committed))) => Ok(committed),
                            Ok(Err(err)) => Err(format!("Failed to save subscriptions: {err}")),
                            Err(_) => Err("Failed to save subscriptions: workspace writer stopped"
                                .to_string()),
                        };
                    let _ = ui_tx.send(UiEvent::SubscriptionsSaved { revision, result });
                });
            })
        },
        on_save_manual_nodes: {
            let live = Arc::clone(&live);
            let applied_revision = Arc::new(Mutex::new(0u64));
            Box::new(move |shell| {
                if shell.discard_in_flight {
                    return;
                }
                let (revision, nodes) = shell.begin_manual_nodes_save();
                live.update_restart_banner(shell);
                live.refresh_config_preview(shell);
                live.sync_geodata_refresh(shell);
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                let applied = Arc::clone(&applied_revision);
                live.rt.spawn(async move {
                    let result = match store
                        .enqueue_update_manual_nodes(move |target| {
                            let mut applied = applied.lock().unwrap();
                            if revision > *applied {
                                *applied = revision;
                                *target = nodes;
                            }
                        })
                        .await
                    {
                        Ok(Ok(((), committed))) => Ok(committed),
                        Ok(Err(err)) => Err(format!("Failed to save manual nodes: {err}")),
                        Err(_) => {
                            Err("Failed to save manual nodes: workspace writer stopped".to_string())
                        }
                    };
                    let _ = ui_tx.send(UiEvent::ManualNodesSaved { revision, result });
                });
            })
        },
        on_save_routing_rules: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if shell.routing_repair_error.is_some() {
                    shell.preferences_error = Some(tr(
                        "Routing rules could not be loaded. Reset them before saving.",
                    ));
                    return;
                }
                let (revision, rules) = crate::gpui_app::preferences::take_routing_save_request()
                    .unwrap_or_else(|| (0, shell.routing_rules.clone()));
                if shell.discard_in_flight {
                    let _ = live.ui_tx.send(UiEvent::RoutingRulesSaved {
                        seq: None,
                        revision,
                        result: Err(tr(
                            "Routing changes are paused while pending changes are discarded.",
                        )),
                    });
                    return;
                }
                let draft = RoutingDraft {
                    dialog_id: 0,
                    revision,
                    rules,
                };
                match shell.desktop.stage_routing(draft) {
                    RoutingEdit::Save(draft) => {
                        live.refresh_routing_dependents(shell);
                        start_routing_write(&live, &mut shell.desktop, draft);
                    }
                    RoutingEdit::Deferred => {
                        live.refresh_routing_dependents(shell);
                    }
                    RoutingEdit::RestoreCommitted => {
                        let _ = live.ui_tx.send(UiEvent::RoutingRulesSaved {
                            seq: None,
                            revision,
                            result: Err(tr(
                                "Routing changes are paused while saving before restart or quit.",
                            )),
                        });
                    }
                }
            })
        },
        on_save_custom_preset: {
            let live = Arc::clone(&live);
            Box::new(move |shell, name| {
                let preset =
                    Preset::from_rules(&name, "Custom preset", shell.routing_rules.rules());
                match v2ray_rs_core::persistence::save_preset(&live.paths, &preset) {
                    Ok(()) => {
                        shell.custom_presets =
                            v2ray_rs_core::persistence::load_custom_presets(&live.paths)
                                .unwrap_or_default();
                        shell.preferences_error = None;
                        shell.preferences_feedback =
                            Some(format!("{}: {name}", tr("Saved preset")));
                    }
                    Err(err) => {
                        shell.preferences_error =
                            Some(format!("{}: {err}", tr("Failed to save preset")));
                    }
                }
            })
        },
        on_delete_custom_preset: {
            let live = Arc::clone(&live);
            Box::new(move |shell, name| {
                match v2ray_rs_core::persistence::delete_preset(&live.paths, &name) {
                    Ok(_) => {
                        shell.custom_presets =
                            v2ray_rs_core::persistence::load_custom_presets(&live.paths)
                                .unwrap_or_default();
                        shell.preferences_error = None;
                        shell.preferences_feedback =
                            Some(format!("{}: {name}", tr("Deleted preset")));
                    }
                    Err(err) => {
                        shell.preferences_error =
                            Some(format!("{}: {err}", tr("Failed to delete preset")));
                    }
                }
            })
        },
        on_refresh_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                shell.refreshing_subs.insert(sub_id);
                let revision = shell.subscriptions_save_revision;
                let ui_tx = live.ui_tx.clone();
                let store = live.store.clone();
                live.rt.spawn(async move {
                    let expected_source = sub.source.clone();
                    let result = match SubscriptionService::new().refresh(sub).await {
                        Ok((updated, _report)) => {
                            commit_refreshed_subscription(&store, updated, expected_source).await
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    let _ = ui_tx.send(UiEvent::SubscriptionRefreshed {
                        sub_id,
                        revision,
                        result,
                    });
                });
            })
        },
        on_ping_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                shell.pinging_subs.insert(sub_id);
                let targets = probe_targets(&sub.nodes);
                let revision = live.next_latency_revision();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let results = ping_nodes(&sub.nodes).await;
                    let latencies: Vec<(Uuid, Option<u64>)> = sub
                        .nodes
                        .iter()
                        .zip(results)
                        .map(|(n, ms)| (n.id, ms))
                        .collect();
                    let _ = ui_tx.send(UiEvent::SubscriptionPinged {
                        sub_id,
                        targets,
                        revision,
                        latencies,
                    });
                });
            })
        },
        on_real_delay_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                let settings = shell.desktop.settings.clone();
                let Some(binary) = live.resolve_backend_binary(&settings) else {
                    shell.status_notice = Some(tr("Backend binary not found for Real Delay probe"));
                    return;
                };
                shell.real_delay_subs.insert(sub_id);
                let paths = live.paths.clone();
                let targets = probe_targets(&sub.nodes);
                let revision = live.next_latency_revision();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let node_refs: Vec<&SubscriptionNode> = sub.nodes.iter().collect();
                    let report = measure_real_delay(
                        settings.backend.backend_type,
                        &binary,
                        &node_refs,
                        &settings.real_delay,
                        &paths,
                    )
                    .await;
                    let delays: Vec<(Uuid, Option<u64>)> = sub
                        .nodes
                        .iter()
                        .zip(report.results)
                        .map(|(n, ms)| (n.id, ms))
                        .collect();
                    let egress: Vec<(Uuid, Option<EgressSample>)> = sub
                        .nodes
                        .iter()
                        .zip(report.egress)
                        .map(|(n, eg)| (n.id, eg))
                        .collect();
                    let _ = ui_tx.send(UiEvent::SubscriptionProbeFinished {
                        sub_id,
                        is_availability: false,
                        targets,
                        revision,
                        delays,
                        egress,
                        verdicts: Vec::new(),
                        diagnostic: report.diagnostic,
                    });
                });
            })
        },
        on_availability_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                let settings = shell.desktop.settings.clone();
                let Some(binary) = live.resolve_backend_binary(&settings) else {
                    shell.status_notice =
                        Some(tr("Backend binary not found for availability check"));
                    return;
                };
                shell.availability_subs.insert(sub_id);
                let paths = live.paths.clone();
                let targets = probe_targets(&sub.nodes);
                let revision = live.next_latency_revision();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let node_refs: Vec<&SubscriptionNode> = sub.nodes.iter().collect();
                    let services = builtin_service_checks();
                    let report = check_node_availability(
                        settings.backend.backend_type,
                        &binary,
                        &node_refs,
                        &settings.real_delay,
                        &paths,
                        services,
                    )
                    .await;
                    let delays: Vec<(Uuid, Option<u64>)> = sub
                        .nodes
                        .iter()
                        .zip(report.results)
                        .map(|(n, ms)| (n.id, ms))
                        .collect();
                    let egress: Vec<(Uuid, Option<EgressSample>)> = sub
                        .nodes
                        .iter()
                        .zip(report.egress)
                        .map(|(n, eg)| (n.id, eg))
                        .collect();
                    let verdicts: Vec<(Uuid, HashMap<String, VerdictRecord>)> = sub
                        .nodes
                        .iter()
                        .zip(report.verdicts)
                        .map(|(n, v)| (n.id, v))
                        .collect();
                    let _ = ui_tx.send(UiEvent::SubscriptionProbeFinished {
                        sub_id,
                        is_availability: true,
                        targets,
                        revision,
                        delays,
                        egress,
                        verdicts,
                        diagnostic: report.diagnostic,
                    });
                });
            })
        },
        on_ping_manual_node: {
            let live = Arc::clone(&live);
            Box::new(move |shell, node_id| {
                let Some(manual) = shell.manual_nodes.iter().find(|n| n.id == node_id).cloned()
                else {
                    return;
                };
                let ui_tx = live.ui_tx.clone();
                let target = ProbeTarget {
                    node_id: manual.id,
                    connection: manual.node.clone(),
                };
                let revision = live.next_latency_revision();
                live.rt.spawn(async move {
                    let synthetic = [SubscriptionNode {
                        id: manual.id,
                        node: manual.node,
                        enabled: manual.enabled,
                        last_latency_ms: None,
                        last_real_delay_ms: None,
                    }];
                    let latency_ms = ping_nodes(&synthetic).await.into_iter().next().flatten();
                    let _ = ui_tx.send(UiEvent::ManualNodePinged {
                        target,
                        revision,
                        latency_ms,
                    });
                });
            })
        },
        on_clear_manual_node_samples: {
            let live = Arc::clone(&live);
            Box::new(move |_, node_id| {
                let revision = live.next_latency_revision();
                let latency_writes = Arc::clone(&live.latency_writes);
                let store = live.store.clone();
                live.rt.spawn(async move {
                    let key = ConnectionNodeRef::Manual { node_id };
                    let _ = store
                        .enqueue_update_latency_snapshot(move |snap| {
                            if latency_writes.lock().unwrap().accept(key, revision) {
                                snap.remove(key);
                            }
                        })
                        .await;
                });
            })
        },
        on_refresh_config_preview: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                live.refresh_config_preview(shell);
            })
        },
        on_grant_privileges: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let settings = shell.desktop.settings.clone();
                let Some(backend_path) = live.resolve_backend_binary(&settings) else {
                    shell.preferences_error =
                        Some(tr("Selected backend binary not found on system"));
                    return;
                };
                let helper_path = v2ray_rs_process::helper_path();
                if !helper_path.exists() {
                    shell.preferences_error = Some(tr("v2ray-rs-netctl helper binary not found"));
                    return;
                }
                let antidpi_path = v2ray_rs_process::antidpi_path();
                let antidpi_opt = antidpi_path.exists().then_some(antidpi_path);
                let live_bg = Arc::clone(&live);
                shell.preferences_feedback =
                    Some(tr("Requesting elevated privileges via pkexec..."));
                live.rt.spawn_blocking(move || {
                    let result = v2ray_rs_process::grant(
                        &backend_path,
                        &helper_path,
                        antidpi_opt.as_deref(),
                    )
                    .map(|_| ())
                    .map_err(|e| e.to_string());
                    let (tun_ready, antidpi_ready) = live_bg.probe_capabilities(&settings);
                    let _ = live_bg.ui_tx.send(UiEvent::PrivilegesFinished {
                        result,
                        tun_ready,
                        antidpi_ready,
                    });
                });
            })
        },
        on_run_with_bypass: {
            let live = Arc::clone(&live);
            Box::new(move |shell, raw_cmd| {
                let argv = match parse_bypass_argv(&raw_cmd) {
                    Ok(args) if !args.is_empty() => args,
                    Ok(_) => {
                        shell.preferences_error = Some(tr("Enter a command to run"));
                        return;
                    }
                    Err(err) => {
                        shell.preferences_error = Some(err.to_string());
                        return;
                    }
                };
                let run_bin = v2ray_rs_process::run_path();
                if !run_bin.exists() {
                    shell.preferences_error = Some(tr("v2ray-rs-run wrapper binary not found"));
                    return;
                }
                match Command::new(&run_bin).args(&argv).spawn() {
                    Ok(_) => {
                        shell.preferences_error = None;
                        shell.preferences_feedback =
                            Some(format!("{}: {}", tr("Launched with bypass"), raw_cmd));
                    }
                    Err(err) => {
                        shell.preferences_error =
                            Some(format!("{}: {err}", tr("Failed to launch bypass command")));
                    }
                }
                let _ = &live;
            })
        },
        on_complete_onboarding: {
            let live = Arc::clone(&live);
            Box::new(move |shell, backend| {
                if shell.discard_in_flight {
                    return;
                }
                shell.complete_onboarding(backend);
                let settings = shell.desktop.settings.clone();
                let baseline = shell.settings_baseline.clone();
                let seq = shell.desktop.begin_settings_write();
                let receipt = live.store.enqueue_preferences(baseline, settings);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(committed)) => Ok(committed),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("workspace writer stopped".to_string()),
                    };
                    let _ = ui_tx.send(UiEvent::SettingsSaved { seq, result });
                });
            })
        },
        on_operator_recover: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if let Some(pid) = shell.desktop.foreign_tun_owner {
                    shell.status_notice = Some(foreign_controller_notice(pid));
                    return;
                }
                if !shell.desktop.begin_tun_operator_recovery() {
                    return;
                }
                live.publish_tray(shell);
                let paths = live.paths.clone();
                let fallback_iface = shell.desktop.settings.tun.interface_name.clone();
                let fallback_backend = shell.desktop.settings.backend.backend_type;
                let ui_tx = live.ui_tx.clone();
                let lifecycle = live.tun_lifecycle.clone();
                live.rt.spawn(async move {
                    let _lifecycle = lifecycle.lock().await;
                    let result =
                        match operator_recovery_target(&paths, &fallback_iface, fallback_backend) {
                            Ok((iface, backend)) => {
                                let helper = v2ray_rs_process::helper_path();
                                let run =
                                    v2ray_rs_process::operator_recover(&helper, &iface, backend)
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
                    let _ = ui_tx.send(UiEvent::OperatorRecoveryFinished(result));
                });
            })
        },
        on_download_geodata: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if shell.downloading_geodata {
                    return;
                }
                shell.downloading_geodata = true;
                shell.status_notice = Some(tr("Downloading geodata..."));
                let paths = live.paths.clone();
                let backend = shell.desktop.settings.backend.backend_type;
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn_blocking(move || {
                    let res = geodata_service::update_geodata(&paths, backend);
                    let _ = ui_tx.send(UiEvent::GeodataFinished(res));
                });
            })
        },
        on_clear_logs: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                live.runner.logs().clear();
                shell.clear_logs();
            })
        },
        on_quit_app: {
            let live = Arc::clone(&live);
            Box::new(move |shell, cx| request_quit(&live, shell, cx))
        },
    }
}

fn clear_stopped_session<T>(
    active_session: &Mutex<Option<Arc<T>>>,
    shell: &mut ShellState,
    stopped: bool,
) -> bool {
    if !stopped {
        return false;
    }
    shell.active_node = None;
    shell.logs.set_running(false);
    *active_session.lock().unwrap() = None;
    true
}

fn present_recovery_window(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
) {
    let mut decision = shell.lifecycle.present_for_recovery();
    let Some(main) = live.main_window.lock().unwrap().clone() else {
        log::warn!("recovery presentation requested before any main window opened");
        return;
    };
    if main
        .handle
        .update(cx, |_, window, _| window.activate_window())
        .is_ok()
    {
        shell.lifecycle.on_window_activated();
        return;
    }
    shell.lifecycle.on_window_lost();
    if matches!(decision, OpenDecision::FocusExisting(_)) {
        decision = shell.lifecycle.present_for_recovery();
    }
    match decision {
        OpenDecision::SpawnOpenWindow(_) => spawn_reopen_main_window(live, main.view, cx),
        OpenDecision::CoalesceInFlight => log::debug!("main window reopen already in flight"),
        OpenDecision::FocusExisting(_) | OpenDecision::IgnoreQuitting => {}
    }
}

/// Routes every ordinary exit through the shared lifecycle and desktop
/// controller. Returns true only when the caller may call `cx.quit()` now.
fn request_quit(live: &Arc<LiveRuntime>, shell: &mut ShellState, _cx: &mut gpui_kit::App) -> bool {
    match shell.lifecycle.on_quit_signal(&mut shell.desktop, false) {
        SignalOutcome::ForceExit => {
            log::warn!("quit requested again while exit is pending, exiting");
            live.publish_tray(shell);
            true
        }
        SignalOutcome::StartQuitFlush => {
            if shell.discard_in_flight {
                live.publish_tray(shell);
            } else {
                live.flush_workspace(shell, PersistenceKind::Quit);
            }
            false
        }
        SignalOutcome::AwaitShutdown => {
            live.publish_tray(shell);
            false
        }
    }
}

fn apply_flush_decision(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    decision: FlushDecision,
) -> bool {
    match decision {
        FlushDecision::Wait => false,
        FlushDecision::Unsaved {
            workspace,
            settings,
            routing,
        } => {
            let errors: Vec<String> = [
                (workspace, tr("Failed to save workspace changes")),
                (settings, tr("Failed to save settings")),
                (routing, tr("Failed to save routing rules")),
            ]
            .into_iter()
            .filter_map(|(error, label)| error.map(|error| format!("{label}: {error}")))
            .collect();
            shell.status_notice = Some(errors.join("; "));
            present_recovery_window(live, shell, cx);
            live.publish_tray(shell);
            false
        }
        FlushDecision::FlushAgain => {
            live.flush_workspace(shell, PersistenceKind::Quit);
            false
        }
        FlushDecision::Quit => finish_quit(live, shell, cx),
        FlushDecision::Restart => {
            if let Some(node) = shell.active_node {
                shell.desktop.session_target = Some(SessionTarget {
                    node,
                    established: true,
                });
            }
            live.stop_connection(shell, StopReason::ApplyRestart);
            false
        }
        FlushDecision::Connect => false,
    }
}

fn finish_quit(live: &Arc<LiveRuntime>, shell: &mut ShellState, cx: &mut gpui_kit::App) -> bool {
    let has_handle = live.active_session.lock().unwrap().is_some();
    let marker_present =
        v2ray_rs_core::persistence::tun_session_pending(&live.paths).unwrap_or(false);
    let effect =
        shell
            .lifecycle
            .evaluate_finish_quit(&mut shell.desktop, has_handle, marker_present);
    let exit = match effect {
        QuitEffect::PresentRecovery => {
            present_recovery_window(live, shell, cx);
            false
        }
        QuitEffect::ReportUnsavedSettings(error) => {
            shell.status_notice = Some(format!(
                "{}: {error}. {}",
                tr("Failed to save settings"),
                tr("Your edits were not saved")
            ));
            present_recovery_window(live, shell, cx);
            false
        }
        QuitEffect::Proceed(QuitPlan::Exit) => true,
        QuitEffect::Proceed(QuitPlan::Stop) => {
            live.stop_connection(shell, StopReason::AppQuit);
            false
        }
        QuitEffect::Proceed(QuitPlan::AwaitStopped) => false,
        QuitEffect::Proceed(QuitPlan::Release) => {
            live.release_tun_session(shell);
            false
        }
    };
    live.publish_tray(shell);
    exit
}

fn apply_recovery_continuation(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    continuation: RecoveryContinuation,
) -> bool {
    match continuation {
        RecoveryContinuation::Await => false,
        RecoveryContinuation::PresentRecovery => {
            present_recovery_window(live, shell, cx);
            false
        }
        RecoveryContinuation::FinishQuit => finish_quit(live, shell, cx),
        RecoveryContinuation::Replay(request) => {
            live.start_deferred_connection(shell, request);
            false
        }
    }
}

fn on_workspace_flushed(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    kind: PersistenceKind,
    awaiting: Option<u64>,
    error: Option<String>,
) -> bool {
    let decision = shell
        .desktop
        .workspace_barrier_resolved(kind, awaiting, error);
    apply_flush_decision(live, shell, cx, decision)
}

fn apply_routing_saved(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    seq: Option<u64>,
    revision: u64,
    result: Result<(), String>,
) -> bool {
    let Some(seq) = seq else {
        let completion = crate::gpui_app::preferences::complete_routing_save(cx, revision, result);
        finish_routing_completion(live, shell, completion);
        return false;
    };
    if !shell.desktop.routing_writes_in_flight.contains(&seq) {
        return false;
    }
    live.routing_completions
        .lock()
        .unwrap()
        .insert(seq, (revision, result));
    let mut progressed = false;
    while let Some(first) = shell.desktop.routing_writes_in_flight.first().copied() {
        let Some((revision, result)) = live.routing_completions.lock().unwrap().remove(&first)
        else {
            break;
        };
        progressed = true;
        let error = result.as_ref().err().cloned();
        shell.desktop.finish_routing_write(first, error.as_deref());
        let completion = crate::gpui_app::preferences::complete_routing_save(cx, revision, result);
        finish_routing_completion(live, shell, completion);
        if let Some(next) = shell.desktop.take_ready_routing() {
            start_routing_write(live, &mut shell.desktop, next);
        }
    }
    if !progressed {
        return false;
    }
    let decision = shell.desktop.resume_deferred_flush();
    apply_flush_decision(live, shell, cx, decision)
}

fn finish_routing_completion(
    live: &LiveRuntime,
    shell: &mut ShellState,
    completion: crate::gpui_app::preferences::RoutingSaveCompletion,
) {
    if let Some(err) = completion.error {
        shell.preferences_error = Some(err.clone());
        shell.preferences_feedback = None;
        shell.status_notice = Some(err);
    }
    if let Some(routing) = completion.restored_routing {
        shell.routing_rules = routing;
        live.refresh_routing_dependents(shell);
    }
}

fn on_discard_finished(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    result: Result<AppSettings, String>,
    snapshot: RuntimeConfigSnapshot,
) -> bool {
    let cutoff = if shell.discard_in_flight {
        shell.discard_sequence
    } else {
        shell.desktop.settings_seq
    };
    match result {
        Ok(settings) => {
            shell.complete_discard(Ok(()));
            shell.desktop.settings = settings;
            shell.committed_settings = shell.desktop.settings.clone();
            shell.settings_baseline = SettingsBaseline::new(&shell.committed_settings);
            shell.manual_nodes = snapshot.restore_manual_nodes();
            shell.subscriptions = snapshot.restore_subscriptions();
            shell.routing_rules = snapshot.routing;
            let cutoff = shell.invalidate_pending_receipts_through(cutoff);
            live.routing_completions
                .lock()
                .unwrap()
                .retain(|&seq, _| seq > cutoff);
            live.subscriptions_save_revision
                .store(shell.subscriptions_save_revision, Ordering::Release);
            crate::gpui_app::preferences::invalidate_routing_saves(cx, &shell.routing_rules);
            shell.recompute_active_nodes();
            shell.bump_collection_revision();
            live.refresh_config_preview(shell);
            live.sync_geodata_refresh(shell);
        }
        Err(err) => {
            shell.complete_discard(Err(format!(
                "{}: {err}",
                tr("Failed to discard runtime changes")
            )));
        }
    }
    if shell.desktop.pending_exit && !shell.discard_in_flight {
        return request_quit(live, shell, cx);
    }
    false
}

fn persist_probe_samples(live: &Arc<LiveRuntime>, samples: Vec<(ConnectionNodeRef, ProbeSample)>) {
    if samples.is_empty() {
        return;
    }
    let store = live.store.clone();
    let ui_tx = live.ui_tx.clone();
    live.rt.spawn(async move {
        let receipt = store.enqueue_update_latency_snapshot(move |snapshot| {
            let now = chrono::Utc::now();
            for (key, sample) in samples {
                match sample {
                    ProbeSample::Tcp(latency_ms) => match latency_ms {
                        Some(ms) => snapshot.upsert(key, ms, now),
                        None => clear_tcp_signal(snapshot, key),
                    },
                    ProbeSample::RealDelay {
                        delay_ms,
                        egress,
                        verdicts,
                    } => {
                        if let Some(ms) = delay_ms {
                            snapshot.upsert_real_delay(key, ms, now);
                        }
                        if let Some(eg) = egress {
                            snapshot.upsert_egress(key, eg.address, eg.location, eg.checked_at);
                        }
                        if !verdicts.is_empty() {
                            snapshot.upsert_verdicts(key, verdicts, now);
                        }
                    }
                }
            }
        });
        let error = match receipt.await {
            Ok(Ok(_)) => None,
            Ok(Err(err)) => Some(err.to_string()),
            Err(_) => Some("workspace writer stopped".to_string()),
        };
        if let Some(err) = error {
            let _ = ui_tx.send(UiEvent::Notice(
                tr("Failed to save probe results: {err}").replace("{err}", &err),
            ));
        }
    });
}

fn handle_ui_event(event: UiEvent, live: &Arc<LiveRuntime>, cx: &mut gpui_kit::App) {
    let Some(view) = live
        .main_window
        .lock()
        .unwrap()
        .as_ref()
        .map(|main| main.view.clone())
    else {
        log::warn!("dropped a UI event before any main window opened");
        return;
    };
    match event {
        UiEvent::LogsPaint => {
            let update = live.runner.logs().take_update();
            view.update(cx, |shell, cx| {
                if update.replace {
                    shell.state.clear_logs();
                }
                shell.state.logs.dropped_total += update.dropped as usize;
                if !update.lines.is_empty() {
                    shell.state.append_log_batch(update.lines);
                }
                cx.notify();
            });
        }
        UiEvent::Session(source, session_event) => {
            live.runner.ack_control();
            view.update(cx, |shell, cx| {
                match session_event {
                    SessionEvent::State(generation, state, connection) => {
                        let Some(change) = shell.state.desktop.session_state(
                            generation,
                            &state,
                            connection.clone(),
                        ) else {
                            cx.notify();
                            return;
                        };
                        if clear_stopped_session(
                            &live.active_session,
                            &mut shell.state,
                            change.stopped,
                        ) {
                            if matches!(state, ProcessState::Stopped) {
                                let _ = retire_stopped_tun_journal(&live.paths);
                            }
                        } else if let Some(meta) = &connection {
                            shell.state.active_node = Some(meta.node_ref);
                            if let Some(last) = change.last_success {
                                let last = LastSuccessMetadata {
                                    node_ref: last.node_ref,
                                    connected_at: last.connected_since,
                                };
                                shell.state.desktop.settings.last_success = Some(last.clone());
                                let store = live.store.clone();
                                live.rt.spawn(async move {
                                    let _ = store
                                        .enqueue_update_settings(move |s| {
                                            s.last_success = Some(last);
                                        })
                                        .await;
                                });
                            }
                        }
                        if matches!(state, ProcessState::Running) {
                            shell.state.logs.set_running(true);
                        }
                        let _ = shell.state.desktop.project(&state);
                        if change.stopped && shell.state.desktop.pending_exit {
                            let continuation = shell.state.desktop.after_session_terminal();
                            live.publish_tray(&shell.state);
                            if apply_recovery_continuation(
                                live,
                                &mut shell.state,
                                cx,
                                continuation,
                            ) {
                                cx.quit();
                            }
                        } else {
                            let continuation = shell.state.desktop.session_continuation(
                                &state,
                                change.was_stopping,
                            );
                            live.publish_tray(&shell.state);
                            match continuation.follow_up {
                                Some(SessionFollowUp::Connect(request)) => {
                                    live.start_deferred_connection(&mut shell.state, request);
                                }
                                Some(SessionFollowUp::Retry(timer)) => {
                                    live.schedule_auto_reconnect(timer);
                                }
                                Some(SessionFollowUp::ReleaseParkedTun)
                                    if v2ray_rs_core::persistence::tun_session_pending(
                                        &live.paths,
                                    )
                                    .unwrap_or(false) =>
                                {
                                    live.release_tun_session(&mut shell.state);
                                }
                                _ => {}
                            }
                        }
                    }
                    SessionEvent::Toast(text) => {
                        if source == shell.state.desktop.connection_generation {
                            shell.state.status_notice = Some(text);
                        }
                    }
                    SessionEvent::Health(generation, health) => {
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.desktop.health_failover.note_health(&health);
                            let trigger_failover = matches!(health, Health::Unhealthy(_))
                                && shell.state.desktop.settings.health_check.failover
                                && shell.state.desktop.health_failover.candidates > 1
                                && shell.state.desktop.health_failover.count < MAX_AUTO_RECONNECTS;
                            shell.state.desktop.health = Some(health);
                            if trigger_failover {
                                let failed = shell.state.active_node;
                                shell.state.desktop.health_failover.begin(failed);
                                shell.state.status_notice =
                                    Some(tr("Health check failed — failing over to next node"));
                                live.stop_connection(&mut shell.state, StopReason::HealthFailover);
                            }
                        }
                    }
                    SessionEvent::DnsHealth(generation, failing) => {
                        if generation == shell.state.desktop.connection_generation && failing {
                            shell.state.status_notice =
                                Some(tr("DNS probes are failing on the active connection"));
                        }
                    }
                    SessionEvent::TunGrantRequired(generation) => {
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.status_notice = Some(tr(
                                "TUN mode requires CAP_NET_ADMIN — grant privileges in Preferences → TUN",
                            ));
                        }
                    }
                    SessionEvent::CleanupPending(generation, message) => {
                        if shell
                            .state
                            .desktop
                            .accept_cleanup_failure(generation, &message, false)
                        {
                            live.publish_tray(&shell.state);
                        }
                    }
                    SessionEvent::CleanupRecoveryRequired(generation, message) => {
                        if shell
                            .state
                            .desktop
                            .accept_cleanup_failure(generation, &message, true)
                        {
                            live.publish_tray(&shell.state);
                        }
                    }
                    SessionEvent::EngineDegraded { generation, detail } => {
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.status_notice =
                                Some(format!("{}: {detail}", tr("Anti-DPI degraded")));
                        }
                    }
                    SessionEvent::NodePins(generation, pins) => {
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.desktop.last_good_pins = pins;
                        }
                    }
                    SessionEvent::OfferSubscriptionRefresh { message, .. } => {
                        shell.state.status_notice = Some(message);
                    }
                }
                cx.notify();
            });
        }
        UiEvent::TrayWake => {
            while let Some(input) = live.runner.take_tray_input() {
                match input {
                    TrayInput::Connect => {
                        view.update(cx, |shell, cx| {
                            if matches!(
                                shell.state.desktop.process_state,
                                ProcessState::Stopped | ProcessState::Error(_)
                            ) {
                                live.start_connection(&mut shell.state, None, ConnectOrigin::User);
                                cx.notify();
                            }
                        });
                    }
                    TrayInput::Disconnect(_) => {
                        view.update(cx, |shell, cx| {
                            live.stop_connection(&mut shell.state, StopReason::UserStop);
                            cx.notify();
                        });
                    }
                    TrayInput::ShowWindow => present_main_window(live, None, cx),
                    TrayInput::HostLost => {
                        let decision =
                            view.update(cx, |shell, _| shell.state.lifecycle.on_tray_host_lost());
                        if matches!(decision, OpenDecision::SpawnOpenWindow(_)) {
                            spawn_reopen_main_window(live, view.clone(), cx);
                        }
                    }
                    TrayInput::HostRestored => {
                        let decision = view
                            .update(cx, |shell, _| shell.state.lifecycle.on_tray_host_restored());
                        if matches!(decision, Some(OpenDecision::SpawnOpenWindow(_))) {
                            spawn_reopen_main_window(live, view.clone(), cx);
                        }
                    }
                    TrayInput::Quit => {
                        if view.update(cx, |shell, cx| request_quit(live, &mut shell.state, cx)) {
                            cx.quit();
                            return;
                        }
                    }
                    TrayInput::Saturated => {}
                }
            }
        }
        UiEvent::ActivateWindow => {
            live.activation_pending.store(false, Ordering::Release);
            let token = live.activation_token.lock().unwrap().take();
            present_main_window(live, token, cx);
        }
        UiEvent::QuitSignal => {
            view.update(cx, |shell, cx| {
                let outcome = shell
                    .state
                    .lifecycle
                    .on_quit_signal(&mut shell.state.desktop, true);
                match outcome {
                    SignalOutcome::ForceExit => {
                        log::warn!("quit signal received again while exit is pending, exiting");
                        live.publish_tray(&shell.state);
                        cx.quit();
                    }
                    SignalOutcome::StartQuitFlush => {
                        if shell.state.discard_in_flight {
                            live.publish_tray(&shell.state);
                        } else {
                            live.flush_workspace(&mut shell.state, PersistenceKind::Quit);
                        }
                    }
                    SignalOutcome::AwaitShutdown => {
                        live.publish_tray(&shell.state);
                    }
                }
                cx.notify();
            });
        }
        UiEvent::WorkspaceFlushed {
            kind,
            awaiting,
            error,
        } => {
            view.update(cx, |shell, cx| {
                if on_workspace_flushed(live, &mut shell.state, cx, kind, awaiting, error) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::TunReleaseFinished(result) => {
            view.update(cx, |shell, cx| {
                let recovered = match result {
                    Ok(RecoveryOutcome::ForeignControllerAlive { pid }) => {
                        shell.state.desktop.foreign_tun_owner = Some(pid);
                        shell.state.status_notice = Some(foreign_controller_notice(pid));
                        false
                    }
                    Ok(RecoveryOutcome::Clean | RecoveryOutcome::Recovered) => {
                        shell.state.desktop.foreign_tun_owner = None;
                        true
                    }
                    Err(message) => {
                        shell.state.desktop.park_recovery(&message);
                        shell.state.status_notice = Some(message);
                        false
                    }
                };
                let continuation = shell
                    .state
                    .desktop
                    .recovery_finished(RecoveryKind::Release, recovered);
                live.publish_tray(&shell.state);
                if apply_recovery_continuation(live, &mut shell.state, cx, continuation) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::StartupRecoveryFinished(outcome) => {
            view.update(cx, |shell, cx| {
                let recovered = match outcome {
                    Ok(RecoveryOutcome::Clean | RecoveryOutcome::Recovered) => {
                        shell.state.desktop.foreign_tun_owner = None;
                        true
                    }
                    Ok(RecoveryOutcome::ForeignControllerAlive { pid }) => {
                        shell.state.desktop.foreign_tun_owner = Some(pid);
                        shell.state.status_notice = Some(foreign_controller_notice(pid));
                        false
                    }
                    Err(message) => {
                        shell.state.desktop.park_recovery(&message);
                        false
                    }
                };
                let continuation = shell
                    .state
                    .desktop
                    .recovery_finished(RecoveryKind::Startup, recovered);
                live.publish_tray(&shell.state);
                if apply_recovery_continuation(live, &mut shell.state, cx, continuation) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::DiscardFinished { result, snapshot } => {
            view.update(cx, |shell, cx| {
                if on_discard_finished(live, &mut shell.state, cx, *result, snapshot) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::OperatorRecoveryFinished(result) => {
            view.update(cx, |shell, cx| {
                let recovered = match result {
                    Ok(OperatorRecoveryOutcome::Recovered) => {
                        shell.state.desktop.foreign_tun_owner = None;
                        shell.state.status_notice =
                            Some(tr("TUN operator recovery completed cleanly"));
                        true
                    }
                    Ok(OperatorRecoveryOutcome::ForeignControllerAlive { pid }) => {
                        shell.state.desktop.foreign_tun_owner = Some(pid);
                        shell.state.status_notice = Some(foreign_controller_notice(pid));
                        false
                    }
                    Err(err) => {
                        let message = format!("{}: {err}", tr("Operator recovery failed"));
                        shell.state.desktop.park_recovery(&message);
                        shell.state.status_notice = Some(message);
                        false
                    }
                };
                let continuation = shell
                    .state
                    .desktop
                    .recovery_finished(RecoveryKind::Operator, recovered);
                live.publish_tray(&shell.state);
                if apply_recovery_continuation(live, &mut shell.state, cx, continuation) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::GeodataFinished(result) => {
            view.update(cx, |shell, cx| {
                shell.state.downloading_geodata = false;
                match result {
                    Ok(()) => {
                        shell.state.missing_geodata_notice = false;
                        shell.state.preferences_error = None;
                        shell.state.preferences_feedback = Some(tr("Geodata updated"));
                        shell.state.status_notice = Some(tr("Geodata downloaded successfully"));
                    }
                    Err(err) => {
                        shell.state.preferences_error = Some(err.clone());
                        shell.state.status_notice =
                            Some(format!("{}: {err}", tr("Geodata download failed")));
                    }
                }
                cx.notify();
            });
        }
        UiEvent::AutoReconnectFire(timer_gen) => {
            view.update(cx, |shell, cx| {
                let has_handle = live.active_session.lock().unwrap().is_some();
                if let Some(request) = shell
                    .state
                    .desktop
                    .reconnect_timer_fired(timer_gen, has_handle)
                {
                    live.start_deferred_connection(&mut shell.state, request);
                    cx.notify();
                }
            });
        }
        UiEvent::SubscriptionRefreshed {
            sub_id,
            revision,
            result,
        } => {
            view.update(cx, |shell, cx| {
                shell.state.refreshing_subs.remove(&sub_id);
                if revision != shell.state.subscriptions_save_revision
                    || shell.state.pending_subscriptions_save.is_some()
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok((count, committed)) => {
                        let Some(updated) = committed.iter().find(|s| s.id == sub_id).cloned()
                        else {
                            cx.notify();
                            return;
                        };
                        let name = updated.name.clone();
                        let mut invalidated = Vec::new();
                        if let Some(slot) = shell
                            .state
                            .subscriptions
                            .iter_mut()
                            .find(|s| s.id == sub_id)
                        {
                            for old in &slot.nodes {
                                if !updated.nodes.iter().any(|node| {
                                    node.id == old.id && same_connection(&old.node, &node.node)
                                }) {
                                    invalidated.push(old.id);
                                }
                            }
                            *slot = updated;
                        }
                        for node_id in invalidated {
                            let key = ConnectionNodeRef::Subscription {
                                subscription_id: sub_id,
                                node_id,
                            };
                            shell.state.node_real_delay.remove(&key);
                            shell.state.node_tcp_latency.remove(&key);
                        }
                        shell.state.recompute_active_nodes();
                        shell.state.bump_collection_revision();
                        shell.state.committed_subscriptions = (*committed).clone();
                        shell.state.sources.committed_subscriptions =
                            shell.state.committed_subscriptions.clone();
                        shell.state.subscriptions_committed_revision =
                            shell.state.subscriptions_committed_revision.max(revision);
                        shell.state.subscriptions_rolled_back = false;
                        live.refresh_config_preview(&mut shell.state);
                        shell.state.status_notice =
                            Some(format!("{name}: {count} {}", tr("nodes updated")));
                    }
                    Err(err) => {
                        shell.state.status_notice =
                            Some(format!("{}: {err}", tr("Subscription refresh failed")));
                    }
                }
                cx.notify();
            });
        }
        UiEvent::SettingsSaved { seq, result } => {
            view.update(cx, |shell, cx| {
                if shell.state.on_settings_saved(seq, result) {
                    let (tun_ready, antidpi_ready) =
                        live.probe_capabilities(&shell.state.desktop.settings);
                    shell.state.tun_net_admin_ready = tun_ready;
                    shell.state.antidpi_caps_ready = antidpi_ready;
                    live.refresh_config_preview(&mut shell.state);
                    live.update_restart_banner(&mut shell.state);
                    live.sync_geodata_refresh(&shell.state);
                }
                let decision = shell.state.desktop.resume_deferred_flush();
                if apply_flush_decision(live, &mut shell.state, cx, decision) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::SubscriptionsSaved { revision, result } => {
            view.update(cx, |shell, cx| {
                let error = result.as_ref().err().cloned();
                let rolled_back = shell.state.on_subscriptions_saved(revision, result);
                if rolled_back {
                    if let Some(err) = error {
                        shell.state.status_notice = Some(err);
                    }
                    live.refresh_config_preview(&mut shell.state);
                    live.update_restart_banner(&mut shell.state);
                }
                cx.notify();
            });
        }
        UiEvent::ManualNodesSaved { revision, result } => {
            view.update(cx, |shell, cx| {
                let error = result.as_ref().err().cloned();
                let rolled_back = shell.state.on_manual_nodes_saved(revision, result);
                if rolled_back {
                    if let Some(err) = error {
                        shell.state.status_notice = Some(err);
                    }
                    live.refresh_config_preview(&mut shell.state);
                    live.update_restart_banner(&mut shell.state);
                }
                cx.notify();
            });
        }
        UiEvent::RoutingRulesSaved {
            seq,
            revision,
            result,
        } => {
            view.update(cx, |shell, cx| {
                if apply_routing_saved(live, &mut shell.state, cx, seq, revision, result) {
                    cx.quit();
                }
                cx.notify();
            });
        }
        UiEvent::SubscriptionPinged {
            sub_id,
            targets,
            revision,
            latencies,
        } => {
            view.update(cx, |shell, cx| {
                shell.state.pinging_subs.remove(&sub_id);
                let Some(sub_name) = shell
                    .state
                    .subscriptions
                    .iter()
                    .find(|s| s.id == sub_id)
                    .map(|s| s.name.clone())
                else {
                    cx.notify();
                    return;
                };
                let total = targets.len();
                let accepted = shell.state.apply_probe_results(
                    sub_id,
                    ProbeInputs {
                        targets: &targets,
                        kind: ProbeKind::Latency,
                        delays: &latencies,
                        egress: &[],
                        verdicts: &[],
                        revision,
                    },
                    &live.latency_writes,
                );
                if accepted.is_empty() {
                    cx.notify();
                    return;
                }
                let reachable = accepted
                    .iter()
                    .filter(|(_, sample)| matches!(sample, ProbeSample::Tcp(Some(_))))
                    .count();
                shell.state.status_notice = Some(format!(
                    "{sub_name}: {reachable}/{total} {}",
                    tr("nodes reachable")
                ));
                persist_probe_samples(live, accepted);
                cx.notify();
            });
        }
        UiEvent::SubscriptionProbeFinished {
            sub_id,
            is_availability,
            targets,
            revision,
            delays,
            egress,
            verdicts,
            diagnostic,
        } => {
            view.update(cx, |shell, cx| {
                if is_availability {
                    shell.state.availability_subs.remove(&sub_id);
                } else {
                    shell.state.real_delay_subs.remove(&sub_id);
                }
                let Some(sub_name) = shell
                    .state
                    .subscriptions
                    .iter()
                    .find(|s| s.id == sub_id)
                    .map(|s| s.name.clone())
                else {
                    cx.notify();
                    return;
                };
                let kind = if is_availability {
                    ProbeKind::Availability
                } else {
                    ProbeKind::RealDelay
                };
                let total = targets.len();
                let accepted = shell.state.apply_probe_results(
                    sub_id,
                    ProbeInputs {
                        targets: &targets,
                        kind,
                        delays: &delays,
                        egress: &egress,
                        verdicts: &verdicts,
                        revision,
                    },
                    &live.latency_writes,
                );
                if accepted.is_empty() {
                    cx.notify();
                    return;
                }
                let measured = accepted
                    .iter()
                    .filter(|(_, sample)| {
                        matches!(
                            sample,
                            ProbeSample::RealDelay {
                                delay_ms: Some(_),
                                ..
                            }
                        )
                    })
                    .count();
                shell.state.status_notice = if let Some(diag) = diagnostic {
                    Some(format!("{sub_name}: {diag}"))
                } else if is_availability {
                    Some(format!(
                        "{sub_name}: {measured}/{total} {}",
                        tr("nodes checked")
                    ))
                } else {
                    Some(format!(
                        "{sub_name}: {measured}/{total} {}",
                        tr("real delays measured")
                    ))
                };
                persist_probe_samples(live, accepted);
                cx.notify();
            });
        }
        UiEvent::ManualNodePinged {
            target,
            revision,
            latency_ms,
        } => {
            view.update(cx, |shell, cx| {
                let Some(name) = shell
                    .state
                    .manual_nodes
                    .iter()
                    .find(|n| n.id == target.node_id)
                    .map(|manual| manual.node.remark().unwrap_or("Node").to_string())
                else {
                    cx.notify();
                    return;
                };
                let Some(sample) = shell.state.apply_manual_probe_result(
                    &target,
                    latency_ms,
                    revision,
                    &live.latency_writes,
                ) else {
                    cx.notify();
                    return;
                };
                shell.state.status_notice = Some(match latency_ms {
                    Some(ms) => format!("{name}: {ms}ms"),
                    None => format!("{name}: {}", tr("unreachable")),
                });
                persist_probe_samples(live, vec![sample]);
                cx.notify();
            });
        }
        UiEvent::PrivilegesFinished {
            result,
            tun_ready,
            antidpi_ready,
        } => {
            view.update(cx, |shell, cx| {
                shell.state.tun_net_admin_ready = tun_ready;
                shell.state.antidpi_caps_ready = antidpi_ready;
                match result {
                    Ok(()) => {
                        shell.state.preferences_error = None;
                        shell.state.preferences_feedback =
                            Some(tr("Privileges granted successfully"));
                    }
                    Err(err) => {
                        shell.state.preferences_feedback = None;
                        shell.state.preferences_error = Some(err);
                    }
                }
                cx.notify();
            });
        }
        UiEvent::QualWorkloadTick(tick, stats) => {
            let applied = view.update(cx, |shell, cx| {
                shell.state.append_workload_log_batch(tick.lines);
                let known = shell.state.subscriptions.iter().any(|sub| {
                    sub.id == tick.sub_id && sub.nodes.iter().any(|n| n.id == tick.node_id)
                });
                if known {
                    shell.state.apply_tcp_probe(
                        ConnectionNodeRef::Subscription {
                            subscription_id: tick.sub_id,
                            node_id: tick.node_id,
                        },
                        Some(tick.latency_ms),
                    );
                }
                cx.notify();
                known
            });
            stats.record_logs(2);
            if applied {
                stats.record_probes(1);
            }
            stats.release_slot();
        }
        UiEvent::Notice(msg) => {
            view.update(cx, |shell, cx| {
                shell.state.status_notice = Some(msg);
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui_app::lifecycle::WindowPhase;
    use gpui_kit::TestAppContext;
    use tempfile::TempDir;
    use v2ray_rs_core::models::{AutoResolveStrategy, ProxyNode, RoutingRuleSet, VlessConfig};
    use v2ray_rs_core::profile::AppProfile;

    fn runtime_snapshot_for(settings: &AppSettings) -> RuntimeConfigSnapshot {
        RuntimeConfigSnapshot {
            backend_type: settings.backend.backend_type,
            binary_path: settings.backend.binary_path.clone(),
            config_output_dir: settings.backend.config_output_dir.clone(),
            socks_port: settings.socks_port,
            http_port: settings.http_port,
            listen_address: settings.listen_address.clone(),
            dns: settings.dns.clone(),
            routing: RoutingRuleSet::new(),
            manual_nodes: Vec::new(),
            subscriptions: Vec::new(),
            auto_resolve_strategy: settings.auto_resolve_strategy,
            use_real_delay_for_lowest_latency: settings.real_delay.use_for_lowest_latency,
            tun: settings.tun.clone(),
            antidpi: settings.antidpi.clone(),
            idle_timeout_secs: settings.idle_timeout_secs,
            ws_heartbeat_secs: settings.ws_heartbeat_secs,
            tcp_keepalive_secs: settings.tcp_keepalive_secs,
            logging: settings.logging,
            timestamp: 1,
        }
    }

    fn test_live(paths: AppPaths, rt: tokio::runtime::Handle) -> Arc<LiveRuntime> {
        test_live_with_ui(paths, rt).0
    }

    fn test_live_with_ui(
        paths: AppPaths,
        rt: tokio::runtime::Handle,
    ) -> (Arc<LiveRuntime>, mpsc::UnboundedReceiver<UiEvent>) {
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (snapshot_tx, _snapshot_rx) = watch::channel(TraySnapshot::initial());
        let live = Arc::new(LiveRuntime {
            rt,
            store: WorkspaceStore::new(paths.clone()),
            paths,
            runner: ServiceRunner::default(),
            tun_lifecycle: TunLifecycle::default(),
            snapshot_tx,
            ui_tx,
            active_session: Mutex::new(None),
            geodata_service: Mutex::new(None),
            main_window: Arc::new(Mutex::new(None)),
            routing_completions: Mutex::new(HashMap::new()),
            latency_writes: Arc::new(Mutex::new(LatencyWriteState::default())),
            subscriptions_save_revision: Arc::new(AtomicU64::new(0)),
            activation_token: Arc::new(Mutex::new(None)),
            activation_pending: Arc::new(AtomicBool::new(false)),
            app_id: "com.github.v2ray-rs.test".to_string(),
        });
        (live, ui_rx)
    }

    #[test]
    fn onboarding_persists_through_a_settings_receipt() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let (live, mut ui_rx) = test_live_with_ui(paths, rt.handle().clone());

        let mut shell = ShellState::new(AppSettings::default());
        let callbacks = build_live_callbacks(Arc::clone(&live));
        {
            let _guard = rt.enter();
            (callbacks.on_complete_onboarding)(&mut shell, BackendType::SingBox);
        }

        let event = rt
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), ui_rx.recv()).await })
            .expect("onboarding receipt arrives")
            .expect("event channel stays open");
        let UiEvent::SettingsSaved { seq, result } = event else {
            panic!("onboarding must publish a settings receipt");
        };
        let committed = result.expect("onboarding commits");
        assert!(committed.onboarding_complete);
        assert_eq!(committed.backend.backend_type, BackendType::SingBox);
        assert!(shell.on_settings_saved(seq, Ok(committed)));
        assert!(shell.committed_settings.onboarding_complete);
        assert_eq!(
            shell.settings_baseline.current().backend.backend_type,
            BackendType::SingBox
        );

        let mut edited = shell.committed_settings.clone();
        edited.tcp_keepalive_secs = edited.tcp_keepalive_secs.wrapping_add(11);
        let receipt = live
            .store
            .enqueue_preferences(shell.settings_baseline.clone(), edited.clone());
        let saved = rt
            .block_on(receipt)
            .expect("workspace writer answers")
            .expect("the first preferences edit matches the onboarding baseline");
        assert_eq!(saved.tcp_keepalive_secs, edited.tcp_keepalive_secs);
    }

    #[test]
    fn preview_uses_one_candidate() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());

        let sub_id = Uuid::from_u128(1);
        let first_id = Uuid::from_u128(2);
        let second_id = Uuid::from_u128(3);
        let node = |id: Uuid, address: &str, remark: &str| {
            ProxyNode::Vless(VlessConfig {
                address: address.into(),
                port: 443,
                uuid: id.to_string(),
                encryption: None,
                flow: None,
                transport: Default::default(),
                tls: None,
                remark: Some(remark.into()),
            })
        };
        let mut sub = Subscription::new_from_url("Provider", "https://example.com/sub");
        sub.id = sub_id;
        sub.nodes = vec![
            SubscriptionNode::with_id(first_id, node(first_id, "203.0.113.2", "First"), true),
            SubscriptionNode::with_id(second_id, node(second_id, "203.0.113.3", "Second"), true),
        ];

        let settings = AppSettings {
            auto_resolve_strategy: AutoResolveStrategy::LastSuccessful,
            last_success: Some(LastSuccessMetadata {
                node_ref: ConnectionNodeRef::Subscription {
                    subscription_id: sub_id,
                    node_id: second_id,
                },
                connected_at: chrono::Utc::now(),
            }),
            ..Default::default()
        };
        let mut shell = ShellState::new(settings);
        shell.subscriptions = vec![sub];
        shell.manual_nodes = vec![ManualNode::with_id(
            Uuid::from_u128(4),
            node(Uuid::from_u128(4), "203.0.113.4", "Disabled"),
            false,
        )];

        live.refresh_config_preview(&mut shell);

        assert!(
            shell.config_preview_json.contains("203.0.113.3"),
            "preview must use the winning candidate: {}",
            shell.config_preview_json
        );
        assert!(
            !shell.config_preview_json.contains("203.0.113.2"),
            "preview must not include another enabled candidate: {}",
            shell.config_preview_json
        );
        assert!(
            !shell.config_preview_json.contains("203.0.113.4"),
            "preview must skip disabled nodes: {}",
            shell.config_preview_json
        );
    }

    #[gpui_kit::test]
    fn second_quit_request_awaits_the_pending_exit(cx: &mut TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());

        let mut shell = ShellState::new(AppSettings::default());
        let seq = shell.desktop.begin_settings_write();

        let now = cx.update(|cx| request_quit(&live, &mut shell, cx));
        assert!(!now, "first ordinary quit must wait for the writer barrier");
        assert!(shell.desktop.pending_exit);
        assert_eq!(shell.lifecycle.phase, WindowPhase::Quitting);

        let now = cx.update(|cx| request_quit(&live, &mut shell, cx));
        assert!(
            !now,
            "a second ordinary quit must await the pending exit instead of forcing it"
        );
        assert!(shell.desktop.pending_exit);

        let now = cx.update(|cx| {
            on_workspace_flushed(
                &live,
                &mut shell,
                cx,
                PersistenceKind::Quit,
                Some(seq),
                None,
            )
        });
        assert!(!now, "a pending settings receipt defers the quit plan");
        assert!(shell.desktop.pending_exit);
        assert!(shell.desktop.settings_flush_wait.is_some());

        let now = cx.update(|cx| request_quit(&live, &mut shell, cx));
        assert!(!now, "quit still awaits the pending settings receipt");
        assert!(shell.desktop.pending_exit);

        assert!(!shell.on_settings_saved(seq, Err("disk full".into())));
        let now = cx.update(|cx| {
            let decision = shell.desktop.resume_deferred_flush();
            apply_flush_decision(&live, &mut shell, cx, decision)
        });
        assert!(
            !now,
            "a failed pending settings write reopens the window instead of quitting"
        );
        assert!(!shell.desktop.pending_exit);
        assert_eq!(shell.lifecycle.phase, WindowPhase::Opening);
        assert!(
            shell
                .status_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("Failed to save settings"))
        );
    }

    #[gpui_kit::test]
    fn restart_waits_for_the_barrier_then_stops(cx: &mut TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());

        let mut shell = ShellState::new(AppSettings::default());
        let generation = shell.desktop.begin_session();
        let node = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::from_u128(9),
        };
        shell.active_node = Some(node);
        shell.desktop.process_state = ProcessState::Running;
        shell.desktop.restart_required = true;

        let reasons = Arc::new(Mutex::new(Vec::new()));
        let stop_reasons = Arc::clone(&reasons);
        let _events = live
            .runner
            .session_events(&live.rt, generation, || {}, |_, _| {});
        live.runner.set_stop_handler(generation, move |reason| {
            stop_reasons.lock().unwrap().push(reason);
            Ok(())
        });

        let seq = shell.desktop.begin_settings_write();
        let callbacks = build_live_callbacks(Arc::clone(&live));
        (callbacks.on_apply_restart)(&mut shell);

        assert_eq!(
            shell.desktop.persistence_flush,
            Some(PersistenceKind::Restart),
            "Apply & Restart must wait for the writer barrier"
        );
        assert!(
            reasons.lock().unwrap().is_empty(),
            "Apply & Restart must not stop before the barrier resolves"
        );

        let now = cx.update(|cx| {
            on_workspace_flushed(
                &live,
                &mut shell,
                cx,
                PersistenceKind::Restart,
                Some(seq),
                None,
            )
        });
        assert!(!now);
        assert_eq!(
            shell
                .desktop
                .settings_flush_wait
                .as_ref()
                .map(|wait| wait.kind),
            Some(PersistenceKind::Restart),
            "restart waits for an in-flight settings write"
        );
        assert!(
            reasons.lock().unwrap().is_empty(),
            "restart must not stop while the settings write is unresolved"
        );

        shell.desktop.finish_settings_write(seq);
        shell.desktop.note_settings_saved(seq);
        let decision = shell.desktop.resume_deferred_flush();
        assert_eq!(decision, FlushDecision::Restart);
        assert!(!cx.update(|cx| apply_flush_decision(&live, &mut shell, cx, decision)));

        assert_eq!(*reasons.lock().unwrap(), vec![StopReason::ApplyRestart]);
        assert!(shell.desktop.reconnect_pending);
        assert!(!shell.desktop.restart_required);
        assert_eq!(shell.desktop.process_state, ProcessState::Stopping);
        assert_eq!(
            shell.desktop.session_target,
            Some(crate::desktop::SessionTarget {
                node,
                established: true,
            })
        );

        let change = shell
            .desktop
            .session_state(generation, &ProcessState::Stopped, None)
            .expect("current terminal event is accepted");
        assert!(change.stopped);
        let continuation = shell
            .desktop
            .session_continuation(&ProcessState::Stopped, change.was_stopping);
        assert!(!continuation.regenerate);
        assert!(matches!(
            continuation.follow_up,
            Some(SessionFollowUp::Connect(DeferredConnect::Node(
                target,
                ConnectOrigin::Restart,
            ))) if target == node
        ));
    }

    #[test]
    fn stopped_recovery_event_with_metadata_clears_active_session() {
        let mut shell = ShellState::new(AppSettings::default());
        let generation = shell.desktop.begin_session();
        let node_ref = ConnectionNodeRef::Manual {
            node_id: Uuid::from_u128(7),
        };
        shell.active_node = Some(node_ref);
        shell.logs.set_running(true);
        let meta = v2ray_rs_core::models::ConnectionMetadata {
            node_ref,
            source: "Manual Nodes".into(),
            source_id: "manual".into(),
            node_name: "Node".into(),
            node_address: "203.0.113.7".into(),
            node_port: 443,
            backend: BackendType::Xray,
            strategy: AutoResolveStrategy::ListOrder,
            latency_ms: Some(12),
            connected_since: chrono::Utc::now(),
        };
        let change = shell
            .desktop
            .session_state(generation, &ProcessState::Stopped, Some(meta))
            .expect("current terminal event is accepted");
        assert!(change.stopped);

        let active = Mutex::new(Some(Arc::new(7u8)));
        assert!(clear_stopped_session(&active, &mut shell, change.stopped));
        assert!(active.lock().unwrap().is_none());
        assert!(shell.active_node.is_none());
        assert!(!shell.logs.running);
    }

    #[test]
    fn routing_save_queue_keeps_only_the_latest_pending() {
        let mut desktop = crate::desktop::Desktop::new(AppSettings::default());
        let rules = v2ray_rs_core::models::RoutingRuleSet::default();
        let RoutingEdit::Save(first) = desktop.stage_routing(RoutingDraft {
            dialog_id: 0,
            revision: 1,
            rules: rules.clone(),
        }) else {
            panic!("first save must start immediately");
        };
        let seq = desktop.begin_routing_write();
        assert_eq!(first.revision, 1);

        assert!(matches!(
            desktop.stage_routing(RoutingDraft {
                dialog_id: 0,
                revision: 2,
                rules: rules.clone(),
            }),
            RoutingEdit::Deferred
        ));
        assert!(matches!(
            desktop.stage_routing(RoutingDraft {
                dialog_id: 0,
                revision: 3,
                rules: rules.clone(),
            }),
            RoutingEdit::Deferred
        ));

        assert!(desktop.take_ready_routing().is_none());
        assert!(desktop.finish_routing_write(seq, None));
        let pending = desktop
            .take_ready_routing()
            .expect("latest pending save remains");
        assert_eq!(pending.revision, 3);
        assert!(desktop.take_ready_routing().is_none());
        assert!(matches!(
            desktop.stage_routing(RoutingDraft {
                dialog_id: 0,
                revision: 4,
                rules,
            }),
            RoutingEdit::Save(_)
        ));
    }

    #[gpui_kit::test]
    fn routing_save_queue_delayed_latest_save_waits_for_barrier_and_quit(cx: &mut TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());

        let mut shell = ShellState::new(AppSettings::default());
        let rules = v2ray_rs_core::models::RoutingRuleSet::default();
        let first = shell.desktop.stage_routing(RoutingDraft {
            dialog_id: 0,
            revision: 1,
            rules: rules.clone(),
        });
        let RoutingEdit::Save(first) = first else {
            panic!("first routing save starts immediately");
        };
        let seq1 = start_routing_write(&live, &mut shell.desktop, first);
        assert!(matches!(
            shell.desktop.stage_routing(RoutingDraft {
                dialog_id: 0,
                revision: 2,
                rules: rules.clone(),
            }),
            RoutingEdit::Deferred
        ));
        assert!(matches!(
            shell.desktop.stage_routing(RoutingDraft {
                dialog_id: 0,
                revision: 3,
                rules,
            }),
            RoutingEdit::Deferred
        ));

        let exit = cx.update(|cx| request_quit(&live, &mut shell, cx));
        assert!(!exit);
        assert!(
            shell.desktop.pending_routing.is_none(),
            "flush drains the latest pending save before the barrier"
        );
        let in_flight: Vec<u64> = shell
            .desktop
            .routing_writes_in_flight
            .iter()
            .copied()
            .collect();
        assert_eq!(in_flight.len(), 2);
        assert_eq!(in_flight[0], seq1);
        let seq_latest = in_flight[1];
        assert!(seq_latest > seq1);

        let exit = cx.update(|cx| {
            on_workspace_flushed(
                &live,
                &mut shell,
                cx,
                PersistenceKind::Quit,
                Some(seq_latest),
                None,
            )
        });
        assert!(!exit, "barrier waits for the drained latest routing save");
        assert_eq!(
            shell
                .desktop
                .settings_flush_wait
                .as_ref()
                .map(|wait| wait.through),
            Some(seq_latest)
        );

        let exit =
            cx.update(|cx| apply_routing_saved(&live, &mut shell, cx, Some(seq_latest), 3, Ok(())));
        assert!(
            !exit,
            "an out-of-order latest receipt cannot finish quit early"
        );
        assert_eq!(shell.desktop.routing_writes_in_flight.len(), 2);

        let exit =
            cx.update(|cx| apply_routing_saved(&live, &mut shell, cx, Some(seq1), 1, Ok(())));
        assert!(exit, "quit proceeds only after both covered saves succeed");
        assert!(shell.desktop.routing_writes_in_flight.is_empty());
        assert!(shell.desktop.settings_flush_wait.is_none());
    }

    #[gpui_kit::test]
    fn routing_save_queue_failed_latest_save_blocks_quit(cx: &mut TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());

        let mut shell = ShellState::new(AppSettings::default());
        let rules = v2ray_rs_core::models::RoutingRuleSet::default();
        let first = shell.desktop.stage_routing(RoutingDraft {
            dialog_id: 0,
            revision: 1,
            rules: rules.clone(),
        });
        let RoutingEdit::Save(first) = first else {
            panic!("first routing save starts immediately");
        };
        let seq1 = start_routing_write(&live, &mut shell.desktop, first);
        assert!(matches!(
            shell.desktop.stage_routing(RoutingDraft {
                dialog_id: 0,
                revision: 2,
                rules,
            }),
            RoutingEdit::Deferred
        ));

        let exit = cx.update(|cx| request_quit(&live, &mut shell, cx));
        assert!(!exit);
        let in_flight: Vec<u64> = shell
            .desktop
            .routing_writes_in_flight
            .iter()
            .copied()
            .collect();
        assert_eq!(in_flight.len(), 2);
        let seq_latest = in_flight[1];

        let exit = cx.update(|cx| {
            on_workspace_flushed(
                &live,
                &mut shell,
                cx,
                PersistenceKind::Quit,
                Some(seq_latest),
                None,
            )
        });
        assert!(!exit);
        let exit =
            cx.update(|cx| apply_routing_saved(&live, &mut shell, cx, Some(seq1), 1, Ok(())));
        assert!(!exit);
        assert_eq!(shell.desktop.routing_writes_in_flight.len(), 1);

        let exit = cx.update(|cx| {
            apply_routing_saved(
                &live,
                &mut shell,
                cx,
                Some(seq_latest),
                2,
                Err("disk full".to_string()),
            )
        });
        assert!(!exit, "a failed latest routing save must not quit");
        assert!(shell.desktop.routing_writes_in_flight.is_empty());
        assert!(shell.desktop.settings_flush_wait.is_none());
        assert!(!shell.desktop.pending_exit);
        assert!(!shell.desktop.exit_issued);
        assert!(
            shell
                .status_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("disk full"))
        );
        assert_eq!(shell.lifecycle.phase, WindowPhase::Opening);
    }

    #[test]
    fn routing_save_queue_publishes_only_accepted_edits_and_resyncs_rollback() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let (live, mut ui_rx) = test_live_with_ui(paths, rt.handle().clone());
        let mut shell = ShellState::new(AppSettings::default());
        shell.config_preview_json = "sentinel".to_string();
        shell.config_preview_redacted = "sentinel".to_string();
        shell.desktop.restart_required = true;
        shell.desktop.pending_exit = true;
        let callbacks = build_live_callbacks(Arc::clone(&live));

        (callbacks.on_save_routing_rules)(&mut shell);
        assert_eq!(shell.config_preview_json, "sentinel");
        assert_eq!(shell.config_preview_redacted, "sentinel");
        assert!(shell.desktop.restart_required);
        assert!(shell.desktop.routing_writes_in_flight.is_empty());
        let event = ui_rx
            .try_recv()
            .expect("rejected routing edit reports a receipt");
        let UiEvent::RoutingRulesSaved { seq, result, .. } = event else {
            panic!("rejected routing edit must report a routing receipt");
        };
        assert!(seq.is_none());
        assert!(result.is_err());

        shell.desktop.pending_exit = false;
        let _guard = rt.enter();
        let in_flight = shell.desktop.begin_routing_write();
        (callbacks.on_save_routing_rules)(&mut shell);
        assert!(!shell.desktop.restart_required);
        assert_ne!(shell.config_preview_json, "sentinel");
        assert!(shell.desktop.pending_routing.is_some());
        assert_eq!(
            shell
                .desktop
                .routing_writes_in_flight
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![in_flight]
        );

        shell.config_preview_json = "sentinel".to_string();
        shell.config_preview_redacted = "sentinel".to_string();
        shell.desktop.restart_required = true;
        finish_routing_completion(
            &live,
            &mut shell,
            crate::gpui_app::preferences::RoutingSaveCompletion {
                error: Some("disk full".to_string()),
                restored_routing: Some(RoutingRuleSet::new()),
            },
        );
        assert!(shell.routing_rules.rules().is_empty());
        assert_ne!(shell.config_preview_json, "sentinel");
        assert!(!shell.desktop.restart_required);
        assert!(
            shell
                .status_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("disk full"))
        );
    }

    #[gpui_kit::test]
    fn discard_waits_for_barriers_and_quit_waits_for_pending_discard(cx: &mut TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let (live, mut ui_rx) = test_live_with_ui(paths, rt.handle().clone());
        let mut shell = ShellState::new(AppSettings::default());
        shell.desktop.restart_required = true;
        shell.desktop.runtime_snapshot = Some(runtime_snapshot_for(&shell.desktop.settings));
        let callbacks = build_live_callbacks(Arc::clone(&live));

        shell.desktop.persistence_flush = Some(PersistenceKind::Restart);
        (callbacks.on_discard_restart)(&mut shell);
        assert!(
            !shell.discard_in_flight,
            "discard must not overlap a restart barrier"
        );
        assert!(ui_rx.try_recv().is_err());
        shell.desktop.persistence_flush = None;

        {
            let _guard = rt.enter();
            (callbacks.on_discard_restart)(&mut shell);
        }
        assert!(shell.discard_in_flight);
        assert!(shell.desktop.restart_required);

        let exit = cx.update(|cx| request_quit(&live, &mut shell, cx));
        assert!(!exit);
        assert!(shell.desktop.pending_exit);
        assert_eq!(
            shell.desktop.persistence_flush, None,
            "quit must not start its barrier before the pending discard finishes"
        );

        let event = rt
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), ui_rx.recv()).await })
            .expect("discard finish arrives")
            .expect("event channel stays open");
        let UiEvent::DiscardFinished { result, snapshot } = event else {
            panic!("discard must publish a DiscardFinished event");
        };
        let exit = cx.update(|cx| on_discard_finished(&live, &mut shell, cx, *result, snapshot));
        assert!(!exit);
        assert!(!shell.discard_in_flight);
        assert!(!shell.desktop.restart_required);
        assert!(shell.desktop.pending_exit);
        assert_eq!(shell.desktop.persistence_flush, Some(PersistenceKind::Quit));

        let exit = cx.update(|cx| {
            on_workspace_flushed(&live, &mut shell, cx, PersistenceKind::Quit, None, None)
        });
        assert!(exit, "quit exits after the resumed barrier resolves");
    }
}
