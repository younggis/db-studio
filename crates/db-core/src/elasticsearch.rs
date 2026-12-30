//! Elasticsearch HTTP REST API adapter powered by `reqwest`.
//!
//! Supports:
//! - Basic Auth, API Key (`user = "ApiKey"`), and optional self-signed TLS bypass
//! - Index discovery (`_cat/indices`) and mapping flattening (`_mapping`, including `geo_point` / `geo_shape`)
//! - JSON Query DSL (`_search`) and optional ES SQL (`_sql`)
//! - Bulk API (`_bulk`) document/GeoJSON ingestion

use std::time::{Duration, Instant};

use reqwest::Client;
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, TlsMode};

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

fn base_url(profile: &ConnectionProfile) -> String {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(9200);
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
        .map_err(|e| DbError::Connection(format!("构建 Elasticsearch HTTP 客户端失败：{e}")))
}

fn apply_auth(req: reqwest::RequestBuilder, profile: &ConnectionProfile) -> reqwest::RequestBuilder {
    let user = profile.user.as_deref().map(str::trim).unwrap_or("");
    let pass = profile.password.as_deref().unwrap_or("");
    if user.eq_ignore_ascii_case("apikey") && !pass.is_empty() {
        req.header("Authorization", format!("ApiKey {pass}"))
    } else if !user.is_empty() {
        req.basic_auth(user, Some(pass))
    } else {
        req
    }
}

pub async fn es_version(profile: &ConnectionProfile) -> Result<String> {
    let client = build_client(profile)?;
    let url = format!("{}/", base_url(profile));
    let resp = apply_auth(client.get(&url), profile)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("Elasticsearch 连接失败：{e}")))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Connection(format!(
            "Elasticsearch 返回 HTTP {status}: {}",
            body.trim()
        )));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Connection(format!("解析 Elasticsearch 版本响应失败：{e}")))?;
    let ver = parsed
        .pointer("/version/number")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let cluster = parsed
        .get("cluster_name")
        .and_then(Value::as_str)
        .unwrap_or("elasticsearch");
    Ok(format!("Elasticsearch {ver} ({cluster})"))
}

pub async fn list_schemas(_profile: &ConnectionProfile) -> Result<Vec<String>> {
    Ok(vec!["indices".into()])
}

pub async fn list_tables(profile: &ConnectionProfile, limit: usize) -> Result<Vec<TableInfo>> {
    let client = build_client(profile)?;
    let url = format!("{}/_cat/indices?format=json&h=index,docs.count,health,status", base_url(profile));
    let resp = apply_auth(client.get(&url), profile)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("获取 Elasticsearch 索引列表失败：{e}")))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "Elasticsearch _cat/indices 返回 HTTP {status}: {}",
            body.trim()
        )));
    }
    let arr: Vec<Value> = serde_json::from_str(&body)
        .map_err(|e| DbError::Query(format!("解析 Elasticsearch 索引列表失败：{e}")))?;
    let mut out = Vec::new();
    for item in arr.into_iter().take(limit.clamp(1, 10_000)) {
        let Some(name) = item.get("index").and_then(Value::as_str) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let est = item
            .get("docs.count")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok());
        out.push(TableInfo {
            schema: "indices".into(),
            name: name.to_string(),
            table_type: "index".into(),
            estimated_rows: est,
            geometry_columns: Vec::new(),
            distribution: None,
            time_series_kind: None,
            stable_name: None,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn collect_mapping_fields(prefix: &str, props: &Map<String, Value>, out: &mut Vec<ColumnInfo>) {
    for (name, spec) in props {
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let field_type = spec
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("object")
            .to_string();
        if let Some(sub) = spec.get("properties").and_then(Value::as_object) {
            collect_mapping_fields(&full, sub, out);
        } else {
            out.push(ColumnInfo {
                name: full,
                data_type: field_type,
                nullable: true,
                primary_key: false,
                default_value: None,
            });
        }
    }
}

pub async fn list_columns(profile: &ConnectionProfile, index: &str) -> Result<Vec<ColumnInfo>> {
    let client = build_client(profile)?;
    let url = format!("{}/{index}/_mapping", base_url(profile));
    let resp = apply_auth(client.get(&url), profile)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("获取 Elasticsearch mapping 失败：{e}")))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "Elasticsearch _mapping 返回 HTTP {status}: {}",
            body.trim()
        )));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| DbError::Query(format!("解析 Elasticsearch mapping 失败：{e}")))?;
    let mut cols = vec![ColumnInfo {
        name: "_id".into(),
        data_type: "keyword".into(),
        nullable: false,
        primary_key: true,
        default_value: None,
    }];
    if let Some(obj) = parsed.as_object() {
        for (_idx_name, idx_val) in obj {
            if let Some(props) = idx_val
                .pointer("/mappings/properties")
                .and_then(Value::as_object)
            {
                collect_mapping_fields("", props, &mut cols);
            }
        }
    }
    Ok(cols)
}

