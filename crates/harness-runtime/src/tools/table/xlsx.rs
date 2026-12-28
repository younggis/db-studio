//! Pure-Rust OOXML `.xlsx` reader (for Tool #10 `table_read` when `--features xlsx`)
//! and Tool #15 `table_write_excel` (writes untrusted strings as `inlineStr` so leading zeros
//! like `"001"` and formula-like text like `"=1+1"` are preserved verbatim as literal text!).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::report::escape_html;
use crate::tools::table::csv_util::{parse_cell_value, stream_table_ndjson, TableRow, TableSchema};
use crate::zip_util::{read_zip_bytes, write_zip_bytes, ZipEntry, ZipExtractLimits};

pub const EXCEL_MAX_ROWS: usize = 1_048_576;

pub struct TableWriteExcelTool;

impl ToolExecutor for TableWriteExcelTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("table_write_excel").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "导出 Excel (.xlsx)".into(),
            description: "将表格写入标准 OOXML Excel 工作簿，保留前导零并将非受信文本写成纯文字单元格，写入后自动回读验证".into(),
            keywords: vec!["excel".into(), "xlsx".into(), "表格".into(), "导出".into()],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::many("tables", [ResourceKind::Table], 1, 10)],
            outputs: vec![PortSpec::single("file", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "filename": { "type": "string" },
                    "sheetNames": { "type": "array" }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: ["xlsx".to_string()].into_iter().collect(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let tables = call
            .input_bindings
            .get("tables")
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'tables' input"))?;

        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .filter(|s| s.ends_with(".xlsx"))
            .unwrap_or("export.xlsx");

        let custom_names: Vec<String> = call
            .call
            .params
            .get("sheetNames")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();

        let mut sheets: Vec<(String, Vec<String>, Vec<TableRow>)> = Vec::new();
        let mut total_rows = 0u64;

        for (idx, tb) in tables.iter().enumerate() {
            let mut rows = Vec::new();
            let cols = stream_table_ndjson(&tb.path, &ctx.cancel, |r| {
                if rows.len() + 1 >= EXCEL_MAX_ROWS {
                    return Err(HarnessError::new(
                        ErrorCode::BudgetExceeded,
                        format!("Sheet exceeds Excel row limit of {EXCEL_MAX_ROWS}"),
                    ));
                }
                rows.push(r.clone());
                Ok(())
            })?;
            total_rows += rows.len() as u64;
            let raw_name = custom_names
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("Sheet{}", idx + 1));
            let safe_name = sanitize_sheet_name(&raw_name);
            sheets.push((safe_name, cols, rows));
        }

        let xlsx_bytes = build_xlsx_bytes(&sheets)?;

        // Readback verification: confirm ZIP is readable and sheet XML exists
        let entries = read_zip_bytes(&xlsx_bytes, ZipExtractLimits::default())?;
        if !entries.iter().any(|e| e.name == "xl/worksheets/sheet1.xml") {
            return Err(HarnessError::new(
                ErrorCode::VerifyFailed,
                "XLSX readback missing sheet1.xml",
            ));
        }

        ctx.write_staged_bytes(filename, &xlsx_bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "file".into(),
                kind: ResourceKind::File,
                label: filename.to_string(),
                relative_path: filename.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "format": "xlsx",
                    "sheetCount": sheets.len(),
                    "sheetNames": sheets.iter().map(|(n, _, _)| n.clone()).collect::<Vec<_>>(),
                    "totalRows": total_rows,
                    "sizeBytes": xlsx_bytes.len(),
                    "readbackVerified": true,
                }),
            }],
            summary: format!("Wrote verified XLSX '{}' ({} sheet(s), {} rows)", filename, sheets.len(), total_rows),
            warnings: vec![],
            diagnostics: json!({ "sheetCount": sheets.len(), "totalRows": total_rows }),
            verification_passed: None,
        })
    }
}

fn sanitize_sheet_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .take(31)
        .collect();
    if cleaned.trim().is_empty() {
        "Sheet1".to_string()
    } else {
        cleaned
    }
}

