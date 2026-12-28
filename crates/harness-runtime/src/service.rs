//! HarnessService — single application entry point for Spatial Harness V2 across
//! Tauri, app-native, standalone CLI, and standalone Web.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use harness_core::{
    compile_plan, transition, CapabilitiesResponse, Checkpoint, Command, CommandEnvelope,
    CommandReceipt, Effect, ErrorCode, EventType, HarnessError, HarnessEvent, InputRef, Limits,
    PendingControl, PlanDraft, ResourceKind, ResourceView, Risk, RunState, RunStatus, ScopeView,
    StepStatus, TaskMode, ToolDescribeResponse, ToolName, ToolSearchRequest, ToolSearchResponse,
    PROTOCOL_VERSION_V2,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::artifacts::{cleanup_orphan_staging, promote_staging_dir, run_artifacts_dir, run_staging_dir};
use crate::ports::{Clock, DatabasePort, SystemClock};
use crate::registry::{
    compute_inputs_digest, PreflightContext, StepContext, ToolRegistry,
};
use crate::store::{RunSnapshot, SqliteRunStore, StepSnapshot};
use crate::workspace::{sha256_file, Grant, ResourceBinding, Workspace};

pub struct HarnessService {
    data_root: PathBuf,
    store: SqliteRunStore,
    registry: ToolRegistry,
    limits: Limits,
    clock: Arc<dyn Clock>,
    database: Option<Arc<dyn DatabasePort>>,
    run_locks: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
    cancel_flags: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    pub runtime_version: String,
}

