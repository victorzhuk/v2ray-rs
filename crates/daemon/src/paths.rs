use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use v2ray_rs_core::cli::PathOverrides;
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::profile::{AppProfile, StdEnv};

use crate::cli::Args;

#[derive(Debug)]
pub struct ResolvedPaths {
    pub paths: AppPaths,
    pub listener_socket: PathBuf,
}

pub fn resolve(args: &Args) -> Result<ResolvedPaths, String> {
    let cli_paths = args.cli_paths();

    let mut paths = if args.system {
        if let Some(profile) = &args.profile {
            let parsed =
                AppProfile::parse(profile).map_err(|err| format!("invalid profile: {err}"))?;
            if parsed != AppProfile::Production {
                return Err("--system always uses the production profile".to_string());
            }
        }
        let overrides = PathOverrides::resolve(&cli_paths, &StdEnv);
        AppPaths::for_system(&overrides).map_err(|err| format!("resolve system paths: {err}"))?
    } else {
        let profile = AppProfile::resolve(args.profile.as_deref(), &StdEnv)
            .map_err(|err| format!("invalid profile: {err}"))?;
        let overrides = PathOverrides::resolve(&cli_paths, &StdEnv);
        AppPaths::with_overrides(profile, &overrides)
            .map_err(|err| format!("resolve profile paths: {err}"))?
    };

    if let Some(socket) = &args.socket {
        paths
            .set_daemon_socket(socket.clone())
            .map_err(|err| format!("invalid --socket: {err}"))?;
    }

    let system = args.system;
    let listener_socket = paths.daemon_socket_path().to_path_buf();
    let socket_parent = listener_socket
        .parent()
        .ok_or_else(|| "daemon socket path has no parent directory".to_string())?;

    validate_workspace_roots(&paths, system, true)?;
    if system {
        verify_runtime_mode(&paths)?;
        verify_socket_parent_present(socket_parent, system, false)?;
        ensure_system_runtime(&paths)?;
    } else {
        verify_socket_parent_present(socket_parent, system, true)?;
        ensure_user_runtime(&paths)?;
    }

    Ok(ResolvedPaths {
        paths,
        listener_socket,
    })
}

/// Verifies the workspace roots and socket parent after workspace
/// initialization created the required directories.
pub fn verify_prepared_workspace(
    paths: &AppPaths,
    system: bool,
    listener_socket: &Path,
) -> Result<(), String> {
    let socket_parent = listener_socket
        .parent()
        .ok_or_else(|| "daemon socket path has no parent directory".to_string())?;
    validate_workspace_roots(paths, system, false)?;
    if system {
        verify_runtime_mode(paths)?;
    }
    verify_socket_parent(socket_parent, system)
}

fn validate_workspace_roots(
    paths: &AppPaths,
    system: bool,
    allow_missing: bool,
) -> Result<(), String> {
    for root in [
        paths.config_dir(),
        paths.data_dir(),
        paths.cache_dir(),
        paths.runtime_dir(),
        paths.state_dir(),
    ] {
        validate_directory_chain(root, system, allow_missing)?;
    }
    Ok(())
}

fn verify_runtime_mode(paths: &AppPaths) -> Result<(), String> {
    let runtime = paths.runtime_dir();
    match std::fs::symlink_metadata(runtime) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(format!(
                    "runtime directory {} is not a real directory",
                    runtime.display()
                ));
            }
            if meta.mode() & 0o077 != 0 {
                return Err(format!(
                    "runtime directory {} must not be accessible by group or others",
                    runtime.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "inspect runtime directory {}: {err}",
            runtime.display()
        )),
    }
}

