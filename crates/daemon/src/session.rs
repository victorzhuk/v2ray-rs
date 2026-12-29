use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex as StdMutex};
use std::time::Duration;

use v2ray_rs_core::config::ConfigWriter;
use v2ray_rs_core::models::{
    HostOverride, LastSuccessMetadata, ManualNode, RoutingRule, RoutingRuleSet, Subscription,
};
use v2ray_rs_core::resolve::{ConnectionCandidate, ConnectionPlanner, resolve_candidate};
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_process::StopReason;
use v2ray_rs_process::preflight::{ConnectPreflight, check_connect_prerequisites};
use v2ray_rs_process::session::{
    EventReceiver, EventSender, HealthTiming, SessionEvent, SessionLogBatch, SessionRequest,
    SessionStopError, spawn,
};
use v2ray_rs_protocol::{
    ErrorBody, Event, HealthView, LogBatch, ProcessState as WireProcessState, RecoveryKind,
    RecoveryState, SessionStatus,
};
use v2ray_rs_subscription::HttpHealthProber;

use crate::controller::Controller;

pub(crate) const MAX_AUTO_RECONNECTS: u32 = 3;
pub(crate) const AUTO_RECONNECT_DELAY: Duration = Duration::from_secs(5);
const SESSION_STOP_TIMEOUT: Duration = Duration::from_secs(15);

static NODE_PINS: LazyLock<StdMutex<HashMap<PathBuf, Vec<HostOverride>>>> =
    LazyLock::new(|| StdMutex::new(HashMap::new()));

fn pins_key(controller: &Controller) -> PathBuf {
    controller.paths.config_dir().to_path_buf()
}

fn last_good_pins(controller: &Controller) -> Vec<HostOverride> {
    NODE_PINS
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(&pins_key(controller))
        .cloned()
        .unwrap_or_default()
}

fn store_node_pins(controller: &Controller, pins: Vec<HostOverride>) {
    let mut map = NODE_PINS.lock().unwrap_or_else(|err| err.into_inner());
    let kept = map.entry(pins_key(controller)).or_default();
    kept.retain(|existing| !pins.iter().any(|pin| pin.domain == existing.domain));
    kept.extend(pins);
}

pub(crate) fn ensure_ready(controller: &Controller) -> Result<(), ErrorBody> {
    if controller.shutdown.borrow().is_some() {
        return Err(ErrorBody::validation_failed("daemon is shutting down"));
    }
    let recovery = controller.recovery_state();
    if !matches!(recovery, RecoveryState::Clean) {
        return Err(ErrorBody::recovery_pending(&recovery));
    }
    Ok(())
}

fn is_terminal(state: &WireProcessState) -> bool {
    matches!(
        state,
        WireProcessState::Stopped | WireProcessState::Error { .. }
    )
}

fn next_reconnect_attempt(
    attempts: u32,
    stop_requested: bool,
    shutting_down: bool,
    recovery: &RecoveryState,
) -> Option<u32> {
    if stop_requested || shutting_down || !matches!(recovery, RecoveryState::Clean) {
        return None;
    }
    (attempts < MAX_AUTO_RECONNECTS).then_some(attempts + 1)
}

struct PreparedSession {
    binary_path: PathBuf,
    candidates: Vec<ConnectionCandidate>,
    settings: v2ray_rs_core::models::AppSettings,
    routing: RoutingRuleSet,
    enabled_rules: Vec<RoutingRule>,
    subscriptions: Vec<Subscription>,
    manual_nodes: Vec<ManualNode>,
    host_has_ipv6: bool,
}

