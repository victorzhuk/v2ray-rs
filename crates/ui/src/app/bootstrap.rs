use super::*;
pub(super) fn tray_available() -> bool {
    TRAY_HANDLE
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|_| ()))
        .is_some()
}

pub(super) use crate::platform::{
    record_unclean_previous_run,
    status_notifier_host_registered_gtk as status_notifier_host_registered,
};

pub(super) fn update_tray_notification_setting(enabled: bool) {
    if let Ok(mut guard) = TRAY_HANDLE.lock()
        && let Some(handle) = guard.as_mut()
    {
        handle.set_notifications_enabled(enabled);
    }
}

pub(super) fn notify_tray(summary: &str, body: &str) {
    if let Ok(guard) = TRAY_HANDLE.lock()
        && let Some(handle) = guard.as_ref()
    {
        handle.notify(summary, body);
    }
}

pub(super) use crate::desktop::tun_recovery::{
    RecoveryFailure, finish_operator_recovery, recover_tun_session, recovery_hint,
    retire_stopped_tun_journal,
};

pub(super) fn onboarding_persist_error_message(err: &str) -> String {
    format!("Failed to save settings: {err}")
}

pub fn run() {
    if let Err(err) = try_run() {
        eprintln!("v2ray-rs startup failed: {err}");
        std::process::exit(1);
    }
}

fn application_flags(has_directory_overrides: bool) -> gtk::gio::ApplicationFlags {
    if has_directory_overrides {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::empty()
    }
}

