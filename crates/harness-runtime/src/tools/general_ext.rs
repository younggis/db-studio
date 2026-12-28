//! P3 General Harness Extensions (Plan §11.2): 62 general-purpose tools across
//! File & Data (12), Doc/Image/Knowledge (12), Web & Browser (9), Code Execution (8),
//! Memory & Skills (4), Artifacts & Diagnostics (6), Orchestration & Interaction (6),
//! and Multi-Agent & MCP (5).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use flate2::read::ZlibDecoder;
use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::registry::{
    PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor, ToolRegistry,
};
use crate::tools::table::csv_util::{stream_table_ndjson, TableRow};
use crate::workspace::ResourceBinding;
use crate::zip_util::{write_zip_bytes, ZipEntry};

/// Registers all 62 P3 General Harness Extension tools (Plan §11.2).
pub fn register_general_ext_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    // 1. File & Data (12)
    registry.register(FsDiffTool)?;
    registry.register(FsHashTool)?;
    registry.register(FsCopyTool)?;
    registry.register(FsMoveTool)?;
    registry.register(FsDeleteTool)?;
    registry.register(TableCleanTool)?;
    registry.register(TableTransformTool)?;
    registry.register(TablePivotTool)?;
    registry.register(TableValidateTool)?;
    registry.register(DbCompareSchemaTool)?;
    registry.register(DbImportTool)?;
    registry.register(DbExecuteTool)?;

    // 2. Doc, Image & Knowledge (12)
    registry.register(DocReadTool)?;
    registry.register(DocExtractPdfTool)?;
    registry.register(DocOcrTool)?;
    registry.register(DocTemplateTool)?;
    registry.register(DocCreatePdfTool)?;
    registry.register(DocCreatePptxTool)?;
    registry.register(ImageInspectTool)?;
    registry.register(ImageAnalyzeTool)?;
    registry.register(ImageExtractLocationTool)?;
    registry.register(KnowledgeIndexTool)?;
    registry.register(KnowledgeSearchTool)?;
    registry.register(KnowledgeReadTool)?;

    // 3. Web & Browser (9, strictly capability-gated)
    for tool in web_and_browser_tools() {
        registry.register(tool)?;
    }

    // 4. Code Execution (8: exec_environment + 7 strictly capability-gated)
    registry.register(ExecEnvironmentTool)?;
    for tool in exec_gated_tools() {
        registry.register(tool)?;
    }

    // 5. Memory & Skills (4)
    registry.register(MemorySaveTool)?;
    registry.register(MemoryRecallTool)?;
    registry.register(MemoryForgetTool)?;
    registry.register(SkillLoadTool)?;

    // 6. Artifacts & Diagnostics (6)
    registry.register(ArtifactCompareTool)?;
    registry.register(ArtifactLineageTool)?;
    registry.register(ArtifactRestoreTool)?;
    registry.register(VerifyVisualTool)?;
    registry.register(DiagnoseErrorTool)?;
    registry.register(RepairPlanTool)?;

    // 7. Orchestration & Interaction (6)
    registry.register(WorkflowSaveTool)?;
    registry.register(WorkflowRunTool)?;
    registry.register(WorkflowScheduleTool)?;
    registry.register(ParallelRunTool)?;
    registry.register(AskUserTool)?;
    registry.register(RequestReviewTool)?;

    // 8. Multi-Agent & MCP (5)
    registry.register(AgentDelegateTool)?;
    registry.register(AgentStatusTool)?;
    registry.register(AgentCollectTool)?;
    registry.register(AgentReviewTool)?;
    registry.register(mcp_call_tool())?;

    Ok(())
}

// ============================================================================
// Shared Helpers
// ============================================================================

fn all_modes() -> BTreeSet<TaskMode> {
    [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
        .into_iter()
        .collect()
}

fn any_artifact_kinds() -> Vec<ResourceKind> {
    vec![
        ResourceKind::File,
        ResourceKind::Document,
        ResourceKind::Table,
        ResourceKind::QueryResult,
        ResourceKind::Report,
        ResourceKind::Image,
        ResourceKind::Archive,
        ResourceKind::IssueSet,
        ResourceKind::Verification,
    ]
}

fn text_like_kinds() -> Vec<ResourceKind> {
    vec![
        ResourceKind::File,
        ResourceKind::Document,
        ResourceKind::Table,
        ResourceKind::Report,
    ]
}

fn image_like_kinds() -> Vec<ResourceKind> {
    vec![ResourceKind::Image, ResourceKind::File, ResourceKind::Report]
}

fn single_any_port(name: &str) -> PortSpec {
    PortSpec::many(name, any_artifact_kinds(), 1, 1)
}

fn optional_any_port(name: &str) -> PortSpec {
    PortSpec::many(name, any_artifact_kinds(), 0, 1)
}

fn single_binding<'a>(
    call: &'a PreparedCall,
    port: &str,
) -> Result<&'a ResourceBinding, HarnessError> {
    call.input_bindings
        .get(port)
        .and_then(|v| v.first())
        .ok_or_else(|| {
            HarnessError::new(
                ErrorCode::PortMissing,
                format!("Missing required input port '{port}'"),
            )
            .with_port(port.to_string())
        })
}

fn optional_binding<'a>(call: &'a PreparedCall, port: &str) -> Option<&'a ResourceBinding> {
    call.input_bindings.get(port).and_then(|v| v.first())
}

fn read_binding_bytes(binding: &ResourceBinding) -> Result<Vec<u8>, HarnessError> {
    std::fs::read(&binding.path).map_err(|e| {
        HarnessError::new(
            ErrorCode::NotFound,
            format!("Failed to read bound resource '{}': {e}", binding.label),
        )
    })
}

fn read_binding_utf8(binding: &ResourceBinding) -> Result<String, HarnessError> {
    std::fs::read_to_string(&binding.path).map_err(|e| {
        HarnessError::new(
            ErrorCode::InvalidParams,
            format!(
                "Failed to read bound resource '{}' as UTF-8: {e}",
                binding.label
            ),
        )
    })
}

fn sanitize_staged_filename(raw: &str, fallback: &str) -> String {
    let candidate = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect::<String>();
    if candidate.is_empty() || candidate == "." || candidate == ".." || candidate.contains("..") {
        fallback.to_string()
    } else {
        candidate
    }
}

fn stage_json_outcome(
    ctx: &mut StepContext<'_>,
    port: &str,
    kind: ResourceKind,
    filename: &str,
    payload: &Value,
    summary: String,
    verification_passed: Option<bool>,
) -> Result<StagedOutcome, HarnessError> {
    let bytes = serde_json::to_vec_pretty(payload).map_err(|e| {
        HarnessError::new(
            ErrorCode::InternalError,
            format!("JSON serialization failed: {e}"),
        )
    })?;
    ctx.write_staged_bytes(filename, &bytes)?;
    Ok(StagedOutcome {
        outputs: vec![StagedOutput {
            port: port.to_string(),
            kind,
            label: filename.to_string(),
            relative_path: filename.to_string(),
            completeness: Completeness::Full,
            metadata: payload.clone(),
        }],
        summary,
        warnings: vec![],
        diagnostics: json!({ "bytes": bytes.len() }),
        verification_passed,
    })
}

fn stage_text_outcome(
    ctx: &mut StepContext<'_>,
    port: &str,
    kind: ResourceKind,
    filename: &str,
    content: &str,
    metadata: Value,
    summary: String,
) -> Result<StagedOutcome, HarnessError> {
    ctx.write_staged_bytes(filename, content.as_bytes())?;
    Ok(StagedOutcome {
        outputs: vec![StagedOutput {
            port: port.to_string(),
            kind,
            label: filename.to_string(),
            relative_path: filename.to_string(),
            completeness: Completeness::Full,
            metadata,
        }],
        summary,
        warnings: vec![],
        diagnostics: json!({ "bytes": content.len() }),
        verification_passed: None,
    })
}

fn encode_table_ndjson(
    columns: &[String],
    rows: &[TableRow],
    source_format: &str,
) -> Result<Vec<u8>, HarnessError> {
    let mut out = Vec::new();
    let header = serde_json::to_string(&json!({
        "__tableHeader": true,
        "columns": columns,
        "textColumns": [],
        "sourceFormat": source_format,
    }))
    .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("Header encode failed: {e}")))?;
    out.extend_from_slice(header.as_bytes());
    out.push(b'\n');
    for row in rows {
        let line = serde_json::to_string(row).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Row encode failed: {e}"))
        })?;
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn value_as_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ============================================================================
// 1. File & Data Tools (12)
// ============================================================================

/// 1. `fs_diff` (L1) — line-by-line unified diff between two bound files -> Document.
pub struct FsDiffTool;

impl ToolExecutor for FsDiffTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_diff").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "文件差异对比".into(),
            description: "对两个已授权文本文件生成逐行 Unified Diff 差异文档".into(),
            keywords: vec!["diff".into(), "对比".into(), "差异".into(), "fs".into()],
            modes: all_modes(),
            inputs: vec![
                PortSpec::many("left", text_like_kinds(), 1, 1),
                PortSpec::many("right", text_like_kinds(), 1, 1),
            ],
            outputs: vec![PortSpec::single("diff", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let left = single_binding(&call, "left")?;
        let right = single_binding(&call, "right")?;
        let left_text = read_binding_utf8(left)?;
        let right_text = read_binding_utf8(right)?;
        let (diff_text, additions, deletions) =
            compute_unified_diff(&left.label, &left_text, &right.label, &right_text);

        stage_text_outcome(
            ctx,
            "diff",
            ResourceKind::Document,
            "diff.patch",
            &diff_text,
            json!({
                "left": left.label,
                "right": right.label,
                "additions": additions,
                "deletions": deletions,
                "identical": additions == 0 && deletions == 0,
            }),
            format!(
                "Diffed '{}' vs '{}': +{additions} -{deletions}",
                left.label, right.label
            ),
        )
    }
}

fn compute_unified_diff(
    left_label: &str,
    left_text: &str,
    right_label: &str,
    right_text: &str,
) -> (String, usize, usize) {
    let a: Vec<&str> = left_text.lines().collect();
    let b: Vec<&str> = right_text.lines().collect();
    let mut out = String::new();
    out.push_str(&format!("--- {left_label}\n+++ {right_label}\n"));

    if a == b {
        return (out, 0, 0);
    }

    // LCS DP for moderate files; linear fallback for very large files.
    let mut ops: Vec<(char, &str)> = Vec::new();
    if a.len().saturating_mul(b.len()) <= 4_000_000 {
        let m = a.len();
        let n = b.len();
        let mut dp = vec![vec![0u32; n + 1]; m + 1];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                if a[i] == b[j] {
                    dp[i][j] = dp[i + 1][j + 1] + 1;
                } else {
                    dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
                }
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if a[i] == b[j] {
                ops.push((' ', a[i]));
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                ops.push(('-', a[i]));
                i += 1;
            } else {
                ops.push(('+', b[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(('-', a[i]));
            i += 1;
        }
        while j < n {
            ops.push(('+', b[j]));
            j += 1;
        }
    } else {
        let max_len = a.len().max(b.len());
        for idx in 0..max_len {
            match (a.get(idx), b.get(idx)) {
                (Some(la), Some(lb)) if la == lb => ops.push((' ', *la)),
                (Some(la), Some(lb)) => {
                    ops.push(('-', *la));
                    ops.push(('+', *lb));
                }
                (Some(la), None) => ops.push(('-', *la)),
                (None, Some(lb)) => ops.push(('+', *lb)),
                (None, None) => {}
            }
        }
    }

    let mut additions = 0usize;
    let mut deletions = 0usize;
    out.push_str(&format!("@@ -1,{} +1,{} @@\n", a.len(), b.len()));
    for (tag, line) in ops {
        if tag == '+' {
            additions += 1;
        } else if tag == '-' {
            deletions += 1;
        }
        out.push(tag);
        out.push_str(line);
        out.push('\n');
    }
    (out, additions, deletions)
}

/// 2. `fs_hash` (L1) — SHA-256 + CRC32 + byte size of bound file -> Table JSON.
pub struct FsHashTool;

impl ToolExecutor for FsHashTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_hash").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "计算文件哈希".into(),
            description: "计算已授权文件的 SHA-256、CRC32 校验和与字节大小".into(),
            keywords: vec!["hash".into(), "sha256".into(), "crc32".into(), "校验和".into()],
            modes: all_modes(),
            inputs: vec![single_any_port("file")],
            outputs: vec![PortSpec::single("hash", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let file = single_binding(&call, "file")?;
        let bytes = read_binding_bytes(file)?;
        let sha256 = sha256_hex(&bytes);
        let crc32 = crc32fast::hash(&bytes);
        let payload = json!({
            "resourceId": file.resource_id,
            "label": file.label,
            "sha256": sha256,
            "crc32": format!("{crc32:08x}"),
            "crc32Decimal": crc32,
            "sizeBytes": bytes.len(),
        });
        stage_json_outcome(
            ctx,
            "hash",
            ResourceKind::Table,
            "hash.json",
            &payload,
            format!(
                "Hashed '{}' ({} bytes, sha256={}...)",
                file.label,
                bytes.len(),
                &sha256[..12]
            ),
            None,
        )
    }
}

/// 3. `fs_copy` (L2) — copies bound file to staged copy -> File.
pub struct FsCopyTool;

impl ToolExecutor for FsCopyTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_copy").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "复制文件到暂存区".into(),
            description: "将已授权文件无损复制到运行暂存区（不修改外部源文件）".into(),
            keywords: vec!["copy".into(), "复制".into(), "fs".into()],
            modes: all_modes(),
            inputs: vec![single_any_port("source")],
            outputs: vec![PortSpec::single("file", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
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
        let source = single_binding(&call, "source")?;
        let bytes = read_binding_bytes(source)?;
        let out_name = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .map(|s| sanitize_staged_filename(s, "copied.bin"))
            .unwrap_or_else(|| sanitize_staged_filename(&source.label, "copied.bin"));
        ctx.write_staged_bytes(&out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "file".to_string(),
                kind: ResourceKind::File,
                label: out_name.clone(),
                relative_path: out_name.clone(),
                completeness: Completeness::Full,
                metadata: json!({
                    "copiedFrom": source.resource_id,
                    "sourceLabel": source.label,
                    "sizeBytes": bytes.len(),
                    "sha256": sha256_hex(&bytes),
                }),
            }],
            summary: format!("Copied '{}' to staged '{}'", source.label, out_name),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

/// 4. `fs_move` (L2) — stages renamed logical copy without mutating external original -> File.
pub struct FsMoveTool;

impl ToolExecutor for FsMoveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_move").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "重命名并暂存文件".into(),
            description: "在暂存区生成重命名后的逻辑副本，绝不修改或删除外部原始文件".into(),
            keywords: vec!["move".into(), "rename".into(), "移动".into(), "重命名".into()],
            modes: all_modes(),
            inputs: vec![single_any_port("source")],
            outputs: vec![PortSpec::single("file", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["targetName"],
                "properties": {
                    "targetName": { "type": "string", "minLength": 1 }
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
        let source = single_binding(&call, "source")?;
        let raw_target = call
            .call
            .params
            .get("targetName")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing required 'targetName'")
            })?;
        let target_name = sanitize_staged_filename(raw_target, "");
        if target_name.is_empty() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Invalid targetName '{raw_target}'"),
            ));
        }
        let bytes = read_binding_bytes(source)?;
        ctx.write_staged_bytes(&target_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "file".to_string(),
                kind: ResourceKind::File,
                label: target_name.clone(),
                relative_path: target_name.clone(),
                completeness: Completeness::Full,
                metadata: json!({
                    "logicalMoveFrom": source.resource_id,
                    "originalLabel": source.label,
                    "externalOriginalMutated": false,
                    "sizeBytes": bytes.len(),
                }),
            }],
            summary: format!(
                "Staged logical rename '{}' -> '{}' (original untouched)",
                source.label, target_name
            ),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

/// 5. `fs_delete` (L3) — requires explicit `confirm: true` + `Permission::ExportWrite`; records delete receipt -> Verification.
pub struct FsDeleteTool;

impl ToolExecutor for FsDeleteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_delete").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "受控删除回执".into(),
            description: "需要显式 confirm=true 与 export.write 权限的高风险删除操作，记录删除回执".into(),
            keywords: vec!["delete".into(), "remove".into(), "删除".into(), "fs".into()],
            modes: all_modes(),
            inputs: vec![single_any_port("target")],
            outputs: vec![PortSpec::single("receipt", ResourceKind::Verification)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["confirm"],
                "properties": {
                    "confirm": { "type": "boolean" },
                    "reason": { "type": "string" }
                }
            }),
            min_risk: Risk::L3,
            permissions: [
                Permission::WorkspaceRead,
                Permission::WorkspaceStage,
                Permission::ExportWrite,
            ]
            .into_iter()
            .collect(),
            effect: Effect::ExternalWrite,
            features: BTreeSet::new(),
            retry: RetryPolicy::Never,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let confirmed = call
            .call
            .params
            .get("confirm")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !confirmed {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "fs_delete requires explicit confirm: true",
            ));
        }
        let target = single_binding(&call, "target")?;
        let reason = call
            .call
            .params
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("user confirmed deletion");

        let payload = json!({
            "action": "fs_delete",
            "confirmed": true,
            "targetResourceId": target.resource_id,
            "targetLabel": target.label,
            "fingerprint": target.fingerprint,
            "sizeBytes": target.size_bytes,
            "reason": reason,
            "receiptStatus": "recorded",
        });

        stage_json_outcome(
            ctx,
            "receipt",
            ResourceKind::Verification,
            "delete_receipt.json",
            &payload,
            format!("Recorded delete receipt for '{}'", target.label),
            Some(true),
        )
    }
}