fn unix_timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn prepare_session(
    controller: &Controller,
    target: Option<v2ray_rs_core::models::ConnectionNodeRef>,
) -> Result<PreparedSession, ErrorBody> {
    let (_, snapshot) = controller.store.revisioned();
    let settings = snapshot
        .settings()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let rules = snapshot
        .routing_rules()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let subscriptions = snapshot
        .subscriptions()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let manual_nodes = snapshot
        .manual_nodes()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;
    let latency = snapshot
        .latency()
        .map_err(|err| ErrorBody::internal(err.to_string()))?;

    let candidates = match target {
        Some(node_ref) => {
            let candidate = resolve_candidate(node_ref, &subscriptions, &manual_nodes, &latency)
                .ok_or_else(|| {
                    ErrorBody::validation_failed("selected node is unavailable or disabled")
                })?;
            vec![candidate]
        }
        None => {
            let planner = ConnectionPlanner::new(
                settings.auto_resolve_strategy,
                settings.last_success.clone(),
                (*latency).clone(),
            )
            .with_real_delay_for_lowest_latency(settings.real_delay.use_for_lowest_latency);
            let planned = planner.plan(&subscriptions, &manual_nodes);
            if planned.is_empty() {
                return Err(ErrorBody::validation_failed(
                    "no enabled proxy nodes available to connect",
                ));
            }
            planned
        }
    };

    let host_has_ipv6 = v2ray_rs_process::host_has_ipv6();
    let binary_path = check_connect_prerequisites(&ConnectPreflight {
        settings: &settings,
        rules: &rules,
        subscriptions: &subscriptions,
        candidates: &candidates,
        host_has_ipv6,
        paths: &controller.paths,
    })
    .map_err(super::map_preflight_failure)?;
    let enabled_rules = rules.enabled_rules().cloned().collect();

    Ok(PreparedSession {
        binary_path,
        candidates,
        settings: (*settings).clone(),
        routing: (*rules).clone(),
        enabled_rules,
        subscriptions: (*subscriptions).clone(),
        manual_nodes: (*manual_nodes).clone(),
        host_has_ipv6,
    })
}

async fn spawn_prepared(
    controller: &Controller,
    prepared: PreparedSession,
    target: Option<v2ray_rs_core::models::ConnectionNodeRef>,
    reset_attempts: bool,
) -> Result<SessionStatus, ErrorBody> {
    ensure_ready(controller)?;
    let pins = last_good_pins(controller);
    let writer = ConfigWriter::new(&prepared.settings, &controller.paths);
    let (sender, receiver) = EventSender::channel();
    let launched_snapshot = RuntimeConfigSnapshot {
        backend_type: prepared.settings.backend.backend_type,
        binary_path: prepared.settings.backend.binary_path.clone(),
        config_output_dir: prepared.settings.backend.config_output_dir.clone(),
        socks_port: prepared.settings.socks_port,
        http_port: prepared.settings.http_port,
        listen_address: prepared.settings.listen_address.clone(),
        dns: prepared.settings.dns.clone(),
        routing: prepared.routing.clone(),
        manual_nodes: prepared.manual_nodes.clone(),
        subscriptions: prepared.subscriptions.clone(),
        auto_resolve_strategy: prepared.settings.auto_resolve_strategy,
        use_real_delay_for_lowest_latency: prepared.settings.real_delay.use_for_lowest_latency,
        tun: prepared.settings.tun.clone(),
        antidpi: prepared.settings.antidpi.clone(),
        idle_timeout_secs: prepared.settings.idle_timeout_secs,
        ws_heartbeat_secs: prepared.settings.ws_heartbeat_secs,
        tcp_keepalive_secs: prepared.settings.tcp_keepalive_secs,
        logging: prepared.settings.logging,
        timestamp: unix_timestamp(),
    };

    let (generation, status) = {
        let mut slot = controller.session.lock().await;
        let generation = slot.generation.wrapping_add(1);
        let lifecycle = slot.lifecycle.clone();
        let request = SessionRequest {
            binary_path: prepared.binary_path,
            candidates: prepared.candidates,
            writer,
            paths: controller.paths.clone(),
            pid_path: controller.paths.pid_file_path(),
            geodata_dir: controller.paths.geodata_dir(),
            settings: prepared.settings,
            enabled_rules: prepared.enabled_rules,
            subscriptions: prepared.subscriptions,
            manual_nodes: prepared.manual_nodes,
            lifecycle,
            generation,
            host_has_ipv6: prepared.host_has_ipv6,
            health_timing: HealthTiming::default(),
            health_prober: Some(std::sync::Arc::new(HttpHealthProber::new())),
            last_good_pins: pins,
        };
        slot.generation = generation;
        slot.status = SessionStatus {
            generation,
            state: WireProcessState::Starting,
            metadata: None,
            health: None,
            launched: None,
        };
        slot.launched_snapshot = Some(launched_snapshot);
        slot.stop_requested = false;
        if reset_attempts {
            slot.reconnect_attempts = 0;
        }
        slot.last_target = target;
        let handle = spawn(request, sender);
        slot.handle = Some(handle);
        let status = slot.status.clone();
        controller.publish_event(Event::SessionState {
            generation,
            state: WireProcessState::Starting,
            metadata: None,
        });
        controller.notify_session_changed();
        (generation, status)
    };

    spawn_event_pump(controller.clone(), generation, receiver);
    Ok(status)
}

