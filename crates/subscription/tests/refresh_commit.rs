use std::sync::Arc;

use tempfile::TempDir;
use v2ray_rs_core::models::{Subscription, SubscriptionSource};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_core::workspace::WorkspaceStore;
use v2ray_rs_subscription::commit_refreshed_subscription;

#[tokio::test]
async fn refresh_does_not_replace_an_edited_source() {
    let tmp = TempDir::new().expect("temporary profile directory");
    let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
    paths.ensure_dirs().unwrap();
    let store = WorkspaceStore::new(paths);
    let original = Subscription::new_from_url("S", "https://example.com/s1");
    let expected_source = original.source.clone();
    store
        .enqueue_save_subscriptions(vec![original.clone()])
        .await
        .unwrap()
        .unwrap();

    let mut edited = original.clone();
    edited.source = SubscriptionSource::Url {
        url: "https://example.com/s2".into(),
    };
    store
        .enqueue_update_subscriptions(move |subscriptions| {
            *subscriptions = vec![edited];
        })
        .await
        .unwrap()
        .unwrap();

    let committed = store.subscriptions_snapshot().unwrap();
    let path = store.paths().subscriptions_path();
    let saved = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();

    let fetched = original.clone();
    let result = commit_refreshed_subscription(&store, fetched, expected_source.clone()).await;

    assert_eq!(
        result.unwrap_err(),
        "Subscription source changed during the refresh"
    );
    assert!(Arc::ptr_eq(
        &committed,
        &store.subscriptions_snapshot().unwrap()
    ));
    assert_eq!(
        committed[0].source,
        SubscriptionSource::Url {
            url: "https://example.com/s2".into()
        }
    );
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, &saved).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), saved);

    store
        .enqueue_update_subscriptions(Vec::clear)
        .await
        .unwrap()
        .unwrap();
    let committed = store.subscriptions_snapshot().unwrap();
    assert!(committed.is_empty());
    let saved = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();

    let result = commit_refreshed_subscription(&store, original, expected_source).await;

    assert_eq!(
        result.unwrap_err(),
        "Subscription source changed during the refresh"
    );
    assert!(Arc::ptr_eq(
        &committed,
        &store.subscriptions_snapshot().unwrap()
    ));
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, &saved).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), saved);
}
