//! Shared pure-Rust SSH terminal, SFTP, and FTP/FTPS engine for DB Studio (Web + Native).

pub mod error;
pub mod fs;
pub mod ftp;
pub mod known_hosts;
pub mod manager;
pub mod sftp;
pub mod ssh;

pub use error::{RemoteError, RemoteErrorPayload};
pub use fs::{
    format_permissions, join_remote_path, normalize_remote_path, parent_remote_path,
    RemoteEntry, RemoteFsClient, TransferProgress, DEFAULT_TRANSFER_CHUNK_SIZE,
    NATIVE_TEXT_EDIT_LIMIT_BYTES, WEB_TEXT_EDIT_LIMIT_BYTES,
};
pub use known_hosts::{compute_sha256_fingerprint, evaluate_host_key, HostKeyDecision};
pub use manager::RemoteSessionManager;
pub use ssh::{SshOutputChunk, SshTestResult};
