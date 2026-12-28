//! Read-only, parameterized, streaming SQLite reader for Spatial Harness V2.
//!
//! Security guarantees:
//! - Opens SQLite strictly with `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON`.
//! - Enforces an explicit authorized table allowlist (`allowed_tables`).
//! - Validates all SQL identifiers (schema, table, columns) against `^[A-Za-z_][A-Za-z0-9_]*$`.
//! - Binds all filter values as SQLite parameters (`?1`, `?2`, ...) — zero string interpolation.
//! - Supports cooperative cancellation via `Arc<AtomicBool>` checked between batches.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params_from_iter, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DbError, Result};

pub const DEFAULT_STREAM_BATCH_SIZE: usize = 256;
const MAX_IDENTIFIER_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub is_primary_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessTableDescription {
    pub schema: Option<String>,
    pub table: String,
    pub columns: Vec<HarnessColumnInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessFilterClause {
    pub column: String,
    pub op: String,
    #[serde(default)]
    pub value: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessOrderClause {
    pub column: String,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessStructuredQuery {
    pub schema: Option<String>,
    pub table: String,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub filters: Vec<HarnessFilterClause>,
    #[serde(default)]
    pub order_by: Vec<HarnessOrderClause>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessQueryBatch {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub truncated: bool,
    pub total_known: Option<u64>,
    pub snapshot_consistent: bool,
}

/// Validates a SQLite identifier strictly (`^[A-Za-z_][A-Za-z0-9_]*$`, max 128 chars).
pub fn validate_identifier(ident: &str) -> Result<&str> {
    if ident.is_empty() || ident.len() > MAX_IDENTIFIER_LEN {
        return Err(DbError::Query(format!(
            "Invalid SQL identifier '{ident}': must be 1..={MAX_IDENTIFIER_LEN} characters"
        )));
    }
    let bytes = ident.as_bytes();
    let first = bytes[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(DbError::Query(format!(
            "Invalid SQL identifier '{ident}': must start with ASCII letter or underscore"
        )));
    }
    if !bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(DbError::Query(format!(
            "Invalid SQL identifier '{ident}': only ASCII alphanumeric and underscore allowed"
        )));
    }
    Ok(ident)
}

fn quote_ident(ident: &str) -> Result<String> {
    let valid = validate_identifier(ident)?;
    Ok(format!("\"{valid}\""))
}

fn check_table_allowed(
    schema: Option<&str>,
    table: &str,
    allowed_tables: &BTreeSet<String>,
) -> Result<()> {
    let _ = validate_identifier(table)?;
    if let Some(s) = schema {
        let _ = validate_identifier(s)?;
        if allowed_tables.contains(table) || allowed_tables.contains(&format!("{s}.{table}")) {
            return Ok(());
        }
        return Err(DbError::Query(format!(
            "Unauthorized table '{s}.{table}': not in authorized table allowlist"
        )));
    }
    if allowed_tables.contains(table) {
        return Ok(());
    }
    Err(DbError::Query(format!(
        "Unauthorized table '{table}': not in authorized table allowlist"
    )))
}

fn open_sqlite_read_only(db_path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch("PRAGMA query_only = ON;")?;
    Ok(conn)
}

fn qualify_table(schema: Option<&str>, table: &str) -> Result<String> {
    let q_table = quote_ident(table)?;
    match schema {
        Some(s) => {
            let q_schema = quote_ident(s)?;
            Ok(format!("{q_schema}.{q_table}"))
        }
        None => Ok(q_table),
    }
}

fn json_to_sql_value(val: &Value) -> Result<SqlValue> {
    match val {
        Value::Null => Ok(SqlValue::Null),
        Value::Bool(b) => Ok(SqlValue::Integer(if *b { 1 } else { 0 })),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(SqlValue::Integer(i))
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    Ok(SqlValue::Integer(u as i64))
                } else {
                    Ok(SqlValue::Real(u as f64))
                }
            } else if let Some(f) = n.as_f64() {
                Ok(SqlValue::Real(f))
            } else {
                Err(DbError::Query(format!("Unsupported numeric filter value: {n}")))
            }
        }
        Value::String(s) => Ok(SqlValue::Text(s.clone())),
        Value::Array(_) | Value::Object(_) => Err(DbError::Query(
            "Filter value must be a scalar (null, boolean, number, or string)".into(),
        )),
    }
}

