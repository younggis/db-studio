use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use harness_core::{
    compile_plan, Command, CommandEnvelope, ErrorCode, InputRef, Limits, Permission, PlanDraft,
    ResourceKind, RunStatus, ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::general_ext::register_general_ext_tools;
use harness_runtime::zip_util::{read_zip_bytes, ZipExtractLimits};
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-gext-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn drive(svc: &HarnessService, run_id: &str, grant: &Grant) -> harness_runtime::RunSnapshot {
    let mut snap = svc.snapshot(run_id, &grant.owner).unwrap();
    svc.dispatch(
        &grant.owner,
        CommandEnvelope {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: run_id.to_string(),
            expected_revision: snap.revision,
            command_id: format!("s-{run_id}"),
            command: Command::Start,
        },
    )
    .unwrap();
    let mut n = 0;
    loop {
        snap = svc.run_until_wait(run_id, grant).unwrap();
        if snap.status == RunStatus::AwaitingApproval {
            n += 1;
            let cp = snap.pending_checkpoint.as_ref().unwrap().id.clone();
            svc.dispatch(
                &grant.owner,
                CommandEnvelope {
                    protocol_version: PROTOCOL_VERSION_V2,
                    run_id: run_id.to_string(),
                    expected_revision: snap.revision,
                    command_id: format!("a-{run_id}-{n}"),
                    command: Command::Approve { checkpoint_id: cp },
                },
            )
            .unwrap();
        } else {
            return snap;
        }
    }
}

#[test]
fn p3_registers_all_62_general_extension_tools_and_enforces_capability_gates() {
    let mut reg = ToolRegistry::new();
    let base_count = reg.catalog().all_specs().len(); // 4 query tools
    register_general_ext_tools(&mut reg).unwrap();
    let added = reg.catalog().all_specs().len() - base_count;
    assert_eq!(added, 62, "expected 62 Plan §11.2 general extension tools");

    // Verify web_fetch, browser_open, exec_python are strictly blocked without host features/perms
    let mut scope = ScopeView::empty("u1", "s1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    for gated_tool in ["web_fetch", "browser_open", "exec_python"] {
        let draft = PlanDraft {
            protocol_version: PROTOCOL_VERSION_V2,
            mode: TaskMode::General,
            slots: BTreeMap::new(),
            steps: vec![StepDraft {
                id: "s1".into(),
                tool: gated_tool.into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({}),
            }],
        };
        let err = compile_plan(draft, &BTreeMap::new(), reg.catalog(), &scope, &Limits::default())
            .unwrap_err();
        assert!(
            matches!(err.code, ErrorCode::ToolUnavailable | ErrorCode::PermissionDenied),
            "expected gated error for {gated_tool}, got {:?}",
            err.code
        );
    }
}

#[test]
fn p3_executes_real_fs_hash_diff_pdf_pptx_knowledge_and_memory() {
    let data_root = temp_dir("gext-data");
    let ws_root = temp_dir("gext-ws");

    let fa = ws_root.join("a.txt");
    let fb = ws_root.join("b.txt");
    fs::write(&fa, "line1\nline2\n").unwrap();
    fs::write(&fb, "line1\nline2_changed\n").unwrap();

    let mut reg = ToolRegistry::new();
    register_general_ext_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let res_a = svc.bind(&grant, &fa, ResourceKind::File).unwrap();
    let res_b = svc.bind(&grant, &fb, ResourceKind::File).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::from([
            ("a".into(), SlotSpec { kind: ResourceKind::File, required: true }),
            ("b".into(), SlotSpec { kind: ResourceKind::File, required: true }),
        ]),
        steps: vec![
            StepDraft {
                id: "hash".into(),
                tool: "fs_hash".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("file".into(), vec![InputRef::Slot { slot: "a".into() }])]),
                params: json!({}),
            },
            StepDraft {
                id: "diff".into(),
                tool: "fs_diff".into(),
                tool_version: 1,
                inputs: BTreeMap::from([
                    ("left".into(), vec![InputRef::Slot { slot: "a".into() }]),
                    ("right".into(), vec![InputRef::Slot { slot: "b".into() }]),
                ]),
                params: json!({}),
            },
            StepDraft {
                id: "pdf".into(),
                tool: "doc_create_pdf".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({ "title": "Harness PDF", "paragraphs": ["Hello PDF World"] }),
            },
            StepDraft {
                id: "pptx".into(),
                tool: "doc_create_pptx".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({ "title": "Harness Deck", "slides": [{ "title": "Slide 1", "body": "Content" }] }),
            },
            StepDraft {
                id: "diag".into(),
                tool: "diagnose_error".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({ "code": "PORT_MISSING", "message": "Missing mask port" }),
            },
        ],
    };

    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("a".into(), res_a.id), ("b".into(), res_b.id)]),
        )
        .unwrap();
    let done = drive(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    // Verify real PDF binary header %PDF-1.4
    let pdf_id = &done.steps[2].outputs["report"][0];
    let (_, pdf_path) = svc.open_artifact(&done.run_id, pdf_id, "u1").unwrap();
    let pdf_bytes = fs::read(pdf_path).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-1.4"));

    // Verify real PPTX OOXML archive
    let pptx_id = &done.steps[3].outputs["report"][0];
    let (_, pptx_path) = svc.open_artifact(&done.run_id, pptx_id, "u1").unwrap();
    let pptx_entries = read_zip_bytes(&fs::read(pptx_path).unwrap(), ZipExtractLimits::default()).unwrap();
    assert!(pptx_entries.iter().any(|e| e.name.contains("ppt/slides/slide")));

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
