use super::*;
pub(super) fn tray_available() -> bool {
    TRAY_HANDLE
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|_| ()))
        .is_some()
}

/// Whether the session has a StatusNotifier host that will actually display a
/// tray icon. Wayland compositors without an AppIndicator host accept the item
/// registration but never render it, so hiding the window there would strand a
/// running process with no way back.
pub(super) fn status_notifier_host_registered() -> bool {
    let Ok(connection) =
        gtk::gio::bus_get_sync(gtk::gio::BusType::Session, None::<&gtk::gio::Cancellable>)
    else {
        return false;
    };

    for name in [
        "org.kde.StatusNotifierWatcher",
        "org.freedesktop.StatusNotifierWatcher",
    ] {
        let arguments = (
            "org.kde.StatusNotifierWatcher",
            "IsStatusNotifierHostRegistered",
        );
        let reply = connection.call_sync(
            Some(name),
            "/StatusNotifierWatcher",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&arguments.to_variant()),
            Some(glib::VariantTy::new("(v)").expect("valid variant type")),
            gtk::gio::DBusCallFlags::NONE,
            1_000,
            None::<&gtk::gio::Cancellable>,
        );
        if let Ok(reply) = reply
            && let Some((value,)) = reply.get::<(glib::Variant,)>()
            && let Some(registered) = value.get::<bool>()
        {
            return registered;
        }
    }

    false
}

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

pub(super) fn cleanup_orphaned_backend(paths: &AppPaths) -> std::io::Result<bool> {
    let pid_file = PidFile::new(paths.pid_file_path());
    pid_file.check_and_kill_orphaned()
}

/// The PID file is removed on every clean stop and crash exit, so finding one
/// at startup means the previous run ended without cleaning up.
pub(super) fn record_unclean_previous_run(paths: &AppPaths) -> bool {
    let pid_file = PidFile::new(paths.pid_file_path());
    if !paths.pid_file_path().exists() {
        return false;
    }
    let pid = match pid_file.read() {
        Ok(Some(record)) => record.pid.to_string(),
        _ => "unknown".to_string(),
    };
    let killed = cleanup_orphaned_backend(paths).unwrap_or_else(|err| {
        log::warn!("failed to clean orphaned backend process: {err}");
        false
    });
    match RotatingFileWriter::open(paths.logs_dir().join("backend.log"), DEFAULT_MAX_BYTES) {
        Ok(log) => log.append_line(
            "notice",
            &format!("unclean previous run left backend pid={pid} killed={killed}"),
        ),
        Err(err) => log::warn!("open backend log: {err}"),
    }
    killed
}

pub(super) use crate::desktop::tun_recovery::{
    RecoveryFailure, finish_operator_recovery, recover_tun_session, recovery_hint,
    retire_stopped_tun_journal,
};

pub(super) fn install_icon_for_compositor(profile: &AppProfile) {
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        });

    let Some(data_dir) = data_dir else { return };
    let app_id = profile.app_id();
    let res_prefix = format!("/{}/icons/hicolor", app_id.replace('.', "/"));

    let installed = install_resource_icon(
        &data_dir,
        &res_prefix,
        "scalable/apps",
        &format!("{app_id}.svg"),
    ) | install_resource_icon(
        &data_dir,
        &res_prefix,
        "symbolic/apps",
        &format!("{app_id}-symbolic.svg"),
    );

    if installed {
        let theme_dir = data_dir.join("icons/hicolor");
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .arg("-f")
            .arg("-t")
            .arg(&theme_dir)
            .spawn();
    }
}

pub(super) fn install_resource_icon(
    data_dir: &std::path::Path,
    res_prefix: &str,
    subdir: &str,
    filename: &str,
) -> bool {
    let icon_dir = data_dir.join(format!("icons/hicolor/{subdir}"));
    let icon_path = icon_dir.join(filename);

    let Ok(svg) = gtk::gio::resources_lookup_data(
        &format!("{res_prefix}/{subdir}/{filename}"),
        gtk::gio::ResourceLookupFlags::NONE,
    ) else {
        return false;
    };

    // Refresh an already-installed copy that drifted from the resource: the
    // user-local hicolor dir shadows the packaged icon, so a stale file here
    // would keep overriding fixed icons from newer builds.
    if let Ok(existing) = std::fs::read(&icon_path)
        && existing == svg
    {
        return false;
    }

    if let Err(err) = std::fs::create_dir_all(&icon_dir) {
        log::debug!("create icon dir {icon_dir:?}: {err}");
        return false;
    }
    if let Err(err) = std::fs::write(&icon_path, &svg) {
        log::debug!("write icon {icon_path:?}: {err}");
        return false;
    }
    true
}

