use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use tokio::runtime::Handle;
use tokio::sync::oneshot;
#[cfg(feature = "gtk-ui")]
use v2ray_rs_protocol::RecoveryKind;
use v2ray_rs_protocol::{RoutingRulesUpdate, SessionStatus, SettingsUpdate};
use v2ray_rs_tray::TrayAction;

use super::bridge::{BridgeError, BridgeEvent, DaemonBridge, Receipt};
use crate::platform::DaemonTarget;

pub(crate) const MAX_LOG_LINES: usize = 10_000;

#[derive(Clone, Default)]
pub struct LogDelivery(Arc<Mutex<LogTail>>);

#[derive(Default)]
struct LogTail {
    generation: Option<u64>,
    lines: VecDeque<String>,
    unsent: usize,
    dropped: usize,
    #[cfg(any(test, feature = "gtk-ui", feature = "gpui-ui"))]
    reset: bool,
    paint_pending: bool,
}

#[cfg(any(test, feature = "gtk-ui", feature = "gpui-ui"))]
pub(crate) struct LogUpdate {
    pub(crate) replace: bool,
    pub(crate) lines: Vec<String>,
    #[cfg(any(test, feature = "gpui-ui"))]
    pub(crate) dropped: usize,
}

impl LogDelivery {
    fn init_tail(tail: &mut LogTail, generation: u64) -> bool {
        tail.generation = Some(generation);
        tail.lines.clear();
        tail.unsent = 0;
        tail.dropped = 0;
        #[cfg(any(test, feature = "gtk-ui", feature = "gpui-ui"))]
        {
            tail.reset = true;
        }
        !std::mem::replace(&mut tail.paint_pending, true)
    }

    pub(crate) fn deliver_log(&self, generation: u64, lines: Vec<String>, dropped: u64) -> bool {
        let mut tail = self.0.lock().unwrap();
        let wake = match tail.generation {
            Some(current) if current == generation => false,
            Some(current) if generation < current => return false,
            _ => Self::init_tail(&mut tail, generation),
        };
        if lines.is_empty() && dropped == 0 {
            return wake;
        }
        tail.dropped = tail
            .dropped
            .saturating_add(usize::try_from(dropped).unwrap_or(usize::MAX));
        for line in lines {
            if tail.lines.len() == MAX_LOG_LINES {
                tail.lines.pop_front();
                if tail.unsent == MAX_LOG_LINES {
                    tail.unsent -= 1;
                    tail.dropped = tail.dropped.saturating_add(1);
                }
            }
            tail.lines.push_back(line);
            tail.unsent += 1;
        }
        wake || !std::mem::replace(&mut tail.paint_pending, true)
    }

    pub(crate) fn reset_generation(&self) {
        self.0.lock().unwrap().generation = None;
    }

