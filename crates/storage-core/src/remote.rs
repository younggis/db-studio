//! Remote SSH / SFTP / FTP(S) host profiles, quick command snippets, and persistence.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ConnectionProfile, EnvironmentTag, LocalStore, Result};

pub const AUDIT_CATEGORY_REMOTE: &str = "remote";
pub const AUDIT_SSH_CONNECT: &str = "remote_ssh_connect";
pub const AUDIT_SSH_DISCONNECT: &str = "remote_ssh_disconnect";
pub const AUDIT_FS_UPLOAD: &str = "remote_fs_upload";
pub const AUDIT_FS_DOWNLOAD: &str = "remote_fs_download";
pub const AUDIT_FS_DELETE: &str = "remote_fs_delete";
pub const AUDIT_FS_RENAME: &str = "remote_fs_rename";
pub const AUDIT_FS_MKDIR: &str = "remote_fs_mkdir";
pub const AUDIT_FS_WRITE_TEXT: &str = "remote_fs_write_text";
pub const AUDIT_FS_CHMOD: &str = "remote_fs_chmod";

const REMOTE_HOSTS_FILE: &str = "remote_hosts.json";
const REMOTE_SNIPPETS_FILE: &str = "remote_snippets.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteProtocol {
    #[default]
    Ssh,
    Sftp,
    Ftp,
    FtpsExplicit,
    FtpsImplicit,
}

impl RemoteProtocol {
    pub const ALL: &'static [Self] = &[
        Self::Ssh,
        Self::Sftp,
        Self::Ftp,
        Self::FtpsExplicit,
        Self::FtpsImplicit,
    ];

    pub fn default_port(self) -> u16 {
        match self {
            Self::Ssh | Self::Sftp => 22,
            Self::Ftp | Self::FtpsExplicit => 21,
            Self::FtpsImplicit => 990,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
            Self::Ftp => "FTP",
            Self::FtpsExplicit => "FTPS (Explicit)",
            Self::FtpsImplicit => "FTPS (Implicit)",
        }
    }

    pub fn supports_terminal(self) -> bool {
        matches!(self, Self::Ssh)
    }

    pub fn is_ssh_based(self) -> bool {
        matches!(self, Self::Ssh | Self::Sftp)
    }

    pub fn is_ftp_based(self) -> bool {
        matches!(self, Self::Ftp | Self::FtpsExplicit | Self::FtpsImplicit)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuthMode {
    #[default]
    Password,
    PrivateKey,
    Anonymous,
}

fn default_true() -> bool {
    true
}

fn default_keepalive_secs() -> u16 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostProfile {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub protocol: RemoteProtocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: RemoteAuthMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_remote_dir: Option<String>,
    #[serde(default = "default_true")]
    pub ftp_passive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ftp_encoding: Option<String>,
    #[serde(default = "default_keepalive_secs")]
    pub keepalive_secs: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentTag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_host_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_db_connection_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl RemoteHostProfile {
    pub fn new_default(protocol: RemoteProtocol) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            name: format!("{} 主机", protocol.display_name()),
            group: None,
            protocol,
            host: String::new(),
            port: protocol.default_port(),
            username: if protocol.is_ftp_based() {
                "anonymous".into()
            } else {
                "root".into()
            },
            auth_mode: if protocol.is_ftp_based() {
                RemoteAuthMode::Password
            } else {
                RemoteAuthMode::Password
            },
            password: None,
            private_key_path: None,
            private_key_pem: None,
            passphrase: None,
            initial_remote_dir: None,
            ftp_passive: true,
            ftp_encoding: None,
            keepalive_secs: default_keepalive_secs(),
            environment: None,
            known_host_fingerprint: None,
            linked_db_connection_id: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn endpoint_label(&self) -> String {
        if self.username.is_empty() {
            format!("{}:{}", self.host, self.port)
        } else {
            format!("{}@{}:{}", self.username, self.host, self.port)
        }
    }

    /// Returns a copy with all secret fields stripped for safe export / logging.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.password = None;
        copy.private_key_pem = None;
        copy.passphrase = None;
        copy
    }

    /// Derive a remote SSH host profile from a database connection that has SSH tunnel enabled.
    pub fn from_db_ssh_tunnel(conn: &ConnectionProfile) -> Option<Self> {
        let ssh = conn.ssh.as_ref()?;
        if !ssh.enabled || ssh.host.trim().is_empty() {
            return None;
        }
        let has_key = ssh
            .private_key
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || ssh
                .private_key_path
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        let now = Utc::now();
        Some(Self {
            id: format!("db-ssh-{}", conn.id),
            name: format!("{} (SSH)", conn.name),
            group: Some("数据库隧道".into()),
            protocol: RemoteProtocol::Ssh,
            host: ssh.host.trim().to_string(),
            port: if ssh.port == 0 { 22 } else { ssh.port },
            username: ssh.username.trim().to_string(),
            auth_mode: if has_key {
                RemoteAuthMode::PrivateKey
            } else {
                RemoteAuthMode::Password
            },
            password: ssh.password.clone(),
            private_key_path: ssh.private_key_path.clone(),
            private_key_pem: ssh.private_key.clone(),
            passphrase: ssh.passphrase.clone(),
            initial_remote_dir: None,
            ftp_passive: true,
            ftp_encoding: None,
            keepalive_secs: default_keepalive_secs(),
            environment: None,
            known_host_fingerprint: ssh.host_fingerprint.clone(),
            linked_db_connection_id: Some(conn.id.clone()),
            created_at: now,
            updated_at: now,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSnippet {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default = "default_true")]
    pub append_newline: bool,
}

impl RemoteSnippet {
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                id: "builtin-sysinfo".into(),
                name: "系统信息 (uname / uptime)".into(),
                command: "uname -a && uptime".into(),
                group: Some("基础排查".into()),
                append_newline: true,
            },
            Self {
                id: "builtin-disk".into(),
                name: "磁盘空间 (df -h)".into(),
                command: "df -h".into(),
                group: Some("基础排查".into()),
                append_newline: true,
            },
            Self {
                id: "builtin-mem".into(),
                name: "内存占用 (free -h)".into(),
                command: "free -h".into(),
                group: Some("基础排查".into()),
                append_newline: true,
            },
            Self {
                id: "builtin-ports".into(),
                name: "监听端口 (ss -tlnp)".into(),
                command: "ss -tlnp".into(),
                group: Some("网络排查".into()),
                append_newline: true,
            },
            Self {
                id: "builtin-pg-log".into(),
                name: "查看 PostgreSQL 状态".into(),
                command: "systemctl status postgresql --no-pager".into(),
                group: Some("数据库".into()),
                append_newline: true,
            },
        ]
    }
}