impl HarnessService {
    pub fn open(
        data_root: &Path,
        registry: ToolRegistry,
        limits: Limits,
    ) -> Result<Self, HarnessError> {
        let db_path = data_root.join("state.sqlite");
        let store = SqliteRunStore::open(&db_path)?;
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let svc = Self {
            data_root: data_root.to_path_buf(),
            store,
            registry,
            limits,
            clock,
            database: None,
            run_locks: Mutex::new(BTreeMap::new()),
            cancel_flags: Mutex::new(BTreeMap::new()),
            runtime_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        let _ = svc.reconcile();
        Ok(svc)
    }

    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    pub fn with_database(mut self, db: Arc<dyn DatabasePort>) -> Self {
        self.database = Some(db);
        self
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    pub fn reconcile(&self) -> Result<Vec<String>, HarnessError> {
        let now = self.clock.now_rfc3339();
        let interrupted = self.store.reconcile_interrupted(&now)?;
        let _ = cleanup_orphan_staging(&self.data_root);
        Ok(interrupted)
    }

    pub fn capabilities(&self, scope: &ScopeView) -> CapabilitiesResponse {
        let mut modes = BTreeSet::new();
        match scope.max_mode {
            TaskMode::Hybrid => {
                modes.insert(TaskMode::Spatial);
                modes.insert(TaskMode::General);
                modes.insert(TaskMode::Hybrid);
            }
            TaskMode::Spatial => {
                modes.insert(TaskMode::Spatial);
            }
            TaskMode::General => {
                modes.insert(TaskMode::General);
            }
        }

        let tools = self
            .registry
            .catalog()
            .all_specs()
            .into_iter()
            .map(|spec| {
                let (availability, missing_reasons) =
                    self.registry.catalog().evaluate_availability(spec, scope, None);
                harness_core::ToolSummary {
                    name: spec.name.clone(),
                    tool_version: spec.tool_version,
                    kind: spec.kind,
                    title: spec.title.clone(),
                    description: spec.description.clone(),
                    min_risk: spec.min_risk,
                    availability,
                    missing_reasons,
                }
            })
            .collect();

        let mut unavailable_reasons = Vec::new();
        if !scope.features.contains("gis") {
            unavailable_reasons.push("feature:gis not enabled on this host".into());
        }
        if self.database.is_none() {
            unavailable_reasons.push("port:database not configured on this host".into());
        }

        CapabilitiesResponse {
            protocol_version: PROTOCOL_VERSION_V2,
            runtime_version: self.runtime_version.clone(),
            catalog_revision: self.registry.catalog().revision(),
            modes,
            features: scope.features.clone(),
            limits: self.limits.clone(),
            control_commands: vec![
                "start".into(),
                "pause".into(),
                "resume".into(),
                "approve".into(),
                "reject".into(),
                "cancel".into(),
            ],
            tools,
            unavailable_reasons,
        }
    }

    pub fn tool_search(&self, req: &ToolSearchRequest, scope: &ScopeView) -> ToolSearchResponse {
        self.registry.catalog().search(req, scope)
    }

    pub fn tool_describe(
        &self,
        name: &str,
        version: Option<u32>,
        scope: &ScopeView,
    ) -> Result<ToolDescribeResponse, HarnessError> {
        let tn = ToolName::parse(name)?;
        self.registry.catalog().describe(&tn, version, scope)
    }

    pub fn bind(
        &self,
        grant: &Grant,
        path: &Path,
        kind: ResourceKind,
    ) -> Result<ResourceView, HarnessError> {
        let resource_id = format!("res-{}", Uuid::new_v4().simple());
        let (view, binding) = Workspace::bind(grant, resource_id, path, kind)?;
        let now = self.clock.now_rfc3339();
        self.store.save_binding(&view, &binding, &now)?;
        Ok(view)
    }

    pub fn revoke_binding(&self, resource_id: &str, owner: &str) -> Result<(), HarnessError> {
        self.store.revoke_binding(resource_id, owner)
    }

    pub fn prepare(
        &self,
        scope: &ScopeView,
        grant: &Grant,
        draft: PlanDraft,
        slot_bindings: &BTreeMap<String, String>,
    ) -> Result<RunSnapshot, HarnessError> {
        if scope.owner != grant.owner || scope.scope_id != grant.scope_id {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Scope and grant owner/scope_id mismatch",
            ));
        }

        // Load and verify every bound slot resource against the current grant.
        let mut enriched_scope = scope.clone();
        let mut initial_resources: Vec<(ResourceView, ResourceBinding)> = Vec::new();
        for (_slot, res_id) in slot_bindings {
            let (view, binding) =
                self.store
                    .load_binding(res_id, &grant.owner, &grant.scope_id)?;
            // Re-verify path containment and fingerprint right now.
            if binding.kind != ResourceKind::Directory {
                let _ = Workspace::open(&binding, grant)?;
            } else {
                let _ = Workspace::validate_path_in_grant(&binding.path, grant)?;
            }
            enriched_scope.resources.insert(view.id.clone(), view.clone());
            initial_resources.push((view, binding));
        }

        let plan = compile_plan(
            draft,
            slot_bindings,
            self.registry.catalog(),
            &enriched_scope,
            &self.limits,
        )?;

        let run_id = format!("run-{}", Uuid::new_v4().simple());
        let steps: Vec<StepSnapshot> = plan
            .execution_order
            .iter()
            .map(|sid| {
                let vs = plan
                    .steps
                    .iter()
                    .find(|s| s.call.step_id == *sid)
                    .expect("step in execution_order");
                StepSnapshot {
                    step_id: sid.clone(),
                    tool: vs.call.tool.as_str().to_string(),
                    tool_version: vs.call.tool_version,
                    status: StepStatus::Pending,
                    risk: vs.call.effective_risk,
                    summary: None,
                    outputs: BTreeMap::new(),
                    error: None,
                }
            })
            .collect();

        let snapshot = RunSnapshot {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: run_id.clone(),
            owner: scope.owner.clone(),
            revision: 1,
            plan_version: plan.plan_version,
            mode: plan.mode,
            status: RunStatus::Prepared,
            last_seq: 1,
            active_step_id: None,
            pending_checkpoint: None,
            pending_control: None,
            steps,
            resources: initial_resources.iter().map(|(v, _)| v.clone()).collect(),
            error: None,
        };

        let now = self.clock.now_rfc3339();
        self.store
            .create_run(&scope.scope_id, &plan, &snapshot, &initial_resources, &now)?;
        Ok(snapshot)
    }

    pub fn snapshot(&self, run_id: &str, owner: &str) -> Result<RunSnapshot, HarnessError> {
        Ok(self.store.load_run(run_id, owner)?.snapshot)
    }

    pub fn list_runs(&self, owner: &str) -> Result<Vec<RunSnapshot>, HarnessError> {
        self.store.list_runs_for_owner(owner)
    }

