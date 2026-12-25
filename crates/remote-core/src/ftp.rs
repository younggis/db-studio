//! FTP / FTPS (Explicit & Implicit) client powered by `suppaftp` with tokio + rustls-ring.

use std::path::Path;
use std::sync::Arc;

use storage_core::remote::{RemoteAuthMode, RemoteHostProfile, RemoteProtocol};
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::Mode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::error::RemoteError;
use crate::fs::{
    join_remote_path, normalize_remote_path, ProgressCallback, RemoteEntry, RemoteFsClient,
    DEFAULT_TRANSFER_CHUNK_SIZE,
};

pub struct FtpClient {
    stream: Arc<Mutex<AsyncRustlsFtpStream>>,
    encoding: Option<String>,
}

impl FtpClient {
    pub async fn connect(profile: &RemoteHostProfile) -> Result<Self, RemoteError> {
        if profile.host.trim().is_empty() {
            return Err(RemoteError::Protocol("主机地址不能为空".into()));
        }
        let addr = format!("{}:{}", profile.host.trim(), profile.port);
        let mut stream = match profile.protocol {
            RemoteProtocol::Ftp => AsyncRustlsFtpStream::connect(&addr)
                .await
                .map_err(|e| RemoteError::Protocol(format!("FTP 连接失败: {e}")))?,
            RemoteProtocol::FtpsExplicit => {
                let plain = AsyncRustlsFtpStream::connect(&addr)
                    .await
                    .map_err(|e| RemoteError::Protocol(format!("FTPS 连接失败: {e}")))?;
                let connector = build_rustls_connector()?;
                plain
                    .into_secure(connector, profile.host.trim())
                    .await
                    .map_err(|e| RemoteError::Protocol(format!("FTPS Explicit 握手失败: {e}")))?
            }
            RemoteProtocol::FtpsImplicit => {
                let connector = build_rustls_connector()?;
                AsyncRustlsFtpStream::connect_secure_implicit(&addr, connector, profile.host.trim())
                    .await
                    .map_err(|e| RemoteError::Protocol(format!("FTPS Implicit 握手失败: {e}")))?
            }
            _ => {
                return Err(RemoteError::Protocol("不支持的 FTP 协议类型".into()));
            }
        };

        let (user, pass) = match profile.auth_mode {
            RemoteAuthMode::Anonymous => ("anonymous", "anonymous@dbstudio.local"),
            _ => (
                profile.username.as_str(),
                profile.password.as_deref().unwrap_or(""),
            ),
        };

        stream
            .login(user, pass)
            .await
            .map_err(|e| RemoteError::AuthFailed(format!("FTP 登录失败: {e}")))?;

        stream
            .transfer_type(suppaftp::types::FileType::Binary)
            .await
            .map_err(|e| RemoteError::Protocol(format!("设置二进制传输模式失败: {e}")))?;

        stream.set_mode(if profile.ftp_passive {
            Mode::Passive
        } else {
            Mode::Active
        });

        Ok(Self {
            stream: Arc::new(Mutex::new(stream)),
            encoding: profile.ftp_encoding.clone(),
        })
    }

    fn map_err(err: impl std::fmt::Display) -> RemoteError {
        let msg = err.to_string();
        let lower = msg.to_lowercase();
        if lower.contains("550") || lower.contains("not found") || lower.contains("no such file") {
            RemoteError::NotFound(msg)
        } else if lower.contains("530") || lower.contains("permission") || lower.contains("denied") {
            RemoteError::PermissionDenied(msg)
        } else {
            RemoteError::Protocol(msg)
        }
    }

    fn decode_bytes(&self, bytes: &[u8]) -> String {
        if let Some(enc_name) = self.encoding.as_deref() {
            let lower = enc_name.trim().to_lowercase();
            if lower == "gbk" || lower == "gb18030" || lower == "gb2312" {
                let (cow, _, _) = encoding_rs::GB18030.decode(bytes);
                return cow.into_owned();
            }
        }
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn build_rustls_connector() -> Result<AsyncRustlsConnector, RemoteError> {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| RemoteError::Protocol(format!("TLS 配置失败: {e}")))?
    .with_root_certificates(root_store)
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    Ok(AsyncRustlsConnector::from(connector))
}

/// Parses a single FTP `MLSD` line (RFC 3659) into a `RemoteEntry`.
pub fn parse_mlsd_line(dir: &str, line: &str) -> Option<RemoteEntry> {
    let (facts_part, raw_name) = line.split_once(' ')?;
    let name = raw_name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let mut is_dir = false;
    let mut size: u64 = 0;
    let mut modified_at: Option<i64> = None;
    let mut permissions: Option<u32> = None;

    for fact in facts_part.split(';') {
        let Some((k, v)) = fact.split_once('=') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "type" => {
                let t = v.trim().to_ascii_lowercase();
                if t == "cdir" || t == "pdir" {
                    return None;
                }
                is_dir = t == "dir";
            }
            "size" => size = v.trim().parse().unwrap_or(0),
            "modify" => {
                if v.len() >= 14 {
                    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&v[..14], "%Y%m%d%H%M%S") {
                        modified_at = Some(dt.and_utc().timestamp());
                    }
                }
            }
            "unix.mode" => {
                permissions = u32::from_str_radix(v.trim(), 8).ok();
            }
            _ => {}
        }
    }

    Some(RemoteEntry {
        path: join_remote_path(dir, name),
        name: name.to_string(),
        is_dir,
        is_symlink: false,
        size,
        modified_at,
        permissions,
    })
}

