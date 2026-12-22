//! Live Docker integration tests for Phase 1 & Phase 2 engines.
//!
//! Run explicitly when local test containers are running:
//!   cargo test --manifest-path crates/Cargo.toml -p db-core --test multi_engine_live -- --ignored --nocapture

use chrono::Utc;
use db_core::{clickhouse, elasticsearch, execute_query, list_columns, list_schemas, list_tables, test_connection};
use serde_json::{json, Map, Value};
use storage_core::{ConnectionProfile, DatabaseEngine, TlsMode};
use uuid::Uuid;

fn make_profile(
    name: &str,
    engine: DatabaseEngine,
    host: &str,
    port: u16,
    database: Option<&str>,
    user: Option<&str>,
    password: Option<&str>,
) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: name.into(),
        engine,
        host: Some(host.into()),
        port: Some(port),
        database: database.map(String::from),
        user: user.map(String::from),
        password: password.map(String::from),
        path: None,
        uri: None,
        encrypt: None,
        trust_server_certificate: Some(true),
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
#[ignore]
async fn clickhouse_live_round_trip_and_bulk_insert() {
    let port: u16 = std::env::var("CLICKHOUSE_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(28123);
    let pass = std::env::var("CLICKHOUSE_PASSWORD").unwrap_or_else(|_| "clickhouse".into());
    let profile = make_profile(
        "ch-live",
        DatabaseEngine::Clickhouse,
        "127.0.0.1",
        port,
        Some("default"),
        Some("default"),
        Some(&pass),
    );

    let tested = test_connection(&profile).await.expect("clickhouse test_connection");
    assert!(tested.ok);
    println!("ClickHouse version: {}", tested.version);

    let schemas = list_schemas(&profile).await.expect("clickhouse list_schemas");
    assert!(schemas.iter().any(|s| s == "default"));

    let tbl = format!("dbstudio_it_{}", Uuid::new_v4().simple());
    execute_query(
        &profile,
        &format!(
            "CREATE TABLE default.{tbl} (id UInt64, name String, wkt String) ENGINE = MergeTree() ORDER BY id"
        ),
        1,
    )
    .await
    .expect("clickhouse create table");

    let mut rows = Vec::new();
    for i in 1..=25u64 {
        let mut m = Map::new();
        m.insert("id".into(), Value::from(i));
        m.insert("name".into(), Value::String(format!("feature-{i}")));
        m.insert("wkt".into(), Value::String(format!("POINT({} {})", 116.0 + i as f64 * 0.01, 39.9)));
        rows.push(m);
    }
    let inserted = clickhouse::bulk_insert_json_each_row(&profile, "default", &tbl, &rows)
        .await
        .expect("clickhouse bulk insert");
    assert_eq!(inserted, 25);

    let tables = list_tables(&profile, "default", 1000)
        .await
        .expect("clickhouse list_tables");
    assert!(tables.iter().any(|t| t.name == tbl));

    let cols = list_columns(&profile, "default", &tbl)
        .await
        .expect("clickhouse list_columns");
    assert_eq!(cols.len(), 3);
    assert!(cols.iter().any(|c| c.name == "id" && c.primary_key));

    // Preview with HasMoreOnly truncation
    let preview = execute_query(&profile, &format!("SELECT * FROM default.{tbl} ORDER BY id"), 10)
        .await
        .expect("clickhouse preview query");
    assert_eq!(preview.rows.len(), 10);
    assert!(preview.preview.as_ref().is_some_and(|p| p.has_more));

    // Exact count
    let cnt = execute_query(&profile, &format!("SELECT COUNT(*) AS cnt FROM default.{tbl}"), 10)
        .await
        .expect("clickhouse count");
    let count_val = cnt.rows[0]
        .get("cnt")
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    assert_eq!(count_val, Some(25));

    // Cancel query error path sanity (non-existent id returns OK in ClickHouse KILL QUERY)
    let _ = clickhouse::cancel_query(&profile, "non-existent-qid").await;

    // Cleanup
    execute_query(&profile, &format!("DROP TABLE IF EXISTS default.{tbl}"), 1)
        .await
        .expect("clickhouse drop table");

    // GeoJSON -> ClickHouse WKT bulk import
    let geo_tbl = format!("dbstudio_geo_it_{}", Uuid::new_v4().simple());
    let fc = json!({
        "type": "FeatureCollection",
        "features": [
            { "properties": { "name": "PtA" }, "geometry": { "type": "Point", "coordinates": [116.4, 39.9] } },
            { "properties": { "name": "PolyA" }, "geometry": { "type": "Polygon", "coordinates": [[[116.3, 39.9], [116.4, 39.9], [116.4, 40.0], [116.3, 40.0], [116.3, 39.9]]] } }
        ]
    });
    let geo_n = clickhouse::import_geojson_features(
        &profile,
        "default",
        &geo_tbl,
        &fc,
        clickhouse::ClickHouseGeomMode::Wkt,
        true,
    )
    .await
    .expect("clickhouse geojson import");
    assert_eq!(geo_n, 2);
    let geo_res = execute_query(&profile, &format!("SELECT name, geom_wkt FROM default.{geo_tbl} ORDER BY id"), 10)
        .await
        .expect("clickhouse query geo table");
    assert_eq!(geo_res.rows[0].get("geom_wkt").and_then(Value::as_str), Some("POINT(116.4 39.9)"));
    execute_query(&profile, &format!("DROP TABLE IF EXISTS default.{geo_tbl}"), 1)
        .await
        .expect("clickhouse drop geo table");
}

#[tokio::test]
#[ignore]
async fn elasticsearch_live_round_trip_and_bulk_index() {
    let port: u16 = std::env::var("ELASTICSEARCH_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(29200);
    let profile = make_profile(
        "es-live",
        DatabaseEngine::Elasticsearch,
        "127.0.0.1",
        port,
        None,
        None,
        None,
    );

    let tested = test_connection(&profile).await.expect("es test_connection");
    assert!(tested.ok);
    println!("Elasticsearch version: {}", tested.version);

    let idx = format!("dbstudio_it_{}", Uuid::new_v4().simple());
    let mut docs = Vec::new();
    for i in 1..=15 {
        let mut m = Map::new();
        m.insert("_id".into(), Value::String(format!("doc-{i}")));
        m.insert("title".into(), Value::String(format!("Station {i}")));
        m.insert("score".into(), Value::from(i * 10));
        m.insert("location".into(), json!({ "lat": 39.9 + i as f64 * 0.001, "lon": 116.4 }));
        docs.push(m);
    }

    let indexed = elasticsearch::bulk_index(&profile, &idx, &docs, true)
        .await
        .expect("es bulk index");
    assert_eq!(indexed, 15);

    let tables = list_tables(&profile, "indices", 1000)
        .await
        .expect("es list_tables");
    assert!(tables.iter().any(|t| t.name == idx));

    let cols = list_columns(&profile, "indices", &idx)
        .await
        .expect("es list_columns");
    assert!(cols.iter().any(|c| c.name == "title"));

    let dsl = json!({
        "index": idx,
        "query": { "match_all": {} },
        "size": 5
    })
    .to_string();
    let res = execute_query(&profile, &dsl, 5)
        .await
        .expect("es dsl search");
    assert_eq!(res.rows.len(), 5);
    assert!(res.preview.as_ref().is_some_and(|p| p.has_more));

    // Also test ES SQL endpoint
    let sql_res = execute_query(
        &profile,
        &format!("SELECT title, score FROM \"{idx}\" ORDER BY score DESC"),
        5,
    )
    .await
    .expect("es sql search");
    assert_eq!(sql_res.rows.len(), 5);

    // Cleanup index
    let client = reqwest::Client::new();
    let _ = client
        .delete(format!("http://127.0.0.1:{port}/{idx}"))
        .send()
        .await;

    // GeoJSON -> Elasticsearch geo_shape bulk import + ring closure validation
    let geo_idx = format!("dbstudio_geo_it_{}", Uuid::new_v4().simple());
    let fc = json!({
        "type": "FeatureCollection",
        "features": [
            {
                "id": "zone-1",
                "properties": { "name": "Zone 1" },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[116.3, 39.9], [116.4, 39.9], [116.4, 40.0], [116.3, 40.0], [116.3, 39.9]]]
                }
            }
        ]
    });
    let geo_n = elasticsearch::import_geojson_features(
        &profile,
        &geo_idx,
        &fc,
        "geom",
        elasticsearch::EsGeoFieldType::GeoShape,
        true,
        true,
    )
    .await
    .expect("es geo_shape import");
    assert_eq!(geo_n, 1);

    let bad_fc = json!({
        "type": "FeatureCollection",
        "features": [
            { "geometry": { "type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]] } }
        ]
    });
    assert!(elasticsearch::import_geojson_features(
        &profile,
        &geo_idx,
        &bad_fc,
        "geom",
        elasticsearch::EsGeoFieldType::GeoShape,
        false,
        false,
    )
    .await
    .is_err());

    let _ = client
        .delete(format!("http://127.0.0.1:{port}/{geo_idx}"))
        .send()
        .await;
}

#[tokio::test]
#[ignore]
async fn trino_live_round_trip_and_has_more_cancel() {
    let port: u16 = std::env::var("TRINO_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(28080);
    let mut profile = make_profile(
        "trino-live",
        DatabaseEngine::Trino,
        "127.0.0.1",
        port,
        Some("tpch"),
        Some("db-studio"),
        None,
    );
    profile.service_name = Some("tpch".into());

    let tested = test_connection(&profile).await.expect("trino test_connection");
    assert!(tested.ok);
    println!("Trino version: {}", tested.version);

    let schemas = list_schemas(&profile).await.expect("trino list_schemas");
    assert!(schemas.iter().any(|s| s == "tiny"));

    let tables = list_tables(&profile, "tiny", 100)
        .await
        .expect("trino list_tables");
    assert!(tables.iter().any(|t| t.name == "region"));

    let cols = list_columns(&profile, "tiny", "region")
        .await
        .expect("trino list_columns");
    assert!(cols.iter().any(|c| c.name == "regionkey"));

    let res = execute_query(&profile, "SELECT regionkey, name FROM tpch.tiny.region ORDER BY regionkey", 10)
        .await
        .expect("trino query region");
    assert_eq!(res.rows.len(), 5);

    // Large table preview must stop early and report has_more
    let orders = execute_query(&profile, "SELECT orderkey, totalprice FROM tpch.tiny.orders", 20)
        .await
        .expect("trino query orders preview");
    assert_eq!(orders.rows.len(), 20);
    assert!(orders.preview.as_ref().is_some_and(|p| p.has_more));
}

fn env_map() -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for path in ["docker/.env", "../docker/.env", "../../docker/.env"] {
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = t.split_once('=') {
                    map.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            break;
        }
    }
    map
}

#[tokio::test]
#[ignore]
async fn compat_engines_reuse_pg_and_mysql_protocols_live() {
    let env = env_map();
    let pg_port: u16 = env.get("DBSTUDIO_POSTGIS_PORT").and_then(|s| s.parse().ok()).unwrap_or(25432);
    let pg_db = env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into());
    let pg_user = env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into());
    let pg_pass = env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default();
    for eng in [DatabaseEngine::Kingbase, DatabaseEngine::Opengauss] {
        let p = make_profile("pg-compat", eng, "127.0.0.1", pg_port, Some(&pg_db), Some(&pg_user), Some(&pg_pass));
        let tested = test_connection(&p).await.expect("pg-compat test_connection");
        assert!(tested.ok);
        assert_eq!(tested.engine, eng);
        let schemas = list_schemas(&p).await.expect("pg-compat list_schemas");
        assert!(schemas.iter().any(|s| s == "public"));
        let qr = execute_query(&p, "SELECT 1 AS ok", 10).await.expect("pg-compat select");
        assert_eq!(qr.rows.len(), 1);
        println!("{} compat OK via PG: {}", eng.display_name(), tested.version);
    }

    let my_port: u16 = env.get("MYSQL_PORT").and_then(|s| s.parse().ok()).unwrap_or(23306);
    let my_user = env.get("MYSQL_USER").cloned().unwrap_or_else(|| "root".into());
    let my_pass = env.get("MYSQL_PASSWORD").cloned().unwrap_or_default();
    for eng in [DatabaseEngine::Doris, DatabaseEngine::Starrocks, DatabaseEngine::Tidb] {
        let p = make_profile("my-compat", eng, "127.0.0.1", my_port, Some("information_schema"), Some(&my_user), Some(&my_pass));
        let tested = test_connection(&p).await.expect("my-compat test_connection");
        assert!(tested.ok);
        assert_eq!(tested.engine, eng);
        let schemas = list_schemas(&p).await.expect("my-compat list_schemas");
        assert!(!schemas.is_empty());
        let qr = execute_query(&p, "SELECT 1 AS ok", 10).await.expect("my-compat select");
        assert_eq!(qr.rows.len(), 1);
        println!("{} compat OK via MySQL: {}", eng.display_name(), tested.version);
    }
}

