//! Tool #11: `table_profile` — full-scan table profiling (rowCount, missing per field, types, min/max).

use std::collections::{BTreeMap, BTreeSet};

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
pub struct FieldProfile {
    pub field: String,
    pub missing: u64,
    pub non_null: u64,
    pub inferred_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_number: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_number: Option<f64>,
    pub distinct_count: u64,
    pub distinct_exact: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableProfileReport {
    pub row_count: u64,
    pub completeness: Completeness,
    pub fields: BTreeMap<String, FieldProfile>,
}

pub struct TableProfileTool;

impl ToolExecutor for TableProfileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_profile").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "表格质量画像".into(),
            description: "全量扫描表格，统计总行数、各字段缺失数、推断类型与数值极值".into(),
            keywords: vec![
                "画像".into(),
                "缺失".into(),
                "质检".into(),
                "统计".into(),
                "profile".into(),
            ],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("profile", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "fields": { "type": "array" }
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
        let table = call
            .input_bindings
            .get("table")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'table' input"))?;

        let requested_fields: Option<Vec<String>> = call
            .call
            .params
            .get("fields")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            });

        #[derive(Default)]
        struct Acc {
            missing: u64,
            non_null: u64,
            saw_string: bool,
            saw_number: bool,
            saw_bool: bool,
            min_num: Option<f64>,
            max_num: Option<f64>,
            distinct: BTreeSet<String>,
            distinct_capped: bool,
        }

        const MAX_EXACT_DISTINCT: usize = 10_000;
        let mut row_count = 0u64;
        let mut accs: BTreeMap<String, Acc> = BTreeMap::new();

        let columns = stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            row_count += 1;
            let keys: Vec<String> = match &requested_fields {
                Some(req) => req.clone(),
                None => row.values.keys().cloned().collect(),
            };
            for field in keys {
                let entry = accs.entry(field.clone()).or_default();
                match row.values.get(&field) {
                    None | Some(Value::Null) => {
                        entry.missing += 1;
                    }
                    Some(Value::String(s)) if s.is_empty() => {
                        entry.missing += 1;
                    }
                    Some(val) => {
                        entry.non_null += 1;
                        match val {
                            Value::String(_) => entry.saw_string = true,
                            Value::Number(n) => {
                                entry.saw_number = true;
                                if let Some(f) = n.as_f64() {
                                    entry.min_num = Some(entry.min_num.map_or(f, |m| m.min(f)));
                                    entry.max_num = Some(entry.max_num.map_or(f, |m| m.max(f)));
                                }
                            }
                            Value::Bool(_) => entry.saw_bool = true,
                            _ => entry.saw_string = true,
                        }
                        if !entry.distinct_capped {
                            if entry.distinct.len() < MAX_EXACT_DISTINCT {
                                entry.distinct.insert(val.to_string());
                            } else {
                                entry.distinct_capped = true;
                            }
                        }
                    }
                }
            }
            Ok(())
        })?;

        // Ensure requested fields exist even when row_count == 0
        let target_fields: Vec<String> = match requested_fields {
            Some(req) => {
                for f in &req {
                    if !columns.contains(f) {
                        return Err(HarnessError::new(
                            ErrorCode::InvalidParams,
                            format!("Field '{f}' does not exist in table"),
                        ));
                    }
                }
                req
            }
            None => columns,
        };

        let mut fields = BTreeMap::new();
        for f in target_fields {
            let acc = accs.remove(&f).unwrap_or_default();
            let inferred_type = if acc.saw_string && !acc.saw_number && !acc.saw_bool {
                "string"
            } else if acc.saw_number && !acc.saw_string && !acc.saw_bool {
                "number"
            } else if acc.saw_bool && !acc.saw_string && !acc.saw_number {
                "boolean"
            } else if acc.non_null == 0 {
                "empty"
            } else {
                "mixed"
            };
            fields.insert(
                f.clone(),
                FieldProfile {
                    field: f,
                    missing: acc.missing,
                    non_null: acc.non_null,
                    inferred_type: inferred_type.to_string(),
                    min_number: acc.min_num,
                    max_number: acc.max_num,
                    distinct_count: acc.distinct.len() as u64,
                    distinct_exact: !acc.distinct_capped,
                },
            );
        }

        let report = TableProfileReport {
            row_count,
            completeness: Completeness::Full,
            fields,
        };
        let bytes = serde_json::to_vec_pretty(&report).unwrap();
        let out_name = "profile.json";
        ctx.write_staged_bytes(out_name, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "profile".to_string(),
                kind: ResourceKind::Table,
                label: "profile.json".to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: serde_json::to_value(&report).unwrap(),
            }],
            summary: format!(
                "Profiled {} rows across {} fields",
                report.row_count,
                report.fields.len()
            ),
            warnings: vec![],
            diagnostics: json!({ "rowCount": report.row_count }),
            verification_passed: None,
        })
    }
}
