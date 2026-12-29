use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use tokio::sync::{Mutex, Notify, OwnedMutexGuard, Semaphore, broadcast, watch};
use v2ray_rs_core::geodata::GeodataManager;
use v2ray_rs_core::geodata_service::update_geodata;
use v2ray_rs_core::models::{AppSettings, ConnectionNodeRef, RoutingRuleSet};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_core::workspace::WorkspaceStore;
use v2ray_rs_process::session::{SessionHandle, TunLifecycle};
use v2ray_rs_protocol::{
    Collection, CollectionLoadError, DaemonStatus, DirectoryIdentity, Event, GeodataStatus,
    LaunchedSession, LogBatch, PROTOCOL_VERSION, RecoveryState, SessionStatus, ShutdownReason,
    split_snapshot,
};

#[path = "scheduler.rs"]
mod scheduler;

pub const MAX_CONTROL_SUBSCRIBERS: usize = 256;
pub const MAX_PROBE_JOBS: usize = 32;
pub const LOG_QUEUE_CAPACITY: usize = 64;

#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "control events are queued per subscriber; boxing would allocate per event"
)]
pub enum ControlMessage {
    Event(Event),
    Snapshot(Vec<Event>),
}

pub struct CapturedSnapshot {
    pub revision: u64,
    pub part_count: u32,
    pub events: Vec<Event>,
}

#[derive(Default)]
pub struct SessionSlot {
    pub generation: u64,
    pub status: SessionStatus,
    pub handle: Option<SessionHandle>,
    pub lifecycle: TunLifecycle,
    pub stop_requested: bool,
    pub reconnect_attempts: u32,
    pub last_target: Option<ConnectionNodeRef>,
    pub launched_snapshot: Option<RuntimeConfigSnapshot>,
}

#[derive(Default)]
struct LogQueue {
    batches: VecDeque<(u64, Vec<String>)>,
    dropped: u64,
}

impl LogQueue {
    fn push(&mut self, batch: LogBatch) {
        self.dropped = self.dropped.saturating_add(batch.dropped);
        if batch.lines.is_empty() {
            return;
        }
        while self.batches.len() >= LOG_QUEUE_CAPACITY {
            if let Some((_, evicted)) = self.batches.pop_front() {
                self.dropped = self.dropped.saturating_add(evicted.len() as u64);
            }
        }
        self.batches.push_back((batch.generation, batch.lines));
    }

    fn pop(&mut self) -> Option<LogBatch> {
        let (generation, lines) = self.batches.pop_front()?;
        let dropped = std::mem::take(&mut self.dropped);
        Some(LogBatch {
            generation,
            lines,
            dropped,
        })
    }
}

pub struct LogSubscription {
    queue: StdMutex<LogQueue>,
    notify: Notify,
}

impl LogSubscription {
    fn new() -> Self {
        Self {
            queue: StdMutex::new(LogQueue::default()),
            notify: Notify::new(),
        }
    }

    fn push(&self, batch: LogBatch) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(batch);
        }
        self.notify.notify_one();
    }

    pub fn pop(&self) -> Option<LogBatch> {
        match self.queue.lock() {
            Ok(mut queue) => queue.pop(),
            Err(_) => None,
        }
    }

    pub fn has_batches(&self) -> bool {
        match self.queue.lock() {
            Ok(queue) => !queue.batches.is_empty(),
            Err(_) => false,
        }
    }

    pub async fn notified(&self) {
        self.notify.notified().await;
    }
}

#[derive(Clone)]
pub struct Controller {
    pub paths: AppPaths,
    pub store: Arc<WorkspaceStore>,
    pub revision: watch::Sender<u64>,
    pub recovery: watch::Sender<RecoveryState>,
    pub geodata: watch::Sender<GeodataStatus>,
    pub subscribers: broadcast::Sender<ControlMessage>,
    log_subscribers: Arc<StdMutex<Vec<Weak<LogSubscription>>>>,
    pub mutation: Arc<Mutex<()>>,
    pub probes: Arc<Semaphore>,
    pub session: Arc<Mutex<SessionSlot>>,
    pub session_updates: watch::Sender<u64>,
    pub shutdown: watch::Sender<Option<ShutdownReason>>,
    pub geodata_updating: Arc<AtomicBool>,
}

