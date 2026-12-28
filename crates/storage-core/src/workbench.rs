//! Phase 1 Workbench Productivity core models & persistence (shared by Rust native & Tauri):
//! - A1: Global Command Palette (fuzzy + Pinyin initials + MRU)
//! - A2: Per-project Workspace Session Recovery (atomic .bak fallback, reopen closed tabs, never auto-executes)
//! - A3: Unified Background Task Center (restart interruption, write-task no-auto-retry, sanitized logs)
//! - A4: High-frequency helpers (SQL IN-clause formatter, SQL error line parser, credential sanitizer, recent/favorite objects)

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{DatabaseEngine, Result, StorageError};

pub const WORKSPACE_SESSION_SCHEMA_VERSION: u32 = 2;

// ---------------------------------------------------------------------------
// A1: Global Command Palette
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CommandCategory {
    Connection,
    Object,
    History,
    Gis,
    Remote,
    Tool,
    Action,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub category: CommandCategory,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub shortcut: Option<String>,
    #[serde(default)]
    pub requires_connection: bool,
    pub disabled_reason: Option<String>,
    #[serde(default)]
    pub dangerous: bool,
}

#[derive(Debug, Clone)]
pub struct RankedCommand {
    pub command: CommandDescriptor,
    pub score: f64,
    pub recent_rank: Option<usize>,
}

pub fn pinyin_initials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            '查' => Some('c'), '询' => Some('x'), '表' => Some('b'), '视' => Some('s'),
            '图' => Some('t'), '函' => Some('h'), '数' => Some('s'), '据' => Some('j'),
            '库' => Some('k'), '连' => Some('l'), '接' => Some('j'), '导' => Some('d'),
            '入' => Some('r'), '出' => Some('c'), '转' => Some('z'), '换' => Some('h'),
            '迁' => Some('q'), '移' => Some('y'), '备' => Some('b'), '份' => Some('f'),
            '恢' => Some('h'), '复' => Some('f'), '同' => Some('t'), '步' => Some('b'),
            '结' => Some('j'), '构' => Some('g'), '设' => Some('s'), '计' => Some('j'),
            '器' => Some('q'), '自' => Some('z'), '动' => Some('d'), '化' => Some('h'),
            '调' => Some('d'), '度' => Some('d'), '审' => Some('s'), '诊' => Some('z'),
            '断' => Some('d'), '空' => Some('k'), '间' => Some('j'), '索' => Some('s'),
            '引' => Some('y'), '层' => Some('c'), '体' => Some('t'), '检' => Some('j'),
            '预' => Some('y'), '览' => Some('l'), '远' => Some('y'), '程' => Some('c'),
            '终' => Some('z'), '端' => Some('d'), '网' => Some('w'), '络' => Some('l'),
            '权' => Some('q'), '限' => Some('x'), '事' => Some('s'), '务' => Some('w'),
            '会' => Some('h'), '话' => Some('h'), '执' => Some('z'), '行' => Some('x'),
            '划' => Some('h'), '片' => Some('p'), '段' => Some('d'), '模' => Some('m'),
            '型' => Some('x'), '地' => Some('d'), '配' => Some('p'), '置' => Some('z'),
            '高' => Some('g'), '清' => Some('q'), '主' => Some('z'), '题' => Some('t'),
            '切' => Some('q'), '新' => Some('x'), '建' => Some('j'), '打' => Some('d'),
            '开' => Some('k'), '保' => Some('b'), '存' => Some('c'), '格' => Some('g'),
            '式' => Some('s'), '历' => Some('l'), '史' => Some('s'), '收' => Some('s'),
            '藏' => Some('c'), '任' => Some('r'), '中' => Some('z'), '心' => Some('x'),
            '对' => Some('d'), '比' => Some('b'), '快' => Some('k'), '照' => Some('z'),
            '逻' => Some('l'), '辑' => Some('j'), '与' => Some('y'), '质' => Some('z'),
            '修' => Some('x'), '监' => Some('j'), '控' => Some('k'), '团' => Some('t'),
            '队' => Some('d'), '工' => Some('g'), '作' => Some('z'), '流' => Some('l'),
            '命' => Some('m'), '令' => Some('l'), '面' => Some('m'), '板' => Some('b'),
            _ => None,
        };
        if let Some(c) = mapped {
            out.push(c);
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

fn fuzzy_score(query: &str, target: &str) -> Option<f64> {
    let q = query.to_lowercase();
    let t = target.to_lowercase();
    if q.is_empty() {
        return Some(0.0);
    }
    if let Some(idx) = t.find(&q) {
        let bonus = if idx == 0 { 45.0 } else { 15.0 };
        return Some(80.0 + bonus - (idx as f64) * 0.25);
    }
    let q_chars: Vec<char> = q.chars().collect();
    let mut qi = 0usize;
    let mut score: f64 = 0.0;
    let mut consecutive = 0.0;
    for ch in t.chars() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            consecutive += 1.0;
            score += 10.0 + consecutive * 4.0;
            qi += 1;
        } else {
            consecutive = 0.0;
        }
    }
    if qi < q_chars.len() {
        return None;
    }
    Some(score.max(1.0))
}

