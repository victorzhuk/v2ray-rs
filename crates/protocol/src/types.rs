use std::borrow::Borrow;
use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use v2ray_rs_core::geodata::GeodataMetadata;
use v2ray_rs_core::models::{
    AppSettings, ConnectionMetadata, EgressSample, HostOverride, RoutingRuleSet, VerdictRecord,
};
use v2ray_rs_core::persistence::{AppPaths, RuntimeMode};

use crate::PROTOCOL_VERSION;
use crate::error::{ErrorBody, ProtocolError};
use crate::snapshot::SnapshotBody;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloRequest {
    pub protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub client: String,
}

impl HelloRequest {
    pub fn new(client: impl Into<String>, capabilities: Vec<String>) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            capabilities,
            client: client.into(),
        }
    }

    pub fn validate_version(&self) -> Result<(), ErrorBody> {
        if self.protocol_version == PROTOCOL_VERSION {
            Ok(())
        } else {
            Err(ErrorBody::version_mismatch())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectoryIdentity {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl DirectoryIdentity {
    pub fn from_paths(paths: &AppPaths) -> Self {
        Self {
            config_dir: paths.config_dir().to_path_buf(),
            data_dir: paths.data_dir().to_path_buf(),
            cache_dir: paths.cache_dir().to_path_buf(),
            runtime_dir: paths.runtime_dir().to_path_buf(),
            state_dir: paths.state_dir().to_path_buf(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloResponse {
    pub server_version: String,
    pub protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub runtime_mode: RuntimeMode,
    pub profile: String,
    pub directories: Option<DirectoryIdentity>,
    pub daemon_uid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedIdentity {
    pub runtime_mode: RuntimeMode,
    pub profile: String,
    pub directories: Option<DirectoryIdentity>,
}

impl ExpectedIdentity {
    pub fn from_paths(paths: &AppPaths) -> Self {
        let runtime_mode = paths.runtime_mode();
        let directories = match runtime_mode {
            RuntimeMode::User => Some(DirectoryIdentity::from_paths(paths)),
            RuntimeMode::System => None,
        };
        Self {
            runtime_mode,
            profile: paths.profile().qualifier(),
            directories,
        }
    }
}

pub fn verify_identity(
    hello: &HelloResponse,
    expected: impl Borrow<ExpectedIdentity>,
) -> Result<(), ProtocolError> {
    let expected = expected.borrow();
    if hello.runtime_mode != expected.runtime_mode {
        return Err(ProtocolError::IdentityMismatch(format!(
            "runtime mode mismatch: expected {:?}, got {:?}",
            expected.runtime_mode, hello.runtime_mode
        )));
    }
    if hello.profile != expected.profile {
        return Err(ProtocolError::IdentityMismatch(format!(
            "profile mismatch: expected `{}`, got `{}`",
            expected.profile, hello.profile
        )));
    }
    if hello.directories != expected.directories {
        return Err(ProtocolError::IdentityMismatch(
            "resolved directory set does not match the expected workspace".into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProcessState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Error { message: String },
}

impl From<v2ray_rs_core::state::ProcessState> for ProcessState {
    fn from(state: v2ray_rs_core::state::ProcessState) -> Self {
        match state {
            v2ray_rs_core::state::ProcessState::Stopped => Self::Stopped,
            v2ray_rs_core::state::ProcessState::Starting => Self::Starting,
            v2ray_rs_core::state::ProcessState::Running => Self::Running,
            v2ray_rs_core::state::ProcessState::Stopping => Self::Stopping,
            v2ray_rs_core::state::ProcessState::Error(message) => Self::Error { message },
        }
    }
}

impl From<ProcessState> for v2ray_rs_core::state::ProcessState {
    fn from(state: ProcessState) -> Self {
        match state {
            ProcessState::Stopped => Self::Stopped,
            ProcessState::Starting => Self::Starting,
            ProcessState::Running => Self::Running,
            ProcessState::Stopping => Self::Stopping,
            ProcessState::Error { message } => Self::Error(message),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HelperAccess {
    Ready,
    #[default]
    Missing,
    EnrollmentRequired,
    ReloginRequired,
    Permissions,
    NoExec,
    ProbeFailed {
        detail: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Collection {
    Settings,
    Subscriptions,
    ManualNodes,
    RoutingRules,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionLoadError {
    pub collection: Collection,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryKind {
    Tun,
    AntiDpi,
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RecoveryState {
    Clean,
    Pending {
        kind: RecoveryKind,
        detail: String,
        operator_action: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShutdownReason {
    Signal { name: String },
    Requested,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeodataStatus {
    pub geoip_present: bool,
    pub geosite_present: bool,
    #[serde(default)]
    pub metadata: Option<GeodataMetadata>,
    #[serde(default)]
    pub updating: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthView {
    pub healthy: bool,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchedSession {
    pub tun_enabled: bool,
    pub diverges: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStatus {
    pub generation: u64,
    pub state: ProcessState,
    #[serde(default)]
    pub metadata: Option<ConnectionMetadata>,
    #[serde(default)]
    pub health: Option<HealthView>,
    #[serde(default)]
    pub launched: Option<LaunchedSession>,
}

impl Default for SessionStatus {
    fn default() -> Self {
        Self {
            generation: 0,
            state: ProcessState::Stopped,
            metadata: None,
            health: None,
            launched: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub server_version: String,
    pub protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub runtime_mode: RuntimeMode,
    pub profile: String,
    #[serde(default)]
    pub directories: Option<DirectoryIdentity>,
    pub daemon_uid: u32,
    pub pid: u32,
    pub session: SessionStatus,
    pub recovery: RecoveryState,
    pub geodata: GeodataStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeResult {
    pub events: bool,
    pub logs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSnapshotResult {
    pub revision: u64,
    pub part_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsUpdate {
    pub expected: AppSettings,
    pub next: AppSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsUpdateResult {
    pub revision: u64,
    pub settings: AppSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRulesUpdate {
    pub expected: RoutingRuleSet,
    pub next: RoutingRuleSet,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRulesUpdateResult {
    pub revision: u64,
    pub routing_rules: RoutingRuleSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationResult {
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddResult {
    pub revision: u64,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionRefreshResult {
    pub revision: u64,
    pub node_count: usize,
    pub added: usize,
    pub removed: usize,
    pub unchanged: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionImportResult {
    pub revision: u64,
    pub id: String,
    pub node_count: usize,
}

pub type DiscardResult = MutationResult;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingReport {
    pub results: Vec<Option<u64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RealDelayReport {
    pub results: Vec<Option<u64>>,
    #[serde(default)]
    pub egress: Vec<Option<EgressSample>>,
    #[serde(default)]
    pub verdicts: Vec<HashMap<String, VerdictRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryStatus {
    pub outbound_tag: String,
    pub delay_ms: Option<u64>,
    pub alive: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryReport {
    pub statuses: Vec<ObservatoryStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivilegesReport {
    pub helper: HelperAccess,
    pub helper_path: PathBuf,
    pub antidpi_path: PathBuf,
    #[serde(default)]
    pub antidpi_access: HelperAccess,
    pub antidpi_caps: bool,
    #[serde(default)]
    pub antidpi_caps_error: Option<String>,
    pub net_admin: bool,
    #[serde(default)]
    pub net_admin_error: Option<String>,
    #[serde(default)]
    pub backend_net_admin: bool,
    #[serde(default)]
    pub backend_net_admin_error: Option<String>,
    pub grant_eligible: bool,
    pub host_ipv6: bool,
    #[serde(default)]
    pub helper_stale: bool,
    #[serde(default)]
    pub antidpi_stale: bool,
    #[serde(default)]
    pub relocation_required: bool,
    #[serde(default)]
    pub bypass_wrapper_on_disk: bool,
    #[serde(default)]
    pub bypass_user_exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigPreviewResult {
    pub config: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonShutdownResult {
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    SessionState {
        generation: u64,
        state: ProcessState,
        #[serde(default)]
        metadata: Option<ConnectionMetadata>,
    },
    Health {
        generation: u64,
        healthy: bool,
        #[serde(default)]
        detail: Option<String>,
    },
    DnsHealth {
        generation: u64,
        ok: bool,
    },
    TunGrantRequired {
        generation: u64,
    },
    CleanupPending {
        generation: u64,
        detail: String,
    },
    CleanupRecoveryRequired {
        generation: u64,
        detail: String,
    },
    EngineDegraded {
        generation: u64,
        detail: String,
    },
    NodePins {
        generation: u64,
        pins: Vec<HostOverride>,
    },
    Advisory {
        message: String,
        #[serde(default)]
        subscription_id: Option<String>,
    },
    SnapshotPart {
        revision: u64,
        part_index: u32,
        part_count: u32,
        body: SnapshotBody,
    },
    SnapshotCommit {
        revision: u64,
    },
    Recovery {
        state: RecoveryState,
    },
    Geodata {
        status: GeodataStatus,
    },
    Shutdown {
        reason: ShutdownReason,
    },
}

impl Event {
    pub fn snapshot_part(&self) -> Option<crate::snapshot::SnapshotPart> {
        match self {
            Self::SnapshotPart {
                revision,
                part_index,
                part_count,
                body,
            } => Some(crate::snapshot::SnapshotPart {
                revision: *revision,
                part_index: *part_index,
                part_count: *part_count,
                body: body.clone(),
            }),
            _ => None,
        }
    }
}
