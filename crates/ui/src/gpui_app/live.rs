//! Production GPUI application entry point (`--no-default-features --features gpui-ui,geodata-fetch`).
//!
//! Uses the same early CLI/locale/lock/stamp/workspace sequence, `TrayService`,
//! `PrimaryActivationService`, `ServiceRunner`, `v2ray_rs_process::session::spawn`,
//! and `desktop::Desktop` controller as GTK.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use gpui_kit::{AppContext as _, QuitMode, WindowOptions, px, size};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use v2ray_rs_core::backend::detect_all;
use v2ray_rs_core::config::{ConfigWriter, ResolvedNodeSet, generator_for, redact_json};
use v2ray_rs_core::instance::{CompatibilityResult, InstanceStamp, check_compatibility};
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, Subscription, SubscriptionNode,
};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::resolve::ConnectionPlanner;
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_process::session::{
    HealthTiming, SessionEvent, SessionHandle, SessionRequest, SessionStopError, TunLifecycle,
};
use v2ray_rs_process::{ProcessState, StopReason};
use v2ray_rs_subscription::{SubscriptionService, ping_nodes};
use v2ray_rs_tray::TraySnapshot;

use crate::desktop::ConnectOrigin;
use crate::desktop::runner::{ServiceRunner, TrayInput};
use crate::gpui_app::lifecycle::CloseDecision;
use crate::gpui_app::shell::{PrimarySurface, ShellCallbacks, ShellState, ShellView};
use crate::gpui_app::theme;
use crate::gpui_app::workflows::parse_bypass_argv;
use crate::i18n::tr;
use crate::platform;
use crate::platform::dbus_activation::{
    PrimaryActivationService, status_notifier_host_registered, try_activate_running_instance,
};
use crate::workspace::WorkspaceStore;

enum UiEvent {
    Session(u64, SessionEvent),
    LogsPaint,
    TrayWake,
    ActivateWindow,
    SubscriptionRefreshed {
        sub_id: Uuid,
        result: Result<(Subscription, usize), String>,
    },
    SubscriptionPinged {
        sub_id: Uuid,
        latencies: Vec<(Uuid, Option<u64>)>,
    },
    ManualNodePinged {
        node_id: Uuid,
        latency_ms: Option<u64>,
    },
    PrivilegesFinished {
        result: Result<(), String>,
        tun_ready: bool,
        antidpi_ready: bool,
    },
    Notice(String),
}

struct LiveRuntime {
    rt: tokio::runtime::Handle,
    paths: AppPaths,
    store: WorkspaceStore,
    runner: ServiceRunner,
    tun_lifecycle: TunLifecycle,
    snapshot_tx: watch::Sender<TraySnapshot>,
    ui_tx: mpsc::UnboundedSender<UiEvent>,
    active_session: Mutex<Option<Arc<SessionHandle>>>,
}