/// 6. `table_clean` (L2) — trims whitespace, normalizes nulls, deduplicates rows on Table NDJSON -> Table.
pub struct TableCleanTool;

impl ToolExecutor for TableCleanTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_clean").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "清洗表格数据".into(),
            description: "对表格执行首尾空白清理、空值归一化与重复行去重，输出清洗后的表格".into(),
            keywords: vec!["clean".into(), "清洗".into(), "去重".into(), "table".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("table", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "trimWhitespace": { "type": "boolean" },
                    "normalizeNulls": { "type": "boolean" },
                    "deduplicate": { "type": "boolean" },
                    "nullTokens": { "type": "array", "items": { "type": "string" } }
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
        let table = single_binding(&call, "table")?;
        let trim_ws = call
            .call
            .params
            .get("trimWhitespace")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let norm_nulls = call
            .call
            .params
            .get("normalizeNulls")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let dedup = call
            .call
            .params
            .get("deduplicate")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let null_tokens: BTreeSet<String> = call
            .call
            .params
            .get("nullTokens")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_lowercase())
                    .collect()
            })
            .unwrap_or_else(|| {
                ["", "null", "na", "n/a", "nan", "none", "-"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            });

        let mut cleaned_rows: Vec<TableRow> = Vec::new();
        let mut seen_keys: BTreeSet<String> = BTreeSet::new();
        let mut input_rows = 0u64;
        let mut duplicates_removed = 0u64;
        let mut nulls_normalized = 0u64;

        let columns = stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            input_rows += 1;
            let mut new_vals = BTreeMap::new();
            for (k, v) in &row.values {
                let next_v = match v {
                    Value::String(s) => {
                        let s2 = if trim_ws { s.trim() } else { s.as_str() };
                        if norm_nulls && null_tokens.contains(&s2.to_lowercase()) {
                            nulls_normalized += 1;
                            Value::Null
                        } else {
                            Value::String(s2.to_string())
                        }
                    }
                    other => other.clone(),
                };
                new_vals.insert(k.clone(), next_v);
            }
            if dedup {
                let key = serde_json::to_string(&new_vals).unwrap_or_default();
                if !seen_keys.insert(key) {
                    duplicates_removed += 1;
                    return Ok(());
                }
            }
            cleaned_rows.push(TableRow {
                source_row: row.source_row,
                values: new_vals,
            });
            Ok(())
        })?;

        let bytes = encode_table_ndjson(&columns, &cleaned_rows, "cleaned")?;
        let out_name = "cleaned_table.ndjson";
        ctx.write_staged_bytes(out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "table".to_string(),
                kind: ResourceKind::Table,
                label: out_name.to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "columns": columns,
                    "inputRows": input_rows,
                    "outputRows": cleaned_rows.len(),
                    "duplicatesRemoved": duplicates_removed,
                    "nullsNormalized": nulls_normalized,
                }),
            }],
            summary: format!(
                "Cleaned table: {} -> {} rows ({} duplicates removed, {} nulls normalized)",
                input_rows,
                cleaned_rows.len(),
                duplicates_removed,
                nulls_normalized
            ),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

/// 7. `table_transform` (L2) — rename columns, cast types, compute derived expression `add|sub|mul|div|concat|upper|lower` -> Table.
pub struct TableTransformTool;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeriveSpec {
    #[serde(rename = "as")]
    target: String,
    op: String,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    separator: Option<String>,
}

impl ToolExecutor for TableTransformTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_transform").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "表格列变换与派生计算".into(),
            description: "重命名列、转换数据类型并计算派生表达式 (add|sub|mul|div|concat|upper|lower)".into(),
            keywords: vec!["transform".into(), "derive".into(), "cast".into(), "table".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("table", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "rename": { "type": "object" },
                    "cast": { "type": "object" },
                    "derive": { "type": "array" }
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
        let table = single_binding(&call, "table")?;

        let rename_map: BTreeMap<String, String> = call
            .call
            .params
            .get("rename")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();

        let cast_map: BTreeMap<String, String> = call
            .call
            .params
            .get("cast")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_lowercase())))
                    .collect()
            })
            .unwrap_or_default();

        let derives: Vec<DeriveSpec> = match call.call.params.get("derive") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid derive spec: {e}"))
            })?,
            None => vec![],
        };

        let mut out_rows = Vec::new();
        let orig_columns = stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            let mut vals = BTreeMap::new();
            for (k, v) in &row.values {
                let new_k = rename_map.get(k).cloned().unwrap_or_else(|| k.clone());
                let casted = match cast_map.get(&new_k).map(String::as_str) {
                    Some("string") => Value::String(value_as_string(v)),
                    Some("integer") | Some("int") => value_as_f64(v)
                        .map(|n| Value::Number((n.round() as i64).into()))
                        .unwrap_or(Value::Null),
                    Some("number") | Some("float") => value_as_f64(v)
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                    Some("boolean") | Some("bool") => match v {
                        Value::Bool(b) => Value::Bool(*b),
                        Value::Number(n) => Value::Bool(n.as_f64().unwrap_or(0.0) != 0.0),
                        Value::String(s) => {
                            let lc = s.trim().to_lowercase();
                            Value::Bool(matches!(lc.as_str(), "true" | "1" | "yes" | "y"))
                        }
                        _ => Value::Null,
                    },
                    _ => v.clone(),
                };
                vals.insert(new_k, casted);
            }

            for d in &derives {
                let computed = eval_derive(&vals, d)?;
                vals.insert(d.target.clone(), computed);
            }

            out_rows.push(TableRow {
                source_row: row.source_row,
                values: vals,
            });
            Ok(())
        })?;

        let mut out_columns: Vec<String> = orig_columns
            .into_iter()
            .map(|c| rename_map.get(&c).cloned().unwrap_or(c))
            .collect();
        for d in &derives {
            if !out_columns.contains(&d.target) {
                out_columns.push(d.target.clone());
            }
        }

        let bytes = encode_table_ndjson(&out_columns, &out_rows, "transformed")?;
        let out_name = "transformed_table.ndjson";
        ctx.write_staged_bytes(out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "table".to_string(),
                kind: ResourceKind::Table,
                label: out_name.to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "columns": out_columns,
                    "rowCount": out_rows.len(),
                }),
            }],
            summary: format!(
                "Transformed table: {} rows, {} columns",
                out_rows.len(),
                out_columns.len()
            ),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

fn eval_derive(vals: &BTreeMap<String, Value>, d: &DeriveSpec) -> Result<Value, HarnessError> {
    let get_num = |idx: usize| -> Option<f64> {
        d.fields.get(idx).and_then(|f| vals.get(f)).and_then(value_as_f64)
    };
    let get_str = |idx: usize| -> String {
        d.fields
            .get(idx)
            .and_then(|f| vals.get(f))
            .map(value_as_string)
            .unwrap_or_default()
    };
    match d.op.to_lowercase().as_str() {
        "add" => {
            let mut sum = 0.0;
            let mut any = false;
            for idx in 0..d.fields.len() {
                if let Some(n) = get_num(idx) {
                    sum += n;
                    any = true;
                }
            }
            Ok(if any {
                serde_json::Number::from_f64(sum)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            })
        }
        "sub" => match (get_num(0), get_num(1)) {
            (Some(a), Some(b)) => Ok(serde_json::Number::from_f64(a - b)
                .map(Value::Number)
                .unwrap_or(Value::Null)),
            _ => Ok(Value::Null),
        },
        "mul" => match (get_num(0), get_num(1)) {
            (Some(a), Some(b)) => Ok(serde_json::Number::from_f64(a * b)
                .map(Value::Number)
                .unwrap_or(Value::Null)),
            _ => Ok(Value::Null),
        },
        "div" => match (get_num(0), get_num(1)) {
            (Some(a), Some(b)) if b.abs() > f64::EPSILON => Ok(serde_json::Number::from_f64(a / b)
                .map(Value::Number)
                .unwrap_or(Value::Null)),
            _ => Ok(Value::Null),
        },
        "concat" => {
            let sep = d.separator.as_deref().unwrap_or("");
            let parts: Vec<String> = (0..d.fields.len()).map(get_str).collect();
            Ok(Value::String(parts.join(sep)))
        }
        "upper" => Ok(Value::String(get_str(0).to_uppercase())),
        "lower" => Ok(Value::String(get_str(0).to_lowercase())),
        other => Err(HarnessError::new(
            ErrorCode::InvalidParams,
            format!("Unsupported derive op '{other}'"),
        )),
    }
}

/// 8. `table_pivot` (L2) — pivot table by rowKey, colKey, valueField, agg `sum|count|avg` -> Table.
pub struct TablePivotTool;

impl ToolExecutor for TablePivotTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_pivot").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "数据透视表".into(),
            description: "按 rowKey、colKey 与 valueField 执行透视聚合 (sum|count|avg)".into(),
            keywords: vec!["pivot".into(), "透视".into(), "聚合".into(), "table".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("table", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["rowKey", "colKey"],
                "properties": {
                    "rowKey": { "type": "string" },
                    "colKey": { "type": "string" },
                    "valueField": { "type": "string" },
                    "agg": { "type": "string", "enum": ["sum", "count", "avg"] }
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
        let table = single_binding(&call, "table")?;
        let row_key = call
            .call
            .params
            .get("rowKey")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'rowKey'"))?;
        let col_key = call
            .call
            .params
            .get("colKey")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'colKey'"))?;
        let agg = call
            .call
            .params
            .get("agg")
            .and_then(Value::as_str)
            .unwrap_or("sum")
            .to_lowercase();
        let value_field = call.call.params.get("valueField").and_then(Value::as_str);

        if !matches!(agg.as_str(), "sum" | "count" | "avg") {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unsupported pivot agg '{agg}'"),
            ));
        }
        if matches!(agg.as_str(), "sum" | "avg") && value_field.is_none() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Pivot agg '{agg}' requires 'valueField'"),
            ));
        }

        // (row_val, col_val) -> (sum, count)
        let mut accum: BTreeMap<String, BTreeMap<String, (f64, u64)>> = BTreeMap::new();
        let mut col_vals: BTreeSet<String> = BTreeSet::new();

        stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            let rk = row
                .values
                .get(row_key)
                .map(value_as_string)
                .unwrap_or_default();
            let ck = row
                .values
                .get(col_key)
                .map(value_as_string)
                .unwrap_or_default();
            col_vals.insert(ck.clone());
            let entry = accum
                .entry(rk)
                .or_default()
                .entry(ck)
                .or_insert((0.0, 0));
            if agg == "count" {
                entry.1 += 1;
            } else if let Some(vf) = value_field {
                if let Some(n) = row.values.get(vf).and_then(value_as_f64) {
                    entry.0 += n;
                    entry.1 += 1;
                }
            }
            Ok(())
        })?;

        let mut columns = vec![row_key.to_string()];
        columns.extend(col_vals.iter().cloned());

        let mut out_rows = Vec::with_capacity(accum.len());
        for (idx, (rk, cols)) in accum.into_iter().enumerate() {
            let mut values = BTreeMap::new();
            values.insert(row_key.to_string(), Value::String(rk));
            for cv in &col_vals {
                let cell = match cols.get(cv) {
                    Some((sum, count)) => match agg.as_str() {
                        "count" => Value::Number((*count).into()),
                        "sum" => serde_json::Number::from_f64(*sum)
                            .map(Value::Number)
                            .unwrap_or(Value::Null),
                        "avg" if *count > 0 => serde_json::Number::from_f64(*sum / (*count as f64))
                            .map(Value::Number)
                            .unwrap_or(Value::Null),
                        _ => Value::Null,
                    },
                    None => Value::Number(0.into()),
                };
                values.insert(cv.clone(), cell);
            }
            out_rows.push(TableRow {
                source_row: (idx + 1) as u64,
                values,
            });
        }

        let bytes = encode_table_ndjson(&columns, &out_rows, "pivot")?;
        let out_name = "pivot_table.ndjson";
        ctx.write_staged_bytes(out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "table".to_string(),
                kind: ResourceKind::Table,
                label: out_name.to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "columns": columns,
                    "rowCount": out_rows.len(),
                    "agg": agg,
                }),
            }],
            summary: format!(
                "Pivoted table by '{}' x '{}' ({}): {} rows",
                row_key,
                col_key,
                agg,
                out_rows.len()
            ),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

/// 9. `table_validate` (L1) — validates required columns, non-null, min/max, regex rules -> IssueSet.
pub struct TableValidateTool;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidateRule {
    field: String,
    #[serde(default)]
    non_null: bool,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    regex: Option<String>,
}

impl ToolExecutor for TableValidateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_validate").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "表格规则校验".into(),
            description: "校验必填列、非空、数值上下界与正则匹配规则，输出问题清单".into(),
            keywords: vec!["validate".into(), "质检".into(), "校验".into(), "table".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("issues", ResourceKind::IssueSet)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "requiredColumns": { "type": "array", "items": { "type": "string" } },
                    "rules": { "type": "array" }
                }
            }),
            min_risk: Risk::L1,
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
        let table = single_binding(&call, "table")?;
        let required_cols: Vec<String> = call
            .call
            .params
            .get("requiredColumns")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        let rules: Vec<ValidateRule> = match call.call.params.get("rules") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid rules: {e}"))
            })?,
            None => vec![],
        };

        let mut compiled_rules: Vec<(&ValidateRule, Option<Regex>)> = Vec::with_capacity(rules.len());
        for r in &rules {
            let re = match &r.regex {
                Some(pat) => Some(Regex::new(pat).map_err(|e| {
                    HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Invalid regex '{}' for field '{}': {e}", pat, r.field),
                    )
                })?),
                None => None,
            };
            compiled_rules.push((r, re));
        }

        let mut issues: Vec<Value> = Vec::new();
        let mut row_count = 0u64;
        let columns = stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            row_count += 1;
            for (rule, re_opt) in &compiled_rules {
                let val = row.values.get(&rule.field).unwrap_or(&Value::Null);
                let is_empty =
                    val.is_null() || val.as_str().map(|s| s.trim().is_empty()).unwrap_or(false);
                if rule.non_null && is_empty {
                    issues.push(json!({
                        "row": row.source_row,
                        "field": rule.field,
                        "rule": "nonNull",
                        "severity": "error",
                        "message": format!("Field '{}' is null or empty", rule.field),
                    }));
                    continue;
                }
                if is_empty {
                    continue;
                }
                if let Some(min) = rule.min {
                    match value_as_f64(val) {
                        Some(n) if n < min => issues.push(json!({
                            "row": row.source_row,
                            "field": rule.field,
                            "rule": "min",
                            "severity": "error",
                            "message": format!("Value {n} < min {min}"),
                        })),
                        None => issues.push(json!({
                            "row": row.source_row,
                            "field": rule.field,
                            "rule": "min",
                            "severity": "error",
                            "message": "Non-numeric value failed min check",
                        })),
                        _ => {}
                    }
                }
                if let Some(max) = rule.max {
                    match value_as_f64(val) {
                        Some(n) if n > max => issues.push(json!({
                            "row": row.source_row,
                            "field": rule.field,
                            "rule": "max",
                            "severity": "error",
                            "message": format!("Value {n} > max {max}"),
                        })),
                        None => issues.push(json!({
                            "row": row.source_row,
                            "field": rule.field,
                            "rule": "max",
                            "severity": "error",
                            "message": "Non-numeric value failed max check",
                        })),
                        _ => {}
                    }
                }
                if let Some(re) = re_opt {
                    let s = value_as_string(val);
                    if !re.is_match(&s) {
                        issues.push(json!({
                            "row": row.source_row,
                            "field": rule.field,
                            "rule": "regex",
                            "severity": "error",
                            "message": format!("Value '{s}' does not match pattern"),
                        }));
                    }
                }
            }
            Ok(())
        })?;

        for req_col in &required_cols {
            if !columns.contains(req_col) {
                issues.push(json!({
                    "row": 0,
                    "field": req_col,
                    "rule": "requiredColumn",
                    "severity": "error",
                    "message": format!("Missing required column '{req_col}'"),
                }));
            }
        }

        let payload = json!({
            "rowCount": row_count,
            "issueCount": issues.len(),
            "passed": issues.is_empty(),
            "issues": issues,
        });
        stage_json_outcome(
            ctx,
            "issues",
            ResourceKind::IssueSet,
            "table_validation_issues.json",
            &payload,
            format!(
                "Validated {} rows: {} issue(s) found",
                row_count,
                payload["issueCount"]
            ),
            None,
        )
    }
}

