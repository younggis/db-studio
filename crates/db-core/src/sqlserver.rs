//! SQL Server async adapter powered by pure-Rust `tiberius` (TDS protocol, zero ODBC).

use std::time::Instant;

use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;
use tiberius::{AuthMethod, Client, Config, EncryptionLevel, Row};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

pub(crate) async fn connect_sqlserver(profile: &ConnectionProfile) -> Result<Client<Compat<TcpStream>>> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(1433);
    let user = profile.user.as_deref().unwrap_or("sa");
    let pass = profile.password.as_deref().unwrap_or("");
    let db = profile.database.as_deref().unwrap_or("master");

    let mut cfg = Config::new();
    cfg.host(host);
    cfg.port(port);
    cfg.database(db);
    cfg.authentication(AuthMethod::sql_server(user, pass));
    let encrypt = profile.encrypt.unwrap_or(false);
    let trust_cert = profile.trust_server_certificate.unwrap_or(true);
    if encrypt {
        cfg.encryption(EncryptionLevel::Required);
        if trust_cert {
            cfg.trust_cert();
        }
    } else {
        cfg.encryption(EncryptionLevel::NotSupported);
        if trust_cert {
            cfg.trust_cert();
        }
    }

    let tcp = TcpStream::connect(cfg.get_addr())
        .await
        .map_err(|e| DbError::Connection(format!("SQL Server TCP connect failed: {e}")))?;
    tcp.set_nodelay(true).ok();

    Client::connect(cfg, tcp.compat_write())
        .await
        .map_err(|e| DbError::Connection(format!("SQL Server TDS login failed: {e}")))
}

fn mssql_cell_to_json(row: &Row, idx: usize) -> Value {
    if let Ok(Some(v)) = row.try_get::<&str, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<i64, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<i32, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<i16, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<u8, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<f64, _>(idx) {
        return Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Ok(Some(v)) = row.try_get::<f32, _>(idx) {
        return Number::from_f64(v as f64).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Ok(Some(v)) = row.try_get::<bool, _>(idx) {
        return Value::Bool(v);
    }
    if let Ok(Some(v)) = row.try_get::<tiberius::numeric::Numeric, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::NaiveDateTime, _>(idx) {
        return Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::NaiveDate, _>(idx) {
        return Value::String(v.format("%Y-%m-%d").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::NaiveTime, _>(idx) {
        return Value::String(v.format("%H:%M:%S%.f").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::DateTime<chrono::FixedOffset>, _>(idx) {
        return Value::String(v.format("%Y-%m-%d %H:%M:%S%.f %:z").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::DateTime<chrono::Utc>, _>(idx) {
        return Value::String(v.format("%Y-%m-%d %H:%M:%S%.f +00:00").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<tiberius::Uuid, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(bytes)) = row.try_get::<&[u8], _>(idx) {
        if bytes.len() <= 256 * 1024 {
            let mut h = String::with_capacity(2 + bytes.len() * 2);
            h.push_str("0x");
            for b in bytes {
                use std::fmt::Write;
                let _ = write!(&mut h, "{b:02x}");
            }
            return Value::String(h);
        }
        return Value::String(format!("<BLOB {} bytes>", bytes.len()));
    }
    Value::Null
}

pub async fn sqlserver_version(profile: &ConnectionProfile) -> Result<String> {
    let mut client = connect_sqlserver(profile).await?;
    let stream = client
        .simple_query("SELECT @@VERSION")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let row = stream
        .into_row()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let ver = row
        .and_then(|r| r.try_get::<&str, _>(0).ok().flatten().map(|s| s.to_string()))
        .unwrap_or_else(|| "SQL Server".into());
    Ok(ver.lines().next().unwrap_or(&ver).to_string())
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let mut client = connect_sqlserver(profile).await?;
    let stream = client
        .simple_query("SELECT name FROM sys.schemas ORDER BY name")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.try_get::<&str, _>(0).ok().flatten().map(|s| s.to_string()))
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let mut client = connect_sqlserver(profile).await?;
    let sql = format!(
        "SELECT TOP ({limit}) TABLE_NAME, TABLE_TYPE FROM INFORMATION_SCHEMA.TABLES \
         WHERE TABLE_SCHEMA = @P1 ORDER BY TABLE_TYPE, TABLE_NAME"
    );
    let stream = client
        .query(sql, &[&schema])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = r.try_get::<&str, _>(0).ok().flatten().unwrap_or("").to_string();
            let ttype = r.try_get::<&str, _>(1).ok().flatten().unwrap_or("");
            TableInfo {
                schema: schema.to_string(),
                name,
                table_type: if ttype.contains("VIEW") { "view".into() } else { "table".into() },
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
    let mut client = connect_sqlserver(profile).await?;
    let pk_stream = client
        .query(
            "SELECT c.name \
             FROM sys.indexes i \
             INNER JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
             INNER JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
             INNER JOIN sys.tables t ON i.object_id = t.object_id \
             INNER JOIN sys.schemas s ON t.schema_id = s.schema_id \
             WHERE i.is_primary_key = 1 AND s.name = @P1 AND t.name = @P2",
            &[&schema, &table],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let pk_rows = pk_stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let pk_cols: std::collections::HashSet<String> = pk_rows
        .into_iter()
        .filter_map(|r| r.try_get::<&str, _>(0).ok().flatten().map(|s| s.to_string()))
        .collect();

    let stream = client
        .query(
            "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_DEFAULT \
             FROM INFORMATION_SCHEMA.COLUMNS \
             WHERE TABLE_SCHEMA = @P1 AND TABLE_NAME = @P2 ORDER BY ORDINAL_POSITION",
            &[&schema, &table],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = r.try_get::<&str, _>(0).ok().flatten().unwrap_or("").to_string();
            let primary_key = pk_cols.contains(&name);
            ColumnInfo {
                name,
                data_type: r.try_get::<&str, _>(1).ok().flatten().unwrap_or("").to_string(),
                nullable: r.try_get::<&str, _>(2).ok().flatten().unwrap_or("YES") == "YES",
                primary_key,
                default_value: r.try_get::<&str, _>(3).ok().flatten().map(|s| s.to_string()),
            }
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
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }
    let mut client = connect_sqlserver(profile).await?;
    let stream = client
        .simple_query(trimmed)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let columns: Vec<String> = crate::unique_columns(
        rows.first()
            .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
            .unwrap_or_default(),
    );

    let mut out_rows = Vec::with_capacity(rows.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    for row in &rows {
        if out_rows.len() >= max_rows || total_bytes >= max_bytes {
            omitted_rows += 1;
            continue;
        }
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let val = mssql_cell_to_json(row, i);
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
