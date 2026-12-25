//! Unified remote filesystem trait, entry metadata, path normalization, and transfer progress.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::RemoteError;

pub const DEFAULT_TRANSFER_CHUNK_SIZE: usize = 64 * 1024;
pub const WEB_TEXT_EDIT_LIMIT_BYTES: u64 = 2 * 1024 * 1024;
pub const NATIVE_TEXT_EDIT_LIMIT_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub transfer_id: String,
    pub direction: String,
    pub local_path: String,
    pub remote_path: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed_bps: u64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub type ProgressCallback = Box<dyn Fn(u64, u64) + Send + Sync>;

#[async_trait::async_trait]
pub trait RemoteFsClient: Send + Sync {
    async fn pwd(&self) -> Result<String, RemoteError>;
    async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>, RemoteError>;
    async fn mkdir(&self, path: &str) -> Result<(), RemoteError>;
    async fn rename(&self, from: &str, to: &str) -> Result<(), RemoteError>;
    async fn remove_file(&self, path: &str) -> Result<(), RemoteError>;
    async fn remove_dir_recursive(&self, path: &str) -> Result<(), RemoteError>;
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), RemoteError>;
    async fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, RemoteError>;
    async fn write_text(&self, path: &str, content: &str) -> Result<(), RemoteError>;
    async fn upload_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
        on_progress: ProgressCallback,
    ) -> Result<(), RemoteError>;
    async fn download_file(
        &self,
        remote_path: &str,
        local_path: &Path,
        cancel: CancellationToken,
        on_progress: ProgressCallback,
    ) -> Result<(), RemoteError>;
}

/// Normalizes a POSIX-style remote path, collapsing `.` / `..` / repeated slashes.
pub fn normalize_remote_path(input: &str) -> String {
    let trimmed = input.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return "/".into();
    }
    let is_abs = trimmed.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                if !parts.is_empty() {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    if is_abs {
        if parts.is_empty() {
            "/".into()
        } else {
            format!("/{}", parts.join("/"))
        }
    } else if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

pub fn join_remote_path(dir: &str, name: &str) -> String {
    if name.starts_with('/') {
        return normalize_remote_path(name);
    }
    let base = normalize_remote_path(dir);
    if base == "/" {
        normalize_remote_path(&format!("/{name}"))
    } else if base == "." {
        normalize_remote_path(name)
    } else {
        normalize_remote_path(&format!("{base}/{name}"))
    }
}

pub fn parent_remote_path(path: &str) -> String {
    let norm = normalize_remote_path(path);
    if norm == "/" || norm == "." {
        return "/".into();
    }
    match norm.rfind('/') {
        Some(0) | None => "/".into(),
        Some(idx) => norm[..idx].to_string(),
    }
}

/// Format POSIX mode bits as `rwxr-xr-x` string.
pub fn format_permissions(mode: u32) -> String {
    let bits = mode & 0o777;
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let triad = (bits >> shift) & 0o7;
        s.push(if triad & 4 != 0 { 'r' } else { '-' });
        s.push(if triad & 2 != 0 { 'w' } else { '-' });
        s.push(if triad & 1 != 0 { 'x' } else { '-' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_joins_remote_paths() {
        assert_eq!(normalize_remote_path(""), "/");
        assert_eq!(normalize_remote_path("/var/log/../lib//postgresql/"), "/var/lib/postgresql");
        assert_eq!(normalize_remote_path("/../../etc"), "/etc");
        assert_eq!(join_remote_path("/", "etc"), "/etc");
        assert_eq!(join_remote_path("/var/log", "nginx/access.log"), "/var/log/nginx/access.log");
        assert_eq!(join_remote_path("/var/log", "../tmp"), "/var/tmp");
        assert_eq!(parent_remote_path("/var/log/nginx"), "/var/log");
        assert_eq!(parent_remote_path("/etc"), "/");
        assert_eq!(parent_remote_path("/"), "/");
        assert_eq!(format_permissions(0o755), "rwxr-xr-x");
        assert_eq!(format_permissions(0o644), "rw-r--r--");
    }
}
