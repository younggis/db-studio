//! SQLite-backed durable RunStore with conditional revision updates, idempotent command receipts,
//! atomic checkpoint consumption, resource/edge lineage, and startup crash reconciliation (T04).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use harness_core::{
    Checkpoint, CommandReceipt, ErrorCode, EventType, HarnessError, HarnessEvent, PendingControl,
    ResourceView, Risk, RunStatus, StepStatus, TaskMode, ValidatedPlan, PROTOCOL_VERSION_V2,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::workspace::ResourceBinding;

const INIT_SQL: &str = include_str!("../migrations/0001_init.sql");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepSnapshot {
    pub step_id: String,
    pub tool: String,
    pub tool_version: u32,
    pub status: StepStatus,
    pub risk: Risk,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub outputs: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<HarnessError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSnapshot {
    pub protocol_version: u32,
    pub run_id: String,
    pub owner: String,
    pub revision: u64,
    pub plan_version: u64,
    pub mode: TaskMode,
    pub status: RunStatus,
    pub last_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_step_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_checkpoint: Option<Checkpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_control: Option<PendingControl>,
    pub steps: Vec<StepSnapshot>,
    pub resources: Vec<ResourceView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<HarnessError>,
}

#[derive(Debug, Clone)]
pub struct StoredRun {
    pub plan: ValidatedPlan,
    pub snapshot: RunSnapshot,
    pub scope_id: String,
}

#[derive(Debug, Clone)]
pub struct StoredAttempt {
    pub run_id: String,
    pub step_id: String,
    pub attempt: u32,
    pub state: String,
    pub effect: String,
    pub input_digest: String,
    pub intent: Option<String>,
    pub receipt: Option<String>,
}

pub struct SqliteRunStore {
    conn: Mutex<Connection>,
    db_path: PathBuf,
}

impl SqliteRunStore {
    pub fn open(db_path: &Path) -> Result<Self, HarnessError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                HarnessError::new(
                    ErrorCode::InternalError,
                    format!("Failed to create harness state dir: {e}"),
                )
            })?;
        }
        let conn = Connection::open(db_path).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Failed to open sqlite: {e}"))
        })?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("SQLite pragma failed: {e}"))
        })?;
        conn.execute_batch(INIT_SQL).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("SQLite migration failed: {e}"),
            )
        })?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path: db_path.to_path_buf(),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn save_binding(
        &self,
        view: &ResourceView,
        binding: &ResourceBinding,
        now: &str,
    ) -> Result<(), HarnessError> {
        let conn = self.conn.lock().unwrap();
        let source_ref = serde_json::to_string(binding).unwrap();
        let meta = serde_json::to_string(&view.metadata).unwrap();
        let kind = serde_json::to_string(&view.kind).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO bindings (id, owner, scope_id, kind, label, source_ref, fingerprint, metadata, revoked, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
            params![
                view.id,
                binding.owner,
                binding.scope_id,
                kind,
                view.label,
                source_ref,
                binding.fingerprint,
                meta,
                now
            ],
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("save_binding: {e}")))?;
        Ok(())
    }

    pub fn load_binding(
        &self,
        resource_id: &str,
        owner: &str,
        scope_id: &str,
    ) -> Result<(ResourceView, ResourceBinding), HarnessError> {
        let conn = self.conn.lock().unwrap();
        let row: Option<(String, String, String, String, i64)> = conn
            .query_row(
                "SELECT kind, label, source_ref, metadata, revoked FROM bindings WHERE id = ?1 AND owner = ?2 AND scope_id = ?3",
                params![resource_id, owner, scope_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("load_binding: {e}")))?;
        let (kind_json, label, source_ref, meta_json, revoked) = row.ok_or_else(|| {
            HarnessError::new(
                ErrorCode::ScopeDenied,
                format!("Resource binding '{resource_id}' not found in scope"),
            )
        })?;
        if revoked != 0 {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                format!("Resource binding '{resource_id}' has been revoked"),
            ));
        }
        let kind = serde_json::from_str(&kind_json).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("parse kind: {e}"))
        })?;
        let binding: ResourceBinding = serde_json::from_str(&source_ref).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("parse binding: {e}"))
        })?;
        let metadata: Value = serde_json::from_str(&meta_json).unwrap_or(json!({}));
        let view = ResourceView {
            id: resource_id.to_string(),
            kind,
            label,
            version: 1,
            completeness: harness_core::Completeness::Full,
            metadata,
        };
        Ok((view, binding))
    }

    pub fn revoke_binding(&self, resource_id: &str, owner: &str) -> Result<(), HarnessError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE bindings SET revoked = 1 WHERE id = ?1 AND owner = ?2",
            params![resource_id, owner],
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("revoke_binding: {e}")))?;
        Ok(())
    }

    pub fn create_run(
        &self,
        scope_id: &str,
        plan: &ValidatedPlan,
        snapshot: &RunSnapshot,
        initial_resources: &[(ResourceView, ResourceBinding)],
        now: &str,
    ) -> Result<(), HarnessError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("begin tx: {e}"))
        })?;

        let state_str = serde_json::to_string(&snapshot.status).unwrap();
        let plan_json = serde_json::to_string(plan).unwrap();
        let snapshot_json = serde_json::to_string(snapshot).unwrap();

        tx.execute(
            "INSERT INTO runs (id, owner, scope_id, revision, state, plan_version, plan_json, snapshot_json, last_seq, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            params![
                snapshot.run_id,
                snapshot.owner,
                scope_id,
                snapshot.revision as i64,
                state_str,
                snapshot.plan_version as i64,
                plan_json,
                snapshot_json,
                snapshot.last_seq as i64,
                now
            ],
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert run: {e}")))?;

        for (view, binding) in initial_resources {
            tx.execute(
                "INSERT INTO resources (run_id, resource_id, owner, kind, label, version, completeness, metadata_json, private_binding_json, digest, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    snapshot.run_id,
                    view.id,
                    snapshot.owner,
                    serde_json::to_string(&view.kind).unwrap(),
                    view.label,
                    view.version as i64,
                    serde_json::to_string(&view.completeness).unwrap(),
                    serde_json::to_string(&view.metadata).unwrap(),
                    serde_json::to_string(binding).unwrap(),
                    binding.fingerprint,
                    now
                ],
            )
            .map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("insert resource: {e}"))
            })?;
        }

        // Emit initial runPrepared event seq=1
        tx.execute(
            "INSERT INTO events (run_id, seq, revision, event_type, step_id, payload_json, created_at)
             VALUES (?1, 1, ?2, ?3, NULL, ?4, ?5)",
            params![
                snapshot.run_id,
                snapshot.revision as i64,
                serde_json::to_string(&EventType::RunPrepared).unwrap(),
                serde_json::to_string(&json!({ "mode": snapshot.mode, "steps": snapshot.steps.len() })).unwrap(),
                now
            ],
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert event: {e}")))?;

        tx.commit().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("commit create_run: {e}"))
        })?;
        Ok(())
    }

    pub fn load_run(&self, run_id: &str, owner: &str) -> Result<StoredRun, HarnessError> {
        let conn = self.conn.lock().unwrap();
        let row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT scope_id, plan_json, snapshot_json FROM runs WHERE id = ?1 AND owner = ?2",
                params![run_id, owner],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("load_run: {e}")))?;
        let (scope_id, plan_json, snapshot_json) = row.ok_or_else(|| {
            HarnessError::new(ErrorCode::NotFound, format!("Run '{run_id}' not found"))
        })?;
        let plan: ValidatedPlan = serde_json::from_str(&plan_json).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("parse plan: {e}"))
        })?;
        let snapshot: RunSnapshot = serde_json::from_str(&snapshot_json).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("parse snapshot: {e}"))
        })?;
        Ok(StoredRun {
            plan,
            snapshot,
            scope_id,
        })
    }

    pub fn load_run_resources(
        &self,
        run_id: &str,
        owner: &str,
    ) -> Result<BTreeMap<String, (ResourceView, ResourceBinding)>, HarnessError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT resource_id, kind, label, version, completeness, metadata_json, private_binding_json
                 FROM resources WHERE run_id = ?1 AND owner = ?2 ORDER BY created_at, resource_id",
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("load_resources: {e}")))?;
        let rows = stmt
            .query_map(params![run_id, owner], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("query_resources: {e}")))?;
        let mut map = BTreeMap::new();
        for r in rows {
            let (id, kind_j, label, ver, comp_j, meta_j, bind_j) = r.map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("row_resource: {e}"))
            })?;
            let view = ResourceView {
                id: id.clone(),
                kind: serde_json::from_str(&kind_j).unwrap(),
                label,
                version: ver as u64,
                completeness: serde_json::from_str(&comp_j).unwrap(),
                metadata: serde_json::from_str(&meta_j).unwrap_or(json!({})),
            };
            let binding: ResourceBinding = serde_json::from_str(&bind_j).unwrap();
            map.insert(id, (view, binding));
        }
        Ok(map)
    }

    pub fn find_command_receipt(
        &self,
        run_id: &str,
        command_id: &str,
    ) -> Result<Option<(String, CommandReceipt)>, HarnessError> {
        let conn = self.conn.lock().unwrap();
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT request_digest, receipt_json FROM commands WHERE run_id = ?1 AND command_id = ?2",
                params![run_id, command_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("find_cmd: {e}")))?;
        match row {
            Some((digest, json)) => {
                let receipt: CommandReceipt = serde_json::from_str(&json).map_err(|e| {
                    HarnessError::new(ErrorCode::InternalError, format!("parse receipt: {e}"))
                })?;
                Ok(Some((digest, receipt)))
            }
            None => Ok(None),
        }
    }

    /// Conditionally updates run state if and only if (id, owner, revision) matches `expected_revision`.
    /// Atomically appends events, consumes checkpoint if specified, and records command receipt.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_run_update(
        &self,
        expected_revision: u64,
        snapshot: &RunSnapshot,
        new_events: &[(EventType, Option<String>, Value)],
        new_resources: &[(ResourceView, ResourceBinding)],
        new_edges: &[(String, u32, String, String, String)], // (step_id, attempt, port, resource_id, direction)
        checkpoint_create: Option<&Checkpoint>,
        checkpoint_decide: Option<(&str, &str)>, // (checkpoint_id, decision)
        command_record: Option<(&str, &str, &CommandReceipt)>, // (command_id, digest, receipt)
        now: &str,
    ) -> Result<RunSnapshot, HarnessError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("begin tx: {e}"))
        })?;

        let mut updated = snapshot.clone();
        let mut seq = updated.last_seq;
        for (ev_type, step_id, payload) in new_events {
            seq += 1;
            tx.execute(
                "INSERT INTO events (run_id, seq, revision, event_type, step_id, payload_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    updated.run_id,
                    seq as i64,
                    updated.revision as i64,
                    serde_json::to_string(ev_type).unwrap(),
                    step_id,
                    serde_json::to_string(payload).unwrap(),
                    now
                ],
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert event: {e}")))?;
        }
        updated.last_seq = seq;

        if let Some(cp) = checkpoint_create {
            tx.execute(
                "INSERT OR REPLACE INTO checkpoints (run_id, id, revision, step_id, plan_version, tool_version, risk, digest, summary, decision, decided_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL)",
                params![
                    updated.run_id,
                    cp.id,
                    cp.revision as i64,
                    cp.step_id,
                    cp.plan_version as i64,
                    cp.tool_version as i64,
                    serde_json::to_string(&cp.risk).unwrap(),
                    cp.digest,
                    cp.summary
                ],
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert cp: {e}")))?;
        }

        if let Some((cp_id, decision)) = checkpoint_decide {
            let changed = tx
                .execute(
                    "UPDATE checkpoints SET decision = ?1, decided_at = ?2 WHERE run_id = ?3 AND id = ?4 AND decision IS NULL",
                    params![decision, now, updated.run_id, cp_id],
                )
                .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("decide cp: {e}")))?;
            if changed != 1 {
                return Err(HarnessError::new(
                    ErrorCode::CheckpointStale,
                    format!("Checkpoint '{cp_id}' was already consumed or does not exist"),
                ));
            }
        }

        for (view, binding) in new_resources {
            tx.execute(
                "INSERT OR REPLACE INTO resources (run_id, resource_id, owner, kind, label, version, completeness, metadata_json, private_binding_json, digest, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    updated.run_id,
                    view.id,
                    updated.owner,
                    serde_json::to_string(&view.kind).unwrap(),
                    view.label,
                    view.version as i64,
                    serde_json::to_string(&view.completeness).unwrap(),
                    serde_json::to_string(&view.metadata).unwrap(),
                    serde_json::to_string(binding).unwrap(),
                    binding.fingerprint,
                    now
                ],
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert res: {e}")))?;
        }

        for (step_id, attempt, port, resource_id, direction) in new_edges {
            tx.execute(
                "INSERT OR IGNORE INTO edges (run_id, step_id, attempt, port, resource_id, direction)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![updated.run_id, step_id, *attempt as i64, port, resource_id, direction],
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert edge: {e}")))?;
        }

        let state_str = serde_json::to_string(&updated.status).unwrap();
        let snap_json = serde_json::to_string(&updated).unwrap();
        let pending_ctrl = updated
            .pending_control
            .map(|c| serde_json::to_string(&c).unwrap());

        let affected = tx
            .execute(
                "UPDATE runs SET revision = ?1, state = ?2, snapshot_json = ?3, last_seq = ?4, pending_control = ?5, updated_at = ?6
                 WHERE id = ?7 AND owner = ?8 AND revision = ?9",
                params![
                    updated.revision as i64,
                    state_str,
                    snap_json,
                    updated.last_seq as i64,
                    pending_ctrl,
                    now,
                    updated.run_id,
                    updated.owner,
                    expected_revision as i64
                ],
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("update run: {e}")))?;

        if affected != 1 {
            return Err(HarnessError::new(
                ErrorCode::StaleRevision,
                format!(
                    "Concurrent update detected for run '{}' (expected revision {})",
                    updated.run_id, expected_revision
                ),
            ));
        }

        if let Some((cmd_id, req_digest, receipt)) = command_record {
            let mut final_receipt = receipt.clone();
            final_receipt.last_seq = updated.last_seq;
            tx.execute(
                "INSERT INTO commands (run_id, command_id, request_digest, receipt_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    updated.run_id,
                    cmd_id,
                    req_digest,
                    serde_json::to_string(&final_receipt).unwrap(),
                    now
                ],
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert cmd: {e}")))?;
        }

        tx.commit().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("commit run_update: {e}"))
        })?;
        Ok(updated)
    }

    pub fn record_attempt_start(
        &self,
        run_id: &str,
        step_id: &str,
        effect: &str,
        input_digest: &str,
        intent: Option<&str>,
        now: &str,
    ) -> Result<u32, HarnessError> {
        let conn = self.conn.lock().unwrap();
        let next_attempt: u32 = conn
            .query_row(
                "SELECT COALESCE(MAX(attempt), 0) + 1 FROM attempts WHERE run_id = ?1 AND step_id = ?2",
                params![run_id, step_id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u32)
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("max attempt: {e}")))?;

        conn.execute(
            "INSERT INTO attempts (run_id, step_id, attempt, state, effect, input_digest, intent, started_at)
             VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?7)",
            params![run_id, step_id, next_attempt as i64, effect, input_digest, intent, now],
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("insert attempt: {e}")))?;
        Ok(next_attempt)
    }

    pub fn finish_attempt(
        &self,
        run_id: &str,
        step_id: &str,
        attempt: u32,
        state: &str,
        receipt: Option<&str>,
        error: Option<&HarnessError>,
        now: &str,
    ) -> Result<(), HarnessError> {
        let conn = self.conn.lock().unwrap();
        let err_json = error.map(|e| serde_json::to_string(e).unwrap());
        conn.execute(
            "UPDATE attempts SET state = ?1, receipt = ?2, error_json = ?3, finished_at = ?4
             WHERE run_id = ?5 AND step_id = ?6 AND attempt = ?7",
            params![state, receipt, err_json, now, run_id, step_id, attempt as i64],
        )
        .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("finish attempt: {e}")))?;
        Ok(())
    }

    pub fn load_events(
        &self,
        run_id: &str,
        owner: &str,
        after_seq: u64,
    ) -> Result<Vec<HarnessEvent>, HarnessError> {
        // Verify ownership first
        let _ = self.load_run(run_id, owner)?;
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT seq, revision, event_type, step_id, payload_json
                 FROM events WHERE run_id = ?1 AND seq > ?2 ORDER BY seq ASC",
            )
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("prep events: {e}")))?;
        let rows = stmt
            .query_map(params![run_id, after_seq as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("query events: {e}")))?;
        let mut out = Vec::new();
        for r in rows {
            let (seq, rev, et_json, step_id, payload_json) = r.map_err(|e| {
                HarnessError::new(ErrorCode::InternalError, format!("row event: {e}"))
            })?;
            out.push(HarnessEvent {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: run_id.to_string(),
                revision: rev as u64,
                seq: seq as u64,
                event_type: serde_json::from_str(&et_json).unwrap(),
                step_id,
                payload: serde_json::from_str(&payload_json).unwrap_or(json!({})),
            });
        }
        Ok(out)
    }

    /// Startup crash recovery: marks any in-flight `running` runs/attempts as `interrupted`
    /// (with `EFFECT_UNKNOWN` when external write was in progress). Never auto-replays!
    pub fn reconcile_interrupted(&self, now: &str) -> Result<Vec<String>, HarnessError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("begin reconcile: {e}"))
        })?;

        let mut interrupted_ids = Vec::new();
        {
            let mut stmt = tx
                .prepare("SELECT id, owner, revision, snapshot_json FROM runs WHERE state = '\"running\"'")
                .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("reconcile query: {e}")))?;
            let rows: Vec<(String, String, i64, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("reconcile map: {e}")))?
                .filter_map(Result::ok)
                .collect();

            for (run_id, _owner, rev, snap_json) in rows {
                let mut snap: RunSnapshot = match serde_json::from_str(&snap_json) {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                snap.revision = (rev as u64) + 1;
                snap.status = RunStatus::Interrupted;
                snap.last_seq += 1;
                for st in &mut snap.steps {
                    if st.status == StepStatus::Running {
                        st.status = StepStatus::Interrupted;
                        st.error = Some(HarnessError::new(
                            ErrorCode::EffectUnknown,
                            "Process terminated while step was running; inspect before retry",
                        ));
                    }
                }
                snap.error = Some(HarnessError::new(
                    ErrorCode::EffectUnknown,
                    "Run interrupted by unexpected process termination",
                ));

                tx.execute(
                    "UPDATE attempts SET state = 'interrupted', finished_at = ?1 WHERE run_id = ?2 AND state = 'running'",
                    params![now, run_id],
                )
                .ok();
                tx.execute(
                    "UPDATE runs SET revision = ?1, state = '\"interrupted\"', snapshot_json = ?2, last_seq = ?3, updated_at = ?4 WHERE id = ?5",
                    params![
                        snap.revision as i64,
                        serde_json::to_string(&snap).unwrap(),
                        snap.last_seq as i64,
                        now,
                        run_id
                    ],
                )
                .ok();
                tx.execute(
                    "INSERT INTO events (run_id, seq, revision, event_type, step_id, payload_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
                    params![
                        run_id,
                        snap.last_seq as i64,
                        snap.revision as i64,
                        serde_json::to_string(&EventType::RunStateChanged).unwrap(),
                        serde_json::to_string(&json!({ "status": "interrupted", "reason": "reconciled_after_restart" })).unwrap(),
                        now
                    ],
                )
                .ok();
                interrupted_ids.push(run_id);
            }
        }

        tx.commit().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("commit reconcile: {e}"))
        })?;
        Ok(interrupted_ids)
    }

    pub fn list_runs_for_owner(&self, owner: &str) -> Result<Vec<RunSnapshot>, HarnessError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT snapshot_json FROM runs WHERE owner = ?1 ORDER BY updated_at DESC")
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("list_runs: {e}")))?;
        let rows = stmt
            .query_map(params![owner], |r| r.get::<_, String>(0))
            .map_err(|e| HarnessError::new(ErrorCode::InternalError, format!("list_runs map: {e}")))?;
        let mut out = Vec::new();
        for r in rows.flatten() {
            if let Ok(snap) = serde_json::from_str::<RunSnapshot>(&r) {
                out.push(snap);
            }
        }
        Ok(out)
    }
}
