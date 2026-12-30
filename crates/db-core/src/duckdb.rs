//! In-process embedded DuckDB adapter powered by `duckdb` (`bundled`).
//!
//! Zero external CLI or DLL installation required. `:memory:` sessions are
//! cached in-process per database key so tables created in one query remain
//! visible to subsequent queries in the same app session.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use duckdb::types::ValueRef;
use duckdb::{AccessMode, Config, Connection};
use serde_json::{Map, Number, Value};

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

static MEMORY_CONNS: OnceLock<Mutex<HashMap<String, Connection>>> = OnceLock::new();

fn memory_store() -> &'static Mutex<HashMap<String, Connection>> {
    MEMORY_CONNS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_memory_path(path: &str) -> bool {
    let trimmed = path.trim();
    trimmed.is_empty() || trimmed == ":memory:"
}

fn open_file_connection(path: &str, read_only: bool) -> Result<Connection> {
    let mut cfg = Config::default();
    if read_only {
        cfg = cfg
            .access_mode(AccessMode::ReadOnly)
            .map_err(|e| DbError::Connection(format!("DuckDB 只读模式设置失败：{e}")))?;
    }
    Connection::open_with_flags(path.trim(), cfg)
        .map_err(|e| DbError::Connection(format!("打开 DuckDB 数据库失败：{e}")))
}

pub(crate) fn with_connection<T>(
    path: &str,
    read_only: bool,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    if is_memory_path(path) {
        let mut guard = memory_store()
            .lock()
            .map_err(|_| DbError::Connection("DuckDB 内存连接锁异常".into()))?;
        let key = path.trim().to_string();
        if !guard.contains_key(&key) {
            let conn = Connection::open_in_memory()
                .map_err(|e| DbError::Connection(format!("创建 DuckDB 内存库失败：{e}")))?;
            guard.insert(key.clone(), conn);
        }
        let conn = guard.get(&key).expect("memory connection inserted");
        f(conn)
    } else {
        let conn = open_file_connection(path, read_only)?;
        f(&conn)
    }
}

fn value_ref_to_json(v: ValueRef<'_>) -> (Value, usize) {
    match v {
        ValueRef::Null => (Value::Null, 4),
        ValueRef::Boolean(b) => (Value::Bool(b), 5),
        ValueRef::TinyInt(i) => (Value::from(i as i64), 8),
        ValueRef::SmallInt(i) => (Value::from(i as i64), 10),
        ValueRef::Int(i) => (Value::from(i as i64), 12),
        ValueRef::BigInt(i) => (Value::from(i), 16),
        ValueRef::HugeInt(i) => {
            if let Ok(n) = i64::try_from(i) {
                (Value::from(n), 18)
            } else {
                let s = i.to_string();
                let len = s.len() + 2;
                (Value::String(s), len)
            }
        }
        ValueRef::UTinyInt(i) => (Value::from(i as u64), 8),
        ValueRef::USmallInt(i) => (Value::from(i as u64), 10),
        ValueRef::UInt(i) => (Value::from(i as u64), 12),
        ValueRef::UBigInt(i) => (Value::from(i), 16),
        ValueRef::Float(f) => (
            Number::from_f64(f as f64).map(Value::Number).unwrap_or(Value::Null),
            16,
        ),
        ValueRef::Double(f) => (
            Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null),
            20,
        ),
        ValueRef::Decimal(d) => {
            let s = d.to_string();
            let len = s.len() + 2;
            (Value::String(s), len)
        }
        ValueRef::Text(bytes) => {
            let s = String::from_utf8_lossy(bytes).into_owned();
            let len = s.len() + 2;
            (Value::String(s), len)
        }
        ValueRef::Blob(bytes) => {
            let hex = if bytes.len() <= 16 * 1024 * 1024 {
                let mut h = String::with_capacity(2 + bytes.len() * 2);
                h.push_str("0x");
                for b in bytes {
                    use std::fmt::Write;
                    let _ = write!(&mut h, "{b:02x}");
                }
                h
            } else {
                format!("<BLOB {} bytes>", bytes.len())
            };
            let len = hex.len() + 2;
            (Value::String(hex), len)
        }
        ValueRef::Date32(d) => {
            let s = format!("date32({d})");
            let len = s.len() + 2;
            (Value::String(s), len)
        }
        ValueRef::Time64(_, t) => {
            let s = format!("time64({t})");
            let len = s.len() + 2;
            (Value::String(s), len)
        }
        ValueRef::Timestamp(_, t) => {
            let s = format!("timestamp({t})");
            let len = s.len() + 2;
            (Value::String(s), len)
        }
        other => {
            let s = format!("{other:?}");
            let len = s.len() + 2;
            (Value::String(s), len)
        }
    }
}

