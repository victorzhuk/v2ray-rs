use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify_rust::{Notification, Timeout};
use v2ray_rs_core::state::ProcessState;

const NOTIFICATION_TIMEOUT_MS: u32 = 5000;
const NOTIFICATION_QUEUE_CAP: usize = 8;
const DBUS_CALL_TIMEOUT: Duration = Duration::from_secs(5);

type Delivery = Arc<dyn Fn(&str, &str) + Send + Sync>;
type NotificationSlot = Arc<Mutex<Option<SyncSender<(String, String)>>>>;

#[derive(Clone)]
pub struct Notifier {
    enabled: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    tx: NotificationSlot,
    deliver: Delivery,
}

impl Notifier {
    pub fn new(enabled: bool) -> Self {
        Self::with_delivery(enabled, make_production_delivery())
    }

    pub(crate) fn with_delivery(enabled: bool, deliver: Delivery) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
            stopped: Arc::new(AtomicBool::new(false)),
            tx: Arc::new(Mutex::new(None)),
            deliver,
        }
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        let mut slot = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        *slot = None;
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

        let mut slot = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        let sender = slot.get_or_insert_with(|| {
            let (tx, rx) = mpsc::sync_channel::<(String, String)>(NOTIFICATION_QUEUE_CAP);
            let deliver = Arc::clone(&self.deliver);
            let stopped = Arc::clone(&self.stopped);
            std::thread::Builder::new()
                .name("v2ray-rs-notify".into())
                .spawn(move || {
                    while let Ok((summary, body)) = rx.recv() {
                        if stopped.load(Ordering::Relaxed) {
                            break;
                        }
                        deliver(&summary, &body);
                    }
                })
                .expect("spawn notification worker thread");
            tx
        });

        if let Err(TrySendError::Full(_)) = sender.try_send((summary.to_owned(), body.to_owned())) {
            log::debug!("notification queue full (cap {NOTIFICATION_QUEUE_CAP}), dropping notice");
        }
    }
}

fn make_production_delivery() -> Delivery {
    let runtime = Mutex::new(None);
    Arc::new(move |summary, body| {
        let mut guard = runtime.lock().unwrap_or_else(|e| e.into_inner());
        let rt = guard.get_or_insert_with(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
        });
        let Some(rt) = rt.as_ref() else {
            return;
        };
        let (summary, body) = format_notification(summary, body);
        let result = rt.block_on(tokio::time::timeout(
            DBUS_CALL_TIMEOUT,
            Notification::new()
                .appname("V2Ray Manager")
                .summary(&summary)
                .body(&body)
                .icon("network-vpn")
                .timeout(Timeout::Milliseconds(NOTIFICATION_TIMEOUT_MS))
                .show_async(),
        ));
        match result {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => log::debug!("desktop notification failed: {e}"),
            Err(_) => log::debug!("desktop notification timed out after {DBUS_CALL_TIMEOUT:?}"),
        }
    })
}

fn format_notification(summary: &str, body: &str) -> (String, String) {
    (summary.to_owned(), escape_markup(body))
}

/// Backend diagnostics can contain `<`, `>` and `&`; a notification server
/// configured for markup would otherwise interpret them as tags.
pub(crate) fn escape_markup(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;
    use std::thread::ThreadId;

    use super::*;

    #[test]
    fn rapid_transitions_deliver_in_order_on_one_worker_thread() {
        let seen = Arc::new(Mutex::new(Vec::<(String, String, ThreadId)>::new()));
        let (done_tx, done_rx) = mpsc::channel();
        let deliver: Delivery = {
            let seen = Arc::clone(&seen);
            Arc::new(move |summary, body| {
                seen.lock().unwrap().push((
                    summary.to_owned(),
                    body.to_owned(),
                    std::thread::current().id(),
                ));
                let _ = done_tx.send(());
            })
        };
        let notifier = Notifier::with_delivery(true, deliver);

        notifier.on_state_change(&ProcessState::Starting, &ProcessState::Running);
        notifier.on_state_change(&ProcessState::Running, &ProcessState::Error("boom".into()));

        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].0, "Proxy Connected");
        assert_eq!(recorded[1].0, "Proxy Error");
        assert_eq!(recorded[1].1, "boom");
        assert_eq!(recorded[0].2, recorded[1].2);
    }

    #[test]
    fn full_queue_drops_excess_without_blocking_or_spawning_threads() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let barrier = Arc::new(Barrier::new(2));
        let delivered = Arc::new(AtomicUsize::new(0));
        let worker_ids = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let deliver: Delivery = {
            let barrier = Arc::clone(&barrier);
            let delivered = Arc::clone(&delivered);
            let worker_ids = Arc::clone(&worker_ids);
            Arc::new(move |_, _| {
                worker_ids
                    .lock()
                    .unwrap()
                    .insert(std::thread::current().id());
                let count = delivered.fetch_add(1, Ordering::SeqCst);
                if count == 0 {
                    entered_tx.send(()).unwrap();
                    barrier.wait();
                }
            })
        };
        let notifier = Notifier::with_delivery(true, deliver);

        notifier.notify("first", "body");
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        for i in 0..20 {
            notifier.notify(&format!("n{i}"), "body");
        }
        barrier.wait();

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while delivered.load(Ordering::SeqCst) < 1 + NOTIFICATION_QUEUE_CAP
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(delivered.load(Ordering::SeqCst), 1 + NOTIFICATION_QUEUE_CAP);
        assert_eq!(worker_ids.lock().unwrap().len(), 1);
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
        let notifier = Notifier::with_delivery(true, deliver);

        notifier.shutdown();
        notifier.notify("a", "b");
        notifier.on_state_change(&ProcessState::Starting, &ProcessState::Running);

        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn format_notification_escapes_body_only() {
        let (summary, body) = format_notification("A < B & C", "<b>boom</b> & more");
        assert_eq!(summary, "A < B & C");
        assert_eq!(body, "&lt;b&gt;boom&lt;/b&gt; &amp; more");
    }

    #[test]
    fn disabled_notifier_skips_state_changes() {
        let calls = Arc::new(AtomicUsize::new(0));
        let deliver: Delivery = {
            let calls = Arc::clone(&calls);
            Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
            })
        };
        let notifier = Notifier::with_delivery(false, deliver);
        notifier.on_state_change(&ProcessState::Starting, &ProcessState::Running);
        notifier.notify("summary", "body");
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
}
