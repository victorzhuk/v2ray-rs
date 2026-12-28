use v2ray_rs_core::config::{ResolvedNodeSet, generator_for, redact_json, validate_runtime_inputs};
use v2ray_rs_core::models::{
    AppSettings, ConnectionNodeRef, ManualNode, Preset, RoutingRuleSet, Subscription,
    SubscriptionSource,
};
use v2ray_rs_protocol::frame::is_known_method;
use v2ray_rs_protocol::{
    ConfigPreviewResult, ErrorBody, Method, MutationResult, PrivilegesReport, RawRequest,
    RoutingRulesUpdate, RoutingRulesUpdateResult, SessionStatus, SettingsUpdate,
    SettingsUpdateResult, Success, WorkspaceSnapshotResult,
};

use crate::controller::Controller;
use crate::recovery;
use crate::server::ConnectionHandle;

#[path = "probes.rs"]
mod probes;
#[path = "session.rs"]
mod session;

pub async fn dispatch(
    controller: &Controller,
    conn: &ConnectionHandle,
    raw: RawRequest,
) -> Result<Success, ErrorBody> {
    if !is_known_method(&raw.method) {
        return Err(ErrorBody::unknown_method(&raw.method));
    }
    let request = raw
        .decode()
        .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    match request.method {
        Method::Hello(_) => Ok(Success::Hello(
            controller.hello_response(&v2ray_rs_protocol::HelloRequest::new("server", Vec::new())),
        )),
        Method::Subscribe { events, logs } => {
            let _guard = if events {
                Some(controller.lock_mutations().await)
            } else {
                None
            };
            let control_rx = events.then(|| controller.subscribers.subscribe());
            let log_subscription = logs.then(|| controller.subscribe_logs());
            let initial_events = if events {
                Some(
                    controller
                        .capture_snapshot()
                        .map_err(ErrorBody::internal)?
                        .events,
                )
            } else {
                None
            };
            conn.configure(events, logs, control_rx, log_subscription, initial_events)
                .await
                .map_err(|_| ErrorBody::internal("connection closed"))?;
            Ok(Success::Subscribe(v2ray_rs_protocol::SubscribeResult {
                events,
                logs,
            }))
        }
        Method::Unsubscribe => {
            conn.configure(false, false, None, None, None)
                .await
                .map_err(|_| ErrorBody::internal("connection closed"))?;
            Ok(Success::Unsubscribe(()))
        }
        Method::WorkspaceSnapshot => {
            if !conn.events_enabled() {
                return Err(ErrorBody::validation_failed(
                    "workspace_snapshot requires an events subscription",
                ));
            }
            controller.refresh_geodata_status();
            let _guard = controller.lock_mutations().await;
            let captured = controller.capture_snapshot().map_err(ErrorBody::internal)?;
            let revision = captured.revision;
            let part_count = captured.part_count;
            conn.send_snapshot(captured.events)
                .await
                .map_err(|_| ErrorBody::internal("connection closed"))?;
            Ok(Success::WorkspaceSnapshot(WorkspaceSnapshotResult {
                revision,
                part_count,
            }))
        }
        Method::SettingsUpdate { expected, next } => {
            let _guard = controller.lock_mutations().await;
            let current = controller
                .store
                .settings_snapshot()
                .map_err(|e| ErrorBody::internal(e.to_string()))?;
            let revision = controller.store.revisioned().0;
            if *current != expected {
                return Err(ErrorBody::settings_conflict(
                    serde_json::to_value(&*current).unwrap_or(serde_json::Value::Null),
                    revision,
                ));
            }
            check_settings_permission(controller, conn.peer_uid, &expected, &next)?;
            let committed = controller
                .store
                .enqueue_save_settings(next)
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::SettingsUpdate(SettingsUpdateResult {
                revision,
                settings: (*committed).clone(),
            }))
        }
        Method::RoutingRulesUpdate { expected, next } => {
            let _guard = controller.lock_mutations().await;
            let current = controller
                .store
                .routing_rules_snapshot()
                .map_err(|e| ErrorBody::internal(e.to_string()))?;
            let revision = controller.store.revisioned().0;
            if *current != expected {
                return Err(ErrorBody::settings_conflict(
                    serde_json::to_value(&*current).unwrap_or(serde_json::Value::Null),
                    revision,
                ));
            }
            validate_routing_rules(&next)?;
            controller
                .store
                .enqueue_save_routing_rules(next)
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::RoutingRulesUpdate(RoutingRulesUpdateResult {
                revision,
                routing_rules: (*controller
                    .store
                    .routing_rules_snapshot()
                    .map_err(|e| ErrorBody::internal(e.to_string()))?)
                .clone(),
            }))
        }
        Method::PresetSave { preset } => {
            let _guard = controller.lock_mutations().await;
            validate_preset(&preset)?;
            controller
                .store
                .enqueue_save_preset(preset)
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::PresetSave(MutationResult { revision }))
        }
        Method::PresetDelete { name } => {
            let _guard = controller.lock_mutations().await;
            if name.trim().is_empty() {
                return Err(ErrorBody::validation_failed("preset name is empty"));
            }
            controller
                .store
                .enqueue_delete_preset(name)
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::PresetDelete(MutationResult { revision }))
        }
        Method::SubscriptionAdd { name, source } => {
            let _guard = controller.lock_mutations().await;
            if name.trim().is_empty() {
                return Err(ErrorBody::validation_failed("subscription name is empty"));
            }
            check_subscription_source_permission(controller, conn.peer_uid, &source)?;
            let mut subscription = Subscription::new_from_url(name, "");
            subscription.source = source;
            subscription.use_imported_profile =
                matches!(subscription.source, SubscriptionSource::File { .. });
            controller
                .store
                .enqueue_update_subscriptions(move |subs| {
                    if subs.iter().any(|existing| existing.id == subscription.id) {
                        return;
                    }
                    subs.push(subscription);
                })
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::SubscriptionAdd(MutationResult { revision }))
        }
        Method::SubscriptionUpdate { subscription } => {
            let _guard = controller.lock_mutations().await;
            if subscription.name.trim().is_empty() {
                return Err(ErrorBody::validation_failed("subscription name is empty"));
            }
            let current = controller
                .store
                .subscriptions_snapshot()
                .map_err(|e| ErrorBody::internal(e.to_string()))?;
            let existing = current
                .iter()
                .find(|sub| sub.id == subscription.id)
                .ok_or_else(|| ErrorBody::validation_failed("unknown subscription id"))?;
            check_subscription_source_update_permission(
                controller,
                conn.peer_uid,
                &existing.source,
                &subscription.source,
            )?;
            controller
                .store
                .enqueue_update_subscriptions(move |subs| {
                    if let Some(slot) = subs.iter_mut().find(|sub| sub.id == subscription.id) {
                        *slot = subscription;
                    }
                })
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::SubscriptionUpdate(MutationResult { revision }))
        }
        Method::SubscriptionRemove { id } => {
            let _guard = controller.lock_mutations().await;
            let id = uuid::Uuid::parse_str(&id)
                .map_err(|_| ErrorBody::validation_failed("invalid subscription id"))?;
            controller
                .store
                .enqueue_update_subscriptions(move |subs| {
                    subs.retain(|sub| sub.id != id);
                })
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::SubscriptionRemove(MutationResult { revision }))
        }
        Method::ManualNodeAdd { node } => {
            let _guard = controller.lock_mutations().await;
            node.node
                .validate()
                .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
            if node.id.is_nil() {
                return Err(ErrorBody::validation_failed("manual node id is nil"));
            }
            controller
                .store
                .enqueue_update_manual_nodes(move |nodes| {
                    if nodes.iter().any(|existing| existing.id == node.id) {
                        return;
                    }
                    nodes.push(node);
                })
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::ManualNodeAdd(MutationResult { revision }))
        }
        Method::ManualNodeUpdate { node } => {
            let _guard = controller.lock_mutations().await;
            node.node
                .validate()
                .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
            controller
                .store
                .enqueue_update_manual_nodes(move |nodes| {
                    if let Some(slot) = nodes.iter_mut().find(|existing| existing.id == node.id) {
                        *slot = node;
                    }
                })
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::ManualNodeUpdate(MutationResult { revision }))
        }
        Method::ManualNodeRemove { id } => {
            let _guard = controller.lock_mutations().await;
            let id = uuid::Uuid::parse_str(&id)
                .map_err(|_| ErrorBody::validation_failed("invalid manual node id"))?;
            controller
                .store
                .enqueue_update_manual_nodes(move |nodes| {
                    nodes.retain(|node| node.id != id);
                })
                .await
                .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                .map_err(validation_error)?;
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::ManualNodeRemove(MutationResult { revision }))
        }
        Method::GeodataStatus => Ok(Success::GeodataStatus(controller.refresh_geodata_status())),
        Method::GeodataRefresh => controller
            .refresh_geodata()
            .await
            .map(Success::GeodataRefresh)
            .map_err(ErrorBody::validation_failed),
        Method::ProbePrivileges => Ok(Success::ProbePrivileges(privileges_report())),
        Method::ConfigPreview { node_ref } => {
            let preview = config_preview(controller, node_ref)?;
            Ok(Success::ConfigPreview(ConfigPreviewResult {
                config: preview,
            }))
        }
        Method::RecoveryStatus => Ok(Success::RecoveryStatus(controller.recovery_state())),
        Method::Recover { iface, backend } => {
            check_admin(controller, conn.peer_uid, "recovery")?;
            let _guard = controller.lock_mutations().await;
            let pending = controller.recovery_state();
            let state = recovery::recover(&controller.paths, &pending, &iface, backend).await?;
            controller.set_recovery(state.clone());
            Ok(Success::Recover(state))
        }
        Method::DaemonStatus => Ok(Success::DaemonStatus(controller.daemon_status().await)),
        Method::DaemonShutdown => {
            check_admin(controller, conn.peer_uid, "daemon shutdown")?;
            controller.request_shutdown(v2ray_rs_protocol::ShutdownReason::Requested);
            Ok(Success::DaemonShutdown(
                v2ray_rs_protocol::DaemonShutdownResult { accepted: true },
            ))
        }
        Method::ProbePing { nodes } => Ok(Success::ProbePing(
            probes::probe_ping(controller, nodes).await?,
        )),
        Method::ProbeRealDelay { nodes } => Ok(Success::ProbeRealDelay(
            probes::probe_real_delay(controller, nodes).await?,
        )),
        Method::ProbeObservatory { backend, port } => Ok(Success::ProbeObservatory(
            probes::probe_observatory(controller, backend, port).await?,
        )),
        Method::ProbeGeoAvailability { nodes } => Ok(Success::ProbeGeoAvailability(
            probes::probe_geo_availability(controller, nodes).await?,
        )),
        Method::Connect { target } => {
            let status = session::connect(controller, target).await?;
            Ok(Success::Connect(status))
        }
        Method::ConnectNode { node_ref } => {
            let status = session::connect(controller, Some(node_ref)).await?;
            Ok(Success::ConnectNode(status))
        }
        Method::Disconnect => {
            let status = session::disconnect(controller).await?;
            Ok(Success::Disconnect(status))
        }
        Method::ApplyAndRestart {
            settings,
            routing_rules,
        } => {
            let status =
                apply_and_restart(controller, conn.peer_uid, settings, routing_rules).await?;
            Ok(Success::ApplyAndRestart(status))
        }
    }
}

