use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToggleEffect {
    Connect,
    Disconnect,
}

impl Desktop {
    /// A restart only applies when a live session diverged from the saved
    /// workspace, the user is allowed to mutate, and no cleanup recovery owns
    /// the daemon.
    pub(crate) fn can_restart(&self) -> bool {
        self.can_mutate()
            && self.restart_required
            && !self.cleanup_pending
            && !matches!(self.process_state, ProcessState::Stopping)
    }

    /// The tray Disconnect entry mirrors the main window's gate.
    pub(crate) fn may_stop_from_tray(&self) -> bool {
        self.can_mutate()
            && !self.cleanup_pending
            && matches!(
                self.process_state,
                ProcessState::Starting | ProcessState::Running
            )
    }

    /// The user-facing connect/disconnect button action. `None` while the
    /// daemon is unreachable, the session is stopping, cleanup recovery owns
    /// the session, or a quit is in progress.
    pub(crate) fn toggle_effect(&self) -> Option<ToggleEffect> {
        if !self.can_mutate() {
            return None;
        }
        let (disconnect, sensitive) = connect_toggle(&self.process_state);
        if !sensitive {
            return None;
        }
        if disconnect {
            Some(ToggleEffect::Disconnect)
        } else if cleanup_blocks_new_session(self.cleanup_pending) {
            None
        } else {
            Some(ToggleEffect::Connect)
        }
    }

    pub(crate) fn clear_restart_flow(&mut self) {
        self.restart_required = false;
        self.launched = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(desktop: &mut Desktop) {
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
    }

    #[test]
    fn toggle_requires_a_ready_daemon_and_blocks_cleanup_recovery() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert_eq!(desktop.toggle_effect(), None);
        ready(&mut desktop);
        assert_eq!(desktop.toggle_effect(), Some(ToggleEffect::Connect));
        desktop.cleanup_pending = true;
        assert_eq!(desktop.toggle_effect(), None);
        assert_eq!(desktop.process_state, ProcessState::Stopped);
        desktop.cleanup_pending = false;
        desktop.project(&ProcessState::Running);
        assert_eq!(desktop.toggle_effect(), Some(ToggleEffect::Disconnect));
        desktop.project(&ProcessState::Stopping);
        assert_eq!(desktop.toggle_effect(), None);
        assert!(!desktop.may_stop_from_tray());
        desktop.project(&ProcessState::Error {
            message: "failed".into(),
        });
        assert_eq!(desktop.toggle_effect(), Some(ToggleEffect::Connect));
    }

    #[test]
    fn restart_requires_divergence_and_ready_daemon() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        desktop.project(&ProcessState::Running);
        desktop.restart_required = true;
        assert!(desktop.can_restart());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Reconnecting { attempt: 1 }));
        assert!(!desktop.can_restart());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        desktop.cleanup_pending = true;
        assert!(!desktop.can_restart());
        desktop.cleanup_pending = false;
        desktop.project(&ProcessState::Stopping);
        assert!(!desktop.can_restart());
        desktop.clear_restart_flow();
        assert!(!desktop.restart_required);
        assert!(desktop.launched.is_none());
    }
}
