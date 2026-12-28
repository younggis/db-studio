//! Tool #14: `table_compare` — full-scan deterministic table diff by primary key(s)
//! with numeric tolerance, ambiguity reporting for duplicate/null keys (never first-match!),
//! and strict accounting invariants: matched + unmatched + ambiguous == sideTotal.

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
use crate::tools::table::join::{extract_composite_key, parse_str_array};

pub struct TableCompareTool;

impl ToolExecutor for TableCompareTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_compare").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "双表差异对比".into(),
            description: "按主键与数值容差对比前后两张完整表，重复键与空键列为歧义问题集，禁止首条匹配".into(),
            keywords: vec!["对比".into(), "差异".into(), "compare".into(), "diff".into()],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("before", ResourceKind::Table),
                PortSpec::single("after", ResourceKind::Table),
            ],
            outputs: vec![
                PortSpec::single("changes", ResourceKind::Table),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["keys"],
                "properties": {
                    "keys": { "type": "array" },
                    "compareFields": { "type": "array" },
                    "numericTolerance": { "type": "number", "minimum": 0 }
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
        let before_b = call
            .input_bindings
            .get("before")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'before' table"))?;
        let after_b = call
            .input_bindings
            .get("after")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'after' table"))?;

        let keys = parse_str_array(call.call.params.get("keys"))?;
        if keys.is_empty() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "keys must contain at least one key column",
            ));
        }
        let tol = call
            .call
            .params
            .get("numericTolerance")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);

        let mut before_rows = Vec::new();
        let before_cols = stream_table_ndjson(&before_b.path, &ctx.cancel, |r| {
            before_rows.push(r.clone());
            Ok(())
        })?;
        let mut after_rows = Vec::new();
        let after_cols = stream_table_ndjson(&after_b.path, &ctx.cancel, |r| {
            after_rows.push(r.clone());
            Ok(())
        })?;

        let compare_fields: Vec<String> = match call.call.params.get("compareFields") {
            Some(v) => parse_str_array(Some(v))?,
            None => {
                let mut all: BTreeSet<String> = before_cols.into_iter().chain(after_cols).collect();
                for k in &keys {
                    all.remove(k);
                }
                all.into_iter().collect()
            }
        };

        let mut issues = Vec::new();
        let (before_unique, before_ambiguous) =
            index_unique_rows(&before_rows, &keys, "before", &mut issues);
        let (after_unique, after_ambiguous) =
            index_unique_rows(&after_rows, &keys, "after", &mut issues);

        let all_keys: BTreeSet<String> = before_unique
            .keys()
            .chain(after_unique.keys())
            .cloned()
            .collect();

        let out_path = ctx.stage_path("changes.ndjson")?;
        let mut w = BufWriter::new(File::create(&out_path).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("create changes: {e}"))
        })?);
        writeln!(
            w,
            "{}",
            json!({ "__tableHeader": true, "columns": ["key", "changeType", "diffs"], "sourceFormat": "table_compare" })
        )
        .ok();

        let (mut before_matched, mut before_unmatched) = (0u64, 0u64);
        let (mut after_matched, mut after_unmatched) = (0u64, 0u64);
        let (mut added, mut deleted, mut modified, mut unchanged) = (0u64, 0u64, 0u64, 0u64);
        let mut row_idx = 0u64;

        for k in all_keys {
            match (before_unique.get(&k), after_unique.get(&k)) {
                (Some(br), Some(ar)) => {
                    before_matched += 1;
                    after_matched += 1;
                    let mut diffs = serde_json::Map::new();
                    for f in &compare_fields {
                        let bv = br.values.get(f).cloned().unwrap_or(Value::Null);
                        let av = ar.values.get(f).cloned().unwrap_or(Value::Null);
                        if !values_equal_with_tol(&bv, &av, tol) {
                            diffs.insert(f.clone(), json!({ "before": bv, "after": av }));
                        }
                    }
                    if diffs.is_empty() {
                        unchanged += 1;
                    } else {
                        modified += 1;
                        row_idx += 1;
                        let mut vals = BTreeMap::new();
                        vals.insert("key".into(), Value::String(k));
                        vals.insert("changeType".into(), json!("modified"));
                        vals.insert("diffs".into(), Value::Object(diffs));
                        writeln!(
                            w,
                            "{}",
                            serde_json::to_string(&TableRow {
                                source_row: row_idx,
                                values: vals
                            })
                            .unwrap()
                        )
                        .ok();
                    }
                }
                (Some(br), None) => {
                    before_unmatched += 1;
                    deleted += 1;
                    row_idx += 1;
                    let mut vals = BTreeMap::new();
                    vals.insert("key".into(), Value::String(k));
                    vals.insert("changeType".into(), json!("deleted"));
                    vals.insert("diffs".into(), json!({ "before": br.values }));
                    writeln!(
                        w,
                        "{}",
                        serde_json::to_string(&TableRow {
                            source_row: row_idx,
                            values: vals
                        })
                        .unwrap()
                    )
                    .ok();
                }
                (None, Some(ar)) => {
                    after_unmatched += 1;
                    added += 1;
                    row_idx += 1;
                    let mut vals = BTreeMap::new();
                    vals.insert("key".into(), Value::String(k));
                    vals.insert("changeType".into(), json!("added"));
                    vals.insert("diffs".into(), json!({ "after": ar.values }));
                    writeln!(
                        w,
                        "{}",
                        serde_json::to_string(&TableRow {
                            source_row: row_idx,
                            values: vals
                        })
                        .unwrap()
                    )
                    .ok();
                }
                (None, None) => {}
            }
        }
        w.flush().ok();

        let meta = json!({
            "beforeTotal": before_rows.len(),
            "beforeMatched": before_matched,
            "beforeUnmatched": before_unmatched,
            "beforeAmbiguous": before_ambiguous,
            "afterTotal": after_rows.len(),
            "afterMatched": after_matched,
            "afterUnmatched": after_unmatched,
            "afterAmbiguous": after_ambiguous,
            "added": added,
            "deleted": deleted,
            "modified": modified,
            "unchanged": unchanged,
        });

        let issue_doc = json!({
            "ruleVersion": 1,
            "issueCount": issues.len(),
            "issues": issues,
        });
        ctx.write_staged_bytes("compare_issues.json", &serde_json::to_vec_pretty(&issue_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "changes".into(),
                    kind: ResourceKind::Table,
                    label: "changes.ndjson".into(),
                    relative_path: "changes.ndjson".into(),
                    completeness: Completeness::Full,
                    metadata: meta.clone(),
                },
                StagedOutput {
                    port: "issues".into(),
                    kind: ResourceKind::IssueSet,
                    label: "compare_issues.json".into(),
                    relative_path: "compare_issues.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "issueCount": issues.len() }),
                },
            ],
            summary: format!(
                "Compared tables: +{added}, -{deleted}, ~{modified}, ={unchanged}, {} ambiguity issue(s)",
                issues.len()
            ),
            warnings: vec![],
            diagnostics: meta,
            verification_passed: None,
        })
    }
}

