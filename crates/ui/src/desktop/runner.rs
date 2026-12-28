use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::runtime::Handle;
use v2ray_rs_process::session::SessionStopError;
use v2ray_rs_process::session::{EventSender, SessionEvent};
use v2ray_rs_process::{ProcessState, StopReason};
use v2ray_rs_tray::TrayAction;

pub(crate) const MAX_LOG_LINES: usize = 10_000;

#[derive(Clone, Default)]
pub struct LogDelivery(Arc<Mutex<LogTail>>);

#[derive(Default)]
struct LogTail {
    generation: Option<u64>,
    lines: VecDeque<String>,
    unsent: usize,
    dropped: u64,
    painted_evicted: u64,
    reset: bool,
    paint_pending: bool,
}

pub(crate) struct LogUpdate {
    pub(crate) replace: bool,
    pub(crate) lines: Vec<String>,
    #[cfg(any(test, feature = "gpui-ui"))]
    pub(crate) dropped: u64,
}

impl LogDelivery {
    fn begin(&self, generation: u64) -> bool {
        let mut tail = self.0.lock().unwrap();
        tail.generation = Some(generation);
        tail.lines.clear();
        tail.unsent = 0;
        tail.dropped = 0;
        tail.painted_evicted = 0;
        tail.reset = true;
        !std::mem::replace(&mut tail.paint_pending, true)
    }

    fn append(&self, generation: u64, lines: Vec<String>, dropped: u64) -> bool {
        let mut tail = self.0.lock().unwrap();
        if tail.generation != Some(generation) || (lines.is_empty() && dropped == 0) {
            return false;
        }
        for line in lines {
            if tail.lines.len() == MAX_LOG_LINES {
                tail.lines.pop_front();
                if tail.unsent == MAX_LOG_LINES {
                    tail.unsent -= 1;
                    tail.dropped += 1;
                } else {
                    tail.painted_evicted += 1;
                }
            }
            tail.lines.push_back(line);
            tail.unsent += 1;
        }
        tail.dropped += dropped;
        !std::mem::replace(&mut tail.paint_pending, true)
    }

    pub(crate) fn take_update(&self) -> LogUpdate {
        let mut tail = self.0.lock().unwrap();
        let replace = std::mem::take(&mut tail.reset) || tail.unsent == MAX_LOG_LINES;
        let unsent = std::mem::take(&mut tail.unsent);
        let lines = tail
            .lines
            .iter()
            .skip(tail.lines.len() - unsent)
            .cloned()
            .collect();
        let mut dropped = std::mem::take(&mut tail.dropped);
        let painted_evicted = std::mem::take(&mut tail.painted_evicted);
        if replace {
            dropped += painted_evicted;
        }
        #[cfg(not(any(test, feature = "gpui-ui")))]
        let _ = dropped;
        tail.paint_pending = false;
        LogUpdate {
            replace,
            lines,
            #[cfg(any(test, feature = "gpui-ui"))]
            dropped,
        }
    }

    pub(crate) fn clear(&self) {
        let mut tail = self.0.lock().unwrap();
        tail.lines.clear();
        tail.unsent = 0;
        tail.dropped = 0;
        tail.painted_evicted = 0;
        tail.reset = false;
    }
}

