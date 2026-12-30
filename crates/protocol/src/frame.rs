use std::io;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, ManualNode, Preset, RoutingRuleSet, Subscription,
    SubscriptionSource,
};

use crate::error::{ErrorBody, ProtocolError, RequestDecodeError};
use crate::types::{
    AddResult, Collection, ConfigPreviewResult, DaemonShutdownResult, DaemonStatus, Event,
    GeodataStatus, HelloRequest, HelloResponse, MutationResult, ObservatoryReport, PingReport,
    PrivilegesReport, RealDelayReport, RecoveryKind, RecoveryState, RoutingRulesUpdate,
    RoutingRulesUpdateResult, SessionStatus, SettingsUpdate, SettingsUpdateResult, SubscribeResult,
    SubscriptionImportResult, SubscriptionRefreshResult, WorkspaceSnapshotResult,
};
use crate::{MAX_FRAME_BYTES, MAX_LOG_BATCH_BYTES};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub id: u64,
    pub method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Method {
    Hello(HelloRequest),
    Subscribe {
        events: bool,
        logs: bool,
    },
    Unsubscribe,
    WorkspaceSnapshot,
    SettingsUpdate {
        expected: AppSettings,
        next: AppSettings,
    },
    RoutingRulesUpdate {
        expected: RoutingRuleSet,
        next: RoutingRuleSet,
    },
    PresetSave {
        preset: Preset,
    },
    PresetDelete {
        name: String,
    },
    SubscriptionAdd {
        name: String,
        source: SubscriptionSource,
    },
    SubscriptionUpdate {
        subscription: Subscription,
        expected: u64,
    },
    SubscriptionRemove {
        id: String,
    },
    SubscriptionRefresh {
        id: String,
    },
    SubscriptionsMove {
        source_id: String,
        target_id: String,
        expected: u64,
    },
    SubscriptionNodeMove {
        subscription_id: String,
        source_id: String,
        target_id: String,
        expected: u64,
    },
    SubscriptionImport {
        name: String,
        content: String,
    },
    ManualNodeAdd {
        node: ManualNode,
    },
    ManualNodeImport {
        uri: String,
        remark: Option<String>,
    },
    ManualNodeUpdate {
        node: ManualNode,
    },
    ManualNodeReplaceUri {
        id: String,
        uri: String,
    },
    ManualNodeRemove {
        id: String,
    },
    ManualNodesMove {
        source_id: String,
        target_id: String,
        expected: u64,
    },
    SamplesClear {
        node_ref: ConnectionNodeRef,
    },
    SessionDiscardChanges {
        expected: u64,
    },
    GeodataStatus,
    GeodataRefresh,
    ProbePing {
        nodes: Vec<ConnectionNodeRef>,
    },
    ProbeRealDelay {
        nodes: Vec<ConnectionNodeRef>,
    },
    ProbeObservatory {
        backend: BackendType,
        port: u16,
    },
    ProbeGeoAvailability {
        nodes: Vec<ConnectionNodeRef>,
    },
    ProbePrivileges,
    PrivilegeGrant,
    CollectionReset {
        collection: Collection,
    },
    ConfigPreview {
        node_ref: ConnectionNodeRef,
    },
    Connect {
        #[serde(default)]
        target: Option<ConnectionNodeRef>,
    },
    ConnectNode {
        node_ref: ConnectionNodeRef,
    },
    ApplyAndRestart {
        #[serde(default)]
        settings: Option<SettingsUpdate>,
        #[serde(default)]
        routing_rules: Option<RoutingRulesUpdate>,
    },
    Disconnect,
    RecoveryStatus,
    Recover {
        iface: String,
        backend: BackendType,
    },
    RecoverPending {
        expected_kind: RecoveryKind,
        operator_release: bool,
    },
    DaemonStatus,
    DaemonShutdown,
}