pub fn rank_commands(
    commands: &[CommandDescriptor],
    query: &str,
    mru: &[String],
) -> Vec<RankedCommand> {
    let trimmed = query.trim();
    let mru_map: HashMap<&str, usize> = mru
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut out = Vec::new();
    for cmd in commands {
        let recent_rank = mru_map.get(cmd.id.as_str()).copied();
        let mru_bonus = recent_rank
            .map(|r| (40.0 - (r as f64) * 2.0).max(5.0))
            .unwrap_or(0.0);
        if trimmed.is_empty() {
            out.push(RankedCommand {
                command: cmd.clone(),
                score: mru_bonus,
                recent_rank,
            });
            continue;
        }
        let mut best: Option<f64> = None;
        if let Some(s) = fuzzy_score(trimmed, &cmd.title) {
            best = Some(best.map_or(s + 20.0, |b| b.max(s + 20.0)));
        }
        let py = pinyin_initials(&cmd.title);
        if let Some(s) = fuzzy_score(trimmed, &py) {
            best = Some(best.map_or(s + 10.0, |b| b.max(s + 10.0)));
        }
        if let Some(sub) = &cmd.subtitle {
            if let Some(s) = fuzzy_score(trimmed, sub) {
                best = Some(best.map_or(s, |b| b.max(s)));
            }
        }
        for kw in &cmd.keywords {
            if let Some(s) = fuzzy_score(trimmed, kw) {
                best = Some(best.map_or(s, |b| b.max(s)));
            }
            let kw_py = pinyin_initials(kw);
            if let Some(s) = fuzzy_score(trimmed, &kw_py) {
                best = Some(best.map_or(s, |b| b.max(s)));
            }
        }
        if let Some(s) = best {
            out.push(RankedCommand {
                command: cmd.clone(),
                score: s + mru_bonus,
                recent_rank,
            });
        }
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.command.title.cmp(&b.command.title))
    });
    out
}

// ---------------------------------------------------------------------------
// A2: Per-Project Workspace Session Recovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedTabDraft {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    pub file_path: Option<String>,
    #[serde(default)]
    pub dirty: bool,
    pub sql: String,
    #[serde(default = "default_one")]
    pub cursor_line: usize,
    #[serde(default = "default_one")]
    pub cursor_column: usize,
    #[serde(default)]
    pub connection_id: String,
    pub database_name: Option<String>,
    #[serde(default)]
    pub schema: String,
}

