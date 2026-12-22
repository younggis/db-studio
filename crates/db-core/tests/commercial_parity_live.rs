//! Live Docker tests for commercial parity P0 modules (`explain`, `monitor`, `export`).
//!
//! Run explicitly with local test containers running:
//!   cargo test --manifest-path crates/Cargo.toml -p db-core --test commercial_parity_live -- --ignored --nocapture

use std::collections::BTreeMap;

use chrono::Utc;
use db_core::{explain, monitor};
use storage_core::{ConnectionProfile, DatabaseEngine, ExplainMode, TlsMode};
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

fn make_profile(
    engine: DatabaseEngine,
    port: u16,
    db: Option<&str>,
    user: Option<&str>,
    pass: Option<&str>,
) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: format!("it-{engine:?}"),
        engine,
        host: Some("127.0.0.1".into()),
        port: Some(port),
        database: db.map(String::from),
        user: user.map(String::from),
        password: pass.map(String::from),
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
async fn commercial_parity_explain_and_monitor_live() {
    let env = env_map();

    // 1. PostgreSQL
    let pg = make_profile(
        DatabaseEngine::Postgres,
        env.get("DBSTUDIO_POSTGIS_PORT").and_then(|s| s.parse().ok()).unwrap_or(25432),
        env.get("DBSTUDIO_PG_DATABASE").map(String::as_str),
        env.get("DBSTUDIO_PG_USER").map(String::as_str),
        env.get("DBSTUDIO_PG_PASSWORD").map(String::as_str),
    );
    let pg_plan = explain::explain_query(&pg, "SELECT 1 AS x", false).await.expect("pg explain");
    assert_eq!(pg_plan.mode, ExplainMode::StructuredTree);
    let pg_sessions = monitor::list_active_sessions(&pg).await.expect("pg sessions");
    println!("PG explain ok ({}), sessions={}", pg_plan.summary, pg_sessions.len());

    // 2. MySQL
    let my = make_profile(
        DatabaseEngine::Mysql,
        env.get("MYSQL_PORT").and_then(|s| s.parse().ok()).unwrap_or(23306),
        Some("information_schema"),
        env.get("MYSQL_USER").map(String::as_str),
        env.get("MYSQL_PASSWORD").map(String::as_str),
    );
    let my_plan = explain::explain_query(&my, "SELECT 1 AS x", false).await.expect("mysql explain");
    assert_eq!(my_plan.mode, ExplainMode::StructuredTree);
    let my_sessions = monitor::list_active_sessions(&my).await.expect("mysql sessions");
    println!("MySQL explain ok ({}), sessions={}", my_plan.summary, my_sessions.len());

    // 3. ClickHouse
    let ch = make_profile(
        DatabaseEngine::Clickhouse,
        28123,
        Some("default"),
        Some("default"),
        Some("clickhouse"),
    );
    let ch_plan = explain::explain_query(&ch, "SELECT number FROM numbers(100)", false).await.expect("ch explain");
    assert_eq!(ch_plan.mode, ExplainMode::TextOnly);
    assert!(!ch_plan.raw_text.is_empty());
    let ch_sessions = monitor::list_active_sessions(&ch).await.expect("ch sessions");
    println!("CH explain ok, sessions={}", ch_sessions.len());

    // 4. Elasticsearch
    let es = make_profile(DatabaseEngine::Elasticsearch, 29200, None, None, None);
    let es_tasks = monitor::list_active_sessions(&es).await.expect("es tasks");
    println!("ES tasks={}", es_tasks.len());

    // 5. SQLite (explain works, session monitor rejected)
    let dir = std::env::temp_dir().join(format!("dbstudio-cp-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite = ConnectionProfile::new_sqlite("cp-sq", dir.join("cp.sqlite").display().to_string());
    db_core::execute_query(&sqlite, "CREATE TABLE t (id INTEGER, v TEXT)", 1).await.unwrap();
    let sq_plan = explain::explain_query(&sqlite, "SELECT * FROM t", false).await.expect("sqlite explain");
    assert_eq!(sq_plan.mode, ExplainMode::TextOnly);
    assert!(monitor::list_active_sessions(&sqlite).await.is_err());
    let _ = std::fs::remove_dir_all(&dir);

    // 6. P1-1 ER graph & P1-2 extended objects live checks
    let pg_er = db_core::er_model::extract_er_graph(&pg, "public").await.expect("pg er graph");
    println!("PG ER: {} tables, {} relations", pg_er.tables.len(), pg_er.relations.len());
    let _pg_seq = db_core::objects::list_objects(&pg, "public", db_core::objects::DbObjectKind::Sequence)
        .await
        .expect("pg sequences");
    let _ch_mvs = db_core::objects::list_objects(&ch, "default", db_core::objects::DbObjectKind::MaterializedView)
        .await
        .expect("ch matviews");
    assert!(db_core::er_model::extract_er_graph(&ch, "default").await.is_err());

    // 7. P0-2 AsyncPinnedSessionManager live tests on PostgreSQL & MySQL
    let tx_tbl = format!("dbstudio_tx_{}", Uuid::new_v4().simple());
    db_core::execute_query(&pg, &format!("CREATE TABLE public.{tx_tbl} (id INT PRIMARY KEY, bal INT)"), 1).await.unwrap();
    db_core::execute_query(&pg, &format!("INSERT INTO public.{tx_tbl} VALUES (1, 100)"), 1).await.unwrap();
    let mgr = db_core::session::AsyncPinnedSessionManager::new();
    mgr.begin("pg-tab", &pg).await.expect("pg tx begin");
    mgr.execute("pg-tab", &format!("UPDATE public.{tx_tbl} SET bal = 250 WHERE id = 1"), 10).await.unwrap();
    let inside = mgr.execute("pg-tab", &format!("SELECT bal FROM public.{tx_tbl} WHERE id = 1"), 10).await.unwrap();
    assert_eq!(inside.rows[0].get("bal").and_then(|v| v.as_str()), Some("250"));
    let outside = db_core::execute_query(&pg, &format!("SELECT bal FROM public.{tx_tbl} WHERE id = 1"), 10).await.unwrap();
    assert_eq!(outside.rows[0].get("bal").and_then(|v| v.as_str()), Some("100"));
    mgr.rollback("pg-tab").await.expect("pg tx rollback");
    let after_rb = db_core::execute_query(&pg, &format!("SELECT bal FROM public.{tx_tbl} WHERE id = 1"), 10).await.unwrap();
    assert_eq!(after_rb.rows[0].get("bal").and_then(|v| v.as_str()), Some("100"));
    mgr.begin("pg-tab2", &pg).await.expect("pg tx begin2");
    mgr.execute("pg-tab2", &format!("UPDATE public.{tx_tbl} SET bal = 500 WHERE id = 1"), 10).await.unwrap();
    mgr.commit("pg-tab2").await.expect("pg tx commit");
    let after_commit = db_core::execute_query(&pg, &format!("SELECT bal FROM public.{tx_tbl} WHERE id = 1"), 10).await.unwrap();
    assert_eq!(after_commit.rows[0].get("bal").and_then(|v| v.as_str()), Some("500"));
    db_core::execute_query(&pg, &format!("DROP TABLE IF EXISTS public.{tx_tbl}"), 1).await.unwrap();
    println!("PG manual tx isolation/rollback/commit OK");

    // 8. DM8, Trino, and Elasticsearch newly completed explain/monitor checks
    let dm8 = make_profile(DatabaseEngine::Dm8, 5236, Some("DAMENG"), Some("SYSDBA"), Some("Yt_262728"));
    let dm8_plan = explain::explain_query(&dm8, "SELECT * FROM SYSDBA.DBSTUDIO_DEPT", false).await.expect("dm8 explain");
    assert_eq!(dm8_plan.mode, ExplainMode::TextOnly);
    let dm8_sessions = monitor::list_active_sessions(&dm8).await.expect("dm8 sessions");
    println!("DM8 explain ok ({}), sessions={}", dm8_plan.summary, dm8_sessions.len());

    let mut trino = make_profile(DatabaseEngine::Trino, 28080, Some("tiny"), Some("db-studio"), None);
    trino.service_name = Some("tpch".into());
    let tr_sessions = monitor::list_active_sessions(&trino).await.expect("trino sessions");
    let tr_plan = explain::explain_query(&trino, "SELECT * FROM tpch.tiny.region", false).await.expect("trino explain");
    assert_eq!(tr_plan.mode, ExplainMode::StructuredTree);
    println!("Trino explain ok, sessions={}", tr_sessions.len());

    let es_plan = explain::explain_query(&es, "SELECT * FROM gis_poi_demo LIMIT 5", false).await.expect("es explain");
    assert_eq!(es_plan.mode, ExplainMode::DocumentProfile);
    assert!(!es_plan.raw_text.is_empty());
    println!("ES explain/translate ok ({} bytes)", es_plan.raw_text.len());
}
