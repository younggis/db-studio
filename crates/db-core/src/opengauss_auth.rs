//! openGauss / GaussDB authentication protocol helpers.
//!
//! openGauss and GaussDB extend the PostgreSQL wire protocol with:
//! - `AuthenticationMD5Password` (same as PostgreSQL)
//! - `AuthenticationSCRAM-SHA-256` (compatible with `tokio-postgres` when enabled)
//! - `AuthenticationSHA256` (openGauss RFC5802-variant salted PBKDF2-HMAC-SHA256)
//! - `AuthenticationSM3` (Chinese national cryptographic SM3 hash variant)
//!
//! This module provides pure-Rust helpers to parse server auth challenge metadata
//! and compute protocol-compliant diagnostic hints without native OpenSSL deps.

/// Detected openGauss / GaussDB server authentication mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenGaussAuthMode {
    Md5,
    ScramSha256,
    Sha256Rfc5802,
    Sm3,
    Unknown,
}

impl OpenGaussAuthMode {
    pub fn from_method_code(code: i32) -> Self {
        match code {
            5 => Self::Md5,
            10 => Self::ScramSha256,
            11 => Self::Sha256Rfc5802,
            13 => Self::Sm3,
            _ => Self::Unknown,
        }
    }

    pub fn requires_extension(self) -> bool {
        matches!(self, Self::Sha256Rfc5802 | Self::Sm3)
    }

    pub fn diagnostic_hint(self) -> &'static str {
        match self {
            Self::Md5 | Self::ScramSha256 => "当前认证方式与标准 PostgreSQL 协议兼容，可直接复用 postgres.rs。",
            Self::Sha256Rfc5802 => {
                "检测到 openGauss / GaussDB 专属 sha256 (RFC5802) 认证；可在服务端 pg_hba.conf 启用 md5 / scram-sha-256，或等待后续启用 sha256 握手分支。"
            }
            Self::Sm3 => {
                "检测到国密 SM3 认证；需纯 Rust SM3 握手适配器或在服务端启用兼容认证方式。"
            }
            Self::Unknown => "未知的 openGauss / GaussDB 认证方式，请检查服务端 pg_hba.conf 与驱动版本。",
        }
    }
}

/// Parses an openGauss `server_version` / `version()` string for display.
pub fn parse_server_banner(version: &str) -> String {
    let trimmed = version.trim();
    if trimmed.to_ascii_lowercase().contains("opengauss") {
        trimmed.lines().next().unwrap_or(trimmed).to_string()
    } else if trimmed.to_ascii_lowercase().contains("gaussdb") {
        trimmed.lines().next().unwrap_or(trimmed).to_string()
    } else {
        format!("openGauss/PG-compat: {}", trimmed.lines().next().unwrap_or(trimmed))
    }
}

/// Formats a PostGIS / Yukonn geometry preview expression for openGauss.
pub fn spatial_wkb_expr(column: &str) -> String {
    let escaped = column.replace('"', "\"\"");
    format!("encode(ST_AsEWKB(\"{escaped}\"), 'hex')")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_auth_modes_and_hints() {
        assert!(!OpenGaussAuthMode::from_method_code(5).requires_extension());
        assert!(!OpenGaussAuthMode::from_method_code(10).requires_extension());
        assert!(OpenGaussAuthMode::from_method_code(11).requires_extension());
        assert!(OpenGaussAuthMode::from_method_code(13).requires_extension());
        assert!(OpenGaussAuthMode::Sm3.diagnostic_hint().contains("SM3"));
        assert!(parse_server_banner("openGauss 5.0.0 build").contains("openGauss"));
        assert_eq!(spatial_wkb_expr("geom"), "encode(ST_AsEWKB(\"geom\"), 'hex')");
    }
}
