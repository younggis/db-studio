//! Live integration tests against all `db-studio-*` Docker test containers.
//!
//! Reads connection parameters from `docker/.env` (or environment variables)
//! without hardcoding credentials in source code.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use storage_core::{ConnectionProfile, DatabaseEngine, TlsMode};
use uuid::Uuid;

fn load_docker_env() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let env_path = manifest_dir.join("../../docker/.env");
    if let Ok(content) = std::fs::read_to_string(&env_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn env_val(map: &BTreeMap<String, String>, key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .or_else(|| map.get(key).cloned())
        .unwrap_or_else(|| default.to_string())
}

fn make_profile(
    name: &str,
    engine: DatabaseEngine,
    host: &str,
    port: u16,
    database: &str,
    user: &str,
    password: &str,
) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: name.to_string(),
        engine,
        host: Some(host.to_string()),
        port: Some(port),
        database: Some(database.to_string()),
        user: Some(user.to_string()),
        password: Some(password.to_string()),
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
#[ignore = "requires running Docker db-studio-* containers"]
async fn live_all_engines_smoke_test() {
    let env = load_docker_env();

    // 1. SQLite (in-memory)
    let sqlite = ConnectionProfile::new_sqlite("sqlite-test", ":memory:");
    let r = db_core::test_connection(&sqlite).await.expect("sqlite test_connection");
    assert!(r.ok);
    let q = db_core::execute_query(&sqlite, "SELECT 42 AS answer, 'rust' AS lang", 10)
        .await
        .expect("sqlite query");
    assert_eq!(q.row_count, 1);
    let _ = db_core::list_tables(&sqlite, "main", 100).await.expect("sqlite list_tables");

    // 2. PostgreSQL
    let pg = make_profile(
        "pg-test",
        DatabaseEngine::Postgres,
        "127.0.0.1",
        env_val(&env, "DBSTUDIO_POSTGRES_PORT", "25433").parse().unwrap(),
        &env_val(&env, "DBSTUDIO_PG_DATABASE", "dbstudio_test"),
        &env_val(&env, "DBSTUDIO_PG_USER", "dbstudio"),
        &env_val(&env, "DBSTUDIO_PG_PASSWORD", ""),
    );
    let r = db_core::test_connection(&pg).await.expect("postgres test_connection");
    assert!(r.version.contains("PostgreSQL"), "unexpected pg version: {}", r.version);
    let schemas = db_core::list_schemas(&pg).await.expect("postgres list_schemas");
    assert!(schemas.iter().any(|s| s == "public"));
    let q = db_core::execute_query(&pg, "SELECT 1 AS n, 'pg' AS engine", 10)
        .await
        .expect("postgres query");
    assert_eq!(q.row_count, 1);
    let _ = db_core::list_tables(&pg, "public", 100).await.expect("postgres list_tables");

    // 3. PostGIS
    let postgis = make_profile(
        "postgis-test",
        DatabaseEngine::Postgres,
        "127.0.0.1",
        env_val(&env, "DBSTUDIO_POSTGIS_PORT", "25432").parse().unwrap(),
        &env_val(&env, "DBSTUDIO_PG_DATABASE", "dbstudio_test"),
        &env_val(&env, "DBSTUDIO_PG_USER", "dbstudio"),
        &env_val(&env, "DBSTUDIO_PG_PASSWORD", ""),
    );
    let q = db_core::execute_query(&postgis, "SELECT PostGIS_Version() AS ver", 5)
        .await
        .expect("postgis version query");
    assert_eq!(q.row_count, 1);

    // 4. MySQL
    let mysql = make_profile(
        "mysql-test",
        DatabaseEngine::Mysql,
        "127.0.0.1",
        env_val(&env, "MYSQL_PORT", "23306").parse().unwrap(),
        &env_val(&env, "MYSQL_DATABASE", "dbstudio_test"),
        &env_val(&env, "MYSQL_USER", "dbstudio"),
        &env_val(&env, "MYSQL_PASSWORD", ""),
    );
    let r = db_core::test_connection(&mysql).await.expect("mysql test_connection");
    assert!(r.ok && !r.version.is_empty());
    let schemas = db_core::list_schemas(&mysql).await.expect("mysql list_schemas");
    assert!(!schemas.is_empty());
    let q = db_core::execute_query(&mysql, "SELECT 1 AS n, 'mysql' AS engine", 10)
        .await
        .expect("mysql query");
    assert_eq!(q.row_count, 1);
    let _ = db_core::list_tables(&mysql, "dbstudio_test", 100).await.expect("mysql list_tables");

    // 5. MariaDB
    let mariadb = make_profile(
        "mariadb-test",
        DatabaseEngine::Mariadb,
        "127.0.0.1",
        env_val(&env, "MARIADB_PORT", "23307").parse().unwrap(),
        &env_val(&env, "MARIADB_DATABASE", "dbstudio_test"),
        &env_val(&env, "MARIADB_USER", "dbstudio"),
        &env_val(&env, "MARIADB_PASSWORD", ""),
    );
    let r = db_core::test_connection(&mariadb).await.expect("mariadb test_connection");
    assert!(r.ok && !r.version.is_empty());
    let q = db_core::execute_query(&mariadb, "SELECT 1 AS n, 'mariadb' AS engine", 10)
        .await
        .expect("mariadb query");
    assert_eq!(q.row_count, 1);
    let _ = db_core::list_tables(&mariadb, "dbstudio_test", 100).await.expect("mariadb list_tables");

    // 6. SQL Server
    let mssql = make_profile(
        "sqlserver-test",
        DatabaseEngine::Sqlserver,
        "127.0.0.1",
        env_val(&env, "SQLSERVER_PORT", "21433").parse().unwrap(),
        "master",
        "sa",
        &env_val(&env, "SQLSERVER_SA_PASSWORD", ""),
    );
    let r = db_core::test_connection(&mssql).await.expect("sqlserver test_connection");
    assert!(r.version.contains("SQL Server"), "unexpected mssql version: {}", r.version);
    let schemas = db_core::list_schemas(&mssql).await.expect("sqlserver list_schemas");
    assert!(schemas.iter().any(|s| s == "dbo"));
    let q = db_core::execute_query(&mssql, "SELECT 1 AS n, 'mssql' AS engine", 10)
        .await
        .expect("sqlserver query");
    assert_eq!(q.row_count, 1);
    let _ = db_core::list_tables(&mssql, "dbo", 100).await.expect("sqlserver list_tables");

    // 7. MongoDB
    let mongo = make_profile(
        "mongodb-test",
        DatabaseEngine::Mongodb,
        "127.0.0.1",
        env_val(&env, "MONGODB_PORT", "27018").parse().unwrap(),
        &env_val(&env, "MONGODB_DATABASE", "dbstudio_test"),
        &env_val(&env, "MONGODB_ROOT_USER", "dbstudio"),
        &env_val(&env, "MONGODB_ROOT_PASSWORD", ""),
    );
    let r = db_core::test_connection(&mongo).await.expect("mongodb test_connection");
    assert!(r.version.contains("MongoDB"), "unexpected mongo version: {}", r.version);
    let dbs = db_core::list_schemas(&mongo).await.expect("mongodb list_databases");
    assert!(!dbs.is_empty());
    let q = db_core::execute_query(&mongo, r#"{"ping": 1}"#, 10)
        .await
        .expect("mongodb ping command");
    assert_eq!(q.row_count, 1);
    let _ = db_core::list_tables(&mongo, "dbstudio_test", 100).await.expect("mongodb list_tables");

    // 8. Oracle 26ai Free (pure-Rust thin mode via oracle-rs, zero Instant Client!)
    let oracle = make_profile(
        "oracle-test",
        DatabaseEngine::Oracle,
        "127.0.0.1",
        21521,
        "FREEPDB1",
        "system",
        &env_val(&env, "ORACLE_PASSWORD", ""),
    );
    let r = db_core::test_connection(&oracle).await.expect("oracle pure-rust thin test_connection");
    assert!(r.version.contains("Oracle"), "unexpected oracle version: {}", r.version);
    let schemas = db_core::list_schemas(&oracle).await.expect("oracle list_schemas");
    assert!(!schemas.is_empty());
    let _ = db_core::list_tables(&oracle, "SYSTEM", 50).await.expect("oracle list_tables");
    let q = db_core::execute_query(&oracle, "SELECT 1 AS n FROM dual", 10)
        .await
        .expect("oracle query");
    assert_eq!(q.row_count, 1);
}
