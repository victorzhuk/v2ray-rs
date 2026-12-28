use std::collections::HashMap;
use std::time::Duration;

use v2ray_rs_core::geo_probe::builtin_service_checks;
use v2ray_rs_core::geodata_service::resolve_backend_binary;
use v2ray_rs_core::models::{
    BackendType, ConnectionNodeRef, ManualNode, Subscription, SubscriptionNode,
};
use v2ray_rs_protocol::{
    ErrorBody, ObservatoryReport, ObservatoryStatus, PingReport, RealDelayReport,
};
use v2ray_rs_subscription::{
    check_node_availability, measure_real_delay, ping_nodes, probe_batch_count,
    query_v2ray_observatory, query_xray_observatory,
};

use crate::controller::Controller;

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
) -> Result<Vec<SubscriptionNode>, ErrorBody> {
    refs.iter()
        .map(|node_ref| match node_ref {
            ConnectionNodeRef::Subscription {
                subscription_id,
                node_id,
            } => {
                let subscription = subscriptions
                    .iter()
                    .find(|sub| sub.id == *subscription_id)
                    .ok_or_else(|| ErrorBody::validation_failed("unknown subscription"))?;
                subscription
                    .nodes
                    .iter()
                    .find(|node| node.id == *node_id)
                    .cloned()
                    .ok_or_else(|| ErrorBody::validation_failed("unknown subscription node"))
            }
            ConnectionNodeRef::Manual { node_id } => {
                let manual = manual_nodes
                    .iter()
                    .find(|node| node.id == *node_id)
                    .ok_or_else(|| ErrorBody::validation_failed("unknown manual node"))?;
                Ok(SubscriptionNode::with_id(
                    manual.id,
                    manual.node.clone(),
                    manual.enabled,
                ))
            }
        })
        .collect()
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
    let nodes = resolve_probe_nodes(&subscriptions, &manual_nodes, &nodes)?;
    let _permit = acquire_probe(controller).await?;
    if nodes.is_empty() {
        return Ok(PingReport {
            results: Vec::new(),
        });
    }
    let results = ping_nodes(&nodes).await;
    Ok(PingReport { results })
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
    let nodes = resolve_probe_nodes(&subscriptions, &manual_nodes, &nodes)?;
    if !settings.real_delay.enabled || !settings.backend.backend_type.supports_real_delay() {
        return Err(ErrorBody::validation_failed(
            "Real Delay is disabled or unsupported by the active backend",
        ));
    }
    let binary = resolve_backend_binary(&settings)
        .ok_or_else(|| ErrorBody::validation_failed("backend binary not found for probe"))?;
    let _permit = acquire_probe(controller).await?;
    if nodes.is_empty() {
        return Ok(empty_report());
    }
    let node_refs: Vec<&SubscriptionNode> = nodes.iter().collect();
    let per_batch = u64::from(settings.real_delay.timeout_ms) + 15_000;
    let batches = probe_batch_count(nodes.len()).max(1) as u64;
    let timeout = Duration::from_millis(per_batch.saturating_mul(batches));
    let report = match tokio::time::timeout(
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
        Ok(report) => report,
        Err(_) => return Ok(failed_report(nodes.len(), "Real Delay probe timed out")),
    };
    Ok(convert_report(report))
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
    let nodes = resolve_probe_nodes(&subscriptions, &manual_nodes, &nodes)?;
    if !settings.real_delay.enabled || !settings.backend.backend_type.supports_real_delay() {
        return Err(ErrorBody::validation_failed(
            "Real Delay is disabled or unsupported by the active backend",
        ));
    }
    let binary = resolve_backend_binary(&settings)
        .ok_or_else(|| ErrorBody::validation_failed("backend binary not found for probe"))?;
    let _permit = acquire_probe(controller).await?;
    if nodes.is_empty() {
        return Ok(empty_report());
    }
    let services = builtin_service_checks();
    let node_refs: Vec<&SubscriptionNode> = nodes.iter().collect();
    let per_batch = u64::from(settings.real_delay.timeout_ms)
        .saturating_add(15_000)
        .saturating_add(30_000 * services.len() as u64);
    let batches = probe_batch_count(nodes.len()).max(1) as u64;
    let timeout = Duration::from_millis(per_batch.saturating_mul(batches));
    let report = match tokio::time::timeout(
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
        Ok(report) => report,
        Err(_) => return Ok(failed_report(nodes.len(), "Availability check timed out")),
    };
    Ok(convert_report(report))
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
