//! Direct native Dameng DM8 (`dmdpi.dll`) Tauri commands for the Web/Tauri edition.
//!
//! Bypasses the Node.js sidecar so DM8 connections reuse `crates/db-core/src/dm8.rs`
//! directly inside the Rust Tauri host (matching the pattern used by `gis_commands.rs`).

use serde::{Deserialize, Serialize};
use storage_core::{ConnectionProfile, DatabaseEngine};

/// Conservative preview cap for the WebView renderer (per dual-edition guidelines).
const WEB_DM8_PREVIEW_MAX_ROWS: usize = 1_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dm8ProfileInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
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
    pub service_name: Option<String>,
}

impl Dm8ProfileInput {
    fn into_profile(self) -> ConnectionProfile {
        let mut p = ConnectionProfile::new_sqlite(
            self.name.unwrap_or_else(|| "达梦 DM8".into()),
            String::new(),
        );
        if let Some(id) = self.id.filter(|s| !s.trim().is_empty()) {
            p.id = id;
        }
        p.engine = DatabaseEngine::Dm8;
        p.path = None;
        p.host = Some(self.host.unwrap_or_else(|| "127.0.0.1".into()));
        p.port = Some(self.port.unwrap_or(5236));
        p.database = Some(self.database.unwrap_or_else(|| "DAMENG".into()));
        p.user = Some(self.user.unwrap_or_else(|| "SYSDBA".into()));
        p.password = Some(self.password.unwrap_or_default());
        p.service_name = self.service_name.or_else(|| Some("DMSERVER".into()));
        p
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dm8ClientStatus {
    pub available: bool,
    pub library_path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dm8TestResult {
    pub database: String,
    pub server_version: String,
}

#[tauri::command]
pub fn dm8_probe_client() -> Dm8ClientStatus {
    let status = db_core::dm8::probe_client_library();
    Dm8ClientStatus {
        available: status.available,
        library_path: status.library_path.map(|p| p.display().to_string()),
        message: status.message,
    }
}

#[tauri::command]
pub async fn dm8_test_connection(profile: Dm8ProfileInput) -> Result<Dm8TestResult, String> {
    let p = profile.into_profile();
    let database = p.database.clone().unwrap_or_else(|| "DAMENG".into());
    let server_version = db_core::dm8::dm8_version(&p).await.map_err(|e| e.to_string())?;
    Ok(Dm8TestResult {
        database,
        server_version,
    })
}

#[tauri::command]
pub async fn dm8_list_schemas(profile: Dm8ProfileInput) -> Result<Vec<String>, String> {
    let p = profile.into_profile();
    db_core::dm8::list_schemas(&p).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn dm8_list_tables(
    profile: Dm8ProfileInput,
    schema: String,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    let p = profile.into_profile();
    let tables = db_core::dm8::list_tables(&p, &schema, limit.unwrap_or(500))
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(tables).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn dm8_list_columns(
    profile: Dm8ProfileInput,
    schema: String,
    table: String,
) -> Result<serde_json::Value, String> {
    let p = profile.into_profile();
    let cols = db_core::dm8::list_columns(&p, &schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(cols).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn dm8_query(profile: Dm8ProfileInput, sql: String) -> Result<serde_json::Value, String> {
    let p = profile.into_profile();
    let mut res = db_core::dm8::execute_query_full(&p, &sql)
        .await
        .map_err(|e| e.to_string())?;
    if res.rows.len() > WEB_DM8_PREVIEW_MAX_ROWS {
        let omitted_rows = res.rows.len() - WEB_DM8_PREVIEW_MAX_ROWS;
        res.rows.truncate(WEB_DM8_PREVIEW_MAX_ROWS);
        res.preview = Some(db_core::QueryPreviewMeta {
            has_more: true,
            omitted_rows,
            omitted_cells: 0,
            total_bytes: 0,
        });
    }
    serde_json::to_value(res).map_err(|e| e.to_string())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dm8HostRequest {
    op: String,
    profile: Dm8ProfileInput,
    #[serde(default)]
    schema: Option<String>,
    #[serde(default)]
    table: Option<String>,
    #[serde(default)]
    sql: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// Dispatch a `hostRequest` (`kind: "dm8"`) coming from the Node.js sidecar so
/// decrypted credentials never leave the backend IPC pipe.
pub async fn handle_host_request(data: &str) -> Result<String, String> {
    let req: Dm8HostRequest =
        serde_json::from_str(data).map_err(|e| format!("Invalid DM8 hostRequest payload: {e}"))?;
    let value = match req.op.as_str() {
        "probe" => serde_json::to_value(dm8_probe_client()).map_err(|e| e.to_string())?,
        "test" => serde_json::to_value(dm8_test_connection(req.profile).await?)
            .map_err(|e| e.to_string())?,
        "databases" => {
            let db = req.profile.database.clone().unwrap_or_else(|| "DAMENG".into());
            serde_json::to_value(vec![db]).map_err(|e| e.to_string())?
        }
        "schemas" => {
            serde_json::to_value(dm8_list_schemas(req.profile).await?).map_err(|e| e.to_string())?
        }
        "tables" => {
            dm8_list_tables(
                req.profile,
                req.schema.unwrap_or_default(),
                req.limit,
            )
            .await?
        }
        "columns" => {
            dm8_list_columns(
                req.profile,
                req.schema.unwrap_or_default(),
                req.table.unwrap_or_default(),
            )
            .await?
        }
        "query" => {
            dm8_query(req.profile, req.sql.unwrap_or_default()).await?
        }
        other => return Err(format!("Unknown DM8 hostRequest op: {other}")),
    };
    serde_json::to_string(&value).map_err(|e| e.to_string())
}
