//! MongoDB async adapter powered by the official pure-Rust `mongodb` driver.

use std::time::Instant;

use mongodb::bson::{doc, Document};
use mongodb::Client;
use serde_json::{Map, Value};
use storage_core::ConnectionProfile;

use crate::{ColumnInfo, DbError, QueryResult, Result, TableInfo};

async fn connect_mongo(profile: &ConnectionProfile) -> Result<Client> {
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
    let columns: Vec<String> = obj.keys().cloned().collect();
    Ok(QueryResult {
        columns,
        row_count: 1,
        rows: vec![obj],
        duration_ms: started.elapsed().as_millis() as u64,
        command: "COMMAND".into(),
        preview: None,
    })
}