async fn apply_and_restart(
    controller: &Controller,
    peer_uid: u32,
    settings: Option<SettingsUpdate>,
    routing_rules: Option<RoutingRulesUpdate>,
) -> Result<SessionStatus, ErrorBody> {
    session::ensure_ready(controller)?;
    let _guard = controller.lock_mutations().await;
    session::ensure_ready(controller)?;

    if let Some(update) = &settings {
        let current = controller
            .store
            .settings_snapshot()
            .map_err(|err| ErrorBody::internal(err.to_string()))?;
        let revision = controller.store.revisioned().0;
        if *current != update.expected {
            return Err(ErrorBody::settings_conflict(
                serde_json::to_value(&*current).unwrap_or(serde_json::Value::Null),
                revision,
            ));
        }
        check_settings_permission(controller, peer_uid, &update.expected, &update.next)?;
    }
    if let Some(update) = &routing_rules {
        let current = controller
            .store
            .routing_rules_snapshot()
            .map_err(|err| ErrorBody::internal(err.to_string()))?;
        let revision = controller.store.revisioned().0;
        if *current != update.expected {
            return Err(ErrorBody::settings_conflict(
                serde_json::to_value(&*current).unwrap_or(serde_json::Value::Null),
                revision,
            ));
        }
        validate_routing_rules(&update.next)?;
    }

    if let Some(update) = settings {
        controller
            .store
            .enqueue_save_settings(update.next)
            .await
            .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
            .map_err(validation_error)?;
        let revision = controller.store.revisioned().0;
        controller.after_commit(revision);
    }
    if let Some(update) = routing_rules {
        controller
            .store
            .enqueue_save_routing_rules(update.next)
            .await
            .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
            .map_err(validation_error)?;
        let revision = controller.store.revisioned().0;
        controller.after_commit(revision);
    }

    session::restart_if_active_locked(controller).await
}

