use super::*;
use std::time::Duration;
use v2ray_rs_core::resolve::{ConnectionPlanner, LatencySnapshot, resolve_candidate};

pub(crate) enum ToggleEffect {
    Connect,
    Disconnect,
}

pub(crate) enum StopEffect {
    Stop(StopReason),
    Release,
    Idle,
}

pub(crate) enum ConnectPreparation {
    Start(Vec<ConnectionCandidate>),
    SwitchNode,
    NoEnabledNodes,
    UnavailableNode,
    UsePlanner,
}

pub(crate) struct ReconnectTimer {
    pub(crate) generation: u32,
    pub(crate) delay: Duration,
    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) attempt: u32,
}

pub(crate) enum SessionFollowUp {
    Connect(DeferredConnect),
    Retry(ReconnectTimer),
    ReleaseParkedTun,
}

#[derive(Default)]
pub(crate) struct SessionContinuation {
    pub(crate) regenerate: bool,
    pub(crate) follow_up: Option<SessionFollowUp>,
}

impl DeferredConnect {
    pub(crate) fn origin(&self) -> ConnectOrigin {
        match *self {
            Self::Plan(origin) | Self::Node(_, origin) => origin,
        }
    }

    pub(crate) fn for_session(target: Option<SessionTarget>, origin: ConnectOrigin) -> Self {
        match target {
            Some(target) => Self::Node(target.node, origin),
            None => Self::Plan(origin),
        }
    }
}

impl Desktop {
    pub(crate) fn can_restart(&self) -> bool {
        !self.pending_exit
            && !self.exit_issued
            && !self.cleanup_pending
            && self.persistence_flush.is_none()
            && self.settings_flush_wait.is_none()
            && matches!(
                self.process_state,
                ProcessState::Starting | ProcessState::Running
            )
    }

    pub(crate) fn may_stop_from_tray(&self) -> bool {
        self.can_restart()
            && !self.reconnect_pending
            && !self.health_failover.reconnect_pending
            && self.pending_direct_target.is_none()
            && self.deferred_connect.is_none()
    }

    pub(crate) fn toggle_effect(&self) -> Option<ToggleEffect> {
        if self.pending_exit || self.exit_issued {
            None
        } else if connect_toggle(&self.process_state).0 {
            Some(ToggleEffect::Disconnect)
        } else if !cleanup_blocks_new_session(self.cleanup_pending) && !self.tun_recovery_busy() {
            Some(ToggleEffect::Connect)
        } else {
            None
        }
    }

    pub(crate) fn admit_connect(&mut self, request: &DeferredConnect, has_handle: bool) -> bool {
        if self.pending_exit
            || self.exit_issued
            || cleanup_blocks_new_session(self.cleanup_pending)
            || self.startup_recovery_pending
            || self.foreign_tun_owner.is_some()
        {
            return false;
        }
        if self.process_state == ProcessState::Stopping {
            self.pending_direct_target = None;
            self.deferred_connect = Some(request.clone());
            return false;
        }
        if has_handle && matches!(request, DeferredConnect::Plan(_)) {
            return false;
        }
        if self.tun_release_in_flight || self.tun_operator_in_flight {
            if cancels_auto_reconnect(request.origin()) {
                self.cancel_auto_reconnect();
            }
            self.deferred_connect = Some(request.clone());
            return false;
        }
        true
    }

    pub(crate) fn defer_for_parked_tun(
        &mut self,
        request: &DeferredConnect,
        journal: Option<&v2ray_rs_core::persistence::TunSession>,
    ) -> bool {
        if connect_carries_tun(&self.settings) && !parked_tun_conflicts(&self.settings, journal) {
            return false;
        }
        if matches!(request, DeferredConnect::Plan(origin) if cancels_auto_reconnect(*origin)) {
            self.cancel_auto_reconnect();
        }
        self.deferred_connect = Some(request.clone());
        true
    }