pub(super) fn try_run() -> Result<(), String> {
    let ctx = crate::platform::init_early_context()?;
    let reset_requested = ctx.cli_args.reset_instance;
    let has_directory_overrides = ctx.overrides.has_directory_overrides();
    let profile = ctx.profile.clone();
    let paths = ctx.paths.clone();
    let app_id = ctx.app_id.clone();

    let rt = tokio::runtime::Runtime::new()
        .map_err(|err| format!("failed to create tokio runtime: {err}"))?;
    let _rt_guard = rt.enter();

    let activation_token = std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .or_else(|| std::env::var("DESKTOP_STARTUP_ID").ok())
        .and_then(|token| crate::platform::bounded_activation_token(&token));

    // A reset or directory-override start owns its own paths and must never
    // activate another process. The default profile hands off only when the
    // lock holder also owns the application's unique bus name.
    let _lock = if reset_requested || has_directory_overrides {
        crate::platform::acquire_lock_or_exit(&paths)?
    } else {
        match crate::platform::acquire_lock_or_activate(
            rt.handle(),
            &paths,
            &app_id,
            activation_token.as_deref(),
        )? {
            crate::platform::LockOutcome::Acquired(lock) => lock,
            crate::platform::LockOutcome::Activated => return Ok(()),
        }
    };

    if crate::platform::handle_reset_if_requested(&ctx)? {
        return Ok(());
    }

    let mut stamp = InstanceStamp::load_or_create(&paths)
        .map_err(|e| format!("failed to load instance stamp: {e}"))?;

    let compatibility = check_compatibility(&stamp, &profile);
    match compatibility {
        CompatibilityResult::Match => {
            log::info!("Instance stamp is compatible");
        }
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
                profile.qualifier()
            ));
        }
        CompatibilityResult::IncompatibleAppId => {
            return Err(format!(
                "Instance app_id '{}' is incompatible with current app_id '{}'. Reset instance with --reset-instance to continue.",
                stamp.app_id,
                profile.app_id()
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
        .update_started(&paths)
        .map_err(|e| format!("failed to update instance stamp: {e}"))?;

    // The store's writer owns the only migration writeback and publishes the
    // snapshot every later read uses. Only the lock holder reaches this point,
    // so a second launch handed off above never loads or rewrites the store.
    let store = WorkspaceStore::new(paths.clone());
    let warm = store
        .warm()
        .map_err(|err| format!("failed to load the workspace store: {err}"))?;
    let startup_settings = match &warm.settings {
        Ok(settings) => (**settings).clone(),
        Err(err) => {
            log::warn!("load settings during startup: {err}");
            AppSettings::default()
        }
    };

    if let Err(err) = rustls::crypto::ring::default_provider().install_default() {
        log::debug!("rustls crypto provider already installed or unavailable: {err:?}");
    }

    let (snapshot_tx, snapshot_rx) =
        tokio::sync::watch::channel(v2ray_rs_tray::TraySnapshot::initial());
    if let Ok(mut guard) = TRAY_SNAPSHOT_TX.lock() {
        *guard = Some(snapshot_tx);
    }

    let should_install_icons = crate::platform::should_install_icons(&profile, &ctx.overrides);
    let runner = runner::ServiceRunner::default();
    if should_install_icons {
        let tray_runner = runner.clone();
        let notifier = v2ray_rs_tray::Notifier::new(startup_settings.notifications_enabled);
        let tray_id =
            crate::platform::tray_id(&profile, has_directory_overrides, paths.runtime_dir());
        match rt.block_on(async {
            v2ray_rs_tray::TrayService::spawn(
                snapshot_rx,
                notifier,
                move |action| {
                    tray_runner.submit_tray(action);
                },
                tray_id,
            )
            .await
        }) {
            Ok(handle) => {
                if let Ok(mut guard) = TRAY_HANDLE.lock() {
                    *guard = Some(handle);
                }
            }
            Err(err) => log::warn!("failed to start tray service: {err}"),
        }
    }

    let resource_bytes =
        glib::Bytes::from_static(include_bytes!(concat!(env!("OUT_DIR"), "/icons.gresource")));
    let resource = gtk::gio::Resource::from_data(&resource_bytes)
        .map_err(|err| format!("failed to load icon resource: {err}"))?;
    gtk::gio::resources_register(&resource);

    let app = adw::Application::builder()
        .application_id(&app_id)
        .flags(application_flags(has_directory_overrides))
        .build();

    // Register our CLI options with GTK so it doesn't complain about "unknown options"
    app.add_main_option(
        "profile",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Runtime profile (production, development, test, custom:name)",
        Some("PROFILE"),
    );
    app.add_main_option(
        "config-dir",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Override config directory",
        Some("PATH"),
    );
    app.add_main_option(
        "data-dir",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Override data directory",
        Some("PATH"),
    );
    app.add_main_option(
        "cache-dir",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Override cache directory",
        Some("PATH"),
    );
    app.add_main_option(
        "runtime-dir",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Override runtime directory",
        Some("PATH"),
    );
    app.add_main_option(
        "state-dir",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Override state directory",
        Some("PATH"),
    );
    app.add_main_option(
        "reset-instance",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Reset instance data for current profile",
        None,
    );
    app.add_main_option(
        "install-icons",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Install icons even for non-production profiles",
        None,
    );
    app.add_main_option(
        "i-understand",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Confirm destructive operations",
        None,
    );

    let app_id_clone = app_id.clone();
    let profile_clone = profile.clone();
    app.connect_startup(move |_| {
        if let Some(display) = gtk::gdk::Display::default() {
            let theme = gtk::IconTheme::for_display(&display);
            theme.add_resource_path("/com/github/v2ray-rs/icons");
        }
        if should_install_icons {
            crate::platform::install_embedded_icons_for_compositor(&profile_clone);
        }
        gtk::Window::set_default_icon_name(&app_id_clone);
    });

    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.set_visible(true);
            window.present();
        }
    });

    let relm_app = RelmApp::from_app(app);
    relm_app.run::<App>(AppInit {
        paths,
        store,
        warm,
        runner,
    });

    if let Ok(mut guard) = TRAY_HANDLE.lock()
        && let Some(handle) = guard.take()
    {
        rt.block_on(handle.shutdown());
    }
    if let Ok(mut guard) = TRAY_SNAPSHOT_TX.lock() {
        guard.take();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::instance::InstanceLock;

    #[test]
    fn application_flags_non_unique_only_for_directory_overrides() {
        assert_eq!(
            application_flags(false),
            gtk::gio::ApplicationFlags::empty()
        );
        assert_eq!(
            application_flags(true),
            gtk::gio::ApplicationFlags::NON_UNIQUE
        );
    }

    #[test]
    fn tray_id_scopes_by_profile_and_runtime_dir() {
        let run_a = std::path::Path::new("/tmp/run-a");
        let run_b = std::path::Path::new("/tmp/run-b");

        let production = crate::platform::tray_id(&AppProfile::Production, false, run_a);
        let development = crate::platform::tray_id(&AppProfile::Development, false, run_a);
        let test = crate::platform::tray_id(&AppProfile::Test, false, run_a);
        let custom_work =
            crate::platform::tray_id(&AppProfile::Custom("work".to_string()), false, run_a);
        let custom_dev =
            crate::platform::tray_id(&AppProfile::Custom("dev".to_string()), false, run_a);
        assert_eq!(production, "v2ray-rs");
        assert_eq!(development, "v2ray-rs-development");
        assert_eq!(test, "v2ray-rs-test");
        assert_eq!(custom_work, "v2ray-rs-custom-work");
        assert_eq!(custom_dev, "v2ray-rs-custom-dev");

        let all = [&production, &development, &test, &custom_work, &custom_dev];
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j]);
            }
        }

        let overridden_a = crate::platform::tray_id(&AppProfile::Production, true, run_a);
        let overridden_b = crate::platform::tray_id(&AppProfile::Production, true, run_b);
        assert_ne!(overridden_a, production);
        assert_ne!(overridden_a, overridden_b);
        assert_eq!(
            overridden_a,
            crate::platform::tray_id(&AppProfile::Production, true, run_a)
        );
    }

    #[test]
    fn reset_republishes_holder_pid_companion() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths =
            v2ray_rs_core::persistence::AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
        let mut companion = paths.instance_lock_path().into_os_string();
        companion.push(".pid");

        crate::platform::reset_instance_preserving_lock(&paths, &AppProfile::Test, true).unwrap();

        let content = std::fs::read_to_string(&companion).unwrap();
        assert_eq!(content.trim(), std::process::id().to_string());
    }
}
