use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, InputRef, Limits, Permission, PlanDraft, ResourceKind, RunStatus,
    ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::register_p1a_tools;
use harness_runtime::tools::table::register_table_extended_tools;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-tbl-{tag}-{}", Uuid::new_v4().simple()));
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
fn t10_table_query_join_compare_and_xlsx_roundtrip() {
    let data_root = temp_dir("tbl-data");
    let ws_root = temp_dir("tbl-ws");

    // Before: id=001 ok, id=002 ok, id=003 duplicate, id=003 duplicate, id="" null
    let before_csv = ws_root.join("before.csv");
    fs::write(
        &before_csv,
        "id,name,val\n001,成都,10.0\n002,=1+1,20.0\n003,DupA,5.0\n003,DupB,6.0\n,NullKey,1.0\n",
    )
    .unwrap();

    // After: id=001 within tolerance (10.005), id=002 changed (25.0), id=004 added
    let after_csv = ws_root.join("after.csv");
    fs::write(
        &after_csv,
        "id,name,val\n001,成都,10.005\n002,=1+1,25.0\n004,新增,30.0\n",
    )
    .unwrap();

    let mut reg = ToolRegistry::new();
    register_p1a_tools(&mut reg).unwrap();
    register_table_extended_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let b_res = svc.bind(&grant, &before_csv, ResourceKind::File).unwrap();
    let a_res = svc.bind(&grant, &after_csv, ResourceKind::File).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    #[cfg(feature = "xlsx")]
    scope.features.insert("xlsx".into());

    let mut steps = vec![
        StepDraft {
            id: "rb".into(),
            tool: "table_read".into(),
            tool_version: 1,
            inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "before".into() }])]),
            params: json!({ "format": "csv", "textColumns": ["id", "name"] }),
        },
        StepDraft {
            id: "ra".into(),
            tool: "table_read".into(),
            tool_version: 1,
            inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "after".into() }])]),
            params: json!({ "format": "csv", "textColumns": ["id", "name"] }),
        },
        StepDraft {
            id: "cmp".into(),
            tool: "table_compare".into(),
            tool_version: 1,
            inputs: BTreeMap::from([
                ("before".into(), vec![InputRef::StepOutput { step_id: "rb".into(), port: "table".into() }]),
                ("after".into(), vec![InputRef::StepOutput { step_id: "ra".into(), port: "table".into() }]),
            ]),
            params: json!({ "keys": ["id"], "numericTolerance": 0.01 }),
        },
        StepDraft {
            id: "jn".into(),
            tool: "table_join".into(),
            tool_version: 1,
            inputs: BTreeMap::from([
                ("left".into(), vec![InputRef::StepOutput { step_id: "ra".into(), port: "table".into() }]),
                ("right".into(), vec![InputRef::StepOutput { step_id: "rb".into(), port: "table".into() }]),
            ]),
            params: json!({ "leftKeys": ["id"], "rightKeys": ["id"], "joinType": "left" }),
        },
    ];

    #[cfg(feature = "xlsx")]
    {
        steps.push(StepDraft {
            id: "wx".into(),
            tool: "table_write_excel".into(),
            tool_version: 1,
            inputs: BTreeMap::from([("tables".into(), vec![InputRef::StepOutput { step_id: "ra".into(), port: "table".into() }])]),
            params: json!({ "filename": "stations_out.xlsx", "sheetNames": ["台账"] }),
        });
        steps.push(StepDraft {
            id: "rx".into(),
            tool: "table_read".into(),
            tool_version: 1,
            inputs: BTreeMap::from([("source".into(), vec![InputRef::StepOutput { step_id: "wx".into(), port: "file".into() }])]),
            params: json!({ "format": "xlsx", "sheet": "台账", "textColumns": ["id", "name"] }),
        });
    }

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::from([
            ("before".into(), SlotSpec { kind: ResourceKind::File, required: true }),
            ("after".into(), SlotSpec { kind: ResourceKind::File, required: true }),
        ]),
        steps,
    };

    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("before".into(), b_res.id), ("after".into(), a_res.id)]),
        )
        .unwrap();
    let done = drive(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    // Check compare invariants: matched + unmatched + ambiguous == total on both sides!
    let cmp_id = &done.steps[2].outputs["changes"][0];
    let cmp_res = done.resources.iter().find(|r| r.id == *cmp_id).unwrap();
    let b_tot = cmp_res.metadata["beforeTotal"].as_u64().unwrap();
    let b_sum = cmp_res.metadata["beforeMatched"].as_u64().unwrap()
        + cmp_res.metadata["beforeUnmatched"].as_u64().unwrap()
        + cmp_res.metadata["beforeAmbiguous"].as_u64().unwrap();
    assert_eq!(b_sum, b_tot);
    assert_eq!(cmp_res.metadata["beforeAmbiguous"], 3); // 2 dup + 1 null
    assert_eq!(cmp_res.metadata["unchanged"], 1); // 001 within tolerance 0.01
    assert_eq!(cmp_res.metadata["modified"], 1); // 002 changed
    assert_eq!(cmp_res.metadata["added"], 1); // 004 added

    #[cfg(feature = "xlsx")]
    {
        let rx_id = &done.steps[5].outputs["table"][0];
        let rx_res = done.resources.iter().find(|r| r.id == *rx_id).unwrap();
        assert_eq!(rx_res.metadata["rowCount"], 3);
        let (_, rx_path) = svc.open_artifact(&done.run_id, rx_id, "u1").unwrap();
        let content = fs::read_to_string(rx_path).unwrap();
        assert!(content.contains("\"id\":\"001\""), "leading zero preserved in XLSX roundtrip");
        assert!(content.contains("\"name\":\"=1+1\""), "formula text preserved verbatim as string");
        assert!(content.contains("成都"), "Chinese characters preserved in XLSX roundtrip");
    }

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
