use std::collections::BTreeSet;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use v2ray_rs_core::cli::PathOverrides;
use v2ray_rs_core::instance::{InstanceError, InstanceLock};
use v2ray_rs_core::persistence::{
    AppPaths, DAEMON_LOCK_FILE, SYSTEM_RUNTIME_DIR, SYSTEM_SOCKET_PARENT_DIR,
};
use v2ray_rs_core::profile::{AppProfile, StdEnv};

use crate::cli::{Args, Command};

const RECORD_FILE: &str = "import-backup.v1.json";
const RECORD_TMP_FILE: &str = "import-backup.v1.json.tmp";
const BACKUP_DIR: &str = "import-backup.v1";
const RECORD_VERSION: u32 = 1;
const IO_CHUNK: usize = 64 * 1024;
const MAX_RECORD_BYTES: u64 = 4 * 1024 * 1024;
const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;
const RECOVERY_RESTORE_TOKEN: &str = "recover-restore";
const RECOVERY_REMOVE_TOKEN: &str = "recover-remove";

type Owner = Option<(u32, u32)>;

#[derive(Debug)]
enum ImportError {
    Refused(String),
    Io(String),
}

impl ImportError {
    fn refused(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }

    fn io(context: impl AsRef<str>, err: std::io::Error) -> Self {
        Self::Io(format!("{}: {err}", context.as_ref()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ImportRecord {
    version: u32,
    entries: Vec<ImportEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ImportEntry {
    target: PathBuf,
    sha256: String,
    backup_path: Option<PathBuf>,
    backup_sha256: Option<String>,
    original_mode: Option<u32>,
    original_uid: Option<u32>,
    original_gid: Option<u32>,
    #[serde(default)]
    replaced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Settings,
    Subscriptions,
    ManualNodes,
    RoutingRules,
    Latency,
    Blob,
    Preset,
}

#[derive(Debug, Clone)]
struct PlannedFile {
    source: PathBuf,
    target: PathBuf,
    kind: FileKind,
}

struct StagedFile {
    parent: File,
    parent_path: PathBuf,
    stage_name: OsString,
    final_name: OsString,
    target_path: PathBuf,
}

struct RecordWriteError {
    error: ImportError,
    published: bool,
}

impl RecordWriteError {
    fn unpublished(error: ImportError) -> Self {
        Self {
            error,
            published: false,
        }
    }
}

#[derive(Default)]
struct BackupState {
    dir: Option<File>,
    created_dir: bool,
    names: Vec<OsString>,
}

impl BackupState {
    fn ensure_dir(&mut self, state_fd: &File, owner: Owner) -> Result<(), ImportError> {
        if self.dir.is_some() {
            return Ok(());
        }
        let existed = stat_at_opt(state_fd, OsStr::new(BACKUP_DIR))?.is_some();
        let dir = open_dir_child(state_fd, OsStr::new(BACKUP_DIR), true, owner)?
            .ok_or_else(|| ImportError::Io("target backup directory unavailable".to_string()))?;
        if !existed {
            self.created_dir = true;
        }
        self.dir = Some(dir);
        ensure_private_dir(
            self.dir.as_ref().expect("backup directory initialized"),
            "target import backup directory",
        )?;
        Ok(())
    }

    fn cleanup_unpublished(&mut self, state_fd: &File) {
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        let mut removed = false;
        for name in &self.names {
            if unlink_at(dir, name, 0).is_ok() {
                removed = true;
            }
        }
        if removed {
            let _ = sync_fd(dir, "sync target import backup directory");
        }
        if self.created_dir {
            let _ = unlink_at(state_fd, OsStr::new(BACKUP_DIR), libc::AT_REMOVEDIR);
            let _ = sync_fd(state_fd, "sync target state directory");
        }
    }

    fn remove_after_record(&mut self, state_fd: &File) {
        if let Some(dir) = self.dir.as_ref() {
            let mut removed = false;
            for name in &self.names {
                if unlink_at(dir, name, 0).is_ok() {
                    removed = true;
                }
            }
            if removed {
                let _ = sync_fd(dir, "sync target import backup directory");
            }
        }
        let _ = unlink_at(state_fd, OsStr::new(BACKUP_DIR), libc::AT_REMOVEDIR);
        let _ = sync_fd(state_fd, "sync target state directory");
    }
}

struct TargetPaths {
    app: AppPaths,
    config_dir: PathBuf,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    runtime_dir: PathBuf,
    state_dir: PathBuf,
    settings_path: PathBuf,
    subscriptions_path: PathBuf,
    custom_nodes_path: PathBuf,
    routing_rules_path: PathBuf,
    latency_path: PathBuf,
    blobs_dir: PathBuf,
    presets_dir: PathBuf,
    record_path: PathBuf,
    backup_dir: PathBuf,
}

struct SourcePaths {
    config_dir: PathBuf,
    data_dir: PathBuf,
    state_dir: PathBuf,
    runtime_dir: PathBuf,
    lock_path: PathBuf,
}

struct ImportOptions {
    source_config: Option<PathBuf>,
    source_data: Option<PathBuf>,
    source_state: Option<PathBuf>,
    source_runtime: Option<PathBuf>,
    force: bool,
    recover: bool,
}

pub fn run(args: &Args) -> Result<i32, String> {
    let Some(Command::ImportUserData {
        source_config,
        source_data,
        source_state,
        source_runtime,
        force,
        recover,
    }) = &args.command
    else {
        return Err("import-user-data command is required".to_string());
    };
    let options = ImportOptions {
        source_config: source_config.clone(),
        source_data: source_data.clone(),
        source_state: source_state.clone(),
        source_runtime: source_runtime.clone(),
        force: *force,
        recover: *recover,
    };
    match execute_import(args, options) {
        Ok(warnings) => {
            for warning in warnings {
                eprintln!("v2ray-rsd: {warning}");
            }
            Ok(0)
        }
        Err(ImportError::Refused(message)) => {
            eprintln!("v2ray-rsd: {message}");
            Ok(2)
        }
        Err(ImportError::Io(message)) => Err(message),
    }
}

pub fn startup_gate(paths: &AppPaths) -> Result<(), String> {
    let record = paths.state_dir().join(RECORD_FILE);
    match std::fs::symlink_metadata(&record) {
        Ok(_) => Err(format!(
            "import recovery is pending at {}; run `v2ray-rsd import-user-data --recover` before starting",
            record.display()
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "inspect import recovery record {}: {err}",
            record.display()
        )),
    }
}

fn ensure_production_profile(args: &Args) -> Result<(), ImportError> {
    let requested = match &args.profile {
        Some(profile) => Some(profile.clone()),
        None => match std::env::var("V2RAY_RS_PROFILE") {
            Ok(value) if !value.is_empty() => Some(value),
            _ => None,
        },
    };
    if let Some(profile) = requested {
        let parsed = AppProfile::parse(&profile)
            .map_err(|err| ImportError::refused(format!("invalid profile: {err}")))?;
        if parsed != AppProfile::Production {
            return Err(ImportError::refused(format!(
                "import-user-data targets the production system workspace; profile {profile} is not allowed"
            )));
        }
        return Ok(());
    }
    let env_profile_empty = std::env::var("V2RAY_RS_PROFILE")
        .map(|value| value.is_empty())
        .unwrap_or(true);
    if args.profile.is_none()
        && env_profile_empty
        && std::env::var("V2RAY_RS_DEV").is_ok_and(|value| !value.is_empty())
    {
        return Err(ImportError::refused(
            "import-user-data targets the production system workspace; the development profile is not allowed",
        ));
    }
    Ok(())
}

fn execute_import(args: &Args, options: ImportOptions) -> Result<Vec<String>, ImportError> {
    ensure_production_profile(args)?;
    if options.recover {
        let target = resolve_target(args)?;
        preflight_target_paths(&target)?;
        return recover_import(&target);
    }

    let target = resolve_target(args)?;
    let source = resolve_source(&options)?;
    validate_roots(&source, &target)?;
    preflight_source_paths(&source)?;
    preflight_target_paths(&target)?;
    let source_uid = validate_source_lock(&source)?;

    let _source_lock = acquire_source_lock(&source)?;
    let planned = scan_source(&source, &target, source_uid)?;
    let owner = target_owner(&target)?;
    validate_target_preflight(&target, &planned, options.force, owner)?;

    let _target_lock = lock_target_workspace(&target, owner)?;
    validate_target_preflight(&target, &planned, options.force, owner)?;

    copy_into_target(&target, &source, &planned, owner, source_uid)?;
    Ok(Vec::new())
}

fn resolve_target(args: &Args) -> Result<TargetPaths, ImportError> {
    let cli = args.cli_paths();
    let overrides = PathOverrides::resolve(&cli, &StdEnv);
    let app = AppPaths::for_system(&overrides)
        .map_err(|err| ImportError::refused(format!("resolve target system paths: {err}")))?;

    let config_dir = normalize_root("target config directory", app.config_dir())?;
    let data_dir = normalize_root("target data directory", app.data_dir())?;
    let cache_dir = normalize_root("target cache directory", app.cache_dir())?;
    let runtime_dir = normalize_root("target runtime directory", app.runtime_dir())?;
    let state_dir = normalize_root("target state directory", app.state_dir())?;

    let settings_path = config_dir.join("settings.toml");
    let subscriptions_path = data_dir.join("subscriptions.json");
    let custom_nodes_path = data_dir.join("custom_nodes.json");
    let routing_rules_path = data_dir.join("routing_rules.json");
    let latency_path = state_dir.join("latency_snapshot.json");
    let blobs_dir = data_dir.join("subscriptions");
    let presets_dir = data_dir.join("presets");
    let record_path = state_dir.join(RECORD_FILE);
    let backup_dir = state_dir.join(BACKUP_DIR);

    Ok(TargetPaths {
        app,
        config_dir,
        data_dir,
        cache_dir,
        runtime_dir,
        state_dir,
        settings_path,
        subscriptions_path,
        custom_nodes_path,
        routing_rules_path,
        latency_path,
        blobs_dir,
        presets_dir,
        record_path,
        backup_dir,
    })
}

fn resolve_source(options: &ImportOptions) -> Result<SourcePaths, ImportError> {
    let config = options.source_config.as_ref().ok_or_else(|| {
        ImportError::refused("import requires --source-config, --source-data and --source-state")
    })?;
    let data = options.source_data.as_ref().ok_or_else(|| {
        ImportError::refused("import requires --source-config, --source-data and --source-state")
    })?;
    let state = options.source_state.as_ref().ok_or_else(|| {
        ImportError::refused("import requires --source-config, --source-data and --source-state")
    })?;

    let config_dir = normalize_root("source config directory", config)?;
    let data_dir = normalize_root("source data directory", data)?;
    let state_dir = normalize_root("source state directory", state)?;

    let runtime_dir = match &options.source_runtime {
        Some(runtime) => normalize_root("source runtime directory", runtime)?,
        None => default_source_runtime(&config_dir, &data_dir, &state_dir)?,
    };
    let lock_path = runtime_dir.join(DAEMON_LOCK_FILE);

    Ok(SourcePaths {
        config_dir,
        data_dir,
        state_dir,
        runtime_dir,
        lock_path,
    })
}

fn default_source_runtime(
    config: &Path,
    data: &Path,
    state: &Path,
) -> Result<PathBuf, ImportError> {
    let config_name = config.file_name().and_then(OsStr::to_str);
    let data_name = data.file_name().and_then(OsStr::to_str);
    let state_name = state.file_name().and_then(OsStr::to_str);

    let common_parent = config.parent();
    if config_name == Some("config")
        && data_name == Some("data")
        && state_name == Some("state")
        && common_parent.is_some()
        && common_parent == data.parent()
        && common_parent == state.parent()
        && let Some(parent) = common_parent
    {
        return Ok(parent.join("runtime"));
    }

    let common_qualifier = match (config_name, data_name) {
        (Some(config_name), Some(data_name))
            if config_name == data_name && qualifier_profile(config_name).is_some() =>
        {
            Some(config_name)
        }
        _ => None,
    };
    if let Some(qualifier) = common_qualifier {
        let state_matches = state_name == Some(qualifier);
        let state_fallback = state == data.join("state");
        if state_matches || state_fallback {
            return infer_qualifier_runtime(qualifier, data);
        }
    }

    Err(ImportError::refused(format!(
        "cannot resolve the source profile runtime from {}, {} and {}; pass --source-runtime",
        config.display(),
        data.display(),
        state.display()
    )))
}

fn infer_qualifier_runtime(qualifier: &str, data: &Path) -> Result<PathBuf, ImportError> {
    let fallback = data.join("runtime");
    let Some(base) = xdg_runtime_base() else {
        return Ok(fallback);
    };
    let inferred = base.join(qualifier);
    if inferred != fallback {
        let inferred_lock = source_lock_exists(&inferred)?;
        let fallback_lock = source_lock_exists(&fallback)?;
        if inferred_lock && fallback_lock {
            return Err(ImportError::refused(format!(
                "source instance lock is ambiguous between {} and {}; pass --source-runtime",
                inferred.join(DAEMON_LOCK_FILE).display(),
                fallback.join(DAEMON_LOCK_FILE).display()
            )));
        }
        if !inferred_lock && fallback_lock {
            return Err(ImportError::refused(format!(
                "source instance lock at {} does not match inferred runtime {}; pass --source-runtime",
                fallback.join(DAEMON_LOCK_FILE).display(),
                inferred.display()
            )));
        }
    }
    Ok(inferred)
}

fn source_lock_exists(runtime_dir: &Path) -> Result<bool, ImportError> {
    let lock_path = runtime_dir.join(DAEMON_LOCK_FILE);
    match std::fs::symlink_metadata(&lock_path) {
        Ok(_) => Ok(true),
        Err(err)
            if err.kind() == std::io::ErrorKind::NotFound
                || err.raw_os_error() == Some(libc::ENOTDIR) =>
        {
            Ok(false)
        }
        Err(err) => Err(ImportError::io(
            format!("inspect source instance lock {}", lock_path.display()),
            err,
        )),
    }
}

fn xdg_runtime_base() -> Option<PathBuf> {
    let value = std::env::var_os("XDG_RUNTIME_DIR")?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn qualifier_profile(qualifier: &str) -> Option<AppProfile> {
    let suffix = qualifier.strip_prefix("v2ray-rs")?;
    let profile = match suffix {
        "" => AppProfile::Production,
        "-dev" => AppProfile::Development,
        "-test" => AppProfile::Test,
        rest if rest.starts_with('-') => AppProfile::parse(&rest[1..]).ok()?,
        _ => return None,
    };
    (profile.qualifier() == qualifier).then_some(profile)
}

fn normalize_root(label: &str, path: &Path) -> Result<PathBuf, ImportError> {
    let bytes = path.as_os_str().as_bytes();
    if !path.is_absolute() {
        return Err(ImportError::refused(format!(
            "{label} {} must be absolute",
            path.display()
        )));
    }
    if bytes.contains(&0) {
        return Err(ImportError::refused(format!("{label} contains a NUL byte")));
    }
    let mut normalized = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(ImportError::refused(format!(
                    "{label} {} must not contain '..' components",
                    path.display()
                )));
            }
            Component::Prefix(_) => {
                return Err(ImportError::refused(format!(
                    "{label} {} has an unsupported prefix",
                    path.display()
                )));
            }
        }
    }
    if normalized == Path::new("/") {
        return Err(ImportError::refused(format!(
            "{label} must not be the filesystem root"
        )));
    }
    Ok(normalized)
}

fn validate_roots(source: &SourcePaths, target: &TargetPaths) -> Result<(), ImportError> {
    let source_roots: Vec<(&'static str, PathBuf)> = vec![
        ("source config", source.config_dir.clone()),
        ("source data", source.data_dir.clone()),
        ("source state", source.state_dir.clone()),
        ("source runtime", source.runtime_dir.clone()),
    ];
    let target_roots: Vec<(&'static str, PathBuf)> = vec![
        ("target config", target.config_dir.clone()),
        ("target data", target.data_dir.clone()),
        ("target cache", target.cache_dir.clone()),
        ("target runtime", target.runtime_dir.clone()),
        ("target state", target.state_dir.clone()),
    ];

    for first in 0..source_roots.len() {
        for second in first + 1..source_roots.len() {
            if is_exact_source_fallback(
                &source_roots[first],
                &source_roots[second],
                &source.data_dir,
            ) {
                continue;
            }
            reject_overlap(&source_roots[first], &source_roots[second])?;
        }
    }
    for source_root in &source_roots {
        for target_root in &target_roots {
            reject_overlap(source_root, target_root)?;
        }
    }
    Ok(())
}

fn is_exact_source_fallback(
    first: &(&'static str, PathBuf),
    second: &(&'static str, PathBuf),
    data_dir: &Path,
) -> bool {
    let mut labels = [first.0, second.0];
    labels.sort_unstable();
    match labels {
        ["source data", "source runtime"] => {
            let runtime = if first.0 == "source runtime" {
                &first.1
            } else {
                &second.1
            };
            runtime == &data_dir.join("runtime")
        }
        ["source data", "source state"] => {
            let state = if first.0 == "source state" {
                &first.1
            } else {
                &second.1
            };
            state == &data_dir.join("state")
        }
        _ => false,
    }
}

fn reject_overlap(
    first: &(&'static str, PathBuf),
    second: &(&'static str, PathBuf),
) -> Result<(), ImportError> {
    if first.1 == second.1 || first.1.starts_with(&second.1) || second.1.starts_with(&first.1) {
        return Err(ImportError::refused(format!(
            "{} ({}) and {} ({}) overlap; import roots must not be equal or nested",
            first.0,
            first.1.display(),
            second.0,
            second.1.display()
        )));
    }
    Ok(())
}

fn preflight_source_paths(source: &SourcePaths) -> Result<(), ImportError> {
    for (label, path) in [
        ("source config", &source.config_dir),
        ("source data", &source.data_dir),
        ("source state", &source.state_dir),
        ("source runtime", &source.runtime_dir),
        (
            "source subscription blobs",
            &source.data_dir.join("subscriptions"),
        ),
        ("source presets", &source.data_dir.join("presets")),
    ] {
        validate_existing_chain(label, path)?;
    }
    Ok(())
}

fn preflight_target_paths(target: &TargetPaths) -> Result<(), ImportError> {
    for (label, path) in [
        ("target config", &target.config_dir),
        ("target data", &target.data_dir),
        ("target cache", &target.cache_dir),
        ("target runtime", &target.runtime_dir),
        ("target state", &target.state_dir),
        ("target subscription blobs", &target.blobs_dir),
        ("target presets", &target.presets_dir),
    ] {
        validate_existing_chain(label, path)?;
    }
    Ok(())
}

fn validate_existing_chain(role: &str, path: &Path) -> Result<(), ImportError> {
    let euid = unsafe { libc::geteuid() };
    let parts: Vec<&OsStr> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    let mut current = PathBuf::from("/");
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let meta = match std::fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => {
                return Err(ImportError::io(
                    format!("inspect {role} path {}", current.display()),
                    err,
                ));
            }
        };
        validate_dir_metadata(role, &current, &meta, euid, index + 1 == parts.len())?;
    }
    Ok(())
}

fn validate_dir_metadata(
    role: &str,
    path: &Path,
    meta: &std::fs::Metadata,
    euid: u32,
    is_final: bool,
) -> Result<(), ImportError> {
    if meta.file_type().is_symlink() {
        return Err(ImportError::refused(format!(
            "{role} path component {} must not be a symlink",
            path.display()
        )));
    }
    if !meta.file_type().is_dir() {
        return Err(ImportError::refused(format!(
            "{role} path component {} is not a directory",
            path.display()
        )));
    }
    let uid = meta.uid();
    if euid != 0 && uid != euid && uid != 0 {
        return Err(ImportError::refused(format!(
            "{role} directory {} is owned by uid {uid}, expected {euid} or 0",
            path.display()
        )));
    }
    let mode = meta.mode();
    if mode & 0o022 != 0 {
        let sticky_root = uid == 0 && (mode & 0o1000 != 0) && !is_final;
        if !sticky_root {
            return Err(ImportError::refused(format!(
                "{role} directory {} must not be group- or world-writable",
                path.display()
            )));
        }
    }
    Ok(())
}

fn validate_source_lock(source: &SourcePaths) -> Result<u32, ImportError> {
    let runtime_meta = std::fs::symlink_metadata(&source.runtime_dir).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ImportError::refused(format!(
                "source runtime directory {} does not exist; pass --source-runtime",
                source.runtime_dir.display()
            ))
        } else {
            ImportError::io(
                format!(
                    "inspect source runtime directory {}",
                    source.runtime_dir.display()
                ),
                err,
            )
        }
    })?;
    let euid = unsafe { libc::geteuid() };
    validate_dir_metadata(
        "source runtime",
        &source.runtime_dir,
        &runtime_meta,
        euid,
        true,
    )?;

    let lock_uid = match std::fs::symlink_metadata(&source.lock_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(ImportError::refused(format!(
                    "source instance lock {} is not a safe regular file",
                    source.lock_path.display()
                )));
            }
            if euid != 0 && meta.uid() != euid {
                return Err(ImportError::refused(format!(
                    "source instance lock {} is not owned by the current user",
                    source.lock_path.display()
                )));
            }
            meta.uid()
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ImportError::refused(format!(
                "source instance lock {} is missing; start and stop the source workspace first",
                source.lock_path.display()
            )));
        }
        Err(err) => {
            return Err(ImportError::io(
                format!(
                    "inspect source instance lock {}",
                    source.lock_path.display()
                ),
                err,
            ));
        }
    };

    if euid == 0 {
        if runtime_meta.uid() != lock_uid {
            return Err(ImportError::refused(format!(
                "source runtime directory {} is owned by uid {}, expected source instance lock owner uid {lock_uid}",
                source.runtime_dir.display(),
                runtime_meta.uid()
            )));
        }
        for (role, path) in [
            ("source config", &source.config_dir),
            ("source data", &source.data_dir),
            ("source state", &source.state_dir),
        ] {
            match std::fs::symlink_metadata(path) {
                Ok(meta) => {
                    if meta.uid() != lock_uid {
                        return Err(ImportError::refused(format!(
                            "{role} directory {} is owned by uid {}, expected source instance lock owner uid {lock_uid}",
                            path.display(),
                            meta.uid()
                        )));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(ImportError::io(
                        format!("inspect {role} directory {}", path.display()),
                        err,
                    ));
                }
            }
        }
    }
    Ok(lock_uid)
}

