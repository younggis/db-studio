//! SSH client handler, authentication, PTY session lifecycle, keepalive, and 16ms output coalescing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use russh::client::{self, Handle, Msg};
use russh::keys::{decode_secret_key, load_secret_key, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelId, ChannelMsg, Disconnect};
use serde::{Deserialize, Serialize};
use storage_core::remote::{RemoteAuthMode, RemoteHostProfile};
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::error::RemoteError;
use crate::known_hosts::{compute_sha256_fingerprint, decision_to_error, evaluate_host_key};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const OUTPUT_COALESCE_INTERVAL: Duration = Duration::from_millis(16);
pub const OUTPUT_COALESCE_MAX_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshOutputChunk {
    pub session_id: String,
    pub data: Vec<u8>,
    pub is_stderr: bool,
    pub closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_fingerprint: Option<String>,
    pub message: String,
}

pub struct ClientHandler {
    pub host: String,
    pub port: u16,
    pub expected_fingerprint: Option<String>,
    pub accept_fingerprint: Option<String>,
    pub seen_fingerprint: Arc<Mutex<Option<String>>>,
    pub last_host_key_error: Arc<Mutex<Option<RemoteError>>>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let pk = server_public_key.public_key();
        let key_type = pk.algorithm().to_string();
        let bytes = pk
            .to_bytes()
            .map_err(|e| russh::Error::IO(std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())))?;
        let actual = compute_sha256_fingerprint(&bytes);
        {
            let mut seen = self.seen_fingerprint.lock().await;
            *seen = Some(actual.clone());
        }
        let decision = evaluate_host_key(
            self.expected_fingerprint.as_deref(),
            &actual,
            self.accept_fingerprint.as_deref(),
        );
        if let Some(err) = decision_to_error(&self.host, self.port, &key_type, decision) {
            let mut slot = self.last_host_key_error.lock().await;
            *slot = Some(err);
            return Ok(false);
        }
        Ok(true)
    }
}

pub async fn connect_and_auth(
    profile: &RemoteHostProfile,
    accept_fingerprint: Option<&str>,
) -> Result<(Arc<Handle<ClientHandler>>, String), RemoteError> {
    if profile.host.trim().is_empty() {
        return Err(RemoteError::Protocol("主机地址不能为空".into()));
    }
    let keepalive = if profile.keepalive_secs > 0 {
        Some(Duration::from_secs(profile.keepalive_secs as u64))
    } else {
        None
    };
    let mut cfg = client::Config::default();
    cfg.inactivity_timeout = None;
    cfg.keepalive_interval = keepalive;
    cfg.keepalive_max = 3;
    let config = Arc::new(cfg);
    let seen_fingerprint = Arc::new(Mutex::new(None));
    let last_host_key_error = Arc::new(Mutex::new(None));
    let handler = ClientHandler {
        host: profile.host.clone(),
        port: profile.port,
        expected_fingerprint: profile.known_host_fingerprint.clone(),
        accept_fingerprint: accept_fingerprint.map(|s| s.to_string()),
        seen_fingerprint: Arc::clone(&seen_fingerprint),
        last_host_key_error: Arc::clone(&last_host_key_error),
    };

    let addr = (profile.host.as_str(), profile.port);
    let mut handle = match tokio::time::timeout(CONNECT_TIMEOUT, client::connect(config, addr, handler)).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            if let Some(hk_err) = last_host_key_error.lock().await.take() {
                return Err(hk_err);
            }
            return Err(RemoteError::Protocol(format!("SSH 连接失败: {e}")));
        }
        Err(_) => {
            return Err(RemoteError::Timeout(format!(
                "连接 {}:{} 超时（{}秒）",
                profile.host,
                profile.port,
                CONNECT_TIMEOUT.as_secs()
            )));
        }
    };

    let fingerprint = seen_fingerprint
        .lock()
        .await
        .clone()
        .unwrap_or_default();

    // Authenticate
    match profile.auth_mode {
        RemoteAuthMode::Password => {
            let password = profile.password.as_deref().unwrap_or("");
            let res = handle
                .authenticate_password(&profile.username, password)
                .await
                .map_err(|e| RemoteError::AuthFailed(e.to_string()))?;
            if !res.success() {
                return Err(RemoteError::AuthFailed("用户名或密码被服务器拒绝".into()));
            }
        }
        RemoteAuthMode::PrivateKey => {
            let passphrase = profile.passphrase.as_deref().filter(|s| !s.is_empty());
            let key_pair = if let Some(pem) = profile.private_key_pem.as_deref().filter(|s| !s.trim().is_empty()) {
                decode_secret_key(pem, passphrase)
                    .map_err(|e| RemoteError::AuthFailed(format!("解析私钥失败: {e}")))?
            } else if let Some(path) = profile.private_key_path.as_deref().filter(|s| !s.trim().is_empty()) {
                load_secret_key(path, passphrase)
                    .map_err(|e| RemoteError::AuthFailed(format!("读取私钥文件失败: {e}")))?
            } else {
                return Err(RemoteError::AuthFailed("未提供私钥内容或私钥文件路径".into()));
            };
            let best_hash = handle
                .best_supported_rsa_hash()
                .await
                .ok()
                .flatten()
                .flatten();
            let auth_key = PrivateKeyWithHashAlg::new(Arc::new(key_pair), best_hash);
            let res = handle
                .authenticate_publickey(&profile.username, auth_key)
                .await
                .map_err(|e| RemoteError::AuthFailed(e.to_string()))?;
            if !res.success() {
                return Err(RemoteError::AuthFailed("私钥认证被服务器拒绝".into()));
            }
        }
        RemoteAuthMode::Anonymous => {
            return Err(RemoteError::AuthFailed("SSH 协议不支持匿名登录".into()));
        }
    }

    Ok((Arc::new(handle), fingerprint))
}

