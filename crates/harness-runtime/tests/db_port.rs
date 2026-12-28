use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use harness_core::{
    Command, CommandEnvelope, Completeness, ErrorCode, HarnessError, InputRef, Limits, Permission,
    PlanDraft, ResourceKind, RunStatus, ScopeView, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::ports::{
    DatabasePort, DbColumnInfo, DbQueryBatch, DbStructuredQuery, DbTableDescription,
};
use harness_runtime::tools::db::register_db_tools;
use harness_runtime::{Grant, HarnessService, RunSnapshot, ToolRegistry};
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params_from_iter, Connection, OpenFlags};
use serde_json::{json, Value};
use uuid::Uuid;

const SECRET_PASSWORD: &str = "SUPER_SECRET_DB_PASSWORD_999";
const SECRET_HOST: &str = "secret-prod-db.internal";

struct InProcessSqlitePort {
    db_path: PathBuf,
    allowed_tables: BTreeSet<String>,
    batch_size: usize,
    /// Simulated host-side credential that must NEVER leak into snapshots, events, or artifacts.
    #[allow(dead_code)]
    secret_dsn: String,
    /// Optional hook to trigger cancellation after N streamed batches.
    cancel_after_batches: Option<usize>,
    batches_delivered: Arc<AtomicUsize>,
}

impl InProcessSqlitePort {
    fn new(db_path: PathBuf, allowed_tables: BTreeSet<String>) -> Self {
        Self {
            db_path,
            allowed_tables,
            batch_size: 8,
            secret_dsn: format!("postgres://admin:{SECRET_PASSWORD}@{SECRET_HOST}:5432/prod"),
            cancel_after_batches: None,
            batches_delivered: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn with_cancel_after_batches(mut self, n: usize) -> Self {
        self.cancel_after_batches = Some(n);
        self
    }

    fn validate_ident(ident: &str) -> Result<&str, HarnessError> {
        if ident.is_empty()
            || !ident.as_bytes()[0].is_ascii_alphabetic() && ident.as_bytes()[0] != b'_'
            || !ident
                .as_bytes()
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Invalid SQL identifier '{ident}'"),
            ));
        }
        Ok(ident)
    }

    fn check_allowed(&self, table: &str) -> Result<(), HarnessError> {
        Self::validate_ident(table)?;
        if !self.allowed_tables.contains(table) {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                format!("Table '{table}' is not in authorized allowlist"),
            ));
        }
        Ok(())
    }

    fn open_ro(&self) -> Result<Connection, HarnessError> {
        let conn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("SQLite open: {e}")))?;
        conn.execute_batch("PRAGMA query_only = ON;")
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("PRAGMA: {e}")))?;
        Ok(conn)
    }

    fn to_json(v: ValueRef<'_>) -> Value {
        match v {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(i) => Value::Number(i.into()),
            ValueRef::Real(f) => serde_json::Number::from_f64(f)
                .map(Value::Number)
                .unwrap_or(Value::Null),
            ValueRef::Text(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
            ValueRef::Blob(_) => Value::String("<blob>".into()),
        }
    }

    fn build_sql(query: &DbStructuredQuery, limit: Option<usize>) -> Result<(String, String, Vec<SqlValue>), HarnessError> {
        let table = Self::validate_ident(&query.table)?;
        let proj = if query.columns.is_empty() {
            "*".to_string()
        } else {
            let mut cols = Vec::new();
            for c in &query.columns {
                cols.push(format!("\"{}\"", Self::validate_ident(c)?));
            }
            cols.join(", ")
        };

        let mut preds = Vec::new();
        let mut params = Vec::new();
        for f in &query.filters {
            let col = Self::validate_ident(&f.column)?;
            match f.op.as_str() {
                "eq" => {
                    let val = f.value.as_ref().ok_or_else(|| {
                        HarnessError::new(ErrorCode::InvalidParams, "Missing filter value")
                    })?;
                    let sv = match val {
                        Value::String(s) => SqlValue::Text(s.clone()),
                        Value::Number(n) if n.is_i64() => SqlValue::Integer(n.as_i64().unwrap()),
                        Value::Number(n) if n.is_f64() => SqlValue::Real(n.as_f64().unwrap()),
                        _ => SqlValue::Null,
                    };
                    params.push(sv);
                    preds.push(format!("\"{col}\" = ?{}", params.len()));
                }
                "isNotNull" => preds.push(format!("\"{col}\" IS NOT NULL")),
                other => {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Unsupported op '{other}'"),
                    ));
                }
            }
        }
        let where_sql = if preds.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", preds.join(" AND "))
        };
        let limit_sql = limit.map(|l| format!(" LIMIT {l}")).unwrap_or_default();
        let select_sql = format!("SELECT {proj} FROM \"{table}\"{where_sql} ORDER BY \"id\" ASC{limit_sql}");
        let count_sql = format!("SELECT COUNT(*) FROM \"{table}\"{where_sql}");
        Ok((select_sql, count_sql, params))
    }
}