fn acquire_source_lock(source: &SourcePaths) -> Result<InstanceLock, ImportError> {
    InstanceLock::acquire_existing_readonly(&source.runtime_dir).map_err(|err| match err {
        InstanceError::LockHeld { .. } => ImportError::refused(format!(
            "source workspace is active ({} is locked)",
            source.lock_path.display()
        )),
        InstanceError::UnsafeRuntimeDir(path) | InstanceError::UnsafeLockFile(path) => {
            ImportError::refused(format!(
                "source workspace lock is unsafe: {}",
                path.display()
            ))
        }
        InstanceError::Io(io_err) if io_err.kind() == std::io::ErrorKind::NotFound => {
            ImportError::refused(format!(
                "source instance lock {} is missing",
                source.lock_path.display()
            ))
        }
        other => ImportError::Io(format!("acquire source lock: {other}")),
    })
}

fn target_owner(target: &TargetPaths) -> Result<Owner, ImportError> {
    let euid = unsafe { libc::geteuid() };
    let config_meta = existing_target_dir_metadata("config", &target.config_dir)?;
    if euid == 0 && config_meta.is_none() {
        return Err(ImportError::refused(format!(
            "target config directory {} must exist to verify service ownership when running as root",
            target.config_dir.display()
        )));
    }

    let mut reference = config_meta.as_ref().map(|meta| (meta.uid(), meta.gid()));
    for (role, path) in [
        ("data", &target.data_dir),
        ("state", &target.state_dir),
        ("runtime", &target.runtime_dir),
    ] {
        let Some(meta) = existing_target_dir_metadata(role, path)? else {
            continue;
        };
        let current = (meta.uid(), meta.gid());
        match reference {
            Some(expected) if current != expected => {
                return Err(ImportError::refused(format!(
                    "target {role} directory {} ownership {}:{} does not match target config ownership {}:{}",
                    path.display(),
                    current.0,
                    current.1,
                    expected.0,
                    expected.1
                )));
            }
            Some(_) => {}
            None => reference = Some(current),
        }
    }

    Ok(if euid == 0 { reference } else { None })
}

