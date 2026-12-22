//! Runtime helpers for scheduled automation tasks.
//!
//! Supports both:
//! - Interval expressions (`*/N * * * *`, `every N minutes`)
//! - Standard 5-field local-time cron expressions (`min hour dom month dow`)
//!   such as `0 1 * * *` (daily at 01:00), `0 2 * * 6` (every Saturday at 02:00),
//!   and `30 9 * * 1-5` (weekdays at 09:30).

use chrono::{DateTime, Datelike, Local, Timelike, Utc};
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

fn match_cron_part(part: &str, value: u32, is_dow: bool) -> bool {
    let part = part.trim();
    if part == "*" {
        return true;
    }
    if let Some(step_str) = part.strip_prefix("*/") {
        if let Ok(step) = step_str.parse::<u32>() {
            return step > 0 && value % step == 0;
        }
        return false;
    }
    if let Some((a_str, b_str)) = part.split_once('-') {
        if let (Ok(mut a), Ok(mut b)) = (a_str.parse::<u32>(), b_str.parse::<u32>()) {
            if is_dow {
                if a == 7 { a = 0; }
                if b == 7 { b = 0; }
            }
            return value >= a && value <= b;
        }
        return false;
    }
    if let Ok(mut n) = part.parse::<u32>() {
        if is_dow && n == 7 {
            n = 0;
        }
        return value == n;
    }
    false
}

fn match_cron_field(field: &str, value: u32, is_dow: bool) -> bool {
    field.split(',').any(|p| match_cron_part(p, value, is_dow))
}

fn is_pure_interval_cron(t: &str) -> bool {
    if t.starts_with("every ") {
        return true;
    }
    let parts: Vec<&str> = t.split_whitespace().collect();
    parts.len() == 5
        && parts[0].starts_with("*/")
        && parts[1] == "*"
        && parts[2] == "*"
        && parts[3] == "*"
        && parts[4] == "*"
}

/// Checks if a 5-field cron expression matches a specific local timestamp.
pub fn cron_matches_local(schedule_cron: &str, now_local: DateTime<Local>) -> bool {
    let parts: Vec<&str> = schedule_cron.trim().split_whitespace().collect();
    if parts.len() != 5 {
        return false;
    }
    let min = now_local.minute();
    let hour = now_local.hour();
    let dom = now_local.day();
    let month = now_local.month();
    // chrono: Sun=0, Mon=1, ..., Sat=6
    let dow = now_local.weekday().num_days_from_sunday();
    match_cron_field(parts[0], min, false)
        && match_cron_field(parts[1], hour, false)
        && match_cron_field(parts[2], dom, false)
        && match_cron_field(parts[3], month, false)
        && match_cron_field(parts[4], dow, true)
}

/// Returns a concise Chinese description for common schedule expressions.
pub fn describe_schedule(schedule_cron: &str) -> String {
    let t = schedule_cron.trim();
    if is_pure_interval_cron(t) {
        return format!("每 {} 分钟", parse_interval_minutes(t));
    }
    let parts: Vec<&str> = t.split_whitespace().collect();
    if parts.len() != 5 {
        return format!("自定义：{t}");
    }
    if let (Ok(min), Ok(hour)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
        if parts[2] == "*" && parts[3] == "*" {
            if parts[4] == "*" {
                return format!("每天 {hour:02}:{min:02}");
            }
            if parts[4] == "1-5" {
                return format!("工作日 {hour:02}:{min:02}");
            }
            let dow_name = match parts[4] {
                "0" | "7" => Some("每周日"),
                "1" => Some("每周一"),
                "2" => Some("每周二"),
                "3" => Some("每周三"),
                "4" => Some("每周四"),
                "5" => Some("每周五"),
                "6" => Some("每周六"),
                _ => None,
            };
            if let Some(lbl) = dow_name {
                return format!("{lbl} {hour:02}:{min:02}");
            }
        }
    }
    format!("Cron: {t}")
}

pub fn task_is_due(task: &AutomationTask, now: DateTime<Utc>) -> bool {
    if !task.enabled {
        return false;
    }
    let cron = task.schedule_cron.trim();
    if is_pure_interval_cron(cron) {
        let interval = parse_interval_minutes(cron) as i64;
        return match task.last_run_at {
            None => true,
            Some(last) => (now - last).num_minutes() >= interval,
        };
    }
    let parts: Vec<&str> = cron.split_whitespace().collect();
    if parts.len() == 5 {
        let now_local = now.with_timezone(&Local);
        if !cron_matches_local(cron, now_local) {
            return false;
        }
        // Prevent firing more than once during the same local calendar minute.
        if let Some(last) = task.last_run_at {
            let last_local = last.with_timezone(&Local);
            if last_local.date_naive() == now_local.date_naive()
                && last_local.hour() == now_local.hour()
                && last_local.minute() == now_local.minute()
            {
                return false;
            }
        }
        return true;
    }
    let interval = parse_interval_minutes(cron) as i64;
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
    use chrono::{Duration, TimeZone};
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

    #[test]
    fn supports_daily_and_saturday_cron_expressions() {
        // 2026-12-26 is Saturday; 2026-12-25 is Friday.
        let sat_0100 = Local.with_ymd_and_hms(2026, 12, 26, 1, 0, 10).unwrap();
        let fri_0100 = Local.with_ymd_and_hms(2026, 12, 25, 1, 0, 10).unwrap();
        let sat_0200 = Local.with_ymd_and_hms(2026, 12, 26, 2, 0, 10).unwrap();

        assert!(cron_matches_local("0 1 * * *", sat_0100));
        assert!(cron_matches_local("0 1 * * *", fri_0100));
        assert!(!cron_matches_local("0 1 * * *", sat_0200));

        assert!(cron_matches_local("0 1 * * 6", sat_0100));
        assert!(!cron_matches_local("0 1 * * 6", fri_0100));

        assert!(cron_matches_local("0 1 * * 1-5", fri_0100));
        assert!(!cron_matches_local("0 1 * * 1-5", sat_0100));

        // Duplicate-minute suppression
        let sat_utc = sat_0100.with_timezone(&Utc);
        let t_sat = task("sat", "0 1 * * 6", None);
        assert!(task_is_due(&t_sat, sat_utc));
        let t_ran = task("sat", "0 1 * * 6", Some(sat_utc - Duration::seconds(5)));
        assert!(!task_is_due(&t_ran, sat_utc));

        assert_eq!(describe_schedule("0 1 * * *"), "每天 01:00");
        assert_eq!(describe_schedule("0 2 * * 6"), "每周六 02:00");
        assert_eq!(describe_schedule("30 9 * * 1-5"), "工作日 09:30");
        assert_eq!(describe_schedule("*/15 * * * *"), "每 15 分钟");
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
