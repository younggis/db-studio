//! Live (GDAL-backed) verification of the non-rewritable container encoding
//! scan. Builds real GeoPackages via `gdal_vector_translate`, then asserts the
//! reversible-warning-only and irreversible-block/accept/report-only behaviour.
//! Skips gracefully when the GDAL library is not discoverable.

use std::collections::BTreeMap;
use std::path::Path;

use gis_core::encoding::{
    analyze_non_rewritable_container, prepare_gis_encoding_copy, EncodingPrepareOptions,
};
use gis_core::gdal_ffi::{gdal_vector_translate, GdalVectorTranslateRequest};
use gis_core::GisCoreError;

fn write_geojson(dir: &Path, name: &str, value: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    let feature_collection = format!(
        "{{\"type\":\"FeatureCollection\",\"features\":[{{\"type\":\"Feature\",\"properties\":{{\"name\":\"{value}\"}},\"geometry\":{{\"type\":\"Point\",\"coordinates\":[1,2]}}}}]}}"
    );
    std::fs::write(&path, feature_collection).unwrap();
    path
}

fn translate_to_gpkg(geojson: &Path, gpkg: &Path) -> bool {
    let req = GdalVectorTranslateRequest {
        input_path: geojson.display().to_string(),
        output_path: gpkg.display().to_string(),
        args: vec![
            "-f".into(),
            "GPKG".into(),
            "-nln".into(),
            "roads".into(),
        ],
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    };
    gdal_vector_translate(&req).is_ok()
}

#[test]
fn live_container_encoding_scan_warns_reversible_and_blocks_irreversible() {
    let dir = std::env::temp_dir().join(format!(
        "gis-core-container-live-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let rev_geojson = write_geojson(&dir, "rev.geojson", "鍚堝苟杈撳嚭");
    let rev_gpkg = dir.join("rev.gpkg");
    if !translate_to_gpkg(&rev_geojson, &rev_gpkg) {
        eprintln!("skip: GDAL unavailable");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    let report = EncodingPrepareOptions {
        report_only: true,
        ..Default::default()
    };

    // Reversible mojibake: warning-only, never blocks, container is untouched.
    let prepared = prepare_gis_encoding_copy(&rev_gpkg, None, &report).unwrap();
    assert_eq!(prepared.path, rev_gpkg, "containers must pass through unchanged");
    let analysis = analyze_non_rewritable_container(
        &rev_gpkg,
        &prepared,
        &["roads".to_string()],
        false,
        true,
    )
    .unwrap();
    assert!(analysis.issue.is_none(), "reversible must not block");
    assert!(analysis.repair.is_some(), "reversible must warn");
    assert!(!analysis.repair.as_ref().unwrap().applied);
    assert!(analysis
        .warnings
        .iter()
        .any(|w| w.contains("non-rewritable container")));
    prepared.cleanup();

    // Irreversible mojibake: blocks by default, accepts with `accept_garbled_text`.
    let bad_geojson = write_geojson(&dir, "bad.geojson", "锟斤拷");
    let bad_gpkg = dir.join("bad.gpkg");
    assert!(translate_to_gpkg(&bad_geojson, &bad_gpkg));
    let bad_prepared = prepare_gis_encoding_copy(&bad_gpkg, None, &report).unwrap();
    match analyze_non_rewritable_container(
        &bad_gpkg,
        &bad_prepared,
        &["roads".to_string()],
        false,
        false,
    ) {
        Err(GisCoreError::EncodingBlocked(issue)) => {
            assert_eq!(issue.status, "irrecoverable");
            assert_eq!(issue.layer.as_deref(), Some("roads"));
        }
        other => panic!("expected EncodingBlocked, got {other:?}"),
    }

    // `accept_garbled_text` continues with the issue retained as warnings.
    let accepted = analyze_non_rewritable_container(
        &bad_gpkg,
        &bad_prepared,
        &["roads".to_string()],
        true,
        false,
    )
    .unwrap();
    assert!(accepted.issue.is_some());
    assert!(accepted.warnings.iter().any(|w| w.contains("kept unchanged")));

    // `report_only` returns the issue without blocking.
    let reported = analyze_non_rewritable_container(
        &bad_gpkg,
        &bad_prepared,
        &["roads".to_string()],
        false,
        true,
    )
    .unwrap();
    assert!(reported.issue.is_some());
    bad_prepared.cleanup();

    let _ = std::fs::remove_dir_all(&dir);
}
