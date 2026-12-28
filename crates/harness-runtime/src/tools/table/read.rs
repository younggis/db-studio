//! Tool #10: `table_read` — reads CSV (and XLSX when `xlsx` feature is enabled) into a full Table artifact.

use std::collections::BTreeSet;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::csv_util::{write_csv_to_table_ndjson, DEFAULT_MAX_ROW_BYTES};

pub struct TableReadTool;

impl ToolExecutor for TableReadTool {
    fn spec(&self) -> ToolSpec {
        #[allow(unused_mut)]
        let mut formats = vec!["csv"];
        #[cfg(feature = "xlsx")]
        formats.push("xlsx");

        ToolSpec {
            name: ToolName::parse("table_read").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "读取表格文件".into(),
            description: "将已授权的 CSV/XLSX 文件全量读取为结构化表格资源，保留源行号与显式文本列".into(),
            keywords: vec![
                "表格".into(),
                "csv".into(),
                "xlsx".into(),
                "台账".into(),
                "read".into(),
                "table".into(),
            ],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::single("source", ResourceKind::File)],
            outputs: vec![PortSpec::single("table", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "format": { "type": "string", "enum": formats },
                    "encoding": { "type": "string" },
                    "textColumns": { "type": "array" },
                    "sheet": { "type": "string" },
                    "maxRowBytes": { "type": "integer", "minimum": 64 }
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
        let source = call
            .input_bindings
            .get("source")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'source' file"))?;

        let format = call
            .call
            .params
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("csv")
            .to_lowercase();

        let encoding = call
            .call
            .params
            .get("encoding")
            .and_then(Value::as_str)
            .unwrap_or("utf-8")
            .to_lowercase();

        if encoding != "utf-8" && encoding != "utf8" {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unsupported CSV encoding '{encoding}'; expected utf-8"),
            ));
        }

        let text_columns: BTreeSet<String> = call
            .call
            .params
            .get("textColumns")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();

        let max_row_bytes = call
            .call
            .params
            .get("maxRowBytes")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(DEFAULT_MAX_ROW_BYTES);

        let out_name = "table.ndjson";
        let out_path = ctx.stage_path(out_name)?;

        let (schema, bytes_written) = match format.as_str() {
            "csv" => write_csv_to_table_ndjson(
                &source.path,
                &out_path,
                &text_columns,
                max_row_bytes,
                &ctx.cancel,
            )?,
            "xlsx" => {
                #[cfg(feature = "xlsx")]
                {
                    let sheet = call.call.params.get("sheet").and_then(Value::as_str);
                    crate::tools::table::xlsx::read_xlsx_to_table_ndjson(
                        &source.path,
                        &out_path,
                        sheet,
                        &text_columns,
                        &ctx.cancel,
                    )?
                }
                #[cfg(not(feature = "xlsx"))]
                {
                    return Err(HarnessError::new(
                        ErrorCode::ToolUnavailable,
                        "Excel (.xlsx) support is not enabled in this build (missing feature 'xlsx')",
                    ));
                }
            }
            other => {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Unsupported table format '{other}'"),
                ));
            }
        };

        ctx.record_written_bytes(bytes_written)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "table".to_string(),
                kind: ResourceKind::Table,
                label: format!("{} (table)", source.label),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "columns": schema.columns,
                    "rowCount": schema.row_count,
                    "sourceFormat": schema.source_format,
                    "textColumns": schema.text_columns,
                    "sizeBytes": bytes_written,
                }),
            }],
            summary: format!(
                "Read {} rows x {} columns from {}",
                schema.row_count,
                schema.columns.len(),
                source.label
            ),
            warnings: vec![],
            diagnostics: json!({
                "rowCount": schema.row_count,
                "columnCount": schema.columns.len(),
            }),
            verification_passed: None,
        })
    }
}