pub(crate) fn map_preflight_failure(
    failure: v2ray_rs_process::preflight::PreflightFailure,
) -> ErrorBody {
    use v2ray_rs_process::preflight::PreflightFailure;
    match failure {
        PreflightFailure::BackendMissing => ErrorBody::validation_failed(
            "selected backend binary not found; configure it in Preferences -> System",
        ),
        PreflightFailure::TunIpv6Unavailable => {
            ErrorBody::validation_failed(v2ray_rs_process::preflight::TUN_IPV6_DISABLED)
        }
        PreflightFailure::GeodataMissing => ErrorBody::validation_failed(
            "GeoIP/GeoSite rules require geodata files; download geodata first",
        ),
    }
}

fn validation_error(err: impl std::fmt::Display) -> ErrorBody {
    ErrorBody::validation_failed(err.to_string())
}

fn is_admin_for(
    runtime_mode: v2ray_rs_protocol::RuntimeMode,
    daemon_uid: u32,
    peer_uid: u32,
) -> bool {
    peer_uid == 0
        || peer_uid == daemon_uid
        || runtime_mode != v2ray_rs_protocol::RuntimeMode::System
}

fn is_admin(controller: &Controller, peer_uid: u32) -> bool {
    is_admin_for(
        controller.paths.runtime_mode(),
        unsafe { libc::geteuid() },
        peer_uid,
    )
}

