use super::*;
/// Coalesces config-regeneration requests so rapid changes produce one write
/// of the newest state instead of stacking blocking work on the main loop.
#[derive(Debug, Default)]
pub(super) struct RegenScheduler {
    in_flight: bool,
    pending: bool,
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
}
