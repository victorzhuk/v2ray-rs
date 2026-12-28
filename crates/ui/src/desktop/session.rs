use super::*;
#[cfg(feature = "gtk-ui")]
pub(crate) fn origin_field(origin: ConnectOrigin, direct: bool) -> &'static str {
    match origin {
        ConnectOrigin::User if direct => "node",
        ConnectOrigin::User => "user",
        ConnectOrigin::AutoReconnect => "auto-reconnect",
        ConnectOrigin::Restart => "restart",
    }
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn strategy_field(strategy: AutoResolveStrategy) -> &'static str {
    match strategy {
        AutoResolveStrategy::ListOrder => "list-order",
        AutoResolveStrategy::LowestLatency => "lowest-latency",
        AutoResolveStrategy::Random => "random",
        AutoResolveStrategy::LastSuccessful => "last-successful",
    }
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn connect_line(
    origin: ConnectOrigin,
    direct: bool,
    strategy: AutoResolveStrategy,
    candidates: usize,
    profile_override: bool,
) -> String {
    format!(
        "connect origin={} strategy={} candidates={candidates} profile_override={profile_override}",
        origin_field(origin, direct),
        strategy_field(strategy),
    )
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn auto_reconnect_line(attempt: u32, max: u32) -> String {
    format!(
        "auto-reconnect scheduled attempt={attempt}/{max} delay={}s",
        AUTO_RECONNECT_DELAY.as_secs()
    )
}

pub(crate) fn auto_reconnect_exhausted_line() -> String {
    format!("auto-reconnect exhausted max={MAX_AUTO_RECONNECTS}")
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn health_failover_line(node: &str, count: u32, max: u32) -> String {
    format!("health failover node={node} count={count}/{max}")
}

/// Returns `(shows_disconnect, sensitive)`. `Starting` offers Disconnect so a
/// slow connect can be cancelled; `Stopping` has nothing left to cancel.
pub(crate) fn connect_toggle(state: &ProcessState) -> (bool, bool) {
    match state {
        ProcessState::Stopped | ProcessState::Error(_) => (false, true),
        ProcessState::Starting | ProcessState::Running => (true, true),
        ProcessState::Stopping => (true, false),
    }
}

pub(crate) fn auto_reconnect_allowed(pending_exit: bool, attempts: u32) -> bool {
    !pending_exit && attempts < MAX_AUTO_RECONNECTS
}

/// While a failed cleanup holds the old manager, neither manual connects nor
/// automatic failover may start: the host may still hold that session's
/// rules, and the retry action owns it.
pub(crate) fn cleanup_blocks_new_session(cleanup_pending: bool) -> bool {
    cleanup_pending
}

/// Retry needs the pending flag, the retained session handle, and a failure
/// a retry can actually reach; an unverified engine exit has none.
pub(crate) fn cleanup_retry_available(
    cleanup_pending: bool,
    has_handle: bool,
    recovery_required: bool,
    foreign_owner: bool,
) -> bool {
    cleanup_pending && has_handle && !recovery_required && !foreign_owner
}

/// While a failed cleanup owns the UI, its error text is the banner's
/// message: a matching `apply_state` toast would repeat it. Any other error
/// still toasts.
pub(crate) fn cleanup_error_toast_suppressed(
    cleanup_pending: bool,
    cleanup_message: Option<&str>,
    error: &str,
) -> bool {
    cleanup_pending && cleanup_message == Some(error)
}

/// Only user- and restart-initiated connects invalidate a pending
/// auto-reconnect; the timer's own connect must leave the attempt budget
/// counting toward MAX_AUTO_RECONNECTS.
pub(crate) fn cancels_auto_reconnect(origin: ConnectOrigin) -> bool {
    origin != ConnectOrigin::AutoReconnect
}

/// A lost node surfaces to the user only when the user picked it; restarts
/// and auto-reconnects fall back to the configured strategy instead.
pub(crate) fn falls_back_to_planner(origin: ConnectOrigin) -> bool {
    origin != ConnectOrigin::User
}

/// The scheduled timer fires only for the generation it was armed with and
/// only while no connection is up.
pub(crate) fn auto_reconnect_fires(message: u32, current: u32, has_handle: bool) -> bool {
    message == current && !has_handle
}

/// Log and state messages carry the generation of the connection that
/// produced them; only the app's current one is live.
pub(crate) fn is_current_generation(message: u64, current: u64) -> bool {
    message == current
}

/// One degraded-DPI notice per generation, only while that generation is the
/// live connection and its session is actually `Running`: a superseded
/// session's report, a repeated report, and a queued notice arriving during
/// teardown or after Disconnect all stay silent — the proxy no longer stays
/// up for a stopped session.
pub(crate) fn engine_degraded_notice_fires(
    seen: Option<u64>,
    message: u64,
    current: u64,
    state: &ProcessState,
) -> bool {
    is_current_generation(message, current)
        && seen != Some(message)
        && matches!(state, ProcessState::Running)
}

/// Keeps the addresses the current connection pinned, replacing whatever an
/// earlier session pinned for the same hostnames.
pub(crate) fn apply_node_pins(
    store: &mut Vec<HostOverride>,
    message_generation: u64,
    current_generation: u64,
    pins: Vec<HostOverride>,
) {
    if !is_current_generation(message_generation, current_generation) {
        return;
    }
    store.retain(|kept| !pins.iter().any(|pin| pin.domain == kept.domain));
    store.extend(pins);
}

pub(crate) fn tun_ipv6_unavailable(
    tun: &TunConfig,
    backend: BackendType,
    host_has_ipv6: bool,
) -> bool {
    tun.enabled
        && matches!(backend, BackendType::SingBox | BackendType::Xray)
        && tun.address_v6.is_some()
        && !host_has_ipv6
}

/// Only sessions picked by the configured strategy fail over for health, only
/// when another node is left to try, and only within a budget that a
/// successful probe or a user action refills.
pub(crate) fn health_failover_allowed(
    enabled: bool,
    session_target: Option<SessionTarget>,
    failover: &HealthFailover,
) -> bool {
    enabled
        && session_target.is_none()
        && failover.candidates > 1
        && failover.count < MAX_AUTO_RECONNECTS
}

pub(crate) fn exclude_candidate(
    candidates: Vec<ConnectionCandidate>,
    excluded: Option<ConnectionNodeRef>,
) -> Vec<ConnectionCandidate> {
    let Some(excluded) = excluded else {
        return candidates;
    };
    candidates
        .into_iter()
        .filter(|candidate| candidate.node_ref != excluded)
        .collect()
}

/// A direct connect starts unestablished; only the reconnect timer re-enters
/// a session that had already been established.
pub(crate) fn direct_session(node: ConnectionNodeRef, origin: ConnectOrigin) -> SessionTarget {
    SessionTarget {
        node,
        established: origin == ConnectOrigin::AutoReconnect,
    }
}

/// `Running` anchors the session: its target becomes established.
pub(crate) fn session_target_after_running(target: Option<SessionTarget>) -> Option<SessionTarget> {
    target.map(|mut session| {
        session.established = true;
        session
    })
}

/// A stop keeps the target only while a restart will follow; a session the
/// user ended drops it.
pub(crate) fn session_target_after_stop(
    target: Option<SessionTarget>,
    reconnect_pending: bool,
) -> Option<SessionTarget> {
    if reconnect_pending { target } else { None }
}

/// An unestablished direct target must surface its failure instead of
/// retrying; established and planned sessions follow the normal release
/// decision.
pub(crate) fn retry_after_error(
    target: Option<SessionTarget>,
    app_state_stopping: bool,
    reconnects_left: u32,
) -> bool {
    match target {
        Some(session) if !session.established => false,
        _ => !release_on_error(app_state_stopping, reconnects_left),
    }
}

/// Pure helper for terminal-state direct-connect bookkeeping: a terminal
/// `Stopped` or `Error` replays a pending direct target exactly once, so the
/// revalidation path decides the next state.
pub(crate) fn consume_terminal_direct_state(
    state: &ProcessState,
    pending_direct_target: &mut Option<ConnectionNodeRef>,
) -> Option<ConnectionNodeRef> {
    match state {
        ProcessState::Stopped | ProcessState::Error(_) => pending_direct_target.take(),
        _ => None,
    }
}

/// Only a backend that became ready counts as a success; `Starting` and
/// `Stopping` relays carry metadata for display alone.
pub(crate) fn records_last_success(
    state: &ProcessState,
    connection: Option<&ConnectionMetadata>,
) -> bool {
    matches!(state, ProcessState::Running) && connection.is_some()
}

/// A session that reached `Running` records which node last served traffic,
/// seeding the `LastSuccessful` auto-resolve strategy.
#[cfg(feature = "gtk-ui")]
pub(crate) fn last_success_settings(
    current: &AppSettings,
    meta: &ConnectionMetadata,
) -> AppSettings {
    let mut settings = current.clone();
    settings.last_success = Some(LastSuccessMetadata {
        node_ref: meta.node_ref,
        connected_at: meta.connected_since,
    });
    settings
}

pub(crate) fn should_announce(prev: Option<&Health>, next: &Health) -> bool {
    matches!(next, Health::Unhealthy(_)) && !matches!(prev, Some(Health::Unhealthy(_)))
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn active_nodes_available(
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
) -> bool {
    subscriptions
        .iter()
        .any(|subscription| subscription.has_enabled_nodes())
        || manual_nodes.iter().any(|node| node.enabled)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QuitPlan {
    Stop,
    AwaitStopped,
    Release,
    Exit,
}

/// A Disconnect already took the handle while the app is `Stopping`; the
/// window must outlive that stop so its teardown and marker clear finish.
/// A handle present during `Stopping` means that stop is already in flight,
/// so a quit waits for it instead of enqueueing a second stop.
pub(crate) fn quit_plan(has_handle: bool, state: &ProcessState, marker_present: bool) -> QuitPlan {
    if matches!(state, ProcessState::Stopping) {
        QuitPlan::AwaitStopped
    } else if has_handle {
        QuitPlan::Stop
    } else if marker_present {
        QuitPlan::Release
    } else {
        QuitPlan::Exit
    }
}

/// A quit waits for an in-flight TUN recovery instead of starting a second
/// helper pass; the recovery completion resumes the pending quit.
pub(crate) fn quit_plan_with_recovery(
    has_handle: bool,
    state: &ProcessState,
    marker_present: bool,
    recovery_busy: bool,
) -> QuitPlan {
    if recovery_busy {
        QuitPlan::AwaitStopped
    } else {
        quit_plan(has_handle, state, marker_present)
    }
}

/// A quit signal arriving while a stop is still pending exits at once, so a
/// wedged stop cannot make the app unkillable. UI quits keep waiting.
pub(crate) fn force_exit(pending_exit: bool, signal: bool) -> bool {
    pending_exit && signal
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn quit_line(plan: &QuitPlan) -> String {
    let plan = match plan {
        QuitPlan::Stop => "stop",
        QuitPlan::AwaitStopped => "await-stopped",
        QuitPlan::Release => "release",
        QuitPlan::Exit => "exit",
    };
    format!("quit requested plan={plan}")
}

/// The extra affordance an Error toast can carry.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ToastAction {
    GrantTun,
}

/// The Error toast grows a "Grant TUN privileges" button only when the
/// failed connection is the one whose TUN capability grant was armed.
pub(crate) fn error_toast_action(
    generation: u64,
    grant_generation: Option<u64>,
) -> Option<ToastAction> {
    (grant_generation == Some(generation)).then_some(ToastAction::GrantTun)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DisconnectPlan {
    Stop,
    Release,
    Nothing,
}

pub(crate) fn disconnect_plan(has_handle: bool, marker_present: bool) -> DisconnectPlan {
    if has_handle {
        DisconnectPlan::Stop
    } else if marker_present {
        DisconnectPlan::Release
    } else {
        DisconnectPlan::Nothing
    }
}

pub(crate) fn disconnect_plan_with_recovery(
    has_handle: bool,
    marker_present: bool,
    recovery_busy: bool,
) -> DisconnectPlan {
    if recovery_busy && !has_handle {
        DisconnectPlan::Nothing
    } else {
        disconnect_plan(has_handle, marker_present)
    }
}

pub(crate) fn stop_reason_for(
    pending_exit: bool,
    health_failover: bool,
    reconnect_pending: bool,
    direct_target: bool,
) -> StopReason {
    if pending_exit {
        StopReason::AppQuit
    } else if health_failover {
        StopReason::HealthFailover
    } else if reconnect_pending {
        StopReason::ApplyRestart
    } else if direct_target {
        StopReason::NodeSwitch
    } else {
        StopReason::UserStop
    }
}

/// An Error that arrives while the user is disconnecting, or after the
/// automatic reconnect budget is spent, gets no retry, so the kill-switch
/// routes must be released.
pub(crate) fn release_on_error(app_state_stopping: bool, reconnects_left: u32) -> bool {
    app_state_stopping || reconnects_left == 0
}

pub(crate) fn reconnect_after_stop(state: &ProcessState, reconnect_pending: bool) -> bool {
    reconnect_pending && matches!(state, ProcessState::Stopped | ProcessState::Error(_))
}

/// Whether the requested TUN session would fight the parked journal: a
/// different backend or interface cannot reuse the recorded session, so the
/// parked routes must release before that connect starts. No journal means
/// nothing is parked to conflict with.
pub(crate) fn parked_tun_conflicts(
    settings: &AppSettings,
    journal: Option<&v2ray_rs_core::persistence::TunSession>,
) -> bool {
    let Some(journal) = journal else {
        return false;
    };
    journal.backend != settings.backend.backend_type || journal.iface != settings.tun.interface_name
}

/// Whether a session launched from these settings carries TUN. Mirrors the
/// backend restriction of `tun_active_for`: only v2ray cannot do TUN.
pub(crate) fn connect_carries_tun(settings: &AppSettings) -> bool {
    settings.tun.enabled
        && settings.backend.backend_type != v2ray_rs_core::models::BackendType::V2ray
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_plan_waits_while_tun_recovery_is_busy() {
        assert_eq!(
            quit_plan_with_recovery(false, &ProcessState::Stopped, true, true),
            QuitPlan::AwaitStopped
        );
        assert_eq!(
            quit_plan_with_recovery(false, &ProcessState::Stopped, true, false),
            QuitPlan::Release
        );
    }

    #[test]
    fn disconnect_plan_waits_while_tun_recovery_is_busy() {
        assert_eq!(
            disconnect_plan_with_recovery(false, true, true),
            DisconnectPlan::Nothing
        );
        assert_eq!(
            disconnect_plan_with_recovery(true, true, true),
            DisconnectPlan::Stop
        );
        assert_eq!(
            disconnect_plan_with_recovery(false, true, false),
            DisconnectPlan::Release
        );
    }
}