impl LocalStore {
    pub fn load_remote_hosts(&self) -> Result<Vec<RemoteHostProfile>> {
        self.read_json(REMOTE_HOSTS_FILE)
    }

    pub fn save_remote_hosts(&self, hosts: &[RemoteHostProfile]) -> Result<()> {
        self.write_json(REMOTE_HOSTS_FILE, &hosts)
    }

    pub fn upsert_remote_host(&self, mut host: RemoteHostProfile) -> Result<RemoteHostProfile> {
        let mut hosts = self.load_remote_hosts()?;
        let now = Utc::now();
        if host.id.trim().is_empty() {
            host.id = Uuid::new_v4().to_string();
            host.created_at = now;
        }
        if host.port == 0 {
            host.port = host.protocol.default_port();
        }
        host.updated_at = now;
        if let Some(existing) = hosts.iter_mut().find(|h| h.id == host.id) {
            // Preserve stored secrets if edit form left them empty.
            if host.password.as_deref().is_none_or(|s| s.is_empty()) {
                host.password = existing.password.clone();
            }
            if host.private_key_pem.as_deref().is_none_or(|s| s.is_empty()) {
                host.private_key_pem = existing.private_key_pem.clone();
            }
            if host.passphrase.as_deref().is_none_or(|s| s.is_empty()) {
                host.passphrase = existing.passphrase.clone();
            }
            if host.known_host_fingerprint.is_none() {
                host.known_host_fingerprint = existing.known_host_fingerprint.clone();
            }
            host.created_at = existing.created_at;
            *existing = host.clone();
        } else {
            hosts.push(host.clone());
        }
        self.save_remote_hosts(&hosts)?;
        Ok(host)
    }

