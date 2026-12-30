//! Vector collection backends (Qdrant REST & Milvus REST v2).
//!
//! Both engines share the object tree, ranked result grid and WKT/grid map projection.
use crate::{rest, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo};
use crate::vector::Distance;
use serde_json::{json, Map, Value};
use std::time::Instant;
use storage_core::{ConnectionProfile, DatabaseEngine};

fn error(s: &str) -> DbError {
    DbError::Query(s.to_owned())
}

pub fn supports(e: DatabaseEngine) -> bool {
    matches!(e, DatabaseEngine::Qdrant | DatabaseEngine::Milvus)
}

fn is_milvus(p: &ConnectionProfile) -> bool {
    p.engine == DatabaseEngine::Milvus
}

fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', '\0', '?', '#'])
    {
        return Err(DbError::Connection("Invalid collection name".into()));
    }
    Ok(())
}

/// Performs an authenticated, bounded REST call and checks both HTTP status and
/// engine business status. Credentials are sent as headers only and never logged
/// or included in error messages.
async fn call(p: &ConnectionProfile, path: &[&str], body: Option<Value>) -> Result<Value> {
    let milvus = is_milvus(p);
    let key = p.password.as_deref().unwrap_or("");
    let milvus_body;
    let request = if milvus {
        let mut segments = vec!["v2", "vectordb"];
        segments.extend_from_slice(path);
        let mut obj = body
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        if !obj.contains_key("dbName") {
            let db = p
                .database
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("default");
            obj.insert("dbName".into(), json!(db));
        }
        milvus_body = Value::Object(obj);
        let mut req = rest::request(p, &segments, Some(&milvus_body))?;
        if !key.is_empty() {
            let auth = match p.user.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(user) => format!("Bearer {user}:{key}"),
                None => format!("Bearer {key}"),
            };
            req = req.header("Authorization", auth);
        }
        req
    } else {
        let req = rest::request(p, path, body.as_ref())?;
        if !key.is_empty() {
            req.header("api-key", key)
        } else {
            req
        }
    };
    let mut response = rest::send(request).await?;
    if milvus {
        let code = response.get("code").and_then(Value::as_i64);
        let status = response.get("status").and_then(Value::as_str);
        let ok = code == Some(0)
            || (code.is_none()
                && status.is_some_and(|s| {
                    s.eq_ignore_ascii_case("success") || s.eq_ignore_ascii_case("ok")
                }));
        if !ok {
            let msg = response
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| response.get("reason").and_then(Value::as_str))
                .or_else(|| response.pointer("/status/error").and_then(Value::as_str))
                .unwrap_or("Milvus request failed");
            return Err(error(&format!("Milvus: {msg}")));
        }
        let data = response
            .get("data")
            .ok_or_else(|| error("Missing Milvus result"))?;
        if !data.is_object() && !data.is_array() {
            return Err(error("Invalid Milvus result"));
        }
        return Ok(data.clone());
    }
    if response["status"] != "ok" {
        return Err(error(
            response
                .pointer("/status/error")
                .and_then(Value::as_str)
                .or_else(|| response.get("message").and_then(Value::as_str))
                .unwrap_or("Qdrant request failed"),
        ));
    }
    Ok(response["result"].take())
}

