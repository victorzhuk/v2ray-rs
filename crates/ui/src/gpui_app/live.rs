//! Production GPUI application entry point.
//!
//! Uses the same early CLI/locale/lock/stamp sequence, `TrayService`,
//! `PrimaryActivationService`, `ServiceRunner`, and `desktop::Desktop`
//! controller as GTK, backed by a persistent `DaemonBridge`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::{AppContext as _, QuitMode, TitlebarOptions, WindowOptions, px, size};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use v2ray_rs_core::backend::{DetectedBackend, detect_all};
use v2ray_rs_core::config::ConfigWriter;
use v2ray_rs_core::instance::{CompatibilityResult, InstanceStamp, check_compatibility};
use v2ray_rs_core::models::{
    AppSettings, AppearanceSettings, ConnectionNodeRef, EgressSample, ManualNode, RoutingRuleSet,
    Subscription, VerdictRecord,
};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::resolve::ConnectionPlanner;
use v2ray_rs_tray::{TrayHandle, TraySnapshot};

use crate::desktop::bridge::{BridgeEvent, DaemonBridge};
use crate::desktop::runner::{ServiceRunner, TrayInput};
use crate::desktop::{
    FlushDecision, Health, LatencyWriteState, PersistenceKind, ProbeJob, ProbeKind, ProbeResults,
    ProbeSample, ProbeTarget, ProcessState, QuitEffect, QuitPlan, QuitRequest,
    RecoveryContinuation, SessionEvent, ToggleEffect,
};
use crate::gpui_app::lifecycle::{
    CloseDecision, OpenDecision, ReopenFailureDecision, SignalOutcome, WindowPhase,
};
use crate::gpui_app::shell::{self, PrimarySurface, ProbeInputs, ShellState, ShellView};
use crate::gpui_app::theme;
use crate::i18n::tr;
use crate::platform;
use crate::platform::bounded_activation_token;
use crate::platform::dbus_activation::{
    ActivationInbox, PrimaryActivationService, status_notifier_host_registered_async,
};
use crate::workspace::SettingsBaseline;
use v2ray_rs_protocol::{
    ConfigPreviewResult, DaemonStatus, GeodataStatus, MutationResult, PrivilegesReport,
    RecoveryState, SubscriptionRefreshResult,
};

enum UiEvent {
    Bridge(BridgeEvent),
    TrayWake,
    ActivateWindow,
    QuitSignal,
    WorkspaceFlushed {
        kind: PersistenceKind,
        awaiting: Option<u64>,
        error: Option<String>,
    },
    DaemonStatusFetched {
        attachment: u64,
        result: Result<DaemonStatus, String>,
    },
    ConfigPreviewFetched(Result<ConfigPreviewResult, String>),
    OperatorRecoveryFinished(Result<RecoveryState, String>),
    DiscardFinished {
        result: Box<Result<MutationResult, String>>,
    },
    GeodataFinished(Result<GeodataStatus, String>),
    BackendsDetected(Vec<DetectedBackend>),
    LinuxDarkFallbackDetected(bool),
    TrayHostRegistered(bool),
    SettingsResetFinished(Result<Arc<AppSettings>, String>),
    RoutingRulesResetFinished(Result<Arc<RoutingRuleSet>, String>),
    SubscriptionsResetFinished(Result<Arc<Vec<Subscription>>, String>),
    ManualNodesResetFinished(Result<Arc<Vec<ManualNode>>, String>),
    SubscriptionRefreshed {
        sub_id: Uuid,
        result: Result<SubscriptionRefreshResult, String>,
    },
    SubscriptionPinged {
        job: ProbeJob,
        sub_id: Uuid,
        targets: Vec<ProbeTarget>,
        revision: u64,
        latencies: Vec<(Uuid, Option<u64>)>,
    },
    SubscriptionProbeFinished {
        job: ProbeJob,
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
        job: ProbeJob,
        target: ProbeTarget,
        revision: u64,
        latency_ms: Option<u64>,
    },
    PrivilegesProbed(Result<PrivilegesReport, String>),
    PrivilegesGranted(Result<PrivilegesReport, String>),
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
    bridge: Arc<DaemonBridge>,
    runner: ServiceRunner,
    snapshot_tx: watch::Sender<TraySnapshot>,
    ui_tx: mpsc::UnboundedSender<UiEvent>,
    tray_handle: Mutex<Option<TrayHandle>>,
    main_window: Arc<Mutex<Option<MainWindow>>>,
    routing_completions: Mutex<HashMap<u64, RoutingCompletion>>,
    latency_writes: Arc<Mutex<LatencyWriteState>>,
    probe_results: Arc<Mutex<ProbeResults<()>>>,
    activation_token: Arc<Mutex<Option<String>>>,
    activation_pending: Arc<AtomicBool>,
    qual_workload_started: AtomicBool,
    app_id: String,
}

impl LiveRuntime {
    fn next_latency_revision(&self) -> u64 {
        self.latency_writes.lock().unwrap().next_revision()
    }

    fn notify_tray_transition(
        &self,
        from: &crate::desktop::ProcessState,
        to: &crate::desktop::ProcessState,
    ) {
        if let Some(handle) = self.tray_handle.lock().unwrap().as_ref() {
            handle.notify_state_change(&from.clone().into(), &to.clone().into());
        }
    }

    fn set_tray_notifications_enabled(&self, enabled: bool) {
        if let Some(handle) = self.tray_handle.lock().unwrap().as_mut() {
            handle.set_notifications_enabled(enabled);
        }
    }

