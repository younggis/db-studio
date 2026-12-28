use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use harness_core::{
    Command, CommandEnvelope, Completeness, Effect, ErrorCode, HarnessError, InputRef, Limits,
    Permission, PlanDraft, PortSpec, ResourceKind, RetryPolicy, Risk, RunStatus, ScopeView,
    SlotSpec, StepDraft, TaskMode, ToolKind, ToolName, ToolSpec, PROTOCOL_VERSION_V2,
};
use harness_runtime::{
    FixedClock, Grant, HarnessService, PreparedCall, StagedOutcome, StagedOutput, StepContext,
    ToolExecutor, ToolRegistry,
};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-rec-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct CountingTool {
    name: &'static str,
    effect: Effect,
    risk: Risk,
    fail_unknown: bool,
    calls: Arc<AtomicUsize>,
}

impl ToolExecutor for CountingTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse(self.name).unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: self.name.into(),
            description: "Test counting executor".into(),
            keywords: vec![],
            modes: [TaskMode::General, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::single("src", ResourceKind::File)],
            outputs: vec![PortSpec::single("out", ResourceKind::File)],
            params_schema: json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            min_risk: self.risk,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: self.effect,
            features: BTreeSet::new(),
            retry: RetryPolicy::Never,
        }
    }

    fn execute(
        &self,
        _call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_unknown {
            return Err(HarnessError::new(
                ErrorCode::EffectUnknown,
                "Simulated network drop during external write",
            ));
        }
        ctx.write_staged_bytes("out.txt", b"ok")?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "out".into(),
                kind: ResourceKind::File,
                label: "out.txt".into(),
                relative_path: "out.txt".into(),
                completeness: Completeness::Full,
                metadata: json!({}),
            }],
            summary: "ok".into(),
            warnings: vec![],
            diagnostics: json!({}),
            verification_passed: None,
        })
    }
}