pub(super) fn onboarding_persist_error_message(err: &str) -> String {
    format!("Failed to save settings: {err}")
}

pub fn run() {
    if let Err(err) = try_run() {
        eprintln!("v2ray-rs startup failed: {err}");
        std::process::exit(1);
    }
}

pub(super) fn reset_instance_preserving_lock(
    paths: &AppPaths,
    profile: &AppProfile,
    confirm: bool,
) -> Result<(), InstanceError> {
    if *profile == AppProfile::Production && !confirm {
        return Err(InstanceError::ResetProductionDenied);
    }

    remove_dir_contents_except(paths.config_dir(), None)?;
    remove_dir_contents_except(paths.data_dir(), None)?;
    remove_dir_contents_except(paths.cache_dir(), None)?;
    remove_dir_contents_except(paths.runtime_dir(), Some(&paths.instance_lock_path()))?;
    remove_dir_contents_except(paths.state_dir(), None)?;

    paths.ensure_dirs()?;

    // The wipe removes the lock's `.pid` companion while the flock survives;
    // every caller reaching this line holds the instance lock, so republish
    // the holder pid.
    v2ray_rs_core::instance::record_lock_holder(paths)?;
    Ok(())
}

pub(super) fn remove_dir_contents_except(
    dir: &std::path::Path,
    skip: Option<&std::path::Path>,
) -> Result<(), InstanceError> {
    if !dir.exists() {
        return Ok(());
    }

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if skip.is_some_and(|s| path == s) {
            continue;
        }
        if path.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }

    Ok(())
}

pub(super) fn try_activate_running_instance(app_id: &str) -> bool {
    let Ok(connection) =
        gtk::gio::bus_get_sync(gtk::gio::BusType::Session, None::<&gtk::gio::Cancellable>)
    else {
        return false;
    };
    let Ok(reply) = connection.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(app_id,).to_variant()),
        Some(glib::VariantTy::new("(b)").expect("valid variant type")),
        gtk::gio::DBusCallFlags::NONE,
        1_000,
        None::<&gtk::gio::Cancellable>,
    ) else {
        return false;
    };
    let Some((true,)) = reply.get::<(bool,)>() else {
        return false;
    };

    let probe = gtk::gio::Application::new(Some(app_id), gtk::gio::ApplicationFlags::default());
    match probe.register(None::<&gtk::gio::Cancellable>) {
        Ok(()) if probe.is_remote() => {
            probe.run_with_args::<&str>(&[]);
            true
        }
        Ok(()) => false,
        Err(err) => {
            log::warn!("session-bus registration failed, using the instance lock: {err}");
            false
        }
    }
}

fn application_flags(has_directory_overrides: bool) -> gtk::gio::ApplicationFlags {
    if has_directory_overrides {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::empty()
    }
}

fn tray_id(
    profile: &AppProfile,
    has_directory_overrides: bool,
    runtime_dir: &std::path::Path,
) -> String {
    // Frozen ids: Development and Custom("dev") must publish distinct SNI
    // ids; the reverse-DNS app_id collides them on com.github.v2ray-rs.dev.
    let base = match profile {
        AppProfile::Production => "v2ray-rs".to_string(),
        AppProfile::Development => "v2ray-rs-development".to_string(),
        AppProfile::Test => "v2ray-rs-test".to_string(),
        AppProfile::Custom(name) => format!("v2ray-rs-custom-{name}"),
    };
    if !has_directory_overrides {
        return base;
    }
    // DefaultHasher's fixed keys keep the suffix stable across processes, so
    // distinct overridden runtime dirs publish distinct SNI ids.
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    runtime_dir.hash(&mut hasher);
    format!("{base}-{:016x}", hasher.finish())
}

