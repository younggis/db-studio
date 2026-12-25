//! MongoDB async adapter powered by the official pure-Rust `mongodb` driver.

use std::time::Instant;

use futures_util::TryStreamExt;
use mongodb::bson::{doc, Bson, Document};
use mongodb::Client;
use serde_json::{Map, Value};
use storage_core::ConnectionProfile;

use crate::{ColumnInfo, DbError, QueryResult, Result, TableInfo};

async fn connect_mongo(profile: &ConnectionProfile) -> Result<Client> {
    if let Some(uri) = profile.uri.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Client::with_uri_str(uri)
            .await
            .map_err(|e| DbError::Connection(format!("MongoDB URI error: {e}")));
    }
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(27017);
    let user = profile.user.as_deref().unwrap_or("");
    let pass = profile.password.as_deref().unwrap_or("");
    let uri = if !user.is_empty() {
        format!("mongodb://{user}:{pass}@{host}:{port}/?authSource=admin")
    } else {
        format!("mongodb://{host}:{port}/")
    };
    Client::with_uri_str(&uri)
        .await
        .map_err(|e| DbError::Connection(format!("MongoDB URI error: {e}")))
}

pub async fn mongo_version(profile: &ConnectionProfile) -> Result<String> {
    let client = connect_mongo(profile).await?;
    let db = client.database("admin");
    let info = db
        .run_command(doc! { "buildInfo": 1 })
        .await
        .map_err(|e| DbError::Connection(format!("MongoDB buildInfo failed: {e}")))?;
    let ver = info.get_str("version").unwrap_or("unknown");
    Ok(format!("MongoDB {ver}"))
}

pub async fn list_databases(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let client = connect_mongo(profile).await?;
    client
        .list_database_names()
        .await
        .map_err(|e| DbError::Query(e.to_string()))
}

pub async fn list_collections(
    profile: &ConnectionProfile,
    database: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let client = connect_mongo(profile).await?;
    let names = client
        .database(database)
        .list_collection_names()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(names
        .into_iter()
        .take(limit)
        .map(|name| TableInfo {
            schema: database.to_string(),
            name,
            table_type: "collection".into(),
            estimated_rows: None,
            geometry_columns: Vec::new(),
            distribution: None,
            time_series_kind: None,
            stable_name: None,
        })
        .collect())
}

pub async fn list_sample_fields(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
) -> Result<Vec<ColumnInfo>> {
    let client = connect_mongo(profile).await?;
    let coll = client.database(database).collection::<Document>(collection);
    let sample = coll
        .find_one(doc! {})
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let Some(doc) = sample else {
        return Ok(Vec::new());
    };
    Ok(doc
        .into_iter()
        .map(|(k, v)| ColumnInfo {
            name: k.clone(),
            data_type: format!("{:?}", v.element_type()),
            nullable: true,
            primary_key: k == "_id",
            default_value: None,
        })
        .collect())
}

pub async fn run_command(
    profile: &ConnectionProfile,
    cmd_json: &str,
    _max_rows: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let db_name = profile.database.as_deref().unwrap_or("admin");
    let parsed: Value = serde_json::from_str(cmd_json.trim())
        .map_err(|e| DbError::Query(format!("Expected JSON command for MongoDB: {e}")))?;
    let doc: Document = mongodb::bson::to_document(&parsed)
        .map_err(|e| DbError::Query(format!("Invalid BSON command: {e}")))?;
    let client = connect_mongo(profile).await?;
    let res = client
        .database(db_name)
        .run_command(doc)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let json: Value = mongodb::bson::from_bson(mongodb::bson::Bson::Document(res))
        .unwrap_or_else(|_| Value::Object(Map::new()));
    let obj = match json {
        Value::Object(m) => m,
        other => {
            let mut m = Map::new();
            m.insert("result".into(), other);
            m
        }
    };
    // MongoDB cursor-returning commands (find / aggregate / listCollections / listIndexes)
    // wrap documents under cursor.firstBatch or cursor.nextBatch. Surface the documents
    // as top-level result rows so table/tree/map views and document actions work directly.
    let batch: Option<Vec<Value>> = obj
        .get("cursor")
        .and_then(|c| c.get("firstBatch").or_else(|| c.get("nextBatch")))
        .and_then(|b| b.as_array())
        .cloned();
    if let Some(docs) = batch {
        let mut columns: Vec<String> = Vec::new();
        let mut rows: Vec<Map<String, Value>> = Vec::new();
        for doc in docs {
            let m = match doc {
                Value::Object(map) => map,
                other => {
                    let mut wrap = Map::new();
                    wrap.insert("value".into(), other);
                    wrap
                }
            };
            for k in m.keys() {
                if !columns.iter().any(|c| c == k) {
                    columns.push(k.clone());
                }
            }
            rows.push(m);
        }
        let count = rows.len();
        return Ok(QueryResult {
            vector_columns: Vec::new(),
            columns,
            row_count: count,
            rows,
            duration_ms: started.elapsed().as_millis() as u64,
            command: "COMMAND".into(),
            preview: None,
            graph: None,
        });
    }
    let columns: Vec<String> = obj.keys().cloned().collect();
    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        row_count: 1,
        rows: vec![obj],
        duration_ms: started.elapsed().as_millis() as u64,
        command: "COMMAND".into(),
        preview: None,
        graph: None,
    })
}

