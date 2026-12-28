//! Tauri V2 Spatial Harness IPC service (`harness:v2:*`).
//! Runs step execution on a background thread so IPC commands never block the WebView UI.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use harness_core::{
    CommandEnvelope, Limits, Permission, PlanDraft, ResourceKind, ScopeView, TaskMode,
    ToolSearchRequest, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::register_all_tools;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde::Deserialize;
use serde_json::{json, Value};

const OWNER: &str = "tauri-desktop";
const SCOPE_ID: &str = "tauri-scope";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BindPayload {
    path: String,
    #[serde(default)]
    kind: Option<ResourceKind>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreparePayload {
    draft: PlanDraft,
    #[serde(default)]
    bindings: BTreeMap<String, String>,
    #[serde(default)]
    catalog_revision: Option<u64>,
}

pub struct NativeHarnessV2Manager {
    service: Arc<HarnessService>,
    allowed_roots: Mutex<Vec<PathBuf>>,
}

impl NativeHarnessV2Manager {
    pub fn open(data_root: &Path) -> Result<Self, String> {
        let mut reg = ToolRegistry::new();
        register_all_tools(&mut reg).map_err(|e| e.to_string())?;
        let service = HarnessService::open(data_root, reg, Limits::default())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            service: Arc::new(service),
            allowed_roots: Mutex::new(Vec::new()),
        })
    }

    pub fn allow_root(&self, root: PathBuf) {
        let mut roots = self.allowed_roots.lock().unwrap();
        if !roots.contains(&root) {
            roots.push(root);
        }
    }

    fn current_scope(&self) -> ScopeView {
        let mut scope = ScopeView::empty(OWNER, SCOPE_ID, TaskMode::Hybrid);
        scope.permissions.insert(Permission::WorkspaceRead);
        scope.permissions.insert(Permission::WorkspaceStage);
        scope
    }

    fn current_grant(&self) -> Grant {
        let roots = self.allowed_roots.lock().unwrap().clone();
        Grant {
            owner: OWNER.to_string(),
            scope_id: SCOPE_ID.to_string(),
            grant_version: 1,
            allowed_roots: roots,
            revoked: false,
        }
    }

    pub fn handle(&self, channel: &str, args: &[Value]) -> Result<Value, String> {
        let scope = self.current_scope();
        match channel {
            "harness:v2:capabilities" => {
                let caps = self.service.capabilities(&scope);
                serde_json::to_value(caps).map_err(|e| e.to_string())
            }
            "harness:v2:search" => {
                let req: ToolSearchRequest = args
                    .first()
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("invalid search params: {e}"))?
                    .unwrap_or(ToolSearchRequest {
                        query: String::new(),
                        mode: None,
                        input_kind: None,
                        offset: 0,
                        limit: 20,
                    });
                let res = self.service.tool_search(&req, &scope);
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
            "harness:v2:describe" => {
                let name = args
                    .first()
                    .and_then(|v| v.get("name").and_then(Value::as_str).or_else(|| v.as_str()))
                    .ok_or("missing tool name")?;
                let ver = args
                    .first()
                    .and_then(|v| v.get("toolVersion").and_then(Value::as_u64))
                    .map(|v| v as u32);
                let desc = self
                    .service
                    .tool_describe(name, ver, &scope)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(desc).map_err(|e| e.to_string())
            }
            "harness:v2:bind" => {
                let payload: BindPayload = serde_json::from_value(
                    args.first().cloned().ok_or("missing bind payload")?,
                )
                .map_err(|e| format!("invalid bind payload: {e}"))?;
                let p = PathBuf::from(&payload.path);
                if let Some(parent) = p.parent() {
                    self.allow_root(parent.to_path_buf());
                }
                let grant = self.current_grant();
                let res = self
                    .service
                    .bind(&grant, &p, payload.kind.unwrap_or(ResourceKind::File))
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "protocolVersion": PROTOCOL_VERSION_V2, "resource": res }))
            }
            "harness:v2:prepare" => {
                let payload: PreparePayload = serde_json::from_value(
                    args.first().cloned().ok_or("missing prepare payload")?,
                )
                .map_err(|e| format!("invalid prepare payload: {e}"))?;
                if let Some(cat_rev) = payload.catalog_revision {
                    if cat_rev != self.service.registry().catalog().revision() {
                        return Err("STALE_REVISION: catalog revision mismatch".into());
                    }
                }
                let grant = self.current_grant();
                let snap = self
                    .service
                    .prepare(&scope, &grant, payload.draft, &payload.bindings)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(snap).map_err(|e| e.to_string())
            }
            "harness:v2:command" => {
                let env: CommandEnvelope = serde_json::from_value(
                    args.first().cloned().ok_or("missing command envelope")?,
                )
                .map_err(|e| format!("invalid command envelope: {e}"))?;
                let run_id = env.run_id.clone();
                let receipt = self
                    .service
                    .dispatch(OWNER, env)
                    .map_err(|e| e.to_string())?;

                // Advance in background thread so IPC returns immediately without blocking UI
                if receipt.state == harness_core::RunStatus::Running {
                    let svc = self.service.clone();
                    let grant = self.current_grant();
                    let rid = run_id.clone();
                    std::thread::spawn(move || {
                        let _ = svc.run_until_wait(&rid, &grant);
                    });
                }

                Ok(json!({
                    "protocolVersion": PROTOCOL_VERSION_V2,
                    "receipt": receipt,
                }))
            }
            "harness:v2:snapshot" => {
                let run_id = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or("missing runId")?;
                let snap = self
                    .service
                    .snapshot(run_id, OWNER)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(snap).map_err(|e| e.to_string())
            }
            "harness:v2:events" => {
                let run_id = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or("missing runId")?;
                let after_seq = args.get(1).and_then(Value::as_u64).unwrap_or(0);
                let evs = self
                    .service
                    .events(run_id, OWNER, after_seq)
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "protocolVersion": PROTOCOL_VERSION_V2, "events": evs }))
            }
            "harness:v2:artifact" => {
                let run_id = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or("missing runId")?;
                let resource_id = args
                    .get(1)
                    .and_then(Value::as_str)
                    .ok_or("missing resourceId")?;
                let (view, path) = self
                    .service
                    .open_artifact(run_id, resource_id, OWNER)
                    .map_err(|e| e.to_string())?;
                let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                Ok(json!({
                    "protocolVersion": PROTOCOL_VERSION_V2,
                    "artifact": view,
                    "sizeBytes": size_bytes,
                }))
            }
            _ => Err(format!("Unsupported harness v2 channel '{channel}'")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn tauri_harness_v2_dispatch_and_cancel_stops_before_zip() {
        let base = std::env::temp_dir().join(format!("tauri-hv2-{}", Uuid::new_v4().simple()));
        let state_dir = base.join("state");
        let ws_dir = base.join("ws");
        fs::create_dir_all(&state_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        let csv_path = ws_dir.join("stations.csv");
        fs::write(&csv_path, "station_id,city\n001,Chengdu\n002,\n").unwrap();

        let mgr = NativeHarnessV2Manager::open(&state_dir).unwrap();
        let caps = mgr.handle("harness:v2:capabilities", &[]).unwrap();
        assert_eq!(caps["protocolVersion"], 2);

        let bound = mgr
            .handle(
                "harness:v2:bind",
                &[json!({ "path": csv_path.to_string_lossy() })],
            )
            .unwrap();
        let res_id = bound["resource"]["id"].as_str().unwrap().to_string();

        let draft = json!({
            "protocolVersion": 2,
            "mode": "general",
            "slots": { "stations": { "kind": "file" } },
            "steps": [
                {
                    "id": "read", "tool": "table_read", "toolVersion": 1,
                    "inputs": { "source": [{ "slot": "stations" }] },
                    "params": { "format": "csv", "encoding": "utf-8", "textColumns": ["station_id"] }
                }
            ]
        });
        let prep = mgr
            .handle(
                "harness:v2:prepare",
                &[json!({ "draft": draft, "bindings": { "stations": res_id } })],
            )
            .unwrap();
        let run_id = prep["runId"].as_str().unwrap().to_string();
        assert_eq!(prep["status"], "prepared");

        // Cancel immediately -> transitions to cancelled, zero ZIP produced
        let cancel_res = mgr
            .handle(
                "harness:v2:command",
                &[json!({
                    "protocolVersion": 2,
                    "runId": run_id,
                    "expectedRevision": prep["revision"],
                    "commandId": "cmd-cancel-1",
                    "command": { "type": "cancel" }
                })],
            )
            .unwrap();
        assert_eq!(cancel_res["receipt"]["state"], "cancelled");

        let snap = mgr
            .handle("harness:v2:snapshot", &[json!(run_id)])
            .unwrap();
        assert_eq!(snap["status"], "cancelled");
        assert!(snap["resources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["kind"] != "archive"));

        let _ = fs::remove_dir_all(&base);
    }
}
