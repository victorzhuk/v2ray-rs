use std::path::Path;

use uuid::Uuid;
use v2ray_rs_core::models::{ConnectionNodeRef, SubscriptionSource};
use v2ray_rs_core::resolve::all_node_refs;
use v2ray_rs_protocol::{ErrorBody, MutationResult, SubscriptionImportResult};
use v2ray_rs_subscription::{
    MAX_SUBSCRIPTION_NODES, MAX_SUBSCRIPTION_SIZE, parse_json_subscription,
};

use crate::controller::Controller;
use crate::rpc::{
    add_subscription, check_subscription_source_permission, parse_proxy_uri,
    refresh_subscription_by_id, validation_error,
};

fn parse_subscription_id(id: &str) -> Result<Uuid, ErrorBody> {
    Uuid::parse_str(id).map_err(|_| ErrorBody::validation_failed("invalid subscription id"))
}

fn parse_manual_node_id(id: &str) -> Result<Uuid, ErrorBody> {
    Uuid::parse_str(id).map_err(|_| ErrorBody::validation_failed("invalid manual node id"))
}

fn parse_subscription_node_id(id: &str) -> Result<Uuid, ErrorBody> {
    Uuid::parse_str(id).map_err(|_| ErrorBody::validation_failed("invalid subscription node id"))
}

pub(crate) async fn subscriptions_move(
    controller: &Controller,
    source_id: String,
    target_id: String,
    expected: u64,
) -> Result<MutationResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let (revision, snapshot) = controller.store.revisioned();
    let mut subscriptions = (*snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?)
    .clone();
    if expected != revision {
        return Err(ErrorBody::validation_failed(
            "stale drag target: subscriptions changed during move",
        ));
    }
    let source_id = parse_subscription_id(&source_id)?;
    let target_id = parse_subscription_id(&target_id)?;
    let from = subscriptions
        .iter()
        .position(|sub| sub.id == source_id)
        .ok_or_else(|| ErrorBody::validation_failed("source subscription no longer exists"))?;
    let to = subscriptions
        .iter()
        .position(|sub| sub.id == target_id)
        .ok_or_else(|| ErrorBody::validation_failed("target subscription no longer exists"))?;
    if from == to {
        return Ok(MutationResult { revision });
    }
    let item = subscriptions.remove(from);
    subscriptions.insert(to, item);
    controller
        .store
        .enqueue_save_subscriptions(subscriptions)
        .await
        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
        .map_err(validation_error)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(MutationResult { revision })
}

pub(crate) async fn subscription_node_move(
    controller: &Controller,
    subscription_id: String,
    source_id: String,
    target_id: String,
    expected: u64,
) -> Result<MutationResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let (revision, snapshot) = controller.store.revisioned();
    let mut subscriptions = (*snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?)
    .clone();
    if expected != revision {
        return Err(ErrorBody::validation_failed(
            "stale drag target: nodes changed during move",
        ));
    }
    let subscription_id = parse_subscription_id(&subscription_id)?;
    let source_id = parse_subscription_node_id(&source_id)?;
    let target_id = parse_subscription_node_id(&target_id)?;
    let sub_index = subscriptions
        .iter()
        .position(|sub| sub.id == subscription_id)
        .ok_or_else(|| ErrorBody::validation_failed("subscription no longer exists"))?;
    let sub = &subscriptions[sub_index];
    let from = sub.nodes.iter().position(|node| node.id == source_id);
    let to = sub.nodes.iter().position(|node| node.id == target_id);
    let in_other_subscription = |node_id: Uuid| {
        subscriptions
            .iter()
            .any(|other| other.id != subscription_id && other.nodes.iter().any(|n| n.id == node_id))
    };
    if from.is_none() && in_other_subscription(source_id) {
        return Err(ErrorBody::validation_failed(
            "cannot move node across different subscriptions",
        ));
    }
    if to.is_none() && in_other_subscription(target_id) {
        return Err(ErrorBody::validation_failed(
            "cannot move node across different subscriptions",
        ));
    }
    let from = from.ok_or_else(|| ErrorBody::validation_failed("source node no longer exists"))?;
    let to = to.ok_or_else(|| ErrorBody::validation_failed("target node no longer exists"))?;
    if from == to {
        return Ok(MutationResult { revision });
    }
    let sub = &mut subscriptions[sub_index];
    let item = sub.nodes.remove(from);
    sub.nodes.insert(to, item);
    controller
        .store
        .enqueue_save_subscriptions(subscriptions)
        .await
        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
        .map_err(validation_error)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(MutationResult { revision })
}

pub(crate) async fn manual_nodes_move(
    controller: &Controller,
    source_id: String,
    target_id: String,
    expected: u64,
) -> Result<MutationResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let (revision, snapshot) = controller.store.revisioned();
    let mut manual_nodes = (*snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?)
    .clone();
    if expected != revision {
        return Err(ErrorBody::validation_failed(
            "stale drag target: nodes changed during move",
        ));
    }
    let source_id = parse_manual_node_id(&source_id)?;
    let target_id = parse_manual_node_id(&target_id)?;
    let from = manual_nodes
        .iter()
        .position(|node| node.id == source_id)
        .ok_or_else(|| ErrorBody::validation_failed("source node no longer exists"))?;
    let to = manual_nodes
        .iter()
        .position(|node| node.id == target_id)
        .ok_or_else(|| ErrorBody::validation_failed("target node no longer exists"))?;
    if from == to {
        return Ok(MutationResult { revision });
    }
    let item = manual_nodes.remove(from);
    manual_nodes.insert(to, item);
    controller
        .store
        .enqueue_save_manual_nodes(manual_nodes)
        .await
        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
        .map_err(validation_error)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(MutationResult { revision })
}

