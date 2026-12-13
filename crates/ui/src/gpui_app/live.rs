//! Production GPUI application entry point (`--no-default-features --features gpui-ui,geodata-fetch`).
//!
//! Uses the same early CLI/locale/lock/stamp/workspace sequence, `TrayService`,
//! `PrimaryActivationService`, and `desktop::Desktop` controller as GTK.

use gpui_kit::{AppContext as _, QuitMode, TaskExt as _, WindowOptions, px, size};
use v2ray_rs_core::instance::{CompatibilityResult, InstanceStamp, check_compatibility};
use v2ray_rs_core::models::AppSettings;
use v2ray_rs_process::ProcessState;

use crate::desktop::runner::ServiceRunner;
use crate::gpui_app::lifecycle::CloseDecision;
use crate::gpui_app::shell::{PrimarySurface, ShellCallbacks, ShellState, ShellView};
use crate::platform;
use crate::platform::dbus_activation::{
    PrimaryActivationService, status_notifier_host_registered, try_activate_running_instance,
};
use crate::workspace::WorkspaceStore;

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

    let (activation_tx, _activation_rx) = tokio::sync::mpsc::unbounded_channel();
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

    let should_install = platform::should_install_icons(&ctx.profile, &ctx.overrides);
    if should_install {
        platform::install_embedded_icons_for_compositor(&ctx.profile);
    }

    let (_snapshot_tx, snapshot_rx) =
        tokio::sync::watch::channel(v2ray_rs_tray::TraySnapshot::initial());
    let runner = ServiceRunner::default();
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

    let mut state = ShellState::new(startup_settings.clone());
    if let Ok(subs) = &warm.subscriptions {
        state.subscriptions = (**subs).clone();
    }
    if let Ok(nodes) = &warm.manual_nodes {
        state.manual_nodes = (**nodes).clone();
    }
    state.recompute_active_nodes();
    if let Some(err) = repair_error {
        state.repair_error = Some(err);
        state.surface = PrimarySurface::SettingsRepair;
    } else if !startup_settings.onboarding_complete {
        state.surface = PrimarySurface::Onboarding;
    }
    state.lifecycle.minimize_to_tray = startup_settings.minimize_to_tray;
    state.lifecycle.tray_service_active = tray_handle.is_some();
    state.lifecycle.tray_host_registered = status_notifier_host_registered(rt.handle());

    let rt_handle = rt.handle().clone();
    let callbacks = ShellCallbacks {
        on_toggle_connect: Box::new(|shell| {
            let generation = shell.desktop.begin_session();
            match shell.desktop.process_state {
                ProcessState::Stopped | ProcessState::Error(_) => {
                    let _ = shell
                        .desktop
                        .session_state(generation, &ProcessState::Starting, None);
                    let _ = shell.desktop.project(&ProcessState::Starting);
                }
                ProcessState::Starting | ProcessState::Running => {
                    let _ = shell
                        .desktop
                        .session_state(generation, &ProcessState::Stopping, None);
                    let _ = shell.desktop.project(&ProcessState::Stopping);
                    let _ = shell
                        .desktop
                        .session_state(generation, &ProcessState::Stopped, None);
                    let _ = shell.desktop.project(&ProcessState::Stopped);
                    shell.logs.set_running(false);
                }
                ProcessState::Stopping => {}
            }
        }),
        on_reset_settings: Box::new({
            let store = store.clone();
            let rt_handle = rt_handle.clone();
            move |shell| {
                let receipt = store.enqueue_reset_settings();
                if let Ok(Ok(_)) = rt_handle.block_on(receipt) {
                    shell.confirm_settings_repair();
                }
            }
        }),
        ..ShellCallbacks::default()
    };

    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                window_bounds: Some(gpui_kit::WindowBounds::Windowed(
                    gpui_kit::Bounds::centered(None, size(px(1000.0), px(720.0)), cx),
                )),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                let view = cx.new(|cx| ShellView::new(state, callbacks, cx));
                let view_for_close = view.clone();
                let rt_for_close = rt_handle.clone();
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
                            cx.quit();
                            true
                        }
                        CloseDecision::KeepVisibleForAttention => false,
                    }
                });
                view
            })
            .detach_and_log_err(cx);
        });

    if let Some(handle) = tray_handle {
        rt.block_on(handle.shutdown());
    }
    if let Some(service) = activation_service {
        rt.block_on(service.shutdown());
    }

    Ok(())
}
