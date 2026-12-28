//! Pure TUN session journal recovery helpers shared across GTK and GPUI.

use std::path::Path;

use v2ray_rs_core::models::{BackendType, ValidationError, validate_tun_interface_name};
use v2ray_rs_core::persistence::{AppPaths, PersistenceError, TunPhase, TunSession};
use v2ray_rs_core::rotating_log::{DEFAULT_MAX_BYTES, RotatingFileWriter};

/// Validates an interface name before it becomes a helper argument. Leading
/// hyphens are rejected so a value can never be parsed as an option.
pub fn validate_recovery_interface_name(iface: &str) -> Result<(), ValidationError> {
    if iface.starts_with('-') {
        return Err(ValidationError::InvalidTunInterface(iface.to_string()));
    }
    validate_tun_interface_name(iface)
}

#[derive(Debug)]
pub struct RecoveryFailure {
    pub session: Option<TunSession>,
    pub timed_out: bool,
    /// Journal file the operator must remove once kernel cleanup is verified.
    pub journal_file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryOutcome {
    Clean,
    Recovered,
    ForeignControllerAlive { pid: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorRecoveryOutcome {
    Recovered,
    ForeignControllerAlive { pid: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorRecoveryTargetError {
    ForeignControllerAlive { pid: u32 },
    InvalidInterface { iface: String },
}

fn live_foreign_controller_with(
    session: &TunSession,
    alive: impl Fn(u32, u64) -> bool,
) -> Option<u32> {
    let ownership = session.ownership.as_ref()?;
    let pid = ownership.controller.pid;
    (pid != std::process::id() && alive(pid, ownership.controller.start_time_ticks)).then_some(pid)
}

fn live_foreign_controller(session: &TunSession) -> Option<u32> {
    live_foreign_controller_with(session, crate::pid::controller_alive)
}

pub fn recover_flag(backend: BackendType) -> &'static str {
    match backend {
        BackendType::SingBox => "--singbox",
        _ => "--xray",
    }
}

pub fn unverifiable_journal_file(paths: &AppPaths) -> String {
    let path = if paths.tun_session_path().exists() {
        paths.tun_session_path()
    } else {
        paths.legacy_tun_session_path()
    };
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub fn retire_stopped_tun_journal(paths: &AppPaths) -> Result<(), PersistenceError> {
    let Some(session) = v2ray_rs_core::persistence::load_tun_session_result(paths)? else {
        return Ok(());
    };
    let retirable = session.ownership.as_ref().is_some_and(|ownership| {
        ownership.phase == TunPhase::Complete
            && ownership.resources.is_empty()
            && ownership.pending.is_none()
    });
    if retirable {
        v2ray_rs_core::persistence::clear_tun_session(paths)
    } else {
        Ok(())
    }
}

/// If a TUN session marker is present, runs the route helper's recovery pass
/// and clears the marker only after successful recovery.
pub async fn recover_tun_session(
    paths: &AppPaths,
    helper: &Path,
) -> Result<RecoveryOutcome, Box<RecoveryFailure>> {
    let session = v2ray_rs_core::persistence::load_tun_session_result(paths).map_err(|error| {
        log::warn!("read TUN recovery journal: {error}");
        RecoveryFailure {
            session: None,
            timed_out: false,
            journal_file: None,
        }
    })?;
    let Some(session) = session else {
        return Ok(RecoveryOutcome::Clean);
    };
    let ownership = session.ownership.as_ref();
    if v2ray_rs_core::persistence::retirable_tun_session(&session) {
        return v2ray_rs_core::persistence::clear_tun_session(paths)
            .map(|()| RecoveryOutcome::Clean)
            .map_err(|_| {
                Box::new(RecoveryFailure {
                    session: Some(session),
                    timed_out: false,
                    journal_file: None,
                })
            });
    }
    if validate_recovery_interface_name(&session.iface).is_err() {
        log::warn!(
            "TUN journal interface name `{}` is invalid. Explicit operator recovery is required",
            session.iface
        );
        return Err(Box::new(RecoveryFailure {
            session: Some(session),
            timed_out: false,
            journal_file: None,
        }));
    }
    if ownership.is_none_or(|ownership| ownership.verify_epoch().is_err()) {
        let journal_file = unverifiable_journal_file(paths);
        log::warn!(
            "TUN ownership cannot be established. Explicit operator recovery is required. \
             Unverifiable journal: {journal_file}"
        );
        return Err(Box::new(RecoveryFailure {
            session: Some(session),
            timed_out: false,
            journal_file: Some(journal_file),
        }));
    }
    if session.backend != BackendType::Xray {
        log::warn!(
            "sing-box recovery has no verifiable ownership. Explicit operator recovery is required"
        );
        return Err(Box::new(RecoveryFailure {
            session: Some(session),
            timed_out: false,
            journal_file: None,
        }));
    }
    let ownership = session.ownership.as_ref().expect("verified ownership");
    if let Some(pid) = live_foreign_controller(&session) {
        return Ok(RecoveryOutcome::ForeignControllerAlive { pid });
    }
    let mut journal_arg = std::ffi::OsString::from("--journal=");
    journal_arg.push(paths.tun_session_path().as_os_str());
    let args: Vec<std::ffi::OsString> = vec![
        "recover".into(),
        recover_flag(session.backend).into(),
        "--iface".into(),
        session.iface.clone().into(),
        journal_arg,
        "--session-id".into(),
        ownership.session_id.to_string().into(),
    ];
    let run = crate::run_helper(helper, &args, crate::HELPER_TIMEOUT).await;
    let outcome = match &run.result {
        Ok(()) => {
            log::info!("recovered leftover TUN state on {}", session.iface);
            "recover ok".to_string()
        }
        Err(err) => {
            log::warn!("tun {err}");
            err.clone()
        }
    };
    match RotatingFileWriter::open(paths.logs_dir().join("backend.log"), DEFAULT_MAX_BYTES) {
        Ok(log) => {
            for line in &run.output {
                log.append_line("helper", line);
            }
            log.append_line("helper", &outcome);
        }
        Err(err) => log::warn!("open backend log: {err}"),
    }
    let result = run.result.and_then(|()| {
        v2ray_rs_core::persistence::clear_tun_session(paths).map_err(|err| {
            log::warn!("clear recovered TUN session marker: {err}");
            err.to_string()
        })
    });
    match result {
        Ok(()) => Ok(RecoveryOutcome::Recovered),
        Err(_) => Err(Box::new(RecoveryFailure {
            session: Some(session),
            timed_out: run.timed_out,
            journal_file: None,
        })),
    }
}

/// Re-reads the journal right before elevation and validates its interface.
/// A live foreign controller refuses operator recovery. Legacy journals
/// without ownership evidence and unreadable journals retain the explicit
/// recovery path using the validated settings fallback.
pub fn operator_recovery_target(
    paths: &AppPaths,
    fallback_iface: &str,
    fallback_backend: BackendType,
) -> Result<(String, BackendType), OperatorRecoveryTargetError> {
    operator_recovery_target_with(
        paths,
        fallback_iface,
        fallback_backend,
        crate::pid::controller_alive,
    )
}

fn operator_recovery_target_with(
    paths: &AppPaths,
    fallback_iface: &str,
    fallback_backend: BackendType,
    alive: impl Fn(u32, u64) -> bool,
) -> Result<(String, BackendType), OperatorRecoveryTargetError> {
    let journal = match v2ray_rs_core::persistence::load_tun_session_result(paths) {
        Ok(journal) => journal,
        Err(error) => {
            log::warn!("read TUN journal before operator recovery: {error}");
            None
        }
    };
    let (iface, backend) = match journal {
        Some(session) => {
            if let Some(pid) = live_foreign_controller_with(&session, &alive) {
                return Err(OperatorRecoveryTargetError::ForeignControllerAlive { pid });
            }
            (session.iface, session.backend)
        }
        None => (fallback_iface.to_owned(), fallback_backend),
    };
    if validate_recovery_interface_name(&iface).is_err() {
        return Err(OperatorRecoveryTargetError::InvalidInterface { iface });
    }
    Ok((iface, backend))
}

/// Records a confirmed operator recovery attempt and, only after the helper
/// exited 0, retires the journal so the next connect prepares a fresh session.
pub fn finish_operator_recovery(
    paths: &AppPaths,
    iface: &str,
    run: crate::HelperRun,
) -> Result<(), String> {
    let outcome = match &run.result {
        Ok(()) => "recover ok".to_string(),
        Err(err) => err.clone(),
    };
    match RotatingFileWriter::open(paths.logs_dir().join("backend.log"), DEFAULT_MAX_BYTES) {
        Ok(log) => {
            for line in &run.output {
                log.append_line("helper", line);
            }
            log.append_line("helper", &outcome);
        }
        Err(err) => log::warn!("open backend log: {err}"),
    }
    log::info!("operator recovery for {iface}: {outcome}");
    match run.result {
        Ok(()) => v2ray_rs_core::persistence::clear_tun_session(paths).map_err(|err| {
            log::warn!("clear operator-recovered TUN session: {err}");
            err.to_string()
        }),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use v2ray_rs_core::persistence::{TunOwnership, TunSession, save_tun_session};
    use v2ray_rs_core::profile::AppProfile;

    fn journal_paths(iface: &str, ownership: Option<TunOwnership>) -> (TempDir, AppPaths) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        save_tun_session(
            &paths,
            &TunSession {
                backend: BackendType::Xray,
                iface: iface.to_owned(),
                ownership,
            },
        )
        .expect("save TUN journal");
        (tmp, paths)
    }

    #[test]
    fn operator_recovery_target_rejects_a_live_foreign_controller() {
        let mut ownership = TunOwnership::new().expect("ownership");
        ownership.controller.pid = std::process::id().wrapping_add(1);
        let pid = ownership.controller.pid;
        let (_tmp, paths) = journal_paths("tun9", Some(ownership));

        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::SingBox, |_, _| true),
            Err(OperatorRecoveryTargetError::ForeignControllerAlive { pid })
        );
    }

    #[test]
    fn operator_recovery_target_allows_current_and_dead_controllers() {
        let ownership = TunOwnership::new().expect("ownership");
        let (_tmp, paths) = journal_paths("tun9", Some(ownership));
        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::SingBox, |_, _| true),
            Ok(("tun9".into(), BackendType::Xray))
        );

        let mut ownership = TunOwnership::new().expect("ownership");
        ownership.controller.pid = std::process::id().wrapping_add(1);
        let (_tmp, paths) = journal_paths("tun8", Some(ownership));
        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::SingBox, |_, _| false),
            Ok(("tun8".into(), BackendType::Xray))
        );
    }

    #[test]
    fn operator_recovery_target_validates_journal_and_fallback_interfaces() {
        let ownership = TunOwnership::new().expect("ownership");
        let (_tmp, paths) = journal_paths("Bad Interface", Some(ownership));
        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::Xray, |_, _| false),
            Err(OperatorRecoveryTargetError::InvalidInterface {
                iface: "Bad Interface".into()
            })
        );

        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        assert_eq!(
            operator_recovery_target_with(&paths, "Bad Interface", BackendType::Xray, |_, _| true),
            Err(OperatorRecoveryTargetError::InvalidInterface {
                iface: "Bad Interface".into()
            })
        );
    }

    #[test]
    fn operator_recovery_target_preserves_legacy_and_unreadable_journal_recovery() {
        let (_tmp, paths) = journal_paths("tun9", None);
        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::SingBox, |_, _| true),
            Ok(("tun9".into(), BackendType::Xray))
        );

        let (_tmp, paths) = journal_paths("tun9", Some(TunOwnership::new().expect("ownership")));
        std::fs::write(paths.tun_session_path(), b"{not json").expect("corrupt journal");
        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::SingBox, |_, _| true),
            Ok(("tun0".into(), BackendType::SingBox))
        );
    }

    #[test]
    fn recovery_interface_validation_rejects_option_like_names() {
        assert!(validate_recovery_interface_name("-tun0").is_err());
        assert!(validate_recovery_interface_name("--force-legacy").is_err());
        assert!(validate_recovery_interface_name("tun-0").is_ok());
        assert!(validate_recovery_interface_name("tun0").is_ok());
    }

    #[test]
    fn operator_recovery_target_rejects_option_like_journal_interface() {
        let ownership = TunOwnership::new().expect("ownership");
        let (_tmp, paths) = journal_paths("-tun9", Some(ownership));
        assert_eq!(
            operator_recovery_target_with(&paths, "tun0", BackendType::Xray, |_, _| false),
            Err(OperatorRecoveryTargetError::InvalidInterface {
                iface: "-tun9".into()
            })
        );
        assert!(paths.tun_session_path().exists());
    }

    #[tokio::test]
    async fn startup_recovery_rejects_option_like_journal_interface_without_helper() {
        use std::os::unix::fs::PermissionsExt;

        let ownership = TunOwnership::new().expect("ownership");
        let (tmp, paths) = journal_paths("-tun9", Some(ownership));
        let called = tmp.path().join("called");
        let helper = tmp.path().join("netctl");
        std::fs::write(&helper, format!("#!/bin/sh\ntouch {}\n", called.display()))
            .expect("write helper");
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755))
            .expect("chmod helper");

        let failure = recover_tun_session(&paths, &helper).await.unwrap_err();
        assert!(!called.exists());
        assert!(paths.tun_session_path().exists());
        assert_eq!(
            failure.session.as_ref().map(|s| s.iface.as_str()),
            Some("-tun9")
        );
    }
}
