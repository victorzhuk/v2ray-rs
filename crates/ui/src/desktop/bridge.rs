use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, ManualNode, Preset, RoutingRuleSet, Subscription,
    SubscriptionSource,
};
use v2ray_rs_core::persistence::PersistenceError;
use v2ray_rs_core::resolve::LatencySnapshot;
use v2ray_rs_core::workspace::{
    PersistenceReceipt, SettingsBaseline, TransactionResult, keep_last_success,
};
pub use v2ray_rs_protocol::DEFAULT_RPC_TIMEOUT;
use v2ray_rs_protocol::{
    AddResult, ClientError, Collection, CollectionLoadError, ConfigPreviewResult, DaemonClient,
    DaemonStatus, ErrorCode, Event, GeodataStatus, HelloRequest, HelloResponse, Method,
    MutationResult, ObservatoryReport, PingReport, PrivilegesReport, ProtocolError, RawFrame,
    RealDelayReport, RecoveryKind, RecoveryState, RoutingRulesUpdate, RoutingRulesUpdateResult,
    SessionStatus, SettingsUpdate, SettingsUpdateResult, SnapshotAssembler,
    SubscriptionImportResult, SubscriptionRefreshResult, WorkspaceSnapshot,
};

use super::runner::LogDelivery;
use crate::platform::DaemonTarget;

pub const RECONNECT_MAX_ATTEMPTS: u32 = 6;
pub const RECONNECT_DELAY: Duration = Duration::from_secs(5);
pub const SESSION_RPC_TIMEOUT: Duration = Duration::from_secs(30);
pub const PROBE_RPC_TIMEOUT: Duration = Duration::from_secs(180);
pub const GEODATA_RPC_TIMEOUT: Duration = Duration::from_secs(300);
pub const PING_RPC_TIMEOUT: Duration = Duration::from_secs(30);
pub const GRANT_RPC_TIMEOUT: Duration = Duration::from_secs(310);
const SUBSCRIBE_TIMEOUT: Duration = Duration::from_secs(30);

const SETTINGS_CONFLICT_MESSAGE: &str =
    "Settings changed in another dialog. Review the saved values and retry.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgePhase {
    Connecting,
    Syncing,
    Ready,
    Reconnecting { attempt: u32 },
    Failed { manual_retry: bool },
}

#[derive(Debug)]
pub enum BridgeError {
    Persistence(PersistenceError),
    Unauthorized { path: PathBuf, reason: String },
    Unreachable { path: PathBuf, reason: String },
    Timeout { method: String, secs: u64 },
    VersionMismatch(String),
    DaemonDisconnected,
    SnapshotPending,
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Persistence(error) => write!(f, "{error}"),
            Self::Unauthorized { path, reason } => write!(
                f,
                "daemon rejected authorization at `{}`: {reason}",
                path.display()
            ),
            Self::Unreachable { path, reason } => {
                write!(
                    f,
                    "cannot reach daemon socket `{}`: {reason}",
                    path.display()
                )
            }
            Self::Timeout { method, secs } => write!(f, "{method} timed out after {secs}s"),
            Self::VersionMismatch(reason) => write!(f, "daemon version mismatch: {reason}"),
            Self::DaemonDisconnected => f.write_str("daemon connection is unavailable"),
            Self::SnapshotPending => f.write_str("workspace snapshot has not been received"),
        }
    }
}

impl std::error::Error for BridgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Persistence(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "bridge events are streamed per update; boxing the daemon event would allocate per event and change pattern matching for every consumer"
)]
pub enum BridgeEvent {
    Phase(BridgePhase),
    Snapshot { revision: u64 },
    Daemon(Event),
    Logs,
    Error(String),
}

pub type Receipt<T> = oneshot::Receiver<T>;

struct SnapshotView {
    revision: u64,
    load_errors: Vec<CollectionLoadError>,
    settings: Arc<AppSettings>,
    subscriptions: Arc<Vec<Subscription>>,
    manual_nodes: Arc<Vec<ManualNode>>,
    routing_rules: Arc<RoutingRuleSet>,
    presets: Arc<Vec<Preset>>,
    latency: Arc<LatencySnapshot>,
}

impl SnapshotView {
    fn from_snapshot(snapshot: WorkspaceSnapshot) -> Self {
        Self {
            revision: snapshot.revision,
            load_errors: snapshot.load_errors,
            settings: Arc::new(snapshot.settings),
            subscriptions: Arc::new(snapshot.subscriptions),
            manual_nodes: Arc::new(snapshot.manual_nodes),
            routing_rules: Arc::new(snapshot.routing_rules),
            presets: Arc::new(snapshot.presets),
            latency: Arc::new(snapshot.latency),
        }
    }

    fn collection_error(&self, collection: Collection) -> Option<PersistenceError> {
        self.load_errors
            .iter()
            .find(|error| error.collection == collection)
            .map(|error| PersistenceError::CorruptConfig(error.message.clone()))
    }
}

trait WireResponse: Sized {
    fn call(
        client: &mut DaemonClient,
        method: Method,
        timeout: Duration,
    ) -> Pin<Box<dyn Future<Output = Result<Self, ClientError>> + Send + '_>>;
}

macro_rules! wire_response {
    ($($ty:ty),* $(,)?) => {$(
        impl WireResponse for $ty {
            fn call(
                client: &mut DaemonClient,
                method: Method,
                timeout: Duration,
            ) -> Pin<Box<dyn Future<Output = Result<Self, ClientError>> + Send + '_>> {
                Box::pin(client.call_with_timeout::<Self>(method, timeout))
            }
        }
    )*};
}

wire_response!(
    AddResult,
    ConfigPreviewResult,
    DaemonStatus,
    GeodataStatus,
    HelloResponse,
    MutationResult,
    ObservatoryReport,
    PingReport,
    PrivilegesReport,
    RealDelayReport,
    RecoveryState,
    RoutingRulesUpdateResult,
    SessionStatus,
    SettingsUpdateResult,
    SubscriptionImportResult,
    SubscriptionRefreshResult,
);

trait ResponseRevision {
    fn response_revision(&self) -> u64;
}