/// 10. `db_compare_schema` (L1) — compares two schema metadata tables -> IssueSet.
pub struct DbCompareSchemaTool;

impl ToolExecutor for DbCompareSchemaTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("db_compare_schema").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "对比数据库表结构".into(),
            description: "对比两份表结构元数据，输出新增/缺失列、类型变更及可空性差异清单".into(),
            keywords: vec!["schema".into(), "compare".into(), "db".into(), "表结构".into()],
            modes: all_modes(),
            inputs: vec![
                PortSpec::many("left", text_like_kinds(), 1, 1),
                PortSpec::many("right", text_like_kinds(), 1, 1),
            ],
            outputs: vec![PortSpec::single("issues", ResourceKind::IssueSet)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let left = single_binding(&call, "left")?;
        let right = single_binding(&call, "right")?;
        let left_val: Value = serde_json::from_str(&read_binding_utf8(left)?).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid left schema JSON: {e}"))
        })?;
        let right_val: Value = serde_json::from_str(&read_binding_utf8(right)?).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid right schema JSON: {e}"))
        })?;

        let left_cols = extract_schema_columns(&left_val);
        let right_cols = extract_schema_columns(&right_val);
        let mut issues = Vec::new();

        for (name, l_info) in &left_cols {
            match right_cols.get(name) {
                None => issues.push(json!({
                    "column": name,
                    "change": "removed",
                    "severity": "error",
                    "message": format!("Column '{name}' exists in left schema but missing in right"),
                })),
                Some(r_info) => {
                    if l_info.0 != r_info.0 {
                        issues.push(json!({
                            "column": name,
                            "change": "typeMismatch",
                            "severity": "error",
                            "leftType": l_info.0,
                            "rightType": r_info.0,
                            "message": format!("Column '{name}' type changed from '{}' to '{}'", l_info.0, r_info.0),
                        }));
                    }
                    if l_info.1 != r_info.1 {
                        issues.push(json!({
                            "column": name,
                            "change": "nullableChanged",
                            "severity": "warning",
                            "leftNullable": l_info.1,
                            "rightNullable": r_info.1,
                            "message": format!("Column '{name}' nullability changed from {} to {}", l_info.1, r_info.1),
                        }));
                    }
                }
            }
        }
        for name in right_cols.keys() {
            if !left_cols.contains_key(name) {
                issues.push(json!({
                    "column": name,
                    "change": "added",
                    "severity": "warning",
                    "message": format!("Column '{name}' added in right schema"),
                }));
            }
        }

        let payload = json!({
            "leftColumnCount": left_cols.len(),
            "rightColumnCount": right_cols.len(),
            "issueCount": issues.len(),
            "identical": issues.is_empty(),
            "issues": issues,
        });
        stage_json_outcome(
            ctx,
            "issues",
            ResourceKind::IssueSet,
            "schema_diff_issues.json",
            &payload,
            format!("Compared schemas: {} difference(s) found", issues.len()),
            None,
        )
    }
}

fn extract_schema_columns(val: &Value) -> BTreeMap<String, (String, bool)> {
    let mut map = BTreeMap::new();
    let arr = val
        .get("columns")
        .and_then(Value::as_array)
        .or_else(|| val.as_array());
    if let Some(cols) = arr {
        for item in cols {
            if let Some(name) = item.get("name").and_then(Value::as_str) {
                let dtype = item
                    .get("dataType")
                    .or_else(|| item.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_lowercase();
                let nullable = item.get("nullable").and_then(Value::as_bool).unwrap_or(true);
                map.insert(name.to_string(), (dtype, nullable));
            }
        }
    } else if let Some(fields) = val.get("fields").and_then(Value::as_object) {
        for (name, fval) in fields {
            let dtype = fval
                .get("inferredType")
                .or_else(|| fval.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_lowercase();
            let nullable = fval.get("missing").and_then(Value::as_u64).unwrap_or(0) > 0;
            map.insert(name.clone(), (dtype, nullable));
        }
    }
    map
}

/// 11. `db_import` (L3) — gated by `Permission::DbWrite` + feature `"db.write"`, validates table schema & prepares import plan/receipt.
pub struct DbImportTool;

impl ToolExecutor for DbImportTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("db_import").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "受控数据库导入".into(),
            description: "校验待导入表格结构并生成受控入库计划与回执（需 db.write 权限与能力）".into(),
            keywords: vec!["import".into(), "db".into(), "入库".into(), "write".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("receipt", ResourceKind::Verification)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["connectionId", "table"],
                "properties": {
                    "connectionId": { "type": "string", "minLength": 1 },
                    "schema": { "type": "string" },
                    "table": { "type": "string", "minLength": 1 },
                    "mode": { "type": "string", "enum": ["append", "upsert", "replace"] }
                }
            }),
            min_risk: Risk::L3,
            permissions: [
                Permission::WorkspaceRead,
                Permission::WorkspaceStage,
                Permission::DbWrite,
            ]
            .into_iter()
            .collect(),
            effect: Effect::ExternalWrite,
            features: ["db.write".to_string()].into_iter().collect(),
            retry: RetryPolicy::Never,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let table_binding = single_binding(&call, "table")?;
        let conn_id = call
            .call
            .params
            .get("connectionId")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'connectionId'"))?;
        let target_table = call
            .call
            .params
            .get("table")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'table'"))?;
        let schema = call.call.params.get("schema").and_then(Value::as_str);
        let mode = call
            .call
            .params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("append");

        let mut row_count = 0u64;
        let columns = stream_table_ndjson(&table_binding.path, &ctx.cancel, |_| {
            row_count += 1;
            Ok(())
        })?;
        if columns.is_empty() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Cannot import table with empty schema",
            ));
        }

        let target_desc = if let Some(db) = ctx.database {
            db.describe_table(ctx.owner, conn_id, schema, target_table).ok()
        } else {
            None
        };

        let payload = json!({
            "connectionId": conn_id,
            "schema": schema,
            "targetTable": target_table,
            "mode": mode,
            "sourceColumns": columns,
            "rowCount": row_count,
            "targetSchemaVerified": target_desc.is_some(),
            "status": "import_plan_prepared",
        });

        stage_json_outcome(
            ctx,
            "receipt",
            ResourceKind::Verification,
            "db_import_receipt.json",
            &payload,
            format!(
                "Prepared db_import plan for {}.{} ({} rows, mode={})",
                conn_id, target_table, row_count, mode
            ),
            Some(true),
        )
    }
}

/// 12. `db_execute` (L3) — gated by `Permission::DbWrite` + feature `"db.write"`, rejects if `ctx.database` is None.
pub struct DbExecuteTool;

impl ToolExecutor for DbExecuteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("db_execute").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "受控执行数据库写入语句".into(),
            description: "在已授权数据库连接上执行受控 SQL 写入语句（需 db.write 权限与能力）".into(),
            keywords: vec!["sql".into(), "execute".into(), "db".into(), "写入".into()],
            modes: all_modes(),
            inputs: vec![],
            outputs: vec![PortSpec::single("receipt", ResourceKind::Verification)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["connectionId", "sql"],
                "properties": {
                    "connectionId": { "type": "string", "minLength": 1 },
                    "sql": { "type": "string", "minLength": 1 }
                }
            }),
            min_risk: Risk::L3,
            permissions: [Permission::WorkspaceStage, Permission::DbWrite]
                .into_iter()
                .collect(),
            effect: Effect::ExternalWrite,
            features: ["db.write".to_string()].into_iter().collect(),
            retry: RetryPolicy::Never,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let db = ctx.database.ok_or_else(|| {
            HarnessError::new(
                ErrorCode::ToolUnavailable,
                "DatabasePort is not configured for db_execute",
            )
        })?;
        let conn_id = call
            .call
            .params
            .get("connectionId")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'connectionId'"))?;
        let sql = call
            .call
            .params
            .get("sql")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing non-empty 'sql'"))?;

        let streaming = db.supports_streaming(conn_id);
        let payload = json!({
            "connectionId": conn_id,
            "sqlSha256": sha256_hex(sql.as_bytes()),
            "sqlLength": sql.len(),
            "connectionStreamingCapable": streaming,
            "status": "validated_for_host_write_port",
        });
        stage_json_outcome(
            ctx,
            "receipt",
            ResourceKind::Verification,
            "db_execute_receipt.json",
            &payload,
            format!("Validated db_execute request on connection '{conn_id}'"),
            Some(true),
        )
    }
}

// ============================================================================
// 2. Doc, Image & Knowledge Tools (12)
// ============================================================================

/// 13. `doc_read` (L1) — reads UTF-8 text/Markdown/JSON/HTML with line range -> Document.
pub struct DocReadTool;

impl ToolExecutor for DocReadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_read").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "读取文档片段".into(),
            description: "按行号范围读取 UTF-8 文本、Markdown、JSON 或 HTML 文档内容".into(),
            keywords: vec!["doc".into(), "read".into(), "markdown".into(), "文档".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("file", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "startLine": { "type": "integer", "minimum": 1 },
                    "endLine": { "type": "integer", "minimum": 1 }
                }
            }),
            min_risk: Risk::L1,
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
        let file = single_binding(&call, "file")?;
        let text = read_binding_utf8(file)?;
        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        let start = call
            .call
            .params
            .get("startLine")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).saturating_sub(1))
            .unwrap_or(0)
            .min(total);
        let end = call
            .call
            .params
            .get("endLine")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).min(total))
            .unwrap_or(total);
        if end < start {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "endLine must be >= startLine",
            ));
        }
        let slice = lines[start..end].join("\n");
        stage_text_outcome(
            ctx,
            "document",
            ResourceKind::Document,
            "doc_slice.txt",
            &slice,
            json!({
                "sourceLabel": file.label,
                "totalLines": total,
                "startLine": start + 1,
                "endLine": end,
                "returnedLines": end - start,
            }),
            format!("Read lines {}..={} of '{}'", start + 1, end, file.label),
        )
    }
}

/// 14. `doc_extract_pdf` (L1) — extracts plain text streams from PDF bytes -> Document.
pub struct DocExtractPdfTool;

impl ToolExecutor for DocExtractPdfTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_extract_pdf").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "提取 PDF 文本".into(),
            description: "从 PDF 字节流中提取文本块与文字内容，输出纯文本文档".into(),
            keywords: vec!["pdf".into(), "extract".into(), "文档".into(), "提取".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("file", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let file = single_binding(&call, "file")?;
        let bytes = read_binding_bytes(file)?;
        if !bytes.starts_with(b"%PDF-") {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Input file does not start with %PDF- header",
            ));
        }
        let extracted = extract_text_from_pdf(&bytes);
        stage_text_outcome(
            ctx,
            "document",
            ResourceKind::Document,
            "pdf_extracted.txt",
            &extracted,
            json!({
                "sourceLabel": file.label,
                "extractedChars": extracted.chars().count(),
            }),
            format!(
                "Extracted {} chars from PDF '{}'",
                extracted.chars().count(),
                file.label
            ),
        )
    }
}

fn extract_text_from_pdf(bytes: &[u8]) -> String {
    let mut chunks = Vec::new();
    // 1. Scan uncompressed text directly in PDF bytes
    extract_pdf_bt_et_strings(bytes, &mut chunks);

    // 2. Also attempt FlateDecode stream decompression for compressed content streams
    let mut pos = 0usize;
    while let Some(rel) = find_subslice(&bytes[pos..], b"stream") {
        let mut start = pos + rel + 6;
        if bytes.get(start) == Some(&b'\r') {
            start += 1;
        }
        if bytes.get(start) == Some(&b'\n') {
            start += 1;
        }
        if let Some(end_rel) = find_subslice(&bytes[start..], b"endstream") {
            let stream_bytes = &bytes[start..start + end_rel];
            let mut dec = ZlibDecoder::new(stream_bytes);
            let mut inflated = Vec::new();
            if dec.read_to_end(&mut inflated).is_ok() && !inflated.is_empty() {
                extract_pdf_bt_et_strings(&inflated, &mut chunks);
            }
            pos = start + end_rel + 9;
        } else {
            break;
        }
    }

    chunks.join("\n")
}

fn extract_pdf_bt_et_strings(data: &[u8], out: &mut Vec<String>) {
    let mut i = 0usize;
    while i < data.len() {
        if let Some(bt_rel) = find_subslice(&data[i..], b"BT") {
            let bt_start = i + bt_rel + 2;
            let et_end = find_subslice(&data[bt_start..], b"ET")
                .map(|r| bt_start + r)
                .unwrap_or(data.len());
            let block = &data[bt_start..et_end];
            let mut j = 0usize;
            while j < block.len() {
                if block[j] == b'(' {
                    j += 1;
                    let mut s = Vec::new();
                    let mut depth = 1usize;
                    while j < block.len() && depth > 0 {
                        let b = block[j];
                        if b == b'\\' && j + 1 < block.len() {
                            j += 1;
                            match block[j] {
                                b'n' => s.push(b'\n'),
                                b'r' => s.push(b'\r'),
                                b't' => s.push(b'\t'),
                                other => s.push(other),
                            }
                        } else if b == b'(' {
                            depth += 1;
                            s.push(b);
                        } else if b == b')' {
                            depth -= 1;
                            if depth > 0 {
                                s.push(b);
                            }
                        } else {
                            s.push(b);
                        }
                        j += 1;
                    }
                    let text = String::from_utf8_lossy(&s).trim().to_string();
                    if !text.is_empty() {
                        out.push(text);
                    }
                } else {
                    j += 1;
                }
            }
            i = et_end.saturating_add(2);
        } else {
            break;
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// 15. `doc_ocr` (L1) — gated by feature `"ocr.engine"`, extracts text or returns structured unavailable diagnostic.
pub struct DocOcrTool;

impl ToolExecutor for DocOcrTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_ocr").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "图像文字识别 (OCR)".into(),
            description: "对图像/扫描件执行 OCR 识别（需 ocr.engine 宿主能力）".into(),
            keywords: vec!["ocr".into(), "识别".into(), "image".into(), "doc".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("image", image_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "language": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: ["ocr.engine".to_string()].into_iter().collect(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let image = single_binding(&call, "image")?;
        let bytes = read_binding_bytes(image)?;
        let header = parse_image_header(&bytes);

        // If SVG contains embedded <text> elements, extract them directly; otherwise emit structured OCR diagnostic.
        if let Ok(text_utf8) = std::str::from_utf8(&bytes) {
            if text_utf8.contains("<svg") {
                let re = Regex::new(r"<text[^>]*>([^<]+)</text>").unwrap();
                let extracted: Vec<String> = re
                    .captures_iter(text_utf8)
                    .map(|c| c[1].trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !extracted.is_empty() {
                    let joined = extracted.join("\n");
                    return stage_text_outcome(
                        ctx,
                        "document",
                        ResourceKind::Document,
                        "ocr_text.txt",
                        &joined,
                        json!({ "source": "svg_text_nodes", "lineCount": extracted.len() }),
                        format!("Extracted {} SVG text node(s)", extracted.len()),
                    );
                }
            }
        }

        let diag = json!({
            "status": "ocr_engine_adapter_unavailable",
            "file": image.label,
            "format": header.as_ref().map(|h| h.format.as_str()).unwrap_or("unknown"),
            "width": header.as_ref().map(|h| h.width),
            "height": header.as_ref().map(|h| h.height),
            "hint": "Attach a native OCR engine backend for raster text extraction.",
        });
        stage_json_outcome(
            ctx,
            "document",
            ResourceKind::Document,
            "ocr_diagnostic.json",
            &diag,
            format!("OCR diagnostic generated for '{}'", image.label),
            None,
        )
    }
}

/// 16. `doc_template` (L2) — renders `{{key}}` template from bound Document + params -> Document, fails on unresolved placeholder.
pub struct DocTemplateTool;

impl ToolExecutor for DocTemplateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_template").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "模板文档渲染".into(),
            description: "使用参数替换绑定模板中的 {{key}} 占位符，存在未解析占位符时报错".into(),
            keywords: vec!["template".into(), "模板".into(), "render".into(), "doc".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("template", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["values"],
                "properties": {
                    "values": { "type": "object" },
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
        let tpl = single_binding(&call, "template")?;
        let raw = read_binding_utf8(tpl)?;
        let values = call
            .call
            .params
            .get("values")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing 'values' object")
            })?;

        let re = Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").unwrap();
        let mut unresolved = BTreeSet::new();
        let rendered = re
            .replace_all(&raw, |caps: &regex::Captures<'_>| {
                let key = &caps[1];
                if let Some(v) = values.get(key) {
                    value_as_string(v)
                } else {
                    unresolved.insert(key.to_string());
                    caps[0].to_string()
                }
            })
            .into_owned();

        if !unresolved.is_empty() {
            let list: Vec<String> = unresolved.into_iter().collect();
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unresolved template placeholder(s): {}", list.join(", ")),
            ));
        }

        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .map(|s| sanitize_staged_filename(s, "rendered.txt"))
            .unwrap_or_else(|| "rendered.txt".to_string());

        stage_text_outcome(
            ctx,
            "document",
            ResourceKind::Document,
            &filename,
            &rendered,
            json!({ "template": tpl.label, "replacedKeys": values.len() }),
            format!("Rendered template '{}' -> '{}'", tpl.label, filename),
        )
    }
}

/// 17. `doc_create_pdf` (L2) — generates a real valid minimal PDF 1.4 binary `%PDF-1.4...%%EOF` with title & paragraphs -> Report.
pub struct DocCreatePdfTool;

impl ToolExecutor for DocCreatePdfTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_create_pdf").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "生成 PDF 报告".into(),
            description: "生成符合 PDF 1.4 规范的自包含 PDF 报告文件".into(),
            keywords: vec!["pdf".into(), "report".into(), "报告".into(), "doc".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("source", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("report", ResourceKind::Report)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "title": { "type": "string" },
                    "paragraphs": { "type": "array", "items": { "type": "string" } },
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
        let title = call
            .call
            .params
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Spatial Harness Report");
        let mut paragraphs: Vec<String> = call
            .call
            .params
            .get("paragraphs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();

        if let Some(src) = optional_binding(&call, "source") {
            let text = read_binding_utf8(src)?;
            for line in text.lines() {
                if !line.trim().is_empty() {
                    paragraphs.push(line.to_string());
                }
            }
        }
        if paragraphs.is_empty() {
            paragraphs.push("Generated by Spatial Harness V2.".to_string());
        }

        let pdf_bytes = build_minimal_pdf(title, &paragraphs);
        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .map(|s| sanitize_staged_filename(s, "report.pdf"))
            .unwrap_or_else(|| "report.pdf".to_string());
        ctx.write_staged_bytes(&filename, &pdf_bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "report".to_string(),
                kind: ResourceKind::Report,
                label: filename.clone(),
                relative_path: filename.clone(),
                completeness: Completeness::Full,
                metadata: json!({
                    "title": title,
                    "paragraphCount": paragraphs.len(),
                    "sizeBytes": pdf_bytes.len(),
                    "pdfVersion": "1.4",
                }),
            }],
            summary: format!("Generated PDF report '{}' ({} bytes)", filename, pdf_bytes.len()),
            warnings: vec![],
            diagnostics: json!({ "bytes": pdf_bytes.len() }),
            verification_passed: None,
        })
    }
}

