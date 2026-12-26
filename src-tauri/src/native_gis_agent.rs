//! Pure-Rust in-process Spatial Harness session/run/template manager for the Web edition.
//!
//! Backed directly by `crates/gis-agent` (`all_tool_descriptors`, `harness::SpatialHarnessState`,
//! `harness::evaluate_preflight_guardrails`, `harness::build_spatial_manifest`) and `crates/gis-core`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use chrono::Utc;
use gis_agent::harness::{
    build_spatial_manifest, evaluate_preflight_guardrails, GuardrailAction, HarnessEvent,
    ManifestField, SpatialHarnessState,
};
use gis_agent::{all_tool_descriptors, AgentSession, LayerHandle, RiskLevel};
use gis_core::gdal_ffi::{
    gdal_inspect, gdal_preview_attributes, GdalInspectRequest, GdalPreviewRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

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
    pub harness: SpatialHarnessState,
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
    pub created_at: String,
}

pub struct NativeGisAgentManager {
    sessions: Mutex<HashMap<String, SessionState>>,
    runs: Mutex<HashMap<String, RunState>>,
    templates: Mutex<HashMap<String, HarnessTemplate>>,
    geo_cache: Mutex<HashMap<String, Value>>,
}

impl NativeGisAgentManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            templates: Mutex::new(HashMap::new()),
            geo_cache: Mutex::new(HashMap::new()),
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
            harness: SpatialHarnessState::default(),
            agent: AgentSession::new(),
        };
        if let Some(files) = opts.get("files").and_then(Value::as_array) {
            self.push_files_into_session(&mut session, files);
        }
        let snapshot = session_to_json(&session);
        if let Ok(mut map) = self.sessions.lock() {
            map.insert(session_id, session);
        }
        snapshot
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
                    o.get("layerName").and_then(Value::as_str).map(str::to_owned),
                ),
                _ => continue,
            };
            if path_str.is_empty() {
                continue;
            }
            let handle = format!("L{}", session.layers.len() + 1);
            let p = PathBuf::from(&path_str);
            let display_name = layer_name.unwrap_or_else(|| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("layer")
                    .to_owned()
            });
            let req = GdalInspectRequest {
                path: path_str.clone(),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            };
            let (feature_count, crs, fields, geometry_type) = match gdal_inspect(&req) {
                Ok(info) => {
                    let first = info.layers.first();
                    (
                        first.and_then(|l| l.feature_count).unwrap_or(0) as usize,
                        first.and_then(|l| l.crs.clone()),
                        first
                            .map(|l| l.fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>())
                            .unwrap_or_default(),
                        first.and_then(|l| l.geometry_type.clone()),
                    )
                }
                Err(_) => (0, None, Vec::new(), None),
            };
            let lh = LayerHandle {
                id: handle.clone(),
                label: display_name.clone(),
                path: path_str.clone(),
                crs: crs.clone(),
                geometry_type: geometry_type.clone(),
                feature_count: Some(feature_count),
                is_temp: false,
            };
            let manifest_fields = fields
                .iter()
                .map(|f| ManifestField {
                    name: f.clone(),
                    data_type: "string".to_string(),
                    null_rate: 0.0,
                })
                .collect::<Vec<_>>();
            let manifest = build_spatial_manifest(&lh, None, manifest_fields);
            session.harness.upsert_manifest(manifest);
            session.agent.register_file(&path_str, &display_name);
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
        session.harness.refresh_cross_layer_warnings();
    }

    pub fn add_files(&self, session_id: &str, files: &[Value]) -> Result<Value, String> {
        let mut map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get_mut(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
        self.push_files_into_session(session, files);
        Ok(session_to_json(session))
    }

    pub fn add_geojson(&self, session_id: &str, filename: &str, content: &str) -> Result<Value, String> {
        let parsed: Value =
            serde_json::from_str(content).map_err(|e| format!("GeoJSON 解析失败：{e}"))?;
        let features = parsed
            .get("features")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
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

        let mut map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get_mut(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
        let handle = format!("L{}", session.layers.len() + 1);
        let name = PathBuf::from(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename)
            .to_owned();
        let temp_path = std::env::temp_dir()
            .join("db-studio-gis-agent-web")
            .join(format!("{}-{handle}.geojson", session_id));
        if let Some(parent) = temp_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&temp_path, content);
        let registered = session.agent.register_file(temp_path.to_string_lossy().as_ref(), &name);
        if let Ok(mut cache) = self.geo_cache.lock() {
            cache.insert(format!("{session_id}::{handle}"), parsed);
            cache.insert(format!("{session_id}::{}", registered.id), json!({ "registeredHandle": registered.id }));
        }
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
        Ok(session_to_json(session))
    }

    pub fn add_postgis_table(&self, session_id: &str, opts: &Value) -> Result<Value, String> {
        let connection_id = opts
            .get("connectionId")
            .and_then(Value::as_str)
            .ok_or("缺少 connectionId")?;
        let schema = opts.get("schema").and_then(Value::as_str).unwrap_or("public");
        let table = opts
            .get("tableName")
            .and_then(Value::as_str)
            .ok_or("缺少 tableName")?;
        let mut map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get_mut(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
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
        Ok(session_to_json(session))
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
        let mut map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get_mut(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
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

    pub fn revoke_connection(&self, session_id: &str, connection_id: &str) -> Result<Value, String> {
        let mut map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get_mut(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
        session.authorized_connections.remove(connection_id);
        Ok(session_to_json(session))
    }

    pub fn preview_layer(
        &self,
        session_id: &str,
        handle: &str,
        limit: usize,
    ) -> Result<Value, String> {
        if let Ok(cache) = self.geo_cache.lock() {
            if let Some(fc) = cache.get(&format!("{session_id}::{handle}")) {
                let mut out = fc.clone();
                if let Some(arr) = out.get_mut("features").and_then(Value::as_array_mut) {
                    arr.truncate(limit.min(1_000));
                }
                return Ok(out);
            }
        }
        let path = {
            let map = self.sessions.lock().map_err(|e| e.to_string())?;
            let session = map
                .get(session_id)
                .ok_or_else(|| format!("未找到会话：{session_id}"))?;
            session
                .layers
                .iter()
                .find(|l| l.handle == handle)
                .and_then(|l| l.path.clone())
                .ok_or_else(|| format!("未找到图层句柄：{handle}"))?
        };
        let req = GdalPreviewRequest {
            path,
            layer_name: String::new(),
            limit: limit.min(1_000),
            max_bytes: Some(8 * 1024 * 1024),
            open_options: Vec::new(),
            gdal_bin: None,
            env: Default::default(),
        };
        let preview = gdal_preview_attributes(&req).map_err(|e| e.to_string())?;
        serde_json::to_value(preview).map_err(|e| e.to_string())
    }

    pub fn export_layer(&self, session_id: &str, handle: &str) -> Result<Value, String> {
        if let Ok(cache) = self.geo_cache.lock() {
            if let Some(fc) = cache.get(&format!("{session_id}::{handle}")) {
                return Ok(json!({ "ok": true, "handle": handle, "geojson": fc }));
            }
        }
        let map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
        let layer = session
            .layers
            .iter()
            .find(|l| l.handle == handle)
            .ok_or_else(|| format!("未找到图层句柄：{handle}"))?;
        Ok(json!({ "ok": true, "handle": handle, "path": layer.path }))
    }

    pub fn get_session(&self, session_id: &str) -> Result<Value, String> {
        let map = self.sessions.lock().map_err(|e| e.to_string())?;
        let session = map
            .get(session_id)
            .ok_or_else(|| format!("未找到会话：{session_id}"))?;
        Ok(session_to_json(session))
    }

    pub fn close_session(&self, session_id: &str) -> Value {
        if let Ok(mut map) = self.sessions.lock() {
            map.remove(session_id);
        }
        json!({ "ok": true, "closed": session_id })
    }

    pub fn start_run(&self, opts: &Value) -> Result<Value, String> {
        let session_id = opts
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("缺少 sessionId")?;
        let prompt = opts
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or("缺少 prompt")?;
        let model_id = opts.get("modelId").and_then(Value::as_str).map(str::to_owned);
        let run_id = format!("run-{}", Uuid::new_v4().simple());
        let now = Utc::now().to_rfc3339();

        let auto_approve_all = opts
            .get("autoApproveAllSteps")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (context_summary, preflight_blocked, plan_json, checkpoints_json, agent_logs, plan_error) = {
            let mut map = self.sessions.lock().map_err(|e| e.to_string())?;
            let session = map
                .get_mut(session_id)
                .ok_or_else(|| format!("未找到会话：{session_id}"))?;
            let ctx = session.harness.build_prompt_context();
            let refs: Vec<_> = session.harness.manifests.values().collect();
            let decisions = evaluate_preflight_guardrails("gis_inspect", &refs);
            let blocked = decisions
                .iter()
                .any(|d| matches!(d.action, GuardrailAction::BlockWithHint));
            session.harness.push_event(HarnessEvent::StepStarted {
                step_id: run_id.clone(),
                tier: gis_agent::harness::execution_tier_for_tool("gis_inspect"),
                title: prompt.to_owned(),
                input_handles: session.layers.iter().map(|l| l.handle.clone()).collect(),
            });
            let preferred = session
                .agent
                .handles
                .keys()
                .next()
                .cloned()
                .unwrap_or_default();
            let plan_err = if !preferred.is_empty() {
                match session.agent.start_plan(prompt, &preferred) {
                    Ok(()) => {
                        session.agent.process_plan(auto_approve_all);
                        None
                    }
                    Err(e) => Some(e),
                }
            } else {
                None
            };
            let plan_val = serde_json::to_value(&session.agent.plan).unwrap_or(json!([]));
            let cp_val = serde_json::to_value(&session.agent.checkpoints).unwrap_or(json!([]));
            let logs_val = serde_json::to_value(&session.agent.logs).unwrap_or(json!([]));
            (ctx, blocked, plan_val, cp_val, logs_val, plan_err)
        };

        let all_tools = all_tool_descriptors();
        let l3_count = all_tools.iter().filter(|t| t.risk == RiskLevel::L3).count();
        let status = if plan_error.is_some() {
            "error"
        } else if checkpoints_json.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            "waiting_approval"
        } else {
            "completed"
        };
        let event = json!({
            "id": Uuid::new_v4().to_string(),
            "type": "run_started",
            "timestamp": now,
            "backend": "rust",
            "prompt": prompt,
            "toolCount": all_tools.len(),
            "l3ToolCount": l3_count,
            "contextPreview": context_summary.chars().take(600).collect::<String>(),
            "preflightBlocked": preflight_blocked,
            "planSteps": plan_json,
            "agentLogs": agent_logs,
            "planError": plan_error,
        });
        let checkpoints = checkpoints_json
            .as_array()
            .cloned()
            .unwrap_or_default();
        let run = RunState {
            run_id: run_id.clone(),
            session_id: session_id.to_owned(),
            prompt: prompt.to_owned(),
            model_id,
            status: status.to_owned(),
            events: vec![event],
            checkpoints,
            created_at: now.clone(),
            updated_at: now,
        };
        let out = serde_json::to_value(&run).map_err(|e| e.to_string())?;
        if let Ok(mut runs) = self.runs.lock() {
            runs.insert(run_id, run);
        }
        Ok(out)
    }

    pub fn resolve_checkpoint(
        &self,
        run_id: &str,
        checkpoint_id: &str,
        decision: &Value,
    ) -> Result<Value, String> {
        let session_id = {
            let mut runs = self.runs.lock().map_err(|e| e.to_string())?;
            let run = runs
                .get_mut(run_id)
                .ok_or_else(|| format!("未找到运行：{run_id}"))?;
            let now = Utc::now().to_rfc3339();
            run.updated_at = now.clone();
            run.events.push(json!({
                "id": Uuid::new_v4().to_string(),
                "type": "checkpoint_resolved",
                "checkpointId": checkpoint_id,
                "decision": decision,
                "timestamp": now,
            }));
            run.session_id.clone()
        };
        let approved = matches!(
            decision.get("decision").and_then(Value::as_str),
            Some("approved") | Some("modified")
        );
        if let Ok(mut sessions) = self.sessions.lock() {
            if let Some(session) = sessions.get_mut(&session_id) {
                if let Ok(idx) = checkpoint_id.parse::<usize>() {
                    session.agent.resolve_checkpoint(idx, approved);
                    session.agent.process_plan(false);
                } else if !session.agent.checkpoints.is_empty() {
                    session.agent.resolve_checkpoint(0, approved);
                    session.agent.process_plan(false);
                }
            }
        }
        Ok(json!({ "ok": true, "runId": run_id, "checkpointId": checkpoint_id, "approved": approved }))
    }

    pub fn update_run_status(
        &self,
        run_id: &str,
        status: &str,
        event_type: &str,
        note: Option<&str>,
    ) -> Result<Value, String> {
        let (out, session_id) = {
            let mut runs = self.runs.lock().map_err(|e| e.to_string())?;
            let run = runs
                .get_mut(run_id)
                .ok_or_else(|| format!("未找到运行：{run_id}"))?;
            let now = Utc::now().to_rfc3339();
            run.status = status.to_owned();
            run.updated_at = now.clone();
            run.events.push(json!({
                "id": Uuid::new_v4().to_string(),
                "type": event_type,
                "note": note,
                "timestamp": now,
            }));
            (
                serde_json::to_value(&*run).map_err(|e| e.to_string())?,
                run.session_id.clone(),
            )
        };
        if let Ok(mut sessions) = self.sessions.lock() {
            if let Some(session) = sessions.get_mut(&session_id) {
                match event_type {
                    "run_paused" => session.agent.request_pause(),
                    "run_steered" => session.agent.steer(note.unwrap_or("")),
                    "run_aborted" => session.agent.abort_run(note.unwrap_or("aborted")),
                    _ => {}
                }
            }
        }
        Ok(out)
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
        let prompt = {
            let runs = self.runs.lock().map_err(|e| e.to_string())?;
            runs.get(run_id)
                .map(|r| r.prompt.clone())
                .unwrap_or_default()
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
        let session_id = opts
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("缺少 sessionId")?;
        let prompt = {
            let tpls = self.templates.lock().map_err(|e| e.to_string())?;
            tpls.get(template_id)
                .map(|t| t.prompt.clone())
                .ok_or_else(|| format!("未找到模板：{template_id}"))?
        };
        self.start_run(&json!({
            "sessionId": session_id,
            "prompt": prompt,
        }))
    }
}

fn session_to_json(session: &SessionState) -> Value {
    let warnings: Vec<String> = session
        .harness
        .manifests
        .values()
        .flat_map(|m| m.cross_layer_warnings.iter().cloned())
        .collect();
    json!({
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