fn col_index_to_letters(mut idx: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

fn build_xlsx_bytes(sheets: &[(String, Vec<String>, Vec<TableRow>)]) -> Result<Vec<u8>, HarnessError> {
    let mut entries = Vec::new();

    let mut content_overrides = String::new();
    let mut wb_sheets = String::new();
    let mut wb_rels = String::new();

    for (i, (name, cols, rows)) in sheets.iter().enumerate() {
        let sheet_num = i + 1;
        content_overrides.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{sheet_num}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
        wb_sheets.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{sheet_num}\" r:id=\"rId{sheet_num}\"/>",
            escape_html(name)
        ));
        wb_rels.push_str(&format!(
            "<Relationship Id=\"rId{sheet_num}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{sheet_num}.xml\"/>"
        ));

        let mut sheet_xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );
        // Header row (row 1)
        sheet_xml.push_str("<row r=\"1\">");
        for (ci, col) in cols.iter().enumerate() {
            let cell_ref = format!("{}1", col_index_to_letters(ci));
            sheet_xml.push_str(&format!(
                "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                escape_html(col)
            ));
        }
        sheet_xml.push_str("</row>");

        // Data rows (row 2+)
        for (ri, row) in rows.iter().enumerate() {
            let rnum = ri + 2;
            sheet_xml.push_str(&format!("<row r=\"{rnum}\">"));
            for (ci, col) in cols.iter().enumerate() {
                let cell_ref = format!("{}{rnum}", col_index_to_letters(ci));
                match row.values.get(col) {
                    None | Some(Value::Null) => {}
                    Some(Value::Number(n)) => {
                        sheet_xml.push_str(&format!("<c r=\"{cell_ref}\"><v>{n}</v></c>"));
                    }
                    Some(Value::Bool(b)) => {
                        sheet_xml.push_str(&format!(
                            "<c r=\"{cell_ref}\" t=\"b\"><v>{}</v></c>",
                            if *b { 1 } else { 0 }
                        ));
                    }
                    Some(Value::String(s)) => {
                        // Always write as inlineStr so leading zeros ("001") and untrusted formulas ("=1+1") stay literal text!
                        sheet_xml.push_str(&format!(
                            "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                            escape_html(s)
                        ));
                    }
                    Some(other) => {
                        sheet_xml.push_str(&format!(
                            "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                            escape_html(&other.to_string())
                        ));
                    }
                }
            }
            sheet_xml.push_str("</row>");
        }
        sheet_xml.push_str("</sheetData></worksheet>");
        entries.push(ZipEntry {
            name: format!("xl/worksheets/sheet{sheet_num}.xml"),
            data: sheet_xml.into_bytes(),
        });
    }

    let content_types = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.workbook+xml"/>
  {content_overrides}
</Types>"#
    );
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    let workbook_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>{wb_sheets}</sheets>
</workbook>"#
    );
    let workbook_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  {wb_rels}
</Relationships>"#
    );

    entries.push(ZipEntry {
        name: "[Content_Types].xml".into(),
        data: content_types.into_bytes(),
    });
    entries.push(ZipEntry {
        name: "_rels/.rels".into(),
        data: root_rels.as_bytes().to_vec(),
    });
    entries.push(ZipEntry {
        name: "xl/workbook.xml".into(),
        data: workbook_xml.into_bytes(),
    });
    entries.push(ZipEntry {
        name: "xl/_rels/workbook.xml.rels".into(),
        data: workbook_rels.into_bytes(),
    });

    write_zip_bytes(&entries)
}