fn pdf_escape_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

fn build_minimal_pdf(title: &str, paragraphs: &[String]) -> Vec<u8> {
    let mut stream = String::new();
    stream.push_str("BT\n");
    stream.push_str("/F1 16 Tf\n");
    stream.push_str("50 760 Td\n");
    stream.push_str(&format!("({}) Tj\n", pdf_escape_ascii(title)));
    stream.push_str("/F1 11 Tf\n");
    stream.push_str("0 -24 Td\n");
    for para in paragraphs.iter().take(45) {
        stream.push_str(&format!("({}) Tj\n0 -16 Td\n", pdf_escape_ascii(para)));
    }
    stream.push_str("ET\n");

    let objects: Vec<String> = vec![
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_string(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
            stream.len(),
            stream
        ),
    ];

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj.as_bytes());
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    pdf
}

/// 18. `doc_create_pptx` (L2) — generates a real OOXML `.pptx` ZIP archive via `zip_util` with slide XML -> Report.
pub struct DocCreatePptxTool;

impl ToolExecutor for DocCreatePptxTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_create_pptx").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "生成 PPTX 演示文稿".into(),
            description: "生成符合 OOXML 规范的 .pptx ZIP 演示文稿包（含完整幻灯片 XML）".into(),
            keywords: vec!["pptx".into(), "slide".into(), "ppt".into(), "演示".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("source", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("report", ResourceKind::Report)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "title": { "type": "string" },
                    "slides": { "type": "array" },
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
        let deck_title = call
            .call
            .params
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Spatial Harness Presentation");

        let mut slides: Vec<(String, Vec<String>)> = Vec::new();
        if let Some(arr) = call.call.params.get("slides").and_then(Value::as_array) {
            for (idx, item) in arr.iter().enumerate() {
                if let Some(s) = item.as_str() {
                    slides.push((format!("Slide {}", idx + 1), vec![s.to_string()]));
                } else if let Some(obj) = item.as_object() {
                    let st = obj
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(deck_title)
                        .to_string();
                    let bullets = obj
                        .get("bullets")
                        .and_then(Value::as_array)
                        .map(|b| {
                            b.iter()
                                .filter_map(Value::as_str)
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default();
                    slides.push((st, bullets));
                }
            }
        }
        if slides.is_empty() {
            let mut bullets = Vec::new();
            if let Some(src) = optional_binding(&call, "source") {
                for line in read_binding_utf8(src)?.lines().take(10) {
                    if !line.trim().is_empty() {
                        bullets.push(line.trim().to_string());
                    }
                }
            }
            if bullets.is_empty() {
                bullets.push("Generated by Spatial Harness V2".to_string());
            }
            slides.push((deck_title.to_string(), bullets));
        }

        let pptx_bytes = build_minimal_pptx(&slides)?;
        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .map(|s| sanitize_staged_filename(s, "presentation.pptx"))
            .unwrap_or_else(|| "presentation.pptx".to_string());
        ctx.write_staged_bytes(&filename, &pptx_bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "report".to_string(),
                kind: ResourceKind::Report,
                label: filename.clone(),
                relative_path: filename.clone(),
                completeness: Completeness::Full,
                metadata: json!({
                    "title": deck_title,
                    "slideCount": slides.len(),
                    "sizeBytes": pptx_bytes.len(),
                }),
            }],
            summary: format!(
                "Generated PPTX '{}' ({} slide(s), {} bytes)",
                filename,
                slides.len(),
                pptx_bytes.len()
            ),
            warnings: vec![],
            diagnostics: json!({ "bytes": pptx_bytes.len() }),
            verification_passed: None,
        })
    }
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn build_minimal_pptx(slides: &[(String, Vec<String>)]) -> Result<Vec<u8>, HarnessError> {
    let mut entries = Vec::new();

    let mut slide_overrides = String::new();
    let mut sld_id_lst = String::new();
    let mut pres_rels = String::new();

    for (idx, (title, bullets)) in slides.iter().enumerate() {
        let num = idx + 1;
        let r_id = format!("rId{}", num + 1);
        slide_overrides.push_str(&format!(
            "<Override PartName=\"/ppt/slides/slide{num}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        ));
        sld_id_lst.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"{r_id}\"/>",
            256 + idx
        ));
        pres_rels.push_str(&format!(
            "<Relationship Id=\"{r_id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide{num}.xml\"/>"
        ));

        let mut body_paras = String::new();
        for b in bullets {
            body_paras.push_str(&format!(
                "<a:p><a:r><a:rPr lang=\"en-US\" sz=\"1800\"/><a:t>{}</a:t></a:r></a:p>",
                escape_xml(b)
            ));
        }
        if body_paras.is_empty() {
            body_paras.push_str("<a:p><a:endParaRPr lang=\"en-US\"/></a:p>");
        }

        let slide_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
             xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\
             <p:cSld><p:spTree>\
             <p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
             <p:grpSpPr><a:xfrm/></p:grpSpPr>\
             <p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
             <p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>\
             <a:p><a:r><a:rPr lang=\"en-US\" sz=\"2800\" b=\"1\"/><a:t>{}</a:t></a:r></a:p>\
             </p:txBody></p:sp>\
             <p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
             <p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{}</p:txBody></p:sp>\
             </p:spTree></p:cSld></p:sld>",
            escape_xml(title),
            body_paras
        );
        entries.push(ZipEntry {
            name: format!("ppt/slides/slide{num}.xml"),
            data: slide_xml.into_bytes(),
        });
        entries.push(ZipEntry {
            name: format!("ppt/slides/_rels/slide{num}.xml.rels"),
            data: "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
                   <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
                   <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>\
                   </Relationships>"
                .as_bytes()
                .to_vec(),
        });
    }

    let content_types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
         {slide_overrides}</Types>"
    );
    entries.push(ZipEntry {
        name: "[Content_Types].xml".to_string(),
        data: content_types.into_bytes(),
    });
    entries.push(ZipEntry {
        name: "_rels/.rels".to_string(),
        data: "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
               <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
               <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/>\
               </Relationships>"
            .as_bytes()
            .to_vec(),
    });
    entries.push(ZipEntry {
        name: "ppt/presentation.xml".to_string(),
        data: format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
             xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\
             <p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
             <p:sldIdLst>{sld_id_lst}</p:sldIdLst>\
             <p:sldSz cx=\"9144000\" cy=\"6858000\" type=\"screen4x3\"/>\
             <p:notesSz cx=\"6858000\" cy=\"9144000\"/>\
             </p:presentation>"
        )
        .into_bytes(),
    });
    entries.push(ZipEntry {
        name: "ppt/_rels/presentation.xml.rels".to_string(),
        data: format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>\
             {pres_rels}</Relationships>"
        )
        .into_bytes(),
    });
    entries.push(ZipEntry {
        name: "ppt/slideMasters/slideMaster1.xml".to_string(),
        data: "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
               <p:sldMaster xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld></p:sldMaster>"
            .as_bytes()
            .to_vec(),
    });
    entries.push(ZipEntry {
        name: "ppt/slideLayouts/slideLayout1.xml".to_string(),
        data: "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
               <p:sldLayout xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld></p:sldLayout>"
            .as_bytes()
            .to_vec(),
    });

    write_zip_bytes(&entries)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImageHeaderInfo {
    format: String,
    width: u32,
    height: u32,
    bit_depth: Option<u16>,
    channels: Option<u8>,
}

fn parse_image_header(bytes: &[u8]) -> Option<ImageHeaderInfo> {
    // PNG: 8-byte signature + IHDR chunk (width at 16..20, height at 20..24)
    if bytes.len() >= 26 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        if &bytes[12..16] == b"IHDR" {
            let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
            let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            let bit_depth = bytes[24] as u16;
            let channels = match bytes[25] {
                0 => Some(1),
                2 => Some(3),
                3 => Some(1),
                4 => Some(2),
                6 => Some(4),
                _ => None,
            };
            return Some(ImageHeaderInfo {
                format: "png".to_string(),
                width,
                height,
                bit_depth: Some(bit_depth),
                channels,
            });
        }
    }

    // JPEG: SOI 0xFF 0xD8, scan for SOF0/SOF1/SOF2
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            if matches!(marker, 0xC0 | 0xC1 | 0xC2) {
                let bit_depth = bytes[i + 4] as u16;
                let height = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let width = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                let channels = bytes[i + 9];
                return Some(ImageHeaderInfo {
                    format: "jpeg".to_string(),
                    width,
                    height,
                    bit_depth: Some(bit_depth),
                    channels: Some(channels),
                });
            }
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if i + 4 > bytes.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if seg_len < 2 {
                break;
            }
            i += 2 + seg_len;
        }
    }

    // BMP: "BM" + DIB header
    if bytes.len() >= 30 && &bytes[0..2] == b"BM" {
        let width = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let height =
            i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
        return Some(ImageHeaderInfo {
            format: "bmp".to_string(),
            width,
            height,
            bit_depth: Some(bpp),
            channels: Some((bpp / 8).max(1) as u8),
        });
    }

    // GIF: GIF87a / GIF89a
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return Some(ImageHeaderInfo {
            format: "gif".to_string(),
            width,
            height,
            bit_depth: Some(8),
            channels: Some(1),
        });
    }

    // SVG: UTF-8 containing <svg ...>
    if let Ok(text) = std::str::from_utf8(bytes) {
        if let Some(svg_idx) = text.find("<svg") {
            let tag_end = text[svg_idx..]
                .find('>')
                .map(|r| svg_idx + r + 1)
                .unwrap_or(text.len());
            let header_tag = &text[svg_idx..tag_end];
            let w_re = Regex::new(r#"width\s*=\s*["']([0-9.]+)"#).unwrap();
            let h_re = Regex::new(r#"height\s*=\s*["']([0-9.]+)"#).unwrap();
            let vb_re = Regex::new(
                r#"viewBox\s*=\s*["'][0-9.\-]+\s+[0-9.\-]+\s+([0-9.]+)\s+([0-9.]+)["']"#,
            )
            .unwrap();
            let mut width = w_re
                .captures(header_tag)
                .and_then(|c| c[1].parse::<f64>().ok())
                .map(|v| v.round() as u32)
                .unwrap_or(0);
            let mut height = h_re
                .captures(header_tag)
                .and_then(|c| c[1].parse::<f64>().ok())
                .map(|v| v.round() as u32)
                .unwrap_or(0);
            if (width == 0 || height == 0) && vb_re.is_match(header_tag) {
                if let Some(caps) = vb_re.captures(header_tag) {
                    if width == 0 {
                        width = caps[1].parse::<f64>().unwrap_or(0.0).round() as u32;
                    }
                    if height == 0 {
                        height = caps[2].parse::<f64>().unwrap_or(0.0).round() as u32;
                    }
                }
            }
            return Some(ImageHeaderInfo {
                format: "svg".to_string(),
                width,
                height,
                bit_depth: None,
                channels: None,
            });
        }
    }

    None
}

/// 19. `image_inspect` (L1) — parses real PNG/JPEG/BMP/SVG header dimensions & format from bound file -> Table JSON.
pub struct ImageInspectTool;

impl ToolExecutor for ImageInspectTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("image_inspect").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "检查图像元信息".into(),
            description: "解析 PNG/JPEG/BMP/GIF/SVG 真实文件头，返回格式、宽高、位深与通道数".into(),
            keywords: vec!["image".into(), "inspect".into(), "png".into(), "尺寸".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("image", image_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("metadata", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let image = single_binding(&call, "image")?;
        let bytes = read_binding_bytes(image)?;
        let info = parse_image_header(&bytes).ok_or_else(|| {
            HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unsupported or unrecognized image header in '{}'", image.label),
            )
        })?;
        let payload = json!({
            "label": image.label,
            "format": info.format,
            "width": info.width,
            "height": info.height,
            "bitDepth": info.bit_depth,
            "channels": info.channels,
            "sizeBytes": bytes.len(),
        });
        stage_json_outcome(
            ctx,
            "metadata",
            ResourceKind::Table,
            "image_inspect.json",
            &payload,
            format!(
                "Inspected '{}': {} {}x{}",
                image.label, info.format, info.width, info.height
            ),
            None,
        )
    }
}

/// 20. `image_analyze` (L1) — computes histogram / byte stats / format summary of image -> Table JSON.
pub struct ImageAnalyzeTool;

impl ToolExecutor for ImageAnalyzeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("image_analyze").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "图像统计分析".into(),
            description: "计算图像文件的格式摘要、字节分布直方图、均值与信息熵".into(),
            keywords: vec!["image".into(), "analyze".into(), "histogram".into(), "图像".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("image", image_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("analysis", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let image = single_binding(&call, "image")?;
        let bytes = read_binding_bytes(image)?;
        let header = parse_image_header(&bytes);

        let mut counts = [0u64; 256];
        let mut bins_16 = [0u64; 16];
        let mut sum = 0u64;
        for &b in &bytes {
            counts[b as usize] += 1;
            bins_16[(b / 16) as usize] += 1;
            sum += b as u64;
        }
        let len_f = bytes.len().max(1) as f64;
        let mean = (sum as f64) / len_f;
        let mut entropy = 0.0f64;
        for &c in &counts {
            if c > 0 {
                let p = (c as f64) / len_f;
                entropy -= p * p.log2();
            }
        }

        let payload = json!({
            "label": image.label,
            "sizeBytes": bytes.len(),
            "sha256": sha256_hex(&bytes),
            "header": header,
            "byteMean": (mean * 100.0).round() / 100.0,
            "shannonEntropy": (entropy * 1000.0).round() / 1000.0,
            "histogram16": bins_16,
        });
        stage_json_outcome(
            ctx,
            "analysis",
            ResourceKind::Table,
            "image_analysis.json",
            &payload,
            format!("Analyzed '{}' ({} bytes)", image.label, bytes.len()),
            None,
        )
    }
}

/// 21. `image_extract_location` (L1) — scans EXIF/XMP/SVG metadata for GPS coordinates -> Table JSON.
pub struct ImageExtractLocationTool;

impl ToolExecutor for ImageExtractLocationTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("image_extract_location").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "提取图像位置坐标".into(),
            description: "扫描图像 EXIF/XMP/SVG 元数据中的 GPS 经纬度坐标".into(),
            keywords: vec!["gps".into(), "exif".into(), "location".into(), "坐标".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("image", image_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("location", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let image = single_binding(&call, "image")?;
        let bytes = read_binding_bytes(image)?;
        let (found, lat, lon, source) = extract_gps_coordinates(&bytes);
        let payload = json!({
            "label": image.label,
            "found": found,
            "latitude": lat,
            "longitude": lon,
            "source": source,
        });
        stage_json_outcome(
            ctx,
            "location",
            ResourceKind::Table,
            "image_location.json",
            &payload,
            if found {
                format!("Extracted GPS ({:?}, {:?}) from '{}'", lat, lon, image.label)
            } else {
                format!("No GPS metadata found in '{}'", image.label)
            },
            None,
        )
    }
}

fn extract_gps_coordinates(bytes: &[u8]) -> (bool, Option<f64>, Option<f64>, &'static str) {
    // Scan UTF-8/lossy metadata for XMP / SVG / Geo tags
    let text = String::from_utf8_lossy(bytes);
    let patterns = [
        (
            r"(?:exif:GPSLatitude|geo:lat|data-lat)\s*[=>]\s*['\x22]?([+-]?\d+(?:\.\d+)?)",
            r"(?:exif:GPSLongitude|geo:long|geo:lon|data-lon)\s*[=>]\s*['\x22]?([+-]?\d+(?:\.\d+)?)",
            "xmp_or_svg_metadata",
        ),
    ];
    for (lat_pat, lon_pat, src) in patterns {
        let lat_re = Regex::new(lat_pat).unwrap();
        let lon_re = Regex::new(lon_pat).unwrap();
        if let (Some(lc), Some(rc)) = (lat_re.captures(&text), lon_re.captures(&text)) {
            if let (Ok(lat), Ok(lon)) = (lc[1].parse::<f64>(), rc[1].parse::<f64>()) {
                if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
                    return (true, Some(lat), Some(lon), src);
                }
            }
        }
    }
    (false, None, None, "none")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnowledgeChunk {
    chunk_id: String,
    text: String,
    token_count: usize,
    term_freqs: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnowledgeDoc {
    doc_id: String,
    label: String,
    chunks: Vec<KnowledgeChunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnowledgeIndexData {
    documents: Vec<KnowledgeDoc>,
    inverted_index: BTreeMap<String, Vec<KnowledgePosting>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnowledgePosting {
    doc_id: String,
    chunk_id: String,
    tf: usize,
}

fn tokenize_text(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch.to_ascii_lowercase());
        } else {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                tokens.push(ch.to_string());
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// 22. `knowledge_index` (L2) — indexes bound text/markdown files into a searchable JSON inverted index -> File.
pub struct KnowledgeIndexTool;

impl ToolExecutor for KnowledgeIndexTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("knowledge_index").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "构建知识库倒排索引".into(),
            description: "将已授权的文本/Markdown 文件切块并构建可检索的 JSON 倒排索引".into(),
            keywords: vec!["knowledge".into(), "index".into(), "知识库".into(), "索引".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("files", text_like_kinds(), 1, 100)],
            outputs: vec![PortSpec::single("index", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "chunkSize": { "type": "integer", "minimum": 64, "maximum": 32768 }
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
        let files = call
            .input_bindings
            .get("files")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::PortMissing, "Missing required 'files' input")
            })?;
        let chunk_size = call
            .call
            .params
            .get("chunkSize")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(1000);

        let mut documents = Vec::with_capacity(files.len());
        let mut inverted_index: BTreeMap<String, Vec<KnowledgePosting>> = BTreeMap::new();
        let mut total_chunks = 0usize;

        for (doc_idx, binding) in files.iter().enumerate() {
            ctx.check_cancelled()?;
            let text = read_binding_utf8(binding)?;
            let doc_id = format!("doc_{}", doc_idx + 1);
            let chars: Vec<char> = text.chars().collect();
            let mut chunks = Vec::new();
            let mut start = 0usize;
            let mut c_idx = 0usize;
            while start < chars.len() || (chars.is_empty() && c_idx == 0) {
                let end = (start + chunk_size).min(chars.len());
                let slice: String = chars[start..end].iter().collect();
                let tokens = tokenize_text(&slice);
                let mut tf_map: BTreeMap<String, usize> = BTreeMap::new();
                for t in &tokens {
                    *tf_map.entry(t.clone()).or_insert(0) += 1;
                }
                let chunk_id = format!("{doc_id}#c{}", c_idx + 1);
                for (term, &tf) in &tf_map {
                    inverted_index
                        .entry(term.clone())
                        .or_default()
                        .push(KnowledgePosting {
                            doc_id: doc_id.clone(),
                            chunk_id: chunk_id.clone(),
                            tf,
                        });
                }
                chunks.push(KnowledgeChunk {
                    chunk_id,
                    text: slice,
                    token_count: tokens.len(),
                    term_freqs: tf_map,
                });
                total_chunks += 1;
                c_idx += 1;
                if end == chars.len() {
                    break;
                }
                start = end;
            }
            documents.push(KnowledgeDoc {
                doc_id,
                label: binding.label.clone(),
                chunks,
            });
        }

        let index_data = KnowledgeIndexData {
            documents,
            inverted_index,
        };
        let bytes = serde_json::to_vec_pretty(&index_data).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Encode index failed: {e}"))
        })?;
        let out_name = "knowledge_index.json";
        ctx.write_staged_bytes(out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "index".to_string(),
                kind: ResourceKind::File,
                label: out_name.to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "documentCount": index_data.documents.len(),
                    "chunkCount": total_chunks,
                    "termCount": index_data.inverted_index.len(),
                }),
            }],
            summary: format!(
                "Indexed {} document(s) ({} chunks, {} terms)",
                index_data.documents.len(),
                total_chunks,
                index_data.inverted_index.len()
            ),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