fn check_admin_for(
    runtime_mode: v2ray_rs_protocol::RuntimeMode,
    daemon_uid: u32,
    peer_uid: u32,
    action: &str,
) -> Result<(), ErrorBody> {
    if is_admin_for(runtime_mode, daemon_uid, peer_uid) {
        Ok(())
    } else {
        Err(ErrorBody::validation_failed(format!(
            "{action} requires administrator rights in system mode"
        )))
    }
}

fn check_admin(controller: &Controller, peer_uid: u32, action: &str) -> Result<(), ErrorBody> {
    check_admin_for(
        controller.paths.runtime_mode(),
        unsafe { libc::geteuid() },
        peer_uid,
        action,
    )
}

fn check_protected_settings(expected: &AppSettings, next: &AppSettings) -> Result<(), ErrorBody> {
    if expected.backend.backend_type != next.backend.backend_type {
        return Err(ErrorBody::validation_failed(
            "changing backend type requires administrator rights",
        ));
    }
    if expected.backend.binary_path != next.backend.binary_path {
        return Err(ErrorBody::validation_failed(
            "changing backend binary path requires administrator rights",
        ));
    }
    if expected.backend.config_output_dir != next.backend.config_output_dir {
        return Err(ErrorBody::validation_failed(
            "changing config output directory requires administrator rights",
        ));
    }
    if expected.listen_address != next.listen_address
        || expected.socks_port != next.socks_port
        || expected.http_port != next.http_port
    {
        return Err(ErrorBody::validation_failed(
            "changing bind addresses or ports requires administrator rights",
        ));
    }
    if expected.tun != next.tun {
        return Err(ErrorBody::validation_failed(
            "changing TUN settings requires administrator rights",
        ));
    }
    if expected.dns != next.dns {
        return Err(ErrorBody::validation_failed(
            "changing DNS settings requires administrator rights",
        ));
    }
    if expected.antidpi.hostlist_path != next.antidpi.hostlist_path {
        return Err(ErrorBody::validation_failed(
            "changing anti-DPI hostlist path requires administrator rights",
        ));
    }
    if expected.antidpi != next.antidpi {
        return Err(ErrorBody::validation_failed(
            "changing anti-DPI settings requires administrator rights",
        ));
    }
    Ok(())
}

