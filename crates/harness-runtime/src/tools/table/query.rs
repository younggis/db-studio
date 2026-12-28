//! Tool #12: `table_query` — structured full-scan filter, projection, groupBy/aggregate, sort, and limit.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde::Deserialize;
use serde_json::{json, Number, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::csv_util::{stream_table_ndjson, TableRow};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WhereClause {
    field: String,
    op: String,
    #[serde(default)]
    value: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AggregateSpec {
    #[serde(default)]
    field: Option<String>,
    op: String,
    #[serde(rename = "as")]
    alias: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrderBySpec {
    field: String,
    #[serde(default)]
    desc: bool,
}

pub struct TableQueryTool;

impl ToolExecutor for TableQueryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_query").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "表格结构化查询".into(),
            description: "对全量表格执行确定性筛选、分组聚合、排序与字段投影（无任意 SQL）".into(),
            keywords: vec![
                "查询".into(),
                "筛选".into(),
                "聚合".into(),
                "排序".into(),
                "query".into(),
                "filter".into(),
                "group".into(),
            ],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![PortSpec::single("table", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "select": { "type": "array" },
                    "where": { "type": "array" },
                    "groupBy": { "type": "array" },
                    "aggregates": { "type": "array" },
                    "orderBy": { "type": "array" },
                    "limit": { "type": "integer", "minimum": 1 }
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

        let select_cols: Option<Vec<String>> = call
            .call
            .params
            .get("select")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            });

        let where_clauses: Vec<WhereClause> = match call.call.params.get("where") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid 'where' clause: {e}"))
            })?,
            None => vec![],
        };

        let group_by: Vec<String> = call
            .call
            .params
            .get("groupBy")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();

        let aggregates: Vec<AggregateSpec> = match call.call.params.get("aggregates") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Invalid 'aggregates' spec: {e}"),
                )
            })?,
            None => vec![],
        };

        let order_by: Vec<OrderBySpec> = match call.call.params.get("orderBy") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Invalid 'orderBy' spec: {e}"),
                )
            })?,
            None => vec![],
        };

        let limit = call
            .call
            .params
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| v as usize);

        // Validate operators upfront
        for clause in &where_clauses {
            match clause.op.as_str() {
                "eq" | "ne" | "gt" | "gte" | "lt" | "lte" | "contains" | "isNull" | "isNotNull" => {}
                other => {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Unsupported filter op '{other}'"),
                    ));
                }
            }
        }
        for agg in &aggregates {
            match agg.op.as_str() {
                "count" | "sum" | "avg" | "min" | "max" => {}
                other => {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Unsupported aggregate op '{other}'"),
                    ));
                }
            }
            if agg.op != "count" && agg.field.is_none() {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Aggregate '{}' requires 'field'", agg.op),
                ));
            }
        }

        let mut filtered_rows: Vec<TableRow> = Vec::new();
        let mut scanned_rows = 0u64;
        let input_columns = stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            scanned_rows += 1;
            if matches_all(row, &where_clauses)? {
                filtered_rows.push(row.clone());
            }
            Ok(())
        })?;

        // Validate referenced input fields
        for clause in &where_clauses {
            if !input_columns.contains(&clause.field) {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Filter field '{}' does not exist in table", clause.field),
                ));
            }
        }
        for g in &group_by {
            if !input_columns.contains(g) {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("GroupBy field '{g}' does not exist in table"),
                ));
            }
        }
        for agg in &aggregates {
            if let Some(f) = &agg.field {
                if f != "*" && !input_columns.contains(f) {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Aggregate field '{f}' does not exist in table"),
                    ));
                }
            }
        }

        let (mut result_columns, mut result_rows): (Vec<String>, Vec<BTreeMap<String, Value>>) =
            if !group_by.is_empty() || !aggregates.is_empty() {
                compute_grouped(&filtered_rows, &group_by, &aggregates)?
            } else {
                let cols = match &select_cols {
                    Some(sel) => {
                        for c in sel {
                            if !input_columns.contains(c) {
                                return Err(HarnessError::new(
                                    ErrorCode::InvalidParams,
                                    format!("Selected column '{c}' does not exist in table"),
                                ));
                            }
                        }
                        sel.clone()
                    }
                    None => input_columns.clone(),
                };
                let rows = filtered_rows
                    .into_iter()
                    .map(|r| {
                        let mut m = BTreeMap::new();
                        for c in &cols {
                            m.insert(c.clone(), r.values.get(c).cloned().unwrap_or(Value::Null));
                        }
                        m
                    })
                    .collect();
                (cols, rows)
            };

        // Optional select projection on top of grouped results
        if (!group_by.is_empty() || !aggregates.is_empty()) && select_cols.is_some() {
            let sel = select_cols.as_ref().unwrap();
            for c in sel {
                if !result_columns.contains(c) {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Selected column '{c}' not present in grouped output"),
                    ));
                }
            }
            result_columns = sel.clone();
            for row in &mut result_rows {
                row.retain(|k, _| result_columns.contains(k));
            }
        }

        // OrderBy
        if !order_by.is_empty() {
            for spec in &order_by {
                if !result_columns.contains(&spec.field) {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("OrderBy field '{}' not present in output", spec.field),
                    ));
                }
            }
            result_rows.sort_by(|a, b| {
                for spec in &order_by {
                    let va = a.get(&spec.field).unwrap_or(&Value::Null);
                    let vb = b.get(&spec.field).unwrap_or(&Value::Null);
                    let ord = compare_values(va, vb);
                    if ord != Ordering::Equal {
                        return if spec.desc { ord.reverse() } else { ord };
                    }
                }
                Ordering::Equal
            });
        }

        let total_before_limit = result_rows.len();
        let mut truncated = false;
        if let Some(lim) = limit {
            if result_rows.len() > lim {
                result_rows.truncate(lim);
                truncated = true;
            }
        }

        let completeness = if truncated {
            Completeness::Partial
        } else {
            Completeness::Full
        };

        let out_name = "table.ndjson";
        let out_path = ctx.stage_path(out_name)?;
        let bytes_written = write_query_table(&out_path, &result_columns, &result_rows)?;
        ctx.record_written_bytes(bytes_written)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "table".into(),
                kind: ResourceKind::Table,
                label: "query_result.ndjson".into(),
                relative_path: out_name.into(),
                completeness,
                metadata: json!({
                    "columns": result_columns,
                    "rowCount": result_rows.len(),
                    "scannedRows": scanned_rows,
                    "totalBeforeLimit": total_before_limit,
                    "truncated": truncated,
                    "sizeBytes": bytes_written,
                }),
            }],
            summary: format!(
                "Queried {} rows -> {} output rows",
                scanned_rows,
                result_rows.len()
            ),
            warnings: vec![],
            diagnostics: json!({
                "scannedRows": scanned_rows,
                "outputRows": result_rows.len(),
                "truncated": truncated,
            }),
            verification_passed: None,
        })
    }
}