fn existing_target_dir_metadata(
    role: &str,
    path: &Path,
) -> Result<Option<std::fs::Metadata>, ImportError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(ImportError::refused(format!(
                    "target {role} directory {} is not a real directory",
                    path.display()
                )));
            }
            Ok(Some(meta))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ImportError::io(
            format!("inspect target {role} directory {}", path.display()),
            err,
        )),
    }
}

fn acquire_target_lock(target: &TargetPaths, owner: Owner) -> Result<InstanceLock, ImportError> {
    InstanceLock::acquire_preserving_owner(&target.app, owner).map_err(|err| match err {
        InstanceError::LockHeld { .. } => ImportError::refused(format!(
            "target workspace is active ({} is locked)",
            target.app.runtime_dir().join(DAEMON_LOCK_FILE).display()
        )),
        InstanceError::UnsafeRuntimeDir(path) | InstanceError::UnsafeLockFile(path) => {
            ImportError::refused(format!(
                "target workspace lock is unsafe: {}",
                path.display()
            ))
        }
        other => ImportError::Io(format!("acquire target lock: {other}")),
    })
}

fn lock_target_workspace(target: &TargetPaths, owner: Owner) -> Result<InstanceLock, ImportError> {
    let runtime_fd = open_target_runtime_dir(target, owner)?;
    let lock = acquire_target_lock(target, owner)?;
    ensure_private_dir(&runtime_fd, "target runtime directory")?;
    drop(runtime_fd);
    Ok(lock)
}

fn open_target_runtime_dir(target: &TargetPaths, owner: Owner) -> Result<File, ImportError> {
    if target.runtime_dir == Path::new(SYSTEM_RUNTIME_DIR) {
        let parent_path = Path::new(SYSTEM_SOCKET_PARENT_DIR);
        let parent = open_dir_abs(parent_path, false, None)?.ok_or_else(|| {
            ImportError::refused(format!(
                "target socket parent directory {} must be provisioned before import",
                parent_path.display()
            ))
        })?;
        let name = target.runtime_dir.file_name().ok_or_else(|| {
            ImportError::Io("target runtime directory has no file name".to_string())
        })?;
        return open_dir_child(&parent, name, true, owner)?
            .ok_or_else(|| ImportError::Io("target runtime directory unavailable".to_string()));
    }
    open_dir_abs(&target.runtime_dir, true, owner)?
        .ok_or_else(|| ImportError::Io("target runtime directory unavailable".to_string()))
}

fn scan_source(
    source: &SourcePaths,
    target: &TargetPaths,
    source_uid: u32,
) -> Result<Vec<PlannedFile>, ImportError> {
    let mut planned = Vec::new();

    if let Some(config_fd) = open_dir_abs(&source.config_dir, false, None)? {
        push_named_file(
            SourceDir {
                fd: &config_fd,
                path: &source.config_dir,
            },
            "source config",
            "settings.toml",
            &target.settings_path,
            FileKind::Settings,
            source_uid,
            &mut planned,
        )?;
    }

    if let Some(data_fd) = open_dir_abs(&source.data_dir, false, None)? {
        for (name, target_path, kind) in [
            (
                "subscriptions.json",
                &target.subscriptions_path,
                FileKind::Subscriptions,
            ),
            (
                "custom_nodes.json",
                &target.custom_nodes_path,
                FileKind::ManualNodes,
            ),
            (
                "routing_rules.json",
                &target.routing_rules_path,
                FileKind::RoutingRules,
            ),
        ] {
            push_named_file(
                SourceDir {
                    fd: &data_fd,
                    path: &source.data_dir,
                },
                "source data",
                name,
                target_path,
                kind,
                source_uid,
                &mut planned,
            )?;
        }
        scan_source_subdir(
            SourceDir {
                fd: &data_fd,
                path: &source.data_dir,
            },
            "source subscription blobs",
            "subscriptions",
            &target.blobs_dir,
            FileKind::Blob,
            source_uid,
            &mut planned,
        )?;
        scan_source_subdir(
            SourceDir {
                fd: &data_fd,
                path: &source.data_dir,
            },
            "source presets",
            "presets",
            &target.presets_dir,
            FileKind::Preset,
            source_uid,
            &mut planned,
        )?;
    }

    if let Some(state_fd) = open_dir_abs(&source.state_dir, false, None)? {
        push_named_file(
            SourceDir {
                fd: &state_fd,
                path: &source.state_dir,
            },
            "source state",
            "latency_snapshot.json",
            &target.latency_path,
            FileKind::Latency,
            source_uid,
            &mut planned,
        )?;
    }

    Ok(planned)
}

struct SourceDir<'a> {
    fd: &'a File,
    path: &'a Path,
}

fn push_named_file(
    dir: SourceDir<'_>,
    role: &str,
    name: &str,
    target_path: &Path,
    kind: FileKind,
    source_uid: u32,
    planned: &mut Vec<PlannedFile>,
) -> Result<(), ImportError> {
    let name_os = OsStr::new(name);
    let Some(stat) = stat_at_opt(dir.fd, name_os)? else {
        return Ok(());
    };
    let source_path = dir.path.join(name);
    validate_regular_source(role, &source_path, &stat, source_uid)?;
    planned.push(PlannedFile {
        source: source_path,
        target: target_path.to_path_buf(),
        kind,
    });
    Ok(())
}

fn scan_source_subdir(
    data_dir: SourceDir<'_>,
    role: &str,
    subdir_name: &str,
    target_dir: &Path,
    kind: FileKind,
    source_uid: u32,
    planned: &mut Vec<PlannedFile>,
) -> Result<(), ImportError> {
    let Some(subdir) = open_dir_child(data_dir.fd, OsStr::new(subdir_name), false, None)? else {
        return Ok(());
    };
    for name in list_dir_names(&subdir)? {
        let Some(stat) = stat_at_opt(&subdir, &name)? else {
            continue;
        };
        let source_path = data_dir.path.join(subdir_name).join(&name);
        if is_symlink_mode(stat.st_mode) {
            return Err(ImportError::refused(format!(
                "{role} entry {} must not be a symlink",
                source_path.display()
            )));
        }
        if !is_regular_mode(stat.st_mode) {
            continue;
        }
        validate_regular_source(role, &source_path, &stat, source_uid)?;
        planned.push(PlannedFile {
            source: source_path,
            target: target_dir.join(&name),
            kind,
        });
    }
    Ok(())
}

fn validate_regular_source(
    role: &str,
    path: &Path,
    stat: &libc::stat,
    source_uid: u32,
) -> Result<(), ImportError> {
    if is_symlink_mode(stat.st_mode) {
        return Err(ImportError::refused(format!(
            "{role} path {} must not be a symlink",
            path.display()
        )));
    }
    if !is_regular_mode(stat.st_mode) {
        return Err(ImportError::refused(format!(
            "{role} path {} is not a regular file",
            path.display()
        )));
    }
    if stat.st_uid != source_uid {
        return Err(ImportError::refused(format!(
            "{role} file {} is owned by uid {}, expected source workspace owner uid {source_uid}",
            path.display(),
            stat.st_uid
        )));
    }
    if stat.st_nlink != 1 {
        return Err(ImportError::refused(format!(
            "{role} file {} must have a single link",
            path.display()
        )));
    }
    if stat.st_mode & 0o022 != 0 {
        return Err(ImportError::refused(format!(
            "{role} file {} must not be writable by other users",
            path.display()
        )));
    }
    if stat.st_size as u64 > MAX_BACKUP_BYTES {
        return Err(ImportError::Io(format!(
            "{role} file {} exceeds the {MAX_BACKUP_BYTES} byte limit",
            path.display()
        )));
    }
    Ok(())
}