pub async fn replace_document(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    filter_json: &str,
    replacement_json: &str,
) -> Result<u64> {
    let filter_val: Value = serde_json::from_str(filter_json.trim())
        .map_err(|e| DbError::Query(format!("Expected JSON filter: {e}")))?;
    let filter_doc: Document = mongodb::bson::to_document(&filter_val)
        .map_err(|e| DbError::Query(format!("Invalid filter JSON: {e}")))?;
    let replacement_val: Value = serde_json::from_str(replacement_json.trim())
        .map_err(|e| DbError::Query(format!("Expected JSON document: {e}")))?;
    let replacement_doc: Document = mongodb::bson::to_document(&replacement_val)
        .map_err(|e| DbError::Query(format!("Invalid document JSON: {e}")))?;
    if !replacement_doc.contains_key("_id") {
        return Err(DbError::Query("替换文档缺少 _id 字段".into()));
    }
    let client = connect_mongo(profile).await?;
    let coll = client.database(database).collection::<Document>(collection);
    let res = coll
        .replace_one(filter_doc, replacement_doc)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res.matched_count.max(res.modified_count))
}

pub async fn delete_document(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    filter_json: &str,
) -> Result<u64> {
    let filter_val: Value = serde_json::from_str(filter_json.trim())
        .map_err(|e| DbError::Query(format!("Expected JSON filter: {e}")))?;
    let filter_doc: Document = mongodb::bson::to_document(&filter_val)
        .map_err(|e| DbError::Query(format!("Invalid filter JSON: {e}")))?;
    let client = connect_mongo(profile).await?;
    let coll = client.database(database).collection::<Document>(collection);
    let res = coll
        .delete_one(filter_doc)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res.deleted_count)
}

fn parse_json_object(input: &str, what: &str) -> Result<Map<String, Value>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(trimmed).map_err(|e| DbError::Query(format!("{what} 不是合法 JSON：{e}")))? {
        Value::Object(m) => Ok(m),
        _ => Err(DbError::Query(format!("{what} 必须是 JSON 对象"))),
    }
}

/// Runs a collection find using the workspace Filter/Projection/Sort/Skip/Limit fields.
pub async fn find_documents(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    filter_json: &str,
    projection_json: &str,
    sort_json: &str,
    skip: usize,
    limit: usize,
) -> Result<QueryResult> {
    if collection.trim().is_empty() {
        return Err(DbError::Query("请先选择或输入 MongoDB 集合名".into()));
    }
    let filter = parse_json_object(filter_json, "Filter")?;
    let projection = parse_json_object(projection_json, "Projection")?;
    let sort = parse_json_object(sort_json, "Sort")?;
    let mut cmd = Map::new();
    cmd.insert("find".into(), Value::String(collection.to_string()));
    cmd.insert("filter".into(), Value::Object(filter));
    if !projection.is_empty() {
        cmd.insert("projection".into(), Value::Object(projection));
    }
    if !sort.is_empty() {
        cmd.insert("sort".into(), Value::Object(sort));
    }
    if skip > 0 {
        cmd.insert("skip".into(), Value::from(skip as i64));
    }
    let limit = if limit == 0 { 100 } else { limit };
    cmd.insert("limit".into(), Value::from(limit as i64));
    cmd.insert("batchSize".into(), Value::from(limit as i64));
    let mut p = profile.clone();
    p.database = Some(database.to_string());
    run_command(&p, &Value::Object(cmd).to_string(), limit).await
}

