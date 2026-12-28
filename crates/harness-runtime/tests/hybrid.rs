use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, InputRef, Limits, Permission, PlanDraft, ResourceKind, RunStatus,
    ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::gis::register_gis_v2_tools;
use harness_runtime::tools::gis_geom::GeoFeatureCollection;
use harness_runtime::tools::register_p1a_tools;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-hyb-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_all_approvals(svc: &HarnessService, run_id: &str, grant: &Grant) -> harness_runtime::RunSnapshot {
    let mut snap = svc.snapshot(run_id, &grant.owner).unwrap();
    svc.dispatch(
        &grant.owner,
        CommandEnvelope {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: run_id.to_string(),
            expected_revision: snap.revision,
            command_id: format!("start-{run_id}"),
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
                    command_id: format!("app-{run_id}-{n}"),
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
fn t09_plan_7_2_hybrid_csv_xy_to_points_and_one_to_many_spatial_join() {
    let data_root = temp_dir("p72-data");
    let ws_root = temp_dir("p72-ws");

    // 3 valid stations + 1 out-of-bounds station -> input=4, valid=3, rejected=1
    let csv_path = ws_root.join("stations.csv");
    fs::write(
        &csv_path,
        "station_id,city,lon,lat\n001,成都,104.06,30.67\n002,成都,104.20,30.68\n003,,105.50,31.50\n004,越界,250.0,30.0\n",
    )
    .unwrap();

    // Two district polygons + one overlapping polygon covering station 001 ->
    // 001 matches 2 polygons, 002 matches 1 polygon, 003 matches 0 (kept by left join) -> 4 output rows, 3 distinct station_ids!
    let districts_path = ws_root.join("districts.geojson");
    fs::write(
        &districts_path,
        serde_json::to_string(&json!({
            "type": "FeatureCollection",
            "crs": "EPSG:4326",
            "features": [
                {
                    "type": "Feature",
                    "id": "d1",
                    "properties": { "district": "Wuhou" },
                    "geometry": { "type": "Polygon", "coordinates": [[[104.0, 30.6], [104.12, 30.6], [104.12, 30.75], [104.0, 30.75], [104.0, 30.6]]] }
                },
                {
                    "type": "Feature",
                    "id": "d1_overlap",
                    "properties": { "district": "HighTechZone" },
                    "geometry": { "type": "Polygon", "coordinates": [[[104.02, 30.62], [104.10, 30.62], [104.10, 30.72], [104.02, 30.72], [104.02, 30.62]]] }
                },
                {
                    "type": "Feature",
                    "id": "d2",
                    "properties": { "district": "Longquanyi" },
                    "geometry": { "type": "Polygon", "coordinates": [[[104.15, 30.6], [104.30, 30.6], [104.30, 30.75], [104.15, 30.75], [104.15, 30.6]]] }
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut reg = ToolRegistry::new();
    register_p1a_tools(&mut reg).unwrap();
    register_gis_v2_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let csv_res = svc.bind(&grant, &csv_path, ResourceKind::File).unwrap();
    let dist_res = svc.bind(&grant, &districts_path, ResourceKind::Vector).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::Hybrid);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope.features.insert("gis".into());
    scope.features.insert("gis.spatial_join.one_to_many".into());

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Hybrid,
        slots: BTreeMap::from([
            ("stations".into(), SlotSpec { kind: ResourceKind::File, required: true }),
            ("districts".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
        ]),
        steps: vec![
            StepDraft {
                id: "read".into(),
                tool: "table_read".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "stations".into() }])]),
                params: json!({ "format": "csv", "encoding": "utf-8", "textColumns": ["station_id"] }),
            },
            StepDraft {
                id: "pts".into(),
                tool: "gis_xy_to_points".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("table".into(), vec![InputRef::StepOutput { step_id: "read".into(), port: "table".into() }])]),
                params: json!({ "xField": "lon", "yField": "lat", "crs": "EPSG:4326" }),
            },
            StepDraft {
                id: "sjoin".into(),
                tool: "gis_spatial_join".into(),
                tool_version: 1,
                inputs: BTreeMap::from([
                    ("target".into(), vec![InputRef::StepOutput { step_id: "pts".into(), port: "points".into() }]),
                    ("join".into(), vec![InputRef::Slot { slot: "districts".into() }]),
                ]),
                params: json!({ "joinType": "left", "cardinality": "oneToMany", "predicate": "intersects" }),
            },
        ],
    };

    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([
                ("stations".into(), csv_res.id),
                ("districts".into(), dist_res.id),
            ]),
        )
        .unwrap();
    let done = run_all_approvals(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    // Verify xy_to_points invariant: input(4) = valid(3) + rejected(1)
    let pts_res = done.resources.iter().find(|r| r.label == "points.geojson").unwrap();
    assert_eq!(pts_res.metadata["inputRows"], 4);
    assert_eq!(pts_res.metadata["featureCount"], 3);
    assert_eq!(pts_res.metadata["rejectedRows"], 1);

    // Verify oneToMany left spatial join: 4 output rows, 3 distinct station_ids, 2 matched, 1 unmatched
    let sj_res = done.resources.iter().find(|r| r.label == "spatial_join.geojson").unwrap();
    assert_eq!(sj_res.metadata["featureCount"], 4);
    assert_eq!(sj_res.metadata["matchedTargets"], 2);
    assert_eq!(sj_res.metadata["unmatchedTargets"], 1);

    let (_, sj_path) = svc.open_artifact(&done.run_id, &sj_res.id, "u1").unwrap();
    let fc = GeoFeatureCollection::load_file(&sj_path).unwrap();
    let distinct_ids: BTreeSet<String> = fc
        .features
        .iter()
        .filter_map(|f| f.properties.get("station_id").and_then(|v| v.as_str()).map(String::from))
        .collect();
    assert_eq!(distinct_ids.len(), 3);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}

#[test]
fn t09_true_geometry_difference_preserves_remaining_area_60() {
    let data_root = temp_dir("diff-data");
    let ws_root = temp_dir("diff-ws");

    // 10x10 square (area = 100) minus 4x10 strip (area = 40) => area = 60
    let square = ws_root.join("square.geojson");
    fs::write(
        &square,
        serde_json::to_string(&json!({
            "type": "FeatureCollection",
            "crs": "EPSG:3857",
            "features": [{
                "type": "Feature",
                "id": 1,
                "properties": { "name": "sq" },
                "geometry": { "type": "Polygon", "coordinates": [[[0,0],[10,0],[10,10],[0,10],[0,0]]] }
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let strip = ws_root.join("strip.geojson");
    fs::write(
        &strip,
        serde_json::to_string(&json!({
            "type": "FeatureCollection",
            "crs": "EPSG:3857",
            "features": [{
                "type": "Feature",
                "id": 2,
                "properties": { "name": "strip" },
                "geometry": { "type": "Polygon", "coordinates": [[[0,0],[4,0],[4,10],[0,10],[0,0]]] }
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut reg = ToolRegistry::new();
    register_gis_v2_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let sq_res = svc.bind(&grant, &square, ResourceKind::Vector).unwrap();
    let st_res = svc.bind(&grant, &strip, ResourceKind::Vector).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::Spatial);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope.features.insert("gis".into());

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Spatial,
        slots: BTreeMap::from([
            ("a".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
            ("b".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
        ]),
        steps: vec![StepDraft {
            id: "diff".into(),
            tool: "gis_difference".into(),
            tool_version: 1,
            inputs: BTreeMap::from([
                ("source".into(), vec![InputRef::Slot { slot: "a".into() }]),
                ("erase".into(), vec![InputRef::Slot { slot: "b".into() }]),
            ]),
            params: json!({}),
        }],
    };
    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([("a".into(), sq_res.id), ("b".into(), st_res.id)]),
        )
        .unwrap();
    let done = run_all_approvals(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    let out = done.resources.iter().find(|r| r.label == "difference.geojson").unwrap();
    assert_eq!(out.metadata["featureCount"], 1);
    let area = out.metadata["totalArea"].as_f64().unwrap();
    assert!((area - 60.0).abs() < 1e-6, "expected area 60.0, got {area}");

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
