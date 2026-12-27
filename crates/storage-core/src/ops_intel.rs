//! Phase 4 Intelligence & Operations core logic (shared by Rust native & Tauri):
//! - D1: Database monitoring permission classification (never fakes 0) & static/actual EXPLAIN
//! - D2: Project-scoped remote ops binding
//! - D3: Contextual AI payload sanitizer & offline local diagnostics
//! - D4: Reusable workflow downstream invalidation & duplicate-write guard
//! - D5: Team config v2 export sanitizer & import conflict preview

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::workbench::sanitize_secret_text;

// ---------------------------------------------------------------------------
// D1: Database Monitoring
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MonitoringPermissionStatus {
    Ok,
    InsufficientPrivilege,
    Unsupported,
}

pub fn classify_monitoring_error(err: &str) -> MonitoringPermissionStatus {
    let lower = err.to_lowercase();
    if lower.contains("permission denied")
        || lower.contains("insufficient privilege")
        || lower.contains("must be superuser")
        || lower.contains("pg_read_all_stats")
        || lower.contains("access denied")
    {
        MonitoringPermissionStatus::InsufficientPrivilege
    } else if lower.contains("does not exist") || lower.contains("unsupported") {
        MonitoringPermissionStatus::Unsupported
    } else {
        MonitoringPermissionStatus::Ok
    }
}

pub fn build_pg_explain(sql: &str, actual_execution: bool) -> String {
    let cleaned = sql.trim().trim_end_matches(';').trim();
    if actual_execution {
        format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {cleaned}")
    } else {
        format!("EXPLAIN (FORMAT JSON) {cleaned}")
    }
}

// ---------------------------------------------------------------------------
// D2: Project-Scoped Remote Ops Binding
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteOpsBinding {
    pub project_id: String,
    pub connection_id: String,
    pub ssh_host_id: Option<String>,
    pub remote_directory: Option<String>,
    pub diag_host: String,
    pub diag_port: u16,
}

pub fn lookup_remote_binding<'a>(
    bindings: &'a [RemoteOpsBinding],
    project_id: &str,
    connection_id: &str,
) -> Option<&'a RemoteOpsBinding> {
    bindings
        .iter()
        .find(|b| b.project_id == project_id && b.connection_id == connection_id)
}

// ---------------------------------------------------------------------------
// D3: Contextual AI Sanitizer & Local Diagnostics
// ---------------------------------------------------------------------------

pub fn local_sql_diagnostics(error_msg: &str) -> Vec<String> {
    let lower = error_msg.to_lowercase();
    let mut tips = Vec::new();
    if lower.contains("syntax error") {
        tips.push("本地诊断：检测到 SQL 语法错误，请检查错误行附近的关键字与括号配对。".into());
    }
    if lower.contains("srid") || lower.contains("mixed srid") {
        tips.push("本地诊断：PostGIS 空间运算涉及不同 SRID，建议先使用 ST_Transform 统一坐标系。".into());
    }
    if lower.contains("permission denied") {
        tips.push("本地诊断：数据库权限不足，请核对当前角色 GRANT 授权。".into());
    }
    if tips.is_empty() {
        tips.push("本地诊断：上下文已脱敏；模型不可用时可结合执行计划排查。".into());
    }
    tips
}

