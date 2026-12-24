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
