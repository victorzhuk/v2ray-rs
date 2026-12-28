//! TUN session journal recovery helpers shared across GTK and GPUI.

use v2ray_rs_core::persistence::TunSession;

pub(crate) use v2ray_rs_process::tun_recovery::{
    OperatorRecoveryOutcome, OperatorRecoveryTargetError, RecoveryFailure, RecoveryOutcome,
    finish_operator_recovery, operator_recovery_target, recover_flag, recover_tun_session,
    retire_stopped_tun_journal,
};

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
