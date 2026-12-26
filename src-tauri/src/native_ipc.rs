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

use chrono::Utc;
use db_core::QueryResult;
use gis_agent::{all_tool_descriptors, implemented_tool_descriptors, RiskLevel};
use serde_json::{json, Value};
use storage_core::{
    AiModelSettings, AutomationTask, BasemapConfig, BiChartConfig, ConnectionProfile, LocalStore,
    QueryHistoryEntry, QueryHistoryStore,
};
use tauri::ipc::InvokeResponseBody;
use tauri::{AppHandle, Manager};
use uuid::Uuid;

/// Conservative WebView2 row limit per AGENTS.md dual-edition threshold rules.
pub const WEB_PREVIEW_MAX_ROWS: usize = 1_000;
const MAX_CACHED_RESULTS: usize = 32;

pub type NativeReply = Result<InvokeResponseBody, String>;

pub struct NativeState {
    pub store: Arc<LocalStore>,
    active_queries: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    cached_results: Mutex<HashMap<String, QueryResult>>,
}

impl NativeState {
    pub fn new(config_dir: PathBuf) -> Self {
        let store = LocalStore::open(config_dir)
            .unwrap_or_else(|_| LocalStore::open(LocalStore::default_dir()).expect("open local store"));
        Self {
            store: Arc::new(store),
            active_queries: Mutex::new(HashMap::new()),
            cached_results: Mutex::new(HashMap::new()),
        }
    }

    fn find_connection(&self, id: &str) -> Result<ConnectionProfile, String> {
        let items = self.store.load_connections().map_err(|e| e.to_string())?;
        items
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| format!("未找到数据库连接：{id}"))
    }

    fn cache_result(&self, result: &QueryResult) -> String {
        let id = Uuid::new_v4().to_string();
        if let Ok(mut map) = self.cached_results.lock() {
            if map.len() >= MAX_CACHED_RESULTS {
                if let Some(first_key) = map.keys().next().cloned() {
                    map.remove(&first_key);
                }
            }
            map.insert(id.clone(), result.clone());
        }
        id
    }
}

fn ok_json(value: Value) -> NativeReply {
    Ok(InvokeResponseBody::Json(value.to_string()))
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
        "connections:duplicate",
        "connections:test",
        "connections:test-draft",
        "database:databases",
        "database:schemas",
        "database:tables",
        "database:columns",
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
        "basemaps:list",
        "basemaps:save",
        "automation:list",
        "automation:save",
        "automation:remove",
        "bi:list",
        "bi:save",
        "bi:remove",
        "audit:list",
        "gis-agent:runtime",
    ]
}

fn redact_ai_settings(settings: &AiModelSettings) -> Value {
    json!({
        "baseUrl": settings.base_url,
        "model": settings.model,
        "hasApiKey": !settings.api_key.trim().is_empty(),
        "temperature": settings.temperature,
        "maxOutputTokens": settings.max_output_tokens,
        "timeoutMs": settings.timeout_ms,
        "chatModels": settings.chat_models,
        "defaultChatId": settings.default_chat_id,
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
    let state = app.state::<NativeState>();
    dispatch(&state, channel, args).await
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
            let dbs = match profile.database.clone() {
                Some(db) if !db.is_empty() => vec![db],
                _ => vec!["main".to_string()],
            };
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
            let schema = args.get(1).and_then(Value::as_str).unwrap_or("public");
            let limit = args
                .get(2)
                .and_then(|v| v.get("limit"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(WEB_PREVIEW_MAX_ROWS);
            let profile = state.find_connection(id)?;
            let tables = db_core::list_tables(&profile, schema, limit)
                .await
                .map_err(|e| e.to_string())?;
            ok_json(serde_json::to_value(tables).map_err(|e| e.to_string())?)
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
                db_core::execute_query(&profile, &sql_owned, WEB_PREVIEW_MAX_ROWS).await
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
                .map_err(|_| "查询已取消。".to_string())?
                .map_err(|e| e.to_string())?;
            let cache_id = state.cache_result(&res);
            let mut val = serde_json::to_value(&res).map_err(|e| e.to_string())?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("cachedResultId".into(), Value::String(cache_id));
            }
            ok_json(val)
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
                Some(r) => ok_json(serde_json::to_value(r).map_err(|e| e.to_string())?),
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
            if let Some(v) = input.get("baseUrl").and_then(Value::as_str) {
                settings.base_url = v.to_owned();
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

        // ---------------- BI Charts ----------------
        "bi:list" => {
            let items = state.store.load_bi_charts().unwrap_or_default();
            ok_json(serde_json::to_value(items).map_err(|e| e.to_string())?)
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
            let all = all_tool_descriptors();
            let implemented = implemented_tool_descriptors();
            let l1 = implemented.iter().filter(|t| t.risk == RiskLevel::L1).count();
            let l2 = implemented.iter().filter(|t| t.risk == RiskLevel::L2).count();
            let l3 = implemented.iter().filter(|t| t.risk == RiskLevel::L3).count();
            ok_json(json!({
                "backend": "rust",
                "mode": "in-process",
                "registeredTools": all.len(),
                "implementedTools": implemented.len(),
                "riskBreakdown": { "L1": l1, "L2": l2, "L3": l3 },
                "tools": implemented,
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
}
