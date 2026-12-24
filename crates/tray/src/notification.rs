use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify_rust::{Notification, Timeout};
use v2ray_rs_core::state::ProcessState;

const NOTIFICATION_TIMEOUT_MS: u32 = 5000;
const NOTIFICATION_DEADLINE: Duration = Duration::from_secs(2);

type Delivery = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Clone)]
pub struct Notifier {
    enabled: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    in_flight: Arc<Mutex<Option<(Instant, u64)>>>,
    deadline: Duration,
    deliver: Delivery,
    next_generation: Arc<AtomicU64>,
}

impl Notifier {
    pub fn new(enabled: bool) -> Self {
        Self::with_delivery(enabled, Arc::new(show_notification), NOTIFICATION_DEADLINE)
    }

    pub(crate) fn with_delivery(enabled: bool, deliver: Delivery, deadline: Duration) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
            stopped: Arc::new(AtomicBool::new(false)),
            in_flight: Arc::new(Mutex::new(None)),
            deadline,
            deliver,
            next_generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn on_state_change(&self, from: &ProcessState, to: &ProcessState) {
        match to {
            ProcessState::Running => {
                self.post("Proxy Connected", "Backend process started successfully");
            }
            ProcessState::Error(msg) => {
                self.post("Proxy Error", msg);
            }
            ProcessState::Stopped if matches!(from, ProcessState::Running) => {
                self.post("Proxy Disconnected", "Backend process stopped unexpectedly");
            }
            _ => {}
        }
    }

    pub fn notify(&self, summary: &str, body: &str) {
        self.post(summary, body);
    }

    fn post(&self, summary: &str, body: &str) {
        if !self.enabled.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed) {
            return;
        }

        let generation = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((started, _)) = *in_flight {
                if started.elapsed() < self.deadline {
                    return;
                }
            }
            let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
            *in_flight = Some((Instant::now(), generation));
            generation
        };

        let deliver = Arc::clone(&self.deliver);
        let in_flight = Arc::clone(&self.in_flight);
        let (summary, body) = (summary.to_owned(), body.to_owned());
        // The D-Bus call cannot be interrupted, so it never runs on a thread
        // the runtime awaits at exit.
        std::thread::spawn(move || {
            deliver(&summary, &body);
            let mut slot = in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*slot, Some((_, current)) if current == generation) {
                *slot = None;
            }
        });
    }
}

fn show_notification(summary: &str, body: &str) {
    if let Err(e) = Notification::new()
        .appname("V2Ray Manager")
        .summary(&escape_markup(summary))
        .body(&escape_markup(body))
        .icon("network-vpn")
        .timeout(Timeout::Milliseconds(NOTIFICATION_TIMEOUT_MS))
        .show()
    {
        log::debug!("desktop notification failed: {e}");
    }
}

/// Backend diagnostics can contain `<`, `>` and `&`; a notification server
/// configured for markup would otherwise interpret them as tags.
fn escape_markup(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::{self, TryRecvError};
    use std::time::Duration;

    use super::*;

    fn stalled_delivery(parties: usize) -> (Delivery, mpsc::Receiver<()>, Arc<Barrier>) {
        let (entry_tx, entry_rx) = mpsc::channel();
        let barrier = Arc::new(Barrier::new(parties));
        let deliver: Delivery = {
            let barrier = Arc::clone(&barrier);
            Arc::new(move |_, _| {
                entry_tx.send(()).unwrap();
                barrier.wait();
            })
        };
        (deliver, entry_rx, barrier)
    }

    #[test]
    fn stalled_delivery_never_stacks_and_expires_at_the_deadline() {
        let (deliver, entries, barrier) = stalled_delivery(3);
        let notifier = Notifier::with_delivery(true, deliver, Duration::ZERO);

        notifier.notify("a", "b");
        entries
            .recv_timeout(Duration::from_secs(5))
            .expect("the first delivery starts");
        notifier.notify("c", "d");
        entries
            .recv_timeout(Duration::from_secs(5))
            .expect("a stalled delivery expires at the deadline");

        barrier.wait();
    }

    #[test]
    fn delivery_inside_the_deadline_is_dropped() {
        let (deliver, entries, barrier) = stalled_delivery(2);
        let notifier = Notifier::with_delivery(true, deliver, NOTIFICATION_DEADLINE);

        notifier.notify("a", "b");
        entries
            .recv_timeout(Duration::from_secs(5))
            .expect("the first delivery starts");
        notifier.notify("c", "d");
        assert!(matches!(entries.try_recv(), Err(TryRecvError::Empty)));

        barrier.wait();
    }

    #[test]
    fn shutdown_drops_later_notifications() {
        let calls = Arc::new(AtomicUsize::new(0));
        let deliver: Delivery = {
            let calls = Arc::clone(&calls);
            Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
            })
        };
        let notifier = Notifier::with_delivery(true, deliver, NOTIFICATION_DEADLINE);

        notifier.shutdown();
        notifier.notify("a", "b");
        notifier.on_state_change(&ProcessState::Starting, &ProcessState::Running);

        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn escape_markup_neutralizes_tags() {
        assert_eq!(
            escape_markup("<b>boom</b> & more"),
            "&lt;b&gt;boom&lt;/b&gt; &amp; more"
        );
    }

    #[test]
    fn disabled_notifier_skips_state_changes() {
        let notifier = Notifier::new(false);
        notifier.on_state_change(&ProcessState::Starting, &ProcessState::Running);
        notifier.notify("summary", "body");
    }
}