    fn request_daemon_status(&self, attachment: u64) {
        if self.bridge.phase() != crate::desktop::BridgePhase::Ready {
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = bridge.daemon_status().await.map_err(|err| err.to_string());
            let _ = tx.send(UiEvent::DaemonStatusFetched { attachment, result });
        });
    }

    fn spawn_privileges_probe(self: &Arc<Self>) {
        if self.bridge.phase() != crate::desktop::BridgePhase::Ready {
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = bridge
                .probe_privileges()
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(UiEvent::PrivilegesProbed(result));
        });
    }

    fn refresh_config_preview(&self, shell: &mut ShellState) {
        let settings = shell.desktop.settings.clone();
        let writer = ConfigWriter::new(&settings, &self.paths);
        shell.config_preview_path = writer
            .output_path(settings.backend.backend_type)
            .display()
            .to_string();

        let latency = self
            .bridge
            .latency_snapshot()
            .map(|snapshot| (*snapshot).clone())
            .unwrap_or_default();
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
        let node_ref = first.node_ref;
        if self.bridge.phase() != crate::desktop::BridgePhase::Ready {
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = bridge
                .config_preview(node_ref)
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(UiEvent::ConfigPreviewFetched(result));
        });
    }

    fn refresh_routing_dependents(&self, shell: &mut ShellState) {
        self.refresh_config_preview(shell);
        self.update_restart_banner(shell);
        events::sync_geodata_notice(shell);
    }

    fn refresh_snapshot(&self, shell: &mut ShellState) -> Option<AppearanceSettings> {
        let prev_appearance = shell.desktop.settings.appearance.clone();
        let settings_res = self.bridge.settings_snapshot();
        let has_settings = settings_res.is_ok();
        let mut appearance_update = None;
        if let Ok(settings) = settings_res
            && shell.desktop.apply_snapshot_settings(&settings)
        {
            shell.committed_settings = (*settings).clone();
            shell.settings_baseline = SettingsBaseline::new(&shell.committed_settings);
            shell.lifecycle.minimize_to_tray = shell.desktop.settings.minimize_to_tray;
            self.set_tray_notifications_enabled(shell.desktop.settings.notifications_enabled);
            if shell.desktop.settings.appearance != prev_appearance {
                appearance_update = Some(shell.desktop.settings.appearance.clone());
            }
        }

        let subscriptions_pending = shell.pending_subscriptions_save.is_some()
            || !shell.pending_subscription_saves.is_empty()
            || !shell.pending_subscription_mutations.is_empty()
            || !shell.pending_sub_mutation_batches.is_empty();
        if !subscriptions_pending && let Ok(subscriptions) = self.bridge.subscriptions_snapshot() {
            shell.subscriptions = (*subscriptions).clone();
            shell.committed_subscriptions = (*subscriptions).clone();
            shell.sources.subscriptions = (*subscriptions).clone();
            shell.sources.committed_subscriptions = (*subscriptions).clone();
            shell.subscriptions_rolled_back = false;
        }

        let manual_nodes_pending = shell.pending_manual_nodes_save.is_some()
            || !shell.pending_manual_nodes_saves.is_empty();
        if !manual_nodes_pending && let Ok(manual_nodes) = self.bridge.manual_nodes_snapshot() {
            shell.manual_nodes = (*manual_nodes).clone();
            shell.committed_manual_nodes = (*manual_nodes).clone();
            shell.sources.manual_nodes = (*manual_nodes).clone();
            shell.manual_nodes_rolled_back = false;
        }

        let routing_pending = shell.desktop.pending_routing.is_some()
            || !shell.desktop.routing_writes_in_flight.is_empty()
            || shell.desktop.routing_save_error.is_some();
        if !routing_pending && let Ok(rules) = self.bridge.routing_rules_snapshot() {
            shell.routing_rules = (*rules).clone();
        }

        if let Ok(presets) = self.bridge.presets_snapshot() {
            shell.custom_presets = (*presets).clone();
        }

        let load_errors = self.bridge.load_errors();
        let error_for = |collection| {
            load_errors
                .iter()
                .find(|error| error.collection == collection)
                .map(|error| error.message.clone())
        };
        shell.repair_error = error_for(v2ray_rs_protocol::Collection::Settings);
        shell.subscriptions_repair_error = error_for(v2ray_rs_protocol::Collection::Subscriptions);
        shell.manual_nodes_repair_error = error_for(v2ray_rs_protocol::Collection::ManualNodes);
        shell.routing_repair_error = error_for(v2ray_rs_protocol::Collection::RoutingRules);
        if load_errors.is_empty() && has_settings {
            shell.surface = if shell.desktop.settings.onboarding_complete {
                PrimarySurface::Workspace
            } else {
                PrimarySurface::Onboarding
            };
        } else if shell.repair_error.is_some() || shell.routing_repair_error.is_some() {
            shell.surface = PrimarySurface::SettingsRepair;
        }

        if let Ok(latency) = self.bridge.latency_snapshot() {
            shell.hydrate_latency(&latency);
        }
        if !subscriptions_pending && !manual_nodes_pending && !routing_pending {
            shell.sync_save_baselines();
        }
        shell.recompute_active_nodes();
        shell.bump_collection_revision();
        self.refresh_config_preview(shell);
        self.update_restart_banner(shell);
        shell.desktop.refresh_controls();
        events::sync_geodata_notice(shell);
        self.publish_tray(shell);
        appearance_update
    }

    fn maybe_start_qual_workload(&self, subscriptions: &[Subscription]) {
        if !crate::qual_workload::is_enabled(self.paths.profile()) {
            return;
        }
        let keys = crate::qual_workload::collect_keys(subscriptions);
        if keys.is_empty() {
            return;
        }
        if self
            .qual_workload_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let stats = crate::qual_workload::WorkloadStats::from_env();
        let tx = self.ui_tx.clone();
        crate::qual_workload::spawn(&self.rt, keys, stats, move |tick, stats| {
            tx.send(UiEvent::QualWorkloadTick(tick, stats)).is_ok()
        });
    }

    fn flush_workspace(&self, shell: &mut ShellState, kind: PersistenceKind) {
        if let Some(next) = shell.desktop.take_ready_routing() {
            start_routing_write(self, &mut shell.desktop, next);
        }
        let awaiting = shell.desktop.begin_workspace_barrier(kind);
        let bridge = Arc::clone(&self.bridge);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let error = match bridge.flush().await {
                Ok(()) => None,
                Err(err) => Some(err.to_string()),
            };
            let _ = tx.send(UiEvent::WorkspaceFlushed {
                kind,
                awaiting,
                error,
            });
        });
        self.publish_tray(shell);
    }

    fn publish_tray(&self, shell: &ShellState) {
        let (may_stop, cleanup_blocked, shutting_down) = shell.desktop.runner_gate();
        self.runner
            .set_controller_gate(may_stop, cleanup_blocked, shutting_down);
        let snapshot = shell.desktop.tray_snapshot();
        let _ = self.snapshot_tx.send_replace(snapshot);
    }

    fn update_restart_banner(&self, shell: &mut ShellState) {
        shell.desktop.restart_required = shell
            .desktop
            .launched
            .as_ref()
            .is_some_and(|launched| launched.diverges)
            && !shell.desktop.exit_issued;
        shell.desktop.refresh_controls();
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

    let target = platform::DaemonTarget::resolve(&ctx)?;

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
    let (bridge, mut bridge_events) = runner.spawn_bridge(rt.handle().clone(), target);
    let startup_settings = bridge
        .settings_snapshot()
        .map(|settings| (*settings).clone())
        .unwrap_or_default();
    {
        let tx = ui_tx.clone();
        rt.spawn(async move {
            while let Some(event) = bridge_events.recv().await {
                if tx.send(UiEvent::Bridge(event)).is_err() {
                    break;
                }
            }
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
        bridge,
        runner: runner.clone(),
        snapshot_tx,
        ui_tx: ui_tx.clone(),
        tray_handle: Mutex::new(tray_handle),
        main_window: Arc::new(Mutex::new(None)),
        routing_completions: Mutex::new(HashMap::new()),
        latency_writes: Arc::new(Mutex::new(LatencyWriteState::default())),
        probe_results: Arc::new(Mutex::new(ProbeResults::default())),
        activation_token,
        activation_pending,
        qual_workload_started: AtomicBool::new(false),
        app_id: ctx.app_id.clone(),
    });

    let mut state = ShellState::new(startup_settings.clone());
    state.themes_dir_display = theme::user_themes_dir(&ctx.paths).display().to_string();
    state.surface = PrimarySurface::Workspace;
    state.lifecycle.minimize_to_tray = startup_settings.minimize_to_tray;
    state.lifecycle.tray_service_active = live.tray_handle.lock().unwrap().is_some();
    state.lifecycle.tray_host_registered = false;
    let _ = live.refresh_snapshot(&mut state);

    {
        let tx = ui_tx.clone();
        rt.spawn_blocking(move || {
            let _ = tx.send(UiEvent::BackendsDetected(detect_all()));
        });
    }
    {
        let tx = ui_tx.clone();
        rt.spawn_blocking(move || {
            let _ = tx.send(UiEvent::LinuxDarkFallbackDetected(
                theme::detect_linux_dark_fallback(),
            ));
        });
    }
    {
        let tx = ui_tx.clone();
        rt.spawn(async move {
            let registered = status_notifier_host_registered_async().await;
            let _ = tx.send(UiEvent::TrayHostRegistered(registered));
        });
    }

    let rt_handle = rt.handle().clone();
    let paths_for_theme = ctx.paths.clone();
    let live_for_loop = Arc::clone(&live);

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
                while let Some(event) = ui_rx.recv().await {
                    let live_ref = Arc::clone(&live_for_loop);
                    cx.update(|cx| handle_ui_event(event, &live_ref, cx));
                }
            })
            .detach();
        });

    let tray_handle = live.tray_handle.lock().unwrap().take();
    if let Some(handle) = tray_handle {
        rt.block_on(handle.shutdown());
    }
    if let Some(service) = activation_service {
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
    let _ = rt_handle;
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
            let live_for_close = Arc::clone(&live_for_window);
            window.on_window_should_close(cx, move |_window, cx| {
                let decision = view_for_close.update(cx, |shell, _| {
                    let host_registered = shell.state.lifecycle.tray_host_registered;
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

mod callbacks;
#[cfg(test)]
mod daemon_fixture;
mod events;

use callbacks::{build_live_callbacks, start_routing_write};
use events::{handle_ui_event, request_quit};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{BridgePhase, Desktop, RoutingDraft, RoutingEdit};
    use crate::platform::DaemonTarget;
    use std::time::Instant;
    use tempfile::TempDir;
    use v2ray_rs_core::models::{
        BackendType, HostOverride, ProxyNode, SubscriptionNode, VlessConfig,
    };
    use v2ray_rs_core::profile::AppProfile;

    pub(super) fn test_live(paths: AppPaths, rt: tokio::runtime::Handle) -> Arc<LiveRuntime> {
        test_live_with_ui(paths, rt).0
    }

    fn test_live_with_ui(
        paths: AppPaths,
        rt: tokio::runtime::Handle,
    ) -> (Arc<LiveRuntime>, mpsc::UnboundedReceiver<UiEvent>) {
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (snapshot_tx, _snapshot_rx) = watch::channel(TraySnapshot::initial());
        let runner = ServiceRunner::default();
        let target = DaemonTarget::for_socket(paths.daemon_socket_path().to_path_buf(), &paths);
        let (bridge, _bridge_events) = runner.spawn_bridge(rt.clone(), target);
        let live = Arc::new(LiveRuntime {
            rt,
            paths,
            bridge,
            runner,
            snapshot_tx,
            ui_tx,
            tray_handle: Mutex::new(None),
            main_window: Arc::new(Mutex::new(None)),
            routing_completions: Mutex::new(HashMap::new()),
            latency_writes: Arc::new(Mutex::new(LatencyWriteState::default())),
            probe_results: Arc::new(Mutex::new(ProbeResults::default())),
            activation_token: Arc::new(Mutex::new(None)),
            activation_pending: Arc::new(AtomicBool::new(false)),
            qual_workload_started: AtomicBool::new(false),
            app_id: "com.github.v2ray-rs.test".to_string(),
        });
        (live, ui_rx)
    }

    pub(super) fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    }

    fn test_runtime_with_workers() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test runtime")
    }

    fn test_live_with_bridge(
        paths: AppPaths,
        rt: tokio::runtime::Handle,
    ) -> (Arc<LiveRuntime>, mpsc::UnboundedReceiver<UiEvent>) {
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (snapshot_tx, _snapshot_rx) = watch::channel(TraySnapshot::initial());
        let runner = ServiceRunner::default();
        let target = DaemonTarget::for_socket(paths.daemon_socket_path().to_path_buf(), &paths);
        let (bridge, mut bridge_events) = runner.spawn_bridge(rt.clone(), target);
        {
            let tx = ui_tx.clone();
            let _guard = rt.enter();
            rt.spawn(async move {
                while let Some(event) = bridge_events.recv().await {
                    if tx.send(UiEvent::Bridge(event)).is_err() {
                        break;
                    }
                }
            });
        }
        let live = Arc::new(LiveRuntime {
            rt,
            paths,
            bridge,
            runner,
            snapshot_tx,
            ui_tx,
            tray_handle: Mutex::new(None),
            main_window: Arc::new(Mutex::new(None)),
            routing_completions: Mutex::new(HashMap::new()),
            latency_writes: Arc::new(Mutex::new(LatencyWriteState::default())),
            probe_results: Arc::new(Mutex::new(ProbeResults::default())),
            activation_token: Arc::new(Mutex::new(None)),
            activation_pending: Arc::new(AtomicBool::new(false)),
            qual_workload_started: AtomicBool::new(false),
            app_id: "com.github.v2ray-rs.test".to_string(),
        });
        (live, ui_rx)
    }

    pub(super) fn open_main_window_for_test(
        cx: &mut gpui_kit::TestAppContext,
        live: &Arc<LiveRuntime>,
        state: ShellState,
    ) -> gpui_kit::Entity<ShellView> {
        cx.update(gpui_kit::init);
        cx.update(theme::load_builtin_themes);
        let slot: Arc<Mutex<Option<gpui_kit::Entity<ShellView>>>> = Arc::new(Mutex::new(None));
        let slot_for_window = Arc::clone(&slot);
        let live_for_window = Arc::clone(live);
        let handle = cx.open_window(size(px(1280.0), px(800.0)), move |window, cx| {
            let view = cx.new(|cx| {
                ShellView::new(
                    state,
                    build_live_callbacks(Arc::clone(&live_for_window)),
                    window,
                    cx,
                )
            });
            *slot_for_window.lock().unwrap() = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = slot
            .lock()
            .unwrap()
            .clone()
            .expect("main window view is built");
        *live.main_window.lock().unwrap() = Some(MainWindow {
            handle: handle.into(),
            view: view.clone(),
        });
        view
    }

    fn pump_until(
        cx: &mut gpui_kit::TestAppContext,
        live: &Arc<LiveRuntime>,
        rt: &tokio::runtime::Runtime,
        ui_rx: &mut mpsc::UnboundedReceiver<UiEvent>,
        deadline: Duration,
        predicate: impl Fn(&mut gpui_kit::TestAppContext) -> bool,
    ) -> bool {
        let start = Instant::now();
        loop {
            rt.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
            while let Ok(event) = ui_rx.try_recv() {
                let live = Arc::clone(live);
                let _guard = rt.enter();
                cx.update(|cx| handle_ui_event(event, &live, cx));
            }
            if predicate(cx) {
                return true;
            }
            if start.elapsed() >= deadline {
                return false;
            }
        }
    }

    fn read_state<R>(
        cx: &mut gpui_kit::TestAppContext,
        view: &gpui_kit::Entity<ShellView>,
        f: impl FnOnce(&ShellState) -> R,
    ) -> R {
        cx.update(|cx| view.update(cx, |view, _| f(&view.state)))
    }

    /// Explains a stalled quit: which receipt never landed, what the shell
    /// reported, and what the isolated daemon logged.
    fn quit_stall_diagnostics(
        cx: &mut gpui_kit::TestAppContext,
        live: &Arc<LiveRuntime>,
        view: &gpui_kit::Entity<ShellView>,
        ui_rx: &mut mpsc::UnboundedReceiver<UiEvent>,
        fixture: &daemon_fixture::Fixture,
    ) -> String {
        let mut queued = Vec::new();
        while let Ok(event) = ui_rx.try_recv() {
            queued.push(match &event {
                UiEvent::SettingsSaved { seq, result } => format!(
                    "SettingsSaved seq={seq} ok={} err={:?}",
                    result.is_ok(),
                    result.as_ref().err()
                ),
                UiEvent::WorkspaceFlushed {
                    kind,
                    awaiting,
                    error,
                } => {
                    format!("WorkspaceFlushed kind={kind:?} awaiting={awaiting:?} error={error:?}")
                }
                UiEvent::QuitSignal => "QuitSignal".to_string(),
                UiEvent::Bridge(_) => "Bridge".to_string(),
                _ => "other".to_string(),
            });
        }
        let state = read_state(cx, view, |state| {
            let desktop = &state.desktop;
            format!(
                "pending_exit={} exit_issued={} phase={:?} daemon_ready={} process_state={:?}\n\
                 persistence_flush={:?} settings_flush_wait={:?} settings_in_flight={:?} routing_in_flight={:?}\n\
                 settings_save_error={:?} routing_save_error={:?} quit_flush_abandoned={} cleanup_pending={} cleanup_error={:?} recovery={:?}\n\
                 status_notice={:?} preferences_error={:?} discard_in_flight={} barrier_after_collections={} window_phase={:?}",
                desktop.pending_exit,
                desktop.exit_issued,
                desktop.phase,
                desktop.daemon_ready,
                desktop.process_state,
                desktop.persistence_flush,
                desktop.settings_flush_wait.as_ref().map(|wait| (
                    wait.kind,
                    wait.through,
                    wait.error.clone()
                )),
                desktop.settings_writes_in_flight,
                desktop.routing_writes_in_flight,
                desktop.settings_save_error,
                desktop.routing_save_error,
                desktop.quit_flush_abandoned,
                desktop.cleanup_pending,
                desktop.cleanup_error,
                desktop.recovery,
                state.status_notice,
                state.preferences_error,
                state.discard_in_flight,
                state.barrier_after_collections,
                state.lifecycle.phase,
            )
        });
        format!(
            "{state}\nqueued_events={queued:?}\nbridge_phase={:?}\n{}",
            live.bridge.phase(),
            fixture.diagnostics()
        )
    }

    fn wait_bridge_ready(
        rt: &tokio::runtime::Runtime,
        bridge: &DaemonBridge,
        events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
        context: &str,
    ) {
        let deadline = Instant::now() + daemon_fixture::STEP;
        while bridge.phase() != BridgePhase::Ready {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "{context}: timed out waiting for Ready (phase {:?})",
                bridge.phase()
            );
            let event = rt
                .block_on(async { tokio::time::timeout(remaining, events.recv()).await })
                .unwrap_or_else(|_| {
                    panic!(
                        "{context}: timed out waiting for Ready (phase {:?})",
                        bridge.phase()
                    )
                })
                .unwrap_or_else(|| panic!("{context}: bridge event stream closed"));
            if let BridgeEvent::Phase(BridgePhase::Failed { manual_retry }) = event {
                panic!("{context}: bridge failed (manual_retry={manual_retry})");
            }
        }
        assert_eq!(
            bridge.phase(),
            BridgePhase::Ready,
            "{context}: phase mismatch"
        );
        assert!(
            bridge.settings_snapshot().is_ok(),
            "{context}: bridge reported Ready before the workspace snapshot arrived"
        );
    }

    fn wait_for_backend_pid(rt: &tokio::runtime::Runtime, path: &std::path::Path) -> i32 {
        let deadline = Instant::now() + daemon_fixture::STEP;
        loop {
            if let Ok(raw) = std::fs::read_to_string(path)
                && let Ok(pid) = raw.trim().parse::<i32>()
                && nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
            {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "backend pid file {} did not record a live process",
                path.display()
            );
            rt.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
        }
    }

    #[gpui_kit::test]
    fn gpui_shell_projects_isolated_daemon_state_and_external_mutation(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let fixture = daemon_fixture::Fixture::start();
        let rt = test_runtime_with_workers();
        let (live, mut ui_rx) = test_live_with_bridge(fixture.paths.clone(), rt.handle().clone());
        let view = open_main_window_for_test(cx, &live, ShellState::new(AppSettings::default()));

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                live.bridge.phase() == BridgePhase::Ready
                    && read_state(cx, &view, |state| {
                        state
                            .manual_nodes
                            .iter()
                            .any(|node| node.node.remark() == Some("fixture-node"))
                    })
            },),
            "GPUI shell must project the isolated daemon's fixture node"
        );
        assert_eq!(
            read_state(cx, &view, |state| state.committed_settings.socks_port),
            fixture.socks_port,
            "GPUI shell must project daemon settings"
        );

        let uri = format!(
            "vless://{}@127.0.0.1:443#cli-added",
            daemon_fixture::FIXTURE_NODE_UUID
        );
        let mut command = fixture.ctl_command(&["node", "add", &uri, "--remark", "cli-added"]);
        let output = rt
            .block_on(async { tokio::time::timeout(daemon_fixture::STEP, command.output()).await })
            .expect("v2ray-rsctl node add timed out")
            .expect("run v2ray-rsctl node add");
        assert!(
            output.status.success(),
            "v2ray-rsctl node add failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                read_state(cx, &view, |state| {
                    state
                        .manual_nodes
                        .iter()
                        .any(|node| node.node.remark() == Some("cli-added"))
                })
            },),
            "GPUI shell must reflect an external daemon mutation"
        );

        let mut command = fixture.ctl_command(&["connect", "--node", "fixture-node"]);
        let output = rt
            .block_on(async { tokio::time::timeout(daemon_fixture::STEP, command.output()).await })
            .expect("v2ray-rsctl connect timed out")
            .expect("run v2ray-rsctl connect");
        assert!(
            output.status.success(),
            "v2ray-rsctl connect failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                let snapshot = live.snapshot_tx.borrow();
                read_state(cx, &view, |state| {
                    matches!(&state.desktop.process_state, ProcessState::Running)
                }) && snapshot.state == v2ray_rs_core::state::ProcessState::Running
                    && snapshot.daemon_ready
                    && snapshot
                        .connection
                        .as_ref()
                        .is_some_and(|metadata| metadata.node_name == "fixture-node")
            },),
            "GPUI shell and tray must project the CLI-connected running session"
        );
        rt.block_on(live.bridge.disconnect())
            .expect("disconnect fixture node through the GUI bridge");
        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                read_state(cx, &view, |state| {
                    matches!(&state.desktop.process_state, ProcessState::Stopped)
                })
            },),
            "GPUI shell must project the stopped session after disconnect"
        );
    }

    #[gpui_kit::test]
    fn gpui_quit_detaches_and_leaves_daemon_session_running(cx: &mut gpui_kit::TestAppContext) {
        let fixture = daemon_fixture::Fixture::start();
        let rt = test_runtime();
        let (live, mut ui_rx) = test_live_with_bridge(fixture.paths.clone(), rt.handle().clone());
        let view = open_main_window_for_test(cx, &live, ShellState::new(AppSettings::default()));

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                live.bridge.phase() == BridgePhase::Ready
                    && read_state(cx, &view, |state| {
                        state
                            .manual_nodes
                            .iter()
                            .any(|node| node.node.remark() == Some("fixture-node"))
                    })
            },),
            "GPUI shell must load the fixture node before connecting"
        );
        let node_id = live
            .bridge
            .manual_nodes_snapshot()
            .expect("fixture manual nodes snapshot")
            .iter()
            .find(|node| node.node.remark() == Some("fixture-node"))
            .map(|node| node.id)
            .expect("fixture-node is present");
        rt.block_on(
            live.bridge
                .connect_node(ConnectionNodeRef::Manual { node_id }),
        )
        .expect("connect fixture node");

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                read_state(cx, &view, |state| {
                    matches!(&state.desktop.process_state, ProcessState::Running)
                })
            },),
            "GPUI shell must project the running daemon session"
        );
        // Connecting makes the daemon commit its own settings revision, so the
        // bridge cache and the shell baseline must resync before an edit can be
        // submitted. A stale baseline makes the daemon reject the write as a
        // settings conflict, which blocks the quit instead of exiting.
        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                live.bridge
                    .settings_snapshot()
                    .is_ok_and(|settings| settings.last_success.is_some())
                    && read_state(cx, &view, |state| {
                        state.committed_settings.last_success.is_some()
                    })
            },),
            "the bridge and shell must resync the settings the connect committed"
        );

        let mut next = (*live
            .bridge
            .settings_snapshot()
            .expect("settings snapshot before the edit"))
        .clone();
        next.notifications_enabled = !next.notifications_enabled;
        let edited_notifications = next.notifications_enabled;
        let seq = {
            let _guard = rt.enter();
            cx.update(|cx| {
                view.update(cx, |view, _| {
                    let seq = view.state.desktop.begin_settings_write();
                    (view.callbacks.on_save_settings)(&mut view.state, next, seq);
                    seq
                })
            })
        };
        assert!(
            read_state(cx, &view, |state| state
                .desktop
                .settings_writes_in_flight
                .contains(&seq)),
            "the settings edit must remain in flight until its receipt arrives"
        );

        live.ui_tx
            .send(UiEvent::QuitSignal)
            .expect("ui channel open");
        loop {
            let event = ui_rx.try_recv().expect("quit signal is queued");
            let is_quit = matches!(event, UiEvent::QuitSignal);
            let live_ref = Arc::clone(&live);
            cx.update(|cx| {
                let _guard = rt.enter();
                handle_ui_event(event, &live_ref, cx);
            });
            if is_quit {
                break;
            }
        }
        assert!(
            !read_state(cx, &view, |state| state.desktop.exit_issued),
            "quit must wait for the in-flight settings receipt"
        );
        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                read_state(cx, &view, |state| state.desktop.exit_issued)
            },),
            "quit must issue the GUI exit after the settings receipt and workspace flush\n{}",
            quit_stall_diagnostics(cx, &live, &view, &mut ui_rx, &fixture)
        );

        let main_window = live
            .main_window
            .lock()
            .unwrap()
            .clone()
            .expect("main window registered");
        cx.update_window(main_window.handle, |_, window, _| window.remove_window())
            .expect("remove main window");
        drop(main_window);
        drop(view);
        drop(live);
        rt.shutdown_timeout(daemon_fixture::STEP);

        let observer_rt = test_runtime_with_workers();
        let observer_runner = ServiceRunner::default();
        let (observer, mut observer_events) = observer_runner.spawn_bridge(
            observer_rt.handle().clone(),
            DaemonTarget::for_socket(fixture.socket.clone(), &fixture.paths),
        );
        wait_bridge_ready(
            &observer_rt,
            &observer,
            &mut observer_events,
            "post-quit observer",
        );
        let deadline = Instant::now() + daemon_fixture::STEP;
        let metadata = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "daemon session did not return to Running after quit"
            );
            let status = observer_rt
                .block_on(async { tokio::time::timeout(remaining, observer.daemon_status()).await })
                .expect("daemon status after quit timed out")
                .expect("daemon status after quit");
            if matches!(status.session.state, ProcessState::Running) {
                break status.session.metadata.expect("running session metadata");
            }
            observer_rt.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
        };
        assert_eq!(
            metadata.node_name, "fixture-node",
            "quit must leave the fixture node connected"
        );
        assert_eq!(
            observer
                .settings_snapshot()
                .expect("daemon settings after quit")
                .notifications_enabled,
            edited_notifications,
            "quit must commit the in-flight settings edit before exiting"
        );
        let backend_pid = wait_for_backend_pid(&observer_rt, &fixture.backend_pid_file);
        assert!(
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(backend_pid), None).is_ok(),
            "fake backend pid {backend_pid} must still be alive after GUI quit"
        );

        let _ = observer_rt.block_on(observer.disconnect());
    }

    #[test]
    fn onboarding_posts_a_settings_receipt_through_the_bridge() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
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
        assert!(
            result.is_err(),
            "the receipt reports the unavailable daemon instead of committing locally"
        );
        assert!(!shell.on_settings_saved(seq, result));
        assert!(
            !shell.committed_settings.onboarding_complete,
            "a failed daemon write must not commit onboarding"
        );
    }

    #[test]
    fn preview_without_enabled_nodes_reports_a_local_message() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let mut shell = ShellState::new(AppSettings::default());

        live.refresh_config_preview(&mut shell);

        assert!(
            shell.config_preview_json.contains("No enabled proxy nodes"),
            "preview must explain the missing candidates locally: {}",
            shell.config_preview_json
        );
        assert_eq!(
            shell.config_preview_redacted, shell.config_preview_json,
            "the local fallback is already redacted"
        );
    }

    #[test]
    fn request_quit_detaches_without_stopping_the_daemon_session() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        desktop.project(&ProcessState::Running);

        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert!(desktop.pending_exit);
        assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
        assert!(desktop.exit_issued);
        assert_eq!(
            desktop.process_state,
            ProcessState::Running,
            "quitting the GUI must leave the daemon session and tunnel running"
        );
    }

    #[test]
    fn quit_waits_for_an_in_flight_settings_receipt() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        let seq = desktop.begin_settings_write();

        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        let awaiting = desktop.begin_workspace_barrier(PersistenceKind::Quit);
        assert_eq!(awaiting, Some(seq));
        let decision = desktop.workspace_barrier_resolved(PersistenceKind::Quit, awaiting, None);
        assert_eq!(decision, FlushDecision::Wait);
        assert_eq!(
            desktop.finish_quit(),
            QuitEffect::Proceed(QuitPlan::Wait),
            "quit must not exit while the settings write is unresolved"
        );

        desktop.finish_settings_write(seq);
        assert!(desktop.note_settings_failed(seq, "disk full"));
        let decision = desktop.resume_deferred_flush();
        assert_eq!(
            decision,
            FlushDecision::Unsaved {
                workspace: None,
                settings: Some("disk full".into()),
                routing: None,
            }
        );
        assert_eq!(
            desktop.finish_quit(),
            QuitEffect::ReportUnsavedSettings("disk full".into()),
            "a failed settings write keeps the quit from exiting and reports the failure"
        );
        assert!(!desktop.exit_issued);
    }

    #[test]
    fn quit_flushes_a_deferred_routing_draft_before_the_barrier_cutoff() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let (live, mut ui_rx) = test_live_with_ui(paths, rt.handle().clone());
        let mut shell = ShellState::new(AppSettings::default());
        let connect_barrier = shell
            .desktop
            .begin_workspace_barrier(PersistenceKind::Connect);
        assert_eq!(connect_barrier, None);
        assert!(matches!(
            shell.desktop.stage_routing(RoutingDraft {
                #[cfg(feature = "gtk-ui")]
                dialog_id: 0,
                revision: 1,
                rules: RoutingRuleSet::default(),
            }),
            RoutingEdit::Deferred
        ));
        assert_eq!(
            shell.desktop.workspace_barrier_resolved(
                PersistenceKind::Connect,
                connect_barrier,
                None
            ),
            FlushDecision::Connect
        );
        assert!(shell.desktop.pending_routing.is_some());
        assert_eq!(shell.desktop.request_quit(false), QuitRequest::Flush);

        live.flush_workspace(&mut shell, PersistenceKind::Quit);

        assert!(
            shell.desktop.pending_routing.is_none(),
            "the ready deferred routing draft must be submitted before the quit barrier"
        );
        let seq = *shell
            .desktop
            .routing_writes_in_flight
            .iter()
            .next()
            .expect("a submitted routing write is tracked");
        let awaiting = rt
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        if let UiEvent::WorkspaceFlushed { awaiting, .. } =
                            ui_rx.recv().await.expect("ui channel stays open")
                        {
                            break awaiting;
                        }
                    }
                })
                .await
            })
            .expect("workspace flush receipt arrives");
        assert_eq!(
            awaiting,
            Some(seq),
            "the quit barrier cutoff must include the deferred routing write"
        );
        assert_eq!(
            shell
                .desktop
                .workspace_barrier_resolved(PersistenceKind::Quit, awaiting, None),
            FlushDecision::Wait,
            "the quit barrier must wait for the submitted routing receipt instead of looping FlushAgain"
        );
        assert!(shell.desktop.finish_routing_write(seq, None));
        assert_eq!(
            shell.desktop.resume_deferred_flush(),
            FlushDecision::Quit,
            "the routing receipt must release the quit barrier"
        );
    }

    #[test]
    fn routing_save_queue_keeps_only_the_latest_pending() {
        let mut desktop = Desktop::new(AppSettings::default());
        let rules = RoutingRuleSet::default();
        let RoutingEdit::Save(first) = desktop.stage_routing(RoutingDraft {
            #[cfg(feature = "gtk-ui")]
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
                #[cfg(feature = "gtk-ui")]
                dialog_id: 0,
                revision: 2,
                rules: rules.clone(),
            }),
            RoutingEdit::Deferred
        ));
        assert!(matches!(
            desktop.stage_routing(RoutingDraft {
                #[cfg(feature = "gtk-ui")]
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
                #[cfg(feature = "gtk-ui")]
                dialog_id: 0,
                revision: 4,
                rules,
            }),
            RoutingEdit::Save(_)
        ));
    }

    #[test]
    fn start_routing_write_reports_daemon_failure_and_tracks_the_write() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let (live, mut ui_rx) = test_live_with_ui(paths, rt.handle().clone());
        let mut desktop = Desktop::new(AppSettings::default());
        let rules = RoutingRuleSet::default();
        let RoutingEdit::Save(draft) = desktop.stage_routing(RoutingDraft {
            #[cfg(feature = "gtk-ui")]
            dialog_id: 0,
            revision: 5,
            rules,
        }) else {
            panic!("routing save starts immediately");
        };

        let seq = start_routing_write(&live, &mut desktop, draft);
        assert!(desktop.routing_writes_in_flight.contains(&seq));

        let event = rt
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), ui_rx.recv()).await })
            .expect("routing receipt arrives")
            .expect("event channel stays open");
        let UiEvent::RoutingRulesSaved {
            seq: Some(got),
            revision,
            result,
        } = event
        else {
            panic!("expected a correlated RoutingRulesSaved receipt");
        };
        assert_eq!(got, seq);
        assert_eq!(revision, 5);
        assert!(
            result.is_err(),
            "an unavailable daemon surfaces a failed routing receipt"
        );
    }

    #[test]
    fn save_routing_rules_while_discarding_reports_a_rejected_receipt() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let (live, mut ui_rx) = test_live_with_ui(paths, rt.handle().clone());
        let mut shell = ShellState::new(AppSettings::default());
        shell.discard_in_flight = true;
        let callbacks = build_live_callbacks(Arc::clone(&live));

        (callbacks.on_save_routing_rules)(&mut shell);

        let event = ui_rx
            .try_recv()
            .expect("rejected routing edit reports a receipt");
        let UiEvent::RoutingRulesSaved { seq, result, .. } = event else {
            panic!("rejected routing edit must report a routing receipt");
        };
        assert!(seq.is_none());
        assert!(result.is_err());
        assert!(shell.desktop.routing_writes_in_flight.is_empty());
    }

    #[test]
    fn cleanup_pending_blocks_mutations_and_retries_through_the_bridge() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        desktop.connection_generation = 1;
        desktop.project(&ProcessState::Error {
            message: "cleanup failed".into(),
        });
        assert!(desktop.accept_cleanup_failure(1, "cleanup failed", false));

        assert_eq!(desktop.toggle_effect(), None);
        assert_eq!(
            desktop.process_state,
            ProcessState::Error {
                message: "cleanup failed".into()
            }
        );
        assert!(desktop.request_cleanup_retry());
        desktop.recovery_retry_failed();
    }

    #[test]
    fn tray_disconnect_ignores_stale_generation_and_desktop_dedups_pins_and_degradation() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        assert!(
            desktop
                .session_state(1, ProcessState::Running, None)
                .is_some()
        );
        let gen1 = desktop.connection_generation;
        assert!(!desktop.accepts_generation(gen1 + 1));
        assert!(desktop.accepts_generation(gen1));

        desktop.accept_node_pins(
            gen1,
            vec![HostOverride {
                domain: "a.example".into(),
                ip: "1.1.1.1".into(),
            }],
        );
        desktop.accept_node_pins(
            gen1,
            vec![HostOverride {
                domain: "b.example".into(),
                ip: "2.2.2.2".into(),
            }],
        );
        assert_eq!(desktop.last_good_pins.len(), 2);

        let first_running = desktop.project(&ProcessState::Running);
        assert!(first_running.notify);
        let repeat_running = desktop.project(&ProcessState::Running);
        assert!(!repeat_running.notify);

        assert!(desktop.record_engine_degraded(gen1));
        assert!(!desktop.record_engine_degraded(gen1));
    }

    #[test]
    fn probe_gate_blocks_tun_and_unsupported_backend_and_invalidates_on_backend_change() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let live = test_live(paths, rt.handle().clone());

        let mut shell = ShellState::new(AppSettings::default());
        shell.tun_marker_present = true;
        assert!(shell.tun_active_for_probes());
        let sub_id = Uuid::from_u128(42);
        let mut sub = Subscription::new_from_file("Sub", "sub.txt");
        sub.id = sub_id;
        shell.subscriptions.push(sub);
        let callbacks = build_live_callbacks(Arc::clone(&live));
        (callbacks.on_ping_subscription)(&mut shell, sub_id);
        assert!(shell.pinging_subs.is_empty());

        shell.tun_marker_present = false;
        shell.desktop.settings.real_delay.enabled = false;
        assert!(!shell.real_delay_available());
        (callbacks.on_real_delay_subscription)(&mut shell, sub_id);
        assert!(shell.real_delay_subs.is_empty());

        shell.desktop.settings.real_delay.enabled = true;
        for backend in [BackendType::V2ray, BackendType::Xray, BackendType::SingBox] {
            shell.desktop.settings.backend.backend_type = backend;
            assert!(
                shell.real_delay_available(),
                "expected real delay available for {backend:?}"
            );
        }

        let tcp_job = live
            .probe_results
            .lock()
            .unwrap()
            .admit(sub_id, ProbeKind::Latency)
            .expect("latency job admitted");
        let real_job = live
            .probe_results
            .lock()
            .unwrap()
            .admit(sub_id, ProbeKind::RealDelay)
            .expect("real delay job admitted");
        live.probe_results.lock().unwrap().invalidate_backend_jobs();
        assert!(live.probe_results.lock().unwrap().accepts(tcp_job));
        assert!(!live.probe_results.lock().unwrap().accepts(real_job));
    }

    #[test]
    fn fast_refresh_keeps_refreshed_nodes_and_unrelated_toggle_receipts() {
        let existing = Subscription::new_from_file("Existing", "existing.txt");
        let existing_id = existing.id;
        let added = Subscription::new_from_file("Added", "added.txt");
        let added_id = added.id;
        let mut shell = ShellState::new(AppSettings::default());
        shell.subscriptions = vec![existing.clone(), added.clone()];
        shell.committed_subscriptions = shell.subscriptions.clone();
        shell.sync_save_baselines();

        let node_id = Uuid::from_u128(901);
        let mut fetched = added.clone();
        fetched.nodes.push(SubscriptionNode::with_id(
            node_id,
            ProxyNode::Vless(VlessConfig {
                address: "203.0.113.90".into(),
                port: 443,
                uuid: node_id.to_string(),
                encryption: None,
                flow: None,
                transport: Default::default(),
                tls: None,
                remark: Some("Fresh".into()),
            }),
            true,
        ));
        fetched.last_updated = Some(chrono::Utc::now());
        let committed_refresh = vec![existing.clone(), fetched.clone()];
        assert!(shell.merge_refreshed_subscription(added_id, &committed_refresh));

        shell.toggle_subscription_enabled(existing_id);
        let (toggle_rev, snapshot) = shell.begin_subscriptions_save();
        assert!(
            !snapshot
                .iter()
                .find(|s| s.id == existing_id)
                .unwrap()
                .enabled,
            "the local toggle is part of the pending save"
        );
        assert_eq!(
            snapshot
                .iter()
                .find(|s| s.id == added_id)
                .unwrap()
                .nodes
                .len(),
            1,
            "the fast-refreshed node survives the unrelated toggle snapshot"
        );
        let mutations = shell.take_pending_subscription_mutations();
        assert_eq!(
            mutations.len(),
            1,
            "the pending toggle is recorded as a real mutation"
        );
        shell.record_subscription_mutation_batch(toggle_rev, mutations);
        assert!(!shell.on_subscriptions_saved(toggle_rev, Ok(Arc::new(snapshot.clone()))));

        let ui_added = shell
            .subscriptions
            .iter()
            .find(|s| s.id == added_id)
            .unwrap();
        assert_eq!(ui_added.nodes.len(), 1);
        let ui_existing = shell
            .subscriptions
            .iter()
            .find(|s| s.id == existing_id)
            .unwrap();
        assert!(!ui_existing.enabled);

        let disk_added = shell
            .committed_subscriptions
            .iter()
            .find(|s| s.id == added_id)
            .unwrap();
        assert_eq!(disk_added.nodes.len(), 1);
        let disk_existing = shell
            .committed_subscriptions
            .iter()
            .find(|s| s.id == existing_id)
            .unwrap();
        assert!(!disk_existing.enabled);
    }

    #[gpui_kit::test]
    fn snapshot_applies_appearance_and_updates_surface_from_daemon(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::component::theme::{Theme, ThemeMode};
        use v2ray_rs_core::models::ThemePreference;
        use v2ray_rs_core::persistence::{load_settings, save_settings};

        let fixture = daemon_fixture::Fixture::start();
        let rt = test_runtime_with_workers();

        let import_tmp = TempDir::new().expect("temp import dir");
        let import_paths = AppPaths::for_profile_in(AppProfile::Test, import_tmp.path());
        import_paths.ensure_dirs().expect("ensure import dirs");

        let mut dark_settings = load_settings(&fixture.paths).expect("load fixture settings");
        dark_settings.appearance.theme_mode = ThemePreference::Dark;
        dark_settings.onboarding_complete = false;
        save_settings(&import_paths, &dark_settings).expect("write dark settings import");
        let import_file = import_paths.config_dir().join("settings.toml");
        let import_arg = import_file.to_string_lossy().to_string();
        let mut import_dark = fixture.ctl_command(&["settings", "import", &import_arg, "--force"]);
        let output = rt
            .block_on(async {
                tokio::time::timeout(daemon_fixture::STEP, import_dark.output()).await
            })
            .expect("settings import timed out")
            .expect("run settings import");
        assert!(
            output.status.success(),
            "settings import dark failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let (live, mut ui_rx) = test_live_with_bridge(fixture.paths.clone(), rt.handle().clone());
        let mut initial = ShellState::new(AppSettings::default());
        initial.surface = PrimarySurface::Workspace;
        let view = open_main_window_for_test(cx, &live, initial);

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                live.bridge.phase() == BridgePhase::Ready
                    && read_state(cx, &view, |state| {
                        state.committed_settings.appearance.theme_mode == ThemePreference::Dark
                            && state.surface == PrimarySurface::Onboarding
                    })
                    && cx.update(|cx| Theme::global(cx).mode == ThemeMode::Dark)
            }),
            "daemon snapshot must apply Dark theme mode and Onboarding surface"
        );

        let mut light_settings = dark_settings;
        light_settings.appearance.theme_mode = ThemePreference::Light;
        light_settings.onboarding_complete = true;
        save_settings(&import_paths, &light_settings).expect("write light settings import");
        let mut import_light = fixture.ctl_command(&["settings", "import", &import_arg, "--force"]);
        let output = rt
            .block_on(async {
                tokio::time::timeout(daemon_fixture::STEP, import_light.output()).await
            })
            .expect("settings import light timed out")
            .expect("run settings import light");
        assert!(
            output.status.success(),
            "settings import light failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                read_state(cx, &view, |state| {
                    state.committed_settings.appearance.theme_mode == ThemePreference::Light
                        && state.surface == PrimarySurface::Workspace
                }) && cx.update(|cx| Theme::global(cx).mode == ThemeMode::Light)
            }),
            "daemon snapshot must apply Light theme mode and Workspace surface"
        );
    }

    #[test]
    fn startup_rpc_failure_during_connecting_does_not_force_reconnecting() {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let (live, _ui_rx) = test_live_with_ui(paths, rt.handle().clone());

        assert_eq!(live.bridge.phase(), BridgePhase::Connecting);
        let result = rt.block_on(live.bridge.probe_privileges());
        assert!(result.is_err(), "missing socket RPC must fail");
        assert_eq!(
            live.bridge.phase(),
            BridgePhase::Connecting,
            "out-of-band RPC failure during Connecting must not enter Reconnecting"
        );
    }

    #[gpui_kit::test]
    fn startup_with_daemon_stays_ready_loads_preview_without_privilege_error(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let fixture = daemon_fixture::Fixture::start();
        let rt = test_runtime_with_workers();

        let sub_file = fixture.paths.data_dir().join("preview-sub.txt");
        let mut lines = String::new();
        for index in 0..5 {
            lines.push_str(&format!(
                "vless://{}@127.0.0.1:{}#sub-node-{index}\n",
                daemon_fixture::FIXTURE_NODE_UUID,
                12_000 + index
            ));
        }
        std::fs::write(&sub_file, lines).expect("write subscription fixture");
        let sub_arg = sub_file.to_string_lossy().to_string();
        let mut add = fixture.ctl_command(&["sub", "add", "preview-sub", "--file", &sub_arg]);
        let output = rt
            .block_on(async { tokio::time::timeout(daemon_fixture::STEP, add.output()).await })
            .expect("sub add timed out")
            .expect("run sub add");
        assert!(
            output.status.success(),
            "sub add failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let added: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("decode sub add response");
        let sub_id = added["id"].as_str().expect("subscription id");
        let mut refresh = fixture.ctl_command(&["sub", "refresh", sub_id]);
        let output = rt
            .block_on(async { tokio::time::timeout(daemon_fixture::STEP, refresh.output()).await })
            .expect("sub refresh timed out")
            .expect("run sub refresh");
        assert!(
            output.status.success(),
            "sub refresh failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let (live, mut ui_rx) = test_live_with_bridge(fixture.paths.clone(), rt.handle().clone());
        let mut initial = ShellState::new(AppSettings::default());
        initial.surface = PrimarySurface::Workspace;
        let view = open_main_window_for_test(cx, &live, initial);

        assert!(
            pump_until(cx, &live, &rt, &mut ui_rx, daemon_fixture::STEP, |cx| {
                live.bridge.phase() == BridgePhase::Ready
                    && read_state(cx, &view, |state| {
                        state.config_preview_json.contains("\"outbounds\"")
                            && state.tun_capability_message.is_some()
                    })
            }),
            "startup must reach Ready, load preview, and finish passive privilege probe"
        );
        assert_eq!(live.bridge.phase(), BridgePhase::Ready);
        let (status_notice, prefs_error, prefs_feedback, phase, missing_geodata_notice) =
            read_state(cx, &view, |state| {
                (
                    state.status_notice.clone(),
                    state.preferences_error.clone(),
                    state.preferences_feedback.clone(),
                    state.desktop.phase,
                    state.missing_geodata_notice,
                )
            });
        assert_eq!(phase, BridgePhase::Ready);
        assert!(
            !missing_geodata_notice,
            "missing-geodata banner must stay hidden when no rules require geodata"
        );
        assert_eq!(
            status_notice, None,
            "passive startup probe must not raise a status notice"
        );
        assert_eq!(prefs_error, None);
        assert_eq!(prefs_feedback, None);
    }
}