fn validate_target_preflight(
    target: &TargetPaths,
    planned: &[PlannedFile],
    force: bool,
    owner: Owner,
) -> Result<(), ImportError> {
    match std::fs::symlink_metadata(&target.record_path) {
        Ok(_) => {
            return Err(ImportError::refused(format!(
                "import recovery is pending at {}; run `v2ray-rsd import-user-data --recover` first",
                target.record_path.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(ImportError::io(
                format!(
                    "inspect import recovery record {}",
                    target.record_path.display()
                ),
                err,
            ));
        }
    }

    if !force && target_has_files(target)? {
        return Err(ImportError::refused(
            "target workspace is not empty; pass --force to replace existing files",
        ));
    }

    for file in planned {
        let (parent_path, final_name) = split_parent_file(&file.target)?;
        let Some(parent) = open_dir_abs(parent_path, false, None)? else {
            continue;
        };
        let target_file = match open_read_at(&parent, final_name) {
            Ok(file) => file,
            Err(err) if err.raw_os_error() == Some(libc::ENOENT) => continue,
            Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                return Err(ImportError::refused(format!(
                    "target path {} must not be a symlink",
                    file.target.display()
                )));
            }
            Err(err) => {
                return Err(ImportError::Io(format!(
                    "open target path {}: {err}",
                    file.target.display()
                )));
            }
        };
        let _ = validate_safe_file(
            &target_file,
            "target",
            &file.target,
            owner,
            MAX_BACKUP_BYTES,
        )?;
    }
    Ok(())
}

fn target_has_files(target: &TargetPaths) -> Result<bool, ImportError> {
    let roots: [(&Path, &[&str]); 3] = [
        (&target.config_dir, &[]),
        (&target.data_dir, &["subscriptions", "presets"]),
        (&target.state_dir, &["logs"]),
    ];
    for (root, allowed_empty_dirs) in roots {
        let Some(dir) = open_dir_abs(root, false, None)? else {
            continue;
        };
        for name in list_dir_names(&dir)? {
            let Some(name_str) = name.to_str() else {
                return Ok(true);
            };
            if !allowed_empty_dirs.contains(&name_str) {
                return Ok(true);
            }
            let Some(stat) = stat_at_opt(&dir, &name)? else {
                continue;
            };
            if is_symlink_mode(stat.st_mode) || !is_dir_mode(stat.st_mode) {
                return Ok(true);
            }
            let Some(subdir) = open_dir_child(&dir, &name, false, None)? else {
                continue;
            };
            if !list_dir_names(&subdir)?.is_empty() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn transaction_token() -> String {
    Uuid::new_v4().simple().to_string()
}

fn stage_file_name(final_name: &OsStr, token: &str) -> OsString {
    let mut name = final_name.to_os_string();
    name.push(format!(".{token}.tmp"));
    name
}

fn recovery_restore_name(final_name: &OsStr) -> OsString {
    stage_file_name(final_name, RECOVERY_RESTORE_TOKEN)
}

fn recovery_remove_name(final_name: &OsStr) -> OsString {
    stage_file_name(final_name, RECOVERY_REMOVE_TOKEN)
}

fn entry_scratch_paths(
    entry: &ImportEntry,
    parent_path: &Path,
    final_name: &OsStr,
) -> Vec<(OsString, PathBuf)> {
    let restore_name = recovery_restore_name(final_name);
    let remove_name = recovery_remove_name(final_name);
    let mut paths = vec![
        (restore_name.clone(), parent_path.join(&restore_name)),
        (remove_name.clone(), parent_path.join(&remove_name)),
    ];
    if let Some(stage_path) = &entry.stage_path
        && let Some(name) = stage_path.file_name()
    {
        let name = name.to_os_string();
        if name != restore_name && name != remove_name {
            paths.push((name, stage_path.clone()));
        }
    }
    paths
}

fn cleanup_staged_files(stages: &[StagedFile]) {
    for staged in stages {
        if unlink_at(&staged.parent, &staged.stage_name, 0).is_ok() {
            let _ = sync_fd(
                &staged.parent,
                &format!("sync directory {}", staged.parent_path.display()),
            );
        }
    }
}

fn copy_into_target(
    target: &TargetPaths,
    source: &SourcePaths,
    planned: &[PlannedFile],
    owner: Owner,
    source_uid: u32,
) -> Result<(), ImportError> {
    let config_fd = open_dir_abs(&target.config_dir, true, owner)?
        .ok_or_else(|| ImportError::Io("target config directory unavailable".to_string()))?;
    ensure_private_dir(&config_fd, "target config directory")?;
    let data_fd = open_dir_abs(&target.data_dir, true, owner)?
        .ok_or_else(|| ImportError::Io("target data directory unavailable".to_string()))?;
    ensure_private_dir(&data_fd, "target data directory")?;
    let state_fd = open_dir_abs(&target.state_dir, true, owner)?
        .ok_or_else(|| ImportError::Io("target state directory unavailable".to_string()))?;
    ensure_private_dir(&state_fd, "target state directory")?;

    let mut blobs_fd: Option<File> = None;
    let mut presets_fd: Option<File> = None;
    let copied_blobs: BTreeSet<OsString> = planned
        .iter()
        .filter(|file| file.kind == FileKind::Blob)
        .filter_map(|file| file.source.file_name().map(|name| name.to_os_string()))
        .collect();

    let token = transaction_token();
    let mut stages: Vec<StagedFile> = Vec::with_capacity(planned.len());
    let mut record = ImportRecord {
        version: RECORD_VERSION,
        entries: Vec::with_capacity(planned.len()),
    };
    let mut backup_state = BackupState::default();
    let mut published = false;

    let outcome = (|| -> Result<(), ImportError> {
        let mut record_writes: u64 = 0;
        for file in planned {
            let (parent_dir, parent_path) = match file.kind {
                FileKind::Settings => (&config_fd, target.config_dir.as_path()),
                FileKind::Subscriptions | FileKind::ManualNodes | FileKind::RoutingRules => {
                    (&data_fd, target.data_dir.as_path())
                }
                FileKind::Latency => (&state_fd, target.state_dir.as_path()),
                FileKind::Blob => {
                    if blobs_fd.is_none() {
                        blobs_fd =
                            open_dir_child(&data_fd, OsStr::new("subscriptions"), true, owner)?;
                        if let Some(dir) = &blobs_fd {
                            ensure_private_dir(dir, "target subscription blobs directory")?;
                        }
                    }
                    (
                        blobs_fd.as_ref().ok_or_else(|| {
                            ImportError::Io("blob directory unavailable".to_string())
                        })?,
                        target.blobs_dir.as_path(),
                    )
                }
                FileKind::Preset => {
                    if presets_fd.is_none() {
                        presets_fd = open_dir_child(&data_fd, OsStr::new("presets"), true, owner)?;
                        if let Some(dir) = &presets_fd {
                            ensure_private_dir(dir, "target presets directory")?;
                        }
                    }
                    (
                        presets_fd.as_ref().ok_or_else(|| {
                            ImportError::Io("preset directory unavailable".to_string())
                        })?,
                        target.presets_dir.as_path(),
                    )
                }
            };

            let final_name = file
                .target
                .file_name()
                .ok_or_else(|| {
                    ImportError::Io(format!(
                        "target path {} has no file name",
                        file.target.display()
                    ))
                })?
                .to_os_string();
            let stage_name = stage_file_name(&final_name, &token);
            let stage_parent = parent_dir.try_clone().map_err(|err| {
                ImportError::io(
                    format!("duplicate directory handle {}", parent_path.display()),
                    err,
                )
            })?;

            let imported_sha256 = stage_source_file(
                source,
                file,
                parent_dir,
                &stage_name,
                owner,
                &copied_blobs,
                source_uid,
            )?;
            stages.push(StagedFile {
                parent: stage_parent,
                parent_path: parent_path.to_path_buf(),
                stage_name: stage_name.clone(),
                final_name: final_name.clone(),
                target_path: file.target.clone(),
            });

            let backup = backup_existing_target(
                target,
                &state_fd,
                TargetDir {
                    fd: parent_dir,
                    path: &file.target,
                },
                &final_name,
                &mut backup_state,
                owner,
                &token,
            )?;

            record.entries.push(ImportEntry {
                target: file.target.clone(),
                sha256: imported_sha256,
                backup_path: backup.as_ref().map(|backup| backup.path.clone()),
                backup_sha256: backup.as_ref().map(|backup| backup.sha256.clone()),
                original_mode: backup.as_ref().map(|backup| backup.mode),
                original_uid: backup.as_ref().map(|backup| backup.uid),
                original_gid: backup.as_ref().map(|backup| backup.gid),
                replaced: false,
                stage_path: Some(parent_path.join(&stage_name)),
            });
        }

        for staged in &stages {
            sync_fd(
                &staged.parent,
                &format!("sync directory {}", staged.parent_path.display()),
            )?;
        }
        if let Some(dir) = &backup_state.dir {
            sync_fd(
                dir,
                &format!("sync backup directory {}", target.backup_dir.display()),
            )?;
        }

        record_writes += 1;
        match write_record(&state_fd, &record, owner, &token, record_writes) {
            Ok(()) => {
                published = true;
            }
            Err(err) => {
                if err.published {
                    published = true;
                }
                return Err(err.error);
            }
        }

        for (index, staged) in stages.iter().enumerate() {
            let has_backup = record.entries[index].backup_path.is_some();
            let rename_result = if has_backup {
                rename_at_dir(
                    &staged.parent,
                    &staged.stage_name,
                    &staged.parent,
                    &staged.final_name,
                )
            } else {
                rename_at_dir_noreplace(
                    &staged.parent,
                    &staged.stage_name,
                    &staged.parent,
                    &staged.final_name,
                )
            };
            rename_result.map_err(|err| {
                ImportError::Io(format!(
                    "replace target {}: {err}",
                    staged.target_path.display()
                ))
            })?;
            sync_fd(
                &staged.parent,
                &format!("sync directory {}", staged.parent_path.display()),
            )?;
            record.entries[index].replaced = true;
            record_writes += 1;
            write_record(&state_fd, &record, owner, &token, record_writes)
                .map_err(|err| err.error)?;
        }

        remove_record(&state_fd)?;
        backup_state.remove_after_record(&state_fd);
        Ok(())
    })();

    match outcome {
        Ok(()) => Ok(()),
        Err(error) => {
            if !published {
                cleanup_staged_files(&stages);
                backup_state.cleanup_unpublished(&state_fd);
            }
            Err(error)
        }
    }
}

fn stage_source_file(
    source: &SourcePaths,
    file: &PlannedFile,
    target_dir: &File,
    stage_name: &OsStr,
    owner: Owner,
    copied_blobs: &BTreeSet<OsString>,
    source_uid: u32,
) -> Result<String, ImportError> {
    let source_dir_path = file.source.parent().ok_or_else(|| {
        ImportError::Io(format!(
            "source path {} has no parent",
            file.source.display()
        ))
    })?;
    let source_name = file.source.file_name().ok_or_else(|| {
        ImportError::Io(format!(
            "source path {} has no file name",
            file.source.display()
        ))
    })?;
    let source_dir = open_dir_abs(source_dir_path, false, None)?.ok_or_else(|| {
        ImportError::Io(format!(
            "source directory {} disappeared",
            source_dir_path.display()
        ))
    })?;
    let mut source_file = open_read_at(&source_dir, source_name)
        .map_err(|err| ImportError::Io(format!("open source {}: {err}", file.source.display())))?;
    validate_source_file(&source_file, &file.source, source_uid)?;

    let mut stage = create_file_at(target_dir, stage_name, owner)?;
    let outcome = (|| -> Result<String, ImportError> {
        let sha256 = if file.kind == FileKind::Subscriptions {
            let bytes = read_bounded_source(&mut source_file, &file.source, MAX_BACKUP_BYTES)?;
            let bytes = transform_subscriptions(&bytes, source, &file.target, copied_blobs)?;
            if bytes.len() as u64 > MAX_BACKUP_BYTES {
                return Err(ImportError::Io(format!(
                    "source {} exceeds the {MAX_BACKUP_BYTES} byte limit",
                    file.source.display()
                )));
            }
            let hash = sha256_bytes(&bytes);
            stage
                .write_all(&bytes)
                .map_err(|err| ImportError::io("write staged subscriptions.json", err))?;
            hash
        } else {
            copy_reader_to_writer_bounded(&mut source_file, &mut stage, MAX_BACKUP_BYTES).map_err(
                |err| ImportError::Io(format!("stage source {}: {err}", file.source.display())),
            )?
        };
        stage
            .sync_all()
            .map_err(|err| ImportError::io("sync staged file", err))?;
        Ok(sha256)
    })();
    match outcome {
        Ok(sha256) => Ok(sha256),
        Err(error) => {
            drop(stage);
            let _ = unlink_at(target_dir, stage_name, 0);
            Err(error)
        }
    }
}

fn validate_source_file(file: &File, path: &Path, source_uid: u32) -> Result<(), ImportError> {
    let meta = file
        .metadata()
        .map_err(|err| ImportError::Io(format!("inspect source {}: {err}", path.display())))?;
    if !meta.file_type().is_file() {
        return Err(ImportError::refused(format!(
            "source path {} is not a regular file",
            path.display()
        )));
    }
    if meta.nlink() != 1 {
        return Err(ImportError::refused(format!(
            "source path {} must have a single link",
            path.display()
        )));
    }
    if meta.uid() != source_uid {
        return Err(ImportError::refused(format!(
            "source path {} is owned by uid {}, expected source workspace owner uid {source_uid}",
            path.display(),
            meta.uid()
        )));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(ImportError::refused(format!(
            "source path {} must not be writable by other users",
            path.display()
        )));
    }
    if meta.len() > MAX_BACKUP_BYTES {
        return Err(ImportError::Io(format!(
            "source {} exceeds the {MAX_BACKUP_BYTES} byte limit",
            path.display()
        )));
    }
    Ok(())
}

fn read_bounded_source(file: &mut File, path: &Path, limit: u64) -> Result<Vec<u8>, ImportError> {
    let mut bytes = Vec::new();
    Read::by_ref(file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| ImportError::Io(format!("read source {}: {err}", path.display())))?;
    if bytes.len() as u64 > limit {
        return Err(ImportError::Io(format!(
            "source {} exceeds the {limit} byte limit",
            path.display()
        )));
    }
    Ok(bytes)
}

fn transform_subscriptions(
    original: &[u8],
    source: &SourcePaths,
    target_subscriptions_path: &Path,
    copied_blobs: &BTreeSet<OsString>,
) -> Result<Vec<u8>, ImportError> {
    let mut value: serde_json::Value = serde_json::from_slice(original)
        .map_err(|err| ImportError::Io(format!("parse source subscriptions.json: {err}")))?;
    let target_blobs_dir = target_subscriptions_path
        .parent()
        .map(|parent| parent.join("subscriptions"))
        .ok_or_else(|| ImportError::Io("target subscriptions path has no parent".to_string()))?;
    let source_blobs_dir = &source.data_dir.join("subscriptions");

    let mut changed = false;
    if let Some(subscriptions) = value.as_array_mut() {
        for subscription in subscriptions {
            let Some(source_value) = subscription.get_mut("source") else {
                continue;
            };
            let is_file =
                source_value.get("type").and_then(serde_json::Value::as_str) == Some("file");
            if !is_file {
                continue;
            }
            let Some(path_value) = source_value.get_mut("path") else {
                continue;
            };
            let Some(path_str) = path_value.as_str() else {
                continue;
            };
            let path = Path::new(path_str);
            let Ok(relative) = path.strip_prefix(source_blobs_dir) else {
                continue;
            };
            let mut components = relative.components();
            let Some(Component::Normal(name)) = components.next() else {
                continue;
            };
            if components.next().is_some() || !copied_blobs.contains(name) {
                continue;
            }
            let rewritten = target_blobs_dir.join(name);
            let Some(rewritten_str) = rewritten.to_str() else {
                return Err(ImportError::Io(
                    "target subscription blob path is not valid UTF-8".to_string(),
                ));
            };
            *path_value = serde_json::Value::String(rewritten_str.to_string());
            changed = true;
        }
    }
    if !changed {
        return Ok(original.to_vec());
    }
    serde_json::to_vec_pretty(&value)
        .map_err(|err| ImportError::Io(format!("encode target subscriptions.json: {err}")))
}

struct TargetDir<'a> {
    fd: &'a File,
    path: &'a Path,
}

struct BackupMetadata {
    path: PathBuf,
    sha256: String,
    mode: u32,
    uid: u32,
    gid: u32,
}

fn backup_existing_target(
    target: &TargetPaths,
    state_fd: &File,
    parent: TargetDir<'_>,
    final_name: &OsStr,
    backup_state: &mut BackupState,
    owner: Owner,
    token: &str,
) -> Result<Option<BackupMetadata>, ImportError> {
    let target_path = parent.path;
    let mut target_file = match open_read_at(parent.fd, final_name) {
        Ok(file) => file,
        Err(err) if err.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            return Err(ImportError::refused(format!(
                "target path {} must not be a symlink",
                target_path.display()
            )));
        }
        Err(err) => {
            return Err(ImportError::Io(format!(
                "open existing target {}: {err}",
                target_path.display()
            )));
        }
    };
    let target_meta =
        validate_safe_file(&target_file, "target", target_path, owner, MAX_BACKUP_BYTES)?;

    backup_state.ensure_dir(state_fd, owner)?;
    let backup_dir_fd = backup_state
        .dir
        .as_ref()
        .ok_or_else(|| ImportError::Io("target backup directory unavailable".to_string()))?;
    let backup_name = format!(
        "{}.{token}.bak",
        sha256_bytes(target_path.as_os_str().as_bytes())
    );
    let backup_name_os = OsString::from(&backup_name);
    let backup_path = target.backup_dir.join(&backup_name);

    let mut backup_file = create_file_at(backup_dir_fd, &backup_name_os, owner)?;
    let original_sha256 = match (|| -> Result<String, ImportError> {
        let hash =
            copy_reader_to_writer_bounded(&mut target_file, &mut backup_file, MAX_BACKUP_BYTES)
                .map_err(|err| {
                    ImportError::Io(format!("back up {}: {err}", target_path.display()))
                })?;
        backup_file
            .sync_all()
            .map_err(|err| ImportError::io("sync backup file", err))?;
        Ok(hash)
    })() {
        Ok(hash) => hash,
        Err(error) => {
            drop(backup_file);
            let _ = unlink_at(backup_dir_fd, &backup_name_os, 0);
            return Err(error);
        }
    };
    drop(backup_file);

    let verified_sha256 =
        match open_safe_backup(backup_dir_fd, &backup_name_os, &backup_path, owner) {
            Ok(mut verify_file) => sha256_reader_bounded(&mut verify_file, MAX_BACKUP_BYTES)
                .map_err(|err| {
                    ImportError::Io(format!("verify backup {}: {err}", backup_path.display()))
                }),
            Err(err) => Err(err),
        };
    let verified_sha256 = match verified_sha256 {
        Ok(hash) => hash,
        Err(error) => {
            let _ = unlink_at(backup_dir_fd, &backup_name_os, 0);
            return Err(error);
        }
    };
    if verified_sha256 != original_sha256 {
        let _ = unlink_at(backup_dir_fd, &backup_name_os, 0);
        return Err(ImportError::Io(format!(
            "backup verification failed for {}",
            target_path.display()
        )));
    }
    backup_state.names.push(backup_name_os);

    Ok(Some(BackupMetadata {
        path: backup_path,
        sha256: original_sha256,
        mode: target_meta.mode() & 0o777,
        uid: target_meta.uid(),
        gid: target_meta.gid(),
    }))
}

fn write_record(
    state_dir: &File,
    record: &ImportRecord,
    owner: Owner,
    transaction: &str,
    sequence: u64,
) -> Result<(), RecordWriteError> {
    let data = serde_json::to_vec_pretty(record).map_err(|err| {
        RecordWriteError::unpublished(ImportError::Io(format!("encode import record: {err}")))
    })?;
    if data.len() as u64 > MAX_RECORD_BYTES {
        return Err(RecordWriteError::unpublished(ImportError::Io(format!(
            "import recovery record exceeds the {MAX_RECORD_BYTES} byte limit"
        ))));
    }
    let tmp_name = OsString::from(format!("{RECORD_TMP_FILE}.{transaction}.{sequence}"));
    let mut tmp =
        create_file_at(state_dir, &tmp_name, owner).map_err(RecordWriteError::unpublished)?;
    let outcome = (|| -> Result<(), ImportError> {
        tmp.write_all(&data)
            .map_err(|err| ImportError::io("write import record", err))?;
        tmp.sync_all()
            .map_err(|err| ImportError::io("sync import record", err))?;
        Ok(())
    })();
    drop(tmp);
    if let Err(error) = outcome {
        let _ = unlink_at(state_dir, &tmp_name, 0);
        return Err(RecordWriteError::unpublished(error));
    }
    if let Err(err) = rename_at_dir(state_dir, &tmp_name, state_dir, OsStr::new(RECORD_FILE)) {
        let _ = unlink_at(state_dir, &tmp_name, 0);
        return Err(RecordWriteError::unpublished(ImportError::Io(format!(
            "publish import record: {err}"
        ))));
    }
    if let Err(error) = sync_fd(state_dir, "sync target state directory") {
        return Err(RecordWriteError {
            error,
            published: true,
        });
    }
    Ok(())
}

fn remove_record(state_dir: &File) -> Result<(), ImportError> {
    match unlink_at(state_dir, OsStr::new(RECORD_FILE), 0) {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(libc::ENOENT) => Ok(()),
        Err(err) => Err(ImportError::io("remove import recovery record", err)),
    }?;
    sync_fd(state_dir, "sync target state directory")
}

fn recover_import(target: &TargetPaths) -> Result<Vec<String>, ImportError> {
    let Some(state_probe) = open_dir_abs(&target.state_dir, false, None)? else {
        return Ok(Vec::new());
    };
    let record_stat = stat_at_opt(&state_probe, OsStr::new(RECORD_FILE))?;
    let Some(record_stat) = record_stat else {
        return Ok(Vec::new());
    };
    if is_symlink_mode(record_stat.st_mode) || !is_regular_mode(record_stat.st_mode) {
        return Err(ImportError::refused(format!(
            "import recovery record {} is not a safe regular file",
            target.record_path.display()
        )));
    }
    drop(state_probe);

    let owner = target_owner(target)?;
    let _target_lock = lock_target_workspace(target, owner)?;

    let state_fd = open_dir_abs(&target.state_dir, false, None)?
        .ok_or_else(|| ImportError::Io("target state directory disappeared".to_string()))?;
    let record = read_record(&state_fd, target, owner)?;
    let backup_dir_fd = open_dir_abs(&target.backup_dir, false, None)?;

    enum Action {
        None,
        Remove,
        Restore,
        Review(String),
    }

    let mut actions: Vec<Action> = Vec::with_capacity(record.entries.len());
    for entry in record.entries.iter() {
        let (parent_path, final_name) = split_parent_file(&entry.target)?;
        let Some(parent) = open_dir_abs(parent_path, false, None)? else {
            let review = if entry.backup_path.is_some() {
                format!(
                    "{} is missing while a backup exists; operator review required",
                    entry.target.display()
                )
            } else {
                format!(
                    "{} is missing; operator review required",
                    entry.target.display()
                )
            };
            actions.push(if entry.backup_path.is_some() {
                Action::Review(review)
            } else {
                Action::None
            });
            continue;
        };
        let current = current_hash_if_regular(&parent, final_name, &entry.target)?;
        match current {
            CurrentState::Missing => {
                if entry.backup_path.is_none() {
                    actions.push(Action::None);
                } else {
                    actions.push(Action::Review(format!(
                        "{} was removed; preserved for operator review",
                        entry.target.display()
                    )));
                }
            }
            CurrentState::NotRegular => {
                actions.push(Action::Review(format!(
                    "{} was replaced by a non-regular entry; preserved for operator review",
                    entry.target.display()
                )));
            }
            CurrentState::Regular(hash) => {
                if hash == entry.sha256 {
                    if entry.backup_path.is_some() {
                        actions.push(Action::Restore);
                    } else {
                        actions.push(Action::Remove);
                    }
                } else if entry
                    .backup_sha256
                    .as_ref()
                    .is_some_and(|original| original == &hash)
                {
                    actions.push(Action::None);
                } else {
                    actions.push(Action::Review(format!(
                        "{} has a concurrent edit; preserved for operator review",
                        entry.target.display()
                    )));
                }
            }
        }
    }

    for (index, action) in actions.iter().enumerate() {
        if matches!(action, Action::Restore) {
            let entry = &record.entries[index];
            let backup_path = entry.backup_path.as_ref().ok_or_else(|| {
                ImportError::Io(format!(
                    "record entry for {} has no backup path",
                    entry.target.display()
                ))
            })?;
            let backup_sha = entry.backup_sha256.as_ref().ok_or_else(|| {
                ImportError::Io(format!(
                    "record entry for {} has no backup checksum",
                    entry.target.display()
                ))
            })?;
            let backup_dir = backup_dir_fd.as_ref().ok_or_else(|| {
                ImportError::Io(format!(
                    "backup directory missing for {}",
                    entry.target.display()
                ))
            })?;
            let backup_name = backup_path.file_name().ok_or_else(|| {
                ImportError::Io(format!("backup path {} has no name", backup_path.display()))
            })?;
            let mut backup_file = open_safe_backup(backup_dir, backup_name, backup_path, owner)?;
            let actual =
                sha256_reader_bounded(&mut backup_file, MAX_BACKUP_BYTES).map_err(|err| {
                    ImportError::io(format!("verify backup {}", backup_path.display()), err)
                })?;
            if &actual != backup_sha {
                return Err(ImportError::Io(format!(
                    "backup verification failed for {}",
                    entry.target.display()
                )));
            }
        }
    }

    let mut warnings = Vec::new();
    let mut keep_backups: BTreeSet<PathBuf> = BTreeSet::new();
    for (index, action) in actions.into_iter().enumerate() {
        let entry = &record.entries[index];
        let (parent_path, final_name) = split_parent_file(&entry.target)?;
        match action {
            Action::None => {
                let Some(parent) = open_dir_abs(parent_path, false, None)? else {
                    continue;
                };
                for (scratch_name, scratch_path) in
                    entry_scratch_paths(entry, parent_path, final_name)
                {
                    if stat_at_opt(&parent, &scratch_name)?.is_none() {
                        continue;
                    }
                    match verified_regular_hash(
                        &parent,
                        &scratch_name,
                        &scratch_path,
                        owner,
                        MAX_BACKUP_BYTES,
                    )? {
                        Some(hash) if hash == entry.sha256 => {
                            unlink_at(&parent, &scratch_name, 0).map_err(|err| {
                                ImportError::Io(format!(
                                    "remove stale recovery entry {}: {err}",
                                    scratch_path.display()
                                ))
                            })?;
                            sync_fd(
                                &parent,
                                &format!("sync directory {}", parent_path.display()),
                            )?;
                        }
                        _ => {
                            warnings.push(format!(
                                "{} has an unexpected recovery entry at {}; preserved for operator review",
                                entry.target.display(),
                                scratch_path.display()
                            ));
                            preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                        }
                    }
                }
            }
            Action::Review(message) => {
                warnings.push(message);
                if let Some(parent) = open_dir_abs(parent_path, false, None)? {
                    for (scratch_name, scratch_path) in
                        entry_scratch_paths(entry, parent_path, final_name)
                    {
                        if stat_at_opt(&parent, &scratch_name)?.is_some() {
                            warnings.push(format!(
                                "{} has an unexpected recovery entry at {}; preserved for operator review",
                                entry.target.display(),
                                scratch_path.display()
                            ));
                        }
                    }
                }
                preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
            }
            Action::Remove => {
                let parent = open_dir_abs(parent_path, false, None)?.ok_or_else(|| {
                    ImportError::Io(format!(
                        "target directory {} disappeared",
                        parent_path.display()
                    ))
                })?;
                let scratch_name = recovery_remove_name(final_name);
                let scratch_path = parent_path.join(&scratch_name);
                let mut blocked = false;
                for (name, path) in entry_scratch_paths(entry, parent_path, final_name) {
                    if name == scratch_name || stat_at_opt(&parent, &name)?.is_none() {
                        continue;
                    }
                    match verified_regular_hash(&parent, &name, &path, owner, MAX_BACKUP_BYTES)? {
                        Some(hash) if hash == entry.sha256 => {
                            unlink_at(&parent, &name, 0).map_err(|err| {
                                ImportError::Io(format!(
                                    "remove stale recovery entry {}: {err}",
                                    path.display()
                                ))
                            })?;
                            sync_fd(
                                &parent,
                                &format!("sync directory {}", parent_path.display()),
                            )?;
                        }
                        _ => {
                            warnings.push(format!(
                                "{} has an unexpected recovery entry at {}; preserved for operator review",
                                entry.target.display(),
                                path.display()
                            ));
                            preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                            blocked = true;
                            break;
                        }
                    }
                }
                if !blocked && stat_at_opt(&parent, &scratch_name)?.is_some() {
                    match verified_regular_hash(
                        &parent,
                        &scratch_name,
                        &scratch_path,
                        owner,
                        MAX_BACKUP_BYTES,
                    )? {
                        Some(hash) if hash == entry.sha256 => {
                            unlink_at(&parent, &scratch_name, 0).map_err(|err| {
                                ImportError::Io(format!(
                                    "remove stale recovery entry {}: {err}",
                                    scratch_path.display()
                                ))
                            })?;
                            sync_fd(
                                &parent,
                                &format!("sync directory {}", parent_path.display()),
                            )?;
                        }
                        _ => {
                            warnings.push(format!(
                                "{} has an unexpected recovery entry at {}; preserved for operator review",
                                entry.target.display(),
                                scratch_path.display()
                            ));
                            preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                            blocked = true;
                        }
                    }
                }
                if blocked {
                    continue;
                }
                match current_hash_if_regular(&parent, final_name, &entry.target)? {
                    CurrentState::Regular(hash) if hash == entry.sha256 => {
                        rename_at_dir_noreplace(&parent, final_name, &parent, &scratch_name)
                            .map_err(|err| {
                                ImportError::Io(format!(
                                    "remove imported {}: {err}",
                                    entry.target.display()
                                ))
                            })?;
                        sync_fd(
                            &parent,
                            &format!("sync directory {}", parent_path.display()),
                        )?;
                        match verified_regular_hash(
                            &parent,
                            &scratch_name,
                            &scratch_path,
                            owner,
                            MAX_BACKUP_BYTES,
                        )? {
                            Some(hash) if hash == entry.sha256 => {
                                unlink_at(&parent, &scratch_name, 0).map_err(|err| {
                                    ImportError::Io(format!(
                                        "remove imported {}: {err}",
                                        entry.target.display()
                                    ))
                                })?;
                                sync_fd(
                                    &parent,
                                    &format!("sync directory {}", parent_path.display()),
                                )?;
                            }
                            _ => {
                                warnings.push(format!(
                                    "{} changed during recovery; displaced entry preserved at {} for operator review",
                                    entry.target.display(),
                                    scratch_path.display()
                                ));
                                preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                            }
                        }
                    }
                    _ => {
                        warnings.push(format!(
                            "{} changed during recovery; preserved for operator review",
                            entry.target.display()
                        ));
                        if let Some(backup_path) = &entry.backup_path {
                            keep_backups.insert(backup_path.clone());
                        }
                    }
                }
            }
            Action::Restore => {
                let backup_path = entry.backup_path.as_ref().ok_or_else(|| {
                    ImportError::Io(format!(
                        "record entry for {} has no backup path",
                        entry.target.display()
                    ))
                })?;
                let backup_sha = entry.backup_sha256.as_ref().ok_or_else(|| {
                    ImportError::Io(format!(
                        "record entry for {} has no backup checksum",
                        entry.target.display()
                    ))
                })?;
                let backup_dir = backup_dir_fd.as_ref().ok_or_else(|| {
                    ImportError::Io(format!(
                        "backup directory missing for {}",
                        entry.target.display()
                    ))
                })?;
                let backup_name = backup_path.file_name().ok_or_else(|| {
                    ImportError::Io(format!("backup path {} has no name", backup_path.display()))
                })?;
                let parent = open_dir_abs(parent_path, false, None)?.ok_or_else(|| {
                    ImportError::Io(format!(
                        "target directory {} disappeared",
                        parent_path.display()
                    ))
                })?;

                let remove_name = recovery_remove_name(final_name);
                if stat_at_opt(&parent, &remove_name)?.is_some() {
                    let remove_path = parent_path.join(&remove_name);
                    warnings.push(format!(
                        "{} has an unexpected recovery entry at {}; preserved for operator review",
                        entry.target.display(),
                        remove_path.display()
                    ));
                    preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                    continue;
                }

                let stage_name = recovery_restore_name(final_name);
                let stage_path = parent_path.join(&stage_name);
                if stat_at_opt(&parent, &stage_name)?.is_some() {
                    match verified_regular_hash(
                        &parent,
                        &stage_name,
                        &stage_path,
                        owner,
                        MAX_BACKUP_BYTES,
                    )? {
                        Some(hash) if &hash == backup_sha => {
                            unlink_at(&parent, &stage_name, 0).map_err(|err| {
                                ImportError::Io(format!(
                                    "remove stale restore stage {}: {err}",
                                    stage_path.display()
                                ))
                            })?;
                            sync_fd(
                                &parent,
                                &format!("sync directory {}", parent_path.display()),
                            )?;
                        }
                        _ => {
                            warnings.push(format!(
                                "{} has an unexpected recovery entry at {}; preserved for operator review",
                                entry.target.display(),
                                stage_path.display()
                            ));
                            preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                            continue;
                        }
                    }
                }
                let mut blocked = false;
                for (name, path) in entry_scratch_paths(entry, parent_path, final_name) {
                    if name == remove_name
                        || name == stage_name
                        || stat_at_opt(&parent, &name)?.is_none()
                    {
                        continue;
                    }
                    match verified_regular_hash(&parent, &name, &path, owner, MAX_BACKUP_BYTES)? {
                        Some(hash) if hash == entry.sha256 => {
                            unlink_at(&parent, &name, 0).map_err(|err| {
                                ImportError::Io(format!(
                                    "remove stale recovery entry {}: {err}",
                                    path.display()
                                ))
                            })?;
                            sync_fd(
                                &parent,
                                &format!("sync directory {}", parent_path.display()),
                            )?;
                        }
                        _ => {
                            warnings.push(format!(
                                "{} has an unexpected recovery entry at {}; preserved for operator review",
                                entry.target.display(),
                                path.display()
                            ));
                            preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                            blocked = true;
                            break;
                        }
                    }
                }
                if blocked {
                    continue;
                }

                let mut backup_file =
                    open_safe_backup(backup_dir, backup_name, backup_path, owner)?;
                prepare_restore_stage(
                    &parent,
                    parent_path,
                    &stage_name,
                    &mut backup_file,
                    backup_sha,
                    owner,
                    &entry.target,
                )?;
                drop(backup_file);

                match current_hash_if_regular(&parent, final_name, &entry.target)? {
                    CurrentState::Regular(hash) if hash == entry.sha256 => {
                        if let Err(err) =
                            rename_at_dir_exchange(&parent, &stage_name, &parent, final_name)
                        {
                            let _ = unlink_at(&parent, &stage_name, 0);
                            let _ = sync_fd(
                                &parent,
                                &format!("sync directory {}", parent_path.display()),
                            );
                            return Err(ImportError::Io(format!(
                                "restore target {}: {err}",
                                entry.target.display()
                            )));
                        }
                        sync_fd(
                            &parent,
                            &format!("sync directory {}", parent_path.display()),
                        )?;
                        match verified_regular_hash(
                            &parent,
                            &stage_name,
                            &stage_path,
                            owner,
                            MAX_BACKUP_BYTES,
                        )? {
                            Some(hash) if hash == entry.sha256 => {
                                unlink_at(&parent, &stage_name, 0).map_err(|err| {
                                    ImportError::Io(format!(
                                        "remove displaced entry {}: {err}",
                                        stage_path.display()
                                    ))
                                })?;
                                sync_fd(
                                    &parent,
                                    &format!("sync directory {}", parent_path.display()),
                                )?;
                            }
                            _ => {
                                warnings.push(format!(
                                    "{} changed during recovery; displaced entry preserved at {} for operator review",
                                    entry.target.display(),
                                    stage_path.display()
                                ));
                                preserve_entry_backup(entry, &mut keep_backups, &mut warnings);
                            }
                        }
                    }
                    _ => {
                        unlink_at(&parent, &stage_name, 0).map_err(|err| {
                            ImportError::Io(format!(
                                "remove staged restore {}: {err}",
                                stage_path.display()
                            ))
                        })?;
                        sync_fd(
                            &parent,
                            &format!("sync directory {}", parent_path.display()),
                        )?;
                        warnings.push(format!(
                            "{} changed during recovery; preserved for operator review",
                            entry.target.display()
                        ));
                        keep_backups.insert(backup_path.clone());
                    }
                }
            }
        }
    }

    cleanup_record_stages(&record, owner)?;
    remove_record(&state_fd)?;
    if let Some(backup_dir) = &backup_dir_fd {
        for entry in &record.entries {
            let Some(backup_path) = &entry.backup_path else {
                continue;
            };
            if keep_backups.contains(backup_path) {
                continue;
            }
            if let Some(name) = backup_path.file_name() {
                let _ = unlink_at(backup_dir, name, 0);
            }
        }
    }
    let _ = unlink_at(&state_fd, OsStr::new(BACKUP_DIR), libc::AT_REMOVEDIR);
    let _ = sync_fd(&state_fd, "sync target state directory");
    Ok(warnings)
}

fn cleanup_record_stages(record: &ImportRecord, owner: Owner) -> Result<(), ImportError> {
    for entry in &record.entries {
        let Some(stage_path) = &entry.stage_path else {
            continue;
        };
        let (parent_path, stage_name) = split_parent_file(stage_path)?;
        let Some(parent) = open_dir_abs(parent_path, false, None)? else {
            continue;
        };
        match verified_regular_hash(&parent, stage_name, stage_path, owner, MAX_BACKUP_BYTES)? {
            Some(hash) if hash == entry.sha256 => {
                unlink_at(&parent, stage_name, 0).map_err(|err| {
                    ImportError::Io(format!(
                        "remove stale stage {}: {err}",
                        stage_path.display()
                    ))
                })?;
                sync_fd(
                    &parent,
                    &format!("sync directory {}", parent_path.display()),
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn preserve_entry_backup(
    entry: &ImportEntry,
    keep_backups: &mut BTreeSet<PathBuf>,
    warnings: &mut Vec<String>,
) {
    if let Some(backup_path) = &entry.backup_path
        && keep_backups.insert(backup_path.clone())
    {
        warnings.push(format!("backup preserved at {}", backup_path.display()));
    }
}

fn validate_safe_file(
    file: &File,
    role: &str,
    path: &Path,
    owner: Owner,
    max_bytes: u64,
) -> Result<std::fs::Metadata, ImportError> {
    let meta = file
        .metadata()
        .map_err(|err| ImportError::io(format!("inspect {role} {}", path.display()), err))?;
    if !meta.file_type().is_file() {
        return Err(ImportError::refused(format!(
            "{role} {} is not a regular file",
            path.display()
        )));
    }
    if meta.nlink() != 1 {
        return Err(ImportError::refused(format!(
            "{role} {} must have a single link",
            path.display()
        )));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(ImportError::refused(format!(
            "{role} {} must be owner-only",
            path.display()
        )));
    }
    let euid = unsafe { libc::geteuid() };
    let uid = meta.uid();
    if uid != euid && !owner.is_some_and(|(expected, _)| expected == uid) {
        return Err(ImportError::refused(format!(
            "{role} {} is owned by uid {uid}, not a verified workspace owner",
            path.display()
        )));
    }
    if meta.len() > max_bytes {
        return Err(ImportError::Io(format!(
            "{role} {} exceeds the {max_bytes} byte limit",
            path.display()
        )));
    }
    Ok(meta)
}

fn open_safe_backup(
    backup_dir: &File,
    backup_name: &OsStr,
    backup_path: &Path,
    owner: Owner,
) -> Result<File, ImportError> {
    let file = open_read_at(backup_dir, backup_name)
        .map_err(|err| ImportError::Io(format!("open backup {}: {err}", backup_path.display())))?;
    let _ = validate_safe_file(&file, "backup", backup_path, owner, MAX_BACKUP_BYTES)?;
    Ok(file)
}

fn verified_regular_hash(
    parent: &File,
    name: &OsStr,
    path: &Path,
    owner: Owner,
    max_bytes: u64,
) -> Result<Option<String>, ImportError> {
    let Some(stat) = stat_at_opt(parent, name)? else {
        return Ok(None);
    };
    if is_symlink_mode(stat.st_mode) || !is_regular_mode(stat.st_mode) {
        return Ok(None);
    }
    let mut file = match open_read_at(parent, name) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    if validate_safe_file(&file, "recovery entry", path, owner, max_bytes).is_err() {
        return Ok(None);
    }
    match sha256_reader_bounded(&mut file, max_bytes) {
        Ok(hash) => Ok(Some(hash)),
        Err(_) => Ok(None),
    }
}

fn prepare_restore_stage(
    parent: &File,
    parent_path: &Path,
    stage_name: &OsStr,
    backup_file: &mut File,
    backup_sha: &str,
    owner: Owner,
    target_path: &Path,
) -> Result<(), ImportError> {
    let mut stage = create_file_at(parent, stage_name, owner)?;
    let outcome = (|| -> Result<(), ImportError> {
        let restored_hash =
            copy_reader_to_writer_bounded(backup_file, &mut stage, MAX_BACKUP_BYTES).map_err(
                |err| {
                    ImportError::io(
                        format!("restore {} from backup", target_path.display()),
                        err,
                    )
                },
            )?;
        if restored_hash.as_str() != backup_sha {
            return Err(ImportError::Io(format!(
                "backup changed during restore of {}",
                target_path.display()
            )));
        }
        set_fd_mode(&stage, 0o600)?;
        if unsafe { libc::geteuid() } == 0
            && let Some((uid, gid)) = owner
        {
            fchown_fd(&stage, uid, gid)?;
        }
        stage
            .sync_all()
            .map_err(|err| ImportError::io("sync restored file", err))?;
        Ok(())
    })();
    drop(stage);
    let result = match outcome {
        Ok(()) => sync_fd(parent, &format!("sync directory {}", parent_path.display())),
        Err(error) => Err(error),
    };
    if result.is_err() {
        let _ = unlink_at(parent, stage_name, 0);
        let _ = sync_fd(parent, &format!("sync directory {}", parent_path.display()));
    }
    result
}

enum CurrentState {
    Missing,
    NotRegular,
    Regular(String),
}

fn current_hash_if_regular(
    parent: &File,
    final_name: &OsStr,
    target_path: &Path,
) -> Result<CurrentState, ImportError> {
    let Some(stat) = stat_at_opt(parent, final_name)? else {
        return Ok(CurrentState::Missing);
    };
    if is_symlink_mode(stat.st_mode) || !is_regular_mode(stat.st_mode) {
        return Ok(CurrentState::NotRegular);
    }
    let mut file = match open_read_at(parent, final_name) {
        Ok(file) => file,
        Err(err) => {
            let raw = err.raw_os_error();
            if raw == Some(libc::ELOOP) || raw == Some(libc::ENOENT) {
                return Ok(CurrentState::NotRegular);
            }
            return Err(ImportError::Io(format!(
                "open {}: {err}",
                target_path.display()
            )));
        }
    };
    let meta = file
        .metadata()
        .map_err(|err| ImportError::Io(format!("inspect {}: {err}", target_path.display())))?;
    if !meta.file_type().is_file() {
        return Ok(CurrentState::NotRegular);
    }
    let hash = sha256_reader(&mut file)
        .map_err(|err| ImportError::Io(format!("hash {}: {err}", target_path.display())))?;
    Ok(CurrentState::Regular(hash))
}

fn read_record(
    state_fd: &File,
    target: &TargetPaths,
    owner: Owner,
) -> Result<ImportRecord, ImportError> {
    let mut file = open_read_at(state_fd, OsStr::new(RECORD_FILE)).map_err(|err| {
        ImportError::Io(format!(
            "open import recovery record {}: {err}",
            target.record_path.display()
        ))
    })?;
    let _ = validate_safe_file(
        &file,
        "import recovery record",
        &target.record_path,
        owner,
        MAX_RECORD_BYTES,
    )?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| ImportError::io("read import recovery record", err))?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(ImportError::Io(format!(
            "import recovery record {} exceeds the {MAX_RECORD_BYTES} byte limit",
            target.record_path.display()
        )));
    }
    let record: ImportRecord = serde_json::from_slice(&bytes)
        .map_err(|err| ImportError::Io(format!("parse import recovery record: {err}")))?;
    validate_record(target, &record)?;
    Ok(record)
}

fn validate_record(target: &TargetPaths, record: &ImportRecord) -> Result<(), ImportError> {
    if record.version != RECORD_VERSION {
        return Err(ImportError::Io(format!(
            "unsupported import recovery record version {}",
            record.version
        )));
    }
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for entry in &record.entries {
        let normalized = normalize_root("import record target", &entry.target).map_err(|err| {
            ImportError::Io(format!("invalid import recovery record target: {err:?}"))
        })?;
        if normalized != entry.target || !record_target_allowed(target, &entry.target) {
            return Err(ImportError::Io(format!(
                "import recovery record target {} is not a recognized workspace output",
                entry.target.display()
            )));
        }
        if !seen.insert(entry.target.clone()) {
            return Err(ImportError::Io(format!(
                "import recovery record lists {} more than once",
                entry.target.display()
            )));
        }
        if entry.sha256.len() != 64 || !entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ImportError::Io(format!(
                "import recovery record has an invalid checksum for {}",
                entry.target.display()
            )));
        }
        if let Some(stage_path) = &entry.stage_path
            && !record_stage_allowed(entry, stage_path)
        {
            return Err(ImportError::Io(format!(
                "import recovery record stage path {} is not a recognized staging path",
                stage_path.display()
            )));
        }
        match (&entry.backup_path, &entry.backup_sha256) {
            (Some(backup_path), Some(backup_sha)) => {
                if backup_sha.len() != 64
                    || !backup_sha.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(ImportError::Io(format!(
                        "import recovery record has an invalid backup checksum for {}",
                        entry.target.display()
                    )));
                }
                let parent_ok = backup_path.parent() == Some(target.backup_dir.as_path());
                let name_ok = backup_path
                    .file_name()
                    .is_some_and(|name| !name.is_empty() && name != OsStr::new("."));
                if !parent_ok || !name_ok {
                    return Err(ImportError::Io(format!(
                        "import recovery record backup path {} is outside the backup directory",
                        backup_path.display()
                    )));
                }
                if entry.original_mode.is_none()
                    || entry.original_uid.is_none()
                    || entry.original_gid.is_none()
                {
                    return Err(ImportError::Io(format!(
                        "import recovery record is missing original metadata for {}",
                        entry.target.display()
                    )));
                }
            }
            (None, None) => {}
            _ => {
                return Err(ImportError::Io(format!(
                    "import recovery record has inconsistent backup metadata for {}",
                    entry.target.display()
                )));
            }
        }
    }
    Ok(())
}

fn record_target_allowed(target: &TargetPaths, path: &Path) -> bool {
    if path == target.settings_path
        || path == target.subscriptions_path
        || path == target.custom_nodes_path
        || path == target.routing_rules_path
        || path == target.latency_path
    {
        return true;
    }
    let parent_ok = path.parent() == Some(target.blobs_dir.as_path())
        || path.parent() == Some(target.presets_dir.as_path());
    parent_ok
        && path
            .file_name()
            .is_some_and(|name| !name.is_empty() && name != OsStr::new("."))
}

fn record_stage_allowed(entry: &ImportEntry, stage_path: &Path) -> bool {
    let Some(target_parent) = entry.target.parent() else {
        return false;
    };
    if stage_path.parent() != Some(target_parent) {
        return false;
    }
    let Some(final_name) = entry.target.file_name() else {
        return false;
    };
    let Some(stage_name) = stage_path.file_name() else {
        return false;
    };
    let Some(rest) = stage_name.as_bytes().strip_prefix(final_name.as_bytes()) else {
        return false;
    };
    rest.len() > b"..tmp".len() && rest.starts_with(b".") && rest.ends_with(b".tmp")
}

fn split_parent_file(path: &Path) -> Result<(&Path, &OsStr), ImportError> {
    let parent = path.parent().ok_or_else(|| {
        ImportError::Io(format!("path {} has no parent directory", path.display()))
    })?;
    let name = path
        .file_name()
        .ok_or_else(|| ImportError::Io(format!("path {} has no file name", path.display())))?;
    Ok((parent, name))
}

fn open_dir_abs(path: &Path, create: bool, owner: Owner) -> Result<Option<File>, ImportError> {
    let root = cstring(OsStr::new("/"))?;
    let fd = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(ImportError::io(
            "open filesystem root",
            std::io::Error::last_os_error(),
        ));
    }
    let mut dir = unsafe { File::from_raw_fd(fd) };
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => {
                let Some(next) = open_dir_child(&dir, part, create, owner)? else {
                    return Ok(None);
                };
                dir = next;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => {
                return Err(ImportError::refused(format!(
                    "path {} is not a normalized absolute directory",
                    path.display()
                )));
            }
        }
    }
    Ok(Some(dir))
}

fn open_dir_child(
    parent: &File,
    name: &OsStr,
    create: bool,
    owner: Owner,
) -> Result<Option<File>, ImportError> {
    let c_name = cstring(name)?;
    let mut created = false;
    loop {
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
            )
        };
        if fd >= 0 {
            let file = unsafe { File::from_raw_fd(fd) };
            if created {
                let setup = (|| -> Result<(), ImportError> {
                    set_fd_mode(&file, 0o700)?;
                    if unsafe { libc::geteuid() } == 0
                        && let Some((uid, gid)) = owner
                    {
                        fchown_fd(&file, uid, gid)?;
                    }
                    validate_dir_fd(&file, name)?;
                    Ok(())
                })();
                if let Err(err) = setup {
                    drop(file);
                    let _ = unsafe {
                        libc::unlinkat(parent.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR)
                    };
                    return Err(err);
                }
            } else {
                validate_dir_fd(&file, name)?;
            }
            return Ok(Some(file));
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(code) if code == libc::ENOENT && create => {
                let rc = unsafe { libc::mkdirat(parent.as_raw_fd(), c_name.as_ptr(), 0o700) };
                if rc == 0 {
                    if let Err(err) = sync_fd(
                        parent,
                        &format!("sync parent of directory {}", name.to_string_lossy()),
                    ) {
                        let _ = unsafe {
                            libc::unlinkat(parent.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR)
                        };
                        return Err(err);
                    }
                    created = true;
                    continue;
                }
                let mkdir_err = std::io::Error::last_os_error();
                if mkdir_err.raw_os_error() == Some(libc::EEXIST) {
                    created = false;
                    continue;
                }
                return Err(ImportError::io(
                    format!("create directory {}", name.to_string_lossy()),
                    mkdir_err,
                ));
            }
            Some(code) if code == libc::ENOENT => return Ok(None),
            Some(code) if code == libc::ELOOP || code == libc::ENOTDIR || code == libc::EISDIR => {
                return Err(ImportError::refused(format!(
                    "path component {} is not a safe directory",
                    name.to_string_lossy()
                )));
            }
            _ => {
                return Err(ImportError::io(
                    format!("open directory {}", name.to_string_lossy()),
                    err,
                ));
            }
        }
    }
}