macro_rules! response_revision {
    ($($ty:ty),* $(,)?) => {$(
        impl ResponseRevision for $ty {
            fn response_revision(&self) -> u64 {
                self.revision
            }
        }
    )*};
}

response_revision!(
    AddResult,
    MutationResult,
    RoutingRulesUpdateResult,
    SettingsUpdateResult,
    SubscriptionImportResult,
    SubscriptionRefreshResult,
);

#[derive(Clone, Copy)]
enum WriteTrack {
    None,
    Subscriptions,
    ManualNodes,
}

#[derive(Default)]
struct WriteErrors {
    subscriptions: Option<String>,
    manual_nodes: Option<String>,
}

#[derive(Clone, Copy)]
struct PhaseState {
    phase: BridgePhase,
    epoch: u64,
}

type WriteJob =
    Box<dyn FnOnce(Arc<BridgeInner>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

struct BridgeInner {
    target: DaemonTarget,
    runtime: Handle,
    logs: LogDelivery,
    events_tx: mpsc::UnboundedSender<BridgeEvent>,
    phase: Mutex<PhaseState>,
    phase_tx: watch::Sender<BridgePhase>,
    snapshot: Mutex<Option<Arc<SnapshotView>>>,
    snapshot_tx: watch::Sender<u64>,
    hello: Mutex<Option<HelloResponse>>,
    writer_tx: mpsc::UnboundedSender<WriteJob>,
    write_errors: Mutex<WriteErrors>,
    retry_tx: watch::Sender<u64>,
    force_reconnect_tx: watch::Sender<u64>,
}

impl BridgeInner {
    fn phase(&self) -> BridgePhase {
        self.phase
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .phase
    }

    fn phase_state(&self) -> PhaseState {
        *self.phase.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn set_phase(&self, phase: BridgePhase) {
        let left_ready = {
            let mut state = self.phase.lock().unwrap_or_else(|error| error.into_inner());
            if state.phase == phase {
                return;
            }
            let left_ready =
                matches!(state.phase, BridgePhase::Ready) && !matches!(phase, BridgePhase::Ready);
            if left_ready {
                state.epoch = state.epoch.wrapping_add(1);
            }
            state.phase = phase;
            left_ready
        };
        if !matches!(phase, BridgePhase::Ready) {
            self.clear_hello();
        }
        if left_ready {
            self.logs.reset_generation();
        }
        self.phase_tx.send_replace(phase);
        let _ = self.events_tx.send(BridgeEvent::Phase(phase));
    }

    fn hello(&self) -> Option<HelloResponse> {
        self.hello
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn set_hello(&self, response: HelloResponse) {
        *self.hello.lock().unwrap_or_else(|error| error.into_inner()) = Some(response);
    }

    fn clear_hello(&self) {
        *self.hello.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }

    fn install_snapshot(&self, snapshot: WorkspaceSnapshot) {
        let view = Arc::new(SnapshotView::from_snapshot(snapshot));
        let revision = view.revision;
        *self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(view);
        self.snapshot_tx.send_replace(revision);
    }

    fn snapshot_view(&self) -> Option<Arc<SnapshotView>> {
        self.snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn revision(&self) -> u64 {
        self.snapshot_view().map(|view| view.revision).unwrap_or(0)
    }

    fn load_errors(&self) -> Vec<CollectionLoadError> {
        self.snapshot_view()
            .map(|view| view.load_errors.clone())
            .unwrap_or_default()
    }

    fn missing_snapshot(name: &str) -> PersistenceError {
        PersistenceError::CorruptConfig(format!("{name} snapshot has not been received"))
    }

    fn snapshot_or_missing<T>(
        &self,
        name: &str,
        collection: Option<Collection>,
        pick: impl FnOnce(&SnapshotView) -> Arc<T>,
    ) -> Result<Arc<T>, PersistenceError> {
        let view = self
            .snapshot_view()
            .ok_or_else(|| Self::missing_snapshot(name))?;
        if let Some(collection) = collection
            && let Some(error) = view.collection_error(collection)
        {
            return Err(error);
        }
        Ok(pick(&view))
    }

    fn settings_snapshot(&self) -> Result<Arc<AppSettings>, PersistenceError> {
        self.snapshot_or_missing("settings", Some(Collection::Settings), |view| {
            view.settings.clone()
        })
    }

    fn subscriptions_snapshot(&self) -> Result<Arc<Vec<Subscription>>, PersistenceError> {
        self.snapshot_or_missing("subscriptions", Some(Collection::Subscriptions), |view| {
            view.subscriptions.clone()
        })
    }

    fn subscriptions_view(&self) -> Result<(u64, Arc<Vec<Subscription>>), PersistenceError> {
        let view = self
            .snapshot_view()
            .ok_or_else(|| Self::missing_snapshot("subscriptions"))?;
        if let Some(error) = view.collection_error(Collection::Subscriptions) {
            return Err(error);
        }
        Ok((view.revision, view.subscriptions.clone()))
    }

    fn manual_nodes_snapshot(&self) -> Result<Arc<Vec<ManualNode>>, PersistenceError> {
        self.snapshot_or_missing("manual nodes", Some(Collection::ManualNodes), |view| {
            view.manual_nodes.clone()
        })
    }

    fn routing_rules_snapshot(&self) -> Result<Arc<RoutingRuleSet>, PersistenceError> {
        self.snapshot_or_missing("routing rules", Some(Collection::RoutingRules), |view| {
            view.routing_rules.clone()
        })
    }

    fn presets_snapshot(&self) -> Result<Arc<Vec<Preset>>, PersistenceError> {
        self.snapshot_or_missing("presets", None, |view| view.presets.clone())
    }

    fn latency_snapshot(&self) -> Result<Arc<LatencySnapshot>, PersistenceError> {
        self.snapshot_or_missing("latency", None, |view| view.latency.clone())
    }

    fn gate_bridge_error(phase: BridgePhase) -> BridgeError {
        match phase {
            BridgePhase::Connecting | BridgePhase::Syncing => BridgeError::SnapshotPending,
            BridgePhase::Ready | BridgePhase::Reconnecting { .. } | BridgePhase::Failed { .. } => {
                BridgeError::DaemonDisconnected
            }
        }
    }

    fn gate_persistence_error(phase: BridgePhase) -> PersistenceError {
        match phase {
            BridgePhase::Connecting | BridgePhase::Syncing => {
                PersistenceError::CorruptConfig("workspace snapshot has not been received".into())
            }
            BridgePhase::Ready | BridgePhase::Reconnecting { .. } | BridgePhase::Failed { .. } => {
                disconnected_persistence_error()
            }
        }
    }

    fn mutation_gate(&self) -> Result<(), BridgeError> {
        let state = self.phase_state();
        if matches!(state.phase, BridgePhase::Ready) {
            Ok(())
        } else {
            Err(Self::gate_bridge_error(state.phase))
        }
    }

    fn write_epoch(&self) -> Result<u64, PersistenceError> {
        let state = self.phase_state();
        if matches!(state.phase, BridgePhase::Ready) {
            Ok(state.epoch)
        } else {
            Err(Self::gate_persistence_error(state.phase))
        }
    }

    fn check_write_epoch(&self, epoch: u64) -> Result<(), PersistenceError> {
        let state = self.phase_state();
        if !matches!(state.phase, BridgePhase::Ready) {
            return Err(Self::gate_persistence_error(state.phase));
        }
        if state.epoch != epoch {
            return Err(disconnected_persistence_error());
        }
        Ok(())
    }

    fn record_track(&self, track: WriteTrack, error: Option<&PersistenceError>) {
        if matches!(track, WriteTrack::None) {
            return;
        }
        let mut errors = self
            .write_errors
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let slot = match track {
            WriteTrack::None => return,
            WriteTrack::Subscriptions => &mut errors.subscriptions,
            WriteTrack::ManualNodes => &mut errors.manual_nodes,
        };
        *slot = error.map(ToString::to_string);
    }

    fn barrier(&self) -> TransactionResult<()> {
        let (subscriptions, manual_nodes) = {
            let mut errors = self
                .write_errors
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            (errors.subscriptions.take(), errors.manual_nodes.take())
        };
        let message = match (subscriptions, manual_nodes) {
            (Some(subscriptions), Some(manual_nodes)) => {
                format!("subscriptions ({subscriptions}), manual nodes ({manual_nodes})")
            }
            (Some(error), None) => format!("subscriptions ({error})"),
            (None, Some(error)) => format!("manual nodes ({error})"),
            (None, None) => return Ok(()),
        };
        Err(PersistenceError::Io(io::Error::other(message)))
    }

    fn note_connection_failure(&self) {
        let phase = self.phase();
        match phase {
            BridgePhase::Ready => {
                self.set_phase(BridgePhase::Reconnecting { attempt: 1 });
                let next = self.force_reconnect_tx.borrow().wrapping_add(1);
                self.force_reconnect_tx.send_replace(next);
            }
            BridgePhase::Connecting | BridgePhase::Syncing => {
                self.set_phase(BridgePhase::Reconnecting { attempt: 1 });
            }
            BridgePhase::Reconnecting { .. } | BridgePhase::Failed { .. } => {}
        }
    }

    fn bridge_client_error(&self, error: ClientError) -> BridgeError {
        let reconnect = client_error_needs_reconnect(&error);
        let mapped = bridge_error_from_client(error, &self.target.socket);
        if reconnect {
            self.note_connection_failure();
        }
        mapped
    }

    fn persistence_client_error(&self, error: ClientError) -> PersistenceError {
        let reconnect = client_error_needs_reconnect(&error);
        let mapped = persistence_error_from_client(error, &self.target.socket);
        if reconnect {
            self.note_connection_failure();
        }
        mapped
    }

    async fn rpc<T: WireResponse>(
        &self,
        method: Method,
        timeout: Duration,
    ) -> Result<T, BridgeError> {
        match rpc_target::<T>(&self.target, method, timeout).await {
            Ok(value) => Ok(value),
            Err(error) => Err(self.bridge_client_error(error)),
        }
    }

    async fn call_write<T: WireResponse>(
        &self,
        epoch: u64,
        method: Method,
        timeout: Duration,
    ) -> TransactionResult<T> {
        self.check_write_epoch(epoch)?;
        let mut client =
            match DaemonClient::connect(&self.target.socket, &self.target.expected).await {
                Ok(client) => client,
                Err(error) => return Err(self.persistence_client_error(error)),
            };
        let response = match T::call(&mut client, method, timeout).await {
            Ok(response) => response,
            Err(error) => return Err(self.persistence_client_error(error)),
        };
        self.check_write_epoch(epoch)?;
        Ok(response)
    }

    async fn await_revision(
        &self,
        epoch: u64,
        revision: u64,
    ) -> TransactionResult<Arc<SnapshotView>> {
        let mut snapshot_rx = self.snapshot_tx.subscribe();
        let mut phase_rx = self.phase_tx.subscribe();
        loop {
            {
                let state = self.phase_state();
                if state.epoch != epoch {
                    return Err(disconnected_persistence_error());
                }
                if !matches!(state.phase, BridgePhase::Ready) {
                    return Err(Self::gate_persistence_error(state.phase));
                }
            }
            if *snapshot_rx.borrow_and_update() >= revision
                && let Some(view) = self.snapshot_view()
                && view.revision >= revision
            {
                return Ok(view);
            }
            tokio::select! {
                result = snapshot_rx.changed() => if result.is_err() {
                    return Err(writer_stopped_error());
                },
                result = phase_rx.changed() => if result.is_err() {
                    return Err(writer_stopped_error());
                },
            }
        }
    }
}

pub struct DaemonBridge {
    inner: Arc<BridgeInner>,
    _shutdown_tx: watch::Sender<()>,
}

impl DaemonBridge {
    pub fn spawn(
        runtime: Handle,
        target: DaemonTarget,
        logs: LogDelivery,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<BridgeEvent>) {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (phase_tx, _phase_rx) = watch::channel(BridgePhase::Connecting);
        let (snapshot_tx, _snapshot_rx) = watch::channel(0);
        let (retry_tx, retry_rx) = watch::channel(0u64);
        let (force_reconnect_tx, force_reconnect_rx) = watch::channel(0u64);
        let (shutdown_tx, shutdown_rx) = watch::channel(());
        let (writer_tx, writer_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(BridgeInner {
            target: target.clone(),
            runtime: runtime.clone(),
            logs: logs.clone(),
            events_tx,
            phase: Mutex::new(PhaseState {
                phase: BridgePhase::Connecting,
                epoch: 0,
            }),
            phase_tx,
            snapshot: Mutex::new(None),
            snapshot_tx,
            hello: Mutex::new(None),
            writer_tx,
            write_errors: Mutex::new(WriteErrors::default()),
            retry_tx,
            force_reconnect_tx,
        });
        let _ = inner
            .events_tx
            .send(BridgeEvent::Phase(BridgePhase::Connecting));
        let weak = Arc::downgrade(&inner);
        let bridge = Arc::new(DaemonBridge {
            inner: inner.clone(),
            _shutdown_tx: shutdown_tx,
        });
        runtime.spawn(writer_loop(writer_rx, weak.clone(), shutdown_rx.clone()));
        runtime.spawn(run_stream(
            weak,
            target,
            logs,
            shutdown_rx,
            retry_rx,
            force_reconnect_rx,
        ));
        (bridge, events_rx)
    }

    pub fn phase(&self) -> BridgePhase {
        self.inner.phase()
    }

    pub fn socket(&self) -> &Path {
        self.inner.target.socket.as_path()
    }

    pub fn hello(&self) -> Option<HelloResponse> {
        self.inner.hello()
    }

    pub fn retry(&self) {
        let phase = self.inner.phase();
        if !matches!(
            phase,
            BridgePhase::Failed { .. } | BridgePhase::Reconnecting { .. }
        ) {
            return;
        }
        self.inner.set_phase(BridgePhase::Connecting);
        let next = self.inner.retry_tx.borrow().wrapping_add(1);
        self.inner.retry_tx.send_replace(next);
    }

    pub fn revision(&self) -> u64 {
        self.inner.revision()
    }

    pub fn load_errors(&self) -> Vec<CollectionLoadError> {
        self.inner.load_errors()
    }

    pub fn settings_snapshot(&self) -> Result<Arc<AppSettings>, PersistenceError> {
        self.inner.settings_snapshot()
    }

    pub fn subscriptions_snapshot(&self) -> Result<Arc<Vec<Subscription>>, PersistenceError> {
        self.inner.subscriptions_snapshot()
    }

    pub fn subscriptions_view(&self) -> Result<(u64, Arc<Vec<Subscription>>), PersistenceError> {
        self.inner.subscriptions_view()
    }

    pub fn manual_nodes_snapshot(&self) -> Result<Arc<Vec<ManualNode>>, PersistenceError> {
        self.inner.manual_nodes_snapshot()
    }

    pub fn routing_rules_snapshot(&self) -> Result<Arc<RoutingRuleSet>, PersistenceError> {
        self.inner.routing_rules_snapshot()
    }

    pub fn presets_snapshot(&self) -> Result<Arc<Vec<Preset>>, PersistenceError> {
        self.inner.presets_snapshot()
    }

    pub fn latency_snapshot(&self) -> Result<Arc<LatencySnapshot>, PersistenceError> {
        self.inner.latency_snapshot()
    }

    fn spawn_write<T, F, Fut, G>(
        &self,
        track: WriteTrack,
        epoch: u64,
        build: F,
        on_result: G,
    ) -> PersistenceReceipt<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<BridgeInner>, u64) -> Fut + Send + 'static,
        Fut: Future<Output = TransactionResult<T>> + Send + 'static,
        G: FnOnce(&TransactionResult<T>) + Send + 'static,
    {
        let (reply_tx, receipt) = oneshot::channel();
        let job: WriteJob = Box::new(move |inner: Arc<BridgeInner>| {
            Box::pin(async move {
                let result = build(inner.clone(), epoch).await;
                inner.record_track(track, result.as_ref().err());
                on_result(&result);
                let _ = reply_tx.send(result);
            })
        });
        let _ = self.inner.writer_tx.send(job);
        receipt
    }

    fn submit_write<T, F, Fut>(&self, track: WriteTrack, build: F) -> PersistenceReceipt<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<BridgeInner>, u64) -> Fut + Send + 'static,
        Fut: Future<Output = TransactionResult<T>> + Send + 'static,
    {
        match self.inner.write_epoch() {
            Ok(epoch) => self.spawn_write(track, epoch, build, |_| {}),
            Err(error) => {
                self.inner.record_track(track, Some(&error));
                failed_receipt(error)
            }
        }
    }

    pub fn enqueue_save_settings(
        &self,
        settings: AppSettings,
    ) -> PersistenceReceipt<Arc<AppSettings>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let expected = (*inner.settings_snapshot()?).clone();
            let method = Method::SettingsUpdate {
                expected,
                next: settings,
            };
            let (_response, view) =
                execute_write::<SettingsUpdateResult>(&inner, epoch, method, DEFAULT_RPC_TIMEOUT)
                    .await?;
            Ok(view.settings.clone())
        })
    }

    pub fn enqueue_preferences(
        &self,
        baseline: SettingsBaseline,
        settings: AppSettings,
    ) -> PersistenceReceipt<Arc<AppSettings>> {
        let (expected, submit_epoch) = baseline.submit(&settings);
        let epoch = match self.inner.write_epoch() {
            Ok(epoch) => epoch,
            Err(error) => {
                baseline.fail(submit_epoch);
                return failed_receipt(error);
            }
        };
        let baseline_for_result = baseline;
        self.spawn_write(
            WriteTrack::None,
            epoch,
            move |inner, epoch| async move {
                let current = inner.settings_snapshot()?;
                let expected = keep_last_success(expected, current.as_ref());
                if expected != *current {
                    return Err(PersistenceError::InvalidSettings(
                        SETTINGS_CONFLICT_MESSAGE.into(),
                    ));
                }
                let next = keep_last_success(settings, current.as_ref());
                let method = Method::SettingsUpdate { expected, next };
                let (_response, view) = execute_write::<SettingsUpdateResult>(
                    &inner,
                    epoch,
                    method,
                    DEFAULT_RPC_TIMEOUT,
                )
                .await?;
                Ok(view.settings.clone())
            },
            move |result| match result {
                Ok(committed) => baseline_for_result.commit(submit_epoch, committed.as_ref()),
                Err(_) => baseline_for_result.fail(submit_epoch),
            },
        )
    }

    pub fn enqueue_routing_rules_update(
        &self,
        expected: RoutingRuleSet,
        next: RoutingRuleSet,
    ) -> PersistenceReceipt<Arc<RoutingRuleSet>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (_response, view) = execute_write::<RoutingRulesUpdateResult>(
                &inner,
                epoch,
                Method::RoutingRulesUpdate { expected, next },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.routing_rules.clone())
        })
    }

    pub fn enqueue_save_routing_rules(
        &self,
        routing_rules: RoutingRuleSet,
    ) -> PersistenceReceipt<Arc<RoutingRuleSet>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let expected = (*inner.routing_rules_snapshot()?).clone();
            let (_response, view) = execute_write::<RoutingRulesUpdateResult>(
                &inner,
                epoch,
                Method::RoutingRulesUpdate {
                    expected,
                    next: routing_rules,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.routing_rules.clone())
        })
    }

    pub fn subscription_add(
        &self,
        name: String,
        source: SubscriptionSource,
    ) -> PersistenceReceipt<AddResult> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (result, _view) = execute_write::<AddResult>(
                &inner,
                epoch,
                Method::SubscriptionAdd { name, source },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(result)
        })
    }

    pub fn subscription_update(
        &self,
        subscription: Subscription,
        expected: u64,
    ) -> PersistenceReceipt<Arc<Vec<Subscription>>> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::SubscriptionUpdate {
                    subscription,
                    expected,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.subscriptions.clone())
        })
    }

    pub fn subscription_remove(&self, id: String) -> PersistenceReceipt<Arc<Vec<Subscription>>> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::SubscriptionRemove { id },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.subscriptions.clone())
        })
    }

    pub fn subscription_refresh(
        &self,
        id: String,
    ) -> PersistenceReceipt<SubscriptionRefreshResult> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (result, _view) = execute_write::<SubscriptionRefreshResult>(
                &inner,
                epoch,
                Method::SubscriptionRefresh { id },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(result)
        })
    }

    pub fn subscriptions_move(
        &self,
        source_id: String,
        target_id: String,
        expected: u64,
    ) -> PersistenceReceipt<Arc<Vec<Subscription>>> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::SubscriptionsMove {
                    source_id,
                    target_id,
                    expected,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.subscriptions.clone())
        })
    }

    pub fn subscription_node_move(
        &self,
        subscription_id: String,
        source_id: String,
        target_id: String,
        expected: u64,
    ) -> PersistenceReceipt<Arc<Vec<Subscription>>> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::SubscriptionNodeMove {
                    subscription_id,
                    source_id,
                    target_id,
                    expected,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.subscriptions.clone())
        })
    }

    pub fn subscription_import(
        &self,
        name: String,
        content: String,
    ) -> PersistenceReceipt<SubscriptionImportResult> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (result, _view) = execute_write::<SubscriptionImportResult>(
                &inner,
                epoch,
                Method::SubscriptionImport { name, content },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(result)
        })
    }

    pub fn manual_node_add(&self, node: ManualNode) -> PersistenceReceipt<MutationResult> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (result, _view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::ManualNodeAdd { node },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(result)
        })
    }

    pub fn manual_node_import(
        &self,
        uri: String,
        remark: Option<String>,
    ) -> PersistenceReceipt<AddResult> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (result, _view) = execute_write::<AddResult>(
                &inner,
                epoch,
                Method::ManualNodeImport { uri, remark },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(result)
        })
    }

    pub fn manual_node_update(&self, node: ManualNode) -> PersistenceReceipt<Arc<Vec<ManualNode>>> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::ManualNodeUpdate { node },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.manual_nodes.clone())
        })
    }

    pub fn manual_node_remove(&self, id: String) -> PersistenceReceipt<Arc<Vec<ManualNode>>> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::ManualNodeRemove { id },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.manual_nodes.clone())
        })
    }

    pub fn manual_nodes_move(
        &self,
        source_id: String,
        target_id: String,
        expected: u64,
    ) -> PersistenceReceipt<Arc<Vec<ManualNode>>> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::ManualNodesMove {
                    source_id,
                    target_id,
                    expected,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.manual_nodes.clone())
        })
    }

    pub fn manual_node_replace_uri(
        &self,
        id: String,
        uri: String,
    ) -> PersistenceReceipt<Arc<Vec<ManualNode>>> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::ManualNodeReplaceUri { id, uri },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.manual_nodes.clone())
        })
    }

    pub fn clear_node_samples(
        &self,
        node_ref: ConnectionNodeRef,
    ) -> PersistenceReceipt<Arc<LatencySnapshot>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::SamplesClear { node_ref },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.latency.clone())
        })
    }

    pub fn discard_session_changes(&self) -> PersistenceReceipt<MutationResult> {
        let expected = self.revision();
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (result, _view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::SessionDiscardChanges { expected },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(result)
        })
    }

    pub fn enqueue_save_preset(&self, preset: Preset) -> PersistenceReceipt<Arc<Vec<Preset>>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::PresetSave { preset },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.presets.clone())
        })
    }

    pub fn enqueue_delete_preset(&self, name: String) -> PersistenceReceipt<Arc<Vec<Preset>>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::PresetDelete { name },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.presets.clone())
        })
    }

    pub fn enqueue_reset_settings(&self) -> PersistenceReceipt<Arc<AppSettings>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::CollectionReset {
                    collection: Collection::Settings,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.settings.clone())
        })
    }

    pub fn enqueue_reset_subscriptions(&self) -> PersistenceReceipt<Arc<Vec<Subscription>>> {
        self.submit_write(WriteTrack::Subscriptions, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::CollectionReset {
                    collection: Collection::Subscriptions,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.subscriptions.clone())
        })
    }

    pub fn enqueue_reset_manual_nodes(&self) -> PersistenceReceipt<Arc<Vec<ManualNode>>> {
        self.submit_write(WriteTrack::ManualNodes, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::CollectionReset {
                    collection: Collection::ManualNodes,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.manual_nodes.clone())
        })
    }

    pub fn enqueue_reset_routing_rules(&self) -> PersistenceReceipt<Arc<RoutingRuleSet>> {
        self.submit_write(WriteTrack::None, move |inner, epoch| async move {
            let (_response, view) = execute_write::<MutationResult>(
                &inner,
                epoch,
                Method::CollectionReset {
                    collection: Collection::RoutingRules,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
            Ok(view.routing_rules.clone())
        })
    }

    pub async fn flush(&self) -> TransactionResult<()> {
        let (reply_tx, receipt) = oneshot::channel();
        let job: WriteJob = Box::new(move |inner: Arc<BridgeInner>| {
            Box::pin(async move {
                let _ = reply_tx.send(inner.barrier());
            })
        });
        if self.inner.writer_tx.send(job).is_err() {
            return Err(writer_stopped_error());
        }
        match receipt.await {
            Ok(result) => result,
            Err(_) => Err(writer_stopped_error()),
        }
    }

    pub async fn connect(
        &self,
        target: Option<ConnectionNodeRef>,
    ) -> Result<SessionStatus, BridgeError> {
        self.inner.mutation_gate()?;
        self.inner
            .rpc(Method::Connect { target }, SESSION_RPC_TIMEOUT)
            .await
    }

    pub async fn connect_node(
        &self,
        node_ref: ConnectionNodeRef,
    ) -> Result<SessionStatus, BridgeError> {
        self.inner.mutation_gate()?;
        self.inner
            .rpc(Method::ConnectNode { node_ref }, SESSION_RPC_TIMEOUT)
            .await
    }

    pub async fn disconnect(&self) -> Result<SessionStatus, BridgeError> {
        self.inner.mutation_gate()?;
        self.inner
            .rpc(Method::Disconnect, SESSION_RPC_TIMEOUT)
            .await
    }

    pub async fn apply_and_restart(
        &self,
        settings: Option<SettingsUpdate>,
        routing_rules: Option<RoutingRulesUpdate>,
    ) -> Result<SessionStatus, BridgeError> {
        self.inner.mutation_gate()?;
        self.inner
            .rpc(
                Method::ApplyAndRestart {
                    settings,
                    routing_rules,
                },
                SESSION_RPC_TIMEOUT,
            )
            .await
    }

    pub async fn daemon_status(&self) -> Result<DaemonStatus, BridgeError> {
        self.inner
            .rpc(Method::DaemonStatus, DEFAULT_RPC_TIMEOUT)
            .await
    }

    pub async fn recovery_status(&self) -> Result<RecoveryState, BridgeError> {
        self.inner
            .rpc(Method::RecoveryStatus, DEFAULT_RPC_TIMEOUT)
            .await
    }

    pub fn recover(
        &self,
        iface: String,
        backend: BackendType,
    ) -> Receipt<Result<RecoveryState, BridgeError>> {
        self.spawn_mutation_receipt(Method::Recover { iface, backend }, SESSION_RPC_TIMEOUT)
    }

    pub fn recover_pending(
        &self,
        kind: RecoveryKind,
        operator_release: bool,
    ) -> Receipt<Result<RecoveryState, BridgeError>> {
        self.spawn_mutation_receipt(
            Method::RecoverPending {
                expected_kind: kind,
                operator_release,
            },
            SESSION_RPC_TIMEOUT,
        )
    }

    pub async fn probe_ping(
        &self,
        nodes: Vec<ConnectionNodeRef>,
    ) -> Result<PingReport, BridgeError> {
        self.inner
            .rpc(Method::ProbePing { nodes }, PING_RPC_TIMEOUT)
            .await
    }

    pub async fn probe_real_delay(
        &self,
        nodes: Vec<ConnectionNodeRef>,
    ) -> Result<RealDelayReport, BridgeError> {
        self.inner
            .rpc(Method::ProbeRealDelay { nodes }, PROBE_RPC_TIMEOUT)
            .await
    }

    pub async fn probe_geo_availability(
        &self,
        nodes: Vec<ConnectionNodeRef>,
    ) -> Result<RealDelayReport, BridgeError> {
        self.inner
            .rpc(Method::ProbeGeoAvailability { nodes }, PROBE_RPC_TIMEOUT)
            .await
    }

    pub async fn probe_observatory(
        &self,
        backend: BackendType,
        port: u16,
    ) -> Result<ObservatoryReport, BridgeError> {
        self.inner
            .rpc(
                Method::ProbeObservatory { backend, port },
                PROBE_RPC_TIMEOUT,
            )
            .await
    }

    pub async fn probe_privileges(&self) -> Result<PrivilegesReport, BridgeError> {
        self.inner
            .rpc(Method::ProbePrivileges, DEFAULT_RPC_TIMEOUT)
            .await
    }

    pub async fn privilege_grant(&self) -> Result<PrivilegesReport, BridgeError> {
        self.inner.mutation_gate()?;
        self.inner
            .rpc(Method::PrivilegeGrant, GRANT_RPC_TIMEOUT)
            .await
    }

    pub async fn config_preview(
        &self,
        node_ref: ConnectionNodeRef,
    ) -> Result<ConfigPreviewResult, BridgeError> {
        self.inner
            .rpc(Method::ConfigPreview { node_ref }, DEFAULT_RPC_TIMEOUT)
            .await
    }

    pub async fn geodata_status(&self) -> Result<GeodataStatus, BridgeError> {
        self.inner
            .rpc(Method::GeodataStatus, DEFAULT_RPC_TIMEOUT)
            .await
    }

    pub fn geodata_refresh(&self) -> Receipt<Result<GeodataStatus, BridgeError>> {
        self.spawn_mutation_receipt(Method::GeodataRefresh, GEODATA_RPC_TIMEOUT)
    }

    fn spawn_mutation_receipt<T: WireResponse + Send + 'static>(
        &self,
        method: Method,
        timeout: Duration,
    ) -> Receipt<Result<T, BridgeError>> {
        let (reply_tx, receipt) = oneshot::channel();
        if let Err(error) = self.inner.mutation_gate() {
            let _ = reply_tx.send(Err(error));
            return receipt;
        }
        let target = self.inner.target.clone();
        let weak = Arc::downgrade(&self.inner);
        self.inner.runtime.spawn(async move {
            let result = match rpc_target::<T>(&target, method, timeout).await {
                Ok(value) => Ok(value),
                Err(error) => match weak.upgrade() {
                    Some(inner) => Err(inner.bridge_client_error(error)),
                    None => Err(bridge_error_from_client(error, &target.socket)),
                },
            };
            let _ = reply_tx.send(result);
        });
        receipt
    }
}