    pub(crate) fn prepare_connect(
        &mut self,
        request: &DeferredConnect,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
        latency: LatencySnapshot,
        has_handle: bool,
    ) -> ConnectPreparation {
        let reset_reconnect = cancels_auto_reconnect(request.origin());
        match *request {
            DeferredConnect::Plan(_) => {
                if reset_reconnect {
                    self.health_failover.cancel();
                }
                let planner = ConnectionPlanner::new(
                    self.settings.auto_resolve_strategy,
                    self.settings.last_success.clone(),
                    latency,
                )
                .with_real_delay_for_lowest_latency(
                    self.settings.real_delay.use_for_lowest_latency,
                );
                let planned = planner.plan(subscriptions, manual_nodes);
                self.health_failover.candidates = planned.len();
                let candidates = exclude_candidate(planned, self.health_failover.excluded.take());
                if candidates.is_empty() {
                    return ConnectPreparation::NoEnabledNodes;
                }
                if reset_reconnect {
                    self.cancel_auto_reconnect();
                }
                ConnectPreparation::Start(candidates)
            }
            DeferredConnect::Node(target, origin) => {
                let Some(candidate) =
                    resolve_candidate(target, subscriptions, manual_nodes, &latency)
                else {
                    if falls_back_to_planner(origin) {
                        self.session_target = None;
                        return ConnectPreparation::UsePlanner;
                    }
                    return ConnectPreparation::UnavailableNode;
                };
                if reset_reconnect {
                    self.health_failover.cancel();
                    self.cancel_auto_reconnect();
                }
                self.reconnect_pending = false;
                if has_handle {
                    self.pending_direct_target = Some(target);
                    return ConnectPreparation::SwitchNode;
                }
                ConnectPreparation::Start(vec![candidate])
            }
        }
    }

    pub(crate) fn connection_start_result(&mut self, request: DeferredConnect, started: bool) {
        self.session_target = match request {
            DeferredConnect::Node(node, origin) if started => Some(direct_session(node, origin)),
            _ => None,
        };
    }

    pub(crate) fn stop_requested(&mut self) -> bool {
        if self.pending_exit || self.cleanup_pending || self.quit_stop_in_flight || self.exit_issued
        {
            return false;
        }
        self.health_failover.cancel();
        if self.process_state == ProcessState::Stopping {
            self.pending_direct_target = None;
            self.deferred_connect = None;
            return false;
        }
        true
    }

    pub(crate) fn stop_effect(&mut self, has_handle: bool, marker_present: bool) -> StopEffect {
        let retry = self.reconnect_pending;
        self.deferred_connect = None;
        self.session_target = session_target_after_stop(self.session_target, retry);
        self.restart_required = false;
        self.cancel_auto_reconnect();
        let plan =
            disconnect_plan_with_recovery(has_handle, marker_present, self.tun_recovery_busy());
        if matches!(plan, DisconnectPlan::Stop) {
            return StopEffect::Stop(stop_reason_for(
                self.pending_exit,
                self.health_failover.reconnect_pending,
                retry,
                self.pending_direct_target.is_some(),
            ));
        }
        self.reconnect_pending = false;
        self.health_failover.reconnect_pending = false;
        if matches!(plan, DisconnectPlan::Release) {
            StopEffect::Release
        } else {
            StopEffect::Idle
        }
    }

    pub(crate) fn clear_restart_flow(&mut self) {
        self.runtime_snapshot = None;
        self.restart_required = false;
    }

    pub(crate) fn cancel_auto_reconnect(&mut self) {
        self.auto_reconnect_attempts = 0;
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
    }

    fn schedule_reconnect(&mut self) -> Option<ReconnectTimer> {
        if !auto_reconnect_allowed(self.pending_exit, self.auto_reconnect_attempts) {
            log::info!("{}", auto_reconnect_exhausted_line());
            return None;
        }
        self.auto_reconnect_attempts += 1;
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
        Some(ReconnectTimer {
            generation: self.reconnect_generation,
            delay: AUTO_RECONNECT_DELAY,
            #[cfg(any(test, feature = "gtk-ui"))]
            attempt: self.auto_reconnect_attempts,
        })
    }

