//! SFTP v3 client built on `russh-sftp`, supporting both standalone SSH connections
//! and zero-handshake reuse of an existing SSH session handle.

use std::path::Path;
use std::sync::Arc;

use russh::client::Handle;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use storage_core::remote::RemoteHostProfile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::error::RemoteError;
use crate::fs::{
    join_remote_path, normalize_remote_path, ProgressCallback, RemoteEntry, RemoteFsClient,
    DEFAULT_TRANSFER_CHUNK_SIZE,
};
use crate::ssh::{connect_and_auth, ClientHandler};

pub struct SftpClient {
    sftp: Arc<Mutex<SftpSession>>,
    _ssh_handle: Arc<Handle<ClientHandler>>,
    pub host_fingerprint: String,
}

impl SftpClient {
    /// Opens a standalone SFTP connection using the given host profile.
    pub async fn connect(
        profile: &RemoteHostProfile,
        accept_fingerprint: Option<&str>,
    ) -> Result<Self, RemoteError> {
        let (handle, fp) = connect_and_auth(profile, accept_fingerprint).await?;
        Self::from_ssh_handle(handle, fp).await
    }

    /// Reuses an existing authenticated SSH handle to open an SFTP subsystem channel (zero extra handshake).
    pub async fn from_ssh_handle(
        handle: Arc<Handle<ClientHandler>>,
        host_fingerprint: String,
    ) -> Result<Self, RemoteError> {
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| RemoteError::Protocol(format!("打开 SFTP 通道失败: {e}")))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| RemoteError::Protocol(format!("启动 SFTP 子系统失败: {e}")))?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| RemoteError::Protocol(format!("初始化 SFTP 会话失败: {e}")))?;
        Ok(Self {
            sftp: Arc::new(Mutex::new(sftp)),
            _ssh_handle: handle,
            host_fingerprint,
        })
    }

    fn map_err(err: impl std::fmt::Display) -> RemoteError {
        let msg = err.to_string();
        let lower = msg.to_lowercase();
        if lower.contains("permission") || lower.contains("denied") {
            RemoteError::PermissionDenied(msg)
        } else if lower.contains("no such file") || lower.contains("not found") {
            RemoteError::NotFound(msg)
        } else {
            RemoteError::Protocol(msg)
        }
    }
}

#[async_trait::async_trait]
impl RemoteFsClient for SftpClient {
    async fn pwd(&self) -> Result<String, RemoteError> {
        let sftp = self.sftp.lock().await;
        let path = sftp.canonicalize(".").await.map_err(Self::map_err)?;
        Ok(normalize_remote_path(&path))
    }

    async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>, RemoteError> {
        let norm = normalize_remote_path(path);
        let sftp = self.sftp.lock().await;
        let entries = sftp.read_dir(&norm).await.map_err(Self::map_err)?;
        let mut out = Vec::new();
        for entry in entries {
            let name = entry.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let meta = entry.metadata();
            let is_dir = meta.is_dir();
            let is_symlink = meta.is_symlink();
            let size = meta.size.unwrap_or(0);
            let modified_at = meta.mtime.map(|m| m as i64);
            let permissions = meta.permissions;
            out.push(RemoteEntry {
                path: join_remote_path(&norm, &name),
                name,
                is_dir,
                is_symlink,
                size,
                modified_at,
                permissions,
            });
        }
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(out)
    }