async fn rpc_target<T: WireResponse>(
    target: &DaemonTarget,
    method: Method,
    timeout: Duration,
) -> Result<T, ClientError> {
    let mut client = DaemonClient::connect(&target.socket, &target.expected).await?;
    T::call(&mut client, method, timeout).await
}

async fn execute_write<T: WireResponse + ResponseRevision>(
    inner: &Arc<BridgeInner>,
    epoch: u64,
    method: Method,
    timeout: Duration,
) -> TransactionResult<(T, Arc<SnapshotView>)> {
    let response = inner.call_write::<T>(epoch, method, timeout).await?;
    let revision = response.response_revision();
    let view = inner.await_revision(epoch, revision).await?;
    Ok((response, view))
}

async fn writer_loop(
    mut rx: mpsc::UnboundedReceiver<WriteJob>,
    weak: Weak<BridgeInner>,
    mut shutdown_rx: watch::Receiver<()>,
) {
    loop {
        let job = tokio::select! {
            _ = shutdown_rx.changed() => return,
            job = rx.recv() => match job {
                Some(job) => job,
                None => return,
            },
        };
        let Some(inner) = weak.upgrade() else {
            return;
        };
        tokio::select! {
            _ = shutdown_rx.changed() => return,
            _ = job(inner) => {}
        }
    }
}

