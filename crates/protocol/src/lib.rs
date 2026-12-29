pub mod client;
pub mod discovery;
pub mod error;
pub mod frame;
pub mod snapshot;
pub mod types;

pub use client::{
    ClientConnection, ClientError, DEFAULT_RPC_TIMEOUT, DaemonClient, HELLO_TIMEOUT, call, connect,
    hello, read_event, read_log,
};
pub use discovery::{SocketDiscovery, resolve_socket};
pub use error::{ErrorBody, ErrorCode, ProtocolError, RequestDecodeError};
pub use frame::{
    Frame, FrameReader, FrameWriter, Header, LogBatch, Method, RawFrame, RawRequest, Request,
    Response, Success, decode_frame, decode_raw_frame, encode_frame, split_log_batch,
};
pub use snapshot::{
    SnapshotAssembler, SnapshotBody, SnapshotPart, WorkspaceSnapshot, split_snapshot,
};
pub use types::{
    AddResult, Collection, CollectionLoadError, ConfigPreviewResult, DaemonShutdownResult,
    DaemonStatus, DirectoryIdentity, DiscardResult, Event, ExpectedIdentity, GeodataStatus,
    HealthView, HelloRequest, HelloResponse, HelperAccess, LaunchedSession, MutationResult,
    ObservatoryReport, ObservatoryStatus, PingReport, PrivilegesReport, ProcessState,
    RealDelayReport, RecoveryKind, RecoveryState, RoutingRulesUpdate, RoutingRulesUpdateResult,
    SessionStatus, SettingsUpdate, SettingsUpdateResult, ShutdownReason, SubscribeResult,
    SubscriptionImportResult, SubscriptionRefreshResult, WorkspaceSnapshotResult, verify_identity,
};
pub use v2ray_rs_core::persistence::RuntimeMode;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LOG_BATCH_BYTES: usize = 64 * 1024;
pub const MAX_SNAPSHOT_NODES_PER_PART: usize = 256;