async fn stop_active_generation(
    controller: &Controller,
    reason: StopReason,
) -> Result<bool, ErrorBody> {
    let stopped_generation = {
        let mut slot = controller.session.lock().await;
        let active = slot.handle.is_some() || !is_terminal(&slot.status.state);
        if !active {
            return Ok(false);
        }
        let generation = slot.generation;
        slot.stop_requested = true;
        slot.reconnect_attempts = 0;
        let handle = slot.handle.as_ref().ok_or_else(|| {
            ErrorBody::internal(format!(
                "active session generation {generation} has no handle"
            ))
        })?;
        match handle.stop(reason) {
            Ok(()) | Err(SessionStopError::SessionGone) => {}
        }
        if slot.status.generation == generation {
            slot.status.state = WireProcessState::Stopping;
            slot.status.metadata = None;
        }
        controller.publish_event(Event::SessionState {
            generation,
            state: WireProcessState::Stopping,
            metadata: None,
        });
        controller.notify_session_changed();
        generation
    };

    wait_for_terminal(controller, stopped_generation).await?;
    Ok(true)
}

async fn wait_for_terminal(controller: &Controller, generation: u64) -> Result<(), ErrorBody> {
    let mut updates = controller.session_updates.subscribe();
    let deadline = tokio::time::Instant::now() + SESSION_STOP_TIMEOUT;
    loop {
        {
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return Err(ErrorBody::internal(format!(
                    "session generation changed from {generation} to {} while stopping",
                    slot.generation
                )));
            }
            if slot.status.generation == generation {
                match &slot.status.state {
                    WireProcessState::Stopped => return Ok(()),
                    WireProcessState::Error { message } => {
                        return Err(ErrorBody::internal(format!(
                            "session generation {generation} teardown failed: {message}"
                        )));
                    }
                    _ => {}
                }
            }
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(ErrorBody::internal(format!(
                "session generation {generation} did not stop within {}s",
                SESSION_STOP_TIMEOUT.as_secs()
            )));
        }
        match tokio::time::timeout(remaining, updates.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                return Err(ErrorBody::internal(format!(
                    "session generation {generation} update channel closed while stopping"
                )));
            }
            Err(_) => {
                return Err(ErrorBody::internal(format!(
                    "session generation {generation} did not stop within {}s",
                    SESSION_STOP_TIMEOUT.as_secs()
                )));
            }
        }
    }
}

pub(crate) async fn connect(
    controller: &Controller,
    target: Option<v2ray_rs_core::models::ConnectionNodeRef>,
) -> Result<SessionStatus, ErrorBody> {
    ensure_ready(controller)?;
    let _guard = controller.lock_mutations().await;
    ensure_ready(controller)?;
    let prepared = prepare_session(controller, target)?;
    let stop_reason = if target.is_some() {
        StopReason::NodeSwitch
    } else {
        StopReason::ApplyRestart
    };
    let _ = stop_active_generation(controller, stop_reason).await?;
    spawn_prepared(controller, prepared, target, true).await
}

pub(crate) async fn disconnect(controller: &Controller) -> Result<SessionStatus, ErrorBody> {
    let _guard = controller.lock_mutations().await;
    let result = stop_active_generation(controller, StopReason::UserStop).await;
    let status = {
        let mut slot = controller.session.lock().await;
        slot.stop_requested = true;
        slot.reconnect_attempts = 0;
        slot.last_target = None;
        slot.status.clone()
    };
    result?;
    controller.notify_session_changed();
    Ok(status)
}

pub(crate) async fn restart_if_active_locked(
    controller: &Controller,
) -> Result<SessionStatus, ErrorBody> {
    let active = {
        let slot = controller.session.lock().await;
        slot.handle.is_some() || !is_terminal(&slot.status.state)
    };
    if !active {
        return Ok(controller.session_status().await);
    }
    let target = {
        let slot = controller.session.lock().await;
        slot.last_target
    };
    let stopped = stop_active_generation(controller, StopReason::ApplyRestart).await?;
    if !stopped {
        return Ok(controller.session_status().await);
    }
    let target = {
        let slot = controller.session.lock().await;
        slot.last_target.or(target)
    };
    let prepared = prepare_session(controller, target)?;
    spawn_prepared(controller, prepared, target, true).await
}

fn schedule_reconnect(controller: Controller, generation: u64, attempt: u32) {
    tokio::spawn(async move {
        tokio::time::sleep(AUTO_RECONNECT_DELAY).await;
        let _guard = controller.lock_mutations().await;
        if ensure_ready(&controller).is_err() {
            return;
        }
        let target = {
            let slot = controller.session.lock().await;
            if slot.generation != generation
                || slot.stop_requested
                || slot.reconnect_attempts != attempt
            {
                return;
            }
            if slot.handle.is_some() || !is_terminal(&slot.status.state) {
                return;
            }
            slot.last_target
        };
        match prepare_session(&controller, target) {
            Ok(prepared) => {
                if let Err(err) = spawn_prepared(&controller, prepared, target, false).await {
                    log::warn!("auto-reconnect attempt {attempt} failed: {err}");
                }
            }
            Err(err) => {
                log::warn!("auto-reconnect attempt {attempt} unavailable: {err}");
                reschedule_failed_reconnect(&controller, generation, attempt).await;
            }
        }
    });
}