pub(super) fn try_run() -> Result<(), String> {
    // clap sends --help/--version to stdout with exit code 0 and real errors to
    // stderr; `print` and `exit_code` already know which. Routing the stdout
    // cases through the startup-failure path printed help text to stderr and
    // exited 1.
    let cli_args = CliArgs::try_parse().unwrap_or_else(|e: clap::error::Error| {
        let _ = e.print();
        std::process::exit(e.exit_code());
    });

    let profile = AppProfile::resolve(cli_args.profile.as_deref(), &StdEnv)
        .map_err(|e| format!("invalid profile: {e}"))?;

    let overrides = PathOverrides::resolve(&cli_args.paths(), &StdEnv);

    let paths = AppPaths::with_overrides(profile.clone(), &overrides)
        .map_err(|err| format!("failed to determine XDG directories: {err}"))?;

    paths
        .ensure_dirs()
        .map_err(|err| format!("failed to create directories: {err}"))?;

    // gettext's setlocale and env LANGUAGE are not thread-safe, so this runs
    // before logging, WorkspaceStore, GTK, Tokio, or the tray service spawn
    // threads. A language change needs a restart. This read is deliberately
    // side-effect-free: a second launch that hands off to the running instance
    // must not migrate or rewrite the settings file.
    let language_result = v2ray_rs_core::persistence::load_settings_language(&paths);
    let language = match &language_result {
        Ok(language) => *language,
        Err(_) => AppSettings::default().language,
    };
    crate::i18n::init_process_locale(language);

    crate::logging::init_logging(&paths);
    crate::logging::install_panic_hook();
    log::info!(
        "v2ray-rs {} starting, profile '{}'",
        env!("CARGO_PKG_VERSION"),
        profile.qualifier()
    );
    if let Err(err) = &language_result {
        log::warn!("load settings language during startup: {err}");
    }

    let app_id = profile.app_id();
    // Default profile paths can rely on GApplication's session-bus uniqueness:
    // a second launch activates the primary window and exits 0. Probe via a
    // separate Application only when the D-Bus name already has an owner so
    // `register()` never fires `startup` on the main Application before
    // `RelmApp::run()` attaches its handler. Directory overrides need the
    // per-profile lock instead because the application ID alone does not
    // identify the directory set.
    if !overrides.has_directory_overrides() && try_activate_running_instance(&app_id) {
        return Ok(());
    }

    let _lock = InstanceLock::acquire(&paths).map_err(|e| {
        if let v2ray_rs_core::instance::InstanceError::LockHeld { pid, profile: p } = e {
            let pid_label = pid.map_or_else(|| "unknown".to_string(), |n| n.to_string());
            eprintln!(
                "Another instance is already running (PID {pid_label}), profile '{p}' is locked."
            );
            std::process::exit(75);
        }
        format!("failed to acquire instance lock: {e}")
    })?;

    if cli_args.reset_instance {
        reset_instance_preserving_lock(&paths, &profile, cli_args.i_understand)
            .map_err(|e| format!("failed to reset instance: {e}"))?;
        println!("Instance reset successfully.");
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

    let rt = tokio::runtime::Runtime::new()
        .map_err(|err| format!("failed to create tokio runtime: {err}"))?;
    let _rt_guard = rt.enter();

    let (snapshot_tx, snapshot_rx) =
        tokio::sync::watch::channel(v2ray_rs_tray::TraySnapshot::initial());
    if let Ok(mut guard) = TRAY_SNAPSHOT_TX.lock() {
        *guard = Some(snapshot_tx);
    }

    let should_install_icons =
        profile == AppProfile::Production || overrides.install_icons.unwrap_or(false);
    let runner = runner::ServiceRunner::default();
    if should_install_icons {
        let tray_runner = runner.clone();
        let notifier = v2ray_rs_tray::Notifier::new(startup_settings.notifications_enabled);
        let tray_id = tray_id(
            &profile,
            overrides.has_directory_overrides(),
            paths.runtime_dir(),
        );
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
        .flags(application_flags(overrides.has_directory_overrides()))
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
            install_icon_for_compositor(&profile_clone);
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

        let production = tray_id(&AppProfile::Production, false, run_a);
        let development = tray_id(&AppProfile::Development, false, run_a);
        let test = tray_id(&AppProfile::Test, false, run_a);
        let custom_work = tray_id(&AppProfile::Custom("work".to_string()), false, run_a);
        let custom_dev = tray_id(&AppProfile::Custom("dev".to_string()), false, run_a);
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

        let overridden_a = tray_id(&AppProfile::Production, true, run_a);
        let overridden_b = tray_id(&AppProfile::Production, true, run_b);
        assert_ne!(overridden_a, production);
        assert_ne!(overridden_a, overridden_b);
        assert_eq!(overridden_a, tray_id(&AppProfile::Production, true, run_a));
    }

    #[test]
    fn reset_republishes_holder_pid_companion() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths =
            v2ray_rs_core::persistence::AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();
        let _lock = InstanceLock::acquire(&paths).unwrap();
        let mut companion = paths.instance_lock_path().into_os_string();
        companion.push(".pid");

        reset_instance_preserving_lock(&paths, &AppProfile::Test, true).unwrap();

        let content = std::fs::read_to_string(&companion).unwrap();
        assert_eq!(content.trim(), std::process::id().to_string());
    }
}
