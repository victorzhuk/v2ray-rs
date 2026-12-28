// xray-core & v2fly observatory protobuf messages
// Hand-written prost structs with exact field numbers matching upstream protobuf definitions

use prost::Message;
use std::time::Duration;

// ==========================================
// Prost Messages (from app/observatory/command/command.proto)
// ==========================================

#[derive(Clone, Message)]
pub struct GetOutboundStatusRequest {
    #[prost(string, tag = "1")]
    pub tag: String,
}

#[derive(Clone, Message)]
pub struct GetOutboundStatusResponse {
    #[prost(message, optional, tag = "1")]
    pub status: Option<ObservationResult>,
}

#[derive(Clone, Message)]
pub struct ObservationResult {
    #[prost(message, repeated, tag = "1")]
    pub status: Vec<OutboundStatus>,
}

#[derive(Clone, Message)]
pub struct OutboundStatus {
    #[prost(bool, tag = "1")]
    pub alive: bool,
    #[prost(int64, tag = "2")]
    pub delay: i64,
    #[prost(string, tag = "3")]
    pub last_error_reason: String,
    #[prost(string, tag = "4")]
    pub outbound_tag: String,
    #[prost(int64, tag = "5")]
    pub last_seen_time: i64,
    #[prost(int64, tag = "6")]
    pub last_try_time: i64,
    #[prost(message, optional, tag = "7")]
    pub health_ping: Option<HealthPingMeasurementResult>,
}

#[derive(Clone, Message)]
pub struct HealthPingMeasurementResult {
    #[prost(int64, tag = "1")]
    pub all: i64,
    #[prost(int64, tag = "2")]
    pub fail: i64,
    #[prost(int64, tag = "3")]
    pub deviation: i64,
    #[prost(int64, tag = "4")]
    pub average: i64,
    #[prost(int64, tag = "5")]
    pub max: i64,
    #[prost(int64, tag = "6")]
    pub min: i64,
}

// ==========================================
// Backend-neutral Adapter
// ==========================================

/// Backend-neutral result from an observatory query.
#[derive(Debug, Clone)]
pub struct ObservatoryStatus {
    pub outbound_tag: String,
    pub delay_ms: Option<u64>,
    pub alive: bool,
    pub last_error: Option<String>,
}

impl From<OutboundStatus> for ObservatoryStatus {
    fn from(status: OutboundStatus) -> Self {
        Self {
            outbound_tag: status.outbound_tag,
            // An alive outbound answered the probe, even when the measured
            // average is below one millisecond and rounds to zero.
            delay_ms: status.alive.then_some(status.delay.max(0) as u64),
            alive: status.alive,
            last_error: (!status.last_error_reason.is_empty()).then_some(status.last_error_reason),
        }
    }
}

// ==========================================
// Error Type
// ==========================================

#[derive(Debug, thiserror::Error)]
pub enum ObservatoryError {
    #[error("gRPC transport error: {0}")]
    Transport(String),
    #[error("gRPC status error {code}: {message}")]
    Status { code: i32, message: String },
}

impl ObservatoryError {
    pub(crate) fn from_transport(error: tonic::transport::Error) -> Self {
        Self::Transport(error.to_string())
    }

    pub(crate) fn from_status(status: tonic::Status) -> Self {
        Self::Status {
            code: status.code() as i32,
            message: status.message().to_string(),
        }
    }
}

// ==========================================
// Query Functions
// ==========================================

use http::uri::PathAndQuery;
use tonic::Request;
use tonic::client::Grpc;
use tonic::codec::ProstCodec;

const XRAY_SERVICE_PATH: &str =
    "/xray.core.app.observatory.command.ObservatoryService/GetOutboundStatus";
const V2RAY_SERVICE_PATH: &str =
    "/v2ray.core.app.observatory.command.ObservatoryService/GetOutboundStatus";

/// Query xray observatory service on localhost.
pub async fn query_xray_observatory(port: u16) -> Result<Vec<ObservatoryStatus>, ObservatoryError> {
    query_observatory(port, XRAY_SERVICE_PATH).await
}

/// Query v2ray observatory service on localhost.
pub async fn query_v2ray_observatory(
    port: u16,
) -> Result<Vec<ObservatoryStatus>, ObservatoryError> {
    query_observatory(port, V2RAY_SERVICE_PATH).await
}

async fn query_observatory(
    port: u16,
    service_path: &str,
) -> Result<Vec<ObservatoryStatus>, ObservatoryError> {
    let mut client = ObservatoryClient::connect(port, service_path).await?;
    client.query().await
}

/// A reusable observatory gRPC connection. The channel is established once and
/// reused for every poll, so a dead backend costs one connect attempt instead of
/// one per poll interval.
pub(crate) struct ObservatoryClient {
    grpc: Grpc<tonic::transport::Channel>,
    path: PathAndQuery,
}

impl ObservatoryClient {
    pub(crate) async fn connect_xray(port: u16) -> Result<Self, ObservatoryError> {
        Self::connect(port, XRAY_SERVICE_PATH).await
    }

