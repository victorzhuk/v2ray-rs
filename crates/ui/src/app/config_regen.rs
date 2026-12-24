use super::*;
/// Coalesces config-regeneration requests so rapid changes produce one write
/// of the newest state instead of stacking blocking work on the main loop.
#[derive(Debug, Default)]
pub(super) struct RegenScheduler {
    in_flight: bool,
    pending: bool,
    deferred: Option<DeferredConnect>,
}

pub(super) fn runtime_process_active(state: &ProcessState) -> bool {
    matches!(state, ProcessState::Starting | ProcessState::Running)
}

pub(super) fn restart_banner_visible_for_state(
    restart_required: bool,
    state: &ProcessState,
) -> bool {
    restart_required && runtime_process_active(state)
}

/// Whether TUN owns host routing and probes must stay suppressed. While a
/// session lives the launched snapshot decides, not the current settings,
/// which may already have been edited mid-session. The marker exists exactly
/// while a TUN journal may hold installed routes, so its presence gates any
/// state: fail-closed parking in `Error`, a failed release that keeps the
/// journal in `Stopped`, and startup recovery. An in-flight route release
/// counts as owned until the routes are gone.
pub(super) fn tun_active_for(
    state: &ProcessState,
    snapshot: Option<&RuntimeConfigSnapshot>,
    release_in_flight: bool,
    marker_present: bool,
) -> bool {
    release_in_flight
        || marker_present
        || (matches!(
            state,
            ProcessState::Starting | ProcessState::Running | ProcessState::Stopping
        ) && snapshot.is_some_and(|s| {
            s.tun.enabled && s.backend_type != v2ray_rs_core::models::BackendType::V2ray
        }))
}

/// Leftover fail-closed TUN routes are parked without a live session exactly
/// when a terminal state keeps them installed awaiting reconnect or release.
pub(super) fn parked_tun_release(state: &ProcessState, marker_present: bool) -> bool {
    matches!(state, ProcessState::Error(_) | ProcessState::Stopped) && marker_present
}

/// Routing-rules load guard for config regeneration: the caller reports this
/// message and skips the config write, so a corrupt rules file can never
/// produce a regenerated config from partial rules.
pub(super) fn regeneration_rules(store: &WorkspaceStore) -> Result<RoutingRuleSet, String> {
    store
        .load_routing_rules()
        .map_err(|err| format!("Failed to load routing rules: {err}"))
}

/// Drops every connect request queued behind a pending barrier, regeneration
/// job, or deferred start. The barrier itself keeps its accounting so its
/// resolution still clears the in-flight marker.
pub(super) fn cancel_queued_connect_starts(
    connect_after_flush: &mut Option<DeferredConnect>,
    regen: &mut RegenScheduler,
    desktop: &mut Desktop,
) {
    *connect_after_flush = None;
    regen.cancel_deferred();
    desktop.deferred_connect = None;
}

/// Whether a new queued connect may replace one already held behind a barrier
/// or regeneration. An explicit user node switch is never replaced by an
/// automatic reconnect, so a health failover cannot discard it.
pub(super) fn queued_connect_replaces(
    queued: Option<&DeferredConnect>,
    incoming: &DeferredConnect,
) -> bool {
    !(queued.is_some_and(|held| matches!(held, DeferredConnect::Node(_, ConnectOrigin::User)))
        && incoming.origin() == ConnectOrigin::AutoReconnect)
}

/// Holds a connect request in one slot, applying the replacement rule.
pub(super) fn hold_queued_connect(slot: &mut Option<DeferredConnect>, request: DeferredConnect) {
    if queued_connect_replaces(slot.as_ref(), &request) {
        *slot = Some(request);
    }
}

/// An automatic health-failover stop keeps any queued connect request; every
/// explicit stop, quit, or restart discards queued starts.
pub(super) fn stop_cancels_queued_connect(effect: &StopEffect) -> bool {
    !matches!(effect, StopEffect::Stop(StopReason::HealthFailover))
}

/// The tray blocks Connect while cleanup is pending or a foreign controller
/// owns the TUN routes; the window owns recovery in both cases.
pub(super) fn tray_snapshot_for(desktop: &Desktop) -> TraySnapshot {
    let mut snapshot = desktop.tray_snapshot();
    snapshot.cleanup_pending |= desktop.foreign_tun_owner.is_some();
    snapshot
}

/// Tray and resumed connect requests stay blocked while onboarding or the
/// broken-settings repair flow is active.
pub(super) fn setup_blocks_connect(show_wizard: bool, settings_load_error: Option<&str>) -> bool {
    show_wizard || settings_load_error.is_some()
}

impl RegenScheduler {
    /// Records a request. Returns true when the caller must start a new job.
    pub(super) fn request(&mut self) -> bool {
        if self.in_flight {
            self.pending = true;
            false
        } else {
            self.in_flight = true;
            true
        }
    }