fn check_settings_permission_for(
    runtime_mode: v2ray_rs_protocol::RuntimeMode,
    daemon_uid: u32,
    peer_uid: u32,
    expected: &AppSettings,
    next: &AppSettings,
) -> Result<(), ErrorBody> {
    if is_admin_for(runtime_mode, daemon_uid, peer_uid) {
        return Ok(());
    }
    check_protected_settings(expected, next)
}

fn check_settings_permission(
    controller: &Controller,
    peer_uid: u32,
    expected: &AppSettings,
    next: &AppSettings,
) -> Result<(), ErrorBody> {
    check_settings_permission_for(
        controller.paths.runtime_mode(),
        unsafe { libc::geteuid() },
        peer_uid,
        expected,
        next,
    )
}

fn is_file_source(source: &SubscriptionSource) -> bool {
    matches!(source, SubscriptionSource::File { .. })
}

fn check_subscription_source_permission(
    controller: &Controller,
    peer_uid: u32,
    source: &SubscriptionSource,
) -> Result<(), ErrorBody> {
    if is_admin(controller, peer_uid) {
        return Ok(());
    }
    if is_file_source(source) {
        return Err(ErrorBody::validation_failed(
            "local-file subscription sources require administrator rights in system mode",
        ));
    }
    Ok(())
}

fn check_subscription_source_update_permission_for(
    runtime_mode: v2ray_rs_protocol::RuntimeMode,
    daemon_uid: u32,
    peer_uid: u32,
    existing: &SubscriptionSource,
    next: &SubscriptionSource,
) -> Result<(), ErrorBody> {
    if is_admin_for(runtime_mode, daemon_uid, peer_uid) {
        return Ok(());
    }
    if existing != next && (is_file_source(existing) || is_file_source(next)) {
        return Err(ErrorBody::validation_failed(
            "changing a local-file subscription source requires administrator rights in system mode",
        ));
    }
    Ok(())
}

fn check_subscription_source_update_permission(
    controller: &Controller,
    peer_uid: u32,
    existing: &SubscriptionSource,
    next: &SubscriptionSource,
) -> Result<(), ErrorBody> {
    check_subscription_source_update_permission_for(
        controller.paths.runtime_mode(),
        unsafe { libc::geteuid() },
        peer_uid,
        existing,
        next,
    )
}

fn validate_routing_rules(rules: &RoutingRuleSet) -> Result<(), ErrorBody> {
    let mut seen = std::collections::HashSet::new();
    for rule in rules.rules() {
        if !seen.insert(rule.id) {
            return Err(ErrorBody::validation_failed("duplicate routing rule id"));
        }
        v2ray_rs_core::models::validate_rule_match(&rule.match_condition)
            .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    }
    Ok(())
}

fn validate_preset(preset: &Preset) -> Result<(), ErrorBody> {
    if preset.name.trim().is_empty() {
        return Err(ErrorBody::validation_failed("preset name is empty"));
    }
    for rule in preset.rules() {
        v2ray_rs_core::models::validate_rule_match(&rule.match_condition)
            .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    }
    Ok(())
}