fn default_one() -> usize {
    1
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceLayoutPrefs {
    pub sidebar_width: Option<f32>,
    pub editor_share: Option<f32>,
    pub dark_theme: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSessionSnapshot {
    pub schema_version: u32,
    pub project_id: String,
    pub saved_at: DateTime<Utc>,
    pub active_tab_id: String,
    pub tabs: Vec<PersistedTabDraft>,
    #[serde(default)]
    pub closed_tabs: Vec<PersistedTabDraft>,
    #[serde(default)]
    pub layout: WorkspaceLayoutPrefs,
    #[serde(default = "default_true")]
    pub auto_recover: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct WorkspaceRecoveryReport {
    pub snapshot: Option<WorkspaceSessionSnapshot>,
    pub recovered_from_backup: bool,
    pub missing_connection_tab_ids: Vec<String>,
    pub auto_recover_disabled: bool,
}

pub struct WorkspaceSessionStore {
    root_dir: PathBuf,
}

impl WorkspaceSessionStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: root_dir.as_ref().to_path_buf(),
        }
    }

    fn session_paths(&self, project_id: &str) -> (PathBuf, PathBuf) {
        let safe: String = project_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let name = if safe.is_empty() { "default".to_string() } else { safe };
        let primary = self.root_dir.join(format!("workspace_{name}.json"));
        let backup = self.root_dir.join(format!("workspace_{name}.json.bak"));
        (primary, backup)
    }

    pub fn save(&self, snapshot: &WorkspaceSessionSnapshot) -> Result<()> {
        fs::create_dir_all(&self.root_dir)?;
        let (primary, backup) = self.session_paths(&snapshot.project_id);
        // Preserve previous valid snapshot as .bak before replacing
        if primary.exists() {
            if let Ok(existing) = fs::read_to_string(&primary) {
                if serde_json::from_str::<WorkspaceSessionSnapshot>(&existing).is_ok() {
                    let _ = fs::write(&backup, existing);
                }
            }
        }
        let body = serde_json::to_string_pretty(snapshot)?;
        let tmp = primary.with_extension("json.tmp");
        fs::write(&tmp, body)?;
        fs::rename(&tmp, &primary)?;
        Ok(())
    }

    pub fn load(
        &self,
        project_id: &str,
        valid_connection_ids: Option<&HashSet<String>>,
    ) -> WorkspaceRecoveryReport {
        let (primary, backup) = self.session_paths(project_id);
        let mut recovered_from_backup = false;
        let parsed = Self::try_load_file(&primary, project_id).or_else(|| {
            let bak = Self::try_load_file(&backup, project_id);
            if bak.is_some() {
                recovered_from_backup = true;
            }
            bak
        });

        let Some(snap) = parsed else {
            return WorkspaceRecoveryReport {
                snapshot: None,
                recovered_from_backup: false,
                missing_connection_tab_ids: Vec::new(),
                auto_recover_disabled: false,
            };
        };

        if !snap.auto_recover {
            return WorkspaceRecoveryReport {
                snapshot: None,
                recovered_from_backup: false,
                missing_connection_tab_ids: Vec::new(),
                auto_recover_disabled: true,
            };
        }

        let mut missing = Vec::new();
        if let Some(valid) = valid_connection_ids {
            for tab in &snap.tabs {
                if !tab.connection_id.is_empty() && !valid.contains(&tab.connection_id) {
                    missing.push(tab.id.clone());
                }
            }
        }

        WorkspaceRecoveryReport {
            snapshot: Some(snap),
            recovered_from_backup,
            missing_connection_tab_ids: missing,
            auto_recover_disabled: false,
        }
    }

    fn try_load_file(path: &Path, expected_project_id: &str) -> Option<WorkspaceSessionSnapshot> {
        let raw = fs::read_to_string(path).ok()?;
        let snap: WorkspaceSessionSnapshot = serde_json::from_str(&raw).ok()?;
        if snap.project_id != expected_project_id || snap.tabs.is_empty() {
            return None;
        }
        Some(snap)
    }
}

