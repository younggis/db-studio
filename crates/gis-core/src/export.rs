//! High-performance streaming tabular exporter (CSV / NDJSON) in Rust.
//!
//! Writes large query result sets directly to disk using a 256 KiB buffered
//! writer on a background thread, avoiding Node.js V8 string concatenation
//! GC pauses and UI stalls during large exports.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{GisCoreError, Result};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRowsRequest {
    pub output_path: String,
    pub format: String, // "csv" | "ndjson"
    pub columns: Vec<String>,
    pub rows: Vec<serde_json::Map<String, Value>>,
    #[serde(default)]
    pub include_bom: bool,
    #[serde(default)]
    pub append: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRowsResult {
    pub row_count: usize,
    pub bytes_written: u64,
}

fn write_csv_cell<W: Write>(w: &mut W, text: &str) -> std::io::Result<u64> {
    let needs_quote = text.contains(',') || text.contains('"') || text.contains('\n') || text.contains('\r');
    if !needs_quote {
        w.write_all(text.as_bytes())?;
        return Ok(text.len() as u64);
    }
    let mut bytes = 2u64;
    w.write_all(b"\"")?;
    for ch in text.bytes() {
        if ch == b'"' {
            w.write_all(b"\"\"")?;
            bytes += 2;
        } else {
            w.write_all(&[ch])?;
            bytes += 1;
        }
    }
    w.write_all(b"\"")?;
    Ok(bytes)
}

fn value_to_csv_string(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

pub fn export_rows_to_file(req: &ExportRowsRequest) -> Result<ExportRowsResult> {
    let path = Path::new(&req.output_path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let file = if req.append {
        std::fs::OpenOptions::new().create(true).append(true).open(path)?
    } else {
        File::create(path)?
    };
    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    let mut bytes_written = 0u64;

    match req.format.as_str() {
        "csv" => {
            if !req.append {
                if req.include_bom {
                    writer.write_all(&[0xef, 0xbb, 0xbf])?;
                    bytes_written += 3;
                }
                for (i, col) in req.columns.iter().enumerate() {
                    if i > 0 {
                        writer.write_all(b",")?;
                        bytes_written += 1;
                    }
                    bytes_written += write_csv_cell(&mut writer, col)?;
                }
                writer.write_all(b"\r\n")?;
                bytes_written += 2;
            }
            for row in &req.rows {
                for (i, col) in req.columns.iter().enumerate() {
                    if i > 0 {
                        writer.write_all(b",")?;
                        bytes_written += 1;
                    }
                    if let Some(val) = row.get(col) {
                        let s = value_to_csv_string(val);
                        bytes_written += write_csv_cell(&mut writer, &s)?;
                    }
                }
                writer.write_all(b"\r\n")?;
                bytes_written += 2;
            }
        }
        "ndjson" => {
            for row in &req.rows {
                let line = serde_json::to_string(row)?;
                writer.write_all(line.as_bytes())?;
                writer.write_all(b"\n")?;
                bytes_written += line.len() as u64 + 1;
            }
        }
        other => {
            return Err(GisCoreError::InvalidArgument(format!(
                "Unsupported export format: {other}"
            )));
        }
    }

    writer.flush()?;
    Ok(ExportRowsResult {
        row_count: req.rows.len(),
        bytes_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exports_rfc4180_csv_with_quotes_and_newlines() {
        let dir = std::env::temp_dir().join("gis-core-export-test");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("sample.csv");

        let mut r1 = serde_json::Map::new();
        r1.insert("id".into(), json!(1));
        r1.insert("note".into(), json!("hello, \"world\"\nline2"));
        let res = export_rows_to_file(&ExportRowsRequest {
            output_path: out.display().to_string(),
            format: "csv".into(),
            columns: vec!["id".into(), "note".into()],
            rows: vec![r1],
            include_bom: false,
            append: false,
        })
        .unwrap();
        assert_eq!(res.row_count, 1);
        let text = std::fs::read_to_string(&out).unwrap();
        assert_eq!(text, "id,note\r\n1,\"hello, \"\"world\"\"\nline2\"\r\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
