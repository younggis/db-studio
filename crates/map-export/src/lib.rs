pub mod crs;
pub mod font;
pub mod job;
pub mod layout;
pub mod render;
pub mod spec;
pub mod tile;
pub mod vector;
pub mod writer;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use resvg::usvg::fontdb;
pub use spec::{
    ExtentCrs, ExtentMode, GeoTiffCompression, GraduatedMethod, OutputFormat, PrintBasemapSpec,
    PrintEstimateResult, PrintExtentSpec, PrintIssueSeverity, PrintJobProgressEvent, PrintJobSpec,
    PrintJobStatus, PrintLabelSpec, PrintLayerSource, PrintLayerSpec, PrintLayoutSpec,
    PrintOutputSpec, PrintPageSpec, PrintStyleRule, PrintStyleSpec, PrintSymbolSpec,
    PrintValidationIssue, RuntimePlatform, StyleKind, ZoomMode,
};

#[derive(Debug, thiserror::Error)]
pub enum MapExportError {
    #[error("Invalid print job specification: {0}")]
    InvalidSpec(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Print job cancelled")]
    Cancelled,
    #[error("GIS error: {0}")]
    Gis(String),
    #[error("Render error: {0}")]
    Render(String),
    #[error("Network error: {0}")]
    Network(String),
}

impl From<gis_core::GisCoreError> for MapExportError {
    fn from(err: gis_core::GisCoreError) -> Self {
        Self::Gis(err.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ExportRuntimeOptions {
    pub platform: RuntimePlatform,
    pub gdal_bin: Option<String>,
    pub gdal_env: BTreeMap<String, String>,
    pub default_tile_cache_dir: Option<PathBuf>,
    pub font_policy: PrintFontPolicy,
    /// Single-job temporary GeoJSON files explicitly owned by the caller to be deleted
    /// when this job finishes, fails, or is cancelled.
    pub cleanup_temp_geojson_files: Vec<PathBuf>,
}

impl ExportRuntimeOptions {
    pub fn new(platform: RuntimePlatform) -> Self {
        Self {
            platform,
            gdal_bin: None,
            gdal_env: BTreeMap::new(),
            default_tile_cache_dir: None,
            font_policy: PrintFontPolicy::default(),
            cleanup_temp_geojson_files: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrintFontPolicy {
    #[default]
    SystemThenEmbedded,
    /// Force using the bundled open-source CJK fallback font (for TC-MP-06 or offline containers).
    EmbeddedOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerFieldSummary {
    pub name: String,
    pub is_numeric: bool,
    pub geometry_kind: String,
}

pub fn estimate_print_job(
    spec: &PrintJobSpec,
    opts: &ExportRuntimeOptions,
) -> PrintEstimateResult {
    spec::estimate_print_job_impl(spec, opts)
}

pub fn execute_print_job<F>(
    job_id: &str,
    spec: &PrintJobSpec,
    opts: &ExportRuntimeOptions,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<PrintJobProgressEvent, MapExportError>
where
    F: FnMut(PrintJobProgressEvent) + Send,
{
    job::execute_print_job_impl(job_id, spec, opts, cancel, on_progress)
}

pub fn inspect_layer_fields(
    source: &PrintLayerSource,
    gdal_bin: Option<&str>,
) -> Result<Vec<LayerFieldSummary>, MapExportError> {
    vector::inspect_layer_fields_impl(source, gdal_bin)
}

pub fn classify_layer_rules(
    source: &PrintLayerSource,
    field: &str,
    kind: StyleKind,
    method: GraduatedMethod,
    class_count: usize,
    base_symbol: &PrintSymbolSpec,
    gdal_bin: Option<&str>,
) -> Result<Vec<PrintStyleRule>, MapExportError> {
    vector::classify_layer_rules_impl(
        source,
        field,
        kind,
        method,
        class_count,
        base_symbol,
        gdal_bin,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;

    fn sample_inline_layer() -> PrintLayerSpec {
        PrintLayerSpec {
            id: "layer-1".to_string(),
            name: "测试点线面".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [
                        {
                            "type": "Feature",
                            "properties": { "name": "中心点", "val": 10 },
                            "geometry": { "type": "Point", "coordinates": [116.40, 39.90] }
                        },
                        {
                            "type": "Feature",
                            "properties": { "name": "道路", "val": 20 },
                            "geometry": { "type": "LineString", "coordinates": [[116.38, 39.89], [116.42, 39.91]] }
                        },
                        {
                            "type": "Feature",
                            "properties": { "name": "区域", "val": 30 },
                            "geometry": { "type": "Polygon", "coordinates": [[[116.39, 39.895], [116.41, 39.895], [116.41, 39.905], [116.39, 39.905], [116.39, 39.895]]] }
                        },
                        {
                            "type": "Feature",
                            "properties": { "name": "空几何" },
                            "geometry": null
                        }
                    ]
                }),
                source_crs: Some("EPSG:4326".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Point {
                    shape: spec::PointShape::Circle,
                    icon_path: None,
                    size_mm: 5.0,
                    rotation_deg: 0.0,
                    color: "#ff0000".to_string(),
                    stroke_color: "#ffffff".to_string(),
                    stroke_width_mm: 0.5,
                },
                rules: Vec::new(),
            },
            label: PrintLabelSpec::default(),
        }
    }

    fn base_spec(out_path: &str, format: OutputFormat) -> PrintJobSpec {
        PrintJobSpec {
            version: 1,
            title: "".to_string(),
            subtitle: "".to_string(),
            extent: PrintExtentSpec {
                mode: ExtentMode::Bbox,
                crs: ExtentCrs::Epsg4326,
                min_x: Some(116.37),
                min_y: Some(39.88),
                max_x: Some(116.43),
                max_y: Some(39.92),
                ..Default::default()
            },
            page: PrintPageSpec {
                width_mm: 100.0,
                height_mm: 80.0,
                dpi: 150,
                margin_mm: 5.0,
            },
            output: PrintOutputSpec {
                path: out_path.to_string(),
                format,
                jpeg_quality: 90,
                geotiff_compression: GeoTiffCompression::Lzw,
                transparent_background: false,
                background_color: "#ffffff".to_string(),
            },
            basemap: PrintBasemapSpec::default(),
            layers: vec![sample_inline_layer()],
            layout: PrintLayoutSpec::default(),
        }
    }

    #[test]
    fn estimate_validates_errors_and_warnings() {
        let dir = std::env::temp_dir().join("map_export_est_test");
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("out.png");
        let mut spec = base_spec(&out.to_string_lossy(), OutputFormat::Png);
        spec.layers[0].visible = false;
        let opts = ExportRuntimeOptions::new(RuntimePlatform::Web);

        let est = estimate_print_job(&spec, &opts);
        assert!(!est.valid);
        assert!(est.issues.iter().any(|i| i.code == "ERR_EMPTY_CONTENT"));

        spec.layers[0].visible = true;
        spec.page.dpi = 50;
        let est2 = estimate_print_job(&spec, &opts);
        assert!(est2.issues.iter().any(|i| i.code == "ERR_INVALID_DPI"));

        spec.page.dpi = 254;
        spec.page.width_mm = 2000.0;
        spec.page.height_mm = 2000.0;
        let est3 = estimate_print_job(&spec, &opts);
        assert!(est3.issues.iter().any(|i| i.code == "WARN_LARGE_PIXELS_WEB"));
        assert!(est3.estimated_peak_memory_mib <= 256);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn execute_png_transparent_and_jpeg_roundtrip() {
        let dir = std::env::temp_dir().join(format!("map_export_mvp_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);

        // 1. Transparent PNG (tests unpremultiply_rgba + streaming PNG)
        let png_path = dir.join("test_transparent.png");
        let mut spec_png = base_spec(&png_path.to_string_lossy(), OutputFormat::Png);
        spec_png.output.transparent_background = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let res = execute_print_job("job-png", &spec_png, &opts, cancel, |_| {})
            .expect("png export succeeds");
        assert_eq!(res.status, PrintJobStatus::Completed);
        assert_eq!(res.skipped_geometries, 1);

        let png_img = image::open(&png_path).expect("open output png");
        assert_eq!(png_img.width(), 591);
        assert_eq!(png_img.height(), 472);
        let rgba = png_img.to_rgba8();
        // Corner pixel inside margin should remain transparent
        assert_eq!(rgba.get_pixel(0, 0).0[3], 0);

        // 2. Streaming Baseline JPEG (tests 16-row MCU encoder + non-multiple-of-16 dimensions)
        let jpg_path = dir.join("test_out.jpg");
        let mut spec_jpg = base_spec(&jpg_path.to_string_lossy(), OutputFormat::Jpeg);
        // Set height > 512 so multiple bands + partial tail rows are exercised
        spec_jpg.page.height_mm = 110.0;
        let cancel2 = Arc::new(AtomicBool::new(false));
        let res2 = execute_print_job("job-jpg", &spec_jpg, &opts, cancel2, |_| {})
            .expect("jpeg export succeeds");
        assert_eq!(res2.status, PrintJobStatus::Completed);

        let jpg_img = image::open(&jpg_path).expect("decode output jpeg");
        assert_eq!(jpg_img.width(), 591);
        assert_eq!(jpg_img.height(), 650);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_xyz_tile_server_and_404_placeholder() {
        // Generate a tiny 256x256 solid blue PNG tile in memory
        let mut tile_img = image::RgbaImage::new(256, 256);
        for p in tile_img.pixels_mut() {
            *p = image::Rgba([20, 100, 200, 255]);
        }
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        tile_img
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
        let tile_payload = Arc::new(png_bytes.into_inner());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();

        let srv_thread = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let mut req_idx = 0usize;
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        req_idx += 1;
                        if req_idx % 2 == 0 {
                            let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(resp.as_bytes());
                        } else {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                tile_payload.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(&tile_payload);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let dir = std::env::temp_dir().join(format!("map_export_tiles_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let out_path = dir.join("tiles.png");
        let cache_dir = dir.join("cache");

        let mut spec = base_spec(&out_path.to_string_lossy(), OutputFormat::Png);
        spec.basemap = PrintBasemapSpec {
            enabled: Some(true),
            url_template: format!("http://{addr}/{{z}}/{{x}}/{{y}}.png"),
            zoom_mode: ZoomMode::Fixed,
            fixed_zoom: Some(12),
            cache_dir: Some(cache_dir.to_string_lossy().into_owned()),
            retries: 1,
            ..Default::default()
        };

        let opts = ExportRuntimeOptions::new(RuntimePlatform::Web);
        let cancel = Arc::new(AtomicBool::new(false));
        let res = execute_print_job("job-tiles", &spec, &opts, cancel, |_| {})
            .expect("tile export completes despite 404s");
        assert!(res.tiles_total > 0);
        assert!(res.failed_tiles > 0);
        assert!(out_path.is_file());

        stop.store(true, Ordering::Relaxed);
        let _ = srv_thread.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancellation_cleans_up_temp_files() {
        let dir = std::env::temp_dir().join(format!("map_export_cancel_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let out_path = dir.join("cancelled.png");
        let temp_geojson = dir.join("temp_input.geojson");
        std::fs::write(
            &temp_geojson,
            r#"{"type":"FeatureCollection","features":[]}"#,
        )
        .unwrap();

        let mut spec = base_spec(&out_path.to_string_lossy(), OutputFormat::Png);
        spec.layers = vec![PrintLayerSpec {
            id: "tmp".to_string(),
            name: "tmp".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::GeojsonFile {
                path: temp_geojson.to_string_lossy().into_owned(),
                source_crs: None,
            },
            style: PrintStyleSpec::default(),
            label: PrintLabelSpec::default(),
        }];

        let mut opts = ExportRuntimeOptions::new(RuntimePlatform::Web);
        opts.cleanup_temp_geojson_files.push(temp_geojson.clone());

        let cancel = Arc::new(AtomicBool::new(true));
        let err = execute_print_job("job-cancel", &spec, &opts, cancel, |_| {}).unwrap_err();
        assert!(matches!(err, MapExportError::Cancelled));
        assert!(!out_path.exists());
        assert!(!job::temp_output_path(&out_path, "job-cancel").exists());
        assert!(!temp_geojson.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_layer_fields_summarizes_inline_geojson() {
        let layer = sample_inline_layer();
        let fields = inspect_layer_fields(&layer.source, None).expect("inspect fields");
        let name_f = fields.iter().find(|f| f.name == "name").unwrap();
        let val_f = fields.iter().find(|f| f.name == "val").unwrap();
        assert!(!name_f.is_numeric);
        assert!(val_f.is_numeric);
        assert_eq!(val_f.geometry_kind, "mixed");
    }

    #[test]
    fn classify_categorized_and_graduated_rules() {
        let source = PrintLayerSource::InlineGeojson {
            feature_collection: json!({
                "type": "FeatureCollection",
                "features": [
                    { "type": "Feature", "properties": { "cat": "住宅", "area": 10.0 }, "geometry": { "type": "Point", "coordinates": [116.4, 39.9] } },
                    { "type": "Feature", "properties": { "cat": "商业", "area": 50.0 }, "geometry": { "type": "Point", "coordinates": [116.41, 39.91] } },
                    { "type": "Feature", "properties": { "cat": "公园", "area": 100.0 }, "geometry": { "type": "Point", "coordinates": [116.42, 39.92] } },
                    { "type": "Feature", "properties": { "cat": "住宅", "area": 200.0 }, "geometry": { "type": "Point", "coordinates": [116.43, 39.93] } },
                    { "type": "Feature", "properties": { "cat": "公园", "area": 400.0 }, "geometry": { "type": "Point", "coordinates": [116.44, 39.94] } }
                ]
            }),
            source_crs: None,
        };
        let base_sym = PrintSymbolSpec::default();

        let cat_rules = classify_layer_rules(
            &source,
            "cat",
            StyleKind::Categorized,
            GraduatedMethod::EqualInterval,
            5,
            &base_sym,
            None,
        )
        .unwrap();
        assert_eq!(cat_rules.len(), 3);

        let eq_rules = classify_layer_rules(
            &source,
            "area",
            StyleKind::Graduated,
            GraduatedMethod::EqualInterval,
            4,
            &base_sym,
            None,
        )
        .unwrap();
        assert_eq!(eq_rules.len(), 4);
        assert!(eq_rules.last().unwrap().inclusive_max);

        let q_rules = classify_layer_rules(
            &source,
            "area",
            StyleKind::Graduated,
            GraduatedMethod::Quantile,
            4,
            &base_sym,
            None,
        )
        .unwrap();
        assert!(!q_rules.is_empty());
        assert!(q_rules.last().unwrap().inclusive_max);
    }

    #[test]
    fn embedded_cjk_font_halo_declutter_and_custom_icons() {
        let dir = std::env::temp_dir().join(format!("map_export_p2_lbl_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // Create PNG and SVG custom icons
        let png_icon = dir.join("pin.png");
        let mut icon_img = image::RgbaImage::new(32, 32);
        for p in icon_img.pixels_mut() {
            *p = image::Rgba([0, 180, 90, 255]);
        }
        icon_img.save(&png_icon).unwrap();

        let svg_icon = dir.join("star.svg");
        std::fs::write(
            &svg_icon,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><circle cx="32" cy="32" r="28" fill="#ea580c"/></svg>"##,
        )
        .unwrap();

        // Dense overlapping points with Chinese names
        let fc = json!({
            "type": "FeatureCollection",
            "features": [
                { "type": "Feature", "properties": { "name": "北京朝阳公园南门", "kind": "png" }, "geometry": { "type": "Point", "coordinates": [116.4000, 39.9000] } },
                { "type": "Feature", "properties": { "name": "朝阳公园西门", "kind": "svg" }, "geometry": { "type": "Point", "coordinates": [116.4005, 39.9002] } }
            ]
        });

        let mut layer = PrintLayerSpec {
            id: "poi".to_string(),
            name: "中文兴趣点".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: fc,
                source_crs: Some("EPSG:4326".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Categorized,
                field: Some("kind".to_string()),
                classification_method: None,
                default_symbol: PrintSymbolSpec::default(),
                rules: vec![
                    PrintStyleRule {
                        label: "PNG图标".to_string(),
                        value: Some(json!("png")),
                        min: None,
                        max: None,
                        inclusive_max: false,
                        symbol: PrintSymbolSpec::Point {
                            shape: spec::PointShape::Circle,
                            icon_path: Some(png_icon.to_string_lossy().into_owned()),
                            size_mm: 6.0,
                            rotation_deg: 45.0,
                            color: "#00b45a".to_string(),
                            stroke_color: "#ffffff".to_string(),
                            stroke_width_mm: 0.4,
                        },
                    },
                    PrintStyleRule {
                        label: "SVG图标".to_string(),
                        value: Some(json!("svg")),
                        min: None,
                        max: None,
                        inclusive_max: false,
                        symbol: PrintSymbolSpec::Point {
                            shape: spec::PointShape::Circle,
                            icon_path: Some(svg_icon.to_string_lossy().into_owned()),
                            size_mm: 6.0,
                            rotation_deg: 45.0,
                            color: "#ea580c".to_string(),
                            stroke_color: "#ffffff".to_string(),
                            stroke_width_mm: 0.4,
                        },
                    },
                ],
            },
            label: PrintLabelSpec {
                enabled: true,
                field: "name".to_string(),
                font_family: None,
                font_size_pt: 12.0,
                color: "#111827".to_string(),
                halo_color: "#ffffff".to_string(),
                halo_width_mm: 0.5,
                offset_x_mm: 0.0,
                offset_y_mm: 0.0,
                allow_overlap: false,
            },
        };

        let mut opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
        opts.font_policy = PrintFontPolicy::EmbeddedOnly;

        let geom = crs::compute_canvas_geometry(&{
            let mut s = base_spec(&dir.join("lbl.png").to_string_lossy(), OutputFormat::Png);
            s.layers = vec![layer.clone()];
            s
        })
        .unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let loaded = vec![vector::load_layer(0, &layer.source, None, &opts.gdal_env, &cancel).unwrap()];

        let mut fm = font::FontManager::new(PrintFontPolicy::EmbeddedOnly);
        let mut spec_declutter = base_spec(&dir.join("lbl.png").to_string_lossy(), OutputFormat::Png);
        spec_declutter.title = "北京市专题图".to_string();
        spec_declutter.subtitle = "测试副标题".to_string();
        spec_declutter.layout.show_graticule = true;
        spec_declutter.layers = vec![layer.clone()];
        let placed_declutter = render::label::plan_labels(&spec_declutter, &geom, &loaded, &mut fm);
        assert_eq!(placed_declutter.len(), 1, "overlapping second label should be decluttered");

        layer.label.allow_overlap = true;
        spec_declutter.layers = vec![layer];
        let placed_all = render::label::plan_labels(&spec_declutter, &geom, &loaded, &mut fm);
        assert_eq!(placed_all.len(), 2, "allowOverlap=true should place both labels");

        // Full execution with EmbeddedOnly + all 6 layout elements + PNG/SVG icons
        let out_png = dir.join("full_p2.png");
        spec_declutter.output.path = out_png.to_string_lossy().into_owned();
        let res = execute_print_job("job-p2-lbl", &spec_declutter, &opts, cancel, |_| {})
            .expect("Phase 2 full PNG export succeeds");
        assert_eq!(res.status, PrintJobStatus::Completed);
        assert!(res.warnings.is_empty(), "no icon fallback warnings expected: {:?}", res.warnings);

        let img = image::open(&out_png).unwrap().to_rgb8();
        let non_white = img.pixels().filter(|p| p.0 != [255, 255, 255]).count();
        assert!(non_white > 1000, "rendered image should contain icons, labels, and layout elements");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn geotiff_rust_fallback_and_pdf_mediabox() {
        let dir = std::env::temp_dir().join(format!("map_export_p2_fmt_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);

        // 1. GeoTIFF (Rust fallback path verified directly via tiff decoder + GeoKeys)
        let tif_path = dir.join("fallback.tif");
        let spec_tif = base_spec(&tif_path.to_string_lossy(), OutputFormat::GeoTiff);
        let geom = crs::compute_canvas_geometry(&spec_tif).unwrap();
        let mut tif_writer = Box::new(
            writer::geotiff::GeoTiffBandWriter::new_rust_fallback(
                &tif_path,
                &geom,
                GeoTiffCompression::Lzw,
                false,
            )
            .unwrap(),
        );
        let mut band = vec![128u8; (geom.width_px as usize) * (geom.height_px as usize) * 4];
        for px in band.chunks_exact_mut(4) {
            px[3] = 255;
        }
        use writer::BandWriter;
        tif_writer.write_band(&mut band, geom.width_px, geom.height_px).unwrap();
        tif_writer.finish().unwrap();

        let tif_file = std::fs::File::open(&tif_path).unwrap();
        let mut decoder = tiff::decoder::Decoder::new(tif_file).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (geom.width_px, geom.height_px));
        let geokeys = decoder.get_tag_u16_vec(tiff::tags::Tag::Unknown(34735)).unwrap();
        assert!(geokeys.contains(&3857), "GeoTIFF must declare EPSG:3857");
        let scale = decoder.get_tag_f64_vec(tiff::tags::Tag::Unknown(33550)).unwrap();
        assert!((scale[0] - geom.meters_per_px).abs() < 1e-6);

        // Also exercise execute_print_job for GeoTiff (auto-picks GDAL if present, else Rust fallback)
        let tif_exec_path = dir.join("exec.tif");
        let spec_tif_exec = base_spec(&tif_exec_path.to_string_lossy(), OutputFormat::GeoTiff);
        let cancel = Arc::new(AtomicBool::new(false));
        let res_tif = execute_print_job("job-tif", &spec_tif_exec, &opts, cancel.clone(), |_| {})
            .expect("GeoTiff job succeeds");
        assert_eq!(res_tif.status, PrintJobStatus::Completed);
        assert!(tif_exec_path.is_file());

        // 2. PDF 1:1 MediaBox (A3 landscape 420mm x 297mm @ 150 DPI)
        let pdf_path = dir.join("a3.pdf");
        let mut spec_pdf = base_spec(&pdf_path.to_string_lossy(), OutputFormat::Pdf);
        spec_pdf.page = PrintPageSpec {
            width_mm: 420.0,
            height_mm: 297.0,
            dpi: 150,
            margin_mm: 10.0,
        };
        let res_pdf = execute_print_job("job-pdf", &spec_pdf, &opts, cancel, |_| {})
            .expect("PDF job succeeds");
        assert_eq!(res_pdf.status, PrintJobStatus::Completed);

        let pdf_text = String::from_utf8_lossy(&std::fs::read(&pdf_path).unwrap()).into_owned();
        let expected_w_pt = 420.0 * 72.0 / 25.4; // 1190.5512
        let expected_h_pt = 297.0 * 72.0 / 25.4; // 841.8898
        let expected_box = format!("/MediaBox [0 0 {expected_w_pt:.4} {expected_h_pt:.4}]");
        assert!(pdf_text.contains(&expected_box), "missing expected MediaBox: {expected_box}");
        assert!(pdf_text.contains("/Filter /DCTDecode"));
        assert!(pdf_text.contains("/Im1"));
        assert!(pdf_text.contains("%%EOF"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
