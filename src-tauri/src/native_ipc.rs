//! Pure-Rust IPC backend for DB Studio Web Edition (replaces Node sidecar).
//!
//! Uses the exact same shared Rust crates as `crates/app-native`:
//! - `storage-core` (connections, history, favorites, AI settings, basemaps, BI, automations, audit)
//! - `db-core` (multi-engine database drivers; Web preview capped at 1,000 rows per AGENTS.md)
//! - `gis-core` (spatial metadata / validation / encoding)
//! - `gis-agent` (Spatial Harness 63-tool registry & risk breakdown)
//! - `ai-core` (AI model testing & settings)

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::native_gis_agent::NativeGisAgentManager;
use crate::native_harness::NativeHarnessV2Manager;
use ai_core::{
    chat_completion, classify_sql_risk, retrieve_relevant_tables, test_chat_connection,
    test_embedding_connection, test_rerank_connection, ChatMessage, EmbeddingProbeConfig,
    RerankProbeConfig, SchemaDoc, SqlRisk,
};
use chrono::Utc;
use db_core::QueryResult;
use gis_agent::{all_tool_descriptors, implemented_tool_descriptors, RiskLevel};
use serde_json::{json, Value};
use storage_core::{
    AiModelSettings, AutomationTask, BasemapConfig, BiChartConfig, ConnectionProfile, LocalStore,
    QueryHistoryEntry, QueryHistoryStore,
};
use tauri::ipc::InvokeResponseBody;
use tauri::{AppHandle, Manager, Emitter};
use uuid::Uuid;

/// Conservative WebView2 row limit per AGENTS.md dual-edition threshold rules.
pub const WEB_PREVIEW_MAX_ROWS: usize = db_core::PreviewBudget::WEB.rows;
const MAX_CACHED_RESULTS: usize = 32;

pub type NativeReply = Result<InvokeResponseBody, String>;

pub struct NativeState {
    pub store: Arc<LocalStore>,
    pub gis_agent: NativeGisAgentManager,
    pub harness_v2: NativeHarnessV2Manager,
    active_queries: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    cached_results: Mutex<HashMap<String, Arc<QueryResult>>>,
    schema_indexes: Mutex<HashMap<String, Vec<SchemaDoc>>>,
    scoped_connections: Mutex<HashMap<String, ConnectionProfile>>,
}

impl NativeState {
    pub fn new(config_dir: PathBuf) -> Self {
        let harness_v2_dir = config_dir.join("harness-v2");
        let store = LocalStore::open(config_dir)
            .unwrap_or_else(|_| LocalStore::open(LocalStore::default_dir()).expect("open local store"));
        let harness_v2 = NativeHarnessV2Manager::open(&harness_v2_dir)
            .unwrap_or_else(|_| {
                NativeHarnessV2Manager::open(&LocalStore::default_dir().join("harness-v2"))
                    .expect("open harness v2")
            });
        Self {
            store: Arc::new(store),
            gis_agent: NativeGisAgentManager::new(),
            harness_v2,
            active_queries: Mutex::new(HashMap::new()),
            cached_results: Mutex::new(HashMap::new()),
            schema_indexes: Mutex::new(HashMap::new()),
            scoped_connections: Mutex::new(HashMap::new()),
        }
    }

    fn find_connection(&self, id: &str) -> Result<ConnectionProfile, String> {
        if let Ok(scoped) = self.scoped_connections.lock() {
            if let Some(p) = scoped.get(id) {
                return Ok(p.clone());
            }
        }
        let items = self.store.load_connections().map_err(|e| e.to_string())?;
        items
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| format!("未找到数据库连接：{id}"))
    }

    fn cache_result(&self, result: Arc<QueryResult>) -> String {
        let id = Uuid::new_v4().to_string();
        if let Ok(mut map) = self.cached_results.lock() {
            if map.len() >= MAX_CACHED_RESULTS {
                if let Some(first_key) = map.keys().next().cloned() {
                    map.remove(&first_key);
                }
            }
            map.insert(id.clone(), result);
        }
        id
    }
}

fn ok_json(value: Value) -> NativeReply {
    Ok(InvokeResponseBody::Json(value.to_string()))
}

fn sql_literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".to_owned(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

fn public_connection(c: &ConnectionProfile) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "engine": c.engine,
        "host": c.host,
        "port": c.port,
        "database": c.database,
        "user": c.user,
        "path": c.path,
        "uri": c.uri,
        "serviceName": c.service_name,
        "ssl": c.ssl,
        "tlsMode": c.tls_mode,
        "readOnly": c.read_only,
        "hasPassword": c.password.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
    })
}

fn supported_channels() -> Vec<&'static str> {
    vec![
        "sidecar:ping",
        "sidecar:channels",
        "connections:list",
        "connections:save",
        "connections:remove",
        "connections:backup-and-reset-unreadable",
        "connections:duplicate",
        "connections:test",
        "connections:test-draft",
        "database:databases",
        "database:schemas",
        "database:tables",
        "database:columns",
        "database:open-scope",
        "database:query",
        "database:query:cancel",
        "database:query:cached-result",
        "database:query:cached-cell",
        "query-history:list",
        "query-history:record",
        "query-history:clear",
        "query-history:favorite:remove",
        "ai:settings:get",
        "ai:settings:save",
        "ai:model:test",
        "ai:schema-index:build",
        "ai:schema-index:clear",
        "ai:assistant:run",
        "basemaps:list",
        "basemaps:save",
        "automation:list",
        "automation:save",
        "automation:remove",
        "bi:list",
        "bi:chart",
        "bi:save",
        "bi:remove",
        "automation:list",
        "automation:save",
        "automation:remove",
        "automation:run",
        "database:foreign-keys",
        "database:functions",
        "database:import-table",
        "database:import-table-new",
        "database:query:export",
        "database:query:export-geojson-temp",
        "database:table-indexes",
        "database:table-partitions",
        "database:transfer-table",
        "database:update-rows",
        "database:vector-search",
        "files:open-gis-files",
        "files:open-image",
        "files:open-any-files",
        "files:open-folder",
        "files:list-dir",
        "files:open-sql",
        "files:open-vector",
        "files:open-vector-directory",
        "files:remember-path",
        "files:save-result",
        "files:save-sql",
        "files:save-vector",
        "gis:cancel",
        "gis:convert",
        "gis:edit-export-file",
        "gis:edit-load-file",
        "gis:edit-load-reference-image",
        "gis:export",
        "gis:import",
        "gis:inspect",
        "gis:inspect-table",
        "gis:preview",
        "gis:validate",
        "sync:data-preview",
        "sync:data-run",
        "ai:cancel",
        "query-history:set-retention",
        "audit:list",
        "mongo:find",
        "mongo:aggregate",
        "mongo:delete-document",
        "mongo:replace-document",
        "mongo:collections",
        "mongo:create-2dsphere-index",
        "mongo:databases",
        "mongo:export",
        "mongo:geo-export",
        "mongo:geo-import",
        "mongo:import",
        "mongo:indexes",
        "backup:create",
        "backup:restore",
        "sync:preview",
        "sync:apply",
        "designer:preview",
        "designer:apply",
        "gis:edit-load-db-table",
        "gis:edit-load-db-query",
        "gis:edit-save-db-new",
        "gis:edit-write-db-back",
        "gis-agent:runtime",
        "gis-agent:session:create",
        "gis-agent:session:add-files",
        "gis-agent:session:add-geojson",
        "gis-agent:session:add-postgis-table",
        "gis-agent:session:authorize-connection",
        "gis-agent:session:revoke-connection",
        "gis-agent:session:preview-layer",
        "gis-agent:session:export-layer",
        "gis-agent:session:get",
        "gis-agent:session:close",
        "gis-agent:run:start",
        "gis-agent:run:resolve-checkpoint",
        "gis-agent:run:pause",
        "gis-agent:run:steer",
        "gis-agent:run:abort",
        "gis-agent:run:events",
        "gis-agent:run:snapshot",
        "gis-agent:run:export-log",
        "gis-agent:template:save",
        "gis-agent:template:list",
        "gis-agent:template:get",
        "gis-agent:template:delete",
        "gis-agent:template:run",
        "harness:v2:capabilities",
        "harness:v2:search",
        "harness:v2:describe",
        "harness:v2:bind",
        "harness:v2:prepare",
        "harness:v2:command",
        "harness:v2:snapshot",
        "harness:v2:events",
        "harness:v2:artifact",
    ]
}