fn ensure_system_runtime(paths: &AppPaths) -> Result<(), String> {
    let runtime = paths.runtime_dir();
    validate_directory_chain(runtime, true, true)?;
    match std::fs::symlink_metadata(runtime) {
        Ok(meta) => {
            verify_directory_component(runtime, &meta, true, true)?;
            if meta.mode() & 0o077 != 0 {
                return Err(format!(
                    "runtime directory {} must not be accessible by group or others",
                    runtime.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .recursive(false)
                .create(runtime)
                .map_err(|err| format!("create runtime directory {}: {err}", runtime.display()))?;
            std::fs::set_permissions(runtime, std::fs::Permissions::from_mode(0o700)).map_err(
                |err| format!("set runtime directory mode {}: {err}", runtime.display()),
            )?;
            Ok(())
        }
        Err(err) => Err(format!(
            "inspect runtime directory {}: {err}",
            runtime.display()
        )),
    }
}

fn ensure_user_runtime(paths: &AppPaths) -> Result<(), String> {
    let runtime = paths.runtime_dir();
    validate_directory_chain(runtime, false, true)?;
    match std::fs::symlink_metadata(runtime) {
        Ok(meta) => verify_directory_component(runtime, &meta, false, true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(runtime)
                .map_err(|err| format!("create runtime directory {}: {err}", runtime.display()))?;
            std::fs::set_permissions(runtime, std::fs::Permissions::from_mode(0o700)).map_err(
                |err| format!("set runtime directory mode {}: {err}", runtime.display()),
            )?;
            Ok(())
        }
        Err(err) => Err(format!(
            "inspect runtime directory {}: {err}",
            runtime.display()
        )),
    }
}

fn verify_socket_parent_present(
    parent: &Path,
    system: bool,
    allow_missing: bool,
) -> Result<(), String> {
    validate_directory_chain(parent, system, allow_missing)
}

/// Verifies that a socket's parent directory cannot be swapped or written by
/// another user, and that every existing path component is a real directory
/// owned by the daemon UID or root.
pub fn verify_socket_parent(parent: &Path, system: bool) -> Result<(), String> {
    validate_directory_chain(parent, system, false)
}

fn validate_directory_chain(path: &Path, system: bool, allow_missing: bool) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("path {} must be absolute", path.display()));
    }

    let mut prefixes = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => {
                current.push("/");
            }
            Component::Normal(part) => {
                if current.as_os_str().is_empty() {
                    current.push("/");
                }
                current.push(part);
                prefixes.push(current.clone());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!(
                    "path {} must not contain '..' components",
                    path.display()
                ));
            }
            Component::Prefix(_) => {
                return Err(format!("unsupported path {}", path.display()));
            }
        }
    }

    let last = prefixes.len().saturating_sub(1);
    for (index, prefix) in prefixes.iter().enumerate() {
        let is_final = index == last;
        match std::fs::symlink_metadata(prefix) {
            Ok(meta) => verify_directory_component(prefix, &meta, system, is_final)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if allow_missing {
                    break;
                }
                return Err(format!("directory {} does not exist", prefix.display()));
            }
            Err(err) => return Err(format!("inspect {}: {err}", prefix.display())),
        }
    }
    Ok(())
}

fn verify_directory_component(
    path: &Path,
    meta: &std::fs::Metadata,
    system: bool,
    is_final: bool,
) -> Result<(), String> {
    if meta.file_type().is_symlink() {
        return Err(format!(
            "path component {} must not be a symlink",
            path.display()
        ));
    }
    if !meta.file_type().is_dir() {
        return Err(format!(
            "path component {} is not a directory",
            path.display()
        ));
    }

    let euid = nix_euid();
    let uid = meta.uid();
    let allowed_owner = if is_final {
        uid == euid || (system && uid == 0)
    } else {
        uid == euid || uid == 0
    };
    if !allowed_owner {
        return Err(format!(
            "directory {} is owned by uid {}, expected {euid}{}",
            path.display(),
            uid,
            if system { " or 0" } else { "" }
        ));
    }

    let mode = meta.mode();
    if mode & 0o022 != 0 {
        let sticky_root = (mode & 0o1000 != 0) && uid == 0 && !is_final;
        if !sticky_root {
            return Err(format!(
                "directory {} must not be group- or world-writable",
                path.display()
            ));
        }
    }
    Ok(())
}

fn nix_euid() -> libc::uid_t {
    unsafe { libc::geteuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_symlinked_socket_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let link = tmp.path().join("link");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(verify_socket_parent(&link, false).is_err());
    }

    #[test]
    fn rejects_symlinked_ancestor_component() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let link = tmp.path().join("link");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(real.join("run")).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(verify_socket_parent(&link.join("run"), false).is_err());
    }

    #[test]
    fn accepts_private_user_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("run");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        verify_socket_parent(&parent, false).unwrap();
    }

    #[test]
    fn allows_temp_paths_beneath_root_sticky_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        validate_directory_chain(&root, false, false).unwrap();
    }

    #[test]
    fn system_parent_is_accepted_without_chmod() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("run");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        verify_socket_parent(&parent, true).unwrap();
        let mode = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
    }

    #[test]
    fn rejects_group_writable_parent_without_chmod() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("run");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(verify_socket_parent(&parent, true).is_err());
        let mode = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o770);
    }

    #[test]
    fn rejects_group_writable_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let mid = tmp.path().join("mid");
        let parent = mid.join("run");
        std::fs::create_dir(&mid).unwrap();
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&mid, std::fs::Permissions::from_mode(0o770)).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(verify_socket_parent(&parent, false).is_err());
    }

    #[test]
    fn rejects_world_writable_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("run");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(verify_socket_parent(&parent, false).is_err());
    }

    #[test]
    fn rejects_world_writable_workspace_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(validate_directory_chain(&root, true, false).is_err());
    }

    #[test]
    fn missing_directory_is_rejected_only_when_required() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("missing");
        assert!(validate_directory_chain(&missing, false, true).is_ok());
        assert!(validate_directory_chain(&missing, false, false).is_err());
    }
}
