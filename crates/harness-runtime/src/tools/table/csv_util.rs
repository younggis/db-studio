//! Streaming RFC-4180 CSV parser & NDJSON table storage for full-scan table tools.
//! Handles UTF-8 BOM, quoted newlines, escaped quotes, duplicate headers, explicit textColumns,
//! single-row byte budget, and cancellation checks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use harness_core::{ErrorCode, HarnessError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_MAX_ROW_BYTES: usize = 4 * 1024 * 1024; // 4 MiB per CSV row

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableSchema {
    pub columns: Vec<String>,
    pub text_columns: BTreeSet<String>,
    pub row_count: u64,
    pub source_format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub source_row: u64,
    pub values: BTreeMap<String, Value>,
}

/// Streaming RFC-4180 CSV reader over any `BufRead`.
pub struct CsvStreamReader<R: BufRead> {
    reader: R,
    delimiter: u8,
    max_row_bytes: usize,
    first_record: bool,
    eof: bool,
}

impl<R: BufRead> CsvStreamReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            delimiter: b',',
            max_row_bytes: DEFAULT_MAX_ROW_BYTES,
            first_record: true,
            eof: false,
        }
    }

    pub fn with_max_row_bytes(mut self, max: usize) -> Self {
        self.max_row_bytes = max;
        self
    }

    /// Reads the next RFC-4180 record (which may span multiple lines inside quotes).
    pub fn read_record(&mut self) -> Result<Option<Vec<String>>, HarnessError> {
        if self.eof {
            return Ok(None);
        }
        let mut fields = Vec::new();
        let mut field_bytes = Vec::new();
        let mut in_quotes = false;
        let mut record_bytes = 0usize;
        let mut started_record = false;
        let mut byte = [0u8; 1];

        loop {
            let n = self.reader.read(&mut byte).map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("CSV read error: {e}"))
            })?;
            if n == 0 {
                self.eof = true;
                if in_quotes {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        "Unterminated quoted field in CSV",
                    ));
                }
                if !started_record {
                    return Ok(None);
                }
                fields.push(decode_utf8_strict(&field_bytes)?);
                break;
            }

            let b = byte[0];
            if !started_record {
                // Skip leading empty CR/LF lines
                if b == b'\r' || b == b'\n' {
                    continue;
                }
                started_record = true;
            }

            record_bytes += 1;
            if record_bytes > self.max_row_bytes {
                return Err(HarnessError::new(
                    ErrorCode::BudgetExceeded,
                    format!(
                        "CSV record exceeds max row size of {} bytes",
                        self.max_row_bytes
                    ),
                ));
            }

            if in_quotes {
                if b == b'"' {
                    // Peek next byte to distinguish escaped quote "" vs closing quote
                    let mut next = [0u8; 1];
                    let m = self.reader.read(&mut next).map_err(|e| {
                        HarnessError::new(ErrorCode::InternalError, format!("CSV read error: {e}"))
                    })?;
                    if m == 0 {
                        self.eof = true;
                        fields.push(decode_utf8_strict(&field_bytes)?);
                        break;
                    }
                    if next[0] == b'"' {
                        field_bytes.push(b'"');
                    } else if next[0] == self.delimiter {
                        in_quotes = false;
                        fields.push(decode_utf8_strict(&field_bytes)?);
                        field_bytes.clear();
                    } else if next[0] == b'\r' {
                        // Consume optional \n
                        let buf = self.reader.fill_buf().unwrap_or(&[]);
                        if buf.first() == Some(&b'\n') {
                            self.reader.consume(1);
                        }
                        fields.push(decode_utf8_strict(&field_bytes)?);
                        break;
                    } else if next[0] == b'\n' {
                        fields.push(decode_utf8_strict(&field_bytes)?);
                        break;
                    } else {
                        return Err(HarnessError::new(
                            ErrorCode::InvalidParams,
                            "Unexpected character after closing quote in CSV",
                        ));
                    }
                } else {
                    field_bytes.push(b);
                }
            } else if b == b'"' && field_bytes.is_empty() {
                in_quotes = true;
            } else if b == self.delimiter {
                fields.push(decode_utf8_strict(&field_bytes)?);
                field_bytes.clear();
            } else if b == b'\r' {
                let buf = self.reader.fill_buf().unwrap_or(&[]);
                if buf.first() == Some(&b'\n') {
                    self.reader.consume(1);
                }
                fields.push(decode_utf8_strict(&field_bytes)?);
                break;
            } else if b == b'\n' {
                fields.push(decode_utf8_strict(&field_bytes)?);
                break;
            } else {
                field_bytes.push(b);
            }
        }

        if self.first_record {
            self.first_record = false;
            if let Some(first) = fields.first_mut() {
                if let Some(stripped) = first.strip_prefix('\u{feff}') {
                    *first = stripped.to_string();
                }
            }
        }

        Ok(Some(fields))
    }
}

fn decode_utf8_strict(bytes: &[u8]) -> Result<String, HarnessError> {
    std::str::from_utf8(bytes)
        .map(|s| s.to_string())
        .map_err(|_| {
            HarnessError::new(
                ErrorCode::InvalidParams,
                "Invalid UTF-8 byte sequence in CSV input",
            )
        })
}

