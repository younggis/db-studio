//! Read-only database tools for Spatial Harness V2:
//! - Tool #16: `db_describe_table` (L1, `db.read`)
//! - Tool #17: `db_query` (L1/L2, `db.read`)
//! - Tool #18: `db_export` (L2, `db.read` + `workspace.stage`, requires complete QueryResult)

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::sync::atomic::Ordering;

use harness_core::{
    BoundCall, Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind,
    RetryPolicy, Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::ports::{DbFilterClause, DbOrderClause, DbStructuredQuery};
use crate::registry::{
    compute_inputs_digest, PreflightContext, PreparedCall, StagedOutcome, StagedOutput,
    StepContext, ToolExecutor, ToolRegistry,
};
use crate::tools::table::csv_util::TableRow;

pub const DEFAULT_PREVIEW_MAX_ROWS: usize = 100;

fn db_read_features() -> BTreeSet<String> {
    ["db.read".to_string()].into_iter().collect()
}

fn require_string_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, HarnessError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Missing or empty required string parameter '{key}'"),
            )
        })
}

fn optional_string_param<'a>(params: &'a Value, key: &str) -> Result<Option<&'a str>, HarnessError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.as_str())),
        _ => Err(HarnessError::new(
            ErrorCode::InvalidParams,
            format!("Parameter '{key}' must be a non-empty string"),
        )),
    }
}

fn parse_structured_query(params: &Value) -> Result<DbStructuredQuery, HarnessError> {
    let connection_id = require_string_param(params, "connectionId")?.to_string();
    let schema = optional_string_param(params, "schema")?.map(String::from);
    let table = require_string_param(params, "table")?.to_string();

    let columns: Vec<String> = match params.get("columns") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| {
                    HarnessError::new(
                        ErrorCode::InvalidParams,
                        "Parameter 'columns' entries must be strings",
                    )
                })?;
                out.push(s.to_string());
            }
            out
        }
        _ => {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Parameter 'columns' must be an array of strings",
            ));
        }
    };

    let filters: Vec<DbFilterClause> = match params.get("filters") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid 'filters': {e}"))
        })?,
    };

    let order_by: Vec<DbOrderClause> = match params.get("orderBy") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid 'orderBy': {e}"))
        })?,
    };

    let limit: Option<usize> = match params.get("limit") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                HarnessError::new(
                    ErrorCode::InvalidParams,
                    "Parameter 'limit' must be a positive integer",
                )
            })?;
            if n == 0 {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    "Parameter 'limit' must be >= 1",
                ));
            }
            Some(n as usize)
        }
    };

    Ok(DbStructuredQuery {
        connection_id,
        schema,
        table,
        columns,
        filters,
        order_by,
        limit,
    })
}

/// Tool #16: `db_describe_table` — describes schema of an authorized database table.
pub struct DbDescribeTableTool;