async fn reschedule_failed_reconnect(controller: &Controller, generation: u64, attempt: u32) {
    let next = {
        let mut slot = controller.session.lock().await;
        if slot.generation != generation
            || slot.stop_requested
            || slot.reconnect_attempts != attempt
        {
            return;
        }
        if slot.handle.is_some() || !is_terminal(&slot.status.state) {
            return;
        }
        let next = next_reconnect_attempt(
            slot.reconnect_attempts,
            slot.stop_requested,
            controller.shutdown.borrow().is_some(),
            &controller.recovery_state(),
        );
        if let Some(attempt) = next {
            slot.reconnect_attempts = attempt;
        }
        next
    };
    if let Some(attempt) = next {
        schedule_reconnect(controller.clone(), generation, attempt);
    }
}

fn spawn_event_pump(controller: Controller, generation: u64, receiver: EventReceiver) {
    tokio::spawn(async move {
        let EventReceiver {
            mut control,
            mut logs,
        } = receiver;
        let mut logs_open = true;
        loop {
            tokio::select! {
                biased;
                event = control.recv() => match event {
                    Some(event) => {
                        handle_session_event(&controller, generation, event).await;
                    }
                    None => {
                        while let Ok(batch) = logs.try_recv() {
                            forward_log(&controller, generation, batch).await;
                        }
                        break;
                    }
                },
                batch = logs.recv(), if logs_open => match batch {
                    Some(batch) => forward_log(&controller, generation, batch).await,
                    None => logs_open = false,
                },
            }
        }
    });
}

async fn forward_log(controller: &Controller, generation: u64, batch: SessionLogBatch) {
    if batch.generation != generation {
        return;
    }
    {
        let slot = controller.session.lock().await;
        if slot.generation == generation {
            controller.publish_logs(LogBatch::new(batch.generation, batch.lines, 0));
        }
    }
}

fn update_last_success(
    controller: Controller,
    generation: u64,
    metadata: v2ray_rs_core::models::ConnectionMetadata,
) {
    tokio::spawn(async move {
        let _guard = controller.lock_mutations().await;
        if controller.shutdown.borrow().is_some() {
            return;
        }
        {
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
        }
        let store = controller.store.clone();
        let last = LastSuccessMetadata {
            node_ref: metadata.node_ref,
            connected_at: metadata.connected_since,
        };
        let result = store
            .enqueue_update_settings(move |settings| {
                settings.last_success = Some(last);
            })
            .await;
        match result {
            Ok(Ok(_)) => {
                let revision = store.revisioned().0;
                controller.after_commit(revision);
            }
            Ok(Err(err)) => log::warn!("failed to persist last successful node: {err}"),
            Err(err) => log::warn!("failed to persist last successful node: {err}"),
        }
    });
}

