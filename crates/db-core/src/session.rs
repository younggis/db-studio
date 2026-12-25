//! Tab-pinned manual transaction session manager (P0-2).
//!
//! Enforces:
//! - Hard cap on simultaneous manual-transaction tabs (`MAX_MANUAL_TX_TABS = 8`)
//! - Uncommitted DML tracking and idle-transaction warning threshold (15 min)
//! - Explicit capability gating via `CommercialCapabilities::supports_manual_tx`

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::{DbError, QueryResult, Result};

pub const MAX_MANUAL_TX_TABS: usize = 8;
pub const IDLE_TX_WARN_THRESHOLD: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone)]
pub struct SessionStatus {
    pub tab_id: String,
    pub engine: DatabaseEngine,
    pub uncommitted_dml_count: usize,
    pub idle_seconds: u64,
    pub idle_warning: bool,
}

enum SessionBackend {
    Sqlite(Arc<Mutex<Connection>>),
}

struct PinnedSession {
    engine: DatabaseEngine,
    backend: SessionBackend,
    uncommitted_dml_count: usize,
    last_activity: Instant,
}

impl PinnedSession {
    fn status(&self, tab_id: &str) -> SessionStatus {
        let idle = self.last_activity.elapsed();
        SessionStatus {
            tab_id: tab_id.to_string(),
            engine: self.engine,
            uncommitted_dml_count: self.uncommitted_dml_count,
            idle_seconds: idle.as_secs(),
            idle_warning: self.uncommitted_dml_count > 0 && idle >= IDLE_TX_WARN_THRESHOLD,
        }
    }
}