pub const METHOD_NAMES: &[&str] = &[
    "hello",
    "subscribe",
    "unsubscribe",
    "workspace_snapshot",
    "settings_update",
    "routing_rules_update",
    "preset_save",
    "preset_delete",
    "subscription_add",
    "subscription_update",
    "subscription_remove",
    "subscription_refresh",
    "subscriptions_move",
    "subscription_node_move",
    "subscription_import",
    "manual_node_add",
    "manual_node_import",
    "manual_node_update",
    "manual_node_replace_uri",
    "manual_node_remove",
    "manual_nodes_move",
    "samples_clear",
    "session_discard_changes",
    "geodata_status",
    "geodata_refresh",
    "probe_ping",
    "probe_real_delay",
    "probe_observatory",
    "probe_geo_availability",
    "probe_privileges",
    "privilege_grant",
    "collection_reset",
    "config_preview",
    "connect",
    "connect_node",
    "apply_and_restart",
    "disconnect",
    "recovery_status",
    "recover",
    "recover_pending",
    "daemon_status",
    "daemon_shutdown",
];

pub fn is_known_method(name: &str) -> bool {
    METHOD_NAMES.contains(&name)
}

impl Method {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello(_) => "hello",
            Self::Subscribe { .. } => "subscribe",
            Self::Unsubscribe => "unsubscribe",
            Self::WorkspaceSnapshot => "workspace_snapshot",
            Self::SettingsUpdate { .. } => "settings_update",
            Self::RoutingRulesUpdate { .. } => "routing_rules_update",
            Self::PresetSave { .. } => "preset_save",
            Self::PresetDelete { .. } => "preset_delete",
            Self::SubscriptionAdd { .. } => "subscription_add",
            Self::SubscriptionUpdate { .. } => "subscription_update",
            Self::SubscriptionRemove { .. } => "subscription_remove",
            Self::SubscriptionRefresh { .. } => "subscription_refresh",
            Self::SubscriptionsMove { .. } => "subscriptions_move",
            Self::SubscriptionNodeMove { .. } => "subscription_node_move",
            Self::SubscriptionImport { .. } => "subscription_import",
            Self::ManualNodeAdd { .. } => "manual_node_add",
            Self::ManualNodeImport { .. } => "manual_node_import",
            Self::ManualNodeUpdate { .. } => "manual_node_update",
            Self::ManualNodeReplaceUri { .. } => "manual_node_replace_uri",
            Self::ManualNodeRemove { .. } => "manual_node_remove",
            Self::ManualNodesMove { .. } => "manual_nodes_move",
            Self::SamplesClear { .. } => "samples_clear",
            Self::SessionDiscardChanges { .. } => "session_discard_changes",
            Self::GeodataStatus => "geodata_status",
            Self::GeodataRefresh => "geodata_refresh",
            Self::ProbePing { .. } => "probe_ping",
            Self::ProbeRealDelay { .. } => "probe_real_delay",
            Self::ProbeObservatory { .. } => "probe_observatory",
            Self::ProbeGeoAvailability { .. } => "probe_geo_availability",
            Self::ProbePrivileges => "probe_privileges",
            Self::PrivilegeGrant => "privilege_grant",
            Self::CollectionReset { .. } => "collection_reset",
            Self::ConfigPreview { .. } => "config_preview",
            Self::Connect { .. } => "connect",
            Self::ConnectNode { .. } => "connect_node",
            Self::ApplyAndRestart { .. } => "apply_and_restart",
            Self::Disconnect => "disconnect",
            Self::RecoveryStatus => "recovery_status",
            Self::Recover { .. } => "recover",
            Self::RecoverPending { .. } => "recover_pending",
            Self::DaemonStatus => "daemon_status",
            Self::DaemonShutdown => "daemon_shutdown",
        }
    }

    pub fn is_hello(&self) -> bool {
        matches!(self, Self::Hello(_))
    }
}

fn decode_method(method: &str, params: Value) -> Result<Method, String> {
    let mut map = Map::new();
    map.insert("method".to_string(), Value::String(method.to_string()));
    if !params.is_null() {
        map.insert("params".to_string(), params);
    } else if matches!(method, "connect" | "apply_and_restart") {
        map.insert("params".to_string(), Value::Object(Map::new()));
    }
    serde_json::from_value(Value::Object(map)).map_err(|err| err.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub method: Method,
}

impl Request {
    pub fn new(id: u64, method: Method) -> Self {
        Self { id, method }
    }

    pub fn header(&self) -> Header {
        Header {
            id: self.id,
            method: self.method.name().to_string(),
        }
    }

    pub fn method_name(&self) -> &'static str {
        self.method.name()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_value"
    )]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<ErrorBody>,
}

fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "result", rename_all = "snake_case")]
pub enum Success {
    Hello(HelloResponse),
    Subscribe(SubscribeResult),
    Unsubscribe(()),
    WorkspaceSnapshot(WorkspaceSnapshotResult),
    SettingsUpdate(SettingsUpdateResult),
    RoutingRulesUpdate(RoutingRulesUpdateResult),
    PresetSave(MutationResult),
    PresetDelete(MutationResult),
    SubscriptionAdd(AddResult),
    SubscriptionUpdate(MutationResult),
    SubscriptionRemove(MutationResult),
    SubscriptionRefresh(SubscriptionRefreshResult),
    SubscriptionsMove(MutationResult),
    SubscriptionNodeMove(MutationResult),
    SubscriptionImport(SubscriptionImportResult),
    ManualNodeAdd(MutationResult),
    ManualNodeImport(AddResult),
    ManualNodeUpdate(MutationResult),
    ManualNodeReplaceUri(MutationResult),
    ManualNodeRemove(MutationResult),
    ManualNodesMove(MutationResult),
    SamplesClear(MutationResult),
    SessionDiscardChanges(MutationResult),
    GeodataStatus(GeodataStatus),
    GeodataRefresh(GeodataStatus),
    ProbePing(PingReport),
    ProbeRealDelay(RealDelayReport),
    ProbeObservatory(ObservatoryReport),
    ProbeGeoAvailability(RealDelayReport),
    ProbePrivileges(PrivilegesReport),
    PrivilegeGrant(PrivilegesReport),
    CollectionReset(MutationResult),
    ConfigPreview(ConfigPreviewResult),
    Connect(SessionStatus),
    ConnectNode(SessionStatus),
    Disconnect(SessionStatus),
    ApplyAndRestart(SessionStatus),
    RecoveryStatus(RecoveryState),
    Recover(RecoveryState),
    RecoverPending(RecoveryState),
    DaemonStatus(DaemonStatus),
    DaemonShutdown(DaemonShutdownResult),
}

impl Success {
    pub fn method_name(&self) -> &'static str {
        match self {
            Self::Hello(_) => "hello",
            Self::Subscribe(_) => "subscribe",
            Self::Unsubscribe(()) => "unsubscribe",
            Self::WorkspaceSnapshot(_) => "workspace_snapshot",
            Self::SettingsUpdate(_) => "settings_update",
            Self::RoutingRulesUpdate(_) => "routing_rules_update",
            Self::PresetSave(_) => "preset_save",
            Self::PresetDelete(_) => "preset_delete",
            Self::SubscriptionAdd(_) => "subscription_add",
            Self::SubscriptionUpdate(_) => "subscription_update",
            Self::SubscriptionRemove(_) => "subscription_remove",
            Self::SubscriptionRefresh(_) => "subscription_refresh",
            Self::SubscriptionsMove(_) => "subscriptions_move",
            Self::SubscriptionNodeMove(_) => "subscription_node_move",
            Self::SubscriptionImport(_) => "subscription_import",
            Self::ManualNodeAdd(_) => "manual_node_add",
            Self::ManualNodeImport(_) => "manual_node_import",
            Self::ManualNodeUpdate(_) => "manual_node_update",
            Self::ManualNodeReplaceUri(_) => "manual_node_replace_uri",
            Self::ManualNodeRemove(_) => "manual_node_remove",
            Self::ManualNodesMove(_) => "manual_nodes_move",
            Self::SamplesClear(_) => "samples_clear",
            Self::SessionDiscardChanges(_) => "session_discard_changes",
            Self::GeodataStatus(_) => "geodata_status",
            Self::GeodataRefresh(_) => "geodata_refresh",
            Self::ProbePing(_) => "probe_ping",
            Self::ProbeRealDelay(_) => "probe_real_delay",
            Self::ProbeObservatory(_) => "probe_observatory",
            Self::ProbeGeoAvailability(_) => "probe_geo_availability",
            Self::ProbePrivileges(_) => "probe_privileges",
            Self::PrivilegeGrant(_) => "privilege_grant",
            Self::CollectionReset(_) => "collection_reset",
            Self::ConfigPreview(_) => "config_preview",
            Self::Connect(_) => "connect",
            Self::ConnectNode(_) => "connect_node",
            Self::Disconnect(_) => "disconnect",
            Self::ApplyAndRestart(_) => "apply_and_restart",
            Self::RecoveryStatus(_) => "recovery_status",
            Self::Recover(_) => "recover",
            Self::RecoverPending(_) => "recover_pending",
            Self::DaemonStatus(_) => "daemon_status",
            Self::DaemonShutdown(_) => "daemon_shutdown",
        }
    }
}