/// Executes either an Elasticsearch Query DSL JSON payload (`_search`) or an ES SQL query (`_sql`).
///
/// DSL format accepts either:
/// - `{"index": "my-index", "query": {...}, "size": 100}`
/// - or raw `_search` body using `profile.database` as the default index.
pub async fn execute_query(
    profile: &ConnectionProfile,
    input: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(DbError::Query("Elasticsearch 查询内容为空".into()));
    }
    if trimmed.starts_with('{') {
        execute_dsl(profile, trimmed, max_rows, PREVIEW_MAX_BYTES).await
    } else {
        execute_sql(profile, trimmed, max_rows, PREVIEW_MAX_BYTES).await
    }
}

async fn execute_sql(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let client = build_client(profile)?;
    let url = format!("{}/_sql?format=json", base_url(profile));
    let clean_sql = sql
        .trim()
        .trim_end_matches(';')
        .replace("\"indices\".", "")
        .replace("indices.", "");
    let body = serde_json::json!({
        "query": clean_sql,
        "fetch_size": max_rows.clamp(1, 10_000),
    });
    let resp = apply_auth(client.post(&url), profile)
        .json(&body)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("Elasticsearch _sql 请求失败：{e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "Elasticsearch _sql 返回 HTTP {status}: {}",
            text.trim()
        )));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| DbError::Query(format!("解析 Elasticsearch _sql 响应失败：{e}")))?;
    let columns: Vec<String> = parsed
        .get("columns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| c.get("name").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let rows_val = parsed
        .get("rows")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_more = parsed.get("cursor").and_then(Value::as_str).is_some()
        || rows_val.len() > max_rows;
    let mut out_rows = Vec::new();
    let mut total_bytes = 0usize;
    for r in rows_val.into_iter().take(max_rows) {
        if total_bytes >= max_bytes {
            break;
        }
        let mut map = Map::new();
        if let Some(arr) = r.as_array() {
            for (i, col) in columns.iter().enumerate() {
                let v = arr.get(i).cloned().unwrap_or(Value::Null);
                total_bytes += v.to_string().len();
                map.insert(col.clone(), v);
            }
        }
        out_rows.push(map);
    }
    let row_count = out_rows.len();
    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        rows: out_rows,
        row_count,
        duration_ms: started.elapsed().as_millis() as u64,
        command: format!("ES SQL {row_count}"),
        preview: if has_more {
            Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows: 0,
                omitted_cells: 0,
            total_bytes,
            })
        } else {
            None
        },
        graph: None,
    })
}

