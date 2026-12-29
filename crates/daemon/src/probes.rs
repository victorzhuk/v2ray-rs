use std::collections::HashMap;
use std::time::Duration;

use v2ray_rs_core::geo_probe::builtin_service_checks;
use v2ray_rs_core::geodata_service::resolve_backend_binary;
use v2ray_rs_core::models::{
    BackendType, ConnectionNodeRef, EgressSample, LatencySample, ManualNode, ProxyNode,
    Subscription, SubscriptionNode, VerdictRecord,
};
use v2ray_rs_core::resolve::all_node_refs;
use v2ray_rs_protocol::{
    ErrorBody, ObservatoryReport, ObservatoryStatus, PingReport, RealDelayReport,
};
use v2ray_rs_subscription::{
    check_node_availability, measure_real_delay, ping_nodes, probe_batch_count,
    query_v2ray_observatory, query_xray_observatory, same_connection,
};

use crate::controller::Controller;

#[derive(Debug, Clone)]
struct ResolvedProbeTarget {
    node_ref: ConnectionNodeRef,
    connection: ProxyNode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeKind {
    Latency,
    RealDelay,
    Availability,
}

struct ProbeUpdate {
    node_ref: ConnectionNodeRef,
    latency_ms: Option<u64>,
    real_delay_ms: Option<u64>,
    egress: Option<EgressSample>,
    verdicts: Option<HashMap<String, VerdictRecord>>,
}

async fn acquire_probe(
    controller: &Controller,
) -> Result<tokio::sync::OwnedSemaphorePermit, ErrorBody> {
    controller
        .probes
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ErrorBody::internal("probe coordinator is closed"))
}

fn resolve_probe_nodes(
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
    refs: &[ConnectionNodeRef],
) -> Result<(Vec<SubscriptionNode>, Vec<ResolvedProbeTarget>), ErrorBody> {
    let mut nodes = Vec::with_capacity(refs.len());
    let mut targets = Vec::with_capacity(refs.len());
    for node_ref in refs {
        match node_ref {
            ConnectionNodeRef::Subscription {
                subscription_id,
                node_id,
            } => {
                let subscription = subscriptions
                    .iter()
                    .find(|sub| sub.id == *subscription_id)
                    .ok_or_else(|| ErrorBody::validation_failed("unknown subscription"))?;
                let node = subscription
                    .nodes
                    .iter()
                    .find(|node| node.id == *node_id)
                    .cloned()
                    .ok_or_else(|| ErrorBody::validation_failed("unknown subscription node"))?;
                targets.push(ResolvedProbeTarget {
                    node_ref: *node_ref,
                    connection: node.node.clone(),
                });
                nodes.push(node);
            }
            ConnectionNodeRef::Manual { node_id } => {
                let manual = manual_nodes
                    .iter()
                    .find(|node| node.id == *node_id)
                    .ok_or_else(|| ErrorBody::validation_failed("unknown manual node"))?;
                targets.push(ResolvedProbeTarget {
                    node_ref: *node_ref,
                    connection: manual.node.clone(),
                });
                nodes.push(SubscriptionNode::with_id(
                    manual.id,
                    manual.node.clone(),
                    manual.enabled,
                ));
            }
        }
    }
    Ok((nodes, targets))
}

fn target_is_current(
    target: &ResolvedProbeTarget,
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
) -> bool {
    match target.node_ref {
        ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } => subscriptions
            .iter()
            .find(|sub| sub.id == subscription_id)
            .and_then(|sub| sub.nodes.iter().find(|node| node.id == node_id))
            .is_some_and(|node| same_connection(&target.connection, &node.node)),
        ConnectionNodeRef::Manual { node_id } => manual_nodes
            .iter()
            .find(|node| node.id == node_id)
            .is_some_and(|node| same_connection(&target.connection, &node.node)),
    }
}

fn current_utc_rfc3339() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3_600,
        (time % 3_600) / 60,
        time % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (y + if month <= 2 { 1 } else { 0 }, month as u32, day as u32)
}