fn index_unique_rows<'a>(
    rows: &'a [TableRow],
    keys: &[String],
    side: &str,
    issues: &mut Vec<Value>,
) -> (BTreeMap<String, &'a TableRow>, u64) {
    let mut grouped: BTreeMap<String, Vec<&'a TableRow>> = BTreeMap::new();
    let mut ambiguous = 0u64;
    for r in rows {
        match extract_composite_key(&r.values, keys) {
            None => {
                ambiguous += 1;
                issues.push(json!({
                    "side": side,
                    "sourceRow": r.source_row,
                    "issueType": "null_key",
                }));
            }
            Some(k) => grouped.entry(k).or_default().push(r),
        }
    }
    let mut unique = BTreeMap::new();
    for (k, list) in grouped {
        if list.len() > 1 {
            ambiguous += list.len() as u64;
            issues.push(json!({
                "side": side,
                "key": k,
                "sourceRows": list.iter().map(|r| r.source_row).collect::<Vec<_>>(),
                "issueType": "duplicate_key",
            }));
        } else {
            unique.insert(k, list[0]);
        }
    }
    (unique, ambiguous)
}

fn values_equal_with_tol(a: &Value, b: &Value, tol: f64) -> bool {
    if a == b {
        return true;
    }
    if let (Some(fa), Some(fb)) = (a.as_f64(), b.as_f64()) {
        return (fa - fb).abs() <= tol;
    }
    false
}
