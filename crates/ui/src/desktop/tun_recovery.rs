use v2ray_rs_protocol::RecoveryState;

/// Formats daemon-owned recovery guidance for the desktop banner. The daemon
/// owns TUN journals and cleanup; the UI only renders its remediation text.
pub(crate) fn format_recovery_state(state: &RecoveryState) -> Option<String> {
    match state {
        RecoveryState::Clean => None,
        RecoveryState::Pending {
            detail,
            operator_action,
            ..
        } => {
            let detail = detail.trim();
            let action = operator_action.trim();
            match (detail.is_empty(), action.is_empty()) {
                (true, true) => None,
                (false, true) => Some(detail.to_owned()),
                (true, false) => Some(action.to_owned()),
                (false, false) => Some(format!("{detail}\n{action}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_protocol::RecoveryKind;

    #[test]
    fn formats_pending_recovery_detail_and_action() {
        assert_eq!(format_recovery_state(&RecoveryState::Clean), None);
        let state = RecoveryState::Pending {
            kind: RecoveryKind::Tun,
            detail: "helper failed".into(),
            operator_action: "retry recovery".into(),
        };
        assert_eq!(
            format_recovery_state(&state).as_deref(),
            Some("helper failed\nretry recovery")
        );
    }
}