async fn persist_probe(
    controller: &Controller,
    targets: &[ResolvedProbeTarget],
    kind: ProbeKind,
    results: &[Option<u64>],
    egress: &[Option<EgressSample>],
    verdicts: &[HashMap<String, VerdictRecord>],
) {
    let _guard = controller.lock_mutations().await;
    let (_, snapshot) = controller.store.revisioned();
    let subscriptions = match snapshot.subscriptions() {
        Ok(subscriptions) => subscriptions,
        Err(err) => {
            log::warn!("probe persistence skipped: {err}");
            return;
        }
    };
    let manual_nodes = match snapshot.manual_nodes() {
        Ok(manual_nodes) => manual_nodes,
        Err(err) => {
            log::warn!("probe persistence skipped: {err}");
            return;
        }
    };
    let known = all_node_refs(&subscriptions, &manual_nodes);
    let mut updates = Vec::new();
    for (index, target) in targets.iter().enumerate() {
        if !target_is_current(target, &subscriptions, &manual_nodes) {
            continue;
        }
        let result = results.get(index).copied().flatten();
        let egress_sample = egress.get(index).and_then(Option::as_ref).cloned();
        let verdicts_map = verdicts.get(index).filter(|map| !map.is_empty()).cloned();
        let update = match kind {
            ProbeKind::Latency => ProbeUpdate {
                node_ref: target.node_ref,
                latency_ms: result,
                real_delay_ms: None,
                egress: None,
                verdicts: None,
            },
            ProbeKind::RealDelay => ProbeUpdate {
                node_ref: target.node_ref,
                latency_ms: None,
                real_delay_ms: result,
                egress: egress_sample,
                verdicts: None,
            },
            ProbeKind::Availability => ProbeUpdate {
                node_ref: target.node_ref,
                latency_ms: None,
                real_delay_ms: result,
                egress: egress_sample,
                verdicts: verdicts_map,
            },
        };
        if update.latency_ms.is_none()
            && update.real_delay_ms.is_none()
            && update.egress.is_none()
            && update.verdicts.is_none()
        {
            continue;
        }
        updates.push(update);
    }
    let now = serde_json::from_str::<LatencySample>(&format!(
        r#"{{"measured_at":"{}"}}"#,
        current_utc_rfc3339()
    ))
    .expect("current UTC time formats as RFC3339")
    .measured_at;
    let receipt = controller
        .store
        .enqueue_update_latency_snapshot(move |latency| {
            latency.retain_known(&known);
            for update in updates {
                if let Some(latency_ms) = update.latency_ms {
                    latency.upsert(update.node_ref, latency_ms, now);
                }
                if let Some(real_delay_ms) = update.real_delay_ms {
                    latency.upsert_real_delay(update.node_ref, real_delay_ms, now);
                }
                if let Some(egress) = update.egress {
                    latency.upsert_egress(
                        update.node_ref,
                        egress.address,
                        egress.location,
                        egress.checked_at,
                    );
                }
                if let Some(verdicts) = update.verdicts {
                    latency.upsert_verdicts(update.node_ref, verdicts, now);
                }
            }
        });
    match receipt.await {
        Ok(Ok(_)) => {
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
        }
        Ok(Err(err)) => log::warn!("failed to persist probe results: {err}"),
        Err(err) => log::warn!("failed to persist probe results: {err}"),
    }
}

fn failed_report(len: usize, diagnostic: &str) -> RealDelayReport {
    RealDelayReport {
        results: vec![None; len],
        egress: vec![None; len],
        verdicts: vec![HashMap::new(); len],
        diagnostic: Some(diagnostic.to_string()),
    }
}

fn empty_report() -> RealDelayReport {
    RealDelayReport {
        results: Vec::new(),
        egress: Vec::new(),
        verdicts: Vec::new(),
        diagnostic: None,
    }
}

fn convert_report(report: v2ray_rs_subscription::RealDelayReport) -> RealDelayReport {
    RealDelayReport {
        results: report.results,
        egress: report.egress,
        verdicts: report.verdicts,
        diagnostic: report.diagnostic,
    }
}