/// Runs an aggregation pipeline array from the workspace Pipeline editor.
pub async fn aggregate_documents(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    pipeline_json: &str,
) -> Result<QueryResult> {
    if collection.trim().is_empty() {
        return Err(DbError::Query("请先选择或输入 MongoDB 集合名".into()));
    }
    let trimmed = pipeline_json.trim();
    let pipeline: Value = if trimmed.is_empty() {
        Value::Array(Vec::new())
    } else {
        serde_json::from_str(trimmed).map_err(|e| DbError::Query(format!("Pipeline 不是合法 JSON：{e}")))?
    };
    if !pipeline.is_array() {
        return Err(DbError::Query("Pipeline 必须是 JSON 数组，例如 [{\"$match\":{}}]".into()));
    }
    let mut cmd = Map::new();
    cmd.insert("aggregate".into(), Value::String(collection.to_string()));
    cmd.insert("pipeline".into(), pipeline);
    cmd.insert("cursor".into(), Value::Object(Map::new()));
    let mut p = profile.clone();
    p.database = Some(database.to_string());
    run_command(&p, &Value::Object(cmd).to_string(), 1000).await
}

// ---- G06/G08/G10: GeoJSON conversion, JSON/GeoJSON import/export, indexes ----

fn valid_mongo_field_segment(part: &str) -> bool {
    let mut chars = part.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => chars.all(|c| c.is_ascii_alphanumeric() || c == '_'),
        _ => false,
    }
}

/// MongoDB field path validation identical to the legacy desktop app:
/// letters/digits/underscore segments separated by dots, max 255 chars.
pub fn validate_mongo_field_path(field: &str) -> Result<()> {
    let f = field.trim();
    if f.is_empty() || f.len() > 255 || f.split('.').any(|part| !valid_mongo_field_segment(part)) {
        return Err(DbError::Query(
            "MongoDB field path must contain only letters, digits, underscores, and dot-separated names.".into(),
        ));
    }
    Ok(())
}

pub fn is_geo_json_geometry(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    let Some(ty) = obj.get("type").and_then(|v| v.as_str()) else {
        return false;
    };
    if ty == "GeometryCollection" {
        return obj
            .get("geometries")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| arr.iter().all(is_geo_json_geometry));
    }
    matches!(
        ty,
        "Point" | "MultiPoint" | "LineString" | "MultiLineString" | "Polygon" | "MultiPolygon"
    ) && obj.get("coordinates").is_some_and(|v| v.is_array())
}

pub fn read_mongo_field<'a>(doc: &'a Map<String, Value>, field: &str) -> Option<&'a Value> {
    let mut parts = field.split('.');
    let first = parts.next()?;
    let mut current = doc.get(first)?;
    for part in parts {
        current = current.as_object()?.get(part)?;
    }
    Some(current)
}

fn set_field_path_inner(map: &mut Map<String, Value>, parts: &[&str], value: Value) -> Result<()> {
    if parts.is_empty() {
        return Ok(());
    }
    if parts.len() == 1 {
        map.insert(parts[0].to_string(), value);
        return Ok(());
    }
    let key = parts[0].to_string();
    let entry = map.entry(key).or_insert_with(|| Value::Object(Map::new()));
    let Some(child) = entry.as_object_mut() else {
        return Err(DbError::Query(format!(
            "GeoJSON field path conflicts with a non-object property: {}",
            parts[0]
        )));
    };
    set_field_path_inner(child, &parts[1..], value)
}

fn set_mongo_field_path(doc: &mut Map<String, Value>, field: &str, value: Value) -> Result<()> {
    let parts: Vec<&str> = field.split('.').collect();
    set_field_path_inner(doc, &parts, value)
}

fn delete_field_path_inner(map: &mut Map<String, Value>, parts: &[&str]) {
    if parts.is_empty() {
        return;
    }
    if parts.len() == 1 {
        map.remove(parts[0]);
        return;
    }
    let key = parts[0].to_string();
    if let Some(Value::Object(child)) = map.get_mut(&key) {
        delete_field_path_inner(child, &parts[1..]);
        if child.is_empty() {
            map.remove(&key);
        }
    }
}

fn delete_mongo_field_path(doc: &mut Map<String, Value>, field: &str) {
    let parts: Vec<&str> = field.split('.').collect();
    delete_field_path_inner(doc, &parts);
}