    pub fn events(
        &self,
        run_id: &str,
        owner: &str,
        after_seq: u64,
    ) -> Result<Vec<HarnessEvent>, HarnessError> {
        self.store.load_events(run_id, owner, after_seq)
    }

    /// Tool #30: `artifact_list` — lists committed artifacts for a run (filtered by owner & optional kind).
    pub fn artifact_list(
        &self,
        run_id: &str,
        owner: &str,
        kind_filter: Option<ResourceKind>,
    ) -> Result<Vec<ResourceView>, HarnessError> {
        let resources = self.store.load_run_resources(run_id, owner)?;
        let out = resources
            .into_values()
            .map(|(v, _)| v)
            .filter(|v| kind_filter.map(|k| v.kind == k).unwrap_or(true))
            .collect();
        Ok(out)
    }

    /// Opens a committed artifact safely after verifying owner and run membership.
    pub fn open_artifact(
        &self,
        run_id: &str,
        resource_id: &str,
        owner: &str,
    ) -> Result<(ResourceView, PathBuf), HarnessError> {
        let resources = self.store.load_run_resources(run_id, owner)?;
        let (view, binding) = resources.get(resource_id).ok_or_else(|| {
            HarnessError::new(
                ErrorCode::NotFound,
                format!("Artifact '{resource_id}' not found in run '{run_id}'"),
            )
        })?;
        if !binding.path.exists() {
            return Err(HarnessError::new(
                ErrorCode::NotFound,
                format!("Artifact file for '{resource_id}' is missing on disk"),
            ));
        }
        Ok((view.clone(), binding.path.clone()))
    }

    /// Dispatches a control command with idempotency (`commandId`), optimistic concurrency
    /// (`expectedRevision`), and state transition validation.
    pub fn dispatch(
        &self,
        owner: &str,
        envelope: CommandEnvelope,
    ) -> Result<CommandReceipt, HarnessError> {
        if envelope.protocol_version != PROTOCOL_VERSION_V2 {
            return Err(HarnessError::new(
                ErrorCode::ProtocolUnsupported,
                format!("Unsupported protocolVersion {}", envelope.protocol_version),
            ));
        }

        let req_digest = digest_json(&envelope);

        // Idempotency check
        if let Some((prev_digest, prev_receipt)) = self
            .store
            .find_command_receipt(&envelope.run_id, &envelope.command_id)?
        {
            if prev_digest != req_digest {
                return Err(HarnessError::new(
                    ErrorCode::CommandConflict,
                    format!(
                        "Command id '{}' was already used with a different payload",
                        envelope.command_id
                    ),
                ));
            }
            return Ok(prev_receipt);
        }

        let stored = self.store.load_run(&envelope.run_id, owner)?;
        let snap = stored.snapshot;

        if snap.revision != envelope.expected_revision {
            return Err(HarnessError::new(
                ErrorCode::StaleRevision,
                format!(
                    "Expected revision {} but current revision is {}",
                    envelope.expected_revision, snap.revision
                ),
            ));
        }

        let cur_state = RunState {
            run_id: snap.run_id.clone(),
            owner: snap.owner.clone(),
            revision: snap.revision,
            plan_version: snap.plan_version,
            status: snap.status,
            active_step_id: snap.active_step_id.clone(),
            pending_checkpoint: snap.pending_checkpoint.clone(),
            pending_control: snap.pending_control,
        };

        let tr = transition(&cur_state, envelope.command.clone())?;

        // Signal cancellation immediately to any in-flight step
        if matches!(envelope.command, Command::Cancel { .. }) {
            self.signal_cancel(&envelope.run_id);
        }

        let mut next_snap = snap.clone();
        next_snap.revision = tr.next_state.revision;
        next_snap.status = tr.next_state.status;
        next_snap.pending_checkpoint = tr.next_state.pending_checkpoint.clone();
        next_snap.pending_control = tr.next_state.pending_control;

        let cp_decide: Option<(String, &str)> = match &envelope.command {
            Command::Approve { checkpoint_id } => Some((checkpoint_id.clone(), "approved")),
            Command::Reject { checkpoint_id, .. } => {
                for s in &mut next_snap.steps {
                    if s.status == StepStatus::AwaitingApproval || s.status == StepStatus::Pending {
                        s.status = StepStatus::Cancelled;
                    }
                }
                Some((checkpoint_id.clone(), "rejected"))
            }
            Command::Cancel { .. } if next_snap.status == RunStatus::Cancelled => {
                for s in &mut next_snap.steps {
                    if matches!(
                        s.status,
                        StepStatus::Pending | StepStatus::AwaitingApproval
                    ) {
                        s.status = StepStatus::Cancelled;
                    }
                }
                None
            }
            _ => None,
        };

        let events = vec![(
            EventType::RunStateChanged,
            next_snap.active_step_id.clone(),
            json!({
                "status": next_snap.status,
                "command": envelope.command,
                "action": tr.action,
            }),
        )];

        let receipt = CommandReceipt {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: next_snap.run_id.clone(),
            command_id: envelope.command_id.clone(),
            accepted: true,
            revision: next_snap.revision,
            state: next_snap.status,
            last_seq: next_snap.last_seq,
            error: None,
        };

        let now = self.clock.now_rfc3339();
        let committed = self.store.commit_run_update(
            envelope.expected_revision,
            &next_snap,
            &events,
            &[],
            &[],
            None,
            cp_decide.as_ref().map(|(id, d)| (id.as_str(), *d)),
            Some((&envelope.command_id, &req_digest, &receipt)),
            &now,
        )?;

        Ok(CommandReceipt {
            last_seq: committed.last_seq,
            ..receipt
        })
    }