pub(crate) async fn probe_ping(
    controller: &Controller,
    nodes: Vec<ConnectionNodeRef>,
) -> Result<PingReport, ErrorBody> {
    let (_, snapshot) = controller.store.revisioned();
    let subscriptions = snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let manual_nodes = snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let (nodes, targets) = resolve_probe_nodes(&subscriptions, &manual_nodes, &nodes)?;
    let permit = acquire_probe(controller).await?;
    let report = if nodes.is_empty() {
        PingReport {
            results: Vec::new(),
        }
    } else {
        PingReport {
            results: ping_nodes(&nodes).await,
        }
    };
    drop(permit);
    persist_probe(
        controller,
        &targets,
        ProbeKind::Latency,
        &report.results,
        &[],
        &[],
    )
    .await;
    Ok(report)
}

pub(crate) async fn probe_real_delay(
    controller: &Controller,
    nodes: Vec<ConnectionNodeRef>,
) -> Result<RealDelayReport, ErrorBody> {
    let (_, snapshot) = controller.store.revisioned();
    let settings = snapshot
        .settings()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let subscriptions = snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let manual_nodes = snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let (nodes, targets) = resolve_probe_nodes(&subscriptions, &manual_nodes, &nodes)?;
    if !settings.real_delay.enabled || !settings.backend.backend_type.supports_real_delay() {
        return Err(ErrorBody::validation_failed(
            "Real Delay is disabled or unsupported by the active backend",
        ));
    }
    let binary = resolve_backend_binary(&settings)
        .ok_or_else(|| ErrorBody::validation_failed("backend binary not found for probe"))?;
    let permit = acquire_probe(controller).await?;
    let report = if nodes.is_empty() {
        empty_report()
    } else {
        let node_refs: Vec<&SubscriptionNode> = nodes.iter().collect();
        let per_batch = u64::from(settings.real_delay.timeout_ms) + 15_000;
        let batches = probe_batch_count(nodes.len()).max(1) as u64;
        let timeout = Duration::from_millis(per_batch.saturating_mul(batches));
        match tokio::time::timeout(
            timeout,
            measure_real_delay(
                settings.backend.backend_type,
                &binary,
                &node_refs,
                &settings.real_delay,
                &controller.paths,
            ),
        )
        .await
        {
            Ok(report) => convert_report(report),
            Err(_) => failed_report(nodes.len(), "Real Delay probe timed out"),
        }
    };
    drop(permit);
    persist_probe(
        controller,
        &targets,
        ProbeKind::RealDelay,
        &report.results,
        &report.egress,
        &report.verdicts,
    )
    .await;
    Ok(report)
}

pub(crate) async fn probe_geo_availability(
    controller: &Controller,
    nodes: Vec<ConnectionNodeRef>,
) -> Result<RealDelayReport, ErrorBody> {
    let (_, snapshot) = controller.store.revisioned();
    let settings = snapshot
        .settings()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let subscriptions = snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let manual_nodes = snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let (nodes, targets) = resolve_probe_nodes(&subscriptions, &manual_nodes, &nodes)?;
    if !settings.real_delay.enabled || !settings.backend.backend_type.supports_real_delay() {
        return Err(ErrorBody::validation_failed(
            "Real Delay is disabled or unsupported by the active backend",
        ));
    }
    let binary = resolve_backend_binary(&settings)
        .ok_or_else(|| ErrorBody::validation_failed("backend binary not found for probe"))?;
    let permit = acquire_probe(controller).await?;
    let report = if nodes.is_empty() {
        empty_report()
    } else {
        let services = builtin_service_checks();
        let node_refs: Vec<&SubscriptionNode> = nodes.iter().collect();
        let per_batch = u64::from(settings.real_delay.timeout_ms)
            .saturating_add(15_000)
            .saturating_add(30_000 * services.len() as u64);
        let batches = probe_batch_count(nodes.len()).max(1) as u64;
        let timeout = Duration::from_millis(per_batch.saturating_mul(batches));
        match tokio::time::timeout(
            timeout,
            check_node_availability(
                settings.backend.backend_type,
                &binary,
                &node_refs,
                &settings.real_delay,
                &controller.paths,
                services,
            ),
        )
        .await
        {
            Ok(report) => convert_report(report),
            Err(_) => failed_report(nodes.len(), "Availability check timed out"),
        }
    };
    drop(permit);
    persist_probe(
        controller,
        &targets,
        ProbeKind::Availability,
        &report.results,
        &report.egress,
        &report.verdicts,
    )
    .await;
    Ok(report)
}