impl Controller {
    pub fn new(paths: AppPaths, store: Arc<WorkspaceStore>, recovery: RecoveryState) -> Self {
        let revision = store.revisioned().0;
        let (revision_tx, _) = watch::channel(revision);
        let (recovery_tx, _) = watch::channel(recovery);
        let (geodata_tx, _) = watch::channel(current_geodata(&paths, false));
        let (subscribers, _) = broadcast::channel(MAX_CONTROL_SUBSCRIBERS);
        let (session_updates, _) = watch::channel(0);
        let (shutdown, _) = watch::channel(None);
        Self {
            paths,
            store,
            revision: revision_tx,
            recovery: recovery_tx,
            geodata: geodata_tx,
            subscribers,
            log_subscribers: Arc::new(StdMutex::new(Vec::new())),
            mutation: Arc::new(Mutex::new(())),
            probes: Arc::new(Semaphore::new(MAX_PROBE_JOBS)),
            session: Arc::new(Mutex::new(SessionSlot::default())),
            session_updates,
            shutdown,
            geodata_updating: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn spawn_background(&self) -> tokio::task::JoinHandle<()> {
        scheduler::spawn_background(self)
    }

    pub async fn lock_mutations(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.mutation).lock_owned().await
    }

    pub fn publish_event(&self, event: Event) {
        let _ = self.subscribers.send(ControlMessage::Event(event));
    }

    pub fn publish_events(&self, events: Vec<Event>) {
        if !events.is_empty() {
            let _ = self.subscribers.send(ControlMessage::Snapshot(events));
        }
    }

    pub fn subscribe_logs(&self) -> Arc<LogSubscription> {
        let subscription = Arc::new(LogSubscription::new());
        if let Ok(mut subscribers) = self.log_subscribers.lock() {
            subscribers.retain(|weak| weak.strong_count() > 0);
            subscribers.push(Arc::downgrade(&subscription));
        }
        subscription
    }

    pub fn publish_logs(&self, batch: LogBatch) {
        let Ok(mut subscribers) = self.log_subscribers.lock() else {
            return;
        };
        subscribers.retain(|weak| {
            if let Some(subscription) = weak.upgrade() {
                subscription.push(batch.clone());
                true
            } else {
                false
            }
        });
    }

    pub fn capture_snapshot(&self) -> Result<CapturedSnapshot, String> {
        let (revision, store_snapshot) = self.store.revisioned();
        let mut load_errors = Vec::new();
        let settings = match store_snapshot.settings() {
            Ok(value) => (*value).clone(),
            Err(err) => {
                load_errors.push(CollectionLoadError {
                    collection: Collection::Settings,
                    message: err.to_string(),
                });
                AppSettings::default()
            }
        };
        let subscriptions = match store_snapshot.subscriptions() {
            Ok(value) => (*value).clone(),
            Err(err) => {
                load_errors.push(CollectionLoadError {
                    collection: Collection::Subscriptions,
                    message: err.to_string(),
                });
                Vec::new()
            }
        };
        let manual_nodes = match store_snapshot.manual_nodes() {
            Ok(value) => (*value).clone(),
            Err(err) => {
                load_errors.push(CollectionLoadError {
                    collection: Collection::ManualNodes,
                    message: err.to_string(),
                });
                Vec::new()
            }
        };
        let routing_rules = match store_snapshot.routing_rules() {
            Ok(value) => (*value).clone(),
            Err(err) => {
                load_errors.push(CollectionLoadError {
                    collection: Collection::RoutingRules,
                    message: err.to_string(),
                });
                RoutingRuleSet::default()
            }
        };
        let snapshot = v2ray_rs_protocol::WorkspaceSnapshot {
            revision,
            settings,
            routing_rules,
            presets: (*store_snapshot.presets().map_err(|e| e.to_string())?).clone(),
            subscriptions,
            manual_nodes,
            latency: (*store_snapshot.latency().map_err(|e| e.to_string())?).clone(),
            load_errors,
        };
        let parts = split_snapshot(&snapshot).map_err(|err| err.to_string())?;
        let part_count = parts.len() as u32;
        let mut events = Vec::with_capacity(parts.len() + 1);
        for part in parts {
            events.push(Event::SnapshotPart {
                revision: part.revision,
                part_index: part.part_index,
                part_count: part.part_count,
                body: part.body,
            });
        }
        events.push(Event::SnapshotCommit { revision });
        Ok(CapturedSnapshot {
            revision,
            part_count,
            events,
        })
    }

    pub fn publish_snapshot(&self) {
        match self.capture_snapshot() {
            Ok(captured) => {
                log::debug!(
                    "publishing workspace snapshot revision {} in {} part(s)",
                    captured.revision,
                    captured.part_count
                );
                self.publish_events(captured.events);
            }
            Err(err) => log::warn!("workspace snapshot unavailable: {err}"),
        }
    }

    pub fn after_commit(&self, revision: u64) {
        self.revision.send_replace(revision);
        self.publish_snapshot();
    }

    pub fn recovery_state(&self) -> RecoveryState {
        self.recovery.borrow().clone()
    }

    pub fn set_recovery(&self, state: RecoveryState) {
        let changed = *self.recovery.borrow() != state;
        self.recovery.send_replace(state.clone());
        if changed {
            self.publish_event(Event::Recovery { state });
        }
    }

    pub fn current_geodata(&self) -> GeodataStatus {
        let updating = self.geodata_updating.load(Ordering::SeqCst);
        current_geodata(&self.paths, updating)
    }

    pub fn refresh_geodata_status(&self) -> GeodataStatus {
        let status = self.current_geodata();
        self.geodata.send_replace(status.clone());
        status
    }

    pub fn publish_geodata_status(&self) -> GeodataStatus {
        let status = self.current_geodata();
        let unchanged = {
            let current = self.geodata.borrow();
            geodata_status_matches(&current, &status)
        };
        if !unchanged {
            self.geodata.send_replace(status.clone());
            self.publish_event(Event::Geodata {
                status: status.clone(),
            });
        }
        status
    }

    pub fn set_geodata_updating(&self, updating: bool) -> GeodataStatus {
        self.geodata_updating.store(updating, Ordering::SeqCst);
        let status = self.current_geodata();
        self.geodata.send_replace(status.clone());
        self.publish_event(Event::Geodata {
            status: status.clone(),
        });
        status
    }

    pub async fn refresh_geodata(&self) -> Result<GeodataStatus, String> {
        if self.geodata_updating.swap(true, Ordering::SeqCst) {
            return Err("a geodata refresh is already in progress".to_string());
        }
        let paths = self.paths.clone();
        let backend = match self.store.settings_snapshot() {
            Ok(settings) => settings.backend.backend_type,
            Err(err) => {
                self.set_geodata_updating(false);
                return Err(err.to_string());
            }
        };
        let _ = self.set_geodata_updating(true);
        let controller = self.clone();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || update_geodata(&paths, backend)).await;
            let outcome = match result {
                Ok(result) => result,
                Err(err) => Err(format!("geodata refresh task failed: {err}")),
            };
            let status = controller.set_geodata_updating(false);
            let _ = done_tx.send((outcome, status));
        });
        match done_rx.await {
            Ok((Ok(()), status)) => Ok(status),
            Ok((Err(err), _)) => Err(err),
            Err(_) => Err("geodata refresh task stopped".to_string()),
        }
    }

    pub async fn session_status(&self) -> SessionStatus {
        let (mut status, launched_snapshot) = {
            let slot = self.session.lock().await;
            (slot.status.clone(), slot.launched_snapshot.clone())
        };
        if let Some(launched) = launched_snapshot {
            let (_, snapshot) = self.store.revisioned();
            let compares = snapshot
                .settings()
                .and_then(|settings| {
                    let rules = snapshot.routing_rules()?;
                    let manual_nodes = snapshot.manual_nodes()?;
                    let subscriptions = snapshot.subscriptions()?;
                    Ok((settings, rules, manual_nodes, subscriptions))
                })
                .ok();
            status.launched =
                compares.map(
                    |(settings, rules, manual_nodes, subscriptions)| LaunchedSession {
                        tun_enabled: launched.tun.enabled,
                        diverges: launched.diverges_from(
                            &settings,
                            &rules,
                            &manual_nodes,
                            &subscriptions,
                        ),
                    },
                );
        }
        status
    }

    pub fn notify_session_changed(&self) {
        let next = self.session_updates.borrow().wrapping_add(1);
        self.session_updates.send_replace(next);
    }

    pub fn request_shutdown(&self, reason: ShutdownReason) {
        if self.shutdown.borrow().is_some() {
            return;
        }
        self.shutdown.send_replace(Some(reason.clone()));
        self.publish_event(Event::Shutdown { reason });
    }

    pub async fn wait_for_shutdown(&self) -> ShutdownReason {
        let mut rx = self.shutdown.subscribe();
        loop {
            if let Some(reason) = rx.borrow_and_update().clone() {
                return reason;
            }
            if rx.changed().await.is_err() {
                return ShutdownReason::Requested;
            }
        }
    }

    pub fn hello_capabilities() -> Vec<String> {
        [
            "workspace",
            "events",
            "logs",
            "session",
            "probes",
            "geodata",
            "recovery",
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    }

    pub fn hello_response(
        &self,
        request: &v2ray_rs_protocol::HelloRequest,
    ) -> v2ray_rs_protocol::HelloResponse {
        let runtime_mode = self.paths.runtime_mode();
        let directories = match runtime_mode {
            v2ray_rs_protocol::RuntimeMode::System => None,
            v2ray_rs_protocol::RuntimeMode::User => {
                Some(DirectoryIdentity::from_paths(&self.paths))
            }
        };
        let _ = request;
        v2ray_rs_protocol::HelloResponse {
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Self::hello_capabilities(),
            runtime_mode,
            profile: self.paths.profile().qualifier().to_string(),
            directories,
            daemon_uid: unsafe { libc::geteuid() },
        }
    }

    pub async fn daemon_status(&self) -> DaemonStatus {
        let runtime_mode = self.paths.runtime_mode();
        let directories = match runtime_mode {
            v2ray_rs_protocol::RuntimeMode::System => None,
            v2ray_rs_protocol::RuntimeMode::User => {
                Some(DirectoryIdentity::from_paths(&self.paths))
            }
        };
        DaemonStatus {
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Self::hello_capabilities(),
            runtime_mode,
            profile: self.paths.profile().qualifier().to_string(),
            directories,
            daemon_uid: unsafe { libc::geteuid() },
            pid: std::process::id(),
            session: self.session_status().await,
            recovery: self.recovery_state(),
            geodata: self.refresh_geodata_status(),
        }
    }
}