pub async fn list_tables(p: &ConnectionProfile, limit: usize) -> Result<Vec<TableInfo>> {
    let result = if is_milvus(p) {
        call(p, &["collections", "list"], Some(json!({}))).await?
    } else {
        call(p, &["collections"], None).await?
    };
    let names: Vec<String> = if is_milvus(p) {
        result
            .as_array()
            .ok_or_else(|| error("Missing collections"))?
            .iter()
            .map(|item| {
                item
                    .as_str()
                    .or_else(|| item["name"].as_str())
                    .or_else(|| item["collectionName"].as_str())
                    .map(String::from)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| error("Missing collection name"))?
    } else {
        result["collections"]
            .as_array()
            .ok_or_else(|| error("Missing collections"))?
            .iter()
            .map(|item| {
                item["name"]
                    .as_str()
                    .ok_or_else(|| error("Missing collection name"))
                    .map(String::from)
            })
            .collect::<Result<Vec<_>>>()?
    };
    names
        .into_iter()
        .take(limit)
        .map(|name| {
            Ok(TableInfo {
                schema: "Collections".into(),
                name,
                table_type: "collection".into(),
                estimated_rows: None,
                geometry_columns: vec![],
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            })
        })
        .collect()
}

fn field(name: &str, data_type: String) -> ColumnInfo {
    ColumnInfo {
        name: name.to_string(),
        data_type,
        nullable: true,
        primary_key: false,
        default_value: None,
    }
}

fn dense(name: &str, dim: u64, metric: &str) -> ColumnInfo {
    let mut c = field(name, format!("vector({dim})"));
    if !metric.is_empty() {
        c.default_value = Some(metric.into());
    }
    c
}

fn qdrant_fields(result: &Value) -> Vec<ColumnInfo> {
    let mut out = Vec::new();
    if let Some(v) = result.pointer("/config/params/vectors") {
        let mut add = |name: &str, v: &Value| {
            if let Some(size) = v["size"].as_u64() {
                out.push(dense(name, size, v["distance"].as_str().unwrap_or("")));
                if v.get("hnsw_config").is_some_and(Value::is_object)
                    || result
                        .pointer("/config/hnsw_config")
                        .is_some_and(Value::is_object)
                {
                    out.push(field(name, "index:HNSW".into()));
                }
            }
        };
        if v["size"].is_number() {
            add("(default)", v)
        } else if let Some(named) = v.as_object() {
            for (name, value) in named {
                add(name, value)
            }
        }
    }
    if let Some(schema) = result["payload_schema"].as_object() {
        for (name, v) in schema {
            let ty = v["data_type"]
                .as_str()
                .or_else(|| v.as_str())
                .unwrap_or("unknown");
            out.push(field(name, format!("payload:{ty}")));
            out.push(field(name, format!("index:{ty}")));
        }
    }
    out
}

fn dim_from_type(ty: &str) -> Option<u64> {
    let open = ty.find('(')?;
    let close = ty[open + 1..].find(')')? + open + 1;
    ty[open + 1..close].trim().parse().ok()
}

fn milvus_fields(info: &Value) -> Vec<ColumnInfo> {
    let mut out = Vec::new();
    if let Some(indexes) = info["indexes"].as_array() {
        for idx in indexes {
            let name = idx["indexName"]
                .as_str()
                .or_else(|| idx["name"].as_str())
                .unwrap_or("index");
            let target = idx["fieldName"]
                .as_str()
                .or_else(|| idx["columnName"].as_str())
                .unwrap_or("");
            let method = idx["indexType"]
                .as_str()
                .or_else(|| idx["metricType"].as_str())
                .unwrap_or("unknown");
            let metric = idx["metricType"].as_str().unwrap_or("");
            let mut c = field(name, format!("index:{method}"));
            c.default_value = Some(format!("{target} · {metric}"));
            out.push(c);
        }
    }
    if let Some(fields) = info["fields"].as_array() {
        for f in fields {
            let Some(name) = f["name"].as_str().or_else(|| f["fieldName"].as_str()) else {
                continue;
            };
            let ty = f["type"]
                .as_str()
                .or_else(|| f["dataType"].as_str())
                .unwrap_or("unknown");
            let lower = ty.to_ascii_lowercase();
            let vector = lower.starts_with("floatvector")
                || lower.starts_with("float16vector")
                || lower.starts_with("bfloat16vector");
            let dim = f
                .pointer("/params/dim")
                .or_else(|| f.pointer("/typeParams/dim"))
                .or_else(|| f.pointer("/elementTypeParams/dim"))
                .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .or_else(|| f["params"].as_array().and_then(|params| {
                    params.iter().find(|p| p["key"].as_str() == Some("dim"))
                }).and_then(|p| p["value"].as_u64().or_else(|| p["value"].as_str().and_then(|s| s.parse().ok()))))
                .or_else(|| dim_from_type(ty));
            let metric = info["indexes"].as_array().and_then(|indexes| {
                indexes.iter().find(|idx| {
                    idx["fieldName"].as_str() == Some(name)
                        || idx["columnName"].as_str() == Some(name)
                })
            }).and_then(|idx| idx["metricType"].as_str());
            let mut c = if vector {
                match dim {
                    Some(d) => dense(name, d, metric.unwrap_or("")),
                    None => field(name, "vector".into()),
                }
            } else {
                field(name, format!("field:{ty}"))
            };
            c.primary_key = f["primaryKey"]
                .as_bool()
                .or_else(|| f["isPrimary"].as_bool())
                .unwrap_or(false);
            if c.default_value.is_none() {
                c.default_value = metric.map(String::from);
            }
            out.push(c);
        }
    }
    out
}

pub async fn list_columns(p: &ConnectionProfile, collection: &str) -> Result<Vec<ColumnInfo>> {
    validate_name(collection)?;
    if is_milvus(p) {
        let info = call(
            p,
            &["collections", "describe"],
            Some(json!({"collectionName": collection})),
        )
        .await?;
        return Ok(milvus_fields(&info));
    }
    let result = call(p, &["collections", collection], None).await?;
    let mut fields = qdrant_fields(&result);
    // Qdrant's payload_schema lists indexed fields only. Sample one page to
    // expose unindexed fields without classifying them as indexes.
    if let Ok(sample) = call(
        p,
        &["collections", collection, "points", "scroll"],
        Some(json!({"limit":10,"with_payload":true,"with_vector":false})),
    )
    .await
    {
        for point in sample["points"].as_array().into_iter().flatten() {
            if let Some(payload) = point["payload"].as_object() {
                for (key, v) in payload {
                    if !fields
                        .iter()
                        .any(|c| c.name == *key && c.data_type.starts_with("payload:"))
                    {
                        let ty = match v {
                            Value::Bool(_) => "bool",
                            Value::Number(_) => "number",
                            Value::String(_) => "string",
                            Value::Array(_) => "array",
                            Value::Object(_) => "object",
                            Value::Null => "unknown",
                        };
                        fields.push(field(key, format!("payload:{ty} (sample)")));
                    }
                }
            }
        }
    }
    Ok(fields)
}

pub fn preview(engine: DatabaseEngine, name: &str) -> String {
    debug_assert!(supports(engine));
    if engine == DatabaseEngine::Milvus {
        json!({"collectionName":name,"limit":100,"outputFields":["*"]}).to_string()
    } else {
        json!({"collection":name,"limit":100,"with_payload":true,"with_vector":true}).to_string()
    }
}

fn coordinate(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

pub fn geo(value: &Value) -> Option<Value> {
    fn point(x: f64, y: f64) -> Option<Value> {
        if x.abs() > 180. || y.abs() > 90. || !x.is_finite() || !y.is_finite() {
            return None;
        }
        Some(json!(format!("POINT ({x} {y})")))
    }
    fn wkt(s: &str) -> Option<Value> {
        let s = s.trim();
        let s = s
            .get(..10)
            .filter(|p| p.eq_ignore_ascii_case("SRID=4326;"))
            .map(|_| s[10..].trim())
            .unwrap_or(s);
        if s.len() >= 5 && s.as_bytes()[..5].eq_ignore_ascii_case(b"POINT") {
            let rest = s[5..].trim_start();
            if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
                let mut values = inner.split_whitespace();
                return point(values.next()?.parse().ok()?, values.next()?.parse().ok()?);
            }
            return None;
        }
        for prefix in [
            "MULTIPOLYGON",
            "MULTILINESTRING",
            "MULTIPOINT",
            "LINESTRING",
            "POLYGON",
        ] {
            if s.get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
                && s[prefix.len()..].trim_start().starts_with('(')
            {
                return Some(json!(s));
            }
        }
        None
    }
    fn object_point(obj: &Map<String, Value>) -> Option<Value> {
        if obj.get("type").and_then(Value::as_str) == Some("Point") {
            if let Some(coords) = obj.get("coordinates").and_then(Value::as_array) {
                if coords.len() >= 2 {
                    return point(coordinate(&coords[0])?, coordinate(&coords[1])?);
                }
            }
        }
        let y = obj
            .get("lat")
            .or_else(|| obj.get("latitude"))
            .and_then(coordinate);
        let x = obj
            .get("lon")
            .or_else(|| obj.get("lng"))
            .or_else(|| obj.get("longitude"))
            .and_then(coordinate);
        if let (Some(y), Some(x)) = (y, x) {
            return point(x, y);
        }
        None
    }
    if let Some(s) = value.as_str() {
        return wkt(s);
    }
    if let Some(pair) = value.as_array() {
        return (pair.len() == 2).then(|| point(coordinate(&pair[0])?, coordinate(&pair[1])?)).flatten();
    }
    let Some(obj) = value.as_object() else {
        return None;
    };
    if let Some(p) = object_point(obj) {
        return Some(p);
    }
    for key in [
        "location",
        "geo",
        "geom",
        "coordinates",
        "wkt",
        "geometry",
        "payload",
        "entity",
    ] {
        if let Some(candidate) = obj.get(key).and_then(geo) {
            return Some(candidate);
        }
    }
    obj.values()
        .filter(|v| v.is_string())
        .find_map(geo)
}

/// Flattens a Milvus entity/search hit into a result row with a `score` column.
fn milvus_row(hit: &Value) -> Result<Value> {
    let obj = hit.as_object().ok_or_else(|| error("Invalid vector result"))?;
    let mut row = Map::new();
    if let Some(entity) = obj.get("entity").and_then(Value::as_object) {
        for (k, v) in entity {
            row.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in obj {
        if k != "entity" {
            row.insert(k.clone(), v.clone());
        }
    }
    if let Some(score) = obj.get("distance").or_else(|| obj.get("score")) {
        row.insert("score".into(), score.clone());
    }
    Ok(Value::Object(row))
}

fn grid(points: &[Value], max: usize, more: bool, start: Instant) -> Result<QueryResult> {
    let mut rows = Vec::new();
    let mut columns = Vec::new();
    let mut vector_columns = Vec::new();
    let mut bytes = 0;
    for point in points.iter().take(max) {
        let mut row = point
            .as_object()
            .ok_or_else(|| error("Invalid vector result"))?
            .clone();
        if let Some(g) = geo(point) {
            row.insert("geometry".into(), g);
        }
        if row.get("vector").is_some_and(Value::is_object) {
            if let Some(Value::Object(values)) = row.remove("vector") {
                for (name, v) in values {
                    row.insert(format!("vector.{name}"), v);
                }
            }
        }
        for (k, v) in &row {
            if !columns.contains(k) {
                columns.push(k.clone())
            }
            if v.as_array()
                .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_number))
                && !vector_columns.contains(k)
            {
                vector_columns.push(k.clone())
            }
        }
        bytes += serde_json::to_vec(&row)
            .map_err(|e| error(&e.to_string()))?
            .len();
        rows.push(row);
    }
    let omitted_rows = points.len() - rows.len();
    Ok(QueryResult {
        columns,
        vector_columns,
        rows,
        row_count: points.len(),
        duration_ms: start.elapsed().as_millis() as u64,
        command: "QUERY".into(),
        preview: (more || omitted_rows > 0).then_some(QueryPreviewMeta {
            has_more: true,
            omitted_rows,
            omitted_cells: 0,
            total_bytes: bytes,
        }),
        graph: None,
    })
}

pub async fn execute(p: &ConnectionProfile, source: &str, max: usize) -> Result<QueryResult> {
    let start = Instant::now();
    let milvus = is_milvus(p);
    let mut body: Map<String, Value> =
        serde_json::from_str(source).map_err(|e| error(&format!("需要 JSON 查询对象: {e}")))?;
    let collection = body
        .remove("collection")
        .or_else(|| body.remove("collectionName"))
        .ok_or_else(|| error("Missing collection"))?;
    let name = collection
        .as_str()
        .ok_or_else(|| error("Invalid collection"))?;
    validate_name(name)?;
    if let Some(limit) = body.get("limit") {
        let n = limit.as_u64().ok_or_else(|| error("Invalid limit (1–10000)"))?;
        if !(1..=10000).contains(&n) {
            return Err(error("Invalid limit (1–10000)"));
        }
    }
    body.entry("limit").or_insert(json!(100));
    let (points, more) = if milvus {
        body.entry("outputFields").or_insert(json!(["*"]));
        body.insert("collectionName".into(), json!(name));
        let requested = body["limit"].as_u64().unwrap_or(100) as usize;
        let path = if body.contains_key("data") {
            ["entities", "search"]
        } else {
            ["entities", "query"]
        };
        let result = call(p, &path, Some(Value::Object(body))).await?;
        let hits = result.as_array().ok_or_else(|| error("Invalid Milvus result"))?;
        let rows = hits.iter().map(milvus_row).collect::<Result<Vec<_>>>()?;
        (rows, hits.len() >= requested)
    } else {
        body.entry("with_payload").or_insert(json!(true));
        let result = call(
            p,
            &["collections", name, "points", "query"],
            Some(Value::Object(body)),
        )
        .await?;
        let points = result["points"]
            .as_array()
            .ok_or_else(|| error("Missing points"))?
            .clone();
        let more = !result["next_page_offset"].is_null();
        (points, more)
    };
    grid(&points, max, more, start)
}

fn metric_of(engine: DatabaseEngine, column: &ColumnInfo) -> Distance {
    let raw = column.default_value.as_deref().unwrap_or("");
    if engine == DatabaseEngine::Milvus {
        let lower = raw.to_ascii_lowercase();
        if lower.contains("cosine") {
            Distance::Cosine
        } else if lower.contains("ip") || lower.contains("inner") {
            Distance::InnerProduct
        } else {
            Distance::L2
        }
    } else if raw.eq_ignore_ascii_case("cosine") {
        Distance::Cosine
    } else {
        Distance::L2
    }
}

pub async fn search(
    profile: &ConnectionProfile,
    table: &str,
    column: &ColumnInfo,
    values: &[f32],
    k: usize,
) -> Result<QueryResult> {
    let metric = metric_of(profile.engine, column);
    crate::vector::validate(
        values,
        crate::vector::dimension(&column.data_type).flatten(),
        metric,
        k,
    )?;
    let body = if profile.engine == DatabaseEngine::Milvus {
        let mut b = json!({
            "collectionName": table,
            "data": [values],
            "limit": k,
            "outputFields": ["*"]
        });
        if !column.name.is_empty() && column.name != "(default)" {
            b["annsField"] = json!(column.name);
        }
        b
    } else {
        let mut b =
            json!({"collection":table,"query":values,"limit":k,"with_payload":true,"with_vector":true});
        if column.name != "(default)" {
            b["using"] = json!(column.name);
        }
        b
    };
    let tunnel = crate::ssh_tunnel::open_if_configured(profile).await?;
    execute(&tunnel.effective_profile, &body.to_string(), k).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::mock::{self, Captured};
    use crate::{list_schemas, test_connection};
    use std::sync::Arc;

    fn profile(engine: DatabaseEngine, port: u16) -> ConnectionProfile {
        let mut p = ConnectionProfile::new_sqlite("vector-mock", "");
        p.engine = engine;
        p.host = Some("127.0.0.1".into());
        p.port = Some(port);
        p
    }

    #[test]
    fn qdrant_catalog_and_geo() {
        let fields = qdrant_fields(
            &json!({"config":{"params":{"vectors":{"img":{"size":1024,"distance":"Cosine"}}}},"payload_schema":{"city":{"data_type":"keyword"}}}),
        );
        assert_eq!(fields[0].name, "img");
        assert_eq!(fields[0].data_type, "vector(1024)");
        assert_eq!(fields[0].default_value.as_deref(), Some("Cosine"));
        assert!(fields
            .iter()
            .any(|f| f.name == "city" && f.data_type == "index:keyword"));
        let result=grid(&[json!({"id":12,"score":0.9,"vector":{"img":[1,2]},"payload":{"location":{"lat":31,"lon":121}}})],1,false,Instant::now()).unwrap();
        assert_eq!(result.rows[0]["geometry"], "POINT (121 31)");
        assert_eq!(result.rows[0]["score"], 0.9);
        assert_eq!(result.vector_columns, ["vector.img"]);
        assert_eq!(geo(&json!({"geo":[180,91]})), None);
        assert_eq!(
            geo(&json!({"wkt":"POINT(120 40)"})),
            Some(json!("POINT (120 40)"))
        );
    }

    #[tokio::test]
    async fn qdrant_rest_auth_catalog_filter_and_geo() {
        let handler = Arc::new(|c: &Captured| match (c.method.as_str(), c.path.as_str()) {
            ("GET", "/collections") => (
                "200 OK",
                json!({"status":"ok","result":{"collections":[{"name":"places"}]}}).to_string(),
            ),
            ("GET", "/collections/places") => (
                "200 OK",
                json!({"status":"ok","result":{
                    "config":{"params":{"vectors":{"title":{"size":2,"distance":"Cosine"}}}},
                    "payload_schema":{"rating":{"data_type":"integer"}}
                }})
                .to_string(),
            ),
            ("POST", "/collections/places/points/scroll") => (
                "200 OK",
                json!({"status":"ok","result":{"points":[{"payload":{"city":"Chengdu","location":{"lat":30,"lon":104}}}]}})
                    .to_string(),
            ),
            ("POST", "/collections/places/points/query") => (
                "200 OK",
                json!({"status":"ok","result":{"points":[{
                    "id":42,"score":0.9,
                    "payload":{"location":{"lat":30,"lon":104}},
                    "vector":{"title":[1,2]}
                }]}})
                .to_string(),
            ),
            _ => ("404 Not Found", json!({"status":{"error":"not found"}}).to_string()),
        });
        let server = mock::spawn(handler).await;
        let mut p = profile(DatabaseEngine::Qdrant, server.port);
        p.password = Some("secret".into());

        assert_eq!(list_tables(&p, 10).await.unwrap()[0].name, "places");
        assert_eq!(list_schemas(&p).await.unwrap(), vec!["Collections"]);
        let cols = list_columns(&p, "places").await.unwrap();
        assert!(cols.iter().any(|c| c.name == "title" && c.data_type == "vector(2)"));
        assert!(cols.iter().any(|c| c.name == "rating" && c.data_type == "index:integer"));
        assert!(cols.iter().any(|c| c.name == "city" && c.data_type == "payload:string (sample)"));

        let out = execute(
            &p,
            &json!({"collection":"places","query":[1,2],"filter":{"must":[]}}).to_string(),
            10,
        )
        .await
        .unwrap();
        assert_eq!(out.rows[0]["geometry"], "POINT (104 30)");
        assert_eq!(out.rows[0]["score"], 0.9);
        assert_eq!(out.vector_columns, ["vector.title"]);
        assert_eq!(test_connection(&p).await.unwrap().version, "Qdrant REST");

        let calls = server.calls.lock().unwrap();
        assert!(calls.iter().all(|c| c.api_key == "secret" && c.authorization.is_empty()));
        let query = calls.iter().find(|c| c.path.ends_with("/points/query")).unwrap();
        assert_eq!(query.method, "POST");
        assert!(query.body.contains("\"filter\":{\"must\":[]}"));
    }

    #[tokio::test]
    async fn qdrant_reports_http_and_business_errors() {
        let handler = Arc::new(|c: &Captured| {
            if c.path.contains("unauthorized") {
                ("401 Unauthorized", "unauthorized".into())
            } else {
                ("200 OK", json!({"status":{"error":"bad filter"}}).to_string())
            }
        });
        let server = mock::spawn(handler).await;
        let mut p = profile(DatabaseEngine::Qdrant, server.port);
        p.password = Some("secret".into());

        let err = call(&p, &["unauthorized"], None).await.unwrap_err().to_string();
        assert!(err.contains("401"), "{err}");
        assert!(!err.contains("secret"), "{err}");
        let err = execute(&p, "{\"collection\":\"places\"}", 10)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("bad filter"), "{err}");
        assert!(execute(&p, "{\"collection\":\"..\"}", 10).await.is_err());
    }

    #[tokio::test]
    async fn milvus_rest_auth_catalog_search_and_geo() {
        let handler = Arc::new(|c: &Captured| match (c.method.as_str(), c.path.as_str()) {
            ("POST", "/v2/vectordb/collections/list") => (
                "200 OK",
                json!({"code":0,"message":"success","data":["places","docs"]}).to_string(),
            ),
            ("POST", "/v2/vectordb/collections/describe") => (
                "200 OK",
                json!({"code":0,"data":{
                    "fields":[
                        {"fieldName":"id","dataType":"Int64","isPrimary":true},
                        {"fieldName":"embedding","dataType":"FloatVector(128)"},
                        {"fieldName":"title","type":"VarChar"}
                    ],
                    "indexes":[{"indexName":"idx_vec","fieldName":"embedding","indexType":"AUTOINDEX","metricType":"COSINE"}]
                }})
                .to_string(),
            ),
            ("POST", "/v2/vectordb/entities/search") => (
                "200 OK",
                json!({"code":0,"data":[{
                    "id":7,"distance":0.25,
                    "entity":{"title":"park","geometry":{"type":"Point","coordinates":[121.5,31.2]}}
                }]})
                .to_string(),
            ),
            ("POST", "/v2/vectordb/entities/query") => (
                "200 OK",
                json!({"code":0,"data":[{"id":1,"title":"x","wkt":"POINT(10 20)"}]}).to_string(),
            ),
            _ => ("404 Not Found", json!({"code":1600,"message":"not found"}).to_string()),
        });
        let server = mock::spawn(handler).await;
        let mut p = profile(DatabaseEngine::Milvus, server.port);
        p.database = Some("vectors".into());
        p.user = Some("db".into());
        p.password = Some("pw".into());

        let tables = list_tables(&p, 1).await.unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "places");
        assert_eq!(tables[0].schema, "Collections");
        assert_eq!(list_schemas(&p).await.unwrap(), vec!["Collections"]);
        assert_eq!(test_connection(&p).await.unwrap().version, "Milvus REST v2");

        let cols = list_columns(&p, "places").await.unwrap();
        assert!(cols.iter().any(|c| {
            c.name == "embedding" && c.data_type == "vector(128)" && c.default_value.as_deref() == Some("COSINE")
        }));
        assert!(cols.iter().any(|c| c.name == "id" && c.primary_key && c.data_type == "field:Int64"));
        assert!(cols.iter().any(|c| c.name == "idx_vec" && c.data_type == "index:AUTOINDEX"));
        assert!(cols.iter().any(|c| c.name == "title" && c.data_type == "field:VarChar"));

        let search_result = execute(
            &p,
            &json!({"collection":"places","data":[[0.1,0.2]],"limit":5}).to_string(),
            10,
        )
        .await
        .unwrap();
        assert_eq!(search_result.rows[0]["score"], 0.25);
        assert_eq!(search_result.rows[0]["geometry"], "POINT (121.5 31.2)");
        assert_eq!(search_result.rows[0]["title"], "park");

        let query = execute(&p, &json!({"collectionName":"places","limit":10}).to_string(), 10).await.unwrap();
        assert_eq!(query.rows[0]["geometry"], "POINT (10 20)");
        assert_eq!(preview(DatabaseEngine::Milvus, "places"), "{\"collectionName\":\"places\",\"limit\":100,\"outputFields\":[\"*\"]}");

        let vec_col = cols.iter().find(|c| c.name == "embedding").unwrap();
        let ranked = search(&p, "places", vec_col, &[0.1; 128], 3).await.unwrap();
        assert_eq!(ranked.rows.len(), 1);
        assert_eq!(ranked.rows[0]["score"], 0.25);

        let calls = server.calls.lock().unwrap();
        assert!(calls.iter().all(|c| c.authorization == "Bearer db:pw" && c.api_key.is_empty()));
        assert!(calls.iter().all(|c| c.body.contains("\"dbName\":\"vectors\"")));
        let search_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.path.ends_with("/entities/search"))
            .collect();
        assert_eq!(search_calls.len(), 2);
        let last = search_calls.last().unwrap();
        assert!(last.body.contains("\"annsField\":\"embedding\""), "{}", last.body);
        assert!(last.body.contains("\"limit\":3"), "{}", last.body);
    }

    #[tokio::test]
    async fn milvus_reports_business_and_http_errors() {
        let handler = Arc::new(|c: &Captured| {
            if c.path.contains("describe") {
                ("200 OK", json!({"code":1,"message":"unknown field"}).to_string())
            } else {
                ("403 Forbidden", json!({"code":0,"message":"denied"}).to_string())
            }
        });
        let server = mock::spawn(handler).await;
        let mut p = profile(DatabaseEngine::Milvus, server.port);
        p.user = Some("db".into());
        p.password = Some("pw".into());

        let err = list_columns(&p, "places").await.unwrap_err().to_string();
        assert!(err.contains("unknown field"), "{err}");
        assert!(!err.contains("pw"), "{err}");
        let err = list_tables(&p, 10).await.unwrap_err().to_string();
        assert!(err.contains("403"), "{err}");
        assert!(execute(&p, "{\"collection\":\"places\",\"limit\":0}", 10).await.is_err());
        assert!(list_columns(&p, "..").await.is_err());

        let vec_col = field("embedding", "vector(3)".into());
        assert!(search(&p, "places", &vec_col, &[1.0, 2.0], 3).await.is_err());
    }
}
