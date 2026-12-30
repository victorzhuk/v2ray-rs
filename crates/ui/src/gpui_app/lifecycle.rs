//! Window, tray, D-Bus activation, host-loss recovery, and signal/quit
//! lifecycle state machine for the GPUI frontend.

use crate::desktop::runner::MAX_LOG_LINES;
use crate::desktop::{Desktop, QuitEffect, QuitPlan, QuitRequest};

/// Window presentation state owned at application lifetime so hiding or
/// recreating a window never drops the controller, active session, or drafts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowPhase {
    Visible,
    Opening,
    Hidden,
    Quitting,
}

/// View-local drafts and layout state preserved across hide/recreate cycles.
/// Sensitive fields are automatically remasked and config preview reveal is
/// reset whenever the window is recreated.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellDrafts {
    pub split_ratio: f32,
    pub selected_source_index: usize,
    pub draft_note: String,
    pub sensitive_secret: String,
    pub sensitive_revealed: bool,
    pub preview_revealed: bool,
    pub has_unsaved_edit: bool,
    pub failed_save_error: Option<String>,
}

impl Default for ShellDrafts {
    fn default() -> Self {
        Self {
            split_ratio: 0.6,
            selected_source_index: 0,
            draft_note: String::new(),
            sensitive_secret: String::new(),
            sensitive_revealed: false,
            preview_revealed: false,
            has_unsaved_edit: false,
            failed_save_error: None,
        }
    }
}

impl ShellDrafts {
    /// Called on window recreation after a hide or host-loss restore: preserves
    /// in-memory edits and split layout while remasking secrets and preview.
    pub fn on_window_recreated(&mut self) {
        self.sensitive_revealed = false;
        self.preview_revealed = false;
    }

