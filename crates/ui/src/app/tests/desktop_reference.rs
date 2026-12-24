use super::*;

#[tokio::test(start_paused = true)]
async fn direct_target_retries_then_waits_for_cleanup_before_quit() {
    let node = ConnectionNodeRef::Manual {
        node_id: uuid::Uuid::nil(),
    };
    let mut pending = Some(node);
    let stopped = ProcessState::Stopped;
    let selected = consume_terminal_direct_state(&stopped, &mut pending).unwrap();
    assert_eq!(selected, node);
    assert!(pending.is_none());

    let target = Some(direct_session(selected, ConnectOrigin::User));
    assert!(!retry_after_error(target, false, MAX_AUTO_RECONNECTS));
    let target = session_target_after_running(target);
    assert!(retry_after_error(target, false, MAX_AUTO_RECONNECTS));
    let retry = tokio::time::sleep(AUTO_RECONNECT_DELAY);
    tokio::pin!(retry);
    tokio::time::advance(std::time::Duration::from_secs(4)).await;
    assert!(!retry.is_elapsed());
    retry.await;
    assert!(!auto_reconnect_fires(1, 2, false));
    assert!(auto_reconnect_fires(2, 2, false));
    assert!(matches!(
        reconnect_msg(target, ConnectOrigin::AutoReconnect),
        AppMsg::ConnectToNode(id, ConnectOrigin::AutoReconnect) if id == node
    ));

    assert_eq!(
        quit_plan(true, &ProcessState::Running, false),
        QuitPlan::Stop
    );
    assert!(cleanup_blocks_new_session(true));
    assert!(cleanup_retry_available(true, true, false, false));
    assert!(!cleanup_retry_available(true, true, true, false));
    assert!(!cleanup_retry_available(true, true, false, true));
    assert!(!auto_reconnect_allowed(true, 0));
    assert_eq!(quit_plan(false, &stopped, false), QuitPlan::Exit);
}

#[tokio::test]
async fn stale_dialog_receipt_after_quit_barrier_preserves_committed_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::for_profile_in(AppProfile::Test, temp.path());
    paths.ensure_dirs().unwrap();
    let store = WorkspaceStore::new(paths);
    let original = store.load_settings().unwrap();
    let first = SettingsBaseline::new(&original);
    let reopened = SettingsBaseline::new(&original);
    let mut accepted = original.clone();
    accepted.tcp_keepalive_secs = 900;
    let mut stale = original;
    stale.tcp_keepalive_secs = 600;

    let latch = store.test_writer_latch();
    latch.arm();
    let saved = store.enqueue_preferences(first, accepted.clone());
    latch.wait_until_parked();
    let refresh = store.enqueue_update_subscriptions(|subs| {
        subs.push(Subscription::new_from_url("A", "https://example.com/a"));
    });
    let rejected = store.enqueue_preferences(reopened, stale);
    let barrier = store.enqueue_barrier();
    latch.release();

    barrier.await.unwrap().unwrap();
    assert!(rejected.await.unwrap().is_err());
    assert_eq!(refresh.await.unwrap().unwrap().1.len(), 1);
    assert_eq!(*saved.await.unwrap().unwrap(), accepted);
    assert_eq!(store.load_settings().unwrap(), accepted);
    let expected = tempfile::tempdir().unwrap();
    let reference = AppPaths::for_profile_in(AppProfile::Test, expected.path());
    reference.ensure_dirs().unwrap();
    v2ray_rs_core::persistence::save_settings(&reference, &accepted).unwrap();
    assert_eq!(
        std::fs::read(store.paths().settings_path()).unwrap(),
        std::fs::read(reference.settings_path()).unwrap()
    );
}

