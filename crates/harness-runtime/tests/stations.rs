use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, ErrorCode, Limits, Permission, PlanDraft, ResourceKind, RunStatus,
    ScopeView, StepStatus, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::register_p1a_tools;
use harness_runtime::workspace::sha256_file;
use harness_runtime::zip_util::{read_zip_bytes, ZipExtractLimits};
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::Value;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-st-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("spatial-harness-eval")
        .join("fixtures")
        .join("v2")
}

fn drive_with_approvals(svc: &HarnessService, run_id: &str, grant: &Grant) -> harness_runtime::RunSnapshot {
    let mut snap = svc.snapshot(run_id, &grant.owner).unwrap();
    svc.dispatch(
        &grant.owner,
        CommandEnvelope {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: run_id.to_string(),
            expected_revision: snap.revision,
            command_id: format!("cmd-start-{run_id}"),
            command: Command::Start,
        },
    )
    .unwrap();

    let mut step_num = 0;
    loop {
        snap = svc.run_until_wait(run_id, grant).unwrap();
        if snap.status == RunStatus::AwaitingApproval {
            let cp = snap.pending_checkpoint.as_ref().unwrap();
            step_num += 1;
            svc.dispatch(
                &grant.owner,
                CommandEnvelope {
                    protocol_version: PROTOCOL_VERSION_V2,
                    run_id: run_id.to_string(),
                    expected_revision: snap.revision,
                    command_id: format!("cmd-approve-{step_num}"),
                    command: Command::Approve {
                        checkpoint_id: cp.id.clone(),
                    },
                },
            )
            .unwrap();
        } else {
            return snap;
        }
    }
}

