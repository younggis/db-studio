use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, InputRef, Limits, Permission, PlanDraft, ResourceKind, RunStatus,
    ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::gis_governance::register_gis_governance_tools;
use harness_runtime::workspace::sha256_file;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-gov-{tag}-{}", Uuid::new_v4().simple()));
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
fn t12_detect_changes_snap_dangles_and_encoding_repair_preserve_originals() {
    let data_root = temp_dir("gov-data");
    let ws_root = temp_dir("gov-ws");

    // Before & after layers:
    // id=1 unchanged, id=2 both geom+attr changed, id=3 deleted, id=4 added
    let before_p = ws_root.join("before.geojson");
    let after_p = ws_root.join("after.geojson");
    fs::write(
        &before_p,
        serde_json::to_string(&json!({
            "type": "FeatureCollection", "crs": "EPSG:3857",
            "features": [
                { "type": "Feature", "properties": { "id": "1", "name": "A" }, "geometry": { "type": "Point", "coordinates": [0.0, 0.0] } },
                { "type": "Feature", "properties": { "id": "2", "name": "B" }, "geometry": { "type": "Point", "coordinates": [10.0, 10.0] } },
                { "type": "Feature", "properties": { "id": "3", "name": "C" }, "geometry": { "type": "Point", "coordinates": [20.0, 20.0] } }
            ]
        })).unwrap(),
    ).unwrap();
    fs::write(
        &after_p,
        serde_json::to_string(&json!({
            "type": "FeatureCollection", "crs": "EPSG:3857",
            "features": [
                { "type": "Feature", "properties": { "id": "1", "name": "A" }, "geometry": { "type": "Point", "coordinates": [0.0, 0.0] } },
                { "type": "Feature", "properties": { "id": "2", "name": "B_new" }, "geometry": { "type": "Point", "coordinates": [12.0, 10.0] } },
                { "type": "Feature", "properties": { "id": "4", "name": "D" }, "geometry": { "type": "Point", "coordinates": [30.0, 30.0] } }
            ]
        })).unwrap(),
    ).unwrap();
    let (before_sha, _) = sha256_file(&before_p).unwrap();

    // Lines with 1 unambiguous dangle (within tol=1.0)
    let lines_p = ws_root.join("lines.geojson");
    fs::write(
        &lines_p,
        serde_json::to_string(&json!({
            "type": "FeatureCollection", "crs": "EPSG:3857",
            "features": [
                { "type": "Feature", "id": "L1", "properties": {}, "geometry": { "type": "LineString", "coordinates": [[0.0, 0.0], [10.0, 0.0]] } },
                { "type": "Feature", "id": "L2", "properties": {}, "geometry": { "type": "LineString", "coordinates": [[10.5, 0.0], [20.0, 0.0]] } }
            ]
        })).unwrap(),
    ).unwrap();

    // File with BOM + U+FFFD to verify encoding repair preserves lossy text and does not touch source
    let enc_p = ws_root.join("broken.csv");
    fs::write(&enc_p, "\u{feff}name\nhello\u{fffd}world\n").unwrap();
    let (enc_sha, _) = sha256_file(&enc_p).unwrap();

    let mut reg = ToolRegistry::new();
    register_gis_governance_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let b_res = svc.bind(&grant, &before_p, ResourceKind::Vector).unwrap();
    let a_res = svc.bind(&grant, &after_p, ResourceKind::Vector).unwrap();
    let l_res = svc.bind(&grant, &lines_p, ResourceKind::Vector).unwrap();
    let e_res = svc.bind(&grant, &enc_p, ResourceKind::File).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::Hybrid);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope.features.insert("gis".into());

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Hybrid,
        slots: BTreeMap::from([
            ("before".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
            ("after".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
            ("lines".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
            ("enc".into(), SlotSpec { kind: ResourceKind::File, required: true }),
        ]),
        steps: vec![
            StepDraft {
                id: "changes".into(),
                tool: "gis_detect_changes".into(),
                tool_version: 1,
                inputs: BTreeMap::from([
                    ("before".into(), vec![InputRef::Slot { slot: "before".into() }]),
                    ("after".into(), vec![InputRef::Slot { slot: "after".into() }]),
                ]),
                params: json!({ "keyField": "id", "geometryTolerance": 0.01 }),
            },
            StepDraft {
                id: "dangles".into(),
                tool: "gis_fix_dangles".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("lines".into(), vec![InputRef::Slot { slot: "lines".into() }])]),
                params: json!({ "tolerance": 1.0 }),
            },
            StepDraft {
                id: "repair_enc".into(),
                tool: "gis_repair_encoding".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "enc".into() }])]),
                params: json!({ "strategy": "utf8-bom-strip" }),
            },
        ],
    };

    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([
                ("before".into(), b_res.id),
                ("after".into(), a_res.id),
                ("lines".into(), l_res.id),
                ("enc".into(), e_res.id),
            ]),
        )
        .unwrap();
    let done = drive(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    let ch = done.resources.iter().find(|r| r.label == "changes.geojson").unwrap();
    assert_eq!(ch.metadata["added"], 1);
    assert_eq!(ch.metadata["deleted"], 1);
    assert_eq!(ch.metadata["geometryChanged"], 1);
    assert_eq!(ch.metadata["attributeChanged"], 1);

    let dg = done.resources.iter().find(|r| r.label == "dangles_fixed.geojson").unwrap();
    assert!(dg.metadata["fixedCount"].as_u64().unwrap() >= 1);

    let er = done.resources.iter().find(|r| r.label == "repaired_broken.csv").unwrap();
    assert_eq!(er.metadata["bomStripped"], true);
    assert_eq!(er.metadata["issueCount"], 1);

    // Originals untouched!
    assert_eq!(sha256_file(&before_p).unwrap().0, before_sha);
    assert_eq!(sha256_file(&enc_p).unwrap().0, enc_sha);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