impl Response {
    pub fn success(id: u64, success: Success) -> Result<Self, ProtocolError> {
        let method = success.method_name().to_string();
        let value = serde_json::to_value(&success)?;
        let result = value.get("result").cloned().unwrap_or(Value::Null);
        Ok(Self {
            id,
            method: Some(method),
            result: Some(result),
            error: None,
        })
    }

    pub fn error(id: u64, method: Option<String>, error: ErrorBody) -> Self {
        Self {
            id,
            method,
            result: None,
            error: Some(error),
        }
    }

    pub fn decode<T: DeserializeOwned>(&self, expected_method: &str) -> Result<T, ProtocolError> {
        if let Some(error) = &self.error {
            return Err(ProtocolError::Remote(error.clone()));
        }
        match self.method.as_deref() {
            Some(method) if method == expected_method => {}
            Some(method) => {
                return Err(ProtocolError::MethodMismatch {
                    expected: expected_method.to_string(),
                    got: Some(method.to_string()),
                });
            }
            None => {
                return Err(ProtocolError::MethodMismatch {
                    expected: expected_method.to_string(),
                    got: None,
                });
            }
        }
        let result = self
            .result
            .as_ref()
            .ok_or_else(|| ProtocolError::MalformedResponse("missing result".into()))?;
        Ok(serde_json::from_value(result.clone())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_results_round_trip_and_decode_as_mutation_result() {
        for (method, name) in [
            (
                Method::SubscriptionAdd {
                    name: "sub".into(),
                    source: SubscriptionSource::Url {
                        url: "https://example.com/sub".into(),
                    },
                },
                "subscription_add",
            ),
            (
                Method::ManualNodeImport {
                    uri: "vless://uuid@example.com:443".into(),
                    remark: None,
                },
                "manual_node_import",
            ),
        ] {
            let result = AddResult {
                revision: 7,
                id: "0b6e4f0e-8d3a-4d4e-9f6e-1a2b3c4d5e6f".into(),
            };
            let success = match name {
                "subscription_add" => Success::SubscriptionAdd(result.clone()),
                _ => Success::ManualNodeImport(result.clone()),
            };
            let response = Response::success(1, success).expect("build add response");
            assert_eq!(response.method.as_deref(), Some(name));
            let decoded: AddResult = response.decode(name).expect("decode AddResult");
            assert_eq!(decoded, result);
            let legacy: MutationResult =
                response.decode(name).expect("decode legacy MutationResult");
            assert_eq!(legacy.revision, result.revision);
            assert_eq!(method.name(), name);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogBatch {
    pub generation: u64,
    pub lines: Vec<String>,
    #[serde(default)]
    pub dropped: u64,
}

impl LogBatch {
    pub fn new(generation: u64, lines: Vec<String>, dropped: u64) -> Self {
        Self {
            generation,
            lines,
            dropped,
        }
    }

    pub fn split(self) -> Result<Vec<LogBatch>, ProtocolError> {
        split_log_batch(self)
    }
}

pub fn split_log_batch(batch: LogBatch) -> Result<Vec<LogBatch>, ProtocolError> {
    if frame_encoded_len(&Frame::Log(batch.clone()))? <= MAX_LOG_BATCH_BYTES {
        return Ok(vec![batch]);
    }
    if batch.lines.is_empty() {
        return Err(ProtocolError::PayloadTooLarge {
            limit: MAX_LOG_BATCH_BYTES,
        });
    }

    let mut split = Vec::new();
    let mut start = 0usize;
    let mut first = true;
    while start < batch.lines.len() {
        let dropped = if first { batch.dropped } else { 0 };
        let empty = LogBatch {
            generation: batch.generation,
            lines: Vec::new(),
            dropped,
        };
        let base_len = frame_encoded_len(&Frame::Log(empty))?;
        let mut end = start;
        let mut added = 0usize;
        while end < batch.lines.len() {
            let line_len = serialized_len(&batch.lines[end])?;
            let extra = line_len + usize::from(end > start);
            if base_len + added + extra > MAX_LOG_BATCH_BYTES {
                break;
            }
            added += extra;
            end += 1;
        }
        if end == start {
            return Err(ProtocolError::PayloadTooLarge {
                limit: MAX_LOG_BATCH_BYTES,
            });
        }
        split.push(LogBatch {
            generation: batch.generation,
            lines: batch.lines[start..end].to_vec(),
            dropped,
        });
        start = end;
        first = false;
    }
    Ok(split)
}

#[derive(Debug, Clone)]
pub struct RawRequest {
    pub id: u64,
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone)]
#[allow(
    clippy::large_enum_variant,
    reason = "feature-dependent variant layout: the lint fires in GTK/headless builds and not GPUI; boxing a variant would add a heap allocation on event paths, and this public enum is matched by pattern across crates"
)]
pub enum RawFrame {
    Request(RawRequest),
    Response(Response),
    Event(Event),
    Log(LogBatch),
}

#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "owned wire value: boxing the large variant would heap-allocate on the common request/response/event/log path and change the wire-facing shape"
)]
pub enum Frame {
    Request(Request),
    Response(Response),
    Event(Event),
    Log(LogBatch),
}