fn is_dml_statement(sql: &str) -> bool {
    let first = sql
        .trim_start()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(first.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE")
}

/// Manages active manual-transaction sessions keyed by SQL editor `tab_id`.
#[derive(Default)]
pub struct PinnedSessionManager {
    sessions: Mutex<HashMap<String, PinnedSession>>,
}

impl PinnedSessionManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a manual transaction bound to `tab_id`.
    pub fn begin(&self, tab_id: &str, profile: &ConnectionProfile) -> Result<SessionStatus> {
        if !profile.engine.commercial_capabilities().supports_manual_tx {
            return Err(DbError::Unsupported(format!(
                "{} 不支持传统交互式手动事务",
                profile.engine.display_name()
            )));
        }
        let mut guard = self.sessions.lock().map_err(|_| DbError::Query("事务管理器锁异常".into()))?;
        if let Some(existing) = guard.get(tab_id) {
            return Ok(existing.status(tab_id));
        }
        if guard.len() >= MAX_MANUAL_TX_TABS {
            return Err(DbError::Query(format!(
                "同时开启手动事务的标签页已达上限（{MAX_MANUAL_TX_TABS}），请先提交或回滚已有事务"
            )));
        }

        let backend = match profile.engine {
            DatabaseEngine::Sqlite => {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                let conn = Connection::open(&path)?;
                conn.execute_batch("BEGIN;")?;
                SessionBackend::Sqlite(Arc::new(Mutex::new(conn)))
            }
            other => {
                return Err(DbError::Unsupported(format!(
                    "{} 长连接手动事务会话暂未启用（SQLite 已就绪）",
                    other.display_name()
                )));
            }
        };

        let session = PinnedSession {
            engine: profile.engine,
            backend,
            uncommitted_dml_count: 0,
            last_activity: Instant::now(),
        };
        let status = session.status(tab_id);
        guard.insert(tab_id.to_string(), session);
        Ok(status)
    }

    /// Executes a SQL statement inside an existing pinned transaction.
    pub fn execute(&self, tab_id: &str, sql: &str, max_rows: usize) -> Result<QueryResult> {
        let mut guard = self.sessions.lock().map_err(|_| DbError::Query("事务管理器锁异常".into()))?;
        let session = guard
            .get_mut(tab_id)
            .ok_or_else(|| DbError::Query(format!("标签页 {tab_id} 未开启手动事务")))?;
        let started = Instant::now();
        let trimmed = sql.trim();
        let result = match &session.backend {
            SessionBackend::Sqlite(conn_arc) => {
                let conn = conn_arc.lock().map_err(|_| DbError::Query("SQLite 会话锁异常".into()))?;
                if trimmed
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| w.eq_ignore_ascii_case("SELECT") || w.eq_ignore_ascii_case("WITH") || w.eq_ignore_ascii_case("PRAGMA"))
                {
                    let mut stmt = conn.prepare(trimmed)?;
                    let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
                    let columns = crate::unique_columns(col_names);
                    let mut rows_iter = stmt.query([])?;
                    let mut out_rows = Vec::new();
                    while let Some(row) = rows_iter.next()? {
                        if out_rows.len() >= max_rows {
                            break;
                        }
                        let mut map = serde_json::Map::new();
                        for (i, col) in columns.iter().enumerate() {
                            let val = match row.get_ref(i)? {
                                rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                                rusqlite::types::ValueRef::Integer(n) => serde_json::Value::from(n),
                                rusqlite::types::ValueRef::Real(f) => serde_json::Number::from_f64(f)
                                    .map(serde_json::Value::Number)
                                    .unwrap_or(serde_json::Value::Null),
                                rusqlite::types::ValueRef::Text(b) => {
                                    serde_json::Value::String(String::from_utf8_lossy(b).into_owned())
                                }
                                rusqlite::types::ValueRef::Blob(b) => {
                                    serde_json::Value::String(format!("<BLOB {} bytes>", b.len()))
                                }
                            };
                            map.insert(col.clone(), val);
                        }
                        out_rows.push(map);
                    }
                    let rc = out_rows.len();
                    QueryResult {
                        vector_columns: Vec::new(),
                        columns,
                        rows: out_rows,
                        row_count: rc,
                        duration_ms: started.elapsed().as_millis() as u64,
                        command: format!("SELECT {rc}"),
                        preview: None,
                        graph: None,
                    }
                } else {
                    let affected = conn.execute(trimmed, [])?;
                    QueryResult {
                        vector_columns: Vec::new(),
                        columns: Vec::new(),
                        rows: Vec::new(),
                        row_count: affected,
                        duration_ms: started.elapsed().as_millis() as u64,
                        command: format!("OK ({affected})"),
                        preview: None,
                        graph: None,
                    }
                }
            }
        };
        if is_dml_statement(trimmed) {
            session.uncommitted_dml_count += 1;
        }
        session.last_activity = Instant::now();
        Ok(result)
    }

    /// Commits and closes the pinned transaction for `tab_id`.
    pub fn commit(&self, tab_id: &str) -> Result<()> {
        let mut guard = self.sessions.lock().map_err(|_| DbError::Query("事务管理器锁异常".into()))?;
        let Some(session) = guard.remove(tab_id) else {
            return Ok(());
        };
        match session.backend {
            SessionBackend::Sqlite(conn_arc) => {
                let conn = conn_arc.lock().map_err(|_| DbError::Query("SQLite 会话锁异常".into()))?;
                conn.execute_batch("COMMIT;")?;
            }
        }
        Ok(())
    }

    /// Rolls back and closes the pinned transaction for `tab_id`.
    pub fn rollback(&self, tab_id: &str) -> Result<()> {
        let mut guard = self.sessions.lock().map_err(|_| DbError::Query("事务管理器锁异常".into()))?;
        let Some(session) = guard.remove(tab_id) else {
            return Ok(());
        };
        match session.backend {
            SessionBackend::Sqlite(conn_arc) => {
                let conn = conn_arc.lock().map_err(|_| DbError::Query("SQLite 会话锁异常".into()))?;
                conn.execute_batch("ROLLBACK;")?;
            }
        }
        Ok(())
    }

    pub fn active_status(&self, tab_id: &str) -> Option<SessionStatus> {
        self.sessions.lock().ok()?.get(tab_id).map(|s| s.status(tab_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn sqlite_manual_tx_isolates_rollbacks_and_commits() {
        let dir = std::env::temp_dir().join(format!("dbstudio-tx-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tx.sqlite");
        let profile = ConnectionProfile::new_sqlite("tx", file.display().to_string());

        let init = Connection::open(&file).unwrap();
        init.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY, bal INTEGER); INSERT INTO accounts VALUES (1, 100);").unwrap();
        drop(init);

        let mgr = PinnedSessionManager::new();
        mgr.begin("tab-1", &profile).unwrap();
        mgr.execute("tab-1", "UPDATE accounts SET bal = 250 WHERE id = 1", 10).unwrap();

        // Visible inside same transaction
        let inside = mgr.execute("tab-1", "SELECT bal FROM accounts WHERE id = 1", 10).unwrap();
        assert_eq!(inside.rows[0].get("bal").and_then(|v| v.as_i64()), Some(250));
        assert_eq!(mgr.active_status("tab-1").unwrap().uncommitted_dml_count, 1);

        // Invisible from separate connection before commit
        let other = Connection::open(&file).unwrap();
        let outside_bal: i64 = other.query_row("SELECT bal FROM accounts WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(outside_bal, 100);

        // Rollback restores original value
        mgr.rollback("tab-1").unwrap();
        let after_rb: i64 = other.query_row("SELECT bal FROM accounts WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(after_rb, 100);

        // Commit persists change
        mgr.begin("tab-2", &profile).unwrap();
        mgr.execute("tab-2", "UPDATE accounts SET bal = 500 WHERE id = 1", 10).unwrap();
        mgr.commit("tab-2").unwrap();
        let after_commit: i64 = other.query_row("SELECT bal FROM accounts WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(after_commit, 500);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_manual_tx_for_clickhouse_and_es() {
        let mgr = PinnedSessionManager::new();
        let mut p = ConnectionProfile::new_sqlite("ch", ":memory:");
        p.engine = DatabaseEngine::Clickhouse;
        assert!(mgr.begin("tab-ch", &p).is_err());
        p.engine = DatabaseEngine::Elasticsearch;
        assert!(mgr.begin("tab-es", &p).is_err());
        p.engine = DatabaseEngine::Redis;
        assert!(matches!(mgr.begin("tab-redis", &p), Err(DbError::Unsupported(_))));
    }
}

/// Async tab-pinned manual transaction session manager supporting PostgreSQL
/// (incl. Kingbase/openGauss), MySQL/MariaDB/TiDB, and SQLite.
enum AsyncSessionBackend {
    Postgres(tokio_postgres::Client),
    Mysql(mysql_async::Pool, mysql_async::Conn),
}

struct AsyncPinnedSession {
    engine: DatabaseEngine,
    backend: AsyncSessionBackend,
    uncommitted_dml_count: usize,
    last_activity: Instant,
}

impl AsyncPinnedSession {
    fn status(&self, tab_id: &str) -> SessionStatus {
        let idle = self.last_activity.elapsed();
        SessionStatus {
            tab_id: tab_id.to_string(),
            engine: self.engine,
            uncommitted_dml_count: self.uncommitted_dml_count,
            idle_seconds: idle.as_secs(),
            idle_warning: self.uncommitted_dml_count > 0 && idle >= IDLE_TX_WARN_THRESHOLD,
        }
    }
}

#[derive(Default)]
pub struct AsyncPinnedSessionManager {
    sessions: tokio::sync::Mutex<HashMap<String, AsyncPinnedSession>>,
}

impl AsyncPinnedSessionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn begin(&self, tab_id: &str, profile: &ConnectionProfile) -> Result<SessionStatus> {
        if !profile.engine.commercial_capabilities().supports_manual_tx {
            return Err(DbError::Unsupported(format!(
                "{} 不支持传统交互式手动事务",
                profile.engine.display_name()
            )));
        }
        let mut guard = self.sessions.lock().await;
        if let Some(existing) = guard.get(tab_id) {
            return Ok(existing.status(tab_id));
        }
        if guard.len() >= MAX_MANUAL_TX_TABS {
            return Err(DbError::Query(format!(
                "同时开启手动事务的标签页已达上限（{MAX_MANUAL_TX_TABS}）"
            )));
        }

        let backend = match profile.engine {
            DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
                let client = crate::postgres::connect_pg(profile).await?;
                client.batch_execute("BEGIN").await?;
                AsyncSessionBackend::Postgres(client)
            }
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
                let (pool, mut conn) = crate::mysql::connect_mysql(profile).await?;
                use mysql_async::prelude::Queryable;
                conn.query_drop("SET autocommit = 0")
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?;
                conn.query_drop("BEGIN")
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?;
                AsyncSessionBackend::Mysql(pool, conn)
            }
            other => {
                return Err(DbError::Unsupported(format!(
                    "{} 暂未接入异步长连接手动事务（SQLite 请使用 PinnedSessionManager）",
                    other.display_name()
                )));
            }
        };

        let session = AsyncPinnedSession {
            engine: profile.engine,
            backend,
            uncommitted_dml_count: 0,
            last_activity: Instant::now(),
        };
        let status = session.status(tab_id);
        guard.insert(tab_id.to_string(), session);
        Ok(status)
    }

    pub async fn execute(&self, tab_id: &str, sql: &str, max_rows: usize) -> Result<QueryResult> {
        let mut guard = self.sessions.lock().await;
        let session = guard
            .get_mut(tab_id)
            .ok_or_else(|| DbError::Query(format!("标签页 {tab_id} 未开启手动事务")))?;
        let started = Instant::now();
        let trimmed = sql.trim();

        let result = match &mut session.backend {
            AsyncSessionBackend::Postgres(client) => {
                let msgs = client.simple_query(trimmed).await?;
                let mut columns = Vec::new();
                let mut out_rows = Vec::new();
                let mut affected = 0usize;
                for m in msgs {
                    match m {
                        tokio_postgres::SimpleQueryMessage::Row(row) => {
                            if columns.is_empty() {
                                columns = crate::unique_columns(
                                    row.columns().iter().map(|c| c.name().to_string()).collect(),
                                );
                            }
                            if out_rows.len() < max_rows {
                                let mut map = serde_json::Map::new();
                                for (i, col) in columns.iter().enumerate() {
                                    let val = row
                                        .get(i)
                                        .map(|s| serde_json::Value::String(s.to_string()))
                                        .unwrap_or(serde_json::Value::Null);
                                    map.insert(col.clone(), val);
                                }
                                out_rows.push(map);
                            }
                        }
                        tokio_postgres::SimpleQueryMessage::CommandComplete(n) => {
                            affected = n as usize;
                        }
                        _ => {}
                    }
                }
                let rc = if columns.is_empty() { affected } else { out_rows.len() };
                QueryResult {
                    vector_columns: Vec::new(),
                    columns,
                    rows: out_rows,
                    row_count: rc,
                    duration_ms: started.elapsed().as_millis() as u64,
                    command: "OK".into(),
                    preview: None,
                    graph: None,
                }
            }
            AsyncSessionBackend::Mysql(_pool, conn) => {
                use mysql_async::prelude::Queryable;
                let mut res = conn
                    .query_iter(trimmed)
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?;
                let columns = crate::unique_columns(
                    res.columns()
                        .as_ref()
                        .map(|cols| cols.iter().map(|c| c.name_str().to_string()).collect())
                        .unwrap_or_default(),
                );
                let rows: Vec<mysql_async::Row> = res
                    .collect()
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?;
                let mut out_rows = Vec::with_capacity(rows.len().min(max_rows));
                for mut row in rows.into_iter().take(max_rows) {
                    let mut map = serde_json::Map::new();
                    for (i, col) in columns.iter().enumerate() {
                        let v: Option<String> = row.take_opt(i).and_then(|r| r.ok()).flatten();
                        map.insert(
                            col.clone(),
                            v.map(serde_json::Value::String).unwrap_or(serde_json::Value::Null),
                        );
                    }
                    out_rows.push(map);
                }
                let rc = out_rows.len();
                QueryResult {
                    vector_columns: Vec::new(),
                    columns,
                    rows: out_rows,
                    row_count: rc,
                    duration_ms: started.elapsed().as_millis() as u64,
                    command: "OK".into(),
                    preview: None,
                    graph: None,
                }
            }
        };

        if is_dml_statement(trimmed) {
            session.uncommitted_dml_count += 1;
        }
        session.last_activity = Instant::now();
        Ok(result)
    }

    pub async fn commit(&self, tab_id: &str) -> Result<()> {
        let mut guard = self.sessions.lock().await;
        let Some(session) = guard.remove(tab_id) else {
            return Ok(());
        };
        match session.backend {
            AsyncSessionBackend::Postgres(client) => {
                client.batch_execute("COMMIT").await?;
            }
            AsyncSessionBackend::Mysql(pool, mut conn) => {
                use mysql_async::prelude::Queryable;
                let res = conn.query_drop("COMMIT").await;
                drop(conn);
                let _ = pool.disconnect().await;
                res.map_err(|e| DbError::Query(e.to_string()))?;
            }
        }
        Ok(())
    }

    pub async fn rollback(&self, tab_id: &str) -> Result<()> {
        let mut guard = self.sessions.lock().await;
        let Some(session) = guard.remove(tab_id) else {
            return Ok(());
        };
        match session.backend {
            AsyncSessionBackend::Postgres(client) => {
                client.batch_execute("ROLLBACK").await?;
            }
            AsyncSessionBackend::Mysql(pool, mut conn) => {
                use mysql_async::prelude::Queryable;
                let res = conn.query_drop("ROLLBACK").await;
                drop(conn);
                let _ = pool.disconnect().await;
                res.map_err(|e| DbError::Query(e.to_string()))?;
            }
        }
        Ok(())
    }
}