impl DatabasePort for InProcessSqlitePort {
    fn supports_streaming(&self, _connection_id: &str) -> bool {
        true
    }

    fn describe_table(
        &self,
        _owner: &str,
        connection_id: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<DbTableDescription, HarnessError> {
        self.check_allowed(table)?;
        let conn = self.open_ro()?;
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;
        let mut columns = Vec::new();
        while let Some(r) = rows
            .next()
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?
        {
            columns.push(DbColumnInfo {
                name: r.get(1).unwrap(),
                data_type: r.get(2).unwrap(),
                nullable: r.get::<_, i64>(3).unwrap() == 0,
                is_primary_key: r.get::<_, i64>(5).unwrap() > 0,
            });
        }
        Ok(DbTableDescription {
            connection_id: connection_id.to_string(),
            schema: schema.map(String::from),
            table: table.to_string(),
            columns,
        })
    }

    fn preview_query(
        &self,
        _owner: &str,
        query: &DbStructuredQuery,
        max_rows: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<DbQueryBatch, HarnessError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(HarnessError::new(ErrorCode::InvalidTransition, "Cancelled"));
        }
        self.check_allowed(&query.table)?;
        let (select_sql, count_sql, params) = Self::build_sql(query, Some(max_rows + 1))?;
        let conn = self.open_ro()?;
        let mut stmt = conn
            .prepare(&select_sql)
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;
        let columns: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let col_count = columns.len();
        let mut iter = stmt
            .query(params_from_iter(params.iter()))
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;
        let mut rows = Vec::new();
        while let Some(r) = iter
            .next()
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?
        {
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                vals.push(Self::to_json(r.get_ref(i).unwrap()));
            }
            rows.push(vals);
        }
        let truncated = rows.len() > max_rows;
        if truncated {
            rows.truncate(max_rows);
        }
        let total: i64 = conn
            .query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;