#[test]
fn connect_barrier_cancellation_clears_queued_starts_and_preserves_accounting() {
    let target = ConnectionNodeRef::Manual {
        node_id: uuid::Uuid::nil(),
    };
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.pending_direct_target = Some(target);
    desktop.deferred_connect = Some(DeferredConnect::Plan(ConnectOrigin::Restart));
    let mut regen = RegenScheduler::default();
    assert!(regen.request());
    assert!(
        regen
            .gate_connect(DeferredConnect::Plan(ConnectOrigin::User))
            .is_none()
    );
    let mut after_flush = Some(DeferredConnect::Node(target, ConnectOrigin::User));
    let seq = desktop.begin_settings_write();
    let through = desktop.begin_workspace_barrier(PersistenceKind::Connect);

    cancel_queued_connect_starts(&mut after_flush, &mut regen, &mut desktop);

    assert!(after_flush.is_none());
    assert!(desktop.deferred_connect.is_none());
    assert_eq!(desktop.pending_direct_target.as_ref(), Some(&target));
    assert_eq!(desktop.persistence_flush, Some(PersistenceKind::Connect));
    assert!(!regen.completed());
    assert!(regen.take_deferred_connect().is_none());
    assert_eq!(
        desktop.workspace_barrier_resolved(PersistenceKind::Connect, through, None),
        FlushDecision::Wait
    );
    desktop.finish_settings_write(seq);
    assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Connect);
}

#[test]
fn connect_barrier_resumes_without_restart_side_effects() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.restart_required = true;
    desktop.reconnect_pending = false;
    let settings = AppSettings::default();
    desktop.stage_settings(PendingSettings {
        dialog_id: 1,
        revision: 1,
        baseline: SettingsBaseline::new(&settings),
        settings,
    });
    let through = desktop.begin_workspace_barrier(PersistenceKind::Connect);
    assert_eq!(
        desktop.workspace_barrier_resolved(PersistenceKind::Connect, through, None),
        FlushDecision::Connect
    );
    assert!(desktop.restart_required);
    assert!(!desktop.reconnect_pending);
}

#[test]
fn startup_recovery_foreign_owner_keeps_connect_gated_and_exits_quit() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.startup_recovery_pending = true;
    let request = DeferredConnect::Plan(ConnectOrigin::User);
    assert!(!desktop.admit_connect(&request, false));
    assert!(desktop.deferred_connect.is_none());

    let (continuation, notice) = complete_startup_recovery(
        &mut desktop,
        Ok(RecoveryOutcome::ForeignControllerAlive { pid: 42 }),
    );
    assert!(matches!(continuation, RecoveryContinuation::Await));
    assert!(matches!(notice, StartupRecoveryNotice::ForeignOwner(42)));
    assert!(!desktop.startup_recovery_pending);
    assert_eq!(desktop.foreign_tun_owner, Some(42));
    assert!(!desktop.admit_connect(&request, false));
    assert!(desktop.deferred_connect.is_none());

    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    assert_eq!(
        desktop.finish_quit(false, true),
        QuitEffect::Proceed(QuitPlan::Exit)
    );
    assert_eq!(desktop.foreign_tun_owner, Some(42));
}

#[test]
fn startup_recovery_clean_clears_a_stale_foreign_owner_and_unblocks_connect() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.startup_recovery_pending = true;
    desktop.foreign_tun_owner = Some(9);
    let request = DeferredConnect::Plan(ConnectOrigin::User);
    assert!(!desktop.admit_connect(&request, false));

    let (continuation, notice) =
        complete_startup_recovery(&mut desktop, Ok(RecoveryOutcome::Recovered));
    assert!(matches!(continuation, RecoveryContinuation::Await));
    assert!(matches!(notice, StartupRecoveryNotice::None));
    assert_eq!(desktop.foreign_tun_owner, None);
    assert!(!desktop.startup_recovery_pending);
    assert!(desktop.admit_connect(&request, false));
}

#[test]
fn startup_recovery_failure_parks_recovery_and_keeps_connect_gated() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.startup_recovery_pending = true;
    let (continuation, notice) =
        complete_startup_recovery(&mut desktop, Err("helper exited 1".into()));
    assert!(matches!(continuation, RecoveryContinuation::Await));
    assert!(matches!(
        notice,
        StartupRecoveryNotice::Failed(message) if message == "helper exited 1"
    ));
    assert!(!desktop.startup_recovery_pending);
    assert!(desktop.cleanup_pending);
    assert!(desktop.cleanup_recovery);
    assert_eq!(desktop.cleanup_error.as_deref(), Some("helper exited 1"));
    assert!(!desktop.admit_connect(&DeferredConnect::Plan(ConnectOrigin::User), false));
}