pub(crate) async fn samples_clear(
    controller: &Controller,
    node_ref: ConnectionNodeRef,
) -> Result<MutationResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let (revision, snapshot) = controller.store.revisioned();
    let subscriptions = snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let manual_nodes = snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let known = all_node_refs(&subscriptions, &manual_nodes);
    if !known.contains(&node_ref) {
        return Ok(MutationResult { revision });
    }
    let latency = snapshot
        .latency()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    if latency.get(node_ref).is_none() {
        return Ok(MutationResult { revision });
    }
    controller
        .store
        .enqueue_update_latency_snapshot(move |latency| {
            latency.remove(node_ref);
        })
        .await
        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
        .map_err(validation_error)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(MutationResult { revision })
}

pub(crate) async fn session_discard_changes(
    controller: &Controller,
    expected: u64,
) -> Result<MutationResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let (revision, snapshot) = controller.store.revisioned();
    if expected != revision {
        return Err(ErrorBody::validation_failed(
            "stale revision: workspace changed during discard",
        ));
    }
    let launched = {
        let slot = controller.session.lock().await;
        slot.launched_snapshot.clone()
    };
    let Some(launched) = launched else {
        return Err(ErrorBody::validation_failed(
            "no running session to restore",
        ));
    };
    let settings = snapshot
        .settings()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let routing_rules = snapshot
        .routing_rules()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let manual_nodes = snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let subscriptions = snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    if !launched.diverges_from(&settings, &routing_rules, &manual_nodes, &subscriptions) {
        return Ok(MutationResult { revision });
    }
    let mut restored_settings = (*settings).clone();
    launched.restore_settings(&mut restored_settings);
    let restored_rules = launched.routing.clone();
    let restored_manual = launched.restore_manual_nodes();
    let restored_subscriptions = launched.restore_subscriptions();
    controller
        .store
        .enqueue_restore_launch_state(
            restored_settings,
            restored_rules,
            restored_manual,
            restored_subscriptions,
        )
        .await
        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
        .map_err(validation_error)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(MutationResult { revision })
}

pub(crate) async fn subscription_import(
    controller: &Controller,
    peer_uid: u32,
    name: String,
    content: String,
) -> Result<SubscriptionImportResult, ErrorBody> {
    if name.trim().is_empty() {
        return Err(ErrorBody::validation_failed("subscription name is empty"));
    }
    let len = content.len();
    if len as u64 > MAX_SUBSCRIPTION_SIZE {
        return Err(ErrorBody::validation_failed(format!(
            "Pasted subscription is {len} bytes, exceeding the limit of {MAX_SUBSCRIPTION_SIZE}"
        )));
    }
    let nodes = parse_json_subscription(&content)
        .ok_or_else(|| {
            ErrorBody::validation_failed(
                "Pasted content is not a valid subscription bundle (JSON expected)",
            )
        })?
        .result
        .nodes
        .len();
    if nodes == 0 {
        return Err(ErrorBody::validation_failed(
            "Pasted subscription contains no valid nodes",
        ));
    }
    if nodes > MAX_SUBSCRIPTION_NODES {
        return Err(ErrorBody::validation_failed(format!(
            "Pasted subscription imports {nodes} nodes, exceeding the limit of {MAX_SUBSCRIPTION_NODES}"
        )));
    }
    let blob_path = controller
        .paths
        .subscription_blobs_dir()
        .join(format!("{}.json", Uuid::new_v4()));
    let source = SubscriptionSource::File {
        path: blob_path.to_string_lossy().into_owned(),
    };
    check_subscription_source_permission(controller, peer_uid, &source)?;
    controller
        .paths
        .ensure_dirs()
        .map_err(|err| ErrorBody::internal(format!("prepare subscription storage: {err}")))?;
    v2ray_rs_core::fs::atomic_write(&blob_path, content.as_bytes())
        .map_err(|err| ErrorBody::internal(format!("Failed to save pasted subscription: {err}")))?;
    let added = match add_subscription(controller, peer_uid, name, source, true).await {
        Ok(added) => added,
        Err(err) => {
            let _ = std::fs::remove_file(&blob_path);
            return Err(err);
        }
    };
    let id = added.id.clone();
    match refresh_subscription_by_id(controller, peer_uid, &id).await {
        Ok(refreshed) => Ok(SubscriptionImportResult {
            revision: refreshed.revision,
            id,
            node_count: refreshed.node_count,
        }),
        Err(err) => {
            cleanup_failed_import(controller, &id, &blob_path).await;
            Err(err)
        }
    }
}

async fn cleanup_failed_import(controller: &Controller, id: &str, blob_path: &Path) {
    if let Ok(uuid) = Uuid::parse_str(id) {
        let _guard = controller.lock_mutations().await;
        let removed = controller
            .store
            .enqueue_update_subscriptions(move |subs| {
                subs.retain(|sub| sub.id != uuid);
            })
            .await;
        if matches!(removed, Ok(Ok(_))) {
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
        }
    }
    let _ = std::fs::remove_file(blob_path);
}

pub(crate) async fn manual_node_replace_uri(
    controller: &Controller,
    id: String,
    uri: String,
) -> Result<MutationResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let id = parse_manual_node_id(&id)?;
    let node = parse_proxy_uri(&uri)?;
    node.validate()
        .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    controller
        .store
        .enqueue_update_manual_nodes(move |nodes| {
            if let Some(slot) = nodes.iter_mut().find(|node| node.id == id) {
                slot.node = node;
            }
        })
        .await
        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
        .map_err(validation_error)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(MutationResult { revision })
}
