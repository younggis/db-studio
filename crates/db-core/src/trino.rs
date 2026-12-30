//! Trino / Presto HTTP REST API adapter powered by `reqwest`.
//!
//! Uses `/v1/statement` with `nextUri` pagination and supports true
//! server-side cancellation via `DELETE <nextUri>` or `DELETE /v1/query/<id>`.

use std::time::{Duration, Instant};

use reqwest::Client;
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, TlsMode};

use crate::{
    unique_columns, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo,
    PREVIEW_MAX_BYTES,
};

fn base_url(profile: &ConnectionProfile) -> String {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(8080);
    let scheme = if profile.ssl || profile.tls_mode != TlsMode::Disable {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{host}:{port}")
}

fn build_client(profile: &ConnectionProfile) -> Result<Client> {
    let skip_verify = profile.trust_server_certificate.unwrap_or(false)
        || matches!(profile.tls_mode, TlsMode::Require);
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .danger_accept_invalid_certs(skip_verify)
        .build()
        .map_err(|e| DbError::Connection(format!("构建 Trino HTTP 客户端失败：{e}")))
}

fn trino_user(profile: &ConnectionProfile) -> &str {
    profile
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("db-studio")
}

fn apply_headers(req: reqwest::RequestBuilder, profile: &ConnectionProfile) -> reqwest::RequestBuilder {
    let mut r = req.header("X-Trino-User", trino_user(profile));
    if let Some(catalog) = profile
        .service_name
        .as_deref()
        .or(profile.database.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        r = r.header("X-Trino-Catalog", catalog);
    }
    if let Some(pass) = profile.password.as_deref().filter(|s| !s.is_empty()) {
        r = r.basic_auth(trino_user(profile), Some(pass));
    }
    r
}

pub async fn trino_version(profile: &ConnectionProfile) -> Result<String> {
    let client = build_client(profile)?;
    let url = format!("{}/v1/info", base_url(profile));
    let resp = apply_headers(client.get(&url), profile)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("Trino /v1/info 请求失败：{e}")))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Connection(format!("Trino 返回 HTTP {status}: {body}")));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Connection(format!("解析 Trino /v1/info 失败：{e}")))?;
    let ver = parsed
        .pointer("/nodeVersion/version")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    Ok(format!("Trino {ver}"))
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let res = execute_query(profile, "SHOW SCHEMAS", 10_000).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| {
            r.get("Schema")
                .or_else(|| r.values().next())
                .and_then(Value::as_str)
                .map(String::from)
        })
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let q_schema = format!("\"{}\"", schema.replace('"', "\"\""));
    let sql = format!("SHOW TABLES FROM {q_schema}");
    let res = execute_query(profile, &sql, limit.clamp(1, 10_000)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| {
            let name = r
                .get("Table")
                .or_else(|| r.values().next())
                .and_then(Value::as_str)?
                .to_string();
            Some(TableInfo {
                schema: schema.to_string(),
                name,
                table_type: "table".into(),
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            })
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let q_schema = format!("\"{}\"", schema.replace('"', "\"\""));
    let q_table = format!("\"{}\"", table.replace('"', "\"\""));
    let sql = format!("DESCRIBE {q_schema}.{q_table}");
    let res = execute_query(profile, &sql, 10_000).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| {
            let name = r.get("Column").and_then(Value::as_str)?.to_string();
            let data_type = r
                .get("Type")
                .and_then(Value::as_str)
                .unwrap_or("varchar")
                .to_string();
            Some(ColumnInfo {
                name,
                data_type,
                nullable: true,
                primary_key: false,
                default_value: None,
            })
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

pub async fn execute_query_full(profile: &ConnectionProfile, sql: &str) -> Result<QueryResult> {
    execute_query_inner(profile, sql, usize::MAX / 4, usize::MAX / 4).await
}

async fn execute_query_inner(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }

    let client = build_client(profile)?;
    let url = format!("{}/v1/statement", base_url(profile));
    let resp = apply_headers(client.post(&url), profile)
        .body(trimmed.to_string())
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("Trino 查询提交失败：{e}")))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| DbError::Query(format!("读取 Trino 响应失败：{e}")))?;
    if !status.is_success() {
        return Err(DbError::Query(format!("Trino 返回 HTTP {status}: {body}")));
    }

    let mut page: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Query(format!("解析 Trino 响应 JSON 失败：{e}")))?;

    let mut columns: Vec<String> = Vec::new();
    let mut out_rows: Vec<Map<String, Value>> = Vec::new();
    let mut total_bytes = 0usize;
    let mut has_more = false;
    let mut query_id: Option<String> = None;

    loop {
        if query_id.is_none() {
            query_id = page.get("id").and_then(Value::as_str).map(String::from);
        }
        if let Some(err) = page.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Trino query failed");
            return Err(DbError::Query(msg.to_string()));
        }

        if columns.is_empty() {
            if let Some(cols) = page.get("columns").and_then(Value::as_array) {
                let raw: Vec<String> = cols
                    .iter()
                    .filter_map(|c| c.get("name").and_then(Value::as_str).map(String::from))
                    .collect();
                columns = unique_columns(raw);
            }
        }

        if let Some(data) = page.get("data").and_then(Value::as_array) {
            for item in data {
                if out_rows.len() >= max_rows || total_bytes >= max_bytes {
                    has_more = true;
                    break;
                }
                if let Some(arr) = item.as_array() {
                    let mut map = Map::with_capacity(columns.len());
                    for (i, col) in columns.iter().enumerate() {
                        let val = arr.get(i).cloned().unwrap_or(Value::Null);
                        total_bytes += val.to_string().len();
                        map.insert(col.clone(), val);
                    }
                    out_rows.push(map);
                }
            }
        }

        let next_uri = page
            .get("nextUri")
            .and_then(Value::as_str)
            .map(String::from);

        if has_more {
            // Stop immediately (HasMoreOnly) and ask Trino to cancel the remaining scan.
            if let Some(uri) = next_uri {
                let _ = apply_headers(client.delete(&uri), profile).send().await;
            }
            break;
        }

        let Some(uri) = next_uri else {
            break;
        };

        let next_resp = apply_headers(client.get(&uri), profile)
            .send()
            .await
            .map_err(|e| DbError::Connection(format!("Trino 分页拉取失败：{e}")))?;
        let next_status = next_resp.status();
        let next_body = next_resp
            .text()
            .await
            .map_err(|e| DbError::Query(format!("读取 Trino 分页响应失败：{e}")))?;
        if !next_status.is_success() {
            return Err(DbError::Query(format!(
                "Trino 分页返回 HTTP {next_status}: {next_body}"
            )));
        }
        page = serde_json::from_str(&next_body)
            .map_err(|e| DbError::Query(format!("解析 Trino 分页 JSON 失败：{e}")))?;
    }

    let row_count = out_rows.len();
    let preview = if has_more {
        Some(QueryPreviewMeta {
            has_more: true,
            omitted_rows: 0,
            omitted_cells: 0,
            total_bytes,
        })
    } else {
        None
    };

    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        rows: out_rows,
        row_count,
        duration_ms: started.elapsed().as_millis() as u64,
        command: format!("SELECT {row_count}"),
        preview,
        graph: None,
    })
}

/// Cancels a running Trino query on the server via `DELETE /v1/query/<query_id>`.
pub async fn cancel_query(profile: &ConnectionProfile, query_id: &str) -> Result<()> {
    let qid = query_id.trim();
    if qid.is_empty() {
        return Err(DbError::Query("query_id 不能为空".into()));
    }
    let client = build_client(profile)?;
    let url = format!("{}/v1/query/{qid}", base_url(profile));
    let resp = apply_headers(client.delete(&url), profile)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("取消 Trino 查询失败：{e}")))?;
    if !resp.status().is_success() && resp.status().as_u16() != 404 {
        let body = resp.text().await.unwrap_or_default();
        return Err(DbError::Query(format!("Trino 取消查询失败：{body}")));
    }
    Ok(())
}
