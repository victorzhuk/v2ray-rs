use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QuitRequest {
    Await,
    Flush,
    Force,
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
    Replay(DeferredConnect),
}

#[derive(Clone, Copy)]
pub(crate) enum RecoveryKind {
    Startup,
    Release,
    Operator,
}

impl Desktop {
    pub(crate) fn tun_recovery_busy(&self) -> bool {
        self.startup_recovery_pending || self.tun_release_in_flight || self.tun_operator_in_flight
    }

    pub(crate) fn begin_tun_release(&mut self) -> bool {
        if self.tun_recovery_busy() {
            return false;
        }
        self.tun_release_in_flight = true;
        true
    }

    pub(crate) fn begin_tun_operator_recovery(&mut self) -> bool {
        if self.tun_recovery_busy() {
            return false;
        }
        self.tun_operator_in_flight = true;
        true
    }

    pub(crate) fn request_quit(&mut self, signal: bool) -> QuitRequest {
        if self.exit_issued {
            return QuitRequest::Await;
        }
        if force_exit(self.pending_exit, signal) {
            return QuitRequest::Force;
        }
        self.pending_exit = true;
        self.reconnect_pending = false;
        self.pending_direct_target = None;
        self.deferred_connect = None;
        self.health_failover.cancel();
        self.cancel_auto_reconnect();
        if self.waiting_for_persistence() {
            return QuitRequest::Await;
        }

        self.quit_flush_abandoned = false;
        QuitRequest::Flush
    }

