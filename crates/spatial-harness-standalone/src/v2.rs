//! Spatial Harness V2 CLI subcommands (`v2 doctor|bind|prepare|command|status|events|artifact|list|search|describe`).
//! Completely isolated from V1 `jobs_v1` storage and approvals.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use harness_core::{
    CommandEnvelope, Limits, Permission, PlanDraft, ResourceKind, ScopeView, TaskMode,
    ToolSearchRequest, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::register_all_tools;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde::Deserialize;
use serde_json::{json, Value};

type Reply = Result<(u8, Value), String>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareInput {
    draft: PlanDraft,
    #[serde(default)]
    bindings: BTreeMap<String, String>,
    #[serde(default)]
    catalog_revision: Option<u64>,
}

fn data_root() -> Result<PathBuf, String> {
    if let Ok(raw) = std::env::var("SPATIAL_HARNESS_V2_ROOT") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            fs::create_dir_all(&p).map_err(|e| format!("create v2 root: {e}"))?;
            return Ok(p);
        }
    }
    let base = std::env::temp_dir().join("spatial-harness-v2");
    fs::create_dir_all(&base).map_err(|e| format!("create default v2 root: {e}"))?;
    Ok(base)
}

fn owner_and_scope() -> (String, String) {
    let owner = std::env::var("SPATIAL_HARNESS_V2_OWNER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "cli-local".to_string());
    let scope = std::env::var("SPATIAL_HARNESS_V2_SCOPE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "cli-scope".to_string());
    (owner, scope)
}

fn allowed_roots(extra: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(raw) = std::env::var("SPATIAL_HARNESS_V2_ALLOWED_ROOTS") {
        for part in std::env::split_paths(&raw) {
            if !part.as_os_str().is_empty() {
                roots.push(part);
            }
        }
    }
    if roots.is_empty() {
        if let Ok(cwd) = std::env::current_dir() {
            roots.push(cwd);
        }
        if let Some(p) = extra {
            if let Some(parent) = p.parent() {
                roots.push(parent.to_path_buf());
            }
        }
    }
    roots
}

fn build_service() -> Result<HarnessService, String> {
    let root = data_root()?;
    let mut reg = ToolRegistry::new();
    register_all_tools(&mut reg).map_err(|e| e.to_string())?;
    HarnessService::open(&root, reg, Limits::default()).map_err(|e| e.to_string())
}

fn build_scope(owner: &str, scope_id: &str) -> ScopeView {
    let mut scope = ScopeView::empty(owner, scope_id, TaskMode::Hybrid);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope
}

fn build_grant(owner: &str, scope_id: &str, extra_path: Option<&Path>) -> Grant {
    Grant {
        owner: owner.to_string(),
        scope_id: scope_id.to_string(),
        grant_version: 1,
        allowed_roots: allowed_roots(extra_path),
        revoked: false,
    }
}

fn read_stdin_string() -> Result<String, String> {
    let mut buf = String::new();
    io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("read stdin failed: {e}"))?;
    Ok(buf)
}

fn err_reply(err: harness_core::HarnessError) -> Reply {
    Ok((
        2,
        json!({
            "protocolVersion": PROTOCOL_VERSION_V2,
            "error": err,
        }),
    ))
}

pub fn dispatch(args: &[&str], _json_mode: bool) -> Reply {
    let svc = build_service()?;
    let (owner, scope_id) = owner_and_scope();
    let scope = build_scope(&owner, &scope_id);

    match args {
        ["doctor"] => {
            let caps = svc.capabilities(&scope);
            Ok((0, serde_json::to_value(caps).map_err(|e| e.to_string())?))
        }
        ["list"] => {
            let runs = svc.list_runs(&owner).map_err(|e| e.to_string())?;
            Ok((
                0,
                json!({
                    "protocolVersion": PROTOCOL_VERSION_V2,
                    "runs": runs,
                }),
            ))
        }
        ["search", rest @ ..] => {
            let mut query = String::new();
            let mut mode = None;
            let mut it = rest.iter().copied();
            while let Some(flag) = it.next() {
                match flag {
                    "--query" => query = it.next().ok_or("--query requires value")?.to_string(),
                    "--mode" => {
                        let m = it.next().ok_or("--mode requires value")?;
                        mode = Some(match m {
                            "spatial" => TaskMode::Spatial,
                            "general" => TaskMode::General,
                            "hybrid" => TaskMode::Hybrid,
                            _ => return Err(format!("invalid mode '{m}'")),
                        });
                    }
                    _ => return Err(format!("unknown flag '{flag}'")),
                }
            }
            let res = svc.tool_search(
                &ToolSearchRequest {
                    query,
                    mode,
                    input_kind: None,
                    offset: 0,
                    limit: 20,
                },
                &scope,
            );
            Ok((0, serde_json::to_value(res).map_err(|e| e.to_string())?))
        }
        ["describe", name, rest @ ..] => {
            let mut version = None;
            let mut it = rest.iter().copied();
            while let Some(flag) = it.next() {
                if flag == "--version" {
                    let v = it.next().ok_or("--version requires value")?;
                    version = Some(v.parse::<u32>().map_err(|_| "invalid version")?);
                }
            }
            match svc.tool_describe(name, version, &scope) {
                Ok(desc) => Ok((0, serde_json::to_value(desc).map_err(|e| e.to_string())?)),
                Err(e) => err_reply(e),
            }
        }
        ["bind", rest @ ..] => {
            let mut file_path: Option<String> = None;
            let mut kind = ResourceKind::File;
            let mut it = rest.iter().copied();
            while let Some(flag) = it.next() {
                match flag {
                    "--file" => file_path = Some(it.next().ok_or("--file requires path")?.to_string()),
                    "--kind" => {
                        let k = it.next().ok_or("--kind requires value")?;
                        kind = serde_json::from_str(&format!("\"{k}\""))
                            .map_err(|_| format!("invalid resource kind '{k}'"))?;
                    }
                    _ => return Err(format!("unknown flag '{flag}'")),
                }
            }
            let raw_path = file_path.ok_or("v2 bind requires --file <path>")?;
            let p = PathBuf::from(&raw_path);
            let grant = build_grant(&owner, &scope_id, Some(&p));
            match svc.bind(&grant, &p, kind) {
                Ok(view) => Ok((
                    0,
                    json!({
                        "protocolVersion": PROTOCOL_VERSION_V2,
                        "resource": view,
                    }),
                )),
                Err(e) => err_reply(e),
            }
        }
        ["prepare"] => {
            let stdin_raw = read_stdin_string()?;
            let req: PrepareInput = match serde_json::from_str(&stdin_raw) {
                Ok(v) => v,
                Err(e) => {
                    return err_reply(harness_core::HarnessError::new(
                        harness_core::ErrorCode::InvalidParams,
                        format!("Invalid prepare JSON: {e}"),
                    ));
                }
            };
            if let Some(cat_rev) = req.catalog_revision {
                if cat_rev != svc.registry().catalog().revision() {
                    return err_reply(harness_core::HarnessError::new(
                        harness_core::ErrorCode::StaleRevision,
                        "Catalog revision mismatch; re-fetch capabilities",
                    ));
                }
            }
            let grant = build_grant(&owner, &scope_id, None);
            match svc.prepare(&scope, &grant, req.draft, &req.bindings) {
                Ok(snap) => Ok((0, serde_json::to_value(snap).map_err(|e| e.to_string())?)),
                Err(e) => err_reply(e),
            }
        }
        ["command", rest @ ..] => {
            let step_only = rest.contains(&"--step");
            let advance = step_only || rest.contains(&"--advance");
            let stdin_raw = read_stdin_string()?;
            let env: CommandEnvelope = match serde_json::from_str(&stdin_raw) {
                Ok(v) => v,
                Err(e) => {
                    return err_reply(harness_core::HarnessError::new(
                        harness_core::ErrorCode::InvalidParams,
                        format!("Invalid command JSON: {e}"),
                    ));
                }
            };
            let run_id = env.run_id.clone();
            let receipt = match svc.dispatch(&owner, env) {
                Ok(r) => r,
                Err(e) => return err_reply(e),
            };
            let snapshot = if advance {
                let grant = build_grant(&owner, &scope_id, None);
                if step_only {
                    match svc.step_once(&run_id, &grant) {
                        Ok(s) => Some(s),
                        Err(e) => return err_reply(e),
                    }
                } else {
                    match svc.run_until_wait(&run_id, &grant) {
                        Ok(s) => Some(s),
                        Err(e) => return err_reply(e),
                    }
                }
            } else {
                None
            };
            Ok((
                0,
                json!({
                    "protocolVersion": PROTOCOL_VERSION_V2,
                    "receipt": receipt,
                    "snapshot": snapshot,
                }),
            ))
        }
        ["status", run_id] => match svc.snapshot(run_id, &owner) {
            Ok(snap) => Ok((0, serde_json::to_value(snap).map_err(|e| e.to_string())?)),
            Err(e) => err_reply(e),
        },
        ["events", run_id, rest @ ..] => {
            let mut after_seq = 0u64;
            let mut it = rest.iter().copied();
            while let Some(flag) = it.next() {
                if flag == "--after-seq" {
                    let v = it.next().ok_or("--after-seq requires value")?;
                    after_seq = v.parse::<u64>().map_err(|_| "invalid after-seq")?;
                }
            }
            match svc.events(run_id, &owner, after_seq) {
                Ok(evs) => Ok((
                    0,
                    json!({
                        "protocolVersion": PROTOCOL_VERSION_V2,
                        "events": evs,
                    }),
                )),
                Err(e) => err_reply(e),
            }
        }
        ["artifact", run_id, resource_id, rest @ ..] => {
            let mut output_copy: Option<PathBuf> = None;
            let mut it = rest.iter().copied();
            while let Some(flag) = it.next() {
                if flag == "--output" {
                    let p = it.next().ok_or("--output requires path")?;
                    output_copy = Some(PathBuf::from(p));
                }
            }
            match svc.open_artifact(run_id, resource_id, &owner) {
                Ok((view, path)) => {
                    if let Some(dst) = output_copy {
                        fs::copy(&path, &dst).map_err(|e| format!("copy artifact: {e}"))?;
                    }
                    Ok((
                        0,
                        json!({
                            "protocolVersion": PROTOCOL_VERSION_V2,
                            "artifact": view,
                            "sizeBytes": fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                        }),
                    ))
                }
                Err(e) => err_reply(e),
            }
        }
        _ => Err("Unknown v2 subcommand. Use: v2 doctor|bind|prepare|command|status|events|artifact|list|search|describe".into()),
    }
}
