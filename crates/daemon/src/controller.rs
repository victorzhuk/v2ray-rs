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
pub const LOG_HISTORY_LINES: usize = 10_000;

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
    lines: usize,
    generation: Option<u64>,
}

impl LogQueue {
    fn push(&mut self, mut batch: LogBatch) {
        self.dropped = self.dropped.saturating_add(batch.dropped);
        if batch.lines.is_empty() {
            return;
        }
        if batch.lines.len() > LOG_HISTORY_LINES {
            let excess = batch.lines.len() - LOG_HISTORY_LINES;
            batch.lines.drain(..excess);
            self.dropped = self.dropped.saturating_add(excess as u64);
        }
        while !self.batches.is_empty()
            && (self.batches.len() >= LOG_QUEUE_CAPACITY
                || self.lines + batch.lines.len() > LOG_HISTORY_LINES)
        {
            if let Some((_, evicted)) = self.batches.pop_front() {
                self.lines = self.lines.saturating_sub(evicted.len());
                self.dropped = self.dropped.saturating_add(evicted.len() as u64);
            }
        }
        self.lines += batch.lines.len();
        self.batches.push_back((batch.generation, batch.lines));
    }

    fn pop(&mut self) -> Option<LogBatch> {
        let (generation, lines) = self.batches.pop_front()?;
        self.lines = self.lines.saturating_sub(lines.len());
        let dropped = std::mem::take(&mut self.dropped);
        Some(LogBatch {
            generation,
            lines,
            dropped,
        })
    }

    fn clear(&mut self) {
        self.batches.clear();
        self.dropped = 0;
        self.lines = 0;
    }

    fn ensure_generation(&mut self, generation: u64) {
        if self.generation != Some(generation) {
            self.clear();
            self.generation = Some(generation);
        }
    }

    fn sync_session_generation(&mut self, generation: u64) {
        if generation != 0 && self.generation != Some(generation) {
            self.clear();
            self.generation = Some(generation);
        }
    }

