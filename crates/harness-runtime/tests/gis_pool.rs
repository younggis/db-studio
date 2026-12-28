use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use harness_core::{
    Command, CommandEnvelope, InputRef, Limits, Permission, PlanDraft, ResourceKind, RunStatus,
    ScopeView, SlotSpec, StepDraft, TaskMode, PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::gis_governance::register_gis_governance_tools;
use harness_runtime::tools::gis_pool::register_gis_pool_base_tools;
use harness_runtime::tools::gis_pool_advanced::register_gis_pool_advanced_tools;
use harness_runtime::{Grant, HarnessService, ToolRegistry};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-gpool-{tag}-{}", Uuid::new_v4().simple()));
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
fn p4_registers_all_60_gis_candidate_tools_with_zero_duplicates() {
    let mut reg = ToolRegistry::new();
    let base = reg.catalog().all_specs().len();
    register_gis_governance_tools(&mut reg).unwrap(); // 5
    register_gis_pool_base_tools(&mut reg).unwrap(); // 13
    register_gis_pool_advanced_tools(&mut reg).unwrap(); // 42
    let total_gis_candidates = reg.catalog().all_specs().len() - base;
    assert_eq!(
        total_gis_candidates, 60,
        "Plan §11.1 specifies exactly 60 GIS candidate tools"
    );
}

#[test]
fn p4_executes_dijkstra_dbscan_morans_i_transform_ndvi_viewshed_and_atlas() {
    let data_root = temp_dir("gpool-data");
    let ws_root = temp_dir("gpool-ws");

    // 1. Road network lines: (0,0)-(10,0)-(10,10) and shortcut (0,0)-(10,10) with cost 14.14
    let lines_p = ws_root.join("roads.geojson");
    fs::write(
        &lines_p,
        serde_json::to_string(&json!({
            "type": "FeatureCollection", "crs": "EPSG:3857",
            "features": [
                { "type": "Feature", "properties": {}, "geometry": { "type": "LineString", "coordinates": [[0.0, 0.0], [10.0, 0.0]] } },
                { "type": "Feature", "properties": {}, "geometry": { "type": "LineString", "coordinates": [[10.0, 0.0], [10.0, 10.0]] } },
                { "type": "Feature", "properties": {}, "geometry": { "type": "LineString", "coordinates": [[0.0, 0.0], [10.0, 10.0]] } }
            ]
        })).unwrap(),
    ).unwrap();

    // 2. Points for DBSCAN + Moran's I + Coordinate Transform + Partition + Atlas
    let pts_p = ws_root.join("pts.geojson");
    fs::write(
        &pts_p,
        serde_json::to_string(&json!({
            "type": "FeatureCollection", "crs": "EPSG:4326",
            "features": [
                { "type": "Feature", "properties": { "name": "A1", "v": 10.0 }, "geometry": { "type": "Point", "coordinates": [104.00, 30.00] } },
                { "type": "Feature", "properties": { "name": "A2", "v": 11.0 }, "geometry": { "type": "Point", "coordinates": [104.01, 30.01] } },
                { "type": "Feature", "properties": { "name": "B1", "v": 50.0 }, "geometry": { "type": "Point", "coordinates": [105.00, 31.00] } },
                { "type": "Feature", "properties": { "name": "B2", "v": 52.0 }, "geometry": { "type": "Point", "coordinates": [105.01, 31.01] } },
                { "type": "Feature", "properties": { "name": "Noise", "v": 25.0 }, "geometry": { "type": "Point", "coordinates": [108.00, 34.00] } }
            ]
        })).unwrap(),
    ).unwrap();

    // 3. Multi-band raster for NDVI + DEM for Viewshed
    let raster_p = ws_root.join("nir_red.json");
    fs::write(
        &raster_p,
        serde_json::to_string(&json!({
            "width": 3, "height": 1, "originX": 0.0, "originY": 0.0, "cellSize": 10.0, "nodata": -9999.0,
            "bands": [[0.8, 0.2, 0.5], [0.2, 0.2, 0.5]]
        })).unwrap(),
    ).unwrap();

    let dem_p = ws_root.join("dem.json");
    fs::write(
        &dem_p,
        serde_json::to_string(&json!({
            "width": 5, "height": 1, "originX": 0.0, "originY": 0.0, "cellSize": 10.0,
            "bands": [[10.0, 10.0, 50.0, 10.0, 10.0]]
        })).unwrap(),
    ).unwrap();

    let mut reg = ToolRegistry::new();
    register_gis_governance_tools(&mut reg).unwrap();
    register_gis_pool_base_tools(&mut reg).unwrap();
    register_gis_pool_advanced_tools(&mut reg).unwrap();
    let svc = HarnessService::open(&data_root, reg, Limits::default()).unwrap();

    let grant = Grant {
        owner: "u1".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![ws_root.clone()],
        revoked: false,
    };
    let r_lines = svc.bind(&grant, &lines_p, ResourceKind::Vector).unwrap();
    let r_pts = svc.bind(&grant, &pts_p, ResourceKind::Vector).unwrap();
    let r_ras = svc.bind(&grant, &raster_p, ResourceKind::Raster).unwrap();
    let r_dem = svc.bind(&grant, &dem_p, ResourceKind::Raster).unwrap();

    let mut scope = ScopeView::empty("u1", "s1", TaskMode::Spatial);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope.features.insert("gis".into());

    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Spatial,
        slots: BTreeMap::from([
            ("lines".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
            ("pts".into(), SlotSpec { kind: ResourceKind::Vector, required: true }),
            ("ras".into(), SlotSpec { kind: ResourceKind::Raster, required: true }),
            ("dem".into(), SlotSpec { kind: ResourceKind::Raster, required: true }),
        ]),
        steps: vec![
            StepDraft {
                id: "net".into(),
                tool: "gis_build_network".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("lines".into(), vec![InputRef::Slot { slot: "lines".into() }])]),
                params: json!({}),
            },
            StepDraft {
                id: "sp".into(),
                tool: "gis_shortest_path".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("network".into(), vec![InputRef::StepOutput { step_id: "net".into(), port: "network".into() }])]),
                params: json!({ "startNode": "0.000000,0.000000", "endNode": "10.000000,10.000000" }),
            },
            StepDraft {
                id: "dbscan".into(),
                tool: "gis_dbscan".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "pts".into() }])]),
                params: json!({ "eps": 0.1, "minPts": 2 }),
            },
            StepDraft {
                id: "moran".into(),
                tool: "gis_spatial_autocorrelation".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "pts".into() }])]),
                params: json!({ "valueField": "v", "distanceBand": 0.2 }),
            },
            StepDraft {
                id: "xform".into(),
                tool: "gis_coordinate_transform".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "pts".into() }])]),
                params: json!({ "fromCrs": "EPSG:4326", "toCrs": "EPSG:3857" }),
            },
            StepDraft {
                id: "ndvi".into(),
                tool: "gis_raster_indices".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "ras".into() }])]),
                params: json!({ "index": "ndvi", "bandA": 0, "bandB": 1 }),
            },
            StepDraft {
                id: "view".into(),
                tool: "gis_viewshed".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("dem".into(), vec![InputRef::Slot { slot: "dem".into() }])]),
                params: json!({ "observerRow": 0, "observerCol": 0, "observerHeight": 2.0 }),
            },
            StepDraft {
                id: "atlas".into(),
                tool: "gis_map_atlas".into(),
                tool_version: 1,
                inputs: BTreeMap::from([("source".into(), vec![InputRef::Slot { slot: "pts".into() }])]),
                params: json!({ "titleField": "name" }),
            },
        ],
    };

    let prep = svc
        .prepare(
            &scope,
            &grant,
            draft,
            &BTreeMap::from([
                ("lines".into(), r_lines.id),
                ("pts".into(), r_pts.id),
                ("ras".into(), r_ras.id),
                ("dem".into(), r_dem.id),
            ]),
        )
        .unwrap();
    let done = drive(&svc, &prep.run_id, &grant);
    assert_eq!(done.status, RunStatus::Succeeded);

    let out_of = |sid: &str, port: &str| -> String {
        done.steps
            .iter()
            .find(|s| s.step_id == sid)
            .unwrap()
            .outputs[port][0]
            .clone()
    };

    // Shortest path took diagonal (sqrt(200) ~ 14.1421 < 20.0)
    let sp_id = out_of("sp", "metrics");
    let sp_res = done.resources.iter().find(|r| r.id == sp_id).unwrap();
    let cost = sp_res.metadata["totalCost"].as_f64().unwrap();
    assert!((cost - 200.0f64.sqrt()).abs() < 1e-4, "expected diagonal cost ~14.142, got {cost}");

    // DBSCAN found 2 clusters and 1 noise point
    let db_id = out_of("dbscan", "clusters");
    let db_res = done.resources.iter().find(|r| r.id == db_id).unwrap();
    assert_eq!(db_res.metadata["clusterCount"], 2);
    assert_eq!(db_res.metadata["noiseCount"], 1);

    // Viewshed blocked behind ridge at col 2 -> cols 3,4 are NOT visible (visibleCells == 3)
    let vw_id = out_of("view", "raster");
    let vw_res = done.resources.iter().find(|r| r.id == vw_id).unwrap();
    assert_eq!(vw_res.metadata["visibleCells"], 3);

    // Atlas generated 5 pages
    let at_id = out_of("atlas", "atlas");
    let at_res = done.resources.iter().find(|r| r.id == at_id).unwrap();
    assert_eq!(at_res.metadata["pageCount"], 5);

    let _ = fs::remove_dir_all(&data_root);
    let _ = fs::remove_dir_all(&ws_root);
}