async fn run_stream(
    weak: Weak<BridgeInner>,
    target: DaemonTarget,
    logs: LogDelivery,
    mut shutdown_rx: watch::Receiver<()>,
    mut retry_rx: watch::Receiver<u64>,
    mut force_reconnect_rx: watch::Receiver<u64>,
) {
    let mut attempts: u32 = 0;
    let mut allow_spawn = true;

    'connect: loop {
        if weak.upgrade().is_none() || shutdown_rx.has_changed().unwrap_or(true) {
            return;
        }
        let reached_ready = connect_and_stream_once(
            &weak,
            &target,
            &logs,
            allow_spawn,
            &mut shutdown_rx,
            &mut force_reconnect_rx,
        )
        .await;
        if weak.upgrade().is_none() || shutdown_rx.has_changed().unwrap_or(true) {
            return;
        }
        if reached_ready {
            attempts = 0;
        }
        allow_spawn = false;

        attempts = attempts.wrapping_add(1);
        if attempts > RECONNECT_MAX_ATTEMPTS {
            if let Some(inner) = weak.upgrade() {
                inner.set_phase(BridgePhase::Failed { manual_retry: true });
            }
            tokio::select! {
                _ = shutdown_rx.changed() => return,
                result = retry_rx.changed() => {
                    if result.is_err() {
                        return;
                    }
                    retry_rx.borrow_and_update();
                    allow_spawn = true;
                    attempts = 0;
                    if let Some(inner) = weak.upgrade() {
                        inner.set_phase(BridgePhase::Connecting);
                    }
                    continue 'connect;
                }
            }
        } else {
            if let Some(inner) = weak.upgrade() {
                inner.set_phase(BridgePhase::Reconnecting { attempt: attempts });
            }
            tokio::select! {
                _ = shutdown_rx.changed() => return,
                result = retry_rx.changed() => {
                    if result.is_err() {
                        return;
                    }
                    retry_rx.borrow_and_update();
                    allow_spawn = true;
                    attempts = 0;
                    if let Some(inner) = weak.upgrade() {
                        inner.set_phase(BridgePhase::Connecting);
                    }
                    continue 'connect;
                }
                _ = tokio::time::sleep(RECONNECT_DELAY) => {}
            }
        }
    }
}