/// Reads an OOXML `.xlsx` file (inlineStr, sharedStrings, numeric, bool) into a full NDJSON Table.
pub fn read_xlsx_to_table_ndjson(
    input_path: &Path,
    output_path: &Path,
    sheet: Option<&str>,
    text_columns: &BTreeSet<String>,
    cancel: &AtomicBool,
) -> Result<(TableSchema, u64), HarnessError> {
    let bytes = fs::read(input_path).map_err(|e| {
        HarnessError::new(ErrorCode::NotFound, format!("Failed to read XLSX: {e}"))
    })?;
    let entries = read_zip_bytes(&bytes, ZipExtractLimits::default())?;

    // Parse optional sharedStrings.xml
    let shared_strings: Vec<String> = entries
        .iter()
        .find(|e| e.name == "xl/sharedStrings.xml")
        .and_then(|e| std::str::from_utf8(&e.data).ok())
        .map(extract_shared_strings)
        .unwrap_or_default();

    // Determine target sheet index (default sheet1.xml)
    let sheet_entry_name = if let Some(target_name) = sheet {
        let wb_xml = entries
            .iter()
            .find(|e| e.name == "xl/workbook.xml")
            .and_then(|e| std::str::from_utf8(&e.data).ok())
            .unwrap_or("");
        let idx = find_sheet_index_by_name(wb_xml, target_name).ok_or_else(|| {
            HarnessError::new(
                ErrorCode::NotFound,
                format!("Worksheet '{target_name}' not found in XLSX"),
            )
        })?;
        format!("xl/worksheets/sheet{idx}.xml")
    } else {
        "xl/worksheets/sheet1.xml".to_string()
    };

    let sheet_entry = entries
        .iter()
        .find(|e| e.name == sheet_entry_name)
        .ok_or_else(|| {
            HarnessError::new(
                ErrorCode::InvalidParams,
                format!("XLSX missing '{sheet_entry_name}'"),
            )
        })?;
    let xml = std::str::from_utf8(&sheet_entry.data).map_err(|_| {
        HarnessError::new(ErrorCode::InvalidParams, "XLSX sheet XML is not valid UTF-8")
    })?;

    let parsed_rows = parse_sheet_rows(xml, &shared_strings);
    if parsed_rows.is_empty() {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            "XLSX worksheet is empty",
        ));
    }

    let header_cells = &parsed_rows[0];
    let max_col = header_cells.keys().copied().max().unwrap_or(0);
    let mut columns = Vec::new();
    let mut seen = BTreeSet::new();
    for ci in 0..=max_col {
        let name = header_cells
            .get(&ci)
            .map(|(s, _)| s.trim().to_string())
            .unwrap_or_else(|| format!("col_{}", ci + 1));
        if !seen.insert(name.clone()) {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Duplicate XLSX header column '{name}'"),
            ));
        }
        columns.push(name);
    }

    let out_file = File::create(output_path).map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("create table: {e}"))
    })?;
    let mut writer = BufWriter::new(out_file);
    let header_line = serde_json::to_string(&json!({
        "__tableHeader": true,
        "columns": columns,
        "textColumns": text_columns,
        "sourceFormat": "xlsx",
    }))
    .unwrap();
    writeln!(writer, "{header_line}").ok();
    let mut total_bytes = (header_line.len() + 1) as u64;
    let mut row_count = 0u64;

    for (ri, cell_map) in parsed_rows.iter().enumerate().skip(1) {
        if ri % 512 == 0 && cancel.load(Ordering::SeqCst) {
            return Err(HarnessError::new(
                ErrorCode::InvalidTransition,
                "XLSX read cancelled",
            ));
        }
        row_count += 1;
        let mut values = BTreeMap::new();
        for (ci, col) in columns.iter().enumerate() {
            let val = match cell_map.get(&ci) {
                None => Value::Null,
                Some((raw, is_string)) => {
                    if *is_string || text_columns.contains(col) {
                        if raw.is_empty() {
                            Value::Null
                        } else {
                            Value::String(raw.clone())
                        }
                    } else {
                        parse_cell_value(raw, false)
                    }
                }
            };
            values.insert(col.clone(), val);
        }
        let line = serde_json::to_string(&TableRow {
            source_row: (ri + 1) as u64,
            values,
        })
        .unwrap();
        writeln!(writer, "{line}").ok();
        total_bytes += (line.len() + 1) as u64;
    }
    writer.flush().ok();

    Ok((
        TableSchema {
            columns,
            text_columns: text_columns.clone(),
            row_count,
            source_format: "xlsx".to_string(),
        },
        total_bytes,
    ))
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn extract_shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(si_start) = rest.find("<si") {
        rest = &rest[si_start..];
        let Some(si_end) = rest.find("</si>") else { break };
        let chunk = &rest[..si_end];
        let mut text = String::new();
        let mut c = chunk;
        while let Some(t_start) = c.find("<t") {
            c = &c[t_start..];
            let Some(gt) = c.find('>') else { break };
            c = &c[gt + 1..];
            let Some(t_end) = c.find("</t>") else { break };
            text.push_str(&unescape_xml(&c[..t_end]));
            c = &c[t_end + 4..];
        }
        out.push(text);
        rest = &rest[si_end + 5..];
    }
    out
}