fn matches_all(row: &TableRow, clauses: &[WhereClause]) -> Result<bool, HarnessError> {
    for clause in clauses {
        let cell = row.values.get(&clause.field).unwrap_or(&Value::Null);
        let ok = match clause.op.as_str() {
            "isNull" => cell.is_null(),
            "isNotNull" => !cell.is_null(),
            "eq" => {
                let target = clause.value.as_ref().unwrap_or(&Value::Null);
                values_equal(cell, target)
            }
            "ne" => {
                let target = clause.value.as_ref().unwrap_or(&Value::Null);
                !values_equal(cell, target)
            }
            "gt" => {
                let target = clause.value.as_ref().unwrap_or(&Value::Null);
                !cell.is_null() && !target.is_null() && compare_values(cell, target) == Ordering::Greater
            }
            "gte" => {
                let target = clause.value.as_ref().unwrap_or(&Value::Null);
                !cell.is_null()
                    && !target.is_null()
                    && matches!(compare_values(cell, target), Ordering::Greater | Ordering::Equal)
            }
            "lt" => {
                let target = clause.value.as_ref().unwrap_or(&Value::Null);
                !cell.is_null() && !target.is_null() && compare_values(cell, target) == Ordering::Less
            }
            "lte" => {
                let target = clause.value.as_ref().unwrap_or(&Value::Null);
                !cell.is_null()
                    && !target.is_null()
                    && matches!(compare_values(cell, target), Ordering::Less | Ordering::Equal)
            }
            "contains" => {
                let needle = clause
                    .value
                    .as_ref()
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        HarnessError::new(
                            ErrorCode::InvalidParams,
                            "'contains' filter requires a string 'value'",
                        )
                    })?;
                match cell {
                    Value::String(s) => s.contains(needle),
                    Value::Null => false,
                    other => other.to_string().contains(needle),
                }
            }
            _ => false,
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(na), Value::Number(nb)) => {
            if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                (fa - fb).abs() < 1e-12
            } else {
                na == nb
            }
        }
        _ => a == b,
    }
}

fn compare_values(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Greater, // nulls sort last
        (_, Value::Null) => Ordering::Less,
        (Value::Number(na), Value::Number(nb)) => {
            let fa = na.as_f64().unwrap_or(0.0);
            let fb = nb.as_f64().unwrap_or(0.0);
            fa.partial_cmp(&fb).unwrap_or(Ordering::Equal)
        }
        (Value::String(sa), Value::String(sb)) => sa.cmp(sb),
        (Value::Bool(ba), Value::Bool(bb)) => ba.cmp(bb),
        _ => a.to_string().cmp(&b.to_string()),
    }
}

