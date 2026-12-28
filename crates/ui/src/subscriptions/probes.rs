use super::*;
use crate::desktop::ProbeResults;
use v2ray_rs_core::resolve::LatencySnapshot;

#[derive(Debug)]
pub(super) struct ProbeBatch {
    pub(super) targets: Vec<ProbeTarget>,
    pub(super) report: RealDelayReport,
}

pub(super) type ProbeMailbox = Arc<std::sync::Mutex<ProbeResults<Arc<ProbeBatch>>>>;

pub(super) async fn run_latency_probe(
    nodes: Vec<v2ray_rs_core::models::SubscriptionNode>,
) -> ProbeBatch {
    let targets = probe_targets(&nodes);
    let results = v2ray_rs_subscription::ping_nodes(&nodes).await;
    ProbeBatch {
        targets,
        report: RealDelayReport {
            results,
            egress: Vec::new(),
            verdicts: Vec::new(),
            diagnostic: None,
        },
    }
}

pub(super) fn start_probe(
    sender: &ComponentSender<SubscriptionsPage>,
    mailbox: ProbeMailbox,
    store: WorkspaceStore,
    job: ProbeJob,
    work: impl Future<Output = ProbeBatch> + Send + 'static,
) {
    sender.command(move |output, shutdown| {
        shutdown
            .register(async move {
                let mut guard = crate::desktop::ProbeGuard::new(mailbox.clone(), job);
                let batch = Arc::new(work.await);
                let (receipt, wake) = {
                    let mut pending = mailbox.lock().unwrap();
                    let receipt = pending.accepts(job).then(|| {
                        let store_for_write = store.clone();
                        let batch = batch.clone();
                        store.enqueue_update_latency_snapshot(move |snapshot| {
                            let Ok(subscriptions) = store_for_write.subscriptions_snapshot() else {
                                return;
                            };
                            let Some(subscription) =
                                subscriptions.iter().find(|sub| sub.id == job.source)
                            else {
                                return;
                            };
                            persist_probe_samples(snapshot, subscription, job, &batch);
                        })
                    });
                    guard.disarm();
                    let wake = pending.finish(job, batch);
                    (receipt, wake)
                };
                if wake {
                    output.emit(SubscriptionsCmdOutput::ProbeResultsReady);
                }
                if let Some(receipt) = receipt {
                    let result = match receipt.await {
                        Ok(result) => result.map(|_| ()),
                        Err(_) => Err(PersistenceError::CorruptConfig(writer_stopped_message())),
                    };
                    if let Err(error) = result {
                        output.emit(SubscriptionsCmdOutput::SnapshotSaved(Err(error)));
                    }
                }
            })
            .drop_on_shutdown()
    });
}

fn persist_probe_samples(
    snapshot: &mut LatencySnapshot,
    subscription: &Subscription,
    job: ProbeJob,
    batch: &ProbeBatch,
) {
    let now = chrono::Utc::now();
    for (idx, target) in current_probe_targets(subscription, &batch.targets) {
        let node = ConnectionNodeRef::Subscription {
            subscription_id: job.source,
            node_id: target.node_id,
        };
        let time = batch.report.results.get(idx).copied().flatten();
        if job.kind == ProbeKind::Latency {
            if let Some(time) = time {
                snapshot.upsert(node, time, now);
            }
            continue;
        }
        if let Some(time) = time {
            snapshot.upsert_real_delay(node, time, now);
        }
        if let Some(sample) = batch.report.egress.get(idx).and_then(Option::as_ref) {
            snapshot.upsert_egress(
                node,
                sample.address.clone(),
                sample.location.clone(),
                sample.checked_at,
            );
        }
        if job.kind == ProbeKind::Availability
            && let Some(verdicts) = batch.report.verdicts.get(idx).filter(|map| !map.is_empty())
        {
            snapshot.upsert_verdicts(node, verdicts.clone(), now);
        }
    }
}

pub(super) fn report_subscription_persist_error(
    sender: &ComponentSender<SubscriptionsPage>,
    err: &PersistenceError,
) {
    log::error!("save subscriptions: {err}");
    let _ = sender.output(SubscriptionsOutput::Notice(subscription_persist_notice(
        err,
    )));
}

/// Maps a probe result index back to the current node list through the
/// captured target. Results for nodes that no longer exist or whose
/// connection changed since the probe launched are dropped.
pub(super) fn node_by_probe_target<'a>(
    sub: &'a mut Subscription,
    targets: &[ProbeTarget],
    idx: usize,
) -> Option<&'a mut v2ray_rs_core::models::SubscriptionNode> {
    let target = targets.get(idx)?;
    sub.nodes.iter_mut().find(|node| target.matches(node))
}