fn validate_dir_fd(dir: &File, name: &OsStr) -> Result<(), ImportError> {
    let meta = dir.metadata().map_err(|err| {
        ImportError::io(format!("inspect directory {}", name.to_string_lossy()), err)
    })?;
    if !meta.file_type().is_dir() {
        return Err(ImportError::refused(format!(
            "path component {} is not a directory",
            name.to_string_lossy()
        )));
    }
    let euid = unsafe { libc::geteuid() };
    let uid = meta.uid();
    if euid != 0 && uid != euid && uid != 0 {
        return Err(ImportError::refused(format!(
            "directory {} is owned by uid {uid}, expected {euid} or 0",
            name.to_string_lossy()
        )));
    }
    let mode = meta.mode();
    if mode & 0o022 != 0 {
        let sticky_root = uid == 0 && (mode & 0o1000 != 0);
        if !sticky_root {
            return Err(ImportError::refused(format!(
                "directory {} must not be group- or world-writable",
                name.to_string_lossy()
            )));
        }
    }
    Ok(())
}

fn list_dir_names(dir: &File) -> Result<Vec<OsString>, ImportError> {
    let path = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
    let entries = std::fs::read_dir(&path)
        .map_err(|err| ImportError::io(format!("list directory {}", path.display()), err))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|err| ImportError::io(format!("read directory {}", path.display()), err))?;
        names.push(entry.file_name());
    }
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    Ok(names)
}