impl RawFrame {
    pub fn from_value(value: Value) -> Result<Self, ProtocolError> {
        let Value::Object(map) = value else {
            return Err(ProtocolError::MalformedFrame(
                "frame must be a JSON object".into(),
            ));
        };
        let Some(frame_type) = map.get("type").and_then(Value::as_str) else {
            return Err(ProtocolError::MalformedFrame(
                "frame is missing a string `type`".into(),
            ));
        };
        match frame_type {
            "request" => {
                let id = map.get("id").and_then(Value::as_u64).ok_or_else(|| {
                    ProtocolError::MalformedFrame("request missing u64 id".into())
                })?;
                let method = map
                    .get("method")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ProtocolError::MalformedFrame("request missing string method".into())
                    })?
                    .to_string();
                let params = map.get("params").cloned().unwrap_or(Value::Null);
                Ok(Self::Request(RawRequest { id, method, params }))
            }
            "response" => Ok(Self::Response(
                serde_json::from_value(Value::Object(map))
                    .map_err(|err| ProtocolError::MalformedFrame(err.to_string()))?,
            )),
            "event" => Ok(Self::Event(
                serde_json::from_value(Value::Object(map))
                    .map_err(|err| ProtocolError::MalformedFrame(err.to_string()))?,
            )),
            "log" => Ok(Self::Log(
                serde_json::from_value(Value::Object(map))
                    .map_err(|err| ProtocolError::MalformedFrame(err.to_string()))?,
            )),
            other => Err(ProtocolError::UnknownFrameType(other.to_string())),
        }
    }

    pub fn into_frame(self) -> Result<Frame, ProtocolError> {
        match self {
            Self::Request(request) => request.decode().map(Frame::Request).map_err(Into::into),
            Self::Response(response) => Ok(Frame::Response(response)),
            Self::Event(event) => Ok(Frame::Event(event)),
            Self::Log(batch) => Ok(Frame::Log(batch)),
        }
    }
}

impl RawRequest {
    pub fn header(&self) -> Header {
        Header {
            id: self.id,
            method: self.method.clone(),
        }
    }

    pub fn decode(self) -> Result<Request, RequestDecodeError> {
        let Self { id, method, params } = self;
        if !is_known_method(&method) {
            return Err(RequestDecodeError::UnknownMethod { id, method });
        }
        let decoded = decode_method(&method, params).map_err(|message| {
            RequestDecodeError::InvalidParams {
                id,
                method: method.clone(),
                message,
            }
        })?;
        Ok(Request {
            id,
            method: decoded,
        })
    }
}

impl Frame {
    pub fn request_header(&self) -> Option<Header> {
        match self {
            Self::Request(request) => Some(request.header()),
            _ => None,
        }
    }
}