pub(super) fn apply_latency_by_ids(
    sub: &mut Subscription,
    targets: &[ProbeTarget],
    results: &[Option<u64>],
) {
    for (idx, latency) in results.iter().enumerate() {
        if let Some(node) = node_by_probe_target(sub, targets, idx) {
            node.last_latency_ms = *latency;
        }
    }
}

pub(super) fn apply_real_delay_by_ids(
    sub: &mut Subscription,
    targets: &[ProbeTarget],
    results: &[Option<u64>],
) {
    for (idx, delay) in results.iter().enumerate() {
        if let Some(node) = node_by_probe_target(sub, targets, idx) {
            node.last_real_delay_ms = *delay;
        }
    }
}

/// Enqueues a load-modify-save of the latency snapshot on the shared writer.
pub(super) fn persist_latency_snapshot<F>(
    sender: &ComponentSender<SubscriptionsPage>,
    store: &WorkspaceStore,
    apply: F,
) where
    F: FnOnce(&mut v2ray_rs_core::resolve::LatencySnapshot) + Send + 'static,
{
    let receipt = store.enqueue_update_latency_snapshot(move |snapshot| {
        apply(snapshot);
    });
    sender.oneshot_command(async move {
        let result = match receipt.await {
            Ok(result) => result.map(|_| ()),
            Err(_) => Err(PersistenceError::CorruptConfig(writer_stopped_message())),
        };
        SubscriptionsCmdOutput::SnapshotSaved(result)
    });
}

/// Drops in-memory egress and verdict state for nodes whose connection changed
/// in a refresh and queues a snapshot rewrite without their samples.
pub(super) fn invalidate_node_samples(
    sender: &ComponentSender<SubscriptionsPage>,
    store: &WorkspaceStore,
    egress_samples: &mut HashMap<(Uuid, Uuid), EgressSample>,
    verdicts: &mut HashMap<(Uuid, Uuid), HashMap<String, VerdictRecord>>,
    subscription_id: Uuid,
    node_ids: &[Uuid],
) {
    trim_node_samples(egress_samples, verdicts, subscription_id, node_ids);
    let node_ids = node_ids.to_vec();
    persist_latency_snapshot(sender, store, move |snapshot| {
        remove_connection_samples(snapshot, subscription_id, &node_ids);
    });
}

/// Drops in-memory egress and verdict state for every refreshed subscription's
/// changed nodes and queues one snapshot rewrite without all their samples.
pub(super) fn invalidate_node_samples_batch(
    sender: &ComponentSender<SubscriptionsPage>,
    store: &WorkspaceStore,
    egress_samples: &mut HashMap<(Uuid, Uuid), EgressSample>,
    verdicts: &mut HashMap<(Uuid, Uuid), HashMap<String, VerdictRecord>>,
    changed: &[(Uuid, Vec<Uuid>)],
) {
    for (subscription_id, node_ids) in changed {
        trim_node_samples(egress_samples, verdicts, *subscription_id, node_ids);
    }
    if changed.is_empty() {
        return;
    }
    let changed = changed.to_vec();
    persist_latency_snapshot(sender, store, move |snapshot| {
        for (subscription_id, node_ids) in &changed {
            remove_connection_samples(snapshot, *subscription_id, node_ids);
        }
    });
}

fn trim_node_samples(
    egress_samples: &mut HashMap<(Uuid, Uuid), EgressSample>,
    verdicts: &mut HashMap<(Uuid, Uuid), HashMap<String, VerdictRecord>>,
    subscription_id: Uuid,
    node_ids: &[Uuid],
) {
    let changed: HashSet<Uuid> = node_ids.iter().copied().collect();
    egress_samples
        .retain(|(sub_id, node_id), _| *sub_id != subscription_id || !changed.contains(node_id));
    verdicts
        .retain(|(sub_id, node_id), _| *sub_id != subscription_id || !changed.contains(node_id));
}

fn remove_connection_samples(
    snapshot: &mut v2ray_rs_core::resolve::LatencySnapshot,
    subscription_id: Uuid,
    node_ids: &[Uuid],
) {
    for node_id in node_ids {
        snapshot.remove(ConnectionNodeRef::Subscription {
            subscription_id,
            node_id: *node_id,
        });
    }
}

pub(super) fn subscriptions_eligible_for_latency_test(
    subscriptions: &[Subscription],
    testing_latency: &HashSet<Uuid>,
    tun_active: bool,
) -> Vec<Uuid> {
    if tun_active {
        return Vec::new();
    }
    subscriptions
        .iter()
        .filter(|sub| sub.enabled && sub.has_enabled_nodes() && !testing_latency.contains(&sub.id))
        .map(|sub| sub.id)
        .collect()
}