async fn connect_and_stream_once(
    weak: &Weak<BridgeInner>,
    target: &DaemonTarget,
    logs: &LogDelivery,
    allow_spawn: bool,
    shutdown_rx: &mut watch::Receiver<()>,
    force_reconnect_rx: &mut watch::Receiver<u64>,
) -> bool {
    let connected = tokio::select! {
        result = target.connect(allow_spawn) => result,
        _ = shutdown_rx.changed() => return false,
    };
    let mut client = match connected {
        Ok(client) => client,
        Err(error) => {
            report_error(weak, error);
            return false;
        }
    };
    let Some(inner) = weak.upgrade() else {
        return false;
    };
    inner.set_phase(BridgePhase::Syncing);
    drop(inner);

    let hello = tokio::select! {
        result = client.call_with_timeout::<HelloResponse>(
            Method::Hello(HelloRequest::new(
                "v2ray-rs-ui",
                vec!["events".into(), "logs".into()],
            )),
            v2ray_rs_protocol::HELLO_TIMEOUT,
        ) => result,
        _ = shutdown_rx.changed() => return false,
    };
    match hello {
        Ok(response) => {
            if let Some(inner) = weak.upgrade() {
                inner.set_hello(response);
            }
        }
        Err(error) => {
            report_error(
                weak,
                bridge_error_from_client(error, &target.socket).to_string(),
            );
            return false;
        }
    }

    let subscribed = tokio::select! {
        result = client.subscribe_workspace(true, true, SUBSCRIBE_TIMEOUT) => result,
        _ = shutdown_rx.changed() => return false,
    };
    let snapshot = match subscribed {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => {
            report_error(
                weak,
                "daemon did not return a workspace snapshot on subscribe".into(),
            );
            return false;
        }
        Err(error) => {
            report_error(
                weak,
                bridge_error_from_client(error, &target.socket).to_string(),
            );
            return false;
        }
    };
    force_reconnect_rx.borrow_and_update();
    let Some(inner) = weak.upgrade() else {
        return false;
    };
    let revision = snapshot.revision;
    inner.install_snapshot(snapshot);
    inner.set_phase(BridgePhase::Ready);
    let _ = inner.events_tx.send(BridgeEvent::Snapshot { revision });
    drop(inner);

    let mut assembler = SnapshotAssembler::new();
    loop {
        let raw = tokio::select! {
            _ = shutdown_rx.changed() => return true,
            _ = force_reconnect_rx.changed() => return true,
            result = client.read_raw() => result,
        };
        match raw {
            Ok(Some(RawFrame::Event(event))) => {
                let is_snapshot = matches!(
                    &event,
                    Event::SnapshotPart { .. } | Event::SnapshotCommit { .. }
                );
                if is_snapshot {
                    match assembler.apply_event(&event) {
                        Ok(Some(snapshot)) => {
                            let Some(inner) = weak.upgrade() else {
                                return true;
                            };
                            let revision = snapshot.revision;
                            inner.install_snapshot(snapshot);
                            let _ = inner.events_tx.send(BridgeEvent::Snapshot { revision });
                        }
                        Ok(None) => {}
                        Err(error) => {
                            report_error(weak, error.to_string());
                            return true;
                        }
                    }
                } else {
                    let Some(inner) = weak.upgrade() else {
                        return true;
                    };
                    let _ = inner.events_tx.send(BridgeEvent::Daemon(event));
                }
            }
            Ok(Some(RawFrame::Log(batch))) => {
                if logs.deliver_log(batch.generation, batch.lines, batch.dropped) {
                    let Some(inner) = weak.upgrade() else {
                        return true;
                    };
                    let _ = inner.events_tx.send(BridgeEvent::Logs);
                }
            }
            Ok(Some(RawFrame::Response(_))) | Ok(Some(RawFrame::Request(_))) => {
                report_error(
                    weak,
                    "daemon sent an unexpected frame on the workspace stream".into(),
                );
                return true;
            }
            Ok(None) => return true,
            Err(error) => {
                report_error(
                    weak,
                    bridge_error_from_client(error, &target.socket).to_string(),
                );
                return true;
            }
        }
    }
}