impl ToolExecutor for DbDescribeTableTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("db_describe_table").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "查看数据库表结构".into(),
            description: "只读获取已授权数据库表的列定义、类型、可空性与主键信息".into(),
            keywords: vec![
                "数据库".into(),
                "表结构".into(),
                "schema".into(),
                "describe".into(),
                "db".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![],
            outputs: vec![PortSpec::single("schema", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["connectionId", "table"],
                "properties": {
                    "connectionId": { "type": "string" },
                    "schema": { "type": "string" },
                    "table": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::DbRead].into_iter().collect(),
            effect: Effect::Read,
            features: db_read_features(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn prepare(
        &self,
        call: &BoundCall,
        ctx: &PreflightContext<'_>,
    ) -> Result<PreparedCall, HarnessError> {
        if ctx.database.is_none() {
            return Err(HarnessError::new(
                ErrorCode::ToolUnavailable,
                "DatabasePort is not configured on this host",
            )
            .with_step(call.step_id.clone()));
        }
        let connection_id = require_string_param(&call.params, "connectionId")?;
        let table = require_string_param(&call.params, "table")?;
        Ok(PreparedCall {
            call: call.clone(),
            input_bindings: ctx.inputs.clone(),
            input_digest: compute_inputs_digest(ctx.inputs),
            summary: format!("Describe table '{table}' on connection '{connection_id}'"),
            estimated_output_bytes: 0,
        })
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
                "DatabasePort is not configured on this host",
            )
            .with_step(ctx.step_id.to_string())
        })?;

        let connection_id = require_string_param(&call.call.params, "connectionId")?;
        let schema = optional_string_param(&call.call.params, "schema")?;
        let table = require_string_param(&call.call.params, "table")?;

        let desc = db.describe_table(ctx.owner, connection_id, schema, table)?;
        let bytes = serde_json::to_vec_pretty(&desc).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Failed to serialize table schema: {e}"),
            )
        })?;
        let out_name = "schema.json";
        ctx.write_staged_bytes(out_name, &bytes)?;

        let col_names: Vec<&str> = desc.columns.iter().map(|c| c.name.as_str()).collect();
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "schema".to_string(),
                kind: ResourceKind::Table,
                label: format!("{table} (schema)"),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "connectionId": desc.connection_id,
                    "schema": desc.schema,
                    "table": desc.table,
                    "columnCount": desc.columns.len(),
                    "columns": col_names,
                    "sizeBytes": bytes.len(),
                }),
            }],
            summary: format!(
                "Described table '{}' ({} columns)",
                desc.table,
                desc.columns.len()
            ),
            warnings: vec![],
            diagnostics: json!({
                "connectionId": desc.connection_id,
                "table": desc.table,
                "columnCount": desc.columns.len(),
            }),
            verification_passed: None,
        })
    }
}

/// Tool #17: `db_query` — read-only structured query (preview or full streaming) to NDJSON QueryResult.
pub struct DbQueryTool;