/// Parses a classic Unix-style FTP `LIST` line into a `RemoteEntry`.
pub fn parse_list_line(dir: &str, line: &str) -> Option<RemoteEntry> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("total ") {
        return None;
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() < 9 {
        // Fallback: treat last token as name if Windows/IIS style (4+ columns: date time <DIR>|size name)
        if parts.len() >= 4 && parts[0].contains('-') {
            let is_dir = parts[2].eq_ignore_ascii_case("<DIR>");
            let size = if is_dir {
                0
            } else {
                parts[2].parse().unwrap_or(0)
            };
            let name = parts[3..].join(" ");
            if name == "." || name == ".." {
                return None;
            }
            return Some(RemoteEntry {
                path: join_remote_path(dir, &name),
                name,
                is_dir,
                is_symlink: false,
                size,
                modified_at: None,
                permissions: None,
            });
        }
        return None;
    }
    let perm_str = parts[0];
    let is_dir = perm_str.starts_with('d');
    let is_symlink = perm_str.starts_with('l');
    let size = parts[4].parse().unwrap_or(0);
    let mut name = parts[8..].join(" ");
    if is_symlink {
        if let Some((left, _)) = name.split_once(" -> ") {
            name = left.to_string();
        }
    }
    if name == "." || name == ".." {
        return None;
    }
    let permissions = parse_unix_perm_bits(perm_str);
    Some(RemoteEntry {
        path: join_remote_path(dir, &name),
        name,
        is_dir,
        is_symlink,
        size,
        modified_at: None,
        permissions,
    })
}

fn parse_unix_perm_bits(perm: &str) -> Option<u32> {
    let chars: Vec<char> = perm.chars().collect();
    if chars.len() < 10 {
        return None;
    }
    let mut mode: u32 = 0;
    for (i, bit) in [
        (1, 0o400),
        (2, 0o200),
        (3, 0o100),
        (4, 0o040),
        (5, 0o020),
        (6, 0o010),
        (7, 0o004),
        (8, 0o002),
        (9, 0o001),
    ] {
        if chars[i] != '-' {
            mode |= bit;
        }
    }
    Some(mode)
}

#[async_trait::async_trait]
impl RemoteFsClient for FtpClient {
    async fn pwd(&self) -> Result<String, RemoteError> {
        let mut ftp = self.stream.lock().await;
        let path = ftp.pwd().await.map_err(Self::map_err)?;
        Ok(normalize_remote_path(&path))
    }

    async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>, RemoteError> {
        let norm = normalize_remote_path(path);
        let mut ftp = self.stream.lock().await;
        let mut entries = Vec::new();

        // Try MLSD first (machine-readable), fallback to LIST.
        let lines = match ftp.mlsd(Some(&norm)).await {
            Ok(list) => {
                for line in list {
                    let decoded = self.decode_bytes(line.as_bytes());
                    if let Some(entry) = parse_mlsd_line(&norm, &decoded) {
                        entries.push(entry);
                    }
                }
                true
            }
            Err(_) => false,
        };

        if !lines {
            let list = ftp.list(Some(&norm)).await.map_err(Self::map_err)?;
            for line in list {
                let decoded = self.decode_bytes(line.as_bytes());
                if let Some(entry) = parse_list_line(&norm, &decoded) {
                    entries.push(entry);
                }
            }
        }

        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    async fn mkdir(&self, path: &str) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let mut ftp = self.stream.lock().await;
        ftp.mkdir(&norm).await.map_err(Self::map_err)
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), RemoteError> {
        let f = normalize_remote_path(from);
        let t = normalize_remote_path(to);
        let mut ftp = self.stream.lock().await;
        ftp.rename(&f, &t).await.map_err(Self::map_err)
    }