fn sql_value_ref_to_json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Number(i.into()),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => {
            let mut hex = String::with_capacity(2 + bytes.len() * 2);
            hex.push_str("0x");
            for b in bytes {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{b:02x}");
            }
            Value::String(hex)
        }
    }
}

fn build_where_clause(filters: &[HarnessFilterClause]) -> Result<(String, Vec<SqlValue>)> {
    if filters.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut predicates = Vec::with_capacity(filters.len());
    let mut params = Vec::new();
    for f in filters {
        let q_col = quote_ident(&f.column)?;
        match f.op.as_str() {
            "eq" | "ne" | "gt" | "gte" | "lt" | "lte" => {
                let sql_op = match f.op.as_str() {
                    "eq" => "=",
                    "ne" => "!=",
                    "gt" => ">",
                    "gte" => ">=",
                    "lt" => "<",
                    "lte" => "<=",
                    _ => unreachable!(),
                };
                let raw_val = f.value.as_ref().ok_or_else(|| {
                    DbError::Query(format!(
                        "Filter operator '{}' on column '{}' requires a value",
                        f.op, f.column
                    ))
                })?;
                let sql_val = json_to_sql_value(raw_val)?;
                params.push(sql_val);
                let idx = params.len();
                predicates.push(format!("{q_col} {sql_op} ?{idx}"));
            }
            "isNull" => {
                predicates.push(format!("{q_col} IS NULL"));
            }
            "isNotNull" => {
                predicates.push(format!("{q_col} IS NOT NULL"));
            }
            other => {
                return Err(DbError::Query(format!(
                    "Unsupported filter operator '{other}'"
                )));
            }
        }
    }
    Ok((format!(" WHERE {}", predicates.join(" AND ")), params))
}

fn build_select_sql(
    query: &HarnessStructuredQuery,
    effective_limit: Option<usize>,
) -> Result<(String, String, Vec<SqlValue>)> {
    let q_table = qualify_table(query.schema.as_deref(), &query.table)?;

    let projection = if query.columns.is_empty() {
        "*".to_string()
    } else {
        let mut quoted = Vec::with_capacity(query.columns.len());
        for col in &query.columns {
            quoted.push(quote_ident(col)?);
        }
        quoted.join(", ")
    };

    let (where_sql, params) = build_where_clause(&query.filters)?;

    let order_sql = if query.order_by.is_empty() {
        String::new()
    } else {
        let mut parts = Vec::with_capacity(query.order_by.len());
        for o in &query.order_by {
            let q_col = quote_ident(&o.column)?;
            let dir = if o.desc { "DESC" } else { "ASC" };
            parts.push(format!("{q_col} {dir}"));
        }
        format!(" ORDER BY {}", parts.join(", "))
    };

    let limit_sql = match effective_limit {
        Some(n) => format!(" LIMIT {n}"),
        None => String::new(),
    };

    let select_sql = format!("SELECT {projection} FROM {q_table}{where_sql}{order_sql}{limit_sql}");
    let count_sql = format!("SELECT COUNT(*) FROM {q_table}{where_sql}");
    Ok((select_sql, count_sql, params))
}

fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        return Err(DbError::Query("Query cancelled".into()));
    }
    Ok(())
}

/// Describes a single authorized SQLite table (columns, types, nullability, primary key).
pub fn sqlite_describe_table(
    db_path: &Path,
    schema: Option<&str>,
    table: &str,
    allowed_tables: &BTreeSet<String>,
) -> Result<HarnessTableDescription> {
    check_table_allowed(schema, table, allowed_tables)?;
    let conn = open_sqlite_read_only(db_path)?;

    let q_table = quote_ident(table)?;
    let pragma_sql = match schema {
        Some(s) => {
            let q_schema = quote_ident(s)?;
            format!("PRAGMA {q_schema}.table_info({q_table})")
        }
        None => format!("PRAGMA table_info({q_table})"),
    };

    let mut stmt = conn.prepare(&pragma_sql)?;
    let mut rows = stmt.query([])?;
    let mut columns = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        let data_type: String = row.get(2)?;
        let notnull: i64 = row.get(3)?;
        let pk: i64 = row.get(5)?;
        columns.push(HarnessColumnInfo {
            name,
            data_type,
            nullable: notnull == 0,
            is_primary_key: pk > 0,
        });
    }

    if columns.is_empty() {
        return Err(DbError::Query(format!("Table '{table}' not found")));
    }

    Ok(HarnessTableDescription {
        schema: schema.map(String::from),
        table: table.to_string(),
        columns,
    })
}

