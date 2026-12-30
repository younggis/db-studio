//! ClickHouse HTTP/JSON async adapter powered by `reqwest`.
//!
//! Uses ClickHouse's native HTTP interface (default port `8123`) with
//! `FORMAT JSONCompact` for low-overhead tabular reads, `KILL QUERY` for
//! server-side cancellation, and `FORMAT JSONEachRow` for bulk ingestion.

use std::time::{Duration, Instant};

use reqwest::Client;
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, TlsMode};

use crate::{
    unique_columns, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo,
    PREVIEW_MAX_BYTES,
};

fn escape_sql_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn quote_ch_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn base_url(profile: &ConnectionProfile) -> String {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(8123);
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
        .map_err(|e| DbError::Connection(format!("构建 ClickHouse HTTP 客户端失败：{e}")))
}

fn apply_auth(req: reqwest::RequestBuilder, profile: &ConnectionProfile) -> reqwest::RequestBuilder {
    let user = profile.user.as_deref().filter(|s| !s.is_empty()).unwrap_or("default");
    let pass = profile.password.as_deref();
    req.basic_auth(user, pass)
}

async fn send_sql(
    profile: &ConnectionProfile,
    sql: &str,
    query_id: Option<&str>,
    database_override: Option<&str>,
) -> Result<String> {
    let client = build_client(profile)?;
    let url = base_url(profile);
    let mut query_params: Vec<(&str, String)> = Vec::new();
    let db = database_override
        .or(profile.database.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(d) = db {
        query_params.push(("database", d.to_string()));
    }
    if let Some(qid) = query_id.filter(|s| !s.is_empty()) {
        query_params.push(("query_id", qid.to_string()));
    }
    let req = apply_auth(client.post(format!("{url}/")), profile)
        .query(&query_params)
        .body(sql.to_string());
    let resp = req
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("ClickHouse HTTP 请求失败：{e}")))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| DbError::Query(format!("读取 ClickHouse 响应失败：{e}")))?;
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "ClickHouse 返回 HTTP {status}: {}",
            body.trim()
        )));
    }
    Ok(body)
}

pub async fn clickhouse_version(profile: &ConnectionProfile) -> Result<String> {
    let body = send_sql(profile, "SELECT version()", None, None).await?;
    Ok(format!("ClickHouse {}", body.trim()))
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let body = send_sql(
        profile,
        "SELECT name FROM system.databases ORDER BY name FORMAT JSONCompact",
        None,
        None,
    )
    .await?;
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Query(format!("解析 ClickHouse 数据库列表失败：{e}")))?;
    let rows = parsed.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter_map(|r| r.get(0).and_then(Value::as_str).map(String::from))
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let lim = limit.clamp(1, 10_000);
    let sql = format!(
        "SELECT name, engine, total_rows FROM system.tables \
         WHERE database = '{}' ORDER BY name LIMIT {lim} FORMAT JSONCompact",
        escape_sql_str(schema)
    );
    let body = send_sql(profile, &sql, None, None).await?;
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Query(format!("解析 ClickHouse 表列表失败：{e}")))?;
    let rows = parsed.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let arr = r.as_array()?;
            let name = arr.first()?.as_str()?.to_string();
            let engine = arr.get(1).and_then(Value::as_str).unwrap_or("");
            let est = arr.get(2).and_then(|v| {
                v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            });
            let table_type = if engine.to_ascii_lowercase().contains("view") {
                "view".into()
            } else {
                "table".into()
            };
            Some(TableInfo {
                schema: schema.to_string(),
                name,
                table_type,
                estimated_rows: est,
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
    let sql = format!(
        "SELECT name, type, default_expression, is_in_primary_key FROM system.columns \
         WHERE database = '{}' AND table = '{}' ORDER BY position FORMAT JSONCompact",
        escape_sql_str(schema),
        escape_sql_str(table)
    );
    let body = send_sql(profile, &sql, None, None).await?;
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Query(format!("解析 ClickHouse 字段列表失败：{e}")))?;
    let rows = parsed.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let arr = r.as_array()?;
            let name = arr.first()?.as_str()?.to_string();
            let data_type = arr.get(1).and_then(Value::as_str).unwrap_or("String").to_string();
            let nullable = data_type.starts_with("Nullable(");
            let default_value = arr
                .get(2)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let primary_key = arr
                .get(3)
                .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())))
                .unwrap_or(0)
                != 0;
            Some(ColumnInfo {
                name,
                data_type,
                nullable,
                primary_key,
                default_value,
            })
        })
        .collect())
}