fn geo_json_id(value: &Value) -> Value {
    match value {
        Value::String(_) | Value::Number(_) => value.clone(),
        Value::Object(map) => {
            if let Some(hex) = map.get("$oid").and_then(|v| v.as_str()) {
                return Value::String(hex.to_string());
            }
            Value::String(value.to_string())
        }
        other => Value::String(other.to_string()),
    }
}

/// Converts a GeoJSON Geometry / Feature / FeatureCollection into MongoDB documents.
/// Mirrors legacy `geoJsonToMongoDocuments`.
pub fn geo_json_to_mongo_documents(value: &Value, geometry_field: &str) -> Result<Vec<Value>> {
    validate_mongo_field_path(geometry_field)?;
    let features: Vec<&Value> = match value {
        Value::Object(obj) if obj.get("type").and_then(|v| v.as_str()) == Some("FeatureCollection") => {
            let Some(arr) = obj.get("features").and_then(|v| v.as_array()) else {
                return Err(DbError::Query(
                    "GeoJSON FeatureCollection must contain a features array.".into(),
                ));
            };
            arr.iter().collect()
        }
        other => vec![other],
    };
    let mut documents = Vec::with_capacity(features.len());
    for feature in features {
        let is_feature = feature.get("type").and_then(|v| v.as_str()) == Some("Feature");
        if is_feature {
            let geometry = feature.get("geometry").cloned().unwrap_or(Value::Null);
            if !geometry.is_null() && !is_geo_json_geometry(&geometry) {
                return Err(DbError::Query("GeoJSON Feature geometry is invalid.".into()));
            }
            let mut document: Map<String, Value> = match feature.get("properties") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(props)) => props.clone(),
                Some(_) => {
                    return Err(DbError::Query(
                        "GeoJSON Feature properties must be an object or null.".into(),
                    ));
                }
            };
            set_mongo_field_path(&mut document, geometry_field, geometry)?;
            if let Some(id) = feature.get("id") {
                document.insert("_id".into(), id.clone());
            }
            documents.push(Value::Object(document));
        } else if is_geo_json_geometry(feature) {
            let mut document = Map::new();
            set_mongo_field_path(&mut document, geometry_field, feature.clone())?;
            documents.push(Value::Object(document));
        } else {
            return Err(DbError::Query(
                "GeoJSON import must be a Geometry, Feature, or FeatureCollection.".into(),
            ));
        }
    }
    Ok(documents)
}

/// Converts MongoDB documents into a GeoJSON FeatureCollection.
/// Mirrors legacy `mongoDocumentsToGeoJson`.
pub fn mongo_documents_to_geo_json(documents: &[Value], geometry_field: &str) -> Result<Value> {
    validate_mongo_field_path(geometry_field)?;
    let mut features = Vec::with_capacity(documents.len());
    for raw in documents {
        let Some(doc) = raw.as_object() else {
            return Err(DbError::Query(
                "MongoDB JSON data must contain document objects.".into(),
            ));
        };
        let geometry = read_mongo_field(doc, geometry_field)
            .cloned()
            .unwrap_or(Value::Null);
        if !geometry.is_null() && !is_geo_json_geometry(&geometry) {
            return Err(DbError::Query(format!(
                "MongoDB field '{geometry_field}' is not a GeoJSON Geometry."
            )));
        }
        let mut properties = doc.clone();
        let id = properties.remove("_id");
        delete_mongo_field_path(&mut properties, geometry_field);
        let mut feature = Map::new();
        feature.insert("type".into(), Value::String("Feature".into()));
        feature.insert("geometry".into(), geometry);
        feature.insert("properties".into(), Value::Object(properties));
        if let Some(id_value) = id {
            feature.insert("id".into(), geo_json_id(&id_value));
        }
        features.push(Value::Object(feature));
    }
    Ok(serde_json::json!({
        "type": "FeatureCollection",
        "features": features,
    }))
}

/// Extracts renderable GeoJSON geometries and non-spatial properties from rows
/// for the Mongo spatial map view.
pub fn documents_to_geo_features(
    documents: &[Map<String, Value>],
    geometry_field: &str,
) -> Vec<(Value, Map<String, Value>)> {
    let field = geometry_field.trim();
    if validate_mongo_field_path(field).is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for doc in documents {
        let Some(geometry) = read_mongo_field(doc, field) else {
            continue;
        };
        if !is_geo_json_geometry(geometry) {
            continue;
        }
        let mut properties = doc.clone();
        properties.remove("_id");
        delete_mongo_field_path(&mut properties, field);
        out.push((geometry.clone(), properties));
    }
    out
}