    pub(crate) fn reconnect_timer_fired(
        &mut self,
        generation: u32,
        has_handle: bool,
    ) -> Option<DeferredConnect> {
        if !auto_reconnect_fires(generation, self.reconnect_generation, has_handle) {
            return None;
        }
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
        if self.pending_exit || self.exit_issued || cleanup_blocks_new_session(self.cleanup_pending)
        {
            return None;
        }
        Some(DeferredConnect::for_session(
            self.session_target,
            ConnectOrigin::AutoReconnect,
        ))
    }

    pub(crate) fn session_continuation(
        &mut self,
        state: &ProcessState,
        was_stopping: bool,
    ) -> SessionContinuation {
        let mut next = SessionContinuation::default();
        let terminal = matches!(state, ProcessState::Stopped | ProcessState::Error(_));
        if terminal && (self.pending_exit || self.exit_issued || self.cleanup_pending) {
            return next;
        }
        if let Some(target) = consume_terminal_direct_state(state, &mut self.pending_direct_target)
        {
            self.reconnect_pending = false;
            self.cancel_auto_reconnect();
            next.follow_up = Some(SessionFollowUp::Connect(DeferredConnect::Node(
                target,
                ConnectOrigin::User,
            )));
            return next;
        }
        if terminal && let Some(deferred) = self.deferred_connect.take() {
            self.reconnect_pending = false;
            next.follow_up = Some(SessionFollowUp::Connect(deferred));
            return next;
        }
        next.regenerate = terminal && !self.reconnect_pending;
        next.follow_up = if terminal && self.health_failover.reconnect_pending {
            self.health_failover.reconnect_pending = false;
            Some(SessionFollowUp::Connect(DeferredConnect::Plan(
                ConnectOrigin::AutoReconnect,
            )))
        } else if reconnect_after_stop(state, self.reconnect_pending) {
            self.reconnect_pending = false;
            Some(SessionFollowUp::Connect(DeferredConnect::for_session(
                self.session_target,
                ConnectOrigin::Restart,
            )))
        } else {
            match state {
                ProcessState::Running => {
                    self.cancel_auto_reconnect();
                    self.session_target = session_target_after_running(self.session_target);
                    None
                }
                ProcessState::Error(_) => {
                    let left = MAX_AUTO_RECONNECTS.saturating_sub(self.auto_reconnect_attempts);
                    let retry = retry_after_error(self.session_target, was_stopping, left)
                        .then(|| self.schedule_reconnect())
                        .flatten();
                    match retry {
                        Some(timer) => Some(SessionFollowUp::Retry(timer)),
                        None => {
                            self.session_target = None;
                            Some(SessionFollowUp::ReleaseParkedTun)
                        }
                    }
                }
                ProcessState::Stopped => {
                    self.session_target =
                        session_target_after_stop(self.session_target, self.reconnect_pending);
                    None
                }
                _ => None,
            }
        };
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::{ProxyNode, TransportSettings, VlessConfig};

    fn manual_target() -> (ManualNode, ConnectionNodeRef) {
        let manual = ManualNode::with_id(
            uuid::Uuid::nil(),
            ProxyNode::Vless(VlessConfig {
                address: "example.com".into(),
                port: 443,
                uuid: uuid::Uuid::nil().to_string(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: Some("Test".into()),
            }),
            true,
        );
        let target = ConnectionNodeRef::Manual { node_id: manual.id };
        (manual, target)
    }

    #[test]
    fn invalid_direct_target_leaves_the_active_session_untouched() {
        let mut desktop = Desktop::new(AppSettings::default());
        let (mut manual, target) = manual_target();
        manual.enabled = false;
        desktop.process_state = ProcessState::Running;
        desktop.reconnect_pending = true;
        desktop.auto_reconnect_attempts = 2;
        let request = DeferredConnect::Node(target, ConnectOrigin::User);

        assert!(desktop.admit_connect(&request, true));
        assert!(matches!(
            desktop.prepare_connect(&request, &[], &[manual], LatencySnapshot::default(), true),
            ConnectPreparation::UnavailableNode
        ));
        assert!(desktop.pending_direct_target.is_none());
        assert!(desktop.reconnect_pending);
        assert_eq!(desktop.auto_reconnect_attempts, 2);
        assert_eq!(desktop.process_state, ProcessState::Running);
    }

    #[test]
    fn direct_target_replaces_a_starting_session_after_teardown() {
        let mut desktop = Desktop::new(AppSettings::default());
        let (manual, target) = manual_target();
        desktop.process_state = ProcessState::Starting;
        let request = DeferredConnect::Node(target, ConnectOrigin::User);

        assert!(matches!(
            desktop.toggle_effect(),
            Some(ToggleEffect::Disconnect)
        ));
        assert!(desktop.admit_connect(&request, true));
        assert!(matches!(
            desktop.prepare_connect(
                &request,
                &[],
                std::slice::from_ref(&manual),
                LatencySnapshot::default(),
                true
            ),
            ConnectPreparation::SwitchNode
        ));
        assert!(desktop.stop_requested());
        assert!(matches!(
            desktop.stop_effect(true, false),
            StopEffect::Stop(StopReason::NodeSwitch)
        ));
        desktop.process_state = ProcessState::Stopping;
        let next = desktop.session_continuation(&ProcessState::Stopped, true);
        assert!(matches!(
            next.follow_up,
            Some(SessionFollowUp::Connect(DeferredConnect::Node(node, ConnectOrigin::User)))
                if node == target
        ));
        assert!(desktop.pending_direct_target.is_none());
        assert!(
            desktop
                .session_continuation(&ProcessState::Stopped, true)
                .follow_up
                .is_none()
        );
    }

    #[test]
    fn disconnect_during_start_cancels_the_session_without_restarting_it() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.process_state = ProcessState::Starting;
        assert!(desktop.stop_requested());
        assert!(matches!(
            desktop.stop_effect(true, false),
            StopEffect::Stop(StopReason::UserStop)
        ));
        desktop.process_state = ProcessState::Stopping;
        assert!(!desktop.stop_requested());
        let next = desktop.session_continuation(&ProcessState::Stopped, true);
        assert!(next.follow_up.is_none());
    }

    #[derive(Default)]
    struct TimerFixture {
        now: Duration,
        scheduled: Option<(Duration, u32)>,
    }

    impl TimerFixture {
        fn start(&mut self, timer: ReconnectTimer) {
            self.scheduled = Some((self.now + timer.delay, timer.generation));
        }

        fn advance(&mut self, elapsed: Duration, desktop: &mut Desktop) -> Option<DeferredConnect> {
            self.now += elapsed;
            let (due, generation) = self.scheduled?;
            if self.now < due {
                return None;
            }
            self.scheduled = None;
            desktop.reconnect_timer_fired(generation, false)
        }
    }

    #[test]
    fn reconnect_timer_fires_at_five_seconds_and_stops_after_three_attempts() {
        let mut desktop = Desktop::new(AppSettings::default());
        let mut clock = TimerFixture::default();
        let error = ProcessState::Error("backend stopped".into());
        let mut prior = None;
        for attempt in 1..=3 {
            let next = desktop.session_continuation(&error, false);
            let Some(SessionFollowUp::Retry(timer)) = next.follow_up else {
                panic!("expected retry {attempt}");
            };
            assert_eq!(timer.attempt, attempt);
            if let Some(old) = prior {
                assert!(desktop.reconnect_timer_fired(old, false).is_none());
            }
            prior = Some(timer.generation);
            clock.start(timer);
            assert!(
                clock
                    .advance(Duration::from_secs(4), &mut desktop)
                    .is_none()
            );
            assert!(matches!(
                clock.advance(Duration::from_secs(1), &mut desktop),
                Some(DeferredConnect::Plan(ConnectOrigin::AutoReconnect))
            ));
        }
        assert!(matches!(
            desktop.session_continuation(&error, false).follow_up,
            Some(SessionFollowUp::ReleaseParkedTun)
        ));
        assert_eq!(desktop.auto_reconnect_attempts, 3);
    }

    #[test]
    fn quit_and_cleanup_block_reconnect_and_direct_connect() {
        for quitting in [false, true] {
            let mut desktop = Desktop::new(AppSettings::default());
            let error = ProcessState::Error("cleanup failed".into());
            let Some(SessionFollowUp::Retry(timer)) =
                desktop.session_continuation(&error, false).follow_up
            else {
                panic!("expected retry");
            };
            let (_, target) = manual_target();
            desktop.pending_direct_target = Some(target);
            desktop.reconnect_pending = true;
            desktop.pending_exit = quitting;
            desktop.cleanup_pending = !quitting;

            assert!(
                desktop
                    .reconnect_timer_fired(timer.generation, false)
                    .is_none()
            );
            assert!(
                desktop
                    .session_continuation(&error, false)
                    .follow_up
                    .is_none()
            );
            assert!(
                !desktop.admit_connect(&DeferredConnect::Node(target, ConnectOrigin::User), false)
            );
            assert!(!desktop.admit_connect(&DeferredConnect::Plan(ConnectOrigin::User), false));
            assert_eq!(desktop.auto_reconnect_attempts, 1);
        }
    }

    #[test]
    fn connect_waits_for_startup_recovery_and_a_foreign_owner() {
        let mut desktop = Desktop::new(AppSettings::default());
        let request = DeferredConnect::Plan(ConnectOrigin::User);

        desktop.startup_recovery_pending = true;
        assert!(!desktop.admit_connect(&request, false));
        assert!(desktop.deferred_connect.is_none());

        desktop.startup_recovery_pending = false;
        assert!(desktop.admit_connect(&request, false));

        desktop.foreign_tun_owner = Some(7);
        assert!(!desktop.admit_connect(&request, false));
        assert!(desktop.deferred_connect.is_none());
    }

    #[test]
    fn connect_and_disconnect_wait_while_operator_recovery_is_busy() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert!(desktop.begin_tun_operator_recovery());
        let request = DeferredConnect::Plan(ConnectOrigin::User);
        assert!(!desktop.admit_connect(&request, false));
        assert!(matches!(desktop.stop_effect(false, true), StopEffect::Idle));
        assert!(desktop.toggle_effect().is_none());
        assert!(!desktop.begin_tun_release());
    }

