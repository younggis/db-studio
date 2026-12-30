//! TDengine 3.x taosAdapter REST SQL. No native client library required.
use crate::{
    unique_columns, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo,
    PREVIEW_MAX_BYTES,
};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::Value;
use std::time::{Duration, Instant};
use storage_core::{ConnectionProfile, TlsMode};

#[derive(Deserialize)]
struct Response {
    code: i64,
    #[serde(default)]
    desc: String,
    #[serde(default)]
    column_meta: Vec<Vec<Value>>,
    #[serde(default)]
    data: Vec<Vec<Value>>,
    #[serde(default)]
    rows: Option<usize>,
}

fn parse(bytes: &[u8], limit: usize) -> Result<QueryResult> {
    let r: Response =
        serde_json::from_slice(bytes).map_err(|e| DbError::Query(format!("TDengine JSON: {e}")))?;
    if r.code != 0 {
        return Err(DbError::Query(format!("TDengine {}: {}", r.code, r.desc)));
    }
    let columns = unique_columns(
        r.column_meta
            .iter()
            .map(|m| {
                m.first()
                    .and_then(Value::as_str)
                    .map(String::from)
                    .ok_or_else(|| DbError::Query("Missing TDengine column name".into()))
            })
            .collect::<Result<_>>()?,
    );
    if r.data.iter().any(|row| row.len() != columns.len()) {
        return Err(DbError::Query("TDengine row width mismatch".into()));
    }
    let total = r.rows.unwrap_or_default().max(r.data.len());
    let rows: Vec<_> = r
        .data
        .into_iter()
        .take(limit)
        .map(|row| columns.iter().cloned().zip(row).collect())
        .collect();
    let omitted = total.saturating_sub(rows.len());
    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        rows,
        row_count: total,
        duration_ms: 0,
        command: "SQL".into(),
        preview: Some(QueryPreviewMeta {
            has_more: omitted > 0,
            omitted_rows: omitted,
            omitted_cells: 0,
            total_bytes: bytes.len(),
        }),
        graph: None,
    })
}

fn endpoint(p: &ConnectionProfile) -> Result<Url> {
    let host = p.host.as_deref().unwrap_or("localhost");
    let mut url = Url::parse(if p.ssl || p.tls_mode != TlsMode::Disable {
        "https://localhost/rest/sql"
    } else {
        "http://localhost/rest/sql"
    })
    .unwrap();
    if host.contains(['/', '?', '#', '@', '\\']) || host.trim().is_empty() {
        return Err(DbError::Connection("Invalid TDengine host".into()));
    }
    url.set_host(Some(host))
        .map_err(|e| DbError::Connection(e.to_string()))?;
    url.set_port(Some(p.port.unwrap_or(6041)))
        .map_err(|_| DbError::Connection("Invalid TDengine port".into()))?;
    if let Some(db) = p.database.as_deref().filter(|db| !db.is_empty()) {
        if matches!(db, "." | "..") {
            return Err(DbError::Connection("Invalid database".into()));
        }
        url.path_segments_mut().unwrap().push(db);
    }
    Ok(url)
}

fn transport(e: reqwest::Error) -> DbError {
    DbError::Connection(e.without_url().to_string())
}