    pub fn delete_remote_host(&self, id: &str) -> Result<bool> {
        let mut hosts = self.load_remote_hosts()?;
        let before = hosts.len();
        hosts.retain(|h| h.id != id);
        if hosts.len() != before {
            self.save_remote_hosts(&hosts)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn update_remote_host_fingerprint(&self, id: &str, fingerprint: String) -> Result<()> {
        let mut hosts = self.load_remote_hosts()?;
        if let Some(existing) = hosts.iter_mut().find(|h| h.id == id) {
            existing.known_host_fingerprint = Some(fingerprint);
            existing.updated_at = Utc::now();
            self.save_remote_hosts(&hosts)?;
        }
        Ok(())
    }

    pub fn export_remote_hosts_redacted(&self) -> Result<Vec<RemoteHostProfile>> {
        Ok(self
            .load_remote_hosts()?
            .into_iter()
            .map(|h| h.redacted())
            .collect())
    }

    pub fn load_remote_snippets(&self) -> Result<Vec<RemoteSnippet>> {
        let items: Vec<RemoteSnippet> = self.read_json(REMOTE_SNIPPETS_FILE)?;
        if items.is_empty() {
            Ok(RemoteSnippet::defaults())
        } else {
            Ok(items)
        }
    }

    pub fn save_remote_snippets(&self, snippets: &[RemoteSnippet]) -> Result<()> {
        self.write_json(REMOTE_SNIPPETS_FILE, &snippets)
    }

    pub fn upsert_remote_snippet(&self, mut snippet: RemoteSnippet) -> Result<RemoteSnippet> {
        let mut items = self.load_remote_snippets()?;
        if snippet.id.trim().is_empty() {
            snippet.id = Uuid::new_v4().to_string();
        }
        if let Some(existing) = items.iter_mut().find(|s| s.id == snippet.id) {
            *existing = snippet.clone();
        } else {
            items.push(snippet.clone());
        }
        self.save_remote_snippets(&items)?;
        Ok(snippet)
    }

    pub fn delete_remote_snippet(&self, id: &str) -> Result<bool> {
        let mut items = self.load_remote_snippets()?;
        let before = items.len();
        items.retain(|s| s.id != id);
        if items.len() != before {
            self.save_remote_snippets(&items)?;
            return Ok(true);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseEngine, SshTunnelConfig};

    #[test]
    fn remote_host_crud_redaction_and_secret_preservation() {
        let dir = std::env::temp_dir().join(format!("dbstudio-remote-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();

        let mut host = RemoteHostProfile::new_default(RemoteProtocol::Ssh);
        host.name = "Prod DB Host".into();
        host.host = "10.0.0.12".into();
        host.username = "ops".into();
        host.password = Some("s3cr3t!".into());
        host.environment = Some(EnvironmentTag::Prod);
        let saved = store.upsert_remote_host(host).unwrap();

        // Update name with empty password: old password must be preserved.
        let mut edited = saved.clone();
        edited.name = "Prod DB Host (Renamed)".into();
        edited.password = None;
        let updated = store.upsert_remote_host(edited).unwrap();
        assert_eq!(updated.name, "Prod DB Host (Renamed)");
        assert_eq!(updated.password.as_deref(), Some("s3cr3t!"));

        // Fingerprint update
        store
            .update_remote_host_fingerprint(&saved.id, "SHA256:abc123".into())
            .unwrap();
        let reloaded = store.load_remote_hosts().unwrap();
        assert_eq!(reloaded[0].known_host_fingerprint.as_deref(), Some("SHA256:abc123"));

        // Redacted export strips secrets
        let exported = store.export_remote_hosts_redacted().unwrap();
        assert!(exported[0].password.is_none());
        assert!(exported[0].private_key_pem.is_none());
        assert!(exported[0].passphrase.is_none());

        assert!(store.delete_remote_host(&saved.id).unwrap());
        assert!(store.load_remote_hosts().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn derives_remote_host_from_db_ssh_tunnel() {
        let mut conn = ConnectionProfile::new_sqlite("PG Prod", "");
        conn.engine = DatabaseEngine::Postgres;
        conn.path = None;
        conn.ssh = Some(SshTunnelConfig {
            enabled: true,
            host: "bastion.internal".into(),
            port: 2222,
            username: "deploy".into(),
            password: None,
            private_key_path: Some("/home/deploy/.ssh/id_ed25519".into()),
            private_key: None,
            host_fingerprint: Some("SHA256:xyz".into()),
            passphrase: Some("pw".into()),
        });

        let derived = RemoteHostProfile::from_db_ssh_tunnel(&conn).unwrap();
        assert_eq!(derived.protocol, RemoteProtocol::Ssh);
        assert_eq!(derived.host, "bastion.internal");
        assert_eq!(derived.port, 2222);
        assert_eq!(derived.auth_mode, RemoteAuthMode::PrivateKey);
        assert_eq!(derived.known_host_fingerprint.as_deref(), Some("SHA256:xyz"));
        assert_eq!(derived.linked_db_connection_id.as_deref(), Some(conn.id.as_str()));

        // Disabled tunnel yields None
        conn.ssh.as_mut().unwrap().enabled = false;
        assert!(RemoteHostProfile::from_db_ssh_tunnel(&conn).is_none());
    }

    #[test]
    fn remote_snippets_defaults_and_crud() {
        let dir = std::env::temp_dir().join(format!("dbstudio-snippet-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();
        let defaults = store.load_remote_snippets().unwrap();
        assert!(!defaults.is_empty());

        let custom = store
            .upsert_remote_snippet(RemoteSnippet {
                id: String::new(),
                name: "My Cmd".into(),
                command: "ls -la".into(),
                group: None,
                append_newline: true,
            })
            .unwrap();
        assert!(!custom.id.is_empty());
        assert!(store.delete_remote_snippet(&custom.id).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
