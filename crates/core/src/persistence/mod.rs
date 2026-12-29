use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use thiserror::Error;

use crate::cli::PathOverrides;
use crate::profile::{AppProfile, Env, StdEnv};

mod latency;
mod manual_nodes;
mod presets;
mod routing;
mod settings;
mod subscriptions;
mod tun_session;

pub use latency::{load_latency_snapshot, save_latency_snapshot};
pub use manual_nodes::{
    add_manual_node, get_manual_node, load_manual_nodes, load_manual_nodes_or_default,
    remove_manual_node, save_manual_nodes, update_manual_node,
};
pub use presets::{delete_preset, load_custom_presets, save_preset};
pub use routing::{load_routing_rules, save_routing_rules};
pub use settings::{
    load_settings, load_settings_language, load_settings_or_default, save_settings,
};
pub use subscriptions::{
    add_subscription, get_subscription, load_subscriptions, remove_subscription,
    save_subscriptions, update_subscription,
};
pub use tun_session::{
    SINGBOX_ROUTE_TABLE, TunEpoch, TunOwnership, TunPhase, TunSession, clear_tun_session,
    complete_tun_session, load_tun_session, load_tun_session_result, prepare_tun_session,
    record_singbox_launch, renew_completed_tun_session, retirable_tun_session, save_tun_session,
    tun_session_pending, tun_session_replaced,
};

#[derive(Error, Debug)]
pub enum PersistenceError {
    #[error("failed to determine XDG directories")]
    NoDirs,
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TOML serialization error: {0}")]
    TomlSerialize(#[from] toml::ser::Error),
    #[error("TOML deserialization error: {0}")]
    TomlDeserialize(#[from] toml::de::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("corrupt config file, using defaults: {0}")]
    CorruptConfig(String),
    #[error("invalid settings: {0}")]
    InvalidSettings(String),
    #[error("invalid override path for {field}: {path} — must be an absolute path")]
    InvalidOverridePath { field: String, path: PathBuf },
    #[error("invalid override path for {field}: {path} — must not be the filesystem root")]
    OverridePathIsRoot { field: String, path: PathBuf },
    #[error("invalid override path for {field}: {path} — exists and is not a directory")]
    OverridePathNotDirectory { field: String, path: PathBuf },
    #[error("invalid override path for {field}: {path} — cannot be resolved")]
    OverridePathUnresolved { field: String, path: PathBuf },
    #[error(
        "override directories for {first} and {second} collide at {path} — each must be distinct"
    )]
    OverridePathCollision {
        first: String,
        second: String,
        path: PathBuf,
    },
    #[error(
        "override directories for {outer} and {inner} overlap at {path} — they must not be nested"
    )]
    OverridePathNested {
        outer: String,
        inner: String,
        path: PathBuf,
    },
    #[error("invalid daemon socket path {path}: {reason}")]
    InvalidDaemonSocket { path: PathBuf, reason: String },
}

pub const SYSTEM_CONFIG_DIR: &str = "/etc/v2ray-rs";
pub const SYSTEM_DATA_DIR: &str = "/var/lib/v2ray-rs/data";
pub const SYSTEM_STATE_DIR: &str = "/var/lib/v2ray-rs/state";
pub const SYSTEM_CACHE_DIR: &str = "/var/cache/v2ray-rs";
pub const SYSTEM_RUNTIME_DIR: &str = "/run/v2ray-rs/private";
pub const SYSTEM_SOCKET_PARENT_DIR: &str = "/run/v2ray-rs";
pub const DAEMON_SOCKET_FILE: &str = "v2ray-rsd.sock";
pub const DAEMON_LOCK_FILE: &str = "v2ray-rs.lock";
pub const UI_LOCK_FILE: &str = "v2ray-rs-ui.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeMode {
    System,
    User,
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    config_dir: PathBuf,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    runtime_dir: PathBuf,
    state_dir: PathBuf,
    daemon_socket: PathBuf,
    runtime_mode: RuntimeMode,
    profile: AppProfile,
}

impl AppPaths {
    pub fn new() -> Result<Self, PersistenceError> {
        Self::for_profile(AppProfile::Production)
    }

    pub fn new_dev() -> Result<Self, PersistenceError> {
        Self::for_profile(AppProfile::Development)
    }

    pub fn for_profile(profile: AppProfile) -> Result<Self, PersistenceError> {
        Self::for_profile_with_env(profile, &StdEnv)
    }

    pub(crate) fn for_profile_with_env(
        profile: AppProfile,
        env: &dyn Env,
    ) -> Result<Self, PersistenceError> {
        let qualifier = profile.qualifier();
        let dirs = ProjectDirs::from("com", "v2ray-rs", qualifier.as_str())
            .ok_or(PersistenceError::NoDirs)?;

        let data_dir = dirs.data_dir().to_path_buf();

        let runtime_dir = env
            .get("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty() && Path::new(v).is_absolute())
            .map(|v| PathBuf::from(v).join(qualifier.as_str()))
            .unwrap_or_else(|| data_dir.join("runtime"));

        let state_dir = env
            .get("XDG_STATE_HOME")
            .filter(|v| !v.is_empty() && Path::new(v).is_absolute())
            .map(|v| PathBuf::from(v).join(qualifier.as_str()))
            .unwrap_or_else(|| data_dir.join("state"));

        let daemon_socket = runtime_dir.join(DAEMON_SOCKET_FILE);

        Ok(Self {
            config_dir: dirs.config_dir().to_path_buf(),
            data_dir,
            cache_dir: dirs.cache_dir().to_path_buf(),
            runtime_dir,
            state_dir,
            daemon_socket,
            runtime_mode: RuntimeMode::User,
            profile,
        })
    }

    pub fn for_profile_in(profile: AppProfile, root: &Path) -> Self {
        let runtime_dir = root.join("runtime");
        let daemon_socket = runtime_dir.join(DAEMON_SOCKET_FILE);
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            runtime_dir,
            state_dir: root.join("state"),
            daemon_socket,
            runtime_mode: RuntimeMode::User,
            profile,
        }
    }

