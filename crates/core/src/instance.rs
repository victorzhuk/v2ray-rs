use std::fs as std_fs;

use chrono::Utc;
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};

use crate::fs::atomic_write;
pub use crate::persistence::UI_LOCK_FILE;
use crate::persistence::{AppPaths, DAEMON_LOCK_FILE, PersistenceError};
use crate::profile::AppProfile;

struct LockGuard {
    _flock: Flock<std_fs::File>,
}

fn map_flock_error(errno: nix::errno::Errno) -> InstanceError {
    if errno == nix::errno::Errno::EWOULDBLOCK || errno == nix::errno::Errno::EAGAIN {
        InstanceError::LockHeld {
            pid: None,
            profile: "unknown".to_string(),
        }
    } else {
        InstanceError::Io(errno.into())
    }
}

impl LockGuard {
    fn acquire(file: std_fs::File) -> Result<Self, InstanceError> {
        let lock_arg = FlockArg::LockExclusiveNonblock;

        match Flock::lock(file, lock_arg) {
            Ok(flock) => Ok(Self { _flock: flock }),
            Err((_, errno)) => Err(map_flock_error(errno)),
        }
    }
}

pub const CURRENT_SCHEMA_VERSION: u32 = 1;
pub const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceStamp {
    pub profile: String,
    pub app_id: String,
    pub build_version: String,
    pub schema_version: u32,
    pub first_started_at: String,
    pub last_started_at: String,
    pub last_started_pid: u32,
}

impl InstanceStamp {
    pub fn new(profile: &AppProfile, app_id: &str) -> Self {
        let now = Utc::now().to_rfc3339();
        Self {
            profile: profile.qualifier().to_string(),
            app_id: app_id.to_string(),
            build_version: BUILD_VERSION.to_string(),
            schema_version: CURRENT_SCHEMA_VERSION,
            first_started_at: now.clone(),
            last_started_at: now,
            last_started_pid: std::process::id(),
        }
    }

    pub fn load_or_create(paths: &AppPaths) -> Result<Self, InstanceError> {
        let path = paths.instance_stamp_path();

        if path.exists() {
            let content = std_fs::read_to_string(&path)?;
            let stamp: InstanceStamp = serde_json::from_str(&content)?;
            Ok(stamp)
        } else {
            let stamp = Self::new(paths.profile(), &paths.profile().app_id());
            stamp.save_to(&path)?;
            Ok(stamp)
        }
    }

    pub fn update_started(&mut self, paths: &AppPaths) -> Result<(), InstanceError> {
        let now = Utc::now().to_rfc3339();
        self.build_version = BUILD_VERSION.to_string();
        self.last_started_at = now;
        self.last_started_pid = std::process::id();
        self.save_to(&paths.instance_stamp_path())
    }

    fn save_to(&self, path: &std::path::Path) -> Result<(), InstanceError> {
        let data = serde_json::to_vec_pretty(self)?;
        atomic_write(path, &data)?;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompatibilityResult {
    Match,
    NeedsForwardMigration,
    IncompatibleProfile,
    IncompatibleAppId,
    TooNew,
}

pub fn check_compatibility(
    stamp: &InstanceStamp,
    current_profile: &AppProfile,
) -> CompatibilityResult {
    let profile_match = stamp.profile == current_profile.qualifier();
    let app_id_match = stamp.app_id == current_profile.app_id();
    let schema_cmp = stamp.schema_version.cmp(&CURRENT_SCHEMA_VERSION);

    if !profile_match {
        return CompatibilityResult::IncompatibleProfile;
    }
    if !app_id_match {
        return CompatibilityResult::IncompatibleAppId;
    }

    match schema_cmp {
        std::cmp::Ordering::Equal => CompatibilityResult::Match,
        std::cmp::Ordering::Less => CompatibilityResult::NeedsForwardMigration,
        std::cmp::Ordering::Greater => CompatibilityResult::TooNew,
    }
}

pub fn reset_instance(
    paths: &AppPaths,
    profile: &AppProfile,
    confirm: bool,
) -> Result<(), InstanceError> {
    if *profile == AppProfile::Production && !confirm {
        return Err(InstanceError::ResetProductionDenied);
    }

    let keep_locks = lock_files(paths).map(|lock| {
        let Some(parent) = lock.parent() else {
            return lock;
        };
        let Some(name) = lock.file_name() else {
            return lock;
        };
        std_fs::canonicalize(parent)
            .map(|parent| parent.join(name))
            .unwrap_or(lock)
    });

    remove_dir_contents(paths.config_dir(), &keep_locks)?;
    remove_dir_contents(paths.data_dir(), &keep_locks)?;
    remove_dir_contents(paths.cache_dir(), &keep_locks)?;
    remove_dir_contents(paths.runtime_dir(), &keep_locks)?;
    remove_dir_contents(paths.state_dir(), &keep_locks)?;

    paths.ensure_dirs()?;

    Ok(())
}

fn remove_dir_contents(
    dir: &std::path::Path,
    keep: &[std::path::PathBuf],
) -> Result<(), InstanceError> {
    let dir = match std_fs::canonicalize(dir) {
        Ok(dir) => dir,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };

    fn remove_entries(
        dir: &std::path::Path,
        keep: &[std::path::PathBuf],
    ) -> Result<(), InstanceError> {
        for entry in std_fs::read_dir(dir)? {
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
                    std_fs::remove_dir_all(&path)?;
                }
            } else {
                std_fs::remove_file(&path)?;
            }
        }

        Ok(())
    }

