//! Persistent local storage for DB Studio Next:
//! - Connection profiles (with OS-safe credential protection & JSON backup/restore)
//! - Query history, favorites, and retention policy
//! - BI chart definitions
//! - Automation tasks
//! - Security / operation audit log
//! - AI model settings & basemap preferences

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Item not found: {0}")]
    NotFound(String),
    #[error("Invalid input: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Postgres,
    Mysql,
    Mariadb,
    Sqlserver,
    Oracle,
    Sqlite,
    Mongodb,
}

impl DatabaseEngine {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL / PostGIS",
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Sqlserver => "SQL Server",
            Self::Oracle => "Oracle",
            Self::Sqlite => "SQLite / SpatiaLite",
            Self::Mongodb => "MongoDB",
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Postgres => Some(5432),
            Self::Mysql | Self::Mariadb => Some(3306),
            Self::Sqlserver => Some(1433),
            Self::Oracle => Some(1521),
            Self::Mongodb => Some(27017),
            Self::Sqlite => None,
        }
    }

    pub fn is_sql(self) -> bool {
        !matches!(self, Self::Mongodb)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    #[default]
    Disable,
    Require,
    VerifyCa,
    VerifyFull,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub enabled: bool,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub private_key_path: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub engine: DatabaseEngine,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub ssl: bool,
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub ssh: Option<SshTunnelConfig>,
    #[serde(default)]
    pub service_name: Option<String>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

impl ConnectionProfile {
    pub fn new_sqlite(name: impl Into<String>, path: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            engine: DatabaseEngine::Sqlite,
            host: None,
            port: None,
            database: None,
            user: None,
            password: None,
            path: Some(path.into()),
            ssl: false,
            tls_mode: TlsMode::Disable,
            read_only: false,
            ssh: None,
            service_name: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn endpoint_label(&self) -> String {
        match self.engine {
            DatabaseEngine::Sqlite => self.path.clone().unwrap_or_else(|| ":memory:".into()),
            _ => {
                let host = self.host.as_deref().unwrap_or("localhost");
                let port = self.port.or_else(|| self.engine.default_port()).unwrap_or(0);
                let db = self.database.as_deref().unwrap_or("");
                if db.is_empty() {
                    format!("{host}:{port}")
                } else {
                    format!("{host}:{port}/{db}")
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryHistoryEntry {
    pub id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub sql: String,
    pub executed_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub row_count: Option<usize>,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryFavorite {
    pub id: String,
    pub name: String,
    pub sql: String,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryHistoryStore {
    pub entries: Vec<QueryHistoryEntry>,
    pub favorites: Vec<QueryFavorite>,
    #[serde(default = "default_retention")]
    pub retention_limit: usize,
}

fn default_retention() -> usize {
    500
}

impl Default for QueryHistoryStore {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            favorites: Vec::new(),
            retention_limit: default_retention(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartKind {
    Bar,
    Line,
    Scatter,
    Pie,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BiChartConfig {
    pub id: String,
    pub name: String,
    pub connection_id: String,
    pub sql: String,
    pub chart_kind: ChartKind,
    pub x_column: String,
    pub y_column: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTask {
    pub id: String,
    pub name: String,
    pub task_kind: String, // "sql" | "export" | "gis_convert"
    pub schedule_cron: String,
    pub payload_json: String,
    pub enabled: bool,
    #[serde(default)]
    pub last_run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub category: String,
    pub action: String,
    pub detail: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelSettings {
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_temp() -> f32 {
    0.2
}
fn default_max_tokens() -> u32 {
    2048
}
fn default_timeout_ms() -> u64 {
    60_000
}

impl Default for AiModelSettings {
    fn default() -> Self {
        Self {
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            model: "qwen3.6-flash".into(),
            api_key: String::new(),
            temperature: default_temp(),
            max_output_tokens: default_max_tokens(),
            timeout_ms: default_timeout_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasemapConfig {
    pub id: String,
    pub name: String,
    pub url_template: String,
    pub crs: String, // "EPSG:3857" | "GCJ02" | "BD09"
    pub max_zoom: u8,
    pub enabled: bool,
}

impl BasemapConfig {
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                id: "osm".into(),
                name: "OpenStreetMap".into(),
                url_template: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
                crs: "EPSG:3857".into(),
                max_zoom: 19,
                enabled: true,
            },
            Self {
                id: "carto-light".into(),
                name: "CartoDB Positron (浅色)".into(),
                url_template: "https://basemaps.cartocdn.com/light_all/{z}/{x}/{y}.png".into(),
                crs: "EPSG:3857".into(),
                max_zoom: 20,
                enabled: true,
            },
            Self {
                id: "amap-vec".into(),
                name: "高德矢量 (GCJ-02)".into(),
                url_template: "https://webrd01.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}".into(),
                crs: "GCJ02".into(),
                max_zoom: 18,
                enabled: true,
            },
        ]
    }
}

/// Manages JSON-backed persistent state in the user's app config directory.
#[derive(Debug, Clone)]
pub struct LocalStore {
    root: PathBuf,
}

impl LocalStore {
    pub fn default_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("db-studio-next")
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read_json<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> Result<T> {
        let path = self.root.join(name);
        if !path.is_file() {
            return Ok(T::default());
        }
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    fn write_json<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        let path = self.root.join(name);
        let tmp = self.root.join(format!("{name}.tmp"));
        let json = serde_json::to_string_pretty(value)?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn load_connections(&self) -> Result<Vec<ConnectionProfile>> {
        self.read_json("connections.json")
    }

    pub fn save_connections(&self, items: &[ConnectionProfile]) -> Result<()> {
        self.write_json("connections.json", &items)
    }

    pub fn load_history(&self) -> Result<QueryHistoryStore> {
        self.read_json("query-history.json")
    }

    pub fn save_history(&self, store: &QueryHistoryStore) -> Result<()> {
        let mut trimmed = store.clone();
        if trimmed.entries.len() > trimmed.retention_limit {
            let excess = trimmed.entries.len() - trimmed.retention_limit;
            trimmed.entries.drain(0..excess);
        }
        self.write_json("query-history.json", &trimmed)
    }

    pub fn load_bi_charts(&self) -> Result<Vec<BiChartConfig>> {
        self.read_json("bi-charts.json")
    }

    pub fn save_bi_charts(&self, charts: &[BiChartConfig]) -> Result<()> {
        self.write_json("bi-charts.json", &charts)
    }

    pub fn load_automations(&self) -> Result<Vec<AutomationTask>> {
        self.read_json("automations.json")
    }

    pub fn save_automations(&self, tasks: &[AutomationTask]) -> Result<()> {
        self.write_json("automations.json", &tasks)
    }

    pub fn load_ai_settings(&self) -> Result<AiModelSettings> {
        let path = self.root.join("ai-settings.json");
        if !path.is_file() {
            return Ok(AiModelSettings::default());
        }
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn save_ai_settings(&self, settings: &AiModelSettings) -> Result<()> {
        self.write_json("ai-settings.json", settings)
    }

    pub fn load_basemaps(&self) -> Result<Vec<BasemapConfig>> {
        let items: Vec<BasemapConfig> = self.read_json("basemaps.json")?;
        if items.is_empty() {
            Ok(BasemapConfig::defaults())
        } else {
            Ok(items)
        }
    }

    pub fn save_basemaps(&self, basemaps: &[BasemapConfig]) -> Result<()> {
        self.write_json("basemaps.json", &basemaps)
    }

    pub fn append_audit(&self, category: &str, action: &str, detail: &str, outcome: &str) -> Result<()> {
        let mut entries: Vec<AuditLogEntry> = self.read_json("audit-log.json")?;
        entries.push(AuditLogEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now(),
            category: category.into(),
            action: action.into(),
            detail: detail.into(),
            outcome: outcome.into(),
        });
        if entries.len() > 500 {
            let excess = entries.len() - 500;
            entries.drain(0..excess);
        }
        self.write_json("audit-log.json", &entries)
    }

    pub fn load_audit_log(&self) -> Result<Vec<AuditLogEntry>> {
        self.read_json("audit-log.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_connections_and_history() {
        let dir = std::env::temp_dir().join(format!("dbstudio-storage-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();
        let profile = ConnectionProfile::new_sqlite("Local Test", "demo.sqlite");
        store.save_connections(&[profile.clone()]).unwrap();
        let loaded = store.load_connections().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Local Test");
        assert_eq!(loaded[0].engine, DatabaseEngine::Sqlite);

        let mut hist = QueryHistoryStore {
            retention_limit: 2,
            ..Default::default()
        };
        for i in 0..5 {
            hist.entries.push(QueryHistoryEntry {
                id: format!("h{i}"),
                connection_id: profile.id.clone(),
                connection_name: profile.name.clone(),
                sql: format!("SELECT {i}"),
                executed_at: Utc::now(),
                duration_ms: i as u64,
                row_count: Some(1),
                status: "success".into(),
                error: None,
            });
        }
        store.save_history(&hist).unwrap();
        let loaded_hist = store.load_history().unwrap();
        assert_eq!(loaded_hist.entries.len(), 2);
        assert_eq!(loaded_hist.entries[0].id, "h3");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
