use std::path::Path;
use std::time::Duration;

use v2ray_rs_core::config::{ResolvedNodeSet, generator_for, redact_json, validate_runtime_inputs};
use v2ray_rs_core::models::{
    AppSettings, ConnectionNodeRef, ManualNode, Preset, ProxyNode, RoutingRuleSet, Subscription,
    SubscriptionSource,
};
use v2ray_rs_protocol::frame::is_known_method;
use v2ray_rs_protocol::{
    AddResult, Collection, ConfigPreviewResult, ErrorBody, Method, MutationResult,
    PrivilegesReport, RawRequest, RoutingRulesUpdate, RoutingRulesUpdateResult, SessionStatus,
    SettingsUpdate, SettingsUpdateResult, SubscriptionRefreshResult, Success,
    WorkspaceSnapshotResult,
};
use v2ray_rs_subscription::{
    ParseError, SubscriptionError, SubscriptionService, commit_refreshed_subscription,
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
            let log_subscription = logs.then(|| controller.subscribe_logs_seeded(events));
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
        Method::CollectionReset { collection } => {
            let _guard = controller.lock_mutations().await;
            let (_, snapshot) = controller.store.revisioned();
            let corrupt = match collection {
                Collection::Settings => snapshot.settings().is_err(),
                Collection::Subscriptions => snapshot.subscriptions().is_err(),
                Collection::ManualNodes => snapshot.manual_nodes().is_err(),
                Collection::RoutingRules => snapshot.routing_rules().is_err(),
            };
            if !corrupt {
                return Err(ErrorBody::validation_failed(
                    "collection reset requires a corrupt collection",
                ));
            }
            match collection {
                Collection::Settings => {
                    controller
                        .store
                        .enqueue_reset_settings()
                        .await
                        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                        .map_err(validation_error)?;
                }
                Collection::Subscriptions => {
                    controller
                        .store
                        .enqueue_reset_subscriptions()
                        .await
                        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                        .map_err(validation_error)?;
                }
                Collection::ManualNodes => {
                    controller
                        .store
                        .enqueue_reset_manual_nodes()
                        .await
                        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                        .map_err(validation_error)?;
                }
                Collection::RoutingRules => {
                    controller
                        .store
                        .enqueue_reset_routing_rules()
                        .await
                        .map_err(|_| ErrorBody::internal("workspace writer stopped"))?
                        .map_err(validation_error)?;
                }
            }
            let revision = controller.store.revisioned().0;
            controller.after_commit(revision);
            Ok(Success::CollectionReset(MutationResult { revision }))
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
            let use_imported_profile = matches!(source, SubscriptionSource::File { .. });
            add_subscription(
                controller,
                conn.peer_uid,
                name,
                source,
                use_imported_profile,
            )
            .await
            .map(Success::SubscriptionAdd)
        }
        Method::SubscriptionUpdate {
            subscription,
            expected,
        } => {
            let _guard = controller.lock_mutations().await;
            if subscription.name.trim().is_empty() {
                return Err(ErrorBody::validation_failed("subscription name is empty"));
            }
            let (revision, snapshot) = controller.store.revisioned();
            let current = snapshot
                .subscriptions()
                .map_err(|e| ErrorBody::internal(e.to_string()))?;
            let existing = current
                .iter()
                .find(|sub| sub.id == subscription.id)
                .ok_or_else(|| ErrorBody::validation_failed("unknown subscription id"))?;
            if expected != revision {
                return Err(ErrorBody::validation_failed(
                    "stale subscription edit: workspace changed during update",
                ));
            }
            check_subscription_source_update_permission(
                controller,
                conn.peer_uid,
                &existing.source,
                &subscription.source,
            )?;
            if *existing == subscription {
                return Ok(Success::SubscriptionUpdate(MutationResult { revision }));
            }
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
        Method::SubscriptionRefresh { id } => {
            refresh_subscription_by_id(controller, conn.peer_uid, &id)
                .await
                .map(Success::SubscriptionRefresh)
        }
        Method::SubscriptionsMove {
            source_id,
            target_id,
            expected,
        } => crate::parity::subscriptions_move(controller, source_id, target_id, expected)
            .await
            .map(Success::SubscriptionsMove),
        Method::SubscriptionNodeMove {
            subscription_id,
            source_id,
            target_id,
            expected,
        } => crate::parity::subscription_node_move(
            controller,
            subscription_id,
            source_id,
            target_id,
            expected,
        )
        .await
        .map(Success::SubscriptionNodeMove),
        Method::SubscriptionImport { name, content } => {
            crate::parity::subscription_import(controller, conn.peer_uid, name, content)
                .await
                .map(Success::SubscriptionImport)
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
        Method::ManualNodeImport { uri, remark } => {
            let _guard = controller.lock_mutations().await;
            let mut node = parse_proxy_uri(&uri)?;
            if let Some(remark) = remark.filter(|text| !text.trim().is_empty()) {
                match &mut node {
                    ProxyNode::Vless(config) => config.remark = Some(remark),
                    ProxyNode::Vmess(config) => config.remark = Some(remark),
                    ProxyNode::Shadowsocks(config) => config.remark = Some(remark),
                    ProxyNode::Trojan(config) => config.remark = Some(remark),
                }
            }
            node.validate()
                .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
            let node = ManualNode::new(node);
            let id = node.id.to_string();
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
            Ok(Success::ManualNodeImport(AddResult { revision, id }))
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
        Method::ManualNodeReplaceUri { id, uri } => {
            crate::parity::manual_node_replace_uri(controller, id, uri)
                .await
                .map(Success::ManualNodeReplaceUri)
        }
        Method::ManualNodesMove {
            source_id,
            target_id,
            expected,
        } => crate::parity::manual_nodes_move(controller, source_id, target_id, expected)
            .await
            .map(Success::ManualNodesMove),
        Method::SamplesClear { node_ref } => crate::parity::samples_clear(controller, node_ref)
            .await
            .map(Success::SamplesClear),
        Method::SessionDiscardChanges { expected } => {
            crate::parity::session_discard_changes(controller, expected)
                .await
                .map(Success::SessionDiscardChanges)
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
        Method::ProbePrivileges => {
            let backend = controller
                .store
                .settings_snapshot()
                .ok()
                .and_then(|settings| {
                    v2ray_rs_core::geodata_service::resolve_backend_binary(&settings)
                });
            let report = tokio::task::spawn_blocking(move || privileges_report(backend))
                .await
                .map_err(|err| {
                    ErrorBody::internal(format!("privilege probe task failed: {err}"))
                })?;
            Ok(Success::ProbePrivileges(report))
        }
        Method::PrivilegeGrant => {
            let report = privilege_grant(controller).await?;
            Ok(Success::PrivilegeGrant(report))
        }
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
        Method::RecoverPending {
            expected_kind,
            operator_release,
        } => {
            check_admin(controller, conn.peer_uid, "recovery")?;
            let _guard = controller.lock_mutations().await;
            let pending = controller.recovery_state();
            let state = recovery::recover_pending(
                &controller.paths,
                &pending,
                &expected_kind,
                operator_release,
            )
            .await?;
            controller.set_recovery(state.clone());
            Ok(Success::RecoverPending(state))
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

pub(crate) fn validation_error(err: impl std::fmt::Display) -> ErrorBody {
    ErrorBody::validation_failed(err.to_string())
}

pub(crate) fn redact_fetch_error(err: &SubscriptionError) -> String {
    let text = err.to_string();
    let lower = text.to_ascii_lowercase();
    let cut = [lower.find("http://"), lower.find("https://")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(text.len());
    let prefix = text[..cut]
        .trim_end()
        .trim_end_matches([':', '-', '(', ',', ' ']);
    if prefix.is_empty() {
        "subscription update failed".to_string()
    } else {
        prefix.to_string()
    }
}

pub(crate) fn parse_proxy_uri(uri: &str) -> Result<ProxyNode, ErrorBody> {
    v2ray_rs_subscription::parse_uri(uri).map_err(|err| {
        let kind = match err {
            ParseError::UnsupportedScheme(_) => "unsupported scheme",
            ParseError::InvalidFormat(_) => "invalid format",
        };
        ErrorBody::validation_failed(format!("invalid proxy URI: {kind}"))
    })
}

pub(crate) async fn add_subscription(
    controller: &Controller,
    peer_uid: u32,
    name: String,
    source: SubscriptionSource,
    use_imported_profile: bool,
) -> Result<AddResult, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    if name.trim().is_empty() {
        return Err(ErrorBody::validation_failed("subscription name is empty"));
    }
    check_subscription_source_permission(controller, peer_uid, &source)?;
    let mut subscription = Subscription::new_from_url(name, "");
    subscription.source = source;
    subscription.use_imported_profile = use_imported_profile;
    let id = subscription.id.to_string();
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
    Ok(AddResult { revision, id })
}

pub(crate) async fn refresh_subscription_by_id(
    controller: &Controller,
    peer_uid: u32,
    id: &str,
) -> Result<SubscriptionRefreshResult, ErrorBody> {
    let id = uuid::Uuid::parse_str(id)
        .map_err(|_| ErrorBody::validation_failed("invalid subscription id"))?;
    let current = controller
        .store
        .subscriptions_snapshot()
        .map_err(|e| ErrorBody::internal(e.to_string()))?;
    let subscription = current
        .iter()
        .find(|sub| sub.id == id)
        .cloned()
        .ok_or_else(|| ErrorBody::validation_failed("unknown subscription id"))?;
    check_subscription_source_permission(controller, peer_uid, &subscription.source)?;
    let expected_source = subscription.source.clone();
    let (updated, report) = SubscriptionService::new()
        .refresh(subscription)
        .await
        .map_err(|err| ErrorBody::validation_failed(redact_fetch_error(&err)))?;
    let node_count = updated.nodes.len();
    let _guard = controller.lock_mutations().await;
    commit_refreshed_subscription(&controller.store, updated, expected_source)
        .await
        .map_err(ErrorBody::validation_failed)?;
    let revision = controller.store.revisioned().0;
    controller.after_commit(revision);
    Ok(SubscriptionRefreshResult {
        revision,
        node_count,
        added: report.added,
        removed: report.removed,
        unchanged: report.unchanged,
    })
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

pub(crate) fn check_subscription_source_permission(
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

const PRIVILEGE_GRANT_TIMEOUT: Duration = Duration::from_secs(300);

fn wire_helper_access(access: v2ray_rs_process::HelperAccess) -> v2ray_rs_protocol::HelperAccess {
    match access {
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
    }
}

fn antidpi_stale(installed: &Path) -> bool {
    let Some(src) = v2ray_rs_process::bundled_antidpi_path() else {
        return false;
    };
    let (Ok(src_meta), Ok(dst_meta)) = (src.metadata(), installed.metadata()) else {
        return false;
    };
    if src_meta.len() != dst_meta.len() {
        return true;
    }
    match (src_meta.modified().ok(), dst_meta.modified().ok()) {
        (Some(src), Some(dst)) => src > dst,
        _ => false,
    }
}

fn bypass_wrapper_on_disk() -> bool {
    let run_bin = v2ray_rs_process::run_path();
    run_bin.is_file()
        || std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .any(|dir| dir.join(&run_bin).is_file())
}

fn bypass_user_exists() -> bool {
    use std::ffi::CString;
    use std::mem::MaybeUninit;

    let Ok(name) = CString::new(v2ray_rs_process::BYPASS_USER) else {
        return false;
    };
    let mut size = 1024usize;
    loop {
        let mut pwd = MaybeUninit::<libc::passwd>::uninit();
        let mut buffer = vec![0 as libc::c_char; size];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated, `pwd`/`buffer`/`result` are valid
        // writable pointers for the duration of the call, and `buffer` has
        // length `size` as passed.
        let rc = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                pwd.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            )
        };
        if rc == 0 {
            return !result.is_null();
        }
        if rc == libc::ERANGE && size < 64 * 1024 {
            size *= 2;
            continue;
        }
        return false;
    }
}

fn privileges_report(backend: Option<std::path::PathBuf>) -> PrivilegesReport {
    let helper_path = v2ray_rs_process::helper_path();
    let antidpi_path = v2ray_rs_process::antidpi_path();
    let access = v2ray_rs_process::helper_access(&helper_path);
    let antidpi_access = v2ray_rs_process::helper_access(&antidpi_path);
    let (net_admin, net_admin_error) = match v2ray_rs_process::has_net_admin(&helper_path) {
        Ok(value) => (value, None),
        Err(err) => (false, Some(err.to_string())),
    };
    let (backend_net_admin, backend_net_admin_error) = match backend {
        Some(path) => match v2ray_rs_process::has_net_admin(&path) {
            Ok(value) => (value, None),
            Err(err) => (false, Some(err.to_string())),
        },
        None => (false, None),
    };
    let (antidpi_caps, antidpi_caps_error) = match v2ray_rs_process::has_antidpi_caps(&antidpi_path)
    {
        Ok(value) => (value, None),
        Err(err) => (false, Some(err.to_string())),
    };
    let grant_eligible = v2ray_rs_process::antidpi_grant_eligible(Some(&antidpi_path));
    let helper_stale = v2ray_rs_process::helpers_stale(&helper_path);
    let antidpi_stale = antidpi_stale(&antidpi_path);
    let bypass_wrapper_on_disk = bypass_wrapper_on_disk();
    let bypass_user_exists = bypass_user_exists();
    PrivilegesReport {
        helper: wire_helper_access(access),
        helper_path,
        antidpi_path,
        antidpi_access: wire_helper_access(antidpi_access),
        antidpi_caps,
        antidpi_caps_error,
        net_admin,
        net_admin_error,
        backend_net_admin,
        backend_net_admin_error,
        grant_eligible,
        host_ipv6: v2ray_rs_process::host_has_ipv6(),
        helper_stale,
        antidpi_stale,
        relocation_required: v2ray_rs_process::relocation_required(),
        bypass_wrapper_on_disk,
        bypass_user_exists,
    }
}

fn ensure_privilege_grant_mode(
    runtime_mode: v2ray_rs_protocol::RuntimeMode,
) -> Result<(), ErrorBody> {
    if runtime_mode == v2ray_rs_protocol::RuntimeMode::System {
        return Err(ErrorBody::validation_failed(
            "privilege grant is unavailable from the system daemon; install the distribution package or ask an administrator",
        ));
    }
    Ok(())
}

async fn privilege_grant(controller: &Controller) -> Result<PrivilegesReport, ErrorBody> {
    ensure_privilege_grant_mode(controller.paths.runtime_mode())?;
    let settings = controller
        .store
        .settings_snapshot()
        .map_err(|err| ErrorBody::validation_failed(err.to_string()))?;
    let backend = v2ray_rs_core::geodata_service::resolve_backend_binary(&settings)
        .ok_or_else(|| ErrorBody::validation_failed("selected backend binary not found"))?;
    let helper = v2ray_rs_process::helper_path();
    let antidpi = v2ray_rs_process::antidpi_path();
    let probe_backend = Some(backend.clone());
    let task = tokio::task::spawn_blocking(move || {
        v2ray_rs_process::grant(&backend, &helper, Some(&antidpi))
    });
    match tokio::time::timeout(PRIVILEGE_GRANT_TIMEOUT, task).await {
        Ok(Ok(Ok(_targets))) => {
            tokio::task::spawn_blocking(move || privileges_report(probe_backend))
                .await
                .map_err(|err| ErrorBody::internal(format!("privilege probe task failed: {err}")))
        }
        Ok(Ok(Err(err))) => Err(ErrorBody::validation_failed(err.to_string())),
        Ok(Err(err)) => Err(ErrorBody::internal(format!(
            "privilege grant task failed: {err}"
        ))),
        Err(_) => Err(ErrorBody::internal(format!(
            "privilege grant timed out after {}s",
            PRIVILEGE_GRANT_TIMEOUT.as_secs()
        ))),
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
        .map_err(|_| ErrorBody::internal("failed to load settings for config preview"))?;
    let rules = controller
        .store
        .routing_rules_snapshot()
        .map_err(|_| ErrorBody::internal("failed to load routing rules for config preview"))?;
    let manual_nodes = controller
        .store
        .manual_nodes_snapshot()
        .map_err(|_| ErrorBody::internal("failed to load manual nodes for config preview"))?;
    let subscriptions = controller
        .store
        .subscriptions_snapshot()
        .map_err(|_| ErrorBody::internal("failed to load subscriptions for config preview"))?;
    let primary = resolve_node(&manual_nodes, &subscriptions, &node_ref)?;
    let global_rules: Vec<_> = rules.enabled_rules().cloned().collect();
    let (mut effective_rules, effective_settings) = v2ray_rs_core::models::resolve_effective_config(
        &node_ref,
        &subscriptions,
        &global_rules,
        &settings,
    );
    let via_nodes = v2ray_rs_core::resolve::resolve_via_nodes(
        &mut effective_rules,
        &subscriptions,
        &manual_nodes,
    );
    let resolved = ResolvedNodeSet::new(&primary, &via_nodes);
    validate_runtime_inputs(&resolved, &effective_rules, &effective_settings)
        .map_err(config_preview_error)?;
    let generated = generator_for(effective_settings.backend.backend_type)
        .generate(&resolved, &effective_rules, &effective_settings)
        .map_err(config_preview_error)?;
    let text = serde_json::to_string_pretty(&generated)
        .map_err(|_| ErrorBody::internal("failed to serialize config preview"))?;
    redact_json(&text).ok_or_else(|| ErrorBody::internal("config preview redaction failed"))
}

fn config_preview_error(err: v2ray_rs_core::config::ConfigError) -> ErrorBody {
    ErrorBody::validation_failed(err.redacted_message())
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
    fn privilege_grant_refuses_system_mode_and_allows_user_mode() {
        let error =
            ensure_privilege_grant_mode(RuntimeMode::System).expect_err("system mode must refuse");
        assert_eq!(error.code, ErrorCode::ValidationFailed);
        assert!(
            error.message.contains("system daemon"),
            "unexpected refusal message: {}",
            error.message
        );
        ensure_privilege_grant_mode(RuntimeMode::User).expect("user mode allows grant");
    }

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

    #[test]
    fn fetch_errors_do_not_leak_subscription_urls() {
        use v2ray_rs_subscription::{FetchError, UpdateError};

        let url = "https://user-secret:pass-secret@sub.example.invalid/private-token?x=secret";
        let cases = [
            (
                SubscriptionError::Update(UpdateError::Fetch(FetchError::NetworkError(format!(
                    "error sending request for url ({url})"
                )))),
                "network error",
            ),
            (
                SubscriptionError::Update(UpdateError::Fetch(FetchError::InvalidUrl(
                    url.to_string(),
                ))),
                "invalid URL",
            ),
            (
                SubscriptionError::ClientInit(format!("builder failed for {url}")),
                "client initialization failed",
            ),
            (
                SubscriptionError::Update(UpdateError::Fetch(FetchError::HttpError {
                    status: 403,
                })),
                "HTTP 403",
            ),
        ];
        for (err, class) in cases {
            let message = redact_fetch_error(&err);
            assert!(message.contains(class), "{class} missing from {message:?}");
            for secret in [
                "user-secret",
                "pass-secret",
                "sub.example.invalid",
                "private-token",
                "https://",
            ] {
                assert!(!message.contains(secret), "{secret} leaked in {message:?}");
            }
        }
    }

    #[test]
    fn invalid_proxy_uri_errors_do_not_echo_uri_text() {
        for uri in [
            "secret-scheme://user-secret:pass-secret@host:443?security=leak",
            "vless://user-secret@host:443?security=leak",
        ] {
            let error = parse_proxy_uri(uri).expect_err("invalid URI must fail");
            assert_eq!(error.code, ErrorCode::ValidationFailed);
            for secret in ["secret-scheme", "user-secret", "pass-secret", "leak"] {
                assert!(
                    !error.message.contains(secret),
                    "{secret} leaked in {:?}",
                    error.message
                );
            }
        }
    }
}