fn find_sheet_index_by_name(wb_xml: &str, target: &str) -> Option<usize> {
    let mut rest = wb_xml;
    let mut idx = 0usize;
    while let Some(pos) = rest.find("<sheet ") {
        rest = &rest[pos + 7..];
        idx += 1;
        let end = rest.find("/>").or_else(|| rest.find('>'))?;
        let attrs = &rest[..end];
        if let Some(n_pos) = attrs.find("name=\"") {
            let after = &attrs[n_pos + 6..];
            if let Some(q) = after.find('"') {
                if unescape_xml(&after[..q]) == target {
                    return Some(idx);
                }
            }
        }
        rest = &rest[end..];
    }
    None
}

fn parse_col_index(cell_ref: &str) -> usize {
    let mut idx = 0usize;
    for ch in cell_ref.chars() {
        if ch.is_ascii_alphabetic() {
            idx = idx * 26 + ((ch.to_ascii_uppercase() as u8 - b'A') as usize + 1);
        } else {
            break;
        }
    }
    idx.saturating_sub(1)
}

fn parse_sheet_rows(xml: &str, shared: &[String]) -> Vec<BTreeMap<usize, (String, bool)>> {
    let mut rows = Vec::new();
    let mut rest = xml;
    while let Some(r_start) = rest.find("<row") {
        rest = &rest[r_start..];
        let Some(r_end) = rest.find("</row>") else { break };
        let row_chunk = &rest[..r_end];
        let mut cells = BTreeMap::new();
        let mut c_rest = row_chunk;
        let mut fallback_col = 0usize;
        while let Some(c_start) = c_rest.find("<c ") {
            c_rest = &c_rest[c_start + 3..];
            let Some(c_close) = c_rest.find("</c>") else { break };
            let cell_chunk = &c_rest[..c_close];
            let Some(gt) = cell_chunk.find('>') else { break };
            let attrs = &cell_chunk[..gt];
            let inner = &cell_chunk[gt + 1..];

            let col_idx = attrs
                .find("r=\"")
                .and_then(|p| {
                    let s = &attrs[p + 3..];
                    s.find('"').map(|q| parse_col_index(&s[..q]))
                })
                .unwrap_or(fallback_col);
            fallback_col = col_idx + 1;

            let is_inline = attrs.contains("t=\"inlineStr\"");
            let is_shared = attrs.contains("t=\"s\"");

            if is_inline {
                if let Some(ts) = inner.find("<t") {
                    let after_t = &inner[ts..];
                    if let Some(t_gt) = after_t.find('>') {
                        let body = &after_t[t_gt + 1..];
                        if let Some(t_end) = body.find("</t>") {
                            cells.insert(col_idx, (unescape_xml(&body[..t_end]), true));
                        }
                    }
                }
            } else if let Some(vs) = inner.find("<v>") {
                let body = &inner[vs + 3..];
                if let Some(ve) = body.find("</v>") {
                    let raw = &body[..ve];
                    if is_shared {
                        if let Ok(si) = raw.parse::<usize>() {
                            if let Some(s) = shared.get(si) {
                                cells.insert(col_idx, (s.clone(), true));
                            }
                        }
                    } else {
                        cells.insert(col_idx, (unescape_xml(raw), false));
                    }
                }
            }

            c_rest = &c_rest[c_close + 4..];
        }
        rows.push(cells);
        rest = &rest[r_end + 6..];
    }
    rows
}
