//! Scoped local TCP port-forwarding SSH tunnel via the OS OpenSSH client.
//!
//! When a `ConnectionProfile` has `ssh.enabled == true`, spawns an isolated
//! `ssh -N -L 127.0.0.1:<local_port>:<remote_host>:<remote_port>` process
//! bound to an ephemeral local port, waits until the forwarded socket accepts
//! connections, and tears down the child process automatically on `Drop`.
//! Supports pasted OpenSSH private keys and SHA256/MD5 host fingerprint pinning.

use std::io::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::{DbError, Result};

pub struct SshTunnelSession {
    pub effective_profile: ConnectionProfile,
    child: Option<Child>,
    temp_dir: Option<PathBuf>,
}

impl Drop for SshTunnelSession {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(dir) = self.temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn temp_session_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "db-studio-ssh-{}-{}",
        std::process::id(),
        nanos
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn normalize_fingerprint(input: &str) -> String {
    let trimmed = input.trim().trim_matches('"').trim_matches('\'');
    if let Some((prefix, rest)) = trimmed.split_once(':') {
        format!("{}:{}", prefix.trim().to_ascii_uppercase(), rest.trim())
    } else {
        trimmed.to_string()
    }
}

pub fn fingerprint_matches_output(output: &str, expected: &str) -> bool {
    let expected_norm = normalize_fingerprint(expected);
    if expected_norm.is_empty() {
        return false;
    }
    let md5 = expected_norm.to_ascii_uppercase().starts_with("MD5:");
    for token in output.split_whitespace() {
        let token = token.trim_matches(|c| c == '(' || c == ')' || c == ',' || c == ';');
        let norm = normalize_fingerprint(token);
        if norm.eq_ignore_ascii_case(&expected_norm) {
            return true;
        }
        if md5 {
            // ssh-keygen prints MD5 fingerprints with colons; normalize case only.
            if norm.eq_ignore_ascii_case(&expected_norm) {
                return true;
            }
        }
    }
    false
}

fn prepare_host_key_pin(ssh_host: &str, ssh_port: u16, expected: &str, work_dir: &Path) -> Result<PathBuf> {
    let expected_norm = normalize_fingerprint(expected);
    if expected_norm.is_empty() {
        return Err(DbError::Connection("SSH 主机指纹为空".into()));
    }
    if !expected_norm.to_ascii_uppercase().starts_with("SHA256:")
        && !expected_norm.to_ascii_uppercase().starts_with("MD5:")
    {
        return Err(DbError::Connection(
            "SSH 主机指纹格式应为 SHA256:<base64> 或 MD5:<hex>".into(),
        ));
    }

    let scan = Command::new("ssh-keyscan")
        .args(["-T", "4", "-p", &ssh_port.to_string(), ssh_host])
        .output()
        .map_err(|e| DbError::Connection(format!("启动 ssh-keyscan 失败：{e}")))?;
    if !scan.status.success() && scan.stdout.is_empty() {
        let detail = String::from_utf8_lossy(&scan.stderr);
        return Err(DbError::Connection(format!(
            "获取 SSH 主机公钥失败（{}）：{}",
            scan.status,
            detail.trim()
        )));
    }
    let host_keys: String = String::from_utf8_lossy(&scan.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    if host_keys.trim().is_empty() {
        return Err(DbError::Connection(format!(
            "无法从 {ssh_host}:{ssh_port} 获取 SSH 主机公钥，请检查网络或端口"
        )));
    }

    let known_hosts = work_dir.join("known_hosts");
    std::fs::write(&known_hosts, format!("{host_keys}\n"))
        .map_err(|e| DbError::Connection(format!("写入临时 known_hosts 失败：{e}")))?;
    let fp = Command::new("ssh-keygen")
        .args(["-lf", &known_hosts.display().to_string()])
        .output()
        .map_err(|e| DbError::Connection(format!("启动 ssh-keygen 校验主机指纹失败：{e}")))?;
    if !fp.status.success() {
        let detail = String::from_utf8_lossy(&fp.stderr);
        return Err(DbError::Connection(format!(
            "计算 SSH 主机指纹失败：{}",
            detail.trim()
        )));
    }
    let fp_stdout = String::from_utf8_lossy(&fp.stdout);
    if !fingerprint_matches_output(&fp_stdout, &expected_norm) {
        let seen: Vec<String> = fp_stdout
            .lines()
            .filter_map(|line| {
                line.split_whitespace()
                    .find(|tok| {
                        let up = tok.to_ascii_uppercase();
                        up.starts_with("SHA256:") || up.starts_with("MD5:")
                    })
                    .map(|s| s.to_string())
            })
            .collect();
        return Err(DbError::Connection(format!(
            "SSH 主机指纹不匹配：期望 {}，服务器提供 {}",
            expected_norm,
            if seen.is_empty() { "未知".to_string() } else { seen.join(", ") }
        )));
    }
    Ok(known_hosts)
}

fn write_private_key(work_dir: &Path, key_text: &str) -> Result<PathBuf> {
    let mut text = key_text.trim().to_string();
    if !text.contains("-----BEGIN") {
        return Err(DbError::Connection(
            "SSH 私钥格式无效：应粘贴 OpenSSH/PEM 私钥文本".into(),
        ));
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let path = work_dir.join("id_key");
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&path)
        .map_err(|e| DbError::Connection(format!("写入临时 SSH 私钥失败：{e}")))?;
    f.write_all(text.as_bytes())
        .map_err(|e| DbError::Connection(format!("写入临时 SSH 私钥失败：{e}")))?;
    Ok(path)
}

pub async fn open_if_configured(profile: &ConnectionProfile) -> Result<SshTunnelSession> {
    if matches!(profile.engine, DatabaseEngine::Sqlite | DatabaseEngine::Duckdb) {
        return Ok(SshTunnelSession {
            effective_profile: profile.clone(),
            child: None,
            temp_dir: None,
        });
    }
    let Some(ssh) = profile.ssh.as_ref().filter(|s| s.enabled) else {
        return Ok(SshTunnelSession {
            effective_profile: profile.clone(),
            child: None,
            temp_dir: None,
        });
    };

    let ssh_host = ssh.host.trim();
    if ssh_host.is_empty() {
        return Err(DbError::Connection("SSH 隧道已启用但未配置 SSH 主机地址".into()));
    }
    let ssh_user = if ssh.username.trim().is_empty() {
        "root"
    } else {
        ssh.username.trim()
    };
    let ssh_port = if ssh.port == 0 { 22 } else { ssh.port };

    let remote_host = profile
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1");
    let remote_port = profile
        .port
        .or_else(|| profile.engine.default_port())
        .ok_or_else(|| DbError::Connection("目标数据库未指定端口，无法建立 SSH 端口转发".into()))?;

    let mut temp_dir: Option<PathBuf> = None;
    let mut known_hosts_file: Option<PathBuf> = None;
    if let Some(fp) = ssh
        .host_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let dir = temp_session_dir();
        let path = prepare_host_key_pin(ssh_host, ssh_port, fp, &dir)?;
        known_hosts_file = Some(path);
        temp_dir = Some(dir);
    }

    let mut key_file: Option<PathBuf> = None;
    if let Some(inline_key) = ssh
        .private_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if temp_dir.is_none() {
            temp_dir = Some(temp_session_dir());
        }
        let dir = temp_dir.as_ref().expect("temp dir created");
        let path = write_private_key(dir, inline_key)?;
        key_file = Some(path);
    } else if let Some(key_path) = ssh
        .private_key_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        key_file = Some(PathBuf::from(key_path));
    }

    let local_port = {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| DbError::Connection(format!("分配本地 SSH 转发端口失败：{e}")))?;
        listener
            .local_addr()
            .map_err(|e| DbError::Connection(format!("读取本地转发端口失败：{e}")))?
            .port()
    };

    let mut cmd = Command::new("ssh");
    cmd.args([
        "-N",
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        if known_hosts_file.is_some() {
            "StrictHostKeyChecking=yes"
        } else {
            "StrictHostKeyChecking=accept-new"
        },
        "-o",
        "ConnectTimeout=5",
    ]);
    if let Some(kh) = known_hosts_file.as_ref() {
        cmd.arg("-o");
        cmd.arg(format!("UserKnownHostsFile={}", kh.display()));
    }
    cmd.args([
        "-p",
        &ssh_port.to_string(),
        "-L",
        &format!("127.0.0.1:{local_port}:{remote_host}:{remote_port}"),
    ]);
    if let Some(key_path) = key_file.as_ref() {
        cmd.arg("-i");
        cmd.arg(key_path);
    }
    cmd.arg(format!("{ssh_user}@{ssh_host}"));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if let Some(dir) = temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        DbError::Connection(format!(
            "启动本地 OpenSSH 隧道失败（请确认系统已安装 ssh 客户端）：{e}"
        ))
    })?;

    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let mut err_detail = String::new();
            if let Some(mut se) = child.stderr.take() {
                let _ = std::io::Read::read_to_string(&mut se, &mut err_detail);
            }
            if let Some(dir) = temp_dir.take() {
                let _ = std::fs::remove_dir_all(dir);
            }
            let detail = err_detail.trim();
            let hint = if detail.is_empty() {
                format!("SSH 进程提前退出 ({status})；请优先使用免密私钥或 ssh-agent 认证")
            } else {
                format!("SSH 隧道建立失败：{detail}")
            };
            return Err(DbError::Connection(hint));
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", local_port))
            .await
            .is_ok()
        {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(dir) = temp_dir.take() {
                let _ = std::fs::remove_dir_all(dir);
            }
            return Err(DbError::Connection(format!(
                "等待 SSH 隧道 127.0.0.1:{local_port} -> {remote_host}:{remote_port} 超时（请确认跳板机可达且已完成私钥/ssh-agent 认证）"
            )));
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    let mut effective_profile = profile.clone();
    effective_profile.host = Some("127.0.0.1".into());
    effective_profile.port = Some(local_port);
    effective_profile.ssh = None;

    Ok(SshTunnelSession {
        effective_profile,
        child: Some(child),
        temp_dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_sha256_and_md5_fingerprints() {
        let out = "host.example SSH-ED25519 SHA256:AbCdEf12345\n256 MD5:aa:bb:cc:dd host.example (ED25519)\n";
        assert!(fingerprint_matches_output(out, "SHA256:AbCdEf12345"));
        assert!(fingerprint_matches_output(out, "sha256:AbCdEf12345"));
        assert!(fingerprint_matches_output(out, "MD5:AA:BB:CC:DD"));
        assert!(!fingerprint_matches_output(out, "SHA256:WrongValue"));
    }

    #[test]
    fn rejects_invalid_fingerprint_format() {
        let dir = temp_session_dir();
        let err = prepare_host_key_pin("127.0.0.1", 22, "not-a-fingerprint", &dir)
            .expect_err("invalid fingerprint must fail");
        assert!(err.to_string().contains("SHA256") || err.to_string().contains("MD5"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn writes_inline_private_key_and_rejects_invalid_text() {
        let dir = temp_session_dir();
        let path = write_private_key(&dir, "-----BEGIN OPENSSH PRIVATE KEY-----\nfake\n-----END OPENSSH PRIVATE KEY-----")
            .expect("write key");
        let content = std::fs::read_to_string(&path).expect("read key");
        assert!(content.contains("BEGIN OPENSSH PRIVATE KEY"));
        assert!(write_private_key(&dir, "plain text").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
