use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use db_core::backup;
use db_core::schema_diff;
use storage_core::{AutomationTask, BiChartConfig, ChartKind, ConnectionProfile, DatabaseEngine, LocalStore, TlsMode};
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

fn pg_profile(env: &BTreeMap<String, String>) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: "h-pg".into(),
        name: "h-pg".into(),
        engine: DatabaseEngine::Postgres,
        host: Some("127.0.0.1".into()),
        port: Some(env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432)),
        database: Some(env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
        user: Some(env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
        password: Some(env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default()),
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

fn mysql_profile(env: &BTreeMap<String, String>) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: "h-mysql".into(),
        name: "h-mysql".into(),
        engine: DatabaseEngine::Mysql,
        host: Some("127.0.0.1".into()),
        port: Some(env.get("MYSQL_PORT").and_then(|v| v.parse().ok()).unwrap_or(23306)),
        database: Some(env.get("MYSQL_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
        user: Some(env.get("MYSQL_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
        password: Some(env.get("MYSQL_PASSWORD").cloned().unwrap_or_default()),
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

fn value_i64(v: Option<&serde_json::Value>) -> Option<i64> {
    v.and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_u64().map(|n| n as i64))
            .or_else(|| v.as_f64().map(|n| n as i64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dbstudio-h-live-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[tokio::test]
async fn live_h01_backup_and_restore_postgres_and_sqlite() {
    let env = env_map();
    let pg = pg_profile(&env);
    let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.h_backup_child; DROP TABLE IF EXISTS public.h_backup_parent;", 1).await;
    db_core::execute_query(&pg, "CREATE TABLE public.h_backup_parent (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO public.h_backup_parent VALUES (1,'alpha'),(2,'beta');", 1).await.unwrap();
    db_core::execute_query(&pg, "CREATE TABLE public.h_backup_child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES public.h_backup_parent(id), amount NUMERIC(10,2)); INSERT INTO public.h_backup_child VALUES (10,1,12.50),(11,1,3.25),(12,2,99.00);", 1).await.unwrap();

    let file = temp_path("pg_backup.sql");
    let (tables, rows) = backup::backup_tables_to_file(
        &pg,
        "public",
        &["h_backup_parent".into(), "h_backup_child".into()],
        true,
        &file,
    )
    .await
    .expect("backup pg");
    assert_eq!(tables, 2);
    assert_eq!(rows, 5);
    let script = std::fs::read_to_string(&file).unwrap();
    assert!(script.contains("CREATE TABLE"));
    assert!(script.contains("INSERT INTO"));
    assert!(script.contains("FOREIGN KEY"));

    db_core::execute_query(&pg, "DROP TABLE public.h_backup_child; DROP TABLE public.h_backup_parent;", 1).await.unwrap();
    let executed = backup::restore_backup_script(&pg, "public", &script).await.expect("restore pg");
    assert!(executed >= 8, "executed={executed}");
    let verify = db_core::execute_query(
        &pg,
        "SELECT (SELECT COUNT(*) FROM public.h_backup_parent) AS p, (SELECT COUNT(*) FROM public.h_backup_child) AS c, (SELECT SUM(amount) FROM public.h_backup_child) AS s",
        1,
    )
    .await
    .unwrap();
    assert_eq!(verify.rows[0].get("p").and_then(|v| v.as_str()), Some("2"));
    assert_eq!(verify.rows[0].get("c").and_then(|v| v.as_str()), Some("3"));
    let fk = db_core::execute_query(
        &pg,
        "SELECT COUNT(*) AS n FROM information_schema.table_constraints WHERE table_schema='public' AND table_name='h_backup_child' AND constraint_type='FOREIGN KEY'",
        1,
    )
    .await
    .unwrap();
    assert_eq!(fk.rows[0].get("n").and_then(|v| v.as_str()), Some("1"));
    let _ = db_core::execute_query(&pg, "DROP TABLE public.h_backup_child; DROP TABLE public.h_backup_parent;", 1).await;

    // Spatial table backup/restore (PostGIS geometry column via ST_GeomFromEWKB).
    let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.h_backup_geom", 1).await;
    db_core::execute_query(
        &pg,
        "CREATE TABLE public.h_backup_geom (id INTEGER PRIMARY KEY, label TEXT, geom geometry(Point,4326)); \
         INSERT INTO public.h_backup_geom VALUES (1, '成都', ST_SetSRID(ST_MakePoint(104.06, 30.67), 4326));",
        1,
    ).await.unwrap();
    let geom_file = temp_path("pg_geom_backup.sql");
    backup::backup_tables_to_file(&pg, "public", &["h_backup_geom".into()], true, &geom_file).await.expect("backup spatial");
    db_core::execute_query(&pg, "DROP TABLE public.h_backup_geom", 1).await.unwrap();
    let gscript = std::fs::read_to_string(&geom_file).unwrap();
    backup::restore_backup_script(&pg, "public", &gscript).await.expect("restore spatial");
    let gv = db_core::execute_query(&pg, "SELECT ST_AsText(geom) AS wkt, label FROM public.h_backup_geom WHERE id=1", 1).await.unwrap();
    assert_eq!(gv.rows[0].get("wkt").and_then(|v| v.as_str()), Some("POINT(104.06 30.67)"));
    let _ = db_core::execute_query(&pg, "DROP TABLE public.h_backup_geom", 1).await;

    // SQLite backup/restore
    let sqlite_file = temp_path("backup.sqlite");
    let sqlite = ConnectionProfile::new_sqlite("h-sqlite", sqlite_file.display().to_string());
    backup::execute_sql_script(&sqlite, "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT); INSERT INTO notes VALUES (1,'one'),(2,'two');").await.unwrap();
    let sq_backup = sqlite_file.parent().unwrap().join("sq_backup.sql");
    let (_, rows) = backup::backup_tables_to_file(&sqlite, "main", &["notes".into()], true, &sq_backup).await.expect("backup sqlite");
    assert_eq!(rows, 2);
    db_core::execute_query(&sqlite, "DROP TABLE notes;", 1).await.unwrap();
    let script = std::fs::read_to_string(&sq_backup).unwrap();
    backup::restore_backup_script(&sqlite, "main", &script).await.expect("restore sqlite");
    let verify = db_core::execute_query(&sqlite, "SELECT COUNT(*) AS n FROM notes", 1).await.unwrap();
    assert_eq!(value_i64(verify.rows[0].get("n")), Some(2));
    let _ = std::fs::remove_dir_all(sqlite_file.parent().unwrap());
}

#[tokio::test]
async fn live_h02_data_sync_cross_database_replace_and_append() {
    let env = env_map();
    let pg = pg_profile(&env);
    let my = mysql_profile(&env);
    let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.h_sync_src", 1).await;
    let _ = db_core::execute_query(&my, "DROP TABLE IF EXISTS h_sync_dst", 1).await;
    db_core::execute_query(&pg, "CREATE TABLE public.h_sync_src (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO public.h_sync_src VALUES (1,'a'),(2,'b'),(3,'c'),(4,'d'),(5,'e');", 1).await.unwrap();

    // Creates missing target table and inserts 5 rows in 2-row batches.
    let n = db_core::sync_table(&pg, "public", "h_sync_src", &my, "dbstudio_test", "h_sync_dst", false, 2)
        .await
        .expect("sync creates target");
    assert_eq!(n, 5);
    let q = db_core::execute_query(&my, "SELECT COUNT(*) AS n FROM h_sync_dst", 1).await.unwrap();
    assert_eq!(value_i64(q.rows[0].get("n")), Some(5));

    // Replace mode clears old rows and writes current source rows exactly once.
    db_core::execute_query(&pg, "INSERT INTO public.h_sync_src VALUES (6,'f'),(7,'g');", 1).await.unwrap();
    let n = db_core::sync_table(&pg, "public", "h_sync_src", &my, "dbstudio_test", "h_sync_dst", true, 3)
        .await
        .expect("sync replace");
    assert_eq!(n, 7);
    let q = db_core::execute_query(&my, "SELECT COUNT(*) AS n, MAX(id) AS m FROM h_sync_dst", 1).await.unwrap();
    assert_eq!(value_i64(q.rows[0].get("n")), Some(7));

    // Append mode keeps existing 7 and adds 7 more.
    let n = db_core::sync_table(&pg, "public", "h_sync_src", &my, "dbstudio_test", "h_sync_dst", false, 4)
        .await
        .expect("sync append");
    assert_eq!(n, 7);
    let q = db_core::execute_query(&my, "SELECT COUNT(*) AS n FROM h_sync_dst", 1).await.unwrap();
    assert_eq!(value_i64(q.rows[0].get("n")), Some(14));

    let _ = db_core::execute_query(&pg, "DROP TABLE public.h_sync_src", 1).await;
    let _ = db_core::execute_query(&my, "DROP TABLE h_sync_dst", 1).await;
}

#[tokio::test]
async fn live_h03_schema_snapshot_diff_and_apply() {
    let env = env_map();
    let pg = pg_profile(&env);
    db_core::execute_query(
        &pg,
        "DROP SCHEMA IF EXISTS h_struct_src CASCADE; DROP SCHEMA IF EXISTS h_struct_dst CASCADE; CREATE SCHEMA h_struct_src; CREATE SCHEMA h_struct_dst;",
        1,
    )
    .await
    .unwrap();
    db_core::execute_query(&pg, "CREATE TABLE h_struct_src.parent (id INTEGER PRIMARY KEY, name TEXT); CREATE TABLE h_struct_src.child (id INTEGER PRIMARY KEY, note TEXT);", 1).await.unwrap();
    db_core::execute_query(&pg, "CREATE TABLE h_struct_dst.parent (id INTEGER PRIMARY KEY, name TEXT, obsolete TEXT); CREATE TABLE h_struct_dst.stale (id INTEGER);", 1).await.unwrap();

    let src = schema_diff::capture_schema_snapshot(&pg, "h_struct_src").await.expect("capture src");
    let dst = schema_diff::capture_schema_snapshot(&pg, "h_struct_dst").await.expect("capture dst");
    assert_eq!(src.len(), 2);
    assert_eq!(dst.len(), 2);
    let diffs = schema_diff::diff_tables_with_drops(DatabaseEngine::Postgres, &src, &dst, true);
    let kinds: Vec<&str> = diffs.iter().map(|d| d.kind.as_str()).collect();
    assert!(kinds.contains(&"add_table"), "kinds={kinds:?}");
    assert!(kinds.contains(&"drop_column"), "kinds={kinds:?}");
    assert!(kinds.contains(&"drop_table"), "kinds={kinds:?}");
    let ddl = diffs.iter().map(|d| d.ddl.clone()).collect::<Vec<_>>().join("\n");
    let executed = backup::restore_backup_script(&pg, "h_struct_dst", &ddl).await.expect("apply schema diff");
    assert_eq!(executed, diffs.len());
    let src2 = schema_diff::capture_schema_snapshot(&pg, "h_struct_src").await.unwrap();
    let dst2 = schema_diff::capture_schema_snapshot(&pg, "h_struct_dst").await.unwrap();
    let diffs2 = schema_diff::diff_tables_with_drops(DatabaseEngine::Postgres, &src2, &dst2, true);
    assert!(diffs2.is_empty(), "remaining diffs={diffs2:?}");
    let _ = db_core::execute_query(&pg, "DROP SCHEMA h_struct_src CASCADE; DROP SCHEMA h_struct_dst CASCADE;", 1).await;
}

#[tokio::test]
async fn live_h04_table_designer_multistatement_ddl_executes() {
    let env = env_map();
    let pg = pg_profile(&env);
    let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.h_designer_probe", 1).await;
    let ddl = "CREATE TABLE public.h_designer_probe (id INTEGER PRIMARY KEY, name VARCHAR(64));\nALTER TABLE public.h_designer_probe ADD COLUMN score INTEGER NOT NULL DEFAULT 0;\nCREATE INDEX idx_h_designer_probe_name ON public.h_designer_probe (name);";
    let n = backup::execute_sql_script(&pg, ddl).await.expect("execute multi DDL");
    assert_eq!(n, 3);
    let cols = db_core::list_columns(&pg, "public", "h_designer_probe").await.unwrap();
    let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"score"), "cols={names:?}");
    let idx = db_core::execute_query(&pg, "SELECT COUNT(*) AS n FROM pg_indexes WHERE schemaname='public' AND tablename='h_designer_probe' AND indexname='idx_h_designer_probe_name'", 1).await.unwrap();
    assert_eq!(idx.rows[0].get("n").and_then(|v| v.as_str()), Some("1"));
    let _ = db_core::execute_query(&pg, "DROP TABLE public.h_designer_probe", 1).await;
}

#[test]
fn live_h05_h06_storage_roundtrip_for_automations_and_bi_charts() {
    let dir = temp_path("store");
    let store = LocalStore::open(dir.clone()).expect("open local store");
    let now = Utc::now();
    let tasks = vec![AutomationTask {
        id: "auto-1".into(),
        name: "nightly".into(),
        task_kind: "sql".into(),
        schedule_cron: "*/15 * * * *".into(),
        payload_json: r#"{"connectionId":"c1","sql":"SELECT 1;"}"#.into(),
        enabled: true,
        last_run_at: Some(now),
        last_status: Some("成功：执行 1 条语句".into()),
    }];
    store.save_automations(&tasks).unwrap();
    let loaded_tasks = store.load_automations().unwrap();
    assert_eq!(loaded_tasks.len(), 1);
    assert_eq!(loaded_tasks[0].last_status.as_deref(), Some("成功：执行 1 条语句"));

    let kinds = [ChartKind::Bar, ChartKind::Line, ChartKind::Area, ChartKind::Scatter, ChartKind::Pie];
    let charts: Vec<BiChartConfig> = kinds.iter().enumerate().map(|(i, k)| BiChartConfig {
        id: format!("chart-{i}"),
        name: format!("chart {i}"),
        connection_id: "c1".into(),
        sql: "SELECT category, value FROM stats".into(),
        chart_kind: *k,
        x_column: "category".into(),
        y_column: "value".into(),
        aggregation: Some(if i % 2 == 0 { "求和 (SUM)".into() } else { "原始值".into() }),
        created_at: now,
    }).collect();
    store.save_bi_charts(&charts).unwrap();
    let loaded = store.load_bi_charts().unwrap();
    assert_eq!(loaded.len(), 5);
    assert_eq!(loaded[2].chart_kind, ChartKind::Area);
    assert_eq!(loaded[4].chart_kind, ChartKind::Pie);
    assert_eq!(loaded[0].aggregation.as_deref(), Some("求和 (SUM)"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn live_i10_sync_with_column_mapping_batch_progress_and_auto_create() {
    use std::sync::{Arc, Mutex};

    let env = env_map();
    let pg = pg_profile(&env);
    let my = mysql_profile(&env);
    let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.h_sync_map_src", 1).await;
    let _ = db_core::execute_query(&my, "DROP TABLE IF EXISTS h_sync_map_dst", 1).await;
    let _ = db_core::execute_query(&my, "DROP TABLE IF EXISTS h_sync_map_auto", 1).await;
    db_core::execute_query(
        &pg,
        "CREATE TABLE public.h_sync_map_src (id INTEGER PRIMARY KEY, full_name TEXT, extra TEXT); INSERT INTO public.h_sync_map_src VALUES (1,'alpha','x'),(2,'beta','y'),(3,'gamma','z'),(4,'delta','w'),(5,'epsilon','v');",
        1,
    )
    .await
    .unwrap();
    db_core::execute_query(&my, "CREATE TABLE h_sync_map_dst (code BIGINT PRIMARY KEY, display_name TEXT)", 1)
        .await
        .unwrap();

    let progress_log: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
    let plog = progress_log.clone();
    let mappings = vec![
        ("id".to_string(), "code".to_string()),
        ("full_name".to_string(), "display_name".to_string()),
    ];
    let n = db_core::sync_table_with(
        &pg,
        "public",
        "h_sync_map_src",
        &my,
        "dbstudio_test",
        "h_sync_map_dst",
        true,
        2,
        Some(&mappings),
        move |total| plog.lock().unwrap().push(total),
    )
    .await
    .expect("mapped sync into existing table");
    assert_eq!(n, 5);
    let log = progress_log.lock().unwrap().clone();
    assert_eq!(log, vec![2, 4, 5], "progress={log:?}");
    let q = db_core::execute_query(&my, "SELECT COUNT(*) AS n, MAX(code) AS m, MAX(display_name) AS d FROM h_sync_map_dst", 1)
        .await
        .unwrap();
    assert_eq!(value_i64(q.rows[0].get("n")), Some(5));
    assert_eq!(value_i64(q.rows[0].get("m")), Some(5));
    assert_eq!(q.rows[0].get("d").and_then(|v| v.as_str()), Some("gamma"));

    // Missing target table auto-created using mapped target column names.
    let mappings2 = vec![
        ("id".to_string(), "src_id".to_string()),
        ("full_name".to_string(), "label".to_string()),
    ];
    let n2 = db_core::sync_table_with(
        &pg,
        "public",
        "h_sync_map_src",
        &my,
        "dbstudio_test",
        "h_sync_map_auto",
        false,
        3,
        Some(&mappings2),
        |_| {},
    )
    .await
    .expect("mapped sync auto-create");
    assert_eq!(n2, 5);
    let cols = db_core::list_columns(&my, "dbstudio_test", "h_sync_map_auto").await.unwrap();
    let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"src_id") && names.contains(&"label"), "cols={names:?}");
    assert!(!names.contains(&"extra"));

    // Missing source mapping column is rejected before writing.
    let bad = vec![("nope".to_string(), "code".to_string())];
    let err = db_core::sync_table_with(
        &pg, "public", "h_sync_map_src", &my, "dbstudio_test", "h_sync_map_dst",
        true, 2, Some(&bad), |_| {},
    )
    .await
    .expect_err("invalid source mapping must fail");
    assert!(err.to_string().contains("nope"), "err={err}");

    let _ = db_core::execute_query(&pg, "DROP TABLE public.h_sync_map_src", 1).await;
    let _ = db_core::execute_query(&my, "DROP TABLE h_sync_map_dst", 1).await;
    let _ = db_core::execute_query(&my, "DROP TABLE h_sync_map_auto", 1).await;
}
