//! Tool #13: `table_join` — full-scan structured join with explicit null/duplicate key
//! issue reporting and output blowup protection.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::csv_util::{stream_table_ndjson, TableRow};

pub struct TableJoinTool;

impl ToolExecutor for TableJoinTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_join").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "双表连接".into(),
            description: "按键执行 inner/left/right/full 连接，显式记录空键与重复键问题并限制结果膨胀".into(),
            keywords: vec!["连接".into(), "join".into(), "表格".into()],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("left", ResourceKind::Table),
                PortSpec::single("right", ResourceKind::Table),
            ],
            outputs: vec![
                PortSpec::single("table", ResourceKind::Table),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["leftKeys", "rightKeys"],
                "properties": {
                    "leftKeys": { "type": "array" },
                    "rightKeys": { "type": "array" },
                    "joinType": { "type": "string", "enum": ["inner", "left", "right", "full"] },
                    "maxOutputRows": { "type": "integer", "minimum": 1 },
                    "rightPrefix": { "type": "string" }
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
        let left_b = call
            .input_bindings
            .get("left")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'left' table"))?;
        let right_b = call
            .input_bindings
            .get("right")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'right' table"))?;

        let left_keys = parse_str_array(call.call.params.get("leftKeys"))?;
        let right_keys = parse_str_array(call.call.params.get("rightKeys"))?;
        if left_keys.is_empty() || left_keys.len() != right_keys.len() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "leftKeys and rightKeys must be non-empty and have equal length",
            ));
        }

        let join_type = call
            .call
            .params
            .get("joinType")
            .and_then(Value::as_str)
            .unwrap_or("left");
        let max_out = call
            .call
            .params
            .get("maxOutputRows")
            .and_then(Value::as_u64)
            .unwrap_or(200_000) as usize;
        let right_prefix = call
            .call
            .params
            .get("rightPrefix")
            .and_then(Value::as_str)
            .unwrap_or("right_");

        let mut left_rows = Vec::new();
        let left_cols = stream_table_ndjson(&left_b.path, &ctx.cancel, |r| {
            left_rows.push(r.clone());
            Ok(())
        })?;
        let mut right_rows = Vec::new();
        let right_cols = stream_table_ndjson(&right_b.path, &ctx.cancel, |r| {
            right_rows.push(r.clone());
            Ok(())
        })?;

        let mut issues = Vec::new();
        let mut right_index: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (ri, rr) in right_rows.iter().enumerate() {
            match extract_composite_key(&rr.values, &right_keys) {
                Some(k) => right_index.entry(k).or_default().push(ri),
                None => issues.push(json!({
                    "side": "right",
                    "sourceRow": rr.source_row,
                    "issueType": "null_join_key",
                })),
            }
        }
        for (k, idxs) in &right_index {
            if idxs.len() > 1 {
                issues.push(json!({
                    "side": "right",
                    "key": k,
                    "count": idxs.len(),
                    "issueType": "duplicate_join_key",
                }));
            }
        }

        let mut out_cols = left_cols.clone();
        let left_col_set: BTreeSet<String> = left_cols.iter().cloned().collect();
        let right_col_map: Vec<(String, String)> = right_cols
            .iter()
            .map(|c| {
                let target = if left_col_set.contains(c) {
                    format!("{right_prefix}{c}")
                } else {
                    c.clone()
                };
                out_cols.push(target.clone());
                (c.clone(), target)
            })
            .collect();

        let out_path = ctx.stage_path("joined.ndjson")?;
        let mut w = BufWriter::new(File::create(&out_path).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("create joined: {e}"))
        })?);
        writeln!(
            w,
            "{}",
            json!({ "__tableHeader": true, "columns": out_cols, "sourceFormat": "table_join" })
        )
        .ok();

        let mut matched_right = BTreeSet::new();
        let mut out_count = 0usize;

        for lr in &left_rows {
            if out_count % 512 == 0 {
                ctx.check_cancelled()?;
            }
            let key_opt = extract_composite_key(&lr.values, &left_keys);
            let matches = match &key_opt {
                Some(k) => right_index.get(k).map(|v| v.as_slice()).unwrap_or(&[]),
                None => {
                    issues.push(json!({
                        "side": "left",
                        "sourceRow": lr.source_row,
                        "issueType": "null_join_key",
                    }));
                    &[]
                }
            };

            if matches.is_empty() {
                if join_type == "left" || join_type == "full" {
                    out_count += 1;
                    if out_count > max_out {
                        return Err(HarnessError::new(
                            ErrorCode::BudgetExceeded,
                            format!("table_join exceeded maxOutputRows={max_out}"),
                        ));
                    }
                    let mut vals = lr.values.clone();
                    for (_, dst) in &right_col_map {
                        vals.insert(dst.clone(), Value::Null);
                    }
                    let row = TableRow {
                        source_row: out_count as u64,
                        values: vals,
                    };
                    writeln!(w, "{}", serde_json::to_string(&row).unwrap()).ok();
                }
            } else {
                for &ri in matches {
                    matched_right.insert(ri);
                    out_count += 1;
                    if out_count > max_out {
                        return Err(HarnessError::new(
                            ErrorCode::BudgetExceeded,
                            format!("table_join exceeded maxOutputRows={max_out}"),
                        ));
                    }
                    let mut vals = lr.values.clone();
                    let rr = &right_rows[ri];
                    for (src, dst) in &right_col_map {
                        vals.insert(
                            dst.clone(),
                            rr.values.get(src).cloned().unwrap_or(Value::Null),
                        );
                    }
                    let row = TableRow {
                        source_row: out_count as u64,
                        values: vals,
                    };
                    writeln!(w, "{}", serde_json::to_string(&row).unwrap()).ok();
                }
            }
        }

        if join_type == "right" || join_type == "full" {
            for (ri, rr) in right_rows.iter().enumerate() {
                if matched_right.contains(&ri) {
                    continue;
                }
                out_count += 1;
                if out_count > max_out {
                    return Err(HarnessError::new(
                        ErrorCode::BudgetExceeded,
                        format!("table_join exceeded maxOutputRows={max_out}"),
                    ));
                }
                let mut vals = BTreeMap::new();
                for lc in &left_cols {
                    vals.insert(lc.clone(), Value::Null);
                }
                for (src, dst) in &right_col_map {
                    vals.insert(
                        dst.clone(),
                        rr.values.get(src).cloned().unwrap_or(Value::Null),
                    );
                }
                let row = TableRow {
                    source_row: out_count as u64,
                    values: vals,
                };
                writeln!(w, "{}", serde_json::to_string(&row).unwrap()).ok();
            }
        }
        w.flush().ok();

        let issue_doc = json!({
            "ruleVersion": 1,
            "issueCount": issues.len(),
            "issues": issues,
        });
        ctx.write_staged_bytes("join_issues.json", &serde_json::to_vec_pretty(&issue_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "table".into(),
                    kind: ResourceKind::Table,
                    label: "joined.ndjson".into(),
                    relative_path: "joined.ndjson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "columns": out_cols,
                        "rowCount": out_count,
                        "joinType": join_type,
                    }),
                },
                StagedOutput {
                    port: "issues".into(),
                    kind: ResourceKind::IssueSet,
                    label: "join_issues.json".into(),
                    relative_path: "join_issues.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "issueCount": issues.len() }),
                },
            ],
            summary: format!("Joined tables ({join_type}) -> {out_count} rows, {} issue(s)", issues.len()),
            warnings: vec![],
            diagnostics: json!({ "rowCount": out_count, "issueCount": issues.len() }),
            verification_passed: None,
        })
    }
}

pub(crate) fn parse_str_array(v: Option<&Value>) -> Result<Vec<String>, HarnessError> {
    let arr = v
        .and_then(Value::as_array)
        .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Expected string array"))?;
    Ok(arr
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect())
}

pub(crate) fn extract_composite_key(
    values: &BTreeMap<String, Value>,
    keys: &[String],
) -> Option<String> {
    let mut parts = Vec::with_capacity(keys.len());
    for k in keys {
        match values.get(k) {
            None | Some(Value::Null) => return None,
            Some(Value::String(s)) if s.is_empty() => return None,
            Some(Value::String(s)) => parts.push(format!("s:{s}")),
            Some(other) => parts.push(format!("v:{other}")),
        }
    }
    Some(parts.join("\u{001f}"))
}