    pub(crate) async fn connect_v2ray(port: u16) -> Result<Self, ObservatoryError> {
        Self::connect(port, V2RAY_SERVICE_PATH).await
    }

    pub(crate) async fn connect(port: u16, service_path: &str) -> Result<Self, ObservatoryError> {
        let endpoint = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{port}"))
            .map_err(ObservatoryError::from_transport)?
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5));

        let channel = endpoint
            .connect()
            .await
            .map_err(ObservatoryError::from_transport)?;
        let mut grpc = Grpc::new(channel);
        grpc.ready()
            .await
            .map_err(ObservatoryError::from_transport)?;

        let path: PathAndQuery = service_path.parse().map_err(|_| ObservatoryError::Status {
            code: tonic::Code::InvalidArgument as i32,
            message: format!("Invalid service path: {service_path}"),
        })?;

        Ok(Self { grpc, path })
    }

    pub(crate) async fn query(&mut self) -> Result<Vec<ObservatoryStatus>, ObservatoryError> {
        let codec = ProstCodec::<GetOutboundStatusRequest, GetOutboundStatusResponse>::default();
        let request = Request::new(GetOutboundStatusRequest::default());

        self.grpc
            .ready()
            .await
            .map_err(ObservatoryError::from_transport)?;

        let response = self
            .grpc
            .unary(request, self.path.clone(), codec)
            .await
            .map_err(ObservatoryError::from_status)?;
        let inner = response.into_inner();

        Ok(inner
            .status
            .map(|result| {
                result
                    .status
                    .into_iter()
                    .map(ObservatoryStatus::from)
                    .collect()
            })
            .unwrap_or_default())
    }
}