impl ToolExecutor for DbQueryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("db_query").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "只读数据库查询".into(),
            description: "执行参数化只读查询，支持预览采样（preview）或全量流式读取（full）输出 QueryResult".into(),
            keywords: vec![
                "数据库".into(),
                "查询".into(),
                "query".into(),
                "select".into(),
                "db".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![],
            outputs: vec![PortSpec::single("result", ResourceKind::QueryResult)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["connectionId", "table"],
                "properties": {
                    "connectionId": { "type": "string" },
                    "schema": { "type": "string" },
                    "table": { "type": "string" },
                    "columns": { "type": "array" },
                    "filters": { "type": "array" },
                    "orderBy": { "type": "array" },
                    "limit": { "type": "integer", "minimum": 1 },
                    "mode": { "type": "string", "enum": ["preview", "full"] }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::DbRead].into_iter().collect(),
            effect: Effect::Read,
            features: db_read_features(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn prepare(
        &self,
        call: &BoundCall,
        ctx: &PreflightContext<'_>,
    ) -> Result<PreparedCall, HarnessError> {
        if ctx.database.is_none() {
            return Err(HarnessError::new(
                ErrorCode::ToolUnavailable,
                "DatabasePort is not configured on this host",
            )
            .with_step(call.step_id.clone()));
        }
        let query = parse_structured_query(&call.params)?;
        let mode = call
            .params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("preview");
        Ok(PreparedCall {
            call: call.clone(),
            input_bindings: ctx.inputs.clone(),
            input_digest: compute_inputs_digest(ctx.inputs),
            summary: format!(
                "Query table '{}' on connection '{}' (mode={mode})",
                query.table, query.connection_id
            ),
            estimated_output_bytes: 0,
        })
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
                "DatabasePort is not configured on this host",
            )
            .with_step(ctx.step_id.to_string())
        })?;

        let query = parse_structured_query(&call.call.params)?;
        let mode = call
            .call
            .params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("preview");

        let out_name = "query_result.ndjson";
        let out_path = ctx.stage_path(out_name)?;

        match mode {
            "preview" => {
                let max_rows = query
                    .limit
                    .map(|l| l.min(DEFAULT_PREVIEW_MAX_ROWS))
                    .unwrap_or(DEFAULT_PREVIEW_MAX_ROWS);
                // Pass limit=None to preview_query so truncation reflects the underlying table/filter cardinality
                let mut preview_q = query.clone();
                preview_q.limit = None;

                let batch = db.preview_query(ctx.owner, &preview_q, max_rows, ctx.cancel.clone())?;
                let completeness = if batch.truncated {
                    Completeness::Sample
                } else {
                    Completeness::Full
                };

                let out_file = File::create(&out_path).map_err(|e| {
                    HarnessError::new(
                        ErrorCode::InternalError,
                        format!("Failed to create query result file: {e}"),
                    )
                })?;
                let mut writer = BufWriter::with_capacity(64 * 1024, out_file);

                let header_line = serde_json::to_string(&json!({
                    "__queryResultHeader": true,
                    "connectionId": query.connection_id,
                    "schema": query.schema,
                    "table": query.table,
                    "mode": "preview",
                    "columns": batch.columns,
                    "truncated": batch.truncated,
                    "totalKnown": batch.total_known,
                    "snapshotConsistent": batch.snapshot_consistent,
                }))
                .unwrap();
                writeln!(writer, "{header_line}").map_err(|e| {
                    HarnessError::new(
                        ErrorCode::InternalError,
                        format!("Failed to write query header: {e}"),
                    )
                })?;
                let mut total_bytes = (header_line.len() + 1) as u64;
                ctx.record_written_bytes(total_bytes)?;

                for (idx, row_vals) in batch.rows.iter().enumerate() {
                    if idx % 256 == 0 {
                        ctx.check_cancelled()?;
                    }
                    let mut values = BTreeMap::new();
                    for (col_idx, col_name) in batch.columns.iter().enumerate() {
                        let v = row_vals.get(col_idx).cloned().unwrap_or(Value::Null);
                        values.insert(col_name.clone(), v);
                    }
                    let row = TableRow {
                        source_row: (idx + 1) as u64,
                        values,
                    };
                    let line = serde_json::to_string(&row).unwrap();
                    let line_bytes = (line.len() + 1) as u64;
                    ctx.record_written_bytes(line_bytes)?;
                    writeln!(writer, "{line}").map_err(|e| {
                        HarnessError::new(
                            ErrorCode::InternalError,
                            format!("Failed to write query row: {e}"),
                        )
                    })?;
                    total_bytes += line_bytes;
                }
                writer.flush().map_err(|e| {
                    HarnessError::new(
                        ErrorCode::InternalError,
                        format!("Failed to flush query result: {e}"),
                    )
                })?;

                let row_count = batch.rows.len() as u64;
                let mut warnings = Vec::new();
                if batch.truncated {
                    warnings.push(format!(
                        "Preview result truncated to {row_count} rows (totalKnown={:?}); re-run with mode='full' for complete export",
                        batch.total_known
                    ));
                }

                Ok(StagedOutcome {
                    outputs: vec![StagedOutput {
                        port: "result".to_string(),
                        kind: ResourceKind::QueryResult,
                        label: format!("{} (preview)", query.table),
                        relative_path: out_name.to_string(),
                        completeness,
                        metadata: json!({
                            "connectionId": query.connection_id,
                            "schema": query.schema,
                            "table": query.table,
                            "mode": "preview",
                            "columns": batch.columns,
                            "rowCount": row_count,
                            "truncated": batch.truncated,
                            "totalKnown": batch.total_known,
                            "snapshotConsistent": batch.snapshot_consistent,
                            "sizeBytes": total_bytes,
                        }),
                    }],
                    summary: format!(
                        "Previewed {} rows from '{}' (truncated={})",
                        row_count, query.table, batch.truncated
                    ),
                    warnings,
                    diagnostics: json!({
                        "mode": "preview",
                        "rowCount": row_count,
                        "truncated": batch.truncated,
                        "totalKnown": batch.total_known,
                    }),
                    verification_passed: None,
                })
            }
            "full" => {
                if !db.supports_streaming(&query.connection_id) {
                    return Err(HarnessError::new(
                        ErrorCode::ToolUnavailable,
                        format!(
                            "Connection '{}' does not support full streaming queries",
                            query.connection_id
                        ),
                    )
                    .with_step(ctx.step_id.to_string()));
                }

                let out_file = File::create(&out_path).map_err(|e| {
                    HarnessError::new(
                        ErrorCode::InternalError,
                        format!("Failed to create query result file: {e}"),
                    )
                })?;
                let mut writer = BufWriter::with_capacity(64 * 1024, out_file);
                let mut header_written = false;
                let mut columns_captured: Vec<String> = Vec::new();
                let mut written_rows: u64 = 0;
                let mut total_bytes: u64 = 0;
                let max_output_bytes = ctx.max_output_bytes;
                let step_id = ctx.step_id.to_string();
                let conn_id = query.connection_id.clone();
                let schema_opt = query.schema.clone();
                let table_name = query.table.clone();

                let total_streamed = db.stream_query(
                    ctx.owner,
                    &query,
                    ctx.cancel.clone(),
                    &mut |cols, rows| {
                        if !header_written {
                            columns_captured = cols.to_vec();
                            let header_line = serde_json::to_string(&json!({
                                "__queryResultHeader": true,
                                "connectionId": conn_id,
                                "schema": schema_opt,
                                "table": table_name,
                                "mode": "full",
                                "columns": columns_captured,
                                "truncated": false,
                                "snapshotConsistent": true,
                            }))
                            .unwrap();
                            let bytes = (header_line.len() + 1) as u64;
                            total_bytes = total_bytes.saturating_add(bytes);
                            if total_bytes > max_output_bytes {
                                return Err(HarnessError::new(
                                    ErrorCode::BudgetExceeded,
                                    format!(
                                        "Staged output exceeds budget of {max_output_bytes} bytes"
                                    ),
                                )
                                .with_step(step_id.clone()));
                            }
                            writeln!(writer, "{header_line}").map_err(|e| {
                                HarnessError::new(
                                    ErrorCode::InternalError,
                                    format!("Failed to write query header: {e}"),
                                )
                            })?;
                            header_written = true;
                        }

                        for row_vals in rows {
                            written_rows += 1;
                            let mut values = BTreeMap::new();
                            for (col_idx, col_name) in cols.iter().enumerate() {
                                let v = row_vals.get(col_idx).cloned().unwrap_or(Value::Null);
                                values.insert(col_name.clone(), v);
                            }
                            let row = TableRow {
                                source_row: written_rows,
                                values,
                            };
                            let line = serde_json::to_string(&row).unwrap();
                            let bytes = (line.len() + 1) as u64;
                            total_bytes = total_bytes.saturating_add(bytes);
                            if total_bytes > max_output_bytes {
                                return Err(HarnessError::new(
                                    ErrorCode::BudgetExceeded,
                                    format!(
                                        "Staged output exceeds budget of {max_output_bytes} bytes"
                                    ),
                                )
                                .with_step(step_id.clone()));
                            }
                            writeln!(writer, "{line}").map_err(|e| {
                                HarnessError::new(
                                    ErrorCode::InternalError,
                                    format!("Failed to write query row: {e}"),
                                )
                            })?;
                        }
                        Ok(())
                    },
                )?;

                // Handle empty result set (0 rows yielded)
                if !header_written {
                    let header_line = serde_json::to_string(&json!({
                        "__queryResultHeader": true,
                        "connectionId": query.connection_id,
                        "schema": query.schema,
                        "table": query.table,
                        "mode": "full",
                        "columns": query.columns,
                        "truncated": false,
                        "snapshotConsistent": true,
                    }))
                    .unwrap();
                    let bytes = (header_line.len() + 1) as u64;
                    total_bytes = total_bytes.saturating_add(bytes);
                    writeln!(writer, "{header_line}").map_err(|e| {
                        HarnessError::new(
                            ErrorCode::InternalError,
                            format!("Failed to write empty query header: {e}"),
                        )
                    })?;
                    columns_captured = query.columns.clone();
                }

                writer.flush().map_err(|e| {
                    HarnessError::new(
                        ErrorCode::InternalError,
                        format!("Failed to flush query result: {e}"),
                    )
                })?;
                ctx.record_written_bytes(total_bytes)?;

                Ok(StagedOutcome {
                    outputs: vec![StagedOutput {
                        port: "result".to_string(),
                        kind: ResourceKind::QueryResult,
                        label: format!("{} (full)", query.table),
                        relative_path: out_name.to_string(),
                        completeness: Completeness::Full,
                        metadata: json!({
                            "connectionId": query.connection_id,
                            "schema": query.schema,
                            "table": query.table,
                            "mode": "full",
                            "columns": columns_captured,
                            "rowCount": total_streamed,
                            "truncated": false,
                            "totalKnown": total_streamed,
                            "snapshotConsistent": true,
                            "sizeBytes": total_bytes,
                        }),
                    }],
                    summary: format!(
                        "Streamed {} full rows from '{}'",
                        total_streamed, query.table
                    ),
                    warnings: vec![],
                    diagnostics: json!({
                        "mode": "full",
                        "rowCount": total_streamed,
                        "truncated": false,
                    }),
                    verification_passed: None,
                })
            }
            other => Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Invalid db_query mode '{other}'; expected 'preview' or 'full'"),
            )),
        }
    }
}