    pub fn needs_user_attention(&self) -> bool {
        self.has_unsaved_edit || self.failed_save_error.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseDecision {
    Hide,
    StartQuit,
    KeepVisibleForAttention,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenDecision {
    /// Already visible: focus/raise existing window (with optional activation token).
    FocusExisting(Option<String>),
    /// Already opening: coalesce onto the in-flight `open_window` task.
    CoalesceInFlight,
    /// Transitioned to `Opening`: caller should spawn exactly one `open_window` task.
    SpawnOpenWindow(Option<String>),
    /// App is quitting and does not need recovery presentation.
    IgnoreQuitting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReopenFailureDecision {
    /// Schedule one bounded automatic retry after a short delay.
    RetryOnce { diagnostic: String },
    /// Bounded retry exhausted while cleanup or unsaved edits still need the
    /// user: keep controller/journal alive and wait for renewed activation or
    /// restored tray host.
    RetainForRenewedActivation { diagnostic: String },
    /// No pending edit, failed write, or cleanup requires the user: request
    /// orderly shutdown rather than hanging invisible.
    OrderlyShutdown { diagnostic: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalOutcome {
    AwaitShutdown,
    StartQuitFlush,
    ForceExit,
}

/// Application-lifetime coordinator governing GPUI window presentation, tray
/// host presence, bounded reopen retries, and orderly quit.
#[derive(Debug, Clone)]
pub struct WindowLifecycle {
    pub phase: WindowPhase,
    pub minimize_to_tray: bool,
    pub tray_service_active: bool,
    pub tray_host_registered: bool,
    pub pending_activation: Option<String>,
    pub reopen_retry_used: bool,
    pub last_diagnostic: Option<String>,
    pub open_window_count: usize,
    pub drafts: ShellDrafts,
}

impl Default for WindowLifecycle {
    fn default() -> Self {
        Self::new(true, false, false)
    }
}

impl WindowLifecycle {
    pub fn new(
        minimize_to_tray: bool,
        tray_service_active: bool,
        tray_host_registered: bool,
    ) -> Self {
        Self {
            phase: WindowPhase::Visible,
            minimize_to_tray,
            tray_service_active,
            tray_host_registered,
            pending_activation: None,
            reopen_retry_used: false,
            last_diagnostic: None,
            open_window_count: 1,
            drafts: ShellDrafts::default(),
        }
    }

    pub fn can_hide_to_tray(&self, desktop: &Desktop) -> bool {
        self.minimize_to_tray
            && self.tray_service_active
            && self.tray_host_registered
            && !desktop.pending_exit
            && !desktop.exit_issued
    }

    /// Evaluates a window close request after asynchronously probing
    /// `StatusNotifierWatcher.IsStatusNotifierHostRegistered`.
    pub fn on_close_requested(
        &mut self,
        desktop: &Desktop,
        host_registered_now: bool,
    ) -> CloseDecision {
        self.tray_host_registered = host_registered_now;
        if self.pending_activation.is_some() {
            return CloseDecision::KeepVisibleForAttention;
        }
        if desktop.cleanup_pending || self.drafts.failed_save_error.is_some() {
            if self.can_hide_to_tray(desktop) {
                self.phase = WindowPhase::Hidden;
                return CloseDecision::Hide;
            }
            return CloseDecision::StartQuit;
        }
        if self.can_hide_to_tray(desktop) {
            self.phase = WindowPhase::Hidden;
            CloseDecision::Hide
        } else {
            self.phase = WindowPhase::Quitting;
            CloseDecision::StartQuit
        }
    }

    /// Handles "Open Main Window" from tray, D-Bus `Activate`, or tray host loss.
    pub fn request_present(&mut self, activation_token: Option<String>) -> OpenDecision {
        if self.phase == WindowPhase::Quitting {
            return OpenDecision::IgnoreQuitting;
        }
        if let Some(token) = &activation_token {
            self.pending_activation = Some(token.clone());
        }
        match self.phase {
            WindowPhase::Visible => OpenDecision::FocusExisting(self.pending_activation.take()),
            WindowPhase::Opening => OpenDecision::CoalesceInFlight,
            WindowPhase::Hidden => {
                self.phase = WindowPhase::Opening;
                self.reopen_retry_used = false;
                OpenDecision::SpawnOpenWindow(self.pending_activation.take())
            }
            WindowPhase::Quitting => unreachable!("quitting was handled above"),
        }
    }

    /// Forces presentation when a hidden quit encounters an unresolved write or
    /// cleanup failure that requires user attention.
    pub fn present_for_recovery(&mut self) -> OpenDecision {
        match self.phase {
            WindowPhase::Visible => OpenDecision::FocusExisting(None),
            WindowPhase::Opening => OpenDecision::CoalesceInFlight,
            WindowPhase::Hidden | WindowPhase::Quitting => {
                self.phase = WindowPhase::Opening;
                self.reopen_retry_used = false;
                OpenDecision::SpawnOpenWindow(None)
            }
        }
    }

    /// Marks presentation complete when the existing window handle accepts
    /// activation without being recreated.
    pub fn on_window_activated(&mut self) {
        if self.phase == WindowPhase::Quitting {
            return;
        }
        self.phase = WindowPhase::Visible;
        self.reopen_retry_used = false;
        self.pending_activation = None;
        self.last_diagnostic = None;
    }

    /// Records that a visible window handle no longer accepts updates, so the
    /// next present decision can request a fresh window.
    pub fn on_window_lost(&mut self) {
        if self.phase == WindowPhase::Visible {
            self.phase = WindowPhase::Hidden;
        }
    }

    pub fn on_window_opened(&mut self) {
        self.on_window_activated();
        self.open_window_count += 1;
        self.drafts.on_window_recreated();
    }

    pub fn on_tray_host_lost(&mut self) -> OpenDecision {
        self.tray_host_registered = false;
        if self.phase == WindowPhase::Hidden {
            self.request_present(None)
        } else {
            OpenDecision::FocusExisting(None)
        }
    }

    pub fn on_tray_host_restored(&mut self) -> Option<OpenDecision> {
        self.tray_host_registered = true;
        if self.phase == WindowPhase::Hidden && self.last_diagnostic.is_some() {
            Some(self.request_present(None))
        } else {
            None
        }
    }

    /// Called when `open_window` fails (for example after display/renderer loss
    /// while hidden). Never forces exit while cleanup or unsaved edits require
    /// attention.
    pub fn on_reopen_failed(&mut self, error: &str, desktop: &Desktop) -> ReopenFailureDecision {
        self.phase = WindowPhase::Hidden;
        let diagnostic = format!("failed to reopen main window: {error}");
        self.last_diagnostic = Some(diagnostic.clone());

        let needs_attention = desktop.cleanup_pending
            || desktop.settings_save_error.is_some()
            || desktop.routing_save_error.is_some()
            || self.drafts.needs_user_attention();

        if !self.tray_host_registered && !self.reopen_retry_used {
            self.reopen_retry_used = true;
            self.phase = WindowPhase::Opening;
            return ReopenFailureDecision::RetryOnce { diagnostic };
        }

        if needs_attention {
            ReopenFailureDecision::RetainForRenewedActivation { diagnostic }
        } else {
            self.phase = WindowPhase::Quitting;
            ReopenFailureDecision::OrderlyShutdown { diagnostic }
        }
    }

    /// Routes window Quit, tray Quit, and SIGINT/SIGTERM/SIGHUP through the
    /// shared `Desktop` controller.
    pub fn on_quit_signal(&mut self, desktop: &mut Desktop, from_signal: bool) -> SignalOutcome {
        match desktop.request_quit(from_signal) {
            QuitRequest::Force => SignalOutcome::ForceExit,
            QuitRequest::Await => {
                self.phase = WindowPhase::Quitting;
                SignalOutcome::AwaitShutdown
            }
            QuitRequest::Flush => {
                self.phase = WindowPhase::Quitting;
                SignalOutcome::StartQuitFlush
            }
        }
    }

    /// Evaluates whether the application may finally invoke `cx.quit()`.
    pub fn evaluate_finish_quit(&mut self, desktop: &mut Desktop) -> QuitEffect {
        let effect = desktop.finish_quit();
        if matches!(&effect, QuitEffect::Proceed(QuitPlan::Exit)) {
            self.phase = WindowPhase::Quitting;
        }
        effect
    }
}

/// Bounded log buffer used by the GPUI shell view. Clearing the view discards
/// displayed lines without touching persisted `backend.log` files on disk.
#[derive(Debug, Clone, Default)]
pub struct BoundedLogView {
    lines: std::collections::VecDeque<String>,
    pub running: bool,
    pub total_appended: usize,
    pub dropped_total: usize,
    tail_revision: usize,
}

impl BoundedLogView {
    pub fn append_batch(&mut self, batch: impl IntoIterator<Item = String>) {
        let mut appended = false;
        for line in batch {
            if self.lines.len() == MAX_LOG_LINES {
                self.lines.pop_front();
                self.dropped_total += 1;
            }
            self.lines.push_back(line);
            self.total_appended += 1;
            appended = true;
        }
        if appended {
            self.tail_revision = self.tail_revision.wrapping_add(1);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.tail_revision = self.tail_revision.wrapping_add(1);
    }

    pub fn tail_revision(&self) -> usize {
        self.tail_revision
    }

    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn lines(&self) -> &std::collections::VecDeque<String> {
        &self.lines
    }

    #[cfg(test)]
    pub fn first(&self) -> Option<&str> {
        self.lines.front().map(String::as_str)
    }

    #[cfg(test)]
    pub fn last(&self) -> Option<&str> {
        self.lines.back().map(String::as_str)
    }

    pub fn shows_stopped_indicator(&self) -> bool {
        !self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{ProcessState, SessionStatus};
    use v2ray_rs_core::models::AppSettings;

    #[test]
    fn close_hides_only_when_minimize_tray_and_host_are_all_present() {
        let desktop = Desktop::new(AppSettings::default());

        let mut no_host = WindowLifecycle::new(true, true, false);
        assert_eq!(
            no_host.on_close_requested(&desktop, false),
            CloseDecision::StartQuit
        );
        assert_eq!(no_host.phase, WindowPhase::Quitting);

        let mut with_host = WindowLifecycle::new(true, true, true);
        assert_eq!(
            with_host.on_close_requested(&desktop, true),
            CloseDecision::Hide
        );
        assert_eq!(with_host.phase, WindowPhase::Hidden);

        let mut disabled = WindowLifecycle::new(false, true, true);
        assert_eq!(
            disabled.on_close_requested(&desktop, true),
            CloseDecision::StartQuit
        );
    }

    #[test]
    fn overlapping_tray_restore_and_dbus_activation_open_exactly_one_window() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, true);
        lc.drafts.draft_note = "unsaved edit".to_string();
        lc.drafts.sensitive_secret = "super-secret-uuid".to_string();
        lc.drafts.sensitive_revealed = true;
        lc.drafts.preview_revealed = true;
        lc.drafts.split_ratio = 0.72;

        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(
            lc.request_present(Some("tok-1".into())),
            OpenDecision::SpawnOpenWindow(Some("tok-1".into()))
        );
        assert_eq!(
            lc.request_present(Some("tok-2".into())),
            OpenDecision::CoalesceInFlight
        );
        lc.on_window_opened();

        assert_eq!(lc.phase, WindowPhase::Visible);
        assert_eq!(lc.open_window_count, 2);
        assert_eq!(lc.drafts.draft_note, "unsaved edit");
        assert_eq!(lc.drafts.sensitive_secret, "super-secret-uuid");
        assert!(!lc.drafts.sensitive_revealed);
        assert!(!lc.drafts.preview_revealed);
        assert!((lc.drafts.split_ratio - 0.72).abs() < f32::EPSILON);
    }

    #[test]
    fn host_loss_and_failed_reopen_during_cleanup_retain_recovery_for_renewed_activation() {
        let mut desktop = Desktop::new(AppSettings::default());
        let status = SessionStatus {
            generation: 1,
            state: ProcessState::Running,
            ..SessionStatus::default()
        };
        let _ = desktop.apply_session_status(&status);
        let generation = desktop.connection_generation;
        assert!(desktop.accept_cleanup_failure(generation, "nft rule removal failed", false));

        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);

        assert_eq!(lc.on_tray_host_lost(), OpenDecision::SpawnOpenWindow(None));
        assert!(matches!(
            lc.on_reopen_failed("display disconnected", &desktop),
            ReopenFailureDecision::RetryOnce { .. }
        ));
        assert!(matches!(
            lc.on_reopen_failed("display still down", &desktop),
            ReopenFailureDecision::RetainForRenewedActivation { .. }
        ));
        assert!(desktop.cleanup_pending);
        assert!(lc.last_diagnostic.is_some());

        assert_eq!(
            lc.request_present(Some("renewed".into())),
            OpenDecision::SpawnOpenWindow(Some("renewed".into()))
        );
        lc.on_window_opened();
        assert_eq!(lc.phase, WindowPhase::Visible);
        assert!(desktop.cleanup_pending);
    }

    #[test]
    fn failed_reopen_when_idle_requests_orderly_shutdown() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(lc.on_tray_host_lost(), OpenDecision::SpawnOpenWindow(None));
        assert!(matches!(
            lc.on_reopen_failed("gpu lost", &desktop),
            ReopenFailureDecision::RetryOnce { .. }
        ));
        assert!(matches!(
            lc.on_reopen_failed("gpu lost", &desktop),
            ReopenFailureDecision::OrderlyShutdown { .. }
        ));
        assert_eq!(lc.phase, WindowPhase::Quitting);
    }

    #[test]
    fn hidden_quit_with_cleanup_failure_detaches_and_leaves_cleanup_with_daemon() {
        let mut desktop = Desktop::new(AppSettings::default());
        desktop.apply_bridge_event(crate::desktop::BridgeEvent::Phase(
            crate::desktop::BridgePhase::Ready,
        ));
        let status = SessionStatus {
            generation: 1,
            state: ProcessState::Running,
            ..SessionStatus::default()
        };
        let _ = desktop.apply_session_status(&status);
        let generation = desktop.connection_generation;
        assert!(desktop.accept_cleanup_failure(generation, "helper failed", false));

        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(lc.phase, WindowPhase::Hidden);

        // Cleanup retry remains available while the GUI stays attached.
        assert!(desktop.request_cleanup_retry());
        let _ = desktop.recovery_finished(false);
        assert!(desktop.cleanup_pending);
        assert_eq!(desktop.cleanup_error.as_deref(), Some("helper failed"));

        assert_eq!(
            lc.on_quit_signal(&mut desktop, false),
            SignalOutcome::StartQuitFlush
        );
        assert_eq!(
            lc.evaluate_finish_quit(&mut desktop),
            QuitEffect::Proceed(QuitPlan::Exit)
        );
        assert_eq!(lc.phase, WindowPhase::Quitting);
        // Quit detaches the GUI; cleanup stays pending with the daemon.
        assert!(desktop.exit_issued);
        assert!(desktop.cleanup_pending);
        assert_eq!(desktop.cleanup_error.as_deref(), Some("helper failed"));
        assert!(desktop.runner_gate().1);
        assert!(!desktop.request_cleanup_retry());
    }

    #[test]
    fn repeated_signal_forces_exit_while_first_requests_flush() {
        let mut desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(false, false, false);
        assert_eq!(
            lc.on_quit_signal(&mut desktop, true),
            SignalOutcome::StartQuitFlush
        );
        assert_eq!(
            lc.on_quit_signal(&mut desktop, true),
            SignalOutcome::ForceExit
        );
    }

    #[test]
    fn view_reports_dropped_lines_at_capacity() {
        let mut logs = BoundedLogView::default();
        logs.append_batch((0..MAX_LOG_LINES + 5).map(|i| i.to_string()));
        assert_eq!(logs.len(), MAX_LOG_LINES);
        assert_eq!(logs.dropped_total, 5);
        assert_eq!(logs.first(), Some("5"));
    }

    #[test]
    fn bounded_log_view_retains_10000_lines_across_stop_and_clear() {
        let mut logs = BoundedLogView::default();
        logs.set_running(true);
        logs.append_batch((0..10_001).map(|i| format!("line-{i}")));
        assert_eq!(logs.len(), MAX_LOG_LINES);
        assert_eq!(logs.first(), Some("line-1"));
        assert_eq!(logs.last(), Some("line-10000"));
        assert!(!logs.shows_stopped_indicator());

        logs.set_running(false);
        assert!(logs.shows_stopped_indicator());
        assert_eq!(logs.len(), MAX_LOG_LINES);

        logs.clear();
        assert!(logs.is_empty());
        assert!(logs.shows_stopped_indicator());

        logs.set_running(true);
        logs.append_batch(["fresh-0".to_string()]);
        assert!(!logs.shows_stopped_indicator());
        assert_eq!(logs.len(), 1);
        assert_eq!(logs.first(), Some("fresh-0"));
    }

    #[test]
    fn present_after_window_removal_spawns_exactly_one_open() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(
            lc.request_present(None),
            OpenDecision::SpawnOpenWindow(None)
        );
        lc.on_window_opened();
        assert_eq!(lc.phase, WindowPhase::Visible);
        assert_eq!(lc.open_window_count, 2);
    }

    #[test]
    fn two_presents_while_reopening_coalesce_into_one_open() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(
            lc.request_present(None),
            OpenDecision::SpawnOpenWindow(None)
        );
        assert_eq!(lc.request_present(None), OpenDecision::CoalesceInFlight);
        assert_eq!(lc.open_window_count, 1);
        lc.on_window_opened();
        assert_eq!(lc.open_window_count, 2);
    }

    #[test]
    fn recovery_presentation_marks_a_live_window_visible_after_activation() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(
            lc.present_for_recovery(),
            OpenDecision::SpawnOpenWindow(None)
        );
        assert_eq!(lc.phase, WindowPhase::Opening);
        lc.on_window_activated();
        assert_eq!(lc.phase, WindowPhase::Visible);
        assert_eq!(lc.open_window_count, 1);

        lc.on_window_lost();
        assert_eq!(lc.phase, WindowPhase::Hidden);
        assert_eq!(
            lc.present_for_recovery(),
            OpenDecision::SpawnOpenWindow(None)
        );
        assert_eq!(lc.phase, WindowPhase::Opening);
    }

    #[test]
    fn retry_reopen_coalesces_renewed_activation() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, false);
        lc.phase = WindowPhase::Hidden;
        assert_eq!(
            lc.request_present(None),
            OpenDecision::SpawnOpenWindow(None)
        );
        assert!(matches!(
            lc.on_reopen_failed("display disconnected", &desktop),
            ReopenFailureDecision::RetryOnce { .. }
        ));
        assert_eq!(lc.phase, WindowPhase::Opening);
        assert_eq!(
            lc.request_present(Some("renewed".into())),
            OpenDecision::CoalesceInFlight
        );
        assert_eq!(lc.pending_activation.as_deref(), Some("renewed"));
    }

    #[test]
    fn activation_during_quitting_is_ignored_without_retaining_a_token() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(false, false, false);
        assert_eq!(
            lc.on_close_requested(&desktop, false),
            CloseDecision::StartQuit
        );
        assert_eq!(lc.phase, WindowPhase::Quitting);

        assert_eq!(
            lc.request_present(Some("late-token".into())),
            OpenDecision::IgnoreQuitting
        );
        assert_eq!(lc.phase, WindowPhase::Quitting);
        assert!(lc.pending_activation.is_none());
        assert_eq!(
            lc.on_close_requested(&desktop, false),
            CloseDecision::StartQuit
        );

        lc.on_window_activated();
        assert_eq!(lc.phase, WindowPhase::Quitting);

        assert_eq!(
            lc.present_for_recovery(),
            OpenDecision::SpawnOpenWindow(None)
        );
        assert_eq!(lc.phase, WindowPhase::Opening);
        lc.on_window_opened();
        assert_eq!(lc.phase, WindowPhase::Visible);
    }

    #[test]
    fn tray_host_loss_while_hidden_presents_the_window() {
        let desktop = Desktop::new(AppSettings::default());
        let mut lc = WindowLifecycle::new(true, true, true);
        assert_eq!(lc.on_close_requested(&desktop, true), CloseDecision::Hide);
        assert_eq!(lc.on_tray_host_lost(), OpenDecision::SpawnOpenWindow(None));
        assert!(!lc.tray_host_registered);
        lc.on_window_opened();
        assert_eq!(lc.on_tray_host_restored(), None);
        assert!(lc.tray_host_registered);
    }
}
