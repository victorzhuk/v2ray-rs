use super::*;
use v2ray_rs_tray::TraySnapshot;

pub(crate) struct Transition {
    pub(crate) notify: bool,
    #[cfg(feature = "gtk-ui")]
    pub(crate) active: Option<ConnectionNodeRef>,
    pub(crate) error: Option<String>,
}

pub(crate) struct StateChange {
    pub(crate) was_stopping: bool,
    pub(crate) stopped: bool,
    pub(crate) last_success: Option<ConnectionMetadata>,
    pub(crate) grant: Option<ToastAction>,
}

pub(crate) struct HealthEffect {
    pub(crate) announce: Option<String>,
    pub(crate) failover: bool,
}

impl Desktop {
    pub(crate) fn begin_session(&mut self) -> u64 {
        self.connection_generation = self.connection_generation.wrapping_add(1);
        self.grant_generation = None;
        self.degraded_generation = None;
        self.connection_generation
    }

    pub(crate) fn accepts(&self, generation: u64) -> bool {
        !self.exit_issued && is_current_generation(generation, self.connection_generation)
    }

    pub(crate) fn arm_grant(&mut self, generation: u64) {
        if self.accepts(generation) {
            self.grant_generation = Some(generation);
        }
    }

    pub(crate) fn accept_degradation(&mut self, generation: u64) -> bool {
        if self.exit_issued
            || !engine_degraded_notice_fires(
                self.degraded_generation,
                generation,
                self.connection_generation,
                &self.process_state,
            )
        {
            return false;
        }
        self.degraded_generation = Some(generation);
        true
    }

    pub(crate) fn node_pins(&mut self, generation: u64, pins: Vec<HostOverride>) {
        apply_node_pins(
            &mut self.last_good_pins,
            generation,
            self.connection_generation,
            pins,
        );
    }

    pub(crate) fn session_state(
        &mut self,
        generation: u64,
        state: &ProcessState,
        connection: Option<ConnectionMetadata>,
    ) -> Option<StateChange> {
        if !self.accepts(generation) {
            return None;
        }
        let stopped = matches!(state, ProcessState::Stopped | ProcessState::Error(_));
        if stopped {
            self.record_session_terminal(state);
            self.clear_restart_flow();
        }
        let last_success = if records_last_success(state, connection.as_ref()) {
            connection.clone()
        } else {
            None
        };
        if connection.is_some() || stopped {
            self.connection_status = connection;
        }
        Some(StateChange {
            was_stopping: self.process_state == ProcessState::Stopping,
            stopped,
            last_success,
            grant: error_toast_action(generation, self.grant_generation),
        })
    }

    pub(crate) fn project(&mut self, state: &ProcessState) -> Transition {
        self.status_prev = std::mem::replace(&mut self.process_state, state.clone());
        (self.connected, self.button_sensitive) = connect_toggle(state);
        let error = match state {
            ProcessState::Error(message)
                if error_toast_action(self.connection_generation, self.grant_generation.take())
                    .is_none()
                    && !cleanup_error_toast_suppressed(
                        self.cleanup_pending,
                        self.cleanup_error.as_deref(),
                        message,
                    ) =>
            {
                Some(message.clone())
            }
            _ => None,
        };
        let active = if matches!(state, ProcessState::Running) {
            self.connection_status.as_ref().map(|meta| meta.node_ref)
        } else {
            self.health = None;
            self.dns_failing = false;
            None
        };
        #[cfg(not(feature = "gtk-ui"))]
        let _ = active;
        Transition {
            notify: transition_notification_allowed(&self.status_prev, state, self.cleanup_pending),
            #[cfg(feature = "gtk-ui")]
            active,
            error,
        }
    }

    pub(crate) fn tray_snapshot(&self) -> TraySnapshot {
        TraySnapshot {
            state: self.process_state.clone(),
            connection: self.connection_status.clone(),
            cleanup_pending: self.cleanup_pending || self.foreign_tun_owner.is_some(),
        }
    }

    pub(crate) fn observe_dns(&mut self, generation: u64, failing: bool) -> bool {
        if !self.accepts(generation) || self.process_state != ProcessState::Running {
            return false;
        }
        self.dns_failing = failing;
        true
    }