pub async fn test_ssh_connection(
    profile: &RemoteHostProfile,
    accept_fingerprint: Option<&str>,
) -> Result<SshTestResult, RemoteError> {
    let start = Instant::now();
    let (handle, fp) = connect_and_auth(profile, accept_fingerprint).await?;
    let latency_ms = start.elapsed().as_millis() as u64;
    let _ = handle
        .disconnect(Disconnect::ByApplication, "test completed", "zh")
        .await;
    Ok(SshTestResult {
        ok: true,
        latency_ms,
        host_fingerprint: if fp.is_empty() { None } else { Some(fp) },
        message: format!("SSH 连接与认证成功 ({latency_ms} ms)"),
    })
}

pub struct SshPtySession {
    pub id: String,
    pub profile_id: String,
    pub handle: Arc<Handle<ClientHandler>>,
    pub channel_id: ChannelId,
    pub write_tx: mpsc::Sender<SshWriteCmd>,
    pub cancel: CancellationToken,
    pub host_fingerprint: String,
}

pub enum SshWriteCmd {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

impl SshPtySession {
    pub async fn write(&self, data: Vec<u8>) -> Result<(), RemoteError> {
        self.write_tx
            .send(SshWriteCmd::Data(data))
            .await
            .map_err(|_| RemoteError::SessionNotFound(self.id.clone()))
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<(), RemoteError> {
        self.write_tx
            .send(SshWriteCmd::Resize {
                cols: cols.max(10),
                rows: rows.max(4),
            })
            .await
            .map_err(|_| RemoteError::SessionNotFound(self.id.clone()))
    }

    pub async fn close(&self) {
        self.cancel.cancel();
        let _ = self.write_tx.send(SshWriteCmd::Close).await;
    }
}

pub async fn open_pty_session(
    session_id: String,
    profile: &RemoteHostProfile,
    cols: u16,
    rows: u16,
    accept_fingerprint: Option<&str>,
    on_output: mpsc::Sender<SshOutputChunk>,
) -> Result<SshPtySession, RemoteError> {
    let (handle, host_fingerprint) = connect_and_auth(profile, accept_fingerprint).await?;
    let mut channel: Channel<Msg> = handle
        .channel_open_session()
        .await
        .map_err(|e| RemoteError::Protocol(format!("打开 SSH 会话通道失败: {e}")))?;
    let channel_id = channel.id();

    channel
        .request_pty(
            false,
            "xterm-256color",
            cols.max(10) as u32,
            rows.max(4) as u32,
            0,
            0,
            &[],
        )
        .await
        .map_err(|e| RemoteError::Protocol(format!("请求 PTY 失败: {e}")))?;

    channel
        .request_shell(false)
        .await
        .map_err(|e| RemoteError::Protocol(format!("请求 Shell 失败: {e}")))?;

    let (write_tx, mut write_rx) = mpsc::channel::<SshWriteCmd>(256);
    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    let sid = session_id.clone();

    tokio::spawn(async move {
        let mut stdout_buf: Vec<u8> = Vec::with_capacity(OUTPUT_COALESCE_MAX_BYTES);
        let mut stderr_buf: Vec<u8> = Vec::with_capacity(4096);
        let mut flush_tick = tokio::time::interval(OUTPUT_COALESCE_INTERVAL);
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut exit_code: Option<u32> = None;

        loop {
            tokio::select! {
                _ = cancel_bg.cancelled() => {
                    let _ = channel.close().await;
                    break;
                }
                _ = flush_tick.tick() => {
                    if !stdout_buf.is_empty() {
                        let data = std::mem::take(&mut stdout_buf);
                        if on_output.send(SshOutputChunk {
                            session_id: sid.clone(),
                            data,
                            is_stderr: false,
                            closed: false,
                            exit_code: None,
                        }).await.is_err() {
                            break;
                        }
                    }
                    if !stderr_buf.is_empty() {
                        let data = std::mem::take(&mut stderr_buf);
                        if on_output.send(SshOutputChunk {
                            session_id: sid.clone(),
                            data,
                            is_stderr: true,
                            closed: false,
                            exit_code: None,
                        }).await.is_err() {
                            break;
                        }
                    }
                }
                cmd = write_rx.recv() => {
                    match cmd {
                        Some(SshWriteCmd::Data(bytes)) => {
                            if !bytes.is_empty() && channel.data(&bytes[..]).await.is_err() {
                                break;
                            }
                        }
                        Some(SshWriteCmd::Resize { cols, rows }) => {
                            let _ = channel.window_change(cols as u32, rows as u32, 0, 0).await;
                        }
                        Some(SshWriteCmd::Close) | None => {
                            let _ = channel.close().await;
                            break;
                        }
                    }
                }
                msg = channel.wait() => {
                    match msg {
                        Some(ChannelMsg::Data { data }) => {
                            stdout_buf.extend_from_slice(&data);
                            if stdout_buf.len() >= OUTPUT_COALESCE_MAX_BYTES {
                                let flushed = std::mem::take(&mut stdout_buf);
                                if on_output.send(SshOutputChunk {
                                    session_id: sid.clone(),
                                    data: flushed,
                                    is_stderr: false,
                                    closed: false,
                                    exit_code: None,
                                }).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(ChannelMsg::ExtendedData { data, ext }) if ext == 1 => {
                            stderr_buf.extend_from_slice(&data);
                            if stderr_buf.len() >= OUTPUT_COALESCE_MAX_BYTES {
                                let flushed = std::mem::take(&mut stderr_buf);
                                if on_output.send(SshOutputChunk {
                                    session_id: sid.clone(),
                                    data: flushed,
                                    is_stderr: true,
                                    closed: false,
                                    exit_code: None,
                                }).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status }) => {
                            exit_code = Some(exit_status);
                        }
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Flush any remaining buffered output before sending closed event.
        if !stdout_buf.is_empty() {
            let _ = on_output
                .send(SshOutputChunk {
                    session_id: sid.clone(),
                    data: stdout_buf,
                    is_stderr: false,
                    closed: false,
                    exit_code: None,
                })
                .await;
        }
        if !stderr_buf.is_empty() {
            let _ = on_output
                .send(SshOutputChunk {
                    session_id: sid.clone(),
                    data: stderr_buf,
                    is_stderr: true,
                    closed: false,
                    exit_code: None,
                })
                .await;
        }
        let _ = on_output
            .send(SshOutputChunk {
                session_id: sid,
                data: Vec::new(),
                is_stderr: false,
                closed: true,
                exit_code,
            })
            .await;
    });

    Ok(SshPtySession {
        id: session_id,
        profile_id: profile.id.clone(),
        handle,
        channel_id,
        write_tx,
        cancel,
        host_fingerprint,
    })
}

/// Coalesces byte chunks into bounded frames; exposed for unit testing.
#[cfg(test)]
pub fn coalesce_chunks(chunks: &[&[u8]], max_frame_bytes: usize) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut current = Vec::new();
    for chunk in chunks {
        let mut rest = *chunk;
        while !rest.is_empty() {
            let room = max_frame_bytes.saturating_sub(current.len());
            if room == 0 {
                frames.push(std::mem::take(&mut current));
                continue;
            }
            let take = room.min(rest.len());
            current.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if current.len() >= max_frame_bytes {
                frames.push(std::mem::take(&mut current));
            }
        }
    }
    if !current.is_empty() {
        frames.push(current);
    }
    frames
}