/// Writes a full table to an NDJSON file (first line = TableSchema metadata, subsequent lines = TableRow).
pub fn write_csv_to_table_ndjson(
    input_path: &Path,
    output_path: &Path,
    text_columns: &BTreeSet<String>,
    max_row_bytes: usize,
    cancel: &AtomicBool,
) -> Result<(TableSchema, u64), HarnessError> {
    let f = File::open(input_path).map_err(|e| {
        HarnessError::new(ErrorCode::NotFound, format!("Failed to open CSV: {e}"))
    })?;
    let mut reader = CsvStreamReader::new(BufReader::with_capacity(64 * 1024, f))
        .with_max_row_bytes(max_row_bytes);

    let headers = reader.read_record()?.ok_or_else(|| {
        HarnessError::new(ErrorCode::InvalidParams, "CSV file is empty (missing header row)")
    })?;

    if headers.is_empty() || headers.iter().all(|h| h.trim().is_empty()) {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            "CSV header row is empty",
        ));
    }

    // Reject duplicate headers by default
    let mut seen_headers = BTreeSet::new();
    for h in &headers {
        let trimmed = h.trim();
        if trimmed.is_empty() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "CSV header contains an empty column name",
            ));
        }
        if !seen_headers.insert(trimmed.to_string()) {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Duplicate CSV header column '{trimmed}'"),
            ));
        }
    }
    let columns: Vec<String> = headers.into_iter().map(|h| h.trim().to_string()).collect();

    // Stream rows into a temp body file, then prepend header line or write directly with two-line envelope
    let out_file = File::create(output_path).map_err(|e| {
        HarnessError::new(
            ErrorCode::InternalError,
            format!("Failed to create table artifact: {e}"),
        )
    })?;
    let mut writer = BufWriter::with_capacity(64 * 1024, out_file);

    // Line 1: header descriptor
    let header_line = serde_json::to_string(&serde_json::json!({
        "__tableHeader": true,
        "columns": columns,
        "textColumns": text_columns,
        "sourceFormat": "csv",
    }))
    .unwrap();
    writeln!(writer, "{header_line}").map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Write header failed: {e}"))
    })?;
    let mut total_bytes = (header_line.len() + 1) as u64;
    let mut row_count = 0u64;

    while let Some(raw_fields) = reader.read_record()? {
        if row_count % 512 == 0 && cancel.load(Ordering::SeqCst) {
            return Err(HarnessError::new(
                ErrorCode::InvalidTransition,
                "CSV reading cancelled",
            ));
        }
        row_count += 1;
        let mut values = BTreeMap::new();
        for (idx, col) in columns.iter().enumerate() {
            let raw = raw_fields.get(idx).map(|s| s.as_str()).unwrap_or("");
            let val = parse_cell_value(raw, text_columns.contains(col));
            values.insert(col.clone(), val);
        }
        let row = TableRow {
            source_row: row_count + 1, // 1-based file row (row 1 is header)
            values,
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

    let schema = TableSchema {
        columns,
        text_columns: text_columns.clone(),
        row_count,
        source_format: "csv".to_string(),
    };
    Ok((schema, total_bytes))
}

pub fn parse_cell_value(raw: &str, force_text: bool) -> Value {
    if raw.is_empty() {
        return Value::Null;
    }
    if force_text {
        return Value::String(raw.to_string());
    }
    // Preserve leading-zero numeric codes (e.g. "001") as text automatically only if force_text,
    // otherwise parse strict numbers.
    if let Ok(i) = raw.parse::<i64>() {
        if raw == i.to_string() {
            return Value::Number(i.into());
        }
    }
    if let Ok(f) = raw.parse::<f64>() {
        if f.is_finite() && !raw.starts_with('0') || raw.starts_with("0.") || raw == "0" {
            if let Some(n) = serde_json::Number::from_f64(f) {
                return Value::Number(n);
            }
        }
    }
    Value::String(raw.to_string())
}

/// Streams rows from a committed NDJSON table artifact.
pub fn stream_table_ndjson(
    path: &Path,
    cancel: &AtomicBool,
    mut on_row: impl FnMut(&TableRow) -> Result<(), HarnessError>,
) -> Result<Vec<String>, HarnessError> {
    let f = File::open(path).map_err(|e| {
        HarnessError::new(ErrorCode::NotFound, format!("Failed to open table artifact: {e}"))
    })?;
    let mut reader = BufReader::with_capacity(64 * 1024, f);
    let mut first_line = String::new();
    let n = reader.read_line(&mut first_line).map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Read table header failed: {e}"))
    })?;
    if n == 0 {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            "Empty table artifact",
        ));
    }
    let header_val: Value = serde_json::from_str(&first_line).map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Parse table header: {e}"))
    })?;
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

    let mut line = String::new();
    let mut idx = 0u64;
    loop {
        if idx % 512 == 0 && cancel.load(Ordering::SeqCst) {
            return Err(HarnessError::new(
                ErrorCode::InvalidTransition,
                "Table scan cancelled",
            ));
        }
        line.clear();
        let read = reader.read_line(&mut line).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Read table row: {e}"))
        })?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: TableRow = serde_json::from_str(trimmed).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Parse table row: {e}"))
        })?;
        on_row(&row)?;
        idx += 1;
    }

    Ok(columns)
}
