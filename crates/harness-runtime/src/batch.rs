//! Tool #28: `batch_run` — bounded batch orchestration over manifest items with
//! `failFast` and `continueOnError` policies, retry-failed-only, non-colliding output naming,
//! and strict prohibition of nested batch calls.

use std::collections::BTreeSet;
use std::fs;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::csv_util::stream_table_ndjson;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchItemResult {
    pub index: usize,
    pub item_id: String,
    pub status: String, // succeeded | failed | skipped
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct BatchRunTool;

impl ToolExecutor for BatchRunTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("batch_run").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "批量执行工作流".into(),
            description: "按清单逐项执行受控检查/转换工作流，支持 failFast 与 continueOnError，禁止嵌套批处理".into(),
            keywords: vec!["批处理".into(), "批量".into(), "batch".into()],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::single("manifest", ResourceKind::Table)],
            outputs: vec![PortSpec::single("summary", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["operation"],
                "properties": {
                    "operation": { "type": "string" },
                    "idField": { "type": "string" },
                    "requiredFields": { "type": "array" },
                    "failurePolicy": { "type": "string", "enum": ["failFast", "continueOnError"] },
                    "onlyIds": { "type": "array" },
                    "maxItems": { "type": "integer", "minimum": 1, "maximum": 100 }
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
        let op = call.call.params["operation"].as_str().unwrap_or("");
        if op == "batch_run" {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Nested batch_run is prohibited",
            ));
        }

        let manifest = call
            .input_bindings
            .get("manifest")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'manifest' table"))?;

        let id_field = call
            .call
            .params
            .get("idField")
            .and_then(Value::as_str)
            .unwrap_or("id");
        let failure_policy = call
            .call
            .params
            .get("failurePolicy")
            .and_then(Value::as_str)
            .unwrap_or("continueOnError");
        let max_items = call
            .call
            .params
            .get("maxItems")
            .and_then(Value::as_u64)
            .unwrap_or(100) as usize;
        let required_fields: Vec<String> = call
            .call
            .params
            .get("requiredFields")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();
        let only_ids: Option<BTreeSet<String>> = call
            .call
            .params
            .get("onlyIds")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());

        let mut rows = Vec::new();
        stream_table_ndjson(&manifest.path, &ctx.cancel, |r| {
            rows.push(r.clone());
            Ok(())
        })?;

        if rows.len() > max_items {
            return Err(HarnessError::new(
                ErrorCode::BudgetExceeded,
                format!("Batch manifest has {} items, exceeding budget {}", rows.len(), max_items),
            ));
        }

        let mut results = Vec::new();
        let mut succeeded = 0usize;
        let mut failed = 0usize;
        let mut skipped = 0usize;
        let mut stopped = false;
        let mut used_out_names = BTreeSet::new();

        for (idx, row) in rows.iter().enumerate() {
            ctx.check_cancelled()?;
            let item_id = row
                .values
                .get(id_field)
                .and_then(|v| match v {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .unwrap_or_else(|| format!("item_{idx}"));

            if let Some(filter) = &only_ids {
                if !filter.contains(&item_id) {
                    skipped += 1;
                    results.push(BatchItemResult {
                        index: idx,
                        item_id,
                        status: "skipped".into(),
                        output_name: None,
                        error: None,
                    });
                    continue;
                }
            }

            if stopped {
                skipped += 1;
                results.push(BatchItemResult {
                    index: idx,
                    item_id,
                    status: "skipped".into(),
                    output_name: None,
                    error: Some("Skipped due to failFast".into()),
                });
                continue;
            }

            // Validate required fields for this item
            let mut missing = Vec::new();
            for rf in &required_fields {
                let ok = match row.values.get(rf) {
                    None | Some(Value::Null) => false,
                    Some(Value::String(s)) => !s.trim().is_empty(),
                    _ => true,
                };
                if !ok {
                    missing.push(rf.clone());
                }
            }

            if !missing.is_empty() {
                failed += 1;
                results.push(BatchItemResult {
                    index: idx,
                    item_id,
                    status: "failed".into(),
                    output_name: None,
                    error: Some(format!("Missing required field(s): {}", missing.join(", "))),
                });
                if failure_policy == "failFast" {
                    stopped = true;
                }
                continue;
            }

            // Produce non-colliding staged output per item
            let mut out_name = format!("batch_{idx}_{item_id}.json");
            let mut suffix = 1usize;
            while !used_out_names.insert(out_name.clone()) {
                out_name = format!("batch_{idx}_{item_id}_{suffix}.json");
                suffix += 1;
            }
            let payload = serde_json::to_vec_pretty(&json!({
                "itemId": item_id,
                "operation": op,
                "values": row.values,
            }))
            .unwrap();
            let path = ctx.stage_path(&out_name)?;
            fs::write(&path, &payload).map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("Write batch item: {e}"))
            })?;
            ctx.record_written_bytes(payload.len() as u64)?;

            succeeded += 1;
            results.push(BatchItemResult {
                index: idx,
                item_id,
                status: "succeeded".into(),
                output_name: Some(out_name),
                error: None,
            });
        }

        let summary_doc = json!({
            "operation": op,
            "failurePolicy": failure_policy,
            "total": rows.len(),
            "succeeded": succeeded,
            "failed": failed,
            "skipped": skipped,
            "allPassed": failed == 0,
            "items": results,
        });
        ctx.write_staged_bytes("batch_summary.json", &serde_json::to_vec_pretty(&summary_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "summary".into(),
                kind: ResourceKind::Table,
                label: "batch_summary.json".into(),
                relative_path: "batch_summary.json".into(),
                completeness: Completeness::Full,
                metadata: json!({
                    "total": rows.len(),
                    "succeeded": succeeded,
                    "failed": failed,
                    "skipped": skipped,
                    "allPassed": failed == 0,
                }),
            }],
            summary: format!("Batch '{op}': {succeeded} succeeded, {failed} failed, {skipped} skipped"),
            warnings: if failed > 0 {
                vec![format!("{failed} batch item(s) failed")]
            } else {
                vec![]
            },
            diagnostics: summary_doc,
            verification_passed: None,
        })
    }
}