fn privileges_report() -> PrivilegesReport {
    let helper_path = v2ray_rs_process::helper_path();
    let antidpi_path = v2ray_rs_process::antidpi_path();
    let access = v2ray_rs_process::helper_access(&helper_path);
    let helper = match access {
        v2ray_rs_process::HelperAccess::Ready => v2ray_rs_protocol::HelperAccess::Ready,
        v2ray_rs_process::HelperAccess::Missing => v2ray_rs_protocol::HelperAccess::Missing,
        v2ray_rs_process::HelperAccess::EnrollmentRequired => {
            v2ray_rs_protocol::HelperAccess::EnrollmentRequired
        }
        v2ray_rs_process::HelperAccess::ReloginRequired => {
            v2ray_rs_protocol::HelperAccess::ReloginRequired
        }
        v2ray_rs_process::HelperAccess::Permissions => v2ray_rs_protocol::HelperAccess::Permissions,
        v2ray_rs_process::HelperAccess::NoExec => v2ray_rs_protocol::HelperAccess::NoExec,
        v2ray_rs_process::HelperAccess::ProbeFailed(detail) => {
            v2ray_rs_protocol::HelperAccess::ProbeFailed { detail }
        }
    };
    let net_admin = v2ray_rs_process::has_net_admin(&helper_path).unwrap_or(false);
    let antidpi_caps = v2ray_rs_process::has_antidpi_caps(&antidpi_path).unwrap_or(false);
    PrivilegesReport {
        helper,
        helper_path,
        antidpi_path: antidpi_path.clone(),
        antidpi_caps,
        net_admin,
        grant_eligible: v2ray_rs_process::antidpi_grant_eligible(Some(&antidpi_path)),
        host_ipv6: v2ray_rs_process::host_has_ipv6(),
    }
}

fn resolve_node(
    nodes: &[ManualNode],
    subscriptions: &[Subscription],
    node_ref: &ConnectionNodeRef,
) -> Result<v2ray_rs_core::models::ProxyNode, ErrorBody> {
    match node_ref {
        ConnectionNodeRef::Manual { node_id } => nodes
            .iter()
            .find(|node| node.id == *node_id)
            .map(|node| node.node.clone())
            .ok_or_else(|| ErrorBody::validation_failed("unknown manual node")),
        ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } => subscriptions
            .iter()
            .find(|sub| sub.id == *subscription_id)
            .and_then(|sub| sub.nodes.iter().find(|node| node.id == *node_id))
            .map(|node| node.node.clone())
            .ok_or_else(|| ErrorBody::validation_failed("unknown subscription node")),
    }
}