pub async fn execute_dsl(
    profile: &ConnectionProfile,
    dsl_json: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let mut body: Value = serde_json::from_str(dsl_json)
        .map_err(|e| DbError::Query(format!("Query DSL 不是合法 JSON：{e}")))?;
    let index = body
        .as_object_mut()
        .and_then(|o| o.remove("index"))
        .and_then(|v| v.as_str().map(String::from))
        .or_else(|| profile.database.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "_all".into());

    if let Some(obj) = body.as_object_mut() {
        let cap = max_rows.clamp(1, 10_000) as u64;
        let requested = obj.get("size").and_then(Value::as_u64).unwrap_or(cap);
        obj.insert("size".into(), Value::from(requested.min(cap)));
    }

    let client = build_client(profile)?;
    let url = format!("{}/{index}/_search", base_url(profile));
    let resp = apply_auth(client.post(&url), profile)
        .json(&body)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("Elasticsearch _search 请求失败：{e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "Elasticsearch _search 返回 HTTP {status}: {}",
            text.trim()
        )));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| DbError::Query(format!("解析 Elasticsearch _search 响应失败：{e}")))?;
    let total = parsed
        .pointer("/hits/total/value")
        .and_then(Value::as_u64)
        .or_else(|| parsed.pointer("/hits/total").and_then(Value::as_u64))
        .unwrap_or(0) as usize;
    let hits = parsed
        .pointer("/hits/hits")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut col_set: Vec<String> = vec!["_id".into()];
    let mut rows: Vec<Map<String, Value>> = Vec::with_capacity(hits.len());
    let mut total_bytes = 0usize;
    let mut has_more = false;

    for hit in hits {
        if rows.len() >= max_rows || total_bytes >= max_bytes {
            has_more = true;
            break;
        }
        let mut map = Map::new();
        if let Some(id) = hit.get("_id") {
            total_bytes += id.to_string().len();
            map.insert("_id".into(), id.clone());
        }
        if let Some(src) = hit.get("_source").and_then(Value::as_object) {
            for (k, v) in src {
                if !col_set.contains(k) {
                    col_set.push(k.clone());
                }
                total_bytes += v.to_string().len();
                map.insert(k.clone(), v.clone());
            }
        }
        rows.push(map);
    }

    if total > rows.len() {
        has_more = true;
    }

    let row_count = rows.len();
    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns: col_set,
        rows,
        row_count,
        duration_ms: started.elapsed().as_millis() as u64,
        command: format!("ES SEARCH {row_count}"),
        preview: if has_more {
            Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows: total.saturating_sub(row_count),
                omitted_cells: 0,
            total_bytes,
            })
        } else {
            None
        },
        graph: None,
    })
}

/// Bulk-indexes documents into an Elasticsearch index using `/_bulk` NDJSON API.
/// Returns the number of successfully indexed documents.
pub async fn bulk_index(
    profile: &ConnectionProfile,
    index: &str,
    docs: &[Map<String, Value>],
    refresh: bool,
) -> Result<usize> {
    if docs.is_empty() {
        return Ok(0);
    }
    let mut ndjson = String::new();
    for doc in docs {
        let mut action = Map::new();
        if let Some(id) = doc.get("_id").and_then(Value::as_str) {
            action.insert("_id".into(), Value::String(id.to_string()));
        }
        let mut header = Map::new();
        header.insert("index".into(), Value::Object(action));
        ndjson.push_str(&serde_json::to_string(&header).map_err(|e| DbError::Query(e.to_string()))?);
        ndjson.push('\n');

        let mut clean_doc = doc.clone();
        clean_doc.remove("_id");
        ndjson.push_str(&serde_json::to_string(&clean_doc).map_err(|e| DbError::Query(e.to_string()))?);
        ndjson.push('\n');
    }

    let client = build_client(profile)?;
    let url = if refresh {
        format!("{}/{index}/_bulk?refresh=true", base_url(profile))
    } else {
        format!("{}/{index}/_bulk", base_url(profile))
    };
    let resp = apply_auth(client.post(&url), profile)
        .header("Content-Type", "application/x-ndjson")
        .body(ndjson)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("Elasticsearch _bulk 请求失败：{e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DbError::Query(format!(
            "Elasticsearch _bulk 返回 HTTP {status}: {}",
            text.trim()
        )));
    }
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| DbError::Query(format!("解析 Elasticsearch _bulk 响应失败：{e}")))?;
    if parsed.get("errors").and_then(Value::as_bool).unwrap_or(false) {
        let first_err = parsed
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find_map(|item| {
                    item.pointer("/index/error/reason")
                        .and_then(Value::as_str)
                        .map(String::from)
                })
            })
            .unwrap_or_else(|| "部分文档写入失败".into());
        return Err(DbError::Query(format!("Elasticsearch _bulk 写入错误：{first_err}")));
    }
    Ok(docs.len())
}

/// Geometry mapping type for Elasticsearch GIS Bulk ingestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsGeoFieldType {
    GeoPoint,
    GeoShape,
}

impl EsGeoFieldType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GeoPoint => "geo_point",
            Self::GeoShape => "geo_shape",
        }
    }
}