fn is_result_query(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    let first = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(
        first.as_str(),
        "SELECT" | "WITH" | "SHOW" | "DESCRIBE" | "DESC" | "EXISTS" | "EXPLAIN"
    )
}

fn has_explicit_format(sql: &str) -> bool {
    let upper = sql.to_ascii_uppercase();
    upper.contains(" FORMAT ")
}

fn strip_trailing_semicolon(sql: &str) -> &str {
    sql.trim().trim_end_matches(';').trim()
}

pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, max_rows, PREVIEW_MAX_BYTES, None).await
}

pub async fn execute_query_full(profile: &ConnectionProfile, sql: &str) -> Result<QueryResult> {
    execute_query_inner(profile, sql, usize::MAX / 4, usize::MAX / 4, None).await
}

pub async fn execute_query_with_id(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    query_id: &str,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, max_rows, PREVIEW_MAX_BYTES, Some(query_id)).await
}

async fn execute_query_inner(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
    query_id: Option<&str>,
) -> Result<QueryResult> {
    let started = Instant::now();
    let clean = strip_trailing_semicolon(sql);
    if clean.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }

    let returns_rows = is_result_query(clean);
    let request_sql = if returns_rows && !has_explicit_format(clean) {
        format!("{clean} FORMAT JSONCompact")
    } else {
        clean.to_string()
    };

    // For bounded previews on SELECT/WITH, append result_overflow_mode hint via query settings
    // only when not already formatted, so huge tables don't drain endlessly.
    let client = build_client(profile)?;
    let url = base_url(profile);
    let mut query_params: Vec<(&str, String)> = Vec::new();
    if let Some(d) = profile.database.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query_params.push(("database", d.to_string()));
    }
    if let Some(qid) = query_id.filter(|s| !s.is_empty()) {
        query_params.push(("query_id", qid.to_string()));
    }
    if returns_rows && max_rows < usize::MAX / 8 {
        // Ask ClickHouse to return at most max_rows + 1 rows when safe (HasMoreOnly detection).
        query_params.push(("max_result_rows", max_rows.saturating_add(1).to_string()));
        query_params.push(("result_overflow_mode", "break".to_string()));
    }

    let resp = apply_auth(client.post(format!("{url}/")), profile)
        .query(&query_params)
        .body(request_sql)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("ClickHouse HTTP 请求失败：{e}")))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| DbError::Query(format!("读取 ClickHouse 响应失败：{e}")))?;
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "ClickHouse 返回 HTTP {status}: {}",
            body.trim()
        )));
    }

    if !returns_rows {
        return Ok(QueryResult {
            vector_columns: Vec::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
            duration_ms: started.elapsed().as_millis() as u64,
            command: "OK".into(),
            preview: None,
            graph: None,
        });
    }

    let parsed: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => {
            // User explicitly asked for a non-JSON FORMAT (e.g. TSV/CSV/WKT).
            let mut map = Map::new();
            map.insert("result".into(), Value::String(body));
            return Ok(QueryResult {
                vector_columns: Vec::new(),
                columns: vec!["result".into()],
                rows: vec![map],
                row_count: 1,
                duration_ms: started.elapsed().as_millis() as u64,
                command: "SELECT".into(),
                preview: None,
                graph: None,
            });
        }
    };

    let raw_cols: Vec<String> = parsed
        .get("meta")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("name").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let columns = unique_columns(raw_cols);

    let data = parsed
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut out_rows = Vec::with_capacity(data.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut has_more = false;
    let mut omitted_rows = 0usize;

    for item in data {
        if out_rows.len() >= max_rows || total_bytes >= max_bytes {
            has_more = true;
            omitted_rows += 1;
            continue;
        }
        let mut map = Map::with_capacity(columns.len());
        if let Some(arr) = item.as_array() {
            for (i, col) in columns.iter().enumerate() {
                let val = arr.get(i).cloned().unwrap_or(Value::Null);
                total_bytes += val.to_string().len();
                map.insert(col.clone(), val);
            }
        } else if let Some(obj) = item.as_object() {
            for col in &columns {
                let val = obj.get(col).cloned().unwrap_or(Value::Null);
                total_bytes += val.to_string().len();
                map.insert(col.clone(), val);
            }
        }
        out_rows.push(map);
    }

    let rows_before_limit = parsed
        .get("rows_before_limit_at_least")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    if rows_before_limit > out_rows.len() {
        has_more = true;
    }

    let row_count = out_rows.len();
    let preview = if has_more {
        Some(QueryPreviewMeta {
            has_more: true,
            omitted_rows,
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

/// Cancels a running ClickHouse query on the server by `query_id`.
pub async fn cancel_query(profile: &ConnectionProfile, query_id: &str) -> Result<()> {
    let qid = query_id.trim();
    if qid.is_empty() {
        return Err(DbError::Query("query_id 不能为空".into()));
    }
    let sql = format!("KILL QUERY WHERE query_id = '{}' SYNC", escape_sql_str(qid));
    let _ = send_sql(profile, &sql, None, None).await?;
    Ok(())
}

/// Bulk-inserts JSON rows into ClickHouse using `FORMAT JSONEachRow`.
/// Ideal for high-throughput GIS vector / tabular ingestion over HTTP.
pub async fn bulk_insert_json_each_row(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    rows: &[Map<String, Value>],
) -> Result<usize> {
    if rows.is_empty() {
        return Ok(0);
    }
    let target = if schema.trim().is_empty() {
        quote_ch_ident(table)
    } else {
        format!("{}.{}", quote_ch_ident(schema), quote_ch_ident(table))
    };
    let mut payload = format!("INSERT INTO {target} FORMAT JSONEachRow\n");
    for row in rows {
        let line = serde_json::to_string(row)
            .map_err(|e| DbError::Query(format!("序列化 ClickHouse JSONEachRow 失败：{e}")))?;
        payload.push_str(&line);
        payload.push('\n');
    }
    let _ = send_sql(profile, &payload, None, Some(schema)).await?;
    Ok(rows.len())
}

/// Geometry storage layout for ClickHouse HTTP vector ingestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickHouseGeomMode {
    Wkt,
    GeoJson,
    LonLat,
}

fn format_coord_pair(coord: &[Value]) -> Option<(f64, f64)> {
    let x = coord.first()?.as_f64()?;
    let y = coord.get(1)?.as_f64()?;
    Some((x, y))
}

fn ring_to_wkt(ring: &[Value]) -> String {
    let pts: Vec<String> = ring
        .iter()
        .filter_map(Value::as_array)
        .filter_map(|c| format_coord_pair(c).map(|(x, y)| format!("{x} {y}")))
        .collect();
    format!("({})", pts.join(", "))
}

/// Converts a GeoJSON Geometry object into WKT for ClickHouse string storage.
pub fn geojson_geometry_to_wkt(geom: &Value) -> Option<String> {
    let gtype = geom.get("type")?.as_str()?;
    let coords = geom.get("coordinates")?;
    match gtype {
        "Point" => {
            let (x, y) = format_coord_pair(coords.as_array()?)?;
            Some(format!("POINT({x} {y})"))
        }
        "LineString" => {
            let arr = coords.as_array()?;
            Some(format!("LINESTRING{}", ring_to_wkt(arr)))
        }
        "Polygon" => {
            let rings: Vec<String> = coords
                .as_array()?
                .iter()
                .filter_map(Value::as_array)
                .map(|r| ring_to_wkt(r))
                .collect();
            Some(format!("POLYGON({})", rings.join(", ")))
        }
        "MultiPoint" => {
            let pts: Vec<String> = coords
                .as_array()?
                .iter()
                .filter_map(Value::as_array)
                .filter_map(|c| format_coord_pair(c).map(|(x, y)| format!("({x} {y})")))
                .collect();
            Some(format!("MULTIPOINT({})", pts.join(", ")))
        }
        "MultiLineString" => {
            let lines: Vec<String> = coords
                .as_array()?
                .iter()
                .filter_map(Value::as_array)
                .map(|r| ring_to_wkt(r))
                .collect();
            Some(format!("MULTILINESTRING({})", lines.join(", ")))
        }
        "MultiPolygon" => {
            let polys: Vec<String> = coords
                .as_array()?
                .iter()
                .filter_map(Value::as_array)
                .map(|rings| {
                    let rs: Vec<String> = rings
                        .iter()
                        .filter_map(Value::as_array)
                        .map(|r| ring_to_wkt(r))
                        .collect();
                    format!("({})", rs.join(", "))
                })
                .collect();
            Some(format!("MULTIPOLYGON({})", polys.join(", ")))
        }
        _ => None,
    }
}

/// Imports a GeoJSON FeatureCollection into ClickHouse using `FORMAT JSONEachRow`.
/// Avoids GDAL/SQL single-row inserts and supports WKT, GeoJSON string, or lon/lat dual columns.
pub async fn import_geojson_features(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    feature_collection: &Value,
    mode: ClickHouseGeomMode,
    create_table: bool,
) -> Result<usize> {
    let features = feature_collection
        .get("features")
        .and_then(Value::as_array)
        .ok_or_else(|| DbError::Query("GeoJSON 缺少 features 数组".into()))?;
    if features.is_empty() {
        return Ok(0);
    }

    let mut prop_keys: Vec<String> = Vec::new();
    let mut rows: Vec<Map<String, Value>> = Vec::with_capacity(features.len());

    for (idx, feat) in features.iter().enumerate() {
        let mut row = Map::new();
        row.insert("id".into(), Value::from((idx + 1) as u64));
        if let Some(props) = feat.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                if k == "id" {
                    continue;
                }
                if !prop_keys.contains(k) {
                    prop_keys.push(k.clone());
                }
                row.insert(k.clone(), v.clone());
            }
        }
        if let Some(geom) = feat.get("geometry") {
            match mode {
                ClickHouseGeomMode::Wkt => {
                    if let Some(wkt) = geojson_geometry_to_wkt(geom) {
                        row.insert("geom_wkt".into(), Value::String(wkt));
                    }
                }
                ClickHouseGeomMode::GeoJson => {
                    row.insert("geom_geojson".into(), Value::String(geom.to_string()));
                }
                ClickHouseGeomMode::LonLat => {
                    if geom.get("type").and_then(Value::as_str) == Some("Point") {
                        if let Some(arr) = geom.get("coordinates").and_then(Value::as_array) {
                            if let Some((lon, lat)) = format_coord_pair(arr) {
                                row.insert("lon".into(), Value::from(lon));
                                row.insert("lat".into(), Value::from(lat));
                            }
                        }
                    }
                }
            }
        }
        rows.push(row);
    }

    if create_table {
        let target = if schema.trim().is_empty() {
            quote_ch_ident(table)
        } else {
            format!("{}.{}", quote_ch_ident(schema), quote_ch_ident(table))
        };
        let mut col_defs = vec!["`id` UInt64".to_string()];
        for k in &prop_keys {
            col_defs.push(format!("{} Nullable(String)", quote_ch_ident(k)));
        }
        match mode {
            ClickHouseGeomMode::Wkt => col_defs.push("`geom_wkt` String".into()),
            ClickHouseGeomMode::GeoJson => col_defs.push("`geom_geojson` String".into()),
            ClickHouseGeomMode::LonLat => {
                col_defs.push("`lon` Float64".into());
                col_defs.push("`lat` Float64".into());
            }
        }
        let ddl = format!(
            "CREATE TABLE IF NOT EXISTS {target} ({}) ENGINE = MergeTree() ORDER BY `id`",
            col_defs.join(", ")
        );
        let _ = send_sql(profile, &ddl, None, Some(schema)).await?;
    }

    // Stringify non-string property values so ClickHouse Nullable(String) accepts mixed JSON safely.
    for row in &mut rows {
        for k in &prop_keys {
            if let Some(val) = row.get_mut(k) {
                match val {
                    Value::Null | Value::String(_) => {}
                    other => *other = Value::String(other.to_string()),
                }
            }
        }
    }

    bulk_insert_json_each_row(profile, schema, table, &rows).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_result_queries_and_escapes() {
        assert!(is_result_query("SELECT 1"));
        assert!(is_result_query("  with cte as (select 1) select * from cte"));
        assert!(is_result_query("SHOW TABLES"));
        assert!(!is_result_query("CREATE TABLE t (id Int32) ENGINE = Memory"));
        assert!(!is_result_query("INSERT INTO t VALUES (1)"));
        assert!(has_explicit_format("SELECT 1 FORMAT JSONEachRow"));
        assert!(!has_explicit_format("SELECT formatDateTime(now(), '%Y-%m-%d')"));
        assert_eq!(escape_sql_str("a'b\\c"), "a\\'b\\\\c");
    }
}