    remove_entries(&dir, keep)
}

pub struct InstanceLock {
    _guard: LockGuard,
}

impl InstanceLock {
    pub fn acquire_daemon(paths: &AppPaths) -> Result<Self, InstanceError> {
        Self::acquire_at(paths, paths.instance_lock_path())
    }

    pub fn acquire_ui(paths: &AppPaths) -> Result<Self, InstanceError> {
        Self::acquire_at(paths, paths.ui_lock_path())
    }

    fn acquire_at(paths: &AppPaths, path: std::path::PathBuf) -> Result<Self, InstanceError> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        let parent = path
            .parent()
            .ok_or_else(|| InstanceError::UnsafeRuntimeDir(path.clone()))?;
        crate::persistence::create_dir_with_permissions(parent)?;

        let dir_meta = std_fs::symlink_metadata(parent)?;
        let dir_meta_ok = dir_meta.file_type().is_dir()
            && !dir_meta.file_type().is_symlink()
            && dir_meta.uid() == nix::unistd::geteuid().as_raw()
            && dir_meta.mode() & 0o022 == 0;
        if !dir_meta_ok {
            return Err(InstanceError::UnsafeRuntimeDir(parent.to_path_buf()));
        }

        let file = std_fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_CLOEXEC).bits())
            .open(&path)?;

        let meta = file.metadata()?;
        if !meta.file_type().is_file()
            || meta.uid() != nix::unistd::geteuid().as_raw()
            || meta.nlink() != 1
        {
            return Err(InstanceError::UnsafeLockFile(path));
        }
        if meta.mode() & 0o077 != 0 {
            file.set_permissions(std_fs::Permissions::from_mode(0o600))?;
        }

        let guard = LockGuard::acquire(file).map_err(|e| {
            if let InstanceError::LockHeld { .. } = e {
                let holder_pid = read_lock_holder(paths, &path);
                InstanceError::LockHeld {
                    pid: holder_pid,
                    profile: paths.profile().qualifier().to_string(),
                }
            } else {
                e
            }
        })?;

        // The stamp lives under the holder's state_dir, invisible to a
        // contender sharing only the runtime dir; the companion travels with
        // the lock file instead.
        let _ = write_holder_pid(&path, std::process::id());

        Ok(Self { _guard: guard })
    }

    /// Locks an existing workspace lock file without creating or modifying
    /// anything in the source workspace.
    pub fn acquire_existing_readonly(runtime_dir: &std::path::Path) -> Result<Self, InstanceError> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

        let dir = open_pinned_dir(runtime_dir)?;
        let dir_meta = dir.metadata()?;
        let euid = nix::unistd::geteuid().as_raw();
        let dir_ok = dir_meta.file_type().is_dir()
            && dir_meta.mode() & 0o022 == 0
            && (euid == 0 || dir_meta.uid() == euid);
        if !dir_ok {
            return Err(InstanceError::UnsafeRuntimeDir(runtime_dir.to_path_buf()));
        }

        let path = runtime_dir.join(DAEMON_LOCK_FILE);
        let lock_path = std::path::PathBuf::from(format!(
            "/proc/self/fd/{}/{}",
            dir.as_raw_fd(),
            DAEMON_LOCK_FILE
        ));
        let file = match std_fs::OpenOptions::new()
            .read(true)
            .custom_flags(
                (nix::fcntl::OFlag::O_NOFOLLOW
                    | nix::fcntl::OFlag::O_CLOEXEC
                    | nix::fcntl::OFlag::O_NONBLOCK)
                    .bits(),
            )
            .open(&lock_path)
        {
            Ok(file) => file,
            Err(err) if err.raw_os_error() == Some(nix::errno::Errno::ELOOP as i32) => {
                return Err(InstanceError::UnsafeLockFile(path));
            }
            Err(err) => return Err(err.into()),
        };

        let meta = file.metadata()?;
        let owner_ok = meta.uid() == dir_meta.uid();
        if !meta.file_type().is_file() || !owner_ok || meta.nlink() != 1 || meta.mode() & 0o077 != 0
        {
            return Err(InstanceError::UnsafeLockFile(path));
        }

        let guard = LockGuard::acquire(file)?;
        Ok(Self { _guard: guard })
    }

    /// Acquires a target workspace lock for import. The runtime directory must
    /// already exist and be owned by the expected account. Running as uid 0,
    /// new lock files take `owner`; an existing lock file must already belong
    /// to `owner` and ownership is never changed.
    pub fn acquire_preserving_owner(
        paths: &AppPaths,
        owner: Option<(u32, u32)>,
    ) -> Result<Self, InstanceError> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};

        let euid = nix::unistd::geteuid().as_raw();
        let path = paths.instance_lock_path();
        let parent = path
            .parent()
            .ok_or_else(|| InstanceError::UnsafeRuntimeDir(path.clone()))?;
        let expected_uid = if euid == 0 {
            owner.map(|(uid, _)| uid).unwrap_or(0)
        } else {
            euid
        };
        let dir = open_pinned_dir(parent)?;
        let dir_meta = dir.metadata()?;
        let dir_meta_ok = dir_meta.file_type().is_dir()
            && dir_meta.uid() == expected_uid
            && dir_meta.mode() & 0o022 == 0;
        if !dir_meta_ok {
            return Err(InstanceError::UnsafeRuntimeDir(parent.to_path_buf()));
        }

        let lock_path = std::path::PathBuf::from(format!(
            "/proc/self/fd/{}/{}",
            dir.as_raw_fd(),
            DAEMON_LOCK_FILE
        ));
        let flags = (nix::fcntl::OFlag::O_NOFOLLOW
            | nix::fcntl::OFlag::O_CLOEXEC
            | nix::fcntl::OFlag::O_NONBLOCK)
            .bits();
        let open_existing = || -> std::io::Result<std_fs::File> {
            std_fs::OpenOptions::new()
                .truncate(false)
                .read(true)
                .write(true)
                .custom_flags(flags)
                .open(&lock_path)
        };
        let (file, created) = match open_existing() {
            Ok(file) => (file, false),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                match std_fs::OpenOptions::new()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .mode(0o600)
                    .custom_flags(flags)
                    .open(&lock_path)
                {
                    Ok(file) => (file, true),
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        (open_existing()?, false)
                    }
                    Err(err) if err.raw_os_error() == Some(nix::errno::Errno::ELOOP as i32) => {
                        return Err(InstanceError::UnsafeLockFile(path));
                    }
                    Err(err) => return Err(err.into()),
                }
            }
            Err(err) if err.raw_os_error() == Some(nix::errno::Errno::ELOOP as i32) => {
                return Err(InstanceError::UnsafeLockFile(path));
            }
            Err(err) => return Err(err.into()),
        };

        if created
            && euid == 0
            && let Some((uid, gid)) = owner
        {
            fchown(&file, Some(uid), Some(gid))?;
        }
        let meta = file.metadata()?;
        let owner_ok = meta.uid() == expected_uid;
        if !meta.file_type().is_file() || !owner_ok || meta.nlink() != 1 {
            return Err(InstanceError::UnsafeLockFile(path));
        }

        let guard = LockGuard::acquire(file).map_err(|e| {
            if let InstanceError::LockHeld { .. } = e {
                let holder_pid = read_lock_holder(paths, &paths.instance_lock_path());
                InstanceError::LockHeld {
                    pid: holder_pid,
                    profile: paths.profile().qualifier().to_string(),
                }
            } else {
                e
            }
        })?;

        let meta = guard._flock.metadata()?;
        if meta.mode() & 0o077 != 0 {
            guard
                ._flock
                .set_permissions(std_fs::Permissions::from_mode(0o600))?;
        }

        Ok(Self { _guard: guard })
    }
}