impl Serialize for Frame {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let (tag, value) = match self {
            Self::Request(request) => (
                "request",
                serde_json::to_value(request).map_err(serde::ser::Error::custom)?,
            ),
            Self::Response(response) => (
                "response",
                serde_json::to_value(response).map_err(serde::ser::Error::custom)?,
            ),
            Self::Event(event) => (
                "event",
                serde_json::to_value(event).map_err(serde::ser::Error::custom)?,
            ),
            Self::Log(batch) => (
                "log",
                serde_json::to_value(batch).map_err(serde::ser::Error::custom)?,
            ),
        };
        let Value::Object(mut map) = value else {
            return Err(serde::ser::Error::custom("frame variant is not an object"));
        };
        map.insert("type".to_string(), Value::String(tag.to_string()));
        Value::Object(map).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Frame {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let raw = RawFrame::from_value(value).map_err(serde::de::Error::custom)?;
        raw.into_frame().map_err(serde::de::Error::custom)
    }
}

struct CountingWriter(usize);

impl io::Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn serialized_len<T: Serialize>(value: &T) -> Result<usize, ProtocolError> {
    let mut counter = CountingWriter(0);
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.0)
}

pub(crate) fn frame_encoded_len(frame: &Frame) -> Result<usize, ProtocolError> {
    Ok(serialized_len(frame)? + 1)
}

fn frame_limit(frame: &Frame) -> usize {
    match frame {
        Frame::Log(_) => MAX_LOG_BATCH_BYTES,
        _ => MAX_FRAME_BYTES,
    }
}

pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>, ProtocolError> {
    let mut bytes = serde_json::to_vec(frame)?;
    bytes.push(b'\n');
    let limit = frame_limit(frame);
    if bytes.len() > limit {
        return Err(ProtocolError::PayloadTooLarge { limit });
    }
    Ok(bytes)
}

pub fn decode_raw_frame(bytes: &[u8]) -> Result<RawFrame, ProtocolError> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let effective_len = line.len() + 1;
    if effective_len > MAX_FRAME_BYTES {
        return Err(ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES,
        });
    }
    if line.is_empty() {
        return Err(ProtocolError::MalformedFrame("empty frame".into()));
    }
    let value: Value = serde_json::from_slice(line)?;
    let raw = RawFrame::from_value(value)?;
    if matches!(raw, RawFrame::Log(_)) && effective_len > MAX_LOG_BATCH_BYTES {
        return Err(ProtocolError::PayloadTooLarge {
            limit: MAX_LOG_BATCH_BYTES,
        });
    }
    Ok(raw)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Frame, ProtocolError> {
    decode_raw_frame(bytes)?.into_frame()
}

pub struct FrameReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R> FrameReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Vec::new(),
        }
    }

    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub async fn read_raw(&mut self) -> Result<Option<RawFrame>, ProtocolError> {
        loop {
            if let Some(pos) = self.buf.iter().position(|&byte| byte == b'\n') {
                let line_len = pos + 1;
                if line_len > MAX_FRAME_BYTES {
                    return Err(ProtocolError::PayloadTooLarge {
                        limit: MAX_FRAME_BYTES,
                    });
                }
                let rest = self.buf.split_off(line_len);
                let line = std::mem::replace(&mut self.buf, rest);
                return decode_raw_frame(&line).map(Some);
            }
            if self.buf.len() >= MAX_FRAME_BYTES {
                return Err(ProtocolError::PayloadTooLarge {
                    limit: MAX_FRAME_BYTES,
                });
            }
            let remaining = MAX_FRAME_BYTES - self.buf.len();
            let mut chunk = [0u8; 8192];
            let to_read = remaining.min(chunk.len());
            let n = self.inner.read(&mut chunk[..to_read]).await?;
            if n == 0 {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                return Err(ProtocolError::UnexpectedEof);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    pub async fn read_frame(&mut self) -> Result<Option<Frame>, ProtocolError> {
        match self.read_raw().await? {
            Some(raw) => raw.into_frame().map(Some),
            None => Ok(None),
        }
    }
}

pub struct FrameWriter<W> {
    inner: W,
}

impl<W> FrameWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }

    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub async fn write_frame(&mut self, frame: &Frame) -> Result<(), ProtocolError> {
        let bytes = encode_frame(frame)?;
        self.inner.write_all(&bytes).await?;
        self.inner.flush().await?;
        Ok(())
    }

    pub async fn write_log_batch(&mut self, batch: LogBatch) -> Result<(), ProtocolError> {
        for chunk in split_log_batch(batch)? {
            self.write_frame(&Frame::Log(chunk)).await?;
        }
        Ok(())
    }
}
