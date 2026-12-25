//! Unified error type with stable machine-readable error codes for both Web and Native UIs.

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("认证失败: {0}")]
    AuthFailed(String),
    #[error("主机指纹校验未通过: expected={expected:?}, actual={actual}")]
    HostKeyMismatch {
        host: String,
        port: u16,
        key_type: String,
        expected: Option<String>,
        actual: String,
    },
    #[error("连接超时: {0}")]
    Timeout(String),
    #[error("权限不足: {0}")]
    PermissionDenied(String),
    #[error("路径不存在: {0}")]
    NotFound(String),
    #[error("文件超过在线编辑上限 ({size} > {limit} 字节)")]
    FileTooLarge { size: u64, limit: u64 },
    #[error("操作已取消")]
    Cancelled,
    #[error("会话不存在或已关闭: {0}")]
    SessionNotFound(String),
    #[error("协议或网络错误: {0}")]
    Protocol(String),
    #[error("本地 I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

impl RemoteError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::AuthFailed(_) => "AUTH_FAILED",
            Self::HostKeyMismatch { expected: None, .. } => "HOST_KEY_UNKNOWN",
            Self::HostKeyMismatch { expected: Some(_), .. } => "HOST_KEY_MISMATCH",
            Self::Timeout(_) => "TIMEOUT",
            Self::PermissionDenied(_) => "PERMISSION_DENIED",
            Self::NotFound(_) => "NOT_FOUND",
            Self::FileTooLarge { .. } => "FILE_TOO_LARGE",
            Self::Cancelled => "CANCELLED",
            Self::SessionNotFound(_) => "SESSION_NOT_FOUND",
            Self::Protocol(_) => "PROTOCOL_ERROR",
            Self::Io(_) => "IO_ERROR",
        }
    }

    pub fn to_payload(&self) -> RemoteErrorPayload {
        let (host, port, key_type, expected_fingerprint, actual_fingerprint) = match self {
            Self::HostKeyMismatch {
                host,
                port,
                key_type,
                expected,
                actual,
            } => (
                Some(host.clone()),
                Some(*port),
                Some(key_type.clone()),
                expected.clone(),
                Some(actual.clone()),
            ),
            _ => (None, None, None, None, None),
        };
        RemoteErrorPayload {
            code: self.code().to_string(),
            message: self.to_string(),
            host,
            port,
            key_type,
            expected_fingerprint,
            actual_fingerprint,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteErrorPayload {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_fingerprint: Option<String>,
}
