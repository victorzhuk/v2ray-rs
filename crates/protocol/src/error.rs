use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::PROTOCOL_VERSION;
use crate::types::RecoveryState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    VersionMismatch,
    Unauthorized,
    SettingsConflict,
    PayloadTooLarge,
    UnknownMethod,
    RecoveryPending,
    ValidationFailed,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default)]
    pub details: Value,
}

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>, details: Value) -> Self {
        Self {
            code,
            message: message.into(),
            details,
        }
    }

    pub fn version_mismatch() -> Self {
        Self::new(
            ErrorCode::VersionMismatch,
            format!("protocol version {PROTOCOL_VERSION} is required"),
            serde_json::json!({ "supported": [PROTOCOL_VERSION] }),
        )
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unauthorized, message, Value::Null)
    }

    pub fn settings_conflict(latest: Value, revision: u64) -> Self {
        Self::new(
            ErrorCode::SettingsConflict,
            "settings changed since the baseline was read",
            serde_json::json!({ "settings": latest, "revision": revision }),
        )
    }

    pub fn payload_too_large(limit: usize) -> Self {
        Self::new(
            ErrorCode::PayloadTooLarge,
            "frame exceeds the maximum size",
            serde_json::json!({ "limit": limit }),
        )
    }

    pub fn unknown_method(method: impl Into<String>) -> Self {
        let method = method.into();
        Self::new(
            ErrorCode::UnknownMethod,
            format!("unknown method `{method}`"),
            serde_json::json!({ "method": method }),
        )
    }

    pub fn recovery_pending(state: &RecoveryState) -> Self {
        Self::new(
            ErrorCode::RecoveryPending,
            "recovery must complete before connecting",
            serde_json::to_value(state).unwrap_or(Value::Null),
        )
    }

    pub fn validation_failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ValidationFailed, message, Value::Null)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message, Value::Null)
    }
}

impl std::fmt::Display for ErrorBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ErrorBody {}

#[derive(Debug, Error)]
pub enum RequestDecodeError {
    #[error("unknown method `{method}` for request {id}")]
    UnknownMethod { id: u64, method: String },
    #[error("invalid params for `{method}` request {id}: {message}")]
    InvalidParams {
        id: u64,
        method: String,
        message: String,
    },
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unexpected end of stream")]
    UnexpectedEof,
    #[error("frame exceeds limit of {limit} bytes")]
    PayloadTooLarge { limit: usize },
    #[error("malformed frame: {0}")]
    MalformedFrame(String),
    #[error("unknown frame type `{0}`")]
    UnknownFrameType(String),
    #[error(transparent)]
    UnknownMethod(#[from] RequestDecodeError),
    #[error("malformed response: {0}")]
    MalformedResponse(String),
    #[error("response method mismatch: expected `{expected}`, got {got:?}")]
    MethodMismatch {
        expected: String,
        got: Option<String>,
    },
    #[error("remote error: {0}")]
    Remote(ErrorBody),
    #[error("snapshot part error: {0}")]
    InvalidSnapshotPart(String),
    #[error("snapshot mixed revisions: expected {expected}, got {got}")]
    MixedSnapshotRevision { expected: u64, got: u64 },
    #[error("daemon identity mismatch: {0}")]
    IdentityMismatch(String),
}