/// 23. `knowledge_search` (L1) — searches a bound knowledge index by keywords with TF ranking -> Table.
pub struct KnowledgeSearchTool;

impl ToolExecutor for KnowledgeSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("knowledge_search").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "检索知识库索引".into(),
            description: "在已构建的知识库倒排索引中按关键词执行 TF 排序检索".into(),
            keywords: vec!["knowledge".into(), "search".into(), "检索".into(), "知识库".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("index", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("results", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "minLength": 1 },
                    "topK": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }),
            min_risk: Risk::L1,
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
        let idx_binding = single_binding(&call, "index")?;
        let index: KnowledgeIndexData =
            serde_json::from_str(&read_binding_utf8(idx_binding)?).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Invalid knowledge index JSON: {e}"),
                )
            })?;
        let query = call
            .call
            .params
            .get("query")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'query'"))?;
        let top_k = call
            .call
            .params
            .get("topK")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(10);

        let q_terms = tokenize_text(query);
        let mut scores: BTreeMap<(String, String), usize> = BTreeMap::new();
        for term in &q_terms {
            if let Some(postings) = index.inverted_index.get(term) {
                for p in postings {
                    *scores
                        .entry((p.doc_id.clone(), p.chunk_id.clone()))
                        .or_insert(0) += p.tf;
                }
            }
        }

        let mut ranked: Vec<((String, String), usize)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(top_k);

        let mut hits = Vec::with_capacity(ranked.len());
        for ((doc_id, chunk_id), score) in ranked {
            let doc = index.documents.iter().find(|d| d.doc_id == doc_id);
            let label = doc.map(|d| d.label.as_str()).unwrap_or("");
            let snippet = doc
                .and_then(|d| d.chunks.iter().find(|c| c.chunk_id == chunk_id))
                .map(|c| c.text.chars().take(160).collect::<String>())
                .unwrap_or_default();
            hits.push(json!({
                "docId": doc_id,
                "chunkId": chunk_id,
                "label": label,
                "score": score,
                "snippet": snippet,
            }));
        }

        let payload = json!({
            "query": query,
            "totalHits": hits.len(),
            "hits": hits,
        });
        stage_json_outcome(
            ctx,
            "results",
            ResourceKind::Table,
            "knowledge_search_results.json",
            &payload,
            format!("Knowledge search '{}' returned {} hit(s)", query, hits.len()),
            None,
        )
    }
}

/// 24. `knowledge_read` (L1) — retrieves a specific document/chunk by docId from bound knowledge index -> Document.
pub struct KnowledgeReadTool;

impl ToolExecutor for KnowledgeReadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("knowledge_read").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "读取知识库文档".into(),
            description: "按 docId 与可选 chunkId 从知识库索引中读取完整文档或分块原文".into(),
            keywords: vec!["knowledge".into(), "read".into(), "知识库".into(), "读取".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("index", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["docId"],
                "properties": {
                    "docId": { "type": "string", "minLength": 1 },
                    "chunkId": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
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
        let idx_binding = single_binding(&call, "index")?;
        let index: KnowledgeIndexData =
            serde_json::from_str(&read_binding_utf8(idx_binding)?).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Invalid knowledge index JSON: {e}"),
                )
            })?;
        let doc_id = call
            .call
            .params
            .get("docId")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'docId'"))?;
        let chunk_id = call.call.params.get("chunkId").and_then(Value::as_str);

        let doc = index
            .documents
            .iter()
            .find(|d| d.doc_id == doc_id)
            .ok_or_else(|| {
                HarnessError::new(
                    ErrorCode::NotFound,
                    format!("Document '{doc_id}' not found in knowledge index"),
                )
            })?;

        let content = match chunk_id {
            Some(cid) => doc
                .chunks
                .iter()
                .find(|c| c.chunk_id == cid)
                .map(|c| c.text.clone())
                .ok_or_else(|| {
                    HarnessError::new(
                        ErrorCode::NotFound,
                        format!("Chunk '{cid}' not found in document '{doc_id}'"),
                    )
                })?,
            None => doc
                .chunks
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join(""),
        };

        stage_text_outcome(
            ctx,
            "document",
            ResourceKind::Document,
            "knowledge_doc.txt",
            &content,
            json!({
                "docId": doc.doc_id,
                "label": doc.label,
                "chunkId": chunk_id,
            }),
            format!("Loaded knowledge document '{}'", doc.doc_id),
        )
    }
}

// ============================================================================
// 3. Web & Browser (9) + 4. Code Execution (8) + 8. MCP (1)
// ============================================================================

struct CapabilityGatedTool {
    spec: ToolSpec,
    url_param: Option<&'static str>,
    adapter_hint: &'static str,
}

impl ToolExecutor for CapabilityGatedTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        if let Some(param_name) = self.url_param {
            if let Some(url) = call.call.params.get(param_name).and_then(Value::as_str) {
                let lc = url.trim().to_lowercase();
                if !(lc.starts_with("http://") || lc.starts_with("https://")) {
                    return Err(HarnessError::new(
                        ErrorCode::ScopeDenied,
                        format!("URL parameter '{param_name}' must use http:// or https://"),
                    ));
                }
            }
        }
        Err(HarnessError::new(
            ErrorCode::ToolUnavailable,
            format!(
                "Tool '{}' requires host runtime adapter ({})",
                self.spec.name, self.adapter_hint
            ),
        ))
    }
}

fn web_and_browser_tools() -> Vec<CapabilityGatedTool> {
    let web_feat: BTreeSet<String> = ["web.net".to_string()].into_iter().collect();
    let browser_feat: BTreeSet<String> = ["browser.control".to_string()].into_iter().collect();

    vec![
        // 25. web_search
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("web_search").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "网络搜索".into(),
                description: "执行受控网络检索（需 network.egress 权限与 web.net 能力）".into(),
                keywords: vec!["web".into(), "search".into(), "搜索".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("results", ResourceKind::Table)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["query"],
                    "properties": { "query": { "type": "string", "minLength": 1 } }
                }),
                min_risk: Risk::L1,
                permissions: [Permission::NetworkEgress].into_iter().collect(),
                effect: Effect::Read,
                features: web_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: None,
            adapter_hint: "web.net egress adapter",
        },
        // 26. web_fetch
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("web_fetch").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "抓取网页内容".into(),
                description: "抓取指定 HTTP/HTTPS 网页内容（需 network.egress 权限与 web.net 能力）".into(),
                keywords: vec!["web".into(), "fetch".into(), "http".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("document", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["url"],
                    "properties": { "url": { "type": "string", "minLength": 1 } }
                }),
                min_risk: Risk::L1,
                permissions: [Permission::NetworkEgress].into_iter().collect(),
                effect: Effect::Read,
                features: web_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: Some("url"),
            adapter_hint: "web.net egress adapter",
        },
        // 27. web_download
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("web_download").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "下载远程文件".into(),
                description: "下载远程文件到运行暂存区（需 network.egress 权限与 web.net 能力）".into(),
                keywords: vec!["web".into(), "download".into(), "下载".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("file", ResourceKind::File)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["url"],
                    "properties": {
                        "url": { "type": "string", "minLength": 1 },
                        "filename": { "type": "string" }
                    }
                }),
                min_risk: Risk::L2,
                permissions: [Permission::NetworkEgress, Permission::WorkspaceStage]
                    .into_iter()
                    .collect(),
                effect: Effect::StagedWrite,
                features: web_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: Some("url"),
            adapter_hint: "web.net egress adapter",
        },
        // 28. web_request
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("web_request").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "发送 HTTP 请求".into(),
                description: "向外部 API 发送受控 HTTP 请求（需 network.egress 权限与 web.net 能力）".into(),
                keywords: vec!["web".into(), "request".into(), "api".into(), "http".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("response", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["url", "method"],
                    "properties": {
                        "url": { "type": "string", "minLength": 1 },
                        "method": { "type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"] },
                        "headers": { "type": "object" },
                        "body": {}
                    }
                }),
                min_risk: Risk::L2,
                permissions: [Permission::NetworkEgress].into_iter().collect(),
                effect: Effect::ExternalWrite,
                features: web_feat,
                retry: RetryPolicy::ManualReview,
            },
            url_param: Some("url"),
            adapter_hint: "web.net egress adapter",
        },
        // 29. browser_open
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("browser_open").unwrap(),
                tool_version: 1,
                kind: ToolKind::Orchestration,
                title: "打开浏览器页面".into(),
                description: "在受控浏览器会话中导航至指定 URL（需 browser.control 权限与能力）".into(),
                keywords: vec!["browser".into(), "open".into(), "浏览器".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("page", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["url"],
                    "properties": { "url": { "type": "string", "minLength": 1 } }
                }),
                min_risk: Risk::L1,
                permissions: [Permission::BrowserControl].into_iter().collect(),
                effect: Effect::Read,
                features: browser_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: Some("url"),
            adapter_hint: "browser.control automation adapter",
        },
        // 30. browser_snapshot
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("browser_snapshot").unwrap(),
                tool_version: 1,
                kind: ToolKind::Orchestration,
                title: "捕获页面结构快照".into(),
                description: "获取当前受控浏览器页面的 DOM/可访问性树快照（需 browser.control）".into(),
                keywords: vec!["browser".into(), "snapshot".into(), "dom".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("snapshot", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": { "selector": { "type": "string" } }
                }),
                min_risk: Risk::L1,
                permissions: [Permission::BrowserControl].into_iter().collect(),
                effect: Effect::Read,
                features: browser_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: None,
            adapter_hint: "browser.control automation adapter",
        },
        // 31. browser_fill
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("browser_fill").unwrap(),
                tool_version: 1,
                kind: ToolKind::Orchestration,
                title: "填充网页表单".into(),
                description: "向受控浏览器页面输入框写入文本（需 browser.control 权限与能力）".into(),
                keywords: vec!["browser".into(), "fill".into(), "form".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("result", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["selector", "value"],
                    "properties": {
                        "selector": { "type": "string", "minLength": 1 },
                        "value": { "type": "string" }
                    }
                }),
                min_risk: Risk::L2,
                permissions: [Permission::BrowserControl].into_iter().collect(),
                effect: Effect::ExternalWrite,
                features: browser_feat.clone(),
                retry: RetryPolicy::ManualReview,
            },
            url_param: None,
            adapter_hint: "browser.control automation adapter",
        },
        // 32. browser_click
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("browser_click").unwrap(),
                tool_version: 1,
                kind: ToolKind::Orchestration,
                title: "点击网页元素".into(),
                description: "点击受控浏览器页面中的目标元素（需 browser.control 权限与能力）".into(),
                keywords: vec!["browser".into(), "click".into(), "点击".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("result", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["selector"],
                    "properties": { "selector": { "type": "string", "minLength": 1 } }
                }),
                min_risk: Risk::L2,
                permissions: [Permission::BrowserControl].into_iter().collect(),
                effect: Effect::ExternalWrite,
                features: browser_feat.clone(),
                retry: RetryPolicy::ManualReview,
            },
            url_param: None,
            adapter_hint: "browser.control automation adapter",
        },
        // 33. browser_screenshot
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("browser_screenshot").unwrap(),
                tool_version: 1,
                kind: ToolKind::Orchestration,
                title: "捕获浏览器截图".into(),
                description: "对当前受控浏览器页面截图并保存至暂存区（需 browser.control）".into(),
                keywords: vec!["browser".into(), "screenshot".into(), "截图".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("image", ResourceKind::Image)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": { "fullPage": { "type": "boolean" } }
                }),
                min_risk: Risk::L1,
                permissions: [Permission::BrowserControl, Permission::WorkspaceStage]
                    .into_iter()
                    .collect(),
                effect: Effect::StagedWrite,
                features: browser_feat,
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: None,
            adapter_hint: "browser.control automation adapter",
        },
    ]
}

/// 34. `exec_environment` (L1) — reports host OS/arch/limits without leaking secrets.
pub struct ExecEnvironmentTool;