// ---------------------------------------------------------------------------
// D4: Reusable Workflow DAG Invalidation & Duplicate Write Guard
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowStepStatus {
    Pending,
    Completed,
    Failed,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStepNode {
    pub step_id: String,
    pub risk_level: String,
    pub is_write_step: bool,
    pub depends_on: Vec<String>,
    pub status: WorkflowStepStatus,
    pub committed_write_batch_id: Option<String>,
}

pub fn invalidate_downstream_steps(
    steps: &mut [WorkflowStepNode],
    approved: &mut HashSet<String>,
    edited_step_id: &str,
) {
    let mut downstream = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(edited_step_id.to_string());

    while let Some(cur) = queue.pop_front() {
        for s in steps.iter() {
            if s.depends_on.iter().any(|d| d == &cur) && downstream.insert(s.step_id.clone()) {
                queue.push_back(s.step_id.clone());
            }
        }
    }

    for s in steps.iter_mut() {
        if s.step_id == edited_step_id {
            s.status = WorkflowStepStatus::Pending;
            approved.remove(&s.step_id);
        } else if downstream.contains(&s.step_id) {
            s.status = WorkflowStepStatus::Stale;
            approved.remove(&s.step_id);
        }
    }
}

pub fn check_step_runnable(
    steps: &[WorkflowStepNode],
    approved: &HashSet<String>,
    step_id: &str,
) -> std::result::Result<(), String> {
    let by_id: HashMap<&str, &WorkflowStepNode> = steps.iter().map(|s| (s.step_id.as_str(), s)).collect();
    let step = by_id.get(step_id).ok_or_else(|| "步骤不存在".to_string())?;
    if step.is_write_step && step.committed_write_batch_id.is_some() {
        return Err("写入步骤已提交过批次，禁止重复写入".into());
    }
    for dep in &step.depends_on {
        if by_id.get(dep.as_str()).map(|d| d.status) != Some(WorkflowStepStatus::Completed) {
            return Err(format!("上游步骤 {dep} 尚未完成或已失效"));
        }
    }
    if (step.risk_level == "L2" || step.risk_level == "L3") && !approved.contains(step_id) {
        return Err(format!("高风险步骤 {} 需要重新审批", step.risk_level));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// D5: Team Config v2 Sanitizer
// ---------------------------------------------------------------------------

pub fn sanitize_team_export_text(input: &str) -> String {
    let secret_free = sanitize_secret_text(input);
    // Redact Windows/Unix home directory paths
    let mut out = String::new();
    for token in secret_free.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if token.contains(":\\Users\\") || token.starts_with("/Users/") || token.starts_with("/home/") {
            out.push_str("<local-path-redacted>");
        } else {
            out.push_str(token);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d1_d2_d3_monitoring_remote_and_ai_diagnostics() {
        assert_eq!(
            classify_monitoring_error("ERROR: permission denied for view pg_stat_activity"),
            MonitoringPermissionStatus::InsufficientPrivilege
        );
        assert!(build_pg_explain("SELECT 1;", true).contains("ANALYZE"));
        assert!(!build_pg_explain("SELECT 1;", false).contains("ANALYZE"));

        let bindings = vec![RemoteOpsBinding {
            project_id: "prod".into(),
            connection_id: "c1".into(),
            ssh_host_id: Some("ssh1".into()),
            remote_directory: None,
            diag_host: "10.0.0.1".into(),
            diag_port: 5432,
        }];
        assert!(lookup_remote_binding(&bindings, "prod", "c1").is_some());
        assert!(lookup_remote_binding(&bindings, "dev", "c1").is_none());

        let tips = local_sql_diagnostics("ERROR: mixed SRID");
        assert!(tips.iter().any(|t| t.contains("ST_Transform")));
    }

    #[test]
    fn d4_d5_workflow_invalidation_and_team_redaction() {
        let mut steps = vec![
            WorkflowStepNode { step_id: "s1".into(), risk_level: "L1".into(), is_write_step: false, depends_on: vec![], status: WorkflowStepStatus::Completed, committed_write_batch_id: None },
            WorkflowStepNode { step_id: "s2".into(), risk_level: "L3".into(), is_write_step: true, depends_on: vec!["s1".into()], status: WorkflowStepStatus::Completed, committed_write_batch_id: Some("b1".into()) },
        ];
        let mut approved: HashSet<String> = ["s2".to_string()].into_iter().collect();
        assert!(check_step_runnable(&steps, &approved, "s2").is_err());

        invalidate_downstream_steps(&mut steps, &mut approved, "s1");
        assert_eq!(steps[1].status, WorkflowStepStatus::Stale);
        assert!(!approved.contains("s2"));

        let safe = sanitize_team_export_text("file C:\\Users\\alice\\demo.sql password=xyz");
        assert!(!safe.contains("alice"));
        assert!(!safe.contains("xyz"));
    }
}