pub fn current_geodata(paths: &AppPaths, updating: bool) -> GeodataStatus {
    let manager = GeodataManager::new(paths);
    GeodataStatus {
        geoip_present: manager.geoip_path().exists(),
        geosite_present: manager.geosite_path().exists(),
        metadata: manager.load_metadata().ok().flatten(),
        updating,
    }
}

fn geodata_status_matches(left: &GeodataStatus, right: &GeodataStatus) -> bool {
    left.geoip_present == right.geoip_present
        && left.geosite_present == right.geosite_present
        && left.updating == right.updating
        && match (&left.metadata, &right.metadata) {
            (None, None) => true,
            (Some(left), Some(right)) => {
                left.last_check == right.last_check
                    && left.geoip_version == right.geoip_version
                    && left.geosite_version == right.geosite_version
            }
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_size_log_loss_is_exact() {
        let mut queue = LogQueue::default();
        let mut expected_dropped = 0u64;
        for index in 0..LOG_QUEUE_CAPACITY {
            let lines = index + 1;
            let upstream_dropped = index as u64;
            expected_dropped += upstream_dropped;
            let batch = LogBatch::new(
                1,
                (0..lines)
                    .map(|line| format!("old-{index}-{line}"))
                    .collect(),
                upstream_dropped,
            );
            queue.push(batch);
        }
        for index in 0..3usize {
            let upstream_dropped = 10 + index as u64;
            expected_dropped += upstream_dropped;
            expected_dropped += (index + 1) as u64;
            queue.push(LogBatch::new(
                1,
                vec![format!("new-{index}")],
                upstream_dropped,
            ));
        }
        let popped = queue.pop().expect("queue has batches");
        assert_eq!(popped.lines.len(), 4);
        assert_eq!(popped.dropped, expected_dropped);

        let mut queue = LogQueue::default();
        queue.push(LogBatch::new(1, vec!["a".into(), "b".into()], 0));
        queue.push(LogBatch::new(1, Vec::new(), 5));
        queue.push(LogBatch::new(1, vec!["c".into()], 1));
        let popped = queue.pop().expect("queue has batches");
        assert_eq!(popped.dropped, 6);
    }
}