    /// Advances the run by at most ONE step.
    /// Stops when reaching `awaitingApproval`, `paused`, `cancelled`, `failed`, or `succeeded`.
    pub fn step_once(&self, run_id: &str, grant: &Grant) -> Result<RunSnapshot, HarnessError> {
        let run_lock = self.get_run_lock(run_id);
        let _guard = run_lock.lock().unwrap();

        let stored = self.store.load_run(run_id, &grant.owner)?;
        let mut snap = stored.snapshot;

        if snap.status != RunStatus::Running {
            return Ok(snap);
        }

        // Check pending control before starting a new step
        if let Some(ctrl) = snap.pending_control {
            let expected = snap.revision;
            snap.revision += 1;
            snap.pending_control = None;
            snap.status = match ctrl {
                PendingControl::Cancel => {
                    for s in &mut snap.steps {
                        if s.status == StepStatus::Pending {
                            s.status = StepStatus::Cancelled;
                        }
                    }
                    RunStatus::Cancelled
                }
                PendingControl::Pause => RunStatus::Paused,
            };
            let now = self.clock.now_rfc3339();
            return self.store.commit_run_update(
                expected,
                &snap,
                &[(
                    EventType::RunStateChanged,
                    None,
                    json!({ "status": snap.status, "controlApplied": ctrl }),
                )],
                &[],
                &[],
                None,
                None,
                None,
                &now,
            );
        }

        // Find next pending or awaiting-approval step
        let next_idx = snap.steps.iter().position(|s| {
            matches!(
                s.status,
                StepStatus::Pending | StepStatus::AwaitingApproval
            )
        });
        let Some(step_idx) = next_idx else {
            // All steps done -> Succeeded
            let expected = snap.revision;
            snap.revision += 1;
            snap.status = RunStatus::Succeeded;
            snap.active_step_id = None;
            let now = self.clock.now_rfc3339();
            return self.store.commit_run_update(
                expected,
                &snap,
                &[(
                    EventType::RunStateChanged,
                    None,
                    json!({ "status": "succeeded" }),
                )],
                &[],
                &[],
                None,
                None,
                None,
                &now,
            );
        };

        let step_id = snap.steps[step_idx].step_id.clone();
        let validated_step = stored
            .plan
            .steps
            .iter()
            .find(|s| s.call.step_id == step_id)
            .ok_or_else(|| HarnessError::new(ErrorCode::InternalError, "Step missing in plan"))?;

        let executor = self
            .registry
            .get(&validated_step.call.tool, validated_step.call.tool_version)
            .ok_or_else(|| {
                HarnessError::new(
                    ErrorCode::ToolUnavailable,
                    format!(
                        "No executor registered for {}@v{}",
                        validated_step.call.tool, validated_step.call.tool_version
                    ),
                )
                .with_step(step_id.clone())
            })?;

        // Resolve input bindings for this step & re-verify workspace bindings against current grant
        let all_resources = self.store.load_run_resources(run_id, &grant.owner)?;
        let mut step_inputs: BTreeMap<String, Vec<ResourceBinding>> = BTreeMap::new();
        for (port_name, refs) in &validated_step.call.inputs {
            let mut bindings = Vec::new();
            for r in refs {
                match r {
                    InputRef::Slot { slot } => {
                        let res_id = stored.plan.slot_bindings.get(slot).ok_or_else(|| {
                            HarnessError::new(
                                ErrorCode::PortMissing,
                                format!("Unbound slot '{slot}'"),
                            )
                            .with_step(step_id.clone())
                        })?;
                        let (_v, b) = all_resources.get(res_id).ok_or_else(|| {
                            HarnessError::new(ErrorCode::ScopeDenied, "Resource not found")
                        })?;
                        // Re-verify external file integrity & grant before every step!
                        if b.kind != ResourceKind::Directory {
                            let _ = Workspace::open(b, grant)?;
                        } else {
                            let _ = Workspace::validate_path_in_grant(&b.path, grant)?;
                        }
                        bindings.push(b.clone());
                    }
                    InputRef::StepOutput {
                        step_id: up_id,
                        port: up_port,
                    } => {
                        let up_step = snap
                            .steps
                            .iter()
                            .find(|s| s.step_id == *up_id)
                            .ok_or_else(|| {
                                HarnessError::new(ErrorCode::DanglingRef, "Upstream step missing")
                            })?;
                        let res_ids = up_step.outputs.get(up_port).ok_or_else(|| {
                            HarnessError::new(
                                ErrorCode::PortMissing,
                                format!("Upstream '{up_id}.{up_port}' produced no output"),
                            )
                            .with_step(step_id.clone())
                        })?;
                        for res_id in res_ids {
                            let (_v, b) = all_resources.get(res_id).ok_or_else(|| {
                                HarnessError::new(
                                    ErrorCode::NotFound,
                                    format!("Artifact '{res_id}' missing"),
                                )
                            })?;
                            bindings.push(b.clone());
                        }
                    }
                }
            }
            step_inputs.insert(port_name.clone(), bindings);
        }

        let preflight = PreflightContext {
            run_id,
            owner: &grant.owner,
            grant,
            inputs: &step_inputs,
            max_output_bytes: self.limits.max_output_bytes,
            database: self.database.as_deref(),
        };
        let prepared = executor.prepare(&validated_step.call, &preflight)?;

        // Check approval gate: L2/L3 steps require a consumed checkpoint matching digest!
        let requires_approval = validated_step.call.effective_risk >= Risk::L2;
        if requires_approval {
            let expected_digest = compute_approval_digest(
                &grant.owner,
                run_id,
                &step_id,
                snap.plan_version,
                validated_step.call.tool_version,
                &validated_step.call.params,
                &prepared.input_digest,
                grant.grant_version,
            );
            let approved = snap
                .pending_checkpoint
                .as_ref()
                .map(|cp| {
                    cp.consumed
                        && cp.step_id == step_id
                        && cp.plan_version == snap.plan_version
                        && cp.digest == expected_digest
                })
                .unwrap_or(false);

            if !approved {
                // If an approved checkpoint existed but digest changed, return INPUT_CHANGED!
                if let Some(prev_cp) = &snap.pending_checkpoint {
                    if prev_cp.consumed && prev_cp.step_id == step_id && prev_cp.digest != expected_digest {
                        let expected = snap.revision;
                        snap.revision += 1;
                        snap.pending_checkpoint = None;
                        snap.status = RunStatus::Failed;
                        let err = HarnessError::new(
                            ErrorCode::InputChanged,
                            "Input or grant changed after approval; checkpoint invalidated",
                        )
                        .with_step(step_id.clone());
                        snap.steps[step_idx].status = StepStatus::Failed;
                        snap.steps[step_idx].error = Some(err.clone());
                        snap.error = Some(err);
                        let now = self.clock.now_rfc3339();
                        return self.store.commit_run_update(
                            expected,
                            &snap,
                            &[(
                                EventType::RunStateChanged,
                                Some(step_id),
                                json!({ "status": "failed", "code": "INPUT_CHANGED" }),
                            )],
                            &[],
                            &[],
                            None,
                            None,
                            None,
                            &now,
                        );
                    }
                }

                let expected = snap.revision;
                let cp = Checkpoint {
                    id: format!("cp-{}", Uuid::new_v4().simple()),
                    step_id: step_id.clone(),
                    revision: expected + 1,
                    plan_version: snap.plan_version,
                    tool_version: validated_step.call.tool_version,
                    risk: validated_step.call.effective_risk,
                    digest: expected_digest,
                    summary: prepared.summary.clone(),
                    consumed: false,
                };
                snap.revision = expected + 1;
                snap.status = RunStatus::AwaitingApproval;
                snap.active_step_id = Some(step_id.clone());
                snap.steps[step_idx].status = StepStatus::AwaitingApproval;
                snap.pending_checkpoint = Some(cp.clone());
                let now = self.clock.now_rfc3339();
                return self.store.commit_run_update(
                    expected,
                    &snap,
                    &[(
                        EventType::ApprovalRequested,
                        Some(step_id),
                        json!({
                            "checkpointId": cp.id,
                            "risk": cp.risk,
                            "summary": cp.summary,
                        }),
                    )],
                    &[],
                    &[],
                    Some(&cp),
                    None,
                    None,
                    &now,
                );
            }
        }

        // Record attempt start BEFORE any I/O
        let now_start = self.clock.now_rfc3339();
        let effect_str = serde_json::to_string(&validated_step.call.effect).unwrap();
        let attempt_num = self.store.record_attempt_start(
            run_id,
            &step_id,
            &effect_str,
            &prepared.input_digest,
            Some(&prepared.summary),
            &now_start,
        )?;

        // Mark step as Running in snapshot (short tx)
        let rev_before_run = snap.revision;
        snap.revision += 1;
        snap.active_step_id = Some(step_id.clone());
        snap.steps[step_idx].status = StepStatus::Running;
        snap.pending_checkpoint = None;
        let _ = self.store.commit_run_update(
            rev_before_run,
            &snap,
            &[(
                EventType::StepStarted,
                Some(step_id.clone()),
                json!({ "tool": validated_step.call.tool, "attempt": attempt_num }),
            )],
            &[],
            &[],
            None,
            None,
            None,
            &now_start,
        )?;

        // Create isolated staging directory for this attempt
        let attempt_tag = format!("{step_id}_a{attempt_num}");
        let staging_dir = run_staging_dir(&self.data_root, run_id, &attempt_tag);
        fs::create_dir_all(&staging_dir).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Failed to create staging dir: {e}"),
            )
        })?;

        let cancel_flag = self.get_cancel_flag(run_id);
        let mut step_ctx = StepContext::new(
            run_id,
            &step_id,
            &grant.owner,
            grant,
            &staging_dir,
            self.limits.max_output_bytes,
            cancel_flag.clone(),
            self.database.as_deref(),
            &all_resources,
        );

        let exec_res = executor.execute(prepared, &mut step_ctx);
        let now_end = self.clock.now_rfc3339();

        // Check if cancellation arrived before commit
        let latest = self.store.load_run(run_id, &grant.owner)?.snapshot;
        let cancel_requested = cancel_flag.load(Ordering::SeqCst)
            || latest.pending_control == Some(PendingControl::Cancel);

        if cancel_requested {
            let _ = fs::remove_dir_all(&staging_dir);
            let _ = self.store.finish_attempt(
                run_id,
                &step_id,
                attempt_num,
                "cancelled",
                None,
                None,
                &now_end,
            );
            let mut cancelled_snap = latest;
            let expected = cancelled_snap.revision;
            cancelled_snap.revision += 1;
            cancelled_snap.status = RunStatus::Cancelled;
            cancelled_snap.pending_control = None;
            cancelled_snap.active_step_id = None;
            for s in &mut cancelled_snap.steps {
                if matches!(s.status, StepStatus::Running | StepStatus::Pending) {
                    s.status = StepStatus::Cancelled;
                }
            }
            return self.store.commit_run_update(
                expected,
                &cancelled_snap,
                &[(
                    EventType::RunStateChanged,
                    Some(step_id),
                    json!({ "status": "cancelled" }),
                )],
                &[],
                &[],
                None,
                None,
                None,
                &now_end,
            );
        }

        match exec_res {
            Ok(outcome) => {
                // Promote staging directory atomically to immutable artifacts dir
                let committed_dir = run_artifacts_dir(&self.data_root, run_id, &attempt_tag);
                promote_staging_dir(&staging_dir, &committed_dir)?;

                let mut new_resources = Vec::new();
                let mut new_edges = Vec::new();
                let mut step_outputs: BTreeMap<String, Vec<String>> = BTreeMap::new();

                // Record input edges
                for (port_name, b_list) in &step_inputs {
                    for b in b_list {
                        new_edges.push((
                            step_id.clone(),
                            attempt_num,
                            port_name.clone(),
                            b.resource_id.clone(),
                            "in".to_string(),
                        ));
                    }
                }

                // Register each staged output
                for out in &outcome.outputs {
                    let final_path = committed_dir.join(&out.relative_path);
                    let (fp, size_bytes) = sha256_file(&final_path)?;
                    let res_id = format!("art-{}", Uuid::new_v4().simple());
                    let view = ResourceView {
                        id: res_id.clone(),
                        kind: out.kind,
                        label: out.label.clone(),
                        version: 1,
                        completeness: out.completeness,
                        metadata: out.metadata.clone(),
                    };
                    let binding = ResourceBinding {
                        resource_id: res_id.clone(),
                        owner: grant.owner.clone(),
                        scope_id: grant.scope_id.clone(),
                        kind: out.kind,
                        label: out.label.clone(),
                        path: final_path,
                        companion_paths: vec![],
                        fingerprint: fp,
                        size_bytes,
                        grant_version: grant.grant_version,
                    };
                    step_outputs
                        .entry(out.port.clone())
                        .or_default()
                        .push(res_id.clone());
                    new_edges.push((
                        step_id.clone(),
                        attempt_num,
                        out.port.clone(),
                        res_id,
                        "out".to_string(),
                    ));
                    new_resources.push((view, binding));
                }

                let mut next_snap = latest;
                let expected = next_snap.revision;
                next_snap.revision += 1;
                next_snap.active_step_id = None;
                for (v, _) in &new_resources {
                    next_snap.resources.push(v.clone());
                }

                let mut events = vec![(
                    EventType::ArtifactCommitted,
                    Some(step_id.clone()),
                    json!({
                        "outputs": step_outputs,
                        "summary": outcome.summary,
                        "warnings": outcome.warnings,
                    }),
                )];

                if let Some(passed) = outcome.verification_passed {
                    events.push((
                        EventType::VerificationCompleted,
                        Some(step_id.clone()),
                        json!({
                            "passed": passed,
                            "diagnostics": outcome.diagnostics,
                        }),
                    ));
                    if !passed {
                        let verify_err = HarnessError::new(
                            ErrorCode::VerifyFailed,
                            outcome.summary.clone(),
                        )
                        .with_step(step_id.clone())
                        .with_details(outcome.diagnostics.clone());
                        next_snap.steps[step_idx].status = StepStatus::Failed;
                        next_snap.steps[step_idx].summary = Some(outcome.summary);
                        next_snap.steps[step_idx].outputs = step_outputs;
                        next_snap.steps[step_idx].error = Some(verify_err.clone());
                        next_snap.status = RunStatus::Failed;
                        next_snap.error = Some(verify_err.clone());
                        for rem in &mut next_snap.steps[step_idx + 1..] {
                            rem.status = StepStatus::Skipped;
                        }
                        self.store.finish_attempt(
                            run_id,
                            &step_id,
                            attempt_num,
                            "failed",
                            None,
                            Some(&verify_err),
                            &now_end,
                        )?;
                        return self.store.commit_run_update(
                            expected,
                            &next_snap,
                            &events,
                            &new_resources,
                            &new_edges,
                            None,
                            None,
                            None,
                            &now_end,
                        );
                    }
                }

                next_snap.steps[step_idx].status = StepStatus::Succeeded;
                next_snap.steps[step_idx].summary = Some(outcome.summary);
                next_snap.steps[step_idx].outputs = step_outputs;

                // If that was the last step, mark run Succeeded immediately
                let all_done = next_snap
                    .steps
                    .iter()
                    .all(|s| s.status == StepStatus::Succeeded);
                if all_done {
                    next_snap.status = RunStatus::Succeeded;
                    events.push((
                        EventType::RunStateChanged,
                        None,
                        json!({ "status": "succeeded" }),
                    ));
                }

                self.store.finish_attempt(
                    run_id,
                    &step_id,
                    attempt_num,
                    "succeeded",
                    Some("committed"),
                    None,
                    &now_end,
                )?;

                self.store.commit_run_update(
                    expected,
                    &next_snap,
                    &events,
                    &new_resources,
                    &new_edges,
                    None,
                    None,
                    None,
                    &now_end,
                )
            }
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                let is_unknown = err.code == ErrorCode::EffectUnknown
                    || validated_step.call.effect == Effect::ExternalWrite;
                let attempt_state = if is_unknown { "interrupted" } else { "failed" };
                self.store.finish_attempt(
                    run_id,
                    &step_id,
                    attempt_num,
                    attempt_state,
                    None,
                    Some(&err),
                    &now_end,
                )?;

                let mut next_snap = latest;
                let expected = next_snap.revision;
                next_snap.revision += 1;
                next_snap.active_step_id = None;
                next_snap.steps[step_idx].status = if is_unknown {
                    StepStatus::Interrupted
                } else {
                    StepStatus::Failed
                };
                next_snap.steps[step_idx].error = Some(err.clone());
                next_snap.status = if is_unknown {
                    RunStatus::Interrupted
                } else {
                    RunStatus::Failed
                };
                next_snap.error = Some(err.clone());
                for rem in &mut next_snap.steps[step_idx + 1..] {
                    rem.status = StepStatus::Skipped;
                }

                self.store.commit_run_update(
                    expected,
                    &next_snap,
                    &[(
                        EventType::RunStateChanged,
                        Some(step_id),
                        json!({ "status": next_snap.status, "error": err }),
                    )],
                    &[],
                    &[],
                    None,
                    None,
                    None,
                    &now_end,
                )
            }
        }
    }

    /// Drives the run until it leaves `Running` (e.g., hits approval, pause, cancel, failure, or completion).
    pub fn run_until_wait(&self, run_id: &str, grant: &Grant) -> Result<RunSnapshot, HarnessError> {
        let mut snap = self.snapshot(run_id, &grant.owner)?;
        let mut guard_steps = 0usize;
        while snap.status == RunStatus::Running && guard_steps < 256 {
            snap = self.step_once(run_id, grant)?;
            guard_steps += 1;
        }
        Ok(snap)
    }

    fn get_run_lock(&self, run_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.run_locks.lock().unwrap();
        map.entry(run_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn get_cancel_flag(&self, run_id: &str) -> Arc<AtomicBool> {
        let mut map = self.cancel_flags.lock().unwrap();
        map.entry(run_id.to_string())
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    fn signal_cancel(&self, run_id: &str) {
        let flag = self.get_cancel_flag(run_id);
        flag.store(true, Ordering::SeqCst);
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_approval_digest(
    owner: &str,
    run_id: &str,
    step_id: &str,
    plan_version: u64,
    tool_version: u32,
    params: &serde_json::Value,
    input_digest: &str,
    grant_version: u64,
) -> String {
    let mut hasher = Sha256::new();
    let payload = json!({
        "owner": owner,
        "runId": run_id,
        "stepId": step_id,
        "planVersion": plan_version,
        "toolVersion": tool_version,
        "params": params,
        "inputDigest": input_digest,
        "grantVersion": grant_version,
    });
    hasher.update(serde_json::to_string(&payload).unwrap().as_bytes());
    format!("{:x}", hasher.finalize())
}

fn digest_json<T: serde::Serialize>(val: &T) -> String {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_string(val).unwrap().as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn make_inputs_digest(inputs: &BTreeMap<String, Vec<ResourceBinding>>) -> String {
    compute_inputs_digest(inputs)
}