fn parse_json_value(content: &str) -> Result<Value> {
    let text = content.trim_start_matches('\u{feff}').trim();
    serde_json::from_str(text).map_err(|e| DbError::Query(format!("Invalid MongoDB JSON: {e}")))
}

/// Parses a MongoDB JSON document or array of documents (UTF-8 BOM tolerated).
pub fn parse_mongo_json_documents(content: &str) -> Result<Vec<Value>> {
    let value = parse_json_value(content)?;
    let documents = match value {
        Value::Array(items) => items,
        Value::Object(_) => vec![value],
        _ => {
            return Err(DbError::Query(
                "MongoDB JSON data must contain document objects.".into(),
            ));
        }
    };
    if documents.iter().any(|v| !v.is_object()) {
        return Err(DbError::Query(
            "MongoDB JSON data must contain document objects.".into(),
        ));
    }
    Ok(documents)
}

fn json_number_to_bson(number: &serde_json::Number) -> Bson {
    if let Some(i) = number.as_i64() {
        if i >= i32::MIN as i64 && i <= i32::MAX as i64 {
            Bson::Int32(i as i32)
        } else {
            Bson::Int64(i)
        }
    } else if let Some(u) = number.as_u64() {
        if u <= i64::MAX as u64 {
            Bson::Int64(u as i64)
        } else {
            Bson::Double(number.as_f64().unwrap_or(0.0))
        }
    } else {
        Bson::Double(number.as_f64().unwrap_or(0.0))
    }
}

fn json_to_bson(value: &Value) -> Bson {
    match value {
        Value::Null => Bson::Null,
        Value::Bool(b) => Bson::Boolean(*b),
        Value::Number(n) => json_number_to_bson(n),
        Value::String(s) => Bson::String(s.clone()),
        Value::Array(items) => Bson::Array(items.iter().map(json_to_bson).collect()),
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(hex) = map.get("$oid").and_then(|v| v.as_str()) {
                    if let Ok(oid) = mongodb::bson::oid::ObjectId::parse_str(hex) {
                        return Bson::ObjectId(oid);
                    }
                }
            }
            Bson::Document(json_map_to_document(map))
        }
    }
}

fn json_map_to_document(map: &Map<String, Value>) -> Document {
    let mut doc = Document::new();
    for (key, value) in map {
        doc.insert(key.clone(), json_to_bson(value));
    }
    doc
}

fn json_object_to_document(value: &Value, what: &str) -> Result<Document> {
    let Some(map) = value.as_object() else {
        return Err(DbError::Query(format!("{what} must be a JSON object")));
    };
    Ok(json_map_to_document(map))
}

async fn insert_mongo_documents(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    documents: Vec<Value>,
) -> Result<u64> {
    if collection.trim().is_empty() {
        return Err(DbError::Query("请先选择或输入 MongoDB 集合名".into()));
    }
    if documents.is_empty() {
        return Ok(0);
    }
    let client = connect_mongo(profile).await?;
    let coll = client.database(database).collection::<Document>(collection);
    let mut inserted = 0u64;
    for chunk in documents.chunks(1_000) {
        let batch: Vec<Document> = chunk
            .iter()
            .map(|value| {
                value
                    .as_object()
                    .map(json_map_to_document)
                    .ok_or_else(|| DbError::Query("MongoDB import data must contain document objects.".into()))
            })
            .collect::<Result<Vec<_>>>()?;
        let count = batch.len() as u64;
        coll.insert_many(batch)
            .await
            .map_err(|e| DbError::Query(format!("MongoDB insert failed: {e}")))?;
        inserted += count;
    }
    Ok(inserted)
}

/// Imports a JSON document or array of documents into a MongoDB collection.
pub async fn import_mongo_json_documents(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    content: &str,
) -> Result<u64> {
    let documents = parse_mongo_json_documents(content)?;
    insert_mongo_documents(profile, database, collection, documents).await
}

/// Imports a GeoJSON Geometry / Feature / FeatureCollection as MongoDB documents.
pub async fn import_mongo_geojson(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    content: &str,
    geometry_field: &str,
) -> Result<u64> {
    let value = parse_json_value(content)?;
    let documents = geo_json_to_mongo_documents(&value, geometry_field)?;
    insert_mongo_documents(profile, database, collection, documents).await
}