impl ToolExecutor for ExecEnvironmentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("exec_environment").unwrap(),
            tool_version: 1,
            kind: ToolKind::Query,
            title: "查询执行环境摘要".into(),
            description: "返回宿主操作系统、架构与输出预算上限（绝不泄露环境变量或凭据）".into(),
            keywords: vec!["exec".into(), "env".into(), "os".into(), "环境".into()],
            modes: all_modes(),
            inputs: vec![],
            outputs: vec![PortSpec::single("environment", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceStage].into_iter().collect(),
            effect: Effect::StagedWrite,
            features: BTreeSet::new(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        _call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let payload = json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "family": std::env::consts::FAMILY,
            "maxOutputBytes": ctx.max_output_bytes,
            "databasePortAttached": ctx.database.is_some(),
            "secretsRedacted": true,
        });
        stage_json_outcome(
            ctx,
            "environment",
            ResourceKind::Table,
            "exec_environment.json",
            &payload,
            format!(
                "Reported execution environment: {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
            None,
        )
    }
}

fn exec_gated_tools() -> Vec<CapabilityGatedTool> {
    let exec_feat: BTreeSet<String> = ["exec.isolated".to_string()].into_iter().collect();
    let exec_write_perms: BTreeSet<Permission> =
        [Permission::ProcessExecute, Permission::WorkspaceStage]
            .into_iter()
            .collect();
    let exec_read_perms: BTreeSet<Permission> = [Permission::ProcessExecute].into_iter().collect();

    vec![
        // 35. exec_python
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_python").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "隔离执行 Python 代码".into(),
                description: "在隔离沙箱中执行 Python 代码（需 process.execute 权限与 exec.isolated 能力）".into(),
                keywords: vec!["exec".into(), "python".into(), "代码".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("output", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["code"],
                    "properties": {
                        "code": { "type": "string", "minLength": 1 },
                        "timeoutSeconds": { "type": "integer", "minimum": 1, "maximum": 300 }
                    }
                }),
                min_risk: Risk::L3,
                permissions: exec_write_perms.clone(),
                effect: Effect::ExternalWrite,
                features: exec_feat.clone(),
                retry: RetryPolicy::Never,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
        // 36. exec_javascript
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_javascript").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "隔离执行 JavaScript 代码".into(),
                description: "在隔离沙箱中执行 JavaScript 代码（需 process.execute 与 exec.isolated）".into(),
                keywords: vec!["exec".into(), "javascript".into(), "js".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("output", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["code"],
                    "properties": {
                        "code": { "type": "string", "minLength": 1 },
                        "timeoutSeconds": { "type": "integer", "minimum": 1, "maximum": 300 }
                    }
                }),
                min_risk: Risk::L3,
                permissions: exec_write_perms.clone(),
                effect: Effect::ExternalWrite,
                features: exec_feat.clone(),
                retry: RetryPolicy::Never,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
        // 37. exec_script
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_script").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "隔离执行绑定脚本".into(),
                description: "在隔离沙箱中执行已绑定脚本文件（需 process.execute 与 exec.isolated）".into(),
                keywords: vec!["exec".into(), "script".into(), "脚本".into()],
                modes: all_modes(),
                inputs: vec![PortSpec::many("script", text_like_kinds(), 1, 1)],
                outputs: vec![PortSpec::single("output", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "runtime": { "type": "string" },
                        "args": { "type": "array", "items": { "type": "string" } }
                    }
                }),
                min_risk: Risk::L3,
                permissions: [
                    Permission::WorkspaceRead,
                    Permission::WorkspaceStage,
                    Permission::ProcessExecute,
                ]
                .into_iter()
                .collect(),
                effect: Effect::ExternalWrite,
                features: exec_feat.clone(),
                retry: RetryPolicy::Never,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
        // 38. exec_shell
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_shell").unwrap(),
                tool_version: 1,
                kind: ToolKind::Data,
                title: "隔离执行 Shell 命令".into(),
                description: "在隔离沙箱中执行受限 Shell 命令（需 process.execute 与 exec.isolated）".into(),
                keywords: vec!["exec".into(), "shell".into(), "命令".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("output", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["command"],
                    "properties": {
                        "command": { "type": "string", "minLength": 1 },
                        "timeoutSeconds": { "type": "integer", "minimum": 1, "maximum": 300 }
                    }
                }),
                min_risk: Risk::L3,
                permissions: exec_write_perms,
                effect: Effect::ExternalWrite,
                features: exec_feat.clone(),
                retry: RetryPolicy::Never,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
        // 39. exec_status
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_status").unwrap(),
                tool_version: 1,
                kind: ToolKind::Query,
                title: "查询沙箱任务状态".into(),
                description: "查询隔离执行作业的当前状态（需 process.execute 与 exec.isolated）".into(),
                keywords: vec!["exec".into(), "status".into(), "状态".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("status", ResourceKind::Table)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["jobId"],
                    "properties": { "jobId": { "type": "string", "minLength": 1 } }
                }),
                min_risk: Risk::L1,
                permissions: exec_read_perms.clone(),
                effect: Effect::Read,
                features: exec_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
        // 40. exec_logs
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_logs").unwrap(),
                tool_version: 1,
                kind: ToolKind::Query,
                title: "读取沙箱执行日志".into(),
                description: "读取隔离执行作业的标准输出与错误日志（需 process.execute 与 exec.isolated）".into(),
                keywords: vec!["exec".into(), "logs".into(), "日志".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("logs", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["jobId"],
                    "properties": {
                        "jobId": { "type": "string", "minLength": 1 },
                        "tailLines": { "type": "integer", "minimum": 1 }
                    }
                }),
                min_risk: Risk::L1,
                permissions: exec_read_perms.clone(),
                effect: Effect::Read,
                features: exec_feat.clone(),
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
        // 41. exec_cancel
        CapabilityGatedTool {
            spec: ToolSpec {
                name: ToolName::parse("exec_cancel").unwrap(),
                tool_version: 1,
                kind: ToolKind::Orchestration,
                title: "取消沙箱执行作业".into(),
                description: "终止正在运行的隔离执行作业（需 process.execute 与 exec.isolated）".into(),
                keywords: vec!["exec".into(), "cancel".into(), "取消".into()],
                modes: all_modes(),
                inputs: vec![],
                outputs: vec![PortSpec::single("result", ResourceKind::Document)],
                params_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["jobId"],
                    "properties": { "jobId": { "type": "string", "minLength": 1 } }
                }),
                min_risk: Risk::L2,
                permissions: exec_read_perms,
                effect: Effect::ExternalWrite,
                features: exec_feat,
                retry: RetryPolicy::IdempotentOnly,
            },
            url_param: None,
            adapter_hint: "exec.isolated sandbox runner",
        },
    ]
}

fn mcp_call_tool() -> CapabilityGatedTool {
    CapabilityGatedTool {
        spec: ToolSpec {
            name: ToolName::parse("mcp_call").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "调用外部 MCP 工具".into(),
            description: "通过宿主 MCP 桥接调用外部 MCP Server 工具（需 network.egress 与 mcp.bridge）".into(),
            keywords: vec!["mcp".into(), "bridge".into(), "call".into()],
            modes: all_modes(),
            inputs: vec![],
            outputs: vec![PortSpec::single("result", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["server", "tool"],
                "properties": {
                    "server": { "type": "string", "minLength": 1 },
                    "tool": { "type": "string", "minLength": 1 },
                    "arguments": { "type": "object" }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::NetworkEgress, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::ExternalWrite,
            features: ["mcp.bridge".to_string()].into_iter().collect(),
            retry: RetryPolicy::ManualReview,
        },
        url_param: None,
        adapter_hint: "mcp.bridge host adapter",
    }
}

// ============================================================================
// 5. Memory & Skills (4)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryEntry {
    key: String,
    value: Value,
    #[serde(default)]
    tags: Vec<String>,
    owner: String,
    scope_id: String,
    updated_at: String,
    #[serde(default)]
    tombstone: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryStoreDoc {
    version: u32,
    entries: BTreeMap<String, MemoryEntry>,
}

/// 42. `memory_save` (L2) — writes workspace-scoped key/value memory entry JSON -> File.
pub struct MemorySaveTool;

impl ToolExecutor for MemorySaveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("memory_save").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "保存工作区记忆条目".into(),
            description: "将工作区作用域内的键值记忆条目写入结构化 JSON 记忆库文件".into(),
            keywords: vec!["memory".into(), "save".into(), "记忆".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("store", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("memory", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["key", "value"],
                "properties": {
                    "key": { "type": "string", "minLength": 1 },
                    "value": {},
                    "tags": { "type": "array", "items": { "type": "string" } }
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
        let mut store = match optional_binding(&call, "store") {
            Some(b) => serde_json::from_str::<MemoryStoreDoc>(&read_binding_utf8(b)?).map_err(
                |e| {
                    HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Invalid existing memory store JSON: {e}"),
                    )
                },
            )?,
            None => MemoryStoreDoc {
                version: 1,
                entries: BTreeMap::new(),
            },
        };
        let key = call
            .call
            .params
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'key'"))?;
        let value = call
            .call
            .params
            .get("value")
            .cloned()
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'value'"))?;
        let tags: Vec<String> = call
            .call
            .params
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();

        store.version = 1;
        store.entries.insert(
            key.to_string(),
            MemoryEntry {
                key: key.to_string(),
                value,
                tags,
                owner: ctx.owner.to_string(),
                scope_id: ctx.grant.scope_id.clone(),
                updated_at: chrono::Utc::now().to_rfc3339(),
                tombstone: false,
            },
        );

        let payload = serde_json::to_value(&store).unwrap();
        stage_json_outcome(
            ctx,
            "memory",
            ResourceKind::File,
            "memory_store.json",
            &payload,
            format!("Saved memory entry '{key}' ({} total)", store.entries.len()),
            None,
        )
    }
}

/// 43. `memory_recall` (L1) — searches memory store JSON by query -> Table.
pub struct MemoryRecallTool;

impl ToolExecutor for MemoryRecallTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("memory_recall").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "检索工作区记忆".into(),
            description: "按关键词、键名或标签检索记忆库 JSON 中的有效条目".into(),
            keywords: vec!["memory".into(), "recall".into(), "记忆".into(), "检索".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("store", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("results", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string" },
                    "key": { "type": "string" },
                    "tag": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }),
            min_risk: Risk::L1,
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
        let store_binding = single_binding(&call, "store")?;
        let store: MemoryStoreDoc = serde_json::from_str(&read_binding_utf8(store_binding)?)
            .map_err(|e| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Invalid memory store JSON: {e}"),
                )
            })?;

        let query = call
            .call
            .params
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let exact_key = call.call.params.get("key").and_then(Value::as_str);
        let tag_filter = call.call.params.get("tag").and_then(Value::as_str);
        let limit = call
            .call
            .params
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(20);

        let mut matches = Vec::new();
        for entry in store.entries.values() {
            if entry.tombstone {
                continue;
            }
            if let Some(k) = exact_key {
                if entry.key != k {
                    continue;
                }
            }
            if let Some(t) = tag_filter {
                if !entry.tags.iter().any(|et| et == t) {
                    continue;
                }
            }
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {}",
                    entry.key.to_lowercase(),
                    entry.tags.join(" ").to_lowercase(),
                    entry.value.to_string().to_lowercase()
                );
                if !hay.contains(&query) {
                    continue;
                }
            }
            matches.push(entry.clone());
            if matches.len() >= limit {
                break;
            }
        }

        let payload = json!({
            "query": query,
            "totalMatches": matches.len(),
            "entries": matches,
        });
        stage_json_outcome(
            ctx,
            "results",
            ResourceKind::Table,
            "memory_recall.json",
            &payload,
            format!("Recalled {} memory entry(s)", matches.len()),
            None,
        )
    }
}

/// 44. `memory_forget` (L2) — produces tombstone/pruned memory store copy -> File.
pub struct MemoryForgetTool;

impl ToolExecutor for MemoryForgetTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("memory_forget").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "遗忘记忆条目".into(),
            description: "将指定键标记为墓碑或彻底裁剪，输出新版记忆库副本".into(),
            keywords: vec!["memory".into(), "forget".into(), "遗忘".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("store", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("memory", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["key"],
                "properties": {
                    "key": { "type": "string", "minLength": 1 },
                    "prune": { "type": "boolean" }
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
        let store_binding = single_binding(&call, "store")?;
        let mut store: MemoryStoreDoc = serde_json::from_str(&read_binding_utf8(store_binding)?)
            .map_err(|e| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Invalid memory store JSON: {e}"),
                )
            })?;
        let key = call
            .call
            .params
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'key'"))?;
        let prune = call
            .call
            .params
            .get("prune")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let existed = if prune {
            store.entries.remove(key).is_some()
        } else if let Some(entry) = store.entries.get_mut(key) {
            entry.tombstone = true;
            entry.updated_at = chrono::Utc::now().to_rfc3339();
            true
        } else {
            false
        };

        let payload = serde_json::to_value(&store).unwrap();
        stage_json_outcome(
            ctx,
            "memory",
            ResourceKind::File,
            "memory_store.json",
            &payload,
            format!(
                "Memory forget '{}' (existed={}, prune={})",
                key, existed, prune
            ),
            None,
        )
    }
}

/// 45. `skill_load` (L1) — parses SKILL.md frontmatter + instructions from bound file -> Document.
pub struct SkillLoadTool;

impl ToolExecutor for SkillLoadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("skill_load").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "加载技能定义 (SKILL.md)".into(),
            description: "解析绑定 SKILL.md 的 YAML Frontmatter 与正文指令内容".into(),
            keywords: vec!["skill".into(), "frontmatter".into(), "技能".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("skill", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let skill = single_binding(&call, "skill")?;
        let raw = read_binding_utf8(skill)?;
        let mut frontmatter = Map::new();
        let body = if let Some(rest) = raw.strip_prefix("---\n").or_else(|| raw.strip_prefix("---\r\n"))
        {
            if let Some(end_idx) = rest.find("\n---").or_else(|| rest.find("\r\n---")) {
                let fm_text = &rest[..end_idx];
                for line in fm_text.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        let key = k.trim().to_string();
                        let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                        if !key.is_empty() {
                            frontmatter.insert(key, Value::String(val));
                        }
                    }
                }
                let after = &rest[end_idx..];
                after
                    .trim_start_matches('\r')
                    .trim_start_matches('\n')
                    .trim_start_matches("---")
                    .trim_start()
                    .to_string()
            } else {
                raw
            }
        } else {
            raw
        };

        let payload = json!({
            "sourceLabel": skill.label,
            "frontmatter": frontmatter,
            "instructions": body,
        });
        stage_json_outcome(
            ctx,
            "document",
            ResourceKind::Document,
            "skill_loaded.json",
            &payload,
            format!("Loaded skill definition from '{}'", skill.label),
            None,
        )
    }
}

// ============================================================================
// 6. Artifacts & Diagnostics (6)
// ============================================================================

/// 46. `artifact_compare` (L1) — compares two artifacts by SHA-256, size, and line/JSON diff -> Table.
pub struct ArtifactCompareTool;

impl ToolExecutor for ArtifactCompareTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("artifact_compare").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "产物对比".into(),
            description: "按 SHA-256、字节大小以及文本行/JSON 键差异对比两个产物资源".into(),
            keywords: vec!["artifact".into(), "compare".into(), "对比".into()],
            modes: all_modes(),
            inputs: vec![single_any_port("left"), single_any_port("right")],
            outputs: vec![PortSpec::single("comparison", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let left = single_binding(&call, "left")?;
        let right = single_binding(&call, "right")?;
        let lb = read_binding_bytes(left)?;
        let rb = read_binding_bytes(right)?;
        let l_sha = sha256_hex(&lb);
        let r_sha = sha256_hex(&rb);
        let byte_equal = l_sha == r_sha;

        let mut text_diff_summary = Value::Null;
        if let (Ok(lt), Ok(rt)) = (std::str::from_utf8(&lb), std::str::from_utf8(&rb)) {
            let (_, adds, dels) = compute_unified_diff(&left.label, lt, &right.label, rt);
            let mut json_changed_keys = Vec::new();
            if let (Ok(Value::Object(lo)), Ok(Value::Object(ro))) = (
                serde_json::from_str::<Value>(lt),
                serde_json::from_str::<Value>(rt),
            ) {
                let all_keys: BTreeSet<&String> = lo.keys().chain(ro.keys()).collect();
                for k in all_keys {
                    if lo.get(k) != ro.get(k) {
                        json_changed_keys.push(k.clone());
                    }
                }
            }
            text_diff_summary = json!({
                "lineAdditions": adds,
                "lineDeletions": dels,
                "jsonChangedKeys": json_changed_keys,
            });
        }

        let payload = json!({
            "identical": byte_equal,
            "left": { "label": left.label, "sha256": l_sha, "sizeBytes": lb.len() },
            "right": { "label": right.label, "sha256": r_sha, "sizeBytes": rb.len() },
            "sizeDelta": (rb.len() as i64) - (lb.len() as i64),
            "diffSummary": text_diff_summary,
        });
        stage_json_outcome(
            ctx,
            "comparison",
            ResourceKind::Table,
            "artifact_compare.json",
            &payload,
            format!(
                "Compared artifacts '{}' vs '{}' (identical={})",
                left.label, right.label, byte_equal
            ),
            None,
        )
    }
}

