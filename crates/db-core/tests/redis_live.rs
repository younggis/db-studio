//! Live Docker integration tests for Redis support & common capability invariants.
//!
//! Start the local container first:
//!   docker compose -f docker/compose.yaml --profile redis up -d redis --wait
//! Run with:
//!   cargo test --manifest-path crates/Cargo.toml -p db-core --test redis_live -- --ignored --nocapture

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use chrono::Utc;
use db_core::redis::{classify_redis_command_risk, execute_batch, split_redis_commands, RedisCommandRisk};
use db_core::{
    er_model, explain, export, list_columns, list_schemas, list_tables, migrate_table, monitor,
    rbac, session::PinnedSessionManager, sync_table, test_connection, DbError,
};
use storage_core::{ConnectionProfile, DatabaseEngine, ExplainMode, RbacSupportLevel, RowCountMode, TlsMode};
use uuid::Uuid;

fn env_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for path in ["docker/.env", "../docker/.env", "../../docker/.env", "../../../docker/.env"] {
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                let text = line.trim();
                if text.is_empty() || text.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = text.split_once('=') {
                    let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                    map.insert(k.trim().to_string(), val);
                }
            }
            break;
        }
    }
    map
}

fn redis_config() -> (u16, String) {
    let env = env_map();
    let port = std::env::var("REDIS_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .or_else(|| env.get("REDIS_PORT").and_then(|s| s.parse::<u16>().ok()))
        .unwrap_or(26379);
    let password = std::env::var("REDIS_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| env.get("REDIS_PASSWORD").cloned().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "dbstudio_redis_test".to_string());
    (port, password)
}

fn make_redis_profile(port: u16, password: Option<String>, database: Option<String>, uri: Option<String>) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: "redis-live".into(),
        engine: DatabaseEngine::Redis,
        host: Some("127.0.0.1".into()),
        port: Some(port),
        database,
        user: None,
        password,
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

async fn cleanup_prefix(profile: &ConnectionProfile, prefix: &str) {
    for db in [0, 1] {
        let mut cursor = "0".to_string();
        loop {
            let script = format!("SELECT {db}\nSCAN {cursor} MATCH {prefix}:* COUNT 500");
            let Ok(scan) = db_core::execute_query(profile, &script, 1000).await else {
                break;
            };
            let next_cursor = scan
                .rows
                .first()
                .and_then(|r| r.get("cursor"))
                .and_then(|v| v.as_str())
                .unwrap_or("0")
                .to_string();
            let keys: Vec<String> = scan
                .rows
                .iter()
                .filter_map(|r| r.get("item").and_then(|v| v.as_str()))
                .filter(|k| k.starts_with(&format!("{prefix}:")))
                .map(|k| format!("\"{}\"", k.replace('\\', "\\\\").replace('"', "\\\"")))
                .collect();
            if !keys.is_empty() {
                let del_script = format!("SELECT {db}\nUNLINK {}", keys.join(" "));
                let _ = db_core::execute_query(profile, &del_script, 10).await;
            }
            if next_cursor == "0" || next_cursor.is_empty() {
                break;
            }
            cursor = next_cursor;
        }
    }
}

#[tokio::test]
#[ignore]
async fn redis_live_end_to_end_and_common_capabilities() {
    let (port, password) = redis_config();
    let prefix = format!("dbstudio_it_{}", Uuid::new_v4().simple());
    let profile = make_redis_profile(port, Some(password.clone()), Some("0".into()), None);

    let outcome = run_suite(&profile, port, &password, &prefix).await;
    cleanup_prefix(&profile, &prefix).await;
    outcome.expect("redis live suite");
}

async fn run_suite(
    profile: &ConnectionProfile,
    port: u16,
    password: &str,
    prefix: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // 1. Connection & Auth cases
    let tested = test_connection(profile).await?;
    assert!(tested.ok);
    assert!(tested.version.to_ascii_lowercase().contains("redis"));
    assert_eq!(profile.endpoint_label(), format!("127.0.0.1:{port}/0"));

    let wrong_pass = make_redis_profile(port, Some(format!("{password}-wrong")), Some("0".into()), None);
    let err_wrong = test_connection(&wrong_pass).await.expect_err("wrong password must fail");
    assert!(
        err_wrong.to_string().to_ascii_uppercase().contains("WRONGPASS")
            || err_wrong.to_string().to_ascii_uppercase().contains("AUTH"),
        "unexpected wrong-pass error: {err_wrong}"
    );

    let no_pass = make_redis_profile(port, None, Some("0".into()), None);
    let err_noauth = test_connection(&no_pass).await.expect_err("missing password must fail");
    assert!(
        err_noauth.to_string().to_ascii_uppercase().contains("NOAUTH")
            || err_noauth.to_string().to_ascii_uppercase().contains("AUTH"),
        "unexpected no-auth error: {err_noauth}"
    );

    let uri_profile = make_redis_profile(
        port,
        None,
        None,
        Some(format!("redis://:{password}@127.0.0.1:{port}/0")),
    );
    let uri_tested = test_connection(&uri_profile).await?;
    assert!(uri_tested.ok);

    // 2. Logical DB listing & db0/db1 isolation
    let schemas = list_schemas(profile).await?;
    assert!(schemas.iter().any(|s| s == "db0") && schemas.iter().any(|s| s == "db15"));

    let k_db0 = format!("{prefix}:iso_db0");
    let k_db1 = format!("{prefix}:iso_db1");
    db_core::execute_query(profile, &format!("SELECT 0\nSET {k_db0} \"v0\""), 10).await?;
    db_core::execute_query(profile, &format!("SELECT 1\nSET {k_db1} \"v1\""), 10).await?;

    let db0_tables = list_tables(profile, "db0", 1000).await?;
    assert!(db0_tables.iter().any(|t| t.name == k_db0));
    assert!(!db0_tables.iter().any(|t| t.name == k_db1));

    let db1_tables = list_tables(profile, "db1", 1000).await?;
    assert!(db1_tables.iter().any(|t| t.name == k_db1));
    assert!(!db1_tables.iter().any(|t| t.name == k_db0));

    // 3. Non-blocking SCAN pagination across >100 keys + TYPE/TTL + expired key skip
    let mut seed_cmds = vec!["SELECT 0".to_string()];
    let mut expected_keys = Vec::with_capacity(120);
    for i in 1..=120 {
        let k = format!("{prefix}:scan_{i:03}");
        seed_cmds.push(format!("SET {k} \"val-{i}\""));
        expected_keys.push(k);
    }
    let expired_key = format!("{prefix}:ephemeral");
    seed_cmds.push(format!("SET {expired_key} \"bye\" PX 80"));
    execute_batch(profile, &seed_cmds.join("\n"), 100).await?;

    tokio::time::sleep(Duration::from_millis(140)).await;

    let scanned = list_tables(profile, "db0", 1000).await?;
    let mut seen = HashSet::new();
    for t in &scanned {
        assert!(seen.insert(t.name.clone()), "duplicate key returned by list_tables: {}", t.name);
    }
    for k in &expected_keys {
        let info = scanned.iter().find(|t| &t.name == k).expect("expected scanned key");
        assert_eq!(info.table_type, "string");
    }
    assert!(!seen.contains(&expired_key), "expired key must be skipped");

    // 4. Core data types & commands + key metadata inspection
    let k_str = format!("{prefix}:str");
    let k_hash = format!("{prefix}:hash");
    let k_list = format!("{prefix}:list");
    let k_set = format!("{prefix}:set");
    let k_zset = format!("{prefix}:zset");
    let k_stream = format!("{prefix}:stream");

    let setup = [
        "SELECT 0".to_string(),
        format!("SET {k_str} \"hello;world\""),
        format!("HSET {k_hash} f1 v1 f2 v2"),
        format!("LPUSH {k_list} a b c"),
        format!("SADD {k_set} m1 m2 m3"),
        format!("ZADD {k_zset} 1.5 alpha 2.5 beta"),
        format!("XADD {k_stream} * event login user alice"),
        format!("EXPIRE {k_str} 120"),
    ]
    .join("\n");
    execute_batch(profile, &setup, 100).await?;

    let str_res = db_core::execute_query(profile, &format!("SELECT 0\nGET {k_str}"), 10).await?;
    assert_eq!(str_res.rows[0].get("result").and_then(|v| v.as_str()), Some("hello;world"));

    let ttl_res = db_core::execute_query(profile, &format!("SELECT 0\nTTL {k_str}"), 10).await?;
    assert!(ttl_res.rows[0].get("result").and_then(|v| v.as_i64()).unwrap_or(0) > 0);

    let hash_res = db_core::execute_query(profile, &format!("SELECT 0\nHGETALL {k_hash}"), 50).await?;
    assert_eq!(hash_res.columns, vec!["field", "value"]);
    assert_eq!(hash_res.rows.len(), 2);

    let hscan_res = db_core::execute_query(profile, &format!("SELECT 0\nHSCAN {k_hash} 0 COUNT 10"), 50).await?;
    assert!(!hscan_res.rows.is_empty());

    let list_res = db_core::execute_query(profile, &format!("SELECT 0\nLRANGE {k_list} 0 -1"), 50).await?;
    assert_eq!(list_res.rows.len(), 3);

    let sscan_res = db_core::execute_query(profile, &format!("SELECT 0\nSSCAN {k_set} 0 COUNT 10"), 50).await?;
    assert!(!sscan_res.rows.is_empty());

    let smembers_res = db_core::execute_query(profile, &format!("SELECT 0\nSMEMBERS {k_set}"), 50).await?;
    assert_eq!(smembers_res.rows.len(), 3);

    let zset_res = db_core::execute_query(profile, &format!("SELECT 0\nZRANGE {k_zset} 0 -1 WITHSCORES"), 50).await?;
    assert_eq!(zset_res.columns, vec!["member", "score"]);
    assert_eq!(zset_res.rows.len(), 2);

    let stream_res = db_core::execute_query(profile, &format!("SELECT 0\nXRANGE {k_stream} - + COUNT 10"), 50).await?;
    assert_eq!(stream_res.rows.len(), 1);

    let cols = list_columns(profile, "db0", &k_hash).await?;
    assert!(!cols.is_empty(), "list_columns must return Redis key metadata");

    db_core::execute_query(profile, &format!("SELECT 0\nDEL {k_list}"), 10).await?;
    db_core::execute_query(profile, &format!("SELECT 0\nUNLINK {k_set}"), 10).await?;
    let exists_res = db_core::execute_query(profile, &format!("SELECT 0\nEXISTS {k_list} {k_set}"), 10).await?;
    assert_eq!(exists_res.rows[0].get("result").and_then(|v| v.as_i64()), Some(0));

    let info_res = db_core::execute_query(profile, "INFO server", 200).await?;
    assert_eq!(info_res.columns, vec!["section", "key", "value"]);
    assert!(info_res.rows.iter().any(|r| r.get("key").and_then(|v| v.as_str()) == Some("redis_version")));

    let dbsize_res = db_core::execute_query(profile, "SELECT 0\nDBSIZE", 10).await?;
    assert!(dbsize_res.rows[0].get("result").and_then(|v| v.as_i64()).unwrap_or(0) >= 120);

    // 5. Multi-command single-socket batch + tokenizer invariants
    let k_batch = format!("{prefix}:batch_q");
    let batch_script = [
        "# leading comment",
        "-- sql comment",
        "// slash comment",
        "SELECT 1",
        &format!("SET {k_batch} \"val; with #spaces\""),
        &format!("GET {k_batch}"),
    ]
    .join("\n");
    let batch_items = execute_batch(profile, &batch_script, 100).await?;
    assert_eq!(batch_items.len(), 3);
    let last_qr = batch_items.last().unwrap().result.as_ref().map_err(|e| e.to_string())?;
    assert_eq!(last_qr.rows[0].get("result").and_then(|v| v.as_str()), Some("val; with #spaces"));

    let db1_after_batch = list_tables(profile, "db1", 1000).await?;
    assert!(db1_after_batch.iter().any(|t| t.name == k_batch));

    assert!(split_redis_commands("SET k \"unclosed").is_err());

    // 6. Common capabilities & monitor invariants
    let sessions = monitor::list_active_sessions(profile).await?;
    assert!(!sessions.is_empty(), "Redis CLIENT LIST must populate monitor::list_active_sessions");

    let caps = DatabaseEngine::Redis.capabilities();
    assert!(!caps.supports_sql);
    assert!(caps.supports_dsl);
    assert!(!caps.supports_row_edit);
    assert!(!caps.supports_ddl_designer);
    assert!(!caps.supports_backup_sql);
    assert!(!caps.supports_schema_sync);
    assert!(!caps.supports_data_sync);
    assert_eq!(caps.row_count_mode, RowCountMode::HasMoreOnly);

    let comm = DatabaseEngine::Redis.commercial_capabilities();
    assert_eq!(comm.explain_mode, ExplainMode::None);
    assert!(!comm.supports_manual_tx);
    assert!(comm.supports_session_monitor);
    assert!(comm.supports_kill_query);
    assert!(!comm.supports_sql_insert_export);
    assert!(!comm.supports_foreign_keys);
    assert_eq!(comm.rbac_level, RbacSupportLevel::ReadOnlyOrLimited);

    assert!(matches!(
        export::export_sql_inserts(DatabaseEngine::Redis, "db0", &k_hash, &hash_res, 50),
        Err(DbError::Unsupported(_))
    ));
    assert!(export::export_ndjson(&hash_res)?.contains("\"field\""));
    assert!(export::export_markdown(&hash_res).contains("| field | value |"));

    assert!(matches!(explain::explain_query(profile, "GET k", false).await, Err(DbError::Unsupported(_))));
    assert!(matches!(er_model::extract_er_graph(profile, "db0").await, Err(DbError::Unsupported(_))));
    let priv_diff = rbac::PrivilegeDiff {
        principal: "default".into(),
        schema: "db0".into(),
        table: k_str.clone(),
        grants: vec!["SELECT".into()],
        revokes: vec![],
    };
    assert!(matches!(rbac::build_grant_revoke_sql(DatabaseEngine::Redis, &priv_diff), Err(DbError::Unsupported(_))));

    let tx_mgr = PinnedSessionManager::new();
    assert!(matches!(tx_mgr.begin("tab-1", profile), Err(DbError::Unsupported(_))));

    assert!(matches!(
        migrate_table(profile, "db0", &k_str, profile, "db1", &format!("{prefix}:mig"), 10).await,
        Err(DbError::Unsupported(_))
    ));
    assert!(matches!(
        sync_table(profile, "db0", &k_str, profile, "db1", &format!("{prefix}:sync"), false, 10).await,
        Err(DbError::Unsupported(_))
    ));

    // Risk classification
    assert_eq!(classify_redis_command_risk("GET", &[]), RedisCommandRisk::ReadOnly);
    assert_eq!(classify_redis_command_risk("SCAN", &["0"]), RedisCommandRisk::ReadOnly);
    assert_eq!(classify_redis_command_risk("SET", &["k", "v"]), RedisCommandRisk::Write);
    assert_eq!(classify_redis_command_risk("EXPIRE", &["k", "60"]), RedisCommandRisk::Write);
    assert_eq!(classify_redis_command_risk("DEL", &["k"]), RedisCommandRisk::Destructive);
    assert_eq!(classify_redis_command_risk("FLUSHDB", &[]), RedisCommandRisk::Destructive);
    assert_eq!(classify_redis_command_risk("CONFIG", &["SET", "save", ""]), RedisCommandRisk::Destructive);

    Ok(())
}