    #[cfg(any(test, feature = "gtk-ui", feature = "gpui-ui"))]
    pub(crate) fn take_update(&self) -> LogUpdate {
        let mut tail = self.0.lock().unwrap();
        let replace = std::mem::take(&mut tail.reset) || tail.unsent == MAX_LOG_LINES;
        let unsent = std::mem::take(&mut tail.unsent);
        let dropped = std::mem::take(&mut tail.dropped);
        #[cfg(not(any(test, feature = "gpui-ui")))]
        let _ = dropped;
        let lines = tail
            .lines
            .iter()
            .skip(tail.lines.len() - unsent)
            .cloned()
            .collect();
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
        #[cfg(any(test, feature = "gtk-ui", feature = "gpui-ui"))]
        {
            tail.reset = false;
        }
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
struct ServiceState {
    inbox: TrayInbox,
    #[cfg(feature = "gpui-ui")]
    may_stop: bool,
    cleanup_blocked: bool,
    shutting_down: bool,
    bridge: Option<Arc<DaemonBridge>>,
    runtime: Option<Handle>,
}

/// Shared service facade for both frontends. Logs, tray admission and UI wake
/// stay local; connection operations delegate to the daemon bridge.
#[derive(Clone, Default)]
pub struct ServiceRunner {
    logs: LogDelivery,
    state: Arc<Mutex<ServiceState>>,
}

impl ServiceRunner {
    pub(crate) fn logs(&self) -> LogDelivery {
        self.logs.clone()
    }

    /// Starts the persistent daemon stream and binds its RPC methods to this
    /// runner. Both frontends call this once at startup.
    pub fn spawn_bridge(
        &self,
        runtime: Handle,
        target: DaemonTarget,
    ) -> (
        Arc<DaemonBridge>,
        tokio::sync::mpsc::UnboundedReceiver<BridgeEvent>,
    ) {
        let (bridge, events) = DaemonBridge::spawn(runtime.clone(), target, self.logs.clone());
        let mut state = self.state.lock().unwrap();
        state.bridge = Some(bridge.clone());
        state.runtime = Some(runtime);
        (bridge, events)
    }

    #[cfg(feature = "gtk-ui")]
    pub(crate) fn bridge(&self) -> Option<Arc<DaemonBridge>> {
        self.state.lock().unwrap().bridge.clone()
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
                if state.cleanup_blocked
                    || state.shutting_down
                    || state.inbox.queue.contains(&TrayInput::Quit) =>
            {
                return TrayAdmission::Blocked;
            }
            TrayAction::Connect => TrayInput::Connect,
            TrayAction::Disconnect => TrayInput::Disconnect(None),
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
        state.inbox.queue.push_back(input);
        if first {
            state.inbox.wake_front();
        }
        admission
    }

    pub(crate) fn cleanup_blocks_connect(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.cleanup_blocked || state.shutting_down
    }

    pub(crate) fn set_controller_gate(
        &self,
        may_stop: bool,
        cleanup_blocked: bool,
        shutting_down: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        state.cleanup_blocked = cleanup_blocked;
        #[cfg(feature = "gpui-ui")]
        {
            state.may_stop = may_stop;
        }
        #[cfg(not(feature = "gpui-ui"))]
        let _ = may_stop;
        state.shutting_down = shutting_down;
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn may_stop(&self) -> bool {
        self.state.lock().unwrap().may_stop
    }

    fn bridge_runtime(&self) -> Option<(Arc<DaemonBridge>, Handle)> {
        let state = self.state.lock().unwrap();
        Some((state.bridge.clone()?, state.runtime.clone()?))
    }

    fn spawn_receipt<T, F>(&self, call: F) -> Receipt<Result<T, BridgeError>>
    where
        T: Send + 'static,
        F: FnOnce(
                Arc<DaemonBridge>,
            ) -> Pin<Box<dyn Future<Output = Result<T, BridgeError>> + Send>>
            + Send
            + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let Some((bridge, runtime)) = self.bridge_runtime() else {
            let _ = tx.send(Err(BridgeError::DaemonDisconnected));
            return rx;
        };
        runtime.spawn(async move {
            let _ = tx.send(call(bridge).await);
        });
        rx
    }

    pub(crate) fn connect(
        &self,
        target: Option<v2ray_rs_core::models::ConnectionNodeRef>,
    ) -> Receipt<Result<SessionStatus, BridgeError>> {
        self.spawn_receipt(move |bridge| Box::pin(async move { bridge.connect(target).await }))
    }

    pub(crate) fn disconnect(&self) -> Receipt<Result<SessionStatus, BridgeError>> {
        self.spawn_receipt(|bridge| Box::pin(async move { bridge.disconnect().await }))
    }

    pub(crate) fn apply_and_restart(
        &self,
        settings: Option<SettingsUpdate>,
        routing_rules: Option<RoutingRulesUpdate>,
    ) -> Receipt<Result<SessionStatus, BridgeError>> {
        self.spawn_receipt(move |bridge| {
            Box::pin(async move { bridge.apply_and_restart(settings, routing_rules).await })
        })
    }

    #[cfg(feature = "gtk-ui")]
    pub(crate) fn recover_pending(
        &self,
        kind: RecoveryKind,
        operator_release: bool,
    ) -> Receipt<Result<v2ray_rs_protocol::RecoveryState, BridgeError>> {
        let Some(bridge) = self.bridge() else {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(Err(BridgeError::DaemonDisconnected));
            return rx;
        };
        bridge.recover_pending(kind, operator_release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_tray::TrayAction;

    #[test]
    fn log_delivery_replaces_stale_generation_and_drops_old_batches() {
        let delivery = LogDelivery::default();
        assert!(delivery.deliver_log(2, vec!["two".into()], 0));
        assert!(!delivery.deliver_log(1, vec!["one".into()], 0));
        let update = delivery.take_update();
        assert!(update.replace);
        assert_eq!(update.lines, vec!["two"]);
        assert!(delivery.deliver_log(2, vec!["three".into()], 0));
        let update = delivery.take_update();
        assert!(!update.replace);
        assert_eq!(update.lines, vec!["three"]);
        delivery.reset_generation();
        assert!(delivery.deliver_log(2, vec!["fresh".into()], 0));
        assert!(delivery.take_update().replace);
    }

    #[test]
    fn log_delivery_reports_dropped_deltas_and_unsent_overflow() {
        let delivery = LogDelivery::default();
        assert!(delivery.deliver_log(1, vec!["a".into()], 3));
        let update = delivery.take_update();
        assert!(update.replace);
        assert_eq!(update.lines, vec!["a"]);
        assert_eq!(update.dropped, 3);

        assert!(delivery.deliver_log(1, vec![], 2));
        assert!(!delivery.deliver_log(1, vec![], 2));
        let update = delivery.take_update();
        assert!(!update.replace);
        assert!(update.lines.is_empty());
        assert_eq!(update.dropped, 4);

        let lines: Vec<String> = (0..MAX_LOG_LINES + 2).map(|i| i.to_string()).collect();
        assert!(delivery.deliver_log(1, lines, 0));
        let update = delivery.take_update();
        assert!(update.replace);
        assert_eq!(update.lines.len(), MAX_LOG_LINES);
        assert_eq!(update.dropped, 2);

        assert!(delivery.deliver_log(1, vec!["tail".into()], 0));
        let update = delivery.take_update();
        assert!(!update.replace);
        assert_eq!(update.lines, vec!["tail"]);
        assert_eq!(update.dropped, 0);
    }

    #[test]
    fn log_delivery_resets_dropped_deltas_on_generation_change_and_clear() {
        let delivery = LogDelivery::default();
        assert!(delivery.deliver_log(1, vec!["a".into()], 4));
        // The first batch already left one pending wake, so the generation
        // replacement coalesces into it; `take_update` still reports `replace`.
        assert!(!delivery.deliver_log(2, vec!["b".into()], 1));
        let update = delivery.take_update();
        assert!(update.replace);
        assert_eq!(update.lines, vec!["b"]);
        assert_eq!(update.dropped, 1);

        // `take_update` cleared the pending wake, so the next batch wakes again.
        assert!(delivery.deliver_log(2, vec![], 5));
        delivery.clear();
        let update = delivery.take_update();
        assert!(!update.replace);
        assert!(update.lines.is_empty());
        assert_eq!(update.dropped, 0);
    }

    #[test]
    fn tray_connect_is_blocked_while_cleanup_owns_session() {
        let runner = ServiceRunner::default();
        runner.set_controller_gate(false, true, false);
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Blocked
        );
        assert!(runner.cleanup_blocks_connect());
        runner.set_controller_gate(true, false, false);
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Accepted
        );
        assert_eq!(runner.take_tray_input(), Some(TrayInput::Connect));
    }

    #[test]
    fn quit_queues_behind_pending_inputs_and_blocks_new_connect() {
        let runner = ServiceRunner::default();
        assert_eq!(
            runner.submit_tray(TrayAction::ShowWindow),
            TrayAdmission::Accepted
        );
        assert_eq!(
            runner.submit_tray(TrayAction::Quit),
            TrayAdmission::Accepted
        );
        assert_eq!(runner.submit_tray(TrayAction::Quit), TrayAdmission::Pending);
        assert_eq!(
            runner.submit_tray(TrayAction::Connect),
            TrayAdmission::Blocked
        );
        assert_eq!(runner.take_tray_input(), Some(TrayInput::ShowWindow));
        assert_eq!(runner.take_tray_input(), Some(TrayInput::Quit));
    }

    #[tokio::test]
    async fn session_calls_without_bridge_fail_without_panicking() {
        let runner = ServiceRunner::default();
        let result = runner.connect(None).await.unwrap();
        assert!(matches!(result, Err(BridgeError::DaemonDisconnected)));
        let result = runner.disconnect().await.unwrap();
        assert!(matches!(result, Err(BridgeError::DaemonDisconnected)));
    }
}