fn open_pinned_dir(path: &std::path::Path) -> Result<std_fs::File, InstanceError> {
    use std::os::unix::fs::OpenOptionsExt;

    Ok(std_fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            (nix::fcntl::OFlag::O_DIRECTORY
                | nix::fcntl::OFlag::O_NOFOLLOW
                | nix::fcntl::OFlag::O_CLOEXEC)
                .bits(),
        )
        .open(path)?)
}

/// Companion beside the lock file carrying the holder's pid.
pub fn holder_pid_path(lock_path: &std::path::Path) -> std::path::PathBuf {
    let mut path = lock_path.to_path_buf();
    path.as_mut_os_string().push(".pid");
    path
}

pub fn ui_lock_files(paths: &AppPaths) -> [std::path::PathBuf; 2] {
    let lock = paths.ui_lock_path();
    let holder = holder_pid_path(&lock);
    [lock, holder]
}

pub fn lock_files(paths: &AppPaths) -> [std::path::PathBuf; 4] {
    let daemon = paths.instance_lock_path();
    let daemon_holder = holder_pid_path(&daemon);
    let ui = paths.ui_lock_path();
    let ui_holder = holder_pid_path(&ui);
    [daemon, daemon_holder, ui, ui_holder]
}

/// Best effort at acquire: flock already guarantees exclusivity, so a failed
/// diagnostic write only downgrades contender diagnostics to the stamp
/// fallback. `record_lock_holder` propagates the error instead.
fn write_holder_pid(lock_path: &std::path::Path, pid: u32) -> std::io::Result<()> {
    let path = holder_pid_path(lock_path);
    atomic_write(&path, pid.to_string().as_bytes())
}

/// Republishes the holder pid beside the lock file this process holds: a
/// reset clears the companion while the flock survives, leaving contenders
/// only the (also cleared) stamp and reporting `PID unknown`. Callers must
/// hold the instance lock.
pub fn record_lock_holder(paths: &AppPaths) -> std::io::Result<()> {
    record_lock_holder_at(&paths.instance_lock_path())
}

/// Republishes the holder pid beside the UI lock file this process holds.
/// Callers must hold the UI lock.
pub fn record_ui_lock_holder(paths: &AppPaths) -> std::io::Result<()> {
    record_lock_holder_at(&paths.ui_lock_path())
}