    #[deprecated(
        since = "0.6.0",
        note = "Use for_profile_in(AppProfile::Test, root) instead"
    )]
    pub fn from_paths(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        // For backward compatibility, cache/runtime/state are derived from data_dir
        let runtime_dir = data_dir.join("runtime");
        let daemon_socket = runtime_dir.join(DAEMON_SOCKET_FILE);
        Self {
            data_dir: data_dir.clone(),
            config_dir,
            cache_dir: data_dir.join("cache"),
            runtime_dir,
            state_dir: data_dir.join("state"),
            daemon_socket,
            runtime_mode: RuntimeMode::User,
            profile: AppProfile::Test,
        }
    }

    pub fn with_overrides(
        profile: AppProfile,
        overrides: &PathOverrides,
    ) -> Result<Self, PersistenceError> {
        let mut paths = Self::for_profile(profile)?;
        paths.apply_overrides(overrides)?;
        paths.validate_directory_collisions()?;
        paths.daemon_socket = paths.runtime_dir.join(DAEMON_SOCKET_FILE);
        Ok(paths)
    }

    pub fn for_system(overrides: &PathOverrides) -> Result<Self, PersistenceError> {
        let mut paths = Self {
            config_dir: PathBuf::from(SYSTEM_CONFIG_DIR),
            data_dir: PathBuf::from(SYSTEM_DATA_DIR),
            cache_dir: PathBuf::from(SYSTEM_CACHE_DIR),
            runtime_dir: PathBuf::from(SYSTEM_RUNTIME_DIR),
            state_dir: PathBuf::from(SYSTEM_STATE_DIR),
            daemon_socket: PathBuf::from(SYSTEM_SOCKET_PARENT_DIR).join(DAEMON_SOCKET_FILE),
            runtime_mode: RuntimeMode::System,
            profile: AppProfile::Production,
        };
        paths.apply_overrides(overrides)?;
        paths.validate_directory_collisions()?;
        paths.validate_system_directories()?;
        paths.validate_daemon_socket_path(&paths.daemon_socket)?;
        Ok(paths)
    }

    fn apply_overrides(&mut self, overrides: &PathOverrides) -> Result<(), PersistenceError> {
        if let Some(config_dir) = &overrides.config_dir {
            let expanded = expand_home(config_dir)?;
            validate_override_path("config_dir", &expanded)?;
            self.config_dir = expanded;
        }

        if let Some(data_dir) = &overrides.data_dir {
            let expanded = expand_home(data_dir)?;
            validate_override_path("data_dir", &expanded)?;
            self.data_dir = expanded;
        }

        if let Some(cache_dir) = &overrides.cache_dir {
            let expanded = expand_home(cache_dir)?;
            validate_override_path("cache_dir", &expanded)?;
            self.cache_dir = expanded;
        }

        if let Some(runtime_dir) = &overrides.runtime_dir {
            let expanded = expand_home(runtime_dir)?;
            validate_override_path("runtime_dir", &expanded)?;
            self.runtime_dir = expanded;
        }

        if let Some(state_dir) = &overrides.state_dir {
            let expanded = expand_home(state_dir)?;
            validate_override_path("state_dir", &expanded)?;
            self.state_dir = expanded;
        }

        Ok(())
    }

    fn directory_entries(&self) -> [(&'static str, &Path); 5] {
        [
            ("config_dir", self.config_dir.as_path()),
            ("data_dir", self.data_dir.as_path()),
            ("cache_dir", self.cache_dir.as_path()),
            ("runtime_dir", self.runtime_dir.as_path()),
            ("state_dir", self.state_dir.as_path()),
        ]
    }

    fn validate_directory_collisions(&self) -> Result<(), PersistenceError> {
        let dirs = self.directory_entries();
        for (i, (first, first_path)) in dirs.iter().enumerate() {
            for (second, second_path) in &dirs[i + 1..] {
                let same_location = first_path == second_path
                    || matches!(
                        (
                            resolve_path_alias(first_path),
                            resolve_path_alias(second_path),
                        ),
                        (Some(first_alias), Some(second_alias)) if first_alias == second_alias
                    );
                if same_location {
                    return Err(PersistenceError::OverridePathCollision {
                        first: (*first).to_string(),
                        second: (*second).to_string(),
                        path: first_path.to_path_buf(),
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_system_directories(&self) -> Result<(), PersistenceError> {
        let dirs = self.directory_entries();
        let resolved: Vec<Option<PathBuf>> = dirs
            .iter()
            .map(|(_, path)| resolve_path_alias(path))
            .collect();
        for (i, (first, first_path)) in dirs.iter().enumerate() {
            for (j, (second, second_path)) in dirs.iter().enumerate().skip(i + 1) {
                if second_path.starts_with(first_path) {
                    return Err(PersistenceError::OverridePathNested {
                        outer: (*first).to_string(),
                        inner: (*second).to_string(),
                        path: second_path.to_path_buf(),
                    });
                }
                if first_path.starts_with(second_path) {
                    return Err(PersistenceError::OverridePathNested {
                        outer: (*second).to_string(),
                        inner: (*first).to_string(),
                        path: first_path.to_path_buf(),
                    });
                }
                if let (Some(first_resolved), Some(second_resolved)) = (&resolved[i], &resolved[j])
                {
                    if second_resolved.starts_with(first_resolved)
                        && second_resolved != first_resolved
                    {
                        return Err(PersistenceError::OverridePathNested {
                            outer: (*first).to_string(),
                            inner: (*second).to_string(),
                            path: second_path.to_path_buf(),
                        });
                    }
                    if first_resolved.starts_with(second_resolved)
                        && first_resolved != second_resolved
                    {
                        return Err(PersistenceError::OverridePathNested {
                            outer: (*second).to_string(),
                            inner: (*first).to_string(),
                            path: first_path.to_path_buf(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_daemon_socket_path(&self, path: &Path) -> Result<(), PersistenceError> {
        use std::os::unix::ffi::OsStrExt;

        let invalid = |reason: &str| PersistenceError::InvalidDaemonSocket {
            path: path.to_path_buf(),
            reason: reason.to_string(),
        };

        if !path.is_absolute() {
            return Err(invalid("must be an absolute path"));
        }
        if path.as_os_str().as_bytes().contains(&0) {
            return Err(invalid("contains a NUL byte"));
        }
        if path
            .as_os_str()
            .as_bytes()
            .split(|byte| *byte == b'/')
            .any(|segment| segment == b"." || segment == b"..")
        {
            return Err(invalid("must not contain '.' or '..' components"));
        }

        path.file_name()
            .ok_or_else(|| invalid("must name a socket file"))?;
        let parent = path
            .parent()
            .ok_or_else(|| invalid("must have a parent directory"))?;

        validate_override_path("daemon_socket", parent).map_err(|err| match err {
            PersistenceError::InvalidOverridePath { .. } => invalid("must be an absolute path"),
            PersistenceError::OverridePathIsRoot { .. } => {
                invalid("parent directory must not be the filesystem root")
            }
            PersistenceError::OverridePathNotDirectory { .. } => {
                invalid("parent path exists and is not a directory")
            }
            PersistenceError::OverridePathUnresolved { .. } => {
                invalid("parent directory cannot be resolved")
            }
            other => other,
        })?;

        if self.runtime_mode == RuntimeMode::System {
            let resolved_socket = resolve_path_alias(path);
            for (field, storage) in [
                ("config_dir", self.config_dir.as_path()),
                ("data_dir", self.data_dir.as_path()),
                ("state_dir", self.state_dir.as_path()),
                ("cache_dir", self.cache_dir.as_path()),
            ] {
                let lexical_inside = path == storage || path.starts_with(storage);
                let resolved_inside = match (&resolved_socket, resolve_path_alias(storage)) {
                    (Some(socket), Some(storage)) => {
                        socket == &storage || socket.starts_with(&storage)
                    }
                    _ => false,
                };
                if lexical_inside || resolved_inside {
                    return Err(PersistenceError::InvalidDaemonSocket {
                        path: path.to_path_buf(),
                        reason: format!("must not be inside {field}"),
                    });
                }
            }
        }

        Ok(())
    }

    pub fn runtime_mode(&self) -> RuntimeMode {
        self.runtime_mode
    }

    pub fn daemon_socket_path(&self) -> &Path {
        &self.daemon_socket
    }

    pub fn set_daemon_socket(&mut self, path: PathBuf) -> Result<(), PersistenceError> {
        let path = expand_home(&path)?;
        self.validate_daemon_socket_path(&path)?;
        self.daemon_socket = path;
        Ok(())
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn runtime_dir(&self) -> &Path {
        &self.runtime_dir
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn profile(&self) -> &AppProfile {
        &self.profile
    }

    pub fn settings_path(&self) -> PathBuf {
        self.config_dir.join("settings.toml")
    }

    pub fn subscriptions_path(&self) -> PathBuf {
        self.data_dir.join("subscriptions.json")
    }

    pub fn subscription_blobs_dir(&self) -> PathBuf {
        self.data_dir.join("subscriptions")
    }

    pub fn routing_rules_path(&self) -> PathBuf {
        self.data_dir.join("routing_rules.json")
    }

    pub fn geodata_dir(&self) -> PathBuf {
        self.cache_dir.join("geodata")
    }

    pub fn geodata_index_dir(&self) -> PathBuf {
        self.cache_dir.join("geodata-index")
    }

    pub fn latency_snapshot_path(&self) -> PathBuf {
        self.state_dir.join("latency_snapshot.json")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.state_dir.join("logs")
    }

    pub fn pid_file_path(&self) -> PathBuf {
        self.runtime_dir.join("backend.pid")
    }

    pub fn generated_dir(&self) -> PathBuf {
        self.runtime_dir.join("generated")
    }

    pub fn instance_stamp_path(&self) -> PathBuf {
        self.state_dir.join("instance.json")
    }

    pub fn tun_session_path(&self) -> PathBuf {
        self.state_dir.join("tun_session.v1.json")
    }

    pub fn legacy_tun_session_path(&self) -> PathBuf {
        self.state_dir.join("tun_session.json")
    }

    pub fn instance_lock_path(&self) -> PathBuf {
        self.runtime_dir.join(DAEMON_LOCK_FILE)
    }

    pub fn ui_lock_path(&self) -> PathBuf {
        self.runtime_dir.join(UI_LOCK_FILE)
    }

    pub fn presets_dir(&self) -> PathBuf {
        self.data_dir.join("presets")
    }

    pub fn custom_nodes_path(&self) -> PathBuf {
        self.data_dir.join("custom_nodes.json")
    }

    pub fn ensure_dirs(&self) -> Result<(), PersistenceError> {
        create_dir_with_permissions(&self.config_dir)?;
        create_dir_with_permissions(&self.data_dir)?;
        create_dir_with_permissions(&self.cache_dir)?;
        create_dir_with_permissions(&self.runtime_dir)?;
        create_dir_with_permissions(&self.state_dir)?;
        create_dir_with_permissions(&self.subscription_blobs_dir())?;
        self.relocate_legacy_files();
        Ok(())
    }

    fn relocate_legacy_files(&self) {
        self.relocate_pid_file();
        self.relocate_generated_dir();
        self.relocate_geodata_dir();
        self.relocate_latency_snapshot();
    }

    fn relocate_pid_file(&self) {
        let legacy_path = self.data_dir.join("backend.pid");
        let new_path = self.pid_file_path();

        if !legacy_path.exists() || new_path.exists() {
            return;
        }

        match move_file_best_effort(&legacy_path, &new_path) {
            Ok(()) => log::info!("relocated PID file: {:?} -> {:?}", legacy_path, new_path),
            Err(e) => log::warn!(
                "failed to relocate PID file {:?} to {:?}: {}",
                legacy_path,
                new_path,
                e
            ),
        }
    }

    fn relocate_generated_dir(&self) {
        relocate_legacy_dir(
            &self.data_dir.join("generated"),
            &self.generated_dir(),
            "generated config",
        );
    }

    fn relocate_geodata_dir(&self) {
        relocate_legacy_dir(
            &self.data_dir.join("geodata"),
            &self.geodata_dir(),
            "geodata file",
        );
    }

    fn relocate_latency_snapshot(&self) {
        let legacy_path = self.data_dir.join("latency_snapshot.json");
        let new_path = self.latency_snapshot_path();

        if !legacy_path.exists() || new_path.exists() {
            return;
        }

        match move_file_best_effort(&legacy_path, &new_path) {
            Ok(()) => log::info!(
                "relocated latency snapshot: {:?} -> {:?}",
                legacy_path,
                new_path
            ),
            Err(e) => log::warn!(
                "failed to relocate latency snapshot {:?} to {:?}: {}",
                legacy_path,
                new_path,
                e
            ),
        }
    }
}

fn expand_home(path: &Path) -> Result<PathBuf, PersistenceError> {
    let path_str = path.to_str().ok_or_else(|| {
        PersistenceError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains invalid UTF-8",
        ))
    })?;

    if let Some(rest) = path_str.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
    {
        let home = directories::BaseDirs::new()
            .ok_or(PersistenceError::NoDirs)?
            .home_dir()
            .to_path_buf();

        return Ok(if rest.is_empty() {
            home
        } else {
            home.join(&rest[1..])
        });
    }

    Ok(path.to_path_buf())
}

fn validate_override_path(field: &str, path: &Path) -> Result<(), PersistenceError> {
    use std::os::unix::ffi::OsStrExt;

    if !path.is_absolute() {
        return Err(PersistenceError::InvalidOverridePath {
            field: field.to_string(),
            path: path.to_path_buf(),
        });
    }

    if path.as_os_str().as_bytes().contains(&0) {
        return Err(PersistenceError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("override path for {field} contains a NUL byte"),
        )));
    }

    let resolved = resolve_path_alias(path);
    if path.parent().is_none()
        || resolved
            .as_ref()
            .is_some_and(|resolved| resolved.parent().is_none())
    {
        return Err(PersistenceError::OverridePathIsRoot {
            field: field.to_string(),
            path: path.to_path_buf(),
        });
    }

    if resolved.is_none() {
        return Err(PersistenceError::OverridePathUnresolved {
            field: field.to_string(),
            path: path.to_path_buf(),
        });
    }

    if path.exists() && !path.is_dir() {
        return Err(PersistenceError::OverridePathNotDirectory {
            field: field.to_string(),
            path: path.to_path_buf(),
        });
    }

    Ok(())
}

pub(crate) fn create_dir_with_permissions(path: &Path) -> Result<(), PersistenceError> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)?;
    Ok(())
}

/// Migrates files out of a pre-XDG-split legacy directory. The destination is
/// created first (a cross-device rename into a missing directory otherwise
/// fails every start and the legacy copies — generated configs carry node
/// credentials — linger forever). A destination that already holds current
/// data means the migration happened; the legacy leftovers are then deleted,
/// not kept.
fn relocate_legacy_dir(legacy_dir: &Path, new_dir: &Path, what: &str) {
    match fs::symlink_metadata(legacy_dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            log::warn!(
                "skipping {what} relocation: {:?} is not a real directory",
                legacy_dir
            );
            return;
        }
        Err(_) => return,
    }

    match relocation_paths_overlap(legacy_dir, new_dir) {
        Some(false) => {}
        Some(true) => {
            log::warn!(
                "skipping {what} relocation: {:?} and {:?} overlap",
                legacy_dir,
                new_dir
            );
            return;
        }
        None => {
            log::warn!(
                "skipping {what} relocation: cannot prove {:?} and {:?} are separate",
                legacy_dir,
                new_dir
            );
            return;
        }
    }

    if let Err(e) = create_dir_with_permissions(new_dir) {
        log::warn!(
            "failed to create {:?} for {what} relocation: {}",
            new_dir,
            e
        );
        return;
    }

    match fs::read_dir(legacy_dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_symlink() {
                    log::warn!(
                        "skipping symlink during {what} relocation: {:?}",
                        entry.path()
                    );
                    continue;
                }
                let src = entry.path();
                let dst = new_dir.join(entry.file_name());
                if file_type.is_dir() {
                    relocate_legacy_dir(&src, &dst, what);
                } else if file_type.is_file() {
                    if fs::symlink_metadata(&dst).is_ok() {
                        if let Err(e) = fs::remove_file(&src) {
                            log::warn!(
                                "failed to remove superseded legacy {what} {:?}: {}",
                                src,
                                e
                            );
                        }
                        continue;
                    }
                    match move_file_best_effort(&src, &dst) {
                        Ok(()) => log::info!("relocated {what}: {:?} -> {:?}", src, dst),
                        Err(e) => log::warn!("failed to relocate {:?} to {:?}: {}", src, dst, e),
                    }
                }
            }
            let _ = fs::remove_dir(legacy_dir);
        }
        Err(e) => log::warn!("failed to read legacy {what} dir {:?}: {}", legacy_dir, e),
    }
}

fn resolve_path_alias(path: &Path) -> Option<PathBuf> {
    let mut resolved = path.to_path_buf();
    let attempts = path.components().count().saturating_add(8);
    for _ in 0..attempts {
        let next = resolve_path_alias_once(&resolved)?;
        if next == resolved {
            return Some(next);
        }
        resolved = next;
    }
    None
}

fn resolve_path_alias_once(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        if let Ok(mut resolved) = fs::canonicalize(current) {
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
            std::path::Component::Normal(part) => missing.push(part.to_os_string()),
            std::path::Component::ParentDir => missing.push(std::ffi::OsString::from("..")),
            std::path::Component::CurDir => {}
            _ => return None,
        }
        match fs::symlink_metadata(current) {
            Ok(_) => return None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        current = current.parent()?;
    }
}

fn relocation_paths_overlap(legacy_dir: &Path, new_dir: &Path) -> Option<bool> {
    if legacy_dir == new_dir || new_dir.starts_with(legacy_dir) || legacy_dir.starts_with(new_dir) {
        return Some(true);
    }

    let legacy = resolve_path_alias(legacy_dir)?;
    let new = resolve_path_alias(new_dir)?;
    if legacy == new || new.starts_with(&legacy) || legacy.starts_with(&new) {
        return Some(true);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let legacy_meta = fs::metadata(legacy_dir).ok()?;
        match fs::metadata(new_dir) {
            Ok(new_meta) => {
                Some(legacy_meta.dev() == new_meta.dev() && legacy_meta.ino() == new_meta.ino())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    }
    #[cfg(not(unix))]
    {
        Some(false)
    }
}

fn move_file_best_effort(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    if let Err(e) = fs::rename(src, dst) {
        if e.kind() == std::io::ErrorKind::CrossesDevices {
            let contents = fs::read(src)?;
            crate::fs::atomic_write(dst, &contents)?;
            fs::remove_file(src)?;
        } else {
            return Err(e);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = fs::OpenOptions::new()
            .write(true)
            .custom_flags(
                (nix::fcntl::OFlag::O_NOFOLLOW
                    | nix::fcntl::OFlag::O_NONBLOCK
                    | nix::fcntl::OFlag::O_CLOEXEC)
                    .bits(),
            )
            .open(dst)?;
        if file.metadata()?.file_type().is_file() {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

pub(super) fn read_file(path: &Path) -> Result<String, PersistenceError> {
    fs::read_to_string(path).map_err(|e| {
        PersistenceError::Io(std::io::Error::new(
            e.kind(),
            format!("{}: {e}", path.display()),
        ))
    })
}

pub(super) fn read_owner_private(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits())
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.file_type().is_file()
        || metadata.uid() != nix::unistd::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return None;
    }
    let mut contents = Vec::new();
    file.read_to_end(&mut contents).ok()?;
    Some(contents)
}

pub(super) fn write_when_changed(path: &Path, data: &[u8]) -> Result<(), PersistenceError> {
    if read_owner_private(path).is_some_and(|existing| existing == data) {
        return Ok(());
    }
    crate::fs::atomic_write(path, data).map_err(PersistenceError::Io)
}

pub(super) fn json_uuid(value: &serde_json::Value) -> Option<uuid::Uuid> {
    value
        .as_str()
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RefMigration {
    Unchanged,
    Updated,
    DropParent,
}

#[cfg(test)]
pub(super) fn test_paths() -> (tempfile::TempDir, AppPaths) {
    let tmp = tempfile::TempDir::new().unwrap();
    let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
    (tmp, paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Env;
    use std::os::unix::fs::PermissionsExt;

    struct MockEnv {
        vars: std::collections::HashMap<String, String>,
    }

    impl MockEnv {
        fn new() -> Self {
            Self {
                vars: std::collections::HashMap::new(),
            }
        }

        fn set(&mut self, key: &str, value: &str) {
            self.vars.insert(key.to_string(), value.to_string());
        }
    }

    impl Env for MockEnv {
        fn get(&self, key: &str) -> Option<String> {
            self.vars.get(key).cloned()
        }
    }

    #[test]
    fn test_ensure_dirs_creates_directories() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        assert!(paths.config_dir().exists());
        assert!(paths.data_dir().exists());
        assert!(paths.cache_dir().exists());
        assert!(paths.runtime_dir().exists());
        assert!(paths.state_dir().exists());

        let config_perms = fs::metadata(paths.config_dir()).unwrap().permissions();
        assert_eq!(config_perms.mode() & 0o777, 0o700);

        let data_perms = fs::metadata(paths.data_dir()).unwrap().permissions();
        assert_eq!(data_perms.mode() & 0o777, 0o700);

        let cache_perms = fs::metadata(paths.cache_dir()).unwrap().permissions();
        assert_eq!(cache_perms.mode() & 0o777, 0o700);

        let runtime_perms = fs::metadata(paths.runtime_dir()).unwrap().permissions();
        assert_eq!(runtime_perms.mode() & 0o777, 0o700);

        let state_perms = fs::metadata(paths.state_dir()).unwrap().permissions();
        assert_eq!(state_perms.mode() & 0o777, 0o700);

        assert!(paths.subscription_blobs_dir().exists());
        let blobs_perms = fs::metadata(paths.subscription_blobs_dir())
            .unwrap()
            .permissions();
        assert_eq!(blobs_perms.mode() & 0o777, 0o700);
    }

    #[test]
    fn test_subscription_blobs_dir_under_data_dir() {
        let (_tmp, paths) = test_paths();
        assert_eq!(
            paths.subscription_blobs_dir(),
            paths.data_dir().join("subscriptions")
        );
    }

    #[test]
    fn test_relocation_moves_legacy_generated_into_missing_dir() {
        let (_tmp, paths) = test_paths();
        let legacy = paths.data_dir().join("generated");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"{}").unwrap();
        assert!(!paths.generated_dir().exists());

        paths.ensure_dirs().unwrap();

        assert!(!legacy.exists());
        assert!(paths.generated_dir().join("xray.json").exists());
    }

    #[test]
    fn relocation_tightens_moved_file_to_0600() {
        let (_tmp, paths) = test_paths();
        let legacy = paths.data_dir().join("generated");
        create_dir_with_permissions(&legacy).unwrap();
        let src = legacy.join("xray.json");
        fs::write(&src, b"{}").unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o644)).unwrap();

        paths.ensure_dirs().unwrap();

        let dst = paths.generated_dir().join("xray.json");
        let mode = fs::metadata(&dst).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn test_relocation_removes_legacy_when_destination_populated() {
        let (_tmp, paths) = test_paths();
        let legacy = paths.data_dir().join("generated");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"old").unwrap();
        create_dir_with_permissions(&paths.generated_dir()).unwrap();
        fs::write(paths.generated_dir().join("xray.json"), b"new").unwrap();

        paths.ensure_dirs().unwrap();

        assert!(!legacy.exists());
        assert_eq!(
            fs::read(paths.generated_dir().join("xray.json")).unwrap(),
            b"new"
        );
    }

    #[test]
    fn test_for_profile_in_creates_structure() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();

        let paths = AppPaths::for_profile_in(AppProfile::Test, root);

        assert_eq!(paths.config_dir(), root.join("config"));
        assert_eq!(paths.data_dir(), root.join("data"));
        assert_eq!(paths.cache_dir(), root.join("cache"));
        assert_eq!(paths.runtime_dir(), root.join("runtime"));
        assert_eq!(paths.state_dir(), root.join("state"));
        assert_eq!(paths.profile(), &AppProfile::Test);
    }

    #[test]
    fn test_new_accessors() {
        let (_tmp, paths) = test_paths();

        assert_eq!(
            paths.pid_file_path(),
            paths.runtime_dir().join("backend.pid")
        );

        assert_eq!(paths.generated_dir(), paths.runtime_dir().join("generated"));

        assert_eq!(paths.geodata_dir(), paths.cache_dir().join("geodata"));

        assert_eq!(
            paths.geodata_index_dir(),
            paths.cache_dir().join("geodata-index")
        );

        assert_eq!(
            paths.latency_snapshot_path(),
            paths.state_dir().join("latency_snapshot.json")
        );

        assert_eq!(
            paths.instance_stamp_path(),
            paths.state_dir().join("instance.json")
        );

        assert_eq!(
            paths.instance_lock_path(),
            paths.runtime_dir().join("v2ray-rs.lock")
        );
        assert_eq!(paths.ui_lock_path(), paths.runtime_dir().join(UI_LOCK_FILE));
    }

    #[test]
    fn test_runtime_dir_fallback() {
        let env = MockEnv::new();

        let paths = AppPaths::for_profile_with_env(AppProfile::Production, &env).unwrap();
        assert_eq!(paths.runtime_dir(), paths.data_dir().join("runtime"));
    }

    #[test]
    fn test_state_dir_fallback() {
        let env = MockEnv::new();

        let paths = AppPaths::for_profile_with_env(AppProfile::Production, &env).unwrap();
        assert_eq!(paths.state_dir(), paths.data_dir().join("state"));
    }

    #[test]
    fn test_runtime_dir_present() {
        let mut env = MockEnv::new();
        env.set("XDG_RUNTIME_DIR", "/tmp/xdg-runtime");

        let paths = AppPaths::for_profile_with_env(AppProfile::Production, &env).unwrap();
        assert_eq!(
            paths.runtime_dir(),
            PathBuf::from("/tmp/xdg-runtime").join(AppProfile::Production.qualifier())
        );
    }

    #[test]
    fn test_state_dir_present() {
        let mut env = MockEnv::new();
        env.set("XDG_STATE_HOME", "/tmp/xdg-state");

        let paths = AppPaths::for_profile_with_env(AppProfile::Production, &env).unwrap();
        assert_eq!(
            paths.state_dir(),
            PathBuf::from("/tmp/xdg-state").join(AppProfile::Production.qualifier())
        );
    }

    #[test]
    fn apppaths_logs_dir_per_profile() {
        let mut env = MockEnv::new();
        env.set("XDG_STATE_HOME", "/tmp/xdg-state");

        let production = AppPaths::for_profile_with_env(AppProfile::Production, &env).unwrap();
        assert_eq!(
            production.logs_dir(),
            PathBuf::from("/tmp/xdg-state")
                .join(AppProfile::Production.qualifier())
                .join("logs")
        );

        let development = AppPaths::for_profile_with_env(AppProfile::Development, &env).unwrap();
        assert_eq!(
            development.logs_dir(),
            PathBuf::from("/tmp/xdg-state")
                .join(AppProfile::Development.qualifier())
                .join("logs")
        );

        let (_tmp, test) = test_paths();
        assert_eq!(test.logs_dir(), test.state_dir().join("logs"));
        assert_eq!(AppProfile::Test.qualifier(), "v2ray-rs-test");
    }

    #[test]
    fn test_geodata_dir_uses_cache_dir() {
        let (_tmp, paths) = test_paths();

        let expected = paths.cache_dir().join("geodata");
        assert_eq!(paths.geodata_dir(), expected);
        assert!(!expected.starts_with(paths.data_dir()));
    }

    #[test]
    fn test_latency_snapshot_path_uses_state_dir() {
        let (_tmp, paths) = test_paths();

        let expected = paths.state_dir().join("latency_snapshot.json");
        assert_eq!(paths.latency_snapshot_path(), expected);
        assert!(!expected.starts_with(paths.data_dir()));
    }

    #[test]
    fn test_new_and_new_dev_delegation() {
        let prod = AppPaths::new();
        assert!(prod.is_ok());
        assert_eq!(prod.unwrap().profile(), &AppProfile::Production);

        let dev = AppPaths::new_dev();
        assert!(dev.is_ok());
        assert_eq!(dev.unwrap().profile(), &AppProfile::Development);
    }

    #[test]
    fn test_with_overrides_applies_all() {
        let overrides = PathOverrides {
            config_dir: Some(PathBuf::from("/custom/config")),
            data_dir: Some(PathBuf::from("/custom/data")),
            cache_dir: Some(PathBuf::from("/custom/cache")),
            runtime_dir: Some(PathBuf::from("/custom/runtime")),
            state_dir: Some(PathBuf::from("/custom/state")),
            install_icons: Some(true),
        };

        let paths = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap();

        assert_eq!(paths.config_dir(), PathBuf::from("/custom/config"));
        assert_eq!(paths.data_dir(), PathBuf::from("/custom/data"));
        assert_eq!(paths.cache_dir(), PathBuf::from("/custom/cache"));
        assert_eq!(paths.runtime_dir(), PathBuf::from("/custom/runtime"));
        assert_eq!(paths.state_dir(), PathBuf::from("/custom/state"));
        assert_eq!(paths.profile(), &AppProfile::Test);
    }

    #[test]
    fn test_with_overrides_partial() {
        let overrides = PathOverrides {
            config_dir: Some(PathBuf::from("/custom/config")),
            data_dir: None,
            cache_dir: None,
            runtime_dir: None,
            state_dir: None,
            install_icons: None,
        };

        let base_paths = AppPaths::for_profile(AppProfile::Test).unwrap();
        let paths = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap();

        assert_eq!(paths.config_dir(), PathBuf::from("/custom/config"));
        assert_eq!(paths.data_dir(), base_paths.data_dir());
        assert_eq!(paths.cache_dir(), base_paths.cache_dir());
        assert_eq!(paths.runtime_dir(), base_paths.runtime_dir());
        assert_eq!(paths.state_dir(), base_paths.state_dir());
    }

    #[test]
    fn test_with_overrides_invalid_relative_path() {
        let overrides = PathOverrides {
            config_dir: Some(PathBuf::from("relative/path")),
            data_dir: None,
            cache_dir: None,
            runtime_dir: None,
            state_dir: None,
            install_icons: None,
        };

        let result = AppPaths::with_overrides(AppProfile::Test, &overrides);

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, PersistenceError::InvalidOverridePath { .. }));
    }

    #[test]
    fn with_overrides_rejects_colliding_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("same");
        let overrides = PathOverrides {
            config_dir: None,
            data_dir: Some(dir.clone()),
            cache_dir: None,
            runtime_dir: Some(dir.clone()),
            state_dir: None,
            install_icons: None,
        };

        let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
        assert!(matches!(
            &err,
            PersistenceError::OverridePathCollision { first, second, path }
                if first == "data_dir" && second == "runtime_dir" && path == &dir
        ));
    }

    #[test]
    fn with_overrides_rejects_root_aliases() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root_link = tmp.path().join("root");
        std::os::unix::fs::symlink("/", &root_link).unwrap();
        let missing_alias = PathBuf::from(format!(
            "/v2ray-rs-missing-root-alias-{}/../..",
            std::process::id()
        ));

        for alias in [PathBuf::from("/.."), root_link, missing_alias] {
            let overrides = PathOverrides {
                config_dir: Some(alias),
                data_dir: None,
                cache_dir: None,
                runtime_dir: None,
                state_dir: None,
                install_icons: None,
            };
            let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
            assert!(matches!(err, PersistenceError::OverridePathIsRoot { .. }));
        }
    }

    #[test]
    fn with_overrides_rejects_root_alias_through_missing_parent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root_link = tmp.path().join("root");
        std::os::unix::fs::symlink("/", &root_link).unwrap();
        let alias = tmp.path().join("missing").join("..").join("root");
        let overrides = PathOverrides {
            config_dir: Some(alias),
            data_dir: None,
            cache_dir: None,
            runtime_dir: None,
            state_dir: None,
            install_icons: None,
        };

        let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
        assert!(matches!(err, PersistenceError::OverridePathIsRoot { .. }));
    }

    #[test]
    fn with_overrides_rejects_target_alias_through_missing_parent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        create_dir_with_permissions(&data).unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();
        let alias_path = tmp.path().join("missing").join("..").join("alias");
        let overrides = PathOverrides {
            config_dir: None,
            data_dir: Some(data),
            cache_dir: None,
            runtime_dir: Some(alias_path),
            state_dir: None,
            install_icons: None,
        };

        let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
        assert!(matches!(
            err,
            PersistenceError::OverridePathCollision { first, second, .. }
                if first == "data_dir" && second == "runtime_dir"
        ));
    }

    #[test]
    fn with_overrides_rejects_dangling_alias() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dangling = tmp.path().join("dangling");
        std::os::unix::fs::symlink(tmp.path().join("missing-target"), &dangling).unwrap();

        for alias in [
            dangling,
            tmp.path().join("missing").join("..").join("dangling"),
        ] {
            let overrides = PathOverrides {
                config_dir: Some(alias),
                data_dir: None,
                cache_dir: None,
                runtime_dir: None,
                state_dir: None,
                install_icons: None,
            };
            let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
            assert!(matches!(
                err,
                PersistenceError::OverridePathUnresolved { field, .. } if field == "config_dir"
            ));
        }
    }

    #[test]
    fn with_overrides_rejects_same_location_aliases() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        create_dir_with_permissions(&data).unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();

        for runtime_dir in [alias.clone(), alias.join("nested").join("..")] {
            let overrides = PathOverrides {
                config_dir: None,
                data_dir: Some(data.clone()),
                cache_dir: None,
                runtime_dir: Some(runtime_dir),
                state_dir: None,
                install_icons: None,
            };
            let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
            assert!(matches!(
                &err,
                PersistenceError::OverridePathCollision { first, second, .. }
                    if first == "data_dir" && second == "runtime_dir"
            ));
        }
    }

    #[test]
    fn with_overrides_allows_nested_state_and_runtime_dirs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let data = root.join("data");
        let overrides = PathOverrides {
            config_dir: Some(root.join("config")),
            data_dir: Some(data.clone()),
            cache_dir: Some(root.join("cache")),
            runtime_dir: Some(data.join("runtime")),
            state_dir: Some(data.join("state")),
            install_icons: None,
        };

        let paths = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap();

        assert_eq!(paths.runtime_dir(), data.join("runtime"));
        assert_eq!(paths.state_dir(), data.join("state"));
    }

    #[test]
    fn with_overrides_rejects_root_and_file_targets() {
        let overrides = PathOverrides {
            config_dir: Some(PathBuf::from("/")),
            data_dir: None,
            cache_dir: None,
            runtime_dir: None,
            state_dir: None,
            install_icons: None,
        };
        let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
        assert!(matches!(err, PersistenceError::OverridePathIsRoot { .. }));

        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("regular");
        fs::write(&file, b"x").unwrap();
        let overrides = PathOverrides {
            config_dir: None,
            data_dir: Some(file),
            cache_dir: None,
            runtime_dir: None,
            state_dir: None,
            install_icons: None,
        };
        let err = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap_err();
        assert!(matches!(
            err,
            PersistenceError::OverridePathNotDirectory { .. }
        ));
    }

    #[test]
    fn relocate_legacy_dir_keeps_files_when_paths_alias() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("gen");
        create_dir_with_permissions(&dir).unwrap();
        fs::write(dir.join("xray.json"), b"{}").unwrap();

        relocate_legacy_dir(&dir, &dir, "generated config");

        assert!(dir.join("xray.json").exists());
    }

    #[test]
    fn relocate_legacy_dir_skips_overlapping_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join("gen");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"{}").unwrap();
        let new_dir = legacy.join("sub").join("gen");

        relocate_legacy_dir(&legacy, &new_dir, "generated config");

        assert!(legacy.join("xray.json").exists());
    }

    #[test]
    fn relocate_legacy_dir_skips_destination_through_inner_symlink() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join("gen");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"{}").unwrap();
        let live = tmp.path().join("live");
        create_dir_with_permissions(&live).unwrap();
        fs::write(live.join("current.json"), b"live").unwrap();
        let link = legacy.join("link");
        std::os::unix::fs::symlink(&live, &link).unwrap();

        relocate_legacy_dir(&legacy, &link, "generated config");

        assert!(legacy.join("xray.json").exists());
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(fs::read(live.join("current.json")).unwrap(), b"live");
    }

    #[test]
    fn relocate_legacy_dir_skips_symlink_alias() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join("gen");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"{}").unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&legacy, &alias).unwrap();

        relocate_legacy_dir(&legacy, &alias, "generated config");

        assert!(legacy.join("xray.json").exists());
        assert!(alias.symlink_metadata().unwrap().file_type().is_symlink());
    }

    #[test]
    fn relocate_legacy_dir_skips_nested_symlink_alias() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join("gen");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"{}").unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&legacy, &alias).unwrap();
        let new_dir = alias.join("sub").join("gen");

        relocate_legacy_dir(&legacy, &new_dir, "generated config");

        assert!(legacy.join("xray.json").exists());
        assert!(!legacy.join("sub").exists());
    }

    #[test]
    fn relocate_legacy_dir_skips_nested_alias_through_missing_parent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join("gen");
        create_dir_with_permissions(&legacy).unwrap();
        fs::write(legacy.join("xray.json"), b"{}").unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&legacy, &alias).unwrap();
        let new_dir = tmp
            .path()
            .join("missing")
            .join("..")
            .join("alias")
            .join("sub")
            .join("gen");

        relocate_legacy_dir(&legacy, &new_dir, "generated config");

        assert!(legacy.join("xray.json").exists());
        assert!(!legacy.join("sub").exists());
    }

    #[test]
    fn test_with_overrides_no_overrides() {
        let overrides = PathOverrides::default();

        let base_paths = AppPaths::for_profile(AppProfile::Test).unwrap();
        let paths = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap();

        assert_eq!(paths.config_dir(), base_paths.config_dir());
        assert_eq!(paths.data_dir(), base_paths.data_dir());
        assert_eq!(paths.cache_dir(), base_paths.cache_dir());
        assert_eq!(paths.runtime_dir(), base_paths.runtime_dir());
        assert_eq!(paths.state_dir(), base_paths.state_dir());
    }

    #[test]
    fn test_expand_home_with_tilde() {
        let home = directories::BaseDirs::new()
            .expect("failed to get home dir")
            .home_dir()
            .to_path_buf();

        let expanded = expand_home(&PathBuf::from("~")).unwrap();
        assert_eq!(expanded, home);

        let expanded = expand_home(&PathBuf::from("~/Documents")).unwrap();
        assert_eq!(expanded, home.join("Documents"));

        let expanded = expand_home(&PathBuf::from("~/some/nested/path")).unwrap();
        assert_eq!(expanded, home.join("some/nested/path"));
    }

    #[test]
    fn test_expand_home_without_tilde() {
        let path = PathBuf::from("/absolute/path");
        let expanded = expand_home(&path).unwrap();
        assert_eq!(expanded, path);

        let path = PathBuf::from("/another/absolute");
        let expanded = expand_home(&path).unwrap();
        assert_eq!(expanded, path);
    }

    #[test]
    fn test_expand_home_tilde_in_middle() {
        let path = PathBuf::from("/path/to/~something");
        let expanded = expand_home(&path).unwrap();
        assert_eq!(expanded, path);
    }

    #[test]
    fn test_validate_absolute_path_valid() {
        let result = validate_override_path("config_dir", Path::new("/absolute/path"));
        assert!(result.is_ok());

        let result = validate_override_path("data_dir", Path::new("/another/path"));
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_absolute_path_invalid() {
        let result = validate_override_path("config_dir", Path::new("relative/path"));
        assert!(result.is_err());

        let result = validate_override_path("data_dir", Path::new("./another/relative"));
        assert!(result.is_err());

        let result = validate_override_path("cache_dir", Path::new("../parent"));
        assert!(result.is_err());
    }

    #[test]
    fn production_development_test_have_disjoint_qualifiers() {
        let prod = AppProfile::Production;
        let dev = AppProfile::Development;
        let test = AppProfile::Test;
        assert_ne!(prod.qualifier(), dev.qualifier());
        assert_ne!(prod.qualifier(), test.qualifier());
        assert_ne!(dev.qualifier(), test.qualifier());
        assert_ne!(prod.app_id(), dev.app_id());
        assert_ne!(prod.app_id(), test.app_id());
        assert_ne!(dev.app_id(), test.app_id());
    }

    #[test]
    fn for_profile_in_creates_five_distinct_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();
        assert!(paths.config_dir().exists());
        assert!(paths.data_dir().exists());
        assert!(paths.cache_dir().exists());
        assert!(paths.runtime_dir().exists());
        assert!(paths.state_dir().exists());

        let dirs = [
            paths.config_dir(),
            paths.data_dir(),
            paths.cache_dir(),
            paths.runtime_dir(),
            paths.state_dir(),
        ];
        for i in 0..dirs.len() {
            for j in (i + 1)..dirs.len() {
                assert_ne!(
                    dirs[i],
                    dirs[j],
                    "{} and {} should be distinct",
                    dirs[i].display(),
                    dirs[j].display()
                );
            }
        }
    }

    #[test]
    fn test_profile_isolation_for_profile_in() {
        // Test that for_profile_in() allows different profiles with the same root
        // Note: for_profile_in() doesn't embed the profile in the path structure,
        // but stores it for tracking. Different profiles with same root point to same directories.
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();

        let prod_paths = AppPaths::for_profile_in(AppProfile::Production, root);
        let dev_paths = AppPaths::for_profile_in(AppProfile::Development, root);
        let test_paths = AppPaths::for_profile_in(AppProfile::Test, root);

        // Each instance tracks a different profile
        assert_eq!(prod_paths.profile(), &AppProfile::Production);
        assert_eq!(dev_paths.profile(), &AppProfile::Development);
        assert_eq!(test_paths.profile(), &AppProfile::Test);

        // Profiles are distinct
        assert_ne!(
            prod_paths.profile(),
            dev_paths.profile(),
            "Production and Development profiles should be different"
        );
        assert_ne!(
            prod_paths.profile(),
            test_paths.profile(),
            "Production and Test profiles should be different"
        );
        assert_ne!(
            dev_paths.profile(),
            test_paths.profile(),
            "Development and Test profiles should be different"
        );

        // Verify that with different roots, each profile can have isolated directories
        let prod_root = root.join("prod");
        let dev_root = root.join("dev");
        let test_root = root.join("test");

        let prod_paths_isolated = AppPaths::for_profile_in(AppProfile::Production, &prod_root);
        let dev_paths_isolated = AppPaths::for_profile_in(AppProfile::Development, &dev_root);
        let test_paths_isolated = AppPaths::for_profile_in(AppProfile::Test, &test_root);

        // Each should have its own distinct config directory
        assert_eq!(prod_paths_isolated.config_dir(), prod_root.join("config"));
        assert_eq!(dev_paths_isolated.config_dir(), dev_root.join("config"));
        assert_eq!(test_paths_isolated.config_dir(), test_root.join("config"));

        assert_ne!(
            prod_paths_isolated.config_dir(),
            dev_paths_isolated.config_dir(),
            "Production and Dev config dirs should be different"
        );
        assert_ne!(
            prod_paths_isolated.config_dir(),
            test_paths_isolated.config_dir(),
            "Production and Test config dirs should be different"
        );
        assert_ne!(
            dev_paths_isolated.config_dir(),
            test_paths_isolated.config_dir(),
            "Dev and Test config dirs should be different"
        );
    }

    #[test]
    fn test_profile_isolation_verification() {
        // This test demonstrates that each profile uses completely disjoint paths
        // by showing the actual paths each scenario would use.

        println!("\n=== Profile Isolation Verification ===\n");

        // Scenario 1: cargo run (debug build, no args) → Development profile
        println!("Scenario 1: cargo run (debug build, no args)");
        println!("  Profile: Development");
        let dev_paths = AppPaths::for_profile(AppProfile::Development).unwrap();
        println!("  qualifier: {}", dev_paths.profile().qualifier());
        println!("  config_dir: {}", dev_paths.config_dir().display());
        println!("  data_dir:   {}", dev_paths.data_dir().display());
        println!("  cache_dir:  {}", dev_paths.cache_dir().display());
        println!("  runtime_dir: {}", dev_paths.runtime_dir().display());
        println!("  state_dir:  {}", dev_paths.state_dir().display());
        println!(
            "  instance_stamp: {}",
            dev_paths.instance_stamp_path().display()
        );
        println!(
            "  lock_path:   {}",
            dev_paths.instance_lock_path().display()
        );
        println!();

        // Scenario 2: cargo test → Test profile (isolated temp dir)
        println!("Scenario 2: cargo test");
        println!("  Profile: Test");
        let (_tmp, test_paths) = test_paths();
        println!("  qualifier: {}", test_paths.profile().qualifier());
        println!("  config_dir: {}", test_paths.config_dir().display());
        println!("  data_dir:   {}", test_paths.data_dir().display());
        println!("  cache_dir:  {}", test_paths.cache_dir().display());
        println!("  runtime_dir: {}", test_paths.runtime_dir().display());
        println!("  state_dir:  {}", test_paths.state_dir().display());
        println!(
            "  instance_stamp: {}",
            test_paths.instance_stamp_path().display()
        );
        println!(
            "  lock_path:   {}",
            test_paths.instance_lock_path().display()
        );
        println!();

        // Scenario 3: cargo run --release (no args) → Production profile
        println!("Scenario 3: cargo run --release (no args)");
        println!("  Profile: Production");
        let prod_paths = AppPaths::for_profile(AppProfile::Production).unwrap();
        println!("  qualifier: {}", prod_paths.profile().qualifier());
        println!("  config_dir: {}", prod_paths.config_dir().display());
        println!("  data_dir:   {}", prod_paths.data_dir().display());
        println!("  cache_dir:  {}", prod_paths.cache_dir().display());
        println!("  runtime_dir: {}", prod_paths.runtime_dir().display());
        println!("  state_dir:  {}", prod_paths.state_dir().display());
        println!(
            "  instance_stamp: {}",
            prod_paths.instance_stamp_path().display()
        );
        println!(
            "  lock_path:   {}",
            prod_paths.instance_lock_path().display()
        );
        println!();

        // Scenario 4: cargo run -- --profile qa → Custom("qa") profile
        println!("Scenario 4: cargo run -- --profile qa");
        println!("  Profile: Custom('qa')");
        let qa_paths = AppPaths::for_profile(AppProfile::Custom("qa".to_string())).unwrap();
        println!("  qualifier: {}", qa_paths.profile().qualifier());
        println!("  config_dir: {}", qa_paths.config_dir().display());
        println!("  data_dir:   {}", qa_paths.data_dir().display());
        println!("  cache_dir:  {}", qa_paths.cache_dir().display());
        println!("  runtime_dir: {}", qa_paths.runtime_dir().display());
        println!("  state_dir:  {}", qa_paths.state_dir().display());
        println!(
            "  instance_stamp: {}",
            qa_paths.instance_stamp_path().display()
        );
        println!("  lock_path:   {}", qa_paths.instance_lock_path().display());
        println!();

        // Verify all profiles use disjoint paths
        println!("=== Disjoint Path Verification ===\n");

        // Collect all config directories
        let profiles = [
            ("Development", dev_paths.clone()),
            ("Test", test_paths.clone()),
            ("Production", prod_paths.clone()),
            ("Custom('qa')", qa_paths.clone()),
        ];

        // Check that no two profiles share the same config directory
        for (i, (name_i, paths_i)) in profiles.iter().enumerate() {
            for (j, (name_j, paths_j)) in profiles.iter().enumerate() {
                if i < j {
                    assert_ne!(
                        paths_i.config_dir(),
                        paths_j.config_dir(),
                        "{} and {} should have different config dirs: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.config_dir().display(),
                        paths_j.config_dir().display()
                    );
                    assert_ne!(
                        paths_i.data_dir(),
                        paths_j.data_dir(),
                        "{} and {} should have different data dirs: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.data_dir().display(),
                        paths_j.data_dir().display()
                    );
                    assert_ne!(
                        paths_i.cache_dir(),
                        paths_j.cache_dir(),
                        "{} and {} should have different cache dirs: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.cache_dir().display(),
                        paths_j.cache_dir().display()
                    );
                    assert_ne!(
                        paths_i.runtime_dir(),
                        paths_j.runtime_dir(),
                        "{} and {} should have different runtime dirs: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.runtime_dir().display(),
                        paths_j.runtime_dir().display()
                    );
                    assert_ne!(
                        paths_i.state_dir(),
                        paths_j.state_dir(),
                        "{} and {} should have different state dirs: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.state_dir().display(),
                        paths_j.state_dir().display()
                    );
                    assert_ne!(
                        paths_i.instance_stamp_path(),
                        paths_j.instance_stamp_path(),
                        "{} and {} should have different instance stamp paths: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.instance_stamp_path().display(),
                        paths_j.instance_stamp_path().display()
                    );
                    assert_ne!(
                        paths_i.instance_lock_path(),
                        paths_j.instance_lock_path(),
                        "{} and {} should have different lock paths: {} vs {}",
                        name_i,
                        name_j,
                        paths_i.instance_lock_path().display(),
                        paths_j.instance_lock_path().display()
                    );
                }
            }
        }

        // Verify profile qualifiers are all different
        println!("Profile Qualifiers:");
        for (name, paths) in &profiles {
            println!("  {}: {}", name, paths.profile().qualifier());
        }
        println!();

        // Count unique qualifiers
        let qualifiers: Vec<_> = profiles
            .iter()
            .map(|(_, p)| p.profile().qualifier())
            .collect();
        let unique_qualifiers: std::collections::HashSet<_> = qualifiers.iter().collect();
        assert_eq!(
            unique_qualifiers.len(),
            profiles.len(),
            "Each profile should have a unique qualifier"
        );
        println!("✓ All {} profiles have unique qualifiers", profiles.len());
        println!();

        // Verify Test profile is truly isolated (uses temp dir, not qualifier-based)
        let test_config_str = test_paths.config_dir().to_string_lossy();
        assert!(
            test_config_str.starts_with("/tmp"),
            "Test config dir should be under /tmp for isolation: {}",
            test_config_str
        );
        println!("✓ Test profile uses isolated temporary directory (/tmp/*)");

        // Verify Production doesn't use Development qualifier
        let dev_qualifier = dev_paths.profile().qualifier();
        let prod_config_str = prod_paths.config_dir().to_string_lossy();
        assert!(
            !prod_config_str.ends_with(&dev_qualifier),
            "Production config dir should not use Development qualifier: {}",
            prod_config_str
        );
        println!("✓ Production profile is isolated from Development");

        // Verify Custom profile uses its own qualifier
        let qa_qualifier = qa_paths.profile().qualifier();
        let qa_config_str = qa_paths.config_dir().to_string_lossy();
        assert!(
            qa_config_str.ends_with(&qa_qualifier),
            "Custom('qa') config dir should end with its qualifier '{}': {}",
            qa_qualifier,
            qa_config_str
        );
        println!("✓ Custom('qa') profile uses its own qualifier");
        println!();

        println!("=== All Profile Paths Are Disjoint ===\n");
    }

    #[test]
    fn xdg_fallback_ignores_empty_and_relative_paths() {
        struct MapEnv<'a>(&'a [(&'static str, &'static str)]);
        impl Env for MapEnv<'_> {
            fn get(&self, key: &str) -> Option<String> {
                self.0
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_string())
            }
        }
        let env = MapEnv(&[("XDG_RUNTIME_DIR", "rel/runtime"), ("XDG_STATE_HOME", "")]);
        let paths = AppPaths::for_profile_with_env(AppProfile::Test, &env).unwrap();
        assert_eq!(paths.runtime_dir(), paths.data_dir().join("runtime"));
        assert_eq!(paths.state_dir(), paths.data_dir().join("state"));
    }

    #[test]
    fn relocate_legacy_dir_skips_symlinks_and_preserves_subdirs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join("legacy");
        let dst = tmp.path().join("new");
        let sub = legacy.join("rule-sets");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(dst.join("existing.srs"), b"current").unwrap();
        fs::write(sub.join("geoip-ru.srs"), b"legacy-sub").unwrap();
        let outside = tmp.path().join("outside.txt");
        fs::write(&outside, b"secret").unwrap();
        std::os::unix::fs::symlink(&outside, legacy.join("escape.txt")).unwrap();

        relocate_legacy_dir(&legacy, &dst, "geodata");

        assert_eq!(fs::read(dst.join("existing.srs")).unwrap(), b"current");
        assert_eq!(
            fs::read(dst.join("rule-sets/geoip-ru.srs")).unwrap(),
            b"legacy-sub"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"secret");
        assert!(legacy.join("escape.txt").symlink_metadata().is_ok());
    }

    fn system_override_dirs(root: &Path) -> PathOverrides {
        PathOverrides {
            config_dir: Some(root.join("config")),
            data_dir: Some(root.join("data")),
            cache_dir: Some(root.join("cache")),
            runtime_dir: Some(root.join("runtime")),
            state_dir: Some(root.join("state")),
            install_icons: None,
        }
    }

    #[test]
    fn for_system_resolves_fhs_layout() {
        let paths = AppPaths::for_system(&PathOverrides::default()).unwrap();
        assert_eq!(paths.runtime_mode(), RuntimeMode::System);
        assert_eq!(paths.config_dir(), Path::new(SYSTEM_CONFIG_DIR));
        assert_eq!(paths.data_dir(), Path::new(SYSTEM_DATA_DIR));
        assert_eq!(paths.state_dir(), Path::new(SYSTEM_STATE_DIR));
        assert_eq!(paths.cache_dir(), Path::new(SYSTEM_CACHE_DIR));
        assert_eq!(paths.runtime_dir(), Path::new(SYSTEM_RUNTIME_DIR));
        assert_eq!(
            paths.daemon_socket_path(),
            Path::new(SYSTEM_SOCKET_PARENT_DIR).join(DAEMON_SOCKET_FILE)
        );
    }

    #[test]
    fn for_system_applies_overrides_and_keeps_separate_socket() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let overrides = system_override_dirs(root);
        let paths = AppPaths::for_system(&overrides).unwrap();
        assert_eq!(paths.config_dir(), root.join("config"));
        assert_eq!(paths.data_dir(), root.join("data"));
        assert_eq!(paths.cache_dir(), root.join("cache"));
        assert_eq!(paths.runtime_dir(), root.join("runtime"));
        assert_eq!(paths.state_dir(), root.join("state"));
        assert_eq!(
            paths.daemon_socket_path(),
            Path::new(SYSTEM_SOCKET_PARENT_DIR).join(DAEMON_SOCKET_FILE)
        );
    }

    #[test]
    fn for_system_rejects_colliding_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("same");
        let mut overrides = system_override_dirs(tmp.path());
        overrides.data_dir = Some(dir.clone());
        overrides.runtime_dir = Some(dir.clone());
        let err = AppPaths::for_system(&overrides).unwrap_err();
        assert!(matches!(
            &err,
            PersistenceError::OverridePathCollision { first, second, path }
                if first == "data_dir" && second == "runtime_dir" && path == &dir
        ));
    }

    #[test]
    fn for_system_rejects_nested_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let data = root.join("data");
        let mut overrides = system_override_dirs(root);
        overrides.data_dir = Some(data.clone());
        overrides.runtime_dir = Some(data.join("runtime"));
        let err = AppPaths::for_system(&overrides).unwrap_err();
        assert!(matches!(
            &err,
            PersistenceError::OverridePathNested { outer, inner, .. }
                if outer == "data_dir" && inner == "runtime_dir"
        ));

        let alias_root = tempfile::TempDir::new().unwrap();
        let alias_data = alias_root.path().join("data");
        create_dir_with_permissions(&alias_data).unwrap();
        let alias = alias_root.path().join("alias");
        std::os::unix::fs::symlink(&alias_data, &alias).unwrap();
        let mut overrides = system_override_dirs(alias_root.path());
        overrides.data_dir = Some(alias_data);
        overrides.runtime_dir = Some(alias.join("runtime"));
        let err = AppPaths::for_system(&overrides).unwrap_err();
        assert!(matches!(
            &err,
            PersistenceError::OverridePathNested { outer, inner, .. }
                if outer == "data_dir" && inner == "runtime_dir"
        ));
    }

    #[test]
    fn system_socket_validation_rejects_unsafe_paths_and_allows_custom_parent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let overrides = system_override_dirs(root);
        let mut paths = AppPaths::for_system(&overrides).unwrap();

        for dir in [
            paths.config_dir().to_path_buf(),
            paths.data_dir().to_path_buf(),
            paths.state_dir().to_path_buf(),
            paths.cache_dir().to_path_buf(),
        ] {
            let err = paths
                .set_daemon_socket(dir.join("daemon.sock"))
                .unwrap_err();
            assert!(matches!(err, PersistenceError::InvalidDaemonSocket { .. }));
        }

        create_dir_with_permissions(paths.data_dir()).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(paths.data_dir(), &alias).unwrap();
        let err = paths
            .set_daemon_socket(alias.join("daemon.sock"))
            .unwrap_err();
        assert!(matches!(err, PersistenceError::InvalidDaemonSocket { .. }));

        for bad in [
            PathBuf::from("relative.sock"),
            PathBuf::from("/"),
            PathBuf::from("/daemon.sock"),
            root.join("dir").join("..").join("daemon.sock"),
        ] {
            let err = paths.set_daemon_socket(bad).unwrap_err();
            assert!(matches!(err, PersistenceError::InvalidDaemonSocket { .. }));
        }

        let file_path = root.join("occupied.sock");
        fs::write(&file_path, b"unrelated").unwrap();
        paths.set_daemon_socket(file_path.clone()).unwrap();
        assert_eq!(paths.daemon_socket_path(), file_path);
        assert_eq!(fs::read(&file_path).unwrap(), b"unrelated");

        let dir_path = root.join("dir.sock");
        create_dir_with_permissions(&dir_path).unwrap();
        paths.set_daemon_socket(dir_path.clone()).unwrap();
        assert!(dir_path.is_dir());

        let link_path = root.join("link.sock");
        std::os::unix::fs::symlink(root.join("target.sock"), &link_path).unwrap();
        paths.set_daemon_socket(link_path.clone()).unwrap();
        assert!(
            fs::symlink_metadata(&link_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let custom_parent = root.join("custom");
        create_dir_with_permissions(&custom_parent).unwrap();
        let parent_link = root.join("custom-link");
        std::os::unix::fs::symlink(&custom_parent, &parent_link).unwrap();
        let custom_socket = parent_link.join("custom.sock");
        paths.set_daemon_socket(custom_socket.clone()).unwrap();
        assert_eq!(paths.daemon_socket_path(), custom_socket);
    }

    #[test]
    fn existing_unrelated_file_at_default_socket_does_not_block_override() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let overrides = system_override_dirs(root);
        let mut paths = AppPaths::for_system(&overrides).unwrap();

        let default_like = root.join("default.sock");
        fs::write(&default_like, b"unrelated").unwrap();
        paths.validate_daemon_socket_path(&default_like).unwrap();

        let explicit = root.join("explicit.sock");
        paths.set_daemon_socket(explicit.clone()).unwrap();
        assert_eq!(paths.daemon_socket_path(), explicit);
        assert_eq!(fs::read(&default_like).unwrap(), b"unrelated");
    }

    #[test]
    fn user_paths_derive_socket_from_runtime_dir() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let paths = AppPaths::for_profile_in(AppProfile::Test, root);
        assert_eq!(paths.runtime_mode(), RuntimeMode::User);
        assert_eq!(
            paths.daemon_socket_path(),
            root.join("runtime").join(DAEMON_SOCKET_FILE)
        );

        let overrides = PathOverrides {
            runtime_dir: Some(root.join("custom-runtime")),
            ..PathOverrides::default()
        };
        let paths = AppPaths::with_overrides(AppProfile::Test, &overrides).unwrap();
        assert_eq!(paths.runtime_mode(), RuntimeMode::User);
        assert_eq!(
            paths.daemon_socket_path(),
            root.join("custom-runtime").join(DAEMON_SOCKET_FILE)
        );

        let mut env = MockEnv::new();
        env.set("XDG_RUNTIME_DIR", "/tmp/xdg-runtime");
        let paths = AppPaths::for_profile_with_env(AppProfile::Development, &env).unwrap();
        assert_eq!(
            paths.daemon_socket_path(),
            paths.runtime_dir().join(DAEMON_SOCKET_FILE)
        );
    }

    #[test]
    fn runtime_mode_serde_uses_snake_case() {
        assert_eq!(
            serde_json::to_string(&RuntimeMode::System).unwrap(),
            "\"system\""
        );
        assert_eq!(
            serde_json::to_string(&RuntimeMode::User).unwrap(),
            "\"user\""
        );
        assert_eq!(
            serde_json::from_str::<RuntimeMode>("\"system\"").unwrap(),
            RuntimeMode::System
        );
        assert_eq!(
            serde_json::from_str::<RuntimeMode>("\"user\"").unwrap(),
            RuntimeMode::User
        );
    }
}