fn report_error(weak: &Weak<BridgeInner>, message: String) {
    if let Some(inner) = weak.upgrade() {
        let _ = inner.events_tx.send(BridgeEvent::Error(message));
    }
}

fn failed_receipt<T>(error: PersistenceError) -> PersistenceReceipt<T> {
    let (reply_tx, receipt) = oneshot::channel();
    let _ = reply_tx.send(Err(error));
    receipt
}

fn writer_stopped_error() -> PersistenceError {
    PersistenceError::CorruptConfig("workspace writer stopped".into())
}

fn disconnected_persistence_error() -> PersistenceError {
    PersistenceError::Io(io::Error::new(
        io::ErrorKind::NotConnected,
        "daemon connection is unavailable",
    ))
}

fn client_error_needs_reconnect(error: &ClientError) -> bool {
    !matches!(error, ClientError::Protocol(ProtocolError::Remote(_)))
}

fn map_error_body(body: v2ray_rs_protocol::ErrorBody, socket: &Path) -> PersistenceError {
    match body.code {
        ErrorCode::SettingsConflict => {
            PersistenceError::InvalidSettings(SETTINGS_CONFLICT_MESSAGE.into())
        }
        ErrorCode::ValidationFailed | ErrorCode::RecoveryPending => {
            PersistenceError::InvalidSettings(body.message)
        }
        ErrorCode::Internal => PersistenceError::CorruptConfig(body.message),
        ErrorCode::Unauthorized | ErrorCode::VersionMismatch => {
            PersistenceError::InvalidDaemonSocket {
                path: socket.to_path_buf(),
                reason: body.message,
            }
        }
        ErrorCode::PayloadTooLarge => PersistenceError::Io(io::Error::other(body.message)),
        ErrorCode::UnknownMethod => PersistenceError::CorruptConfig(body.message),
    }
}