    async fn mkdir(&self, path: &str) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let sftp = self.sftp.lock().await;
        sftp.create_dir(&norm).await.map_err(Self::map_err)
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), RemoteError> {
        let f = normalize_remote_path(from);
        let t = normalize_remote_path(to);
        let sftp = self.sftp.lock().await;
        sftp.rename(&f, &t).await.map_err(Self::map_err)
    }

    async fn remove_file(&self, path: &str) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let sftp = self.sftp.lock().await;
        sftp.remove_file(&norm).await.map_err(Self::map_err)
    }

    async fn remove_dir_recursive(&self, path: &str) -> Result<(), RemoteError> {
        let root = normalize_remote_path(path);
        let mut stack = vec![(root, false)];
        while let Some((current, ready)) = stack.pop() {
            if ready {
                let sftp = self.sftp.lock().await;
                sftp.remove_dir(&current).await.map_err(Self::map_err)?;
                continue;
            }
            let children = self.list_dir(&current).await?;
            stack.push((current, true));
            for child in children {
                if child.is_dir && !child.is_symlink {
                    stack.push((child.path, false));
                } else {
                    self.remove_file(&child.path).await?;
                }
            }
        }
        Ok(())
    }

    async fn chmod(&self, path: &str, mode: u32) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let attrs = FileAttributes {
            permissions: Some(mode & 0o7777),
            ..Default::default()
        };
        let sftp = self.sftp.lock().await;
        sftp.set_metadata(&norm, attrs).await.map_err(Self::map_err)
    }

    async fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, RemoteError> {
        let norm = normalize_remote_path(path);
        let sftp = self.sftp.lock().await;
        let meta = sftp.metadata(&norm).await.map_err(Self::map_err)?;
        let size = meta.size.unwrap_or(0);
        if size > max_bytes {
            return Err(RemoteError::FileTooLarge {
                size,
                limit: max_bytes,
            });
        }
        let mut file = sftp.open(&norm).await.map_err(Self::map_err)?;
        let mut buf = Vec::with_capacity(size as usize);
        file.read_to_end(&mut buf).await.map_err(Self::map_err)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    async fn write_text(&self, path: &str, content: &str) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let sftp = self.sftp.lock().await;
        let mut file = sftp.create(&norm).await.map_err(Self::map_err)?;
        file.write_all(content.as_bytes()).await.map_err(Self::map_err)?;
        file.flush().await.map_err(Self::map_err)?;
        Ok(())
    }

    async fn upload_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
        on_progress: ProgressCallback,
    ) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(remote_path);
        let mut local = tokio::fs::File::open(local_path).await?;
        let total = local.metadata().await?.len();
        let sftp = self.sftp.lock().await;
        let mut remote = sftp.create(&norm).await.map_err(Self::map_err)?;
        let mut buf = vec![0u8; DEFAULT_TRANSFER_CHUNK_SIZE];
        let mut done: u64 = 0;

        loop {
            if cancel.is_cancelled() {
                drop(remote);
                let _ = sftp.remove_file(&norm).await;
                return Err(RemoteError::Cancelled);
            }
            let n = local.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            remote.write_all(&buf[..n]).await.map_err(Self::map_err)?;
            done += n as u64;
            on_progress(done, total);
        }
        remote.flush().await.map_err(Self::map_err)?;
        Ok(())
    }

    async fn download_file(
        &self,
        remote_path: &str,
        local_path: &Path,
        cancel: CancellationToken,
        on_progress: ProgressCallback,
    ) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(remote_path);
        let sftp = self.sftp.lock().await;
        let meta = sftp.metadata(&norm).await.map_err(Self::map_err)?;
        let total = meta.size.unwrap_or(0);
        let mut remote = sftp.open(&norm).await.map_err(Self::map_err)?;
        if let Some(parent) = local_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut local = tokio::fs::File::create(local_path).await?;
        let mut buf = vec![0u8; DEFAULT_TRANSFER_CHUNK_SIZE];
        let mut done: u64 = 0;

        loop {
            if cancel.is_cancelled() {
                drop(local);
                let _ = tokio::fs::remove_file(local_path).await;
                return Err(RemoteError::Cancelled);
            }
            let n = remote.read(&mut buf).await.map_err(Self::map_err)?;
            if n == 0 {
                break;
            }
            local.write_all(&buf[..n]).await?;
            done += n as u64;
            on_progress(done, total);
        }
        local.flush().await?;
        Ok(())
    }
}
