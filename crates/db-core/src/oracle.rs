//! Oracle async adapter powered by pure-Rust `oracle-rs` (TNS/TTC Thin Mode).
//!
//! Zero OCI / ODPI-C / Oracle Instant Client DLL dependencies required.

use std::time::Instant;

use oracle_rs::{Config, Connection, Value as OraVal};
use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

pub(crate) async fn connect_oracle(profile: &ConnectionProfile) -> Result<Connection> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(1521);
    let service = profile
        .service_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(profile.database.as_deref())
        .unwrap_or("FREEPDB1");
    let user = profile.user.as_deref().unwrap_or("system");
    let pass = profile.password.as_deref().unwrap_or("");

    let config = Config::new(host, port, service, user, pass);
    Connection::connect_with_config(config)
        .await
        .map_err(|e| DbError::Connection(format!("Oracle connect failed: {e}")))
}

fn ora_val_to_json(v: &OraVal) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    if let Some(i) = v.as_i64() {
        return Value::from(i);
    }
    if let Some(f) = v.as_f64() {
        return Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Some(s) = v.as_str() {
        return Value::String(s.to_string());
    }
    Value::String(format!("{v:?}"))
}

pub async fn oracle_version(profile: &ConnectionProfile) -> Result<String> {
    let conn = connect_oracle(profile).await?;
    let res = conn
        .query("SELECT banner FROM v$version WHERE ROWNUM = 1", &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let ver = res
        .rows
        .first()
        .and_then(|r| r.get_string(0))
        .unwrap_or("Oracle Database")
        .to_string();
    Ok(ver)
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let conn = connect_oracle(profile).await?;
    let res = conn
        .query("SELECT username FROM all_users ORDER BY username", &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res
        .rows
        .iter()
        .filter_map(|r| r.get_string(0).map(|s| s.to_string()))
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let conn = connect_oracle(profile).await?;
    let owner = schema.trim().to_ascii_uppercase();
    let sql = format!(
        "SELECT table_name, 'TABLE' AS obj_type FROM all_tables WHERE owner = '{owner}' \
         UNION ALL \
         SELECT view_name, 'VIEW' AS obj_type FROM all_views WHERE owner = '{owner}' \
         ORDER BY obj_type, table_name \
         FETCH FIRST {limit} ROWS ONLY"
    );
    let res = conn
        .query(&sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res
        .rows
        .iter()
        .map(|r| {
            let name = r.get_string(0).unwrap_or("").to_string();
            let otype = r.get_string(1).unwrap_or("TABLE");
            TableInfo {
                schema: owner.clone(),
                name,
                table_type: if otype == "VIEW" { "view".into() } else { "table".into() },
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            }
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let conn = connect_oracle(profile).await?;
    let owner = schema.trim().to_ascii_uppercase().replace('\'', "''");
    let tbl = table.trim().to_ascii_uppercase().replace('\'', "''");
    let sql = format!(
        "SELECT c.column_name, c.data_type, c.nullable, c.data_default, \
                CASE WHEN EXISTS ( \
                  SELECT 1 \
                  FROM all_constraints pk \
                  JOIN all_cons_columns pkc \
                    ON pkc.owner = pk.owner AND pkc.constraint_name = pk.constraint_name \
                   AND pkc.table_name = pk.table_name \
                  WHERE pk.constraint_type = 'P' \
                    AND pk.owner = c.owner AND pk.table_name = c.table_name \
                    AND pkc.column_name = c.column_name \
                ) THEN 1 ELSE 0 END AS is_pk \
         FROM all_tab_columns c \
         WHERE c.owner = '{owner}' AND c.table_name = '{tbl}' \
         ORDER BY c.column_id"
    );
    let res = conn
        .query(&sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res
        .rows
        .iter()
        .map(|r| ColumnInfo {
            name: r.get_string(0).unwrap_or("").to_string(),
            data_type: r.get_string(1).unwrap_or("").to_string(),
            nullable: r.get_string(2).unwrap_or("Y") == "Y",
            primary_key: r.get_i64(4).unwrap_or(0) == 1,
            default_value: r.get_string(3).map(|s| s.to_string()),
        })
        .collect())
}

pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, max_rows, PREVIEW_MAX_BYTES).await
}

pub async fn execute_query_full(
    profile: &ConnectionProfile,
    sql: &str,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, usize::MAX / 4, usize::MAX / 4).await
}

async fn execute_query_inner(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let trimmed = sql.trim().trim_end_matches(';');
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }
    let conn = connect_oracle(profile).await?;
    let res = conn
        .query(trimmed, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let columns: Vec<String> = crate::unique_columns(
        res.columns.iter().map(|c| c.name.clone()).collect(),
    );
    let mut out_rows = Vec::with_capacity(res.rows.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    for row in &res.rows {
        if out_rows.len() >= max_rows || total_bytes >= max_bytes {
            omitted_rows += 1;
            continue;
        }
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let val = row.get(i).map(ora_val_to_json).unwrap_or(Value::Null);
            total_bytes += val.to_string().len() + col.len() + 3;
            obj.insert(col.clone(), val);
        }
        out_rows.push(obj);
    }

    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        row_count: out_rows.len() + omitted_rows,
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
        graph: None,
    })
}