#[test]
fn t05_stations_qa_workflow_succeeds_and_produces_verified_zip() {
    let data_root = temp_dir("stations-data");
    let ws_root = temp_dir("stations-ws");
    let csv_dst = ws_root.join("stations.csv");
    fs::copy(fixture_dir().join("stations.csv"), &csv_dst).unwrap();
    let (orig_sha, _) = sha256_file(&csv_dst).unwrap();

    let draft: PlanDraft = serde_json::from_str(
        &fs::read_to_string(fixture_dir().join("stations.plan.json")).unwrap(),
    )
    .unwrap();

    let mut reg = ToolRegistry::new();
    register_p1a_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "analyst".into(),
        scope_id: "ws1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let bound = svc.bind(&grant, &csv_dst, ResourceKind::File).unwrap();

    let mut scope = ScopeView::empty("analyst", "ws1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let prepared = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("stations".into(), bound.id)]),
        )
        .unwrap();

    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);
    assert_eq!(final_snap.status, RunStatus::Succeeded);

    // Verify original CSV was never modified
    let (after_sha, _) = sha256_file(&csv_dst).unwrap();
    assert_eq!(orig_sha, after_sha);

    // Check profile output
    let profile_res = final_snap
        .resources
        .iter()
        .find(|r| r.label == "profile.json")
        .expect("profile.json artifact");
    assert_eq!(profile_res.metadata["rowCount"], 3);
    assert_eq!(profile_res.metadata["fields"]["city"]["missing"], 1);
    assert_eq!(
        profile_res.metadata["fields"]["station_id"]["inferredType"],
        "string"
    );

    // Check verification output
    let verify_res = final_snap
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::Verification)
        .expect("verification artifact");
    assert_eq!(verify_res.metadata["passed"], true);
    assert_eq!(verify_res.metadata["warningCount"], 1);

    // Open and inspect ZIP archive
    let zip_res = final_snap
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::Archive)
        .expect("archive artifact");
    let (_, zip_path) = svc
        .open_artifact(&final_snap.run_id, &zip_res.id, "analyst")
        .unwrap();
    let zip_bytes = fs::read(&zip_path).unwrap();
    let entries = read_zip_bytes(&zip_bytes, ZipExtractLimits::default()).unwrap();
    assert_eq!(entries.len(), 3);

    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"report.html"));
    assert!(names.contains(&"verification.json"));
    assert!(names.contains(&"manifest.json"));

    let manifest_entry = entries.iter().find(|e| e.name == "manifest.json").unwrap();
    let manifest: Value = serde_json::from_slice(&manifest_entry.data).unwrap();
    assert_eq!(manifest["entries"].as_array().unwrap().len(), 2);

    let html_entry = entries.iter().find(|e| e.name == "report.html").unwrap();
    let html_str = String::from_utf8(html_entry.data.clone()).unwrap();
    assert!(html_str.contains("站点台账质检"));
    assert!(!html_str.contains("<script"));

    // Verify table preserved leading zeros ("001")
    let table_res = final_snap
        .resources
        .iter()
        .find(|r| r.label.contains("stations.csv (table)"))
        .unwrap();
    let (_, table_path) = svc
        .open_artifact(&final_snap.run_id, &table_res.id, "analyst")
        .unwrap();
    let table_content = fs::read_to_string(table_path).unwrap();
    assert!(table_content.contains("\"station_id\":\"001\""));

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t05_failed_assertion_stops_before_report_and_package() {
    let data_root = temp_dir("fail-data");
    let ws_root = temp_dir("fail-ws");
    let csv_dst = ws_root.join("stations.csv");
    fs::copy(fixture_dir().join("stations.csv"), &csv_dst).unwrap();

    let mut draft: PlanDraft = serde_json::from_str(
        &fs::read_to_string(fixture_dir().join("stations.plan.json")).unwrap(),
    )
    .unwrap();
    // Change rowCount expectation from 3 to 4
    draft.steps[2].params["checks"][0]["value"] = serde_json::json!(4);

    let mut reg = ToolRegistry::new();
    register_p1a_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "analyst".into(),
        scope_id: "ws1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let bound = svc.bind(&grant, &csv_dst, ResourceKind::File).unwrap();
    let mut scope = ScopeView::empty("analyst", "ws1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let prepared = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("stations".into(), bound.id)]),
        )
        .unwrap();
    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);

    assert_eq!(final_snap.status, RunStatus::Failed);
    assert_eq!(final_snap.error.as_ref().unwrap().code, ErrorCode::VerifyFailed);
    assert_eq!(final_snap.steps[2].status, StepStatus::Failed);
    assert_eq!(final_snap.steps[3].status, StepStatus::Skipped);
    assert_eq!(final_snap.steps[4].status, StepStatus::Skipped);
    assert!(final_snap
        .resources
        .iter()
        .all(|r| r.kind != ResourceKind::Archive));

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t05_r4_50001_rows_full_scan_catches_missing_value_on_last_row() {
    let data_root = temp_dir("r4-data");
    let ws_root = temp_dir("r4-ws");
    let csv_dst = ws_root.join("big_stations.csv");

    {
        let mut f = fs::File::create(&csv_dst).unwrap();
        // Write UTF-8 BOM + header
        f.write_all(b"\xEF\xBB\xBFstation_id,city,note\n").unwrap();
        for i in 1..=50_000u64 {
            writeln!(f, "{i:05},Chengdu,\"ok\nrow\"").unwrap();
        }
        // Row 50,001 has missing city!
        writeln!(f, "50001,,tail").unwrap();
    }

    let mut draft: PlanDraft = serde_json::from_str(
        &fs::read_to_string(fixture_dir().join("stations.plan.json")).unwrap(),
    )
    .unwrap();
    draft.steps[2].params["checks"][0]["value"] = serde_json::json!(50001);

    let mut reg = ToolRegistry::new();
    register_p1a_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "analyst".into(),
        scope_id: "ws1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let bound = svc.bind(&grant, &csv_dst, ResourceKind::File).unwrap();
    let mut scope = ScopeView::empty("analyst", "ws1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);

    let prepared = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("stations".into(), bound.id)]),
        )
        .unwrap();
    let final_snap = drive_with_approvals(&svc, &prepared.run_id, &grant);

    assert_eq!(final_snap.status, RunStatus::Succeeded);
    let profile_res = final_snap
        .resources
        .iter()
        .find(|r| r.label == "profile.json")
        .unwrap();
    assert_eq!(profile_res.metadata["rowCount"], 50_001);
    assert_eq!(profile_res.metadata["fields"]["city"]["missing"], 1);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
