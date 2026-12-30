use super::*;
use v2ray_rs_protocol::{RecoveryKind, RecoveryState};

fn ready_desktop() -> Desktop {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
    desktop.project(&ProcessState::Stopped);
    desktop
}

fn pending_anti_dpi_recovery() -> Desktop {
    let mut desktop = ready_desktop();
    desktop.apply_recovery(RecoveryState::Pending {
        kind: RecoveryKind::AntiDpi,
        detail: "anti-DPI sweep failed".into(),
        operator_action: "v2ray-rs-antidpi remove-rules --sweep".into(),
    });
    desktop
}

#[test]
fn pending_daemon_recovery_blocks_connect_and_operator_recovery_clears_it_while_quit_detaches() {
    assert_eq!(
        cleanup_banner_button_label(false, false, false).as_deref(),
        Some("Retry cleanup")
    );
    assert_eq!(
        cleanup_banner_title(true, Some("anti-DPI sweep failed")),
        "Manual recovery required: anti-DPI sweep failed"
    );

    let mut desktop = pending_anti_dpi_recovery();
    assert!(desktop.cleanup_pending);
    assert!(desktop.cleanup_recovery);
    assert_eq!(
        desktop.cleanup_error.as_deref(),
        Some("anti-DPI sweep failed")
    );
    assert_eq!(
        cleanup_banner_button_label(
            desktop.cleanup_recovery,
            desktop.cleanup_retry_in_flight,
            desktop.recovery_in_flight,
        )
        .as_deref(),
        Some("Operator recovery")
    );
    assert_eq!(desktop.toggle_effect(), None);
    assert_eq!(desktop.runner_gate(), (false, true, false));

    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    assert!(desktop.begin_recovery());
    assert!(!desktop.begin_recovery());
    assert!(!desktop.request_cleanup_retry());
    assert!(matches!(
        desktop.recovery_finished(false),
        RecoveryContinuation::PresentRecovery
    ));
    assert!(desktop.cleanup_pending);
    assert!(desktop.cleanup_recovery);
    assert_eq!(desktop.toggle_effect(), None);
    assert_eq!(desktop.runner_gate(), (false, true, true));
    assert!(desktop.pending_exit);

    assert!(desktop.begin_recovery());
    assert!(matches!(
        desktop.recovery_finished(true),
        RecoveryContinuation::FinishQuit
    ));
    assert!(!desktop.cleanup_pending);
    assert!(!desktop.cleanup_recovery);
    assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
    assert!(desktop.exit_issued);

    let mut desktop = pending_anti_dpi_recovery();
    assert_eq!(desktop.toggle_effect(), None);
    assert_eq!(desktop.runner_gate(), (false, true, false));
    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
    assert!(desktop.exit_issued);
    assert!(desktop.cleanup_pending);
    assert!(desktop.cleanup_recovery);
    assert_eq!(
        desktop.cleanup_error.as_deref(),
        Some("anti-DPI sweep failed")
    );
    assert_eq!(desktop.pending_recovery_kind(), Some(RecoveryKind::AntiDpi));
    assert_eq!(desktop.toggle_effect(), None);
    assert_eq!(desktop.runner_gate(), (false, true, true));
    assert!(!desktop.request_cleanup_retry());
}

#[test]
fn quit_barrier_reports_failed_edit_once_and_ignores_stale_receipts() {
    let mut desktop = ready_desktop();
    desktop.preferences_dialog_id = 3;
    assert_eq!(desktop.rejected_edit_revision(Some((3, 9))), Some(9));
    assert_eq!(desktop.rejected_edit_revision(Some((2, 9))), None);

    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    let seq = desktop.begin_settings_write();
    let through = desktop.begin_workspace_barrier(PersistenceKind::Quit);
    assert_eq!(through, Some(seq));
    assert_eq!(
        desktop.workspace_barrier_resolved(PersistenceKind::Quit, through, None),
        FlushDecision::Wait
    );
    assert!(desktop.flush_will_report_failure(seq));
    desktop.finish_settings_write(seq);
    assert!(desktop.note_settings_failed(seq, "disk full"));
    assert_eq!(
        desktop.resume_deferred_flush(),
        FlushDecision::Unsaved {
            workspace: None,
            settings: Some("disk full".into()),
            routing: None,
        }
    );
    assert!(!desktop.pending_exit);
    assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Wait);

    let later = desktop.begin_settings_write();
    desktop.finish_settings_write(later);
    desktop.note_settings_saved(later);
    assert!(!desktop.note_settings_failed(seq, "stale failure"));
    assert!(desktop.settings_save_error.is_none());

    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
}

#[test]
fn quit_clears_pending_direct_target_and_detaches_without_stopping_session() {
    let mut desktop = ready_desktop();
    desktop.project(&ProcessState::Running);
    desktop.pending_direct_target = Some(ConnectionNodeRef::Manual {
        node_id: uuid::Uuid::nil(),
    });

    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    assert!(desktop.pending_direct_target.is_none());
    assert!(!desktop.can_mutate());
    assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
    assert_eq!(desktop.process_state, ProcessState::Running);
}

#[test]
fn bridge_failure_and_retry_restore_ready_mutation_gate() {
    let mut desktop = desktop_with_no_process();
    desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
    assert!(desktop.can_mutate());

    desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Reconnecting { attempt: 2 }));
    assert!(!desktop.can_mutate());

    desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Failed {
        manual_retry: true,
    }));
    assert!(!desktop.can_mutate());
    assert_eq!(
        desktop.bridge_error_message(),
        Some("v2ray-rsd is unavailable")
    );

    let effects = desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
    assert!(effects.refresh_status);
    assert!(desktop.can_mutate());
    assert!(desktop.bridge_error_message().is_none());

    desktop.apply_bridge_event(BridgeEvent::Error("socket closed".into()));
    assert_eq!(desktop.bridge_error_message(), Some("socket closed"));
    assert!(!desktop.can_mutate());

    desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
    assert!(desktop.bridge_error_message().is_none());
    assert!(desktop.can_mutate());
}

fn desktop_with_no_process() -> Desktop {
    Desktop::new(AppSettings::default())
}

#[test]
fn stale_cleanup_failure_cannot_replace_current_generation_cleanup() {
    let mut desktop = ready_desktop();
    desktop.project(&ProcessState::Running);
    let generation = desktop.connection_generation;
    assert!(desktop.accept_cleanup_failure(generation, "rules remain", false));
    assert!(!desktop.accept_cleanup_failure(generation.wrapping_sub(1), "stale failure", true));
    assert!(desktop.cleanup_pending);
    assert!(!desktop.cleanup_recovery);
    assert_eq!(desktop.cleanup_error.as_deref(), Some("rules remain"));

    desktop.record_session_terminal(&ProcessState::Error {
        message: "rules remain".into(),
    });
    assert!(desktop.cleanup_pending);
    desktop.record_session_terminal(&ProcessState::Stopped);
    assert!(!desktop.cleanup_pending);
    assert!(desktop.cleanup_error.is_none());
}
