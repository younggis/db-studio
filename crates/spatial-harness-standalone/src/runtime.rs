//! Durable CLI jobs. Short SQLite transactions protect transitions. A separate
//! process lock per job is held across I/O, so control requests remain writable.
use super::{config, report, validate_plan, Reply};
use gis_agent::{host::ExecutionHost, AgentSession, RiskLevel};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

use std::{
    io::{self, IsTerminal},
    path::PathBuf,
    time::Duration,
};

pub type Fingerprints = BTreeMap<String, String>;

pub fn fingerprint(s: &AgentSession) -> Result<Fingerprints, String> {
    let mut files = BTreeMap::new();
    for h in s.handles.values().filter(|h| !h.is_temp) {
        let path = PathBuf::from(&h.path);
        let mut paths = vec![path.clone()];
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("shp"))
        {
            for ext in ["dbf", "shx", "prj", "cpg", "qix", "sbn", "sbx"] {
                let companion = path.with_extension(ext);
                if companion.exists() {
                    paths.push(companion);
                }
            }
        }
        for file in paths {
            let mut hash = Sha256::new();
            let mut src =
                std::fs::File::open(&file).map_err(|_| format!("无法读取输入图层 {}", h.id))?;
            io::copy(&mut src, &mut hash).map_err(err)?;
            files.insert(
                file.to_string_lossy().into_owned(),
                format!("{:x}", hash.finalize()),
            );
        }
    }
    Ok(files)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn root() -> Result<PathBuf, String> {
    let dir = std::path::absolute(config::data_dir().ok_or("找不到用户数据目录")?)
        .map_err(err)?
        .join("jobs");
    std::fs::create_dir_all(&dir).map_err(err)?;
    Ok(dir)
}
fn open() -> Result<Connection, String> {
    let db = Connection::open(root()?.join("runs.sqlite3")).map_err(err)?;
    db.busy_timeout(Duration::from_secs(5)).map_err(err)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS jobs_v1 (
        id TEXT PRIMARY KEY, rev INTEGER NOT NULL, state TEXT NOT NULL,
        request TEXT, snapshot TEXT NOT NULL, cwd TEXT NOT NULL
    )",
    )
    .map_err(err)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS job_inputs_v1 (id TEXT PRIMARY KEY, hashes TEXT NOT NULL)",
    )
    .map_err(err)?;
    Ok(db)
}

struct Job {
    session: AgentSession,
    rev: i64,
    state: String,
    request: Option<String>,
    cwd: String,
}

impl Job {
    fn load(db: &Connection, id: &str) -> Result<Self, String> {
        let (rev, state, request, data, cwd): (i64, String, Option<String>, String, String) = db
            .query_row(
                "SELECT rev,state,request,snapshot,cwd FROM jobs_v1 WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map_err(err)?;
        let session: AgentSession = serde_json::from_str(&data).map_err(err)?;
        if session.run_id.as_deref() != Some(id) {
            return Err("任务 ID 不一致".into());
        }
        Ok(Self {
            session,
            rev,
            state,
            request,
            cwd,
        })
    }

    fn save(&mut self, db: &Connection, state: &str) -> Result<(), String> {
        let changed=db.execute("UPDATE jobs_v1 SET rev=rev+1,state=?1,snapshot=?2,request=NULL WHERE id=?3 AND rev=?4",
            params![state,serde_json::to_string(&self.session).map_err(err)?,self.session.run_id,self.rev]).map_err(err)?;
        if changed != 1 {
            return Err("任务版本已更新".into());
        }
        self.rev += 1;
        self.state = state.into();
        self.request = None;
        Ok(())
    }

    fn reply(&self) -> Reply {
        let mut out = report(&self.session, &self.state);
        out["sessionId"] = json!(self.session.id);
        out["revision"] = json!(self.rev);
        out["requested"] = json!(self.request);
        Ok((
            match self.state.as_str() {
                "waiting_approval" => 3,
                "failed" => 1,
                _ => 0,
            },
            out,
        ))
    }

    fn lease(&self) -> Result<Option<Connection>, String> {
        let db = Connection::open(PathBuf::from(&self.session.temp_dir).join("worker.sqlite3"))
            .map_err(err)?;
        db.busy_timeout(Duration::ZERO).map_err(err)?;
        match db.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => Ok(Some(db)),
            Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => Ok(None),
            Err(e) => Err(err(e)),
        }
    }
}

