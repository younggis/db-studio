//! Live session monitoring & query cancellation / termination (P0-3).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::{execute_query, DbError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSession {
    pub id: String,
    pub user: String,
    pub host: String,
    pub database: String,
    pub state: String,
    pub duration_ms: Option<u64>,
    pub wait_event: Option<String>,
    pub query_text: String,
    pub can_cancel: bool,
    pub can_terminate: bool,
}

fn val_str(row: &serde_json::Map<String, Value>, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn val_u64(row: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    row.get(key).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok().map(|f| f.max(0.0) as u64)))
    })
}

/// Lists active sessions / running queries for supported database engines.
pub async fn list_active_sessions(profile: &ConnectionProfile) -> Result<Vec<ActiveSession>> {
    if !profile.engine.commercial_capabilities().supports_session_monitor {
        return Err(DbError::Unsupported(format!(
            "{} 不支持服务端会话监控",
            profile.engine.display_name()
        )));
    }

    match profile.engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            let sql = "SELECT pid::text AS id, COALESCE(usename, '') AS usr, \
                       COALESCE(client_addr::text, 'local') AS host, \
                       COALESCE(datname, '') AS db, COALESCE(state, 'unknown') AS state, \
                       GREATEST(0, COALESCE(EXTRACT(EPOCH FROM (clock_timestamp() - query_start)) * 1000, 0))::bigint AS duration_ms, \
                       COALESCE(wait_event_type || ':' || wait_event, '') AS wait_event, \
                       COALESCE(query, '') AS query_text \
                       FROM pg_stat_activity \
                       WHERE pid <> pg_backend_pid() \
                       ORDER BY duration_ms DESC LIMIT 200";
            let res = execute_query(profile, sql, 200).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| ActiveSession {
                    id: val_str(&r, "id"),
                    user: val_str(&r, "usr"),
                    host: val_str(&r, "host"),
                    database: val_str(&r, "db"),
                    state: val_str(&r, "state"),
                    duration_ms: val_u64(&r, "duration_ms"),
                    wait_event: Some(val_str(&r, "wait_event")).filter(|s| !s.is_empty()),
                    query_text: val_str(&r, "query_text"),
                    can_cancel: true,
                    can_terminate: true,
                })
                .collect())
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            let sql = "SELECT CAST(ID AS CHAR) AS id, COALESCE(USER, '') AS usr, \
                       COALESCE(HOST, '') AS host, COALESCE(DB, '') AS db, \
                       COALESCE(STATE, COMMAND) AS state, COALESCE(TIME, 0) * 1000 AS duration_ms, \
                       COALESCE(INFO, '') AS query_text \
                       FROM information_schema.PROCESSLIST \
                       ORDER BY TIME DESC LIMIT 200";
            let res = execute_query(profile, sql, 200).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| ActiveSession {
                    id: val_str(&r, "id"),
                    user: val_str(&r, "usr"),
                    host: val_str(&r, "host"),
                    database: val_str(&r, "db"),
                    state: val_str(&r, "state"),
                    duration_ms: val_u64(&r, "duration_ms"),
                    wait_event: None,
                    query_text: val_str(&r, "query_text"),
                    can_cancel: true,
                    can_terminate: true,
                })
                .collect())
        }
        DatabaseEngine::Clickhouse => {
            let sql = "SELECT query_id AS id, user AS usr, toString(address) AS host, \
                       current_database AS db, 'running' AS state, \
                       toUInt64(elapsed * 1000) AS duration_ms, query AS query_text \
                       FROM system.processes ORDER BY elapsed DESC LIMIT 200";
            let res = execute_query(profile, sql, 200).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| ActiveSession {
                    id: val_str(&r, "id"),
                    user: val_str(&r, "usr"),
                    host: val_str(&r, "host"),
                    database: val_str(&r, "db"),
                    state: val_str(&r, "state"),
                    duration_ms: val_u64(&r, "duration_ms"),
                    wait_event: None,
                    query_text: val_str(&r, "query_text"),
                    can_cancel: true,
                    can_terminate: false,
                })
                .collect())
        }
        DatabaseEngine::Sqlserver => {
            let sql = "SELECT TOP 200 CAST(r.session_id AS varchar(32)) AS id, \
                       COALESCE(s.login_name, '') AS usr, COALESCE(s.host_name, '') AS host, \
                       COALESCE(DB_NAME(r.database_id), '') AS db, COALESCE(r.status, '') AS state, \
                       r.total_elapsed_time AS duration_ms, COALESCE(r.wait_type, '') AS wait_event, \
                       COALESCE(t.text, '') AS query_text \
                       FROM sys.dm_exec_requests r \
                       JOIN sys.dm_exec_sessions s ON r.session_id = s.session_id \
                       OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t \
                       WHERE r.session_id <> @@SPID ORDER BY r.total_elapsed_time DESC";
            let res = execute_query(profile, sql, 200).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| ActiveSession {
                    id: val_str(&r, "id"),
                    user: val_str(&r, "usr"),
                    host: val_str(&r, "host"),
                    database: val_str(&r, "db"),
                    state: val_str(&r, "state"),
                    duration_ms: val_u64(&r, "duration_ms"),
                    wait_event: Some(val_str(&r, "wait_event")).filter(|s| !s.is_empty()),
                    query_text: val_str(&r, "query_text"),
                    can_cancel: false,
                    can_terminate: true,
                })
                .collect())
        }
        DatabaseEngine::Oracle => {
            let sql = "SELECT s.SID || ',' || s.SERIAL# AS id, NVL(s.USERNAME, '') AS usr, \
                       NVL(s.MACHINE, '') AS host, NVL(s.SCHEMANAME, '') AS db, \
                       NVL(s.STATUS, '') AS state, s.LAST_CALL_ET * 1000 AS duration_ms, \
                       NVL(s.EVENT, '') AS wait_event, NVL(q.SQL_TEXT, '') AS query_text \
                       FROM V$SESSION s LEFT JOIN V$SQL q ON s.SQL_ID = q.SQL_ID \
                       WHERE s.TYPE = 'USER' AND ROWNUM <= 200";
            let res = execute_query(profile, sql, 200).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| ActiveSession {
                    id: val_str(&r, "id"),
                    user: val_str(&r, "usr"),
                    host: val_str(&r, "host"),
                    database: val_str(&r, "db"),
                    state: val_str(&r, "state"),
                    duration_ms: val_u64(&r, "duration_ms"),
                    wait_event: Some(val_str(&r, "wait_event")).filter(|s| !s.is_empty()),
                    query_text: val_str(&r, "query_text"),
                    can_cancel: false,
                    can_terminate: true,
                })
                .collect())
        }
        DatabaseEngine::Dm8 => {
            let sql = "SELECT TO_CHAR(SESS_ID) AS id, NVL(USER_NAME, '') AS usr, \
                       NVL(CLNT_IP, '') AS host, NVL(CURR_SCH, '') AS db, \
                       NVL(STATE, '') AS state, NVL(SQL_TEXT, '') AS query_text \
                       FROM V$SESSIONS WHERE ROWNUM <= 200";
            let res = execute_query(profile, sql, 200).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| ActiveSession {
                    id: val_str(&r, "id"),
                    user: val_str(&r, "usr"),
                    host: val_str(&r, "host"),
                    database: val_str(&r, "db"),
                    state: val_str(&r, "state"),
                    duration_ms: None,
                    wait_event: None,
                    query_text: val_str(&r, "query_text"),
                    can_cancel: false,
                    can_terminate: true,
                })
                .collect())
        }
        DatabaseEngine::Trino => {
            let host = profile.host.as_deref().unwrap_or("127.0.0.1");
            let port = profile.port.unwrap_or(8080);
            let scheme = if profile.ssl { "https" } else { "http" };
            let client = reqwest::Client::builder()
                .danger_accept_invalid_certs(profile.trust_server_certificate.unwrap_or(false))
                .build()
                .map_err(|e| DbError::Connection(e.to_string()))?;
            let user = profile.user.as_deref().filter(|s| !s.is_empty()).unwrap_or("db-studio");
            let resp = client
                .get(format!("{scheme}://{host}:{port}/v1/query"))
                .header("X-Trino-User", user)
                .send()
                .await
                .map_err(|e| DbError::Connection(e.to_string()))?;
            let arr: Vec<Value> = resp.json().await.map_err(|e| DbError::Query(e.to_string()))?;
            Ok(arr
                .into_iter()
                .take(200)
                .map(|q| {
                    let state = q.get("state").and_then(Value::as_str).unwrap_or("").to_string();
                    let cancellable = matches!(state.as_str(), "QUEUED" | "PLANNING" | "STARTING" | "RUNNING");
                    ActiveSession {
                        id: q.get("queryId").and_then(Value::as_str).unwrap_or("").into(),
                        user: q.pointer("/session/user").and_then(Value::as_str).unwrap_or("").into(),
                        host: q.pointer("/session/remoteUserAddress").and_then(Value::as_str).unwrap_or("").into(),
                        database: q.pointer("/session/catalog").and_then(Value::as_str).unwrap_or("").into(),
                        state,
                        duration_ms: None,
                        wait_event: None,
                        query_text: q.get("query").and_then(Value::as_str).unwrap_or("").into(),
                        can_cancel: cancellable,
                        can_terminate: cancellable,
                    }
                })
                .collect())
        }
        DatabaseEngine::Elasticsearch => {
            // Query running ES tasks via REST API
            let host = profile.host.as_deref().unwrap_or("127.0.0.1");
            let port = profile.port.unwrap_or(9200);
            let scheme = if profile.ssl { "https" } else { "http" };
            let client = reqwest::Client::builder()
                .danger_accept_invalid_certs(profile.trust_server_certificate.unwrap_or(false))
                .build()
                .map_err(|e| DbError::Connection(e.to_string()))?;
            let mut req = client.get(format!("{scheme}://{host}:{port}/_tasks?detailed=true"));
            if let Some(u) = profile.user.as_deref().filter(|s| !s.is_empty()) {
                req = req.basic_auth(u, profile.password.as_deref());
            }
            let resp = req.send().await.map_err(|e| DbError::Connection(e.to_string()))?;
            let parsed: Value = resp.json().await.map_err(|e| DbError::Query(e.to_string()))?;
            let mut out = Vec::new();
            if let Some(nodes) = parsed.get("nodes").and_then(Value::as_object) {
                for (_node_id, node) in nodes {
                    if let Some(tasks) = node.get("tasks").and_then(Value::as_object) {
                        for (task_id, task) in tasks {
                            let action = task.get("action").and_then(Value::as_str).unwrap_or("");
                            let desc = task.get("description").and_then(Value::as_str).unwrap_or("");
                            let nanos = task.get("running_time_in_nanos").and_then(Value::as_u64).unwrap_or(0);
                            out.push(ActiveSession {
                                id: task_id.clone(),
                                user: String::new(),
                                host: node.get("name").and_then(Value::as_str).unwrap_or("").into(),
                                database: String::new(),
                                state: action.into(),
                                duration_ms: Some(nanos / 1_000_000),
                                wait_event: None,
                                query_text: desc.into(),
                                can_cancel: task.get("cancellable").and_then(Value::as_bool).unwrap_or(false),
                                can_terminate: false,
                            });
                        }
                    }
                }
            }
            Ok(out)
        }
        DatabaseEngine::Mongodb => {
            let cmd = r#"{"currentOp": 1, "active": true}"#;
            let res = crate::mongodb::run_command(profile, cmd, 50).await?;
            let mut out = Vec::new();
            for r in &res.rows {
                if let Some(inprog) = r.get("inprog").and_then(Value::as_array) {
                    for op in inprog {
                        let opid = op
                            .get("opid")
                            .map(|v| match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            })
                            .unwrap_or_default();
                        let micro = op.get("microsecs_running").and_then(Value::as_u64);
                        out.push(ActiveSession {
                            id: opid,
                            user: String::new(),
                            host: op.get("client").and_then(Value::as_str).unwrap_or("").into(),
                            database: op.get("ns").and_then(Value::as_str).unwrap_or("").into(),
                            state: op.get("op").and_then(Value::as_str).unwrap_or("active").into(),
                            duration_ms: micro.map(|m| m / 1000),
                            wait_event: None,
                            query_text: op
                                .get("command")
                                .map(|c| c.to_string())
                                .unwrap_or_default(),
                            can_cancel: true,
                            can_terminate: false,
                        });
                    }
                }
            }
            Ok(out)
        }
        DatabaseEngine::Redis => crate::redis::list_clients(profile).await,
        other => Err(DbError::Unsupported(format!(
            "{} 暂未接入实时会话监控列表",
            other.display_name()
        ))),
    }
}

