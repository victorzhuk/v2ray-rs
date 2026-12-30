use super::*;
use v2ray_rs_tray::TraySnapshot;

#[derive(Debug)]
pub(crate) struct Transition {
    pub(crate) notify: bool,
    #[cfg(feature = "gtk-ui")]
    pub(crate) active: Option<ConnectionNodeRef>,
    pub(crate) error: Option<String>,
}

#[derive(Debug)]
pub(crate) struct StateChange {
    pub(crate) stopped: bool,
    #[cfg(feature = "gtk-ui")]
    pub(crate) grant: Option<ToastAction>,
}

impl Desktop {
    /// Clears session state from the previous daemon attachment before a fresh
    /// status response is applied. Recovery and local drafts stay untouched.
    pub(crate) fn reset_session_for_attachment(&mut self) {
        self.connection_generation = 0;
        self.grant_generation = None;
        self.degraded_generation = None;
        self.last_good_pins.clear();
        self.process_state = ProcessState::Stopped;
        self.status_prev = ProcessState::Stopped;
        self.health = None;
        self.dns_failing = false;
        self.connected = false;
        self.connection_status = None;
        self.launched = None;
        self.restart_required = false;
    }

    /// A non-session event is only valid for the generation it names.
    pub(crate) fn accepts_generation(&self, generation: u64) -> bool {
        !self.exit_issued && is_current_generation(generation, self.connection_generation)
    }

    pub(crate) fn arm_tun_grant(&mut self, generation: u64) -> bool {
        if !self.accepts_generation(generation) {
            return false;
        }
        self.grant_generation = Some(generation);
        true
    }

    pub(crate) fn record_engine_degraded(&mut self, generation: u64) -> bool {
        if !engine_degraded_notice_fires(
            self.degraded_generation,
            generation,
            self.connection_generation,
            &self.process_state,
        ) {
            return false;
        }
        self.degraded_generation = Some(generation);
        true
    }

    pub(crate) fn accept_node_pins(&mut self, generation: u64, pins: Vec<HostOverride>) -> bool {
        if !self.accepts_generation(generation) {
            return false;
        }
        apply_node_pins(
            &mut self.last_good_pins,
            generation,
            self.connection_generation,
            pins,
        );
        true
    }

    pub(crate) fn session_state(
        &mut self,
        generation: u64,
        state: ProcessState,
        connection: Option<ConnectionMetadata>,
    ) -> Option<StateChange> {
        if self.exit_issued || generation < self.connection_generation {
            return None;
        }
        if generation > self.connection_generation {
            self.connection_generation = generation;
            self.grant_generation = None;
            self.degraded_generation = None;
        }
        let stopped = matches!(state, ProcessState::Stopped | ProcessState::Error { .. });
        if stopped {
            self.record_session_terminal(&state);
            self.clear_restart_flow();
        }
        if records_last_success(&state, connection.as_ref())
            && let Some(meta) = connection.as_ref()
        {
            self.settings = last_success_settings(&self.settings, meta);
        }
        if connection.is_some() || stopped {
            self.connection_status = connection;
        }
        Some(StateChange {
            stopped,
            #[cfg(feature = "gtk-ui")]
            grant: error_toast_action(generation, self.grant_generation),
        })
    }

    pub(crate) fn project(&mut self, state: &ProcessState) -> Transition {
        self.status_prev = std::mem::replace(&mut self.process_state, state.clone());
        let (connected, sensitive) = connect_toggle(state);
        self.connected = connected;
        self.button_sensitive = sensitive && self.can_mutate();
        let error = match state {
            ProcessState::Error { message }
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
            state: self.process_state.clone().into(),
            connection: self.connection_status.clone(),
            cleanup_pending: self.cleanup_pending,
            daemon_ready: self.daemon_ready,
        }
    }

    /// Applies a fresh `DaemonStatus` session section. A status older than the
    /// generation already observed is ignored.
    pub(crate) fn apply_session_status(&mut self, status: &SessionStatus) -> Option<Transition> {
        if self.exit_issued || status.generation < self.connection_generation {
            return None;
        }
        if status.generation > self.connection_generation {
            self.connection_generation = status.generation;
            self.grant_generation = None;
            self.degraded_generation = None;
        }
        self.health = status.health.as_ref().map(|view| view.clone().into());
        self.launched = status.launched.clone();
        self.restart_required = status
            .launched
            .as_ref()
            .is_some_and(|launched| launched.diverges);
        let change = self.session_state(
            status.generation,
            status.state.clone(),
            status.metadata.clone(),
        )?;
        let _ = change;
        let transition = self.project(&status.state);
        Some(transition)
    }