/// Executes a bounded, snapshot-consistent preview query against an authorized SQLite table.
/// Sets `truncated = true` when the query produces more than `max_rows` rows, and computes `total_known`.
pub fn sqlite_preview_query(
    db_path: &Path,
    query: &HarnessStructuredQuery,
    allowed_tables: &BTreeSet<String>,
    max_rows: usize,
    cancel: Arc<AtomicBool>,
) -> Result<HarnessQueryBatch> {
    check_cancelled(&cancel)?;
    check_table_allowed(query.schema.as_deref(), &query.table, allowed_tables)?;

    let effective_max = match query.limit {
        Some(l) => l.min(max_rows),
        None => max_rows,
    };
    let fetch_limit = effective_max.saturating_add(1);
    let (select_sql, count_sql, params) = build_select_sql(query, Some(fetch_limit))?;

    let mut conn = open_sqlite_read_only(db_path)?;
    let tx = conn.transaction()?;

    check_cancelled(&cancel)?;

    let (columns, mut rows) = {
        let mut stmt = tx.prepare(&select_sql)?;
        let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let col_count = col_names.len();
        let mut iter = stmt.query(params_from_iter(params.iter()))?;
        let mut collected = Vec::new();
        let mut row_idx = 0usize;
        while let Some(row) = iter.next()? {
            if row_idx % 64 == 0 {
                check_cancelled(&cancel)?;
            }
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                vals.push(sql_value_ref_to_json(row.get_ref(i)?));
            }
            collected.push(vals);
            row_idx += 1;
        }
        (col_names, collected)
    };

    let has_more = rows.len() > effective_max;
    if has_more {
        rows.truncate(effective_max);
    }

    let total_known = if !has_more {
        Some(rows.len() as u64)
    } else {
        check_cancelled(&cancel)?;
        let raw_total: i64 = tx.query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;
        let raw_u64 = raw_total.max(0) as u64;
        let capped = match query.limit {
            Some(l) => raw_u64.min(l as u64),
            None => raw_u64,
        };
        Some(capped)
    };

    // Determine whether the preview was truncated relative to the underlying table/query.
    let truncated = has_more || total_known.map(|t| t > rows.len() as u64).unwrap_or(false);

    Ok(HarnessQueryBatch {
        columns,
        rows,
        truncated,
        total_known,
        snapshot_consistent: true,
    })
}

/// Streams all matching rows from an authorized SQLite table in fixed-size batches.
/// Checks `cancel` before starting and between every batch.
pub fn sqlite_stream_query<F>(
    db_path: &Path,
    query: &HarnessStructuredQuery,
    allowed_tables: &BTreeSet<String>,
    batch_size: usize,
    cancel: Arc<AtomicBool>,
    mut on_batch: F,
) -> Result<u64>
where
    F: FnMut(&[String], &[Vec<Value>]) -> Result<()>,
{
    check_cancelled(&cancel)?;
    check_table_allowed(query.schema.as_deref(), &query.table, allowed_tables)?;

    let batch_cap = if batch_size == 0 {
        DEFAULT_STREAM_BATCH_SIZE
    } else {
        batch_size
    };

    let (select_sql, _count_sql, params) = build_select_sql(query, query.limit)?;

    let mut conn = open_sqlite_read_only(db_path)?;
    let tx = conn.transaction()?;

    let mut stmt = tx.prepare(&select_sql)?;
    let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let col_count = col_names.len();
    let mut iter = stmt.query(params_from_iter(params.iter()))?;

    let mut batch: Vec<Vec<Value>> = Vec::with_capacity(batch_cap);
    let mut total_rows: u64 = 0;

    while let Some(row) = iter.next()? {
        if batch.is_empty() {
            check_cancelled(&cancel)?;
        }
        let mut vals = Vec::with_capacity(col_count);
        for i in 0..col_count {
            vals.push(sql_value_ref_to_json(row.get_ref(i)?));
        }
        batch.push(vals);
        total_rows += 1;

        if batch.len() >= batch_cap {
            on_batch(&col_names, &batch)?;
            batch.clear();
            check_cancelled(&cancel)?;
        }
    }

    if !batch.is_empty() {
        check_cancelled(&cancel)?;
        on_batch(&col_names, &batch)?;
    }

    Ok(total_rows)
}