#[test]
fn foreign_owner_blocks_operator_cleanup_and_survives_failed_startup() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.startup_recovery_pending = true;
    desktop.foreign_tun_owner = Some(31);
    let (_, notice) = complete_startup_recovery(&mut desktop, Err("refresh failed".into()));
    assert!(matches!(notice, StartupRecoveryNotice::Failed(_)));
    assert_eq!(desktop.foreign_tun_owner, Some(31));

    let generation = desktop.connection_generation;
    assert!(desktop.accept_cleanup_failure(generation, "cleanup failed", false));
    assert!(!desktop.request_cleanup_retry(true));
    assert_eq!(desktop.runner_gate(), (false, true, false));
}

#[test]
fn foreign_owner_after_parked_tun_cleanup_allows_quit_and_blocks_connect() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.startup_recovery_pending = true;
    let (_, notice) = complete_startup_recovery(&mut desktop, Err("refresh failed".into()));
    assert!(matches!(notice, StartupRecoveryNotice::Failed(_)));
    assert!(desktop.cleanup_pending);
    let request = DeferredConnect::Plan(ConnectOrigin::User);
    assert!(!desktop.admit_connect(&request, false));

    desktop.tun_operator_in_flight = true;
    let (continuation, notice) = complete_operator_recovery(
        &mut desktop,
        Ok(OperatorRecoveryOutcome::ForeignControllerAlive { pid: 42 }),
    );
    assert!(matches!(continuation, RecoveryContinuation::Await));
    assert!(matches!(notice, OperatorRecoveryNotice::ForeignOwner(42)));
    assert_eq!(desktop.foreign_tun_owner, Some(42));
    assert!(!desktop.cleanup_pending);
    assert!(desktop.cleanup_error.is_none());
    assert!(!desktop.admit_connect(&request, false));
    assert!(desktop.deferred_connect.is_none());

    assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
    assert_eq!(
        desktop.finish_quit(false, true),
        QuitEffect::Proceed(QuitPlan::Exit)
    );
    assert_eq!(desktop.foreign_tun_owner, Some(42));
}

#[test]
fn journal_recovery_failure_preserves_active_local_cleanup() {
    let mut desktop = Desktop::new(AppSettings::default());
    let generation = desktop.connection_generation;
    assert!(desktop.accept_cleanup_failure(generation, "local cleanup failed", true));
    desktop.tun_operator_in_flight = true;
    let (_, notice) =
        complete_operator_recovery(&mut desktop, Err("operator helper exited 1".into()));
    assert!(matches!(notice, OperatorRecoveryNotice::Failed(_)));
    assert!(desktop.cleanup_pending);
    assert!(desktop.cleanup_recovery);
    assert!(!desktop.cleanup_journal_only);
    assert_eq!(
        desktop.cleanup_error.as_deref(),
        Some("local cleanup failed")
    );

    desktop.confirm_foreign_owner(42);
    assert_eq!(desktop.foreign_tun_owner, Some(42));
    assert!(desktop.cleanup_pending);
    assert_eq!(
        desktop.cleanup_error.as_deref(),
        Some("local cleanup failed")
    );
    assert!(!desktop.admit_connect(&DeferredConnect::Plan(ConnectOrigin::User), false));
}

#[test]
fn foreign_owner_keeps_tray_connect_blocked_while_reconciling_journal_cleanup() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.park_recovery("helper exited 1");
    desktop.confirm_foreign_owner(42);
    assert!(!desktop.cleanup_pending);
    assert!(tray_snapshot_for(&desktop).cleanup_pending);
    assert!(!desktop.admit_connect(&DeferredConnect::Plan(ConnectOrigin::User), false));

    desktop.foreign_tun_owner = None;
    assert!(!tray_snapshot_for(&desktop).cleanup_pending);
}

#[test]
fn failed_operator_recovery_parks_latest_failure_before_quit() {
    let mut desktop = Desktop::new(AppSettings::default());
    desktop.park_recovery("first failure");
    desktop.tun_operator_in_flight = true;
    let (continuation, notice) =
        complete_operator_recovery(&mut desktop, Err("operator recovery failed".into()));

    assert!(matches!(continuation, RecoveryContinuation::Await));
    assert!(matches!(
        notice,
        OperatorRecoveryNotice::Failed(message) if message == "operator recovery failed"
    ));
    assert!(desktop.cleanup_pending);
    assert!(desktop.cleanup_recovery);
    assert_eq!(
        desktop.cleanup_error.as_deref(),
        Some("operator recovery failed")
    );
    assert!(!desktop.admit_connect(&DeferredConnect::Plan(ConnectOrigin::User), false));
}