/// Cancels (`force = false`) or forcefully terminates (`force = true`) an active session / query.
pub async fn kill_session(profile: &ConnectionProfile, session_id: &str, force: bool) -> Result<()> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Err(DbError::Query("session_id 不能为空".into()));
    }
    match profile.engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            let pid: i32 = sid
                .parse()
                .map_err(|_| DbError::Query(format!("无效 PostgreSQL pid：{sid}")))?;
            let fn_name = if force { "pg_terminate_backend" } else { "pg_cancel_backend" };
            execute_query(profile, &format!("SELECT {fn_name}({pid})"), 1).await?;
            Ok(())
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            let id: u64 = sid
                .parse()
                .map_err(|_| DbError::Query(format!("无效 MySQL connection id：{sid}")))?;
            let cmd = if force { format!("KILL {id}") } else { format!("KILL QUERY {id}") };
            execute_query(profile, &cmd, 1).await?;
            Ok(())
        }
        DatabaseEngine::Clickhouse => crate::clickhouse::cancel_query(profile, sid).await,
        DatabaseEngine::Trino => crate::trino::cancel_query(profile, sid).await,
        DatabaseEngine::Sqlserver => {
            let id: i32 = sid
                .parse()
                .map_err(|_| DbError::Query(format!("无效 SQL Server session_id：{sid}")))?;
            execute_query(profile, &format!("KILL {id}"), 1).await?;
            Ok(())
        }
        DatabaseEngine::Oracle => {
            execute_query(
                profile,
                &format!("ALTER SYSTEM KILL SESSION '{}' IMMEDIATE", sid.replace('\'', "")),
                1,
            )
            .await?;
            Ok(())
        }
        DatabaseEngine::Dm8 => {
            let id: i64 = sid
                .parse()
                .map_err(|_| DbError::Query(format!("无效 DM8 SESS_ID：{sid}")))?;
            execute_query(profile, &format!("SP_CLOSE_SESSION({id})"), 1).await?;
            Ok(())
        }
        DatabaseEngine::Elasticsearch => {
            let host = profile.host.as_deref().unwrap_or("127.0.0.1");
            let port = profile.port.unwrap_or(9200);
            let scheme = if profile.ssl { "https" } else { "http" };
            let client = reqwest::Client::builder()
                .danger_accept_invalid_certs(profile.trust_server_certificate.unwrap_or(false))
                .build()
                .map_err(|e| DbError::Connection(e.to_string()))?;
            let mut req = client.post(format!("{scheme}://{host}:{port}/_tasks/{sid}/_cancel"));
            if let Some(u) = profile.user.as_deref().filter(|s| !s.is_empty()) {
                req = req.basic_auth(u, profile.password.as_deref());
            }
            let _ = req.send().await.map_err(|e| DbError::Connection(e.to_string()))?;
            Ok(())
        }
        DatabaseEngine::Mongodb => {
            let opid: i64 = sid
                .parse()
                .map_err(|_| DbError::Query(format!("无效 MongoDB opid：{sid}")))?;
            let cmd = format!(r#"{{"killOp": 1, "op": {opid}}}"#);
            let _ = crate::mongodb::run_command(profile, &cmd, 1).await?;
            Ok(())
        }
        DatabaseEngine::Redis => crate::redis::kill_client(profile, sid).await,
        other => Err(DbError::Unsupported(format!(
            "{} 暂不支持终止会话",
            other.display_name()
        ))),
    }
}