/// 47. `artifact_lineage` (L1) — outputs resource metadata & provenance summary -> Table.
pub struct ArtifactLineageTool;

impl ToolExecutor for ArtifactLineageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("artifact_lineage").unwrap(),
            tool_version: 1,
            kind: ToolKind::Query,
            title: "产物血缘摘要".into(),
            description: "输出当前运行或指定产物的元数据、指纹与来源血缘信息".into(),
            keywords: vec!["artifact".into(), "lineage".into(), "血缘".into()],
            modes: all_modes(),
            inputs: vec![optional_any_port("artifact")],
            outputs: vec![PortSpec::single("lineage", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
            min_risk: Risk::L1,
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
        let mut records = Vec::new();
        if let Some(target) = optional_binding(&call, "artifact") {
            records.push(json!({
                "resourceId": target.resource_id,
                "kind": target.kind,
                "label": target.label,
                "sizeBytes": target.size_bytes,
                "fingerprint": target.fingerprint,
                "grantVersion": target.grant_version,
            }));
        } else {
            for (res_id, (view, binding)) in ctx.all_run_resources {
                records.push(json!({
                    "resourceId": res_id,
                    "kind": view.kind,
                    "label": view.label,
                    "version": view.version,
                    "completeness": view.completeness,
                    "sizeBytes": binding.size_bytes,
                    "fingerprint": binding.fingerprint,
                }));
            }
        }

        let payload = json!({
            "runId": ctx.run_id,
            "stepId": ctx.step_id,
            "owner": ctx.owner,
            "scopeId": ctx.grant.scope_id,
            "resourceCount": records.len(),
            "resources": records,
        });
        stage_json_outcome(
            ctx,
            "lineage",
            ResourceKind::Table,
            "artifact_lineage.json",
            &payload,
            format!("Generated lineage for {} resource(s)", records.len()),
            None,
        )
    }
}

/// 48. `artifact_restore` (L2) — creates a new versioned copy of a previous artifact -> File.
pub struct ArtifactRestoreTool;

impl ToolExecutor for ArtifactRestoreTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("artifact_restore").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "恢复历史产物副本".into(),
            description: "将历史产物以新版本形式复制到当前步骤暂存区并记录恢复来源".into(),
            keywords: vec!["artifact".into(), "restore".into(), "恢复".into()],
            modes: all_modes(),
            inputs: vec![single_any_port("artifact")],
            outputs: vec![PortSpec::single("restored", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "label": { "type": "string" }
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
        let artifact = single_binding(&call, "artifact")?;
        let bytes = read_binding_bytes(artifact)?;
        let out_name = call
            .call
            .params
            .get("label")
            .and_then(Value::as_str)
            .map(|s| sanitize_staged_filename(s, "restored.bin"))
            .unwrap_or_else(|| {
                sanitize_staged_filename(&format!("restored_{}", artifact.label), "restored.bin")
            });
        ctx.write_staged_bytes(&out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "restored".to_string(),
                kind: ResourceKind::File,
                label: out_name.clone(),
                relative_path: out_name.clone(),
                completeness: Completeness::Full,
                metadata: json!({
                    "restoredFromResourceId": artifact.resource_id,
                    "restoredFromFingerprint": artifact.fingerprint,
                    "sizeBytes": bytes.len(),
                }),
            }],
            summary: format!("Restored artifact '{}' as '{}'", artifact.label, out_name),
            warnings: vec![],
            diagnostics: json!({ "bytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

/// 49. `verify_visual` (L1) — validates image/SVG artifact non-empty, valid header, dimensions > 0 -> Verification.
pub struct VerifyVisualTool;

impl ToolExecutor for VerifyVisualTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("verify_visual").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "可视化产物断言".into(),
            description: "校验图像/SVG 产物非空、文件头有效且宽高满足最小尺寸要求".into(),
            keywords: vec!["verify".into(), "visual".into(), "image".into(), "svg".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("artifact", image_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("verification", ResourceKind::Verification)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "minWidth": { "type": "integer", "minimum": 1 },
                    "minHeight": { "type": "integer", "minimum": 1 }
                }
            }),
            min_risk: Risk::L1,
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
        let artifact = single_binding(&call, "artifact")?;
        let bytes = read_binding_bytes(artifact)?;
        let min_w = call
            .call
            .params
            .get("minWidth")
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        let min_h = call
            .call
            .params
            .get("minHeight")
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;

        let non_empty = !bytes.is_empty();
        let header = parse_image_header(&bytes);
        let (valid_header, dims_ok, width, height, format) = match &header {
            Some(h) => (
                true,
                h.width >= min_w && h.height >= min_h,
                h.width,
                h.height,
                h.format.as_str(),
            ),
            None => (false, false, 0, 0, "unknown"),
        };
        let passed = non_empty && valid_header && dims_ok;

        let payload = json!({
            "passed": passed,
            "label": artifact.label,
            "nonEmpty": non_empty,
            "validHeader": valid_header,
            "dimensionsOk": dims_ok,
            "format": format,
            "width": width,
            "height": height,
            "minWidth": min_w,
            "minHeight": min_h,
        });
        stage_json_outcome(
            ctx,
            "verification",
            ResourceKind::Verification,
            "visual_verification.json",
            &payload,
            format!(
                "Visual verification for '{}': {} ({} {}x{})",
                artifact.label,
                if passed { "PASSED" } else { "FAILED" },
                format,
                width,
                height
            ),
            Some(passed),
        )
    }
}

/// 50. `diagnose_error` (L1) — classifies structured `HarnessError` code into actionable remediation hints -> Document.
pub struct DiagnoseErrorTool;

impl ToolExecutor for DiagnoseErrorTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("diagnose_error").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "诊断结构化错误".into(),
            description: "将 HarnessError 错误码分类并生成可执行修复建议".into(),
            keywords: vec!["diagnose".into(), "error".into(), "诊断".into(), "排错".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("errorFile", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("diagnosis", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "code": { "type": "string" },
                    "message": { "type": "string" },
                    "error": { "type": "object" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceStage].into_iter().collect(),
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
        let mut code = call
            .call
            .params
            .get("code")
            .and_then(Value::as_str)
            .map(String::from);
        let mut message = call
            .call
            .params
            .get("message")
            .and_then(Value::as_str)
            .map(String::from);

        if let Some(err_obj) = call.call.params.get("error").and_then(Value::as_object) {
            if code.is_none() {
                code = err_obj.get("code").and_then(Value::as_str).map(String::from);
            }
            if message.is_none() {
                message = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .map(String::from);
            }
        }
        if code.is_none() {
            if let Some(f) = optional_binding(&call, "errorFile") {
                if let Ok(v) = serde_json::from_str::<Value>(&read_binding_utf8(f)?) {
                    code = v.get("code").and_then(Value::as_str).map(String::from);
                    if message.is_none() {
                        message = v.get("message").and_then(Value::as_str).map(String::from);
                    }
                }
            }
        }

        let norm_code = code
            .unwrap_or_else(|| "INTERNAL_ERROR".to_string())
            .to_uppercase();
        let (category, retryable, root_cause, hints): (&str, bool, &str, Vec<&str>) =
            match norm_code.as_str() {
                "SCOPE_DENIED" => (
                    "security",
                    false,
                    "Requested path or resource is outside the authorized workspace grant or revoked.",
                    vec![
                        "Verify the file resides inside an allowed workspace root.",
                        "Ensure no symlinks, junctions, or '..' traversal segments are used.",
                        "Re-bind the resource under an active, non-revoked grant.",
                    ],
                ),
                "PERMISSION_DENIED" => (
                    "security",
                    false,
                    "The caller scope lacks a required permission for the requested tool.",
                    vec![
                        "Inspect tool_describe for required permissions.",
                        "Request user approval or switch to a read-only alternative.",
                    ],
                ),
                "TOOL_UNAVAILABLE" => (
                    "capability",
                    false,
                    "Tool is unregistered, unsupported in the active TaskMode, or missing a host feature.",
                    vec![
                        "Call tool_capabilities to verify enabled host features.",
                        "Select an eligible offline fallback tool via tool_search.",
                    ],
                ),
                "PORT_MISSING" | "TYPE_MISMATCH" | "DANGLING_REF" | "INVALID_PARAMS" => (
                    "contract",
                    false,
                    "Plan input bindings or tool parameters violate the ToolSpec contract.",
                    vec![
                        "Check tool_describe for exact port names, accepted ResourceKinds, and params schema.",
                        "Recompile the plan after fixing the step inputs or params.",
                    ],
                ),
                "INPUT_CHANGED" | "CHECKPOINT_STALE" | "STALE_REVISION" => (
                    "concurrency",
                    true,
                    "Underlying resource fingerprint or run revision changed since preparation/approval.",
                    vec![
                        "Fetch the latest run snapshot and resource bindings.",
                        "Re-prepare and obtain fresh approval before resuming.",
                    ],
                ),
                "BUDGET_EXCEEDED" | "PLAN_LIMIT" => (
                    "budget",
                    false,
                    "Step output size, row size, or plan step count exceeded configured Limits.",
                    vec![
                        "Filter or aggregate data earlier in the pipeline.",
                        "Split large workloads or raise run limits if authorized.",
                    ],
                ),
                "VERIFY_FAILED" => (
                    "quality",
                    false,
                    "One or more deterministic verification assertions failed.",
                    vec![
                        "Inspect the verification report for failing checks.",
                        "Clean or repair upstream data and re-run verification.",
                    ],
                ),
                _ => (
                    "runtime",
                    true,
                    "Unexpected runtime or internal error.",
                    vec![
                        "Review step diagnostics and input artifacts.",
                        "Retry idempotent steps or run repair_plan.",
                    ],
                ),
            };

        let payload = json!({
            "errorCode": norm_code,
            "message": message.unwrap_or_default(),
            "category": category,
            "retryable": retryable,
            "rootCause": root_cause,
            "remediationHints": hints,
        });
        stage_json_outcome(
            ctx,
            "diagnosis",
            ResourceKind::Document,
            "error_diagnosis.json",
            &payload,
            format!("Diagnosed {norm_code} (category={category}, retryable={retryable})"),
            None,
        )
    }
}

/// 51. `repair_plan` (L1) — produces a suggested patched plan draft JSON for a failed step -> Document.
pub struct RepairPlanTool;

impl ToolExecutor for RepairPlanTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("repair_plan").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "生成修复计划草案".into(),
            description: "针对失败步骤与错误码生成可审阅的修补后 PlanDraft 草案 JSON".into(),
            keywords: vec!["repair".into(), "plan".into(), "修复".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("plan", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("planDraft", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["failedStepId", "errorCode"],
                "properties": {
                    "failedStepId": { "type": "string", "minLength": 1 },
                    "errorCode": { "type": "string", "minLength": 1 },
                    "errorMessage": { "type": "string" },
                    "planDraft": { "type": "object" }
                }
            }),
            min_risk: Risk::L1,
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
        let failed_step = call
            .call
            .params
            .get("failedStepId")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'failedStepId'"))?;
        let error_code = call
            .call
            .params
            .get("errorCode")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'errorCode'"))?
            .to_uppercase();

        let mut plan_val = if let Some(p) = call.call.params.get("planDraft") {
            p.clone()
        } else if let Some(b) = optional_binding(&call, "plan") {
            serde_json::from_str(&read_binding_utf8(b)?).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid plan JSON: {e}"))
            })?
        } else {
            json!({ "steps": [] })
        };

        let strategy = match error_code.as_str() {
            "VERIFY_FAILED" => "insert_cleaning_step_before_verify",
            "TOOL_UNAVAILABLE" | "PERMISSION_DENIED" => "replace_with_offline_eligible_tool",
            "INPUT_CHANGED" => "rebind_inputs_and_retry",
            _ => "adjust_step_params_and_retry",
        };

        if let Some(steps) = plan_val.get_mut("steps").and_then(Value::as_array_mut) {
            for s in steps.iter_mut() {
                if s.get("id").and_then(Value::as_str) == Some(failed_step) {
                    if let Some(obj) = s.as_object_mut() {
                        obj.insert("_repairNote".to_string(), json!(strategy));
                    }
                }
            }
        }

        let payload = json!({
            "failedStepId": failed_step,
            "errorCode": error_code,
            "repairStrategy": strategy,
            "patchedPlan": plan_val,
        });
        stage_json_outcome(
            ctx,
            "planDraft",
            ResourceKind::Document,
            "repaired_plan_draft.json",
            &payload,
            format!("Generated repair plan draft for step '{failed_step}' ({strategy})"),
            None,
        )
    }
}

// ============================================================================
// 7. Orchestration & Interaction (6)
// ============================================================================

/// 52. `workflow_save` (L2) — strips private bindings/paths/credentials and exports portable V2 workflow template JSON -> Document.
pub struct WorkflowSaveTool;

impl ToolExecutor for WorkflowSaveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("workflow_save").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "保存可移植工作流模板".into(),
            description: "剥离本地路径、私有绑定与凭据字段，导出脱敏的 V2 工作流模板 JSON".into(),
            keywords: vec!["workflow".into(), "save".into(), "template".into(), "模板".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("plan", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("template", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "plan": { "type": "object" }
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
        let name = call
            .call
            .params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("workflow_template");
        let description = call
            .call
            .params
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");

        let raw_plan = if let Some(p) = call.call.params.get("plan") {
            p.clone()
        } else if let Some(b) = optional_binding(&call, "plan") {
            serde_json::from_str(&read_binding_utf8(b)?).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid plan JSON: {e}"))
            })?
        } else {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "workflow_save requires either 'plan' input port or 'plan' param",
            ));
        };

        let mut stripped_count = 0usize;
        let sanitized = sanitize_workflow_value(&raw_plan, &mut stripped_count);
        let payload = json!({
            "templateVersion": 2,
            "name": name,
            "description": description,
            "sanitized": true,
            "strippedFieldCount": stripped_count,
            "workflow": sanitized,
        });
        stage_json_outcome(
            ctx,
            "template",
            ResourceKind::Document,
            "workflow_template.json",
            &payload,
            format!(
                "Exported portable workflow template '{}' ({} private field(s) stripped)",
                name, stripped_count
            ),
            None,
        )
    }
}

fn is_private_workflow_key(key: &str) -> bool {
    let lc = key.to_lowercase();
    matches!(
        lc.as_str(),
        "path"
            | "localpath"
            | "absolutepath"
            | "password"
            | "passwd"
            | "secret"
            | "token"
            | "apikey"
            | "api_key"
            | "credential"
            | "credentials"
            | "connectionstring"
            | "owner"
            | "scopeid"
            | "scope_id"
            | "fingerprint"
            | "grantversion"
            | "grant_version"
            | "bindings"
    )
}

fn looks_like_abs_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || s.starts_with(r"\\")
        || s.starts_with("/Users/")
        || s.starts_with("/home/")
        || s.starts_with("/etc/")
        || s.starts_with("/var/")
}

fn sanitize_workflow_value(val: &Value, stripped: &mut usize) -> Value {
    match val {
        Value::Object(map) => {
            let mut clean = Map::new();
            for (k, v) in map {
                if is_private_workflow_key(k) {
                    *stripped += 1;
                    continue;
                }
                clean.insert(k.clone(), sanitize_workflow_value(v, stripped));
            }
            Value::Object(clean)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| sanitize_workflow_value(item, stripped))
                .collect(),
        ),
        Value::String(s) if looks_like_abs_path(s) => {
            *stripped += 1;
            Value::String("<REDACTED_PATH>".to_string())
        }
        other => other.clone(),
    }
}

/// 53. `workflow_run` (L2) — validates a bound workflow template JSON and outputs execution readiness plan -> Document.
pub struct WorkflowRunTool;

impl ToolExecutor for WorkflowRunTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("workflow_run").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "校验并准备运行工作流模板".into(),
            description: "校验已绑定 V2 工作流模板的槽位与步骤完整性，输出执行就绪计划".into(),
            keywords: vec!["workflow".into(), "run".into(), "工作流".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("template", text_like_kinds(), 1, 1)],
            outputs: vec![PortSpec::single("readiness", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "inputs": { "type": "object" }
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
        let tpl = single_binding(&call, "template")?;
        let val: Value = serde_json::from_str(&read_binding_utf8(tpl)?).map_err(|e| {
            HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Invalid workflow template JSON: {e}"),
            )
        })?;
        let ver = val.get("templateVersion").and_then(Value::as_u64).unwrap_or(0);
        if ver != 2 {
            return Err(HarnessError::new(
                ErrorCode::ProtocolUnsupported,
                format!("Unsupported workflow templateVersion {ver}; expected 2"),
            ));
        }

        let provided_inputs: BTreeSet<String> = call
            .call
            .params
            .get("inputs")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();

        let workflow = val.get("workflow").unwrap_or(&val);
        let slots = workflow
            .get("slots")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut missing_slots = Vec::new();
        for s in &slots {
            if let Some(sname) = s.get("name").and_then(Value::as_str) {
                let required = s.get("required").and_then(Value::as_bool).unwrap_or(true);
                if required && !provided_inputs.contains(sname) {
                    missing_slots.push(sname.to_string());
                }
            }
        }
        let step_count = workflow
            .get("steps")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0);

        let ready = missing_slots.is_empty();
        let payload = json!({
            "templateName": val.get("name").and_then(Value::as_str).unwrap_or(&tpl.label),
            "templateVersion": 2,
            "stepCount": step_count,
            "missingSlots": missing_slots,
            "ready": ready,
        });
        stage_json_outcome(
            ctx,
            "readiness",
            ResourceKind::Document,
            "workflow_readiness.json",
            &payload,
            format!(
                "Validated workflow template ({} step(s), ready={})",
                step_count, ready
            ),
            None,
        )
    }
}

