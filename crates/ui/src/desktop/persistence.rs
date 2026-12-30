#[cfg(any(test, feature = "gtk-ui"))]
use super::PendingSettings;
use super::{Desktop, PersistenceKind, SettingsFlushWait};
use v2ray_rs_core::models::{AppSettings, RoutingRuleSet};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FlushDecision {
    Wait,
    Unsaved {
        workspace: Option<String>,
        settings: Option<String>,
        routing: Option<String>,
    },
    FlushAgain,
    Quit,
    Restart,
    Connect,
}

pub(crate) enum RoutingEdit {
    RestoreCommitted,
    Deferred,
    Save(RoutingDraft),
}

#[derive(Debug)]
pub(crate) struct RoutingDraft {
    #[cfg(feature = "gtk-ui")]
    pub(crate) dialog_id: u64,
    pub(crate) revision: u64,
    pub(crate) rules: RoutingRuleSet,
}

impl Desktop {
    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) fn stage_settings(&mut self, pending: PendingSettings) {
        self.pending_settings = Some(pending);
    }

    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) fn settings_timer_elapsed(
        &mut self,
        dialog_id: u64,
        revision: u64,
    ) -> Option<PendingSettings> {
        self.pending_settings
            .take_if(|pending| (pending.dialog_id, pending.revision) == (dialog_id, revision))
    }

    #[cfg(feature = "gtk-ui")]
    pub(crate) fn settings_ready_to_flush(&self) -> bool {
        self.persistence_flush.is_none() && self.pending_settings.is_some()
    }

    pub(crate) fn next_settings_seq(&mut self) -> u64 {
        self.settings_seq = self.settings_seq.wrapping_add(1);
        self.settings_seq
    }

    pub(crate) fn begin_settings_write(&mut self) -> u64 {
        let seq = self.next_settings_seq();
        self.settings_writes_in_flight.insert(seq);
        seq
    }

    pub(crate) fn finish_settings_write(&mut self, seq: u64) {
        self.settings_writes_in_flight.remove(&seq);
    }

    pub(crate) fn note_settings_failed(&mut self, seq: u64, error: &str) -> bool {
        if seq <= self.settings_saved_seq {
            return false;
        }
        if self
            .settings_save_error
            .as_ref()
            .is_none_or(|(failed, _)| *failed <= seq)
        {
            self.settings_save_error = Some((seq, error.to_owned()));
        }
        true
    }

    pub(crate) fn note_settings_saved(&mut self, seq: u64) {
        self.settings_saved_seq = self.settings_saved_seq.max(seq);
        if self
            .settings_save_error
            .as_ref()
            .is_some_and(|(failed, _)| *failed <= seq)
        {
            self.settings_save_error = None;
        }
    }

    /// Clears a rejected settings write after the user explicitly discards the
    /// draft by closing the preferences dialog. Only the marker for `seq` is
    /// cleared so a newer failure is untouched; advancing the saved floor
    /// keeps a late duplicate failure from marking the workspace dirty again.
    #[cfg(feature = "gtk-ui")]
    pub(crate) fn discard_settings_failure(&mut self, seq: u64) -> bool {
        if self
            .settings_save_error
            .as_ref()
            .is_none_or(|(failed, _)| *failed != seq)
        {
            return false;
        }
        self.settings_save_error = None;
        self.settings_saved_seq = self.settings_saved_seq.max(seq);
        true
    }

    pub(crate) fn adopt_committed_settings(&mut self, seq: u64, committed: &AppSettings) -> bool {
        if seq <= self.settings_applied_seq {
            return false;
        }
        self.settings_applied_seq = seq;
        self.settings = committed.clone();
        true
    }

    #[cfg(test)]
    pub(crate) fn rejected_edit_revision(&self, dialog: Option<(u64, u64)>) -> Option<u64> {
        let (dialog_id, revision) = dialog?;
        (self.preferences_dialog_id == dialog_id).then_some(revision)
    }

    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) fn flush_will_report_failure(&self, seq: u64) -> bool {
        self.pending_exit
            || self.persistence_flush.is_some()
            || self
                .settings_flush_wait
                .as_ref()
                .is_some_and(|wait| seq <= wait.through)
    }

    pub(crate) fn begin_workspace_barrier(&mut self, kind: PersistenceKind) -> Option<u64> {
        self.persistence_flush = Some(kind);
        self.settings_writes_in_flight
            .last()
            .max(self.routing_writes_in_flight.last())
            .copied()
    }

    pub(crate) fn workspace_barrier_resolved(
        &mut self,
        kind: PersistenceKind,
        through: Option<u64>,
        error: Option<String>,
    ) -> FlushDecision {
        self.persistence_flush = None;
        if let Some(through) = through
            && self.has_covered_write(through)
        {
            self.settings_flush_wait = Some(SettingsFlushWait {
                kind,
                through,
                error,
            });
            return FlushDecision::Wait;
        }
        self.resume_flush(kind, error)
    }

    pub(crate) fn resume_deferred_flush(&mut self) -> FlushDecision {
        if self
            .settings_flush_wait
            .as_ref()
            .is_some_and(|wait| self.has_covered_write(wait.through))
        {
            return FlushDecision::Wait;
        }
        let Some(wait) = self.settings_flush_wait.take() else {
            return FlushDecision::Wait;
        };
        self.resume_flush(wait.kind, wait.error)
    }

    /// An accepted settings or routing write whose receipt has not landed.
    pub(crate) fn has_unresolved_writes(&self) -> bool {
        !self.settings_writes_in_flight.is_empty() || !self.routing_writes_in_flight.is_empty()
    }

    fn has_covered_write(&self, through: u64) -> bool {
        self.settings_writes_in_flight
            .range(..=through)
            .next()
            .is_some()
            || self
                .routing_writes_in_flight
                .range(..=through)
                .next()
                .is_some()
    }

    pub(crate) fn resume_flush(
        &mut self,
        kind: PersistenceKind,
        error: Option<String>,
    ) -> FlushDecision {
        let settings = self
            .settings_save_error
            .as_ref()
            .map(|(_, error)| error.clone());
        let routing = self.routing_save_error.clone();
        if settings.is_some() || routing.is_some() || error.is_some() {
            self.pending_exit = false;
            return FlushDecision::Unsaved {
                workspace: error,
                settings,
                routing,
            };
        }
        if kind == PersistenceKind::Quit || self.pending_exit {
            #[cfg(any(test, feature = "gtk-ui"))]
            let has_pending_settings = self.pending_settings.is_some();
            #[cfg(not(any(test, feature = "gtk-ui")))]
            let has_pending_settings = false;
            if has_pending_settings
                || !self.settings_writes_in_flight.is_empty()
                || self.pending_routing.is_some()
                || !self.routing_writes_in_flight.is_empty()
            {
                return FlushDecision::FlushAgain;
            }
            return FlushDecision::Quit;
        }
        if kind == PersistenceKind::Connect {
            return FlushDecision::Connect;
        }
        FlushDecision::Restart
    }

    #[cfg(feature = "gtk-ui")]
    pub(crate) fn has_unflushed_edits(&self) -> bool {
        self.pending_settings.is_some()
            || self.pending_routing.is_some()
            || !self.settings_writes_in_flight.is_empty()
            || !self.routing_writes_in_flight.is_empty()
    }

    pub(crate) fn has_dirty_drafts(&self) -> bool {
        #[cfg(any(test, feature = "gtk-ui"))]
        if self.pending_settings.is_some() {
            return true;
        }
        self.pending_routing.is_some()
            || !self.settings_writes_in_flight.is_empty()
            || !self.routing_writes_in_flight.is_empty()
            || self.settings_save_error.is_some()
            || self.routing_save_error.is_some()
    }

    pub(crate) fn routing_write_allowed(&self) -> bool {
        self.persistence_flush.is_none() && self.settings_flush_wait.is_none() && !self.pending_exit
    }

    pub(crate) fn stage_routing(&mut self, draft: RoutingDraft) -> RoutingEdit {
        if self.persistence_flush == Some(PersistenceKind::Connect) && !self.pending_exit {
            self.pending_routing = Some(draft);
            return RoutingEdit::Deferred;
        }
        if !self.routing_write_allowed() {
            return RoutingEdit::RestoreCommitted;
        }
        if !self.routing_writes_in_flight.is_empty() {
            self.pending_routing = Some(draft);
            return RoutingEdit::Deferred;
        }
        RoutingEdit::Save(draft)
    }

    pub(crate) fn begin_routing_write(&mut self) -> u64 {
        let seq = self.next_settings_seq();
        self.routing_writes_in_flight.insert(seq);
        seq
    }

    pub(crate) fn finish_routing_write(&mut self, seq: u64, error: Option<&str>) -> bool {
        self.routing_writes_in_flight.remove(&seq);
        if seq <= self.routing_receipt_seq {
            return false;
        }
        self.routing_receipt_seq = seq;
        self.routing_save_error = error.map(str::to_owned);
        true
    }

    pub(crate) fn take_ready_routing(&mut self) -> Option<RoutingDraft> {
        if self.routing_writes_in_flight.is_empty() {
            self.pending_routing.take()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "gtk-ui")]
    use crate::workspace::SettingsBaseline;

    #[test]
    fn debounce_ignores_timer_from_closed_dialog() {
        let mut desktop = Desktop::new(AppSettings::default());
        let settings = AppSettings::default();
        desktop.stage_settings(PendingSettings {
            dialog_id: 2,
            revision: 1,
            #[cfg(feature = "gtk-ui")]
            baseline: SettingsBaseline::new(&settings),
            #[cfg(feature = "gtk-ui")]
            settings,
        });
        let _ = settings;

        assert!(desktop.settings_timer_elapsed(1, 1).is_none());
        assert!(desktop.settings_timer_elapsed(2, 1).is_some());
        assert!(desktop.settings_timer_elapsed(2, 1).is_none());
    }

    #[test]
    fn snapped_settings_do_not_regress_when_receipts_arrive_in_reverse_order() {
        let mut desktop = Desktop::new(AppSettings::default());
        let earlier = desktop.begin_settings_write();
        let later = desktop.begin_settings_write();
        let latest = AppSettings {
            notifications_enabled: !desktop.settings.notifications_enabled,
            ..desktop.settings.clone()
        };
        let old = desktop.settings.clone();

        assert!(desktop.adopt_committed_settings(later, &latest));
        assert!(!desktop.adopt_committed_settings(earlier, &old));
        assert_eq!(desktop.settings, latest);
    }

    #[test]
    fn older_failure_cannot_restore_reopened_editor_or_block_quit_after_success() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.preferences_dialog_id = 2;
        let older = desktop.begin_settings_write();
        let newer = desktop.begin_settings_write();
        desktop.finish_settings_write(newer);
        desktop.note_settings_saved(newer);
        desktop.finish_settings_write(older);

        assert!(!desktop.note_settings_failed(older, "failed"));
        assert_eq!(desktop.rejected_edit_revision(Some((1, 1))), None);
        assert_eq!(desktop.rejected_edit_revision(Some((2, 1))), Some(1));
        let through = desktop.begin_workspace_barrier(PersistenceKind::Quit);
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Quit, through, None),
            FlushDecision::Quit
        );
    }

    #[test]
    fn quit_waits_for_failed_receipt_after_restart_barrier() {
        let mut desktop = Desktop::new(AppSettings::default());
        let seq = desktop.begin_settings_write();
        let through = desktop.begin_workspace_barrier(PersistenceKind::Restart);
        desktop.pending_exit = true;
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Restart, through, None),
            FlushDecision::Wait
        );
        assert!(desktop.flush_will_report_failure(seq));

        desktop.finish_settings_write(seq);
        assert!(desktop.note_settings_failed(seq, "write failed"));
        assert_eq!(
            desktop.resume_deferred_flush(),
            FlushDecision::Unsaved {
                workspace: None,
                settings: Some("write failed".into()),
                routing: None,
            }
        );
        assert!(!desktop.pending_exit);
        assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Wait);
    }

    #[test]
    fn newer_metadata_snapshot_does_not_clear_failed_edit() {
        let mut desktop = Desktop::new(AppSettings::default());
        let edit = desktop.begin_settings_write();
        let metadata = desktop.next_settings_seq();
        let snapshot = desktop.settings.clone();
        assert!(desktop.adopt_committed_settings(metadata, &snapshot));

        desktop.finish_settings_write(edit);
        assert!(desktop.note_settings_failed(edit, "edit failed"));
        let through = desktop.begin_workspace_barrier(PersistenceKind::Quit);
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Quit, through, None),
            FlushDecision::Unsaved {
                workspace: None,
                settings: Some("edit failed".into()),
                routing: None,
            }
        );
    }

    #[test]
    fn quit_waits_for_a_routing_draft_drained_into_the_barrier() {
        let mut desktop = Desktop::new(AppSettings::default());
        let earlier = desktop.begin_routing_write();
        assert!(matches!(
            desktop.stage_routing(RoutingDraft {
                #[cfg(feature = "gtk-ui")]
                dialog_id: 1,
                revision: 1,
                rules: RoutingRuleSet::default(),
            }),
            RoutingEdit::Deferred
        ));
        assert!(desktop.pending_routing.take().is_some());
        let flushed = desktop.begin_routing_write();
        let through = desktop.begin_workspace_barrier(PersistenceKind::Quit);
        assert_eq!(through, Some(flushed));
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Quit, through, None),
            FlushDecision::Wait
        );

        assert!(desktop.finish_routing_write(flushed, Some("routing write failed")));
        assert!(desktop.flush_will_report_failure(flushed));
        assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Wait);
        assert!(!desktop.finish_routing_write(earlier, None));
        assert_eq!(
            desktop.resume_deferred_flush(),
            FlushDecision::Unsaved {
                workspace: None,
                settings: None,
                routing: Some("routing write failed".into()),
            }
        );
    }

    #[test]
    fn newer_routing_success_supersedes_an_older_failed_receipt() {
        let mut desktop = Desktop::new(AppSettings::default());
        let earlier = desktop.begin_routing_write();
        let flushed = desktop.begin_routing_write();
        let through = desktop.begin_workspace_barrier(PersistenceKind::Restart);
        assert!(desktop.finish_routing_write(flushed, None));
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Restart, through, None),
            FlushDecision::Wait
        );
        assert!(!desktop.finish_routing_write(earlier, Some("superseded")));
        assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Restart);
    }

    #[test]
    fn successful_routing_reset_clears_the_failed_write_before_quit() {
        let mut desktop = Desktop::new(AppSettings::default());
        let save = desktop.begin_routing_write();
        assert!(desktop.finish_routing_write(save, Some("routing write failed")));
        assert!(desktop.routing_write_allowed());
        let reset = desktop.begin_routing_write();
        let through = desktop.begin_workspace_barrier(PersistenceKind::Quit);

        assert!(!desktop.routing_write_allowed());
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Quit, through, None),
            FlushDecision::Wait
        );
        assert!(desktop.finish_routing_write(reset, None));
        assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Quit);
    }

    #[test]
    fn quit_reports_both_failed_edits_after_the_barrier() {
        let mut desktop = Desktop::new(AppSettings::default());
        let routing = desktop.begin_routing_write();
        let settings = desktop.begin_settings_write();
        let through = desktop.begin_workspace_barrier(PersistenceKind::Quit);
        assert_eq!(
            desktop.workspace_barrier_resolved(PersistenceKind::Quit, through, None),
            FlushDecision::Wait
        );
        desktop.finish_settings_write(settings);
        assert!(desktop.note_settings_failed(settings, "settings write failed"));
        assert_eq!(desktop.resume_deferred_flush(), FlushDecision::Wait);
        assert!(desktop.finish_routing_write(routing, Some("routing write failed")));
        assert_eq!(
            desktop.resume_deferred_flush(),
            FlushDecision::Unsaved {
                workspace: None,
                settings: Some("settings write failed".into()),
                routing: Some("routing write failed".into()),
            }
        );
    }

    #[test]
    fn dirty_drafts_and_failed_writes_block_unsolicited_snapshot_settings() {
        let mut desktop = Desktop::new(AppSettings::default());
        let committed = AppSettings {
            notifications_enabled: !desktop.settings.notifications_enabled,
            ..desktop.settings.clone()
        };

        desktop.pending_routing = Some(RoutingDraft {
            #[cfg(feature = "gtk-ui")]
            dialog_id: 1,
            revision: 1,
            rules: RoutingRuleSet::default(),
        });
        assert!(!desktop.apply_snapshot_settings(&committed));
        assert_eq!(desktop.settings, AppSettings::default());
        desktop.pending_routing = None;

        desktop.stage_settings(PendingSettings {
            dialog_id: 2,
            revision: 1,
            #[cfg(feature = "gtk-ui")]
            settings: desktop.settings.clone(),
            #[cfg(feature = "gtk-ui")]
            baseline: SettingsBaseline::new(&desktop.settings),
        });
        assert!(!desktop.apply_snapshot_settings(&committed));
        assert_eq!(desktop.settings, AppSettings::default());
        desktop.pending_settings = None;

        let seq = desktop.begin_settings_write();
        desktop.finish_settings_write(seq);
        assert!(desktop.note_settings_failed(seq, "disk full"));
        assert!(!desktop.apply_snapshot_settings(&committed));
        assert_eq!(desktop.settings, AppSettings::default());

        let retry = desktop.begin_settings_write();
        desktop.finish_settings_write(retry);
        desktop.note_settings_saved(retry);
        assert!(desktop.apply_snapshot_settings(&committed));
        assert_eq!(desktop.settings, committed);
    }

    #[test]
    fn flush_reports_failed_edits_without_consuming_markers() {
        let mut desktop = Desktop::new(AppSettings::default());
        let settings = desktop.begin_settings_write();
        desktop.finish_settings_write(settings);
        assert!(desktop.note_settings_failed(settings, "settings failed"));
        let routing = desktop.begin_routing_write();
        assert!(desktop.finish_routing_write(routing, Some("routing failed")));

        assert_eq!(
            desktop.resume_flush(PersistenceKind::Quit, None),
            FlushDecision::Unsaved {
                workspace: None,
                settings: Some("settings failed".into()),
                routing: Some("routing failed".into()),
            }
        );
        assert!(desktop.settings_save_error.is_some());
        assert_eq!(
            desktop.routing_save_error.as_deref(),
            Some("routing failed")
        );

        let routing_retry = desktop.begin_routing_write();
        assert!(desktop.finish_routing_write(routing_retry, None));
        assert_eq!(desktop.routing_save_error, None);
        assert_eq!(
            desktop.resume_flush(PersistenceKind::Quit, None),
            FlushDecision::Unsaved {
                workspace: None,
                settings: Some("settings failed".into()),
                routing: None,
            }
        );
        assert!(desktop.settings_save_error.is_some());
    }
}
