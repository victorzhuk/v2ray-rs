use std::path::PathBuf;

use v2ray_rs_core::models::BackendType;
use v2ray_rs_core::persistence::{AppPaths, load_settings_or_default, tun_session_pending};
use v2ray_rs_process::operator_recover_args;
use v2ray_rs_process::tun_recovery::{
    OperatorRecoveryTargetError, RecoveryOutcome, finish_operator_recovery,
    operator_recovery_target, recover_tun_session, validate_recovery_interface_name,
};
use v2ray_rs_protocol::{ErrorBody, RecoveryKind, RecoveryState};

pub const ANTIDPI_JOURNAL_FILE: &str = "antidpi.v1.json";

fn pending_tun_operator_action(paths: &AppPaths, iface: &str, backend: BackendType) -> String {
    let target = if validate_recovery_interface_name(iface).is_ok() {
        Some((iface.to_owned(), backend))
    } else {
        let settings = load_settings_or_default(paths);
        let fallback = settings.tun.interface_name;
        validate_recovery_interface_name(&fallback)
            .is_ok()
            .then_some((fallback, settings.backend.backend_type))
    };
    match target {
        Some((iface, backend)) => {
            let args = operator_recover_args(&iface, backend).join(" ");
            format!("v2ray-rs-netctl {args}")
        }
        None => {
            "v2ray-rs-netctl recover --force-legacy (configure a valid TUN interface name first)"
                .to_string()
        }
    }
}

fn tun_pending(
    paths: &AppPaths,
    iface: &str,
    backend: BackendType,
    detail: String,
) -> RecoveryState {
    RecoveryState::Pending {
        kind: RecoveryKind::Tun,
        detail,
        operator_action: pending_tun_operator_action(paths, iface, backend),
    }
}

fn anti_pending(detail: String) -> RecoveryState {
    RecoveryState::Pending {
        kind: RecoveryKind::AntiDpi,
        detail,
        operator_action: "v2ray-rs-antidpi remove-rules --sweep".to_string(),
    }
}

pub fn antidpi_journal(paths: &AppPaths) -> PathBuf {
    paths.state_dir().join(ANTIDPI_JOURNAL_FILE)
}

async fn attempt_antidpi(paths: &AppPaths) -> Option<RecoveryState> {
    let journal = antidpi_journal(paths);
    if !journal.exists() {
        return None;
    }
    let helper = v2ray_rs_process::antidpi_path();
    let args = ["remove-rules", "--sweep"];
    let run = v2ray_rs_process::run_helper(&helper, &args, v2ray_rs_process::HELPER_TIMEOUT).await;
    if journal.exists() {
        let reason = match &run.result {
            Ok(()) => "anti-DPI helper completed but the journal remains".to_string(),
            Err(err) => format!("anti-DPI cleanup failed: {err}"),
        };
        log::warn!(
            "anti-DPI recovery pending ({reason}); journal {}",
            journal.display()
        );
        Some(anti_pending(reason))
    } else {
        log::info!("removed leftover anti-DPI rules");
        None
    }
}

pub async fn startup(paths: &AppPaths) -> RecoveryState {
    let settings = load_settings_or_default(paths);
    let fallback_iface = settings.tun.interface_name.clone();
    let fallback_backend = settings.backend.backend_type;
    let helper = v2ray_rs_process::helper_path();

    let tun_state = match recover_tun_session(paths, &helper).await {
        Ok(RecoveryOutcome::Clean | RecoveryOutcome::Recovered) => None,
        Ok(RecoveryOutcome::ForeignControllerAlive { pid }) => {
            let (iface, backend) = v2ray_rs_core::persistence::load_tun_session_result(paths)
                .ok()
                .flatten()
                .map(|session| (session.iface, session.backend))
                .unwrap_or_else(|| (fallback_iface.clone(), fallback_backend));
            Some(tun_pending(
                paths,
                &iface,
                backend,
                format!("a foreign TUN controller (pid {pid}) still owns the session"),
            ))
        }
        Err(failure) => {
            let (iface, backend) = failure
                .session
                .as_ref()
                .map(|session| (session.iface.as_str(), session.backend))
                .unwrap_or((fallback_iface.as_str(), fallback_backend));
            let detail = if failure.timed_out {
                format!("TUN recovery timed out on {iface}")
            } else if let Some(journal) = &failure.journal_file {
                format!("TUN ownership cannot be verified; remove {journal} after manual cleanup")
            } else {
                format!("TUN recovery failed on {iface}; leftover state may remain")
            };
            Some(tun_pending(paths, iface, backend, detail))
        }
    };

    let anti_state = attempt_antidpi(paths).await;

    if let Some(state) = tun_state {
        return state;
    }
    anti_state.unwrap_or(RecoveryState::Clean)
}

