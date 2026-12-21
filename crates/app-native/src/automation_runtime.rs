//! Runtime helpers for scheduled automation tasks.

use chrono::{DateTime, Utc};
use storage_core::{AutomationTask, ConnectionProfile};

pub fn parse_interval_minutes(schedule_cron: &str) -> u32 {
    let t = schedule_cron.trim();
    if let Some(rest) = t.strip_prefix("*/") {
        if let Some(num) = rest.split_whitespace().next() {
            if let Ok(n) = num.parse::<u32>() {
                return n.clamp(1, 1440);
            }
        }
    }
    if let Some(rest) = t.strip_prefix("every ") {
        if let Some(num) = rest.split_whitespace().next() {
            if let Ok(n) = num.parse::<u32>() {
                return n.clamp(1, 1440);
            }
        }
    }
    30
}

pub fn task_is_due(task: &AutomationTask, now: DateTime<Utc>) -> bool {
    if !task.enabled {
        return false;
    }
    let interval = parse_interval_minutes(&task.schedule_cron) as i64;
    match task.last_run_at {
        None => true,
        Some(last) => (now - last).num_minutes() >= interval,
    }
}

fn payload_fields(task: &AutomationTask) -> Result<(String, String), String> {
    let v: serde_json::Value = serde_json::from_str(&task.payload_json)
        .map_err(|e| format!("任务 payload JSON 无效：{e}"))?;
    let conn_id = v.get("connectionId").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let sql = v.get("sql").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if conn_id.is_empty() {
        return Err("任务未配置连接".into());
    }
    if sql.is_empty() {
        return Err("任务 SQL 为空".into());
    }
    Ok((conn_id, sql))
}

/// Executes one SQL automation task against the configured connection.
pub async fn run_task_once(
    task: &AutomationTask,
    connections: &[ConnectionProfile],
) -> Result<String, String> {
    let (conn_id, sql) = payload_fields(task)?;
    if task.task_kind != "sql" && !task.task_kind.is_empty() {
        return Err(format!("暂不支持自动执行任务类型：{}", task.task_kind));
    }
    let profile = connections
        .iter()
        .find(|c| c.id == conn_id)
        .or_else(|| connections.iter().find(|c| c.name == conn_id))
        .ok_or_else(|| format!("找不到任务连接：{conn_id}"))?;
    let started = std::time::Instant::now();
    let statements = db_core::backup::execute_sql_script(profile, &sql)
        .await
        .map_err(|e| format!("任务执行失败：{e}"))?;
    Ok(format!("成功：执行 {statements} 条语句（{} ms）", started.elapsed().as_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use storage_core::DatabaseEngine;

    fn task(name: &str, cron: &str, last: Option<DateTime<Utc>>) -> AutomationTask {
        AutomationTask {
            id: "t1".into(),
            name: name.into(),
            task_kind: "sql".into(),
            schedule_cron: cron.into(),
            payload_json: r#"{"connectionId":"c1","sql":"SELECT 1;"}"#.into(),
            enabled: true,
            last_run_at: last,
            last_status: None,
        }
    }

    #[test]
    fn parses_cron_intervals_and_due_state() {
        assert_eq!(parse_interval_minutes("*/15 * * * *"), 15);
        assert_eq!(parse_interval_minutes("*/0 * * * *"), 1);
        assert_eq!(parse_interval_minutes("every 7 minutes"), 7);
        assert_eq!(parse_interval_minutes("bad cron"), 30);
        let now = Utc::now();
        assert!(task_is_due(&task("t", "*/5 * * * *", None), now));
        assert!(!task_is_due(&task("t", "*/5 * * * *", Some(now - Duration::minutes(2))), now));
        assert!(task_is_due(&task("t", "*/5 * * * *", Some(now - Duration::minutes(6))), now));
        let mut disabled = task("t", "*/5 * * * *", None);
        disabled.enabled = false;
        assert!(!task_is_due(&disabled, now));
    }

    #[tokio::test]
    async fn runs_real_sqlite_automation_task() {
        let dir = std::env::temp_dir().join(format!("dbstudio-auto-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("auto.sqlite");
        let profile = ConnectionProfile::new_sqlite("auto-sqlite", db_file.display().to_string());
        let t = AutomationTask {
            id: "live".into(),
            name: "live-sqlite".into(),
            task_kind: "sql".into(),
            schedule_cron: "*/5 * * * *".into(),
            payload_json: serde_json::json!({
                "connectionId": profile.id,
                "sql": "CREATE TABLE IF NOT EXISTS auto_live (id INTEGER, note TEXT); DELETE FROM auto_live; INSERT INTO auto_live VALUES (1, 'ok');"
            }).to_string(),
            enabled: true,
            last_run_at: None,
            last_status: None,
        };
        assert_eq!(profile.engine, DatabaseEngine::Sqlite);
        let msg = run_task_once(&t, &[profile.clone()]).await.expect("task run");
        assert!(msg.contains("3"), "msg={msg}");
        let res = db_core::execute_query(&profile, "SELECT id, note FROM auto_live", 10).await.unwrap();
        assert_eq!(res.rows.len(), 1);
        assert_eq!(res.rows[0].get("note").and_then(|v| v.as_str()), Some("ok"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
