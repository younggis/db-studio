use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const PROTOCOL_VERSION_V2: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    ProtocolUnsupported,
    ToolUnavailable,
    PortMissing,
    TypeMismatch,
    PlanLimit,
    ScopeDenied,
    PermissionDenied,
    InputChanged,
    StaleRevision,
    CheckpointStale,
    BudgetExceeded,
    IncompleteInput,
    VerifyFailed,
    EffectUnknown,
    InvalidParams,
    DuplicateStep,
    CycleDetected,
    DanglingRef,
    InvalidTransition,
    CommandConflict,
    NotFound,
    InternalError,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Error)]
#[serde(rename_all = "camelCase")]
#[error("[{code:?}] {message}")]
pub struct HarnessError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl HarnessError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            step_id: None,
            port: None,
            retryable: matches!(
                code,
                ErrorCode::StaleRevision | ErrorCode::EffectUnknown | ErrorCode::InternalError
            ),
            details: None,
        }
    }

    pub fn with_step(mut self, step_id: impl Into<String>) -> Self {
        self.step_id = Some(step_id.into());
        self
    }

    pub fn with_port(mut self, port: impl Into<String>) -> Self {
        self.port = Some(port.into());
        self
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}