pub fn prepare(s: &AgentSession, inputs: Fingerprints) -> Reply {
    let mut conn = open()?;
    let db = conn.transaction().map_err(err)?;
    let id = s.run_id.as_deref().ok_or("运行未初始化")?;
    db.execute(
        "INSERT INTO jobs_v1(id,rev,state,snapshot,cwd) VALUES(?1,1,'paused',?2,?3)",
        params![
            id,
            serde_json::to_string(s).map_err(err)?,
            std::env::current_dir()
                .map_err(err)?
                .to_str()
                .ok_or("路径无法编码")?
        ],
    )
    .map_err(err)?;
    db.execute(
        "INSERT INTO job_inputs_v1 VALUES(?1,?2)",
        params![id, serde_json::to_string(&inputs).map_err(err)?],
    )
    .map_err(err)?;
    db.commit().map_err(err)?;
    Job::load(&conn, id)?.reply()
}

pub fn command(tokens: &[&str], json_mode: bool) -> Reply {
    let mut db = open()?;
    match tokens {
        ["jobs"] => {
            let mut stmt = db
                .prepare("SELECT id,rev,state,request FROM jobs_v1 ORDER BY rowid DESC")
                .map_err(err)?;
            let mut cursor = stmt.query([]).map_err(err)?;
            let mut rows = Vec::new();
            while let Some(row) = cursor.next().map_err(err)? {
                let id: String = row.get(0).map_err(err)?;
                let rev: i64 = row.get(1).map_err(err)?;
                let mut state: String = row.get(2).map_err(err)?;
                let request: Option<String> = row.get(3).map_err(err)?;
                if state == "running" && Job::load(&db, &id)?.lease()?.is_some() {
                    state = "interrupted".into();
                }
                rows.push(json!({"runId":id,"revision":rev,"status":state,"requested":request}));
            }
            Ok((0, json!({"jobs":rows})))
        }
        ["preview", id, selected @ ..] if selected.len() <= 2 => {
            let limit = match selected.get(1).copied() {
                None | Some("10") => 10,
                Some("100") => 100,
                Some("500") => 500,
                _ => return Err("预览级别无效".into()),
            };
            use gis_core::gdal_ffi::{gdal_preview_attributes, GdalPreviewRequest};
            let job = Job::load(&db, id)?;
            if job.state != "completed" && (selected.is_empty() || job.state != "waiting_approval")
            {
                return Err("仅可预览已完成任务".into());
            }
            let layer = job
                .session
                .plan
                .iter()
                .rev()
                .filter(|step| step.status == gis_agent::PlanStepStatus::Completed)
                .filter_map(|step| job.session.handles.get(step.output_handle.as_ref()?))
                .filter(|h| selected.first().map_or(true, |id| h.id == *id))
                .find(|h| h.is_temp && std::path::Path::new(&h.path).is_file())
                .ok_or("任务没有可预览的临时图层")?;
            let data = gdal_preview_attributes(&GdalPreviewRequest {
                path: layer.path.clone(),
                layer_name: String::new(),
                limit,
                max_bytes: Some(256 * 1024),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            })
            .map_err(err)?;
            let mut rows = data.rows;
            let mut truncated =
                data.truncated_by_bytes || layer.feature_count.is_some_and(|n| n > rows.len());
            let mut bytes = 2;
            for (idx, row) in rows.iter().enumerate() {
                bytes += serde_json::to_vec(row).map_err(err)?.len() + usize::from(idx > 0);
                if bytes > 256 * 1024 {
                    rows.truncate(idx);
                    truncated = true;
                    break;
                }
            }
            let mut result = json!({"runId":id,"featureCount":layer.feature_count,
                "geometryType":layer.geometry_type,"crs":layer.crs,"truncated":truncated});
            if !selected.is_empty() {
                let mut geometries = data.geometries;
                geometries.truncate(rows.len());
                let mut bytes = 2;
                for (idx, geometry) in geometries.iter().enumerate() {
                    bytes += serde_json::to_vec(geometry).map_err(err)?.len() + 1;
                    if bytes > 512 * 1024 {
                        geometries.truncate(idx);
                        rows.truncate(idx);
                        result["truncated"] = json!(true);
                        break;
                    }
                }
                result["geometries"] = serde_json::Value::Array(geometries);
            }
            result["rows"] =
                serde_json::Value::Array(rows.into_iter().map(serde_json::Value::Object).collect());
            Ok((0, result))
        }
        ["forget", id, revision] => {
            // Only metadata is removed here. Each host owns the lifetime of its files.
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(err)?;
            let job = Job::load(&tx, id)?;
            if !matches!(job.state.as_str(), "completed" | "failed" | "aborted")
                || revision.parse::<i64>().ok() != Some(job.rev)
            {
                return Err("仅可移除已结束且版本一致的任务".into());
            }
            tx.execute("DELETE FROM job_inputs_v1 WHERE id=?1", [id])
                .map_err(err)?;
            tx.execute("DELETE FROM jobs_v1 WHERE id=?1", [id])
                .map_err(err)?;
            tx.commit().map_err(err)?;
            Ok((
                0,
                json!({"runId":id,"sessionId":job.session.id,"status":"forgotten"}),
            ))
        }
        ["status", id] => {
            let tx = db.transaction().map_err(err)?;
            let mut job = Job::load(&tx, id)?;
            if job.state == "running" && job.lease()?.is_some() {
                job.state = "interrupted".into();
            }
            tx.commit().map_err(err)?;
            job.reply()
        }
        [action @ ("pause" | "cancel"), id, version @ ..] if version.len() <= 1 => {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(err)?;
            let mut job = Job::load(&tx, id)?;
            if version
                .first()
                .is_some_and(|v| v.parse::<i64>().ok() != Some(job.rev))
            {
                return Err("任务版本已更新".into());
            }
            if !job.session.running {
                return Err("任务已结束".into());
            }
            if job.state == "running" && job.lease()?.is_none() {
                if job.request.as_deref() != Some("cancel") {
                    tx.execute(
                        "UPDATE jobs_v1 SET request=?1 WHERE id=?2",
                        params![action, id],
                    )
                    .map_err(err)?;
                    job.request = Some(action.to_string());
                }
            } else if *action == "cancel" {
                job.session.abort_run("用户取消");
                job.save(&tx, "aborted")?;
            } else if job.state == "running" {
                return Err("步骤已中断，请核对输出并取消任务".into());
            }
            tx.commit().map_err(err)?;
            job.reply()
        }
        ["resume", id, rev, rest @ ..] => {
            let mut job = Job::load(&db, id)?;
            if rev.parse::<i64>().ok() != Some(job.rev)
                || !matches!(job.state.as_str(), "paused" | "waiting_approval")
            {
                return Err("版本过期或任务不可恢复，请先检查 status".into());
            }
            let _lease = job.lease()?.ok_or("任务正在执行")?;
            validate_plan(&job.session)?;
            if std::env::current_dir().map_err(err)? != PathBuf::from(&job.cwd) {
                return Err(format!(
                    "请在原工作目录恢复，以免相对输出路径改变：{}",
                    job.cwd
                ));
            }
            let step = rest.last() == Some(&"--step");
            let args = if step { &rest[..rest.len() - 1] } else { rest };
            match (args, job.session.checkpoints.first()) {
                ([], None) => (),
                ([decision @ ("--approve" | "--reject"), cp], Some(current))
                    if current.id == *cp =>
                {
                    let approve = *decision == "--approve";
                    if approve && current.risk == RiskLevel::L3 {
                        if json_mode || !io::stdin().is_terminal() {
                            return Err("L3 只能在交互终端批准".into());
                        }
                        eprintln!(
                            "{} {:?}，输入 yes 确认写入",
                            current.summary,
                            job.session
                                .plan
                                .iter()
                                .find(|s| s.step_id == current.step_id)
                                .map(|s| &s.args)
                        );
                        let mut answer = String::new();
                        io::stdin().read_line(&mut answer).map_err(err)?;
                        if answer.trim() != "yes" {
                            return Err("未确认，仍待审批".into());
                        }
                    }
                    job.session.resolve_checkpoint_by_id(id, cp, approve)?;
                }
                _ => return Err("检查点缺失、过期或恢复参数错误".into()),
            }
            // Phase 4 snapshots predate input fingerprints. Keep those jobs usable.
            use rusqlite::OptionalExtension;
            let expected: Option<String> = db
                .query_row("SELECT hashes FROM job_inputs_v1 WHERE id=?1", [id], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(err)?;
            if let Some(saved) = expected {
                if serde_json::from_str::<Fingerprints>(&saved).map_err(err)?
                    != fingerprint(&job.session)?
                {
                    return Err("输入文件已变化，已阻止执行。请重新创建任务".into());
                }
            } else {
                eprintln!("旧任务没有输入文件指纹，无法检查内容变化");
            }
            // The revision check also protects against cancellation during confirmation.
            job.save(&db, "running")?;
            loop {
                job.session.advance_step(ExecutionHost::default());
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(err)?;
                let request: Option<String> = tx
                    .query_row("SELECT request FROM jobs_v1 WHERE id=?1", [id], |r| {
                        r.get(0)
                    })
                    .map_err(err)?;
                let state = if !job.session.running {
                    if job.session.plan_all_completed() {
                        "completed"
                    } else {
                        "failed"
                    }
                } else if request.as_deref() == Some("cancel") {
                    job.session.abort_run("用户取消");
                    "aborted"
                } else if !job.session.checkpoints.is_empty() {
                    "waiting_approval"
                } else if step || request.as_deref() == Some("pause") {
                    "paused"
                } else {
                    "running"
                };
                job.save(&tx, state)?;
                tx.commit().map_err(err)?;
                if state != "running" {
                    return job.reply();
                }
            }
        }
        _ => Err("无效的任务指令，请查看 --help".into()),
    }
}