/// Validates that a polygon linear ring is closed (first coordinate == last coordinate).
pub fn is_valid_closed_ring(ring: &[Value]) -> bool {
    if ring.len() < 4 {
        return false;
    }
    ring.first() == ring.last()
}

/// Ensures an Elasticsearch index exists with the requested `geo_point` / `geo_shape` mapping.
pub async fn ensure_geo_index(
    profile: &ConnectionProfile,
    index: &str,
    geo_field: &str,
    geo_type: EsGeoFieldType,
) -> Result<()> {
    let client = build_client(profile)?;
    let url = format!("{}/{index}", base_url(profile));
    let head = apply_auth(client.head(&url), profile).send().await;
    if let Ok(r) = head {
        if r.status().is_success() {
            return Ok(());
        }
    }
    let body = serde_json::json!({
        "mappings": {
            "properties": {
                geo_field: { "type": geo_type.as_str() }
            }
        }
    });
    let resp = apply_auth(client.put(&url), profile)
        .json(&body)
        .send()
        .await
        .map_err(|e| DbError::Connection(format!("创建 Elasticsearch 空间索引失败：{e}")))?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(DbError::Query(format!(
            "创建 Elasticsearch 索引 {index} 失败：{}",
            text.trim()
        )));
    }
    Ok(())
}

/// Imports a GeoJSON FeatureCollection into Elasticsearch using the `/_bulk` API.
/// Validates Polygon ring closure before indexing as `geo_shape`.
pub async fn import_geojson_features(
    profile: &ConnectionProfile,
    index: &str,
    feature_collection: &Value,
    geo_field: &str,
    geo_type: EsGeoFieldType,
    create_mapping: bool,
    refresh: bool,
) -> Result<usize> {
    let features = feature_collection
        .get("features")
        .and_then(Value::as_array)
        .ok_or_else(|| DbError::Query("GeoJSON 缺少 features 数组".into()))?;
    if features.is_empty() {
        return Ok(0);
    }

    if create_mapping {
        ensure_geo_index(profile, index, geo_field, geo_type).await?;
    }

    let mut docs: Vec<Map<String, Value>> = Vec::with_capacity(features.len());
    for (idx, feat) in features.iter().enumerate() {
        let mut doc = Map::new();
        let id = feat
            .get("id")
            .and_then(|v| v.as_str().map(String::from).or_else(|| v.as_i64().map(|n| n.to_string())))
            .unwrap_or_else(|| format!("feat-{}", idx + 1));
        doc.insert("_id".into(), Value::String(id));

        if let Some(props) = feat.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                if k != "_id" {
                    doc.insert(k.clone(), v.clone());
                }
            }
        }

        if let Some(geom) = feat.get("geometry") {
            let gtype = geom.get("type").and_then(Value::as_str).unwrap_or("");
            match geo_type {
                EsGeoFieldType::GeoPoint => {
                    if gtype != "Point" {
                        return Err(DbError::Query(format!(
                            "geo_point 仅支持 Point 几何，收到：{gtype}"
                        )));
                    }
                    let coords = geom
                        .get("coordinates")
                        .and_then(Value::as_array)
                        .ok_or_else(|| DbError::Query("Point 缺少 coordinates".into()))?;
                    let lon = coords.first().and_then(Value::as_f64).ok_or_else(|| DbError::Query("无效经度".into()))?;
                    let lat = coords.get(1).and_then(Value::as_f64).ok_or_else(|| DbError::Query("无效纬度".into()))?;
                    doc.insert(geo_field.to_string(), serde_json::json!({ "lat": lat, "lon": lon }));
                }
                EsGeoFieldType::GeoShape => {
                    if gtype == "Polygon" {
                        if let Some(rings) = geom.get("coordinates").and_then(Value::as_array) {
                            for ring in rings {
                                if let Some(arr) = ring.as_array() {
                                    if !is_valid_closed_ring(arr) {
                                        return Err(DbError::Query(
                                            "Polygon 环未闭合或顶点数少于 4，无法写入 geo_shape".into(),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    doc.insert(geo_field.to_string(), geom.clone());
                }
            }
        }
        docs.push(doc);
    }

    bulk_index(profile, index, &docs, refresh).await
}