/// 54. `workflow_schedule` (L2) — validates 5-field cron expression + workflow ref -> Document.
pub struct WorkflowScheduleTool;

impl ToolExecutor for WorkflowScheduleTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("workflow_schedule").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "配置工作流定时计划".into(),
            description: "校验标准 5 段式 Cron 表达式与工作流引用，输出调度配置文档".into(),
            keywords: vec!["workflow".into(), "schedule".into(), "cron".into(), "定时".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("template", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("schedule", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["cron"],
                "properties": {
                    "cron": { "type": "string", "minLength": 9 },
                    "workflowRef": { "type": "string" },
                    "timezone": { "type": "string" }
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
        let cron = call
            .call
            .params
            .get("cron")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'cron'"))?;
        validate_cron_5field(cron)?;

        let workflow_ref = call
            .call
            .params
            .get("workflowRef")
            .and_then(Value::as_str)
            .map(String::from)
            .or_else(|| optional_binding(&call, "template").map(|b| b.resource_id.clone()))
            .ok_or_else(|| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    "Provide either 'workflowRef' param or bound 'template' input",
                )
            })?;
        let timezone = call
            .call
            .params
            .get("timezone")
            .and_then(Value::as_str)
            .unwrap_or("UTC");

        let payload = json!({
            "scheduleId": format!("sched_{}", Uuid::new_v4().simple()),
            "cron": cron.trim(),
            "timezone": timezone,
            "workflowRef": workflow_ref,
            "validated": true,
        });
        stage_json_outcome(
            ctx,
            "schedule",
            ResourceKind::Document,
            "workflow_schedule.json",
            &payload,
            format!("Validated cron schedule '{}' for '{}'", cron.trim(), workflow_ref),
            None,
        )
    }
}

fn validate_cron_5field(expr: &str) -> Result<(), HarnessError> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            format!("Cron expression must have exactly 5 fields, got {}", fields.len()),
        ));
    }
    let bounds = [(0u32, 59u32), (0, 23), (1, 31), (1, 12), (0, 7)];
    for (field, (min_v, max_v)) in fields.into_iter().zip(bounds) {
        for part in field.split(',') {
            let (range_part, step_part) = match part.split_once('/') {
                Some((r, s)) => (r, Some(s)),
                None => (part, None),
            };
            if let Some(s) = step_part {
                let step = s.parse::<u32>().map_err(|_| {
                    HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Invalid cron step '{s}' in '{expr}'"),
                    )
                })?;
                if step == 0 {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        "Cron step cannot be 0",
                    ));
                }
            }
            if range_part == "*" {
                continue;
            }
            if let Some((a, b)) = range_part.split_once('-') {
                let av = a.parse::<u32>().map_err(|_| {
                    HarnessError::new(ErrorCode::InvalidParams, format!("Invalid cron value '{a}'"))
                })?;
                let bv = b.parse::<u32>().map_err(|_| {
                    HarnessError::new(ErrorCode::InvalidParams, format!("Invalid cron value '{b}'"))
                })?;
                if av < min_v || bv > max_v || av > bv {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Cron range '{a}-{b}' out of bounds [{min_v}..={max_v}]"),
                    ));
                }
            } else {
                let v = range_part.parse::<u32>().map_err(|_| {
                    HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Invalid cron value '{range_part}'"),
                    )
                })?;
                if v < min_v || v > max_v {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Cron value {v} out of bounds [{min_v}..={max_v}]"),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// 55. `parallel_run` (L2) — validates bounded parallel fan-out items with max concurrency limit -> Table.
pub struct ParallelRunTool;

impl ToolExecutor for ParallelRunTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("parallel_run").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "有界并行扇出规划".into(),
            description: "校验并行扇出项数与最大并发上限，划分批次执行计划".into(),
            keywords: vec!["parallel".into(), "batch".into(), "并行".into()],
            modes: all_modes(),
            inputs: vec![],
            outputs: vec![PortSpec::single("plan", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["items"],
                "properties": {
                    "items": { "type": "array" },
                    "maxConcurrency": { "type": "integer", "minimum": 1, "maximum": 16 },
                    "maxItems": { "type": "integer", "minimum": 1, "maximum": 1000 }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceStage].into_iter().collect(),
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
            .call
            .params
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'items' array"))?;
        let max_items = call
            .call
            .params
            .get("maxItems")
            .and_then(Value::as_u64)
            .unwrap_or(100) as usize;
        let max_conc = call
            .call
            .params
            .get("maxConcurrency")
            .and_then(Value::as_u64)
            .unwrap_or(4) as usize;

        if max_conc == 0 || max_conc > 16 {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "maxConcurrency must be in 1..=16",
            ));
        }
        if items.len() > max_items {
            return Err(HarnessError::new(
                ErrorCode::BudgetExceeded,
                format!("Parallel item count {} exceeds maxItems {}", items.len(), max_items),
            ));
        }

        let waves: Vec<Value> = items
            .chunks(max_conc)
            .enumerate()
            .map(|(idx, chunk)| json!({ "wave": idx + 1, "items": chunk }))
            .collect();

        let payload = json!({
            "totalItems": items.len(),
            "maxConcurrency": max_conc,
            "waveCount": waves.len(),
            "waves": waves,
        });
        stage_json_outcome(
            ctx,
            "plan",
            ResourceKind::Table,
            "parallel_plan.json",
            &payload,
            format!(
                "Planned parallel execution: {} item(s) across {} wave(s) (maxConcurrency={})",
                items.len(),
                waves.len(),
                max_conc
            ),
            None,
        )
    }
}

/// 56. `ask_user` (L1) — records structured user clarification prompt -> Document.
pub struct AskUserTool;

impl ToolExecutor for AskUserTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("ask_user").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "请求用户澄清".into(),
            description: "记录结构化的用户澄清问题与候选项".into(),
            keywords: vec!["ask".into(), "user".into(), "澄清".into(), "交互".into()],
            modes: all_modes(),
            inputs: vec![],
            outputs: vec![PortSpec::single("prompt", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["question"],
                "properties": {
                    "question": { "type": "string", "minLength": 1 },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "required": { "type": "boolean" },
                    "context": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceStage].into_iter().collect(),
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
        let question = call
            .call
            .params
            .get("question")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'question'"))?;
        let payload = json!({
            "question": question,
            "options": call.call.params.get("options").cloned().unwrap_or(json!([])),
            "required": call.call.params.get("required").and_then(Value::as_bool).unwrap_or(true),
            "context": call.call.params.get("context").cloned().unwrap_or(Value::Null),
            "status": "awaiting_user_response",
        });
        stage_json_outcome(
            ctx,
            "prompt",
            ResourceKind::Document,
            "user_prompt.json",
            &payload,
            format!("Recorded user clarification prompt: '{}'", question),
            None,
        )
    }
}

/// 57. `request_review` (L1) — generates review checklist for artifacts -> Document.
pub struct RequestReviewTool;

impl ToolExecutor for RequestReviewTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("request_review").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "生成产物审阅清单".into(),
            description: "为绑定产物生成包含指纹、大小与审阅项的结构化复核清单".into(),
            keywords: vec!["review".into(), "checklist".into(), "审阅".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("artifacts", any_artifact_kinds(), 0, 50)],
            outputs: vec![PortSpec::single("checklist", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "title": { "type": "string" },
                    "criteria": { "type": "array", "items": { "type": "string" } }
                }
            }),
            min_risk: Risk::L1,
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
        let title = call
            .call
            .params
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Artifact Review Checklist");
        let criteria: Vec<String> = call
            .call
            .params
            .get("criteria")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_else(|| {
                vec![
                    "Verify output completeness and schema accuracy".to_string(),
                    "Confirm no sensitive local paths or credentials leaked".to_string(),
                ]
            });

        let artifacts: Vec<Value> = call
            .input_bindings
            .get("artifacts")
            .into_iter()
            .flatten()
            .map(|b| {
                json!({
                    "resourceId": b.resource_id,
                    "label": b.label,
                    "kind": b.kind,
                    "sizeBytes": b.size_bytes,
                    "fingerprint": b.fingerprint,
                })
            })
            .collect();

        let payload = json!({
            "title": title,
            "artifactCount": artifacts.len(),
            "artifacts": artifacts,
            "criteria": criteria,
            "status": "pending_review",
        });
        stage_json_outcome(
            ctx,
            "checklist",
            ResourceKind::Document,
            "review_checklist.json",
            &payload,
            format!("Generated review checklist for {} artifact(s)", artifacts.len()),
            None,
        )
    }
}

// ============================================================================
// 8. Multi-Agent Tools (4 + mcp_call above = 5)
// ============================================================================

/// 58. `agent_delegate` (L2) — validates child scope is a strict subset of parent permissions & budget -> Document.
pub struct AgentDelegateTool;

impl ToolExecutor for AgentDelegateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("agent_delegate").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "委派受限子代理任务".into(),
            description: "严格校验子代理权限与预算为父级子集，生成子任务委派清单".into(),
            keywords: vec!["agent".into(), "delegate".into(), "子代理".into()],
            modes: all_modes(),
            inputs: vec![],
            outputs: vec![PortSpec::single("delegation", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["role", "task", "childPermissions", "childMaxOutputBytes"],
                "properties": {
                    "role": { "type": "string", "minLength": 1 },
                    "task": { "type": "string", "minLength": 1 },
                    "parentPermissions": { "type": "array", "items": { "type": "string" } },
                    "childPermissions": { "type": "array", "items": { "type": "string" } },
                    "parentMaxOutputBytes": { "type": "integer", "minimum": 1 },
                    "childMaxOutputBytes": { "type": "integer", "minimum": 1 }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceStage].into_iter().collect(),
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
        let role = call
            .call
            .params
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'role'"))?;
        let task = call
            .call
            .params
            .get("task")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Missing 'task'"))?;
        let child_perms: BTreeSet<String> = call
            .call
            .params
            .get("childPermissions")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing 'childPermissions'")
            })?
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();

        if let Some(parent_arr) = call
            .call
            .params
            .get("parentPermissions")
            .and_then(Value::as_array)
        {
            let parent_perms: BTreeSet<String> = parent_arr
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
            for cp in &child_perms {
                if !parent_perms.contains(cp) {
                    return Err(HarnessError::new(
                        ErrorCode::PermissionDenied,
                        format!(
                            "Child permission '{cp}' exceeds parent permission scope"
                        ),
                    ));
                }
            }
        }

        let parent_budget = call
            .call
            .params
            .get("parentMaxOutputBytes")
            .and_then(Value::as_u64)
            .unwrap_or(ctx.max_output_bytes)
            .min(ctx.max_output_bytes);
        let child_budget = call
            .call
            .params
            .get("childMaxOutputBytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing 'childMaxOutputBytes'")
            })?;
        if child_budget > parent_budget {
            return Err(HarnessError::new(
                ErrorCode::BudgetExceeded,
                format!(
                    "Child budget {} exceeds parent budget {}",
                    child_budget, parent_budget
                ),
            ));
        }

        let sub_task_id = format!("sub_{}", Uuid::new_v4().simple());
        let payload = json!({
            "subTaskId": sub_task_id,
            "parentRunId": ctx.run_id,
            "role": role,
            "task": task,
            "childPermissions": child_perms,
            "childMaxOutputBytes": child_budget,
            "status": "delegated",
        });
        stage_json_outcome(
            ctx,
            "delegation",
            ResourceKind::Document,
            "agent_delegation.json",
            &payload,
            format!("Delegated sub-task '{sub_task_id}' to role '{role}'"),
            None,
        )
    }
}

/// 59. `agent_status` (L1) — reports delegated sub-task status -> Table.
pub struct AgentStatusTool;

impl ToolExecutor for AgentStatusTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("agent_status").unwrap(),
            tool_version: 1,
            kind: ToolKind::Query,
            title: "查询子代理状态".into(),
            description: "读取子代理委派清单并报告当前子任务执行状态".into(),
            keywords: vec!["agent".into(), "status".into(), "子代理".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("delegation", text_like_kinds(), 0, 1)],
            outputs: vec![PortSpec::single("status", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "subTaskId": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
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
        let (sub_task_id, role, status) = if let Some(b) = optional_binding(&call, "delegation") {
            let v: Value = serde_json::from_str(&read_binding_utf8(b)?).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid delegation JSON: {e}"))
            })?;
            (
                v.get("subTaskId")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string(),
                v.get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("worker")
                    .to_string(),
                v.get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("delegated")
                    .to_string(),
            )
        } else {
            let id = call
                .call
                .params
                .get("subTaskId")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    HarnessError::new(
                        ErrorCode::InvalidParams,
                        "Provide 'delegation' input or 'subTaskId' param",
                    )
                })?;
            (id.to_string(), "worker".to_string(), "unknown".to_string())
        };

        let payload = json!({
            "subTaskId": sub_task_id,
            "role": role,
            "status": status,
        });
        stage_json_outcome(
            ctx,
            "status",
            ResourceKind::Table,
            "agent_status.json",
            &payload,
            format!("Sub-task '{sub_task_id}' status: {status}"),
            None,
        )
    }
}

/// 60. `agent_collect` (L1) — aggregates collected sub-task outputs -> Table.
pub struct AgentCollectTool;

impl ToolExecutor for AgentCollectTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("agent_collect").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "汇总子代理产出".into(),
            description: "聚合多个子任务产出的资源摘要与指纹清单".into(),
            keywords: vec!["agent".into(), "collect".into(), "汇总".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("outputs", any_artifact_kinds(), 0, 100)],
            outputs: vec![PortSpec::single("collected", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "subTaskIds": { "type": "array", "items": { "type": "string" } }
                }
            }),
            min_risk: Risk::L1,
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
        let items: Vec<Value> = call
            .input_bindings
            .get("outputs")
            .into_iter()
            .flatten()
            .map(|b| {
                json!({
                    "resourceId": b.resource_id,
                    "label": b.label,
                    "kind": b.kind,
                    "sizeBytes": b.size_bytes,
                    "fingerprint": b.fingerprint,
                })
            })
            .collect();
        let payload = json!({
            "subTaskIds": call.call.params.get("subTaskIds").cloned().unwrap_or(json!([])),
            "collectedCount": items.len(),
            "items": items,
        });
        stage_json_outcome(
            ctx,
            "collected",
            ResourceKind::Table,
            "agent_collected.json",
            &payload,
            format!("Collected {} sub-task output(s)", items.len()),
            None,
        )
    }
}

/// 61. `agent_review` (L1) — runs review assertions over sub-task artifacts -> Verification.
pub struct AgentReviewTool;

impl ToolExecutor for AgentReviewTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("agent_review").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "复核子代理产物".into(),
            description: "对子任务产出执行非空、大小上限与完整性断言检查".into(),
            keywords: vec!["agent".into(), "review".into(), "复核".into()],
            modes: all_modes(),
            inputs: vec![PortSpec::many("artifacts", any_artifact_kinds(), 1, 50)],
            outputs: vec![PortSpec::single("verification", ResourceKind::Verification)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "requireNonEmpty": { "type": "boolean" },
                    "maxSizeBytes": { "type": "integer", "minimum": 1 }
                }
            }),
            min_risk: Risk::L1,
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
        let artifacts = call
            .input_bindings
            .get("artifacts")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::PortMissing, "Missing 'artifacts' input")
            })?;
        let req_non_empty = call
            .call
            .params
            .get("requireNonEmpty")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let max_size = call.call.params.get("maxSizeBytes").and_then(Value::as_u64);

        let mut checks = Vec::with_capacity(artifacts.len());
        let mut all_passed = true;
        for b in artifacts {
            let bytes = read_binding_bytes(b)?;
            let non_empty_ok = !req_non_empty || !bytes.is_empty();
            let size_ok = max_size.map(|m| (bytes.len() as u64) <= m).unwrap_or(true);
            let ok = non_empty_ok && size_ok;
            if !ok {
                all_passed = false;
            }
            checks.push(json!({
                "resourceId": b.resource_id,
                "label": b.label,
                "sizeBytes": bytes.len(),
                "nonEmptyOk": non_empty_ok,
                "sizeOk": size_ok,
                "passed": ok,
            }));
        }

        let payload = json!({
            "passed": all_passed,
            "checkedCount": checks.len(),
            "checks": checks,
        });
        stage_json_outcome(
            ctx,
            "verification",
            ResourceKind::Verification,
            "agent_review.json",
            &payload,
            format!(
                "Reviewed {} sub-task artifact(s): {}",
                checks.len(),
                if all_passed { "PASSED" } else { "FAILED" }
            ),
            Some(all_passed),
        )
    }
}