fn target_error(err: OperatorRecoveryTargetError) -> ErrorBody {
    match err {
        OperatorRecoveryTargetError::ForeignControllerAlive { pid } => {
            ErrorBody::validation_failed(format!(
                "a foreign TUN controller (pid {pid}) is still alive"
            ))
        }
        OperatorRecoveryTargetError::InvalidInterface { iface } => {
            ErrorBody::validation_failed(format!("invalid TUN interface name `{iface}`"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecoveryPlan {
    AntiDpi,
    Tun { iface: String, backend: BackendType },
}

fn plan_recovery(
    paths: &AppPaths,
    pending: &RecoveryState,
    requested_iface: &str,
    requested_backend: BackendType,
) -> Result<RecoveryPlan, ErrorBody> {
    if validate_recovery_interface_name(requested_iface).is_err() {
        return Err(ErrorBody::validation_failed("invalid TUN interface name"));
    }
    let RecoveryState::Pending { kind, .. } = pending else {
        return Err(ErrorBody::validation_failed("no recovery is pending"));
    };
    match kind {
        RecoveryKind::AntiDpi => Ok(RecoveryPlan::AntiDpi),
        RecoveryKind::Tun => {
            let settings = load_settings_or_default(paths);
            let (target_iface, target_backend) = operator_recovery_target(
                paths,
                &settings.tun.interface_name,
                settings.backend.backend_type,
            )
            .map_err(target_error)?;
            if target_iface != requested_iface || target_backend != requested_backend {
                return Err(ErrorBody::validation_failed(
                    "requested recovery target does not match the TUN journal or configured fallback",
                ));
            }
            Ok(RecoveryPlan::Tun {
                iface: target_iface,
                backend: target_backend,
            })
        }
        RecoveryKind::Import => Err(ErrorBody::validation_failed(
            "import recovery is not available",
        )),
    }
}

fn plan_pending_recovery(
    paths: &AppPaths,
    pending: &RecoveryState,
    expected_kind: &RecoveryKind,
    operator_release: bool,
) -> Result<RecoveryPlan, ErrorBody> {
    let RecoveryState::Pending { kind, .. } = pending else {
        return Err(ErrorBody::validation_failed("no recovery is pending"));
    };
    if kind != expected_kind {
        return Err(ErrorBody::validation_failed(
            "pending recovery kind changed; refresh status and retry",
        ));
    }
    match kind {
        RecoveryKind::AntiDpi => Ok(RecoveryPlan::AntiDpi),
        RecoveryKind::Tun => {
            if !operator_release {
                return Err(ErrorBody::validation_failed(
                    "TUN cleanup requires explicit operator release confirmation",
                ));
            }
            let settings = load_settings_or_default(paths);
            let (iface, backend) = operator_recovery_target(
                paths,
                &settings.tun.interface_name,
                settings.backend.backend_type,
            )
            .map_err(target_error)?;
            Ok(RecoveryPlan::Tun { iface, backend })
        }
        RecoveryKind::Import => Err(ErrorBody::validation_failed(
            "import recovery is not available",
        )),
    }
}

pub async fn recover_pending(
    paths: &AppPaths,
    pending: &RecoveryState,
    expected_kind: &RecoveryKind,
    operator_release: bool,
) -> Result<RecoveryState, ErrorBody> {
    let plan = plan_pending_recovery(paths, pending, expected_kind, operator_release)?;
    execute_recovery_plan(paths, plan).await
}

pub async fn recover(
    paths: &AppPaths,
    pending: &RecoveryState,
    iface: &str,
    backend: BackendType,
) -> Result<RecoveryState, ErrorBody> {
    let plan = plan_recovery(paths, pending, iface, backend)?;
    execute_recovery_plan(paths, plan).await
}

async fn execute_recovery_plan(
    paths: &AppPaths,
    plan: RecoveryPlan,
) -> Result<RecoveryState, ErrorBody> {
    match plan {
        RecoveryPlan::AntiDpi => {
            if let Some(state) = attempt_antidpi(paths).await {
                return Ok(state);
            }
            Ok(RecoveryState::Clean)
        }
        RecoveryPlan::Tun {
            iface: target_iface,
            backend: target_backend,
        } => {
            let helper = v2ray_rs_process::helper_path();
            let run =
                v2ray_rs_process::operator_recover(&helper, &target_iface, target_backend).await;
            finish_operator_recovery(paths, &target_iface, run)
                .map_err(ErrorBody::validation_failed)?;
            if let Some(state) = attempt_antidpi(paths).await {
                return Ok(state);
            }
            Ok(RecoveryState::Clean)
        }
    }
}

pub fn shutdown_clean(paths: &AppPaths) -> Result<(), String> {
    let tun_pending = tun_session_pending(paths).unwrap_or(true);
    let anti_exists = antidpi_journal(paths).exists();
    match (tun_pending, anti_exists) {
        (false, false) => Ok(()),
        (true, false) => Err(
            "TUN recovery journal remains; run v2ray-rs-netctl recover --force-legacy".to_owned(),
        ),
        (false, true) => Err(format!(
            "anti-DPI journal {} remains; run v2ray-rs-antidpi remove-rules --sweep",
            antidpi_journal(paths).display()
        )),
        (true, true) => Err(
            "TUN and anti-DPI journals remain; run v2ray-rs-netctl recover --force-legacy and v2ray-rs-antidpi remove-rules --sweep"
                .to_owned(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use v2ray_rs_core::models::AppSettings;
    use v2ray_rs_core::persistence::{
        TunOwnership, TunSession, load_settings_or_default, load_tun_session_result, save_settings,
        save_tun_session,
    };
    use v2ray_rs_core::profile::AppProfile;

    fn profile_paths(tmp: &TempDir) -> AppPaths {
        AppPaths::for_profile_in(AppProfile::Test, tmp.path())
    }

    fn pending(kind: RecoveryKind) -> RecoveryState {
        RecoveryState::Pending {
            kind,
            detail: "pending".into(),
            operator_action: "test".into(),
        }
    }

    fn write_journal(paths: &AppPaths, iface: &str, backend: BackendType) {
        save_tun_session(
            paths,
            &TunSession {
                backend,
                iface: iface.into(),
                ownership: Some(TunOwnership::new().expect("ownership")),
            },
        )
        .expect("save TUN journal");
    }

    #[test]
    fn rejects_clean_state_and_import_pending() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        assert!(plan_recovery(&paths, &RecoveryState::Clean, "tun0", BackendType::Xray).is_err());
        assert!(
            plan_recovery(
                &paths,
                &pending(RecoveryKind::Import),
                "tun0",
                BackendType::Xray
            )
            .is_err()
        );
    }

    #[test]
    fn anti_dpi_pending_plans_no_tun_target() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        write_journal(&paths, "tun9", BackendType::Xray);
        assert_eq!(
            plan_recovery(
                &paths,
                &pending(RecoveryKind::AntiDpi),
                "tun0",
                BackendType::Xray
            )
            .expect("anti-DPI plan"),
            RecoveryPlan::AntiDpi
        );
        assert!(paths.tun_session_path().exists());
    }

    #[test]
    fn tun_recovery_uses_journal_target_and_rejects_rpc_override() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        write_journal(&paths, "tun9", BackendType::Xray);
        let pending = pending(RecoveryKind::Tun);

        assert_eq!(
            plan_recovery(&paths, &pending, "tun9", BackendType::Xray).expect("journal target"),
            RecoveryPlan::Tun {
                iface: "tun9".into(),
                backend: BackendType::Xray
            }
        );
        assert!(plan_recovery(&paths, &pending, "tun0", BackendType::Xray).is_err());
        assert!(plan_recovery(&paths, &pending, "tun9", BackendType::SingBox).is_err());
        assert!(plan_recovery(&paths, &pending, "-tun9", BackendType::Xray).is_err());
        assert!(
            load_tun_session_result(&paths)
                .expect("read journal")
                .is_some()
        );
    }

    #[test]
    fn tun_recovery_rejects_unsafe_journal_interface_before_helper() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        write_journal(&paths, "-tun9", BackendType::Xray);
        let pending = pending(RecoveryKind::Tun);

        assert!(plan_recovery(&paths, &pending, "-tun9", BackendType::Xray).is_err());
        assert!(plan_recovery(&paths, &pending, "tun9", BackendType::Xray).is_err());
        assert!(paths.tun_session_path().exists());
    }

    #[test]
    fn legacy_tun_recovery_uses_validated_configured_fallback() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        let mut settings = AppSettings::default();
        settings.tun.interface_name = "tun7".into();
        save_settings(&paths, &settings).expect("save settings");
        let pending = pending(RecoveryKind::Tun);

        assert_eq!(
            plan_recovery(&paths, &pending, "tun7", BackendType::Xray).expect("fallback target"),
            RecoveryPlan::Tun {
                iface: "tun7".into(),
                backend: BackendType::Xray
            }
        );
        assert!(plan_recovery(&paths, &pending, "tun0", BackendType::Xray).is_err());

        let mut unsafe_settings = AppSettings::default();
        unsafe_settings.tun.interface_name = "-tun7".into();
        save_settings(&paths, &unsafe_settings).expect("save unsafe settings");
        assert!(plan_recovery(&paths, &pending, "tun7", BackendType::Xray).is_err());
    }

    #[test]
    fn pending_recovery_rejects_changed_kind() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);

        let changed = plan_pending_recovery(
            &paths,
            &pending(RecoveryKind::Tun),
            &RecoveryKind::AntiDpi,
            true,
        )
        .expect_err("changed kind must be rejected");
        assert!(
            changed.message.contains("kind changed"),
            "{}",
            changed.message
        );

        assert!(
            plan_pending_recovery(
                &paths,
                &pending(RecoveryKind::AntiDpi),
                &RecoveryKind::Tun,
                true,
            )
            .is_err()
        );
        assert!(
            plan_pending_recovery(&paths, &RecoveryState::Clean, &RecoveryKind::Tun, true,)
                .is_err()
        );
    }

    #[test]
    fn pending_tun_recovery_requires_operator_release() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        write_journal(&paths, "tun9", BackendType::Xray);

        let unconfirmed = plan_pending_recovery(
            &paths,
            &pending(RecoveryKind::Tun),
            &RecoveryKind::Tun,
            false,
        )
        .expect_err("unconfirmed TUN cleanup must be rejected");
        assert!(
            unconfirmed.message.contains("operator release"),
            "{}",
            unconfirmed.message
        );
        assert_eq!(
            plan_pending_recovery(
                &paths,
                &pending(RecoveryKind::Tun),
                &RecoveryKind::Tun,
                true,
            )
            .expect("confirmed TUN plan"),
            RecoveryPlan::Tun {
                iface: "tun9".into(),
                backend: BackendType::Xray
            }
        );

        assert_eq!(
            plan_pending_recovery(
                &paths,
                &pending(RecoveryKind::AntiDpi),
                &RecoveryKind::AntiDpi,
                false,
            )
            .expect("anti-DPI plan"),
            RecoveryPlan::AntiDpi
        );
    }

    #[test]
    fn pending_tun_recovery_prefers_journal_over_changed_settings() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        let mut settings = AppSettings::default();
        settings.tun.interface_name = "tun7".into();
        settings.backend.backend_type = BackendType::Xray;
        save_settings(&paths, &settings).expect("save settings");
        write_journal(&paths, "tun9", BackendType::SingBox);

        assert_eq!(
            plan_pending_recovery(
                &paths,
                &pending(RecoveryKind::Tun),
                &RecoveryKind::Tun,
                true,
            )
            .expect("journal target wins over settings"),
            RecoveryPlan::Tun {
                iface: "tun9".into(),
                backend: BackendType::SingBox
            }
        );
    }

    #[test]
    fn pending_action_never_forms_unsafe_helper_args() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = profile_paths(&tmp);
        let mut settings = AppSettings::default();
        settings.tun.interface_name = "tun7".into();
        save_settings(&paths, &settings).expect("save settings");

        let action = pending_tun_operator_action(&paths, "-tun9", BackendType::Xray);
        assert!(action.contains("--iface tun7"), "{action}");
        assert!(!action.contains("--iface -tun9"), "{action}");

        let mut unsafe_settings = AppSettings::default();
        unsafe_settings.tun.interface_name = "-tun7".into();
        save_settings(&paths, &unsafe_settings).expect("save unsafe settings");
        let action = pending_tun_operator_action(&paths, "-tun9", BackendType::Xray);
        assert!(!action.contains("--iface"), "{action}");
        assert_eq!(load_settings_or_default(&paths).tun.interface_name, "-tun7");
    }
}