    /// Closes the running job. Returns true when a coalesced request must rerun.
    pub(super) fn completed(&mut self) -> bool {
        self.in_flight = false;
        std::mem::replace(&mut self.pending, false)
    }

    /// Holds a connect request while regeneration runs so the launch file
    /// belongs to the session only after the write finishes.
    pub(super) fn gate_connect(&mut self, request: DeferredConnect) -> Option<DeferredConnect> {
        if self.in_flight {
            hold_queued_connect(&mut self.deferred, request);
            None
        } else {
            Some(request)
        }
    }

    /// Releases the held connect request once no regeneration job runs.
    pub(super) fn take_deferred_connect(&mut self) -> Option<DeferredConnect> {
        if self.in_flight {
            None
        } else {
            self.deferred.take()
        }
    }

    /// Drops a held connect request after an explicit disconnect or quit so a
    /// finished regeneration cannot replay it.
    pub(super) fn cancel_deferred(&mut self) {
        self.deferred = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_waits_for_the_running_regeneration() {
        let mut regen = RegenScheduler::default();
        assert!(regen.request());
        assert!(
            regen
                .gate_connect(DeferredConnect::Plan(ConnectOrigin::User))
                .is_none()
        );
        assert!(!regen.completed());
        assert!(matches!(
            regen.take_deferred_connect(),
            Some(DeferredConnect::Plan(ConnectOrigin::User))
        ));

        let mut regen = RegenScheduler::default();
        assert!(regen.request());
        assert!(!regen.request());
        assert!(
            regen
                .gate_connect(DeferredConnect::Plan(ConnectOrigin::User))
                .is_none()
        );
        assert!(regen.completed());
        assert!(regen.request());
        assert!(regen.take_deferred_connect().is_none());
        assert!(!regen.completed());
        assert!(matches!(
            regen.take_deferred_connect(),
            Some(DeferredConnect::Plan(ConnectOrigin::User))
        ));
    }

    #[test]
    fn cancelling_regen_deferral_drops_the_start_but_replays_a_later_one() {
        let mut regen = RegenScheduler::default();
        assert!(regen.request());
        assert!(!regen.request());
        assert!(
            regen
                .gate_connect(DeferredConnect::Plan(ConnectOrigin::User))
                .is_none()
        );
        regen.cancel_deferred();
        assert!(regen.completed(), "the coalesced regeneration still reruns");
        assert!(regen.take_deferred_connect().is_none());

        let target = DeferredConnect::Node(
            v2ray_rs_core::models::ConnectionNodeRef::Manual {
                node_id: uuid::Uuid::nil(),
            },
            ConnectOrigin::User,
        );
        assert!(regen.request());
        assert!(regen.gate_connect(target).is_none());
        assert!(!regen.completed());
        assert!(matches!(
            regen.take_deferred_connect(),
            Some(DeferredConnect::Node(_, ConnectOrigin::User))
        ));
    }

    #[test]
    fn health_failover_keeps_a_queued_explicit_node_switch() {
        let target = v2ray_rs_core::models::ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::nil(),
        };
        let user = DeferredConnect::Node(target, ConnectOrigin::User);
        let auto = DeferredConnect::Plan(ConnectOrigin::AutoReconnect);
        assert!(!stop_cancels_queued_connect(&StopEffect::Stop(
            StopReason::HealthFailover
        )));
        assert!(stop_cancels_queued_connect(&StopEffect::Stop(
            StopReason::UserStop
        )));
        assert!(stop_cancels_queued_connect(&StopEffect::Stop(
            StopReason::NodeSwitch
        )));

        let mut after_flush = Some(auto.clone());
        hold_queued_connect(&mut after_flush, user.clone());
        assert!(matches!(
            after_flush,
            Some(DeferredConnect::Node(_, ConnectOrigin::User))
        ));
        hold_queued_connect(&mut after_flush, auto.clone());
        assert!(matches!(
            after_flush,
            Some(DeferredConnect::Node(_, ConnectOrigin::User))
        ));

        let mut regen = RegenScheduler::default();
        assert!(regen.request());
        assert!(regen.gate_connect(user).is_none());
        assert!(regen.gate_connect(auto).is_none());
        assert!(!regen.completed());
        assert!(matches!(
            regen.take_deferred_connect(),
            Some(DeferredConnect::Node(_, ConnectOrigin::User))
        ));
    }

    #[test]
    fn setup_blocks_connect_during_onboarding_and_settings_repair() {
        assert!(setup_blocks_connect(true, None));
        assert!(setup_blocks_connect(false, Some("corrupt settings")));
        assert!(setup_blocks_connect(true, Some("corrupt settings")));
        assert!(!setup_blocks_connect(false, None));
    }
}
