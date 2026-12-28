//! Artifact staging, atomic commit, and Tool #27 `artifact_package`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::json;

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::workspace::sha256_file;
use crate::zip_util::{write_zip_bytes, ZipEntry};

pub fn run_staging_dir(data_root: &Path, run_id: &str, attempt_tag: &str) -> PathBuf {
    data_root
        .join("runs")
        .join(run_id)
        .join("staging")
        .join(attempt_tag)
}

pub fn run_artifacts_dir(data_root: &Path, run_id: &str, attempt_tag: &str) -> PathBuf {
    data_root
        .join("runs")
        .join(run_id)
        .join("artifacts")
        .join(attempt_tag)
}

/// Moves a verified staging directory atomically into the immutable artifacts directory.
pub fn promote_staging_dir(staging: &Path, committed: &Path) -> Result<(), HarnessError> {
    if let Some(parent) = committed.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Failed to create artifacts parent dir: {e}"),
            )
        })?;
    }
    fs::rename(staging, committed).map_err(|e| {
        HarnessError::new(
            ErrorCode::InternalError,
            format!("Failed to promote staged artifacts: {e}"),
        )
    })
}

/// Cleans up orphan staging directories left behind by crashes or cancellations.
pub fn cleanup_orphan_staging(data_root: &Path) -> usize {
    let mut removed = 0;
    let runs_dir = data_root.join("runs");
    if let Ok(runs) = fs::read_dir(&runs_dir) {
        for run_entry in runs.flatten() {
            let staging = run_entry.path().join("staging");
            if staging.is_dir() && fs::remove_dir_all(&staging).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Tool #27: `artifact_package` — bundles committed artifacts + manifest.json into a ZIP archive.
pub struct ArtifactPackageTool;

impl ToolExecutor for ArtifactPackageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("artifact_package").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "打包交付成果".into(),
            description: "将任务成果与来源清单打包为可下载的 ZIP 归档".into(),
            keywords: vec![
                "打包".into(),
                "归档".into(),
                "zip".into(),
                "交付".into(),
                "package".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::many(
                "items",
                [
                    ResourceKind::Report,
                    ResourceKind::Verification,
                    ResourceKind::Table,
                    ResourceKind::File,
                    ResourceKind::Document,
                    ResourceKind::Image,
                    ResourceKind::Map,
                    ResourceKind::Vector,
                    ResourceKind::Raster,
                    ResourceKind::IssueSet,
                ],
                1,
                50,
            )],
            outputs: vec![PortSpec::single("archive", ResourceKind::Archive)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "format": { "type": "string", "enum": ["zip"] },
                    "filename": { "type": "string" }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: BTreeSet::new(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let items = call
            .input_bindings
            .get("items")
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'items' input"))?;

        let mut zip_entries = Vec::new();
        let mut manifest_items = Vec::new();
        let mut used_names = BTreeSet::new();

        for binding in items {
            ctx.check_cancelled()?;
            let bytes = fs::read(&binding.path).map_err(|e| {
                HarnessError::new(
                    ErrorCode::NotFound,
                    format!("Failed to read artifact '{}': {e}", binding.label),
                )
            })?;
            let (sha, size) = sha256_file(&binding.path)?;
            let mut entry_name = sanitize_entry_name(&binding.label);
            if used_names.contains(&entry_name) {
                entry_name = format!("{}_{}", binding.resource_id, entry_name);
            }
            used_names.insert(entry_name.clone());

            manifest_items.push(json!({
                "entryName": entry_name,
                "resourceId": binding.resource_id,
                "kind": binding.kind,
                "label": binding.label,
                "sha256": sha,
                "sizeBytes": size,
            }));

            zip_entries.push(ZipEntry {
                name: entry_name,
                data: bytes,
            });
        }

        // manifest.json lists all bundled entries and excludes its own digest.
        let manifest = json!({
            "manifestVersion": 1,
            "runId": ctx.run_id,
            "stepId": ctx.step_id,
            "toolVersion": call.call.tool_version,
            "entries": manifest_items,
        });
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Serialize manifest: {e}"))
        })?;
        zip_entries.push(ZipEntry {
            name: "manifest.json".to_string(),
            data: manifest_bytes,
        });

        let zip_bytes = write_zip_bytes(&zip_entries)?;
        let out_filename = call
            .call
            .params
            .get("filename")
            .and_then(|v| v.as_str())
            .map(sanitize_entry_name)
            .filter(|s| s.ends_with(".zip"))
            .unwrap_or_else(|| "deliverable.zip".to_string());

        ctx.write_staged_bytes(&out_filename, &zip_bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "archive".to_string(),
                kind: ResourceKind::Archive,
                label: out_filename.clone(),
                relative_path: out_filename,
                completeness: Completeness::Full,
                metadata: json!({
                    "format": "zip",
                    "entryCount": zip_entries.len(),
                    "entries": zip_entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
                    "sizeBytes": zip_bytes.len(),
                }),
            }],
            summary: format!("Packaged {} entries into deliverable ZIP", zip_entries.len()),
            warnings: vec![],
            diagnostics: json!({ "entryCount": zip_entries.len() }),
            verification_passed: None,
        })
    }
}

fn sanitize_entry_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "artifact.bin".to_string());
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            _ => c,
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "artifact.bin".to_string()
    } else {
        cleaned
    }
}
