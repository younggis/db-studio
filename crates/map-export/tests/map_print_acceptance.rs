use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gis_core::gdal_ffi::{gdal_inspect_raster, GdalInspectRasterRequest};
use map_export::crs::compute_canvas_geometry;
use map_export::spec::GeoTiffCompression;
use map_export::writer::geotiff::GeoTiffBandWriter;
use map_export::writer::BandWriter;
use map_export::{
    classify_layer_rules, estimate_print_job, execute_print_job, inspect_layer_fields,
    ExportRuntimeOptions, ExtentCrs, ExtentMode, GraduatedMethod, MapExportError, OutputFormat,
    PrintBasemapSpec, PrintExtentSpec, PrintFontPolicy, PrintJobSpec, PrintJobStatus,
    PrintLabelSpec, PrintLayerSource, PrintLayerSpec, PrintLayoutSpec, PrintOutputSpec,
    PrintPageSpec, PrintStyleRule, PrintStyleSpec, PrintSymbolSpec, RuntimePlatform, StyleKind,
    ZoomMode,
};
use serde_json::json;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockTileServer {
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl MockTileServer {
    fn start(mode: MockTileMode) -> Self {
        let mut tile_img = image::RgbaImage::new(256, 256);
        for (x, y, p) in tile_img.enumerate_pixels_mut() {
            let grid = if x % 32 == 0 || y % 32 == 0 { 40 } else { 0 };
            *p = image::Rgba([210u8.saturating_sub(grid), 228u8.saturating_sub(grid), 245, 255]);
        }
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        tile_img
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .expect("encode mock PNG tile");
        let tile_payload = Arc::new(png_bytes.into_inner());

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock XYZ server");
        listener.set_nonblocking(true).expect("set nonblocking");
        let addr = listener.local_addr().expect("local_addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let join = std::thread::spawn(move || {
            let mut req_idx = 0usize;
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 2048];
                        let _ = stream.read(&mut buf);
                        req_idx += 1;
                        let idx = req_idx;
                        let payload = tile_payload.clone();
                        match mode {
                            MockTileMode::AlwaysOk => {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    payload.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.write_all(&payload);
                            }
                            MockTileMode::Faulty {
                                not_found_every,
                                timeout_every,
                                timeout_delay_ms,
                            } => {
                                if not_found_every > 0 && idx % not_found_every == 0 {
                                    let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                    let _ = stream.write_all(resp.as_bytes());
                                } else if timeout_every > 0 && idx % timeout_every == 0 {
                                    std::thread::spawn(move || {
                                        let mut waited = 0u64;
                                        while waited < timeout_delay_ms {
                                            std::thread::sleep(Duration::from_millis(50));
                                            waited += 50;
                                        }
                                        let resp = "HTTP/1.1 504 Gateway Timeout\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                        let _ = stream.write_all(resp.as_bytes());
                                    });
                                } else {
                                    let hdr = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(hdr.as_bytes());
                                    let _ = stream.write_all(&payload);
                                }
                            }
                            MockTileMode::SlowForCancel { delay_ms } => {
                                std::thread::spawn(move || {
                                    std::thread::sleep(Duration::from_millis(delay_ms));
                                    let hdr = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(hdr.as_bytes());
                                    let _ = stream.write_all(&payload);
                                });
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            stop,
            join: Some(join),
        }
    }

    fn url_template(&self) -> String {
        format!("http://{}/{{z}}/{{x}}/{{y}}.png", self.addr)
    }
}

impl Drop for MockTileServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[derive(Clone, Copy)]
enum MockTileMode {
    AlwaysOk,
    Faulty {
        not_found_every: usize,
        timeout_every: usize,
        timeout_delay_ms: u64,
    },
    SlowForCancel {
        delay_ms: u64,
    },
}

#[cfg(windows)]
fn current_working_set_bytes() -> u64 {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let mut pmc = std::mem::MaybeUninit::<ProcessMemoryCounters>::zeroed();
    let sz = std::mem::size_of::<ProcessMemoryCounters>() as u32;
    unsafe {
        (*pmc.as_mut_ptr()).cb = sz;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), pmc.as_mut_ptr(), sz) != 0 {
            return pmc.assume_init().working_set_size as u64;
        }
    }
    0
}

#[cfg(not(windows))]
fn current_working_set_bytes() -> u64 {
    0
}

fn measure_peak_working_set<F, R>(f: F) -> (R, u64, u64, u64)
where
    F: FnOnce() -> R,
{
    let baseline = current_working_set_bytes();
    let peak = Arc::new(AtomicUsize::new(baseline as usize));
    let done = Arc::new(AtomicBool::new(false));
    let peak_bg = peak.clone();
    let done_bg = done.clone();
    let sampler = std::thread::spawn(move || {
        while !done_bg.load(Ordering::Relaxed) {
            let cur = current_working_set_bytes() as usize;
            let _ = peak_bg.fetch_max(cur, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(25));
        }
    });
    let res = f();
    done.store(true, Ordering::Relaxed);
    let _ = sampler.join();
    let final_cur = current_working_set_bytes();
    let peak_val = (peak.load(Ordering::Relaxed) as u64).max(final_cur);
    let delta = peak_val.saturating_sub(baseline);
    (res, baseline, peak_val, delta)
}

fn read_png_ihdr_dimensions(path: &Path) -> (u32, u32) {
    let mut f = std::fs::File::open(path).expect("open png");
    let mut hdr = [0u8; 24];
    f.read_exact(&mut hdr).expect("read png signature + IHDR");
    assert_eq!(&hdr[0..8], b"\x89PNG\r\n\x1a\n", "valid PNG signature");
    assert_eq!(&hdr[12..16], b"IHDR", "IHDR chunk");
    let w = u32::from_be_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]);
    let h = u32::from_be_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]);
    (w, h)
}