#[tokio::test]
#[ignore]
async fn opengauss_live_test() {
    let port: u16 = std::env::var("OPENGAUSS_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(25434);
    let user = std::env::var("OPENGAUSS_USER").unwrap_or_else(|_| "dbstudio".into());
    let pass = std::env::var("OPENGAUSS_PASSWORD").unwrap_or_else(|_| "OpenGauss@2026".into());
    let profile = make_profile(
        "opengauss-live",
        DatabaseEngine::Opengauss,
        "127.0.0.1",
        port,
        Some("postgres"),
        Some(&user),
        Some(&pass),
    );
    match test_connection(&profile).await {
        Ok(r) => {
            println!("openGauss live connected: {}", r.version);
            let schemas = list_schemas(&profile).await.expect("opengauss list_schemas");
            println!("openGauss schemas: {schemas:?}");
            assert!(!schemas.is_empty());
            let qr = execute_query(&profile, "SELECT 1 AS ok", 10).await.expect("opengauss select");
            assert_eq!(qr.rows.len(), 1);
            let tbl = format!("dbstudio_og_{}", Uuid::new_v4().simple());
            execute_query(&profile, &format!("CREATE TABLE {tbl} (id INT PRIMARY KEY, name VARCHAR(64))"), 1)
                .await
                .expect("opengauss create table");
            execute_query(&profile, &format!("INSERT INTO {tbl} VALUES (1, 'hello')"), 1)
                .await
                .expect("opengauss insert");
            let sel = execute_query(&profile, &format!("SELECT id, name FROM {tbl}"), 10)
                .await
                .expect("opengauss select table");
            assert_eq!(sel.rows.len(), 1);
            execute_query(&profile, &format!("DROP TABLE IF EXISTS {tbl}"), 1)
                .await
                .expect("opengauss drop table");
            println!("openGauss CRUD round-trip OK");
        }
        Err(e) => {
            let msg = e.to_string();
            println!("openGauss live auth/connect result: {msg}");
            // Verify clear error propagation if server enforces sha256/SM3 auth not yet supported by tokio-postgres
            panic!("openGauss live connection failed: {msg}");
        }
    }
}

#[tokio::test]
#[ignore]
async fn dm8_live_dpi_round_trip() {
    let port: u16 = std::env::var("DM8_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5236);
    let user = std::env::var("DM8_USER").unwrap_or_else(|_| "SYSDBA".into());
    let pass = std::env::var("DM8_PASSWORD").unwrap_or_else(|_| "Yt_262728".into());
    let profile = make_profile(
        "dm8-live",
        DatabaseEngine::Dm8,
        "127.0.0.1",
        port,
        Some("DAMENG"),
        Some(&user),
        Some(&pass),
    );

    let tested = test_connection(&profile).await.expect("dm8 test_connection");
    assert!(tested.ok);
    println!("DM8 version: {}", tested.version);

    let schemas = list_schemas(&profile).await.expect("dm8 list_schemas");
    assert!(schemas.iter().any(|s| s.eq_ignore_ascii_case("SYSDBA")));

    let tbl = format!("DBSTUDIO_IT_{}", &Uuid::new_v4().simple().to_string()[..8].to_uppercase());
    execute_query(
        &profile,
        &format!("CREATE TABLE SYSDBA.{tbl} (ID INT PRIMARY KEY, NAME VARCHAR(64), SCORE DOUBLE)"),
        1,
    )
    .await
    .expect("dm8 create table");
    execute_query(
        &profile,
        &format!("INSERT INTO SYSDBA.{tbl} VALUES (1, '达梦测试A', 95.5)"),
        1,
    )
    .await
    .expect("dm8 insert 1");
    execute_query(
        &profile,
        &format!("INSERT INTO SYSDBA.{tbl} VALUES (2, 'Dameng B', 88.0)"),
        1,
    )
    .await
    .expect("dm8 insert 2");

    let tables = list_tables(&profile, "SYSDBA", 500).await.expect("dm8 list_tables");
    assert!(tables.iter().any(|t| t.name == tbl));

    let cols = list_columns(&profile, "SYSDBA", &tbl).await.expect("dm8 list_columns");
    assert_eq!(cols.len(), 3);

    let rows = execute_query(&profile, &format!("SELECT ID, NAME, SCORE FROM SYSDBA.{tbl} ORDER BY ID"), 10)
        .await
        .expect("dm8 select");
    assert_eq!(rows.rows.len(), 2);
    assert_eq!(rows.rows[0].get("NAME").and_then(Value::as_str), Some("达梦测试A"));

    execute_query(&profile, &format!("DROP TABLE SYSDBA.{tbl}"), 1)
        .await
        .expect("dm8 drop table");
    println!("DM8 DPI full round-trip OK (incl. UTF-8 Chinese text)");
}