fn quote_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn duckdb_version(path: &str) -> Result<String> {
    with_connection(path, !is_memory_path(path), |conn| {
        let ver: String = conn
            .query_row("SELECT version()", [], |r| r.get(0))
            .map_err(|e| DbError::Query(format!("读取 DuckDB 版本失败：{e}")))?;
        Ok(format!("DuckDB {ver}"))
    })
}

pub fn list_schemas(path: &str) -> Result<Vec<String>> {
    with_connection(path, !is_memory_path(path), |conn| {
        let mut stmt = conn
            .prepare(
                "SELECT schema_name FROM information_schema.schemata \
                 WHERE catalog_name = current_database() ORDER BY 1",
            )
            .map_err(|e| DbError::Query(e.to_string()))?;
        let mut rows = stmt.query([]).map_err(|e| DbError::Query(e.to_string()))?;
        let mut schemas = Vec::new();
        while let Some(row) = rows.next().map_err(|e| DbError::Query(e.to_string()))? {
            if let Ok(name) = row.get::<_, String>(0) {
                schemas.push(name);
            }
        }
        if schemas.is_empty() {
            Ok(vec!["main".into()])
        } else {
            Ok(schemas)
        }
    })
}

pub fn list_tables(path: &str, schema: &str, limit: usize) -> Result<Vec<TableInfo>> {
    let effective_schema = if schema.trim().is_empty() { "main" } else { schema.trim() };
    with_connection(path, !is_memory_path(path), |conn| {
        let sql = format!(
            "SELECT table_schema, table_name, table_type \
             FROM information_schema.tables \
             WHERE table_schema = {} \
             ORDER BY table_type, table_name LIMIT {}",
            quote_string(effective_schema),
            limit.max(1)
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| DbError::Query(e.to_string()))?;
        let mut rows = stmt.query([]).map_err(|e| DbError::Query(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| DbError::Query(e.to_string()))? {
            let schema_name: String = row.get(0).unwrap_or_else(|_| effective_schema.to_string());
            let name: String = row.get(1).map_err(|e| DbError::Query(e.to_string()))?;
            let raw_type: String = row.get(2).unwrap_or_else(|_| "BASE TABLE".to_string());
            let table_type = if raw_type.to_ascii_uppercase().contains("VIEW") {
                "view"
            } else {
                "table"
            }
            .to_string();
            out.push(TableInfo {
                schema: schema_name,
                name,
                table_type,
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            });
        }
        Ok(out)
    })
}

pub fn list_columns(path: &str, schema: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    let effective_schema = if schema.trim().is_empty() { "main" } else { schema.trim() };
    with_connection(path, !is_memory_path(path), |conn| {
        let sql = format!(
            "SELECT column_name, data_type, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_schema = {} AND table_name = {} \
             ORDER BY ordinal_position",
            quote_string(effective_schema),
            quote_string(table)
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| DbError::Query(e.to_string()))?;
        let mut rows = stmt.query([]).map_err(|e| DbError::Query(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| DbError::Query(e.to_string()))? {
            let name: String = row.get(0).map_err(|e| DbError::Query(e.to_string()))?;
            let data_type: String = row.get(1).unwrap_or_else(|_| "ANY".to_string());
            let is_nullable: String = row.get(2).unwrap_or_else(|_| "YES".to_string());
            let default_value: Option<String> = row.get(3).ok();
            out.push(ColumnInfo {
                name,
                data_type,
                nullable: is_nullable.eq_ignore_ascii_case("YES"),
                primary_key: false,
                default_value,
            });
        }
        Ok(out)
    })
}

fn execute_query_inner(
    path: &str,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    with_connection(path, false, |conn| {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return Ok(QueryResult {
                vector_columns: Vec::new(),
                columns: Vec::new(),
                rows: Vec::new(),
                row_count: 0,
                duration_ms: 0,
                command: String::new(),
                preview: None,
                graph: None,
            });
        }

        // DuckDB's `execute_batch` handles DDL/multi-statement scripts without rows cleanly.
        let mut stmt = match conn.prepare(trimmed) {
            Ok(s) => s,
            Err(e) => {
                // Multi-statement scripts (e.g. CREATE TABLE ...; INSERT ...;) fall back to execute_batch.
                let msg = e.to_string();
                if msg.contains("more than one statement") || trimmed.contains(';') {
                    conn.execute_batch(trimmed)
                        .map_err(|be| DbError::Query(be.to_string()))?;
                    return Ok(QueryResult {
                        vector_columns: Vec::new(),
                        columns: Vec::new(),
                        rows: Vec::new(),
                        row_count: 0,
                        duration_ms: started.elapsed().as_millis() as u64,
                        command: String::new(),
                        preview: None,
                        graph: None,
                    });
                }
                return Err(DbError::Query(msg));
            }
        };

        let mut query_rows = stmt.query([]).map_err(|e| DbError::Query(e.to_string()))?;
        let col_count = query_rows.as_ref().map(|s| s.column_count()).unwrap_or(0);
        if col_count == 0 {
            return Ok(QueryResult {
                vector_columns: Vec::new(),
                columns: Vec::new(),
                rows: Vec::new(),
                row_count: 0,
                duration_ms: started.elapsed().as_millis() as u64,
                command: String::new(),
                preview: None,
                graph: None,
            });
        }

        let raw_cols: Vec<String> = query_rows
            .as_ref()
            .map(|s| {
                (0..col_count)
                    .map(|i| s.column_name(i).map(String::clone).unwrap_or_else(|_| format!("col_{i}")))
                    .collect()
            })
            .unwrap_or_default();
        let columns = crate::unique_columns(raw_cols);

        let mut rows: Vec<Map<String, Value>> = Vec::new();
        let mut total_rows = 0usize;
        let mut approx_bytes = 0usize;
        let mut omitted_rows = 0usize;
        let mut truncated_by_bytes = false;

        while let Some(row) = query_rows.next().map_err(|e| DbError::Query(e.to_string()))? {
            total_rows += 1;
            if rows.len() >= max_rows || truncated_by_bytes {
                omitted_rows += 1;
                continue;
            }
            let mut map = Map::with_capacity(col_count);
            let mut row_bytes = 2usize;
            for (idx, col) in columns.iter().enumerate() {
                let (val, len) = match row.get_ref(idx) {
                    Ok(vref) => value_ref_to_json(vref),
                    Err(_) => (Value::Null, 4),
                };
                row_bytes += col.len() + len + 4;
                map.insert(col.clone(), val);
            }
            if !rows.is_empty() && approx_bytes + row_bytes > max_bytes {
                truncated_by_bytes = true;
                omitted_rows += 1;
                continue;
            }
            approx_bytes += row_bytes;
            rows.push(map);
        }

        let preview = if omitted_rows > 0 || truncated_by_bytes {
            Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows,
                omitted_cells: 0,
            total_bytes: approx_bytes,
            })
        } else {
            None
        };

        Ok(QueryResult {
            vector_columns: Vec::new(),
            columns,
            rows,
            row_count: total_rows,
            duration_ms: started.elapsed().as_millis() as u64,
            command: String::new(),
            preview,
            graph: None,
        })
    })
}

