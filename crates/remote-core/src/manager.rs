//! Session pool manager coordinating SSH PTY sessions, SFTP/FTP clients, and transfer cancellations.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use storage_core::remote::{RemoteHostProfile, RemoteProtocol};
use tokio::sync::{mpsc, RwLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::RemoteError;
use crate::fs::{join_remote_path, RemoteEntry, RemoteFsClient, TransferProgress};
use crate::ftp::FtpClient;
use crate::sftp::SftpClient;
use crate::ssh::{open_pty_session, test_ssh_connection, SshOutputChunk, SshPtySession, SshTestResult};

pub struct RemoteSessionManager {
    ssh_sessions: RwLock<HashMap<String, Arc<SshPtySession>>>,
    fs_sessions: RwLock<HashMap<String, Arc<dyn RemoteFsClient>>>,
    transfers: RwLock<HashMap<String, CancellationToken>>,
}

impl Default for RemoteSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteSessionManager {
    pub fn new() -> Self {
        Self {
            ssh_sessions: RwLock::new(HashMap::new()),
            fs_sessions: RwLock::new(HashMap::new()),
            transfers: RwLock::new(HashMap::new()),
        }
    }

    pub async fn test_host(
        &self,
        profile: &RemoteHostProfile,
        accept_fingerprint: Option<&str>,
    ) -> Result<SshTestResult, RemoteError> {
        match profile.protocol {
            RemoteProtocol::Ssh | RemoteProtocol::Sftp => {
                test_ssh_connection(profile, accept_fingerprint).await
            }
            RemoteProtocol::Ftp | RemoteProtocol::FtpsExplicit | RemoteProtocol::FtpsImplicit => {
                let start = Instant::now();
                let client = FtpClient::connect(profile).await?;
                let _ = client.pwd().await;
                let latency_ms = start.elapsed().as_millis() as u64;
                Ok(SshTestResult {
                    ok: true,
                    latency_ms,
                    host_fingerprint: None,
                    message: format!("{} 连接与登录成功 ({latency_ms} ms)", profile.protocol.display_name()),
                })
            }
        }
    }

    pub async fn open_ssh(
        &self,
        profile: &RemoteHostProfile,
        cols: u16,
        rows: u16,
        accept_fingerprint: Option<&str>,
        on_output: mpsc::Sender<SshOutputChunk>,
    ) -> Result<(String, String), RemoteError> {
        let session_id = Uuid::new_v4().to_string();
        let session = open_pty_session(
            session_id.clone(),
            profile,
            cols,
            rows,
            accept_fingerprint,
            on_output,
        )
        .await?;
        let fp = session.host_fingerprint.clone();
        self.ssh_sessions
            .write()
            .await
            .insert(session_id.clone(), Arc::new(session));
        Ok((session_id, fp))
    }

    pub async fn ssh_write(&self, session_id: &str, data: Vec<u8>) -> Result<(), RemoteError> {
        let session = self
            .ssh_sessions
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| RemoteError::SessionNotFound(session_id.to_string()))?;
        session.write(data).await
    }

    pub async fn ssh_resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), RemoteError> {
        let session = self
            .ssh_sessions
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| RemoteError::SessionNotFound(session_id.to_string()))?;
        session.resize(cols, rows).await
    }

    pub async fn ssh_close(&self, session_id: &str) {
        if let Some(session) = self.ssh_sessions.write().await.remove(session_id) {
            session.close().await;
        }
    }

    /// Opens an SFTP session reusing an existing SSH session handle (zero extra handshake).
    pub async fn open_sftp_from_ssh(&self, ssh_session_id: &str) -> Result<(String, String), RemoteError> {
        let ssh = self
            .ssh_sessions
            .read()
            .await
            .get(ssh_session_id)
            .cloned()
            .ok_or_else(|| RemoteError::SessionNotFound(ssh_session_id.to_string()))?;
        let client = SftpClient::from_ssh_handle(Arc::clone(&ssh.handle), ssh.host_fingerprint.clone()).await?;
        let initial_dir = client.pwd().await.unwrap_or_else(|_| "/".into());
        let fs_id = Uuid::new_v4().to_string();
        self.fs_sessions
            .write()
            .await
            .insert(fs_id.clone(), Arc::new(client));
        Ok((fs_id, initial_dir))
    }

    pub async fn open_fs(
        &self,
        profile: &RemoteHostProfile,
        accept_fingerprint: Option<&str>,
    ) -> Result<(String, String, Option<String>), RemoteError> {
        let (client, fp): (Arc<dyn RemoteFsClient>, Option<String>) = match profile.protocol {
            RemoteProtocol::Ssh | RemoteProtocol::Sftp => {
                let c = SftpClient::connect(profile, accept_fingerprint).await?;
                let fp = if c.host_fingerprint.is_empty() {
                    None
                } else {
                    Some(c.host_fingerprint.clone())
                };
                (Arc::new(c), fp)
            }
            RemoteProtocol::Ftp | RemoteProtocol::FtpsExplicit | RemoteProtocol::FtpsImplicit => {
                let c = FtpClient::connect(profile).await?;
                (Arc::new(c), None)
            }
        };
        let initial_dir = if let Some(dir) = profile.initial_remote_dir.as_deref().filter(|s| !s.trim().is_empty()) {
            dir.trim().to_string()
        } else {
            client.pwd().await.unwrap_or_else(|_| "/".into())
        };
        let fs_id = Uuid::new_v4().to_string();
        self.fs_sessions.write().await.insert(fs_id.clone(), client);
        Ok((fs_id, initial_dir, fp))
    }

    pub async fn fs_close(&self, fs_session_id: &str) {
        self.fs_sessions.write().await.remove(fs_session_id);
    }

    async fn get_fs(&self, fs_session_id: &str) -> Result<Arc<dyn RemoteFsClient>, RemoteError> {
        self.fs_sessions
            .read()
            .await
            .get(fs_session_id)
            .cloned()
            .ok_or_else(|| RemoteError::SessionNotFound(fs_session_id.to_string()))
    }

    pub async fn fs_list(&self, fs_session_id: &str, path: &str) -> Result<Vec<RemoteEntry>, RemoteError> {
        self.get_fs(fs_session_id).await?.list_dir(path).await
    }

    pub async fn fs_mkdir(&self, fs_session_id: &str, path: &str) -> Result<(), RemoteError> {
        self.get_fs(fs_session_id).await?.mkdir(path).await
    }

    pub async fn fs_rename(&self, fs_session_id: &str, from: &str, to: &str) -> Result<(), RemoteError> {
        self.get_fs(fs_session_id).await?.rename(from, to).await
    }

    pub async fn fs_remove(&self, fs_session_id: &str, path: &str, is_dir: bool) -> Result<(), RemoteError> {
        let fs = self.get_fs(fs_session_id).await?;
        if is_dir {
            fs.remove_dir_recursive(path).await
        } else {
            fs.remove_file(path).await
        }
    }

    pub async fn fs_chmod(&self, fs_session_id: &str, path: &str, mode: u32) -> Result<(), RemoteError> {
        self.get_fs(fs_session_id).await?.chmod(path, mode).await
    }

    pub async fn fs_read_text(
        &self,
        fs_session_id: &str,
        path: &str,
        max_bytes: u64,
    ) -> Result<String, RemoteError> {
        self.get_fs(fs_session_id).await?.read_text(path, max_bytes).await
    }

    pub async fn fs_write_text(
        &self,
        fs_session_id: &str,
        path: &str,
        content: &str,
    ) -> Result<(), RemoteError> {
        self.get_fs(fs_session_id).await?.write_text(path, content).await
    }

    pub async fn start_upload(
        self: &Arc<Self>,
        fs_session_id: String,
        local_path: String,
        remote_path: String,
        on_progress: Arc<dyn Fn(TransferProgress) + Send + Sync>,
    ) -> Result<String, RemoteError> {
        let fs = self.get_fs(&fs_session_id).await?;
        let transfer_id = Uuid::new_v4().to_string();
        let token = CancellationToken::new();
        self.transfers.write().await.insert(transfer_id.clone(), token.clone());
        let mgr = Arc::clone(self);
        let tid = transfer_id.clone();

        tokio::spawn(async move {
            let started = Instant::now();
            let last_emit = Arc::new(std::sync::Mutex::new(Instant::now() - Duration::from_secs(1)));
            let cb_tid = tid.clone();
            let cb_local = local_path.clone();
            let cb_remote = remote_path.clone();
            let cb_emit = Arc::clone(&on_progress);
            let cb_last = Arc::clone(&last_emit);

            let res = fs
                .upload_file(
                    Path::new(&local_path),
                    &remote_path,
                    token,
                    Box::new(move |done, total| {
                        let now = Instant::now();
                        let should_emit = {
                            let mut last = cb_last.lock().unwrap();
                            if done >= total || now.duration_since(*last) >= Duration::from_millis(100) {
                                *last = now;
                                true
                            } else {
                                false
                            }
                        };
                        if should_emit {
                            let elapsed = started.elapsed().as_secs_f64().max(0.001);
                            let speed_bps = (done as f64 / elapsed) as u64;
                            cb_emit(TransferProgress {
                                transfer_id: cb_tid.clone(),
                                direction: "upload".into(),
                                local_path: cb_local.clone(),
                                remote_path: cb_remote.clone(),
                                bytes_done: done,
                                bytes_total: total,
                                speed_bps,
                                status: "running".into(),
                                error: None,
                            });
                        }
                    }),
                )
                .await;

            mgr.transfers.write().await.remove(&tid);
            let (status, error) = match res {
                Ok(()) => ("done".into(), None),
                Err(RemoteError::Cancelled) => ("cancelled".into(), Some("已取消".into())),
                Err(e) => ("error".into(), Some(e.to_string())),
            };
            on_progress(TransferProgress {
                transfer_id: tid,
                direction: "upload".into(),
                local_path,
                remote_path,
                bytes_done: 0,
                bytes_total: 0,
                speed_bps: 0,
                status,
                error,
            });
        });

        Ok(transfer_id)
    }

    /// Recursively creates remote subdirectories and uploads all files under `local_dir` into `remote_dir`.
    pub async fn start_upload_dir(
        self: &Arc<Self>,
        fs_session_id: String,
        local_dir: String,
        remote_dir: String,
        on_progress: Arc<dyn Fn(TransferProgress) + Send + Sync>,
    ) -> Result<String, RemoteError> {
        let fs = self.get_fs(&fs_session_id).await?;
        let transfer_id = Uuid::new_v4().to_string();
        let token = CancellationToken::new();
        self.transfers.write().await.insert(transfer_id.clone(), token.clone());
        let mgr = Arc::clone(self);
        let tid = transfer_id.clone();

        tokio::spawn(async move {
            let root = Path::new(&local_dir);
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            if let Err(e) = collect_local_tree(root, root, &mut dirs, &mut files) {
                mgr.transfers.write().await.remove(&tid);
                on_progress(TransferProgress {
                    transfer_id: tid,
                    direction: "upload".into(),
                    local_path: local_dir,
                    remote_path: remote_dir,
                    bytes_done: 0,
                    bytes_total: 0,
                    speed_bps: 0,
                    status: "error".into(),
                    error: Some(e.to_string()),
                });
                return;
            }

            let _ = fs.mkdir(&remote_dir).await;
            for rel_dir in dirs {
                if token.is_cancelled() {
                    break;
                }
                let target_dir = join_remote_path(&remote_dir, &rel_dir);
                let _ = fs.mkdir(&target_dir).await;
            }

            let total_bytes: u64 = files.iter().map(|(_, _, sz)| *sz).sum();
            let started = Instant::now();
            let mut done_before: u64 = 0;
            let mut final_err: Option<RemoteError> = None;

            for (local_file, rel_path, file_size) in files {
                if token.is_cancelled() {
                    final_err = Some(RemoteError::Cancelled);
                    break;
                }
                let remote_file = join_remote_path(&remote_dir, &rel_path);
                let cb_tid = tid.clone();
                let cb_local = local_file.to_string_lossy().into_owned();
                let cb_remote = remote_file.clone();
                let cb_emit = Arc::clone(&on_progress);
                let base_done = done_before;
                let res = fs
                    .upload_file(
                        &local_file,
                        &remote_file,
                        token.clone(),
                        Box::new(move |cur, _| {
                            let done = base_done + cur;
                            let elapsed = started.elapsed().as_secs_f64().max(0.001);
                            cb_emit(TransferProgress {
                                transfer_id: cb_tid.clone(),
                                direction: "upload".into(),
                                local_path: cb_local.clone(),
                                remote_path: cb_remote.clone(),
                                bytes_done: done,
                                bytes_total: total_bytes,
                                speed_bps: (done as f64 / elapsed) as u64,
                                status: "running".into(),
                                error: None,
                            });
                        }),
                    )
                    .await;
                if let Err(e) = res {
                    final_err = Some(e);
                    break;
                }
                done_before += file_size;
            }

            mgr.transfers.write().await.remove(&tid);
            let (status, error) = match final_err {
                None => ("done".into(), None),
                Some(RemoteError::Cancelled) => ("cancelled".into(), Some("已取消".into())),
                Some(e) => ("error".into(), Some(e.to_string())),
            };
            on_progress(TransferProgress {
                transfer_id: tid,
                direction: "upload".into(),
                local_path: local_dir,
                remote_path: remote_dir,
                bytes_done: done_before,
                bytes_total: total_bytes,
                speed_bps: 0,
                status,
                error,
            });
        });

        Ok(transfer_id)
    }

    pub async fn start_download(
        self: &Arc<Self>,
        fs_session_id: String,
        remote_path: String,
        local_path: String,
        on_progress: Arc<dyn Fn(TransferProgress) + Send + Sync>,
    ) -> Result<String, RemoteError> {
        let fs = self.get_fs(&fs_session_id).await?;
        let transfer_id = Uuid::new_v4().to_string();
        let token = CancellationToken::new();
        self.transfers.write().await.insert(transfer_id.clone(), token.clone());
        let mgr = Arc::clone(self);
        let tid = transfer_id.clone();

        tokio::spawn(async move {
            let started = Instant::now();
            let last_emit = Arc::new(std::sync::Mutex::new(Instant::now() - Duration::from_secs(1)));
            let cb_tid = tid.clone();
            let cb_local = local_path.clone();
            let cb_remote = remote_path.clone();
            let cb_emit = Arc::clone(&on_progress);
            let cb_last = Arc::clone(&last_emit);

            let res = fs
                .download_file(
                    &remote_path,
                    Path::new(&local_path),
                    token,
                    Box::new(move |done, total| {
                        let now = Instant::now();
                        let should_emit = {
                            let mut last = cb_last.lock().unwrap();
                            if done >= total || now.duration_since(*last) >= Duration::from_millis(100) {
                                *last = now;
                                true
                            } else {
                                false
                            }
                        };
                        if should_emit {
                            let elapsed = started.elapsed().as_secs_f64().max(0.001);
                            let speed_bps = (done as f64 / elapsed) as u64;
                            cb_emit(TransferProgress {
                                transfer_id: cb_tid.clone(),
                                direction: "download".into(),
                                local_path: cb_local.clone(),
                                remote_path: cb_remote.clone(),
                                bytes_done: done,
                                bytes_total: total,
                                speed_bps,
                                status: "running".into(),
                                error: None,
                            });
                        }
                    }),
                )
                .await;

            mgr.transfers.write().await.remove(&tid);
            let (status, error) = match res {
                Ok(()) => ("done".into(), None),
                Err(RemoteError::Cancelled) => ("cancelled".into(), Some("已取消".into())),
                Err(e) => ("error".into(), Some(e.to_string())),
            };
            on_progress(TransferProgress {
                transfer_id: tid,
                direction: "download".into(),
                local_path,
                remote_path,
                bytes_done: 0,
                bytes_total: 0,
                speed_bps: 0,
                status,
                error,
            });
        });

        Ok(transfer_id)
    }

    pub async fn cancel_transfer(&self, transfer_id: &str) -> bool {
        if let Some(token) = self.transfers.read().await.get(transfer_id) {
            token.cancel();
            true
        } else {
            false
        }
    }

    pub async fn close_all(&self) {
        let tokens: Vec<CancellationToken> = self.transfers.write().await.drain().map(|(_, v)| v).collect();
        for token in tokens {
            token.cancel();
        }
        let sessions: Vec<Arc<SshPtySession>> = self.ssh_sessions.write().await.drain().map(|(_, v)| v).collect();
        for s in sessions {
            s.close().await;
        }
        self.fs_sessions.write().await.clear();
    }
}

fn collect_local_tree(
    root: &Path,
    current: &Path,
    dirs: &mut Vec<String>,
    files: &mut Vec<(std::path::PathBuf, String, u64)>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if meta.is_dir() {
            dirs.push(rel);
            collect_local_tree(root, &path, dirs, files)?;
        } else if meta.is_file() {
            files.push((path, rel, meta.len()));
        }
    }
    Ok(())
}
