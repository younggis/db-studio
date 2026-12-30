//! Embedded SQLite / SpatiaLite adapter powered by `rusqlite` (bundled).

use std::time::Instant;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Number, Value};

use crate::{ColumnInfo, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

pub(crate) fn open_sqlite(path: &str, read_only: bool) -> Result<Connection> {
    if path == ":memory:" {
        return Ok(Connection::open_in_memory()?);
    }
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
    };
    Ok(Connection::open_with_flags(path, flags)?)
}

pub fn sqlite_version(path: &str) -> Result<String> {
    let conn = open_sqlite(path, true)?;
    let version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0))?;
    Ok(format!("SQLite {version}"))
}

pub fn list_tables(path: &str, schema: &str, limit: usize) -> Result<Vec<TableInfo>> {
    let conn = open_sqlite(path, true)?;
    let mut stmt = conn.prepare(
        "SELECT name, type FROM sqlite_master \
         WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
         ORDER BY type, name LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        Ok(TableInfo {
            schema: schema.to_string(),
            name: r.get(0)?,
            table_type: r.get(1)?,
            estimated_rows: None,
            geometry_columns: Vec::new(),
            distribution: None,
            time_series_kind: None,
            stable_name: None,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

pub fn list_columns(path: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    let conn = open_sqlite(path, true)?;
    let escaped = table.replace('"', "\"\"");
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{escaped}\")"))?;
    let rows = stmt.query_map([], |r| {
        let notnull: i64 = r.get(3)?;
        let pk: i64 = r.get(5)?;
        Ok(ColumnInfo {
            name: r.get(1)?,
            data_type: r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "ANY".into()),
            nullable: notnull == 0,
            primary_key: pk > 0,
            default_value: r.get(4)?,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn value_ref_to_json(v: ValueRef<'_>) -> (Value, usize) {
    match v {
        ValueRef::Null => (Value::Null, 4),
        ValueRef::Integer(i) => (Value::from(i), 16),
        ValueRef::Real(f) => (
            Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null),
            20,
        ),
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
    }
}

pub fn execute_query(path: &str, sql: &str, max_rows: usize) -> Result<QueryResult> {
    execute_query_inner(path, sql, max_rows, PREVIEW_MAX_BYTES)
}

pub fn execute_query_full(path: &str, sql: &str) -> Result<QueryResult> {
    execute_query_inner(path, sql, usize::MAX / 4, usize::MAX / 4)
}

fn strip_leading_sql_comments(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map(|(_, after)| after).unwrap_or("");
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map(|(_, after)| after).unwrap_or("");
        } else {
            return s;
        }
    }
}

fn is_read_query(sql: &str) -> bool {
    let lead = strip_leading_sql_comments(sql);
    let upper = lead.to_ascii_uppercase();
    upper.starts_with("SELECT")
        || upper.starts_with("WITH")
        || upper.starts_with("PRAGMA")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("VALUES")
        || upper.starts_with('(')
}

pub(crate) fn execute_query_inner(path: &str, sql: &str, max_rows: usize, max_bytes: usize) -> Result<QueryResult> {
    let started = Instant::now();
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Ok(QueryResult {
            vector_columns: Vec::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
            duration_ms: 0,
            command: "EMPTY".into(),
            preview: None,
            graph: None,
        });
    }

    let is_read = is_read_query(trimmed);

    let conn = open_sqlite(path, false)?;
    if !is_read {
        let affected = conn.execute(trimmed, [])?;
        let command = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("EXEC")
            .to_ascii_uppercase();
        return Ok(QueryResult {
            vector_columns: Vec::new(),
            columns: vec!["affected_rows".into()],
            rows: vec![{
                let mut m = Map::new();
                m.insert("affected_rows".into(), Value::from(affected as i64));
                m
            }],
            row_count: affected,
            duration_ms: started.elapsed().as_millis() as u64,
            command,
            preview: None,
            graph: None,
        });
    }

    let mut stmt = conn.prepare(trimmed)?;
    let columns: Vec<String> = crate::unique_columns(
        stmt.column_names().iter().map(|s| s.to_string()).collect(),
    );
    let col_count = columns.len();
    let mut rows_iter = stmt.query([])?;
    let mut rows = Vec::with_capacity(max_rows.min(1024));
    let mut total_bytes = 0usize;
    let mut has_more = false;
    let mut omitted_rows = 0usize;

    while let Some(row) = rows_iter.next()? {
        if has_more || rows.len() >= max_rows || total_bytes >= max_bytes {
            has_more = true;
            omitted_rows += 1;
            continue;
        }
        let before = total_bytes;
        let mut obj = Map::with_capacity(col_count);
        for (i, col_name) in columns.iter().enumerate() {
            let raw = row.get_ref(i)?;
            if matches!(raw,ValueRef::Text(text) if text.len() > max_bytes.saturating_sub(total_bytes)) {
                has_more=true;
                break;
            }
            let (val, est) = value_ref_to_json(raw);
            total_bytes += est + col_name.len() + 3;
            obj.insert(col_name.clone(), val);
        }
        if has_more || total_bytes > max_bytes {
            total_bytes = before;
            has_more = true;
            omitted_rows += 1;
        } else {rows.push(obj);}
    }

    let row_count = rows.len() + omitted_rows;
    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        rows,
        row_count,
        duration_ms: started.elapsed().as_millis() as u64,
        command: "SELECT".into(),
        preview: if has_more {
            Some(QueryPreviewMeta {
                has_more,
                omitted_rows,
                omitted_cells: 0,
            total_bytes,
            })
        } else {
            None
        },
        graph: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_sqlite_create_insert_and_bounded_select() {
        let dir = std::env::temp_dir().join(format!("dbstudio-dbcore-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.sqlite");
        let p = db_path.display().to_string();

        execute_query(&p, "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)", 100).unwrap();
        execute_query(&p, "INSERT INTO items (name) VALUES ('alpha'), ('beta'), ('gamma')", 100).unwrap();

        let tables = list_tables(&p, "main", 100).unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "items");

        let cols = list_columns(&p, "items").unwrap();
        assert_eq!(cols.len(), 2);
        assert!(cols[0].primary_key);

        let res = execute_query(&p, "SELECT id, name FROM items ORDER BY id", 2).unwrap();
        assert_eq!(res.rows.len(), 2);
        assert_eq!(res.preview.as_ref().unwrap().has_more, true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_read_query_skips_leading_comments_and_recognizes_values() {
        assert!(is_read_query("-- comment\nSELECT 1"));
        assert!(is_read_query("/* block */\n  /* nested */ WITH cte AS (SELECT 1) SELECT * FROM cte"));
        assert!(is_read_query("VALUES (1, 2), (3, 4)"));
        assert!(is_read_query("(SELECT 1) UNION (SELECT 2)"));
        assert!(!is_read_query("/* comment */ INSERT INTO t VALUES (1)"));
        assert!(!is_read_query("-- c\nUPDATE t SET a = 1"));
    }
}