impl LiveRuntime {
    fn resolve_backend_binary(&self, settings: &AppSettings) -> Option<PathBuf> {
        if let Some(custom) = &settings.backend.binary_path
            && custom.exists()
        {
            return Some(custom.clone());
        }
        detect_all()
            .into_iter()
            .find(|b| b.backend_type == settings.backend.backend_type)
            .map(|b| b.binary_path)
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
        let candidates = planner.plan(&shell.subscriptions, &shell.manual_nodes);
        let Some(first) = candidates.first() else {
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
        let generator = generator_for(settings.backend.backend_type);
        match generator.generate(&node_set, &rules, settings) {
            Ok(json_val) => {
                let raw = format!("{json_val:#}");
                shell.config_preview_redacted = redact_json(&raw).unwrap_or_else(|| raw.clone());
                shell.config_preview_json = raw;
            }
            Err(err) => {
                let msg = format!("{}: {err}", tr("Failed to generate preview"));
                shell.config_preview_json = msg.clone();
                shell.config_preview_redacted = msg;
            }
        }
    }

    fn start_connection(
        &self,
        shell: &mut ShellState,
        pinned: Option<ConnectionNodeRef>,
        origin: ConnectOrigin,
    ) {
        let settings = shell.desktop.settings.clone();
        let Some(binary_path) = self.resolve_backend_binary(&settings) else {
            shell.status_notice = Some(tr(
                "Selected backend binary not found — configure it in Preferences → System",
            ));
            return;
        };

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

        let enabled_rules: Vec<_> = shell.routing_rules.enabled_rules().cloned().collect();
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
        let host_has_ipv6 = v2ray_rs_process::host_has_ipv6();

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

    fn publish_tray(&self, shell: &ShellState) {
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
        let current = RuntimeConfigSnapshot {
            backend_type: s.backend.backend_type,
            binary_path: s.backend.binary_path.clone(),
            config_output_dir: s.backend.config_output_dir.clone(),
            socks_port: s.socks_port,
            http_port: s.http_port,
            listen_address: s.listen_address.clone(),
            dns: s.dns.clone(),
            routing: shell.routing_rules.clone(),
            manual_nodes: shell.manual_nodes.clone(),
            subscriptions: shell.subscriptions.clone(),
            auto_resolve_strategy: s.auto_resolve_strategy,
            use_real_delay_for_lowest_latency: s.real_delay.use_for_lowest_latency,
            tun: s.tun.clone(),
            antidpi: s.antidpi.clone(),
            idle_timeout_secs: s.idle_timeout_secs,
            ws_heartbeat_secs: s.ws_heartbeat_secs,
            tcp_keepalive_secs: s.tcp_keepalive_secs,
            logging: s.logging,
            timestamp: snap.timestamp,
        };
        shell.desktop.restart_required = snap != &current;
    }
}

pub fn run_production_gpui() -> Result<(), String> {
    let ctx = platform::init_early_context()?;

    let rt = tokio::runtime::Runtime::new()
        .map_err(|err| format!("failed to create tokio runtime: {err}"))?;
    let _rt_guard = rt.enter();

    let activation_token = std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .or_else(|| std::env::var("DESKTOP_STARTUP_ID").ok());

    if !ctx.overrides.has_directory_overrides()
        && try_activate_running_instance(rt.handle(), &ctx.app_id, activation_token.as_deref())
    {
        return Ok(());
    }

    let _lock = platform::acquire_lock_or_exit(&ctx.paths)?;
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

    let (activation_tx, mut activation_rx) = mpsc::unbounded_channel();
    let activation_service = if !ctx.overrides.has_directory_overrides() {
        match rt.block_on(PrimaryActivationService::register(
            &ctx.app_id,
            activation_tx,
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
        rt.spawn(async move {
            while activation_rx.recv().await.is_some() {
                let _ = tx.send(UiEvent::ActivateWindow);
            }
        });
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
    });

    let mut state = ShellState::new(startup_settings.clone());
    if let Ok(subs) = &warm.subscriptions {
        state.subscriptions = (**subs).clone();
    }
    if let Ok(nodes) = &warm.manual_nodes {
        state.manual_nodes = (**nodes).clone();
    }
    if let Ok(rules) = &warm.routing_rules {
        state.routing_rules = (**rules).clone();
    }
    state.detected_backends = detect_all();
    let (tun_ready, antidpi_ready) = live.probe_capabilities(&startup_settings);
    state.tun_net_admin_ready = tun_ready;
    state.antidpi_caps_ready = antidpi_ready;
    state.themes_dir_display = theme::user_themes_dir(&ctx.paths).display().to_string();
    state.recompute_active_nodes();
    live.refresh_config_preview(&mut state);

    if let Some(err) = repair_error {
        state.repair_error = Some(err);
        state.surface = PrimarySurface::SettingsRepair;
    } else if !startup_settings.onboarding_complete {
        state.surface = PrimarySurface::Onboarding;
    }
    state.lifecycle.minimize_to_tray = startup_settings.minimize_to_tray;
    state.lifecycle.tray_service_active = tray_handle.is_some();
    state.lifecycle.tray_host_registered = status_notifier_host_registered(rt.handle());

    let callbacks = build_live_callbacks(Arc::clone(&live));
    let rt_handle = rt.handle().clone();
    let paths_for_theme = ctx.paths.clone();
    let live_for_loop = Arc::clone(&live);

    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::init_user_theme_watcher(&paths_for_theme, cx);

            let options = WindowOptions {
                window_bounds: Some(gpui_kit::WindowBounds::Windowed(
                    gpui_kit::Bounds::centered(None, size(px(1080.0), px(760.0)), cx),
                )),
                ..WindowOptions::default()
            };

            let live_for_window = Arc::clone(&live_for_loop);
            let open_task = gpui_kit::open_window(options, cx, move |window, cx| {
                theme::apply_theme_preference(&state.desktop.settings.appearance, Some(window), cx);
                let view = cx.new(|cx| ShellView::new(state, callbacks, window, cx));

                let view_for_close = view.clone();
                let rt_for_close = rt_handle.clone();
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
                            view_for_close.update(cx, |shell, _| {
                                if matches!(
                                    shell.state.desktop.process_state,
                                    ProcessState::Running | ProcessState::Starting
                                ) {
                                    live_for_close
                                        .stop_connection(&mut shell.state, StopReason::AppQuit);
                                }
                            });
                            cx.quit();
                            true
                        }
                        CloseDecision::KeepVisibleForAttention => false,
                    }
                });
                view
            });

            let live_for_pump = Arc::clone(&live_for_loop);
            cx.spawn(async move |cx| {
                let Ok((window_handle, view)) = open_task.await else {
                    return;
                };
                while let Some(event) = ui_rx.recv().await {
                    let live_ref = Arc::clone(&live_for_pump);
                    cx.update(|cx| {
                        handle_ui_event(event, &view, window_handle, &live_ref, cx);
                    });
                }
            })
            .detach();
        });

    if let Some(handle) = tray_handle {
        rt.block_on(handle.shutdown());
    }
    if let Some(service) = activation_service {
        rt.block_on(service.shutdown());
    }

    Ok(())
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
                live.start_connection(shell, shell.active_node, ConnectOrigin::Restart);
            })
        },
        on_retry_cleanup: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let generation = shell.desktop.connection_generation;
                if let Err(err) = live.runner.retry_cleanup(generation) {
                    shell.status_notice = Some(format!("Retry cleanup failed: {err:?}"));
                } else {
                    shell.desktop.cleanup_retry_in_flight = true;
                }
            })
        },
        on_reset_settings: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.store.enqueue_reset_settings();
                if let Ok(Ok(_)) = live.rt.block_on(receipt) {
                    shell.confirm_settings_repair();
                }
            })
        },
        on_save_settings: {
            let live = Arc::clone(&live);
            Box::new(move |shell, settings| {
                shell.desktop.settings = settings.clone();
                let (tun_ready, antidpi_ready) = live.probe_capabilities(&settings);
                shell.tun_net_admin_ready = tun_ready;
                shell.antidpi_caps_ready = antidpi_ready;
                live.update_restart_banner(shell);
                live.refresh_config_preview(shell);
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    if let Ok(Err(err)) = store.enqueue_save_settings(settings).await {
                        let _ =
                            ui_tx.send(UiEvent::Notice(format!("Failed to save settings: {err}")));
                    }
                });
            })
        },
        on_save_subscriptions: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let subs = shell.subscriptions.clone();
                live.update_restart_banner(shell);
                live.refresh_config_preview(shell);
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    if let Ok(Err(err)) = store
                        .enqueue_update_subscriptions(move |target| *target = subs)
                        .await
                    {
                        let _ = ui_tx.send(UiEvent::Notice(format!(
                            "Failed to save subscriptions: {err}"
                        )));
                    }
                });
            })
        },
        on_save_manual_nodes: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let nodes = shell.manual_nodes.clone();
                live.update_restart_banner(shell);
                live.refresh_config_preview(shell);
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    if let Ok(Err(err)) = store
                        .enqueue_update_manual_nodes(move |target| *target = nodes)
                        .await
                    {
                        let _ = ui_tx.send(UiEvent::Notice(format!(
                            "Failed to save manual nodes: {err}"
                        )));
                    }
                });
            })
        },
        on_save_routing_rules: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let rules = shell.routing_rules.clone();
                live.update_restart_banner(shell);
                live.refresh_config_preview(shell);
                let store = live.store.clone();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    if let Ok(Err(err)) = store.enqueue_save_routing_rules(rules).await {
                        let _ = ui_tx.send(UiEvent::Notice(format!(
                            "Failed to save routing rules: {err}"
                        )));
                    }
                });
            })
        },
        on_refresh_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                shell.refreshing_subs.insert(sub_id);
                let ui_tx = live.ui_tx.clone();
                let store = live.store.clone();
                live.rt.spawn(async move {
                    let svc = SubscriptionService::new();
                    let result = match svc.refresh(sub).await {
                        Ok((updated, _report)) => {
                            let count = updated.nodes.len();
                            let updated_for_store = updated.clone();
                            let _ = store
                                .enqueue_refresh_subscriptions(move |subs| {
                                    if let Some(slot) =
                                        subs.iter_mut().find(|s| s.id == updated_for_store.id)
                                    {
                                        *slot = updated_for_store;
                                    }
                                })
                                .await;
                            Ok((updated, count))
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    let _ = ui_tx.send(UiEvent::SubscriptionRefreshed { sub_id, result });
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
                let ui_tx = live.ui_tx.clone();
                let store = live.store.clone();
                live.rt.spawn(async move {
                    let results = ping_nodes(&sub.nodes).await;
                    let latencies: Vec<(Uuid, Option<u64>)> = sub
                        .nodes
                        .iter()
                        .zip(results)
                        .map(|(n, ms)| (n.id, ms))
                        .collect();
                    let lat_for_store = latencies.clone();
                    let _ = store
                        .enqueue_update_latency_snapshot(move |snap| {
                            let now = chrono::Utc::now();
                            for (node_id, ms) in lat_for_store {
                                if let Some(ms) = ms {
                                    let key = ConnectionNodeRef::Subscription {
                                        subscription_id: sub_id,
                                        node_id,
                                    };
                                    snap.upsert(key, ms, now);
                                }
                            }
                        })
                        .await;
                    let _ = ui_tx.send(UiEvent::SubscriptionPinged { sub_id, latencies });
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
                let store = live.store.clone();
                live.rt.spawn(async move {
                    let synthetic = [SubscriptionNode {
                        id: manual.id,
                        node: manual.node,
                        enabled: manual.enabled,
                        last_latency_ms: None,
                        last_real_delay_ms: None,
                    }];
                    let latency_ms = ping_nodes(&synthetic).await.into_iter().next().flatten();
                    let _ = store
                        .enqueue_update_latency_snapshot(move |snap| {
                            if let Some(ms) = latency_ms {
                                snap.upsert(
                                    ConnectionNodeRef::Manual { node_id },
                                    ms,
                                    chrono::Utc::now(),
                                );
                            }
                        })
                        .await;
                    let _ = ui_tx.send(UiEvent::ManualNodePinged {
                        node_id,
                        latency_ms,
                    });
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
                shell.complete_onboarding(backend);
                let settings = shell.desktop.settings.clone();
                let store = live.store.clone();
                live.rt.spawn(async move {
                    let _ = store.enqueue_save_settings(settings).await;
                });
            })
        },
        ..ShellCallbacks::default()
    }
}

fn handle_ui_event(
    event: UiEvent,
    view: &gpui_kit::Entity<ShellView>,
    window_handle: gpui_kit::AnyWindowHandle,
    live: &Arc<LiveRuntime>,
    cx: &mut gpui_kit::App,
) {
    match event {
        UiEvent::LogsPaint => {
            let update = live.runner.logs().take_update();
            view.update(cx, |shell, cx| {
                if update.replace {
                    shell.state.clear_logs();
                }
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
                        if let Some(meta) = &connection {
                            shell.state.active_node = Some(meta.node_ref);
                        } else if matches!(state, ProcessState::Stopped | ProcessState::Error(_)) {
                            shell.state.active_node = None;
                            shell.state.logs.set_running(false);
                        }
                        if matches!(state, ProcessState::Running) {
                            shell.state.logs.set_running(true);
                        }
                        let _ = shell.state.desktop.session_state(generation, &state, connection);
                        let _ = shell.state.desktop.project(&state);
                        live.publish_tray(&shell.state);
                    }
                    SessionEvent::Toast(text) => {
                        if source == shell.state.desktop.connection_generation {
                            shell.state.status_notice = Some(text);
                        }
                    }
                    SessionEvent::Health(generation, health) => {
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.desktop.health = Some(health);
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
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.desktop.cleanup_pending = true;
                            shell.state.desktop.cleanup_error = Some(message);
                            shell.state.desktop.cleanup_recovery = false;
                            live.publish_tray(&shell.state);
                        }
                    }
                    SessionEvent::CleanupRecoveryRequired(generation, message) => {
                        if generation == shell.state.desktop.connection_generation {
                            shell.state.desktop.cleanup_pending = true;
                            shell.state.desktop.cleanup_error = Some(message);
                            shell.state.desktop.cleanup_recovery = true;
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
                    SessionEvent::LogLines(..) => {}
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
                    TrayInput::ShowWindow => {
                        let _ = window_handle.update(cx, |_, window, _| {
                            window.activate_window();
                        });
                    }
                    TrayInput::Quit => {
                        view.update(cx, |shell, _| {
                            if matches!(
                                shell.state.desktop.process_state,
                                ProcessState::Running | ProcessState::Starting
                            ) {
                                live.stop_connection(&mut shell.state, StopReason::AppQuit);
                            }
                        });
                        cx.quit();
                        return;
                    }
                    TrayInput::Saturated => {}
                }
            }
        }
        UiEvent::ActivateWindow => {
            let _ = window_handle.update(cx, |_, window, _| {
                window.activate_window();
            });
        }
        UiEvent::SubscriptionRefreshed { sub_id, result } => {
            view.update(cx, |shell, cx| {
                shell.state.refreshing_subs.remove(&sub_id);
                match result {
                    Ok((updated, count)) => {
                        let name = updated.name.clone();
                        if let Some(slot) = shell
                            .state
                            .subscriptions
                            .iter_mut()
                            .find(|s| s.id == sub_id)
                        {
                            *slot = updated;
                        }
                        shell.state.recompute_active_nodes();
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
        UiEvent::SubscriptionPinged { sub_id, latencies } => {
            view.update(cx, |shell, cx| {
                shell.state.pinging_subs.remove(&sub_id);
                if let Some(sub) = shell
                    .state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.id == sub_id)
                {
                    let mut reachable = 0_usize;
                    for (node_id, ms) in &latencies {
                        if let Some(node) = sub.nodes.iter_mut().find(|n| n.id == *node_id) {
                            node.last_latency_ms = *ms;
                            if ms.is_some() {
                                reachable += 1;
                            }
                        }
                    }
                    shell.state.status_notice = Some(format!(
                        "{}: {reachable}/{} {}",
                        sub.name,
                        latencies.len(),
                        tr("nodes reachable")
                    ));
                }
                cx.notify();
            });
        }
        UiEvent::ManualNodePinged {
            node_id,
            latency_ms,
        } => {
            view.update(cx, |shell, cx| {
                let name = shell
                    .state
                    .manual_nodes
                    .iter()
                    .find(|n| n.id == node_id)
                    .and_then(|n| n.node.remark())
                    .unwrap_or("Node")
                    .to_string();
                shell.state.status_notice = Some(match latency_ms {
                    Some(ms) => format!("{name}: {ms}ms"),
                    None => format!("{name}: {}", tr("unreachable")),
                });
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
        UiEvent::Notice(msg) => {
            view.update(cx, |shell, cx| {
                shell.state.status_notice = Some(msg);
                cx.notify();
            });
        }
    }
}