/// Exports all documents matching `filter_json` (or all documents when blank).
pub async fn export_mongo_documents(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    filter_json: &str,
) -> Result<Vec<Value>> {
    if collection.trim().is_empty() {
        return Err(DbError::Query("请先选择或输入 MongoDB 集合名".into()));
    }
    let filter_value: Value = if filter_json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        parse_json_value(filter_json)?
    };
    let filter_doc = json_object_to_document(&filter_value, "MongoDB Filter")?;
    let client = connect_mongo(profile).await?;
    let coll = client.database(database).collection::<Document>(collection);
    let mut cursor = coll
        .find(filter_doc)
        .await
        .map_err(|e| DbError::Query(format!("MongoDB find failed: {e}")))?;
    let mut documents = Vec::new();
    while let Some(doc) = cursor
        .try_next()
        .await
        .map_err(|e| DbError::Query(format!("MongoDB cursor error: {e}")))?
    {
        let value: Value = mongodb::bson::from_bson(Bson::Document(doc))
            .map_err(|e| DbError::Query(format!("Failed to serialize MongoDB document: {e}")))?;
        documents.push(value);
    }
    Ok(documents)
}

/// Exports a MongoDB collection (with optional filter) as a GeoJSON FeatureCollection.
pub async fn export_mongo_geojson(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    geometry_field: &str,
    filter_json: &str,
) -> Result<Value> {
    let documents = export_mongo_documents(profile, database, collection, filter_json).await?;
    mongo_documents_to_geo_json(&documents, geometry_field)
}

/// Lists indexes for a collection with legacy-compatible metadata fields
/// (`name`, `key`, `unique`, `sparse`, `twoDSphere`).
pub async fn list_mongo_indexes(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
) -> Result<Vec<Value>> {
    if collection.trim().is_empty() {
        return Err(DbError::Query("请先选择或输入 MongoDB 集合名".into()));
    }
    let client = connect_mongo(profile).await?;
    let response = client
        .database(database)
        .run_command(doc! { "listIndexes": collection })
        .await;
    let response = match response {
        Ok(doc) => doc,
        Err(err) => {
            let text = err.to_string();
            if text.contains("NamespaceNotFound") || text.contains("ns does not exist") || text.contains("ns not found") {
                return Ok(Vec::new());
            }
            return Err(DbError::Query(format!("MongoDB listIndexes failed: {text}")));
        }
    };
    let value: Value = mongodb::bson::from_bson(Bson::Document(response))
        .map_err(|e| DbError::Query(format!("Failed to serialize listIndexes response: {e}")))?;
    let batch = value
        .get("cursor")
        .and_then(|c| c.get("firstBatch").or_else(|| c.get("nextBatch")))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(batch
        .into_iter()
        .map(|index| {
            let key = index.get("key").cloned().unwrap_or_else(|| Value::Object(Map::new()));
            let two_dsphere = key
                .as_object()
                .is_some_and(|map| map.values().any(|v| v.as_str() == Some("2dsphere")));
            let mut metadata = Map::new();
            metadata.insert("name".into(), index.get("name").cloned().unwrap_or_else(|| Value::String(String::new())));
            metadata.insert("key".into(), key);
            metadata.insert("unique".into(), Value::Bool(index.get("unique").and_then(|v| v.as_bool()).unwrap_or(false)));
            metadata.insert("sparse".into(), Value::Bool(index.get("sparse").and_then(|v| v.as_bool()).unwrap_or(false)));
            metadata.insert("twoDSphere".into(), Value::Bool(two_dsphere));
            if let Some(exp) = index.get("expireAfterSeconds") {
                metadata.insert("expireAfterSeconds".into(), exp.clone());
            }
            if let Some(hidden) = index.get("hidden") {
                metadata.insert("hidden".into(), hidden.clone());
            }
            if let Some(pfe) = index.get("partialFilterExpression") {
                metadata.insert("partialFilterExpression".into(), pfe.clone());
            }
            Value::Object(metadata)
        })
        .collect())
}