    pub(crate) fn observe_health(
        &mut self,
        generation: u64,
        health: Health,
        has_handle: bool,
    ) -> Option<HealthEffect> {
        if !self.accepts(generation) || self.process_state != ProcessState::Running {
            return None;
        }
        let announce = match &health {
            Health::Healthy => {
                self.health_failover.count = 0;
                None
            }
            Health::Unhealthy(reason) if should_announce(self.health.as_ref(), &health) => {
                Some(reason.clone())
            }
            _ => None,
        };
        let failover = matches!(health, Health::Unhealthy(_))
            && has_handle
            && !self.pending_exit
            && !self.cleanup_pending
            && health_failover_allowed(
                self.settings.health_check.failover,
                self.session_target,
                &self.health_failover,
            );
        self.health = Some(health);
        if failover {
            self.health_failover
                .begin(self.connection_status.as_ref().map(|meta| meta.node_ref));
        }
        Some(HealthEffect { announce, failover })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_arriving_before_the_editor_receipt_refreshes_dependents_once() {
        let mut desktop = Desktop::new(AppSettings::default());
        let editor = desktop.begin_settings_write();
        let history = desktop.begin_settings_write();
        let mut saved = desktop.settings.clone();
        saved.notifications_enabled = !saved.notifications_enabled;
        let mut current = saved.clone();
        current.last_success = Some(LastSuccessMetadata {
            node_ref: ConnectionNodeRef::Manual {
                node_id: uuid::Uuid::nil(),
            },
            connected_at: chrono::DateTime::UNIX_EPOCH,
        });
        assert!(desktop.adopt_history(history, &current));
        assert!(!desktop.adopt_committed_settings(editor, &saved));
        assert_eq!(desktop.settings, current);
        current.last_success = None;
        assert!(!desktop.adopt_history(history + 1, &current));
        assert!(desktop.settings.last_success.is_none());
    }

    #[test]
    fn coalescing_tray_state_preserves_transitions_and_suppresses_cleanup_duplicates() {
        let mut desktop = Desktop::new(AppSettings::default());
        let generation = desktop.begin_session();
        let (sender, mut tray) = tokio::sync::watch::channel(desktop.tray_snapshot());
        let mut notifications = Vec::new();
        for state in [
            ProcessState::Starting,
            ProcessState::Running,
            ProcessState::Running,
            ProcessState::Stopping,
        ] {
            if desktop.project(&state).notify {
                notifications.push((desktop.status_prev.clone(), state));
            }
            sender.send_replace(desktop.tray_snapshot());
        }
        assert!(desktop.accept_cleanup_failure(generation, "cleanup failed", false));
        let failure = ProcessState::Error("cleanup failed".into());
        let effect = desktop.project(&failure);
        assert!(effect.error.is_none());
        assert!(!effect.notify);
        sender.send_replace(desktop.tray_snapshot());
        assert_eq!(
            notifications,
            [
                (ProcessState::Stopped, ProcessState::Starting),
                (ProcessState::Starting, ProcessState::Running),
                (ProcessState::Running, ProcessState::Stopping),
            ]
        );
        assert_eq!(tray.borrow_and_update().state, failure);
        assert!(tray.borrow().cleanup_pending);
        assert!(!tray.has_changed().unwrap());
        assert!(desktop.toggle_effect().is_none());
        assert!(!desktop.admit_connect(&DeferredConnect::Plan(ConnectOrigin::User), false));
    }

    #[test]
    fn superseded_events_cannot_alter_the_current_session() {
        let mut desktop = Desktop::new(AppSettings::default());
        let old = desktop.begin_session();
        desktop.arm_grant(old);
        let current = desktop.begin_session();
        desktop.project(&ProcessState::Running);
        desktop.health_failover.candidates = 2;
        desktop.auto_reconnect_attempts = 1;
        desktop.arm_grant(old);
        assert!(desktop.grant_generation.is_none());
        assert!(!desktop.observe_dns(old, true));
        assert!(
            desktop
                .observe_health(old, Health::Unhealthy("late".into()), true)
                .is_none()
        );
        assert!(
            desktop
                .session_state(old, &ProcessState::Error("late".into()), None)
                .is_none()
        );
        assert!(!desktop.accept_cleanup_failure(old, "late", true));
        assert!(!desktop.accept_degradation(old));
        assert!(desktop.accept_degradation(current));
        assert!(!desktop.accept_degradation(current));
        assert!(desktop.health.is_none());
        assert_eq!(desktop.auto_reconnect_attempts, 1);
        assert_eq!(desktop.process_state, ProcessState::Running);
        for expected in [Some("unreachable"), None] {
            let effect = desktop
                .observe_health(current, Health::Unhealthy("unreachable".into()), false)
                .unwrap();
            assert_eq!(effect.announce.as_deref(), expected);
        }
    }

    #[test]
    fn tray_snapshot_marks_cleanup_pending_for_foreign_tun_owner() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert!(!desktop.tray_snapshot().cleanup_pending);
        desktop.foreign_tun_owner = Some(42);
        assert!(desktop.tray_snapshot().cleanup_pending);
    }
}
