use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gis_core::china_crs::{wgs84_to_bd09, wgs84_to_gcj02};
use gis_core::gdal_ffi::{gdal_inspect, gdal_preview_attributes, GdalInspectRequest, GdalPreviewRequest};
use gis_core::layer_edit::{
    export_edited_layer_to_file, EditFieldDef, EditGeometryType, EditLayerSession, FieldDataType,
};
use serde_json::json;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

fn gdal_bin_and_env() -> Option<(String, BTreeMap<String, String>)> {
    let root = repo_root();
    let gdal_root = root.join("apps").join("desktop").join("resources").join("gdal");
    let bin = gdal_root.join("bin");
    if !bin.exists() {
        return None;
    }
    let mut env = BTreeMap::new();
    for cand in [gdal_root.join("data"), gdal_root.join("share").join("gdal")] {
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

fn sample_session() -> EditLayerSession {
    let fields = vec![EditFieldDef {
        name: "name".into(),
        data_type: FieldDataType::String,
        nullable: true,
        default_value: None,
        width: Some(32),
        primary_key: false,
        auto_generated: false,
    }];
    let mut sess = EditLayerSession::new_layer(
        "crs_probe",
        EditGeometryType::Point,
        "EPSG:4326",
        fields,
    )
    .expect("new_layer");
    sess.add_feature(
        json!({ "type": "Point", "coordinates": [116.397428, 39.90923] }),
        None,
    )
    .expect("add_feature");
    sess
}

#[test]
fn export_edited_layer_to_file_reprojects_to_target_crs() {
    let Some((gdal_bin, gdal_env)) = gdal_bin_and_env() else {
        eprintln!("skip: bundled GDAL binary directory not found");
        return;
    };
    let tmp = temp_test_dir("dbstudio-gis-core-reproj");
    let sess = sample_session();
    let out = tmp.join("reproj_3857.gpkg");

    let res = export_edited_layer_to_file(
        &sess,
        &out.display().to_string(),
        None,
        Some("crs_probe"),
        Some("EPSG:4326"),
        Some("EPSG:3857"),
        None,
        Some(&gdal_bin),
    )
    .expect("export with target_crs=EPSG:3857 must not fail with -a_srs/-t_srs conflict");
    assert_eq!(res.feature_count, 1);

    let prev = gdal_preview_attributes(&GdalPreviewRequest {
        path: out.display().to_string(),
        layer_name: "crs_probe".into(),
        limit: 5,
        max_bytes: None,
        open_options: Vec::new(),
        gdal_bin: Some(gdal_bin),
        env: gdal_env,
    })
    .expect("preview reprojected gpkg");
    let coords = prev.geometries[0]["coordinates"].as_array().expect("coords");
    let x = coords[0].as_f64().unwrap();
    let y = coords[1].as_f64().unwrap();
    assert!(x > 1.2e7 && y > 4.8e6, "expected Web Mercator coords, got ({x}, {y})");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn export_edited_layer_to_file_supports_china_crs_gcj02_and_bd09() {
    let Some((gdal_bin, gdal_env)) = gdal_bin_and_env() else {
        eprintln!("skip: bundled GDAL binary directory not found");
        return;
    };
    let tmp = temp_test_dir("dbstudio-gis-core-china-crs");
    let sess = sample_session();
    let gcj_out = tmp.join("out_gcj02.gpkg");

    let res = export_edited_layer_to_file(
        &sess,
        &gcj_out.display().to_string(),
        None,
        Some("crs_probe"),
        Some("EPSG:4326"),
        Some("GCJ02"),
        None,
        Some(&gdal_bin),
    )
    .expect("export with target_crs=GCJ02 must succeed");
    assert_eq!(res.feature_count, 1);

    let prev = gdal_preview_attributes(&GdalPreviewRequest {
        path: gcj_out.display().to_string(),
        layer_name: "crs_probe".into(),
        limit: 5,
        max_bytes: None,
        open_options: Vec::new(),
        gdal_bin: Some(gdal_bin),
        env: gdal_env,
    })
    .expect("preview GCJ02 gpkg");
    let coords = prev.geometries[0]["coordinates"].as_array().expect("coords");
    let (exp_x, exp_y) = wgs84_to_gcj02(116.397428, 39.90923);
    assert!((coords[0].as_f64().unwrap() - exp_x).abs() < 1e-6);
    assert!((coords[1].as_f64().unwrap() - exp_y).abs() < 1e-6);

    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn export_edited_layer_to_file_handles_3857_to_gcj02_bd09_to_4326_and_empty_target_crs() {
    let Some((gdal_bin, gdal_env)) = gdal_bin_and_env() else {
        eprintln!("skip: bundled GDAL binary directory not found");
        return;
    };
    let tmp = temp_test_dir("dbstudio-gis-core-china-adv");
    let fields = vec![EditFieldDef {
        name: "name".into(),
        data_type: FieldDataType::String,
        nullable: true,
        default_value: None,
        width: Some(32),
        primary_key: false,
        auto_generated: false,
    }];

    // 1. EPSG:3857 -> GCJ02
    let (lon, lat) = (116.397428_f64, 39.90923_f64);
    let r = 6_378_137.0_f64;
    let x_3857 = lon.to_radians() * r;
    let y_3857 = (std::f64::consts::FRAC_PI_4 + 0.5 * lat.to_radians()).tan().ln() * r;
    let mut sess_3857 =
        EditLayerSession::new_layer("m3857", EditGeometryType::Point, "EPSG:3857", fields.clone())
            .unwrap();
    sess_3857
        .add_feature(json!({ "type": "Point", "coordinates": [x_3857, y_3857] }), None)
        .unwrap();

    let out_gcj = tmp.join("from_3857_to_gcj02.gpkg");
    export_edited_layer_to_file(
        &sess_3857,
        &out_gcj.display().to_string(),
        None,
        Some("m3857"),
        Some("EPSG:3857"),
        Some("GCJ02"),
        None,
        Some(&gdal_bin),
    )
    .expect("EPSG:3857 -> GCJ02 export must succeed");
    let prev_gcj = gdal_preview_attributes(&GdalPreviewRequest {
        path: out_gcj.display().to_string(),
        layer_name: "m3857".into(),
        limit: 5,
        max_bytes: None,
        open_options: Vec::new(),
        gdal_bin: Some(gdal_bin.clone()),
        env: gdal_env.clone(),
    })
    .unwrap();
    let c_gcj = prev_gcj.geometries[0]["coordinates"].as_array().unwrap();
    let (exp_gx, exp_gy) = wgs84_to_gcj02(lon, lat);
    assert!((c_gcj[0].as_f64().unwrap() - exp_gx).abs() < 1e-5);
    assert!((c_gcj[1].as_f64().unwrap() - exp_gy).abs() < 1e-5);

    // 2. BD09 -> EPSG:4326
    let (bd_x, bd_y) = wgs84_to_bd09(lon, lat);
    let mut sess_bd09 =
        EditLayerSession::new_layer("bd09_pts", EditGeometryType::Point, "BD09", fields.clone())
            .unwrap();
    sess_bd09
        .add_feature(json!({ "type": "Point", "coordinates": [bd_x, bd_y] }), None)
        .unwrap();

    let out_4326 = tmp.join("from_bd09_to_4326.gpkg");
    export_edited_layer_to_file(
        &sess_bd09,
        &out_4326.display().to_string(),
        None,
        Some("bd09_pts"),
        Some("BD09"),
        Some("EPSG:4326"),
        None,
        Some(&gdal_bin),
    )
    .expect("BD09 -> EPSG:4326 export must succeed");
    let prev_4326 = gdal_preview_attributes(&GdalPreviewRequest {
        path: out_4326.display().to_string(),
        layer_name: "bd09_pts".into(),
        limit: 5,
        max_bytes: None,
        open_options: Vec::new(),
        gdal_bin: Some(gdal_bin.clone()),
        env: gdal_env.clone(),
    })
    .unwrap();
    let c_4326 = prev_4326.geometries[0]["coordinates"].as_array().unwrap();
    assert!((c_4326[0].as_f64().unwrap() - lon).abs() < 1e-5);
    assert!((c_4326[1].as_f64().unwrap() - lat).abs() < 1e-5);

    // 3. 0-feature .gpkg export with target_crs = EPSG:3857 and GCJ02
    let empty_sess = EditLayerSession::new_layer(
        "empty_reproj",
        EditGeometryType::Polygon,
        "EPSG:4326",
        fields,
    )
    .unwrap();
    for (suffix, tcrs, expected_crs_substr) in [
        ("3857", "EPSG:3857", "3857"),
        ("gcj02", "GCJ02", "4326"),
    ] {
        let out_empty = tmp.join(format!("empty_{suffix}.gpkg"));
        let res = export_edited_layer_to_file(
            &empty_sess,
            &out_empty.display().to_string(),
            None,
            Some("empty_reproj"),
            Some("EPSG:4326"),
            Some(tcrs),
            None,
            Some(&gdal_bin),
        )
        .expect("0-feature export with target_crs must succeed");
        assert_eq!(res.feature_count, 0);

        let insp = gdal_inspect(&GdalInspectRequest {
            path: out_empty.display().to_string(),
            open_options: Vec::new(),
            gdal_bin: Some(gdal_bin.clone()),
            env: gdal_env.clone(),
        })
        .unwrap();
        assert_eq!(insp.layers[0].feature_count, Some(0));
        assert!(insp.layers[0].fields.iter().any(|f| f.name == "name"));
        assert!(
            insp.layers[0]
                .crs
                .as_deref()
                .unwrap_or("")
                .contains(expected_crs_substr),
            "expected CRS containing {expected_crs_substr}, got {:?}",
            insp.layers[0].crs
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}
