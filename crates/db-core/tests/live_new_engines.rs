//! Live integration tests against Docker containers defined in `docker/compose.yaml`.
//!
//! Run with:
//!   cargo test --manifest-path crates/Cargo.toml -p db-core --test live_new_engines -- --ignored --nocapture
//!
//! Requires the corresponding `docker compose --profile ... up -d` services to be healthy.
//! Connection settings are read from `docker/.env` or process environment.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use serde_json::json;
use storage_core::{ConnectionProfile, DatabaseEngine, TlsMode};
use uuid::Uuid;

fn load_docker_env() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docker/.env");
    if let Ok(content) = std::fs::read_to_string(path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') { continue; }
            if let Some((k, v)) = trimmed.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn env_val(map: &BTreeMap<String, String>, key: &str, default: &str) -> String {
    std::env::var(key).ok().or_else(|| map.get(key).cloned()).unwrap_or_else(|| default.to_string())
}

fn profile(
    name: &str, engine: DatabaseEngine, host: &str, port: u16,
    database: Option<&str>, user: Option<&str>, password: Option<&str>,
) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: name.into(),
        engine,
        host: Some(host.into()),
        port: Some(port),
        database: database.map(str::to_owned),
        user: user.map(str::to_owned),
        password: password.map(str::to_owned),
        path: None,
        uri: None,
        encrypt: None,
        trust_server_certificate: None,
        ssl: false,
        tls_mode: TlsMode::Disable,
        tls_ca_pem: None,
        tls_client_cert_pem: None,
        tls_client_key_pem: None,
        tls_client_key_passphrase: None,
        read_only: false,
        ssh: None,
        service_name: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
#[ignore = "requires local Docker db-studio-* containers"]
async fn live_neo4j_cypher_graph_and_spatial_edges() {
    let env = load_docker_env();
    let p = profile(
        "neo4j-live", DatabaseEngine::Neo4j, "127.0.0.1",
        env_val(&env, "NEO4J_PORT", "27687").parse().unwrap(),
        Some("neo4j"), Some("neo4j"), Some(&env_val(&env, "DBSTUDIO_NEO4J_PASSWORD", "")),
    );
    let test = db_core::test_connection(&p).await.expect("neo4j live test_connection");
    assert!(test.ok && test.version.contains("Neo4j"));

    db_core::execute_query_full(&p, "MATCH (n:StudioRustCity) WHERE n.name IN ['Shanghai', 'Beijing'] DETACH DELETE n")
        .await.expect("clean stale graph");
    db_core::execute_query_full(&p, "CREATE (a:StudioRustCity {name:'Shanghai', lat:31.2, lon:121.5})-[:STUDIO_RUST_ROUTE]->(b:StudioRustCity {name:'Beijing', lat:39.9, lon:116.4})")
        .await.expect("seed graph");
    let tables = db_core::list_tables(&p, "neo4j", 50).await.expect("neo4j catalog");
    assert!(tables.iter().any(|t| t.name == "StudioRustCity" && t.table_type == "label"));
    assert!(tables.iter().any(|t| t.name == "STUDIO_RUST_ROUTE" && t.table_type == "relationship"));
    let cols = db_core::list_columns(&p, "neo4j", "StudioRustCity").await.expect("label properties");
    assert!(cols.iter().any(|c| c.name == "lat"));

    let qr = db_core::execute_query_full(&p, "MATCH (a:StudioRustCity)-[r:STUDIO_RUST_ROUTE]->(b:StudioRustCity) RETURN a, r, b")
        .await.expect("cypher graph query");
    assert_eq!(qr.row_count, 1);
    let graph = qr.graph.expect("graph payload");
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.edges.len(), 1);
    assert!(graph.nodes.iter().any(|n| n.id == graph.edges[0].source));
    assert!(graph.nodes.iter().any(|n| n.id == graph.edges[0].target));
    assert_ne!(graph.edges[0].source, graph.edges[0].target);
    let (points, lines) = db_core::graph::graph_spatial_lines(&graph);
    assert_eq!(points.len(), 2);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].from, (121.5, 31.2));

    db_core::execute_query_full(&p, "MATCH (n:StudioRustCity) DETACH DELETE n").await.expect("cleanup graph");
}

