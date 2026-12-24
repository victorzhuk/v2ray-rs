//! Pure TUN session journal recovery helpers shared across GTK and GPUI.

use std::path::Path;

use v2ray_rs_core::models::BackendType;
use v2ray_rs_core::persistence::{AppPaths, PersistenceError, TunPhase, TunSession};
use v2ray_rs_core::rotating_log::{DEFAULT_MAX_BYTES, RotatingFileWriter};

#[derive(Debug)]
pub(crate) struct RecoveryFailure {
    pub(crate) session: Option<TunSession>,
    pub(crate) timed_out: bool,
    /// Journal file the operator must remove once kernel cleanup is verified.
    pub(crate) journal_file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryOutcome {
    Clean,
    Recovered,
    ForeignControllerAlive { pid: u32 },
}

pub(crate) fn foreign_controller_notice(pid: u32) -> String {
    let template = crate::i18n::tr(
        "TUN session is held by a live instance (PID {pid}). Disconnect it there before connecting",
    );
    template.replace("{pid}", &pid.to_string())
}

pub(crate) fn recovery_hint(session: &TunSession) -> String {
    format!(
        "{} interface {}",
        recover_flag(session.backend).trim_start_matches("--"),
        session.iface
    )
}

pub(crate) fn recover_flag(backend: BackendType) -> &'static str {
    match backend {
        BackendType::SingBox => "--singbox",
        _ => "--xray",
    }
}

pub(crate) fn unverifiable_journal_file(paths: &AppPaths) -> String {
    let path = if paths.tun_session_path().exists() {
        paths.tun_session_path()
    } else {
        paths.legacy_tun_session_path()
    };
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

#[cfg(feature = "gpui-ui")]
pub(crate) fn format_recovery_failure(failure: &RecoveryFailure) -> String {
    let Some(session) = &failure.session else {
        return "TUN journal cannot be read. Explicit operator recovery is required".into();
    };
    let hint = recovery_hint(session);
    if let Some(file) = &failure.journal_file {
        format!(
            "TUN route recovery failed for {hint}. Inspect logs before operator recovery. \
             Remove {file} only after verified cleanup"
        )
    } else if failure.timed_out {
        format!("TUN route recovery timed out for {hint}. Inspect logs before operator recovery")
    } else {
        format!("TUN route recovery failed for {hint}. Inspect logs before operator recovery")
    }
}

pub(crate) fn retire_stopped_tun_journal(paths: &AppPaths) -> Result<(), PersistenceError> {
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
pub(crate) async fn recover_tun_session(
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
    if ownership.controller.pid != std::process::id()
        && v2ray_rs_process::pid::controller_alive(
            ownership.controller.pid,
            ownership.controller.start_time_ticks,
        )
    {
        return Ok(RecoveryOutcome::ForeignControllerAlive {
            pid: ownership.controller.pid,
        });
    }
    let args = [
        "recover".to_string(),
        recover_flag(session.backend).to_string(),
        "--iface".to_string(),
        session.iface.clone(),
        "--journal".to_string(),
        paths.tun_session_path().to_string_lossy().into_owned(),
        "--session-id".to_string(),
        ownership.session_id.to_string(),
    ];
    let run = v2ray_rs_process::run_helper(helper, &args, v2ray_rs_process::HELPER_TIMEOUT).await;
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

/// Records a confirmed operator recovery attempt and, only after the helper
/// exited 0, retires the journal so the next connect prepares a fresh session.
pub(crate) fn finish_operator_recovery(
    paths: &AppPaths,
    iface: &str,
    run: v2ray_rs_process::HelperRun,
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
