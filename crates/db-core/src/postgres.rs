//! PostgreSQL / PostGIS async adapter powered by `tokio-postgres`.

use std::time::Instant;

use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;
use tokio_postgres::{types::Type, Client, NoTls, Row};

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

async fn connect_pg(profile: &ConnectionProfile) -> Result<Client> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(5432);
    let user = profile.user.as_deref().unwrap_or("postgres");
    let password = profile.password.as_deref().unwrap_or("");
    let dbname = profile.database.as_deref().unwrap_or("postgres");

    let mut cfg = tokio_postgres::Config::new();
    cfg.host(host).port(port).user(user).password(password).dbname(dbname);

    let (client, connection) = cfg.connect(NoTls).await?;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            eprintln!("[db-core/pg] connection closed: {err}");
        }
    });
    Ok(client)
}

pub async fn postgres_version(profile: &ConnectionProfile) -> Result<String> {
    let client = connect_pg(profile).await?;
    let row = client.query_one("SELECT version()", &[]).await?;
    let ver: String = row.get(0);
    Ok(ver)
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let client = connect_pg(profile).await?;
    let rows = client
        .query(
            "SELECT schema_name FROM information_schema.schemata \
             WHERE schema_name NOT LIKE 'pg_%' AND schema_name <> 'information_schema' \
             ORDER BY schema_name",
            &[],
        )
        .await?;
    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let client = connect_pg(profile).await?;
    let rows = client
        .query(
            "SELECT table_name, table_type FROM information_schema.tables \
             WHERE table_schema = $1 ORDER BY table_type, table_name LIMIT $2",
            &[&schema, &(limit as i64)],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let ttype: String = r.get(1);
            TableInfo {
                schema: schema.to_string(),
                name: r.get(0),
                table_type: if ttype.contains("VIEW") {
                    "view".into()
                } else {
                    "table".into()
                },
                estimated_rows: None,
                geometry_columns: Vec::new(),
            }
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let client = connect_pg(profile).await?;
    let rows = client
        .query(
            "SELECT column_name, data_type, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 \
             ORDER BY ordinal_position",
            &[&schema, &table],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let nullable: String = r.get(2);
            ColumnInfo {
                name: r.get(0),
                data_type: r.get(1),
                nullable: nullable == "YES",
                primary_key: false,
                default_value: r.get(3),
            }
        })
        .collect())
}

fn pg_cell_to_json(row: &Row, idx: usize, col_type: &Type) -> Value {
    match *col_type {
        Type::BOOL => row.try_get::<_, Option<bool>>(idx).ok().flatten().map(Value::Bool).unwrap_or(Value::Null),
        Type::INT2 => row.try_get::<_, Option<i16>>(idx).ok().flatten().map(Value::from).unwrap_or(Value::Null),
        Type::INT4 => row.try_get::<_, Option<i32>>(idx).ok().flatten().map(Value::from).unwrap_or(Value::Null),
        Type::INT8 => row.try_get::<_, Option<i64>>(idx).ok().flatten().map(Value::from).unwrap_or(Value::Null),
        Type::FLOAT4 => row
            .try_get::<_, Option<f32>>(idx)
            .ok()
            .flatten()
            .and_then(|v| Number::from_f64(v as f64).map(Value::Number))
            .unwrap_or(Value::Null),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(idx)
            .ok()
            .flatten()
            .and_then(|v| Number::from_f64(v).map(Value::Number))
            .unwrap_or(Value::Null),
        Type::JSON | Type::JSONB => row.try_get::<_, Option<Value>>(idx).ok().flatten().unwrap_or(Value::Null),
        Type::BYTEA => row
            .try_get::<_, Option<Vec<u8>>>(idx)
            .ok()
            .flatten()
            .map(|b| Value::String(format!("<BYTEA {} bytes>", b.len())))
            .unwrap_or(Value::Null),
        _ => row
            .try_get::<_, Option<String>>(idx)
            .ok()
            .flatten()
            .map(Value::String)
            .unwrap_or(Value::Null),
    }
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
    let client = connect_pg(profile).await?;
    let rows = client.query(trimmed, &[]).await?;
    let columns: Vec<String> = rows
        .first()
        .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
        .unwrap_or_default();

    let mut out_rows = Vec::with_capacity(rows.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    for row in &rows {
        if out_rows.len() >= max_rows || total_bytes >= PREVIEW_MAX_BYTES {
            omitted_rows += 1;
            continue;
        }
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in row.columns().iter().enumerate() {
            let val = pg_cell_to_json(row, i, col.type_());
            total_bytes += val.to_string().len() + col.name().len() + 3;
            obj.insert(col.name().to_string(), val);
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