fn record_lock_holder_at(lock_path: &std::path::Path) -> std::io::Result<()> {
    if !lock_path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "lock file not found; refusing to write holder pid",
        ));
    }
    write_holder_pid(lock_path, std::process::id())
}

const MAX_HOLDER_FILE_BYTES: u64 = 4096;

fn read_holder_file(path: &std::path::Path) -> Result<String, std::io::Error> {
    use std::io::{Error, ErrorKind, Read};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let file = std_fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            (nix::fcntl::OFlag::O_NOFOLLOW
                | nix::fcntl::OFlag::O_NONBLOCK
                | nix::fcntl::OFlag::O_CLOEXEC)
                .bits(),
        )
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.len() > MAX_HOLDER_FILE_BYTES
    {
        return Err(Error::new(ErrorKind::InvalidData, "unsafe holder file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_HOLDER_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_HOLDER_FILE_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "oversized holder file"));
    }
    String::from_utf8(bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

fn read_stamp_holder_pid(paths: &AppPaths) -> Result<u32, InstanceError> {
    let content = read_holder_file(&paths.instance_stamp_path())?;
    let stamp: InstanceStamp = serde_json::from_str(&content)?;
    Ok(stamp.last_started_pid)
}

/// The companion file is authoritative because it travels with the lock; the
/// instance stamp is the fallback for daemon holders written before it
/// existed. Other locks (the UI lock) never fall back to the daemon stamp.
pub fn read_lock_holder(paths: &AppPaths, lock_path: &std::path::Path) -> Option<u32> {
    if let Ok(content) = read_holder_file(&holder_pid_path(lock_path))
        && let Ok(pid) = content.trim().parse::<u32>()
    {
        return Some(pid);
    }
    if lock_path == paths.instance_lock_path() {
        read_stamp_holder_pid(paths).ok()
    } else {
        None
    }
}

fn format_lock_held(pid: Option<u32>, profile: &str) -> String {
    match pid {
        Some(pid) => {
            format!("another instance is running (PID {pid}), profile '{profile}' is locked")
        }
        None => format!("another instance is running (PID unknown), profile '{profile}' is locked"),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("persistence: {0}")]
    Persistence(#[from] PersistenceError),
    #[error("{}", format_lock_held(*.pid, profile))]
    LockHeld { pid: Option<u32>, profile: String },
    #[error("refusing to reset production profile without --i-understand")]
    ResetProductionDenied,
    #[error(
        "runtime directory {} is not owned by the current user or is writable by group or others",
        .0.display()
    )]
    UnsafeRuntimeDir(std::path::PathBuf),
    #[error("instance lock {} is not an owner-only regular file", .0.display())]
    UnsafeLockFile(std::path::PathBuf),
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_paths() -> (TempDir, AppPaths) {
        let tmp = TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        (tmp, paths)
    }

    #[test]
    fn test_instance_stamp_new() {
        let stamp = InstanceStamp::new(&AppProfile::Test, "test.app");
        assert_eq!(stamp.profile, "v2ray-rs-test");
        assert_eq!(stamp.app_id, "test.app");
        assert_eq!(stamp.build_version, BUILD_VERSION);
        assert_eq!(stamp.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(stamp.last_started_pid, std::process::id());
        assert!(!stamp.first_started_at.is_empty());
        assert!(!stamp.last_started_at.is_empty());
    }

    #[test]
    fn test_instance_stamp_load_or_create_new() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let stamp = InstanceStamp::load_or_create(&paths).unwrap();

        assert_eq!(stamp.profile, "v2ray-rs-test");
        assert_eq!(stamp.app_id, "com.github.v2ray-rs.test");
        assert_eq!(stamp.build_version, BUILD_VERSION);
        assert_eq!(stamp.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(stamp.last_started_pid, std::process::id());

        assert!(paths.instance_stamp_path().exists());
    }

    #[test]
    fn test_instance_stamp_load_existing() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let stamp1 = InstanceStamp::load_or_create(&paths).unwrap();
        let first_started = stamp1.first_started_at.clone();
        let first_last_started = stamp1.last_started_at.clone();

        std::thread::sleep(std::time::Duration::from_millis(10));

        let stamp2 = InstanceStamp::load_or_create(&paths).unwrap();

        assert_eq!(stamp2.profile, stamp1.profile);
        assert_eq!(stamp2.app_id, stamp1.app_id);
        assert_eq!(stamp2.build_version, stamp1.build_version);
        assert_eq!(stamp2.schema_version, stamp1.schema_version);
        assert_eq!(stamp2.first_started_at, first_started);
        assert_eq!(stamp2.last_started_at, first_last_started);
    }

    #[test]
    fn test_instance_stamp_update_started_refreshes_build_version() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.build_version = "0.7.4".to_string();
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        stamp.update_started(&paths).unwrap();

        assert_eq!(stamp.build_version, BUILD_VERSION);
        let reloaded = InstanceStamp::load_or_create(&paths).unwrap();
        assert_eq!(reloaded.build_version, BUILD_VERSION);
    }

    #[test]
    fn test_instance_stamp_update_started() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        let original_last_started = stamp.last_started_at.clone();

        std::thread::sleep(std::time::Duration::from_millis(10));

        stamp.update_started(&paths).unwrap();

        assert_ne!(stamp.last_started_at, original_last_started);
        assert_eq!(stamp.last_started_pid, std::process::id());

        let reloaded = InstanceStamp::load_or_create(&paths).unwrap();
        assert_eq!(reloaded.last_started_at, stamp.last_started_at);
    }

    #[test]
    fn test_check_compatibility_match() {
        let mut stamp = InstanceStamp::new(&AppProfile::Test, "com.github.v2ray-rs.test");
        stamp.schema_version = CURRENT_SCHEMA_VERSION;

        let result = check_compatibility(&stamp, &AppProfile::Test);
        assert_eq!(result, CompatibilityResult::Match);
    }

    #[test]
    fn test_check_compatibility_needs_forward_migration() {
        let mut stamp = InstanceStamp::new(&AppProfile::Test, "com.github.v2ray-rs.test");
        stamp.schema_version = CURRENT_SCHEMA_VERSION - 1;

        let result = check_compatibility(&stamp, &AppProfile::Test);
        assert_eq!(result, CompatibilityResult::NeedsForwardMigration);
    }

    #[test]
    fn test_check_compatibility_too_new() {
        let mut stamp = InstanceStamp::new(&AppProfile::Test, "com.github.v2ray-rs.test");
        stamp.schema_version = CURRENT_SCHEMA_VERSION + 1;

        let result = check_compatibility(&stamp, &AppProfile::Test);
        assert_eq!(result, CompatibilityResult::TooNew);
    }

    #[test]
    fn test_check_compatibility_incompatible_profile() {
        let stamp = InstanceStamp::new(&AppProfile::Test, "com.github.v2ray-rs.test");

        let result = check_compatibility(&stamp, &AppProfile::Production);
        assert_eq!(result, CompatibilityResult::IncompatibleProfile);
    }

    #[test]
    fn test_check_compatibility_incompatible_app_id() {
        let stamp = InstanceStamp::new(&AppProfile::Test, "different.app");

        let result = check_compatibility(&stamp, &AppProfile::Test);
        assert_eq!(result, CompatibilityResult::IncompatibleAppId);
    }

    #[test]
    fn test_reset_instance_test_profile() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let test_file = paths.data_dir().join("test.txt");
        std_fs::write(&test_file, "test").unwrap();

        assert!(test_file.exists());

        reset_instance(&paths, &AppProfile::Test, false).unwrap();

        assert!(!test_file.exists());
        assert!(paths.data_dir().exists());
    }

    #[test]
    fn test_reset_instance_production_without_confirm() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let result = reset_instance(&paths, &AppProfile::Production, false);
        assert!(matches!(result, Err(InstanceError::ResetProductionDenied)));
    }

    #[test]
    fn test_reset_instance_production_with_confirm() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let test_file = paths.data_dir().join("test.txt");
        std_fs::write(&test_file, "test").unwrap();

        assert!(test_file.exists());

        reset_instance(&paths, &AppProfile::Production, true).unwrap();

        assert!(!test_file.exists());
        assert!(paths.data_dir().exists());
    }

    #[test]
    fn test_reset_instance_recreates_directories() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        reset_instance(&paths, &AppProfile::Test, false).unwrap();

        assert!(paths.config_dir().exists());
        assert!(paths.data_dir().exists());
        assert!(paths.cache_dir().exists());
        assert!(paths.runtime_dir().exists());
        assert!(paths.state_dir().exists());
    }

    #[test]
    fn test_instance_lock_acquire() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let lock = InstanceLock::acquire_daemon(&paths).unwrap();

        assert!(paths.instance_lock_path().exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std_fs::metadata(paths.runtime_dir())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }

        drop(lock);
    }

    #[test]
    fn lock_file_is_owner_only_and_not_a_symlink() {
        use std::os::unix::fs::PermissionsExt;

        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();

        let meta = std_fs::symlink_metadata(paths.instance_lock_path()).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o077, 0);
    }

    #[test]
    fn acquire_refuses_a_symlinked_lock_file() {
        let (tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let target = tmp.path().join("target");
        std_fs::write(&target, b"x").unwrap();
        std::os::unix::fs::symlink(&target, paths.instance_lock_path()).unwrap();

        let err = InstanceLock::acquire_daemon(&paths)
            .err()
            .expect("symlinked lock file must be refused");
        assert!(matches!(err, InstanceError::Io(_)), "{err:?}");
    }

    #[test]
    fn acquire_refuses_a_hardlinked_lock_file_without_changing_its_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let (tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let target = tmp.path().join("target");
        std_fs::write(&target, b"x").unwrap();
        std_fs::set_permissions(&target, std_fs::Permissions::from_mode(0o644)).unwrap();
        std_fs::hard_link(&target, paths.instance_lock_path()).unwrap();

        let err = InstanceLock::acquire_daemon(&paths)
            .err()
            .expect("hardlinked lock file must be refused");
        assert!(matches!(err, InstanceError::UnsafeLockFile(_)), "{err:?}");

        let lock_meta = std_fs::symlink_metadata(paths.instance_lock_path()).unwrap();
        assert_eq!(lock_meta.nlink(), 2);
        assert_eq!(lock_meta.permissions().mode() & 0o777, 0o644);
        assert_eq!(
            std_fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    #[test]
    fn unsafe_lock_companion_reads_fall_back_to_stamp() {
        use nix::sys::stat::Mode;

        let (tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
        let companion = holder_pid_path(&paths.instance_lock_path());
        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        let expect_stamp_pid = |paths: &AppPaths| match InstanceLock::acquire_daemon(paths).err() {
            Some(InstanceError::LockHeld { pid, .. }) => {
                assert_eq!(pid, Some(4242), "companion read must fall back to stamp")
            }
            other => panic!("expected LockHeld, got {other:?}"),
        };

        std_fs::remove_file(&companion).unwrap();
        let target = tmp.path().join("foreign.pid");
        std_fs::write(&target, b"7777").unwrap();
        std::os::unix::fs::symlink(&target, &companion).unwrap();
        expect_stamp_pid(&paths);

        std_fs::remove_file(&companion).unwrap();
        let mut oversized = b"7777".to_vec();
        oversized.resize(usize::try_from(MAX_HOLDER_FILE_BYTES).unwrap() + 1, b' ');
        std_fs::write(&companion, &oversized).unwrap();
        expect_stamp_pid(&paths);

        std_fs::remove_file(&companion).unwrap();
        nix::unistd::mkfifo(&companion, Mode::S_IRUSR | Mode::S_IWUSR).unwrap();
        expect_stamp_pid(&paths);
    }

    #[test]
    fn unsafe_instance_stamp_reads_report_unknown_pid() {
        let (tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
        std_fs::remove_file(holder_pid_path(&paths.instance_lock_path())).unwrap();
        let stamp_path = paths.instance_stamp_path();
        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&stamp_path).unwrap();

        let expect_unknown_pid = |paths: &AppPaths| {
            let err = InstanceLock::acquire_daemon(paths)
                .err()
                .expect("second acquire must fail");
            match &err {
                InstanceError::LockHeld { pid, .. } => {
                    assert_eq!(*pid, None, "unsafe stamp must not report a pid")
                }
                other => panic!("expected LockHeld, got {other:?}"),
            }
            assert!(err.to_string().contains("PID unknown"), "{err}");
        };

        let mut oversized = std_fs::read_to_string(&stamp_path).unwrap();
        oversized.push_str(&" ".repeat(usize::try_from(MAX_HOLDER_FILE_BYTES).unwrap() + 1));
        std_fs::write(&stamp_path, oversized).unwrap();
        expect_unknown_pid(&paths);

        std_fs::remove_file(&stamp_path).unwrap();
        let target = tmp.path().join("foreign.json");
        std_fs::write(&target, serde_json::to_vec(&stamp).unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &stamp_path).unwrap();
        expect_unknown_pid(&paths);
    }

    #[test]
    fn acquire_refuses_a_group_writable_runtime_dir() {
        use std::os::unix::fs::PermissionsExt;

        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        std_fs::set_permissions(paths.runtime_dir(), std_fs::Permissions::from_mode(0o770))
            .unwrap();

        let err = InstanceLock::acquire_daemon(&paths)
            .err()
            .expect("group-writable runtime dir must be refused");
        assert!(matches!(err, InstanceError::UnsafeRuntimeDir(_)), "{err:?}");
    }

    #[test]
    fn reset_keeps_the_held_lock_files() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _daemon_lock = InstanceLock::acquire_daemon(&paths).unwrap();
        let _ui_lock = InstanceLock::acquire_ui(&paths).unwrap();

        reset_instance(&paths, &AppProfile::Test, false).unwrap();

        assert_eq!(
            lock_files(&paths),
            [
                paths.instance_lock_path(),
                holder_pid_path(&paths.instance_lock_path()),
                paths.ui_lock_path(),
                holder_pid_path(&paths.ui_lock_path()),
            ]
        );
        for path in lock_files(&paths) {
            assert!(path.exists(), "{} must survive reset", path.display());
        }
        assert_eq!(
            ui_lock_files(&paths),
            [paths.ui_lock_path(), holder_pid_path(&paths.ui_lock_path()),]
        );
    }

    #[test]
    fn reset_keeps_nested_runtime_lock_files_under_contention() {
        use crate::cli::PathOverrides;

        for alias in ["plain", "symlink", "parent"] {
            let tmp = TempDir::new().unwrap();
            let root = tmp.path();
            let real = root.join("real");
            std_fs::create_dir_all(&real).unwrap();
            let real_data = real.join("data");
            let paths = match alias {
                "plain" =>
                {
                    #[allow(deprecated)]
                    AppPaths::from_paths(root.join("config"), real_data.clone())
                }
                "symlink" => {
                    let link = root.join("alias");
                    std::os::unix::fs::symlink(&real, &link).unwrap();
                    AppPaths::with_overrides(
                        AppProfile::Test,
                        &PathOverrides {
                            config_dir: Some(real.join("config")),
                            data_dir: Some(link.join("data")),
                            cache_dir: Some(real.join("cache")),
                            runtime_dir: Some(real_data.join("runtime")),
                            state_dir: Some(real_data.join("state")),
                            install_icons: None,
                        },
                    )
                    .unwrap()
                }
                "parent" => AppPaths::with_overrides(
                    AppProfile::Test,
                    &PathOverrides {
                        config_dir: Some(real.join("config")),
                        data_dir: Some(real.join("..").join("real").join("data")),
                        cache_dir: Some(real.join("cache")),
                        runtime_dir: Some(real_data.join("runtime")),
                        state_dir: Some(real_data.join("state")),
                        install_icons: None,
                    },
                )
                .unwrap(),
                _ => unreachable!(),
            };
            paths.ensure_dirs().unwrap();
            let _daemon_lock = InstanceLock::acquire_daemon(&paths).unwrap();
            let _ui_lock = InstanceLock::acquire_ui(&paths).unwrap();

            let other_data = paths.data_dir().join("other.txt");
            std_fs::write(&other_data, b"x").unwrap();
            let other_runtime = paths.runtime_dir().join("generated").join("config.json");
            std_fs::create_dir_all(other_runtime.parent().unwrap()).unwrap();
            std_fs::write(&other_runtime, b"{}").unwrap();
            let outside = root.join("outside");
            std_fs::create_dir_all(&outside).unwrap();
            let outside_file = outside.join("marker");
            std_fs::write(&outside_file, b"keep").unwrap();
            let link = paths.data_dir().join("link");
            std::os::unix::fs::symlink(&outside, &link).unwrap();

            reset_instance(&paths, &AppProfile::Test, false).unwrap();

            for path in lock_files(&paths) {
                assert!(
                    path.exists(),
                    "{} must survive nested reset ({alias})",
                    path.display()
                );
            }
            assert!(paths.runtime_dir().is_dir(), "{alias}");
            assert!(!other_data.exists(), "{alias}");
            assert!(!other_runtime.exists(), "{alias}");
            assert!(!link.exists(), "{alias}");
            assert!(outside_file.exists(), "{alias}");
            match InstanceLock::acquire_daemon(&paths).err() {
                Some(InstanceError::LockHeld { .. }) => {}
                other => panic!("expected LockHeld after nested reset ({alias}), got {other:?}"),
            }
            match InstanceLock::acquire_ui(&paths).err() {
                Some(InstanceError::LockHeld { .. }) => {}
                other => panic!("expected UI LockHeld after nested reset ({alias}), got {other:?}"),
            }
        }
    }

    #[test]
    fn test_instance_lock_already_held() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        let _lock1 = InstanceLock::acquire_daemon(&paths).unwrap();

        let result = InstanceLock::acquire_daemon(&paths);
        match result.err() {
            Some(InstanceError::LockHeld { pid, .. }) => {
                assert_eq!(
                    pid,
                    Some(std::process::id()),
                    "holder PID must come from the lock companion file"
                )
            }
            Some(other) => panic!("expected LockHeld, got {other:?}"),
            None => panic!("second acquire unexpectedly succeeded"),
        }

        let restored = InstanceStamp::load_or_create(&paths).unwrap();
        assert_eq!(
            restored.last_started_pid, 4242,
            "contention must not overwrite the holder stamp"
        );
    }

    #[test]
    fn test_instance_lock_holder_pid_prefers_companion_over_stamp() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _lock1 = InstanceLock::acquire_daemon(&paths).unwrap();

        // Companion and stamp disagree: the companion travels with the lock
        // and must win.
        std_fs::write(holder_pid_path(&paths.instance_lock_path()), b"9999").unwrap();
        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        let err = InstanceLock::acquire_daemon(&paths)
            .err()
            .expect("second acquire must fail");
        match err {
            InstanceError::LockHeld {
                pid: Some(9999), ..
            } => {}
            other => panic!("expected LockHeld with companion pid, got {other:?}"),
        }
    }

    #[test]
    fn test_instance_lock_holder_pid_falls_back_to_stamp_without_companion() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _lock1 = InstanceLock::acquire_daemon(&paths).unwrap();

        // Holders written before the companion existed leave no .pid file.
        std_fs::remove_file(holder_pid_path(&paths.instance_lock_path())).unwrap();
        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        let err = InstanceLock::acquire_daemon(&paths)
            .err()
            .expect("second acquire must fail");
        match err {
            InstanceError::LockHeld {
                pid: Some(4242), ..
            } => {}
            other => panic!("expected LockHeld with stamp pid, got {other:?}"),
        }
    }

    #[test]
    fn test_instance_lock_missing_stamp_reports_unknown_pid() {
        let (_tmp, paths) = test_paths();
        let _lock1 = InstanceLock::acquire_daemon(&paths).unwrap();
        // Neither companion nor stamp carries holder identity.
        std_fs::remove_file(holder_pid_path(&paths.instance_lock_path())).unwrap();

        let err = InstanceLock::acquire_daemon(&paths)
            .err()
            .expect("second acquire must fail");
        match &err {
            InstanceError::LockHeld { pid, .. } => {
                assert_eq!(*pid, None, "missing stamp must not report caller PID");
            }
            other => panic!("expected LockHeld, got {other:?}"),
        }
        assert!(err.to_string().contains("PID unknown"), "{err}");
    }

    #[test]
    fn daemon_and_ui_locks_contend_independently() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let daemon = InstanceLock::acquire_daemon(&paths).unwrap();
        let ui = InstanceLock::acquire_ui(&paths).unwrap();

        match InstanceLock::acquire_daemon(&paths).err() {
            Some(InstanceError::LockHeld { pid, .. }) => {
                assert_eq!(pid, Some(std::process::id()));
            }
            other => panic!("daemon lock must stay held, got {other:?}"),
        }
        match InstanceLock::acquire_ui(&paths).err() {
            Some(InstanceError::LockHeld { pid, .. }) => {
                assert_eq!(pid, Some(std::process::id()));
            }
            other => panic!("UI lock must stay held, got {other:?}"),
        }

        drop(ui);
        let ui = InstanceLock::acquire_ui(&paths).expect("UI lock releases alone");
        assert!(matches!(
            InstanceLock::acquire_daemon(&paths),
            Err(InstanceError::LockHeld { .. })
        ));

        drop(daemon);
        let _daemon = InstanceLock::acquire_daemon(&paths).expect("daemon lock releases");
        drop(ui);
    }

    #[test]
    fn ui_lock_holder_is_isolated_from_daemon_stamp() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        let _daemon = InstanceLock::acquire_daemon(&paths).unwrap();
        let _ui = InstanceLock::acquire_ui(&paths).unwrap();
        std_fs::remove_file(holder_pid_path(&paths.instance_lock_path())).unwrap();
        std_fs::remove_file(holder_pid_path(&paths.ui_lock_path())).unwrap();

        match InstanceLock::acquire_ui(&paths).err() {
            Some(InstanceError::LockHeld { pid, .. }) => {
                assert_eq!(pid, None, "UI lock must not adopt the daemon stamp pid")
            }
            other => panic!("expected LockHeld, got {other:?}"),
        }
        match InstanceLock::acquire_daemon(&paths).err() {
            Some(InstanceError::LockHeld { pid, .. }) => {
                assert_eq!(pid, Some(4242), "daemon lock keeps stamp fallback")
            }
            other => panic!("expected LockHeld, got {other:?}"),
        }
        assert_eq!(read_lock_holder(&paths, &paths.ui_lock_path()), None);
        assert_eq!(
            read_lock_holder(&paths, &paths.instance_lock_path()),
            Some(4242)
        );
    }

    #[test]
    fn ui_lock_holder_prefers_ui_companion() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _ui = InstanceLock::acquire_ui(&paths).unwrap();

        std_fs::write(holder_pid_path(&paths.ui_lock_path()), b"9999").unwrap();
        let mut stamp = InstanceStamp::load_or_create(&paths).unwrap();
        stamp.last_started_pid = 4242;
        stamp.save_to(&paths.instance_stamp_path()).unwrap();

        let err = InstanceLock::acquire_ui(&paths)
            .err()
            .expect("second acquire must fail");
        match err {
            InstanceError::LockHeld {
                pid: Some(9999), ..
            } => {}
            other => panic!("expected LockHeld with UI companion pid, got {other:?}"),
        }
    }

    #[test]
    fn test_instance_lock_released_on_drop() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        {
            let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
        }

        let lock2 = InstanceLock::acquire_daemon(&paths);
        assert!(lock2.is_ok());
    }

    #[test]
    fn test_record_lock_holder_rewrites_companion_after_wipe() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _lock = InstanceLock::acquire_daemon(&paths).unwrap();
        let companion = holder_pid_path(&paths.instance_lock_path());
        std_fs::remove_file(&companion).unwrap();

        record_lock_holder(&paths).unwrap();

        let content = std_fs::read_to_string(&companion).unwrap();
        assert_eq!(content.trim(), std::process::id().to_string());
    }

    #[test]
    fn test_record_lock_holder_refuses_without_lock_file() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        assert!(record_lock_holder(&paths).is_err());
        assert!(!holder_pid_path(&paths.instance_lock_path()).exists());
    }

    #[test]
    fn record_ui_lock_holder_rewrites_ui_companion_after_wipe() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();
        let _ui = InstanceLock::acquire_ui(&paths).unwrap();
        let companion = holder_pid_path(&paths.ui_lock_path());
        std_fs::remove_file(&companion).unwrap();

        record_ui_lock_holder(&paths).unwrap();

        let content = std_fs::read_to_string(&companion).unwrap();
        assert_eq!(content.trim(), std::process::id().to_string());
        assert!(!holder_pid_path(&paths.instance_lock_path()).exists());
    }

    #[test]
    fn record_ui_lock_holder_refuses_without_lock_file() {
        let (_tmp, paths) = test_paths();
        paths.ensure_dirs().unwrap();

        assert!(record_ui_lock_holder(&paths).is_err());
        assert!(!holder_pid_path(&paths.ui_lock_path()).exists());
    }

    #[test]
    fn map_flock_error_distinguishes_contention_from_io() {
        assert!(matches!(
            map_flock_error(nix::errno::Errno::EWOULDBLOCK),
            InstanceError::LockHeld { .. }
        ));
        assert!(matches!(
            map_flock_error(nix::errno::Errno::EBADF),
            InstanceError::Io(_)
        ));
        assert!(matches!(
            map_flock_error(nix::errno::Errno::EINTR),
            InstanceError::Io(_)
        ));
    }
}