fn read_jpeg_sof_dimensions(path: &Path) -> (u32, u32) {
    let mut f = std::fs::File::open(path).expect("open jpeg");
    let mut soi = [0u8; 2];
    f.read_exact(&mut soi).expect("read JPEG SOI");
    assert_eq!(soi, [0xFF, 0xD8], "valid JPEG SOI");

    loop {
        let mut marker = [0u8; 2];
        f.read_exact(&mut marker).expect("read JPEG marker");
        while marker[0] != 0xFF {
            marker[0] = marker[1];
            let mut b = [0u8; 1];
            f.read_exact(&mut b).expect("sync marker");
            marker[1] = b[0];
        }
        while marker[1] == 0xFF {
            let mut b = [0u8; 1];
            f.read_exact(&mut b).expect("skip fill bytes");
            marker[1] = b[0];
        }
        let code = marker[1];
        if code == 0xD9 || code == 0xDA {
            panic!("reached EOI/SOS without finding SOF marker");
        }
        let mut len_buf = [0u8; 2];
        f.read_exact(&mut len_buf).expect("read segment len");
        let seg_len = u16::from_be_bytes(len_buf) as usize;
        assert!(seg_len >= 2, "invalid JPEG segment len");

        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
        let is_sof = matches!(code, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
        if is_sof {
            let mut sof = [0u8; 5];
            f.read_exact(&mut sof).expect("read SOF payload");
            let h = u16::from_be_bytes([sof[1], sof[2]]) as u32;
            let w = u16::from_be_bytes([sof[3], sof[4]]) as u32;
            return (w, h);
        }
        f.seek(SeekFrom::Current((seg_len - 2) as i64))
            .expect("skip JPEG segment");
    }
}

fn find_bundled_gdal_bin() -> Option<String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cand = manifest_dir
        .parent()?
        .parent()?
        .join("apps")
        .join("desktop")
        .join("resources")
        .join("gdal")
        .join("bin");
    if cand.is_dir() && cand.join("gdal312.dll").is_file() {
        Some(cand.to_string_lossy().into_owned())
    } else {
        None
    }
}

fn create_icon_fixtures(dir: &Path) -> (PathBuf, PathBuf) {
    let png_icon = dir.join("custom_poi.png");
    let mut img = image::RgbaImage::new(32, 32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let dx = x as f32 - 15.5;
        let dy = y as f32 - 15.5;
        if dx * dx + dy * dy <= 14.0 * 14.0 {
            *p = image::Rgba([220, 38, 38, 255]);
        } else {
            *p = image::Rgba([0, 0, 0, 0]);
        }
    }
    img.save(&png_icon).expect("save png icon");

    let svg_icon = dir.join("custom_star.svg");
    std::fs::write(
        &svg_icon,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">
  <polygon points="32,4 39,24 60,24 43,37 49,58 32,45 15,58 21,37 4,24 25,24" fill="#ea580c" stroke="#ffffff" stroke-width="3"/>
</svg>"##,
    )
    .expect("write svg icon");
    (png_icon, svg_icon)
}