/// Creates a `2dsphere` index on `field` and returns the index name.
pub async fn create_mongo_2dsphere_index(
    profile: &ConnectionProfile,
    database: &str,
    collection: &str,
    field: &str,
) -> Result<String> {
    if collection.trim().is_empty() {
        return Err(DbError::Query("请先选择或输入 MongoDB 集合名".into()));
    }
    validate_mongo_field_path(field)?;
    let field = field.trim();
    let index_name = format!("{}_2dsphere", field.replace('.', "_"));
    let mut key = Document::new();
    key.insert(field, "2dsphere");
    let index_doc = doc! {
        "key": key,
        "name": index_name.clone(),
    };
    let client = connect_mongo(profile).await?;
    client
        .database(database)
        .run_command(doc! {
            "createIndexes": collection,
            "indexes": [index_doc],
        })
        .await
        .map_err(|e| DbError::Query(format!("MongoDB createIndexes failed: {e}")))?;
    Ok(index_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn geo_json_conversion_supports_features_nested_fields_and_ids() {
        let fc = json!({
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "id": "city-1",
                    "properties": { "name": "成都", "rank": 1 },
                    "geometry": { "type": "Point", "coordinates": [104.06, 30.67] }
                },
                {
                    "type": "Feature",
                    "properties": null,
                    "geometry": { "type": "LineString", "coordinates": [[0, 0], [1, 1]] }
                },
                {
                    "type": "Feature",
                    "properties": { "name": "空几何" },
                    "geometry": null
                }
            ]
        });
        let docs = geo_json_to_mongo_documents(&fc, "geometry").expect("convert FC");
        assert_eq!(docs.len(), 3);
        assert_eq!(docs[0]["_id"], "city-1");
        assert_eq!(docs[0]["name"], "成都");
        assert_eq!(docs[0]["geometry"]["type"], "Point");
        assert_eq!(docs[1]["geometry"]["type"], "LineString");
        assert!(docs[2]["geometry"].is_null());

        let nested = geo_json_to_mongo_documents(
            &json!({
                "type": "Feature",
                "properties": { "name": "nested" },
                "geometry": { "type": "Point", "coordinates": [1, 2] }
            }),
            "location.geom",
        )
        .expect("nested geometry field");
        assert_eq!(nested[0]["location"]["geom"]["type"], "Point");
        assert!(nested[0].get("location.geom").is_none());

        let geom_only = geo_json_to_mongo_documents(
            &json!({ "type": "Polygon", "coordinates": [[[0,0],[0,1],[1,1],[0,0]]] }),
            "geometry",
        )
        .expect("geometry only");
        assert_eq!(geom_only.len(), 1);
        assert_eq!(geom_only[0]["geometry"]["type"], "Polygon");
    }

    #[test]
    fn geo_json_conversion_rejects_invalid_geometry_field_path_and_conflicts() {
        let invalid_geom = json!({ "type": "Point" });
        assert!(geo_json_to_mongo_documents(&invalid_geom, "geometry").is_err());
        let not_feature = json!({ "hello": "world" });
        assert!(geo_json_to_mongo_documents(&not_feature, "geometry").is_err());
        for bad_path in ["", "123abc", "a..b", "a.b-c", "a b"] {
            assert!(validate_mongo_field_path(bad_path).is_err(), "path={bad_path:?}");
        }
        assert!(validate_mongo_field_path("location.geometry").is_ok());
        let conflict = json!({
            "type": "Feature",
            "properties": { "location": "plain-string" },
            "geometry": { "type": "Point", "coordinates": [0, 0] }
        });
        assert!(geo_json_to_mongo_documents(&conflict, "location.geom").is_err());
        let bad_props = json!({
            "type": "Feature",
            "properties": [1, 2],
            "geometry": { "type": "Point", "coordinates": [0, 0] }
        });
        assert!(geo_json_to_mongo_documents(&bad_props, "geometry").is_err());
    }

    #[test]
    fn mongo_documents_to_geo_json_roundtrips_and_prunes_nested_path() {
        let docs = vec![
            json!({
                "_id": { "$oid": "507f1f77bcf86cd799439011" },
                "name": "成都",
                "location": { "geom": { "type": "Point", "coordinates": [104.06, 30.67] }, "other": 1 }
            }),
            json!({ "_id": 7, "name": "无几何" }),
        ];
        let fc = mongo_documents_to_geo_json(&docs, "location.geom").expect("export geojson");
        assert_eq!(fc["type"], "FeatureCollection");
        let features = fc["features"].as_array().unwrap();
        assert_eq!(features.len(), 2);
        assert_eq!(features[0]["id"], "507f1f77bcf86cd799439011");
        assert_eq!(features[0]["geometry"]["type"], "Point");
        assert_eq!(features[0]["properties"]["name"], "成都");
        assert_eq!(features[0]["properties"]["location"]["other"], 1);
        assert!(features[0]["properties"].get("location").unwrap().get("geom").is_none());
        assert!(features[0]["properties"].get("_id").is_none());
        assert!(features[1]["geometry"].is_null());
        assert_eq!(features[1]["id"], 7);

        // A geometry field that is the only child removes the parent object entirely.
        let docs2 = vec![json!({
            "name": "x",
            "location": { "geom": { "type": "Point", "coordinates": [1, 2] } }
        })];
        let fc2 = mongo_documents_to_geo_json(&docs2, "location.geom").unwrap();
        assert!(fc2["features"][0]["properties"].get("location").is_none());

        let invalid = vec![json!({ "_id": 1, "geometry": "not-a-geometry" })];
        assert!(mongo_documents_to_geo_json(&invalid, "geometry").is_err());
    }

    #[test]
    fn documents_to_geo_features_filters_valid_geometries() {
        let docs = vec![
            Map::from_iter([
                ("_id".to_string(), json!("a")),
                ("name".to_string(), json!("one")),
                ("geometry".to_string(), json!({ "type": "Point", "coordinates": [1.0, 2.0] })),
            ]),
            Map::from_iter([
                ("_id".to_string(), json!("b")),
                ("geometry".to_string(), json!({ "type": "Point" })),
            ]),
            Map::from_iter([("_id".to_string(), json!("c"))]),
        ];
        let features = documents_to_geo_features(&docs, "geometry");
        assert_eq!(features.len(), 1);
        assert_eq!(features[0].0["type"], "Point");
        assert_eq!(features[0].1["name"], "one");
        assert!(!features[0].1.contains_key("_id"));
        assert!(documents_to_geo_features(&docs, "bad field").is_empty());
    }

    #[test]
    fn parse_mongo_json_documents_accepts_object_array_and_bom() {
        let one = parse_mongo_json_documents("\u{feff}{\"a\":1}").unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0]["a"], 1);
        let many = parse_mongo_json_documents("[{\"a\":1},{\"b\":2}]").unwrap();
        assert_eq!(many.len(), 2);
        assert!(parse_mongo_json_documents("123").is_err());
        assert!(parse_mongo_json_documents("[1,2]").is_err());
        assert!(parse_mongo_json_documents("{bad json}").is_err());
    }

    #[test]
    fn json_to_bson_handles_object_id_and_numbers() {
        let bson = json_to_bson(&json!({
            "_id": { "$oid": "507f1f77bcf86cd799439011" },
            "i": 42,
            "big": 3_000_000_000i64,
            "f": 1.5,
            "nested": { "arr": [true, null, "x"] }
        }));
        let Bson::Document(doc) = bson else {
            panic!("expected document bson");
        };
        assert!(matches!(doc.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(doc.get("i"), Some(Bson::Int32(42))));
        assert!(matches!(doc.get("big"), Some(Bson::Int64(3_000_000_000))));
        assert!(matches!(doc.get("f"), Some(Bson::Double(v)) if (*v - 1.5).abs() < 1e-9));
        let Some(Bson::Document(nested)) = doc.get("nested") else { panic!("nested doc") };
        let Some(Bson::Array(arr)) = nested.get("arr") else { panic!("nested arr") };
        assert_eq!(arr.len(), 3);
        assert!(matches!(arr[0], Bson::Boolean(true)));
        assert!(matches!(arr[1], Bson::Null));
        assert!(matches!(&arr[2], Bson::String(s) if s == "x"));
    }

    #[test]
    fn geo_json_geometry_validation_handles_collections_and_malformed_values() {
        assert!(is_geo_json_geometry(&json!({"type":"Point","coordinates":[0,0]})));
        assert!(is_geo_json_geometry(&json!({"type":"GeometryCollection","geometries":[
            {"type":"Point","coordinates":[0,0]},
            {"type":"LineString","coordinates":[[0,0],[1,1]]}
        ]})));
        assert!(!is_geo_json_geometry(&json!({"type":"GeometryCollection","geometries":[{"type":"Point"}]})));
        assert!(!is_geo_json_geometry(&json!({"type":"Feature","geometry":null})));
        assert!(!is_geo_json_geometry(&json!("Point")));
    }
}