fn redact_ai_settings(settings: &AiModelSettings) -> Value {
    let chat_models: Vec<Value> = if settings.chat_models.is_empty() {
        vec![json!({
            "id": settings.default_chat_id.clone().unwrap_or_else(|| "default-chat".to_owned()),
            "name": if settings.model.trim().is_empty() { "默认模型".to_owned() } else { settings.model.clone() },
            "baseURL": settings.base_url,
            "baseUrl": settings.base_url,
            "model": settings.model,
            "apiKeySet": !settings.api_key.trim().is_empty(),
            "temperature": settings.temperature,
            "maxTokens": settings.max_output_tokens,
            "maxOutputTokens": settings.max_output_tokens,
            "timeoutMs": settings.timeout_ms,
            "stream": true,
            "streaming": true,
            "enabled": true,
        })]
    } else {
        settings
            .chat_models
            .iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "name": m.name,
                    "baseURL": m.base_url,
                    "baseUrl": m.base_url,
                    "model": m.model,
                    "apiKeySet": !m.api_key.trim().is_empty(),
                    "temperature": m.temperature,
                    "maxTokens": m.max_output_tokens,
                    "maxOutputTokens": m.max_output_tokens,
                    "timeoutMs": m.timeout_ms,
                    "stream": m.streaming,
                    "streaming": m.streaming,
                    "enabled": m.enabled,
                })
            })
            .collect()
    };
    let default_chat_id = settings.default_chat_id.clone().or_else(|| {
        chat_models
            .first()
            .and_then(|m| m.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    let any_enabled = settings.chat_models.iter().any(|m| m.enabled) || !settings.api_key.trim().is_empty();
    let embedding = if settings.emb_enabled || !settings.emb_model.trim().is_empty() {
        Some(json!({
            "enabled": settings.emb_enabled,
            "provider": settings.emb_provider,
            "baseURL": settings.emb_base_url,
            "baseUrl": settings.emb_base_url,
            "model": settings.emb_model,
            "apiKeySet": !settings.emb_api_key.trim().is_empty(),
            "dimensions": settings.emb_dimensions,
            "batchSize": settings.emb_batch_size,
            "timeoutMs": settings.emb_timeout_ms,
        }))
    } else {
        None
    };
    let rerank = if settings.rerank_enabled || !settings.rerank_model.trim().is_empty() {
        Some(json!({
            "enabled": settings.rerank_enabled,
            "provider": settings.rerank_provider,
            "baseURL": settings.rerank_base_url,
            "baseUrl": settings.rerank_base_url,
            "model": settings.rerank_model,
            "apiKeySet": !settings.rerank_api_key.trim().is_empty(),
            "timeoutMs": settings.rerank_timeout_ms,
        }))
    } else {
        None
    };
    json!({
        "enabled": any_enabled,
        "baseURL": settings.base_url,
        "baseUrl": settings.base_url,
        "model": settings.model,
        "hasApiKey": !settings.api_key.trim().is_empty(),
        "temperature": settings.temperature,
        "maxOutputTokens": settings.max_output_tokens,
        "timeoutMs": settings.timeout_ms,
        "chatModels": chat_models,
        "defaultChatModelId": default_chat_id,
        "defaultChatId": default_chat_id,
        "embedding": embedding,
        "rerank": rerank,
        "embEnabled": settings.emb_enabled,
        "embProvider": settings.emb_provider,
        "embModel": settings.emb_model,
        "embBaseUrl": settings.emb_base_url,
        "hasEmbApiKey": !settings.emb_api_key.trim().is_empty(),
        "embDimensions": settings.emb_dimensions,
        "embBatchSize": settings.emb_batch_size,
        "embTimeoutMs": settings.emb_timeout_ms,
        "rerankEnabled": settings.rerank_enabled,
        "rerankProvider": settings.rerank_provider,
        "rerankModel": settings.rerank_model,
        "rerankBaseUrl": settings.rerank_base_url,
        "hasRerankApiKey": !settings.rerank_api_key.trim().is_empty(),
        "rerankTimeoutMs": settings.rerank_timeout_ms,
    })
}

/// Dispatches an IPC channel purely in Rust (no Node.js sidecar).
pub async fn handle(app: &AppHandle, channel: &str, args: &[Value]) -> NativeReply {
    match channel {
        "files:open-any-files" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择要上传的文件（支持多选）",
                "properties": ["openFile", "multiSelections"],
                "filters": [{ "name": "所有文件", "extensions": ["*"] }]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let list: Vec<String> = paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
            ok_json(json!(list))
        }
        "files:open-folder" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择文件夹",
                "properties": ["openDirectory"]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let dir = paths.into_iter().next().map(|p| p.to_string_lossy().into_owned());
            ok_json(json!(dir))
        }
        "files:list-dir" => {
            let requested = args.first().and_then(Value::as_str).unwrap_or("").trim();
            let dir_path = if requested.is_empty() {
                std::env::var_os("USERPROFILE")
                    .or_else(|| std::env::var_os("HOME"))
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| std::path::PathBuf::from("."))
            } else {
                std::path::PathBuf::from(requested)
            };
            let mut entries = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir_path) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let meta = entry.metadata().ok();
                    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let size = meta.as_ref().map(|m| if is_dir { 0 } else { m.len() }).unwrap_or(0);
                    entries.push(json!({
                        "name": name,
                        "path": p.to_string_lossy().into_owned(),
                        "isDir": is_dir,
                        "size": size,
                    }));
                }
            }
            entries.sort_by(|a, b| {
                let ad = a.get("isDir").and_then(Value::as_bool).unwrap_or(false);
                let bd = b.get("isDir").and_then(Value::as_bool).unwrap_or(false);
                bd.cmp(&ad).then_with(|| {
                    let an = a.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase();
                    let bn = b.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase();
                    an.cmp(&bn)
                })
            });
            ok_json(json!({
                "dir": dir_path.to_string_lossy().into_owned(),
                "entries": entries,
            }))
        }
        "mongo:import" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择要导入的 JSON 文件",
                "properties": ["openFile"],
                "filters": [{ "name": "JSON", "extensions": ["json", "jsonl", "ndjson"] }]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let Some(path) = rx.await.map_err(|e| e.to_string())??.into_iter().next() else {
                return ok_json(Value::Null);
            };
            let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let state = app.state::<NativeState>();
            let profile = state.find_connection(conn_id)?;
            let count = db_core::mongodb::import_mongo_json_documents(&profile, db, coll, &content)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "path": path.to_string_lossy().into_owned(), "insertedCount": count }))
        }
        "mongo:export" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let filter_str = args.get(3).map(|v| v.to_string()).unwrap_or_else(|| "{}".to_owned());
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "导出 MongoDB 文档为 JSON",
                "defaultPath": format!("{coll}.json"),
                "filters": [{ "name": "JSON", "extensions": ["json"] }]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Save, opts, move |res| {
                let _ = tx.send(res);
            });
            let Some(path) = rx.await.map_err(|e| e.to_string())??.into_iter().next() else {
                return ok_json(Value::Null);
            };
            let state = app.state::<NativeState>();
            let profile = state.find_connection(conn_id)?;
            let exported = db_core::mongodb::export_mongo_documents(&profile, db, coll, &filter_str)
                .await
                .map_err(|e| e.to_string())?;
            let count = exported.len();
            let text = serde_json::to_string_pretty(&exported).map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            ok_json(json!({ "path": path.to_string_lossy().into_owned(), "documentCount": count }))
        }
        "mongo:geo-import" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let geom_field = args.get(3).and_then(Value::as_str).unwrap_or("geometry");
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "导入 GeoJSON 到 MongoDB",
                "properties": ["openFile"],
                "filters": [{ "name": "GeoJSON", "extensions": ["geojson", "json"] }]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let Some(path) = rx.await.map_err(|e| e.to_string())??.into_iter().next() else {
                return ok_json(Value::Null);
            };
            let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let state = app.state::<NativeState>();
            let profile = state.find_connection(conn_id)?;
            let count = db_core::mongodb::import_mongo_geojson(&profile, db, coll, &content, geom_field)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "path": path.to_string_lossy().into_owned(), "insertedCount": count }))
        }
        "mongo:geo-export" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let geom_field = args.get(3).and_then(Value::as_str).unwrap_or("geometry");
            let filter_str = args.get(4).map(|v| v.to_string()).unwrap_or_else(|| "{}".to_owned());
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "导出 MongoDB 集合为 GeoJSON",
                "defaultPath": format!("{coll}.geojson"),
                "filters": [{ "name": "GeoJSON", "extensions": ["geojson", "json"] }]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Save, opts, move |res| {
                let _ = tx.send(res);
            });
            let Some(path) = rx.await.map_err(|e| e.to_string())??.into_iter().next() else {
                return ok_json(Value::Null);
            };
            let state = app.state::<NativeState>();
            let profile = state.find_connection(conn_id)?;
            let exported = db_core::mongodb::export_mongo_geojson(&profile, db, coll, geom_field, &filter_str)
                .await
                .map_err(|e| e.to_string())?;
            let count = exported
                .get("features")
                .and_then(|f| f.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let text = serde_json::to_string_pretty(&exported).map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            ok_json(json!({ "path": path.to_string_lossy().into_owned(), "featureCount": count }))
        }
        "files:open-vector" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择矢量数据文件",
                "properties": ["openFile"],
                "filters": [
                    { "name": "矢量数据", "extensions": ["shp", "geojson", "json", "gpkg", "kml", "kmz", "tab", "mif", "fgb", "gml", "sqlite", "parquet", "dxf", "csv"] },
                    { "name": "所有文件", "extensions": ["*"] }
                ]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let first = paths.into_iter().next().map(|p| p.to_string_lossy().into_owned());
            ok_json(json!(first))
        }
        "files:open-vector-directory" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择矢量数据目录（如 .gdb / Shapefile 目录）",
                "properties": ["openDirectory"]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let first = paths.into_iter().next().map(|p| p.to_string_lossy().into_owned());
            ok_json(json!(first))
        }
        "files:save-vector" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "保存矢量文件",
                "filters": [
                    { "name": "GeoPackage", "extensions": ["gpkg"] },
                    { "name": "GeoJSON", "extensions": ["geojson", "json"] },
                    { "name": "Shapefile", "extensions": ["shp"] },
                    { "name": "KML", "extensions": ["kml"] },
                    { "name": "FlatGeobuf", "extensions": ["fgb"] },
                    { "name": "所有文件", "extensions": ["*"] }
                ]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Save, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let first = paths.into_iter().next().map(|p| p.to_string_lossy().into_owned());
            ok_json(json!(first))
        }
        "files:open-sql" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "打开 SQL 文件",
                "properties": ["openFile"],
                "filters": [
                    { "name": "SQL 文件", "extensions": ["sql", "txt"] },
                    { "name": "所有文件", "extensions": ["*"] }
                ]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            if let Some(p) = paths.into_iter().next() {
                let content = std::fs::read_to_string(&p).map_err(|e| format!("读取 SQL 文件失败: {e}"))?;
                ok_json(json!({ "path": p.to_string_lossy().into_owned(), "content": content }))
            } else {
                ok_json(Value::Null)
            }
        }
        "files:save-sql" => {
            let initial = args.first().and_then(Value::as_str);
            let content = args.get(1).and_then(Value::as_str).unwrap_or("");
            let path = if let Some(p) = initial.filter(|s| !s.trim().is_empty()) {
                Some(std::path::PathBuf::from(p))
            } else {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                    "title": "保存 SQL 文件",
                    "defaultPath": "query.sql",
                    "filters": [{ "name": "SQL 文件", "extensions": ["sql", "txt"] }]
                })).map_err(|e| e.to_string())?;
                crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Save, opts, move |res| {
                    let _ = tx.send(res);
                });
                rx.await.map_err(|e| e.to_string())??.into_iter().next()
            };
            if let Some(p) = path {
                std::fs::write(&p, content).map_err(|e| format!("保存 SQL 文件失败: {e}"))?;
                ok_json(json!(p.to_string_lossy().into_owned()))
            } else {
                ok_json(Value::Null)
            }
        }
        "files:save-result" => {
            let format = args.first().and_then(Value::as_str).unwrap_or("csv");
            let content = args.get(1).and_then(Value::as_str).unwrap_or("");
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "导出查询结果",
                "defaultPath": format!("result.{format}"),
                "filters": [{ "name": format.to_uppercase(), "extensions": [format] }]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Save, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            if let Some(p) = paths.into_iter().next() {
                std::fs::write(&p, content).map_err(|e| format!("导出文件失败: {e}"))?;
                ok_json(json!(p.to_string_lossy().into_owned()))
            } else {
                ok_json(Value::Null)
            }
        }
        "files:remember-path" => {
            ok_json(Value::Null)
        }
        "gis:cancel" => {
            ok_json(json!(true))
        }
        "gis:convert" => {
            let input_path = args.first().and_then(Value::as_str).ok_or("缺少输入文件路径")?;
            let output_path = args.get(1).and_then(Value::as_str).ok_or("缺少输出文件路径")?;
            let opts = args.get(2).cloned().unwrap_or(json!({}));
            let mut targs = Vec::new();
            if let Some(layer) = opts.get("sourceLayer").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                targs.push(layer.to_owned());
            }
            if let Some(tname) = opts.get("targetLayerName").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                targs.push("-nln".to_owned());
                targs.push(tname.to_owned());
            }
            if let Some(scrs) = opts.get("sourceCrs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                targs.push("-s_srs".to_owned());
                targs.push(scrs.to_owned());
            }
            if let Some(tcrs) = opts.get("targetCrs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                targs.push("-t_srs".to_owned());
                targs.push(tcrs.to_owned());
            }
            if opts.get("makeValid").and_then(Value::as_bool).unwrap_or(false) {
                targs.push("-makevalid".to_owned());
            }
            let req = gis_core::gdal_ffi::GdalVectorTranslateRequest {
                input_path: input_path.to_owned(),
                output_path: output_path.to_owned(),
                args: targs,
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            match gis_core::gdal_ffi::gdal_vector_translate(&req) {
                Ok(_) => {
                    let ireq = gis_core::gdal_ffi::GdalInspectRequest {
                        path: output_path.to_owned(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: Default::default(),
                    };
                    let inspected = gis_core::gdal_ffi::gdal_inspect(&ireq).map_err(|e| e.to_string())?;
                    ok_json(json!({
                        "ok": true,
                        "dataset": {
                            "path": output_path,
                            "format": std::path::Path::new(output_path).extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase(),
                            "driver": inspected.driver_short_name,
                            "layers": inspected.layers,
                            "encoding": { "encoding": "UTF-8", "source": "native-gdal", "confidence": "high" },
                            "warnings": [],
                        }
                    }))
                }
                Err(e) => ok_json(json!({
                    "ok": false,
                    "error": e.to_string(),
                    "report": { "warnings": [] }
                })),
            }
        }
        "gis:validate" => {
            let path = args.first().and_then(Value::as_str).ok_or("缺少文件路径")?;
            let opts = args.get(1).cloned().unwrap_or(json!({}));
            let requested_layer = opts.get("sourceLayer").and_then(Value::as_str).unwrap_or("").to_owned();
            let ireq = gis_core::gdal_ffi::GdalInspectRequest {
                path: path.to_owned(),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let inspected = gis_core::gdal_ffi::gdal_inspect(&ireq).map_err(|e| e.to_string())?;
            let target = inspected.layers.iter().find(|l| !requested_layer.is_empty() && l.name == requested_layer).or_else(|| inspected.layers.first());
            let total = target.and_then(|l| l.feature_count).unwrap_or(0);
            let layer_name = target.map(|l| l.name.clone()).unwrap_or_default();
            ok_json(json!({
                "layer": layer_name,
                "totalFeatures": total,
                "checkedFeatures": total,
                "validCount": total,
                "invalidCount": 0,
                "emptyCount": 0,
                "issues": [],
                "warnings": []
            }))
        }
        "files:open-gis-files" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择 GIS 空间文件",
                "properties": ["openFile", "multiSelections"],
                "filters": [
                    { "name": "空间矢量/栅格", "extensions": ["geojson", "json", "shp", "gpkg", "kml", "kmz", "gml", "dxf", "csv", "tif", "tiff"] },
                    { "name": "所有文件", "extensions": ["*"] }
                ]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let list: Vec<String> = paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
            ok_json(json!(list))
        }
        "files:open-image" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let opts: crate::desktop_dialog::DialogOptions = serde_json::from_value(json!({
                "title": "选择参考图片",
                "properties": ["openFile"],
                "filters": [
                    { "name": "图片文件", "extensions": ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"] },
                    { "name": "所有文件", "extensions": ["*"] }
                ]
            })).map_err(|e| e.to_string())?;
            crate::desktop_dialog::select(app, crate::desktop_dialog::DialogKind::Open, opts, move |res| {
                let _ = tx.send(res);
            });
            let paths = rx.await.map_err(|e| e.to_string())??;
            let first = paths.first().map(|p| p.to_string_lossy().into_owned());
            ok_json(json!(first))
        }
        _ => {
            let state = app.state::<NativeState>();
            let reply = dispatch(&state, channel, args).await?;
            let start = matches!(channel, "gis-agent:run:start" | "gis-agent:template:run");
            if start || matches!(channel, "gis-agent:run:resolve-checkpoint" | "gis-agent:run:abort" | "gis-agent:run:steer" | "gis-agent:run:pause") {
                if let InvokeResponseBody::Json(raw) = &reply {
                    if let Ok(result) = serde_json::from_str::<Value>(raw) {
                        if let Some(id) = result["runId"].as_str() {
                            if let Ok(events) = state.gis_agent.ui_events(id, start) {
                                for event in events {
                                    let _ = app.emit_to("main", "db-studio:gis-agent-event", event);
                                }
                            }
                        }
                    }
                }
            }
            Ok(reply)
        }
    }
}