// ---------------------------------------------------------------------------
// A3: Unified Background Task Center
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskKind {
    QueryExport,
    GisImport,
    GisExport,
    GisConvert,
    GisMigrate,
    FileTransfer,
    BackupRestore,
    SpatialAnalysis,
    HarnessRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Queued,
    Running,
    Waiting,
    Paused,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskArtifact {
    pub label: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskLogEntry {
    pub at: DateTime<Utc>,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackgroundTaskRecord {
    pub id: String,
    pub kind: TaskKind,
    pub title: String,
    pub status: TaskStatus,
    pub progress_pct: u8,
    pub detail: Option<String>,
    pub is_write_task: bool,
    #[serde(default)]
    pub artifacts: Vec<TaskArtifact>,
    #[serde(default)]
    pub logs: Vec<TaskLogEntry>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_ref: Option<String>,
}

pub struct TaskCenterStore {
    path: PathBuf,
}

impl TaskCenterStore {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
        }
    }

    pub fn load_with_restart_recovery(&self) -> Vec<BackgroundTaskRecord> {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let Ok(mut items) = serde_json::from_str::<Vec<BackgroundTaskRecord>>(&raw) else {
            return Vec::new();
        };
        let now = Utc::now();
        for task in &mut items {
            if matches!(task.status, TaskStatus::Running | TaskStatus::Queued) {
                task.status = TaskStatus::Interrupted;
                task.updated_at = now;
                let msg = if task.is_write_task {
                    "应用重启导致任务中断，写入任务已禁止自动重试，请先核查目标状态"
                } else {
                    "应用重启导致任务中断，未确认完成"
                };
                task.detail = Some(msg.to_string());
                task.logs.push(TaskLogEntry {
                    at: now,
                    level: "warn".to_string(),
                    message: msg.to_string(),
                });
            }
        }
        items
    }

    pub fn save(&self, tasks: &[BackgroundTaskRecord]) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(tasks)?;
        fs::write(&self.path, body)?;
        Ok(())
    }

    pub fn can_auto_retry(task: &BackgroundTaskRecord) -> bool {
        !task.is_write_task && matches!(task.status, TaskStatus::Failed)
    }
}

// ---------------------------------------------------------------------------
// A4: High-Frequency Actions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InClauseOutput {
    pub sql: String,
    pub value_count: usize,
    pub has_null: bool,
    pub has_empty_string: bool,
}

pub fn format_in_clause(
    values: &[Option<String>],
    column_name: Option<&str>,
    engine: Option<DatabaseEngine>,
) -> InClauseOutput {
    let mut seen = HashSet::new();
    let mut literals = Vec::new();
    let mut has_null = false;
    let mut has_empty_string = false;

    for val in values {
        match val {
            None => has_null = true,
            Some(s) => {
                if s.is_empty() {
                    has_empty_string = true;
                }
                let lit = if !s.is_empty()
                    && (s.parse::<i64>().is_ok()
                        || (s.parse::<f64>().is_ok()
                            && !s.starts_with('0')
                            && !s.eq_ignore_ascii_case("nan")
                            && !s.eq_ignore_ascii_case("inf")))
                {
                    s.clone()
                } else {
                    format!("'{}'", s.replace('\'', "''"))
                };
                if seen.insert(lit.clone()) {
                    literals.push(lit);
                }
            }
        }
    }

    let quoted_col = column_name.map(|c| quote_col(c, engine));
    let sql = if literals.is_empty() && has_null {
        match quoted_col {
            Some(c) => format!("{c} IS NULL"),
            None => "IS NULL".to_string(),
        }
    } else {
        let list = format!("IN ({})", literals.join(", "));
        match (quoted_col, has_null) {
            (Some(c), true) => format!("({c} {list} OR {c} IS NULL)"),
            (Some(c), false) => format!("{c} {list}"),
            (None, _) => list,
        }
    };

    InClauseOutput {
        sql,
        value_count: literals.len(),
        has_null,
        has_empty_string,
    }
}

