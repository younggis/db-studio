use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gis_core::gdal_ffi::{
    gdal_inspect, gdal_preview_attributes, GdalInspectRequest, GdalPreviewRequest,
};
use gis_core::georef::{
    map_to_pixel, pixel_to_map, solve_georeference, GeorefTransformMode, GroundControlPoint,
};
use gis_core::layer_edit::{
    export_edited_layer_to_file, make_valid_edit_geometry, validate_edit_geometry,
    validate_edit_geometry_with_geos, validate_field_schema, EditFeature, EditFieldDef,
    EditGeometryType, EditLayerSession, EditSourceKind, FeatureSyncState, FieldDataType,
};
use gis_core::snapping::{SnapConfig, SnapExcludeVertex, SnapIndex, SnapKind};
use serde_json::{json, Map, Value};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

fn fixture_path(name: &str) -> PathBuf {
    repo_root()
        .join("tests")
        .join("fixtures")
        .join("gis-edit")
        .join(name)
}

fn gdal_bin_and_env() -> Option<(String, BTreeMap<String, String>)> {
    let root = repo_root();
    let gdal_root = root.join("apps").join("desktop").join("resources").join("gdal");
    let bin = gdal_root.join("bin");
    if !bin.exists() {
        return None;
    }
    let mut env = BTreeMap::new();
    for cand in [
        gdal_root.join("data"),
        gdal_root.join("share").join("gdal"),
    ] {
        if cand.join("gcs.csv").exists() || cand.join("gdalvrt.xsd").exists() {
            env.insert("GDAL_DATA".into(), cand.display().to_string());
            break;
        }
    }
    for cand in [
        gdal_root.join("proj"),
        gdal_root.join("share").join("proj"),
        gdal_root.join("share"),
    ] {
        if cand.join("proj.db").exists() {
            let p = cand.display().to_string();
            env.insert("PROJ_DATA".into(), p.clone());
            env.insert("PROJ_LIB".into(), p);
            break;
        }
    }
    Some((bin.display().to_string(), env))
}

fn temp_test_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn load_geojson_features(name: &str) -> Vec<EditFeature> {
    let raw = fs::read_to_string(fixture_path(name)).expect("read geojson fixture");
    let doc: Value = serde_json::from_str(&raw).expect("parse geojson fixture");
    let arr = doc["features"].as_array().expect("features array");
    arr.iter()
        .enumerate()
        .map(|(idx, f)| EditFeature {
            client_id: format!("loaded_{idx}"),
            fid: Some((idx + 1) as i64),
            primary_key_values: None,
            geometry: Some(f["geometry"].clone()),
            properties: f["properties"]
                .as_object()
                .cloned()
                .unwrap_or_default(),
            state: FeatureSyncState::Unchanged,
        })
        .collect()
}

fn sample_custom_fields() -> Vec<EditFieldDef> {
    vec![
        EditFieldDef {
            name: "name".into(),
            data_type: FieldDataType::String,
            nullable: false,
            default_value: Some(json!("默认要素")),
            width: Some(64),
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "level".into(),
            data_type: FieldDataType::Integer,
            nullable: false,
            default_value: Some(json!(1)),
            width: None,
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "score".into(),
            data_type: FieldDataType::Real,
            nullable: true,
            default_value: Some(json!(2.5)),
            width: None,
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "active".into(),
            data_type: FieldDataType::Boolean,
            nullable: false,
            default_value: Some(json!(true)),
            width: None,
            primary_key: false,
            auto_generated: false,
        },
    ]
}