fn open_read_at(parent: &File, name: &OsStr) -> Result<File, std::io::Error> {
    let c_name = CString::new(name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn create_file_at(dir: &File, name: &OsStr, owner: Owner) -> Result<File, ImportError> {
    let c_name = cstring(name)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_WRONLY
                | libc::O_CREAT
                | libc::O_EXCL
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
            0o600 as libc::mode_t,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(code) if code == libc::ELOOP || code == libc::ENOTDIR || code == libc::EEXIST => {
                Err(ImportError::refused(format!(
                    "refusing to create {} through a symlink or existing entry",
                    name.to_string_lossy()
                )))
            }
            _ => Err(ImportError::io(
                format!("create {}", name.to_string_lossy()),
                err,
            )),
        };
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let setup = (|| -> Result<(), ImportError> {
        set_fd_mode(&file, 0o600)?;
        if unsafe { libc::geteuid() } == 0
            && let Some((uid, gid)) = owner
        {
            fchown_fd(&file, uid, gid)?;
        }
        Ok(())
    })();
    if let Err(err) = setup {
        drop(file);
        let _ = unlink_at(dir, name, 0);
        return Err(err);
    }
    Ok(file)
}

fn stat_at_opt(dir: &File, name: &OsStr) -> Result<Option<libc::stat>, ImportError> {
    let c_name = cstring(name)?;
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc == 0 {
        return Ok(Some(stat));
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ENOENT) || err.raw_os_error() == Some(libc::ENOTDIR) {
        Ok(None)
    } else {
        Err(ImportError::io(
            format!("inspect {}", name.to_string_lossy()),
            err,
        ))
    }
}

fn rename_at_dir(
    old_dir: &File,
    old_name: &OsStr,
    new_dir: &File,
    new_name: &OsStr,
) -> Result<(), std::io::Error> {
    let old_c = CString::new(old_name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let new_c = CString::new(new_name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let rc = unsafe {
        libc::renameat(
            old_dir.as_raw_fd(),
            old_c.as_ptr(),
            new_dir.as_raw_fd(),
            new_c.as_ptr(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn rename_at_dir_with_flags(
    old_dir: &File,
    old_name: &OsStr,
    new_dir: &File,
    new_name: &OsStr,
    flags: libc::c_uint,
) -> Result<(), std::io::Error> {
    let old_c = CString::new(old_name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let new_c = CString::new(new_name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            old_dir.as_raw_fd(),
            old_c.as_ptr(),
            new_dir.as_raw_fd(),
            new_c.as_ptr(),
            flags,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn rename_at_dir_noreplace(
    old_dir: &File,
    old_name: &OsStr,
    new_dir: &File,
    new_name: &OsStr,
) -> Result<(), std::io::Error> {
    const RENAME_NOREPLACE: libc::c_uint = 1;
    rename_at_dir_with_flags(old_dir, old_name, new_dir, new_name, RENAME_NOREPLACE)
}

fn rename_at_dir_exchange(
    old_dir: &File,
    old_name: &OsStr,
    new_dir: &File,
    new_name: &OsStr,
) -> Result<(), std::io::Error> {
    const RENAME_EXCHANGE: libc::c_uint = 2;
    rename_at_dir_with_flags(old_dir, old_name, new_dir, new_name, RENAME_EXCHANGE)
}

fn unlink_at(dir: &File, name: &OsStr, flags: i32) -> Result<(), std::io::Error> {
    let c_name = CString::new(name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), c_name.as_ptr(), flags) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn sync_fd(fd: &File, context: &str) -> Result<(), ImportError> {
    let rc = unsafe { libc::fsync(fd.as_raw_fd()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(ImportError::io(context, std::io::Error::last_os_error()))
    }
}

fn ensure_private_dir(fd: &File, context: &str) -> Result<(), ImportError> {
    let meta = fd
        .metadata()
        .map_err(|err| ImportError::io(format!("inspect {context}"), err))?;
    if meta.mode() & 0o777 != 0o700 {
        set_fd_mode(fd, 0o700)?;
    }
    Ok(())
}

fn set_fd_mode(fd: &File, mode: u32) -> Result<(), ImportError> {
    let rc = unsafe { libc::fchmod(fd.as_raw_fd(), mode) };
    if rc == 0 {
        Ok(())
    } else {
        Err(ImportError::io(
            format!("set permissions {mode:o}"),
            std::io::Error::last_os_error(),
        ))
    }
}

fn fchown_fd(fd: &File, uid: u32, gid: u32) -> Result<(), ImportError> {
    let rc = unsafe { libc::fchown(fd.as_raw_fd(), uid, gid) };
    if rc == 0 {
        Ok(())
    } else {
        Err(ImportError::io(
            format!("set ownership {uid}:{gid}"),
            std::io::Error::last_os_error(),
        ))
    }
}

fn cstring(value: &OsStr) -> Result<CString, ImportError> {
    CString::new(value.as_bytes()).map_err(|_| ImportError::refused("path contains a NUL byte"))
}

fn is_symlink_mode(mode: libc::mode_t) -> bool {
    (mode & libc::S_IFMT) == libc::S_IFLNK
}

fn is_regular_mode(mode: libc::mode_t) -> bool {
    (mode & libc::S_IFMT) == libc::S_IFREG
}

fn is_dir_mode(mode: libc::mode_t) -> bool {
    (mode & libc::S_IFMT) == libc::S_IFDIR
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex(digest.as_slice())
}

fn sha256_reader<R: Read>(reader: &mut R) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; IO_CHUNK];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(hex(digest.as_slice()))
}

fn sha256_reader_bounded<R: Read>(reader: &mut R, limit: u64) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; IO_CHUNK];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "size overflow"))?;
        if total > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "file exceeds size limit",
            ));
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(hex(digest.as_slice()))
}

fn copy_reader_to_writer_bounded<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    limit: u64,
) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; IO_CHUNK];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "size overflow"))?;
        if total > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "file exceeds size limit",
            ));
        }
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read])?;
    }
    let digest = hasher.finalize();
    Ok(hex(digest.as_slice()))
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
