use super::{BridgeEvent, LiveRuntime, UiEvent};
use crate::desktop::bridge::DaemonBridge;
use crate::desktop::{
    Desktop, PersistenceKind, ProbeGuard, ProbeKind, ProbeTarget, RoutingDraft, RoutingEdit,
    ToggleEffect, probe_targets,
};
use crate::gpui_app::preferences::take_routing_save_request;
use crate::gpui_app::shell::{ShellCallbacks, ShellState, SubscriptionMutation};
use crate::gpui_app::workflows::parse_bypass_argv;
use crate::i18n::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use uuid::Uuid;
use v2ray_rs_core::models::{
    ConnectionNodeRef, EgressSample, ManualNode, Preset, Subscription, SubscriptionSource,
    VerdictRecord,
};
use v2ray_rs_protocol::SubscriptionRefreshResult;

const WRITER_STOPPED: &str = "workspace writer stopped";
const WRAPPER_PATH: &str = "/usr/local/bin/v2ray-rs-run";
const RELOCATE_DIR: &str = "/usr/local/bin";

fn writer_stopped() -> String {
    WRITER_STOPPED.to_string()
}

pub(super) fn start_routing_write(
    live: &LiveRuntime,
    desktop: &mut Desktop,
    draft: RoutingDraft,
) -> u64 {
    let seq = desktop.begin_routing_write();
    let revision = draft.revision;
    let receipt = live.bridge.enqueue_save_routing_rules(draft.rules);
    let ui_tx = live.ui_tx.clone();
    live.rt.spawn(async move {
        let result = match receipt.await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(format!("Failed to save routing rules: {err}")),
            Err(_) => Err(format!("Failed to save routing rules: {WRITER_STOPPED}")),
        };
        let _ = ui_tx.send(UiEvent::RoutingRulesSaved {
            seq: Some(seq),
            revision,
            result,
        });
    });
    seq
}