fn build_multi_layer_fixtures(png_icon: &Path, svg_icon: &Path) -> Vec<PrintLayerSpec> {
    let polygon_layer = PrintLayerSpec {
        id: "poly-zones".to_string(),
        name: "城市功能区".to_string(),
        visible: true,
        opacity: 1.0,
        source: PrintLayerSource::InlineGeojson {
            feature_collection: json!({
                "type": "FeatureCollection",
                "features": [
                    {
                        "type": "Feature",
                        "properties": { "name": "朝阳公园片区", "area_sqm": 2500000.0 },
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[116.45, 39.92], [116.49, 39.92], [116.49, 39.95], [116.45, 39.95], [116.45, 39.92]]]
                        }
                    },
                    {
                        "type": "Feature",
                        "properties": { "name": "核心商务区", "area_sqm": 850000.0 },
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[116.40, 39.90], [116.44, 39.90], [116.44, 39.92], [116.40, 39.92], [116.40, 39.90]]]
                        }
                    },
                    {
                        "type": "Feature",
                        "properties": { "name": "使馆区", "area_sqm": 1200000.0 },
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[116.44, 39.93], [116.45, 39.93], [116.45, 39.945], [116.44, 39.945], [116.44, 39.93]]]
                        }
                    },
                    {
                        "type": "Feature",
                        "properties": { "name": "奥林匹克绿地", "area_sqm": 4200000.0 },
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[116.37, 39.94], [116.40, 39.94], [116.40, 39.955], [116.37, 39.955], [116.37, 39.94]]]
                        }
                    }
                ]
            }),
            source_crs: Some("EPSG:4326".to_string()),
        },
        style: PrintStyleSpec {
            kind: StyleKind::Graduated,
            field: Some("area_sqm".to_string()),
            classification_method: Some(GraduatedMethod::EqualInterval),
            default_symbol: PrintSymbolSpec::Polygon {
                fill_color: "#3b82f6".to_string(),
                fill_opacity: 0.35,
                stroke_color: "#1d4ed8".to_string(),
                stroke_width_mm: 0.5,
                dash_array_mm: vec![],
            },
            rules: vec![
                PrintStyleRule {
                    label: "中低面积".to_string(),
                    value: None,
                    min: Some(0.0),
                    max: Some(1500000.0),
                    inclusive_max: false,
                    symbol: PrintSymbolSpec::Polygon {
                        fill_color: "#93c5fd".to_string(),
                        fill_opacity: 0.4,
                        stroke_color: "#2563eb".to_string(),
                        stroke_width_mm: 0.5,
                        dash_array_mm: vec![],
                    },
                },
                PrintStyleRule {
                    label: "大型片区".to_string(),
                    value: None,
                    min: Some(1500000.0),
                    max: Some(5000000.0),
                    inclusive_max: true,
                    symbol: PrintSymbolSpec::Polygon {
                        fill_color: "#1d4ed8".to_string(),
                        fill_opacity: 0.45,
                        stroke_color: "#1e3a8a".to_string(),
                        stroke_width_mm: 0.6,
                        dash_array_mm: vec![2.0, 1.0],
                    },
                },
            ],
        },
        label: PrintLabelSpec {
            enabled: true,
            field: "name".to_string(),
            font_family: None,
            font_size_pt: 11.0,
            color: "#1e3a8a".to_string(),
            halo_color: "#ffffff".to_string(),
            halo_width_mm: 0.5,
            offset_x_mm: 0.0,
            offset_y_mm: 0.0,
            allow_overlap: false,
        },
    };

    let road_layer = PrintLayerSpec {
        id: "roads".to_string(),
        name: "主干路网".to_string(),
        visible: true,
        opacity: 1.0,
        source: PrintLayerSource::InlineGeojson {
            feature_collection: json!({
                "type": "FeatureCollection",
                "features": [
                    {
                        "type": "Feature",
                        "properties": { "name": "长安街", "road_class": "主干道" },
                        "geometry": {
                            "type": "LineString",
                            "coordinates": [[116.36, 39.908], [116.49, 39.908]]
                        }
                    },
                    {
                        "type": "Feature",
                        "properties": { "name": "东三环中路", "road_class": "快速路" },
                        "geometry": {
                            "type": "LineString",
                            "coordinates": [[116.46, 39.88], [116.46, 39.96]]
                        }
                    }
                ]
            }),
            source_crs: Some("EPSG:4326".to_string()),
        },
        style: PrintStyleSpec {
            kind: StyleKind::Single,
            field: None,
            classification_method: None,
            default_symbol: PrintSymbolSpec::Line {
                color: "#f59e0b".to_string(),
                width_mm: 0.9,
                dash_array_mm: vec![],
                line_cap: map_export::spec::LineCapStyle::Round,
                line_join: map_export::spec::LineJoinStyle::Round,
            },
            rules: vec![],
        },
        label: PrintLabelSpec {
            enabled: true,
            field: "name".to_string(),
            font_family: None,
            font_size_pt: 10.0,
            color: "#78350f".to_string(),
            halo_color: "#ffffff".to_string(),
            halo_width_mm: 0.5,
            offset_x_mm: 0.0,
            offset_y_mm: 0.0,
            allow_overlap: false,
        },
    };

    let poi_layer = PrintLayerSpec {
        id: "pois".to_string(),
        name: "重点兴趣点".to_string(),
        visible: true,
        opacity: 1.0,
        source: PrintLayerSource::InlineGeojson {
            feature_collection: json!({
                "type": "FeatureCollection",
                "features": [
                    {
                        "type": "Feature",
                        "properties": { "name": "北京朝阳公园南门", "category": "公园" },
                        "geometry": { "type": "Point", "coordinates": [116.476, 39.930] }
                    },
                    {
                        "type": "Feature",
                        "properties": { "name": "朝阳公园西门", "category": "交通" },
                        "geometry": { "type": "Point", "coordinates": [116.470, 39.940] }
                    },
                    {
                        "type": "Feature",
                        "properties": { "name": "国贸CBD中心", "category": "商业" },
                        "geometry": { "type": "Point", "coordinates": [116.458, 39.909] }
                    }
                ]
            }),
            source_crs: Some("EPSG:4326".to_string()),
        },
        style: PrintStyleSpec {
            kind: StyleKind::Categorized,
            field: Some("category".to_string()),
            classification_method: None,
            default_symbol: PrintSymbolSpec::default(),
            rules: vec![
                PrintStyleRule {
                    label: "公园入口".to_string(),
                    value: Some(json!("公园")),
                    min: None,
                    max: None,
                    inclusive_max: false,
                    symbol: PrintSymbolSpec::Point {
                        shape: map_export::spec::PointShape::Circle,
                        icon_path: Some(png_icon.to_string_lossy().into_owned()),
                        size_mm: 6.0,
                        rotation_deg: 45.0,
                        color: "#16a34a".to_string(),
                        stroke_color: "#ffffff".to_string(),
                        stroke_width_mm: 0.4,
                    },
                },
                PrintStyleRule {
                    label: "商业地标".to_string(),
                    value: Some(json!("商业")),
                    min: None,
                    max: None,
                    inclusive_max: false,
                    symbol: PrintSymbolSpec::Point {
                        shape: map_export::spec::PointShape::Star,
                        icon_path: Some(svg_icon.to_string_lossy().into_owned()),
                        size_mm: 6.0,
                        rotation_deg: 45.0,
                        color: "#ea580c".to_string(),
                        stroke_color: "#ffffff".to_string(),
                        stroke_width_mm: 0.4,
                    },
                },
                PrintStyleRule {
                    label: "交通节点".to_string(),
                    value: Some(json!("交通")),
                    min: None,
                    max: None,
                    inclusive_max: false,
                    symbol: PrintSymbolSpec::Point {
                        shape: map_export::spec::PointShape::Triangle,
                        icon_path: None,
                        size_mm: 4.5,
                        rotation_deg: 0.0,
                        color: "#0284c7".to_string(),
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

    vec![polygon_layer, road_layer, poi_layer]
}

/// TC-MP-01, TC-MP-02, TC-MP-03:
/// 10,000 x 10,000 px stress test across PNG, JPEG, GeoTIFF (GDAL + Rust fallback), and PDF (1:1 physical MediaBox),
/// verifying dimensions, CRS/GeoTransform, PDF MediaBox/XObjects, and low streaming memory delta <= 256 MiB.
#[test]
fn tc_mp_01_02_03_10k_four_formats_and_spatial_pdf_accuracy() {
    let tmp = TempDirGuard::new("qa_mp_10k");
    let srv = MockTileServer::start(MockTileMode::AlwaysOk);
    let (png_icon, svg_icon) = create_icon_fixtures(tmp.path());
    let layers = build_multi_layer_fixtures(&png_icon, &svg_icon);
    let cache_dir = tmp.path().join("tiles_cache");

    let mut opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
    opts.gdal_bin = find_bundled_gdal_bin();
    opts.font_policy = PrintFontPolicy::SystemThenEmbedded;

    let mut base_spec = PrintJobSpec {
        version: 1,
        title: "北京市朝阳区专题出图测试".to_string(),
        subtitle: "1000mm × 1000mm @ 254 DPI (10,000 × 10,000 px)".to_string(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.36),
            min_y: Some(39.88),
            max_x: Some(116.50),
            max_y: Some(39.96),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 1000.0,
            height_mm: 1000.0,
            dpi: 254,
            margin_mm: 12.0,
        },
        output: PrintOutputSpec {
            path: String::new(),
            format: OutputFormat::Png,
            jpeg_quality: 85,
            geotiff_compression: GeoTiffCompression::Lzw,
            transparent_background: false,
            background_color: "#ffffff".to_string(),
        },
        basemap: PrintBasemapSpec {
            enabled: Some(true),
            url_template: srv.url_template(),
            subdomains: vec![],
            zoom_mode: ZoomMode::Fixed,
            fixed_zoom: Some(14),
            min_zoom: 0,
            max_zoom: 19,
            opacity: 1.0,
            headers: BTreeMap::new(),
            max_concurrency: 6,
            timeout_sec: 15,
            retries: 1,
            cache_dir: Some(cache_dir.to_string_lossy().into_owned()),
        },
        layers,
        layout: PrintLayoutSpec {
            show_title: true,
            show_legend: true,
            legend_position: map_export::spec::CornerPosition::BottomRight,
            show_scale_bar: true,
            scale_bar_position: map_export::spec::ScaleBarPosition::BottomLeft,
            show_north_arrow: true,
            north_arrow_position: map_export::spec::NorthArrowPosition::TopRight,
            show_border: true,
            show_graticule: true,
            ..PrintLayoutSpec::default()
        },
    };

    let mut memory_violations: Vec<String> = Vec::new();

    // 1. PNG 10,000 x 10,000
    let png_path = tmp.path().join("wall_10k.png");
    base_spec.output.path = png_path.to_string_lossy().into_owned();
    base_spec.output.format = OutputFormat::Png;
    let est_png = estimate_print_job(&base_spec, &opts);
    assert!(est_png.valid, "PNG estimate invalid: {:?}", est_png.issues);
    assert_eq!((est_png.width_px, est_png.height_px), (10_000, 10_000));
    assert!(est_png.estimated_peak_memory_mib <= 256);

    let t0 = Instant::now();
    let (png_res, _base, _peak, png_delta) = measure_peak_working_set(|| {
        execute_print_job(
            "qa-10k-png",
            &base_spec,
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
    });
    let png_ev = png_res.expect("10k PNG export succeeds");
    assert_eq!(png_ev.status, PrintJobStatus::Completed);
    assert_eq!(png_ev.failed_tiles, 0);
    assert_eq!(read_png_ihdr_dimensions(&png_path), (10_000, 10_000));
    let png_bytes = std::fs::metadata(&png_path).unwrap().len();
    eprintln!(
        "[QA TC-MP-01] PNG 10k: {} bytes, duration={:?}, ws_delta={} MiB",
        png_bytes,
        t0.elapsed(),
        png_delta / (1024 * 1024)
    );
    if png_delta > 256 * 1024 * 1024 {
        memory_violations.push(format!("PNG 10k ws_delta={} MiB (> 256 MiB)", png_delta / (1024 * 1024)));
    }
    let _ = std::fs::remove_file(&png_path);

    // 2. JPEG 10,000 x 10,000
    let jpg_path = tmp.path().join("wall_10k.jpg");
    base_spec.output.path = jpg_path.to_string_lossy().into_owned();
    base_spec.output.format = OutputFormat::Jpeg;
    let t1 = Instant::now();
    let (jpg_res, _base, _peak, jpg_delta) = measure_peak_working_set(|| {
        execute_print_job(
            "qa-10k-jpg",
            &base_spec,
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
    });
    let jpg_ev = jpg_res.expect("10k JPEG export succeeds");
    assert_eq!(jpg_ev.status, PrintJobStatus::Completed);
    assert_eq!(read_jpeg_sof_dimensions(&jpg_path), (10_000, 10_000));
    let jpg_bytes = std::fs::metadata(&jpg_path).unwrap().len();
    eprintln!(
        "[QA TC-MP-01] JPEG 10k: {} bytes, duration={:?}, ws_delta={} MiB",
        jpg_bytes,
        t1.elapsed(),
        jpg_delta / (1024 * 1024)
    );
    if jpg_delta > 256 * 1024 * 1024 {
        memory_violations.push(format!("JPEG 10k ws_delta={} MiB (> 256 MiB)", jpg_delta / (1024 * 1024)));
    }
    let _ = std::fs::remove_file(&jpg_path);

    // 3. GeoTIFF 10,000 x 10,000 (GDAL path when apps/desktop/resources/gdal/bin is available)
    let tif_path = tmp.path().join("wall_10k.tif");
    base_spec.output.path = tif_path.to_string_lossy().into_owned();
    base_spec.output.format = OutputFormat::GeoTiff;
    let t2 = Instant::now();
    let (tif_res, _base, _peak, tif_delta) = measure_peak_working_set(|| {
        execute_print_job(
            "qa-10k-tif",
            &base_spec,
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
    });
    let tif_ev = tif_res.expect("10k GeoTIFF export succeeds");
    assert_eq!(tif_ev.status, PrintJobStatus::Completed);
    let tif_bytes = std::fs::metadata(&tif_path).unwrap().len();
    eprintln!(
        "[QA TC-MP-01/02] GeoTIFF 10k (gdal_bin={:?}): {} bytes, duration={:?}, ws_delta={} MiB",
        opts.gdal_bin.is_some(),
        tif_bytes,
        t2.elapsed(),
        tif_delta / (1024 * 1024)
    );
    if tif_delta > 256 * 1024 * 1024 {
        memory_violations.push(format!("GeoTIFF 10k ws_delta={} MiB (> 256 MiB)", tif_delta / (1024 * 1024)));
    }

    // Verify GeoTIFF metadata (TC-MP-02) via tiff header decoder (without loading pixel buffers)
    {
        let f = std::fs::File::open(&tif_path).unwrap();
        let mut decoder = tiff::decoder::Decoder::new(f).expect("decode GeoTIFF IFD");
        assert_eq!(decoder.dimensions().unwrap(), (10_000, 10_000));
        let scale = decoder
            .get_tag_f64_vec(tiff::tags::Tag::Unknown(33550))
            .expect("ModelPixelScaleTag");
        let tie = decoder
            .get_tag_f64_vec(tiff::tags::Tag::Unknown(33922))
            .expect("ModelTiepointTag");
        let geokeys = decoder
            .get_tag_u16_vec(tiff::tags::Tag::Unknown(34735))
            .expect("GeoKeyDirectoryTag");
        assert!(geokeys.contains(&3857), "GeoTIFF must declare EPSG:3857");
        assert!(
            (scale[0] - est_png.fitted_extent_3857[2] + est_png.fitted_extent_3857[0]).abs() > 0.0
        );
        let expected_mpp = (est_png.fitted_extent_3857[2] - est_png.fitted_extent_3857[0])
            / (est_png.map_width_px as f64);
        assert!(
            (scale[0] - expected_mpp).abs() < expected_mpp * 1e-6,
            "pixel scale mismatch: got {}, expected {}",
            scale[0],
            expected_mpp
        );
        let origin_x_err_px = (tie[3] - est_png.fitted_extent_3857[0]).abs() / expected_mpp;
        let origin_y_err_px = (tie[4] - est_png.fitted_extent_3857[3]).abs() / expected_mpp;
        assert!(
            origin_x_err_px < 1.0 && origin_y_err_px < 1.0,
            "GeoTransform origin error >= 1 px: dx={origin_x_err_px}, dy={origin_y_err_px}"
        );
    }

    // Also verify via GDAL inspect if bundled GDAL is present
    let mut gdal_errors: Vec<String> = Vec::new();
    if let Some(ref gdal_dir) = opts.gdal_bin {
        match gdal_inspect_raster(&GdalInspectRasterRequest {
            path: tif_path.to_string_lossy().into_owned(),
            gdal_bin: Some(gdal_dir.clone()),
            env: BTreeMap::new(),
        }) {
            Ok(info) => {
                assert_eq!(info.driver_short_name, "GTiff");
                assert_eq!((info.width, info.height), (10_000, 10_000));
                assert_eq!(info.crs.as_deref(), Some("EPSG:3857"));
                let px_size = info.pixel_size.expect("GDAL pixel_size");
                let expected_mpp = (est_png.fitted_extent_3857[2] - est_png.fitted_extent_3857[0])
                    / (est_png.map_width_px as f64);
                assert!((px_size[0] - expected_mpp).abs() < expected_mpp * 1e-6);
                assert!((px_size[1] + expected_mpp).abs() < expected_mpp * 1e-6);
                let ext = info.extent.expect("GDAL extent");
                assert!((ext.min_x - est_png.fitted_extent_3857[0]).abs() / expected_mpp < 1.0);
                assert!((ext.max_y - est_png.fitted_extent_3857[3]).abs() / expected_mpp < 1.0);
            }
            Err(e) => {
                gdal_errors.push(format!("gdal_inspect_raster failed: {e}"));
            }
        }
    }
    let _ = std::fs::remove_file(&tif_path);

    // 3b. Also verify Rust fallback GeoTIFF writer directly (simulating no GDAL DLL environment)
    {
        let fallback_tif = tmp.path().join("fallback_geotiff.tif");
        let mut small_spec = base_spec.clone();
        small_spec.page = PrintPageSpec {
            width_mm: 60.0,
            height_mm: 60.0,
            dpi: 150,
            margin_mm: 5.0,
        };
        let geom = compute_canvas_geometry(&small_spec).unwrap();
        let mut w = Box::new(
            GeoTiffBandWriter::new_rust_fallback(
                &fallback_tif,
                &geom,
                GeoTiffCompression::Lzw,
                false,
            )
            .expect("rust fallback GeoTIFF writer"),
        );
        let mut buf = vec![200u8; (geom.width_px as usize) * (geom.height_px as usize) * 4];
        w.write_band(&mut buf, geom.width_px, geom.height_px)
            .unwrap();
        w.finish().unwrap();

        let f = std::fs::File::open(&fallback_tif).unwrap();
        let mut dec = tiff::decoder::Decoder::new(f).unwrap();
        assert_eq!(dec.dimensions().unwrap(), (geom.width_px, geom.height_px));
        assert!(dec
            .get_tag_u16_vec(tiff::tags::Tag::Unknown(34735))
            .unwrap()
            .contains(&3857));
        let _ = std::fs::remove_file(&fallback_tif);
    }

    // 4. PDF 10,000 x 10,000 @ 1000mm x 1000mm (TC-MP-01 & TC-MP-03)
    let pdf_path = tmp.path().join("wall_10k.pdf");
    base_spec.output.path = pdf_path.to_string_lossy().into_owned();
    base_spec.output.format = OutputFormat::Pdf;
    let t3 = Instant::now();
    let (pdf_res, _base, _peak, pdf_delta) = measure_peak_working_set(|| {
        execute_print_job(
            "qa-10k-pdf",
            &base_spec,
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
    });
    let pdf_ev = pdf_res.expect("10k PDF export succeeds");
    assert_eq!(pdf_ev.status, PrintJobStatus::Completed);
    let pdf_bytes = std::fs::metadata(&pdf_path).unwrap().len();
    eprintln!(
        "[QA TC-MP-01/03] PDF 10k: {} bytes, duration={:?}, ws_delta={} MiB",
        pdf_bytes,
        t3.elapsed(),
        pdf_delta / (1024 * 1024)
    );
    if pdf_delta > 256 * 1024 * 1024 {
        memory_violations.push(format!("PDF 10k ws_delta={} MiB (> 256 MiB)", pdf_delta / (1024 * 1024)));
    }

    // Inspect PDF tail (Page object & MediaBox & /Im1..Im20) without holding huge vectors needlessly
    let pdf_raw = std::fs::read(&pdf_path).unwrap();
    let tail_start = pdf_raw.len().saturating_sub(64 * 1024);
    let tail_str = String::from_utf8_lossy(&pdf_raw[tail_start..]);
    let expected_pt = 1000.0 * 72.0 / 25.4; // 2834.6457 pt
    let expected_box = format!("/MediaBox [0 0 {expected_pt:.4} {expected_pt:.4}]");
    assert!(
        tail_str.contains(&expected_box),
        "PDF 1000x1000mm MediaBox mismatch; expected {expected_box}"
    );
    assert!(tail_str.contains("/Im1 "), "missing /Im1 band XObject");
    assert!(tail_str.contains("/Im20 "), "missing /Im20 band XObject (10000/512=20 bands)");
    assert!(tail_str.contains("%%EOF"), "missing PDF EOF");
    drop(pdf_raw);
    let _ = std::fs::remove_file(&pdf_path);

    // 5. TC-MP-03 extra: A3 landscape 420mm x 297mm @ 300 DPI PDF
    let a3_pdf = tmp.path().join("a3_landscape.pdf");
    let mut a3_spec = base_spec;
    a3_spec.basemap.enabled = Some(false);
    a3_spec.output.path = a3_pdf.to_string_lossy().into_owned();
    a3_spec.output.format = OutputFormat::Pdf;
    a3_spec.page = PrintPageSpec {
        width_mm: 420.0,
        height_mm: 297.0,
        dpi: 300,
        margin_mm: 10.0,
    };
    execute_print_job(
        "qa-a3-pdf",
        &a3_spec,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("A3 PDF succeeds");
    let a3_bytes = std::fs::read(&a3_pdf).unwrap();
    let a3_tail = String::from_utf8_lossy(&a3_bytes[a3_bytes.len().saturating_sub(32 * 1024)..]);
    let w_pt = 420.0 * 72.0 / 25.4;
    let h_pt = 297.0 * 72.0 / 25.4;
    assert!(a3_tail.contains(&format!("/MediaBox [0 0 {w_pt:.4} {h_pt:.4}]")));

    assert!(
        memory_violations.is_empty() && gdal_errors.is_empty(),
        "Acceptance failures: memory_violations={:?}, gdal_errors={:?}",
        memory_violations,
        gdal_errors
    );
}

/// TC-MP-05, TC-MP-06:
/// EmbeddedOnly CJK fallback font renders Chinese labels cleanly with halo and decluttering.
#[test]
fn tc_mp_05_06_embedded_cjk_font_halo_and_decluttering() {
    let tmp = TempDirGuard::new("qa_mp_cjk");
    let mut opts = ExportRuntimeOptions::new(RuntimePlatform::Web);
    opts.font_policy = PrintFontPolicy::EmbeddedOnly;

    let make_spec = |allow_overlap: bool, out_name: &str| PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.38),
            min_y: Some(39.89),
            max_x: Some(116.42),
            max_y: Some(39.92),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 80.0,
            height_mm: 60.0,
            dpi: 150,
            margin_mm: 4.0,
        },
        output: PrintOutputSpec {
            path: tmp.path().join(out_name).to_string_lossy().into_owned(),
            format: OutputFormat::Png,
            jpeg_quality: 90,
            geotiff_compression: GeoTiffCompression::Lzw,
            transparent_background: false,
            background_color: "#ffffff".to_string(),
        },
        basemap: PrintBasemapSpec::default(),
        layers: vec![
            PrintLayerSpec {
                id: "roads".to_string(),
                name: "道路".to_string(),
                visible: true,
                opacity: 1.0,
                source: PrintLayerSource::InlineGeojson {
                    feature_collection: json!({
                        "type": "FeatureCollection",
                        "features": [{
                            "type": "Feature",
                            "properties": { "name": "长安街" },
                            "geometry": { "type": "LineString", "coordinates": [[116.385, 39.898], [116.415, 39.898]] }
                        }]
                    }),
                    source_crs: Some("EPSG:4326".to_string()),
                },
                style: PrintStyleSpec {
                    kind: StyleKind::Single,
                    field: None,
                    classification_method: None,
                    default_symbol: PrintSymbolSpec::Line {
                        color: "#d97706".to_string(),
                        width_mm: 0.6,
                        dash_array_mm: vec![],
                        line_cap: map_export::spec::LineCapStyle::Round,
                        line_join: map_export::spec::LineJoinStyle::Round,
                    },
                    rules: vec![],
                },
                label: PrintLabelSpec {
                    enabled: true,
                    field: "name".to_string(),
                    font_family: None,
                    font_size_pt: 11.0,
                    color: "#111827".to_string(),
                    halo_color: "#ffffff".to_string(),
                    halo_width_mm: 0.5,
                    offset_x_mm: 0.0,
                    offset_y_mm: 0.0,
                    allow_overlap,
                },
            },
            PrintLayerSpec {
                id: "dense-poi".to_string(),
                name: "密集地名".to_string(),
                visible: true,
                opacity: 1.0,
                source: PrintLayerSource::InlineGeojson {
                    feature_collection: json!({
                        "type": "FeatureCollection",
                        "features": [
                            {
                                "type": "Feature",
                                "properties": { "name": "北京朝阳公园南门" },
                                "geometry": { "type": "Point", "coordinates": [116.4000, 39.9080] }
                            },
                            {
                                "type": "Feature",
                                "properties": { "name": "朝阳公园西门" },
                                "geometry": { "type": "Point", "coordinates": [116.4005, 39.9082] }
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
                        shape: map_export::spec::PointShape::Circle,
                        icon_path: None,
                        size_mm: 2.0,
                        rotation_deg: 0.0,
                        color: "#2563eb".to_string(),
                        stroke_color: "#ffffff".to_string(),
                        stroke_width_mm: 0.3,
                    },
                    rules: vec![],
                },
                label: PrintLabelSpec {
                    enabled: true,
                    field: "name".to_string(),
                    font_family: None,
                    font_size_pt: 14.0,
                    color: "#111827".to_string(),
                    halo_color: "#ffffff".to_string(),
                    halo_width_mm: 0.5,
                    offset_x_mm: 0.0,
                    offset_y_mm: 0.0,
                    allow_overlap,
                },
            },
        ],
        layout: PrintLayoutSpec {
            show_title: false,
            show_legend: false,
            show_scale_bar: false,
            show_north_arrow: false,
            show_border: false,
            show_graticule: false,
            ..Default::default()
        },
    };

    let spec_declutter = make_spec(false, "declutter.png");
    let spec_overlap = make_spec(true, "overlap.png");

    execute_print_job(
        "qa-cjk-declutter",
        &spec_declutter,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("decluttered CJK render succeeds");
    execute_print_job(
        "qa-cjk-overlap",
        &spec_overlap,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("overlap CJK render succeeds");

    let img_declutter = image::open(&spec_declutter.output.path).unwrap().to_rgb8();
    let img_overlap = image::open(&spec_overlap.output.path).unwrap().to_rgb8();

    let dark_pixels = |img: &image::RgbImage| -> usize {
        img.pixels()
            .filter(|p| p.0[0] < 80 && p.0[1] < 80 && p.0[2] < 80)
            .count()
    };
    let dark_declutter = dark_pixels(&img_declutter);
    let dark_overlap = dark_pixels(&img_overlap);
    assert!(
        dark_declutter > 200,
        "EmbeddedOnly Chinese glyphs should render dark pixels, got {dark_declutter}"
    );
    assert!(
        dark_overlap > dark_declutter,
        "allowOverlap=true ({dark_overlap} dark px) should render more text pixels than allowOverlap=false ({dark_declutter} dark px)"
    );
}

/// TC-MP-07, TC-MP-08, TC-MP-09, TC-MP-10:
/// Categorized/graduated rule generation, custom PNG/SVG rotated icons, all 6 layout elements, and JSON template roundtrip.
#[test]
fn tc_mp_07_08_09_10_rules_icons_layout_and_template_roundtrip() {
    let tmp = TempDirGuard::new("qa_mp_p2");
    let (png_icon, svg_icon) = create_icon_fixtures(tmp.path());
    let layers = build_multi_layer_fixtures(&png_icon, &svg_icon);

    // TC-MP-07: inspect_layer_fields & classify_layer_rules
    let fields = inspect_layer_fields(&layers[2].source, None).expect("inspect fields");
    assert!(fields.iter().any(|f| f.name == "category" && !f.is_numeric));
    let cat_rules = classify_layer_rules(
        &layers[2].source,
        "category",
        StyleKind::Categorized,
        GraduatedMethod::EqualInterval,
        5,
        &PrintSymbolSpec::default(),
        None,
    )
    .expect("categorized rules");
    assert_eq!(cat_rules.len(), 3);

    let poly_fields = inspect_layer_fields(&layers[0].source, None).expect("inspect poly fields");
    assert!(poly_fields.iter().any(|f| f.name == "area_sqm" && f.is_numeric));
    let grad_eq = classify_layer_rules(
        &layers[0].source,
        "area_sqm",
        StyleKind::Graduated,
        GraduatedMethod::EqualInterval,
        3,
        &layers[0].style.default_symbol,
        None,
    )
    .expect("graduated equal interval rules");
    assert_eq!(grad_eq.len(), 3);
    assert!(grad_eq.last().unwrap().inclusive_max);

    let grad_q = classify_layer_rules(
        &layers[0].source,
        "area_sqm",
        StyleKind::Graduated,
        GraduatedMethod::Quantile,
        3,
        &layers[0].style.default_symbol,
        None,
    )
    .expect("graduated quantile rules");
    assert_eq!(grad_q.len(), 3);

    // TC-MP-08 & TC-MP-09: All 6 layout elements + PNG/SVG rotated icons
    let out_png = tmp.path().join("layout_icons.png");
    let spec = PrintJobSpec {
        version: 1,
        title: "制图整饰与自定义图标验收".to_string(),
        subtitle: "6 项整饰全开 + PNG/SVG 45° 旋转图标".to_string(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.38),
            min_y: Some(39.89),
            max_x: Some(116.50),
            max_y: Some(39.96),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 160.0,
            height_mm: 120.0,
            dpi: 254,
            margin_mm: 10.0,
        },
        output: PrintOutputSpec {
            path: out_png.to_string_lossy().into_owned(),
            format: OutputFormat::Png,
            jpeg_quality: 90,
            geotiff_compression: GeoTiffCompression::Lzw,
            transparent_background: false,
            background_color: "#ffffff".to_string(),
        },
        basemap: PrintBasemapSpec::default(),
        layers,
        layout: PrintLayoutSpec {
            show_title: true,
            show_legend: true,
            legend_position: map_export::spec::CornerPosition::BottomRight,
            show_scale_bar: true,
            scale_bar_position: map_export::spec::ScaleBarPosition::BottomLeft,
            show_north_arrow: true,
            north_arrow_position: map_export::spec::NorthArrowPosition::TopRight,
            show_border: true,
            show_graticule: true,
            ..PrintLayoutSpec::default()
        },
    };

    // TC-MP-10: JSON template roundtrip preserves all spec fields and estimate result
    let serialized = serde_json::to_string_pretty(&spec).expect("serialize PrintJobSpec");
    let deserialized: PrintJobSpec =
        serde_json::from_str(&serialized).expect("deserialize PrintJobSpec");
    let opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
    let est1 = estimate_print_job(&spec, &opts);
    let est2 = estimate_print_job(&deserialized, &opts);
    assert!(est1.valid && est2.valid);
    assert_eq!(est1.width_px, est2.width_px);
    assert_eq!(est1.height_px, est2.height_px);
    assert_eq!(est1.fitted_bbox_4326, est2.fitted_bbox_4326);
    assert_eq!(deserialized.layers.len(), 3);
    assert_eq!(deserialized.layout.show_graticule, true);

    let res = execute_print_job(
        "qa-layout-icons",
        &deserialized,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("layout+icons export succeeds");
    assert_eq!(res.status, PrintJobStatus::Completed);
    assert!(
        res.warnings.is_empty(),
        "unexpected icon/layout warnings: {:?}",
        res.warnings
    );

    let img = image::open(&out_png).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (1600, 1200));

    // Check title band (top ~14mm = 140px), bottom-right legend card, and border pixels are non-white
    let title_non_white = (100..1500)
        .flat_map(|x| (100..240).map(move |y| (x, y)))
        .filter(|&(x, y)| img.get_pixel(x, y).0 != [255, 255, 255])
        .count();
    assert!(title_non_white > 100, "title area should contain rendered title/subtitle");

    let legend_non_white = (1100..1500)
        .flat_map(|x| (800..1100).map(move |y| (x, y)))
        .filter(|&(x, y)| img.get_pixel(x, y).0 != [255, 255, 255])
        .count();
    assert!(legend_non_white > 200, "bottom-right legend area should be rendered");
}

/// TC-MP-11, TC-MP-12, TC-MP-13:
/// Faulty tile tolerance (404 + timeout), validation errors & warnings, and <1s cancellation cleanup.
#[test]
fn tc_mp_11_12_13_faulty_tiles_validation_and_cancellation() {
    let tmp = TempDirGuard::new("qa_mp_edge");
    let opts_web = ExportRuntimeOptions::new(RuntimePlatform::Web);
    let opts_rust = ExportRuntimeOptions::new(RuntimePlatform::RustNative);

    // --- TC-MP-11: Faulty XYZ server (20% 404, 10% timeout > timeoutSec=3) ---
    let faulty_srv = MockTileServer::start(MockTileMode::Faulty {
        not_found_every: 5,
        timeout_every: 10,
        timeout_delay_ms: 3500,
    });
    let faulty_out = tmp.path().join("faulty_tiles.png");
    let faulty_cache = tmp.path().join("faulty_cache");
    let faulty_spec = PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.30),
            min_y: Some(39.85),
            max_x: Some(116.50),
            max_y: Some(40.00),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 80.0,
            height_mm: 80.0,
            dpi: 150,
            margin_mm: 4.0,
        },
        output: PrintOutputSpec {
            path: faulty_out.to_string_lossy().into_owned(),
            format: OutputFormat::Png,
            ..Default::default()
        },
        basemap: PrintBasemapSpec {
            enabled: Some(true),
            url_template: faulty_srv.url_template(),
            zoom_mode: ZoomMode::Fixed,
            fixed_zoom: Some(13), // ~20-30 tiles
            timeout_sec: 3,
            retries: 1,
            max_concurrency: 6,
            cache_dir: Some(faulty_cache.to_string_lossy().into_owned()),
            ..Default::default()
        },
        layers: vec![],
        layout: PrintLayoutSpec::default(),
    };
    let res_faulty = execute_print_job(
        "qa-faulty",
        &faulty_spec,
        &opts_web,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("export completes even with 404 + timeout tiles");
    assert_eq!(res_faulty.status, PrintJobStatus::Completed);
    assert!(res_faulty.tiles_total >= 12);
    assert!(res_faulty.failed_tiles > 0, "failed_tiles must record 404/timeout failures");
    assert!(faulty_out.is_file());

    // --- TC-MP-12: Validation blocking errors & soft warnings ---
    let valid_out = tmp.path().join("val.png").to_string_lossy().into_owned();
    let base_valid = || PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.38),
            min_y: Some(39.89),
            max_x: Some(116.42),
            max_y: Some(39.92),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 100.0,
            height_mm: 100.0,
            dpi: 254,
            margin_mm: 5.0,
        },
        output: PrintOutputSpec {
            path: valid_out.clone(),
            format: OutputFormat::Png,
            ..Default::default()
        },
        basemap: PrintBasemapSpec::default(),
        layers: vec![PrintLayerSpec {
            id: "l1".to_string(),
            name: "测试点".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({"type":"FeatureCollection","features":[]}),
                source_crs: Some("EPSG:4326".to_string()),
            },
            style: PrintStyleSpec::default(),
            label: PrintLabelSpec::default(),
        }],
        layout: PrintLayoutSpec::default(),
    };

    // 1. Empty content
    let mut s = base_valid();
    s.layers[0].visible = false;
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_EMPTY_CONTENT"));

    // 2. Invalid DPI (50 and 2000)
    for bad_dpi in [50, 2000] {
        let mut s = base_valid();
        s.page.dpi = bad_dpi;
        assert!(estimate_print_job(&s, &opts_web)
            .issues
            .iter()
            .any(|i| i.code == "ERR_INVALID_DPI"));
    }

    // 3. Pixel out of bounds (35,000 px)
    let mut s = base_valid();
    s.page.width_mm = 3500.0;
    s.page.dpi = 254;
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_PIXEL_OUT_OF_BOUNDS"));

    // 4. Invalid extent & out-of-range lat
    let mut s = base_valid();
    s.extent.min_x = Some(120.0);
    s.extent.max_x = Some(110.0);
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_INVALID_EXTENT"));

    let mut s = base_valid();
    s.extent.min_y = Some(-95.0);
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_EXTENT_OUT_OF_RANGE"));

    // 5. Invalid page margin (2 * margin >= min(w, h))
    let mut s = base_valid();
    s.page.margin_mm = 50.0;
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_INVALID_PAGE_SIZE"));

    // 6. Invalid basemap URL & fixed zoom
    let mut s = base_valid();
    s.basemap.enabled = Some(true);
    s.basemap.url_template = "ftp://bad/{z}/{x}".to_string();
    s.basemap.zoom_mode = ZoomMode::Fixed;
    s.basemap.fixed_zoom = None;
    let est_bm = estimate_print_job(&s, &opts_web);
    assert!(est_bm.issues.iter().any(|i| i.code == "ERR_INVALID_BASEMAP_URL"));
    assert!(est_bm.issues.iter().any(|i| i.code == "ERR_INVALID_FIXED_ZOOM"));

    // 7. Invalid color
    let mut s = base_valid();
    s.output.background_color = "red".to_string();
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_INVALID_COLOR"));

    // 8. Missing source file & invalid output path
    let mut s = base_valid();
    s.output.path = tmp.path().to_string_lossy().into_owned(); // directory!
    s.layers[0].source = PrintLayerSource::LocalFile {
        path: tmp.path().join("no_such_file.shp").to_string_lossy().into_owned(),
        layer_name: None,
        source_crs: None,
        encoding: None,
        open_options: vec![],
    };
    let est_paths = estimate_print_job(&s, &opts_web);
    assert!(est_paths.issues.iter().any(|i| i.code == "ERR_OUTPUT_PATH_INVALID"));
    assert!(est_paths.issues.iter().any(|i| i.code == "ERR_SOURCE_FILE_MISSING"));

    // 9. Inline threshold differentiation (Web 2000 vs Rust 20000)
    let many_feats: Vec<_> = (0..2001)
        .map(|i| json!({"type":"Feature","properties":{"id":i},"geometry":{"type":"Point","coordinates":[116.4,39.9]}}))
        .collect();
    let mut s = base_valid();
    s.layers[0].source = PrintLayerSource::InlineGeojson {
        feature_collection: json!({"type":"FeatureCollection","features": many_feats}),
        source_crs: Some("EPSG:4326".to_string()),
    };
    assert!(estimate_print_job(&s, &opts_web)
        .issues
        .iter()
        .any(|i| i.code == "ERR_INLINE_THRESHOLD"));
    assert!(!estimate_print_job(&s, &opts_rust)
        .issues
        .iter()
        .any(|i| i.code == "ERR_INLINE_THRESHOLD"));

    // 10. Tiles hard limit (> 10,000) & WARN_TOO_MANY_TILES (2,501..10,000) & WARN_LATITUDE_CLAMPED
    let mut s = base_valid();
    s.extent = PrintExtentSpec {
        mode: ExtentMode::Bbox,
        crs: ExtentCrs::Epsg4326,
        min_x: Some(-170.0),
        min_y: Some(-89.0),
        max_x: Some(170.0),
        max_y: Some(89.0),
        ..Default::default()
    };
    s.basemap = PrintBasemapSpec {
        enabled: Some(true),
        url_template: "https://example.com/{z}/{x}/{y}.png".to_string(),
        zoom_mode: ZoomMode::Fixed,
        fixed_zoom: Some(8), // 65,536 tiles -> ERR_TILES_HARD_LIMIT
        ..Default::default()
    };
    let est_hard = estimate_print_job(&s, &opts_web);
    assert!(!est_hard.valid);
    assert!(est_hard.issues.iter().any(|i| i.code == "ERR_TILES_HARD_LIMIT"));
    assert!(est_hard.issues.iter().any(|i| i.code == "WARN_LATITUDE_CLAMPED"));
    assert!(est_hard.fitted_bbox_4326[1] >= -85.05113);
    assert!(est_hard.fitted_bbox_4326[3] <= 85.05113);

    s.basemap.fixed_zoom = Some(6); // ~4096 tiles -> WARN_TOO_MANY_TILES, valid=true
    let est_warn_tiles = estimate_print_job(&s, &opts_web);
    assert!(est_warn_tiles.valid);
    assert!(est_warn_tiles.tiles_total > 2500 && est_warn_tiles.tiles_total <= 10000);
    assert!(est_warn_tiles.issues.iter().any(|i| i.code == "WARN_TOO_MANY_TILES"));

    // --- TC-MP-13: Mid-flight AtomicBool cancellation < 1s + temp cleanup ---
    let slow_srv = MockTileServer::start(MockTileMode::SlowForCancel { delay_ms: 800 });
    let cancel_out = tmp.path().join("cancel_midflight.png");
    let cancel_cache = tmp.path().join("cancel_cache");
    let temp_geojson = tmp.path().join("single_job_temp.geojson");
    std::fs::write(&temp_geojson, r#"{"type":"FeatureCollection","features":[]}"#).unwrap();

    let mut cancel_spec = base_valid();
    cancel_spec.output.path = cancel_out.to_string_lossy().into_owned();
    cancel_spec.page = PrintPageSpec {
        width_mm: 800.0,
        height_mm: 800.0,
        dpi: 254,
        margin_mm: 10.0,
    };
    cancel_spec.basemap = PrintBasemapSpec {
        enabled: Some(true),
        url_template: slow_srv.url_template(),
        zoom_mode: ZoomMode::Fixed,
        fixed_zoom: Some(15), // > 200 tiles
        max_concurrency: 4,
        timeout_sec: 10,
        retries: 0,
        cache_dir: Some(cancel_cache.to_string_lossy().into_owned()),
        ..Default::default()
    };
    cancel_spec.layers[0].source = PrintLayerSource::GeojsonFile {
        path: temp_geojson.to_string_lossy().into_owned(),
        source_crs: Some("EPSG:4326".to_string()),
    };

    let mut cancel_opts = ExportRuntimeOptions::new(RuntimePlatform::Web);
    cancel_opts.cleanup_temp_geojson_files.push(temp_geojson.clone());

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_trigger = cancel_flag.clone();
    let cancel_time = Arc::new(std::sync::Mutex::new(None::<Instant>));
    let cancel_time_bg = cancel_time.clone();

    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        *cancel_time_bg.lock().unwrap() = Some(Instant::now());
        cancel_trigger.store(true, Ordering::Relaxed);
    });

    let err = execute_print_job("qa-cancel-mid", &cancel_spec, &cancel_opts, cancel_flag, |_| {})
        .expect_err("mid-flight cancellation must return Err(Cancelled)");
    assert!(matches!(err, MapExportError::Cancelled));
    let elapsed_after_cancel = cancel_time
        .lock()
        .unwrap()
        .map(|t| t.elapsed())
        .unwrap_or_default();
    assert!(
        elapsed_after_cancel < Duration::from_secs(1),
        "cancellation took too long: {:?}",
        elapsed_after_cancel
    );
    assert!(!cancel_out.exists(), "output file must not exist after cancel");
    assert!(
        !tmp.path().join("cancel_midflight.png.tmp.qa-cancel-mid").exists(),
        ".tmp.<jobId> file must be removed"
    );
    assert!(
        !temp_geojson.exists(),
        "single-job temp geojson file must be cleaned up"
    );
}