pub fn execute_query(path: &str, sql: &str, max_rows: usize) -> Result<QueryResult> {
    execute_query_inner(path, sql, max_rows, PREVIEW_MAX_BYTES)
}

pub fn execute_query_full(path: &str, sql: &str) -> Result<QueryResult> {
    execute_query_inner(path, sql, usize::MAX / 4, usize::MAX / 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_process_memory_persists_across_queries() {
        let key = ":memory:";
        let ver = duckdb_version(key).expect("duckdb version");
        assert!(ver.starts_with("DuckDB v"), "unexpected version: {ver}");

        execute_query(key, "DROP TABLE IF EXISTS duck_test_items;", 10).unwrap();
        execute_query(key, "CREATE TABLE duck_test_items (id INTEGER, name VARCHAR, score DOUBLE);", 10).unwrap();
        execute_query(key, "INSERT INTO duck_test_items VALUES (1, 'alpha', 9.5), (2, 'beta', 8.0), (3, 'gamma', 7.25);", 10).unwrap();

        let tables = list_tables(key, "main", 100).unwrap();
        assert!(tables.iter().any(|t| t.name == "duck_test_items"));

        let cols = list_columns(key, "main", "duck_test_items").unwrap();
        assert_eq!(cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["id", "name", "score"]);

        let res = execute_query(key, "SELECT id, name, score FROM duck_test_items ORDER BY id", 2).unwrap();
        assert_eq!(res.columns, vec!["id", "name", "score"]);
        assert_eq!(res.rows.len(), 2);
        assert_eq!(res.row_count, 3);
        let meta = res.preview.expect("expected preview cap");
        assert!(meta.has_more);
        assert_eq!(meta.omitted_rows, 1);

        execute_query(key, "DROP TABLE IF EXISTS duck_test_items;", 10).unwrap();
    }
}
