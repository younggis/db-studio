use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, ErrorCode, InputRef, Limits, Permission, PlanDraft, ResourceKind,
    RunStatus, ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::batch::BatchRunTool;
use harness_runtime::tools::chart::VizChartTool;
use harness_runtime::tools::register_p1a_tools;
use harness_runtime::tools::word::DocCreateWordTool;
use harness_runtime::zip_util::{read_zip_bytes, ZipExtractLimits};
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::{json, Value};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-del-{tag}-{}", Uuid::new_v4().simple()));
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
fn t13_batch_failfast_continue_chart_word_and_zip_delivery() {
    let data_root = temp_dir("del-data");
    let ws_root = temp_dir("del-ws");

    // 3 synthetic districts: d1 ok, d2 missing metric, d3 ok (same name test via duplicate id)
    let csv_path = ws_root.join("districts.csv");
    fs::write(
        &csv_path,
        "district_id,name,score\nd1,Wuhou,95\nd2,Jinjiang,\nd3,Qingyang,88\n",
    )
    .unwrap();

    let mut reg = ToolRegistry::new();
    register_p1a_tools(&mut reg).unwrap();
    reg.register(BatchRunTool).unwrap();
    reg.register(VizChartTool).unwrap();
    reg.register(DocCreateWordTool).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let csv_res = svc.bind(&grant, &csv_path, ResourceKind::File).unwrap();
    let mut scope = ScopeView::empty("u1", "s1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    // Full delivery pipeline: table_read -> batch_run (continueOnError) + viz_chart -> doc_create_word -> artifact_package
    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::from([("src".into(), SlotSpec { kind: ResourceKind::File, required: true })]),
        steps: vec![
            StepDraft {
                id: "read".into(),
                tool: "table_read".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "src".into() }])]),
                params: json!({ "format": "csv", "encoding": "utf-8" }),
            },
            StepDraft {
                id: "batch_cont".into(),
                tool: "batch_run".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("manifest".into(), vec![InputRef::StepOutput { step_id: "read".into(), port: "table".into() }])]),
                params: json!({
                    "operation": "district_qa",
                    "idField": "district_id",
                    "requiredFields": ["score"],
                    "failurePolicy": "continueOnError"
                }),
            },
            StepDraft {
                id: "batch_ff".into(),
                tool: "batch_run".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("manifest".into(), vec![InputRef::StepOutput { step_id: "read".into(), port: "table".into() }])]),
                params: json!({
                    "operation": "district_qa",
                    "idField": "district_id",
                    "requiredFields": ["score"],
                    "failurePolicy": "failFast"
                }),
            },
            StepDraft {
                id: "chart".into(),
                tool: "viz_chart".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("table".into(), vec![InputRef::StepOutput { step_id: "read".into(), port: "table".into() }])]),
                params: json!({ "chartType": "bar", "xField": "name", "yField": "score", "agg": "sum", "title": "区县评分", "unit": "分" }),
            },
            StepDraft {
                id: "word".into(),
                tool: "doc_create_word".into(),
                tool_version: 1,
                inputs: BTreeMap::from([
                    ("tables".into(), vec![InputRef::StepOutput { step_id: "batch_cont".into(), port: "summary".into() }]),
                    ("images".into(), vec![InputRef::StepOutput { step_id: "chart".into(), port: "image".into() }]),
                ]),
                params: json!({
                    "title": "区县质检汇编",
                    "templateText": "标题：{{title}}\n负责人：{{author}}",
                    "placeholders": { "author": "GIS团队" }
                }),
            },
            StepDraft {
                id: "pkg".into(),
                tool: "artifact_package".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("items".into(), vec![
                    InputRef::StepOutput { step_id: "word".into(), port: "report".into() },
                    InputRef::StepOutput { step_id: "chart".into(), port: "image".into() },
                ])]),
                params: json!({ "format": "zip" }),
            },
        ],
    };

    let prep = svc
        .prepare(&scope, &grant, draft, &BTreeMap::from([("src".into(), csv_res.id.clone())]))
        .unwrap();
    let done = drive(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    // Check continueOnError: 2 succeeded, 1 failed, 0 skipped, allPassed=false
    let b_cont_id = &done.steps[1].outputs["summary"][0];
    let b_cont_res = done.resources.iter().find(|r| r.id == *b_cont_id).unwrap();
    assert_eq!(b_cont_res.metadata["succeeded"], 2);
    assert_eq!(b_cont_res.metadata["failed"], 1);
    assert_eq!(b_cont_res.metadata["skipped"], 0);
    assert_eq!(b_cont_res.metadata["allPassed"], false);

    // Check failFast: 1 succeeded, 1 failed, 1 skipped
    let b_ff_id = &done.steps[2].outputs["summary"][0];
    let b_ff_res = done.resources.iter().find(|r| r.id == *b_ff_id).unwrap();
    assert_eq!(b_ff_res.metadata["succeeded"], 1);
    assert_eq!(b_ff_res.metadata["failed"], 1);
    assert_eq!(b_ff_res.metadata["skipped"], 1);

    // Verify ZIP contains report.docx, chart.svg, manifest.json
    let zip_res = done.resources.iter().find(|r| r.kind == ResourceKind::Archive).unwrap();
    let (_, zip_path) = svc.open_artifact(&done.run_id, &zip_res.id, "u1").unwrap();
    let entries = read_zip_bytes(&fs::read(zip_path).unwrap(), ZipExtractLimits::default()).unwrap();
    assert_eq!(entries.len(), 3);
    let docx = entries.iter().find(|e| e.name == "report.docx").unwrap();
    let docx_inner = read_zip_bytes(&docx.data, ZipExtractLimits::default()).unwrap();
    let doc_xml = docx_inner.iter().find(|e| e.name == "word/document.xml").unwrap();
    let xml_str = std::str::from_utf8(&doc_xml.data).unwrap();
    assert!(xml_str.contains("区县质检汇编"));
    assert!(xml_str.contains("GIS团队"));

    // Verify missing Word placeholder blocks publish with VERIFY_FAILED
    let bad_word_draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![StepDraft {
            id: "w_bad".into(),
            tool: "doc_create_word".into(),
            tool_version: 1,
            inputs: BTreeMap::new(),
            params: json!({
                "title": "缺失测试",
                "templateText": "你好 {{missing_var}}"
            }),
        }],
    };
    let prep_bad = svc.prepare(&scope, &grant, bad_word_draft, &BTreeMap::new()).unwrap();
    let failed_snap = drive(&svc, &prep_bad.run_id, &grant);
    assert_eq!(failed_snap.status, RunStatus::Failed);
    assert_eq!(failed_snap.error.as_ref().unwrap().code, ErrorCode::VerifyFailed);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