    async fn remove_file(&self, path: &str) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let mut ftp = self.stream.lock().await;
        ftp.rm(&norm).await.map_err(Self::map_err)
    }

    async fn remove_dir_recursive(&self, path: &str) -> Result<(), RemoteError> {
        let root = normalize_remote_path(path);
        let mut stack = vec![(root, false)];
        while let Some((current, ready)) = stack.pop() {
            if ready {
                let mut ftp = self.stream.lock().await;
                ftp.rmdir(&current).await.map_err(Self::map_err)?;
                continue;
            }
            let children = self.list_dir(&current).await?;
            stack.push((current, true));
            for child in children {
                if child.is_dir {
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
        let cmd = format!("CHMOD {:o} {}", mode & 0o777, norm);
        let mut ftp = self.stream.lock().await;
        ftp.site(cmd)
            .await
            .map(|_| ())
            .map_err(|e| RemoteError::Protocol(format!("当前 FTP 服务器不支持 SITE CHMOD: {e}")))
    }

    async fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, RemoteError> {
        let norm = normalize_remote_path(path);
        let mut ftp = self.stream.lock().await;
        if let Ok(size) = ftp.size(&norm).await {
            if (size as u64) > max_bytes {
                return Err(RemoteError::FileTooLarge {
                    size: size as u64,
                    limit: max_bytes,
                });
            }
        }
        let mut stream = ftp.retr_as_stream(&norm).await.map_err(Self::map_err)?;
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await?;
        let _ = stream.finish().await;
        if (bytes.len() as u64) > max_bytes {
            return Err(RemoteError::FileTooLarge {
                size: bytes.len() as u64,
                limit: max_bytes,
            });
        }
        Ok(self.decode_bytes(&bytes))
    }

    async fn write_text(&self, path: &str, content: &str) -> Result<(), RemoteError> {
        let norm = normalize_remote_path(path);
        let mut ftp = self.stream.lock().await;
        let mut cursor = std::io::Cursor::new(content.as_bytes());
        ftp.put_file(&norm, &mut cursor).await.map_err(Self::map_err)?;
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
        let mut ftp = self.stream.lock().await;
        let mut stream = ftp.put_with_stream(&norm).await.map_err(Self::map_err)?;
        let mut buf = vec![0u8; DEFAULT_TRANSFER_CHUNK_SIZE];
        let mut done: u64 = 0;

        loop {
            if cancel.is_cancelled() {
                drop(stream);
                let _ = ftp.rm(&norm).await;
                return Err(RemoteError::Cancelled);
            }
            let n = local.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            stream.write_all(&buf[..n]).await?;
            done += n as u64;
            on_progress(done, total);
        }
        stream.flush().await?;
        stream.finish().await.map_err(Self::map_err)?;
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
        let mut ftp = self.stream.lock().await;
        let total = ftp.size(&norm).await.unwrap_or(0) as u64;
        let mut stream = ftp.retr_as_stream(&norm).await.map_err(Self::map_err)?;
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
            let n = stream.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            local.write_all(&buf[..n]).await?;
            done += n as u64;
            on_progress(done, total);
        }
        local.flush().await?;
        stream.finish().await.map_err(Self::map_err)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mlsd_and_list_lines() {
        let mlsd = "type=file;size=2048;modify=20261201083000;unix.mode=0644; app.conf";
        let e = parse_mlsd_line("/etc", mlsd).unwrap();
        assert_eq!(e.name, "app.conf");
        assert_eq!(e.path, "/etc/app.conf");
        assert!(!e.is_dir);
        assert_eq!(e.size, 2048);
        assert_eq!(e.permissions, Some(0o644));
        assert!(e.modified_at.is_some());

        let unix_dir = "drwxr-xr-x 2 root root 4096 Dec 25 10:00 日志目录";
        let d = parse_list_line("/", unix_dir).unwrap();
        assert_eq!(d.name, "日志目录");
        assert!(d.is_dir);
        assert_eq!(d.permissions, Some(0o755));

        let iis_file = "12-25-26  10:00AM       1024 report.csv";
        let f = parse_list_line("/data", iis_file).unwrap();
        assert_eq!(f.name, "report.csv");
        assert!(!f.is_dir);
        assert_eq!(f.size, 1024);
    }

    #[test]
    fn decodes_gbk_filenames() {
        let (encoded, _, _) = encoding_rs::GB18030.encode("数据备份");
        let (decoded, _, _) = encoding_rs::GB18030.decode(&encoded);
        assert_eq!(decoded, "数据备份");
    }
}