async fn handle_session_event(controller: &Controller, generation: u64, event: SessionEvent) {
    match event {
        SessionEvent::State(g, state, metadata) => {
            if g != generation {
                return;
            }
            let mut reconnect = None;
            let protocol_state = WireProcessState::from(state.clone());
            let is_terminal = matches!(
                state,
                v2ray_rs_process::ProcessState::Stopped | v2ray_rs_process::ProcessState::Error(_)
            );
            let running = matches!(state, v2ray_rs_process::ProcessState::Running);
            {
                let mut slot = controller.session.lock().await;
                if slot.generation != generation {
                    return;
                }
                slot.status.generation = generation;
                slot.status.state = protocol_state.clone();
                if metadata.is_some() {
                    slot.status.metadata = metadata.clone();
                } else if is_terminal {
                    slot.status.metadata = None;
                }
                if is_terminal {
                    slot.status.health = None;
                    slot.handle = None;
                    slot.launched_snapshot = None;
                }
                if running {
                    slot.reconnect_attempts = 0;
                }
                if matches!(state, v2ray_rs_process::ProcessState::Error(_)) {
                    let attempts = next_reconnect_attempt(
                        slot.reconnect_attempts,
                        slot.stop_requested,
                        controller.shutdown.borrow().is_some(),
                        &controller.recovery_state(),
                    );
                    if let Some(attempt) = attempts {
                        slot.reconnect_attempts = attempt;
                        reconnect = Some(attempt);
                    }
                }
                controller.publish_event(Event::SessionState {
                    generation,
                    state: protocol_state,
                    metadata: metadata.clone(),
                });
                controller.notify_session_changed();
            }
            if running && let Some(meta) = metadata {
                update_last_success(controller.clone(), generation, meta);
            }
            if let Some(attempt) = reconnect {
                schedule_reconnect(controller.clone(), generation, attempt);
            }
        }
        SessionEvent::Toast(message) => {
            let slot = controller.session.lock().await;
            if slot.generation == generation {
                controller.publish_event(Event::Advisory {
                    message,
                    subscription_id: None,
                });
            }
        }
        SessionEvent::Health(g, health) => {
            if g != generation {
                return;
            }
            let (healthy, detail) = match health {
                v2ray_rs_process::session::Health::Healthy => (true, None),
                v2ray_rs_process::session::Health::Unhealthy(reason) => (false, Some(reason)),
            };
            let mut slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            slot.status.health = Some(HealthView {
                healthy,
                detail: detail.clone(),
            });
            controller.publish_event(Event::Health {
                generation,
                healthy,
                detail,
            });
        }
        SessionEvent::DnsHealth(g, failing) => {
            if g != generation {
                return;
            }
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            controller.publish_event(Event::DnsHealth {
                generation,
                ok: !failing,
            });
        }
        SessionEvent::TunGrantRequired(g) => {
            if g != generation {
                return;
            }
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            controller.publish_event(Event::TunGrantRequired { generation });
        }
        SessionEvent::CleanupPending(g, detail) => {
            if g != generation {
                return;
            }
            let mut slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            slot.status.generation = generation;
            slot.status.state = WireProcessState::Error {
                message: detail.clone(),
            };
            slot.status.health = None;
            slot.launched_snapshot = None;
            controller.publish_event(Event::CleanupPending { generation, detail });
            controller.notify_session_changed();
        }
        SessionEvent::CleanupRecoveryRequired(g, detail) => {
            if g != generation {
                return;
            }
            let mut slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            slot.status.generation = generation;
            slot.status.state = WireProcessState::Error {
                message: detail.clone(),
            };
            slot.status.health = None;
            slot.launched_snapshot = None;
            controller.publish_event(Event::CleanupRecoveryRequired {
                generation,
                detail: detail.clone(),
            });
            controller.set_recovery(RecoveryState::Pending {
                kind: RecoveryKind::AntiDpi,
                detail,
                operator_action: "v2ray-rs-antidpi remove-rules --sweep".to_string(),
            });
            controller.notify_session_changed();
        }
        SessionEvent::EngineDegraded {
            generation: g,
            detail,
        } => {
            if g != generation {
                return;
            }
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            controller.publish_event(Event::EngineDegraded { generation, detail });
        }
        SessionEvent::NodePins(g, pins) => {
            if g != generation {
                return;
            }
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return;
            }
            store_node_pins(controller, pins.clone());
            controller.publish_event(Event::NodePins { generation, pins });
        }
        SessionEvent::OfferSubscriptionRefresh {
            subscription_id,
            message,
        } => {
            let slot = controller.session.lock().await;
            if slot.generation == generation {
                controller.publish_event(Event::Advisory {
                    message,
                    subscription_id: Some(subscription_id.to_string()),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean() -> RecoveryState {
        RecoveryState::Clean
    }

    #[test]
    fn reconnect_budget_runs_three_attempts_and_resets_on_running() {
        assert_eq!(AUTO_RECONNECT_DELAY, Duration::from_secs(5));
        assert_eq!(next_reconnect_attempt(0, false, false, &clean()), Some(1));
        assert_eq!(next_reconnect_attempt(1, false, false, &clean()), Some(2));
        assert_eq!(next_reconnect_attempt(2, false, false, &clean()), Some(3));
        assert_eq!(next_reconnect_attempt(3, false, false, &clean()), None);
        assert_eq!(next_reconnect_attempt(0, false, false, &clean()), Some(1));
    }

    #[test]
    fn reconnect_is_cancelled_by_requested_stop_shutdown_or_recovery() {
        assert_eq!(next_reconnect_attempt(0, true, false, &clean()), None);
        assert_eq!(next_reconnect_attempt(0, false, true, &clean()), None);
        let pending = RecoveryState::Pending {
            kind: RecoveryKind::Tun,
            detail: "pending".into(),
            operator_action: "recover".into(),
        };
        assert_eq!(next_reconnect_attempt(0, false, false, &pending), None);
    }
}
