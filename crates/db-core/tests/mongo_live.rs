use std::collections::BTreeMap;

use chrono::Utc;
use db_core::mongodb::{
    create_mongo_2dsphere_index, documents_to_geo_features, export_mongo_documents,
    export_mongo_geojson, find_documents, import_mongo_geojson, import_mongo_json_documents,
    list_mongo_indexes,
};
use storage_core::{ConnectionProfile, DatabaseEngine, TlsMode};

fn env_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for path in ["docker/.env", "../docker/.env", "../../docker/.env", "../../../docker/.env"] {
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                let text = line.trim();
                if text.is_empty() || text.starts_with('#') {
                    continue;
                }
                if let Some((key, value)) = text.split_once('=') {
                    map.insert(key.trim().to_string(), value.trim().to_string());
                }
            }
            break;
        }
    }
    map
}

fn mongo_profile(env: &BTreeMap<String, String>) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: "mongo-live-g".into(),
        name: "mongo-live-g".into(),
        engine: DatabaseEngine::Mongodb,
        host: Some("127.0.0.1".into()),
        port: Some(env.get("MONGODB_PORT").and_then(|v| v.parse().ok()).unwrap_or(27018)),
        database: Some(env.get("MONGODB_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
        user: Some(env.get("MONGODB_ROOT_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
        password: Some(env.get("MONGODB_ROOT_PASSWORD").cloned().unwrap_or_default()),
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
async fn live_g06_g08_g10_mongo_json_geojson_and_2dsphere() {
    let env = env_map();
    if env.is_empty() {
        eprintln!("skip: docker/.env not found");
        return;
    }
    let mongo = mongo_profile(&env);
    let db = "dbstudio_test";
    let json_coll = "g_live_json";
    let geo_coll = "g_live_geojson";
    let nested_coll = "g_live_nested";
    for coll in [json_coll, geo_coll, nested_coll] {
        let _ = db_core::execute_query(&mongo, &format!(r#"{{"drop":"{coll}"}}"#), 1).await;
    }

    // ---- G08 JSON import / export ----
    let docs_json = r#"[
        {"name":"alpha","category":"city","rank":1},
        {"name":"beta","category":"other","rank":2}
    ]"#;
    let n = import_mongo_json_documents(&mongo, db, json_coll, docs_json)
        .await
        .expect("import JSON array");
    assert_eq!(n, 2);
    let n = import_mongo_json_documents(&mongo, db, json_coll, "\u{feff}{\"name\":\"gamma\",\"category\":\"city\"}")
        .await
        .expect("import single JSON with BOM");
    assert_eq!(n, 1);
    let filtered = export_mongo_documents(&mongo, db, json_coll, r#"{"category":"city"}"#)
        .await
        .expect("export filtered JSON");
    assert_eq!(filtered.len(), 2);
    let all = export_mongo_documents(&mongo, db, json_coll, "")
        .await
        .expect("export all JSON");
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|d| d.get("_id").is_some()), "exported docs should retain _id: {all:?}");
    assert!(import_mongo_json_documents(&mongo, db, json_coll, "[1,2]").await.is_err());

    // ---- G08 GeoJSON import / export ----
    let fc = r#"{
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "id": "c1",
                "properties": {"name":"成都","rank":1},
                "geometry": {"type":"Point","coordinates":[104.06,30.67]}
            },
            {
                "type": "Feature",
                "properties": {"name":"重庆","rank":2},
                "geometry": {"type":"Point","coordinates":[106.55,29.56]}
            }
        ]
    }"#;
    let inserted = import_mongo_geojson(&mongo, db, geo_coll, fc, "geometry")
        .await
        .expect("import GeoJSON");
    assert_eq!(inserted, 2);
    assert!(import_mongo_geojson(&mongo, db, geo_coll, r#"{"type":"Point"}"#, "geometry").await.is_err());
    assert!(import_mongo_geojson(&mongo, db, geo_coll, fc, "bad field!").await.is_err());

    // ---- G10 2dsphere index inspector / creation ----
    let before = list_mongo_indexes(&mongo, db, geo_coll)
        .await
        .expect("list indexes before create");
    assert!(before.iter().any(|idx| idx["name"] == "_id_"), "before={before:?}");
    assert!(before.iter().all(|idx| idx["twoDSphere"] == false), "before={before:?}");
    let created = create_mongo_2dsphere_index(&mongo, db, geo_coll, "geometry")
        .await
        .expect("create 2dsphere index");
    assert_eq!(created, "geometry_2dsphere");
    let after = list_mongo_indexes(&mongo, db, geo_coll)
        .await
        .expect("list indexes after create");
    let geo_index = after
        .iter()
        .find(|idx| idx["name"] == "geometry_2dsphere")
        .expect("created index must be listed");
    assert_eq!(geo_index["twoDSphere"], true);
    assert_eq!(geo_index["key"]["geometry"], "2dsphere");
    assert_eq!(geo_index["unique"], false);
    assert!(create_mongo_2dsphere_index(&mongo, db, geo_coll, "bad field!").await.is_err());

    // Spatial query through the new index + G06 map feature extraction.
    let spatial = find_documents(
        &mongo,
        db,
        geo_coll,
        r#"{"geometry":{"$geoWithin":{"$geometry":{"type":"Polygon","coordinates":[[[103,29],[105,29],[105,31],[103,31],[103,29]]]}}}}"#,
        "",
        "",
        0,
        10,
    )
    .await
    .expect("geoWithin query");
    assert_eq!(spatial.rows.len(), 1, "rows={:?}", spatial.rows);
    assert_eq!(spatial.rows[0].get("name").and_then(|v| v.as_str()), Some("成都"));
    let features = documents_to_geo_features(&spatial.rows, "geometry");
    assert_eq!(features.len(), 1);
    assert_eq!(features[0].0["type"], "Point");
    assert_eq!(features[0].1["name"], "成都");
    assert!(!features[0].1.contains_key("_id"));
    assert!(documents_to_geo_features(&spatial.rows, "missing.field").is_empty());

    // GeoJSON export preserves FeatureCollection structure, ids, properties and strips geometry/_id.
    let exported = export_mongo_geojson(&mongo, db, geo_coll, "geometry", "")
        .await
        .expect("export GeoJSON");
    assert_eq!(exported["type"], "FeatureCollection");
    let feats = exported["features"].as_array().expect("features array");
    assert_eq!(feats.len(), 2);
    let chengdu = feats
        .iter()
        .find(|f| f["properties"]["name"] == "成都")
        .expect("成都 feature");
    assert_eq!(chengdu["id"], "c1");
    assert_eq!(chengdu["geometry"]["type"], "Point");
    assert_eq!(chengdu["geometry"]["coordinates"][0], 104.06);
    assert!(chengdu["properties"].get("geometry").is_none());
    assert!(chengdu["properties"].get("_id").is_none());
    let filtered_geo = export_mongo_geojson(&mongo, db, geo_coll, "geometry", r#"{"name":"重庆"}"#)
        .await
        .expect("export filtered GeoJSON");
    assert_eq!(filtered_geo["features"].as_array().map(|a| a.len()), Some(1));

    // Nested geometry field path roundtrip.
    let nested_fc = r#"{"type":"Feature","properties":{"name":"nested"},"geometry":{"type":"Point","coordinates":[1.5,2.5]}}"#;
    let n = import_mongo_geojson(&mongo, db, nested_coll, nested_fc, "location.geom")
        .await
        .expect("import nested GeoJSON");
    assert_eq!(n, 1);
    let nested_docs = export_mongo_documents(&mongo, db, nested_coll, "")
        .await
        .expect("export nested docs");
    assert_eq!(nested_docs[0]["location"]["geom"]["type"], "Point");
    let nested_export = export_mongo_geojson(&mongo, db, nested_coll, "location.geom", "")
        .await
        .expect("export nested GeoJSON");
    let nf = &nested_export["features"][0];
    assert_eq!(nf["geometry"]["type"], "Point");
    assert_eq!(nf["properties"]["name"], "nested");
    assert!(nf["properties"].get("location").is_none());

    for coll in [json_coll, geo_coll, nested_coll] {
        let _ = db_core::execute_query(&mongo, &format!(r#"{{"drop":"{coll}"}}"#), 1).await;
    }
}