    pub(crate) fn observe_dns(&mut self, generation: u64, failing: bool) -> bool {
        if !self.accepts_generation(generation) || self.process_state != ProcessState::Running {
            return false;
        }
        self.dns_failing = failing;
        true
    }

    /// Health is reported by the daemon; the UI renders it and announces the
    /// first unhealthy transition. Failover stays in the daemon.
    pub(crate) fn observe_health(&mut self, generation: u64, health: Health) -> Option<String> {
        if !self.accepts_generation(generation) || self.process_state != ProcessState::Running {
            return None;
        }
        let announce = if should_announce(self.health.as_ref(), &health) {
            match &health {
                Health::Unhealthy(reason) => Some(reason.clone()),
                Health::Healthy => None,
            }
        } else {
            None
        };
        self.health = Some(health);
        announce
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    use v2ray_rs_protocol::HealthView;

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
                node_id: Uuid::nil(),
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
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        desktop.connection_generation = 1;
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
        assert!(desktop.accept_cleanup_failure(1, "cleanup failed", false));
        let failure = ProcessState::Error {
            message: "cleanup failed".into(),
        };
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
        assert_eq!(
            tray.borrow_and_update().state,
            v2ray_rs_core::state::ProcessState::Error("cleanup failed".into())
        );
        assert!(tray.borrow().cleanup_pending);
        assert!(!tray.has_changed().unwrap());
        assert!(desktop.toggle_effect().is_none());
    }