fn config_preview(
    controller: &Controller,
    node_ref: ConnectionNodeRef,
) -> Result<String, ErrorBody> {
    let settings = controller
        .store
        .settings_snapshot()
        .map_err(|e| ErrorBody::internal(e.to_string()))?;
    let rules = controller
        .store
        .routing_rules_snapshot()
        .map_err(|e| ErrorBody::internal(e.to_string()))?;
    let manual_nodes = controller
        .store
        .manual_nodes_snapshot()
        .map_err(|e| ErrorBody::internal(e.to_string()))?;
    let subscriptions = controller
        .store
        .subscriptions_snapshot()
        .map_err(|e| ErrorBody::internal(e.to_string()))?;
    let primary = resolve_node(&manual_nodes, &subscriptions, &node_ref)?;
    let mut all: Vec<_> = manual_nodes.iter().map(|node| node.node.clone()).collect();
    for sub in subscriptions.iter() {
        all.extend(sub.nodes.iter().map(|node| node.node.clone()));
    }
    let mut nodes = Vec::with_capacity(1 + all.len());
    nodes.push(primary);
    for node in all {
        nodes.push(node);
    }
    let resolved = ResolvedNodeSet::from_nodes(&nodes)
        .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    let rules_slice = rules.rules();
    validate_runtime_inputs(&resolved, rules_slice, &settings)
        .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    let generated = generator_for(settings.backend.backend_type)
        .generate(&resolved, rules_slice, &settings)
        .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    let text = serde_json::to_string_pretty(&generated)
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    redact_json(&text).ok_or_else(|| ErrorBody::internal("config preview redaction failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::{BackendType, Language};
    use v2ray_rs_process::preflight::PreflightFailure;
    use v2ray_rs_protocol::ErrorCode;
    use v2ray_rs_protocol::RuntimeMode;

    const DAEMON_UID: u32 = 1000;
    const GROUP_UID: u32 = 1001;

    #[test]
    fn preflight_failures_map_to_validation_failed() {
        for (failure, needle) in [
            (PreflightFailure::BackendMissing, "backend binary"),
            (PreflightFailure::TunIpv6Unavailable, "ipv6"),
            (PreflightFailure::GeodataMissing, "geodata"),
        ] {
            let error = map_preflight_failure(failure);
            assert_eq!(error.code, ErrorCode::ValidationFailed);
            assert!(
                error.message.to_lowercase().contains(needle),
                "{needle} missing from {:?}",
                error.message
            );
        }
    }

    #[test]
    fn admin_gate_allows_root_daemon_uid_and_user_mode() {
        assert!(check_admin_for(RuntimeMode::System, DAEMON_UID, 0, "recovery").is_ok());
        assert!(check_admin_for(RuntimeMode::System, DAEMON_UID, DAEMON_UID, "recovery").is_ok());
        assert!(check_admin_for(RuntimeMode::System, DAEMON_UID, GROUP_UID, "recovery").is_err());
        assert!(check_admin_for(RuntimeMode::User, DAEMON_UID, GROUP_UID, "recovery").is_ok());
    }

    #[test]
    fn non_admin_system_settings_reject_protected_sections() {
        let base = AppSettings::default();
        type Mutation = (&'static str, fn(&mut AppSettings));
        let mutations: [Mutation; 11] = [
            ("backend type", |s| {
                s.backend.backend_type = BackendType::SingBox
            }),
            ("backend binary", |s| {
                s.backend.binary_path = Some("/bin/xray".into())
            }),
            ("config dir", |s| {
                s.backend.config_output_dir = Some("/tmp/out".into())
            }),
            ("listen address", |s| s.listen_address = "0.0.0.0".into()),
            ("socks port", |s| s.socks_port = 1081),
            ("http port", |s| s.http_port = 1082),
            ("tun", |s| s.tun.enabled = true),
            ("dns", |s| s.dns.disable_cache = true),
            ("antidpi enabled", |s| s.antidpi.enabled = true),
            ("antidpi hostlist", |s| {
                s.antidpi.hostlist_path = Some("/tmp/hosts".into())
            }),
            ("antidpi queue", |s| s.antidpi.queue = 201),
        ];
        for (name, mutate) in mutations {
            let mut next = base.clone();
            mutate(&mut next);
            assert!(
                check_settings_permission_for(
                    RuntimeMode::System,
                    DAEMON_UID,
                    GROUP_UID,
                    &base,
                    &next
                )
                .is_err(),
                "{name} should require administrator rights"
            );
            assert!(
                check_settings_permission_for(RuntimeMode::System, DAEMON_UID, 0, &base, &next)
                    .is_ok(),
                "{name} should be allowed for root"
            );
            assert!(
                check_settings_permission_for(
                    RuntimeMode::System,
                    DAEMON_UID,
                    DAEMON_UID,
                    &base,
                    &next
                )
                .is_ok(),
                "{name} should be allowed for the daemon uid"
            );
        }

        let mut allowed = base.clone();
        allowed.language = Language::Russian;
        assert!(
            check_settings_permission_for(
                RuntimeMode::System,
                DAEMON_UID,
                GROUP_UID,
                &base,
                &allowed
            )
            .is_ok()
        );
    }

    #[test]
    fn subscription_file_source_changes_rejected_for_non_admin() {
        let file_a = SubscriptionSource::File {
            path: "/etc/v2ray-rs/a.json".into(),
        };
        let file_b = SubscriptionSource::File {
            path: "/etc/v2ray-rs/b.json".into(),
        };
        let url = SubscriptionSource::Url {
            url: "https://example.invalid/sub".into(),
        };

        for (existing, next) in [(&file_a, &url), (&url, &file_a), (&file_a, &file_b)] {
            assert!(
                check_subscription_source_update_permission_for(
                    RuntimeMode::System,
                    DAEMON_UID,
                    GROUP_UID,
                    existing,
                    next
                )
                .is_err()
            );
            assert!(
                check_subscription_source_update_permission_for(
                    RuntimeMode::System,
                    DAEMON_UID,
                    DAEMON_UID,
                    existing,
                    next
                )
                .is_ok()
            );
        }
        assert!(
            check_subscription_source_update_permission_for(
                RuntimeMode::System,
                DAEMON_UID,
                GROUP_UID,
                &url,
                &url
            )
            .is_ok()
        );
        assert!(
            check_subscription_source_update_permission_for(
                RuntimeMode::System,
                DAEMON_UID,
                GROUP_UID,
                &file_a,
                &file_a.clone()
            )
            .is_ok()
        );
    }
}
