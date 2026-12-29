//! Pure-Rust in-process Spatial Harness session/run/template manager for the Web edition.
//!
//! Backed directly by `crates/gis-agent` (`all_tool_descriptors`, `harness::SpatialHarnessState`,
//! `harness::evaluate_preflight_guardrails`, `harness::build_spatial_manifest`) and `crates/gis-core`.

use gis_agent::host::{ModelHost, PlanningHost};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use gis_agent::harness::{evaluate_preflight_guardrails, GuardrailAction, HarnessEvent};
use gis_agent::{all_tool_descriptors, AgentSession, PlanStepStatus, RiskLevel};
use gis_core::gdal_ffi::{gdal_preview_attributes, GdalPreviewRequest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

const PANEL_MAX_BYTES: usize = 8 * 1024 * 1024;

// Count escaped JSON bytes before cloning cached features. Stop as soon as the
// next feature cannot fit, even if it contains a single enormous property.
fn feature_prefix(features: &[Value], limit: usize) -> usize {
    struct Remaining(usize);
    impl std::io::Write for Remaining {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(std::io::ErrorKind::WriteZero)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut budget = Remaining(limit.saturating_sub(2));
    for (i, feature) in features.iter().enumerate() {
        if i > 0 {
            if budget.0 == 0 {
                return i;
            }
            budget.0 -= 1;
        }
        if serde_json::to_writer(&mut budget, feature).is_err() {
            return i;
        }
    }
    features.len()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerEntry {
    pub handle: String,
    pub name: String,
    pub path: Option<String>,
    pub source_type: String,
    pub feature_count: usize,
    pub crs: Option<String>,
    pub fields: Vec<String>,
    pub geometry_type: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionAuth {
    pub connection_id: String,
    pub mode: String,
    pub allowed_schemas: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    pub session_id: String,
    pub layers: Vec<LayerEntry>,
    pub authorized_connections: HashMap<String, ConnectionAuth>,
    pub allowed_output_dir: Option<String>,
    pub allow_overwrite: bool,
    pub auto_approve_temp_steps: bool,
    pub created_at: String,
    #[serde(skip)]
    geo_cache: HashMap<String, Value>,
    #[serde(skip)]
    pub agent: AgentSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunState {
    pub run_id: String,
    pub session_id: String,
    pub prompt: String,
    pub model_id: Option<String>,
    pub auto_approve_temp_steps: bool,
    pub status: String,
    pub events: Vec<Value>,
    pub checkpoints: Vec<Value>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub source_run_id: String,
    pub steps: Vec<gis_agent::TemplateStep>,
    pub step_count: usize,
    pub input_handles: Vec<String>,
    pub outputs: Vec<String>,
    pub created_at: String,
}

type SessionSlot = Arc<Mutex<Option<SessionState>>>;

struct PlannedRun {
    session_key: String,
    previous_run: Option<String>,
    input_count: usize,
    draft: gis_agent::ModelPlanDraft,
    model_id: Option<String>,
}

pub struct NativeGisAgentManager {
    sessions: Mutex<HashMap<String, SessionSlot>>,
    runs: Mutex<HashMap<String, RunState>>,
    templates: Mutex<HashMap<String, HarnessTemplate>>,
}

impl NativeGisAgentManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            templates: Mutex::new(HashMap::new()),
        }
    }

    pub fn create_session(&self, opts: &Value) -> Value {
        let session_id = opts
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("gs-{}", Uuid::new_v4().simple()));
        let mut authorized_connections = HashMap::new();
        if let Some(obj) = opts.get("authorizedConnections").and_then(Value::as_object) {
            for (cid, v) in obj {
                authorized_connections.insert(
                    cid.clone(),
                    ConnectionAuth {
                        connection_id: cid.clone(),
                        mode: v
                            .get("mode")
                            .and_then(Value::as_str)
                            .unwrap_or("read_only")
                            .to_owned(),
                        allowed_schemas: v
                            .get("allowedSchemas")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    },
                );
            }
        }
        let mut session = SessionState {
            session_id: session_id.clone(),
            layers: Vec::new(),
            authorized_connections,
            allowed_output_dir: opts
                .get("allowedOutputDir")
                .and_then(Value::as_str)
                .map(str::to_owned),
            allow_overwrite: opts
                .get("allowOverwrite")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            auto_approve_temp_steps: opts
                .get("autoApproveTempSteps")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            created_at: Utc::now().to_rfc3339(),
            geo_cache: HashMap::new(),
            agent: AgentSession::new(),
        };
        if let Some(files) = opts.get("files").and_then(Value::as_array) {
            self.push_files_into_session(&mut session, files);
        }
        let snapshot = session_to_json(&session);
        let previous = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut map| map.insert(session_id, Arc::new(Mutex::new(Some(session)))));
        if let Some(slot) = previous {
            self.dispose_slot(slot);
        }
        snapshot
    }

    // The global map only protects membership. GDAL operations lock one session.
    fn slot(&self, id: &str) -> Result<SessionSlot, String> {
        self.sessions
            .lock()
            .map_err(|e| e.to_string())?
            .get(id)
            .cloned()
            .ok_or_else(|| format!("未找到会话：{id}"))
    }

    fn dispose_slot(&self, slot: SessionSlot) {
        if let Ok(mut guard) = slot.lock() {
            if let Some(session) = guard.take() {
                self.dispose_session(session);
            }
        }
    }

    fn push_files_into_session(&self, session: &mut SessionState, files: &[Value]) {
        for item in files {
            let (path_str, layer_name) = match item {
                Value::String(s) => (s.clone(), None),
                Value::Object(o) => (
                    o.get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    o.get("layerName")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                ),
                _ => continue,
            };
            if path_str.is_empty() {
                continue;
            }
            let p = PathBuf::from(&path_str);
            let display_name = layer_name.unwrap_or_else(|| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("layer")
                    .to_owned()
            });
            let registered = register_input(session, path_str.clone(), display_name.clone());
            let handle = registered.id;
            let fields = session
                .agent
                .harness
                .manifests
                .get(&handle)
                .map(|m| m.fields.iter().map(|f| f.name.clone()).collect())
                .unwrap_or_default();
            let feature_count = registered.feature_count.unwrap_or_default();
            let crs = registered.crs;
            let geometry_type = registered.geometry_type;
            session.layers.push(LayerEntry {
                handle,
                name: display_name,
                path: Some(path_str),
                source_type: "file".to_owned(),
                feature_count,
                crs,
                fields,
                geometry_type,
                created_at: Utc::now().to_rfc3339(),
            });
        }
        session.agent.harness.refresh_cross_layer_warnings();
    }

    pub fn add_files(&self, session_id: &str, files: &[Value]) -> Result<Value, String> {
        let slot = self.slot(session_id)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        let before = session.layers.len();
        self.push_files_into_session(session, files);
        let mut snapshot = session_to_json(session);
        snapshot["added"] = json!(session.layers[before..]
            .iter()
            .map(public_input)
            .collect::<Vec<_>>());
        Ok(snapshot)
    }

    pub fn add_geojson(
        &self,
        session_id: &str,
        filename: &str,
        content: &str,
    ) -> Result<Value, String> {
        let parsed: Value =
            serde_json::from_str(content).map_err(|e| format!("GeoJSON 解析失败：{e}"))?;
        let features = parsed
            .get("features")
            .and_then(Value::as_array)
            .ok_or("GeoJSON 缺少 features 数组")?;
        let feature_count = features.len();
        let fields: Vec<String> = features
            .first()
            .and_then(|f| f.get("properties"))
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        let geometry_type = features
            .first()
            .and_then(|f| f.get("geometry"))
            .and_then(|g| g.get("type"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        let slot = self.slot(session_id)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        let name = PathBuf::from(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename)
            .to_owned();
        let dir = PathBuf::from(&session.agent.temp_dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let temp_path = dir.join(format!("input-{}.geojson", Uuid::new_v4()));
        if let Err(e) = std::fs::write(&temp_path, content) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(e.to_string());
        }
        let registered = register_input(
            session,
            temp_path.to_string_lossy().into_owned(),
            name.clone(),
        );
        let handle = registered.id;
        session.geo_cache.insert(handle.clone(), parsed);
        session.agent.harness.refresh_cross_layer_warnings();
        session.layers.push(LayerEntry {
            handle,
            name,
            path: Some(temp_path.to_string_lossy().into_owned()),
            source_type: "geojson".to_owned(),
            feature_count,
            crs: Some("EPSG:4326".to_owned()),
            fields,
            geometry_type,
            created_at: Utc::now().to_rfc3339(),
        });
        let mut snapshot = session_to_json(session);
        snapshot["added"] = session
            .layers
            .last()
            .map(public_input)
            .unwrap_or(Value::Null);
        Ok(snapshot)
    }

    pub fn add_postgis_table(&self, session_id: &str, opts: &Value) -> Result<Value, String> {
        let connection_id = opts
            .get("connectionId")
            .and_then(Value::as_str)
            .ok_or("缺少 connectionId")?;
        let schema = opts
            .get("schema")
            .and_then(Value::as_str)
            .unwrap_or("public");
        let table = opts
            .get("tableName")
            .and_then(Value::as_str)
            .ok_or("缺少 tableName")?;
        let slot = self.slot(session_id)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        let handle = format!("L{}", session.layers.len() + 1);
        session.layers.push(LayerEntry {
            handle,
            name: format!("{schema}.{table}"),
            path: Some(format!("postgis://{connection_id}/{schema}/{table}")),
            source_type: "postgis".to_owned(),
            feature_count: 0,
            crs: None,
            fields: Vec::new(),
            geometry_type: None,
            created_at: Utc::now().to_rfc3339(),
        });
        let mut snapshot = session_to_json(session);
        snapshot["added"] = session
            .layers
            .last()
            .map(public_input)
            .unwrap_or(Value::Null);
        Ok(snapshot)
    }

    pub fn authorize_connection(&self, session_id: &str, opts: &Value) -> Result<Value, String> {
        let cid = opts
            .get("connectionId")
            .and_then(Value::as_str)
            .ok_or("缺少 connectionId")?;
        let mode = opts
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("read_only");
        let allowed_schemas = opts
            .get("allowedSchemas")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let slot = self.slot(session_id)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        session.authorized_connections.insert(
            cid.to_owned(),
            ConnectionAuth {
                connection_id: cid.to_owned(),
                mode: mode.to_owned(),
                allowed_schemas,
            },
        );
        Ok(session_to_json(session))
    }

    pub fn revoke_connection(
        &self,
        session_id: &str,
        connection_id: &str,
    ) -> Result<Value, String> {
        let slot = self.slot(session_id)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        session.authorized_connections.remove(connection_id);
        Ok(session_to_json(session))
    }

    pub fn preview_layer(
        &self,
        session_id: &str,
        handle: &str,
        limit: usize,
    ) -> Result<Value, String> {
        let path = {
            let slot = self.slot(session_id)?;
            let guard = slot.lock().map_err(|e| e.to_string())?;
            let session = guard.as_ref().ok_or("会话已关闭")?;
            if let Some(fc) = session.geo_cache.get(handle) {
                let mut out = serde_json::Map::new();
                for (key, value) in fc.as_object().ok_or("无效的 GeoJSON")? {
                    let v = if key == "features" {
                        let rows = value.as_array().ok_or("无效的 features")?;
                        let requested = &rows[..rows.len().min(limit).min(1_000)];
                        let kept = feature_prefix(requested, PANEL_MAX_BYTES);
                        if kept < requested.len() {
                            out.insert("truncatedByBytes".into(), json!(true));
                        }
                        Value::Array(requested[..kept].to_vec())
                    } else {
                        value.clone()
                    };
                    out.insert(key.clone(), v);
                }
                return Ok(Value::Object(out));
            }
            session
                .layers
                .iter()
                .find(|l| l.handle == handle)
                .and_then(|l| l.path.clone())
                .or_else(|| {
                    session
                        .agent
                        .handles
                        .get(handle)
                        .filter(|h| h.is_temp)
                        .map(|h| h.path.clone())
                })
                .ok_or_else(|| format!("未找到图层句柄：{handle}"))?
        };
        let req = GdalPreviewRequest {
            path,
            layer_name: String::new(),
            limit: limit.min(1_000),
            max_bytes: Some(PANEL_MAX_BYTES),
            open_options: Vec::new(),
            gdal_bin: None,
            env: Default::default(),
        };
        let preview = gdal_preview_attributes(&req).map_err(|e| e.to_string())?;
        serde_json::to_value(preview).map_err(|e| e.to_string())
    }

    pub fn preview_for_panel(&self, sid: &str, id: &str, limit: usize) -> Result<Value, String> {
        let mut raw = self.preview_layer(sid, id, limit)?;
        let slot = self.slot(sid)?;
        let guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("会话已关闭")?;
        let (handle, path) = if let Some(layer) = session.layers.iter().find(|l| l.handle == id) {
            (public_input(layer), layer.path.clone().unwrap_or_default())
        } else {
            let h = session.agent.handles.get(id).ok_or("图层不存在")?;
            (public_temp(h), h.path.clone())
        };
        let mut features = match raw["features"].take() {
            Value::Array(rows) => rows,
            _ => {
                let Value::Array(rows) = raw["rows"].take() else {
                    return Err("图层无属性数据".into());
                };
                let Value::Array(geometries) = raw["geometries"].take() else {
                    return Err("图层无几何数据".into());
                };
                rows.into_iter()
                    .zip(geometries)
                    .map(|(properties, geometry)| {
                        let mut feature = json!({"type":"Feature"});
                        feature["properties"] = properties;
                        feature["geometry"] = geometry;
                        feature
                    })
                    .collect()
            }
        };
        let mut warnings = Vec::new();
        let before = features.len();
        let kept = if raw["type"] == "FeatureCollection" {
            before // Cached GeoJSON was bounded before cloning.
        } else {
            feature_prefix(&features, PANEL_MAX_BYTES)
        };
        features.truncate(kept);
        let count = handle["metadata"]["featureCount"]
            .as_u64()
            .unwrap_or_default() as usize;
        if kept < before || kept < count || raw["truncatedByBytes"] == true {
            warnings.push(format!("预览仅显示 {kept} 个要素，已达到行数或字节限制"));
        }
        let mut out = json!({"kind":"vector","handle":handle,"path":path,
            "directory":std::path::Path::new(&path).parent().unwrap_or_else(||std::path::Path::new("")).to_string_lossy(),
            "vectorPreview":{"layer":handle["displayName"],"fields":handle["metadata"]["fields"],
                 "featureCount":count,"warnings":warnings}});
        out["vectorPreview"]["features"] = Value::Array(features);
        Ok(out)
    }

    pub fn export_layer(&self, session_id: &str, handle: &str) -> Result<Value, String> {
        let slot = self.slot(session_id)?;
        let guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("会话已关闭")?;
        if let Some(fc) = session.geo_cache.get(handle) {
            return Ok(json!({ "ok": true, "handle": handle, "geojson": fc }));
        }
        if let Some(layer) = session
            .agent
            .handles
            .get(handle)
            .filter(|h| h.is_temp && std::path::Path::new(&h.path).is_file())
        {
            return Ok(json!({"ok":true,"handle":handle,"path":layer.path}));
        }
        let layer = session
            .layers
            .iter()
            .find(|l| l.handle == handle)
            .ok_or_else(|| format!("未找到图层句柄：{handle}"))?;
        Ok(json!({ "ok": true, "handle": handle, "path": layer.path }))
    }

    pub fn get_session(&self, session_id: &str) -> Result<Value, String> {
        let slot = self.slot(session_id)?;
        let guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("会话已关闭")?;
        Ok(session_to_json(session))
    }

    fn dispose_session(&self, session: SessionState) {
        if let Some(id) = session
            .agent
            .run_id
            .as_ref()
            .filter(|_| session.agent.running)
        {
            if let Ok(mut runs) = self.runs.lock() {
                if let Some(run) = runs.get_mut(id) {
                    run.status = "aborted".into();
                    run.checkpoints.clear();
                    run.updated_at = Utc::now().to_rfc3339();
                    run.events.push(json!({
                        "id": Uuid::new_v4().to_string(), "type": "run_aborted",
                        "runId": id, "note": "会话已关闭", "timestamp": run.updated_at
                    }));
                }
            }
        }
        cleanup_inputs(session);
    }

    pub fn close_session(&self, session_id: &str) -> Value {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(session_id));
        if let Some(slot) = removed {
            self.dispose_slot(slot);
        }
        json!({ "ok": true, "closed": session_id })
    }

    pub async fn start_embedded(
        &self,
        opts: &Value,
        settings: &storage_core::AiModelSettings,
    ) -> Result<Value, String> {
        let requested = opts.get("modelId").and_then(Value::as_str);
        let Some(host) = ModelHost::embedded(settings, requested)? else {
            return self.start_run(opts);
        };
        self.run_react_with_host(opts, &host, host.id.clone()).await
    }

    async fn run_react_with_host(
        &self,
        opts: &Value,
        host: &ModelHost,
        model_id: Option<String>,
    ) -> Result<Value, String> {
        let sid = opts["sessionId"].as_str().ok_or("缺少 sessionId")?;
        let prompt = opts["prompt"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("缺少 prompt")?;
        let auto = opts
            .get("autoApproveAllSteps")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let now = Utc::now().to_rfc3339();
        let (run_id, temp, context_summary, preflight_blocked) = {
            let slot = self.slot(sid)?;
            let mut guard = slot.lock().map_err(|e| e.to_string())?;
            let session = guard.as_mut().ok_or("会话已关闭")?;
            let agent = &mut session.agent;
            if agent.running {
                return Err("当前运行尚未结束，请先完成审批或中止运行".into());
            }
            if agent.handles.is_empty() {
                return Err("请先添加可执行的输入图层".into());
            }
            let context_summary = agent.harness.build_prompt_context();
            let refs: Vec<_> = agent.harness.manifests.values().collect();
            let preflight_blocked = evaluate_preflight_guardrails("gis_inspect", &refs)
                .iter()
                .any(|d| matches!(d.action, GuardrailAction::BlockWithHint));
            agent.begin_react_run(prompt)?;
            let run_id = agent.run_id.clone().ok_or("未生成运行 ID")?;
            let temp = opts
                .get("autoApproveTempSteps")
                .and_then(Value::as_bool)
                .unwrap_or(session.auto_approve_temp_steps);
            (run_id, temp, context_summary, preflight_blocked)
        };

        // Drive ReAct closed-loop without holding the session lock across LLM HTTP I/O.
        loop {
            let poll = {
                let slot = self.slot(sid)?;
                let mut guard = slot.lock().map_err(|e| e.to_string())?;
                let session = guard.as_mut().ok_or("会话已关闭")?;
                session
                    .agent
                    .poll_react(gis_agent::host::ExecutionHost::files(auto, temp))
            };
            match poll {
                gis_agent::react_loop::ReactPoll::NeedModelTurn {
                    run_id: turn_run_id,
                    messages,
                    tools,
                    ..
                } => {
                    let turn_res = host.react_turn(&messages, &tools).await;
                    let slot = self.slot(sid)?;
                    let mut guard = slot.lock().map_err(|e| e.to_string())?;
                    let session = guard.as_mut().ok_or("会话已关闭")?;
                    match turn_res {
                        Ok(resp) => {
                            if let Err(e) = session
                                .agent
                                .accept_react_model_turn(&turn_run_id, resp)
                            {
                                session.agent.abort_run(&e);
                                return Err(e);
                            }
                        }
                        Err(ai_core::AiError::UnsupportedTools(_)) => {
                            if !session.agent.switch_react_to_json_fallback(&turn_run_id) {
                                let msg = "模型不支持工具调用且降级模式已启用，停止运行。".to_string();
                                session.agent.abort_run(&msg);
                                return Err(msg);
                            }
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            session.agent.abort_run(&msg);
                            return Err(msg);
                        }
                    }
                }
                gis_agent::react_loop::ReactPoll::NeedToolStep { step_index, .. } => {
                    let slot = self.slot(sid)?;
                    let mut guard = slot.lock().map_err(|e| e.to_string())?;
                    let session = guard.as_mut().ok_or("会话已关闭")?;
                    session.agent.execute_react_step(
                        step_index,
                        gis_agent::host::ExecutionHost::files(auto, temp),
                    );
                }
                gis_agent::react_loop::ReactPoll::WaitingApproval
                | gis_agent::react_loop::ReactPoll::Completed { .. }
                | gis_agent::react_loop::ReactPoll::Exhausted { .. }
                | gis_agent::react_loop::ReactPoll::NotReact => break,
            }
        }

        let slot = self.slot(sid)?;
        let guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("会话已关闭")?;
        let agent = &session.agent;
        let status = run_status(agent);
        let all_tools = all_tool_descriptors();
        let l3_count = all_tools.iter().filter(|t| t.risk == RiskLevel::L3).count();
        let event = json!({
            "id": Uuid::new_v4().to_string(),
            "type": "run_started", "runId": run_id, "sessionId": sid,
            "planner": "react", "planNote": agent.last_plan_note,
            "timestamp": now,
            "backend": "rust",
            "prompt": prompt,
            "toolCount": all_tools.len(),
            "l3ToolCount": l3_count,
            "contextPreview": context_summary.chars().take(600).collect::<String>(),
            "preflightBlocked": preflight_blocked,
            "planSteps": agent.plan,
            "agentLogs": agent.logs,
            "finalAnswer": agent.react.final_answer,
            "planError": agent.react.exhausted_reason.as_deref().or_else(|| {
                agent
                    .plan
                    .iter()
                    .find(|s| s.status == PlanStepStatus::Failed && !s.recovered)
                    .and_then(|s| s.summary.as_deref())
            }),
        });
        let checkpoints = pending(agent);
        let run = RunState {
            run_id: run_id.clone(),
            session_id: sid.to_owned(),
            prompt: prompt.to_owned(),
            model_id,
            auto_approve_temp_steps: temp,
            status: status.to_owned(),
            events: vec![event],
            checkpoints,
            created_at: now.clone(),
            updated_at: now,
        };
        let out = serde_json::to_value(&run).map_err(|e| e.to_string())?;
        self.runs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(run_id, run);
        Ok(out)
    }

    async fn plan_with_host(
        &self,
        opts: &Value,
        host: &impl PlanningHost,
        model_id: Option<String>,
    ) -> Result<Value, String> {
        let sid = opts["sessionId"].as_str().ok_or("缺少 sessionId")?;
        let prompt = opts["prompt"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("缺少 prompt")?;
        let (session_key, previous_run, input_count, request) = {
            let slot = self.slot(sid)?;
            let guard = slot.lock().map_err(|e| e.to_string())?;
            let session = guard.as_ref().ok_or("会话已关闭")?;
            let agent = &session.agent;
            if agent.running {
                return Err("已有运行尚未结束".into());
            }
            if agent.handles.is_empty() {
                return Err("请先添加可执行的输入图层".into());
            }
            (
                agent.id.clone(),
                agent.run_id.clone(),
                session.layers.len(),
                agent.planning_request(prompt),
            )
        };
        // No session lock, credential or pending run is retained by the manager while awaiting I/O.
        let draft = host.plan(request).await?;
        self.start_prepared(
            opts,
            Some(PlannedRun {
                session_key,
                previous_run,
                input_count,
                draft,
                model_id,
            }),
            None,
        )
    }

    fn start_run(&self, opts: &Value) -> Result<Value, String> {
        self.start_prepared(opts, None, None)
    }

    fn start_prepared(
        &self,
        opts: &Value,
        planned: Option<PlannedRun>,
        template: Option<&gis_agent::PipelineTemplate>,
    ) -> Result<Value, String> {
        let session_id = opts
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("缺少 sessionId")?;
        let prompt = opts
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or("缺少 prompt")?;
        let model_id = planned.as_ref().and_then(|p| p.model_id.clone());
        let planner = if planned.is_some() {
            "model"
        } else if template.is_some() {
            "template"
        } else {
            "rules"
        };
        let now = Utc::now().to_rfc3339();
        let auto = opts
            .get("autoApproveAllSteps")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let slot = self.slot(session_id)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        let agent = &mut session.agent;
        if agent.running {
            return Err("当前运行尚未结束，请先完成审批或中止运行".into());
        }
        let preferred = agent
            .handles
            .keys()
            .next()
            .cloned()
            .ok_or("请先添加可执行的输入图层")?;
        let context_summary = agent.harness.build_prompt_context();
        let refs: Vec<_> = agent.harness.manifests.values().collect();
        let preflight_blocked = evaluate_preflight_guardrails("gis_inspect", &refs)
            .iter()
            .any(|d| matches!(d.action, GuardrailAction::BlockWithHint));
        let result = if let Some(p) = planned {
            if agent.id != p.session_key
                || agent.run_id != p.previous_run
                || session.layers.len() != p.input_count
            {
                return Err("规划期间工作区已变化，请重新提交".into());
            }
            agent.begin_run(prompt)?;
            let id = agent.run_id.clone().ok_or("未生成运行 ID")?;
            agent.accept_model_plan(&id, p.draft)
        } else if let Some(tpl) = template {
            let bindings = match opts.get("inputHandles") {
                None | Some(Value::Null) => Default::default(),
                Some(v) => serde_json::from_value(v.clone()).map_err(|_| "无效输入映射")?,
            };
            agent.run_pipeline(tpl, &bindings)
        } else {
            agent.start_plan(prompt, &preferred)
        };
        if let Err(e) = result {
            agent.abort_run(&e);
            return Err(e);
        }
        let run_id = agent.run_id.clone().ok_or("未生成运行 ID")?;
        agent.harness.push_event(HarnessEvent::StepStarted {
            step_id: run_id.clone(),
            tier: gis_agent::harness::execution_tier_for_tool("gis_inspect"),
            title: prompt.to_owned(),
            input_handles: session.layers.iter().map(|l| l.handle.clone()).collect(),
        });
        let temp = opts
            .get("autoApproveTempSteps")
            .and_then(Value::as_bool)
            .unwrap_or(session.auto_approve_temp_steps);
        agent.advance(gis_agent::host::ExecutionHost::files(auto, temp));
        let status = run_status(agent);
        let all_tools = all_tool_descriptors();
        let l3_count = all_tools.iter().filter(|t| t.risk == RiskLevel::L3).count();
        let event = json!({
            "id": Uuid::new_v4().to_string(),
            "type": "run_started", "runId":run_id, "sessionId":session_id,
            "planner":planner, "planNote": agent.last_plan_note,
            "timestamp": now,
            "backend": "rust",
            "prompt": prompt,
            "toolCount": all_tools.len(),
            "l3ToolCount": l3_count,
            "contextPreview": context_summary.chars().take(600).collect::<String>(),
            "preflightBlocked": preflight_blocked,
            "planSteps": agent.plan,
            "agentLogs": agent.logs,
            "planError": agent.plan.iter().find(|s|s.status==PlanStepStatus::Failed).and_then(|s|s.summary.as_ref()),
        });
        let checkpoints = pending(agent);
        let run = RunState {
            run_id: run_id.clone(),
            session_id: session_id.to_owned(),
            prompt: prompt.to_owned(),
            model_id,
            auto_approve_temp_steps: temp,
            status: status.to_owned(),
            events: vec![event],
            checkpoints,
            created_at: now.clone(),
            updated_at: now,
        };
        let out = serde_json::to_value(&run).map_err(|e| e.to_string())?;
        self.runs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(run_id, run);
        Ok(out)
    }

    pub fn resolve_checkpoint(
        &self,
        run_id: &str,
        checkpoint_id: &str,
        decision: &Value,
    ) -> Result<Value, String> {
        if decision
            .get("checkpointId")
            .is_some_and(|id| id.as_str() != Some(checkpoint_id))
        {
            return Err("审批 ID 不匹配".into());
        }
        let approved = match decision.get("decision").and_then(Value::as_str) {
            Some("approved") if decision.get("modifiedArgs").is_none() => true,
            Some("rejected") => false,
            Some("modified" | "approved") => {
                return Err("当前执行器不支持修改参数后直接批准，请重新生成计划".into())
            }
            _ => return Err("无效的审批决定".into()),
        };
        self.with_active_run(run_id, |agent, run| {
            agent.resolve_checkpoint_by_id(run_id, checkpoint_id, approved)?;
            agent.advance(gis_agent::host::ExecutionHost::files(false, run.auto_approve_temp_steps));
            run.status = run_status(agent).into();
            run.checkpoints = pending(agent);
            run.updated_at = Utc::now().to_rfc3339();
            run.events.push(json!({
                "id": Uuid::new_v4().to_string(), "type": "checkpoint_resolved",
                "runId": run_id, "checkpointId": checkpoint_id, "decision": decision["decision"],
                "timestamp": run.updated_at, "status": run.status, "planSteps": agent.plan
            }));
            Ok(
                json!({ "ok": true, "runId": run_id, "checkpointId": checkpoint_id,
                "approved": approved, "status": run.status, "checkpoints": run.checkpoints }),
            )
        })
    }

    // Always lock sessions before runs, just as start_run does.
    fn with_active_run(
        &self,
        run_id: &str,
        f: impl FnOnce(&mut AgentSession, &mut RunState) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let sid = self
            .runs
            .lock()
            .map_err(|e| e.to_string())?
            .get(run_id)
            .ok_or("未找到运行")?
            .session_id
            .clone();
        let slot = self.slot(&sid)?;
        let mut guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_mut().ok_or("会话已关闭")?;
        let mut run = self
            .runs
            .lock()
            .map_err(|e| e.to_string())?
            .get(run_id)
            .cloned()
            .ok_or("未找到运行")?;
        if !session.agent.running || session.agent.run_id.as_deref() != Some(run_id) {
            return Err("运行已结束或已过期".into());
        }
        let out = f(&mut session.agent, &mut run)?;
        self.runs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(run_id.to_owned(), run);
        Ok(out)
    }

    pub fn update_run_status(
        &self,
        run_id: &str,
        status: &str,
        event_type: &str,
        note: Option<&str>,
    ) -> Result<Value, String> {
        self.with_active_run(run_id, |agent, run| {
            let previous = agent.checkpoints.first().map(|cp|cp.id.clone());
            match event_type {
                "run_paused" => agent.request_pause(),
                "run_steered" => {
                    if agent.react.active {
                        agent.steer_react(note.unwrap_or(""));
                    } else {
                        agent.steer(note.unwrap_or(""));
                    }
                }
                "run_aborted" => agent.abort_run(note.unwrap_or("aborted")),
                _ => return Err("不支持的运行操作".into()),
            }
            run.status = if event_type == "run_steered" { run_status(agent) } else { status }.into();
            run.checkpoints = pending(agent);
            run.updated_at = Utc::now().to_rfc3339();
            run.events.push(json!({
                "id": Uuid::new_v4().to_string(), "type": event_type,
                "replacedCheckpoint": previous.filter(|id| event_type == "run_steered" && !agent.checkpoints.iter().any(|cp|cp.id==*id)),
                "note": note, "timestamp": run.updated_at,
            }));
            serde_json::to_value(run).map_err(|e| e.to_string())
        })
    }

    /// Project the current run into the same event envelope as the Web standalone transport.
    pub fn ui_events(&self, run_id: &str, start: bool) -> Result<Vec<Value>, String> {
        let run = self
            .runs
            .lock()
            .map_err(|e| e.to_string())?
            .get(run_id)
            .cloned()
            .ok_or("未找到运行")?;
        let slot = self.slot(&run.session_id)?;
        let guard = slot.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("会话已关闭")?;
        let agent = &session.agent;
        if agent.run_id.as_deref() != Some(run_id) {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        let mut push = |mut event: Value| {
            event["runId"] = json!(run_id);
            event["timestamp"] = json!(run.updated_at);
            events.push(json!({"sessionId":run.session_id,"event":event}));
        };
        if start {
            push(json!({"type":"run_started","sessionId":run.session_id}));
            if !agent.last_plan_note.is_empty() {
                push(
                    json!({"type":"log_chunk","level":"info","source":"agent","text":agent.last_plan_note}),
                );
            }
        } else if let Some(e) = run
            .events
            .last()
            .filter(|e| e["type"] == "checkpoint_resolved")
        {
            push(
                json!({"type":"checkpoint_resolved","checkpointId":e["checkpointId"],"decision":e["decision"]}),
            );
        } else if let Some(id) = run
            .events
            .last()
            .and_then(|event| event["replacedCheckpoint"].as_str())
        {
            push(json!({"type":"checkpoint_resolved","checkpointId":id,"decision":"modified"}));
        }
        push(json!({"type":"plan_updated","steps":agent.plan}));
        for cp in &agent.checkpoints {
            push(
                json!({"type":"checkpoint_requested","checkpointId":cp.id,"kind":cp.kind,
                "title":cp.title,"warnings":cp.warnings}),
            );
        }
        match run.status.as_str() {
            "completed" => {
                let outputs: Vec<_> = agent
                    .plan
                    .iter()
                    .filter(|s| s.status == PlanStepStatus::Completed)
                    .filter_map(|s| agent.handles.get(s.output_handle.as_ref()?))
                    .map(public_temp)
                    .collect();
                push(json!({
                    "type": "run_completed",
                    "finalOutputs": outputs,
                    "durationMs": agent.plan.iter().filter_map(|s| s.duration_ms).sum::<u64>(),
                    "finalAnswer": agent.react.final_answer,
                }));
            }
            "aborted" => push(json!({"type":"run_aborted","reason":"运行已中止"})),
            "error" => push(json!({"type":"run_failed","recoverable":true,
                "error":agent.react.exhausted_reason.as_deref()
                    .or_else(|| agent.plan.iter().find(|s|s.status==PlanStepStatus::Failed && !s.recovered).and_then(|s|s.summary.as_deref()))
                    .unwrap_or("执行失败")})),
            _ => {}
        }
        Ok(events)
    }

    pub fn run_events(&self, run_id: &str) -> Result<Value, String> {
        let runs = self.runs.lock().map_err(|e| e.to_string())?;
        let run = runs
            .get(run_id)
            .ok_or_else(|| format!("未找到运行：{run_id}"))?;
        Ok(json!(run.events))
    }

    pub fn run_snapshot(&self, run_id: &str) -> Result<Value, String> {
        let runs = self.runs.lock().map_err(|e| e.to_string())?;
        let run = runs
            .get(run_id)
            .ok_or_else(|| format!("未找到运行：{run_id}"))?;
        serde_json::to_value(run).map_err(|e| e.to_string())
    }

    pub fn export_run_log(&self, run_id: &str, format: &str) -> Result<Value, String> {
        let runs = self.runs.lock().map_err(|e| e.to_string())?;
        let run = runs
            .get(run_id)
            .ok_or_else(|| format!("未找到运行：{run_id}"))?;
        let content = if format == "log" {
            run.events
                .iter()
                .map(|e| {
                    format!(
                        "[{}] {}",
                        e.get("timestamp").and_then(Value::as_str).unwrap_or(""),
                        e
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            serde_json::to_string_pretty(&run.events).map_err(|e| e.to_string())?
        };
        Ok(json!({ "ok": true, "format": format, "content": content }))
    }

    pub fn save_template(&self, run_id: &str, meta: &Value) -> Result<Value, String> {
        let (prompt, steps) = {
            let runs = self.runs.lock().map_err(|e| e.to_string())?;
            let run = runs.get(run_id).ok_or("未找到运行")?;
            if run.status != "completed" {
                return Err("仅成功完成的运行可保存为模板".into());
            }
            let steps = run
                .events
                .iter()
                .rev()
                .find_map(|e| e["planSteps"].as_array())
                .ok_or("运行计划缺失")?
                .iter()
                .filter(|step| step["status"] == "completed")
                .map(|step| serde_json::from_value::<gis_agent::TemplateStep>(step.clone()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            if steps.is_empty() {
                return Err("没有已完成的步骤".into());
            }
            (run.prompt.clone(), steps)
        };
        let id = meta
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("tpl-{}", Uuid::new_v4().simple()));
        let tpl = HarnessTemplate {
            id: id.clone(),
            name: meta
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("未命名模板")
                .to_owned(),
            description: meta
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            prompt,
            source_run_id: run_id.to_owned(),
            input_handles: steps
                .iter()
                .flat_map(|s| s.input_handles.iter())
                .filter(|id| id.starts_with('L'))
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            outputs: steps
                .iter()
                .filter_map(|s| s.output_handle.clone())
                .collect(),
            step_count: steps.len(),
            steps,
            created_at: Utc::now().to_rfc3339(),
        };
        let out = serde_json::to_value(&tpl).map_err(|e| e.to_string())?;
        if let Ok(mut tpls) = self.templates.lock() {
            tpls.insert(id, tpl);
        }
        Ok(out)
    }

    pub fn list_templates(&self) -> Value {
        let tpls = self
            .templates
            .lock()
            .map(|m| m.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        serde_json::to_value(tpls).unwrap_or(Value::Array(Vec::new()))
    }

    pub fn get_template(&self, id: &str) -> Result<Value, String> {
        let tpls = self.templates.lock().map_err(|e| e.to_string())?;
        let tpl = tpls.get(id).ok_or_else(|| format!("未找到模板：{id}"))?;
        serde_json::to_value(tpl).map_err(|e| e.to_string())
    }

    pub fn delete_template(&self, id: &str) -> Value {
        if let Ok(mut tpls) = self.templates.lock() {
            tpls.remove(id);
        }
        json!({ "ok": true, "deleted": id })
    }

    pub fn run_template(&self, opts: &Value) -> Result<Value, String> {
        let template_id = opts
            .get("templateId")
            .and_then(Value::as_str)
            .ok_or("缺少 templateId")?;
        let saved = self.get_template(template_id)?;
        let tpl: gis_agent::PipelineTemplate =
            serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
        let mut input = opts.clone();
        input["prompt"] = saved["prompt"].clone();
        let mut result = self.start_prepared(&input, None, Some(&tpl))?;
        result["template"] = saved;
        Ok(result)
    }
}

fn run_status(agent: &AgentSession) -> &'static str {
    if agent.paused {
        "paused"
    } else if !agent.checkpoints.is_empty() {
        "waiting_approval"
    } else if agent.running {
        "running"
    } else if agent
        .plan
        .iter()
        .any(|s| s.status == PlanStepStatus::Aborted)
    {
        "aborted"
    } else if agent.react.active {
        if agent.react.exhausted_reason.is_some() {
            "error"
        } else {
            "completed"
        }
    } else if agent.plan_all_completed() {
        "completed"
    } else {
        "error"
    }
}

fn pending(agent: &AgentSession) -> Vec<Value> {
    agent
        .checkpoints
        .iter()
        .map(|cp| {
            let mut value = json!(cp);
            value["checkpointId"] = json!(cp.id);
            value
        })
        .collect()
}

fn register_input(
    session: &mut SessionState,
    path: String,
    name: String,
) -> gis_agent::LayerHandle {
    let reserved: Vec<_> = session
        .layers
        .iter()
        .filter(|l| l.source_type == "postgis")
        .map(|l| l.handle.clone())
        .collect();
    session.agent.register_file_avoiding(path, name, &reserved)
}

fn cleanup_inputs(session: SessionState) {
    // Only remove files created by add_geojson. User files and exports are never owned here.
    for layer in session.layers {
        if session.geo_cache.contains_key(&layer.handle) {
            if let Some(path) = layer.path {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    let _ = std::fs::remove_dir(session.agent.temp_dir);
}

fn public_input(layer: &LayerEntry) -> Value {
    let kind = if layer.source_type == "postgis" {
        "postgis_table"
    } else {
        "local_file"
    };
    json!({"handleId":layer.handle,"displayName":layer.name,"kind":kind,"metadata":{
        "driver":layer.source_type,"geometryType":layer.geometry_type.as_deref().unwrap_or("Unknown"),
        "featureCount":layer.feature_count,"crsCode":layer.crs,"crsUnit":gis_agent::harness::infer_crs_unit(layer.crs.as_deref()),
        "bbox":null,"fields":layer.fields.iter().map(|f|json!({"name":f,"type":"string"})).collect::<Vec<_>>()}})
}

fn public_temp(h: &gis_agent::LayerHandle) -> Value {
    json!({"handleId":h.id,"displayName":h.label,"kind":"temp_layer","metadata":{
        "driver":"GDAL","geometryType":h.geometry_type.as_deref().unwrap_or("Unknown"),"featureCount":h.feature_count.unwrap_or(0),
        "crsCode":h.crs,"crsUnit":gis_agent::harness::infer_crs_unit(h.crs.as_deref()),"bbox":null,"fields":[]}})
}

fn session_to_json(session: &SessionState) -> Value {
    let warnings: Vec<String> = session
        .agent
        .harness
        .manifests
        .values()
        .flat_map(|m| m.cross_layer_warnings.iter().cloned())
        .collect();
    let active_inputs: Vec<_> = session.layers.iter().map(public_input).collect();
    let temp_layers: Vec<_> = session
        .agent
        .handles
        .values()
        .filter(|h| h.is_temp && std::path::Path::new(&h.path).is_file())
        .map(public_temp)
        .collect();
    json!({
        "engineId":"rust",
        "scope":{"sessionId":session.session_id,"createdAt":session.created_at,
            "activeInputs":active_inputs,"tempLayers":temp_layers,"sessionTempDir":session.agent.temp_dir,
            "allowedOutputDir":session.allowed_output_dir.as_deref().unwrap_or_default(),
            "authorizedConnections":session.authorized_connections,"allowOverwrite":session.allow_overwrite,
            "autoApproveTempSteps":session.auto_approve_temp_steps},
        "sessionId": session.session_id,
        "layers": session.layers,
        "authorizedConnections": session.authorized_connections,
        "allowedOutputDir": session.allowed_output_dir,
        "allowOverwrite": session.allow_overwrite,
        "autoApproveTempSteps": session.auto_approve_temp_steps,
        "crossLayerWarnings": warnings,
        "createdAt": session.created_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_budget_counts_json_escaping_and_stops_at_first_omission() {
        let rows = vec![
            json!({"text":"a\nb"}),
            json!({"text":"x".repeat(1000)}),
            json!(0),
        ];
        let bytes = serde_json::to_vec(&rows[..1]).unwrap().len();
        assert_eq!(feature_prefix(&rows, bytes - 1), 0);
        assert_eq!(feature_prefix(&rows, bytes), 1);
        assert_eq!(feature_prefix(&rows, bytes + 10), 1);
        assert_eq!(
            feature_prefix(&rows, serde_json::to_vec(&rows).unwrap().len()),
            3
        );
    }

    #[test]
    fn geojson_is_owned_by_session_and_preview_does_not_truncate_export() {
        let manager = NativeGisAgentManager::new();
        let session = manager.create_session(&json!({}));
        let sid = session["sessionId"].as_str().unwrap();
        let fc = json!({"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"id":1},"geometry":null},
            {"type":"Feature","properties":{"id":2},"geometry":null}
        ]});
        let added = manager
            .add_geojson(sid, "input.geojson", &fc.to_string())
            .unwrap();
        let path = PathBuf::from(added["layers"][0]["path"].as_str().unwrap());
        assert!(path.exists());
        assert_eq!(
            manager.preview_layer(sid, "L1", 1).unwrap()["features"],
            json!([fc["features"][0]])
        );
        assert_eq!(manager.export_layer(sid, "L1").unwrap()["geojson"], fc);
        let panel = manager.preview_for_panel(sid, "L1", 1).unwrap();
        assert_eq!(panel["kind"], "vector");
        assert_eq!(
            panel["vectorPreview"]["features"].as_array().unwrap().len(),
            1
        );
        assert_eq!(
            panel["vectorPreview"]["warnings"].as_array().unwrap().len(),
            1
        );
        manager
            .add_postgis_table(sid, &json!({"connectionId":"local","tableName":"roads"}))
            .unwrap();
        let snapshot = manager
            .add_geojson(sid, "second.geojson", &fc.to_string())
            .unwrap();
        assert_eq!(snapshot["layers"][2]["handle"], "L3");
        assert!(manager
            .slot(sid)
            .unwrap()
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .agent
            .handles
            .contains_key("L3"));
        manager.close_session(sid);
        assert!(!path.exists());
        assert!(manager.preview_layer(sid, "L1", 1).is_err());
        assert!(manager.export_layer(sid, "L1").is_err());
    }

    #[test]
    fn rejects_wrong_stale_and_replayed_checkpoints_without_advancing() {
        let manager = NativeGisAgentManager::new();
        let session = manager.create_session(&json!({}));
        let sid = session["sessionId"].as_str().unwrap();
        let input = json!({"sessionId":sid,"prompt":"生成500米缓冲区"});
        assert!(manager.start_run(&input).is_err());
        manager
            .add_geojson(
                sid,
                "input.geojson",
                r#"{"type":"FeatureCollection","features":[]}"#,
            )
            .unwrap();
        let first = manager.start_run(&input).unwrap();
        let rid = first["runId"].as_str().unwrap();
        let cp = first["checkpoints"][0]["checkpointId"].as_str().unwrap();
        assert_eq!(first["status"], "waiting_approval");
        let accept = json!({"decision":"approved"});
        for id in ["0", "cp-unknown"] {
            assert!(manager.resolve_checkpoint(rid, id, &accept).is_err());
        }
        assert!(manager
            .resolve_checkpoint(
                rid,
                cp,
                &json!({"decision":"modified","modifiedArgs":{"distanceMeters":42}})
            )
            .is_err());
        assert_eq!(manager.run_snapshot(rid).unwrap(), first);
        manager
            .resolve_checkpoint(rid, cp, &json!({"decision":"rejected"}))
            .unwrap();
        let done = manager.run_snapshot(rid).unwrap();
        assert_eq!(done["checkpoints"], json!([]));
        assert_eq!(done["status"], "completed");
        assert!(manager.resolve_checkpoint(rid, cp, &accept).is_err());
        let second = manager.start_run(&input).unwrap();
        assert!(manager.resolve_checkpoint(rid, cp, &accept).is_err());
        assert!(manager
            .resolve_checkpoint(second["runId"].as_str().unwrap(), cp, &accept)
            .is_err());
        let rid2 = second["runId"].as_str().unwrap();
        assert_eq!(manager.run_snapshot(rid2).unwrap(), second);
        let cp2 = second["checkpoints"][0]["id"].as_str().unwrap();
        let reject = || manager.resolve_checkpoint(rid2, cp2, &json!({"decision":"rejected"}));
        std::thread::scope(|scope| {
            let a = scope.spawn(reject);
            let b = scope.spawn(reject);
            assert_ne!(a.join().unwrap().is_ok(), b.join().unwrap().is_ok());
        });
        let events = manager.run_events(rid2).unwrap();
        assert_eq!(
            events
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["type"] == "checkpoint_resolved")
                .count(),
            1
        );
        let third = manager.start_run(&input).unwrap();
        manager.close_session(sid);
        let snapshot = manager
            .run_snapshot(third["runId"].as_str().unwrap())
            .unwrap();
        assert_eq!(snapshot["status"], "aborted");
        assert_eq!(snapshot["checkpoints"], json!([]));
    }
}