    #[test]
    fn queued_connect_during_stopping_clears_stale_target_and_cancels_on_stop() {
        let mut desktop = Desktop::new(AppSettings::default());
        let (_, target_a) = manual_target();
        let target_b = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::from_u128(2),
        };
        desktop.process_state = ProcessState::Stopping;
        desktop.pending_direct_target = Some(target_a);

        let request_b = DeferredConnect::Node(target_b, ConnectOrigin::User);
        assert!(!desktop.admit_connect(&request_b, true));
        assert!(desktop.pending_direct_target.is_none());
        assert!(matches!(
            desktop.deferred_connect,
            Some(DeferredConnect::Node(node, ConnectOrigin::User)) if node == target_b
        ));

        assert!(!desktop.stop_requested());
        assert!(desktop.pending_direct_target.is_none());
        assert!(desktop.deferred_connect.is_none());
        let next = desktop.session_continuation(&ProcessState::Stopped, true);
        assert!(next.follow_up.is_none());
    }

    #[test]
    fn stop_effect_clears_deferred_connect_and_preserves_node_switch_reason() {
        let mut desktop = Desktop::new(AppSettings::default());
        let (_, target_a) = manual_target();
        let target_b = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::from_u128(3),
        };
        desktop.process_state = ProcessState::Running;
        desktop.pending_direct_target = Some(target_a);
        desktop.deferred_connect = Some(DeferredConnect::Node(target_b, ConnectOrigin::User));

        assert!(matches!(
            desktop.stop_effect(true, false),
            StopEffect::Stop(StopReason::NodeSwitch)
        ));
        assert!(desktop.deferred_connect.is_none());
        assert_eq!(desktop.pending_direct_target, Some(target_a));
    }
}