fn bridge_error_from_client(error: ClientError, socket: &Path) -> BridgeError {
    match error {
        ClientError::Unreachable { path, source } => BridgeError::Unreachable {
            path,
            reason: source.to_string(),
        },
        ClientError::Unauthorized { path, reason } => BridgeError::Unauthorized { path, reason },
        ClientError::Timeout { method, secs } => BridgeError::Timeout { method, secs },
        ClientError::Protocol(ProtocolError::IdentityMismatch(reason)) => {
            BridgeError::VersionMismatch(reason)
        }
        ClientError::Protocol(ProtocolError::Remote(body)) => match body.code {
            ErrorCode::Unauthorized => BridgeError::Unauthorized {
                path: socket.to_path_buf(),
                reason: body.message,
            },
            ErrorCode::VersionMismatch => BridgeError::VersionMismatch(body.message),
            _ => BridgeError::Persistence(map_error_body(body, socket)),
        },
        ClientError::Protocol(other) => {
            BridgeError::Persistence(PersistenceError::CorruptConfig(other.to_string()))
        }
    }
}

fn persistence_error_from_client(error: ClientError, socket: &Path) -> PersistenceError {
    match error {
        ClientError::Unreachable { source, .. } => PersistenceError::Io(source),
        ClientError::Timeout { method, secs } => PersistenceError::Io(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{method} timed out after {secs}s"),
        )),
        ClientError::Unauthorized { path, reason } => {
            PersistenceError::InvalidDaemonSocket { path, reason }
        }
        ClientError::Protocol(ProtocolError::Remote(body)) => map_error_body(body, socket),
        ClientError::Protocol(other) => PersistenceError::CorruptConfig(other.to_string()),
    }
}