    pub(crate) fn finish_quit(&mut self, has_handle: bool, marker_present: bool) -> QuitEffect {
        if self.exit_issued || self.waiting_for_persistence() {
            return QuitEffect::Proceed(QuitPlan::AwaitStopped);
        }
        self.reconcile_foreign_journal_cleanup();
        if std::mem::take(&mut self.quit_flush_abandoned) || self.cleanup_pending {
            return QuitEffect::PresentRecovery;
        }
        match (
            self.settings_save_error.take(),
            self.routing_save_error.take(),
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
        if self.quit_stop_in_flight {
            return QuitEffect::Proceed(QuitPlan::AwaitStopped);
        }

        let plan = quit_plan_with_recovery(
            has_handle,
            &self.process_state,
            marker_present && self.foreign_tun_owner.is_none(),
            self.tun_recovery_busy(),
        );
        match plan {
            QuitPlan::Stop => self.quit_stop_in_flight = true,
            QuitPlan::Exit => self.exit_issued = true,
            QuitPlan::AwaitStopped | QuitPlan::Release => {}
        }
        QuitEffect::Proceed(plan)
    }

    pub(crate) fn park_recovery(&mut self, detail: &str) {
        self.record_cleanup_failure(detail, true, true);
    }

    pub(crate) fn park_local_cleanup(&mut self, detail: &str) {
        self.record_cleanup_failure(detail, true, false);
    }

    pub(crate) fn confirm_foreign_owner(&mut self, pid: u32) {
        self.foreign_tun_owner = Some(pid);
        self.reconcile_foreign_journal_cleanup();
    }

    pub(crate) fn accept_cleanup_failure(
        &mut self,
        generation: u64,
        detail: &str,
        recovery_required: bool,
    ) -> bool {
        if self.exit_issued || generation != self.connection_generation {
            return false;
        }
        self.record_cleanup_failure(detail, recovery_required, false);
        true
    }

    pub(crate) fn request_cleanup_retry(&mut self, has_handle: bool) -> bool {
        if self.exit_issued
            || self.cleanup_retry_in_flight
            || !cleanup_retry_available(
                self.cleanup_pending,
                has_handle,
                self.cleanup_recovery,
                self.foreign_tun_owner.is_some(),
            )
        {
            return false;
        }
        self.cleanup_retry_in_flight = true;
        true
    }

    pub(crate) fn record_session_terminal(&mut self, state: &ProcessState) {
        self.quit_stop_in_flight = false;
        self.cleanup_retry_in_flight = false;
        if let ProcessState::Error(detail) = state
            && self.cleanup_pending
            && (self.cleanup_recovery || self.cleanup_error.as_deref() == Some(detail.as_str()))
        {
            // The supervisor repeats the parked cleanup failure when its command
            // channel closes. A distinct terminal error can follow verified cleanup.
            let journal_only = self.cleanup_journal_only;
            self.record_cleanup_failure(detail, true, journal_only);
        } else {
            self.clear_cleanup_failure();
        }
    }

    pub(crate) fn after_session_terminal(&self) -> RecoveryContinuation {
        if self.exit_issued || self.waiting_for_persistence() {
            RecoveryContinuation::Await
        } else if self.cleanup_pending
            && !(self.foreign_tun_owner.is_some() && self.cleanup_journal_only)
        {
            RecoveryContinuation::PresentRecovery
        } else {
            RecoveryContinuation::FinishQuit
        }
    }

    pub(crate) fn recovery_finished(
        &mut self,
        kind: RecoveryKind,
        recovered: bool,
    ) -> RecoveryContinuation {
        let in_flight = match kind {
            RecoveryKind::Startup => &mut self.startup_recovery_pending,
            RecoveryKind::Release => &mut self.tun_release_in_flight,
            RecoveryKind::Operator => &mut self.tun_operator_in_flight,
        };
        if !std::mem::take(in_flight) || self.exit_issued {
            return RecoveryContinuation::Await;
        }
        if recovered {
            self.clear_cleanup_failure();
            self.foreign_tun_owner = None;
        } else {
            self.deferred_connect = None;
            self.reconcile_foreign_journal_cleanup();
        }

        if self.pending_exit {
            if recovered || self.foreign_tun_owner.is_some() {
                self.after_session_terminal()
            } else {
                self.quit_flush_abandoned = self.waiting_for_persistence();
                RecoveryContinuation::PresentRecovery
            }
        } else if let Some(deferred) = self.deferred_connect.take() {
            RecoveryContinuation::Replay(deferred)
        } else {
            RecoveryContinuation::Await
        }
    }

    pub(crate) fn runner_gate(&self) -> (bool, bool, bool) {
        let may_stop = self.may_stop_from_tray();
        let cleanup_blocked = self.cleanup_pending || self.foreign_tun_owner.is_some();
        let shutting_down = self.pending_exit || self.exit_issued;
        (may_stop, cleanup_blocked, shutting_down)
    }

    fn waiting_for_persistence(&self) -> bool {
        self.persistence_flush.is_some() || self.settings_flush_wait.is_some()
    }

    fn reconcile_foreign_journal_cleanup(&mut self) {
        if self.foreign_tun_owner.is_some() && self.cleanup_journal_only {
            self.clear_cleanup_failure();
        }
    }

    fn record_cleanup_failure(
        &mut self,
        detail: &str,
        recovery_required: bool,
        journal_only: bool,
    ) {
        self.quit_stop_in_flight = false;
        self.cleanup_retry_in_flight = false;
        if journal_only && self.cleanup_pending && !self.cleanup_journal_only {
            return;
        }
        self.cleanup_pending = true;
        self.cleanup_recovery = recovery_required;
        self.cleanup_journal_only = journal_only;
        self.cleanup_error = Some(detail.to_owned());
    }

    fn clear_cleanup_failure(&mut self) {
        self.cleanup_pending = false;
        self.cleanup_recovery = false;
        self.cleanup_journal_only = false;
        self.cleanup_error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_overtakes_restart_and_waits_for_cleanup_retry() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.process_state = ProcessState::Running;
        desktop.persistence_flush = Some(PersistenceKind::Restart);
        desktop.reconnect_pending = true;
        desktop.deferred_connect = Some(DeferredConnect::Plan(ConnectOrigin::Restart));

        assert_eq!(desktop.request_quit(false), QuitRequest::Await);
        assert!(desktop.pending_exit);
        assert!(!desktop.reconnect_pending);
        assert!(desktop.deferred_connect.is_none());

        desktop.persistence_flush = None;
        assert_eq!(
            desktop.finish_quit(true, false),
            QuitEffect::Proceed(QuitPlan::Stop)
        );
        assert_eq!(
            desktop.finish_quit(true, false),
            QuitEffect::Proceed(QuitPlan::AwaitStopped)
        );

        let generation = desktop.connection_generation;
        assert!(desktop.accept_cleanup_failure(generation, "cleanup failed", false));
        assert_eq!(desktop.finish_quit(true, true), QuitEffect::PresentRecovery);
        assert!(desktop.request_cleanup_retry(true));
        assert!(!desktop.request_cleanup_retry(true));
        assert!(desktop.accept_cleanup_failure(generation, "cleanup still blocked", false));
        assert!(desktop.request_cleanup_retry(true));

        desktop.record_session_terminal(&ProcessState::Stopped);
        desktop.process_state = ProcessState::Stopped;
        assert!(matches!(
            desktop.after_session_terminal(),
            RecoveryContinuation::FinishQuit
        ));
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::Proceed(QuitPlan::Exit)
        );
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::Proceed(QuitPlan::AwaitStopped)
        );
    }

    #[test]
    fn failed_operator_recovery_and_terminal_cleanup_keep_quit_open() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        let failure = ProcessState::Error("cleanup failed".into());
        let generation = desktop.connection_generation;
        desktop.accept_cleanup_failure(generation, "cleanup failed", false);
        desktop.record_session_terminal(&failure);
        desktop.process_state = failure;

        assert_eq!(desktop.cleanup_error.as_deref(), Some("cleanup failed"));
        assert!(desktop.cleanup_recovery);
        assert!(!desktop.request_cleanup_retry(false));
        assert!(matches!(
            desktop.after_session_terminal(),
            RecoveryContinuation::PresentRecovery
        ));

        desktop.tun_operator_in_flight = true;
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Operator, false),
            RecoveryContinuation::PresentRecovery
        ));
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::PresentRecovery
        );
        assert!(!desktop.exit_issued);

        desktop.tun_operator_in_flight = true;
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Operator, true),
            RecoveryContinuation::FinishQuit
        ));
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::Proceed(QuitPlan::Exit)
        );
    }

    #[test]
    fn late_settings_failure_surfaces_before_exit() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.request_quit(false);
        desktop.settings_flush_wait = Some(SettingsFlushWait {
            kind: PersistenceKind::Quit,
            through: 1,
            error: None,
        });
        assert!(matches!(
            desktop.after_session_terminal(),
            RecoveryContinuation::Await
        ));
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::Proceed(QuitPlan::AwaitStopped)
        );

        desktop.settings_flush_wait = None;
        desktop.settings_save_error = Some((1, "write failed".into()));
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::ReportUnsavedSettings("write failed".into())
        );
        assert!(!desktop.pending_exit);
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::Proceed(QuitPlan::Exit)
        );
    }

    #[test]
    fn runner_gate_follows_cleanup_and_quit_state() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.process_state = ProcessState::Running;
        assert_eq!(desktop.runner_gate(), (true, false, false));

        let generation = desktop.connection_generation;
        assert!(desktop.accept_cleanup_failure(generation, "cleanup failed", false));
        assert_eq!(desktop.runner_gate(), (false, true, false));

        desktop.cleanup_pending = false;
        desktop.cleanup_recovery = false;
        desktop.cleanup_error = None;
        desktop.foreign_tun_owner = Some(42);
        assert_eq!(desktop.runner_gate(), (true, true, false));

        desktop.foreign_tun_owner = None;
        desktop.tun_operator_in_flight = true;
        assert!(desktop.accept_cleanup_failure(generation, "cleanup failed", true));
        let _ = desktop.recovery_finished(RecoveryKind::Operator, true);
        assert_eq!(desktop.runner_gate(), (true, false, false));

        desktop.persistence_flush = Some(PersistenceKind::Restart);
        assert!(!desktop.runner_gate().0);
        desktop.persistence_flush = None;
        desktop.reconnect_pending = true;
        assert!(!desktop.runner_gate().0);
        desktop.reconnect_pending = false;
        desktop.health_failover.reconnect_pending = true;
        assert!(!desktop.runner_gate().0);
        desktop.health_failover.reconnect_pending = false;
        desktop.pending_direct_target = Some(ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::nil(),
        });
        assert!(!desktop.runner_gate().0);
        desktop.pending_direct_target = None;
        desktop.deferred_connect = Some(DeferredConnect::Plan(ConnectOrigin::User));
        assert!(!desktop.runner_gate().0);
        desktop.deferred_connect = None;
        assert!(desktop.runner_gate().0);

        desktop.pending_exit = true;
        assert_eq!(desktop.runner_gate(), (false, false, true));
    }

    #[test]
    fn quit_plan_waits_for_startup_recovery_and_resumes_on_completion() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.startup_recovery_pending = true;
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::Proceed(QuitPlan::AwaitStopped)
        );
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Startup, true),
            RecoveryContinuation::FinishQuit
        ));
        assert!(!desktop.startup_recovery_pending);
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::Proceed(QuitPlan::Release)
        );
    }

    #[test]
    fn tun_recovery_blocks_duplicate_release_and_operator() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert!(desktop.begin_tun_release());
        assert!(!desktop.begin_tun_release());
        assert!(!desktop.begin_tun_operator_recovery());

        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Release, true),
            RecoveryContinuation::Await
        ));
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Release, true),
            RecoveryContinuation::Await
        ));
        assert!(desktop.begin_tun_operator_recovery());
        assert!(!desktop.begin_tun_operator_recovery());
        assert!(!desktop.begin_tun_release());

        let mut startup = Desktop::new(AppSettings::default());
        startup.startup_recovery_pending = true;
        assert!(!startup.begin_tun_release());
        assert!(!startup.begin_tun_operator_recovery());
    }

    #[test]
    fn foreign_owner_quit_exits_without_releasing_or_presenting_recovery() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.startup_recovery_pending = true;
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::Proceed(QuitPlan::AwaitStopped)
        );

        desktop.foreign_tun_owner = Some(42);
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Startup, false),
            RecoveryContinuation::FinishQuit
        ));
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::Proceed(QuitPlan::Exit)
        );
        assert!(desktop.exit_issued);
        assert_eq!(desktop.foreign_tun_owner, Some(42));
    }

    #[test]
    fn foreign_owner_still_presents_a_live_local_cleanup_failure_on_quit() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.request_quit(false);
        let generation = desktop.connection_generation;
        assert!(desktop.accept_cleanup_failure(generation, "cleanup failed", false));
        desktop.confirm_foreign_owner(42);
        desktop.begin_tun_release();
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Release, false),
            RecoveryContinuation::PresentRecovery
        ));
        assert!(desktop.cleanup_pending);
        assert_eq!(desktop.cleanup_error.as_deref(), Some("cleanup failed"));
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::PresentRecovery
        );
        assert!(!desktop.exit_issued);
    }

    #[test]
    fn foreign_owner_reconciles_a_parked_journal_cleanup_on_quit() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.request_quit(false);
        desktop.park_recovery("helper exited 1");
        desktop.confirm_foreign_owner(42);

        assert_eq!(desktop.foreign_tun_owner, Some(42));
        assert!(!desktop.cleanup_pending);
        assert!(desktop.cleanup_error.is_none());
        assert_eq!(
            desktop.finish_quit(false, true),
            QuitEffect::Proceed(QuitPlan::Exit)
        );
        assert!(desktop.exit_issued);
        assert_eq!(desktop.foreign_tun_owner, Some(42));
    }

    #[test]
    fn verified_clean_recovery_clears_stale_foreign_owner() {
        let mut desktop = Desktop::new(AppSettings::default());
        let request = DeferredConnect::Plan(ConnectOrigin::User);
        desktop.foreign_tun_owner = Some(9);
        assert!(!desktop.admit_connect(&request, false));

        assert!(desktop.begin_tun_release());
        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Release, true),
            RecoveryContinuation::Await
        ));
        assert_eq!(desktop.foreign_tun_owner, None);
        assert!(desktop.admit_connect(&request, false));
    }

    #[test]
    fn local_recovery_failure_keeps_presenting_cleanup_on_quit() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.request_quit(false);
        desktop.tun_release_in_flight = true;
        desktop.park_recovery("helper exited 1");

        assert!(matches!(
            desktop.recovery_finished(RecoveryKind::Release, false),
            RecoveryContinuation::PresentRecovery
        ));
        assert!(desktop.cleanup_pending);
        assert_eq!(desktop.finish_quit(true, true), QuitEffect::PresentRecovery);
        assert!(!desktop.exit_issued);
    }

    #[test]
    fn signal_during_restart_becomes_quit_and_repeated_signal_forces() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.persistence_flush = Some(PersistenceKind::Restart);
        assert_eq!(desktop.request_quit(true), QuitRequest::Await);
        assert_eq!(desktop.request_quit(true), QuitRequest::Force);
    }

    #[test]
    fn finish_quit_reports_unsaved_routing_error() {
        let mut desktop = Desktop::new(AppSettings::default());
        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        desktop.routing_save_error = Some("routing write failed".into());
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::ReportUnsavedRouting("routing write failed".into())
        );
        assert!(!desktop.pending_exit);

        assert_eq!(desktop.request_quit(false), QuitRequest::Flush);
        desktop.settings_save_error = Some((1, "settings failed".into()));
        desktop.routing_save_error = Some("routing failed".into());
        assert_eq!(
            desktop.finish_quit(false, false),
            QuitEffect::ReportUnsavedSettings(
                "settings failed; routing rules: routing failed".into()
            )
        );
        assert!(!desktop.pending_exit);
    }
}