pub async fn execute_query(p: &ConnectionProfile, sql: &str, limit: usize) -> Result<QueryResult> {
    let start = Instant::now();
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .danger_accept_invalid_certs(p.tls_mode == TlsMode::Require)
        .danger_accept_invalid_hostnames(p.tls_mode == TlsMode::VerifyCa);
    if let Some(ca) = p.tls_ca_pem.as_ref().filter(|s| !s.is_empty()) {
        builder = builder.add_root_certificate(
            reqwest::Certificate::from_pem(ca.as_bytes()).map_err(transport)?,
        );
    }
    let mut res = builder
        .build()
        .map_err(transport)?
        .post(endpoint(p)?)
        .basic_auth(p.user.as_deref().unwrap_or("root"), p.password.as_deref())
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(sql.to_owned())
        .send()
        .await
        .map_err(transport)?;
    if !res.status().is_success() {
        return Err(DbError::Connection(format!(
            "TDengine HTTP {}",
            res.status()
        )));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(transport)? {
        if bytes.len() + chunk.len() > PREVIEW_MAX_BYTES {
            return Err(DbError::Query(
                "TDengine 响应超过 512 MiB，请缩小时间范围或添加 LIMIT".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let mut result = parse(&bytes, limit)?;
    result.duration_ms = start.elapsed().as_millis() as u64;
    Ok(result)
}

pub async fn execute_query_full(p: &ConnectionProfile, sql: &str) -> Result<QueryResult> {
    let mut result = execute_query(p, sql, usize::MAX).await?;
    if result.preview.as_ref().is_some_and(|p| p.has_more) {
        return Err(DbError::Query("TDengine 服务端未返回完整结果".into()));
    }
    result.preview = None;
    Ok(result)
}

pub async fn version(p: &ConnectionProfile) -> Result<String> {
    let result = execute_query(p, "SELECT SERVER_VERSION()", 1).await?;
    result
        .rows
        .first()
        .and_then(|r| r.values().next())
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| DbError::Query("TDengine version missing".into()))
}

pub async fn list_schemas(p: &ConnectionProfile) -> Result<Vec<String>> {
    let mut profile = p.clone();
    profile.database = None;
    let result = execute_query_full(&profile, "SHOW DATABASES").await?;
    let key = result
        .columns
        .first()
        .ok_or_else(|| DbError::Query("TDengine database name missing".into()))?;
    Ok(result
        .rows
        .iter()
        .filter_map(|r| r.get(key)?.as_str().map(String::from))
        .collect())
}

pub async fn list_tables(
    p: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let mut profile = p.clone();
    profile.database = None;
    if schema.is_empty() || schema.contains(['\\', '\'', '\0']) {
        return Err(DbError::Query("Invalid TDengine catalog name".into()));
    }
    let db = schema;
    let mut tables = vec![];
    for (source, key, kind) in [
        ("ins_stables", "stable_name", "stable"),
        ("ins_tables", "table_name, stable_name", "normal"),
    ] {
        if tables.len() >= limit {
            break;
        }
        let name_key = key.split(',').next().unwrap();
        let remaining = limit - tables.len();
        let sql = format!("SELECT {key} FROM information_schema.{source} WHERE db_name = '{db}' ORDER BY {name_key} LIMIT {remaining}");
        for row in execute_query_full(&profile, &sql).await?.rows {
            let name = row
                .get(name_key)
                .and_then(Value::as_str)
                .ok_or_else(|| DbError::Query("Missing table name".into()))?;
            let child = kind == "normal"
                && row
                    .get("stable_name")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty());
            tables.push(TableInfo {
                schema: schema.to_string(),
                name: name.into(),
                table_type: "table".into(),
                time_series_kind: Some(if child { "child" } else { kind }.into()),
                stable_name: if child {
                    row.get("stable_name")
                        .and_then(Value::as_str)
                        .map(String::from)
                } else {
                    None
                },
                estimated_rows: None,
                geometry_columns: vec![],
                distribution: None,
            });
        }
    }
    Ok(tables)
}

fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

pub async fn list_columns(
    p: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let sql = format!("DESCRIBE {}.{}", quote(schema), quote(table));
    let result = execute_query_full(p, &sql).await?;
    let mut columns = vec![];
    for row in &result.rows {
        let get = |i: usize| {
            result
                .columns
                .get(i)
                .and_then(|k| row.get(k))
                .and_then(Value::as_str)
                .map(String::from)
                .ok_or_else(|| DbError::Query("Invalid DESCRIBE response".into()))
        };
        let primary_key = columns.is_empty();
        columns.push(ColumnInfo {
            name: get(0)?,
            data_type: get(1)?,
            nullable: !primary_key,
            primary_key,
            default_value: None,
        });
    }
    Ok(columns)
}

/// Generate half-open UTC windows, matching the Web time range contract.
pub fn range_sql(
    schema: &str,
    table: &str,
    column: &str,
    start: chrono::DateTime<chrono::Utc>,
    end: chrono::DateTime<chrono::Utc>,
    limit: usize,
) -> Result<String> {
    if start.timestamp_millis() >= end.timestamp_millis()
        || !(1..=crate::PREVIEW_MAX_ROWS).contains(&limit)
    {
        return Err(DbError::Query(
            "Invalid TDengine time range or limit".into(),
        ));
    }
    if [schema, table, column]
        .iter()
        .any(|s| s.trim().is_empty() || s.contains(['\\', '`']) || s.chars().any(char::is_control))
    {
        return Err(DbError::Query("Invalid TDengine identifier".into()));
    }
    let ts = if column == "_rowts" {
        column.to_owned()
    } else {
        quote(column)
    };
    let start = start.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let end = end.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    Ok(format!("SELECT * FROM {}.{} WHERE {ts} >= '{start}' AND {ts} < '{end}' ORDER BY {ts} DESC LIMIT {limit}",quote(schema),quote(table)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn mock_http_basic_auth_database_and_catalog() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut p = ConnectionProfile::new_sqlite("mock", ":memory:");
        p.engine = storage_core::DatabaseEngine::Tdengine;
        p.host = Some("127.0.0.1".into());
        p.port = Some(listener.local_addr().unwrap().port());
        p.user = Some("u".into());
        p.password = Some("p".into());
        p.database = Some("db".into());
        let server = tokio::spawn(async move {
            for (path, fragment, body) in [
                (
                    "/rest/sql/db",
                    "SERVER_VERSION()",
                    r#"{"code":0,"column_meta":[["v","VARCHAR",12]],"data":[["3.3"]]}"#,
                ),
                (
                    "/rest/sql",
                    "ins_stables",
                    r#"{"code":0,"column_meta":[["stable_name"]],"data":[["meters"]]}"#,
                ),
                (
                    "/rest/sql",
                    "ins_tables",
                    r#"{"code":0,"column_meta":[["table_name"],["stable_name"]],"data":[["d1","meters"],["m",null]]}"#,
                ),
            ] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut head).await.unwrap() > 0);
                }
                let head = head.to_ascii_lowercase();
                assert!(head.starts_with(&format!("post {path} ")));
                assert!(head.contains("authorization: basic dtpw\r\n"));
                let length = head
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut sql = vec![0; length];
                reader.read_exact(&mut sql).await.unwrap();
                assert!(String::from_utf8(sql).unwrap().contains(fragment));
                reader.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        assert_eq!(crate::test_connection(&p).await.unwrap().version, "3.3");
        let tables = crate::list_tables(&p, "db", 3).await.unwrap();
        assert_eq!(tables[0].time_series_kind.as_deref(), Some("stable"));
        assert_eq!(tables[1].time_series_kind.as_deref(), Some("child"));
        assert_eq!(tables[1].stable_name.as_deref(), Some("meters"));
        assert_eq!(tables[2].time_series_kind.as_deref(), Some("normal"));
        server.await.unwrap();
    }

    #[test]
    fn rows_errors_and_limits() {
        let result=parse(br#"{"code":0,"column_meta":[["x","INT",4],["x","INT",4]],"data":[[1,null],[3,4]],"rows":2}"#,1).unwrap();
        assert_eq!(result.columns, ["x", "x_1"]);
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.preview.unwrap().omitted_rows, 1);
        assert!(parse(br#"{"code":42,"desc":"invalid table"}"#, 3).is_err());
        assert!(parse(br#"{"code":0,"data":[[1]]}"#, 1).is_err());
    }
    #[test]
    fn time_range_contract() {
        let start = chrono::DateTime::UNIX_EPOCH;
        let end = start + chrono::Duration::seconds(1);
        assert_eq!(range_sql("db","temp","_rowts",start,end,1000).unwrap(),"SELECT * FROM `db`.`temp` WHERE _rowts >= '1970-01-01T00:00:00.000Z' AND _rowts < '1970-01-01T00:00:01.000Z' ORDER BY _rowts DESC LIMIT 1000");
        assert!(range_sql("db", "temp", "_rowts", end, start, 1).is_err());
        assert!(range_sql("db", "bad`", "_rowts", start, end, 1).is_err());
    }
}
