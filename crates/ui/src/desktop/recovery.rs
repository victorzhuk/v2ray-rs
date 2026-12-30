use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QuitRequest {
    Await,
    Flush,
    Force,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitPlan {
    /// Persistence or cleanup recovery is still resolving; do not exit yet.
    Wait,
    /// Close IPC and exit. The daemon and tunnel keep running.
    Exit,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QuitEffect {
    PresentRecovery,
    ReportUnsavedSettings(String),
    ReportUnsavedRouting(String),
    Proceed(QuitPlan),
}

pub(crate) enum RecoveryContinuation {
    Await,
    PresentRecovery,
    FinishQuit,
}

impl Desktop {
    pub(crate) fn request_quit(&mut self, signal: bool) -> QuitRequest {
        if self.exit_issued {
            return QuitRequest::Await;
        }
        if force_exit(self.pending_exit, signal) {
            return QuitRequest::Force;
        }
        self.pending_exit = true;
        self.pending_direct_target = None;
        if self.waiting_for_persistence() {
            return QuitRequest::Await;
        }
        self.quit_flush_abandoned = false;
        QuitRequest::Flush
    }

    /// GUI quit never stops the daemon session or releases TUN. It resolves
    /// pending edits and local save failures, then closes IPC and exits.
    /// Daemon cleanup recovery stays pending with the daemon.
    pub(crate) fn finish_quit(&mut self) -> QuitEffect {
        // An unresolved settings or routing write still has a receipt coming;
        // exiting now would drop the edit. The receipt path resumes the quit.
        if self.exit_issued || self.waiting_for_persistence() || self.has_unresolved_writes() {
            return QuitEffect::Proceed(QuitPlan::Wait);
        }
        if std::mem::take(&mut self.quit_flush_abandoned) {
            return QuitEffect::PresentRecovery;
        }
        match (
            self.settings_save_error.clone(),
            self.routing_save_error.clone(),
        ) {
            (Some((_, settings)), Some(routing)) => {
                self.pending_exit = false;
                return QuitEffect::ReportUnsavedSettings(format!(
                    "{settings}; routing rules: {routing}"
                ));
            }
            (Some((_, error)), None) => {
                self.pending_exit = false;
                return QuitEffect::ReportUnsavedSettings(error);
            }
            (None, Some(error)) => {
                self.pending_exit = false;
                return QuitEffect::ReportUnsavedRouting(error);
            }
            (None, None) => {}
        }
        self.exit_issued = true;
        self.refresh_controls();
        QuitEffect::Proceed(QuitPlan::Exit)
    }

    /// Daemon-reported recovery state. `Clean` clears the cleanup banner and
    /// retry gate; `Pending` arms the recovery action.
    pub(crate) fn apply_recovery(&mut self, state: RecoveryState) {
        match &state {
            RecoveryState::Clean => {
                self.cleanup_pending = false;
                self.cleanup_recovery = false;
                self.cleanup_error = None;
                self.cleanup_retry_in_flight = false;
            }
            RecoveryState::Pending { detail, .. } => {
                self.cleanup_pending = true;
                self.cleanup_recovery = true;
                self.cleanup_error = Some(detail.clone());
                self.cleanup_retry_in_flight = false;
            }
        }
        self.recovery = state;
    }

    pub(crate) fn accept_cleanup_failure(
        &mut self,
        generation: u64,
        detail: &str,
        recovery_required: bool,
    ) -> bool {
        if self.exit_issued || !is_current_generation(generation, self.connection_generation) {
            return false;
        }
        self.cleanup_retry_in_flight = false;
        self.cleanup_pending = true;
        self.cleanup_recovery = recovery_required;
        self.cleanup_error = Some(detail.to_owned());
        true
    }

    /// Retry is available only through a daemon RPC while the daemon is
    /// reachable and no recovery RPC is already in flight.
    pub(crate) fn request_cleanup_retry(&mut self) -> bool {
        if !self.daemon_ready
            || self.exit_issued
            || self.cleanup_retry_in_flight
            || self.recovery_in_flight
            || !self.cleanup_pending
        {
            return false;
        }
        self.cleanup_retry_in_flight = true;
        true
    }

    pub(crate) fn pending_recovery_kind(&self) -> Option<RecoveryKind> {
        match &self.recovery {
            RecoveryState::Clean => None,
            RecoveryState::Pending { kind, .. } => Some(kind.clone()),
        }
    }

    pub(crate) fn begin_recovery(&mut self) -> bool {
        if !self.daemon_ready
            || self.recovery_in_flight
            || self.cleanup_retry_in_flight
            || self.exit_issued
        {
            return false;
        }
        self.recovery_in_flight = true;
        true
    }

    pub(crate) fn recovery_retry_failed(&mut self) {
        self.recovery_in_flight = false;
        self.cleanup_retry_in_flight = false;
    }

    pub(crate) fn record_session_terminal(&mut self, state: &ProcessState) {
        self.cleanup_retry_in_flight = false;
        let keeps_cleanup = matches!(
            state,
            ProcessState::Error { message }
                if self.cleanup_pending
                    && self.cleanup_error.as_deref() == Some(message.as_str())
        );
        if !keeps_cleanup && matches!(self.recovery, RecoveryState::Clean) {
            self.cleanup_pending = false;
            self.cleanup_recovery = false;
            self.cleanup_error = None;
        }
    }

    pub(crate) fn after_session_terminal(&self) -> RecoveryContinuation {
        if self.exit_issued || self.waiting_for_persistence() {
            RecoveryContinuation::Await
        } else if self.cleanup_pending {
            RecoveryContinuation::PresentRecovery
        } else {
            RecoveryContinuation::FinishQuit
        }
    }

    pub(crate) fn recovery_finished(&mut self, recovered: bool) -> RecoveryContinuation {
        let in_flight = std::mem::take(&mut self.recovery_in_flight)
            | std::mem::take(&mut self.cleanup_retry_in_flight);
        if !in_flight || self.exit_issued {
            return RecoveryContinuation::Await;
        }
        if recovered {
            self.apply_recovery(RecoveryState::Clean);
        }
        if self.pending_exit {
            if recovered || !self.cleanup_pending {
                self.after_session_terminal()
            } else {
                self.quit_flush_abandoned = self.waiting_for_persistence();
                RecoveryContinuation::PresentRecovery
            }
        } else {
            RecoveryContinuation::Await
        }
    }

    pub(crate) fn runner_gate(&self) -> (bool, bool, bool) {
        (
            self.may_stop_from_tray(),
            self.cleanup_pending,
            self.pending_exit || self.exit_issued,
        )
    }

    fn waiting_for_persistence(&self) -> bool {
        self.persistence_flush.is_some() || self.settings_flush_wait.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_protocol::RecoveryKind;

    fn ready(desktop: &mut Desktop) {
        desktop.apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        desktop.project(&ProcessState::Running);
    }

    #[test]
    fn clean_quit_closes_ipc_without_stopping_session() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
        assert!(desktop.exit_issued);
        assert_eq!(desktop.process_state, ProcessState::Running);
    }

    #[test]
    fn quit_waits_for_persistence_then_reports_failed_edit() {
        let mut desktop = Desktop::new(AppSettings::default());
        let seq = desktop.begin_settings_write();
        desktop.pending_exit = true;
        desktop.persistence_flush = Some(PersistenceKind::Quit);
        assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Wait));
        desktop.finish_settings_write(seq);
        desktop.note_settings_failed(seq, "write failed");
        desktop.persistence_flush = None;
        assert_eq!(
            desktop.finish_quit(),
            QuitEffect::ReportUnsavedSettings("write failed".into())
        );
        assert!(!desktop.pending_exit);
        assert!(!desktop.exit_issued);
    }

    #[test]
    fn clean_detach_leaves_daemon_recovery_pending() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        desktop.project(&ProcessState::Stopped);
        desktop.apply_recovery(RecoveryState::Pending {
            kind: RecoveryKind::Tun,
            detail: "cleanup failed".into(),
            operator_action: "retry cleanup".into(),
        });
        assert!(desktop.cleanup_pending);
        assert!(desktop.cleanup_recovery);
        assert_eq!(
            desktop.recovery_message().unwrap(),
            "cleanup failed\nretry cleanup"
        );
        assert_eq!(desktop.toggle_effect(), None);
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
        assert!(desktop.exit_issued);
        assert!(desktop.cleanup_pending);
        assert_eq!(desktop.runner_gate(), (false, true, true));
        assert_eq!(desktop.pending_recovery_kind(), Some(RecoveryKind::Tun));
        assert_eq!(desktop.toggle_effect(), None);
        assert!(!desktop.request_cleanup_retry());
    }

    #[test]
    fn failure_during_cleanup_retry_keeps_recovery_surface() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        desktop.project(&ProcessState::Stopped);
        desktop.apply_recovery(RecoveryState::Pending {
            kind: RecoveryKind::AntiDpi,
            detail: "antidpi busy".into(),
            operator_action: "release".into(),
        });
        assert!(desktop.can_mutate());
        assert_eq!(desktop.toggle_effect(), None);
        desktop.pending_exit = true;
        assert!(desktop.request_cleanup_retry());
        assert!(matches!(
            desktop.recovery_finished(false),
            RecoveryContinuation::PresentRecovery
        ));
        assert!(desktop.cleanup_pending);
    }

    #[test]
    fn abandoned_flush_still_blocks_quit() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        desktop.pending_exit = true;
        desktop.quit_flush_abandoned = true;
        assert_eq!(desktop.finish_quit(), QuitEffect::PresentRecovery);
        assert!(!desktop.exit_issued);
        assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
    }

    #[test]
    fn recovery_event_clean_clears_local_cleanup() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        desktop.apply_recovery(RecoveryState::Pending {
            kind: RecoveryKind::Import,
            detail: "import busy".into(),
            operator_action: "finish import".into(),
        });
        let effects = desktop.apply_bridge_event(BridgeEvent::Daemon(Event::Recovery {
            state: RecoveryState::Clean,
        }));
        assert!(effects.recovery_changed);
        assert!(!desktop.cleanup_pending);
        assert!(desktop.recovery_message().is_none());
    }

    #[test]
    fn repeated_quit_keeps_failed_markers_until_a_write_succeeds() {
        let mut desktop = Desktop::new(AppSettings::default());
        ready(&mut desktop);
        let settings = desktop.begin_settings_write();
        desktop.finish_settings_write(settings);
        assert!(desktop.note_settings_failed(settings, "settings failed"));
        let routing = desktop.begin_routing_write();
        assert!(desktop.finish_routing_write(routing, Some("routing failed")));

        for _ in 0..2 {
            assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
            assert_eq!(
                desktop.finish_quit(),
                QuitEffect::ReportUnsavedSettings(
                    "settings failed; routing rules: routing failed".into()
                )
            );
            assert!(!desktop.exit_issued);
            assert!(desktop.settings_save_error.is_some());
            assert_eq!(
                desktop.routing_save_error.as_deref(),
                Some("routing failed")
            );
        }

        let routing_retry = desktop.begin_routing_write();
        assert!(desktop.finish_routing_write(routing_retry, None));
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(
            desktop.finish_quit(),
            QuitEffect::ReportUnsavedSettings("settings failed".into())
        );
        assert_eq!(desktop.routing_save_error, None);
        assert!(desktop.settings_save_error.is_some());
        assert!(!desktop.exit_issued);

        let settings_retry = desktop.begin_settings_write();
        desktop.finish_settings_write(settings_retry);
        desktop.note_settings_saved(settings_retry);
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(desktop.finish_quit(), QuitEffect::Proceed(QuitPlan::Exit));
        assert!(desktop.exit_issued);
    }
}
