use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, InputRef, Limits, Permission, PlanDraft, ResourceKind, RunStatus,
    ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::fs::register_fs_tools;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-fs-{tag}-{}", Uuid::new_v4().simple()));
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
fn t10_fs_list_glob_search_read_write_and_archive() {
    let data_root = temp_dir("fs-data");
    let ws_root = temp_dir("fs-ws");

    fs::write(ws_root.join("notes.txt"), "alpha\nbeta needle\ngamma needle\n").unwrap();
    fs::write(ws_root.join("roads.shp"), b"shp").unwrap();
    fs::write(ws_root.join("roads.dbf"), b"dbf").unwrap();
    fs::write(ws_root.join("roads.shx"), b"shx").unwrap();

    let mut reg = ToolRegistry::new();
    register_fs_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let dir_res = svc.bind(&grant, &ws_root, ResourceKind::Directory).unwrap();
    let file_res = svc.bind(&grant, &ws_root.join("notes.txt"), ResourceKind::File).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::from([
            ("dir".into(), SlotSpec { kind: ResourceKind::Directory, required: true }),
            ("note".into(), SlotSpec { kind: ResourceKind::File, required: true }),
        ]),
        steps: vec![
            StepDraft {
                id: "list".into(),
                tool: "fs_list".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("directory".into(), vec![InputRef::Slot { slot: "dir".into() }])]),
                params: json!({ "maxDepth": 2, "limit": 50 }),
            },
            StepDraft {
                id: "glob".into(),
                tool: "fs_glob".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("directory".into(), vec![InputRef::Slot { slot: "dir".into() }])]),
                params: json!({ "pattern": "*.shp" }),
            },
            StepDraft {
                id: "search".into(),
                tool: "fs_search".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("target".into(), vec![InputRef::Slot { slot: "note".into() }])]),
                params: json!({ "pattern": "needle", "maxMatches": 1 }),
            },
            StepDraft {
                id: "read".into(),
                tool: "fs_read".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("file".into(), vec![InputRef::Slot { slot: "note".into() }])]),
                params: json!({ "startLine": 1, "maxLines": 2 }),
            },
            StepDraft {
                id: "write".into(),
                tool: "fs_write".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({ "filename": "draft.txt", "content": "hello staged world" }),
            },
            StepDraft {
                id: "zip".into(),
                tool: "fs_archive".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("items".into(), vec![InputRef::StepOutput { step_id: "write".into(), port: "file".into() }])]),
                params: json!({ "action": "create", "filename": "bundle.zip" }),
            },
        ],
    };

    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("dir".into(), dir_res.id), ("note".into(), file_res.id)]),
        )
        .unwrap();
    let done = drive(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    let search_res_id = &done.steps[2].outputs["matches"][0];
    let search_res = done.resources.iter().find(|r| r.id == *search_res_id).unwrap();
    assert_eq!(search_res.metadata["truncated"], true);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