/// Tool #18: `db_export` — exports a COMPLETE QueryResult artifact to CSV or NDJSON in staging dir.
pub struct DbExportTool;

impl ToolExecutor for DbExportTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("db_export").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "导出数据库查询结果".into(),
            description: "将完整（Full）的数据库查询结果流式导出为暂存区 CSV 或 NDJSON 文件，拒绝截断/采样结果".into(),
            keywords: vec![
                "导出".into(),
                "csv".into(),
                "ndjson".into(),
                "export".into(),
                "db".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::single("queryResult", ResourceKind::QueryResult)],
            outputs: vec![PortSpec::single("file", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "format": { "type": "string", "enum": ["csv", "ndjson"] },
                    "filename": { "type": "string" }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::DbRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: db_read_features(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let qr_binding = call
            .input_bindings
            .get("queryResult")
            .and_then(|v| v.first())
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::PortMissing, "Missing 'queryResult' input")
                    .with_step(ctx.step_id.to_string())
                    .with_port("queryResult")
            })?;

        // Enforce complete QueryResult at runtime (reject Sample / Partial / Unknown).
        if let Some((view, _)) = ctx.all_run_resources.get(&qr_binding.resource_id) {
            if view.completeness != Completeness::Full {
                return Err(HarnessError::new(
                    ErrorCode::IncompleteInput,
                    format!(
                        "db_export requires a complete QueryResult (Completeness::Full), got {:?}",
                        view.completeness
                    ),
                )
                .with_step(ctx.step_id.to_string())
                .with_port("queryResult"));
            }
        }

        let format = call
            .call
            .params
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("csv")
            .to_lowercase();
        if format != "csv" && format != "ndjson" {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unsupported export format '{format}'; expected 'csv' or 'ndjson'"),
            ));
        }

        let default_name = if format == "csv" {
            "export.csv"
        } else {
            "export.ndjson"
        };
        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or(default_name);
        let out_path = ctx.stage_path(filename)?;

        let in_file = File::open(&qr_binding.path).map_err(|e| {
            HarnessError::new(
                ErrorCode::NotFound,
                format!("Failed to open QueryResult artifact: {e}"),
            )
        })?;
        let mut reader = BufReader::with_capacity(64 * 1024, in_file);

        let mut header_line = String::new();
        let n = reader.read_line(&mut header_line).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Failed to read QueryResult header: {e}"),
            )
        })?;
        if n == 0 {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "QueryResult artifact is empty",
            ));
        }
        let header_val: Value = serde_json::from_str(&header_line).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Invalid QueryResult header JSON: {e}"),
            )
        })?;

        // Defense-in-depth: also reject if header marks result as truncated.
        if header_val.get("truncated").and_then(Value::as_bool) == Some(true) {
            return Err(HarnessError::new(
                ErrorCode::IncompleteInput,
                "db_export cannot export a truncated QueryResult; run db_query with mode='full'",
            )
            .with_step(ctx.step_id.to_string())
            .with_port("queryResult"));
        }

        let columns: Vec<String> = header_val
            .get("columns")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();

        let out_file = File::create(&out_path).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Failed to create export file '{}': {e}", filename),
            )
        })?;
        let mut writer = BufWriter::with_capacity(64 * 1024, out_file);
        let mut total_bytes: u64 = 0;

        if format == "csv" {
            let csv_header = columns
                .iter()
                .map(|c| escape_csv_field(c))
                .collect::<Vec<_>>()
                .join(",");
            let bytes = (csv_header.len() + 1) as u64;
            ctx.record_written_bytes(bytes)?;
            writeln!(writer, "{csv_header}").map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("Write CSV header: {e}"))
            })?;
            total_bytes += bytes;
        }

        let mut line = String::new();
        let mut row_count: u64 = 0;
        loop {
            if row_count % 256 == 0 && ctx.cancel.load(Ordering::SeqCst) {
                return Err(HarnessError::new(
                    ErrorCode::InvalidTransition,
                    "db_export cancelled",
                )
                .with_step(ctx.step_id.to_string()));
            }
            line.clear();
            let read = reader.read_line(&mut line).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InternalError,
                    format!("Read QueryResult row: {e}"),
                )
            })?;
            if read == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let row: TableRow = serde_json::from_str(trimmed).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InternalError,
                    format!("Parse QueryResult row: {e}"),
                )
            })?;
            row_count += 1;

            let out_line = if format == "csv" {
                columns
                    .iter()
                    .map(|col| {
                        let cell = row.values.get(col).unwrap_or(&Value::Null);
                        escape_csv_field(&json_cell_to_string(cell))
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                serde_json::to_string(&row.values).unwrap()
            };

            let bytes = (out_line.len() + 1) as u64;
            ctx.record_written_bytes(bytes)?;
            writeln!(writer, "{out_line}").map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("Write export row: {e}"))
            })?;
            total_bytes += bytes;
        }

        writer.flush().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Flush export file: {e}"))
        })?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "file".to_string(),
                kind: ResourceKind::File,
                label: filename.to_string(),
                relative_path: filename.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "format": format,
                    "filename": filename,
                    "columns": columns,
                    "rowCount": row_count,
                    "sizeBytes": total_bytes,
                }),
            }],
            summary: format!("Exported {row_count} rows to {filename} ({format})"),
            warnings: vec![],
            diagnostics: json!({
                "format": format,
                "rowCount": row_count,
                "sizeBytes": total_bytes,
            }),
            verification_passed: None,
        })
    }
}

fn json_cell_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn escape_csv_field(field: &str) -> String {
    if field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Registers read-only database tools #16 (`db_describe_table`), #17 (`db_query`), and #18 (`db_export`).
pub fn register_db_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    registry.register(DbDescribeTableTool)?;
    registry.register(DbQueryTool)?;
    registry.register(DbExportTool)?;
    Ok(())
}