#[test]
fn ac1_new_layers_custom_fields_and_vector_export_roundtrip() {
    let Some((gdal_bin, gdal_env)) = gdal_bin_and_env() else {
        eprintln!("skip: bundled GDAL binary directory not found");
        return;
    };
    let tmp = temp_test_dir("dbstudio-gis-core-ac1");

    // Verify field schema rejection rules
    assert!(validate_field_schema(&[EditFieldDef {
        name: "geom".into(),
        data_type: FieldDataType::String,
        nullable: true,
        default_value: None,
        width: None,
        primary_key: false,
        auto_generated: false,
    }])
    .is_err());

    struct LayerSpec {
        name: &'static str,
        geom_type: EditGeometryType,
        geom: Value,
        expected_ogr_substr: &'static str,
    }

    let cases = [
        LayerSpec {
            name: "new_pts",
            geom_type: EditGeometryType::Point,
            geom: json!({ "type": "Point", "coordinates": [116.33, 39.92] }),
            expected_ogr_substr: "Point",
        },
        LayerSpec {
            name: "new_lines",
            geom_type: EditGeometryType::LineString,
            geom: json!({ "type": "LineString", "coordinates": [[116.31, 39.91], [116.36, 39.94]] }),
            expected_ogr_substr: "Line",
        },
        LayerSpec {
            name: "new_polys",
            geom_type: EditGeometryType::Polygon,
            geom: json!({
                "type": "Polygon",
                "coordinates": [[[116.31, 39.91], [116.35, 39.91], [116.35, 39.94], [116.31, 39.94], [116.31, 39.91]]]
            }),
            expected_ogr_substr: "Polygon",
        },
    ];

    for case in &cases {
        let mut session =
            EditLayerSession::new_layer(case.name, case.geom_type, "EPSG:4326", sample_custom_fields())
                .expect("new_layer");
        assert!(!session.can_write_back().0);

        let mut props = Map::new();
        props.insert("name".into(), json!("测试要素甲"));
        props.insert("level".into(), json!(7));
        props.insert("score".into(), json!(91.25));
        props.insert("active".into(), json!(false));
        session.add_feature(case.geom.clone(), Some(props)).expect("add_feature");

        // Second feature relies on field defaults
        session.add_feature(case.geom.clone(), None).expect("add_feature defaults");

        for ext in ["geojson", "gpkg", "shp", "fgb"] {
            let out_path = tmp.join(format!("{}.{ext}", case.name));
            let out_str = out_path.display().to_string();
            let export_res = export_edited_layer_to_file(
                &session,
                &out_str,
                None,
                Some(case.name),
                None,
                None,
                if ext == "shp" { Some("UTF-8") } else { None },
                Some(&gdal_bin),
            )
            .expect("export_edited_layer_to_file");
            assert_eq!(export_res.feature_count, 2);

            let inspected = gdal_inspect(&GdalInspectRequest {
                path: out_str.clone(),
                open_options: if ext == "shp" {
                    vec!["ENCODING=UTF-8".into()]
                } else {
                    Vec::new()
                },
                gdal_bin: Some(gdal_bin.clone()),
                env: gdal_env.clone(),
            })
            .expect("gdal_inspect");
            assert_eq!(inspected.layers.len(), 1);
            let layer = &inspected.layers[0];
            assert_eq!(layer.feature_count, Some(2), "ext={ext} layer={}", case.name);
            let gtype = layer.geometry_type.as_deref().unwrap_or("");
            assert!(
                gtype.contains(case.expected_ogr_substr),
                "ext={ext} expected {} got {gtype}",
                case.expected_ogr_substr
            );
            for expected_field in ["name", "level", "score", "active"] {
                assert!(
                    layer.fields.iter().any(|f| f.name == expected_field),
                    "ext={ext} missing field {expected_field}"
                );
            }

            let preview = gdal_preview_attributes(&GdalPreviewRequest {
                path: out_str,
                layer_name: layer.name.clone(),
                limit: 10,
                max_bytes: None,
                open_options: if ext == "shp" {
                    vec!["ENCODING=UTF-8".into()]
                } else {
                    Vec::new()
                },
                gdal_bin: Some(gdal_bin.clone()),
                env: gdal_env.clone(),
            })
            .expect("gdal_preview_attributes");
            assert_eq!(preview.rows.len(), 2);
            assert_eq!(preview.geometries.len(), 2);
            assert_eq!(preview.rows[0].get("name"), Some(&json!("测试要素甲")));
            assert_eq!(preview.rows[1].get("name"), Some(&json!("默认要素")));
            assert_eq!(
                preview.rows[0].get("level").and_then(|v| v.as_i64()),
                Some(7)
            );
            let score = preview.rows[0]
                .get("score")
                .and_then(|v| v.as_f64())
                .expect("score f64");
            assert!((score - 91.25).abs() < 1e-6);
        }
    }

    // Empty 0-feature schema-preserving export (.gpkg)
    let empty_session = EditLayerSession::new_layer(
        "empty_polygons",
        EditGeometryType::Polygon,
        "EPSG:4326",
        sample_custom_fields(),
    )
    .expect("empty session");
    let empty_gpkg = tmp.join("empty_polygons.gpkg");
    let empty_res = export_edited_layer_to_file(
        &empty_session,
        &empty_gpkg.display().to_string(),
        None,
        Some("empty_polygons"),
        None,
        None,
        None,
        Some(&gdal_bin),
    )
    .expect("export empty layer");
    assert_eq!(empty_res.feature_count, 0);
    let empty_info = gdal_inspect(&GdalInspectRequest {
        path: empty_gpkg.display().to_string(),
        open_options: Vec::new(),
        gdal_bin: Some(gdal_bin),
        env: gdal_env,
    })
    .expect("inspect empty gpkg");
    assert_eq!(empty_info.layers[0].feature_count, Some(0));
    assert!(empty_info.layers[0]
        .geometry_type
        .as_deref()
        .unwrap_or("")
        .contains("Polygon"));
    for expected_field in ["name", "level", "score", "active"] {
        assert!(empty_info.layers[0]
            .fields
            .iter()
            .any(|f| f.name == expected_field));
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn ac3_georeference_fixtures_within_preset_tolerances() {
    let raw = fs::read_to_string(fixture_path("georef_gcps.json")).expect("read georef_gcps.json");
    let doc: Value = serde_json::from_str(&raw).expect("parse georef_gcps.json");
    let img_w = doc["imageWidth"].as_f64().unwrap();
    let img_h = doc["imageHeight"].as_f64().unwrap();

    // 1. Exact Affine
    let exact_gcps: Vec<GroundControlPoint> =
        serde_json::from_value(doc["exactAffine"]["gcps"].clone()).unwrap();
    let exact_tol = doc["exactAffine"]["tolerance"].as_f64().unwrap();
    let exact_max_rms = doc["exactAffine"]["expectedMaxRms"].as_f64().unwrap();
    let sol_exact =
        solve_georeference(&exact_gcps, GeorefTransformMode::Affine, Some(img_w), Some(img_h))
            .expect("solve exactAffine");
    assert!(sol_exact.rms_error <= exact_max_rms, "rms={}", sol_exact.rms_error);

    let corners = sol_exact.corners.as_ref().expect("corners");
    let exp_tl = &doc["exactAffine"]["expectedImageCorners"]["topLeft"];
    let exp_br = &doc["exactAffine"]["expectedImageCorners"]["bottomRight"];
    assert!((corners.top_left[0] - exp_tl[0].as_f64().unwrap()).abs() <= exact_tol);
    assert!((corners.top_left[1] - exp_tl[1].as_f64().unwrap()).abs() <= exact_tol);
    assert!((corners.bottom_right[0] - exp_br[0].as_f64().unwrap()).abs() <= exact_tol);
    assert!((corners.bottom_right[1] - exp_br[1].as_f64().unwrap()).abs() <= exact_tol);

    for pt in doc["exactAffine"]["expectedTestPoints"].as_array().unwrap() {
        let px = pt["pixelX"].as_f64().unwrap();
        let py = pt["pixelY"].as_f64().unwrap();
        let ex = pt["expectedMapX"].as_f64().unwrap();
        let ey = pt["expectedMapY"].as_f64().unwrap();
        let mapped = pixel_to_map(&sol_exact, px, py).unwrap();
        assert!((mapped[0] - ex).abs() <= exact_tol);
        assert!((mapped[1] - ey).abs() <= exact_tol);
        let back = map_to_pixel(&sol_exact, mapped[0], mapped[1]).unwrap();
        assert!((back[0] - px).abs() <= 1e-6);
        assert!((back[1] - py).abs() <= 1e-6);
    }

    // 2. Rotated / Sheared Affine
    let rot_gcps: Vec<GroundControlPoint> =
        serde_json::from_value(doc["rotatedAffine"]["gcps"].clone()).unwrap();
    let rot_tol = doc["rotatedAffine"]["tolerance"].as_f64().unwrap();
    let sol_rot = solve_georeference(&rot_gcps, GeorefTransformMode::Affine, Some(img_w), Some(img_h))
        .expect("solve rotatedAffine");
    assert!(sol_rot.rms_error <= doc["rotatedAffine"]["expectedMaxRms"].as_f64().unwrap());
    for pt in doc["rotatedAffine"]["expectedTestPoints"].as_array().unwrap() {
        let px = pt["pixelX"].as_f64().unwrap();
        let py = pt["pixelY"].as_f64().unwrap();
        let mapped = pixel_to_map(&sol_rot, px, py).unwrap();
        assert!((mapped[0] - pt["expectedMapX"].as_f64().unwrap()).abs() <= rot_tol);
        assert!((mapped[1] - pt["expectedMapY"].as_f64().unwrap()).abs() <= rot_tol);
        let back = map_to_pixel(&sol_rot, mapped[0], mapped[1]).unwrap();
        assert!((back[0] - px).abs() <= 1e-6);
        assert!((back[1] - py).abs() <= 1e-6);
    }

    // 3. Perturbed Affine (~0.1 px error)
    let pert_gcps: Vec<GroundControlPoint> =
        serde_json::from_value(doc["perturbedAffine"]["gcps"].clone()).unwrap();
    let pert_tol = doc["perturbedAffine"]["tolerance"].as_f64().unwrap();
    let pert_max_rms = doc["perturbedAffine"]["expectedMaxRms"].as_f64().unwrap();
    let sol_pert = solve_georeference(&pert_gcps, GeorefTransformMode::Affine, None, None)
        .expect("solve perturbedAffine");
    assert!(sol_pert.rms_error <= pert_max_rms, "rms={}", sol_pert.rms_error);
    for pt in doc["perturbedAffine"]["expectedTestPoints"].as_array().unwrap() {
        let mapped =
            pixel_to_map(&sol_pert, pt["pixelX"].as_f64().unwrap(), pt["pixelY"].as_f64().unwrap())
                .unwrap();
        assert!((mapped[0] - pt["expectedMapX"].as_f64().unwrap()).abs() <= pert_tol);
        assert!((mapped[1] - pt["expectedMapY"].as_f64().unwrap()).abs() <= pert_tol);
    }

    // 4. Collinear GCPs must error explicitly
    let col_gcps: Vec<GroundControlPoint> =
        serde_json::from_value(doc["collinearGcps"].clone()).unwrap();
    assert!(solve_georeference(&col_gcps, GeorefTransformMode::Affine, None, None).is_err());

    // 5. Polynomial2 (6+ non-collinear points)
    let poly_pts = [
        (0.0, 0.0),
        (100.0, 0.0),
        (200.0, 0.0),
        (0.0, 100.0),
        (100.0, 50.0),
        (200.0, 100.0),
        (60.0, 80.0),
    ];
    let poly_gcps: Vec<GroundControlPoint> = poly_pts
        .iter()
        .enumerate()
        .map(|(i, &(u, v))| GroundControlPoint {
            id: format!("q{i}"),
            pixel_x: u,
            pixel_y: v,
            map_x: 116.30 + 0.0005 * u + 1e-7 * u * u,
            map_y: 39.95 - 0.0005 * v + 1e-7 * u * v,
            enabled: true,
        })
        .collect();
    let sol_poly = solve_georeference(&poly_gcps, GeorefTransformMode::Polynomial2, None, None)
        .expect("solve poly2");
    assert!(sol_poly.rms_error < 1e-9);
    let p_map = pixel_to_map(&sol_poly, 120.0, 40.0).unwrap();
    let p_back = map_to_pixel(&sol_poly, p_map[0], p_map[1]).unwrap();
    assert!((p_back[0] - 120.0).abs() < 1e-6);
    assert!((p_back[1] - 40.0).abs() < 1e-6);
}

#[test]
fn ac4_geometry_attribute_editing_diff_and_validity() {
    let poly_features = load_geojson_features("edit_polygons.geojson");
    let poly_fields = vec![
        EditFieldDef {
            name: "id".into(),
            data_type: FieldDataType::Integer,
            nullable: false,
            default_value: Some(json!(99)),
            width: None,
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "name".into(),
            data_type: FieldDataType::String,
            nullable: false,
            default_value: Some(json!("新地块")),
            width: Some(64),
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "parcel_no".into(),
            data_type: FieldDataType::Integer,
            nullable: true,
            default_value: None,
            width: None,
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "area_ha".into(),
            data_type: FieldDataType::Real,
            nullable: true,
            default_value: None,
            width: None,
            primary_key: false,
            auto_generated: false,
        },
        EditFieldDef {
            name: "approved".into(),
            data_type: FieldDataType::Boolean,
            nullable: true,
            default_value: Some(json!(false)),
            width: None,
            primary_key: false,
            auto_generated: false,
        },
    ];

    let mut session = EditLayerSession::from_loaded(
        "edit_polygons",
        EditGeometryType::Polygon,
        "EPSG:4326",
        poly_fields,
        EditSourceKind::VectorFile {
            path: fixture_path("edit_polygons.geojson").display().to_string(),
            layer_name: "edit_polygons".into(),
            driver: "GeoJSON".into(),
            encoding: Some("UTF-8".into()),
        },
        poly_features,
    )
    .expect("from_loaded polygons");
    assert!(!session.can_write_back().0);
    assert_eq!(session.features.len(), 2);

    // Move feature 0
    session.move_feature(0, 0.001, 0.001).expect("move_feature");
    assert_eq!(session.features[0].state, FeatureSyncState::Updated);
    let ring0 = session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
        .as_array()
        .unwrap();
    assert!((ring0[0][0].as_f64().unwrap() - 116.316).abs() < 1e-9);

    // Move vertex 0 -> keeps closing vertex synced
    session
        .move_vertex(0, 0, 0, [116.314, 39.914])
        .expect("move_vertex");
    let ring0_after = session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
        .as_array()
        .unwrap();
    assert_eq!(ring0_after[0], json!([116.314, 39.914]));
    assert_eq!(ring0_after[4], json!([116.314, 39.914]));

    // Insert vertex on edge 1 -> now 6 coords
    session
        .insert_vertex(0, 0, 1, [116.348, 39.925])
        .expect("insert_vertex");
    assert_eq!(
        session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap()
            .len(),
        6
    );

    // Adjust edge 0 -> translates vertices 0 and 1 and keeps closing vertex synced
    session
        .adjust_edge(0, 0, 0, 0.0, -0.001)
        .expect("adjust_edge");
    let ring0_edge = session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
        .as_array()
        .unwrap();
    assert!((ring0_edge[0][1].as_f64().unwrap() - 39.913).abs() < 1e-9);
    assert!((ring0_edge[5][1].as_f64().unwrap() - 39.913).abs() < 1e-9);

    // Delete inserted vertex -> back to 5 coords
    session.delete_vertex(0, 0, 2).expect("delete_vertex");
    assert_eq!(
        session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    // Update attributes
    let mut updates = Map::new();
    updates.insert("name".into(), json!("地块甲_已修边"));
    updates.insert("approved".into(), json!(false));
    session
        .update_attributes(0, updates)
        .expect("update_attributes");
    assert_eq!(
        session.features[0].properties.get("name"),
        Some(&json!("地块甲_已修边"))
    );

    // Add new feature + delete second loaded feature
    session
        .add_feature(
            json!({
                "type": "Polygon",
                "coordinates": [[[116.301, 39.901], [116.309, 39.901], [116.309, 39.909], [116.301, 39.901]]]
            }),
            None,
        )
        .expect("add_feature");
    session.delete_feature(1).expect("delete_feature");

    let diff = session.diff_summary();
    assert_eq!(diff.inserted_count, 1);
    assert_eq!(diff.updated_count, 1);
    assert_eq!(diff.deleted_count, 1);
    assert_eq!(diff.total_changes, 3);

    // Undo delete restores feature 1
    assert!(session.undo());
    assert_eq!(session.deleted_features.len(), 0);
    assert_eq!(session.features.len(), 3);
    assert!(session.redo());
    assert_eq!(session.deleted_features.len(), 1);
    assert_eq!(session.features.len(), 2);

    // All remaining geometries pass validation (including GEOS if available)
    let gdal_bin = gdal_bin_and_env().map(|(b, _)| b);
    for feat in &session.features {
        let g = feat.geometry.as_ref().unwrap();
        let res = validate_edit_geometry_with_geos(g, Some(EditGeometryType::Polygon), gdal_bin.as_deref());
        assert!(res.valid, "reasons={:?}", res.reasons);
    }

    // Invalid self-intersecting bowtie is rejected and repairable via GEOSMakeValid
    let bowtie = json!({
        "type": "Polygon",
        "coordinates": [[[116.31, 39.91], [116.33, 39.93], [116.33, 39.91], [116.31, 39.93], [116.31, 39.91]]]
    });
    assert!(!validate_edit_geometry(&bowtie, Some(EditGeometryType::Polygon)).valid);
    if let Some(ref bin) = gdal_bin {
        if let Ok(repaired) = make_valid_edit_geometry(&bowtie, Some(bin)) {
            let recheck = validate_edit_geometry_with_geos(&repaired, None, Some(bin));
            assert!(recheck.valid, "repaired must be valid: {:?}", recheck.reasons);
        }
    }
}

#[test]
fn ac5_arcmap_snapping_on_fixture_datasets() {
    let pts: Vec<Option<Value>> = load_geojson_features("edit_points.geojson")
        .into_iter()
        .map(|f| f.geometry)
        .collect();
    let lines: Vec<Option<Value>> = load_geojson_features("edit_lines.geojson")
        .into_iter()
        .map(|f| f.geometry)
        .collect();
    let polys: Vec<Option<Value>> = load_geojson_features("edit_polygons.geojson")
        .into_iter()
        .map(|f| f.geometry)
        .collect();

    let index = SnapIndex::from_layered_geojson([
        (0, pts.as_slice()),
        (1, lines.as_slice()),
        (2, polys.as_slice()),
    ]);
    // scale = 10_000.0 px/deg -> 12 px = 0.0012 deg
    let scale = 10_000.0;
    let cfg = SnapConfig {
        enabled: true,
        endpoint: true,
        vertex: true,
        edge: true,
        tolerance_px: 12.0,
    };

    // 1. Near line[0] start endpoint [116.310, 39.940] -> Endpoint wins
    let ep = index.snap([116.3104, 39.9403], scale, &cfg, None);
    assert!(ep.snapped);
    assert_eq!(ep.kind, Some(SnapKind::Endpoint));
    assert!((ep.point[0] - 116.310).abs() < 1e-12);
    assert!((ep.point[1] - 39.940).abs() < 1e-12);

    // 2. Near line[0] interior vertex [116.350, 39.940] -> Vertex wins over Edge
    let vx = index.snap([116.3503, 39.9396], scale, &cfg, None);
    assert!(vx.snapped);
    assert_eq!(vx.kind, Some(SnapKind::Vertex));
    assert!((vx.point[0] - 116.350).abs() < 1e-12);
    assert!((vx.point[1] - 39.940).abs() < 1e-12);

    // 3. Near line[0] horizontal segment ([116.310, 39.940] -> [116.350, 39.940]) at x=116.330 -> Edge snap
    let edge = index.snap([116.330, 39.9405], scale, &cfg, None);
    assert!(edge.snapped);
    assert_eq!(edge.kind, Some(SnapKind::Edge));
    assert!((edge.point[0] - 116.330).abs() < 1e-12);
    assert!((edge.point[1] - 39.940).abs() < 1e-12);

    // 4. Outside tolerance (> 0.0012 deg) -> does NOT snap
    let miss = index.snap([116.330, 39.943], scale, &cfg, None);
    assert!(!miss.snapped);
    assert_eq!(miss.kind, None);
    assert_eq!(miss.point, [116.330, 39.943]);

    // 5. Polygon vertex snap & self-snap exclusion
    let poly_vx = index.snap([116.3152, 39.9152], scale, &cfg, None);
    assert!(poly_vx.snapped);
    assert_eq!(poly_vx.kind, Some(SnapKind::Vertex));
    assert_eq!(poly_vx.layer_index, Some(2));
    assert_eq!(poly_vx.feature_index, Some(0));

    let excluded = index.snap(
        [116.3152, 39.9152],
        scale,
        &cfg,
        Some(SnapExcludeVertex {
            layer_index: Some(2),
            feature_index: 0,
            part_index: 0,
            vertex_index: 0,
        }),
    );
    assert!(!excluded.snapped);
}