fn bypass_wrapper_path() -> PathBuf {
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .map(|dir| dir.join("v2ray-rs-run"));
    if let Some(path) = beside_exe
        && path.is_file()
    {
        return path;
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join("v2ray-rs-run");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let relocated = Path::new(RELOCATE_DIR).join("v2ray-rs-run");
    if relocated.is_file() {
        return relocated;
    }
    PathBuf::from(WRAPPER_PATH)
}

fn is_http_url(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://"))
        || (bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://"))
}

fn subscription_source_from_input(raw: &str) -> Result<SubscriptionSource, String> {
    if is_http_url(raw) {
        let host = raw
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
            .unwrap_or_default();
        if host.trim().is_empty() {
            return Err(tr("Subscription URL is missing a host"));
        }
        Ok(SubscriptionSource::Url {
            url: raw.to_string(),
        })
    } else {
        Ok(SubscriptionSource::File {
            path: raw.to_string(),
        })
    }
}

fn is_pasted_bundle(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

async fn add_and_refresh(
    bridge: &Arc<DaemonBridge>,
    name: String,
    source: SubscriptionSource,
) -> (Option<Uuid>, Result<SubscriptionRefreshResult, String>) {
    let receipt = bridge.subscription_add(name, source);
    let id = match receipt.await {
        Ok(Ok(result)) => result.id,
        Ok(Err(err)) => return (None, Err(err.to_string())),
        Err(_) => return (None, Err(writer_stopped())),
    };
    let Ok(sub_id) = Uuid::parse_str(&id) else {
        return (None, Err(tr("Daemon returned an invalid subscription id")));
    };
    let refresh = bridge.subscription_refresh(id);
    match refresh.await {
        Ok(Ok(result)) => (Some(sub_id), Ok(result)),
        Ok(Err(err)) => (Some(sub_id), Err(err.to_string())),
        Err(_) => (Some(sub_id), Err(writer_stopped())),
    }
}

async fn import_pasted(
    bridge: &Arc<DaemonBridge>,
    name: String,
    content: String,
) -> (Option<Uuid>, Result<SubscriptionRefreshResult, String>) {
    let receipt = bridge.subscription_import(name, content);
    match receipt.await {
        Ok(Ok(result)) => {
            let Ok(sub_id) = Uuid::parse_str(&result.id) else {
                return (None, Err(tr("Daemon returned an invalid subscription id")));
            };
            (
                Some(sub_id),
                Ok(SubscriptionRefreshResult {
                    revision: result.revision,
                    node_count: result.node_count,
                    added: result.node_count,
                    removed: 0,
                    unchanged: 0,
                }),
            )
        }
        Ok(Err(err)) => (None, Err(err.to_string())),
        Err(_) => (None, Err(writer_stopped())),
    }
}

async fn fresh_subscription(
    bridge: &Arc<DaemonBridge>,
    id: Uuid,
) -> Result<Option<(u64, Subscription)>, String> {
    let (revision, snapshot) = bridge
        .subscriptions_view()
        .map_err(|err| format!("Failed to save subscriptions: {err}"))?;
    Ok(snapshot
        .iter()
        .find(|sub| sub.id == id)
        .cloned()
        .map(|sub| (revision, sub)))
}

async fn apply_subscription_mutations(
    bridge: &Arc<DaemonBridge>,
    mutations: Vec<SubscriptionMutation>,
) -> Result<Arc<Vec<Subscription>>, String> {
    let label = |err: String| format!("Failed to save subscriptions: {err}");
    if mutations.is_empty() {
        let (_, snapshot) = bridge
            .subscriptions_view()
            .map_err(|err| label(err.to_string()))?;
        return Ok(snapshot);
    }
    for mutation in mutations {
        match mutation {
            SubscriptionMutation::UpdateMeta { id, name, source } => {
                let Some((expected, mut updated)) = fresh_subscription(bridge, id).await? else {
                    continue;
                };
                updated.name = name;
                updated.source = source;
                match bridge.subscription_update(updated, expected).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::SetUseImportedProfile {
                id,
                use_imported_profile,
            } => {
                let Some((expected, mut updated)) = fresh_subscription(bridge, id).await? else {
                    continue;
                };
                updated.use_imported_profile = use_imported_profile;
                match bridge.subscription_update(updated, expected).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::SetEnabled { id, enabled } => {
                let Some((expected, mut updated)) = fresh_subscription(bridge, id).await? else {
                    continue;
                };
                updated.enabled = enabled;
                match bridge.subscription_update(updated, expected).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::SetNodeEnabled {
                sub_id,
                node_id,
                enabled,
            } => {
                let Some((expected, mut updated)) = fresh_subscription(bridge, sub_id).await?
                else {
                    continue;
                };
                let Some(node) = updated.nodes.iter_mut().find(|n| n.id == node_id) else {
                    continue;
                };
                node.enabled = enabled;
                match bridge.subscription_update(updated, expected).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::MoveSubscription {
                source_id,
                target_id,
                expected_revision,
            } => {
                match bridge
                    .subscriptions_move(
                        source_id.to_string(),
                        target_id.to_string(),
                        expected_revision,
                    )
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::MoveSubscriptionStep {
                id,
                delta,
                expected_revision,
            } => {
                let (_, snapshot) = bridge
                    .subscriptions_view()
                    .map_err(|err| label(err.to_string()))?;
                let Some(pos) = snapshot.iter().position(|s| s.id == id) else {
                    continue;
                };
                let target = pos as isize + delta;
                if target < 0 || target as usize >= snapshot.len() {
                    continue;
                }
                let target_id = snapshot[target as usize].id;
                match bridge
                    .subscriptions_move(id.to_string(), target_id.to_string(), expected_revision)
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::MoveNode {
                sub_id,
                source_node,
                target_node,
                expected_revision,
            } => {
                match bridge
                    .subscription_node_move(
                        sub_id.to_string(),
                        source_node.to_string(),
                        target_node.to_string(),
                        expected_revision,
                    )
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::Delete(id) => {
                match bridge.subscription_remove(id.to_string()).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
            SubscriptionMutation::SortByLatency(id) => {
                let Some((expected, mut updated)) = fresh_subscription(bridge, id).await? else {
                    continue;
                };
                updated.nodes.sort_by_key(|node| {
                    node.last_real_delay_ms
                        .or(node.last_latency_ms)
                        .unwrap_or(u64::MAX)
                });
                match bridge.subscription_update(updated, expected).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => return Err(label(err.to_string())),
                    Err(_) => return Err(label(writer_stopped())),
                }
            }
        }
    }
    let (_, snapshot) = bridge
        .subscriptions_view()
        .map_err(|err| label(err.to_string()))?;
    Ok(snapshot)
}

async fn apply_manual_node_targets(
    bridge: &Arc<DaemonBridge>,
    desired: Vec<ManualNode>,
    baseline: Vec<ManualNode>,
    expected_revision: u64,
) -> Result<Arc<Vec<ManualNode>>, String> {
    let label = |err: String| format!("Failed to save manual nodes: {err}");
    let desired_ids: Vec<Uuid> = desired.iter().map(|node| node.id).collect();
    let mut removed = 0u64;
    for old in &baseline {
        if desired_ids.contains(&old.id) {
            continue;
        }
        match bridge.manual_node_remove(old.id.to_string()).await {
            Ok(Ok(_)) => removed = removed.wrapping_add(1),
            Ok(Err(err)) => return Err(label(err.to_string())),
            Err(_) => return Err(label(writer_stopped())),
        }
    }
    let baseline_order: Vec<Uuid> = baseline
        .iter()
        .map(|node| node.id)
        .filter(|id| desired_ids.contains(id))
        .collect();
    let desired_order: Vec<Uuid> = desired_ids
        .iter()
        .copied()
        .filter(|id| baseline_order.contains(id))
        .collect();
    if baseline_order != desired_order {
        for step in 0..desired_order.len() {
            let snapshot = bridge
                .manual_nodes_snapshot()
                .map_err(|err| label(err.to_string()))?;
            let current: Vec<Uuid> = snapshot
                .iter()
                .map(|node| node.id)
                .filter(|id| desired_order.contains(id))
                .collect();
            if current == desired_order || current.len() != desired_order.len() {
                break;
            }
            let Some(index) = current
                .iter()
                .zip(desired_order.iter())
                .position(|(got, want)| got != want)
            else {
                break;
            };
            let source_id = desired_order[index];
            let target_id = current[index];
            let expected = expected_revision
                .wrapping_add(removed)
                .wrapping_add(step as u64);
            match bridge
                .manual_nodes_move(source_id.to_string(), target_id.to_string(), expected)
                .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => return Err(label(err.to_string())),
                Err(_) => return Err(label(writer_stopped())),
            }
        }
    }
    for want in &desired {
        let Some(old) = baseline.iter().find(|node| node.id == want.id) else {
            continue;
        };
        if old == want {
            continue;
        }
        let snapshot = bridge
            .manual_nodes_snapshot()
            .map_err(|err| label(err.to_string()))?;
        let Some(existing) = snapshot.iter().find(|node| node.id == want.id) else {
            continue;
        };
        if existing == want {
            continue;
        }
        match bridge.manual_node_update(want.clone()).await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => return Err(label(err.to_string())),
            Err(_) => return Err(label(writer_stopped())),
        }
    }
    bridge
        .manual_nodes_snapshot()
        .map_err(|err| label(err.to_string()))
}

fn has_unflushed_edits(shell: &ShellState) -> bool {
    let desktop = &shell.desktop;
    !desktop.settings_writes_in_flight.is_empty()
        || !desktop.routing_writes_in_flight.is_empty()
        || desktop.pending_routing.is_some()
        || desktop.settings_flush_wait.is_some()
}

fn save_subscriptions_now(live: &Arc<LiveRuntime>, shell: &mut ShellState) {
    if shell.discard_in_flight || shell.pending_subscription_mutations.is_empty() {
        return;
    }
    let (revision, _) = shell.begin_subscriptions_save();
    let mutations = shell.take_pending_subscription_mutations();
    shell.record_subscription_mutation_batch(revision, mutations.clone());
    live.update_restart_banner(shell);
    super::events::sync_geodata_notice(shell);
    live.refresh_config_preview(shell);
    let bridge = Arc::clone(&live.bridge);
    let ui_tx = live.ui_tx.clone();
    live.rt.spawn(async move {
        let result = apply_subscription_mutations(&bridge, mutations).await;
        let _ = ui_tx.send(UiEvent::SubscriptionsSaved { revision, result });
    });
}

fn save_manual_nodes_now(live: &Arc<LiveRuntime>, shell: &mut ShellState) {
    if shell.discard_in_flight {
        return;
    }
    if shell
        .pending_manual_nodes_saves
        .values()
        .any(|nodes| *nodes == shell.manual_nodes)
    {
        return;
    }
    if shell.pending_manual_nodes_saves.is_empty()
        && shell.pending_manual_nodes_save.is_none()
        && shell.manual_nodes == shell.committed_manual_nodes
    {
        return;
    }
    let (revision, nodes) = shell.begin_manual_nodes_save();
    let baseline = shell.committed_manual_nodes.clone();
    let expected_revision = shell.desktop.snapshot_revision;
    live.update_restart_banner(shell);
    live.refresh_config_preview(shell);
    let bridge = Arc::clone(&live.bridge);
    let ui_tx = live.ui_tx.clone();
    live.rt.spawn(async move {
        let result = apply_manual_node_targets(&bridge, nodes, baseline, expected_revision).await;
        let _ = ui_tx.send(UiEvent::ManualNodesSaved { revision, result });
    });
}

pub(super) fn start_collection_saves(live: &Arc<LiveRuntime>, shell: &mut ShellState) {
    save_subscriptions_now(live, shell);
    save_manual_nodes_now(live, shell);
}

fn request_connect(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    target: Option<ConnectionNodeRef>,
) {
    if !shell.desktop.can_mutate()
        || shell.desktop.cleanup_pending
        || live.runner.cleanup_blocks_connect()
        || shell.connect_after_flush
    {
        return;
    }
    if shell.collections_pending() {
        shell.connect_after_flush = true;
        shell.desktop.pending_direct_target = target;
        shell.barrier_after_collections = true;
        start_collection_saves(live, shell);
        return;
    }
    if has_unflushed_edits(shell) {
        shell.connect_after_flush = true;
        shell.desktop.pending_direct_target = target;
        live.flush_workspace(shell, PersistenceKind::Connect);
        return;
    }
    let bridge = Arc::clone(&live.bridge);
    let ui_tx = live.ui_tx.clone();
    live.rt.spawn(async move {
        let result = match target {
            Some(node_ref) => bridge.connect_node(node_ref).await,
            None => bridge.connect(None).await,
        };
        if let Err(err) = result {
            let _ = ui_tx.send(UiEvent::Notice(format!(
                "{}: {err}",
                tr("Connection failed")
            )));
        }
    });
}

fn node_refs(sub: &Subscription) -> Vec<v2ray_rs_core::models::ConnectionNodeRef> {
    sub.nodes
        .iter()
        .map(
            |node| v2ray_rs_core::models::ConnectionNodeRef::Subscription {
                subscription_id: sub.id,
                node_id: node.id,
            },
        )
        .collect()
}

pub(super) fn build_live_callbacks(live: Arc<LiveRuntime>) -> ShellCallbacks {
    ShellCallbacks {
        on_toggle_connect: {
            let live = Arc::clone(&live);
            Box::new(move |shell| match shell.desktop.toggle_effect() {
                Some(ToggleEffect::Connect) => {
                    request_connect(&live, shell, None);
                }
                Some(ToggleEffect::Disconnect) => {
                    let bridge = Arc::clone(&live.bridge);
                    let ui_tx = live.ui_tx.clone();
                    live.rt.spawn(async move {
                        if let Err(err) = bridge.disconnect().await {
                            let _ = ui_tx.send(UiEvent::Notice(format!(
                                "{}: {err}",
                                tr("Disconnect failed")
                            )));
                        }
                    });
                }
                None => {}
            })
        },
        on_connect_node: {
            let live = Arc::clone(&live);
            Box::new(move |shell, target| {
                request_connect(&live, shell, Some(target));
            })
        },
        on_apply_restart: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if !shell.desktop.can_restart() || shell.discard_in_flight {
                    return;
                }
                shell.status_notice = Some(tr("Restarting session..."));
                if shell.collections_pending() {
                    shell.connect_after_flush = false;
                    shell.barrier_after_collections = true;
                    start_collection_saves(&live, shell);
                    return;
                }
                live.flush_workspace(shell, PersistenceKind::Restart);
            })
        },
        on_discard_restart: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if shell.discard_in_flight
                    || !shell.desktop.restart_required
                    || !shell.desktop.routing_write_allowed()
                    || shell.desktop.exit_issued
                {
                    return;
                }
                shell.preferences_error = None;
                shell.request_discard_restart();
                let receipt = live.bridge.discard_session_changes();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(result)) => Ok(result),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::DiscardFinished {
                        result: Box::new(result),
                    });
                });
            })
        },
        on_retry_cleanup: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let Some(kind) = shell.desktop.pending_recovery_kind() else {
                    return;
                };
                if !shell.desktop.request_cleanup_retry() {
                    return;
                }
                live.publish_tray(shell);
                let receipt = live.bridge.recover_pending(kind, false);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(state)) => Ok(state),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::OperatorRecoveryFinished(result));
                });
            })
        },
        on_retry_daemon: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                live.bridge.retry();
                shell.status_notice = Some(tr("Reconnecting to daemon..."));
            })
        },
        on_reset_settings: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.bridge.enqueue_reset_settings();
                let ui_tx = live.ui_tx.clone();
                shell.status_notice = Some(tr("Resetting settings..."));
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(settings)) => Ok(settings),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::SettingsResetFinished(result));
                });
            })
        },
        on_reset_routing_rules: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.bridge.enqueue_reset_routing_rules();
                let ui_tx = live.ui_tx.clone();
                shell.status_notice = Some(tr("Resetting routing rules..."));
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(rules)) => Ok(rules),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::RoutingRulesResetFinished(result));
                });
            })
        },
        on_reset_subscriptions: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.bridge.enqueue_reset_subscriptions();
                let ui_tx = live.ui_tx.clone();
                shell.status_notice = Some(tr("Resetting subscriptions..."));
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(subs)) => Ok(subs),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::SubscriptionsResetFinished(result));
                });
            })
        },
        on_reset_manual_nodes: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                let receipt = live.bridge.enqueue_reset_manual_nodes();
                let ui_tx = live.ui_tx.clone();
                shell.status_notice = Some(tr("Resetting manual nodes..."));
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(nodes)) => Ok(nodes),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::ManualNodesResetFinished(result));
                });
            })
        },
        on_save_settings: {
            let live = Arc::clone(&live);
            Box::new(move |shell, settings, seq| {
                let baseline = shell.settings_baseline.clone();
                let receipt = live.bridge.enqueue_preferences(baseline, settings);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(committed)) => Ok(committed),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::SettingsSaved { seq, result });
                });
            })
        },
        on_save_subscriptions: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                save_subscriptions_now(&live, shell);
            })
        },
        on_save_manual_nodes: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                save_manual_nodes_now(&live, shell);
            })
        },
        on_import_manual_uri: {
            let live = Arc::clone(&live);
            Box::new(move |shell, node_id, raw| {
                if shell.discard_in_flight {
                    return;
                }
                if !shell.mutations_enabled() {
                    shell.status_notice = Some(tr("Daemon unavailable; changes are disabled"));
                    return;
                }
                let uri = raw.trim().to_string();
                if uri.is_empty() {
                    shell.status_notice = Some(tr("Paste a proxy URI first"));
                    return;
                }
                let bridge = Arc::clone(&live.bridge);
                let ui_tx = live.ui_tx.clone();
                let editing = node_id.is_some();
                shell.status_notice = Some(if editing {
                    tr("Replacing manual node URI...")
                } else {
                    tr("Importing manual node...")
                });
                live.rt.spawn(async move {
                    let outcome: Result<(), String> = match node_id {
                        Some(id) => match bridge.manual_node_replace_uri(id.to_string(), uri).await
                        {
                            Ok(Ok(_)) => Ok(()),
                            Ok(Err(err)) => Err(err.to_string()),
                            Err(_) => Err(writer_stopped()),
                        },
                        None => match bridge.manual_node_import(uri, None).await {
                            Ok(Ok(_)) => Ok(()),
                            Ok(Err(err)) => Err(err.to_string()),
                            Err(_) => Err(writer_stopped()),
                        },
                    };
                    match outcome {
                        Ok(()) => {
                            let _ = ui_tx.send(UiEvent::Bridge(BridgeEvent::Snapshot {
                                revision: bridge.revision(),
                            }));
                            let _ = ui_tx.send(UiEvent::Notice(if editing {
                                tr("Manual node URI replaced")
                            } else {
                                tr("Manual node imported")
                            }));
                        }
                        Err(err) => {
                            let message = if editing {
                                format!("{}: {err}", tr("Failed to replace manual node URI"))
                            } else {
                                format!("{}: {err}", tr("Failed to import manual node"))
                            };
                            let _ = ui_tx.send(UiEvent::Notice(message));
                        }
                    }
                });
            })
        },
        on_import_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, name, raw| {
                if shell.discard_in_flight {
                    return;
                }
                if !shell.mutations_enabled() {
                    shell.status_notice = Some(tr("Daemon unavailable; changes are disabled"));
                    return;
                }
                let raw = raw.trim().to_string();
                if raw.is_empty() {
                    shell.status_notice = Some(tr("Enter a subscription URL or local file path"));
                    return;
                }
                if name.trim().is_empty() {
                    shell.status_notice = Some(tr("A subscription name is required"));
                    return;
                }
                let pasted = is_pasted_bundle(&raw);
                let source = if pasted {
                    None
                } else {
                    match subscription_source_from_input(&raw) {
                        Ok(source) => Some(source),
                        Err(message) => {
                            shell.status_notice = Some(message);
                            return;
                        }
                    }
                };
                let bridge = Arc::clone(&live.bridge);
                let ui_tx = live.ui_tx.clone();
                shell.status_notice = Some(tr("Importing subscription..."));
                live.rt.spawn(async move {
                    let (sub_id, result) = match source {
                        Some(source) => add_and_refresh(&bridge, name, source).await,
                        None => import_pasted(&bridge, name, raw).await,
                    };
                    match sub_id {
                        Some(sub_id) => {
                            let _ = ui_tx.send(UiEvent::Bridge(BridgeEvent::Snapshot {
                                revision: bridge.revision(),
                            }));
                            let _ = ui_tx.send(UiEvent::SubscriptionRefreshed { sub_id, result });
                        }
                        None => {
                            let message = match result {
                                Err(err) => err,
                                Ok(_) => tr("Daemon returned an invalid subscription id"),
                            };
                            let _ = ui_tx.send(UiEvent::Notice(format!(
                                "{}: {message}",
                                tr("Failed to import subscription")
                            )));
                        }
                    }
                });
            })
        },
        on_save_routing_rules: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if shell.routing_repair_error.is_some() {
                    shell.preferences_error = Some(tr(
                        "Routing rules could not be loaded. Reset them before saving.",
                    ));
                    return;
                }
                let (revision, rules) =
                    take_routing_save_request().unwrap_or_else(|| (0, shell.routing_rules.clone()));
                if shell.discard_in_flight {
                    let _ = live.ui_tx.send(UiEvent::RoutingRulesSaved {
                        seq: None,
                        revision,
                        result: Err(tr(
                            "Routing changes are paused while pending changes are discarded.",
                        )),
                    });
                    return;
                }
                let draft = RoutingDraft {
                    #[cfg(feature = "gtk-ui")]
                    dialog_id: 0,
                    revision,
                    rules,
                };
                match shell.desktop.stage_routing(draft) {
                    RoutingEdit::Save(draft) => {
                        live.refresh_routing_dependents(shell);
                        start_routing_write(&live, &mut shell.desktop, draft);
                    }
                    RoutingEdit::Deferred => {
                        live.refresh_routing_dependents(shell);
                    }
                    RoutingEdit::RestoreCommitted => {
                        let _ = live.ui_tx.send(UiEvent::RoutingRulesSaved {
                            seq: None,
                            revision,
                            result: Err(tr(
                                "Routing changes are paused while saving before restart or quit.",
                            )),
                        });
                    }
                }
            })
        },
        on_save_custom_preset: {
            let live = Arc::clone(&live);
            Box::new(move |shell, name| {
                let preset =
                    Preset::from_rules(&name, "Custom preset", shell.routing_rules.rules());
                let receipt = live.bridge.enqueue_save_preset(preset);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    match receipt.await {
                        Ok(Ok(_)) => {
                            let _ = ui_tx
                                .send(UiEvent::Notice(format!("{}: {name}", tr("Saved preset"))));
                        }
                        Ok(Err(err)) => {
                            let _ = ui_tx.send(UiEvent::Notice(format!(
                                "{}: {err}",
                                tr("Failed to save preset")
                            )));
                        }
                        Err(_) => {
                            let _ = ui_tx.send(UiEvent::Notice(format!(
                                "{}: {WRITER_STOPPED}",
                                tr("Failed to save preset")
                            )));
                        }
                    }
                });
            })
        },
        on_delete_custom_preset: {
            let live = Arc::clone(&live);
            Box::new(move |_shell, name| {
                let receipt = live.bridge.enqueue_delete_preset(name.clone());
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    match receipt.await {
                        Ok(Ok(_)) => {
                            let _ = ui_tx
                                .send(UiEvent::Notice(format!("{}: {name}", tr("Deleted preset"))));
                        }
                        Ok(Err(err)) => {
                            let _ = ui_tx.send(UiEvent::Notice(format!(
                                "{}: {err}",
                                tr("Failed to delete preset")
                            )));
                        }
                        Err(_) => {
                            let _ = ui_tx.send(UiEvent::Notice(format!(
                                "{}: {WRITER_STOPPED}",
                                tr("Failed to delete preset")
                            )));
                        }
                    }
                });
            })
        },
        on_refresh_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                if !shell.subscriptions.iter().any(|s| s.id == sub_id) {
                    return;
                }
                shell.refreshing_subs.insert(sub_id);
                let receipt = live.bridge.subscription_refresh(sub_id.to_string());
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(result)) => Ok(result),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::SubscriptionRefreshed { sub_id, result });
                });
            })
        },
        on_ping_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                if shell.tun_active_for_probes() {
                    shell.status_notice = Some(tr("Ping is unavailable while TUN is active"));
                    return;
                }
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                let Some(job) = live
                    .probe_results
                    .lock()
                    .unwrap()
                    .admit(sub_id, ProbeKind::Latency)
                else {
                    return;
                };
                shell.pinging_subs.insert(sub_id);
                let targets = probe_targets(&sub.nodes);
                let revision = live.next_latency_revision();
                let bridge = Arc::clone(&live.bridge);
                let probe_results = Arc::clone(&live.probe_results);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let mut guard = ProbeGuard::new(probe_results, job);
                    let report = bridge.probe_ping(node_refs(&sub)).await;
                    let latencies: Vec<(Uuid, Option<u64>)> =
                        sub.nodes
                            .iter()
                            .enumerate()
                            .map(|(index, node)| {
                                let ms = report.as_ref().ok().and_then(|report| {
                                    report.results.get(index).copied().flatten()
                                });
                                (node.id, ms)
                            })
                            .collect();
                    if ui_tx
                        .send(UiEvent::SubscriptionPinged {
                            job,
                            sub_id,
                            targets,
                            revision,
                            latencies,
                        })
                        .is_ok()
                    {
                        guard.disarm();
                    }
                });
            })
        },
        on_real_delay_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                if shell.tun_active_for_probes() {
                    shell.status_notice = Some(tr("Real Delay is unavailable while TUN is active"));
                    return;
                }
                if !shell.real_delay_available() {
                    shell.status_notice = Some(tr(
                        "Real Delay is disabled or unsupported by the active backend",
                    ));
                    return;
                }
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                let Some(job) = live
                    .probe_results
                    .lock()
                    .unwrap()
                    .admit(sub_id, ProbeKind::RealDelay)
                else {
                    return;
                };
                shell.real_delay_subs.insert(sub_id);
                let targets = probe_targets(&sub.nodes);
                let revision = live.next_latency_revision();
                let bridge = Arc::clone(&live.bridge);
                let probe_results = Arc::clone(&live.probe_results);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let mut guard = ProbeGuard::new(probe_results, job);
                    let report = bridge.probe_real_delay(node_refs(&sub)).await;
                    let (delays, egress, verdicts, diagnostic) = match report {
                        Ok(report) => {
                            let delays = sub
                                .nodes
                                .iter()
                                .enumerate()
                                .map(|(index, node)| {
                                    (node.id, report.results.get(index).copied().flatten())
                                })
                                .collect();
                            let egress: Vec<(Uuid, Option<EgressSample>)> = sub
                                .nodes
                                .iter()
                                .enumerate()
                                .map(|(index, node)| {
                                    (node.id, report.egress.get(index).cloned().flatten())
                                })
                                .collect();
                            let verdicts: Vec<(Uuid, HashMap<String, VerdictRecord>)> = sub
                                .nodes
                                .iter()
                                .enumerate()
                                .map(|(index, node)| {
                                    (
                                        node.id,
                                        report.verdicts.get(index).cloned().unwrap_or_default(),
                                    )
                                })
                                .collect();
                            (delays, egress, verdicts, report.diagnostic)
                        }
                        Err(err) => {
                            let message = format!("{}: {err}", tr("Real Delay probe failed"));
                            (
                                sub.nodes.iter().map(|node| (node.id, None)).collect(),
                                sub.nodes.iter().map(|node| (node.id, None)).collect(),
                                Vec::new(),
                                Some(message),
                            )
                        }
                    };
                    if ui_tx
                        .send(UiEvent::SubscriptionProbeFinished {
                            job,
                            sub_id,
                            is_availability: false,
                            targets,
                            revision,
                            delays,
                            egress,
                            verdicts,
                            diagnostic,
                        })
                        .is_ok()
                    {
                        guard.disarm();
                    }
                });
            })
        },
        on_availability_subscription: {
            let live = Arc::clone(&live);
            Box::new(move |shell, sub_id| {
                if shell.tun_active_for_probes() {
                    shell.status_notice = Some(tr(
                        "Availability checks are unavailable while TUN is active",
                    ));
                    return;
                }
                if !shell.real_delay_available() {
                    shell.status_notice = Some(tr(
                        "Real Delay is disabled or unsupported by the active backend",
                    ));
                    return;
                }
                let Some(sub) = shell.subscriptions.iter().find(|s| s.id == sub_id).cloned() else {
                    return;
                };
                let Some(job) = live
                    .probe_results
                    .lock()
                    .unwrap()
                    .admit(sub_id, ProbeKind::Availability)
                else {
                    return;
                };
                shell.availability_subs.insert(sub_id);
                let targets = probe_targets(&sub.nodes);
                let revision = live.next_latency_revision();
                let bridge = Arc::clone(&live.bridge);
                let probe_results = Arc::clone(&live.probe_results);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let mut guard = ProbeGuard::new(probe_results, job);
                    let report = bridge.probe_geo_availability(node_refs(&sub)).await;
                    let (delays, egress, verdicts, diagnostic) = match report {
                        Ok(report) => {
                            let delays = sub
                                .nodes
                                .iter()
                                .enumerate()
                                .map(|(index, node)| {
                                    (node.id, report.results.get(index).copied().flatten())
                                })
                                .collect();
                            let egress = sub
                                .nodes
                                .iter()
                                .enumerate()
                                .map(|(index, node)| {
                                    (node.id, report.egress.get(index).cloned().flatten())
                                })
                                .collect();
                            let verdicts: Vec<(Uuid, HashMap<String, VerdictRecord>)> = sub
                                .nodes
                                .iter()
                                .enumerate()
                                .map(|(index, node)| {
                                    (
                                        node.id,
                                        report.verdicts.get(index).cloned().unwrap_or_default(),
                                    )
                                })
                                .collect();
                            (delays, egress, verdicts, report.diagnostic)
                        }
                        Err(err) => {
                            let message = format!("{}: {err}", tr("Availability check failed"));
                            (
                                sub.nodes.iter().map(|node| (node.id, None)).collect(),
                                sub.nodes.iter().map(|node| (node.id, None)).collect(),
                                Vec::new(),
                                Some(message),
                            )
                        }
                    };
                    if ui_tx
                        .send(UiEvent::SubscriptionProbeFinished {
                            job,
                            sub_id,
                            is_availability: true,
                            targets,
                            revision,
                            delays,
                            egress,
                            verdicts,
                            diagnostic,
                        })
                        .is_ok()
                    {
                        guard.disarm();
                    }
                });
            })
        },
        on_ping_manual_node: {
            let live = Arc::clone(&live);
            Box::new(move |shell, node_id| {
                if shell.tun_active_for_probes() {
                    shell.status_notice = Some(tr("Ping is unavailable while TUN is active"));
                    return;
                }
                let Some(manual) = shell.manual_nodes.iter().find(|n| n.id == node_id).cloned()
                else {
                    return;
                };
                let Some(job) = live
                    .probe_results
                    .lock()
                    .unwrap()
                    .admit(node_id, ProbeKind::Latency)
                else {
                    return;
                };
                let target = ProbeTarget {
                    node_id: manual.id,
                    connection: manual.node.clone(),
                };
                let revision = live.next_latency_revision();
                let bridge = Arc::clone(&live.bridge);
                let probe_results = Arc::clone(&live.probe_results);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let mut guard = ProbeGuard::new(probe_results, job);
                    let key = v2ray_rs_core::models::ConnectionNodeRef::Manual { node_id };
                    let latency_ms = match bridge.probe_ping(vec![key]).await {
                        Ok(report) => report.results.first().copied().flatten(),
                        Err(_) => None,
                    };
                    if ui_tx
                        .send(UiEvent::ManualNodePinged {
                            job,
                            target,
                            revision,
                            latency_ms,
                        })
                        .is_ok()
                    {
                        guard.disarm();
                    }
                });
            })
        },
        on_clear_manual_node_samples: {
            let live = Arc::clone(&live);
            Box::new(move |shell, node_id| {
                let key = v2ray_rs_core::models::ConnectionNodeRef::Manual { node_id };
                shell.clear_node_samples(key);
                let receipt = live.bridge.clear_node_samples(key);
                live.rt.spawn(async move {
                    let _ = receipt.await;
                });
            })
        },
        on_refresh_config_preview: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                live.refresh_config_preview(shell);
            })
        },
        on_grant_privileges: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                shell.preferences_error = None;
                shell.preferences_feedback =
                    Some(tr("Requesting elevated privileges via pkexec..."));
                let bridge = Arc::clone(&live.bridge);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = bridge
                        .privilege_grant()
                        .await
                        .map_err(|err| err.to_string());
                    let _ = ui_tx.send(UiEvent::PrivilegesGranted(result));
                });
            })
        },
        on_run_with_bypass: {
            Box::new(move |shell, raw_cmd| {
                if !shell.bypass_wrapper_ready {
                    shell.preferences_error = Some(
                        shell
                            .bypass_wrapper_note
                            .clone()
                            .unwrap_or_else(|| tr("v2ray-rs-run wrapper binary not found")),
                    );
                    return;
                }
                let argv = match parse_bypass_argv(&raw_cmd) {
                    Ok(args) if !args.is_empty() => args,
                    Ok(_) => {
                        shell.preferences_error = Some(tr("Enter a command to run"));
                        return;
                    }
                    Err(err) => {
                        shell.preferences_error = Some(err.to_string());
                        return;
                    }
                };
                let run_bin = bypass_wrapper_path();
                if !run_bin.is_file() {
                    shell.preferences_error = Some(tr("v2ray-rs-run wrapper binary not found"));
                    return;
                }
                match Command::new(&run_bin).args(&argv).spawn() {
                    Ok(_) => {
                        shell.preferences_error = None;
                        shell.preferences_feedback =
                            Some(format!("{}: {}", tr("Launched with bypass"), raw_cmd));
                    }
                    Err(err) => {
                        shell.preferences_error =
                            Some(format!("{}: {err}", tr("Failed to launch bypass command")));
                    }
                }
            })
        },
        on_complete_onboarding: {
            let live = Arc::clone(&live);
            Box::new(move |shell, backend| {
                if shell.discard_in_flight {
                    return;
                }
                shell.complete_onboarding(backend);
                let settings = shell.desktop.settings.clone();
                let baseline = shell.settings_baseline.clone();
                let seq = shell.desktop.begin_settings_write();
                let receipt = live.bridge.enqueue_preferences(baseline, settings);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(committed)) => Ok(committed),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::SettingsSaved { seq, result });
                });
            })
        },
        on_operator_recover: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if !shell.desktop.begin_recovery() {
                    return;
                }
                live.publish_tray(shell);
                let iface = shell.desktop.settings.tun.interface_name.clone();
                let backend = shell.desktop.settings.backend.backend_type;
                let receipt = live.bridge.recover(iface, backend);
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(state)) => Ok(state),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::OperatorRecoveryFinished(result));
                });
            })
        },
        on_download_geodata: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                if shell.downloading_geodata {
                    return;
                }
                shell.downloading_geodata = true;
                shell.status_notice = Some(tr("Downloading geodata..."));
                let receipt = live.bridge.geodata_refresh();
                let ui_tx = live.ui_tx.clone();
                live.rt.spawn(async move {
                    let result = match receipt.await {
                        Ok(Ok(status)) => Ok(status),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(writer_stopped()),
                    };
                    let _ = ui_tx.send(UiEvent::GeodataFinished(result));
                });
            })
        },
        on_clear_logs: {
            let live = Arc::clone(&live);
            Box::new(move |shell| {
                live.runner.logs().clear();
                shell.clear_logs();
            })
        },
        on_quit_app: {
            let live = Arc::clone(&live);
            Box::new(move |shell, cx| super::request_quit(&live, shell, cx))
        },
    }
}
