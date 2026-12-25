//! Collection backends share the object tree, ranked result grid and map projection.
use crate::{rest, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo};
use serde_json::{json, Map, Value};
use std::time::Instant;
use storage_core::{ConnectionProfile, DatabaseEngine};

fn error(s: &str) -> DbError {
    DbError::Query(s.to_owned())
}
pub fn supports(e: DatabaseEngine) -> bool {
    matches!(e, DatabaseEngine::Qdrant)
}

async fn call(p: &ConnectionProfile, path: &[&str], body: Option<Value>) -> Result<Value> {
    let key = p.password.as_deref().unwrap_or("");
    let mut request = rest::request(p, path, body.as_ref())?;
    if !key.is_empty() {
        request = request.header("api-key", key)
    }
    let mut response = rest::send(request).await?;
    if response["status"] != "ok" {
        return Err(error(
            response
                .pointer("/status/error")
                .and_then(Value::as_str)
                .unwrap_or("Qdrant request failed"),
        ));
    }
    Ok(response["result"].take())
}

pub async fn list_tables(p: &ConnectionProfile, limit: usize) -> Result<Vec<TableInfo>> {
    let result = call(p, &["collections"], None).await?;
    let entries = result["collections"]
        .as_array()
        .ok_or_else(|| error("Missing collections"))?;
    entries
        .iter()
        .take(limit)
        .map(|item| {
            let name = item["name"]
                .as_str()
                .ok_or_else(|| error("Missing collection name"))?;
            Ok(TableInfo {
                schema: "Collections".into(),
                name: name.into(),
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
    c.default_value = Some(metric.into());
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

pub async fn list_columns(p: &ConnectionProfile, collection: &str) -> Result<Vec<ColumnInfo>> {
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
    json!({"collection":name,"limit":100,"with_payload":true,"with_vector":true}).to_string()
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
    if let Some(s) = value.as_str() {
        let s = s.trim();
        if !s
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("POINT"))
        {
            return None;
        }
        let mut values = s[5..]
            .trim()
            .strip_prefix('(')?
            .strip_suffix(')')?
            .split_whitespace();
        return point(values.next()?.parse().ok()?, values.next()?.parse().ok()?);
    }
    if let Some(pair) = value.as_array() {
        if pair.len() == 2 {
            return point(coordinate(&pair[0])?, coordinate(&pair[1])?);
        }
        return None;
    }
    if let (Some(y), Some(x)) = (
        coordinate(&value["lat"]).or_else(|| coordinate(&value["latitude"])),
        coordinate(&value["lon"])
            .or_else(|| coordinate(&value["lng"]))
            .or_else(|| coordinate(&value["longitude"])),
    ) {
        if let Some(p) = point(x, y) {
            return Some(p);
        }
    }
    for key in [
        "location",
        "geo",
        "coordinates",
        "wkt",
        "geometry",
        "payload",
        "entity",
    ] {
        if let Some(candidate) = value.get(key).and_then(geo) {
            return Some(candidate);
        }
    }
    value
        .as_object()?
        .values()
        .filter(|v| v.is_string())
        .find_map(geo)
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
            row.entry("geometry").or_insert(g);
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
            total_bytes: bytes,
        }),
        graph: None,
    })
}

pub async fn execute(p: &ConnectionProfile, source: &str, max: usize) -> Result<QueryResult> {
    let start = Instant::now();
    let mut body: Map<String, Value> =
        serde_json::from_str(source).map_err(|e| error(&format!("需要 JSON 查询对象: {e}")))?;
    let collection = body
        .remove("collection")
        .ok_or_else(|| error("Missing collection"))?;
    let name = collection
        .as_str()
        .ok_or_else(|| error("Invalid collection"))?;
    body.entry("limit").or_insert(json!(100));
    body.entry("with_payload").or_insert(json!(true));
    let result = call(
        p,
        &["collections", name, "points", "query"],
        Some(Value::Object(body)),
    )
    .await?;
    let points = result["points"]
        .as_array()
        .ok_or_else(|| error("Missing points"))?;
    grid(points, max, !result["next_page_offset"].is_null(), start)
}

pub async fn search(
    profile: &ConnectionProfile,
    table: &str,
    column: &ColumnInfo,
    values: &[f32],
    k: usize,
) -> Result<QueryResult> {
    let metric = if column
        .default_value
        .as_deref()
        .unwrap_or("")
        .eq_ignore_ascii_case("cosine")
    {
        crate::vector::Distance::Cosine
    } else {
        crate::vector::Distance::L2
    };
    crate::vector::validate(
        values,
        crate::vector::dimension(&column.data_type).flatten(),
        metric,
        k,
    )?;
    let mut body =
        json!({"collection":table,"query":values,"limit":k,"with_payload":true,"with_vector":true});
    if column.name != "(default)" {
        body["using"] = json!(column.name)
    }
    let tunnel = crate::ssh_tunnel::open_if_configured(profile).await?;
    execute(&tunnel.effective_profile, &body.to_string(), k).await
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