        Ok(DbQueryBatch {
            columns,
            rows,
            truncated,
            total_known: Some(total as u64),
            snapshot_consistent: true,
        })
    }

    fn stream_query(
        &self,
        _owner: &str,
        query: &DbStructuredQuery,
        cancel: Arc<AtomicBool>,
        on_batch: &mut dyn FnMut(&[String], &[Vec<Value>]) -> Result<(), HarnessError>,
    ) -> Result<u64, HarnessError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(HarnessError::new(ErrorCode::InvalidTransition, "Cancelled"));
        }
        self.check_allowed(&query.table)?;
        let (select_sql, _count_sql, params) = Self::build_sql(query, query.limit)?;
        let conn = self.open_ro()?;
        let mut stmt = conn
            .prepare(&select_sql)
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;
        let columns: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let col_count = columns.len();
        let mut iter = stmt
            .query(params_from_iter(params.iter()))
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?;

        let mut batch = Vec::with_capacity(self.batch_size);
        let mut total: u64 = 0;

        while let Some(r) = iter
            .next()
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, e.to_string()))?
        {
            if cancel.load(Ordering::SeqCst) {
                return Err(HarnessError::new(ErrorCode::InvalidTransition, "Cancelled"));
            }
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                vals.push(Self::to_json(r.get_ref(i).unwrap()));
            }
            batch.push(vals);
            total += 1;

            if batch.len() >= self.batch_size {
                on_batch(&columns, &batch)?;
                batch.clear();
                let delivered = self.batches_delivered.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_after_batches == Some(delivered) {
                    cancel.store(true, Ordering::SeqCst);
                }
                if cancel.load(Ordering::SeqCst) {
                    return Err(HarnessError::new(ErrorCode::InvalidTransition, "Cancelled"));
                }
            }
        }
        if !batch.is_empty() {
            if cancel.load(Ordering::SeqCst) {
                return Err(HarnessError::new(ErrorCode::InvalidTransition, "Cancelled"));
            }
            on_batch(&columns, &batch)?;
            self.batches_delivered.fetch_add(1, Ordering::SeqCst);
        }
        Ok(total)
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-db-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn create_sample_sqlite(dir: &PathBuf, row_count: usize) -> PathBuf {
    let db_path = dir.join("sample.sqlite");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE parcels (
            id INTEGER PRIMARY KEY,
            code TEXT NOT NULL,
            district TEXT NOT NULL,
            area REAL NOT NULL
        );
        CREATE TABLE private_audit (
            id INTEGER PRIMARY KEY,
            secret TEXT NOT NULL
        );
        INSERT INTO private_audit (id, secret) VALUES (1, 'classified');
        "#,
    )
    .unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for i in 1..=row_count {
        tx.execute(
            "INSERT INTO parcels (id, code, district, area) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![i as i64, format!("P-{i:04}"), "WestLake", 100.0 + i as f64],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    db_path
}

fn db_scope(with_feature: bool) -> ScopeView {
    let mut scope = ScopeView::empty("analyst", "ws-db", TaskMode::General);
    scope.permissions.insert(Permission::DbRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    if with_feature {
        scope.features.insert("db.read".into());
    }
    scope
}

fn db_grant(ws_root: PathBuf) -> Grant {
    Grant {
        owner: "analyst".into(),
        scope_id: "ws-db".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root],
        revoked: false,
    }
}

fn drive_with_approvals(svc: &HarnessService, run_id: &str, grant: &Grant) -> RunSnapshot {
    let mut snap = svc.snapshot(run_id, &grant.owner).unwrap();
    svc.dispatch(
        &grant.owner,
        CommandEnvelope {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: run_id.to_string(),
            expected_revision: snap.revision,
            command_id: format!("cmd-start-{run_id}"),
            command: Command::Start,
        },
    )
    .unwrap();

    let mut approval_num = 0;
    loop {
        snap = svc.run_until_wait(run_id, grant).unwrap();
        if snap.status == RunStatus::AwaitingApproval {
            let cp = snap.pending_checkpoint.as_ref().unwrap();
            approval_num += 1;
            svc.dispatch(
                &grant.owner,
                CommandEnvelope {
                    protocol_version: PROTOCOL_VERSION_V2,
                    run_id: run_id.to_string(),
                    expected_revision: snap.revision,
                    command_id: format!("cmd-approve-{run_id}-{approval_num}"),
                    command: Command::Approve {
                        checkpoint_id: cp.id.clone(),
                    },
                },
            )
            .unwrap();
        } else {
            return snap;
        }
    }
}

#[test]
fn t11_describe_full_query_export_and_no_credentials_leaked() {
    let data_root = temp_dir("full-data");
    let ws_root = temp_dir("full-ws");
    let db_path = create_sample_sqlite(&ws_root, 25);

    let port = Arc::new(InProcessSqlitePort::new(
        db_path,
        BTreeSet::from(["parcels".to_string()]),
    ));
    let mut reg = ToolRegistry::new();
    register_db_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default())
        .unwrap()
        .with_database(port);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![
            StepDraft {
                id: "describe".into(),
                tool: "db_describe_table".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({
                    "connectionId": "conn-sqlite-1",
                    "table": "parcels"
                }),
            },
            StepDraft {
                id: "query_full".into(),
                tool: "db_query".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({
                    "connectionId": "conn-sqlite-1",
                    "table": "parcels",
                    "columns": ["id", "code", "area"],
                    "mode": "full"
                }),
            },
            StepDraft {
                id: "export_csv".into(),
                tool: "db_export".into(),
                tool_version: 1,
                inputs: BTreeMap::from([(
                    "queryResult".into(),
                    vec![InputRef::StepOutput {
                        step_id: "query_full".into(),
                        port: "result".into(),
                    }],
                )]),
                params: json!({
                    "format": "csv",
                    "filename": "parcels.csv"
                }),
            },
        ],
    };

    let scope = db_scope(true);
    let grant = db_grant(ws_root.clone());
    let prepared = svc.prepare(&scope, &grant, draft, &BTreeMap::new()).unwrap();
    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);
    assert_eq!(final_snap.status, RunStatus::Succeeded);

    // Verify schema artifact
    let schema_res = final_snap
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::Table)
        .expect("schema artifact");
    assert_eq!(schema_res.metadata["columnCount"], 4);

    // Verify full QueryResult artifact
    let qr_res = final_snap
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::QueryResult)
        .expect("query result artifact");
    assert_eq!(qr_res.completeness, Completeness::Full);
    assert_eq!(qr_res.metadata["rowCount"], 25);
    assert_eq!(qr_res.metadata["truncated"], false);

    // Verify exported CSV file
    let csv_res = final_snap
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::File)
        .expect("exported csv artifact");
    assert_eq!(csv_res.metadata["rowCount"], 25);
    let (_, csv_path) = svc
        .open_artifact(&final_snap.run_id, &csv_res.id, &grant.owner)
        .unwrap();
    let csv_text = fs::read_to_string(&csv_path).unwrap();
    let lines: Vec<&str> = csv_text.lines().collect();
    assert_eq!(lines.len(), 26); // 1 header + 25 rows
    assert_eq!(lines[0], "id,code,area");

    // Verify NO credentials appear in snapshot or events
    let snap_json = serde_json::to_string(&final_snap).unwrap();
    let events = svc.events(&final_snap.run_id, &grant.owner, 0).unwrap();
    let events_json = serde_json::to_string(&events).unwrap();
    assert!(!snap_json.contains(SECRET_PASSWORD));
    assert!(!snap_json.contains(SECRET_HOST));
    assert!(!events_json.contains(SECRET_PASSWORD));
    assert!(!events_json.contains(SECRET_HOST));
    assert!(!csv_text.contains(SECRET_PASSWORD));

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t11_preview_truncated_sample_rejected_by_db_export() {
    let data_root = temp_dir("sample-data");
    let ws_root = temp_dir("sample-ws");
    let db_path = create_sample_sqlite(&ws_root, 25);

    let port = Arc::new(InProcessSqlitePort::new(
        db_path,
        BTreeSet::from(["parcels".to_string()]),
    ));
    let mut reg = ToolRegistry::new();
    register_db_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default())
        .unwrap()
        .with_database(port);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![
            StepDraft {
                id: "query_preview".into(),
                tool: "db_query".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({
                    "connectionId": "conn-sqlite-1",
                    "table": "parcels",
                    "limit": 5,
                    "mode": "preview"
                }),
            },
            StepDraft {
                id: "export_csv".into(),
                tool: "db_export".into(),
                tool_version: 1,
                inputs: BTreeMap::from([(
                    "queryResult".into(),
                    vec![InputRef::StepOutput {
                        step_id: "query_preview".into(),
                        port: "result".into(),
                    }],
                )]),
                params: json!({
                    "format": "csv"
                }),
            },
        ],
    };

    let scope = db_scope(true);
    let grant = db_grant(ws_root.clone());
    let prepared = svc.prepare(&scope, &grant, draft, &BTreeMap::new()).unwrap();
    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);

    // Preview step succeeded with Completeness::Sample
    let qr_res = final_snap
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::QueryResult)
        .expect("preview query result");
    assert_eq!(qr_res.completeness, Completeness::Sample);
    assert_eq!(qr_res.metadata["truncated"], true);
    assert_eq!(qr_res.metadata["rowCount"], 5);
    assert_eq!(qr_res.metadata["totalKnown"], 25);

    // Export step MUST fail with IncompleteInput
    assert_eq!(final_snap.status, RunStatus::Failed);
    let err = final_snap.error.as_ref().expect("export error");
    assert_eq!(err.code, ErrorCode::IncompleteInput);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t11_unauthorized_table_denied() {
    let data_root = temp_dir("unauth-data");
    let ws_root = temp_dir("unauth-ws");
    let db_path = create_sample_sqlite(&ws_root, 5);

    let port = Arc::new(InProcessSqlitePort::new(
        db_path,
        BTreeSet::from(["parcels".to_string()]),
    ));
    let mut reg = ToolRegistry::new();
    register_db_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default())
        .unwrap()
        .with_database(port);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![StepDraft {
            id: "query_secret".into(),
            tool: "db_query".into(),
            tool_version: 1,
            inputs: BTreeMap::new(),
            params: json!({
                "connectionId": "conn-sqlite-1",
                "table": "private_audit",
                "mode": "preview"
            }),
        }],
    };

    let scope = db_scope(true);
    let grant = db_grant(ws_root.clone());
    let prepared = svc.prepare(&scope, &grant, draft, &BTreeMap::new()).unwrap();
    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);
    assert_eq!(final_snap.status, RunStatus::Failed);
    let err = final_snap.error.as_ref().expect("scope denied error");
    assert_eq!(err.code, ErrorCode::ScopeDenied);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t11_missing_database_port_rejects_plan_and_execution() {
    let data_root = temp_dir("missing-port-data");
    let ws_root = temp_dir("missing-port-ws");

    let mut reg = ToolRegistry::new();
    register_db_tools(&mut reg).unwrap();
    // HarnessService WITHOUT .with_database(...)
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![StepDraft {
            id: "q1".into(),
            tool: "db_query".into(),
            tool_version: 1,
            inputs: BTreeMap::new(),
            params: json!({
                "connectionId": "conn-sqlite-1",
                "table": "parcels",
                "mode": "preview"
            }),
        }],
    };

    let grant = db_grant(ws_root.clone());

    // 1. Without "db.read" feature, prepare() rejects plan at compile time
    let scope_no_feat = db_scope(false);
    let err = svc
        .prepare(&scope_no_feat, &grant, draft.clone(), &BTreeMap::new())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ToolUnavailable);

    // 2. Even with "db.read" feature enabled, missing DatabasePort rejects execution with TOOL_UNAVAILABLE
    let scope_with_feat = db_scope(true);
    let prepared = svc
        .prepare(&scope_with_feat, &grant, draft, &BTreeMap::new())
        .unwrap();
    svc.dispatch(
        &grant.owner,
        CommandEnvelope {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: prepared.run_id.clone(),
            expected_revision: prepared.revision,
            command_id: "cmd-start-missing".into(),
            command: Command::Start,
        },
    )
    .unwrap();
    let step_err = svc.step_once(&prepared.run_id, &grant).unwrap_err();
    assert_eq!(step_err.code, ErrorCode::ToolUnavailable);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t11_cancellation_stops_streaming_early() {
    let data_root = temp_dir("cancel-data");
    let ws_root = temp_dir("cancel-ws");
    let db_path = create_sample_sqlite(&ws_root, 200);

    let port = Arc::new(
        InProcessSqlitePort::new(db_path, BTreeSet::from(["parcels".to_string()]))
            .with_cancel_after_batches(2),
    );
    let batches_delivered = port.batches_delivered.clone();

    let mut reg = ToolRegistry::new();
    register_db_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default())
        .unwrap()
        .with_database(port);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![StepDraft {
            id: "stream_big".into(),
            tool: "db_query".into(),
            tool_version: 1,
            inputs: BTreeMap::new(),
            params: json!({
                "connectionId": "conn-sqlite-1",
                "table": "parcels",
                "mode": "full"
            }),
        }],
    };

    let scope = db_scope(true);
    let grant = db_grant(ws_root.clone());
    let prepared = svc.prepare(&scope, &grant, draft, &BTreeMap::new()).unwrap();
    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);

    assert_eq!(final_snap.status, RunStatus::Cancelled);
    assert_eq!(batches_delivered.load(Ordering::SeqCst), 2);
    assert!(
        final_snap.resources.is_empty(),
        "Cancelled query must not commit partial staged output"
    );

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