fn encode_group_key(row: &TableRow, group_by: &[String]) -> String {
    let tuple: Vec<Value> = group_by
        .iter()
        .map(|f| row.values.get(f).cloned().unwrap_or(Value::Null))
        .collect();
    serde_json::to_string(&tuple).unwrap()
}

fn compute_grouped(
    rows: &[TableRow],
    group_by: &[String],
    aggregates: &[AggregateSpec],
) -> Result<(Vec<String>, Vec<BTreeMap<String, Value>>), HarnessError> {
    let mut groups: BTreeMap<String, Vec<&TableRow>> = BTreeMap::new();
    if group_by.is_empty() {
        groups.insert("[]".to_string(), rows.iter().collect());
    } else {
        for r in rows {
            let key = encode_group_key(r, group_by);
            groups.entry(key).or_default().push(r);
        }
    }

    let mut columns = group_by.to_vec();
    for agg in aggregates {
        columns.push(agg.alias.clone());
    }

    let mut out_rows = Vec::with_capacity(groups.len());
    for (_key, group_rows) in groups {
        let mut out = BTreeMap::new();
        if let Some(first) = group_rows.first() {
            for g in group_by {
                out.insert(g.clone(), first.values.get(g).cloned().unwrap_or(Value::Null));
            }
        }
        for agg in aggregates {
            let val = eval_aggregate(&group_rows, agg);
            out.insert(agg.alias.clone(), val);
        }
        out_rows.push(out);
    }

    Ok((columns, out_rows))
}

fn eval_aggregate(rows: &[&TableRow], agg: &AggregateSpec) -> Value {
    match agg.op.as_str() {
        "count" => {
            let cnt = match agg.field.as_deref() {
                None | Some("*") => rows.len() as u64,
                Some(f) => rows
                    .iter()
                    .filter(|r| r.values.get(f).map(|v| !v.is_null()).unwrap_or(false))
                    .count() as u64,
            };
            json!(cnt)
        }
        "sum" => {
            let f = agg.field.as_deref().unwrap();
            let mut sum = 0.0f64;
            let mut count = 0u64;
            for r in rows {
                if let Some(n) = r.values.get(f).and_then(Value::as_f64) {
                    sum += n;
                    count += 1;
                }
            }
            if count == 0 {
                Value::Null
            } else {
                Number::from_f64(sum).map(Value::Number).unwrap_or(Value::Null)
            }
        }
        "avg" => {
            let f = agg.field.as_deref().unwrap();
            let mut sum = 0.0f64;
            let mut count = 0u64;
            for r in rows {
                if let Some(n) = r.values.get(f).and_then(Value::as_f64) {
                    sum += n;
                    count += 1;
                }
            }
            if count == 0 {
                Value::Null
            } else {
                Number::from_f64(sum / (count as f64))
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            }
        }
        "min" => {
            let f = agg.field.as_deref().unwrap();
            let mut best: Option<&Value> = None;
            for r in rows {
                if let Some(v) = r.values.get(f) {
                    if v.is_null() {
                        continue;
                    }
                    if best.map_or(true, |b| compare_values(v, b) == Ordering::Less) {
                        best = Some(v);
                    }
                }
            }
            best.cloned().unwrap_or(Value::Null)
        }
        "max" => {
            let f = agg.field.as_deref().unwrap();
            let mut best: Option<&Value> = None;
            for r in rows {
                if let Some(v) = r.values.get(f) {
                    if v.is_null() {
                        continue;
                    }
                    if best.map_or(true, |b| compare_values(v, b) == Ordering::Greater) {
                        best = Some(v);
                    }
                }
            }
            best.cloned().unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

fn write_query_table(
    path: &std::path::Path,
    columns: &[String],
    rows: &[BTreeMap<String, Value>],
) -> Result<u64, HarnessError> {
    let f = File::create(path).map_err(|e| {
        HarnessError::new(
            ErrorCode::InternalError,
            format!("Failed to create query table artifact: {e}"),
        )
    })?;
    let mut writer = BufWriter::with_capacity(64 * 1024, f);
    let header_line = serde_json::to_string(&json!({
        "__tableHeader": true,
        "columns": columns,
        "textColumns": [],
        "sourceFormat": "table_query",
    }))
    .unwrap();
    writeln!(writer, "{header_line}").map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Write header failed: {e}"))
    })?;
    let mut total_bytes = (header_line.len() + 1) as u64;

    for (idx, values) in rows.iter().enumerate() {
        let row = TableRow {
            source_row: (idx + 1) as u64,
            values: values.clone(),
        };
        let line = serde_json::to_string(&row).unwrap();
        writeln!(writer, "{line}").map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Write row failed: {e}"))
        })?;
        total_bytes += (line.len() + 1) as u64;
    }

    writer.flush().map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Flush table failed: {e}"))
    })?;
    Ok(total_bytes)
}
