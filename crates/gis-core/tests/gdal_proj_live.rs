use std::collections::BTreeMap;

use gis_core::gdal_ffi::{
    gdal_inspect, gdal_vector_translate, GdalInspectRequest, GdalVectorTranslateRequest,
};

#[test]
fn live_translate_shapefile_with_proj_db_epsg4326() {
    let input = r"F:\temp\city_0125.shp";
    if !std::path::Path::new(input).exists() {
        eprintln!("skip: missing {input}");
        return;
    }
    let out = std::env::temp_dir().join(format!(
        "dbstudio-gis-proj-test-{}.gpkg",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&out);
    let req = GdalVectorTranslateRequest {
        input_path: input.into(),
        output_path: out.display().to_string(),
        args: vec![
            "-f".into(),
            "GPKG".into(),
            "-t_srs".into(),
            "EPSG:4326".into(),
        ],
        open_options: vec!["ENCODING=CP936".into()],
        gdal_bin: None,
        env: BTreeMap::new(),
    };
    gdal_vector_translate(&req).expect("translate with PROJ EPSG:4326 must succeed");
    let info = gdal_inspect(&GdalInspectRequest {
        path: out.display().to_string(),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .expect("inspect translated gpkg");
    assert_eq!(info.layers.len(), 1);
    assert_eq!(info.layers[0].feature_count, Some(22));
    let crs = info.layers[0].crs.clone().unwrap_or_default();
    assert!(crs.contains("4326") || crs.contains("WGS 84"), "crs={crs}");
    let _ = std::fs::remove_file(&out);
}