fn quote_col(col: &str, engine: Option<DatabaseEngine>) -> String {
    match engine {
        Some(DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Doris | DatabaseEngine::Starrocks | DatabaseEngine::Tidb) => {
            format!("`{}`", col.replace('`', "``"))
        }
        Some(DatabaseEngine::Sqlserver) => format!("[{}]", col.replace(']', "]]")),
        _ => format!("\"{}\"", col.replace('"', "\"\"")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlErrorLocation {
    pub line: usize,
    pub column: usize,
}

pub fn parse_sql_error_location(error_msg: &str, sql: &str) -> Option<SqlErrorLocation> {
    let lower = error_msg.to_lowercase();
    for marker in ["at character ", "position: ", "position "] {
        if let Some(idx) = lower.find(marker) {
            let rest = &lower[idx + marker.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(pos) = digits.parse::<usize>() {
                if pos >= 1 {
                    return Some(offset_to_line_col(sql, pos - 1));
                }
            }
        }
    }
    for marker in ["at line ", "line "] {
        if let Some(idx) = lower.find(marker) {
            let rest = &lower[idx + marker.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(line) = digits.parse::<usize>() {
                if line >= 1 {
                    return Some(SqlErrorLocation { line, column: 1 });
                }
            }
        }
    }
    None
}

fn offset_to_line_col(sql: &str, offset: usize) -> SqlErrorLocation {
    let mut line = 1usize;
    let mut column = 1usize;
    for (idx, ch) in sql.chars().enumerate() {
        if idx >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    SqlErrorLocation { line, column }
}

pub fn sanitize_secret_text(raw: &str) -> String {
    let mut out = raw.to_string();
    // Redact URI credentials: scheme://user:pass@host
    if let Some(scheme_idx) = out.find("://") {
        let after_scheme = scheme_idx + 3;
        if let Some(at_rel) = out[after_scheme..].find('@') {
            let auth = &out[after_scheme..after_scheme + at_rel];
            if let Some(colon) = auth.find(':') {
                let redacted = format!("{}://{}:***@{}", &out[..scheme_idx], &auth[..colon], &out[after_scheme + at_rel + 1..]);
                out = redacted;
            }
        }
    }
    for key in ["password=", "passwd=", "pwd=", "api_key=", "token=", "secret="] {
        let lower = out.to_lowercase();
        if let Some(pos) = lower.find(key) {
            let val_start = pos + key.len();
            let val_end = out[val_start..]
                .find(|c: char| c.is_whitespace() || c == ';' || c == ',')
                .map(|i| val_start + i)
                .unwrap_or(out.len());
            out.replace_range(val_start..val_end, "***");
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentObjectRecord {
    pub connection_id: String,
    pub schema: String,
    pub name: String,
    pub object_type: String,
    pub favorite: bool,
    pub last_visited_at: DateTime<Utc>,
}

pub fn require_non_empty_project(project_id: &str) -> Result<String> {
    let trimmed = project_id.trim();
    if trimmed.is_empty() {
        return Err(StorageError::Invalid("project_id cannot be empty".into()));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a1_command_palette_pinyin_fuzzy_and_mru() {
        assert_eq!(pinyin_initials("逻辑备份与恢复"), "ljbfyhf");
        let cmds = vec![
            CommandDescriptor {
                id: "backup".into(),
                title: "逻辑备份与恢复".into(),
                subtitle: None,
                category: CommandCategory::Tool,
                keywords: vec![],
                shortcut: None,
                requires_connection: true,
                disabled_reason: None,
                dangerous: false,
            },
            CommandDescriptor {
                id: "gis".into(),
                title: "进入 GIS 数据交换".into(),
                subtitle: None,
                category: CommandCategory::Gis,
                keywords: vec!["shapefile".into()],
                shortcut: None,
                requires_connection: false,
                disabled_reason: None,
                dangerous: false,
            },
        ];
        let ranked = rank_commands(&cmds, "ljbf", &[]);
        assert_eq!(ranked[0].command.id, "backup");

        let mru_ranked = rank_commands(&cmds, "", &["gis".to_string()]);
        assert_eq!(mru_ranked[0].command.id, "gis");
        assert_eq!(mru_ranked[0].recent_rank, Some(0));
    }

    #[test]
    fn a2_workspace_session_isolation_backup_and_missing_connection() {
        let dir = std::env::temp_dir().join(format!("db_studio_ws_test_{}", uuid::Uuid::new_v4()));
        let store = WorkspaceSessionStore::new(&dir);
        let snap1 = WorkspaceSessionSnapshot {
            schema_version: WORKSPACE_SESSION_SCHEMA_VERSION,
            project_id: "proj_a".into(),
            saved_at: Utc::now(),
            active_tab_id: "q1".into(),
            tabs: vec![PersistedTabDraft {
                id: "q1".into(),
                title: "日报".into(),
                pinned: true,
                file_path: None,
                dirty: true,
                sql: "SELECT 1".into(),
                cursor_line: 1,
                cursor_column: 7,
                connection_id: "deleted_conn".into(),
                database_name: None,
                schema: "public".into(),
            }],
            closed_tabs: vec![],
            layout: WorkspaceLayoutPrefs::default(),
            auto_recover: true,
        };
        store.save(&snap1).unwrap();
        let mut snap2 = snap1.clone();
        snap2.tabs[0].sql = "SELECT 2".into();
        store.save(&snap2).unwrap();

        // Corrupt primary file
        let (primary, _) = store.session_paths("proj_a");
        fs::write(&primary, "{broken-json").unwrap();

        let valid: HashSet<String> = ["other_conn".to_string()].into_iter().collect();
        let report = store.load("proj_a", Some(&valid));
        assert!(report.recovered_from_backup);
        assert_eq!(report.snapshot.unwrap().tabs[0].sql, "SELECT 1");
        assert_eq!(report.missing_connection_tab_ids, vec!["q1".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a3_task_center_restart_marks_running_interrupted_and_blocks_write_retry() {
        let path = std::env::temp_dir().join(format!("db_studio_tasks_{}.json", uuid::Uuid::new_v4()));
        let store = TaskCenterStore::new(&path);
        let now = Utc::now();
        let task = BackgroundTaskRecord {
            id: "t1".into(),
            kind: TaskKind::GisImport,
            title: "导入道路".into(),
            status: TaskStatus::Running,
            progress_pct: 55,
            detail: None,
            is_write_task: true,
            artifacts: vec![],
            logs: vec![],
            created_at: now,
            updated_at: now,
            finished_at: None,
            error: None,
            run_ref: None,
        };
        store.save(&[task]).unwrap();
        let recovered = store.load_with_restart_recovery();
        assert_eq!(recovered[0].status, TaskStatus::Interrupted);
        assert!(!TaskCenterStore::can_auto_retry(&recovered[0]));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a4_in_clause_error_location_and_sanitizer() {
        let out = format_in_clause(
            &[Some("O'Brien".into()), Some("".into()), None, Some("42".into())],
            Some("name"),
            Some(DatabaseEngine::Postgres),
        );
        assert_eq!(out.sql, "(\"name\" IN ('O''Brien', '', 42) OR \"name\" IS NULL)");
        assert!(out.has_null && out.has_empty_string);

        let loc = parse_sql_error_location("ERROR: syntax error at character 12", "SELECT 1\nFROM x").unwrap();
        assert_eq!(loc.line, 2);

        let safe = sanitize_secret_text("postgres://u:topsecret@localhost:5432/db password=abc");
        assert!(!safe.contains("topsecret"));
        assert!(!safe.contains("abc"));
    }
}
