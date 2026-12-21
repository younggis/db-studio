use std::collections::BTreeMap;

use chrono::Utc;
use db_core::*;
use storage_core::{ConnectionProfile, DatabaseEngine, TlsMode};
use uuid::Uuid;

fn env_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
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

fn profile(
    name: &str,
    engine: DatabaseEngine,
    host: &str,
    port: u16,
    database: &str,
    user: &str,
    password: &str,
    uri: Option<String>,
) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: name.into(),
        engine,
        host: Some(host.into()),
        port: Some(port),
        database: Some(database.into()),
        user: Some(user.into()),
        password: Some(password.into()),
        path: None,
        uri,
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
async fn live_pg_full_export_beyond_preview_cap() {
    let env = env_map();
    let pg = profile(
        "pg",
        DatabaseEngine::Postgres,
        "127.0.0.1",
        env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432),
        env.get("DBSTUDIO_PG_DATABASE").map(|s| s.as_str()).unwrap_or("dbstudio_test"),
        env.get("DBSTUDIO_PG_USER").map(|s| s.as_str()).unwrap_or("dbstudio"),
        env.get("DBSTUDIO_PG_PASSWORD").map(|s| s.as_str()).unwrap_or(""),
        None,
    );
    let sql = "SELECT gs AS id, 'row-' || gs::text AS v FROM generate_series(1, 2500) AS gs";
    let preview = execute_query(&pg, sql, 1000).await.expect("pg preview");
    assert_eq!(preview.rows.len(), 1000);
    let omitted = preview.preview.as_ref().map(|p| p.omitted_rows).unwrap_or(0);
    assert_eq!(omitted, 1500);
    let full = execute_query_full(&pg, sql).await.expect("pg full export query");
    assert_eq!(full.rows.len(), 2500);
    assert!(full.preview.is_none());

    // Cross-engine migration: PostgreSQL -> SQLite in batches.
    let table = format!("mig_src_{}", Uuid::new_v4().simple());
    execute_query(&pg, &format!("CREATE TABLE {table} (id INTEGER, name TEXT, score DOUBLE PRECISION)"), 1)
        .await
        .expect("create pg source");
    execute_query(
        &pg,
        &format!("INSERT INTO {table} VALUES (1,'alpha',1.5),(2,'beta',2.5),(3,'gamma',3.5),(4,'delta',4.5),(5,'epsilon',5.5)"),
        1,
    )
    .await
    .expect("insert pg source");
    let dir = std::env::temp_dir().join(format!("dbstudio-pg-mig-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let dst_file = dir.join("dst.sqlite");
    let dst = ConnectionProfile::new_sqlite("dst", dst_file.display().to_string());
    let moved = migrate_table(&pg, "public", &table, &dst, "", "moved", 2)
        .await
        .expect("pg -> sqlite migrate");
    assert_eq!(moved, 5);
    let rows = execute_query(&dst, "SELECT * FROM moved ORDER BY id", 20).await.unwrap();
    assert_eq!(rows.rows.len(), 5);
    assert_eq!(rows.rows[4].get("name").and_then(|v| v.as_str()), Some("epsilon"));
    let _ = execute_query(&pg, &format!("DROP TABLE {table}"), 1).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn live_mongo_uri_and_document_edit_delete() {
    let env = env_map();
    let port = env.get("MONGODB_PORT").and_then(|v| v.parse().ok()).unwrap_or(27018);
    let user = env.get("MONGODB_ROOT_USER").cloned().unwrap_or_else(|| "dbstudio".into());
    let pass = env.get("MONGODB_ROOT_PASSWORD").cloned().unwrap_or_default();
    let db = env.get("MONGODB_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into());
    let uri = format!("mongodb://{user}:{pass}@127.0.0.1:{port}/?authSource=admin");
    let mongo = profile("mongo", DatabaseEngine::Mongodb, "127.0.0.1", port, &db, &user, &pass, Some(uri));
    let tested = db_core::test_connection(&mongo).await.expect("mongo URI test_connection");
    assert!(tested.ok);

    let coll = format!("p0_docs_{}", Uuid::new_v4().simple());
    execute_query(&mongo, &format!(r#"{{"insert":"{coll}","documents":[{{"_id":"doc-1","name":"alpha","count":1}}]}}"#), 10)
        .await
        .expect("insert mongo doc");
    let updated = db_core::mongodb::replace_document(
        &mongo,
        &db,
        &coll,
        r#"{"_id":"doc-1"}"#,
        r#"{"_id":"doc-1","name":"beta","count":2}"#,
    )
    .await
    .expect("replace mongo doc");
    assert_eq!(updated, 1);
    let found = execute_query(&mongo, &format!(r#"{{"find":"{coll}","filter":{{"_id":"doc-1"}}}}"#), 10)
        .await
        .expect("find mongo doc");
    assert_eq!(found.rows.len(), 1);
    let workspace_find = db_core::mongodb::find_documents(
        &mongo,
        &db,
        &coll,
        r#"{"name":"beta"}"#,
        "",
        r#"{"name":1}"#,
        0,
        25,
    )
    .await
    .expect("workspace find_documents");
    assert_eq!(workspace_find.rows.len(), 1);
    assert_eq!(workspace_find.rows[0].get("name").and_then(|v| v.as_str()), Some("beta"));
    let agg = db_core::mongodb::aggregate_documents(
        &mongo,
        &db,
        &coll,
        r#"[{"$group":{"_id":null,"total":{"$sum":1}}}]"#,
    )
    .await
    .expect("workspace aggregate_documents");
    assert_eq!(agg.rows.len(), 1);
    assert_eq!(agg.rows[0].get("total").and_then(|v| v.as_i64()), Some(1));
    let deleted = db_core::mongodb::delete_document(&mongo, &db, &coll, r#"{"_id":"doc-1"}"#)
        .await
        .expect("delete mongo doc");
    assert_eq!(deleted, 1);
    let _ = execute_query(&mongo, &format!(r#"{{"drop":"{coll}"}}"#), 10).await;
}

#[tokio::test]
async fn live_sqlserver_encrypt_and_trust_flags() {
    let env = env_map();
    let port = 21433u16;
    let password = env.get("SQLSERVER_SA_PASSWORD").cloned().unwrap_or_default();
    let mut plain = profile("sqlserver-plain", DatabaseEngine::Sqlserver, "127.0.0.1", port, "master", "sa", &password, None);
    plain.encrypt = Some(false);
    plain.trust_server_certificate = Some(true);
    let r = db_core::test_connection(&plain).await.expect("sqlserver encrypt=false");
    assert!(r.ok);

    let mut enc = profile("sqlserver-enc", DatabaseEngine::Sqlserver, "127.0.0.1", port, "master", "sa", &password, None);
    enc.encrypt = Some(true);
    enc.trust_server_certificate = Some(true);
    match db_core::test_connection(&enc).await {
        Ok(r) => assert!(r.ok),
        Err(e) => panic!("SQL Server 加密连接（信任本地测试证书）失败：{e}"),
    }
}
