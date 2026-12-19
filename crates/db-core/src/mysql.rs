//! MySQL / MariaDB async adapter powered by `mysql_async`.

use std::time::Instant;

use mysql_async::prelude::*;
use mysql_async::{Conn, OptsBuilder, Pool, Value as MyVal};
use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

async fn connect_mysql(profile: &ConnectionProfile) -> Result<(Pool, Conn)> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(3306);
    let user = profile.user.as_deref().unwrap_or("root");
    let pass = profile.password.as_deref().unwrap_or("");
    let db = profile.database.as_deref().unwrap_or("");

    let mut opts = OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(user))
        .pass(Some(pass));
    if !db.is_empty() {
        opts = opts.db_name(Some(db));
    }

    let pool = Pool::new(opts);
    let conn = pool
        .get_conn()
        .await
        .map_err(|e| DbError::Connection(format!("MySQL connect failed: {e}")))?;
    Ok((pool, conn))
}

fn mysql_val_to_json(v: MyVal) -> Value {
    match v {
        MyVal::NULL => Value::Null,
        MyVal::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => Value::String(s),
            Err(e) => Value::String(format!("<BLOB {} bytes>", e.into_bytes().len())),
        },
        MyVal::Int(i) => Value::from(i),
        MyVal::UInt(u) => Value::from(u),
        MyVal::Float(f) => Number::from_f64(f as f64).map(Value::Number).unwrap_or(Value::Null),
        MyVal::Double(d) => Number::from_f64(d).map(Value::Number).unwrap_or(Value::Null),
        MyVal::Date(y, m, d, h, min, s, us) => {
            if h == 0 && min == 0 && s == 0 && us == 0 {
                Value::String(format!("{y:04}-{m:02}-{d:02}"))
            } else {
                Value::String(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"))
            }
        }
        MyVal::Time(neg, days, h, min, s, _us) => {
            let sign = if neg { "-" } else { "" };
            Value::String(format!("{sign}{}:{min:02}:{s:02}", days * 24 + h as u32))
        }
    }
}

pub async fn mysql_version(profile: &ConnectionProfile) -> Result<String> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let ver: Option<String> = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(ver.unwrap_or_else(|| "MySQL".into()))
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let rows: Vec<String> = conn
        .query("SELECT SCHEMA_NAME FROM INFORMATION_SCHEMA.SCHEMATA ORDER BY SCHEMA_NAME")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(rows)
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let rows: Vec<(String, String, Option<i64>)> = conn
        .exec(
            "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS FROM INFORMATION_SCHEMA.TABLES \
             WHERE TABLE_SCHEMA = ? ORDER BY TABLE_TYPE, TABLE_NAME LIMIT ?",
            (schema, limit as u64),
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(rows
        .into_iter()
        .map(|(name, ttype, est)| TableInfo {
            schema: schema.to_string(),
            name,
            table_type: if ttype.contains("VIEW") { "view".into() } else { "table".into() },
            estimated_rows: est,
            geometry_columns: Vec::new(),
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let rows: Vec<(String, String, String, String, Option<String>)> = conn
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT \
             FROM INFORMATION_SCHEMA.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            (schema, table),
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(rows
        .into_iter()
        .map(|(name, data_type, nullable, key, default_value)| ColumnInfo {
            name,
            data_type,
            nullable: nullable == "YES",
            primary_key: key == "PRI",
            default_value,
        })
        .collect())
}

pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }
    let (pool, mut conn) = connect_mysql(profile).await?;
    let mut result = conn
        .query_iter(trimmed)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let columns: Vec<String> = result
        .columns()
        .as_ref()
        .map(|cols| cols.iter().map(|c| c.name_str().to_string()).collect())
        .unwrap_or_default();

    let rows: Vec<mysql_async::Row> = result
        .collect()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(result);
    drop(conn);
    let _ = pool.disconnect().await;

    let mut out_rows = Vec::with_capacity(rows.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    for mut row in rows {
        if out_rows.len() >= max_rows || total_bytes >= PREVIEW_MAX_BYTES {
            omitted_rows += 1;
            continue;
        }
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let val = row.take::<MyVal, _>(i).map(mysql_val_to_json).unwrap_or(Value::Null);
            total_bytes += val.to_string().len() + col.len() + 3;
            obj.insert(col.clone(), val);
        }
        out_rows.push(obj);
    }

    Ok(QueryResult {
        columns,
        row_count: out_rows.len(),
        rows: out_rows,
        duration_ms: started.elapsed().as_millis() as u64,
        command: trimmed
            .split_whitespace()
            .next()
            .unwrap_or("QUERY")
            .to_ascii_uppercase(),
        preview: if omitted_rows > 0 {
            Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows,
                total_bytes,
            })
        } else {
            None
        },
    })
}
