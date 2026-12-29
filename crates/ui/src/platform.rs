use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use clap::Parser;
use v2ray_rs_core::cli::PathOverrides;
use v2ray_rs_core::instance::{InstanceError, InstanceLock};
use v2ray_rs_core::models::AppSettings;
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::profile::{AppProfile, StdEnv};
use v2ray_rs_core::rotating_log::{DEFAULT_MAX_BYTES, RotatingFileWriter};
use v2ray_rs_process::PidFile;

use crate::cli::CliArgs;

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) const APP_ICON_SCALABLE_SVG: &[u8] =
    include_bytes!("../icons/hicolor/scalable/apps/com.github.v2ray-rs.svg");
#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) const APP_ICON_SYMBOLIC_SVG: &[u8] =
    include_bytes!("../icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg");

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) fn status_notifier_watcher_queries() -> [(&'static str, &'static str); 2] {
    [
        (
            "org.kde.StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        ),
        (
            "org.freedesktop.StatusNotifierWatcher",
            "org.freedesktop.StatusNotifierWatcher",
        ),
    ]
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) fn cleanup_orphaned_backend(paths: &AppPaths) -> std::io::Result<bool> {
    let pid_file = PidFile::new(paths.pid_file_path());
    pid_file.check_and_kill_orphaned()
}

/// The PID file is removed on every clean stop and crash exit, so finding one
/// at startup means the previous run ended without cleaning up.
#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) fn record_unclean_previous_run(paths: &AppPaths) -> bool {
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

pub(crate) struct EarlyContext {
    pub(crate) cli_args: CliArgs,
    pub(crate) profile: AppProfile,
    pub(crate) overrides: PathOverrides,
    pub(crate) paths: AppPaths,
    #[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
    pub(crate) app_id: String,
}

/// Runs the toolkit-free prefix shared by every frontend:
/// 1. Parse CLI arguments (printing `--help`/`--version` to stdout and exiting 0).
/// 2. Resolve profile, directory overrides, and XDG directories.
/// 3. Read language without migrating settings and initialize `LC_MESSAGES`
///    before any worker, Tokio, D-Bus, or UI threads exist.
/// 4. Initialize logging and the panic hook.
pub(crate) fn init_early_context() -> Result<EarlyContext, String> {
    let cli_args = CliArgs::try_parse().unwrap_or_else(|e: clap::error::Error| {
        let _ = e.print();
        std::process::exit(e.exit_code());
    });

    init_early_context_from_args(cli_args)
}

pub(crate) fn init_early_context_from_args(cli_args: CliArgs) -> Result<EarlyContext, String> {
    let profile = AppProfile::resolve(cli_args.profile.as_deref(), &StdEnv)
        .map_err(|e| format!("invalid profile: {e}"))?;

    let overrides = PathOverrides::resolve(&cli_args.paths(), &StdEnv);

    let paths = AppPaths::with_overrides(profile.clone(), &overrides)
        .map_err(|err| format!("failed to determine XDG directories: {err}"))?;

    paths
        .ensure_dirs()
        .map_err(|err| format!("failed to create directories: {err}"))?;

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

    #[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
    let app_id = profile.app_id();
    Ok(EarlyContext {
        cli_args,
        profile,
        overrides,
        paths,
        #[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
        app_id,
    })
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
pub(crate) enum LockOutcome {
    Acquired(InstanceLock),
    Activated,
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
const ACTIVATION_ATTEMPTS: usize = 5;
#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
const ACTIVATION_RETRY_DELAY: Duration = Duration::from_millis(200);
#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
const MAX_ACTIVATION_TOKEN_BYTES: usize = 256;

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
pub(crate) fn bounded_activation_token(raw: &str) -> Option<String> {
    let mut token = String::new();
    for ch in raw.chars().filter(|ch| !ch.is_control()) {
        if token.len() + ch.len_utf8() > MAX_ACTIVATION_TOKEN_BYTES {
            break;
        }
        token.push(ch);
    }
    (!token.is_empty()).then_some(token)
}

fn exit_lock_held(pid: Option<u32>, profile: &str) -> ! {
    let pid_label = pid.map_or_else(|| "unknown".to_string(), |n| n.to_string());
    eprintln!(
        "Another instance is already running (PID {pid_label}), profile '{profile}' is locked."
    );
    std::process::exit(75);
}

pub(crate) fn acquire_lock_or_exit(paths: &AppPaths) -> Result<InstanceLock, String> {
    InstanceLock::acquire_daemon(paths).map_err(|e| {
        if let InstanceError::LockHeld { pid, profile } = e {
            exit_lock_held(pid, &profile);
        }
        format!("failed to acquire instance lock: {e}")
    })
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) fn acquire_lock_or_activate(
    rt: &tokio::runtime::Handle,
    paths: &AppPaths,
    app_id: &str,
    activation_token: Option<&str>,
) -> Result<LockOutcome, String> {
    acquire_lock_with_activation(paths, |pid| {
        activate_running_instance(rt, app_id, pid, activation_token)
    })
}

#[cfg(feature = "gpui-ui")]
fn activate_running_instance(
    rt: &tokio::runtime::Handle,
    app_id: &str,
    holder_pid: Option<u32>,
    activation_token: Option<&str>,
) -> bool {
    dbus_activation::try_activate_running_instance(rt, app_id, holder_pid, activation_token)
}

#[cfg(all(feature = "gtk-ui", not(feature = "gpui-ui")))]
fn activate_running_instance(
    _rt: &tokio::runtime::Handle,
    app_id: &str,
    holder_pid: Option<u32>,
    activation_token: Option<&str>,
) -> bool {
    gtk_activation::try_activate_running_instance(app_id, holder_pid, activation_token)
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
fn acquire_lock_with_activation(
    paths: &AppPaths,
    mut activate: impl FnMut(Option<u32>) -> bool,
) -> Result<LockOutcome, String> {
    match InstanceLock::acquire_daemon(paths) {
        Ok(lock) => Ok(LockOutcome::Acquired(lock)),
        Err(InstanceError::LockHeld { pid, profile }) => {
            for attempt in 0..ACTIVATION_ATTEMPTS {
                if activate(pid) {
                    return Ok(LockOutcome::Activated);
                }
                if attempt + 1 < ACTIVATION_ATTEMPTS {
                    std::thread::sleep(ACTIVATION_RETRY_DELAY);
                }
            }
            exit_lock_held(pid, &profile)
        }
        Err(err) => Err(format!("failed to acquire instance lock: {err}")),
    }
}

pub(crate) fn handle_reset_if_requested(ctx: &EarlyContext) -> Result<bool, String> {
    if !ctx.cli_args.reset_instance {
        return Ok(false);
    }
    reset_instance_preserving_lock(&ctx.paths, &ctx.profile, ctx.cli_args.i_understand)
        .map_err(|e| format!("failed to reset instance: {e}"))?;
    println!("Instance reset successfully.");
    Ok(true)
}

pub(crate) fn reset_instance_preserving_lock(
    paths: &AppPaths,
    profile: &AppProfile,
    confirm: bool,
) -> Result<(), InstanceError> {
    if *profile == AppProfile::Production && !confirm {
        return Err(InstanceError::ResetProductionDenied);
    }

    let roots = [
        (ResetRootRole::Config, paths.config_dir().to_path_buf()),
        (ResetRootRole::Data, paths.data_dir().to_path_buf()),
        (ResetRootRole::Cache, paths.cache_dir().to_path_buf()),
        (ResetRootRole::Runtime, paths.runtime_dir().to_path_buf()),
        (ResetRootRole::State, paths.state_dir().to_path_buf()),
    ];
    validate_reset_roots(&roots)?;
    reject_overlapping_roots(&roots)?;

    let keep = v2ray_rs_core::instance::lock_files(paths);
    remove_dir_contents_keeping(paths.config_dir(), &keep)?;
    remove_dir_contents_keeping(paths.data_dir(), &keep)?;
    remove_dir_contents_keeping(paths.cache_dir(), &keep)?;
    remove_dir_contents_keeping(paths.runtime_dir(), &keep)?;
    remove_dir_contents_keeping(paths.state_dir(), &keep)?;

    paths.ensure_dirs()?;
    v2ray_rs_core::instance::record_lock_holder(paths)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResetRootRole {
    Config,
    Data,
    Cache,
    Runtime,
    State,
}

fn validate_reset_roots(roots: &[(ResetRootRole, PathBuf)]) -> Result<(), InstanceError> {
    for (_, path) in roots {
        validate_reset_root(path)?;
    }
    Ok(())
}

fn validate_reset_root(path: &Path) -> Result<(), InstanceError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(redirected_child_error(path)),
        Ok(meta) if !meta.file_type().is_dir() => Err(non_directory_error(path)),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn reject_overlapping_roots(roots: &[(ResetRootRole, PathBuf)]) -> Result<(), InstanceError> {
    for (role, path) in roots {
        reject_redirected_fallback_child(roots, *role, path)?;
    }

    let resolved: Vec<PathBuf> = roots
        .iter()
        .map(|(_, dir)| resolve_reset_path(dir))
        .collect();
    for (i, (child_role, child)) in roots.iter().enumerate() {
        for (j, (parent_role, parent)) in roots.iter().enumerate() {
            if i == j {
                continue;
            }
            if resolved[i] != resolved[j] && resolved[i].starts_with(&resolved[j]) {
                let allowed = is_exact_data_fallback(
                    *child_role,
                    child,
                    &resolved[i],
                    *parent_role,
                    parent,
                    &resolved[j],
                );
                if allowed {
                    continue;
                }
                return Err(overlap_error(child, parent));
            }
        }
    }
    Ok(())
}

fn reject_redirected_fallback_child(
    roots: &[(ResetRootRole, PathBuf)],
    role: ResetRootRole,
    path: &Path,
) -> Result<(), InstanceError> {
    let Some(name) = fallback_child_name(role) else {
        return Ok(());
    };
    let Some((_, data_path)) = roots
        .iter()
        .find(|(candidate, _)| *candidate == ResetRootRole::Data)
    else {
        return Ok(());
    };
    if path != data_path.join(name) {
        return Ok(());
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(redirected_child_error(path));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    if resolve_reset_path(path) != resolve_reset_path(data_path).join(name) {
        return Err(redirected_child_error(path));
    }
    Ok(())
}

fn fallback_child_name(role: ResetRootRole) -> Option<&'static str> {
    match role {
        ResetRootRole::Runtime => Some("runtime"),
        ResetRootRole::State => Some("state"),
        _ => None,
    }
}

fn is_exact_data_fallback(
    child_role: ResetRootRole,
    child_path: &Path,
    child_resolved: &Path,
    parent_role: ResetRootRole,
    parent_path: &Path,
    parent_resolved: &Path,
) -> bool {
    if parent_role != ResetRootRole::Data {
        return false;
    }
    let Some(name) = fallback_child_name(child_role) else {
        return false;
    };
    child_path == parent_path.join(name) && child_resolved == parent_resolved.join(name)
}

fn overlap_error(child: &Path, parent: &Path) -> InstanceError {
    InstanceError::from(std::io::Error::other(format!(
        "instance reset directories overlap: {} is inside {}",
        child.display(),
        parent.display()
    )))
}

fn redirected_child_error(path: &Path) -> InstanceError {
    InstanceError::from(std::io::Error::other(format!(
        "instance reset directory redirects through a symlink: {}",
        path.display()
    )))
}

fn non_directory_error(path: &Path) -> InstanceError {
    InstanceError::from(std::io::Error::other(format!(
        "instance reset path is not a directory: {}",
        path.display()
    )))
}

fn resolve_reset_path(path: &Path) -> PathBuf {
    let mut resolved = path.to_path_buf();
    let attempts = path.components().count().saturating_add(8);
    for _ in 0..attempts {
        match resolve_reset_path_once(&resolved) {
            Some(next) if next != resolved => resolved = next,
            Some(next) => return next,
            None => return resolved,
        }
    }
    resolved
}

fn resolve_reset_path_once(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        if let Ok(mut resolved) = std::fs::canonicalize(current) {
            for part in missing.iter().rev() {
                if part == std::ffi::OsStr::new("..") {
                    resolved.pop();
                } else {
                    resolved.push(part);
                }
            }
            return Some(resolved);
        }
        match current.components().next_back()? {
            Component::Normal(part) => missing.push(part.to_os_string()),
            Component::ParentDir => missing.push(OsString::from("..")),
            Component::CurDir => {}
            _ => return None,
        }
        match std::fs::symlink_metadata(current) {
            Ok(_) => return None,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        current = current.parent()?;
    }
}

fn resolve_keep_path(path: &Path) -> PathBuf {
    let Some(parent) = path.parent() else {
        return resolve_reset_path(path);
    };
    let Some(name) = path.file_name() else {
        return resolve_reset_path(path);
    };
    resolve_reset_path(parent).join(name)
}

#[cfg(test)]
pub(crate) fn remove_dir_contents_except(
    dir: &Path,
    skip: Option<&Path>,
) -> Result<(), InstanceError> {
    let keep: Vec<PathBuf> = skip.map(Path::to_path_buf).into_iter().collect();
    remove_dir_contents_keeping(dir, &keep)
}

fn remove_dir_contents_keeping(dir: &Path, keep: &[PathBuf]) -> Result<(), InstanceError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => return Err(redirected_child_error(dir)),
        Ok(meta) if !meta.file_type().is_dir() => return Err(non_directory_error(dir)),
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    }
    let dir = std::fs::canonicalize(dir)?;
    let keep: Vec<PathBuf> = keep.iter().map(|path| resolve_keep_path(path)).collect();
    remove_entries(&dir, &keep)
}

fn remove_entries(dir: &Path, keep: &[PathBuf]) -> Result<(), InstanceError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if keep.iter().any(|kept| kept == &path) {
            continue;
        }
        if file_type.is_dir() {
            if keep.iter().any(|kept| kept.starts_with(&path)) {
                remove_entries(&path, keep)?;
            } else {
                std::fs::remove_dir_all(&path)?;
            }
        } else {
            std::fs::remove_file(&path)?;
        }
    }

    Ok(())
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
pub(crate) fn tray_id(
    profile: &AppProfile,
    has_directory_overrides: bool,
    runtime_dir: &Path,
) -> String {
    let base = match profile {
        AppProfile::Production => "v2ray-rs".to_string(),
        AppProfile::Development => "v2ray-rs-development".to_string(),
        AppProfile::Test => "v2ray-rs-test".to_string(),
        AppProfile::Custom(name) => format!("v2ray-rs-custom-{name}"),
    };
    if !has_directory_overrides {
        return base;
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    runtime_dir.hash(&mut hasher);
    format!("{base}-{:016x}", hasher.finish())
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
pub(crate) fn should_install_icons(profile: &AppProfile, overrides: &PathOverrides) -> bool {
    *profile == AppProfile::Production || overrides.install_icons.unwrap_or(false)
}

/// Matches GApplication's D-Bus object path mapping: dots become `/`, hyphens
/// become `_` (e.g. `com.github.v2ray-rs` -> `/com/github/v2ray_rs`).
#[cfg(any(feature = "gpui-ui", feature = "gtk-ui", test))]
pub(crate) fn dbus_object_path_for_app_id(app_id: &str) -> String {
    let mut path = String::with_capacity(app_id.len() + 1);
    path.push('/');
    for ch in app_id.chars() {
        match ch {
            '.' => path.push('/'),
            '-' => path.push('_'),
            other => path.push(other),
        }
    }
    path
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) fn install_embedded_icons_in(profile: &AppProfile, data_dir: &Path) -> bool {
    let app_id = profile.app_id();
    let installed = write_icon_if_changed(
        data_dir,
        "scalable/apps",
        &format!("{app_id}.svg"),
        APP_ICON_SCALABLE_SVG,
    ) | write_icon_if_changed(
        data_dir,
        "symbolic/apps",
        &format!("{app_id}-symbolic.svg"),
        APP_ICON_SYMBOLIC_SVG,
    );

    if installed {
        let theme_dir = data_dir.join("icons/hicolor");
        if let Ok(mut child) = std::process::Command::new("gtk-update-icon-cache")
            .arg("-f")
            .arg("-t")
            .arg(&theme_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = std::thread::Builder::new()
                .name("reap-icon-cache".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
    installed
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) fn install_embedded_icons_for_compositor(profile: &AppProfile) -> bool {
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let Some(data_dir) = data_dir else {
        return false;
    };
    install_embedded_icons_in(profile, &data_dir)
}

#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
fn write_icon_if_changed(data_dir: &Path, subdir: &str, filename: &str, bytes: &[u8]) -> bool {
    let icon_dir = data_dir.join(format!("icons/hicolor/{subdir}"));
    let icon_path = icon_dir.join(filename);
    if let Ok(existing) = std::fs::read(&icon_path)
        && existing == bytes
    {
        return false;
    }
    if let Err(err) = std::fs::create_dir_all(&icon_dir) {
        log::debug!("create icon dir {icon_dir:?}: {err}");
        return false;
    }
    if let Err(err) = std::fs::write(&icon_path, bytes) {
        log::debug!("write icon {icon_path:?}: {err}");
        return false;
    }
    true
}

#[cfg(any(feature = "gpui-ui", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayBackend {
    Wayland,
    X11,
}

/// Validates that a graphical display environment is present and headless mode
/// was not requested, matching Linux Wayland-before-X11 selection rules without
/// silently falling back to an invisible headless launch.
#[cfg(feature = "gpui-ui")]
pub(crate) fn check_graphical_display_env() -> Result<DisplayBackend, String> {
    let headless = std::env::var("GPUI_HEADLESS").ok();
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    let x11 = std::env::var("DISPLAY").ok();
    classify_graphical_display(headless.as_deref(), wayland.as_deref(), x11.as_deref())
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn classify_graphical_display(
    gpui_headless: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> Result<DisplayBackend, String> {
    if gpui_headless.is_some_and(|v| {
        let trimmed = v.trim();
        !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
    }) {
        return Err(
            "GPUI_HEADLESS is set; refusing invisible headless launch in graphical mode"
                .to_string(),
        );
    }
    if wayland_display.is_some_and(|v| !v.trim().is_empty()) {
        return Ok(DisplayBackend::Wayland);
    }
    if x11_display.is_some_and(|v| !v.trim().is_empty()) {
        return Ok(DisplayBackend::X11);
    }
    Err(
        "no graphical display found (set WAYLAND_DISPLAY or DISPLAY before launching v2ray-rs)"
            .to_string(),
    )
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn status_notifier_host_registered_gtk() -> bool {
    use relm4::gtk::gio;
    use relm4::gtk::glib;
    use relm4::gtk::glib::prelude::ToVariant;

    let Ok(connection) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
        return false;
    };

    for (bus_name, interface) in status_notifier_watcher_queries() {
        let arguments = (interface, "IsStatusNotifierHostRegistered");
        let reply = connection.call_sync(
            Some(bus_name),
            "/StatusNotifierWatcher",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&arguments.to_variant()),
            Some(glib::VariantTy::new("(v)").expect("valid variant type")),
            gio::DBusCallFlags::NONE,
            1_000,
            None::<&gio::Cancellable>,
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

#[cfg(all(feature = "gtk-ui", not(feature = "gpui-ui")))]
mod gtk_activation {
    use relm4::gtk::gio;
    use relm4::gtk::glib;
    use relm4::gtk::glib::prelude::ToVariant;

    use super::{bounded_activation_token, dbus_object_path_for_app_id};

    const DBUS_TIMEOUT_MS: i32 = 1_000;

    pub(super) fn try_activate_running_instance(
        app_id: &str,
        holder_pid: Option<u32>,
        activation_token: Option<&str>,
    ) -> bool {
        let Some(holder_pid) = holder_pid else {
            return false;
        };
        let Ok(connection) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>)
        else {
            return false;
        };
        let Some(owner) = name_owner(&connection, app_id) else {
            return false;
        };
        let Some(owner_pid) = connection_unix_process_id(&connection, &owner) else {
            return false;
        };
        if owner_pid != holder_pid {
            return false;
        }

        let platform_data = glib::VariantDict::new(None);
        if let Some(token) = activation_token.and_then(bounded_activation_token) {
            platform_data.insert("activation-token", token.as_str());
            platform_data.insert("desktop-startup-id", token.as_str());
        }
        let parameters = (platform_data,).to_variant();
        connection
            .call_sync(
                Some(&owner),
                &dbus_object_path_for_app_id(app_id),
                "org.freedesktop.Application",
                "Activate",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                DBUS_TIMEOUT_MS,
                None::<&gio::Cancellable>,
            )
            .is_ok()
    }

    fn name_owner(connection: &gio::DBusConnection, app_id: &str) -> Option<String> {
        let reply = connection
            .call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "GetNameOwner",
                Some(&(app_id,).to_variant()),
                Some(glib::VariantTy::new("(s)").expect("valid variant type")),
                gio::DBusCallFlags::NONE,
                DBUS_TIMEOUT_MS,
                None::<&gio::Cancellable>,
            )
            .ok()?;
        let (owner,) = reply.get::<(String,)>()?;
        Some(owner)
    }

    fn connection_unix_process_id(connection: &gio::DBusConnection, owner: &str) -> Option<u32> {
        let reply = connection
            .call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "GetConnectionUnixProcessID",
                Some(&(owner,).to_variant()),
                Some(glib::VariantTy::new("(u)").expect("valid variant type")),
                gio::DBusCallFlags::NONE,
                DBUS_TIMEOUT_MS,
                None::<&gio::Cancellable>,
            )
            .ok()?;
        let (pid,) = reply.get::<(u32,)>()?;
        Some(pid)
    }
}

#[cfg(feature = "gpui-ui")]
pub(crate) mod dbus_activation {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tokio::sync::mpsc;
    use zbus::fdo::{RequestNameFlags, RequestNameReply};
    use zbus::zvariant::{OwnedValue, Value};

    use super::{bounded_activation_token, dbus_object_path_for_app_id};

    const DBUS_TIMEOUT: Duration = Duration::from_secs(1);

    /// Holds the newest activation request for the UI loop. The wake channel is
    /// bounded, so a full lane coalesces onto the pending slot instead of
    /// dropping the newest activation.
    #[derive(Clone)]
    pub(crate) struct ActivationInbox {
        pending: Arc<Mutex<Option<Option<String>>>>,
        wake: mpsc::Sender<()>,
    }

    impl ActivationInbox {
        pub(crate) fn new(wake: mpsc::Sender<()>) -> Self {
            Self {
                pending: Arc::new(Mutex::new(None)),
                wake,
            }
        }

        pub(crate) fn publish(&self, activation_token: Option<String>) {
            let token = activation_token.and_then(|token| bounded_activation_token(&token));
            *self.pending.lock().unwrap() = Some(token);
            let _ = self.wake.try_send(());
        }

        pub(crate) fn take(&self) -> Option<Option<String>> {
            self.pending.lock().unwrap().take()
        }
    }

    struct FreedesktopApplication {
        inbox: ActivationInbox,
    }

    #[zbus::interface(name = "org.freedesktop.Application")]
    impl FreedesktopApplication {
        fn activate(&self, platform_data: HashMap<String, OwnedValue>) {
            let token = platform_data
                .get("activation-token")
                .or_else(|| platform_data.get("desktop-startup-id"))
                .and_then(|v| <&str>::try_from(v).ok())
                .map(str::to_owned);
            self.inbox.publish(token);
        }

        fn open(&self, _uris: Vec<String>, platform_data: HashMap<String, OwnedValue>) {
            self.activate(platform_data);
        }

        fn activate_action(
            &self,
            _action_name: String,
            _parameter: Vec<OwnedValue>,
            platform_data: HashMap<String, OwnedValue>,
        ) {
            self.activate(platform_data);
        }
    }

    /// Holds the profile's `org.freedesktop.Application` bus registration for
    /// the lifetime of the primary instance. Dropping or calling `shutdown()`
    /// releases the bus name cleanly.
    pub(crate) struct PrimaryActivationService {
        connection: zbus::Connection,
        bus_name: String,
    }

    impl PrimaryActivationService {
        pub(crate) async fn register(app_id: &str, inbox: ActivationInbox) -> Result<Self, String> {
            let object_path = dbus_object_path_for_app_id(app_id);
            let register = async {
                let connection = zbus::Connection::session()
                    .await
                    .map_err(|e| format!("connect session D-Bus: {e}"))?;
                connection
                    .object_server()
                    .at(object_path.as_str(), FreedesktopApplication { inbox })
                    .await
                    .map_err(|e| format!("register activation object {object_path}: {e}"))?;
                let reply = connection
                    .request_name_with_flags(app_id, RequestNameFlags::DoNotQueue.into())
                    .await
                    .map_err(|e| format!("acquire bus name {app_id}: {e}"))?;
                if reply != RequestNameReply::PrimaryOwner {
                    return Err(format!("bus name {app_id} is already owned ({reply})"));
                }
                Ok::<_, String>(Self {
                    connection,
                    bus_name: app_id.to_string(),
                })
            };
            tokio::time::timeout(DBUS_TIMEOUT, register)
                .await
                .map_err(|_| format!("timed out registering session D-Bus name {app_id}"))?
        }

        pub(crate) async fn shutdown(self) {
            let _ = tokio::time::timeout(DBUS_TIMEOUT, self.connection.release_name(self.bus_name))
                .await;
            drop(self.connection);
        }
    }

    /// Bounded probe for an already-running primary instance on the session bus.
    /// Compatible with both GApplication (GTK) and `PrimaryActivationService` (GPUI).
    pub(crate) async fn try_activate_running_instance_async(
        app_id: &str,
        holder_pid: Option<u32>,
        activation_token: Option<&str>,
    ) -> bool {
        let probe = async {
            let holder_pid = holder_pid?;
            let connection = zbus::Connection::session().await.ok()?;
            let dbus = zbus::fdo::DBusProxy::new(&connection).await.ok()?;
            let name = zbus::names::BusName::try_from(app_id).ok()?;
            let owner = dbus.get_name_owner(name).await.ok()?;
            let owner_pid = dbus
                .get_connection_unix_process_id(zbus::names::BusName::from(&owner))
                .await
                .ok()?;
            if owner_pid != holder_pid {
                return None;
            }

            let object_path = dbus_object_path_for_app_id(app_id);
            let mut platform_data: HashMap<&str, Value<'_>> = HashMap::new();
            let token = activation_token.and_then(bounded_activation_token);
            if let Some(token) = token.as_deref() {
                platform_data.insert("activation-token", Value::from(token));
                platform_data.insert("desktop-startup-id", Value::from(token));
            }
            connection
                .call_method(
                    Some(owner.as_str()),
                    object_path.as_str(),
                    Some("org.freedesktop.Application"),
                    "Activate",
                    &(platform_data,),
                )
                .await
                .ok()?;
            Some(true)
        };
        matches!(
            tokio::time::timeout(DBUS_TIMEOUT, probe).await,
            Ok(Some(true))
        )
    }

    pub(crate) fn try_activate_running_instance(
        runtime: &tokio::runtime::Handle,
        app_id: &str,
        holder_pid: Option<u32>,
        activation_token: Option<&str>,
    ) -> bool {
        runtime.block_on(try_activate_running_instance_async(
            app_id,
            holder_pid,
            activation_token,
        ))
    }

    pub(crate) async fn status_notifier_host_registered_async() -> bool {
        let query = async {
            let connection = zbus::Connection::session().await.ok()?;
            for (bus_name, interface) in super::status_notifier_watcher_queries() {
                let reply = connection
                    .call_method(
                        Some(bus_name),
                        "/StatusNotifierWatcher",
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &(interface, "IsStatusNotifierHostRegistered"),
                    )
                    .await;
                if let Ok(message) = reply
                    && let Ok(val) = message.body().deserialize::<OwnedValue>()
                    && let Ok(registered) = bool::try_from(&val)
                {
                    return Some(registered);
                }
            }
            Some(false)
        };
        matches!(
            tokio::time::timeout(DBUS_TIMEOUT, query).await,
            Ok(Some(true))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbus_object_path_matches_gapplication_convention() {
        assert_eq!(
            dbus_object_path_for_app_id("com.github.v2ray-rs"),
            "/com/github/v2ray_rs"
        );
        assert_eq!(
            dbus_object_path_for_app_id("com.github.v2ray-rs.dev"),
            "/com/github/v2ray_rs/dev"
        );
        assert_eq!(
            dbus_object_path_for_app_id("com.github.v2ray-rs.custom-work"),
            "/com/github/v2ray_rs/custom_work"
        );
    }

    #[test]
    fn graphical_display_rejects_headless_and_missing_displays() {
        assert!(classify_graphical_display(Some("1"), Some("wayland-1"), Some(":0")).is_err());
        assert!(classify_graphical_display(None, None, None).is_err());
        assert!(classify_graphical_display(None, Some("   "), Some("")).is_err());
        assert_eq!(
            classify_graphical_display(Some("0"), Some("wayland-1"), Some(":0")).unwrap(),
            DisplayBackend::Wayland
        );
        assert_eq!(
            classify_graphical_display(None, None, Some(":99")).unwrap(),
            DisplayBackend::X11
        );
    }

    #[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
    #[test]
    fn embedded_icons_install_for_profile_and_idempotently_skip_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        for profile in [
            AppProfile::Development,
            AppProfile::Custom("work".to_string()),
        ] {
            assert!(install_embedded_icons_in(&profile, tmp.path()));
            let app_id = profile.app_id();
            let scalable = tmp
                .path()
                .join(format!("icons/hicolor/scalable/apps/{app_id}.svg"));
            let symbolic = tmp
                .path()
                .join(format!("icons/hicolor/symbolic/apps/{app_id}-symbolic.svg"));
            assert_eq!(std::fs::read(&scalable).unwrap(), APP_ICON_SCALABLE_SVG);
            assert_eq!(std::fs::read(&symbolic).unwrap(), APP_ICON_SYMBOLIC_SVG);
            assert!(!install_embedded_icons_in(&profile, tmp.path()));
        }
    }

    #[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
    #[test]
    fn status_notifier_watcher_queries_match_bus_name_and_interface() {
        assert_eq!(
            status_notifier_watcher_queries(),
            [
                (
                    "org.kde.StatusNotifierWatcher",
                    "org.kde.StatusNotifierWatcher",
                ),
                (
                    "org.freedesktop.StatusNotifierWatcher",
                    "org.freedesktop.StatusNotifierWatcher",
                ),
            ]
        );
    }

    #[test]
    fn icon_installation_honors_profile_opt_in_policy() {
        let mut overrides = PathOverrides::default();
        assert!(should_install_icons(&AppProfile::Production, &overrides));
        assert!(!should_install_icons(&AppProfile::Development, &overrides));
        assert!(!should_install_icons(&AppProfile::Test, &overrides));
        overrides.install_icons = Some(true);
        assert!(should_install_icons(&AppProfile::Development, &overrides));
        overrides.install_icons = Some(false);
        assert!(should_install_icons(&AppProfile::Production, &overrides));
        assert!(!should_install_icons(&AppProfile::Development, &overrides));
    }

    #[test]
    fn reset_keeps_lock_below_a_nested_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lock = root.join("nested").join("instance.lock");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"").unwrap();
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("file"), b"x").unwrap();

        remove_dir_contents_except(root, Some(&lock)).unwrap();

        assert!(lock.exists(), "nested lock must survive reset");
        assert!(!other.exists(), "sibling directory must be removed");
    }

    #[test]
    fn reset_keeps_lock_and_ancestors_with_fallback_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let data = root.join("data");
        let runtime = data.join("runtime");
        let state = data.join("state");
        let config = root.join("config");
        let cache = root.join("cache");
        let paths = AppPaths::with_overrides(
            AppProfile::Test,
            &PathOverrides {
                config_dir: Some(config.clone()),
                data_dir: Some(data.clone()),
                cache_dir: Some(cache.clone()),
                runtime_dir: Some(runtime.clone()),
                state_dir: Some(state.clone()),
                install_icons: None,
            },
        )
        .unwrap();
        paths.ensure_dirs().unwrap();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();

        let data_file = data.join("custom_nodes.json");
        std::fs::write(&data_file, b"{}").unwrap();
        let runtime_file = runtime.join("generated").join("xray.json");
        std::fs::create_dir_all(runtime_file.parent().unwrap()).unwrap();
        std::fs::write(&runtime_file, b"{}").unwrap();
        let state_file = state.join("latency_snapshot.json");
        std::fs::write(&state_file, b"{}").unwrap();
        let cache_file = cache.join("marker");
        std::fs::write(&cache_file, b"x").unwrap();

        reset_instance_preserving_lock(&paths, &AppProfile::Test, false).unwrap();

        assert!(
            paths.instance_lock_path().exists(),
            "lock must survive fallback reset"
        );
        assert!(
            runtime.is_dir(),
            "lock ancestor must survive fallback reset"
        );
        for removed in [data_file, runtime_file, state_file, cache_file] {
            assert!(
                !removed.exists(),
                "{} must be removed by reset",
                removed.display()
            );
        }
        assert!(state.is_dir());
        assert!(config.is_dir());
    }

    #[test]
    fn reset_rejects_alias_and_arbitrary_nesting() {
        fn roots(
            config: PathBuf,
            data: PathBuf,
            cache: PathBuf,
            runtime: PathBuf,
            state: PathBuf,
        ) -> [(ResetRootRole, PathBuf); 5] {
            [
                (ResetRootRole::Config, config),
                (ResetRootRole::Data, data),
                (ResetRootRole::Cache, cache),
                (ResetRootRole::Runtime, runtime),
                (ResetRootRole::State, state),
            ]
        }

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();

        let arbitrary = roots(
            root.join("config"),
            data.clone(),
            root.join("cache"),
            data.join("run"),
            data.join("state"),
        );
        let err = reject_overlapping_roots(&arbitrary)
            .expect_err("arbitrary nesting under data must be rejected");
        assert!(
            err.to_string()
                .contains("instance reset directories overlap:")
        );

        let nested_cache = roots(
            root.join("config"),
            data.clone(),
            data.join("cache"),
            data.join("runtime"),
            data.join("state"),
        );
        assert!(
            reject_overlapping_roots(&nested_cache).is_err(),
            "cache nested under data must be rejected"
        );

        let nested_config = roots(
            data.join("config"),
            data.clone(),
            root.join("cache"),
            data.join("runtime"),
            data.join("state"),
        );
        assert!(
            reject_overlapping_roots(&nested_config).is_err(),
            "config nested under data must be rejected"
        );

        let wrong_role = roots(
            root.join("config"),
            data.clone(),
            root.join("cache"),
            data.join("state"),
            data.join("runtime"),
        );
        assert!(
            reject_overlapping_roots(&wrong_role).is_err(),
            "fallback paths must match their roles"
        );

        let real = root.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, root.join("alias")).unwrap();
        let alias_roots = roots(
            root.join("config"),
            real,
            root.join("cache"),
            root.join("alias").join("runtime"),
            data.join("state"),
        );
        let err = reject_overlapping_roots(&alias_roots)
            .expect_err("nested roots through an alias must be rejected");
        assert!(
            err.to_string()
                .contains("instance reset directories overlap:")
        );
    }

    #[test]
    fn reset_rejects_a_redirected_symlink_fallback_child() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let data = root.join("data");
        let runtime = data.join("runtime");
        std::fs::create_dir_all(&data).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("marker");
        std::fs::write(&outside_file, b"keep").unwrap();
        let data_sentinel = data.join("custom_nodes.json");
        std::fs::write(&data_sentinel, b"{}").unwrap();
        std::os::unix::fs::symlink(&outside, &runtime).unwrap();

        let paths = AppPaths::with_overrides(
            AppProfile::Test,
            &PathOverrides {
                config_dir: Some(root.join("config")),
                data_dir: Some(data.clone()),
                cache_dir: Some(root.join("cache")),
                runtime_dir: Some(runtime.clone()),
                state_dir: Some(data.join("state")),
                install_icons: None,
            },
        )
        .unwrap();

        let err = reset_instance_preserving_lock(&paths, &AppProfile::Test, false)
            .expect_err("redirected symlink fallback must be rejected");
        assert!(err.to_string().contains("redirects through a symlink"));
        assert!(outside_file.exists(), "symlink target must stay untouched");
        assert!(
            data_sentinel.exists(),
            "nothing may be deleted before validation"
        );
        assert!(
            std::fs::symlink_metadata(&runtime)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn reset_rejects_a_late_symlink_before_removing_earlier_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let config = root.join("config");
        let data = root.join("data");
        let cache = root.join("cache");
        let state = root.join("state");
        let outside = root.join("outside");
        for dir in [&config, &data, &cache, &state, &outside] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let sentinels = [
            config.join("settings.toml"),
            data.join("custom_nodes.json"),
            cache.join("marker"),
            state.join("latency_snapshot.json"),
        ];
        for sentinel in &sentinels {
            std::fs::write(sentinel, b"keep").unwrap();
        }
        let runtime = root.join("runtime");
        std::os::unix::fs::symlink(&outside, &runtime).unwrap();

        let paths = AppPaths::with_overrides(
            AppProfile::Test,
            &PathOverrides {
                config_dir: Some(config),
                data_dir: Some(data),
                cache_dir: Some(cache),
                runtime_dir: Some(runtime.clone()),
                state_dir: Some(state),
                install_icons: None,
            },
        )
        .unwrap();

        let err = reset_instance_preserving_lock(&paths, &AppProfile::Test, false)
            .expect_err("late symlink root must be rejected");
        assert!(err.to_string().contains("redirects through a symlink"));
        for sentinel in &sentinels {
            assert_eq!(
                std::fs::read(sentinel).unwrap(),
                b"keep",
                "{} must stay untouched",
                sentinel.display()
            );
        }
        assert!(
            std::fs::symlink_metadata(&runtime)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn reset_rejects_a_late_non_directory_before_removing_earlier_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let config = root.join("config");
        let data = root.join("data");
        let cache = root.join("cache");
        let runtime = root.join("runtime");
        for dir in [&config, &data, &cache, &runtime] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let sentinels = [
            config.join("settings.toml"),
            data.join("custom_nodes.json"),
            cache.join("marker"),
            runtime.join("generated").join("xray.json"),
        ];
        for sentinel in &sentinels {
            std::fs::create_dir_all(sentinel.parent().unwrap()).unwrap();
            std::fs::write(sentinel, b"keep").unwrap();
        }
        let state = root.join("state");

        let paths = AppPaths::with_overrides(
            AppProfile::Test,
            &PathOverrides {
                config_dir: Some(config),
                data_dir: Some(data),
                cache_dir: Some(cache),
                runtime_dir: Some(runtime),
                state_dir: Some(state.clone()),
                install_icons: None,
            },
        )
        .unwrap();
        std::fs::write(&state, b"not a directory").unwrap();

        let err = reset_instance_preserving_lock(&paths, &AppProfile::Test, false)
            .expect_err("late non-directory root must be rejected");
        assert!(err.to_string().contains("is not a directory"));
        for sentinel in &sentinels {
            assert_eq!(
                std::fs::read(sentinel).unwrap(),
                b"keep",
                "{} must stay untouched",
                sentinel.display()
            );
        }
        assert_eq!(std::fs::read(&state).unwrap(), b"not a directory");
    }

    #[test]
    fn production_reset_refuses_without_confirmation_and_keeps_files() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Production, tmp.path());
        paths.ensure_dirs().unwrap();
        let sentinel = paths.config_dir().join("settings.toml");
        std::fs::write(&sentinel, b"sentinel = true\n").unwrap();

        let err = reset_instance_preserving_lock(&paths, &AppProfile::Production, false)
            .expect_err("production reset without --i-understand must fail");
        assert!(matches!(err, InstanceError::ResetProductionDenied));
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"sentinel = true\n");
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn activation_inbox_keeps_the_latest_bounded_token_when_the_wake_lane_is_full() {
        use crate::platform::dbus_activation::ActivationInbox;

        let (wake_tx, mut wake_rx) = tokio::sync::mpsc::channel(1);
        let inbox = ActivationInbox::new(wake_tx);
        inbox.publish(Some("first".to_string()));
        inbox.publish(Some("latest\r\n\u{0}".to_string()));
        assert_eq!(wake_rx.try_recv(), Ok(()));
        assert!(
            wake_rx.try_recv().is_err(),
            "the wake lane stays bounded to one pending signal"
        );
        assert_eq!(
            inbox.take().expect("activation stays pending"),
            Some("latest".to_string()),
            "the latest token replaces the queued one and drops controls"
        );
        assert_eq!(inbox.take(), None);

        inbox.publish(Some("x".repeat(400)));
        assert_eq!(
            inbox.take().flatten().expect("pending bounded token").len(),
            256
        );
    }

    #[test]
    fn lock_contention_activates_the_running_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder_paths = paths.clone();
        let holder = std::thread::spawn(move || {
            let _lock = InstanceLock::acquire_daemon(&holder_paths).expect("holder acquires lock");
            ready_tx.send(()).unwrap();
            let _ = release_rx.recv();
        });
        ready_rx.recv().unwrap();

        let activations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts = std::sync::Arc::clone(&activations);
        let outcome = acquire_lock_with_activation(&paths, |_| {
            let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            attempt > 0
        })
        .unwrap();

        let _ = release_tx.send(());
        holder.join().unwrap();
        assert!(matches!(outcome, LockOutcome::Activated));
        assert_eq!(activations.load(std::sync::atomic::Ordering::SeqCst), 2);
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
    }

    #[cfg(all(feature = "gtk-ui", not(feature = "gpui-ui")))]
    #[test]
    fn gtk_activation_verifies_the_lock_holder_and_hands_off() {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Instant;

        use relm4::gtk::gio;
        use relm4::gtk::gio::prelude::*;
        use relm4::gtk::glib;

        let app_id = format!("com.github.v2ray-rs.test.gtk-{}", std::process::id());
        let activated = Arc::new(AtomicBool::new(false));
        let context = glib::MainContext::new();
        let _app = context
            .with_thread_default(|| {
                let app = gio::Application::builder().application_id(&app_id).build();
                let flag = Arc::clone(&activated);
                app.connect_activate(move |_| flag.store(true, Ordering::SeqCst));
                app.register(None::<&gio::Cancellable>)
                    .expect("register primary gtk application");
                app
            })
            .expect("acquire private main context");

        let pid = std::process::id();
        assert!(
            !super::gtk_activation::try_activate_running_instance(
                &app_id,
                Some(pid.wrapping_add(1)),
                Some("tok-wrong"),
            ),
            "a bus owner with a different pid must not receive activation"
        );
        assert!(
            !super::gtk_activation::try_activate_running_instance(&app_id, None, None),
            "activation requires the lock holder pid"
        );
        assert!(!activated.load(Ordering::SeqCst));

        let activation_id = app_id.clone();
        let handoff = std::thread::spawn(move || {
            super::gtk_activation::try_activate_running_instance(
                &activation_id,
                Some(pid),
                Some("tok-abc"),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !activated.load(Ordering::SeqCst) && Instant::now() < deadline {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            handoff.join().expect("activation thread joins"),
            "secondary hands off to the verified lock holder"
        );
        assert!(
            activated.load(Ordering::SeqCst),
            "primary receives activation"
        );
    }

    #[test]
    fn tray_id_is_unique_across_profiles_and_runtime_overrides() {
        let a = Path::new("/tmp/run-a");
        let b = Path::new("/tmp/run-b");
        assert_eq!(tray_id(&AppProfile::Production, false, a), "v2ray-rs");
        assert_eq!(
            tray_id(&AppProfile::Development, false, a),
            "v2ray-rs-development"
        );
        assert_ne!(
            tray_id(&AppProfile::Development, false, a),
            tray_id(&AppProfile::Custom("dev".to_string()), false, a)
        );
        assert_ne!(
            tray_id(&AppProfile::Production, true, a),
            tray_id(&AppProfile::Production, true, b)
        );
    }
}