pub(crate) async fn probe_observatory(
    controller: &Controller,
    backend: BackendType,
    port: u16,
) -> Result<ObservatoryReport, ErrorBody> {
    let _permit = acquire_probe(controller).await?;
    let statuses = match backend {
        BackendType::Xray => query_xray_observatory(port).await,
        BackendType::V2ray => query_v2ray_observatory(port).await,
        BackendType::SingBox => {
            return Err(ErrorBody::validation_failed(
                "observatory query is not supported for sing-box",
            ));
        }
    }
    .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    Ok(ObservatoryReport {
        statuses: statuses
            .into_iter()
            .map(|status| ObservatoryStatus {
                outbound_tag: status.outbound_tag,
                delay_ms: status.delay_ms,
                alive: status.alive,
                last_error: status.last_error,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::controller::ControlMessage;
    use v2ray_rs_core::models::ShadowsocksConfig;
    use v2ray_rs_core::persistence::AppPaths;
    use v2ray_rs_core::profile::AppProfile;
    use v2ray_rs_core::workspace::WorkspaceStore;
    use v2ray_rs_protocol::RecoveryState;

    fn node(port: u16) -> ProxyNode {
        ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "example.invalid".to_string(),
            port,
            method: "aes-128-gcm".to_string(),
            password: String::new(),
            remark: None,
        })
    }

    fn fixed_time() -> LatencySample {
        serde_json::from_str(r#"{"measured_at":"2026-01-01T00:00:00Z"}"#)
            .expect("fixed timestamp parses")
    }

    fn egress_sample() -> EgressSample {
        serde_json::from_value(serde_json::json!({
            "address": "203.0.113.7",
            "location": "US",
            "checked_at": "2026-01-02T03:04:05Z",
        }))
        .expect("egress sample parses")
    }

    fn verdict_record() -> VerdictRecord {
        serde_json::from_value(serde_json::json!({
            "result": "available",
            "checked_at": "2026-01-02T03:04:05Z",
        }))
        .expect("verdict record parses")
    }

    fn controller_fixture() -> (tempfile::TempDir, Controller) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();
        let store = Arc::new(WorkspaceStore::new(paths.clone()));
        store.warm().unwrap();
        let controller = Controller::new(paths, store, RecoveryState::Clean);
        (tmp, controller)
    }

    #[tokio::test]
    async fn stale_probe_targets_are_dropped_and_removed_samples_pruned() {
        let (_tmp, controller) = controller_fixture();
        let mut subscription = Subscription::new_from_file("Test", "/tmp/sub.txt");
        let kept_id = Uuid::from_u128(1);
        let removed_id = Uuid::from_u128(2);
        subscription.nodes = vec![
            SubscriptionNode::with_id(kept_id, node(1001), true),
            SubscriptionNode::with_id(removed_id, node(1002), true),
        ];
        let kept_ref = ConnectionNodeRef::Subscription {
            subscription_id: subscription.id,
            node_id: kept_id,
        };
        let removed_ref = ConnectionNodeRef::Subscription {
            subscription_id: subscription.id,
            node_id: removed_id,
        };
        let manual_id = Uuid::from_u128(3);
        let manual_ref = ConnectionNodeRef::Manual { node_id: manual_id };
        controller
            .store
            .enqueue_save_subscriptions(vec![subscription.clone()])
            .await
            .unwrap()
            .unwrap();
        controller
            .store
            .enqueue_save_manual_nodes(vec![ManualNode::with_id(manual_id, node(3001), true)])
            .await
            .unwrap()
            .unwrap();

        let (_, snapshot) = controller.store.revisioned();
        let subscriptions = snapshot.subscriptions().unwrap();
        let manual_nodes = snapshot.manual_nodes().unwrap();
        let refs = vec![kept_ref, removed_ref, manual_ref];
        let (_, targets) = resolve_probe_nodes(&subscriptions, &manual_nodes, &refs).unwrap();

        controller
            .store
            .enqueue_update_latency_snapshot(move |latency| {
                let now = fixed_time().measured_at;
                latency.upsert(kept_ref, 111, now);
                latency.upsert(removed_ref, 222, now);
                latency.upsert(manual_ref, 333, now);
            })
            .await
            .unwrap()
            .unwrap();

        subscription.nodes = vec![SubscriptionNode::with_id(kept_id, node(2001), true)];
        controller
            .store
            .enqueue_save_subscriptions(vec![subscription])
            .await
            .unwrap()
            .unwrap();
        controller
            .store
            .enqueue_save_manual_nodes(vec![ManualNode::with_id(manual_id, node(4001), true)])
            .await
            .unwrap()
            .unwrap();

        let mut events = controller.subscribers.subscribe();
        persist_probe(
            &controller,
            &targets,
            ProbeKind::Latency,
            &[Some(50), Some(60), Some(70)],
            &[],
            &[],
        )
        .await;

        let latency = controller.store.load_latency_snapshot().unwrap();
        assert_eq!(latency.get(kept_ref).unwrap().latency_ms, Some(111));
        assert_eq!(latency.get(manual_ref).unwrap().latency_ms, Some(333));
        assert!(latency.get(removed_ref).is_none());
        assert!(matches!(
            events.try_recv().expect("after_commit publishes snapshot"),
            ControlMessage::Snapshot(_)
        ));
    }

    #[tokio::test]
    async fn persists_latency_real_delay_egress_and_availability_verdicts() {
        let (_tmp, controller) = controller_fixture();
        let mut subscription = Subscription::new_from_file("Test", "/tmp/sub.txt");
        let sub_node_id = Uuid::from_u128(11);
        subscription.nodes = vec![SubscriptionNode::with_id(sub_node_id, node(1001), true)];
        let sub_ref = ConnectionNodeRef::Subscription {
            subscription_id: subscription.id,
            node_id: sub_node_id,
        };
        let manual_id = Uuid::from_u128(12);
        let manual_ref = ConnectionNodeRef::Manual { node_id: manual_id };
        controller
            .store
            .enqueue_save_subscriptions(vec![subscription])
            .await
            .unwrap()
            .unwrap();
        controller
            .store
            .enqueue_save_manual_nodes(vec![ManualNode::with_id(manual_id, node(1002), true)])
            .await
            .unwrap()
            .unwrap();

        let (_, snapshot) = controller.store.revisioned();
        let subscriptions = snapshot.subscriptions().unwrap();
        let manual_nodes = snapshot.manual_nodes().unwrap();
        let refs = vec![sub_ref, manual_ref];
        let (_, targets) = resolve_probe_nodes(&subscriptions, &manual_nodes, &refs).unwrap();

        persist_probe(
            &controller,
            &targets[..1],
            ProbeKind::Latency,
            &[Some(42)],
            &[],
            &[],
        )
        .await;
        let latency = controller.store.load_latency_snapshot().unwrap();
        let sample = latency.get(sub_ref).expect("latency sample");
        assert_eq!(sample.latency_ms, Some(42));
        assert!(sample.real_delay_ms.is_none());
        assert!(sample.egress.is_none());
        assert!(sample.verdicts.is_empty());
        assert!(sample.measured_at.timestamp() > 1_700_000_000);

        let egress = egress_sample();
        let verdicts = HashMap::from([("youtube".to_string(), verdict_record())]);
        persist_probe(
            &controller,
            &targets[1..],
            ProbeKind::RealDelay,
            &[Some(99)],
            &[Some(egress.clone())],
            std::slice::from_ref(&verdicts),
        )
        .await;
        let latency = controller.store.load_latency_snapshot().unwrap();
        let sample = latency.get(manual_ref).expect("real delay sample");
        assert_eq!(sample.real_delay_ms, Some(99));
        assert_eq!(sample.egress.as_ref(), Some(&egress));
        assert!(sample.verdicts.is_empty());
        assert!(sample.latency_ms.is_none());

        persist_probe(
            &controller,
            &targets[1..],
            ProbeKind::Availability,
            &[Some(123)],
            &[Some(egress.clone())],
            std::slice::from_ref(&verdicts),
        )
        .await;
        let latency = controller.store.load_latency_snapshot().unwrap();
        let sample = latency.get(manual_ref).expect("availability sample");
        assert_eq!(sample.real_delay_ms, Some(123));
        assert_eq!(sample.egress.as_ref(), Some(&egress));
        assert_eq!(sample.verdicts, verdicts);
    }
}