    #[test]
    fn superseded_events_cannot_alter_the_current_session() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        let old = 1;
        desktop.connection_generation = old;
        desktop.process_state = ProcessState::Running;
        desktop.grant_generation = Some(old);
        desktop
            .session_state(2, ProcessState::Running, None)
            .unwrap();
        desktop.project(&ProcessState::Running);
        assert_eq!(desktop.connection_generation, 2);
        assert!(!desktop.arm_tun_grant(old));
        assert!(desktop.grant_generation.is_none());
        assert!(!desktop.observe_dns(old, true));
        assert!(
            desktop
                .observe_health(old, Health::Unhealthy("late".into()))
                .is_none()
        );
        assert!(
            desktop
                .session_state(
                    old,
                    ProcessState::Error {
                        message: "late".into()
                    },
                    None
                )
                .is_none()
        );
        assert!(!desktop.accept_cleanup_failure(old, "late", true));
        assert!(!desktop.record_engine_degraded(old));
        assert!(desktop.record_engine_degraded(2));
        assert!(!desktop.record_engine_degraded(2));
        assert!(desktop.health.is_none());
        assert_eq!(desktop.process_state, ProcessState::Running);
        let unhealthy = HealthView {
            healthy: false,
            detail: Some("unreachable".into()),
        };
        let event = BridgeEvent::Daemon(Event::Health {
            generation: 2,
            healthy: unhealthy.healthy,
            detail: unhealthy.detail.clone(),
        });
        let effects = desktop.apply_bridge_event(event);
        assert_eq!(effects.health_announce.as_deref(), Some("unreachable"));
        let effects = desktop.apply_bridge_event(BridgeEvent::Daemon(Event::Health {
            generation: 2,
            healthy: false,
            detail: Some("unreachable".into()),
        }));
        assert!(effects.health_announce.is_none());
    }

    #[test]
    fn bridge_phase_and_error_drive_readiness_and_mutations() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert!(!desktop.can_mutate());
        let effects = desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        assert!(effects.refresh_status);
        assert!(desktop.tray_snapshot().daemon_ready);
        assert!(desktop.can_mutate());
        let effects = desktop.apply_bridge_event(BridgeEvent::Error("stream closed".into()));
        assert!(!effects.refresh_status);
        assert_eq!(desktop.bridge_error_message(), Some("stream closed"));
        assert!(!desktop.tray_snapshot().daemon_ready);
        assert!(!desktop.can_mutate());
        let _effects = desktop
            .apply_bridge_event(BridgeEvent::Phase(BridgePhase::Reconnecting { attempt: 2 }));
        assert_eq!(desktop.bridge_error_message(), Some("stream closed"));
        assert!(!desktop.tray_snapshot().daemon_ready);
        let effects = desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        assert!(effects.refresh_status);
        assert!(desktop.bridge_error_message().is_none());
    }

    #[test]
    fn daemon_status_reattaches_generation_health_and_launched_state() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        let metadata = ConnectionMetadata {
            node_ref: ConnectionNodeRef::Manual {
                node_id: Uuid::nil(),
            },
            source: "manual".into(),
            source_id: Uuid::nil().to_string(),
            node_name: "Reattached".into(),
            node_address: "127.0.0.1".into(),
            node_port: 443,
            backend: v2ray_rs_core::models::BackendType::Xray,
            strategy: v2ray_rs_core::models::AutoResolveStrategy::ListOrder,
            latency_ms: None,
            connected_since: chrono::DateTime::UNIX_EPOCH,
        };
        let status = SessionStatus {
            generation: 9,
            state: ProcessState::Running,
            metadata: Some(metadata.clone()),
            health: Some(HealthView {
                healthy: false,
                detail: Some("probe slow".into()),
            }),
            launched: Some(LaunchedSession {
                tun_enabled: true,
                diverges: true,
            }),
        };
        let transition = desktop.apply_session_status(&status).unwrap();
        assert!(transition.notify);
        assert_eq!(desktop.connection_generation, 9);
        assert_eq!(desktop.health, Some(Health::Unhealthy("probe slow".into())));
        assert_eq!(desktop.launched, status.launched);
        assert!(desktop.restart_required);
        assert_eq!(desktop.connection_status, Some(metadata));
        assert_eq!(
            desktop.settings.last_success.as_ref().unwrap().node_ref,
            status.metadata.as_ref().unwrap().node_ref
        );

        let stale = SessionStatus {
            generation: 8,
            state: ProcessState::Stopped,
            ..SessionStatus::default()
        };
        assert!(desktop.apply_session_status(&stale).is_none());
        assert_eq!(desktop.process_state, ProcessState::Running);
        assert_eq!(desktop.connection_generation, 9);
        assert_eq!(desktop.attachment, 1);

        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Reconnecting { attempt: 1 }));
        assert_eq!(desktop.attachment, 1);
        assert_eq!(desktop.process_state, ProcessState::Running);
        let effects = desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        assert!(effects.refresh_status);
        assert_eq!(desktop.attachment, 2);
        assert_eq!(desktop.connection_generation, 0);
        assert_eq!(desktop.process_state, ProcessState::Stopped);
        assert_eq!(desktop.status_prev, ProcessState::Stopped);
        assert_eq!(desktop.health, None);
        assert!(!desktop.dns_failing);
        assert!(!desktop.connected);
        assert!(desktop.connection_status.is_none());
        assert_eq!(desktop.launched, None);
        assert!(!desktop.restart_required);

        let fresh = SessionStatus {
            generation: 0,
            state: ProcessState::Running,
            ..SessionStatus::default()
        };
        let transition = desktop.apply_session_status(&fresh).unwrap();
        assert!(transition.notify);
        assert_eq!(desktop.connection_generation, 0);
        assert_eq!(desktop.process_state, ProcessState::Running);

        let newer = SessionStatus {
            generation: 1,
            state: ProcessState::Running,
            ..SessionStatus::default()
        };
        assert!(desktop.apply_session_status(&newer).is_some());
        let stale = SessionStatus {
            generation: 0,
            state: ProcessState::Stopped,
            ..SessionStatus::default()
        };
        assert!(desktop.apply_session_status(&stale).is_none());
        assert_eq!(desktop.connection_generation, 1);
        assert_eq!(desktop.process_state, ProcessState::Running);
    }

    #[test]
    fn snapshot_and_recovery_events_update_shared_state() {
        let mut desktop = Desktop::new(AppSettings::default());
        let effects = desktop.apply_bridge_event(BridgeEvent::Snapshot { revision: 12 });
        assert!(effects.refresh_snapshot);
        assert!(effects.refresh_status);
        assert_eq!(desktop.snapshot_revision, 12);
        let recovery = RecoveryState::Pending {
            kind: RecoveryKind::Tun,
            detail: "helper failed".into(),
            operator_action: "retry recovery".into(),
        };
        let effects = desktop.apply_bridge_event(BridgeEvent::Daemon(Event::Recovery {
            state: recovery.clone(),
        }));
        assert!(effects.recovery_changed);
        assert!(desktop.cleanup_pending);
        assert!(desktop.cleanup_recovery);
        assert_eq!(desktop.recovery, recovery);
        assert!(
            desktop
                .recovery_message()
                .unwrap()
                .contains("helper failed")
        );
    }

    #[test]
    fn tray_snapshot_tracks_daemon_ready() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert!(!desktop.tray_snapshot().daemon_ready);
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        assert!(desktop.tray_snapshot().daemon_ready);
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Failed {
            manual_retry: true,
        }));
        assert!(!desktop.tray_snapshot().daemon_ready);
    }
}