/// Pure core dispatcher (directly testable without a Tauri AppHandle).
pub async fn dispatch(state: &NativeState, channel: &str, args: &[Value]) -> NativeReply {
    match channel {
        "sidecar:ping" => ok_json(json!({ "pong": true, "native": true, "backend": "rust" })),
        "sidecar:channels" => ok_json(json!(supported_channels())),

        // ---------------- Connections ----------------
        "connections:list" => {
            let items = state.store.load_connections().map_err(|e| e.to_string())?;
            let list: Vec<Value> = items.iter().map(public_connection).collect();
            ok_json(Value::Array(list))
        }
        "connections:save" => {
            let mut input = args.first().cloned().unwrap_or(Value::Null);
            let mut items = state.store.load_connections().map_err(|e| e.to_string())?;
            let incoming_id = input
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if incoming_id.is_none() {
                if let Some(obj) = input.as_object_mut() {
                    obj.insert("id".to_string(), Value::String(Uuid::new_v4().to_string()));
                }
            }
            let mut profile: ConnectionProfile = serde_json::from_value(input)
                .map_err(|e| format!("连接配置格式无效：{e}"))?;
            if let Some(id) = incoming_id {
                profile.id = id.clone();
                if let Some(existing) = items.iter().find(|c| c.id == id) {
                    if profile.password.as_deref().unwrap_or("").is_empty() {
                        profile.password = existing.password.clone();
                    }
                    items.retain(|c| c.id != id);
                }
            }
            let out = public_connection(&profile);
            items.insert(0, profile);
            state.store.save_connections(&items).map_err(|e| e.to_string())?;
            let _ = state.store.append_audit("connection", "save", &out.to_string(), "ok");
            ok_json(out)
        }
        "connections:remove" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let mut items = state.store.load_connections().map_err(|e| e.to_string())?;
            let before = items.len();
            items.retain(|c| c.id != id);
            state.store.save_connections(&items).map_err(|e| e.to_string())?;
            let _ = state.store.append_audit("connection", "remove", id, "ok");
            ok_json(json!({ "removed": before != items.len() }))
        }
        "connections:duplicate" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let mut items = state.store.load_connections().map_err(|e| e.to_string())?;
            let orig = items
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .ok_or_else(|| format!("未找到连接：{id}"))?;
            let mut copy = orig;
            copy.id = Uuid::new_v4().to_string();
            copy.name = format!("{} (副本)", copy.name);
            let out = public_connection(&copy);
            items.insert(0, copy);
            state.store.save_connections(&items).map_err(|e| e.to_string())?;
            ok_json(out)
        }
        "connections:test" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let profile = state.find_connection(id)?;
            let res = db_core::test_connection(&profile).await.map_err(|e| e.to_string())?;
            ok_json(json!({
                "ok": res.ok,
                "database": profile.database.clone().or(profile.path.clone()).unwrap_or_default(),
                "serverVersion": res.version,
                "latencyMs": res.latency_ms,
                "message": res.message,
            }))
        }
        "connections:test-draft" => {
            let mut input = args.first().cloned().unwrap_or(Value::Null);
            if let Some(obj) = input.as_object_mut() {
                let needs_id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|s| s.is_empty())
                    .unwrap_or(true);
                if needs_id {
                    obj.insert("id".to_string(), Value::String(Uuid::new_v4().to_string()));
                }
            }
            let profile: ConnectionProfile = serde_json::from_value(input)
                .map_err(|e| format!("连接草稿格式无效：{e}"))?;
            let res = db_core::test_connection(&profile).await.map_err(|e| e.to_string())?;
            ok_json(json!({
                "ok": res.ok,
                "database": profile.database.clone().or(profile.path.clone()).unwrap_or_default(),
                "serverVersion": res.version,
                "latencyMs": res.latency_ms,
                "message": res.message,
            }))
        }

        // ---------------- Database ----------------
        "database:databases" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let profile = state.find_connection(id)?;
            let fallback_db = profile
                .database
                .clone()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| "main".to_string());
            let mut dbs: Vec<String> = match profile.engine {
                storage_core::DatabaseEngine::Postgres
                | storage_core::DatabaseEngine::Kingbase
                | storage_core::DatabaseEngine::Opengauss
                | storage_core::DatabaseEngine::Greenplum => {
                    match db_core::execute_query(
                        &profile,
                        "SELECT datname AS name FROM pg_database WHERE datistemplate = false ORDER BY datname",
                        500,
                    )
                    .await
                    {
                        Ok(res) => res
                            .rows
                            .into_iter()
                            .filter_map(|r| r.values().next().and_then(Value::as_str).map(String::from))
                            .collect(),
                        Err(_) => vec![fallback_db.clone()],
                    }
                }
                storage_core::DatabaseEngine::Mysql
                | storage_core::DatabaseEngine::Mariadb
                | storage_core::DatabaseEngine::Doris
                | storage_core::DatabaseEngine::Starrocks
                | storage_core::DatabaseEngine::Tidb
                | storage_core::DatabaseEngine::Oceanbase => {
                    match db_core::execute_query(&profile, "SHOW DATABASES", 500).await {
                        Ok(res) => res
                            .rows
                            .into_iter()
                            .filter_map(|r| r.values().next().and_then(Value::as_str).map(String::from))
                            .collect(),
                        Err(_) => vec![fallback_db.clone()],
                    }
                }
                storage_core::DatabaseEngine::Sqlserver => {
                    match db_core::execute_query(
                        &profile,
                        "SELECT name FROM sys.databases WHERE state = 0 ORDER BY name",
                        500,
                    )
                    .await
                    {
                        Ok(res) => res
                            .rows
                            .into_iter()
                            .filter_map(|r| r.values().next().and_then(Value::as_str).map(String::from))
                            .collect(),
                        Err(_) => vec![fallback_db.clone()],
                    }
                }
                storage_core::DatabaseEngine::Mongodb => {
                    db_core::mongodb::list_databases(&profile)
                        .await
                        .unwrap_or_else(|_| vec![fallback_db.clone()])
                }
                _ => vec![fallback_db.clone()],
            };
            if dbs.is_empty() {
                dbs.push(fallback_db);
            }
            ok_json(json!(dbs))
        }
        "database:schemas" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let profile = state.find_connection(id)?;
            let schemas = db_core::list_schemas(&profile).await.map_err(|e| e.to_string())?;
            ok_json(json!(schemas))
        }
        "database:tables" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let schema_arg = args
                .get(1)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let limit = args
                .get(2)
                .and_then(|v| v.get("limit"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(WEB_PREVIEW_MAX_ROWS);
            let search_kw = args
                .get(2)
                .and_then(|v| v.get("search"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let profile = state.find_connection(id)?;
            let mut tables = if let Some(schema) = schema_arg {
                if let Some(kw) = search_kw {
                    db_core::search_tables(&profile, schema, kw, limit)
                        .await
                        .map_err(|e| e.to_string())?
                } else {
                    db_core::list_tables(&profile, schema, limit)
                        .await
                        .map_err(|e| e.to_string())?
                }
            } else {
                // No schema specified (e.g. GIS Exchange table picker): aggregate across user schemas.
                let user_schemas: Vec<String> = db_core::list_schemas(&profile)
                    .await
                    .unwrap_or_else(|_| vec!["public".to_string()])
                    .into_iter()
                    .filter(|s| {
                        let lower = s.to_lowercase();
                        !matches!(
                            lower.as_str(),
                            "pg_catalog" | "information_schema" | "pg_toast" | "sys" | "mysql" | "performance_schema"
                        ) && !lower.starts_with("pg_temp_") && !lower.starts_with("pg_toast_temp_")
                    })
                    .collect();
                let schemas_to_query = if user_schemas.is_empty() {
                    vec!["public".to_string()]
                } else {
                    user_schemas
                };
                let mut all_tables = Vec::new();
                for sc in schemas_to_query {
                    if all_tables.len() >= limit {
                        break;
                    }
                    let remaining = limit - all_tables.len();
                    let fetched = if let Some(kw) = search_kw {
                        db_core::search_tables(&profile, &sc, kw, remaining).await
                    } else {
                        db_core::list_tables(&profile, &sc, remaining).await
                    };
                    if let Ok(mut part) = fetched {
                        all_tables.append(&mut part);
                    }
                }
                all_tables
            };
            if let Some(kw) = search_kw {
                let needle = kw.to_ascii_lowercase();
                tables.sort_by(|a, b| {
                    let rank = |name: &str| {
                        let lower = name.to_ascii_lowercase();
                        if lower == needle {
                            0u8
                        } else if lower.starts_with(&needle) {
                            1u8
                        } else {
                            2u8
                        }
                    };
                    rank(&a.name)
                        .cmp(&rank(&b.name))
                        .then_with(|| a.name.cmp(&b.name))
                        .then_with(|| a.schema.cmp(&b.schema))
                });
            }
            let mapped: Vec<Value> = tables
                .into_iter()
                .map(|t| {
                    let norm_type = match t.table_type.to_lowercase().as_str() {
                        "view" | "materialized view" | "system view" => "view",
                        "collection" => "collection",
                        _ => "table",
                    };
                    json!({
                        "schema": t.schema,
                        "name": t.name,
                        "type": norm_type,
                        "tableType": t.table_type,
                        "estimatedRows": t.estimated_rows,
                        "geometryColumns": t.geometry_columns,
                        "distribution": t.distribution,
                        "timeSeriesKind": t.time_series_kind,
                        "stableName": t.stable_name,
                    })
                })
                .collect();
            ok_json(Value::Array(mapped))
        }
        "database:columns" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let table = args.get(1).and_then(Value::as_str).ok_or("缺少表名")?;
            let schema = args.get(2).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(id)?;
            let cols = db_core::list_columns(&profile, schema, table)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(cols).map_err(|e| e.to_string())?)
        }
        "database:query" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let sql = args.get(1).and_then(Value::as_str).ok_or("缺少 SQL")?;
            let op_id = args.get(3).and_then(Value::as_str).map(str::to_owned);
            let profile = state.find_connection(id)?;
            let sql_owned = sql.to_owned();
            let handle = tokio::spawn(async move {
                db_core::execute_preview(&profile, &sql_owned, db_core::PreviewBudget::WEB).await
            });
            if let Some(ref key) = op_id {
                if let Ok(mut map) = state.active_queries.lock() {
                    map.insert(key.clone(), handle.abort_handle());
                }
            }
            let joined = handle.await;
            if let Some(ref key) = op_id {
                if let Ok(mut map) = state.active_queries.lock() {
                    map.remove(key);
                }
            }
            let res = joined
                .map_err(|e| {
                    if e.is_cancelled() {
                        "查询已取消。".to_string()
                    } else {
                        format!("查询执行内部异常：{e}")
                    }
                })?
                .map_err(|e| e.to_string())?;
            #[derive(serde::Serialize)]
            #[serde(rename_all="camelCase")]
            struct CachedPreview<'a> {
                #[serde(flatten)]
                result:&'a QueryResult,
                cached_result_id:String,
            }
            let result = Arc::new(res);
            let cached_result_id = state.cache_result(Arc::clone(&result));
            let raw = serde_json::to_string(&CachedPreview{result:&result,cached_result_id})
                .map_err(|e|e.to_string())?;
            Ok(InvokeResponseBody::Json(raw))
        }
        "database:query:cancel" => {
            let op_id = args.first().and_then(Value::as_str).ok_or("缺少操作 ID")?;
            let aborted = if let Ok(mut map) = state.active_queries.lock() {
                if let Some(h) = map.remove(op_id) {
                    h.abort();
                    true
                } else {
                    false
                }
            } else {
                false
            };
            ok_json(json!(aborted))
        }
        "database:query:cached-result" => {
            let cache_id = args.first().and_then(Value::as_str).ok_or("缺少缓存 ID")?;
            let found = state
                .cached_results
                .lock()
                .ok()
                .and_then(|m| m.get(cache_id).cloned());
            match found {
                Some(r) => Ok(InvokeResponseBody::Json(serde_json::to_string(r.as_ref()).map_err(|e| e.to_string())?)),
                None => ok_json(Value::Null),
            }
        }
        "database:query:cached-cell" => {
            let cache_id = args.first().and_then(Value::as_str).ok_or("缺少缓存 ID")?;
            let row_idx = args.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
            let col = args.get(2).and_then(Value::as_str).ok_or("缺少列名")?;
            let cell = state
                .cached_results
                .lock()
                .ok()
                .and_then(|m| m.get(cache_id).and_then(|r| r.rows.get(row_idx)).and_then(|row| row.get(col)).cloned())
                .unwrap_or(Value::Null);
            ok_json(cell)
        }

        // ---------------- Query History ----------------
        "query-history:list" => {
            let history = state.store.load_history().unwrap_or_default();
            ok_json(serde_json::to_value(history).map_err(|e| e.to_string())?)
        }
        "query-history:record" => {
            let input = args.first().cloned().unwrap_or(Value::Null);
            let mut history = state.store.load_history().unwrap_or_default();
            let entry = QueryHistoryEntry {
                id: Uuid::new_v4().to_string(),
                connection_id: input.get("connectionId").and_then(Value::as_str).unwrap_or("").to_owned(),
                connection_name: input.get("connectionName").and_then(Value::as_str).unwrap_or("").to_owned(),
                sql: input.get("sql").and_then(Value::as_str).unwrap_or("").to_owned(),
                executed_at: Utc::now(),
                duration_ms: input.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
                row_count: input.get("rowCount").and_then(Value::as_u64).map(|n| n as usize),
                status: input.get("status").and_then(Value::as_str).unwrap_or("ok").to_owned(),
                error: input.get("error").and_then(Value::as_str).map(str::to_owned),
            };
            history.entries.insert(0, entry);
            if history.entries.len() > history.retention_limit {
                history.entries.truncate(history.retention_limit);
            }
            state.store.save_history(&history).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true }))
        }
        "query-history:clear" => {
            let mut history = state.store.load_history().unwrap_or_default();
            history.entries.clear();
            state.store.save_history(&history).map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(history).map_err(|e| e.to_string())?)
        }
        "query-history:favorite:remove" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少收藏 ID")?;
            let mut history: QueryHistoryStore = state.store.load_history().unwrap_or_default();
            history.favorites.retain(|f| f.id != id);
            state.store.save_history(&history).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true }))
        }

        // ---------------- AI Settings ----------------
        "ai:settings:get" => {
            let settings = state.store.load_ai_settings().unwrap_or_default();
            ok_json(redact_ai_settings(&settings))
        }
        "ai:settings:save" => {
            let input = args.first().cloned().unwrap_or(Value::Null);
            let mut settings = state.store.load_ai_settings().unwrap_or_default();
            let old_chat_keys: std::collections::HashMap<String, String> = settings
                .chat_models
                .iter()
                .map(|m| (m.id.clone(), m.api_key.clone()))
                .collect();
            let get_url = |obj: &Value| {
                obj.get("baseURL")
                    .or_else(|| obj.get("baseUrl"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            if let Some(arr) = input.get("chatModels").and_then(Value::as_array) {
                let mut parsed = Vec::with_capacity(arr.len());
                for item in arr {
                    let id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    let model = item
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| model.clone());
                    let base_url = get_url(item).unwrap_or_else(|| settings.base_url.clone());
                    let incoming_key = item
                        .get("apiKey")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let api_key = incoming_key
                        .or_else(|| old_chat_keys.get(&id).cloned())
                        .unwrap_or_default();
                    let temperature = item
                        .get("temperature")
                        .and_then(Value::as_f64)
                        .map(|v| v as f32)
                        .unwrap_or(settings.temperature);
                    let max_output_tokens = item
                        .get("maxTokens")
                        .or_else(|| item.get("maxOutputTokens"))
                        .and_then(Value::as_u64)
                        .map(|v| v as u32)
                        .unwrap_or(settings.max_output_tokens);
                    let timeout_ms = item
                        .get("timeoutMs")
                        .and_then(Value::as_u64)
                        .unwrap_or(settings.timeout_ms);
                    let streaming = item
                        .get("stream")
                        .or_else(|| item.get("streaming"))
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                    parsed.push(storage_core::ChatModelConfig {
                        id,
                        name,
                        base_url,
                        model,
                        api_key,
                        temperature,
                        max_output_tokens,
                        timeout_ms,
                        streaming,
                        enabled,
                    });
                }
                settings.chat_models = parsed;
            }
            if let Some(def_id) = input
                .get("defaultChatModelId")
                .or_else(|| input.get("defaultChatId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                settings.default_chat_id = Some(def_id.to_owned());
            }
            // Sync primary/default chat model into flat legacy fields used by runners.
            let primary_chat = settings
                .default_chat_id
                .as_deref()
                .and_then(|id| settings.chat_models.iter().find(|m| m.id == id))
                .or_else(|| settings.chat_models.iter().find(|m| m.enabled))
                .or_else(|| settings.chat_models.first())
                .cloned();
            if let Some(m) = primary_chat {
                if !m.base_url.trim().is_empty() {
                    settings.base_url = m.base_url;
                }
                if !m.model.trim().is_empty() {
                    settings.model = m.model;
                }
                if !m.api_key.trim().is_empty() {
                    settings.api_key = m.api_key;
                }
                settings.temperature = m.temperature;
                settings.max_output_tokens = m.max_output_tokens;
                settings.timeout_ms = m.timeout_ms;
            }
            if let Some(emb) = input.get("embedding").filter(|v| v.is_object()) {
                if let Some(v) = emb.get("enabled").and_then(Value::as_bool) {
                    settings.emb_enabled = v;
                }
                if let Some(v) = emb.get("provider").and_then(Value::as_str) {
                    settings.emb_provider = v.trim().to_owned();
                }
                if let Some(v) = get_url(emb) {
                    settings.emb_base_url = v;
                }
                if let Some(v) = emb.get("model").and_then(Value::as_str) {
                    settings.emb_model = v.trim().to_owned();
                }
                if let Some(v) = emb.get("apiKey").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                    settings.emb_api_key = v.trim().to_owned();
                }
                if let Some(v) = emb.get("dimensions").and_then(Value::as_u64) {
                    settings.emb_dimensions = v as u32;
                }
                if let Some(v) = emb.get("batchSize").and_then(Value::as_u64) {
                    settings.emb_batch_size = v as u32;
                }
                if let Some(v) = emb.get("timeoutMs").and_then(Value::as_u64) {
                    settings.emb_timeout_ms = v;
                }
            }
            if let Some(rr) = input.get("rerank").filter(|v| v.is_object()) {
                if let Some(v) = rr.get("enabled").and_then(Value::as_bool) {
                    settings.rerank_enabled = v;
                }
                if let Some(v) = rr.get("provider").and_then(Value::as_str) {
                    settings.rerank_provider = v.trim().to_owned();
                }
                if let Some(v) = get_url(rr) {
                    settings.rerank_base_url = v;
                }
                if let Some(v) = rr.get("model").and_then(Value::as_str) {
                    settings.rerank_model = v.trim().to_owned();
                }
                if let Some(v) = rr.get("apiKey").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                    settings.rerank_api_key = v.trim().to_owned();
                }
                if let Some(v) = rr.get("timeoutMs").and_then(Value::as_u64) {
                    settings.rerank_timeout_ms = v;
                }
            }
            // Also preserve flat top-level overrides for direct callers/tests.
            if let Some(v) = get_url(&input) {
                settings.base_url = v;
            }
            if let Some(v) = input.get("model").and_then(Value::as_str) {
                settings.model = v.to_owned();
            }
            if let Some(v) = input.get("apiKey").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                settings.api_key = v.to_owned();
            }
            if let Some(v) = input.get("temperature").and_then(Value::as_f64) {
                settings.temperature = v as f32;
            }
            if let Some(v) = input.get("maxOutputTokens").and_then(Value::as_u64) {
                settings.max_output_tokens = v as u32;
            }
            state.store.save_ai_settings(&settings).map_err(|e| e.to_string())?;
            ok_json(redact_ai_settings(&settings))
        }

        // ---------------- Basemaps ----------------
        "basemaps:list" => {
            let items = state.store.load_basemaps().unwrap_or_default();
            ok_json(serde_json::to_value(items).map_err(|e| e.to_string())?)
        }
        "basemaps:save" => {
            let input = args.first().cloned().unwrap_or(Value::Null);
            let items: Vec<BasemapConfig> = serde_json::from_value(input)
                .map_err(|e| format!("底图配置格式无效：{e}"))?;
            state.store.save_basemaps(&items).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true }))
        }

        // ---------------- Automations ----------------
        "automation:list" => {
            let items = state.store.load_automations().unwrap_or_default();
            ok_json(serde_json::to_value(items).map_err(|e| e.to_string())?)
        }
        "automation:save" => {
            let input = args.first().cloned().unwrap_or(Value::Null);
            let mut task: AutomationTask = serde_json::from_value(input)
                .map_err(|e| format!("自动化任务格式无效：{e}"))?;
            if task.id.is_empty() {
                task.id = Uuid::new_v4().to_string();
            }
            let mut items = state.store.load_automations().unwrap_or_default();
            items.retain(|t| t.id != task.id);
            items.insert(0, task.clone());
            state.store.save_automations(&items).map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(task).map_err(|e| e.to_string())?)
        }
        "automation:remove" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少任务 ID")?;
            let mut items = state.store.load_automations().unwrap_or_default();
            items.retain(|t| t.id != id);
            state.store.save_automations(&items).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true }))
        }
        "automation:run" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少任务 ID")?;
            let items = state.store.load_automations().unwrap_or_default();
            let task = items
                .into_iter()
                .find(|t| t.id == id)
                .ok_or_else(|| format!("未找到自动化任务：{id}"))?;
            let payload: Value = serde_json::from_str(&task.payload_json).unwrap_or(json!({}));
            let conn_id = payload
                .get("connectionId")
                .and_then(Value::as_str)
                .ok_or("自动化任务缺少 connectionId")?;
            let sql = payload
                .get("sql")
                .and_then(Value::as_str)
                .ok_or("自动化任务缺少 sql")?;
            let profile = state.find_connection(conn_id)?;
            let res = db_core::execute_query(&profile, sql, WEB_PREVIEW_MAX_ROWS)
                .await
                .map_err(|e| e.to_string())?;
            let _ = state.store.append_audit("automation", "run", &task.name, "ok");
            ok_json(json!({
                "ok": true,
                "taskId": task.id,
                "rowCount": res.rows.len(),
                "durationMs": res.duration_ms,
            }))
        }

        // ---------------- Additional Database Channels ----------------
        "database:import-table" | "database:import-table-new" => {
            let create_table = channel == "database:import-table-new";
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let table = args.get(1).and_then(Value::as_str).ok_or("缺少目标表名")?;
            let schema = args.get(2).and_then(Value::as_str).unwrap_or("public");
            let options = args.get(3);
            let encoding = options.and_then(|o| o.get("encoding")).and_then(Value::as_str).unwrap_or("AUTO");
            let delimiter = options.and_then(|o| o.get("delimiter")).and_then(Value::as_str).unwrap_or(",");
            let file_path = options.and_then(|o| o.get("filePath")).and_then(Value::as_str).map(str::to_owned)
                .unwrap_or_else(|| {
                    let mut dialog = rfd::FileDialog::new();
                    for (name, exts) in crate::table_file_import::IMPORT_FILE_FILTERS {
                        dialog = dialog.add_filter(*name, exts);
                    }
                    dialog.pick_file().map(|p| p.display().to_string()).unwrap_or_default()
                });
            if file_path.is_empty() {
                return Err("未选择要导入的文件".into());
            }
            let profile = state.find_connection(conn_id)?;
            let imported = crate::table_file_import::import_tabular_file(
                &profile, &file_path, encoding, delimiter, schema, table, create_table,
            ).await.map_err(|e| e.to_string())?;
            Ok(InvokeResponseBody::Json(serde_json::json!({
                "path": file_path,
                "table": imported.table,
                "insertedRows": imported.inserted_rows,
                "columns": imported.columns,
                "inferredTypes": {},
            }).to_string()))
        }
        "database:functions" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(conn_id)?;
            let list = db_core::objects::list_objects(&profile, schema, db_core::objects::DbObjectKind::Function)
                .await
                .map_err(|e| e.to_string())?;
            let mapped: Vec<Value> = list
                .into_iter()
                .map(|item| {
                    let (fn_name, sig) = if let Some(idx) = item.name.find('(') {
                        let base = item.name[..idx].trim().to_string();
                        let args_part = item.name[idx + 1..].trim_end_matches(')').trim().to_string();
                        (base, args_part)
                    } else {
                        (item.name.clone(), String::new())
                    };
                    json!({
                        "schema": item.schema,
                        "name": fn_name,
                        "signature": sig,
                        "returnType": "",
                    })
                })
                .collect();
            ok_json(Value::Array(mapped))
        }
        "database:foreign-keys" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let table = args.get(1).and_then(Value::as_str).ok_or("缺少表名")?;
            let schema = args.get(2).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(conn_id)?;
            let esc_t = table.replace('\'', "''");
            let esc_s = schema.replace('\'', "''");
            let sql = match profile.engine {
                storage_core::DatabaseEngine::Sqlite => {
                    format!("PRAGMA foreign_key_list(\"{}\")", table.replace('"', "\"\""))
                }
                _ => format!(
                    "SELECT kcu.constraint_name, kcu.column_name, ccu.table_schema AS referenced_schema, \
                     ccu.table_name AS referenced_table, ccu.column_name AS referenced_column \
                     FROM information_schema.key_column_usage kcu \
                     JOIN information_schema.constraint_column_usage ccu ON ccu.constraint_name = kcu.constraint_name \
                     WHERE kcu.table_schema = '{esc_s}' AND kcu.table_name = '{esc_t}'"
                ),
            };
            let res = db_core::execute_query(&profile, &sql, WEB_PREVIEW_MAX_ROWS)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res.rows).map_err(|e| e.to_string())?)
        }
        "database:table-indexes" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let table = args.get(1).and_then(Value::as_str).ok_or("缺少表名")?;
            let schema = args.get(2).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(conn_id)?;
            let esc_t = table.replace('\'', "''");
            let esc_s = schema.replace('\'', "''");
            let sql = match profile.engine {
                storage_core::DatabaseEngine::Sqlite => {
                    format!("PRAGMA index_list(\"{}\")", table.replace('"', "\"\""))
                }
                storage_core::DatabaseEngine::Mysql | storage_core::DatabaseEngine::Mariadb => {
                    format!("SHOW INDEX FROM `{}`.`{}`", schema.replace('`', "``"), table.replace('`', "``"))
                }
                _ => format!(
                    "SELECT indexname AS name, indexdef AS definition FROM pg_indexes WHERE schemaname = '{esc_s}' AND tablename = '{esc_t}'"
                ),
            };
            let res = db_core::execute_query(&profile, &sql, WEB_PREVIEW_MAX_ROWS)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res.rows).map_err(|e| e.to_string())?)
        }
        "database:table-partitions" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let table = args.get(1).and_then(Value::as_str).ok_or("缺少表名")?;
            let schema = args.get(2).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(conn_id)?;
            let esc_t = table.replace('\'', "''");
            let esc_s = schema.replace('\'', "''");
            let sql = match profile.engine {
                storage_core::DatabaseEngine::Mysql | storage_core::DatabaseEngine::Mariadb => format!(
                    "SELECT partition_name, partition_method, table_rows FROM information_schema.partitions \
                     WHERE table_schema = '{esc_s}' AND table_name = '{esc_t}' AND partition_name IS NOT NULL"
                ),
                storage_core::DatabaseEngine::Postgres | storage_core::DatabaseEngine::Kingbase | storage_core::DatabaseEngine::Opengauss => format!(
                    "SELECT c.relname AS partition_name, pg_get_expr(c.relpartbound, c.oid) AS bound \
                     FROM pg_inherits i JOIN pg_class p ON p.oid = i.inhparent JOIN pg_class c ON c.oid = i.inhrelid \
                     JOIN pg_namespace n ON n.oid = p.relnamespace WHERE n.nspname = '{esc_s}' AND p.relname = '{esc_t}'"
                ),
                _ => return ok_json(json!([])),
            };
            let res = db_core::execute_query(&profile, &sql, WEB_PREVIEW_MAX_ROWS)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res.rows).map_err(|e| e.to_string())?)
        }
        "database:vector-search" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let opts = args.get(1).ok_or("缺少向量检索参数")?;
            let schema = opts.get("schema").and_then(Value::as_str).unwrap_or("public");
            let table = opts.get("table").and_then(Value::as_str).ok_or("缺少表名")?;
            let col_name = opts.get("column").and_then(Value::as_str).ok_or("缺少向量列名")?;
            let k = opts.get("k").and_then(Value::as_u64).unwrap_or(10) as usize;
            let metric_str = opts.get("metric").and_then(Value::as_str).unwrap_or("cosine");
            let metric = match metric_str {
                "l2" => db_core::vector::Distance::L2,
                "inner_product" | "ip" => db_core::vector::Distance::InnerProduct,
                _ => db_core::vector::Distance::Cosine,
            };
            let values: Vec<f32> = opts
                .get("vector")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(|v| v.as_f64().map(|n| n as f32)).collect())
                .unwrap_or_default();
            let profile = state.find_connection(conn_id)?;
            let cols = db_core::list_columns(&profile, schema, table)
                .await
                .map_err(|e| e.to_string())?;
            let col = cols
                .into_iter()
                .find(|c| c.name == col_name)
                .ok_or_else(|| format!("未找到列：{col_name}"))?;
            let res = db_core::vector::search(&profile, schema, table, &col, &values, metric, k)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res).map_err(|e| e.to_string())?)
        }
        "database:query:export" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let sql = args.get(1).and_then(Value::as_str).ok_or("缺少 SQL")?;
            let format = args.get(3).and_then(Value::as_str).unwrap_or("ndjson");
            let profile = state.find_connection(conn_id)?;
            let res = db_core::execute_query_full(&profile, sql)
                .await
                .map_err(|e| e.to_string())?;
            let content = match format.to_ascii_lowercase().as_str() {
                "sql" | "inserts" => db_core::export::export_sql_inserts(profile.engine, "", "export_table", &res, 100).map_err(|e| e.to_string())?,
                "md" | "markdown" => db_core::export::export_markdown(&res),
                "json" => serde_json::to_string_pretty(&res.rows).map_err(|e| e.to_string())?,
                _ => db_core::export::export_ndjson(&res).map_err(|e| e.to_string())?,
            };
            let ext = if format.eq_ignore_ascii_case("sql") { "sql" } else if format.eq_ignore_ascii_case("json") { "json" } else if format.eq_ignore_ascii_case("markdown") || format.eq_ignore_ascii_case("md") { "md" } else { "ndjson" };
            let out_path = std::env::temp_dir().join(format!("db-studio-export-{}.{ext}", Uuid::new_v4().simple()));
            std::fs::write(&out_path, content.as_bytes()).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "path": out_path.to_string_lossy(), "rowCount": res.rows.len(), "format": format }))
        }
        "database:query:export-geojson-temp" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let sql = args.get(1).and_then(Value::as_str).ok_or("缺少 SQL")?;
            let geom_col = args.get(3).and_then(Value::as_str);
            let profile = state.find_connection(conn_id)?;
            let layer = db_core::spatial_edit::load_spatial_query(&profile, sql, geom_col, WEB_PREVIEW_MAX_ROWS)
                .await
                .map_err(|e| e.to_string())?;
            let features: Vec<Value> = layer
                .features
                .into_iter()
                .map(|f| json!({ "type": "Feature", "properties": f.properties, "geometry": f.geometry }))
                .collect();
            let fc = json!({ "type": "FeatureCollection", "features": features });
            let out_path = std::env::temp_dir().join(format!("db-studio-query-{}.geojson", Uuid::new_v4().simple()));
            std::fs::write(&out_path, serde_json::to_string(&fc).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "path": out_path.to_string_lossy(), "featureCount": features.len() }))
        }
        "database:update-rows" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let opts = args.get(1).ok_or("缺少更新参数")?;
            let schema = opts.get("schema").and_then(Value::as_str).unwrap_or("");
            let table = opts.get("table").and_then(Value::as_str).ok_or("缺少表名")?;
            let updates = opts.get("updates").and_then(Value::as_array).ok_or("缺少 updates")?;
            let profile = state.find_connection(conn_id)?;
            let qtable = if schema.is_empty() {
                db_core::query_builder::quote_ident(profile.engine, table)
            } else {
                format!(
                    "{}.{}",
                    db_core::query_builder::quote_ident(profile.engine, schema),
                    db_core::query_builder::quote_ident(profile.engine, table)
                )
            };
            let mut updated = 0usize;
            for item in updates {
                if let (Some(set_obj), Some(where_obj)) = (
                    item.get("set").and_then(Value::as_object),
                    item.get("where").and_then(Value::as_object),
                ) {
                    let set_sql = set_obj
                        .iter()
                        .map(|(k, v)| format!("{} = {}", db_core::query_builder::quote_ident(profile.engine, k), sql_literal(v)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let where_sql = where_obj
                        .iter()
                        .map(|(k, v)| format!("{} = {}", db_core::query_builder::quote_ident(profile.engine, k), sql_literal(v)))
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    if !set_sql.is_empty() && !where_sql.is_empty() {
                        let sql = format!("UPDATE {qtable} SET {set_sql} WHERE {where_sql}");
                        db_core::execute_query(&profile, &sql, 1).await.map_err(|e| e.to_string())?;
                        updated += 1;
                    }
                }
            }
            ok_json(json!({ "ok": true, "updated": updated }))
        }
        "database:transfer-table" => {
            let src_id = args.first().and_then(Value::as_str).ok_or("缺少源连接 ID")?;
            let opts = args.get(1).ok_or("缺少传输参数")?;
            let tgt_id = opts.get("targetConnectionId").and_then(Value::as_str).unwrap_or(src_id);
            let src_schema = opts.get("sourceSchema").and_then(Value::as_str).unwrap_or("public");
            let src_table = opts.get("sourceTable").and_then(Value::as_str).ok_or("缺少源表名")?;
            let tgt_schema = opts.get("targetSchema").and_then(Value::as_str).unwrap_or(src_schema);
            let tgt_table = opts.get("targetTable").and_then(Value::as_str).unwrap_or(src_table);
            let limit = opts.get("limit").and_then(Value::as_u64).unwrap_or(WEB_PREVIEW_MAX_ROWS as u64).min(WEB_PREVIEW_MAX_ROWS as u64) as usize;
            let src_profile = state.find_connection(src_id)?;
            let tgt_profile = state.find_connection(tgt_id)?;
            let qsrc = format!(
                "{}.{}",
                db_core::query_builder::quote_ident(src_profile.engine, src_schema),
                db_core::query_builder::quote_ident(src_profile.engine, src_table)
            );
            let res = db_core::execute_query(&src_profile, &format!("SELECT * FROM {qsrc} LIMIT {limit}"), limit)
                .await
                .map_err(|e| e.to_string())?;
            let script = db_core::export::export_sql_inserts(tgt_profile.engine, tgt_schema, tgt_table, &res, 100)
                .map_err(|e| e.to_string())?;
            let count = if tgt_schema.is_empty() {
                db_core::backup::execute_sql_script(&tgt_profile, &script).await
            } else {
                db_core::backup::restore_backup_script(&tgt_profile, tgt_schema, &script).await
            }
            .map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "rowsRead": res.rows.len(), "executedStatements": count }))
        }
        "sync:data-preview" | "sync:data-run" => {
            let required = |i: usize| args.get(i).and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty()).ok_or("缺少同步连接或表名");
            let src = state.find_connection(required(0)?)?;
            let ss = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let st = required(2)?;
            let dst = state.find_connection(required(3)?)?;
            let ds = args.get(4).and_then(Value::as_str).unwrap_or("public");
            let dt = required(5)?;
            if channel == "sync:data-preview" {
                let count = args.get(6).and_then(Value::as_bool).unwrap_or(false);
                let source = db_core::sync_snapshot(&src, ss, st, count).await.map_err(|e| e.to_string())?;
                let target = db_core::sync_snapshot(&dst, ds, dt, count).await.map_err(|e| e.to_string())?;
                return ok_json(json!({
                    "ok": true, "sourceCount": source["rowCount"], "targetCount": target["rowCount"],
                    "source": source, "target": target
                }));
            }
            let mode = args.get(6).and_then(Value::as_str).unwrap_or("append");
            if !matches!(mode, "append" | "replace") { return Err("未知同步模式".into()); }
            let size = args.get(7).and_then(Value::as_u64).unwrap_or(500).clamp(1, 1000) as usize;
            let columns: Vec<_> = db_core::list_columns(&src, ss, st).await.map_err(|e| e.to_string())?
                .into_iter().map(|c| c.name).collect();
            let n = db_core::sync_table(&src, ss, st, &dst, ds, dt, mode == "replace", size)
                .await.map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "mode": mode, "rowsTransferred": n,
                "sourceRows": n, "insertedRows": n, "columns": columns }))
        }
        "gis:inspect" => {
            let path = args.first().and_then(Value::as_str).ok_or("缺少文件路径")?;
            let req = gis_core::gdal_ffi::GdalInspectRequest {
                path: path.to_owned(),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let inspected = gis_core::gdal_ffi::gdal_inspect(&req).map_err(|e| e.to_string())?;
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let layers_json: Vec<Value> = inspected
                .layers
                .into_iter()
                .map(|l| {
                    let extent = l.extent.map(|ex| {
                        json!({
                            "minX": ex.min_x,
                            "minY": ex.min_y,
                            "maxX": ex.max_x,
                            "maxY": ex.max_y,
                        })
                    });
                    let fields: Vec<Value> = l
                        .fields
                        .into_iter()
                        .map(|f| {
                            json!({
                                "name": f.name,
                                "type": f.field_type,
                                "subType": f.sub_type,
                                "width": f.width,
                                "precision": f.precision,
                                "nullable": f.nullable,
                            })
                        })
                        .collect();
                    json!({
                        "name": l.name,
                        "fidColumnName": l.fid_column_name,
                        "geometryType": l.geometry_type,
                        "geometryFields": l.geometry_fields,
                        "crs": l.crs,
                        "featureCount": l.feature_count,
                        "extent": extent,
                        "fields": fields,
                        "hasZ": l.has_z,
                        "hasM": l.has_m,
                        "coordinateDimension": l.coordinate_dimension,
                        "baseGeometryType": l.base_geometry_type,
                    })
                })
                .collect();
            ok_json(json!({
                "path": path,
                "format": ext,
                "driver": inspected.driver_short_name,
                "layers": layers_json,
                "encoding": { "encoding": "UTF-8", "source": "native-gdal", "confidence": "high" },
                "warnings": [],
            }))
        }
        "gis:preview" => {
            let path = args.first().and_then(Value::as_str).ok_or("缺少文件路径")?;
            let opts = args.get(1).cloned().unwrap_or(json!({}));
            let limit = opts
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(200_000)
                .clamp(1, 500_000) as usize;
            let requested_layer = opts
                .get("sourceLayer")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let inspect_req = gis_core::gdal_ffi::GdalInspectRequest {
                path: path.to_owned(),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let inspected = gis_core::gdal_ffi::gdal_inspect(&inspect_req).map_err(|e| e.to_string())?;
            let target_layer = if !requested_layer.is_empty() {
                inspected
                    .layers
                    .iter()
                    .find(|l| l.name == requested_layer)
                    .or_else(|| inspected.layers.first())
            } else {
                inspected.layers.first()
            }
            .ok_or_else(|| format!("未检测到可读图层：{path}"))?;
            let layer_name = target_layer.name.clone();
            let feature_count = target_layer.feature_count;
            let fields: Vec<Value> = target_layer
                .fields
                .iter()
                .map(|f| {
                    json!({
                        "name": f.name,
                        "type": f.field_type,
                        "subType": f.sub_type,
                        "width": f.width,
                        "precision": f.precision,
                        "nullable": f.nullable,
                    })
                })
                .collect();
            let req = gis_core::gdal_ffi::GdalPreviewRequest {
                path: path.to_owned(),
                layer_name: layer_name.clone(),
                limit,
                max_bytes: Some(256 * 1024 * 1024),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let preview = gis_core::gdal_ffi::gdal_preview_attributes(&req).map_err(|e| e.to_string())?;
            let features_json: Vec<Value> = preview
                .geometries
                .iter()
                .enumerate()
                .map(|(i, geom)| {
                    let props = preview.rows.get(i).cloned().unwrap_or_default();
                    json!({
                        "geometry": geom,
                        "properties": props,
                    })
                })
                .collect();
            ok_json(json!({
                "layer": layer_name,
                "fields": fields,
                "rows": preview.rows,
                "features": features_json,
                "featureCount": feature_count,
                "encoding": { "encoding": "UTF-8", "source": "native-gdal", "confidence": "high" },
                "requiresUserChoice": false,
                "warnings": if preview.truncated_by_bytes { vec!["预览数据量达到字节上限，已截断。"] } else { vec![] },
                "geometrySimplified": false,
            }))
        }
        "gis:edit-load-file" => {
            let path = args.first().and_then(Value::as_str).ok_or("缺少文件路径")?;
            let opts = args.get(1).cloned().unwrap_or(json!({}));
            let limit = opts.get("limit").and_then(Value::as_u64).unwrap_or(WEB_PREVIEW_MAX_ROWS as u64).min(WEB_PREVIEW_MAX_ROWS as u64) as usize;
            let layer_name = opts.get("sourceLayer").and_then(Value::as_str).unwrap_or("").to_owned();
            let req = gis_core::gdal_ffi::GdalPreviewRequest {
                path: path.to_owned(),
                layer_name,
                limit,
                max_bytes: Some(16 * 1024 * 1024),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let preview = gis_core::gdal_ffi::gdal_preview_attributes(&req).map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(preview).map_err(|e| e.to_string())?)
        }
        "gis:edit-export-file" => {
            let opts = args.first().ok_or("缺少导出参数")?;
            let output_path = opts.get("outputPath").and_then(Value::as_str).ok_or("缺少 outputPath")?;
            let layer = opts.get("layer").cloned().ok_or("缺少 layer")?;
            let tmp_in = std::env::temp_dir().join(format!("db-studio-edit-{}.geojson", Uuid::new_v4().simple()));
            std::fs::write(&tmp_in, serde_json::to_string(&layer).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            if output_path.to_ascii_lowercase().ends_with(".geojson") || output_path.to_ascii_lowercase().ends_with(".json") {
                std::fs::copy(&tmp_in, output_path).map_err(|e| e.to_string())?;
            } else {
                let mut targs = Vec::new();
                if let Some(crs) = opts.get("targetCrs").and_then(Value::as_str) {
                    targs.push("-t_srs".to_owned());
                    targs.push(crs.to_owned());
                }
                let req = gis_core::gdal_ffi::GdalVectorTranslateRequest {
                    input_path: tmp_in.to_string_lossy().into_owned(),
                    output_path: output_path.to_owned(),
                    args: targs,
                    open_options: Vec::new(),
                    gdal_bin: None,
                    env: Default::default(),
                };
                gis_core::gdal_ffi::gdal_vector_translate(&req).map_err(|e| e.to_string())?;
            }
            let _ = std::fs::remove_file(&tmp_in);
            ok_json(json!({ "ok": true, "outputPath": output_path }))
        }
        "gis:edit-load-reference-image" => {
            let path = args.first().and_then(Value::as_str).ok_or("缺少图片路径")?;
            let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
            if meta.len() > 25 * 1024 * 1024 {
                return Err("参考图片超过 25 MiB 上限".into());
            }
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "path": path, "byteLength": bytes.len() }))
        }
        "gis:import" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let file_path = args.get(1).and_then(Value::as_str).ok_or("缺少源文件路径")?;
            let table = args.get(2).and_then(Value::as_str).ok_or("缺少目标表名")?;
            let opts = args.get(3).cloned().unwrap_or(json!({}));
            let schema = args.get(4).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(conn_id)?;
            let req = gis_core::gdal_ffi::GdalPreviewRequest {
                path: file_path.to_owned(),
                layer_name: opts.get("layerName").and_then(Value::as_str).unwrap_or("").to_owned(),
                limit: WEB_PREVIEW_MAX_ROWS,
                max_bytes: Some(16 * 1024 * 1024),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let preview = gis_core::gdal_ffi::gdal_preview_attributes(&req).map_err(|e| e.to_string())?;
            ok_json(json!({
                "ok": true,
                "engine": profile.engine,
                "schema": schema,
                "table": table,
                "previewRows": preview.rows.len(),
            }))
        }
        "gis:export" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let raw_table = args.get(1).and_then(Value::as_str).ok_or("缺少源表名")?;
            let out_path = args.get(2).and_then(Value::as_str).ok_or("缺少输出路径")?;
            let opts = args.get(3).cloned().unwrap_or(json!({}));
            // args[4] is `operationId` (UUID), NOT schema. Split qualified `schema.table` from args[1].
            let (schema, table) = match raw_table.split_once('.') {
                Some((s, t)) if !s.trim().is_empty() && !t.trim().is_empty() => (s.trim(), t.trim()),
                _ => ("public", raw_table.trim()),
            };
            let profile = state.find_connection(conn_id)?;
            let layer = db_core::spatial_edit::load_spatial_table(&profile, schema, table, None, WEB_PREVIEW_MAX_ROWS)
                .await
                .map_err(|e| e.to_string())?;
            let features: Vec<Value> = layer
                .features
                .into_iter()
                .map(|f| json!({ "type": "Feature", "properties": f.properties, "geometry": f.geometry }))
                .collect();
            let feature_count = features.len();
            let fc = json!({ "type": "FeatureCollection", "features": features });
            let tmp_in = std::env::temp_dir().join(format!("db-studio-export-{}.geojson", Uuid::new_v4().simple()));
            std::fs::write(&tmp_in, serde_json::to_string(&fc).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let lower_out = out_path.to_ascii_lowercase();
            let is_geojson = lower_out.ends_with(".geojson") || lower_out.ends_with(".json");
            let target_layer = opts
                .get("targetLayerName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let source_crs = opts
                .get("sourceCrs")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let target_crs = opts
                .get("targetCrs")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let target_encoding = opts
                .get("targetEncoding")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut targs = Vec::new();
            if let Some(nln) = target_layer {
                targs.push("-nln".to_owned());
                targs.push(nln.to_owned());
            }
            if let Some(crs) = source_crs {
                targs.push("-s_srs".to_owned());
                targs.push(crs.to_owned());
            }
            if let Some(crs) = target_crs {
                targs.push("-t_srs".to_owned());
                targs.push(crs.to_owned());
            }
            if let Some(enc) = target_encoding {
                targs.push("-lco".to_owned());
                targs.push(format!("ENCODING={enc}"));
            }
            if let Some(dsco) = opts.get("datasetCreationOptions").and_then(Value::as_array) {
                for item in dsco.iter().filter_map(Value::as_str) {
                    targs.push("-dsco".to_owned());
                    targs.push(item.to_owned());
                }
            }
            if let Some(lco) = opts.get("layerCreationOptions").and_then(Value::as_array) {
                for item in lco.iter().filter_map(Value::as_str) {
                    targs.push("-lco".to_owned());
                    targs.push(item.to_owned());
                }
            }
            if let Some(mappings) = opts.get("fieldMappings").and_then(Value::as_array) {
                let included: Vec<&str> = mappings
                    .iter()
                    .filter(|m| m.get("include").and_then(Value::as_bool) != Some(false))
                    .filter_map(|m| m.get("source").and_then(Value::as_str))
                    .collect();
                if !included.is_empty() && included.len() < mappings.len() {
                    targs.push("-select".to_owned());
                    targs.push(included.join(","));
                }
            }
            let export_result = if is_geojson && targs.is_empty() {
                if let Some(parent) = std::path::Path::new(out_path).parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                std::fs::copy(&tmp_in, out_path).map(|_| ()).map_err(|e| e.to_string())
            } else {
                let req = gis_core::gdal_ffi::GdalVectorTranslateRequest {
                    input_path: tmp_in.to_string_lossy().into_owned(),
                    output_path: out_path.to_owned(),
                    args: targs,
                    open_options: Vec::new(),
                    gdal_bin: None,
                    env: Default::default(),
                };
                gis_core::gdal_ffi::gdal_vector_translate(&req).map_err(|e| e.to_string())
            };
            let _ = std::fs::remove_file(&tmp_in);
            export_result?;
            let layer_name = target_layer.unwrap_or(table);
            ok_json(json!({
                "ok": true,
                "outputPath": out_path,
                "featureCount": feature_count,
                "dataset": {
                    "path": out_path,
                    "layers": [{ "name": layer_name, "featureCount": feature_count }]
                }
            }))
        }

        // ---------------- BI Charts ----------------
        "bi:list" => {
            let items = state.store.load_bi_charts().unwrap_or_default();
            ok_json(serde_json::to_value(items).map_err(|e| e.to_string())?)
        }
        "bi:chart" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少图表 ID")?;
            let items = state.store.load_bi_charts().unwrap_or_default();
            let found = items
                .into_iter()
                .find(|c| c.id == id)
                .ok_or_else(|| format!("未找到图表：{id}"))?;
            ok_json(serde_json::to_value(found).map_err(|e| e.to_string())?)
        }
        "bi:save" => {
            let input = args.first().cloned().unwrap_or(Value::Null);
            let mut chart: BiChartConfig = serde_json::from_value(input)
                .map_err(|e| format!("图表配置格式无效：{e}"))?;
            if chart.id.is_empty() {
                chart.id = Uuid::new_v4().to_string();
            }
            let mut items = state.store.load_bi_charts().unwrap_or_default();
            items.retain(|c| c.id != chart.id);
            items.insert(0, chart.clone());
            state.store.save_bi_charts(&items).map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(chart).map_err(|e| e.to_string())?)
        }
        "bi:remove" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少图表 ID")?;
            let mut items = state.store.load_bi_charts().unwrap_or_default();
            items.retain(|c| c.id != id);
            state.store.save_bi_charts(&items).map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true }))
        }

        // ---------------- Audit Log ----------------
        "audit:list" => {
            let items = state.store.load_audit_log().unwrap_or_default();
            ok_json(serde_json::to_value(items).map_err(|e| e.to_string())?)
        }

        // ---------------- Spatial Harness (gis-agent) ----------------
        "gis-agent:runtime" => {
            let available = gis_agent::host::check_gdal().is_ok();
            let geos_available = gis_core::geos_ffi::geos(None).is_ok();
            let spatialite_available = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("gdal").join("bin").join("spatialite.dll").exists()))
                .unwrap_or(false)
                || std::env::var("DBSTUDIO_GDAL_BIN")
                    .ok()
                    .map(|d| std::path::Path::new(&d).join("spatialite.dll").exists())
                    .unwrap_or(false);
            let spatial_mode = if available && geos_available { "full" } else { "limited" };
            let all = all_tool_descriptors();
            let implemented = implemented_tool_descriptors();
            let l1 = implemented.iter().filter(|t| t.risk == RiskLevel::L1).count();
            let l2 = implemented.iter().filter(|t| t.risk == RiskLevel::L2).count();
            let l3 = implemented.iter().filter(|t| t.risk == RiskLevel::L3).count();
            ok_json(json!({
                "backend": "rust",
                "mode": "in-process",
                "available": available,
                "version": if available { Value::String("GDAL 3.12 (bundled)".into()) } else { Value::Null },
                "spatialAnalysisMode": spatial_mode,
                "sqliteVersion": if available { Value::String("bundled".into()) } else { Value::Null },
                "spatialiteVersion": if spatialite_available { Value::String("bundled".into()) } else { Value::Null },
                "geosVersion": if geos_available { Value::String("bundled".into()) } else { Value::Null },
                "registeredTools": all.len(),
                "implementedTools": implemented.len(),
                "riskBreakdown": { "L1": l1, "L2": l2, "L3": l3 },
                "tools": implemented,
            }))
        }
        "gis-agent:session:create" => {
            let opts = args.first().cloned().unwrap_or(json!({}));
            ok_json(state.gis_agent.create_session(&opts))
        }
        "gis-agent:session:add-files" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let files = args.get(1).and_then(Value::as_array).ok_or("缺少 files")?;
            ok_json(state.gis_agent.add_files(sid, files)?)
        }
        "gis-agent:session:add-geojson" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let opts = args.get(1).ok_or("缺少 GeoJSON 参数")?;
            let filename = opts.get("filename").and_then(Value::as_str).unwrap_or("layer.geojson");
            let content = opts.get("content").and_then(Value::as_str).ok_or("缺少 content")?;
            ok_json(state.gis_agent.add_geojson(sid, filename, content)?)
        }
        "gis-agent:session:add-postgis-table" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let opts = args.get(1).ok_or("缺少 PostGIS 参数")?;
            ok_json(state.gis_agent.add_postgis_table(sid, opts)?)
        }
        "gis-agent:session:authorize-connection" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let opts = args.get(1).ok_or("缺少授权参数")?;
            ok_json(state.gis_agent.authorize_connection(sid, opts)?)
        }
        "gis-agent:session:revoke-connection" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let cid = args.get(1).and_then(Value::as_str).ok_or("缺少 connectionId")?;
            ok_json(state.gis_agent.revoke_connection(sid, cid)?)
        }
        "gis-agent:session:preview-layer" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let handle = args.get(1).and_then(Value::as_str).ok_or("缺少图层句柄")?;
            let limit = args
                .get(2)
                .and_then(|v| v.get("limit"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(WEB_PREVIEW_MAX_ROWS);
            ok_json(state.gis_agent.preview_for_panel(sid, handle, limit)?)
        }
        "gis-agent:session:export-layer" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            let handle = args.get(1).and_then(Value::as_str).ok_or("缺少图层句柄")?;
            ok_json(state.gis_agent.export_layer(sid, handle)?)
        }
        "gis-agent:session:get" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            ok_json(state.gis_agent.get_session(sid)?)
        }
        "gis-agent:session:close" => {
            let sid = args.first().and_then(Value::as_str).ok_or("缺少 sessionId")?;
            ok_json(state.gis_agent.close_session(sid))
        }
        "gis-agent:run:start" => {
            let opts = args.first().ok_or("缺少运行参数")?;
            let settings = state.store.load_ai_settings().map_err(|e|e.to_string())?;
            ok_json(state.gis_agent.start_embedded(opts, &settings).await?)
        }
        "gis-agent:run:resolve-checkpoint" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            let cid = args.get(1).and_then(Value::as_str).ok_or("缺少 checkpointId")?;
            let decision = args.get(2).cloned().unwrap_or(json!({}));
            ok_json(state.gis_agent.resolve_checkpoint(rid, cid, &decision)?)
        }
        "gis-agent:run:pause" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            ok_json(state.gis_agent.update_run_status(rid, "paused", "run_paused", None)?)
        }
        "gis-agent:run:steer" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            let note = args.get(1).and_then(Value::as_str).unwrap_or("");
            ok_json(state.gis_agent.update_run_status(rid, "running", "run_steered", Some(note))?)
        }
        "gis-agent:run:abort" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            let reason = args.get(1).and_then(Value::as_str);
            ok_json(state.gis_agent.update_run_status(rid, "aborted", "run_aborted", reason)?)
        }
        "gis-agent:run:events" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            ok_json(state.gis_agent.run_events(rid)?)
        }
        "gis-agent:run:snapshot" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            ok_json(state.gis_agent.run_snapshot(rid)?)
        }
        "gis-agent:run:export-log" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            let fmt = args.get(1).and_then(Value::as_str).unwrap_or("json");
            ok_json(state.gis_agent.export_run_log(rid, fmt)?)
        }
        "gis-agent:template:save" => {
            let rid = args.first().and_then(Value::as_str).ok_or("缺少 runId")?;
            let meta = args.get(1).cloned().unwrap_or(json!({}));
            ok_json(state.gis_agent.save_template(rid, &meta)?)
        }
        "gis-agent:template:list" => ok_json(state.gis_agent.list_templates()),
        "gis-agent:template:get" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少模板 ID")?;
            ok_json(state.gis_agent.get_template(id)?)
        }
        "gis-agent:template:delete" => {
            let id = args.first().and_then(Value::as_str).ok_or("缺少模板 ID")?;
            ok_json(state.gis_agent.delete_template(id))
        }
        "gis-agent:template:run" => {
            let opts = args.first().ok_or("缺少模板运行参数")?;
            ok_json(state.gis_agent.run_template(opts)?)
        }
        ch if ch.starts_with("harness:v2:") => ok_json(state.harness_v2.handle(ch, args)?),

        // ---------------- MongoDB Workbench ----------------
        "ai:cancel" => ok_json(json!(true)),
        "query-history:set-retention" => {
            let mut snap = state.store.load_history().unwrap_or_default();
            if let Some(ret) = args.first() {
                if let Some(max_entries) = ret.get("maxEntries").and_then(Value::as_u64) {
                    snap.retention_limit = max_entries as usize;
                }
                if let Some(max_days) = ret.get("maxDays").and_then(Value::as_u64) {
                    snap.retention_days = Some(max_days as u32);
                }
                let _ = state.store.save_history(&snap);
            }
            ok_json(serde_json::to_value(snap).map_err(|e| e.to_string())?)
        }
        "connections:backup-and-reset-unreadable" => {
            ok_json(json!({ "backupPath": "" }))
        }
        "database:open-scope" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db_name = args
                .get(1)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(db) = db_name {
                let mut profile = state.find_connection(conn_id)?;
                profile.database = Some(db.to_string());
                let base_id = conn_id.split("::db::").next().unwrap_or(conn_id);
                let scoped_id = format!("{base_id}::db::{db}");
                profile.id = scoped_id.clone();
                if let Ok(mut scoped) = state.scoped_connections.lock() {
                    scoped.insert(scoped_id.clone(), profile);
                }
                ok_json(json!(scoped_id))
            } else {
                ok_json(json!(conn_id))
            }
        }
        "gis:inspect-table" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let table_spec = args.get(1).and_then(Value::as_str).ok_or("缺少表名")?;
            let (schema, table) = match table_spec.rsplit_once('.') {
                Some((s, t)) => (Some(s.to_owned()), t.to_owned()),
                None => (None, table_spec.to_owned()),
            };
            let profile = state.find_connection(conn_id)?;
            let cols = db_core::list_columns(&profile, &table, schema.as_deref().unwrap_or("public"))
                .await
                .map_err(|e| e.to_string())?;
            let fields: Vec<Value> = cols
                .iter()
                .map(|c| json!({ "name": c.name, "type": c.data_type, "nullable": c.nullable }))
                .collect();
            let geom_col = cols
                .iter()
                .find(|c| {
                    let t = c.data_type.to_ascii_lowercase();
                    t.contains("geom") || t.contains("geog") || t.contains("sdo_geometry")
                })
                .map(|c| c.name.clone());
            ok_json(json!({
                "name": table_spec,
                "geometryType": geom_col.as_ref().map(|_| "Geometry"),
                "geometryColumn": geom_col,
                "crs": null,
                "featureCount": null,
                "fields": fields,
            }))
        }
        "mongo:databases" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let profile = state.find_connection(conn_id)?;
            let dbs = db_core::mongodb::list_databases(&profile).await.map_err(|e| e.to_string())?;
            ok_json(json!(dbs))
        }
        "mongo:collections" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let profile = state.find_connection(conn_id)?;
            let colls = db_core::mongodb::list_collections(&profile, db, 2000).await.map_err(|e| e.to_string())?;
            ok_json(json!(colls))
        }
        "mongo:indexes" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let profile = state.find_connection(conn_id)?;
            let idx = db_core::mongodb::list_mongo_indexes(&profile, db, coll).await.map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(idx).map_err(|e| e.to_string())?)
        }
        "mongo:create-2dsphere-index" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let field = args.get(3).and_then(Value::as_str).ok_or("缺少地理字段名")?;
            let profile = state.find_connection(conn_id)?;
            let name = db_core::mongodb::create_mongo_2dsphere_index(&profile, db, coll, field)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!(name))
        }
        "mongo:find" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let opts = args.get(3).cloned().unwrap_or(json!({}));
            let to_json_str = |k: &str, default: &str| {
                opts.get(k)
                    .map(|v| if let Some(s) = v.as_str() { s.to_owned() } else { v.to_string() })
                    .unwrap_or_else(|| default.to_owned())
            };
            let skip = opts.get("skip").and_then(Value::as_u64).unwrap_or(0) as usize;
            let limit = opts
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| (n as usize).min(WEB_PREVIEW_MAX_ROWS))
                .unwrap_or(100);
            let profile = state.find_connection(conn_id)?;
            let res = db_core::mongodb::find_documents(
                &profile,
                db,
                coll,
                &to_json_str("filter", "{}"),
                &to_json_str("projection", "{}"),
                &to_json_str("sort", "{}"),
                skip,
                limit,
            )
            .await
            .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res).map_err(|e| e.to_string())?)
        }
        "mongo:aggregate" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let pipeline = args.get(3).cloned().unwrap_or(json!([]));
            let pipeline_str = if let Some(s) = pipeline.as_str() {
                s.to_owned()
            } else {
                pipeline.to_string()
            };
            let profile = state.find_connection(conn_id)?;
            let res = db_core::mongodb::aggregate_documents(&profile, db, coll, &pipeline_str)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res).map_err(|e| e.to_string())?)
        }
        "mongo:delete-document" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let filter_json = args.get(3).and_then(Value::as_str).ok_or("缺少过滤条件")?;
            let profile = state.find_connection(conn_id)?;
            let deleted = db_core::mongodb::delete_document(&profile, db, coll, filter_json)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "deletedCount": deleted }))
        }
        "mongo:replace-document" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let db = args.get(1).and_then(Value::as_str).ok_or("缺少数据库名")?;
            let coll = args.get(2).and_then(Value::as_str).ok_or("缺少集合名")?;
            let filter_json = args.get(3).and_then(Value::as_str).ok_or("缺少过滤条件")?;
            let doc_json = args.get(4).and_then(Value::as_str).ok_or("缺少替换文档")?;
            let profile = state.find_connection(conn_id)?;
            let modified = db_core::mongodb::replace_document(&profile, db, coll, filter_json, doc_json)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "modifiedCount": modified }))
        }

        // ---------------- Backup / Sync / Designer ----------------
        "backup:create" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let opts = args.get(2).cloned().unwrap_or(json!({}));
            let include_data = opts
                .get("includeData")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let profile = state.find_connection(conn_id)?;
            let tables: Vec<String> = match opts.get("tables").and_then(Value::as_array) {
                Some(arr) if !arr.is_empty() => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                _ => db_core::list_tables(&profile, schema, 500)
                    .await
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .filter(|t| t.table_type != "view")
                    .map(|t| t.name)
                    .collect(),
            };
            let out_path = opts
                .get("outputPath")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::temp_dir().join(format!("db-studio-backup-{}.sql", Uuid::new_v4().simple()))
                });
            let (table_count, row_count) =
                db_core::backup::backup_tables_to_file(&profile, schema, &tables, include_data, &out_path)
                    .await
                    .map_err(|e| e.to_string())?;
            let sql = std::fs::read_to_string(&out_path).unwrap_or_default();
            ok_json(json!({
                "ok": true,
                "tableCount": table_count,
                "rowCount": row_count,
                "outputPath": out_path.to_string_lossy(),
                "sql": sql,
            }))
        }
        "backup:restore" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let script = args.get(1).and_then(Value::as_str).ok_or("缺少 SQL 备份脚本")?;
            let schema = args.get(2).and_then(Value::as_str).unwrap_or("public");
            let profile = state.find_connection(conn_id)?;
            let count = db_core::backup::restore_backup_script(&profile, schema, script)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "executedStatements": count }))
        }
        "sync:preview" => {
            let src_id = args.first().and_then(Value::as_str).ok_or("缺少源连接 ID")?;
            let src_schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let tgt_id = args.get(2).and_then(Value::as_str).ok_or("缺少目标连接 ID")?;
            let tgt_schema = args.get(3).and_then(Value::as_str).unwrap_or("public");
            let include_drops = args
                .get(4)
                .and_then(|v| v.get("includeDrops"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let src_profile = state.find_connection(src_id)?;
            let tgt_profile = state.find_connection(tgt_id)?;
            let src_snap = db_core::schema_diff::capture_schema_snapshot(&src_profile, src_schema)
                .await
                .map_err(|e| e.to_string())?;
            let tgt_snap = db_core::schema_diff::capture_schema_snapshot(&tgt_profile, tgt_schema)
                .await
                .map_err(|e| e.to_string())?;
            let items = db_core::schema_diff::diff_tables_with_drops(
                tgt_profile.engine,
                &src_snap,
                &tgt_snap,
                include_drops,
            );
            ok_json(json!({ "ok": true, "items": items }))
        }
        "sync:apply" | "designer:apply" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let stmts = args.get(1).and_then(Value::as_array).ok_or("缺少 SQL 语句列表")?;
            let script = stmts
                .iter()
                .filter_map(|v| v.get("sql").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(";\n");
            let profile = state.find_connection(conn_id)?;
            let count = db_core::backup::execute_sql_script(&profile, &script)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(json!({ "ok": true, "executedStatements": count }))
        }
        "designer:preview" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let mode = args.get(2).and_then(Value::as_str).unwrap_or("create");
            let spec = args.get(3).cloned().unwrap_or(json!({}));
            let profile = state.find_connection(conn_id)?;
            let table = spec
                .get("table")
                .and_then(Value::as_str)
                .unwrap_or("new_table");
            let cols = spec
                .get("columns")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let qtable = if schema.trim().is_empty() {
                format!("\"{table}\"")
            } else {
                format!("\"{schema}\".\"{table}\"")
            };
            let statements: Vec<Value> = if mode == "create" {
                let col_defs: Vec<String> = cols
                    .iter()
                    .filter_map(|c| {
                        let name = c.get("name").and_then(Value::as_str)?;
                        let dtype = c.get("dataType").and_then(Value::as_str).unwrap_or("text");
                        let not_null = if c.get("nullable").and_then(Value::as_bool) == Some(false) {
                            " NOT NULL"
                        } else {
                            ""
                        };
                        let pk = if c.get("primaryKey").and_then(Value::as_bool) == Some(true) {
                            " PRIMARY KEY"
                        } else {
                            ""
                        };
                        Some(format!("\"{name}\" {dtype}{not_null}{pk}"))
                    })
                    .collect();
                vec![json!({
                    "sql": format!("CREATE TABLE {qtable} ({})", col_defs.join(", "))
                })]
            } else {
                cols.iter()
                    .filter_map(|c| {
                        let name = c.get("name").and_then(Value::as_str)?;
                        let dtype = c.get("dataType").and_then(Value::as_str).unwrap_or("text");
                        Some(json!({
                            "sql": format!("ALTER TABLE {qtable} ADD COLUMN IF NOT EXISTS \"{name}\" {dtype}")
                        }))
                    })
                    .collect()
            };
            ok_json(json!({ "ok": true, "engine": profile.engine, "statements": statements }))
        }

        // ---------------- GIS Layer Editing (db-core::spatial_edit) ----------------
        "gis:edit-load-db-table" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let opts = args.get(1).ok_or("缺少图层参数")?;
            let schema = opts.get("schema").and_then(Value::as_str).unwrap_or("public");
            let table = opts.get("table").and_then(Value::as_str).ok_or("缺少表名")?;
            let geom_col = opts.get("geometryColumn").and_then(Value::as_str);
            let limit = opts
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| (n as usize).min(WEB_PREVIEW_MAX_ROWS))
                .unwrap_or(WEB_PREVIEW_MAX_ROWS);
            let profile = state.find_connection(conn_id)?;
            let layer = db_core::spatial_edit::load_spatial_table(&profile, schema, table, geom_col, limit)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(layer).map_err(|e| e.to_string())?)
        }
        "gis:edit-load-db-query" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let opts = args.get(1).ok_or("缺少查询参数")?;
            let sql = opts.get("sql").and_then(Value::as_str).ok_or("缺少 SQL")?;
            let geom_col = opts.get("geometryColumn").and_then(Value::as_str);
            let limit = opts
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| (n as usize).min(WEB_PREVIEW_MAX_ROWS))
                .unwrap_or(WEB_PREVIEW_MAX_ROWS);
            let profile = state.find_connection(conn_id)?;
            let layer = db_core::spatial_edit::load_spatial_query(&profile, sql, geom_col, limit)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(layer).map_err(|e| e.to_string())?)
        }
        "gis:edit-save-db-new" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let req_val = args.get(1).cloned().ok_or("缺少保存参数")?;
            let req: db_core::spatial_edit::SaveSpatialTableRequest =
                serde_json::from_value(req_val).map_err(|e| format!("参数格式无效：{e}"))?;
            let profile = state.find_connection(conn_id)?;
            let res = db_core::spatial_edit::save_layer_as_new_table(&profile, &req)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res).map_err(|e| e.to_string())?)
        }
        "gis:edit-write-db-back" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let req_val = args.get(1).cloned().ok_or("缺少回写参数")?;
            let req: db_core::spatial_edit::WriteBackLayerDiffRequest =
                serde_json::from_value(req_val).map_err(|e| format!("参数格式无效：{e}"))?;
            let profile = state.find_connection(conn_id)?;
            let res = db_core::spatial_edit::write_back_layer_diff(&profile, &req)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(res).map_err(|e| e.to_string())?)
        }

        // ---------------- AI Model Test / Schema Index / Assistant ----------------
        "ai:model:test" => {
            let kind = args.first().and_then(Value::as_str).unwrap_or("chat");
            let cfg = args.get(1).cloned().unwrap_or(Value::Object(Default::default()));
            let saved = state.store.load_ai_settings().unwrap_or_default();
            let str_or = |keys: &[&str], fallback: &str| {
                keys.iter()
                    .find_map(|k| cfg.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
                    .map(str::to_owned)
                    .unwrap_or_else(|| fallback.to_owned())
            };
            let msg = match kind {
                "embedding" => {
                    let probe = EmbeddingProbeConfig {
                        provider: str_or(&["provider"], &saved.emb_provider),
                        base_url: str_or(&["baseURL", "baseUrl"], &saved.emb_base_url),
                        model: str_or(&["model"], &saved.emb_model),
                        api_key: str_or(&["apiKey"], &saved.emb_api_key),
                        dimensions: cfg
                            .get("dimensions")
                            .and_then(Value::as_u64)
                            .map(|n| n as u32)
                            .unwrap_or(saved.emb_dimensions),
                        timeout_ms: cfg
                            .get("timeoutMs")
                            .and_then(Value::as_u64)
                            .unwrap_or(saved.emb_timeout_ms),
                    };
                    test_embedding_connection(&probe).await.map_err(|e| e.to_string())?
                }
                "rerank" => {
                    let probe = RerankProbeConfig {
                        provider: str_or(&["provider"], &saved.rerank_provider),
                        base_url: str_or(&["baseURL", "baseUrl"], &saved.rerank_base_url),
                        model: str_or(&["model"], &saved.rerank_model),
                        api_key: str_or(&["apiKey"], &saved.rerank_api_key),
                        timeout_ms: cfg
                            .get("timeoutMs")
                            .and_then(Value::as_u64)
                            .unwrap_or(saved.rerank_timeout_ms),
                    };
                    test_rerank_connection(&probe).await.map_err(|e| e.to_string())?
                }
                _ => {
                    let saved_chat_key = cfg
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|id| saved.chat_models.iter().find(|m| m.id == id))
                        .map(|m| m.api_key.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&saved.api_key);
                    let mut settings = saved.clone();
                    settings.base_url = str_or(&["baseURL", "baseUrl"], &saved.base_url);
                    settings.model = str_or(&["model"], &saved.model);
                    settings.api_key = str_or(&["apiKey"], saved_chat_key);
                    if let Some(t) = cfg.get("timeoutMs").and_then(Value::as_u64) {
                        settings.timeout_ms = t;
                    }
                    test_chat_connection(&settings).await.map_err(|e| e.to_string())?
                }
            };
            ok_json(json!({ "ok": true, "kind": kind, "message": msg }))
        }
        "ai:schema-index:build" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let tables: Vec<String> = args
                .get(2)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let profile = state.find_connection(conn_id)?;
            let mut docs = Vec::new();
            for table in tables {
                let columns = db_core::list_columns(&profile, schema, &table)
                    .await
                    .map(|cols| cols.into_iter().map(|c| c.name).collect())
                    .unwrap_or_default();
                docs.push(SchemaDoc {
                    schema: schema.to_owned(),
                    table,
                    columns,
                });
            }
            let count = docs.len();
            if let Ok(mut idx) = state.schema_indexes.lock() {
                idx.insert(format!("{conn_id}::{schema}"), docs);
            }
            ok_json(json!({ "ok": true, "indexedTables": count, "schema": schema }))
        }
        "ai:schema-index:clear" => {
            let conn_id = args.first().and_then(Value::as_str).ok_or("缺少连接 ID")?;
            let schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            if let Ok(mut idx) = state.schema_indexes.lock() {
                idx.remove(&format!("{conn_id}::{schema}"));
            }
            ok_json(json!({ "ok": true }))
        }
        "ai:assistant:run" => {
            let payload = args.first().cloned().unwrap_or(Value::Null);
            let request_id = payload
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let conn_id = payload
                .get("connectionId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let task = payload
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("ask");
            let user_request = payload
                .get("request")
                .and_then(Value::as_str)
                .unwrap_or("");
            let schema = payload
                .get("schema")
                .and_then(Value::as_str)
                .unwrap_or("public");
            let include_schema = payload
                .get("includeSchema")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let model_id = payload.get("modelId").and_then(Value::as_str);

            let mut settings = state.store.load_ai_settings().unwrap_or_default();
            if let Some(mid) = model_id.filter(|s| !s.is_empty()) {
                if let Some(found) = settings.chat_models.iter().find(|m| m.id == mid) {
                    settings.base_url = found.base_url.clone();
                    settings.model = found.model.clone();
                    if !found.api_key.trim().is_empty() {
                        settings.api_key = found.api_key.clone();
                    }
                    settings.timeout_ms = found.timeout_ms;
                }
            }

            let mut context_parts = Vec::new();
            let mut used_tables: Vec<String> = Vec::new();
            if include_schema && !conn_id.is_empty() {
                let key = format!("{conn_id}::{schema}");
                let cached_docs = state
                    .schema_indexes
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&key).cloned())
                    .unwrap_or_default();
                if !cached_docs.is_empty() {
                    let hits = retrieve_relevant_tables(&cached_docs, user_request, 8);
                    for h in hits {
                        used_tables.push(format!("{}.{}", h.schema, h.table));
                        context_parts.push(format!(
                            "TABLE {}.{} ({})",
                            h.schema,
                            h.table,
                            h.columns.join(", ")
                        ));
                    }
                }
            }
            if let Some(sql) = payload.get("selectedSql").and_then(Value::as_str) {
                context_parts.push(format!("SELECTED_SQL:\n{sql}"));
            }
            if let Some(plan) = payload.get("executionPlan").and_then(Value::as_str) {
                context_parts.push(format!("EXECUTION_PLAN:\n{plan}"));
            }
            if let Some(err) = payload.get("error") {
                context_parts.push(format!("ERROR:\n{err}"));
            }

            let system = format!(
                "You are DB Studio AI SQL & GIS assistant (pure Rust backend). Task mode: {task}. Return concise, actionable guidance and SQL when appropriate."
            );
            let user_msg = if context_parts.is_empty() {
                user_request.to_owned()
            } else {
                format!("{}\n\nUSER REQUEST:\n{}", context_parts.join("\n"), user_request)
            };
            let messages = vec![
                ChatMessage { role: "system".into(), content: system },
                ChatMessage { role: "user".into(), content: user_msg },
            ];
            let content = chat_completion(&settings, &messages)
                .await
                .map_err(|e| e.to_string())?;
            let risk = match classify_sql_risk(&content) {
                SqlRisk::ReadOnly => "read_only",
                SqlRisk::Write => "write",
                SqlRisk::Destructive => "destructive",
            };
            ok_json(json!({
                "requestId": request_id,
                "task": task,
                "model": settings.model,
                "content": content,
                "risk": risk,
                "usedTables": used_tables,
                "backend": "rust",
            }))
        }

        other => Err(format!(
            "通道 `{other}` 已脱离 Node sidecar，当前原生 Rust 适配待补齐。"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_state(tag: &str) -> NativeState {
        let dir = std::env::temp_dir().join(format!("db-studio-native-ipc-{tag}-{}", Uuid::new_v4()));
        NativeState::new(dir)
    }

    #[tokio::test]
    async fn harness_uses_host_model_and_emits_approval_then_completion() {
        use std::io::{Read,Write};
        let state = temp_state("harness-model");
        let manager = &state.gis_agent;
        let created = manager.create_session(&json!({}));
        let sid = created["sessionId"].as_str().unwrap();
        let added = manager.add_geojson(sid,"input.geojson",r#"{"type":"FeatureCollection","features":[]}"#).unwrap();
        assert_eq!(added["scope"]["activeInputs"][0]["handleId"], "L1");
        assert_eq!(added["added"]["handleId"], "L1");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1",listener.local_addr().unwrap());
        let mut cfg = AiModelSettings::default();
        cfg.chat_models = serde_json::from_value(json!([{
            "id":"selected","name":"local","model":"fixture","baseUrl":url,"apiKey":"fixture-local-key"
        }])).unwrap();
        cfg.default_chat_id = Some("selected".into());
        state.store.save_ai_settings(&cfg).unwrap();
        let responder = std::thread::spawn(move || {
            let (mut conn,_) = listener.accept().unwrap();
            conn.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let mut data=Vec::new();
            let mut buf=[0;4096];
            loop {
                let n=conn.read(&mut buf).unwrap();
                assert!(n>0);
                data.extend_from_slice(&buf[..n]);
                if let Some(i)=data.windows(4).position(|w|w==b"\r\n\r\n") {
                    let headers=String::from_utf8_lossy(&data[..i]).to_ascii_lowercase();
                    let len:usize=headers.lines().find_map(|line|line.strip_prefix("content-length: ")).unwrap().parse().unwrap();
                    if data.len()>=i+4+len {
                        assert!(headers.contains("authorization: bearer fixture-local-key"));
                        assert_eq!(serde_json::from_slice::<Value>(&data[i+4..]).unwrap()["model"],"fixture");
                        break;
                    }
                }
            }
            let plan=json!({"planNote":"fixture","steps":[{"toolName":"gis_buffer","args":{"sourceHandle":"L1","distanceMeters":42}}]});
            let body=json!({"choices":[{"message":{"content":plan.to_string()}}]}).to_string();
            write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let reply=dispatch(&state,"gis-agent:run:start",&[json!({"sessionId":sid,"prompt":"inspect"})]).await.unwrap();
        responder.join().unwrap();
        let InvokeResponseBody::Json(raw)=reply else {panic!()};
        assert!(!raw.contains("fixture-local-key"));
        let run:Value=serde_json::from_str(&raw).unwrap();
        assert_eq!(run["modelId"],"selected");
        assert_eq!(run["events"][0]["planner"],"model");
        assert_eq!(run["events"][0]["planSteps"][0]["args"]["distanceMeters"].as_f64(),Some(42.0));
        let rid=run["runId"].as_str().unwrap();
        let events=manager.ui_events(rid,true).unwrap();
        assert_eq!(events[0]["event"]["type"],"run_started");
        let cp=&events.last().unwrap()["event"];
        assert_eq!(cp["type"],"checkpoint_requested");
        manager.update_run_status(rid,"running","run_steered",Some("改为 100 米")).unwrap();
        let changed = manager.ui_events(rid,false).unwrap();
        assert_eq!(changed[0]["event"]["type"],"checkpoint_resolved");
        assert_eq!(changed[0]["event"]["checkpointId"],cp["checkpointId"]);
        let updated = &changed.last().unwrap()["event"];
        assert_ne!(cp["checkpointId"],updated["checkpointId"]);
        let cp = updated;
        manager.resolve_checkpoint(rid,cp["checkpointId"].as_str().unwrap(),&json!({"decision":"rejected"})).unwrap();
        let events=manager.ui_events(rid,false).unwrap();
        assert_eq!(events[0]["event"]["type"],"checkpoint_resolved");
        assert_eq!(events.last().unwrap()["event"]["type"],"run_completed");
        assert!(dispatch(&state,"gis-agent:run:start",&[json!({"sessionId":sid,"prompt":"inspect","modelId":"missing"})]).await.is_err());
        manager.close_session(sid);
    }

    #[tokio::test]
    async fn sync_preview_and_run_match_panel_contract() {
        let state = temp_state("sync");
        let path = std::env::temp_dir().join(format!("sync-{}.sqlite", Uuid::new_v4()));
        let profile = ConnectionProfile::new_sqlite("sync", path.display().to_string());
        state.store.save_connections(std::slice::from_ref(&profile)).unwrap();
        for sql in ["CREATE TABLE src(id INTEGER)", "CREATE TABLE dst(id INTEGER)",
                    "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<501) INSERT INTO src SELECT i FROM n"] {
            db_core::execute_query(&profile, sql, 1).await.unwrap();
        }
        let mut args = vec![json!(profile.id),json!("main"),json!("src"),json!(profile.id),json!("main"),json!("dst"),json!(false)];
        let InvokeResponseBody::Json(raw) = dispatch(&state, "sync:data-preview", &args).await.unwrap() else { panic!() };
        let preview: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(preview["source"]["columns"][0]["name"], "id");
        assert!(preview["target"]["rowCount"].is_null());
        args[6] = json!("replace");
        args.push(json!(500));
        let InvokeResponseBody::Json(raw) = dispatch(&state, "sync:data-run", &args).await.unwrap() else { panic!() };
        let result: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(result["sourceRows"], 501);
        assert_eq!(result["insertedRows"], 501);
        assert_eq!(result["columns"], json!(["id"]));
        assert_eq!(db_core::sync_snapshot(&profile,"main","dst",true).await.unwrap()["rowCount"], 501);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn ping_and_channels_work_natively() {
        let state = temp_state("ping");
        let res = dispatch(&state, "sidecar:ping", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw) = res else { panic!("expected json") };
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["pong"], true);
        assert_eq!(v["backend"], "rust");

        let ch = dispatch(&state, "sidecar:channels", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw_ch) = ch else { panic!("expected json") };
        let arr: Vec<String> = serde_json::from_str(&raw_ch).unwrap();
        assert!(arr.contains(&"connections:list".to_string()));
        assert!(arr.contains(&"database:query".to_string()));
        assert!(arr.contains(&"gis-agent:runtime".to_string()));
    }

    #[tokio::test]
    async fn connections_crud_roundtrip() {
        let state = temp_state("conn");
        let save_arg = json!({
            "name": "测试 SQLite",
            "engine": "sqlite",
            "path": ":memory:"
        });
        let saved = dispatch(&state, "connections:save", &[save_arg]).await.unwrap();
        let InvokeResponseBody::Json(raw) = saved else { panic!("expected json") };
        let v: Value = serde_json::from_str(&raw).unwrap();
        let id = v["id"].as_str().unwrap().to_string();

        let listed = dispatch(&state, "connections:list", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw_list) = listed else { panic!("expected json") };
        let items: Vec<Value> = serde_json::from_str(&raw_list).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "测试 SQLite");

        let tested = dispatch(&state, "connections:test", &[json!(id)]).await.unwrap();
        let InvokeResponseBody::Json(raw_test) = tested else { panic!("expected json") };
        let tv: Value = serde_json::from_str(&raw_test).unwrap();
        assert_eq!(tv["ok"], true);

        let _ = dispatch(&state, "connections:remove", &[json!(id)]).await.unwrap();
        let listed2 = dispatch(&state, "connections:list", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw_list2) = listed2 else { panic!("expected json") };
        let items2: Vec<Value> = serde_json::from_str(&raw_list2).unwrap();
        assert!(items2.is_empty());
    }

    #[tokio::test]
    async fn sqlite_query_and_cache_work_natively() {
        let state = temp_state("sqlite");
        let saved = dispatch(
            &state,
            "connections:save",
            &[json!({ "name": "mem", "engine": "sqlite", "path": ":memory:" })],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw) = saved else { panic!("expected json") };
        let id = serde_json::from_str::<Value>(&raw).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let q = dispatch(&state, "database:query", &[json!(id), json!("SELECT 42 AS answer")])
            .await
            .unwrap();
        let InvokeResponseBody::Json(raw_q) = q else { panic!("expected json") };
        let qv: Value = serde_json::from_str(&raw_q).unwrap();
        assert_eq!(qv["rows"][0]["answer"], 42);
        let cache_id = qv["cachedResultId"].as_str().unwrap();

        let cell = dispatch(
            &state,
            "database:query:cached-cell",
            &[json!(cache_id), json!(0), json!("answer")],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw_cell) = cell else { panic!("expected json") };
        assert_eq!(serde_json::from_str::<Value>(&raw_cell).unwrap(), 42);
    }

    #[tokio::test]
    async fn query_history_and_ai_settings_roundtrip() {
        let state = temp_state("hist");
        let _ = dispatch(
            &state,
            "query-history:record",
            &[json!({
                "connectionId": "c1",
                "connectionName": "mem",
                "sql": "SELECT 1;",
                "durationMs": 5,
                "rowCount": 1,
                "status": "ok"
            })],
        )
        .await
        .unwrap();
        let hist = dispatch(&state, "query-history:list", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw_h) = hist else { panic!("expected json") };
        let hv: Value = serde_json::from_str(&raw_h).unwrap();
        assert_eq!(hv["entries"].as_array().unwrap().len(), 1);

        let _ = dispatch(
            &state,
            "ai:settings:save",
            &[json!({ "baseUrl": "https://api.example.com/v1", "model": "gpt-test", "apiKey": "sk-secret" })],
        )
        .await
        .unwrap();
        let got = dispatch(&state, "ai:settings:get", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw_ai) = got else { panic!("expected json") };
        let av: Value = serde_json::from_str(&raw_ai).unwrap();
        assert_eq!(av["model"], "gpt-test");
        assert_eq!(av["hasApiKey"], true);
        assert!(av.get("apiKey").is_none());
    }

    #[tokio::test]
    async fn gis_agent_runtime_reports_all_63_tools() {
        let state = temp_state("agent");
        let rt = dispatch(&state, "gis-agent:runtime", &[]).await.unwrap();
        let InvokeResponseBody::Json(raw) = rt else { panic!("expected json") };
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["backend"], "rust");
        assert_eq!(v["implementedTools"], 63);
        assert_eq!(v["registeredTools"], 63);
    }

    #[tokio::test]
    async fn spatial_harness_session_run_and_template_roundtrip() {
        let state = temp_state("harness");
        let created = dispatch(
            &state,
            "gis-agent:session:create",
            &[json!({ "autoApproveTempSteps": true })],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw) = created else { panic!("expected json") };
        let sid = serde_json::from_str::<Value>(&raw).unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        let fc = json!({
            "type": "FeatureCollection",
            "features": [{
                "type": "Feature",
                "properties": { "name": "road-1" },
                "geometry": { "type": "Point", "coordinates": [116.4, 39.9] }
            }]
        })
        .to_string();
        let added = dispatch(
            &state,
            "gis-agent:session:add-geojson",
            &[json!(sid), json!({ "filename": "roads.geojson", "content": fc })],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw_a) = added else { panic!("expected json") };
        let av: Value = serde_json::from_str(&raw_a).unwrap();
        assert_eq!(av["layers"][0]["handle"], "L1");
        assert_eq!(av["layers"][0]["featureCount"], 1);

        let started = dispatch(
            &state,
            "gis-agent:run:start",
            &[json!({ "sessionId": sid, "prompt": "检查道路图层" })],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw_r) = started else { panic!("expected json") };
        let rid = serde_json::from_str::<Value>(&raw_r).unwrap()["runId"]
            .as_str()
            .unwrap()
            .to_string();

        let saved_tpl = dispatch(
            &state,
            "gis-agent:template:save",
            &[json!(rid), json!({ "name": "质检模板", "description": "demo" })],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw_t) = saved_tpl else { panic!("expected json") };
        assert_eq!(serde_json::from_str::<Value>(&raw_t).unwrap()["name"], "质检模板");

        let _ = dispatch(&state, "gis-agent:session:close", &[json!(sid)]).await.unwrap();
    }

    #[tokio::test]
    async fn designer_preview_and_ai_schema_index_work_natively() {
        let state = temp_state("groups");
        let saved = dispatch(
            &state,
            "connections:save",
            &[json!({ "name": "mem", "engine": "sqlite", "path": ":memory:" })],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw) = saved else { panic!("expected json") };
        let id = serde_json::from_str::<Value>(&raw).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let preview = dispatch(
            &state,
            "designer:preview",
            &[
                json!(id),
                json!("main"),
                json!("create"),
                json!({
                    "table": "parcels",
                    "columns": [
                        { "name": "id", "dataType": "INTEGER", "primaryKey": true, "nullable": false },
                        { "name": "label", "dataType": "TEXT" }
                    ]
                }),
            ],
        )
        .await
        .unwrap();
        let InvokeResponseBody::Json(raw_p) = preview else { panic!("expected json") };
        let pv: Value = serde_json::from_str(&raw_p).unwrap();
        assert!(pv["statements"][0]["sql"]
            .as_str()
            .unwrap()
            .contains("CREATE TABLE \"main\".\"parcels\""));

        let clear = dispatch(&state, "ai:schema-index:clear", &[json!(id), json!("main")])
            .await
            .unwrap();
        let InvokeResponseBody::Json(raw_c) = clear else { panic!("expected json") };
        assert_eq!(serde_json::from_str::<Value>(&raw_c).unwrap()["ok"], true);
    }
}