const TRAY_ORDINARY_CAPACITY: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TrayInput {
    Connect,
    Disconnect(Option<u64>),
    ShowWindow,
    HostLost,
    HostRestored,
    Quit,
    Saturated,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TrayAdmission {
    Accepted,
    Pending,
    Blocked,
    Saturated,
}

type StopHandler = Box<dyn Fn(StopReason) -> Result<(), SessionStopError> + Send + Sync>;
type WakeTray = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct TrayInbox {
    queue: VecDeque<TrayInput>,
    wake: Option<WakeTray>,
    saturated: bool,
}

impl TrayInbox {
    fn ready(&self) -> bool {
        !self.queue.is_empty() || self.saturated
    }

    fn wake_front(&self) {
        if self.ready()
            && let Some(wake) = &self.wake
        {
            wake();
        }
    }

    fn accepts(&mut self, input: TrayInput) -> TrayAdmission {
        match input {
            TrayInput::Disconnect(_) => {
                if self.queue.contains(&input) {
                    return TrayAdmission::Pending;
                }
                // A stop from an older tray snapshot cannot target a replacement session.
                self.queue
                    .retain(|entry| !matches!(entry, TrayInput::Disconnect(_)));
                TrayAdmission::Accepted
            }
            TrayInput::Quit | TrayInput::HostLost | TrayInput::HostRestored
                if self.queue.contains(&input) =>
            {
                TrayAdmission::Pending
            }
            TrayInput::Connect | TrayInput::ShowWindow if self.queue.back() == Some(&input) => {
                TrayAdmission::Pending
            }
            TrayInput::Connect | TrayInput::ShowWindow
                if self
                    .queue
                    .iter()
                    .filter(|entry| matches!(entry, TrayInput::Connect | TrayInput::ShowWindow))
                    .count()
                    == TRAY_ORDINARY_CAPACITY =>
            {
                self.saturated = true;
                TrayAdmission::Saturated
            }
            _ => TrayAdmission::Accepted,
        }
    }
}

#[derive(Default)]
struct SessionDelivery {
    generation: Option<u64>,
    stop: Option<StopHandler>,
    stop_sent: bool,
    may_stop: bool,
    cleanup_blocked: bool,
    controls_pending: usize,
}

impl SessionDelivery {
    fn request_stop(
        &mut self,
        generation: u64,
        reason: StopReason,
    ) -> Result<(), SessionStopError> {
        if self.generation != Some(generation) {
            return Err(SessionStopError::SessionGone);
        }
        if !self.stop_sent {
            self.stop.as_ref().ok_or(SessionStopError::SessionGone)?(reason)?;
            self.stop_sent = true;
        }
        Ok(())
    }

    fn forwarding(&mut self, generation: u64, event: &SessionEvent) {
        self.controls_pending += 1;
        if self.generation != Some(generation) {
            return;
        }
        match event {
            SessionEvent::CleanupPending(source, _)
            | SessionEvent::CleanupRecoveryRequired(source, _)
                if *source == generation =>
            {
                self.cleanup_blocked = true;
                self.may_stop = false;
            }
            SessionEvent::State(source, ProcessState::Stopped | ProcessState::Error(_), _)
                if *source == generation =>
            {
                self.stop = None;
                self.stop_sent = true;
                self.may_stop = false;
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct ServiceState {
    inbox: TrayInbox,
    session: SessionDelivery,
    shutting_down: bool,
}

#[derive(Clone, Default)]
pub struct ServiceRunner {
    logs: LogDelivery,
    state: Arc<Mutex<ServiceState>>,
}

impl ServiceRunner {
    pub(crate) fn logs(&self) -> LogDelivery {
        self.logs.clone()
    }

    pub(crate) fn set_tray_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        let mut state = self.state.lock().unwrap();
        state.inbox.wake = Some(Box::new(wake));
        state.inbox.wake_front();
    }

    pub(crate) fn take_tray_input(&self) -> Option<TrayInput> {
        let mut state = self.state.lock().unwrap();
        let input =
            state.inbox.queue.pop_front().or_else(|| {
                std::mem::take(&mut state.inbox.saturated).then_some(TrayInput::Saturated)
            });
        state.inbox.wake_front();
        input
    }

    pub(crate) fn submit_tray(&self, action: TrayAction) -> TrayAdmission {
        let mut state = self.state.lock().unwrap();
        let input = match action {
            TrayAction::Connect
                if state.session.cleanup_blocked
                    || state.shutting_down
                    || state.inbox.queue.contains(&TrayInput::Quit) =>
            {
                return TrayAdmission::Blocked;
            }
            TrayAction::Connect => TrayInput::Connect,
            TrayAction::Disconnect => TrayInput::Disconnect(state.session.generation),
            TrayAction::ShowWindow => TrayInput::ShowWindow,
            TrayAction::HostLost => TrayInput::HostLost,
            TrayAction::HostRestored => TrayInput::HostRestored,
            TrayAction::Quit => TrayInput::Quit,
        };
        let first = !state.inbox.ready();
        let admission = state.inbox.accepts(input);
        if admission != TrayAdmission::Accepted {
            return admission;
        }
        let may_stop = first
            && state.session.may_stop
            && !state.session.cleanup_blocked
            && state.session.controls_pending == 0
            && !state.shutting_down;
        state.inbox.queue.push_back(input);
        if first {
            // Queue the UI acknowledgement before the stop can produce terminal events.
            state.inbox.wake_front();
        }
        if may_stop
            && let TrayInput::Disconnect(Some(generation)) = input
            && let Err(error) = state.session.request_stop(generation, StopReason::UserStop)
        {
            log::warn!("tray stop request not delivered: {error:?}");
        }
        admission
    }

    #[cfg(feature = "gtk-ui")]
    pub(crate) fn suspend_early_stop(&self) {
        self.state.lock().unwrap().session.may_stop = false;
    }

    pub(crate) fn cleanup_blocks_connect(&self) -> bool {
        self.state.lock().unwrap().session.cleanup_blocked
    }

    pub(crate) fn set_controller_gate(
        &self,
        may_stop: bool,
        cleanup_blocked: bool,
        shutting_down: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        if cleanup_blocked || state.session.controls_pending == 0 {
            state.session.cleanup_blocked = cleanup_blocked;
        }
        state.session.may_stop = may_stop;
        state.shutting_down = shutting_down;
    }

    pub(crate) fn ack_control(&self) {
        self.state.lock().unwrap().session.controls_pending -= 1;
    }

    pub(crate) fn set_stop_handler(
        &self,
        generation: u64,
        stop: impl Fn(StopReason) -> Result<(), SessionStopError> + Send + Sync + 'static,
    ) {
        let mut state = self.state.lock().unwrap();
        if state.session.generation == Some(generation) {
            state.session.stop = Some(Box::new(stop));
        }
    }

    pub(crate) fn stop(&self, generation: u64, reason: StopReason) -> Result<(), SessionStopError> {
        let mut state = self.state.lock().unwrap();
        if state.session.generation == Some(generation) && state.session.cleanup_blocked {
            return Ok(());
        }
        state.session.request_stop(generation, reason)
    }

    pub(crate) fn retry_cleanup(&self, generation: u64) -> Result<(), SessionStopError> {
        let state = self.state.lock().unwrap();
        if state.session.generation != Some(generation) || !state.session.cleanup_blocked {
            return Err(SessionStopError::SessionGone);
        }
        state
            .session
            .stop
            .as_ref()
            .ok_or(SessionStopError::SessionGone)?(StopReason::UserStop)
    }

    pub(crate) fn session_events(
        &self,
        runtime: &Handle,
        generation: u64,
        mut paint: impl FnMut() + Send + 'static,
        mut control: impl FnMut(u64, SessionEvent) + Send + 'static,
    ) -> EventSender {
        let (events, mut rx) = EventSender::channel();
        {
            let mut state = self.state.lock().unwrap();
            state.session.generation = Some(generation);
            state.session.stop = None;
            state.session.stop_sent = false;
            state.session.may_stop = false;
        }
        if self.logs.begin(generation) {
            paint();
        }
        let runner = self.clone();
        runtime.spawn(async move {
            let mut control_open = true;
            let mut logs_open = true;
            while control_open || logs_open {
                tokio::select! {
                    biased;
                    event = rx.control.recv(), if control_open => match event {
                        Some(event) => {
                            runner
                                .state
                                .lock()
                                .unwrap()
                                .session
                                .forwarding(generation, &event);
                            control(generation, event);
                        }
                        None => control_open = false,
                    },
                    batch = rx.logs.recv(), if logs_open => match batch {
                        Some(batch) => {
                            if runner.logs.append(batch.generation, batch.lines, 0) {
                                paint();
                            }
                        }
                        None => logs_open = false,
                    },
                }
            }
        });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "gpui-ui")]
    use crate::gpui_app::lifecycle::BoundedLogView;
    use tokio::sync::mpsc;

    #[cfg(feature = "gpui-ui")]
    fn paint_delivery(delivery: &LogDelivery, view: &mut BoundedLogView) {
        let update = delivery.take_update();
        if update.replace {
            view.clear();
        }
        view.dropped_total += update.dropped as usize;
        if !update.lines.is_empty() {
            view.append_batch(update.lines);
        }
    }

    async fn wait_for_log_tail(logs: &LogDelivery, last: &str) {
        let delivered = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if logs
                    .0
                    .lock()
                    .unwrap()
                    .lines
                    .back()
                    .is_some_and(|line| line == last)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        if delivered.is_err() {
            let tail = logs.0.lock().unwrap();
            panic!(
                "log batches were not delivered: {} lines, last {:?}",
                tail.lines.len(),
                tail.lines.back()
            );
        }
    }

    #[tokio::test]
    async fn suspended_log_view_keeps_one_wake_and_delivers_cleanup_in_order() {
        let runtime = Handle::current();
        let runner = ServiceRunner::default();
        let logs = runner.logs();
        let (paint_tx, mut paint_rx) = mpsc::unbounded_channel();
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let events = runner.session_events(
            &runtime,
            3,
            move || paint_tx.send(()).unwrap(),
            move |source, event| control_tx.send((source, event)).unwrap(),
        );

        events.emit(SessionEvent::State(3, ProcessState::Running, None));
        for batch in 0..25 {
            let first = batch * 500;
            events.emit_log_batch(
                3,
                (first..first + 500).map(|id| id.to_string()).collect(),
                0,
            );
        }
        events.emit_log_batch(2, vec!["superseded".into()], 0);
        events.emit(SessionEvent::CleanupPending(3, "pending".into()));

        assert!(matches!(
            control_rx.recv().await,
            Some((3, SessionEvent::State(3, ProcessState::Running, None)))
        ));
        assert!(matches!(
            control_rx.recv().await,
            Some((3, SessionEvent::CleanupPending(3, detail))) if detail == "pending"
        ));
        wait_for_log_tail(&logs, "12499").await;
        assert_eq!(paint_rx.try_recv(), Ok(()));
        assert!(matches!(
            paint_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        let update = logs.take_update();
        assert!(update.replace);
        assert_eq!(update.lines.len(), MAX_LOG_LINES);
        assert_eq!(update.lines.first().unwrap(), "2500");
        assert_eq!(update.lines.last().unwrap(), "12499");

        events.emit_log_batch(3, vec!["after paint".into()], 0);
        events.emit(SessionEvent::State(3, ProcessState::Stopped, None));
        assert!(matches!(
            control_rx.recv().await,
            Some((3, SessionEvent::State(3, ProcessState::Stopped, None)))
        ));
        wait_for_log_tail(&logs, "after paint").await;
        assert_eq!(paint_rx.try_recv(), Ok(()));
        let update = logs.take_update();
        assert!(!update.replace);
        assert_eq!(update.lines, ["after paint"]);
    }

    #[tokio::test]
    async fn new_session_reuses_pending_wake_and_tags_late_notices() {
        let runtime = Handle::current();
        let runner = ServiceRunner::default();
        let logs = runner.logs();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (paint_tx, mut paint_rx) = mpsc::unbounded_channel();
        let old_tx = tx.clone();
        let old = runner.session_events(
            &runtime,
            7,
            move || paint_tx.send(()).unwrap(),
            move |source, event| old_tx.send((source, event)).unwrap(),
        );
        let current = runner.session_events(
            &runtime,
            8,
            || panic!("existing paint wake must be reused"),
            move |source, event| tx.send((source, event)).unwrap(),
        );

        old.emit_log_batch(7, vec!["old log".into()], 0);
        old.emit(SessionEvent::Toast("late toast".into()));
        old.emit(SessionEvent::OfferSubscriptionRefresh {
            subscription_id: Default::default(),
            message: "late offer".into(),
        });
        assert_eq!(paint_rx.try_recv(), Ok(()));
        assert!(matches!(
            rx.recv().await,
            Some((7, SessionEvent::Toast(message))) if message == "late toast"
        ));
        assert!(matches!(
            rx.recv().await,
            Some((7, SessionEvent::OfferSubscriptionRefresh { message, .. }))
                if message == "late offer"
        ));

        current.emit_log_batch(8, vec!["new log".into()], 0);
        current.emit(SessionEvent::State(8, ProcessState::Running, None));
        assert!(matches!(
            rx.recv().await,
            Some((8, SessionEvent::State(8, ProcessState::Running, None)))
        ));
        wait_for_log_tail(&logs, "new log").await;
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        let update = logs.take_update();
        assert!(update.replace);
        assert_eq!(update.lines, ["new log"]);
    }

    #[tokio::test]
    async fn receiver_drains_terminal_event_and_final_logs_after_senders_drop() {
        let runtime = Handle::current();
        let runner = ServiceRunner::default();
        let logs = runner.logs();
        let (paint_tx, mut paint_rx) = mpsc::unbounded_channel();
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let events = runner.session_events(
            &runtime,
            9,
            move || paint_tx.send(()).unwrap(),
            move |source, event| control_tx.send((source, event)).unwrap(),
        );

        events.emit_log_batch(9, vec!["final log".into()], 0);
        events.emit(SessionEvent::State(9, ProcessState::Stopped, None));
        drop(events);

        let (source, event) =
            tokio::time::timeout(std::time::Duration::from_secs(5), control_rx.recv())
                .await
                .expect("terminal state was not delivered after senders dropped")
                .expect("control lane closed before delivering the queued terminal state");
        assert_eq!(source, 9);
        assert!(matches!(
            event,
            SessionEvent::State(9, ProcessState::Stopped, None)
        ));

        wait_for_log_tail(&logs, "final log").await;
        assert_eq!(paint_rx.try_recv(), Ok(()));
        let update = logs.take_update();
        assert_eq!(update.lines, ["final log"]);
    }

    #[test]
    fn lane_drops_reach_the_view_update() {
        let delivery = LogDelivery::default();
        assert!(delivery.begin(1));
        assert!(!delivery.append(1, vec!["first".into()], 7));
        let update = delivery.take_update();
        assert_eq!(update.dropped, 7);
        assert_eq!(delivery.take_update().dropped, 0);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn log_delivery_counts_painted_eviction_once_through_the_view() {
        let delivery = LogDelivery::default();
        let mut view = BoundedLogView::default();
        assert!(delivery.begin(1));
        assert!(!delivery.append(
            1,
            (0..MAX_LOG_LINES).map(|i| format!("line-{i}")).collect(),
            0
        ));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), MAX_LOG_LINES);
        assert_eq!(view.dropped_total, 0);

        assert!(delivery.append(1, vec!["line-next".into()], 0));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), MAX_LOG_LINES);
        assert_eq!(view.dropped_total, 1);
        assert_eq!(view.first(), Some("line-1"));
        assert_eq!(view.last(), Some("line-next"));
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn log_delivery_replaces_unpainted_burst_through_the_view() {
        let delivery = LogDelivery::default();
        let mut view = BoundedLogView::default();
        assert!(delivery.begin(1));
        assert!(
            !delivery.append(
                1,
                (0..MAX_LOG_LINES + 5)
                    .map(|i| format!("burst-{i}"))
                    .collect(),
                0
            )
        );
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), MAX_LOG_LINES);
        assert_eq!(view.dropped_total, 5);
        assert_eq!(view.first(), Some("burst-5"));
        assert_eq!(view.last(), Some("burst-10004"));
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn log_delivery_resets_pending_delta_on_clear() {
        let delivery = LogDelivery::default();
        let mut view = BoundedLogView::default();
        assert!(delivery.begin(1));
        assert!(!delivery.append(
            1,
            (0..MAX_LOG_LINES).map(|i| format!("line-{i}")).collect(),
            0
        ));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.dropped_total, 0);

        assert!(delivery.append(1, vec!["line-next".into()], 0));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.dropped_total, 1);

        assert!(delivery.append(1, vec!["pending".into()], 7));
        delivery.clear();
        view.clear();

        let update = delivery.take_update();
        assert!(!update.replace);
        assert!(update.lines.is_empty());
        assert_eq!(update.dropped, 0);
        assert!(view.is_empty());
        assert_eq!(view.dropped_total, 1);

        assert!(delivery.append(1, vec!["fresh".into()], 0));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), 1);
        assert_eq!(view.first(), Some("fresh"));
        assert_eq!(view.dropped_total, 1);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn log_burst_full_replacement_counts_painted_partial_tail_once() {
        let delivery = LogDelivery::default();
        let mut view = BoundedLogView::default();
        assert!(delivery.begin(1));
        assert!(!delivery.append(
            1,
            (0..MAX_LOG_LINES).map(|i| format!("line-{i}")).collect(),
            0
        ));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), MAX_LOG_LINES);
        assert_eq!(view.dropped_total, 0);

        assert!(delivery.append(1, (0..500).map(|i| format!("partial-{i}")).collect(), 0));
        assert!(
            !delivery.append(
                1,
                (0..MAX_LOG_LINES - 500)
                    .map(|i| format!("burst-{i}"))
                    .collect(),
                0
            )
        );
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), MAX_LOG_LINES);
        assert_eq!(view.dropped_total, MAX_LOG_LINES);
        assert_eq!(view.first(), Some("partial-0"));
        assert_eq!(view.last(), Some("burst-9499"));

        assert!(delivery.append(1, vec!["after".into()], 0));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), MAX_LOG_LINES);
        assert_eq!(view.dropped_total, MAX_LOG_LINES + 1);
        assert_eq!(view.first(), Some("partial-1"));
        assert_eq!(view.last(), Some("after"));
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn log_delivery_resets_pending_delta_on_generation_change() {
        let delivery = LogDelivery::default();
        let mut view = BoundedLogView::default();
        assert!(delivery.begin(1));
        assert!(!delivery.append(1, vec!["old".into()], 7));
        assert!(!delivery.begin(2));
        paint_delivery(&delivery, &mut view);
        assert!(view.is_empty());
        assert_eq!(view.dropped_total, 0);

        assert!(!delivery.append(1, vec!["stale".into()], 9));
        assert!(delivery.append(2, vec!["fresh".into()], 0));
        paint_delivery(&delivery, &mut view);
        assert_eq!(view.len(), 1);
        assert_eq!(view.first(), Some("fresh"));
        assert_eq!(view.dropped_total, 0);
    }

    #[tokio::test]
    async fn tray_stop_reaches_session_while_view_is_paused_and_cleanup_blocks_reentry() {
        let runner = ServiceRunner::default();
        let (control_tx, mut control_rx) = mpsc::unbounded_channel();
        let events = runner.session_events(
            &Handle::current(),
            3,
            || {},
            move |_, event| control_tx.send(event).unwrap(),
        );
        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel();
        runner.set_stop_handler(3, move |reason| {
            stop_tx.send(reason).unwrap();
            Ok(())
        });
        let (wake_tx, mut wake_rx) = mpsc::unbounded_channel();
        runner.set_tray_waker(move || wake_tx.send(()).unwrap());
        runner.set_controller_gate(true, false, false);

        assert_eq!(
            runner.submit_tray(TrayAction::Disconnect),
            TrayAdmission::Accepted
        );
        assert_eq!(
            runner.submit_tray(TrayAction::Disconnect),
            TrayAdmission::Pending
        );
        assert_eq!(stop_rx.try_recv(), Ok(StopReason::UserStop));
        assert_eq!(wake_rx.try_recv(), Ok(()));

        events.emit(SessionEvent::CleanupPending(3, "pending".into()));
        assert!(matches!(
            control_rx.recv().await,
            Some(SessionEvent::CleanupPending(3, _))
        ));
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Blocked
        );
        assert_eq!(
            runner.take_tray_input(),
            Some(TrayInput::Disconnect(Some(3)))
        );
        assert_eq!(runner.stop(3, StopReason::UserStop), Ok(()));
        assert_eq!(stop_rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));

        runner.ack_control();
        runner.set_controller_gate(false, true, false);
        assert_eq!(runner.retry_cleanup(3), Ok(()));
        assert_eq!(stop_rx.try_recv(), Ok(StopReason::UserStop));
        events.emit(SessionEvent::State(3, ProcessState::Stopped, None));
        assert!(matches!(
            control_rx.recv().await,
            Some(SessionEvent::State(..))
        ));
        runner.ack_control();
        runner.set_controller_gate(false, false, false);
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Accepted
        );
        assert_eq!(runner.take_tray_input(), Some(TrayInput::Connect));
    }

    #[tokio::test]
    async fn tray_inbox_keeps_fifo_with_reserved_quit_and_stop() {
        let runner = ServiceRunner::default();
        let _events = runner.session_events(&Handle::current(), 3, || {}, |_, _| {});
        runner.set_stop_handler(3, |_| panic!("pending actions block early stop"));
        runner.set_controller_gate(true, false, false);

        for offset in 0..TRAY_ORDINARY_CAPACITY {
            let action = if offset % 2 == 0 {
                TrayAction::Connect
            } else {
                TrayAction::ShowWindow
            };
            assert_eq!(runner.submit_tray(action.clone()), TrayAdmission::Accepted);
            assert_eq!(runner.submit_tray(action), TrayAdmission::Pending);
        }
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Saturated
        );
        assert_eq!(
            runner.submit_tray(TrayAction::Quit),
            TrayAdmission::Accepted
        );
        assert_eq!(
            runner.submit_tray(TrayAction::Disconnect),
            TrayAdmission::Accepted
        );
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Blocked
        );
        for offset in 0..TRAY_ORDINARY_CAPACITY {
            let expected = if offset % 2 == 0 {
                TrayInput::Connect
            } else {
                TrayInput::ShowWindow
            };
            assert_eq!(runner.take_tray_input(), Some(expected));
        }
        assert_eq!(runner.take_tray_input(), Some(TrayInput::Quit));
        assert_eq!(
            runner.take_tray_input(),
            Some(TrayInput::Disconnect(Some(3)))
        );
        assert_eq!(runner.take_tray_input(), Some(TrayInput::Saturated));
        assert_eq!(runner.take_tray_input(), None);
    }
}