#[tokio::test]
#[ignore = "requires local Docker db-studio-* containers"]
async fn live_qdrant_and_milvus_collections_and_geo() {
    let env = load_docker_env();
    let qdrant = profile(
        "qdrant-live", DatabaseEngine::Qdrant, "127.0.0.1",
        env_val(&env, "QDRANT_PORT", "26333").parse().unwrap(),
        None, None, None,
    );
    let base = format!("http://127.0.0.1:{}", qdrant.port.unwrap());
    let client = reqwest::Client::new();
    let name = "dbstudio_rust_live_geo";
    client.delete(format!("{base}/collections/{name}")).send().await.unwrap();
    let created = client.put(format!("{base}/collections/{name}"))
        .json(&json!({"vectors": {"size": 3, "distance": "Cosine"}}))
        .send().await.unwrap();
    assert!(created.status().is_success());
    client.put(format!("{base}/collections/{name}/points?wait=true"))
        .json(&json!({"points": [
            {"id": 1, "vector": [0.1, 0.2, 0.3], "payload": {"name": "Shanghai", "lat": 31.2, "lon": 121.5}},
            {"id": 2, "vector": [0.9, 0.1, 0.1], "payload": {"name": "Beijing", "lat": 39.9, "lon": 116.4}},
        ]})).send().await.unwrap().error_for_status().unwrap();
    assert!(db_core::test_connection(&qdrant).await.unwrap().ok);
    assert!(db_core::list_tables(&qdrant, "Collections", 20).await.unwrap().iter().any(|t| t.name == name));
    let cols = db_core::list_columns(&qdrant, "Collections", name).await.unwrap();
    assert!(cols.iter().any(|c| c.data_type == "vector(3)"));
    let qr = db_core::execute_query_full(&qdrant,
        &json!({"collection": name, "query": [0.1, 0.2, 0.3], "limit": 2}).to_string()).await.unwrap();
    assert_eq!(qr.rows.len(), 2);
    assert!(qr.rows.iter().any(|r| r.get("geometry").and_then(|v| v.as_str()) == Some("POINT (121.5 31.2)")));
    client.delete(format!("{base}/collections/{name}")).send().await.unwrap();

    let milvus = profile(
        "milvus-live", DatabaseEngine::Milvus, "127.0.0.1",
        env_val(&env, "MILVUS_PORT", "19530").parse().unwrap(),
        Some("default"), None, None,
    );
    let mbase = format!("http://127.0.0.1:{}/v2/vectordb", milvus.port.unwrap());
    client.post(format!("{mbase}/collections/drop"))
        .json(&json!({"collectionName": name})).send().await.unwrap();
    let created = client.post(format!("{mbase}/collections/create"))
        .json(&json!({
            "collectionName": name,
            "dimension": 3,
            "metricType": "COSINE",
            "primaryFieldName": "id",
            "vectorFieldName": "embedding",
            "autoID": false
        })).send().await.unwrap();
    assert_eq!(created.json::<serde_json::Value>().await.unwrap()["code"], 0);
    let inserted = client.post(format!("{mbase}/entities/insert"))
        .json(&json!({"collectionName": name, "data": [
            {"id": 1, "embedding": [0.1, 0.2, 0.3], "name": "Shanghai", "lat": 31.2, "lon": 121.5},
            {"id": 2, "embedding": [0.9, 0.1, 0.1], "name": "Beijing", "lat": 39.9, "lon": 116.4},
        ]})).send().await.unwrap();
    assert_eq!(inserted.json::<serde_json::Value>().await.unwrap()["code"], 0);
    for _ in 0..30 {
        let state = client.post(format!("{mbase}/collections/get_load_state"))
            .json(&json!({"collectionName": name})).send().await.unwrap()
            .json::<serde_json::Value>().await.unwrap();
        if state["data"]["loadState"] == "LoadStateLoaded" || state["data"]["state"] == "LoadStateLoaded" {
            break;
        }
        client.post(format!("{mbase}/collections/load"))
            .json(&json!({"collectionName": name})).send().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert!(db_core::test_connection(&milvus).await.unwrap().ok);
    assert!(db_core::list_tables(&milvus, "Collections", 20).await.unwrap().iter().any(|t| t.name == name));
    let cols = db_core::list_columns(&milvus, "Collections", name).await.unwrap();
    assert!(cols.iter().any(|c| c.data_type == "vector(3)"));
    let qr = db_core::execute_query_full(&milvus,
        &json!({"collection": name, "data": [[0.1, 0.2, 0.3]], "annsField": "embedding", "limit": 2}).to_string()).await.unwrap();
    assert_eq!(qr.rows.len(), 2);
    assert!(qr.rows.iter().any(|r| r.get("geometry").and_then(|v| v.as_str()) == Some("POINT (121.5 31.2)")));
    client.post(format!("{mbase}/collections/drop"))
        .json(&json!({"collectionName": name})).send().await.unwrap();
}

#[tokio::test]
#[ignore = "requires local Docker db-studio-* containers"]
async fn live_oceanbase_tenant_and_sql() {
    // OceanBase CE needs ~6 GiB, which conflicts with Oracle Free in the same Docker VM.
    if std::env::var("DBSTUDIO_OB_LIVE_TESTS").as_deref() != Ok("1") {
        eprintln!("skipping OceanBase live check (set DBSTUDIO_OB_LIVE_TESTS=1 with OceanBase container running)");
        return;
    }
    let env = load_docker_env();
    let tenant = env_val(&env, "DBSTUDIO_OB_TENANT", "dbstudio");
    let ob = profile(
        "oceanbase-live", DatabaseEngine::Oceanbase, "127.0.0.1",
        env_val(&env, "OCEANBASE_PORT", "2881").parse().unwrap(),
        Some(&env_val(&env, "DBSTUDIO_OB_DATABASE", "dbstudio_test")),
        Some(&format!("root@{tenant}")),
        Some(&env_val(&env, "DBSTUDIO_OB_PASSWORD", "dbstudio_local_test")),
    );
    let test = db_core::test_connection(&ob).await.expect("oceanbase live test_connection");
    assert!(test.ok && test.version.contains("OceanBase"));
    let schemas = db_core::list_schemas(&ob).await.expect("oceanbase databases");
    assert!(schemas.iter().any(|s| s == "dbstudio_test"));
    db_core::execute_query(&ob, "CREATE TABLE IF NOT EXISTS dbstudio_rust_ob (id INT PRIMARY KEY, name VARCHAR(64))", 10)
        .await.expect("create oceanbase table");
    db_core::execute_query(&ob, "INSERT INTO dbstudio_rust_ob VALUES (1, 'alpha'), (2, 'beta')", 10)
        .await.expect("insert oceanbase rows");
    let tables = db_core::list_tables(&ob, "dbstudio_test", 20).await.expect("oceanbase tables");
    assert!(tables.iter().any(|t| t.name == "dbstudio_rust_ob"));
    let qr = db_core::execute_query(&ob, "SELECT id, name FROM dbstudio_rust_ob ORDER BY id", 10)
        .await.expect("oceanbase select");
    assert_eq!(qr.row_count, 2);
    assert_eq!(qr.rows[0]["name"], "alpha");
    db_core::execute_query(&ob, "DROP TABLE IF EXISTS dbstudio_rust_ob", 10)
        .await.expect("drop oceanbase table");
}

#[tokio::test]
#[ignore = "requires local Docker db-studio-* containers"]
async fn live_tdengine_and_pgvector() {
    let env = load_docker_env();
    let td = profile(
        "tdengine-live", DatabaseEngine::Tdengine, "127.0.0.1",
        env_val(&env, "TDENGINE_PORT", "26041").parse().unwrap(),
        Some("dbstudio_rust_live"), Some("root"), Some("taosdata"),
    );
    let admin = profile(
        "tdengine-admin", DatabaseEngine::Tdengine, "127.0.0.1",
        td.port.unwrap(), None, Some("root"), Some("taosdata"),
    );
    assert!(db_core::test_connection(&admin).await.unwrap().ok);
    db_core::execute_query(&admin, "CREATE DATABASE IF NOT EXISTS dbstudio_rust_live", 10).await.unwrap();
    db_core::execute_query(&td, "CREATE STABLE IF NOT EXISTS meters (ts TIMESTAMP, current FLOAT, voltage INT) TAGS (location BINARY(64))", 10).await.unwrap();
    db_core::execute_query(&td, "CREATE TABLE IF NOT EXISTS d1 USING meters TAGS ('Shanghai')", 10).await.unwrap();
    db_core::execute_query(&td, "INSERT INTO dbstudio_rust_live.d1 VALUES ('2026-01-01 00:00:00.000', 10.2, 220) ('2026-01-01 00:01:00.000', 11.4, 221)", 10).await.unwrap();
    let tables = db_core::list_tables(&td, "dbstudio_rust_live", 20).await.unwrap();
    assert!(tables.iter().any(|t| t.name == "meters" && t.time_series_kind.as_deref() == Some("stable")));
    assert!(tables.iter().any(|t| t.name == "d1" && t.time_series_kind.as_deref() == Some("child")));
    let start = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
    let end = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:02:00Z").unwrap().with_timezone(&Utc);
    let sql = db_core::tdengine::range_sql("dbstudio_rust_live", "d1", "ts", start, end, 25).unwrap();
    let rows = db_core::execute_query(&td, &sql, 25).await.unwrap();
    assert_eq!(rows.row_count, 2);
    db_core::execute_query(&admin, "DROP DATABASE IF EXISTS dbstudio_rust_live", 10).await.unwrap();

    let pgv = profile(
        "pgvector-live", DatabaseEngine::Postgres, "127.0.0.1",
        env_val(&env, "DBSTUDIO_PGVECTOR_PORT", "25434").parse().unwrap(),
        Some(&env_val(&env, "DBSTUDIO_PG_DATABASE", "dbstudio_test")),
        Some(&env_val(&env, "DBSTUDIO_PG_USER", "dbstudio")),
        Some(&env_val(&env, "DBSTUDIO_PG_PASSWORD", "")),
    );
    assert!(db_core::test_connection(&pgv).await.unwrap().ok);
    db_core::execute_query(&pgv, "CREATE EXTENSION IF NOT EXISTS vector", 10).await.unwrap();
    db_core::execute_query(&pgv, "CREATE TABLE IF NOT EXISTS dbstudio_rust_vec (id int primary key, name text, embedding vector(3))", 10).await.unwrap();
    db_core::execute_query(&pgv, "TRUNCATE dbstudio_rust_vec", 10).await.unwrap();
    db_core::execute_query(&pgv, "INSERT INTO dbstudio_rust_vec VALUES (1, 'near', '[0.1,0.2,0.3]'), (2, 'far', '[0.9,0.9,0.9]')", 10).await.unwrap();
    let cols = db_core::list_columns(&pgv, "public", "dbstudio_rust_vec").await.unwrap();
    let embedding = cols.iter().find(|c| c.name == "embedding").expect("vector column");
    assert_eq!(embedding.data_type, "vector(3)");
    let searched = db_core::vector::search(
        &pgv, "public", "dbstudio_rust_vec", embedding,
        &[0.1, 0.2, 0.3], db_core::vector::Distance::Cosine, 2,
    ).await.expect("pgvector search");
    assert_eq!(searched.row_count, 2);
    assert_eq!(searched.rows[0]["name"], "near");
    db_core::execute_query(&pgv, "DROP TABLE IF EXISTS dbstudio_rust_vec", 10).await.unwrap();
}