#[test]
fn r5_concurrent_approvals_accept_only_once_and_execute_only_once() {
    let data_root = temp_dir("conc-data");
    let ws_root = temp_dir("conc-ws");
    let file = ws_root.join("input.txt");
    fs::write(&file, "hello").unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(CountingTool {
        name: "test_write",
        effect: Effect::StagedWrite,
        risk: Risk::L2,
        fail_unknown: false,
        calls: calls.clone(),
    })
    .unwrap();

    let svc = Arc::new(
        HarnessService::open(&data_root, reg, Limits::default())
            .unwrap()
            .with_clock(Arc::new(FixedClock("2026-12-27T00:00:00Z".into()))),
    );

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "sc1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let res = svc.bind(&grant, &file, ResourceKind::File).unwrap();

    let mut scope = ScopeView::empty("u1", "sc1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::from([(
            "f".into(),
            SlotSpec {
                kind: ResourceKind::File,
                required: true,
            },
        )]),
        steps: vec![StepDraft {
            id: "s1".into(),
            tool: "test_write".into(),
            tool_version: 1,
            inputs: BTreeMap::from([("src".into(), vec![InputRef::Slot { slot: "f".into() }])]),
            params: json!({}),
        }],
    };
    let snap = svc
        .prepare(&scope, &grant, draft, &BTreeMap::from([("f".into(), res.id)]))
        .unwrap();

    // Start -> reaches AwaitingApproval
    let start_rc = svc
        .dispatch(
            "u1",
            CommandEnvelope {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: snap.run_id.clone(),
                expected_revision: snap.revision,
                command_id: "cmd-start".into(),
                command: Command::Start,
            },
        )
        .unwrap();
    assert_eq!(start_rc.state, RunStatus::Running);

    let waiting = svc.run_until_wait(&snap.run_id, &grant).unwrap();
    assert_eq!(waiting.status, RunStatus::AwaitingApproval);
    let cp_id = waiting.pending_checkpoint.as_ref().unwrap().id.clone();

    // Spawn 4 threads competing to approve the exact same checkpoint with different commandIds!
    let mut handles = Vec::new();
    for i in 0..4 {
        let svc_c = svc.clone();
        let run_id = snap.run_id.clone();
        let cp = cp_id.clone();
        let rev = waiting.revision;
        handles.push(std::thread::spawn(move || {
            svc_c.dispatch(
                "u1",
                CommandEnvelope {
                    protocol_version: PROTOCOL_VERSION_V2,
                    run_id,
                    expected_revision: rev,
                    command_id: format!("cmd-approve-{i}"),
                    command: Command::Approve { checkpoint_id: cp },
                },
            )
        }));
    }

    let mut accepted = 0;
    for h in handles {
        if let Ok(r) = h.join().unwrap() {
            if r.accepted {
                accepted += 1;
            }
        }
    }
    assert_eq!(accepted, 1, "only one concurrent approval may be accepted");

    let done = svc.run_until_wait(&snap.run_id, &grant).unwrap();
    assert_eq!(done.status, RunStatus::Succeeded);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "tool must execute exactly once");

    // Idempotent replay of cmd-start returns same receipt; different payload with same id fails
    let dup_ok = svc
        .dispatch(
            "u1",
            CommandEnvelope {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: snap.run_id.clone(),
                expected_revision: snap.revision,
                command_id: "cmd-start".into(),
                command: Command::Start,
            },
        )
        .unwrap();
    assert_eq!(dup_ok.revision, start_rc.revision);

    let conflict = svc
        .dispatch(
            "u1",
            CommandEnvelope {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: snap.run_id.clone(),
                expected_revision: snap.revision,
                command_id: "cmd-start".into(),
                command: Command::Pause,
            },
        )
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::CommandConflict);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn r5_unknown_external_effect_enters_interrupted_and_never_auto_replays() {
    let data_root = temp_dir("ext-data");
    let ws_root = temp_dir("ext-ws");
    let file = ws_root.join("in.txt");
    fs::write(&file, "payload").unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(CountingTool {
        name: "test_publish",
        effect: Effect::ExternalWrite,
        risk: Risk::L1, // L1 to skip approval step for this focused test
        fail_unknown: true,
        calls: calls.clone(),
    })
    .unwrap();

    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();
    let grant = Grant {
        owner: "u1".into(),
        scope_id: "sc1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let res = svc.bind(&grant, &file, ResourceKind::File).unwrap();
    let mut scope = ScopeView::empty("u1", "sc1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::from([(
            "f".into(),
            SlotSpec {
                kind: ResourceKind::File,
                required: true,
            },
        )]),
        steps: vec![StepDraft {
            id: "pub".into(),
            tool: "test_publish".into(),
            tool_version: 1,
            inputs: BTreeMap::from([("src".into(), vec![InputRef::Slot { slot: "f".into() }])]),
            params: json!({}),
        }],
    };
    let snap = svc
        .prepare(&scope, &grant, draft, &BTreeMap::from([("f".into(), res.id)]))
        .unwrap();
    svc.dispatch(
        "u1",
        CommandEnvelope {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: snap.run_id.clone(),
            expected_revision: snap.revision,
            command_id: "c1".into(),
            command: Command::Start,
        },
    )
    .unwrap();

    let after = svc.run_until_wait(&snap.run_id, &grant).unwrap();
    assert_eq!(after.status, RunStatus::Interrupted);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Reopening service reconciles without auto-replaying the interrupted step!
    let mut reg2 = ToolRegistry::new();
    let calls2 = Arc::new(AtomicUsize::new(0));
    reg2.register(CountingTool {
        name: "test_publish",
        effect: Effect::ExternalWrite,
        risk: Risk::L1,
        fail_unknown: true,
        calls: calls2.clone(),
    })
    .unwrap();
    let svc2 = HarnessService::open(&data_root, reg2, Limits::default()).unwrap();
    let reopened = svc2.snapshot(&snap.run_id, "u1").unwrap();
    assert_eq!(reopened.status, RunStatus::Interrupted);
    assert_eq!(calls2.load(Ordering::SeqCst), 0, "must never auto-replay");

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