    fn snapshot(&self) -> Self {
        Self {
            batches: self.batches.clone(),
            dropped: self.dropped,
            lines: self.lines,
            generation: self.generation,
        }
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

    fn from_history(history: &LogQueue) -> Self {
        Self {
            queue: StdMutex::new(history.snapshot()),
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

#[derive(Default)]
struct LogState {
    subscribers: Vec<Weak<LogSubscription>>,
    history: LogQueue,
}

#[derive(Clone)]
pub struct Controller {
    pub paths: AppPaths,
    pub store: Arc<WorkspaceStore>,
    pub revision: watch::Sender<u64>,
    pub recovery: watch::Sender<RecoveryState>,
    pub geodata: watch::Sender<GeodataStatus>,
    pub subscribers: broadcast::Sender<ControlMessage>,
    log_state: Arc<StdMutex<LogState>>,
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
            log_state: Arc::new(StdMutex::new(LogState::default())),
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
        if let Event::SessionState { generation, .. } = &event
            && let Ok(mut state) = self.log_state.lock()
        {
            state.history.sync_session_generation(*generation);
        }
        let _ = self.subscribers.send(ControlMessage::Event(event));
    }

    pub fn publish_events(&self, events: Vec<Event>) {
        if !events.is_empty() {
            let _ = self.subscribers.send(ControlMessage::Snapshot(events));
        }
    }

    #[cfg(test)]
    pub fn subscribe_logs(&self) -> Arc<LogSubscription> {
        self.subscribe_logs_seeded(true)
    }

    pub fn subscribe_logs_seeded(&self, seed: bool) -> Arc<LogSubscription> {
        let Ok(mut state) = self.log_state.lock() else {
            return Arc::new(LogSubscription::new());
        };
        let session_generation = self.session.try_lock().ok().map(|slot| slot.generation);
        if let Some(generation) = session_generation {
            state.history.sync_session_generation(generation);
        }
        let subscription = if seed {
            Arc::new(LogSubscription::from_history(&state.history))
        } else {
            Arc::new(LogSubscription::new())
        };
        state.subscribers.retain(|weak| weak.strong_count() > 0);
        state.subscribers.push(Arc::downgrade(&subscription));
        subscription
    }

    pub fn publish_logs(&self, batch: LogBatch) {
        let Ok(mut state) = self.log_state.lock() else {
            return;
        };
        state.history.ensure_generation(batch.generation);
        state.history.push(batch.clone());
        state.subscribers.retain(|weak| {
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
    use v2ray_rs_core::persistence::AppPaths;
    use v2ray_rs_core::profile::AppProfile;
    use v2ray_rs_core::workspace::WorkspaceStore;
    use v2ray_rs_protocol::RecoveryState;

    fn test_controller() -> (tempfile::TempDir, Controller) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let store = Arc::new(WorkspaceStore::new(paths.clone()));
        let controller = Controller::new(paths, store, RecoveryState::Clean);
        (tmp, controller)
    }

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

    #[test]
    fn subscribe_logs_seeds_history_before_live_batches() {
        let (_tmp, controller) = test_controller();
        for line in ["one", "two", "three"] {
            controller.publish_logs(LogBatch::new(1, vec![line.to_owned()], 0));
        }
        let subscription = controller.subscribe_logs();
        controller.publish_logs(LogBatch::new(1, vec!["live".to_owned()], 0));

        let mut batches = Vec::new();
        while let Some(batch) = subscription.pop() {
            batches.push((batch.generation, batch.lines, batch.dropped));
        }
        assert_eq!(
            batches,
            vec![
                (1, vec!["one".to_owned()], 0),
                (1, vec!["two".to_owned()], 0),
                (1, vec!["three".to_owned()], 0),
                (1, vec!["live".to_owned()], 0),
            ]
        );
    }

    #[test]
    fn subscribe_logs_without_history_skips_seed() {
        let (_tmp, controller) = test_controller();
        controller.publish_logs(LogBatch::new(1, vec!["history".to_owned()], 0));
        let subscription = controller.subscribe_logs_seeded(false);
        assert!(subscription.pop().is_none());
        controller.publish_logs(LogBatch::new(1, vec!["live".to_owned()], 0));
        let batch = subscription.pop().expect("live batch");
        assert_eq!(batch.generation, 1);
        assert_eq!(batch.lines, ["live"]);
    }

    #[test]
    fn publish_logs_new_generation_replaces_history() {
        let (_tmp, controller) = test_controller();
        controller.publish_logs(LogBatch::new(1, vec!["old".to_owned()], 0));
        controller.publish_logs(LogBatch::new(2, vec!["new".to_owned()], 0));
        let subscription = controller.subscribe_logs();
        let batch = subscription.pop().expect("new generation seed");
        assert_eq!(batch.generation, 2);
        assert_eq!(batch.lines, ["new"]);
        assert!(subscription.pop().is_none());
    }

    #[tokio::test]
    async fn subscribe_logs_clears_history_on_generation_change_before_first_log() {
        let (_tmp, controller) = test_controller();
        controller.session.lock().await.generation = 1;
        controller.publish_logs(LogBatch::new(1, vec!["old".to_owned()], 0));
        controller.session.lock().await.generation = 2;
        let subscription = controller.subscribe_logs();
        assert!(subscription.pop().is_none());

        controller.publish_logs(LogBatch::new(2, vec!["new".to_owned()], 0));
        let batch = controller
            .subscribe_logs()
            .pop()
            .expect("current generation seed");
        assert_eq!(batch.generation, 2);
        assert_eq!(batch.lines, ["new"]);
    }

    #[test]
    fn subscribe_logs_bounds_seeded_history_and_reports_drops() {
        let (_tmp, controller) = test_controller();
        let total = LOG_HISTORY_LINES + 1;
        let mut emitted = 0usize;
        while emitted < total {
            let count = (total - emitted).min(256);
            let lines = (0..count)
                .map(|offset| format!("line-{}", emitted + offset))
                .collect();
            controller.publish_logs(LogBatch::new(1, lines, 0));
            emitted += count;
        }
        let subscription = controller.subscribe_logs();
        let mut seeded_lines = 0usize;
        let mut dropped = 0u64;
        let mut last = None;
        while let Some(batch) = subscription.pop() {
            assert_eq!(batch.generation, 1);
            seeded_lines += batch.lines.len();
            dropped += batch.dropped;
            if let Some(line) = batch.lines.last() {
                last = Some(line.clone());
            }
        }
        assert!(seeded_lines <= LOG_HISTORY_LINES);
        assert!(seeded_lines > 0);
        assert!(dropped > 0);
        assert_eq!(last.as_deref(), Some("line-10000"));
    }

    #[test]
    fn live_subscription_keeps_batch_bound_after_history_seed() {
        let (_tmp, controller) = test_controller();
        for index in 0..LOG_QUEUE_CAPACITY {
            controller.publish_logs(LogBatch::new(1, vec![format!("seed-{index}")], 0));
        }
        let subscription = controller.subscribe_logs();
        controller.publish_logs(LogBatch::new(1, vec!["live".to_owned()], 0));
        let first = subscription.pop().expect("first seeded batch");
        assert_eq!(first.dropped, 1);
        assert_eq!(first.lines, ["seed-1"]);
        let mut batches_seen = 1usize;
        while let Some(batch) = subscription.pop() {
            batches_seen += 1;
            assert_eq!(batch.generation, 1);
        }
        assert_eq!(batches_seen, LOG_QUEUE_CAPACITY);
    }
}