// ==========================================
// Unit Tests
// ==========================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_protobuf_roundtrip_alive_with_delay() {
        let original = OutboundStatus {
            alive: true,
            delay: 150,
            last_error_reason: String::new(),
            outbound_tag: "proxy-1".to_string(),
            last_seen_time: 0,
            last_try_time: 0,
            health_ping: Some(HealthPingMeasurementResult {
                all: 10,
                fail: 0,
                deviation: 5,
                average: 150,
                max: 200,
                min: 100,
            }),
        };

        let mut buf = Vec::new();
        original.encode(&mut buf).unwrap();

        let decoded = OutboundStatus::decode(&mut buf.as_slice()).unwrap();

        assert_eq!(decoded.outbound_tag, original.outbound_tag);
        assert_eq!(decoded.alive, original.alive);
        assert_eq!(decoded.delay, original.delay);
        assert_eq!(decoded.last_error_reason, original.last_error_reason);
        assert!(decoded.health_ping.is_some());
        let ping = decoded.health_ping.unwrap();
        assert_eq!(ping.all, 10);
        assert_eq!(ping.average, 150);
    }

    #[test]
    fn test_protobuf_roundtrip_dead_with_error() {
        let original = OutboundStatus {
            alive: false,
            delay: 0,
            last_error_reason: "connection refused".to_string(),
            outbound_tag: "proxy-2".to_string(),
            last_seen_time: 1000,
            last_try_time: 2000,
            health_ping: None,
        };

        let mut buf = Vec::new();
        original.encode(&mut buf).unwrap();

        let decoded = OutboundStatus::decode(&mut buf.as_slice()).unwrap();

        assert_eq!(decoded.outbound_tag, original.outbound_tag);
        assert_eq!(decoded.alive, original.alive);
        assert_eq!(decoded.delay, original.delay);
        assert_eq!(decoded.last_error_reason, original.last_error_reason);
        assert_eq!(decoded.last_seen_time, original.last_seen_time);
        assert_eq!(decoded.last_try_time, original.last_try_time);
        assert!(decoded.health_ping.is_none());
    }

    #[test]
    fn test_protobuf_roundtrip_alive_zero_delay() {
        let original = OutboundStatus {
            alive: true,
            delay: 0,
            last_error_reason: String::new(),
            outbound_tag: "proxy-3".to_string(),
            last_seen_time: 3000,
            last_try_time: 3000,
            health_ping: None,
        };

        let mut buf = Vec::new();
        original.encode(&mut buf).unwrap();

        let decoded = OutboundStatus::decode(&mut buf.as_slice()).unwrap();

        assert_eq!(decoded.outbound_tag, original.outbound_tag);
        assert!(decoded.alive);
        assert_eq!(decoded.delay, 0);
        assert_eq!(decoded.last_error_reason, "");
        assert_eq!(decoded.last_seen_time, 3000);
        assert_eq!(decoded.last_try_time, 3000);
        assert!(decoded.health_ping.is_none());
    }

    #[test]
    fn test_protobuf_roundtrip_not_alive_with_positive_delay() {
        let original = OutboundStatus {
            alive: false,
            delay: 5000,
            last_error_reason: "timeout".to_string(),
            outbound_tag: "proxy-4".to_string(),
            last_seen_time: 4000,
            last_try_time: 5000,
            health_ping: None,
        };

        let mut buf = Vec::new();
        original.encode(&mut buf).unwrap();

        let decoded = OutboundStatus::decode(&mut buf.as_slice()).unwrap();

        assert!(!decoded.alive);
        assert_eq!(decoded.delay, 5000);
        assert_eq!(decoded.last_seen_time, 4000);
        assert_eq!(decoded.last_try_time, 5000);
    }

    #[test]
    fn test_outbound_status_maps_alive_zero_delay_to_sample() {
        let mapped = ObservatoryStatus::from(OutboundStatus {
            alive: true,
            delay: 0,
            last_error_reason: String::new(),
            outbound_tag: "probe-0".to_string(),
            last_seen_time: 0,
            last_try_time: 0,
            health_ping: None,
        });

        assert_eq!(mapped.outbound_tag, "probe-0");
        assert_eq!(mapped.delay_ms, Some(0));
        assert!(mapped.alive);
        assert!(mapped.last_error.is_none());
    }

    #[test]
    fn test_outbound_status_maps_dead_without_sample() {
        let mapped = ObservatoryStatus::from(OutboundStatus {
            alive: false,
            delay: 0,
            last_error_reason: "connection refused".to_string(),
            outbound_tag: "probe-1".to_string(),
            last_seen_time: 0,
            last_try_time: 0,
            health_ping: None,
        });

        assert_eq!(mapped.delay_ms, None);
        assert!(!mapped.alive);
        assert_eq!(mapped.last_error.as_deref(), Some("connection refused"));
    }

    #[test]
    fn test_empty_response() {
        let response = GetOutboundStatusResponse {
            status: Some(ObservationResult { status: vec![] }),
        };

        let mut buf = Vec::new();
        response.encode(&mut buf).unwrap();

        let decoded = GetOutboundStatusResponse::decode(&mut buf.as_slice()).unwrap();

        assert!(decoded.status.is_some());
        assert!(decoded.status.unwrap().status.is_empty());
    }

    #[test]
    fn test_response_without_observation_result() {
        let response = GetOutboundStatusResponse { status: None };

        let mut buf = Vec::new();
        response.encode(&mut buf).unwrap();

        let decoded = GetOutboundStatusResponse::decode(&mut buf.as_slice()).unwrap();

        assert!(decoded.status.is_none());
    }

    #[test]
    fn test_multiple_statuses_roundtrip() {
        let response = GetOutboundStatusResponse {
            status: Some(ObservationResult {
                status: vec![
                    OutboundStatus {
                        alive: true,
                        delay: 200,
                        last_error_reason: String::new(),
                        outbound_tag: "proxy-alive".to_string(),
                        last_seen_time: 1000,
                        last_try_time: 1000,
                        health_ping: None,
                    },
                    OutboundStatus {
                        alive: false,
                        delay: 0,
                        last_error_reason: "network unreachable".to_string(),
                        outbound_tag: "proxy-dead".to_string(),
                        last_seen_time: 2000,
                        last_try_time: 3000,
                        health_ping: None,
                    },
                    OutboundStatus {
                        alive: true,
                        delay: 0,
                        last_error_reason: String::new(),
                        outbound_tag: "proxy-alive-zero".to_string(),
                        last_seen_time: 4000,
                        last_try_time: 4000,
                        health_ping: None,
                    },
                ],
            }),
        };

        let mut buf = Vec::new();
        response.encode(&mut buf).unwrap();

        let decoded = GetOutboundStatusResponse::decode(&mut buf.as_slice()).unwrap();

        assert!(decoded.status.is_some());
        let result = decoded.status.unwrap();
        assert_eq!(result.status.len(), 3);

        // First: alive with delay
        assert_eq!(result.status[0].outbound_tag, "proxy-alive");
        assert!(result.status[0].alive);
        assert_eq!(result.status[0].delay, 200);

        // Second: dead with error
        assert_eq!(result.status[1].outbound_tag, "proxy-dead");
        assert!(!result.status[1].alive);
        assert_eq!(result.status[1].last_error_reason, "network unreachable");

        // Third: alive but zero delay
        assert_eq!(result.status[2].outbound_tag, "proxy-alive-zero");
        assert!(result.status[2].alive);
        assert_eq!(result.status[2].delay, 0);
    }

    #[test]
    fn test_malformed_data_fails_gracefully() {
        let garbage = vec![0xFF, 0xFE, 0xFD, 0xFC, 0xFB, 0xFA, 0xF9, 0xF8];

        let result = OutboundStatus::decode(&mut garbage.as_slice());

        assert!(result.is_err());
    }

    #[test]
    fn test_request_message_encoding() {
        let request = GetOutboundStatusRequest {
            tag: "my-proxy".to_string(),
        };

        let mut buf = Vec::new();
        request.encode(&mut buf).unwrap();

        let decoded = GetOutboundStatusRequest::decode(&mut buf.as_slice()).unwrap();

        assert_eq!(decoded.tag, "my-proxy");
    }

    #[test]
    fn test_default_request_is_empty_tag() {
        let request = GetOutboundStatusRequest::default();

        assert!(request.tag.is_empty());
    }
}
