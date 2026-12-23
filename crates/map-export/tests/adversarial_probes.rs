use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gis_core::china_crs::{wgs84_to_bd09, wgs84_to_gcj02};
use gis_core::gdal_ffi::{gdal_inspect_raster, GdalInspectRasterRequest};
use map_export::crs::{compute_canvas_geometry, lon_lat_to_mercator, CrsTransformer};
use map_export::font::FontManager;
use map_export::layout::render_layout_band;
use map_export::render::icon::IconCache;
use map_export::render::label::{plan_labels, render_labels_band};
use map_export::render::{
    build_map_clip_mask, init_band_background, render_vectors_band, unpremultiply_rgba,
};
use map_export::spec::{GeoTiffCompression, LineCapStyle, LineJoinStyle, PointShape};
use map_export::vector::load_layer;
use map_export::writer::geotiff::GeoTiffBandWriter;
use map_export::writer::BandWriter;
use map_export::{
    execute_print_job, ExportRuntimeOptions, ExtentCrs, ExtentMode, MapExportError, OutputFormat,
    PrintBasemapSpec, PrintExtentSpec, PrintFontPolicy, PrintJobSpec, PrintJobStatus,
    PrintLabelSpec, PrintLayerSource, PrintLayerSpec, PrintLayoutSpec, PrintOutputSpec,
    PrintPageSpec, PrintStyleSpec, PrintSymbolSpec, RuntimePlatform, StyleKind, ZoomMode,
};
use serde_json::json;
use tiny_skia::Pixmap;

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

fn no_layout() -> PrintLayoutSpec {
    PrintLayoutSpec {
        show_title: false,
        show_legend: false,
        show_scale_bar: false,
        show_north_arrow: false,
        show_border: false,
        show_graticule: false,
        ..Default::default()
    }
}

struct MockTileServer {
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl MockTileServer {
    fn start(delay_ms: u64, color: [u8; 4]) -> Self {
        let mut tile_img = image::RgbaImage::new(256, 256);
        for p in tile_img.pixels_mut() {
            *p = image::Rgba(color);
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
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        let payload = tile_payload.clone();
                        std::thread::spawn(move || {
                            if delay_ms > 0 {
                                std::thread::sleep(Duration::from_millis(delay_ms));
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                payload.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(&payload);
                        });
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

/// Independent WGS84 -> UTM Zone 50N (EPSG:32650, central meridian 117°E) forward formula (Redfearn/Karney).
/// Used as an independent reference oracle against GDAL OSR/OCT in Probe 2.
fn wgs84_to_utm_50n_reference(lon_deg: f64, lat_deg: f64) -> (f64, f64) {
    let a = 6_378_137.0_f64;
    let f = 1.0 / 298.257_223_563_f64;
    let e2 = f * (2.0 - f);
    let ep2 = e2 / (1.0 - e2);
    let k0 = 0.9996_f64;

    let lat = lat_deg.to_radians();
    let lon = lon_deg.to_radians();
    let lon0 = 117.0_f64.to_radians();

    let sin_lat = lat.sin();
    let cos_lat = lat.cos();
    let tan_lat = lat.tan();

    let n = a / (1.0 - e2 * sin_lat * sin_lat).sqrt();
    let t = tan_lat * tan_lat;
    let c = ep2 * cos_lat * cos_lat;
    let a_term = cos_lat * (lon - lon0);

    let m = a
        * ((1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2 * e2 * e2 / 256.0) * lat
            - (3.0 * e2 / 8.0 + 3.0 * e2 * e2 / 32.0 + 45.0 * e2 * e2 * e2 / 1024.0)
                * (2.0 * lat).sin()
            + (15.0 * e2 * e2 / 256.0 + 45.0 * e2 * e2 * e2 / 1024.0) * (4.0 * lat).sin()
            - (35.0 * e2 * e2 * e2 / 3072.0) * (6.0 * lat).sin());

    let easting = k0
        * n
        * (a_term
            + (1.0 - t + c) * a_term.powi(3) / 6.0
            + (5.0 - 18.0 * t + t * t + 72.0 * c - 58.0 * ep2) * a_term.powi(5) / 120.0)
        + 500_000.0;

    let northing = k0
        * (m
            + n * tan_lat
                * (a_term * a_term / 2.0
                    + (5.0 - t + 9.0 * c + 4.0 * c * c) * a_term.powi(4) / 24.0
                    + (61.0 - 58.0 * t + t * t + 600.0 * c - 330.0 * ep2) * a_term.powi(6)
                        / 720.0));

    (easting, northing)
}

/// Probe 1:
/// Cross-band 512px seam continuity differential probe.
/// Places:
/// - a large circle point centered exactly on y = 512
/// - a rotated SVG icon centered exactly on y = 512
/// - a thick dashed line diagonally crossing y = 512
/// - a concave polygon with a hole crossing y = 512
/// - a Chinese label with halo crossing y = 512
/// Verifies both pixel continuity across y=511..512 and pixel-by-pixel equivalence against
/// an un-banded single-pass 600x1024 reference render.
#[test]
fn probe_1_cross_band_512px_seam_continuity() {
    let tmp = TempDirGuard::new("adv_seam_512");
    let svg_icon = tmp.path().join("seam_star.svg");
    std::fs::write(
        &svg_icon,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">
  <circle cx="32" cy="32" r="28" fill="#059669" stroke="#064e3b" stroke-width="4"/>
  <rect x="24" y="8" width="16" height="48" fill="#fef08a"/>
</svg>"##,
    )
    .expect("write svg fixture");

    // 60.0 x 102.4 mm @ 254 DPI -> exact 600 x 1024 px (2 bands: 0..512 and 512..1024)
    // With EPSG:3857 extent [0, 0, 600, 1024] and margin 0, world unit == 1 px, y_px = 1024 - my.
    let layers = vec![
        // 1. Concave C-shaped polygon with inner hole straddling y = 512
        PrintLayerSpec {
            id: "hole-poly".to_string(),
            name: "带孔凹多边形".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {},
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [
                                [
                                    [460.0, 440.0], [580.0, 440.0], [580.0, 470.0],
                                    [555.0, 470.0], [555.0, 554.0], [580.0, 554.0],
                                    [580.0, 584.0], [460.0, 584.0], [460.0, 440.0]
                                ],
                                [
                                    [490.0, 490.0], [530.0, 490.0],
                                    [530.0, 534.0], [490.0, 534.0], [490.0, 490.0]
                                ]
                            ]
                        }
                    }]
                }),
                source_crs: Some("EPSG:3857".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Polygon {
                    fill_color: "#2563eb".to_string(),
                    fill_opacity: 0.75,
                    stroke_color: "#1e3a8a".to_string(),
                    stroke_width_mm: 0.4,
                    dash_array_mm: vec![],
                },
                rules: vec![],
            },
            label: PrintLabelSpec::default(),
        },
        // 2. Thick diagonal dashed line crossing y = 512
        PrintLayerSpec {
            id: "dashed-line".to_string(),
            name: "斜穿虚线".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {},
                        "geometry": {
                            "type": "LineString",
                            "coordinates": [[300.0, 592.0], [430.0, 432.0]]
                        }
                    }]
                }),
                source_crs: Some("EPSG:3857".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Line {
                    color: "#dc2626".to_string(),
                    width_mm: 1.8, // 18 px
                    dash_array_mm: vec![3.0, 1.5],
                    line_cap: LineCapStyle::Butt,
                    line_join: LineJoinStyle::Miter,
                },
                rules: vec![],
            },
            label: PrintLabelSpec::default(),
        },
        // 3. Large circle point centered at y = 512
        PrintLayerSpec {
            id: "big-circle".to_string(),
            name: "跨界大圆点".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {},
                        "geometry": { "type": "Point", "coordinates": [100.0, 512.0] }
                    }]
                }),
                source_crs: Some("EPSG:3857".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Point {
                    shape: PointShape::Circle,
                    icon_path: None,
                    size_mm: 10.0, // 100 px diameter
                    rotation_deg: 0.0,
                    color: "#ea580c".to_string(),
                    stroke_color: "#7c2d12".to_string(),
                    stroke_width_mm: 0.8,
                },
                rules: vec![],
            },
            label: PrintLabelSpec::default(),
        },
        // 4. SVG icon centered at y = 512 (rotated 30 deg)
        PrintLayerSpec {
            id: "svg-seam".to_string(),
            name: "跨界SVG图标".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {},
                        "geometry": { "type": "Point", "coordinates": [220.0, 512.0] }
                    }]
                }),
                source_crs: Some("EPSG:3857".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Point {
                    shape: PointShape::Circle,
                    icon_path: Some(svg_icon.to_string_lossy().into_owned()),
                    size_mm: 10.0,
                    rotation_deg: 30.0,
                    color: "#059669".to_string(),
                    stroke_color: "#ffffff".to_string(),
                    stroke_width_mm: 0.4,
                },
                rules: vec![],
            },
            label: PrintLabelSpec::default(),
        },
        // 5. Chinese label with Halo straddling y = 512
        PrintLayerSpec {
            id: "seam-label".to_string(),
            name: "跨界中文标注".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": { "name": "跨条带接缝中文标注" },
                        "geometry": { "type": "Point", "coordinates": [260.0, 512.0] }
                    }]
                }),
                source_crs: Some("EPSG:3857".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Point {
                    shape: PointShape::Circle,
                    icon_path: None,
                    size_mm: 0.6,
                    rotation_deg: 0.0,
                    color: "#94a3b8".to_string(),
                    stroke_color: "#94a3b8".to_string(),
                    stroke_width_mm: 0.0,
                },
                rules: vec![],
            },
            label: PrintLabelSpec {
                enabled: true,
                field: "name".to_string(),
                font_family: None,
                font_size_pt: 14.0, // ~49 px tall @ 254 DPI
                color: "#0f172a".to_string(),
                halo_color: "#fde047".to_string(),
                halo_width_mm: 0.8,
                offset_x_mm: 0.0,
                offset_y_mm: 3.2, // Shifts label bbox to straddle y = 512
                allow_overlap: true,
            },
        },
    ];

    let out_png = tmp.path().join("seam_512.png");
    let spec = PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg3857,
            min_x: Some(0.0),
            min_y: Some(0.0),
            max_x: Some(600.0),
            max_y: Some(1024.0),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 60.0,
            height_mm: 102.4,
            dpi: 254,
            margin_mm: 0.0,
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
        layout: no_layout(),
    };

    let mut opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
    opts.font_policy = PrintFontPolicy::EmbeddedOnly;

    let cancel = Arc::new(AtomicBool::new(false));
    let ev = execute_print_job("probe-seam", &spec, &opts, cancel.clone(), |_| {})
        .expect("banded 512px export succeeds");
    assert_eq!(ev.bands_total, 2, "must exercise 2 bands at 512px boundary");

    let banded_img = image::open(&out_png).expect("open banded png").to_rgb8();
    assert_eq!(banded_img.dimensions(), (600, 1024));

    // Render single-band un-split reference (0..1024 in one Pixmap)
    let geom = compute_canvas_geometry(&spec).unwrap();
    assert_eq!((geom.width_px, geom.height_px), (600, 1024));
    let loaded: Vec<_> = spec
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| load_layer(i, &l.source, None, &BTreeMap::new(), &cancel).unwrap())
        .collect();
    let mut fm = FontManager::new(PrintFontPolicy::EmbeddedOnly);
    let placed = plan_labels(&spec, &geom, &loaded, &mut fm);
    assert_eq!(placed.len(), 1);
    assert!(
        placed[0].bound_top_y < 510.0 && placed[0].bound_bottom_y > 514.0,
        "label bbox must straddle y=512 seam, got top={} bottom={}",
        placed[0].bound_top_y,
        placed[0].bound_bottom_y
    );

    let mut ref_pm = Pixmap::new(600, 1024).unwrap();
    init_band_background(&mut ref_pm, &spec);
    let mask = build_map_clip_mask(&geom, 0, 1024);
    let mut icon_cache = IconCache::new(true);
    render_vectors_band(&mut ref_pm, mask.as_ref(), &geom, &spec, &loaded, &mut icon_cache, 0, 1024);
    render_labels_band(&mut ref_pm, mask.as_ref(), &placed, &mut fm, 0, 1024);
    render_layout_band(&mut ref_pm, &geom, &spec, &mut fm, 0, 1024);
    let mut ref_raw = ref_pm.take();
    unpremultiply_rgba(&mut ref_raw);

    // 1. Differential pixel comparison against single-band reference
    let mut max_diff: u8 = 0;
    let mut diff_count = 0usize;
    let mut seam_diff_count = 0usize;
    for y in 0..1024u32 {
        for x in 0..600u32 {
            let p_band = banded_img.get_pixel(x, y).0;
            let idx = ((y as usize) * 600 + (x as usize)) * 4;
            let dr = p_band[0].abs_diff(ref_raw[idx]);
            let dg = p_band[1].abs_diff(ref_raw[idx + 1]);
            let db = p_band[2].abs_diff(ref_raw[idx + 2]);
            let d = dr.max(dg).max(db);
            if d > max_diff {
                max_diff = d;
            }
            if d > 1 {
                diff_count += 1;
                if (510..=514).contains(&y) {
                    seam_diff_count += 1;
                }
            }
        }
    }
    assert_eq!(
        diff_count, 0,
        "512px banded render differed from single-band reference: diff_count={diff_count}, seam_diff_count={seam_diff_count}, max_diff={max_diff}"
    );

    // 2. Structural continuity assertions across y = 511 and y = 512
    // Circle at x=100, radius 50: both y=511 and y=512 should be non-white across x=60..=140
    for y in [511u32, 512u32] {
        let filled_x = (55..=145)
            .filter(|&x| banded_img.get_pixel(x, y).0 != [255, 255, 255])
            .count();
        assert!(filled_x >= 85, "circle discontinuity at y={y}: filled_x={filled_x}");
    }
    // SVG icon at x=220: both y=511 and y=512 must have green/yellow icon pixels
    for y in [511u32, 512u32] {
        let icon_px = (180..=260)
            .filter(|&x| {
                let p = banded_img.get_pixel(x, y).0;
                p[1] > p[0] || p[0] > 200 && p[1] > 200 && p[2] < 200
            })
            .count();
        assert!(icon_px >= 20, "SVG icon missing/clipped at y={y}: icon_px={icon_px}");
    }
    // Hole polygon at y=511..512: x=475 filled, x=510 (hole!) white, x=545 filled
    for y in [511u32, 512u32] {
        let left_arm = banded_img.get_pixel(475, y).0;
        let hole_center = banded_img.get_pixel(510, y).0;
        let right_arm = banded_img.get_pixel(542, y).0;
        assert!(left_arm[2] > left_arm[0] + 40, "hole poly left arm missing at y={y}: {left_arm:?}");
        assert_eq!(hole_center, [255, 255, 255], "hole interior must be white at y={y}: {hole_center:?}");
        assert!(right_arm[2] > right_arm[0] + 40, "hole poly right arm missing at y={y}: {right_arm:?}");
    }
    // Chinese label dark pixels on both sides of y=512
    let dark_above = (100..420)
        .flat_map(|x| (492..=511).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = banded_img.get_pixel(x, y).0;
            p[0] < 60 && p[1] < 60 && p[2] < 60
        })
        .count();
    let dark_below = (100..420)
        .flat_map(|x| (512..=535).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = banded_img.get_pixel(x, y).0;
            p[0] < 60 && p[1] < 60 && p[2] < 60
        })
        .count();
    assert!(
        dark_above > 30 && dark_below > 30,
        "Chinese label clipped across y=512: dark_above={dark_above}, dark_below={dark_below}"
    );
}

/// Probe 2:
/// Multi-CRS differential accuracy probe (EPSG:4326 reference vs EPSG:3857, GCJ02, BD09, EPSG:4490, and EPSG:32650 UTM 50N).
/// Verifies pixel centroids match within <= 2 px (no axis-order swap or double transform).
#[test]
fn probe_2_multi_crs_differential_accuracy() {
    let tmp = TempDirGuard::new("adv_crs_diff");
    let gdal_bin = find_bundled_gdal_bin();

    // Beijing landmark (Tiananmen)
    let wgs_lon = 116.397_428_f64;
    let wgs_lat = 39.909_230_f64;
    let (merc_x, merc_y) = lon_lat_to_mercator(wgs_lon, wgs_lat);
    let (gcj_lon, gcj_lat) = wgs84_to_gcj02(wgs_lon, wgs_lat);
    let (bd_lon, bd_lat) = wgs84_to_bd09(wgs_lon, wgs_lat);
    let (utm_e, utm_n) = wgs84_to_utm_50n_reference(wgs_lon, wgs_lat);

    let mut cases: Vec<(&str, f64, f64, &str)> = vec![
        ("EPSG:4326", wgs_lon, wgs_lat, "EPSG:4326"),
        ("EPSG:3857", merc_x, merc_y, "EPSG:3857"),
        ("GCJ02", gcj_lon, gcj_lat, "GCJ02"),
        ("BD09", bd_lon, bd_lat, "BD09"),
        ("EPSG:4490", wgs_lon, wgs_lat, "EPSG:4490"),
    ];
    if gdal_bin.is_some() {
        cases.push(("EPSG:32650", utm_e, utm_n, "EPSG:32650"));
    }

    let make_spec = |out_path: &Path, x: f64, y: f64, crs: &str| PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.385),
            min_y: Some(39.898),
            max_x: Some(116.410),
            max_y: Some(39.920),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 50.0,
            height_mm: 50.0,
            dpi: 254, // 500 x 500 px (~5.5 m/px)
            margin_mm: 0.0,
        },
        output: PrintOutputSpec {
            path: out_path.to_string_lossy().into_owned(),
            format: OutputFormat::Png,
            jpeg_quality: 90,
            geotiff_compression: GeoTiffCompression::Lzw,
            transparent_background: false,
            background_color: "#ffffff".to_string(),
        },
        basemap: PrintBasemapSpec::default(),
        layers: vec![PrintLayerSpec {
            id: "landmark".to_string(),
            name: "北京地标".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": { "name": "landmark" },
                        "geometry": { "type": "Point", "coordinates": [x, y] }
                    }]
                }),
                source_crs: Some(crs.to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Point {
                    shape: PointShape::Circle,
                    icon_path: None,
                    size_mm: 3.0, // 30 px diameter
                    rotation_deg: 0.0,
                    color: "#ff0000".to_string(),
                    stroke_color: "#ff0000".to_string(),
                    stroke_width_mm: 0.0,
                },
                rules: vec![],
            },
            label: PrintLabelSpec::default(),
        }],
        layout: no_layout(),
    };

    let measure_centroid = |png_path: &Path| -> (f64, f64, usize) {
        let img = image::open(png_path).expect("open CRS png").to_rgb8();
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        let mut cnt = 0usize;
        for (x, y, p) in img.enumerate_pixels() {
            if p.0[0] > 200 && p.0[1] < 100 && p.0[2] < 100 {
                sx += x as f64;
                sy += y as f64;
                cnt += 1;
            }
        }
        assert!(cnt > 50, "expected rendered landmark pixels, got {cnt}");
        (sx / (cnt as f64), sy / (cnt as f64), cnt)
    };

    let mut opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
    opts.gdal_bin = gdal_bin.clone();

    let ref_path = tmp.path().join("crs_ref.png");
    let ref_spec = make_spec(&ref_path, wgs_lon, wgs_lat, "EPSG:4326");
    let geom = compute_canvas_geometry(&ref_spec).unwrap();
    let expected_px_x =
        geom.map_rect.x as f64 + (merc_x - geom.fitted_extent_3857[0]) / geom.meters_per_px;
    let expected_px_y =
        geom.map_rect.y as f64 + (geom.fitted_extent_3857[3] - merc_y) / geom.meters_per_px;

    let mut ref_centroid: Option<(f64, f64)> = None;
    for (label, x, y, crs) in cases {
        let safe_id = label.replace(':', "_");
        let out_path = tmp.path().join(format!("crs_{safe_id}.png"));
        let spec = make_spec(&out_path, x, y, crs);
        execute_print_job(
            &format!("probe-crs-{safe_id}"),
            &spec,
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap_or_else(|e| panic!("CRS {label} export failed: {e}"));

        let (cx, cy, _) = measure_centroid(&out_path);
        let err_oracle = (cx - expected_px_x).hypot(cy - expected_px_y);
        assert!(
            err_oracle <= 2.0,
            "CRS {label} pixel centroid ({cx:.2}, {cy:.2}) deviates from analytical WGS84 oracle ({expected_px_x:.2}, {expected_px_y:.2}) by {err_oracle:.2} px (> 2.0 px)"
        );

        if let Some((rx, ry)) = ref_centroid {
            let err_ref = (cx - rx).hypot(cy - ry);
            assert!(
                err_ref <= 2.0,
                "CRS {label} centroid ({cx:.2}, {cy:.2}) deviates from EPSG:4326 centroid ({rx:.2}, {ry:.2}) by {err_ref:.2} px (> 2.0 px)"
            );
        } else {
            ref_centroid = Some((cx, cy));
        }
    }

    // Negative control: feeding raw BD09 coords tagged as EPSG:4326 MUST produce > 50 px offset,
    // proving CRS transformation was genuinely applied above.
    let unconv_path = tmp.path().join("crs_unconverted_bd09.png");
    let unconv_spec = make_spec(&unconv_path, bd_lon, bd_lat, "EPSG:4326");
    execute_print_job(
        "probe-crs-neg",
        &unconv_spec,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .unwrap();
    let (ux, uy, _) = measure_centroid(&unconv_path);
    let (rx, ry) = ref_centroid.unwrap();
    assert!(
        (ux - rx).hypot(uy - ry) > 50.0,
        "BD09 raw vs WGS84 shift unexpectedly small: ({ux:.2}, {uy:.2}) vs ({rx:.2}, {ry:.2})"
    );

    // CenterScale mode check: landmark at (wgs_lon, wgs_lat) must render at exact canvas center (250, 250)
    let cs_path = tmp.path().join("crs_centerscale.png");
    let mut cs_spec = make_spec(&cs_path, wgs_lon, wgs_lat, "EPSG:4326");
    cs_spec.extent = PrintExtentSpec {
        mode: ExtentMode::CenterScale,
        crs: ExtentCrs::Epsg4326,
        center_lon: Some(wgs_lon),
        center_lat: Some(wgs_lat),
        scale_denominator: Some(50_000.0),
        ..Default::default()
    };
    execute_print_job(
        "probe-crs-centerscale",
        &cs_spec,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("CenterScale export succeeds");
    let (cs_x, cs_y, _) = measure_centroid(&cs_path);
    assert!(
        (cs_x - 250.0).hypot(cs_y - 250.0) <= 2.0,
        "CenterScale landmark not centered at (250,250): ({cs_x:.2}, {cs_y:.2})"
    );
}

/// Probe 3:
/// Extreme & malformed geometry / input robustness (no panic):
/// - NaN/Infinity in CrsTransformer, huge 1e300 coords, empty rings, 1-point line, bowtie self-intersecting polygon,
///   nested GeometryCollection, huge UTF-8/Emoji/CJK-Ext-B mixed label
/// - Non-16-multiple canvas (513 x 517 px) across PNG, JPEG, GeoTIFF (auto + Rust fallback), PDF
/// - Transparent PNG alpha unpremultiplication invariant (straight RGB preserved, no dark premul fringe)
/// - Corrupt .png / .svg icon graceful fallback without aborting job
#[test]
fn probe_3_malformed_geometries_non16_formats_alpha_and_corrupt_icons() {
    let tmp = TempDirGuard::new("adv_robust");
    let mut opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
    opts.gdal_bin = find_bundled_gdal_bin();
    opts.font_policy = PrintFontPolicy::EmbeddedOnly;

    // 3a. Direct CrsTransformer NaN / Infinity safety (must not panic)
    for crs in [Some("EPSG:4326"), Some("GCJ02"), Some("BD09"), Some("EPSG:3857")] {
        let tr = CrsTransformer::from_source_crs(crs, opts.gdal_bin.as_deref());
        let mut xs = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 116.4];
        let mut ys = [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, 39.9];
        tr.transform_coords(&mut xs, &mut ys)
            .expect("CrsTransformer must not error/panic on NaN/Inf fast paths");
    }

    // 3b. Corrupt .png and .svg icons + malformed geometries + bowtie + nested GeometryCollection + extreme UTF-8 label
    let corrupt_png = tmp.path().join("broken.png");
    let corrupt_svg = tmp.path().join("broken.svg");
    std::fs::write(&corrupt_png, b"NOT_A_REAL_PNG_FILE_12345").unwrap();
    std::fs::write(&corrupt_svg, b"<svg><unclosed_broken_tag").unwrap();

    let giant_label = format!(
        "北京🚇朝阳区𰻝𰻝面\n\t😀🏳️‍🌈𪚥繁簡混合測試_{}",
        "超长汉字测试A1😀".repeat(25)
    );

    let malformed_fc = json!({
        "type": "FeatureCollection",
        "features": [
            { "type": "Feature", "properties": { "name": "null" }, "geometry": null },
            { "type": "Feature", "properties": { "name": "bad_pt" }, "geometry": { "type": "Point", "coordinates": [null, 39.9] } },
            { "type": "Feature", "properties": { "name": "short_pt" }, "geometry": { "type": "Point", "coordinates": [116.4] } },
            { "type": "Feature", "properties": { "name": "single_line" }, "geometry": { "type": "LineString", "coordinates": [[116.4, 39.9]] } },
            { "type": "Feature", "properties": { "name": "empty_poly" }, "geometry": { "type": "Polygon", "coordinates": [] } },
            { "type": "Feature", "properties": { "name": "two_pt_ring" }, "geometry": { "type": "Polygon", "coordinates": [[[116.4, 39.9], [116.41, 39.91]]] } },
            { "type": "Feature", "properties": { "name": "empty_gc" }, "geometry": { "type": "GeometryCollection", "geometries": [] } },
            {
                "type": "Feature",
                "properties": { "name": giant_label },
                "geometry": {
                    "type": "GeometryCollection",
                    "geometries": [
                        {
                            "type": "GeometryCollection",
                            "geometries": [
                                {
                                    "type": "Polygon",
                                    "coordinates": [[
                                        [116.39, 39.895], [116.41, 39.905],
                                        [116.41, 39.895], [116.39, 39.905],
                                        [116.39, 39.895]
                                    ]]
                                },
                                { "type": "Point", "coordinates": [116.40, 39.90] }
                            ]
                        }
                    ]
                }
            },
            { "type": "Feature", "properties": { "name": "huge_coords" }, "geometry": { "type": "Point", "coordinates": [1e300, -1e300] } }
        ]
    });

    // Non-16-multiple dimensions: 51.3 x 51.7 mm @ 254 DPI -> exact 513 x 517 px (spans 2 bands: 512 + 5)
    let make_non16_spec = |out_path: &Path, format: OutputFormat, icon: Option<&Path>| PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.38),
            min_y: Some(39.885),
            max_x: Some(116.42),
            max_y: Some(39.915),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 51.3,
            height_mm: 51.7,
            dpi: 254,
            margin_mm: 2.0,
        },
        output: PrintOutputSpec {
            path: out_path.to_string_lossy().into_owned(),
            format,
            jpeg_quality: 88,
            geotiff_compression: GeoTiffCompression::Deflate,
            transparent_background: false,
            background_color: "#ffffff".to_string(),
        },
        basemap: PrintBasemapSpec::default(),
        layers: vec![PrintLayerSpec {
            id: "malformed".to_string(),
            name: "畸形与复杂几何".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: malformed_fc.clone(),
                source_crs: Some("EPSG:4326".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Point {
                    shape: PointShape::Star,
                    icon_path: icon.map(|p| p.to_string_lossy().into_owned()),
                    size_mm: 5.0,
                    rotation_deg: 15.0,
                    color: "#2563eb".to_string(),
                    stroke_color: "#ffffff".to_string(),
                    stroke_width_mm: 0.4,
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
                allow_overlap: false,
            },
        }],
        layout: PrintLayoutSpec::default(),
    };

    // Export 513 x 517 PNG with corrupt PNG icon -> must degrade gracefully and record skipped geoms + icon warning
    let out_png = tmp.path().join("non16_corrupt_png.png");
    let spec_png = make_non16_spec(&out_png, OutputFormat::Png, Some(&corrupt_png));
    let ev_png = execute_print_job(
        "probe-non16-png",
        &spec_png,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("PNG with malformed geoms + corrupt png icon must succeed");
    assert_eq!(ev_png.status, PrintJobStatus::Completed);
    assert!(ev_png.skipped_geometries >= 7, "expected >= 7 skipped malformed geoms, got {}", ev_png.skipped_geometries);
    assert!(
        ev_png.warnings.iter().any(|w| w.contains("自定义图标")),
        "expected corrupt icon fallback warning, got {:?}",
        ev_png.warnings
    );
    let dec_png = image::open(&out_png).expect("decode 513x517 PNG");
    assert_eq!((dec_png.width(), dec_png.height()), (513, 517));

    // Export 513 x 517 JPEG with corrupt SVG icon
    let out_jpg = tmp.path().join("non16_corrupt_svg.jpg");
    let spec_jpg = make_non16_spec(&out_jpg, OutputFormat::Jpeg, Some(&corrupt_svg));
    let ev_jpg = execute_print_job(
        "probe-non16-jpg",
        &spec_jpg,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("JPEG 513x517 with corrupt svg icon must succeed");
    assert!(ev_jpg.warnings.iter().any(|w| w.contains("自定义图标")));
    let dec_jpg = image::open(&out_jpg).expect("decode 513x517 JPEG");
    assert_eq!((dec_jpg.width(), dec_jpg.height()), (513, 517));

    // Export 513 x 517 GeoTIFF (auto GDAL if present, plus explicit Rust fallback)
    let out_tif = tmp.path().join("non16.tif");
    let spec_tif = make_non16_spec(&out_tif, OutputFormat::GeoTiff, None);
    execute_print_job(
        "probe-non16-tif",
        &spec_tif,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("GeoTIFF 513x517 succeeds");
    {
        let f = std::fs::File::open(&out_tif).unwrap();
        let mut dec = tiff::decoder::Decoder::new(f).unwrap();
        assert_eq!(dec.dimensions().unwrap(), (513, 517));
    }
    if let Some(ref gdal_dir) = opts.gdal_bin {
        let info = gdal_inspect_raster(&GdalInspectRasterRequest {
            path: out_tif.to_string_lossy().into_owned(),
            gdal_bin: Some(gdal_dir.clone()),
            env: BTreeMap::new(),
        })
        .expect("GDAL inspect 513x517 GeoTIFF");
        assert_eq!((info.width, info.height), (513, 517));
    }

    // Rust GeoTIFF fallback at 513 x 517 (2 bands: 512 + 5 rows)
    let out_tif_fb = tmp.path().join("non16_fb.tif");
    let geom_non16 = compute_canvas_geometry(&spec_tif).unwrap();
    let mut fb_w = Box::new(
        GeoTiffBandWriter::new_rust_fallback(
            &out_tif_fb,
            &geom_non16,
            GeoTiffCompression::Deflate,
            true,
        )
        .unwrap(),
    );
    let mut b0 = vec![120u8; 513 * 512 * 4];
    for px in b0.chunks_exact_mut(4) {
        px[3] = 200;
    }
    let mut b1 = vec![120u8; 513 * 5 * 4];
    for px in b1.chunks_exact_mut(4) {
        px[3] = 200;
    }
    fb_w.write_band(&mut b0, 513, 512).unwrap();
    fb_w.write_band(&mut b1, 513, 5).unwrap();
    fb_w.finish().unwrap();
    {
        let f = std::fs::File::open(&out_tif_fb).unwrap();
        let mut dec = tiff::decoder::Decoder::new(f).unwrap();
        assert_eq!(dec.dimensions().unwrap(), (513, 517));
    }

    // Export 513 x 517 PDF
    let out_pdf = tmp.path().join("non16.pdf");
    let spec_pdf = make_non16_spec(&out_pdf, OutputFormat::Pdf, None);
    execute_print_job(
        "probe-non16-pdf",
        &spec_pdf,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("PDF 513x517 succeeds");
    let pdf_txt = String::from_utf8_lossy(&std::fs::read(&out_pdf).unwrap()).into_owned();
    assert!(pdf_txt.contains("/Width 513 /Height 512"), "band 1 must be 513x512");
    assert!(pdf_txt.contains("/Width 513 /Height 5"), "band 2 tail must be 513x5");
    assert!(pdf_txt.contains("%%EOF"));

    // 3c. Transparent PNG Alpha unpremultiplication verification
    let alpha_png = tmp.path().join("alpha_unpremul.png");
    let alpha_spec = PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg3857,
            min_x: Some(0.0),
            min_y: Some(0.0),
            max_x: Some(200.0),
            max_y: Some(200.0),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 20.0,
            height_mm: 20.0,
            dpi: 254, // 200 x 200 px
            margin_mm: 0.0,
        },
        output: PrintOutputSpec {
            path: alpha_png.to_string_lossy().into_owned(),
            format: OutputFormat::Png,
            jpeg_quality: 90,
            geotiff_compression: GeoTiffCompression::Lzw,
            transparent_background: true,
            background_color: "#ffffff".to_string(),
        },
        basemap: PrintBasemapSpec::default(),
        layers: vec![PrintLayerSpec {
            id: "alpha-poly".to_string(),
            name: "半透明面".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {},
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[40.5, 40.5], [159.5, 40.5], [159.5, 159.5], [40.5, 159.5], [40.5, 40.5]]]
                        }
                    }]
                }),
                source_crs: Some("EPSG:3857".to_string()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Single,
                field: None,
                classification_method: None,
                default_symbol: PrintSymbolSpec::Polygon {
                    fill_color: "#ff8020".to_string(),
                    fill_opacity: 0.4,
                    stroke_color: "#ff8020".to_string(),
                    stroke_width_mm: 0.0,
                    dash_array_mm: vec![],
                },
                rules: vec![],
            },
            label: PrintLabelSpec::default(),
        }],
        layout: no_layout(),
    };

    execute_print_job(
        "probe-alpha",
        &alpha_spec,
        &opts,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("transparent alpha PNG succeeds");

    let rgba = image::open(&alpha_png).expect("open alpha png").to_rgba8();
    assert_eq!(rgba.get_pixel(5, 5).0, [0, 0, 0, 0], "outside must be pure transparent");
    let center = rgba.get_pixel(100, 100).0;
    assert!(
        (99..=105).contains(&center[3]),
        "expected interior alpha ~102 (0.4*255), got {center:?}"
    );
    assert!(
        center[0] > center[3] && center[0] >= 250,
        "unpremultiply failed (R <= A dark premultiplied artifact!): {center:?}"
    );
    assert!(
        (124..=132).contains(&center[1]) && (28..=36).contains(&center[2]),
        "expected straight G~128, B~32 after unpremultiply, got {center:?}"
    );

    // Anti-aliased edge pixels (0 < a < 255) must never suffer dark premul collapse (R must remain bright)
    let mut aa_edge_count = 0usize;
    for (_, _, p) in rgba.enumerate_pixels() {
        let [r, _, _, a] = p.0;
        if a > 12 && a < 95 {
            aa_edge_count += 1;
            assert!(
                r >= 220,
                "anti-aliased semi-transparent edge pixel collapsed/darkened: {p:?}"
            );
        }
    }
    assert!(aa_edge_count > 0, "expected anti-aliased polygon edge pixels");

    // 3d. Transparent GeoTIFF (GDAL path when available) verifies 4-band ALPHA=YES + unpremultiply_rgba
    if opts.gdal_bin.is_some() {
        let alpha_tif = tmp.path().join("alpha_unpremul.tif");
        let mut tif_alpha_spec = alpha_spec;
        tif_alpha_spec.output.path = alpha_tif.to_string_lossy().into_owned();
        tif_alpha_spec.output.format = OutputFormat::GeoTiff;
        execute_print_job(
            "probe-alpha-tif",
            &tif_alpha_spec,
            &opts,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .expect("transparent GeoTIFF via GDAL succeeds");

        let info = gdal_inspect_raster(&GdalInspectRasterRequest {
            path: alpha_tif.to_string_lossy().into_owned(),
            gdal_bin: opts.gdal_bin.clone(),
            env: BTreeMap::new(),
        })
        .expect("inspect transparent GeoTIFF");
        assert_eq!(info.band_count, 4, "transparent GeoTIFF must have 4 RGBA bands");

        let f = std::fs::File::open(&alpha_tif).unwrap();
        let mut dec = tiff::decoder::Decoder::new(f).unwrap();
        if let Ok(tiff::decoder::DecodingResult::U8(buf)) = dec.read_image() {
            let idx = (100 * 200 + 100) * 4;
            let [r, g, b, a] = [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]];
            assert!(
                (99..=105).contains(&a) && r > a && r >= 250 && (124..=132).contains(&g) && (28..=36).contains(&b),
                "GDAL transparent GeoTIFF pixel unpremultiply mismatch: [{r}, {g}, {b}, {a}]"
            );
        }
    }
}

/// Probe 4:
/// Temp file cleanup under validation errors, runtime GIS failures, and mid-render failures,
/// plus path traversal containment verification matching `src-tauri/src/print_commands.rs::map_print_cleanup_temp`.
#[test]
fn probe_4_temp_cleanup_on_errors_and_path_safety() {
    let tmp = TempDirGuard::new("adv_cleanup");
    let opts_base = ExportRuntimeOptions::new(RuntimePlatform::Web);

    // 4a. Validation error path cleans up cleanup_temp_geojson_files
    let tmp_gj_val = tmp.path().join("err_val.geojson");
    std::fs::write(&tmp_gj_val, r#"{"type":"FeatureCollection","features":[]}"#).unwrap();
    let out_val = tmp.path().join("should_not_exist.png");
    let mut opts_val = opts_base.clone();
    opts_val.cleanup_temp_geojson_files.push(tmp_gj_val.clone());

    let bad_spec = PrintJobSpec {
        version: 1,
        title: String::new(),
        subtitle: String::new(),
        extent: PrintExtentSpec {
            mode: ExtentMode::Bbox,
            crs: ExtentCrs::Epsg4326,
            min_x: Some(116.38),
            min_y: Some(39.88),
            max_x: Some(116.42),
            max_y: Some(39.92),
            ..Default::default()
        },
        page: PrintPageSpec {
            width_mm: 50.0,
            height_mm: 50.0,
            dpi: 10, // ERR_INVALID_DPI
            margin_mm: 2.0,
        },
        output: PrintOutputSpec {
            path: out_val.to_string_lossy().into_owned(),
            format: OutputFormat::Png,
            ..Default::default()
        },
        basemap: PrintBasemapSpec::default(),
        layers: vec![PrintLayerSpec {
            id: "l1".to_string(),
            name: "l1".to_string(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::GeojsonFile {
                path: tmp_gj_val.to_string_lossy().into_owned(),
                source_crs: None,
            },
            style: PrintStyleSpec::default(),
            label: PrintLabelSpec::default(),
        }],
        layout: no_layout(),
    };

    let err_val = execute_print_job("job-err-val", &bad_spec, &opts_val, Arc::new(AtomicBool::new(false)), |_| {})
        .expect_err("invalid DPI must fail");
    assert!(matches!(err_val, MapExportError::InvalidSpec(_)));
    assert!(!tmp_gj_val.exists(), "temp geojson must be cleaned up on InvalidSpec error");
    assert!(!map_export::job::temp_output_path(&out_val, "job-err-val").exists());

    // 4b. Runtime GIS failure (corrupt multi-line GeoJSON file) cleans up cleanup_temp_geojson_files & .tmp.<jobId>
    let bad_gj = tmp.path().join("corrupt_input.geojson");
    std::fs::write(&bad_gj, "{ not valid json \n second line invalid").unwrap();
    let out_gis = tmp.path().join("existing_target.png");
    std::fs::write(&out_gis, b"ORIGINAL_PROTECTED_BYTES").unwrap();

    let mut opts_gis = opts_base.clone();
    opts_gis.cleanup_temp_geojson_files.push(bad_gj.clone());
    let mut gis_err_spec = bad_spec.clone();
    gis_err_spec.page.dpi = 150;
    gis_err_spec.output.path = out_gis.to_string_lossy().into_owned();
    gis_err_spec.layers[0].source = PrintLayerSource::GeojsonFile {
        path: bad_gj.to_string_lossy().into_owned(),
        source_crs: None,
    };

    let err_gis = execute_print_job("job-err-gis", &gis_err_spec, &opts_gis, Arc::new(AtomicBool::new(false)), |_| {})
        .expect_err("corrupt GeoJSON file must fail");
    assert!(matches!(err_gis, MapExportError::Gis(_)));
    assert!(!bad_gj.exists(), "temp geojson must be cleaned up on runtime GIS error");
    assert!(!map_export::job::temp_output_path(&out_gis, "job-err-gis").exists());
    assert_eq!(
        std::fs::read(&out_gis).unwrap(),
        b"ORIGINAL_PROTECTED_BYTES",
        "pre-existing output file must remain intact on failure"
    );

    // 4c. Mid-render BandWriter error / cancellation leaves zero .tmp.<jobId> and preserves pre-existing target
    let mut opts_mid = opts_base.clone();
    let mid_gj = tmp.path().join("mid_temp.geojson");
    std::fs::write(&mid_gj, r#"{"type":"FeatureCollection","features":[]}"#).unwrap();
    opts_mid.cleanup_temp_geojson_files.push(mid_gj.clone());
    let mut mid_spec = gis_err_spec;
    mid_spec.layers[0].source = PrintLayerSource::GeojsonFile {
        path: mid_gj.to_string_lossy().into_owned(),
        source_crs: None,
    };
    let cancel_mid = Arc::new(AtomicBool::new(false));
    let cancel_clone = cancel_mid.clone();
    let err_mid = execute_print_job("job-err-mid", &mid_spec, &opts_mid, cancel_mid, move |ev| {
        if ev.status == PrintJobStatus::LoadingLayers {
            cancel_clone.store(true, Ordering::SeqCst);
        }
    })
    .expect_err("cancelled mid-loading must return Err(Cancelled)");
    assert!(matches!(err_mid, MapExportError::Cancelled));
    assert!(!mid_gj.exists(), "temp geojson must be cleaned up on mid-flight cancel");
    assert!(!map_export::job::temp_output_path(&out_gis, "job-err-mid").exists());
    assert_eq!(std::fs::read(&out_gis).unwrap(), b"ORIGINAL_PROTECTED_BYTES");

    // 4d. Path traversal containment verification (mirrors src-tauri/src/print_commands.rs::map_print_cleanup_temp)
    let sandbox_dir = tmp.path().join("dbstudio-map-print");
    std::fs::create_dir_all(&sandbox_dir).unwrap();
    let inside_file = sandbox_dir.join("stage_123.geojson");
    let outside_file = tmp.path().join("sensitive_outside.txt");
    std::fs::write(&inside_file, b"ok").unwrap();
    std::fs::write(&outside_file, b"DO_NOT_DELETE").unwrap();

    let traversal_attempt = sandbox_dir
        .join("..")
        .join("sensitive_outside.txt")
        .to_string_lossy()
        .into_owned();

    let cleanup_sandbox = |dir: &Path, paths: Vec<String>| -> u32 {
        let Ok(canon_dir) = std::fs::canonicalize(dir) else {
            return 0;
        };
        let mut removed = 0u32;
        for raw in paths {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let p = PathBuf::from(trimmed);
            let Ok(canon_file) = std::fs::canonicalize(&p) else {
                continue;
            };
            if canon_file.starts_with(&canon_dir)
                && canon_file != canon_dir
                && canon_file.is_file()
                && std::fs::remove_file(&canon_file).is_ok()
            {
                removed += 1;
            }
        }
        removed
    };

    let removed = cleanup_sandbox(
        &sandbox_dir,
        vec![
            traversal_attempt,
            sandbox_dir.to_string_lossy().into_owned(), // directory itself
            inside_file.to_string_lossy().into_owned(),
        ],
    );
    assert_eq!(removed, 1, "only inside_file should be removed");
    assert!(!inside_file.exists());
    assert!(outside_file.exists(), "path traversal ../ target must NOT be deleted");
}

/// Probe 5:
/// Concurrent 1024x1024 jobs with selective cancellation and shared tile cache isolation.
#[test]
fn probe_5_concurrent_jobs_isolation_and_selective_cancel() {
    let tmp = TempDirGuard::new("adv_concurrent");
    let slow_srv = MockTileServer::start(350, [200, 220, 240, 255]);
    let fast_srv = MockTileServer::start(0, [210, 230, 245, 255]);
    let gdal_bin = find_bundled_gdal_bin();

    let make_1k_spec = |out_path: PathBuf, format: OutputFormat, fill_hex: &str, tile_url: Option<String>, cache: Option<PathBuf>| {
        PrintJobSpec {
            version: 1,
            title: "并发隔离测试".to_string(),
            subtitle: String::new(),
            extent: PrintExtentSpec {
                mode: ExtentMode::Bbox,
                crs: ExtentCrs::Epsg4326,
                min_x: Some(116.38),
                min_y: Some(39.88),
                max_x: Some(116.44),
                max_y: Some(39.94),
                ..Default::default()
            },
            page: PrintPageSpec {
                width_mm: 102.4,
                height_mm: 102.4,
                dpi: 254, // 1024 x 1024 px
                margin_mm: 0.0,
            },
            output: PrintOutputSpec {
                path: out_path.to_string_lossy().into_owned(),
                format,
                jpeg_quality: 88,
                geotiff_compression: GeoTiffCompression::Lzw,
                transparent_background: false,
                background_color: "#ffffff".to_string(),
            },
            basemap: match tile_url {
                Some(url) => PrintBasemapSpec {
                    enabled: Some(true),
                    url_template: url,
                    zoom_mode: ZoomMode::Fixed,
                    fixed_zoom: Some(13),
                    max_concurrency: 4,
                    timeout_sec: 10,
                    retries: 0,
                    cache_dir: cache.map(|p| p.to_string_lossy().into_owned()),
                    ..Default::default()
                },
                None => PrintBasemapSpec::default(),
            },
            layers: vec![PrintLayerSpec {
                id: "poly".to_string(),
                name: "区域".to_string(),
                visible: true,
                opacity: 1.0,
                source: PrintLayerSource::InlineGeojson {
                    feature_collection: json!({
                        "type": "FeatureCollection",
                        "features": [{
                            "type": "Feature",
                            "properties": { "name": "并发要素测试" },
                            "geometry": {
                                "type": "Polygon",
                                "coordinates": [[[116.39, 39.89], [116.43, 39.89], [116.43, 39.93], [116.39, 39.93], [116.39, 39.89]]]
                            }
                        }]
                    }),
                    source_crs: Some("EPSG:4326".to_string()),
                },
                style: PrintStyleSpec {
                    kind: StyleKind::Single,
                    field: None,
                    classification_method: None,
                    default_symbol: PrintSymbolSpec::Polygon {
                        fill_color: fill_hex.to_string(),
                        fill_opacity: 0.85,
                        stroke_color: fill_hex.to_string(),
                        stroke_width_mm: 0.5,
                        dash_array_mm: vec![],
                    },
                    rules: vec![],
                },
                label: PrintLabelSpec {
                    enabled: true,
                    field: "name".to_string(),
                    font_family: None,
                    font_size_pt: 12.0,
                    color: "#0f172a".to_string(),
                    halo_color: "#ffffff".to_string(),
                    halo_width_mm: 0.5,
                    offset_x_mm: 0.0,
                    offset_y_mm: 0.0,
                    allow_overlap: false,
                },
            }],
            layout: no_layout(),
        }
    };

    let shared_cache = tmp.path().join("shared_tile_cache");
    let path_a = tmp.path().join("conc_a.png");
    let path_b = tmp.path().join("conc_b_cancel.png");
    let path_c = tmp.path().join("conc_c.jpg");
    let path_d = tmp.path().join("conc_d.tif");
    let path_e = tmp.path().join("conc_e_shared.png");

    let spec_a = make_1k_spec(path_a.clone(), OutputFormat::Png, "#dc2626", Some(fast_srv.url_template()), Some(shared_cache.clone()));
    let spec_b = make_1k_spec(path_b.clone(), OutputFormat::Png, "#000000", Some(slow_srv.url_template()), Some(tmp.path().join("cancel_cache")));
    let spec_c = make_1k_spec(path_c.clone(), OutputFormat::Jpeg, "#16a34a", Some(fast_srv.url_template()), Some(shared_cache.clone()));
    let spec_d = make_1k_spec(path_d.clone(), OutputFormat::GeoTiff, "#2563eb", None, None);
    let spec_e = make_1k_spec(path_e.clone(), OutputFormat::Png, "#9333ea", Some(fast_srv.url_template()), Some(shared_cache));

    let cancel_a = Arc::new(AtomicBool::new(false));
    let cancel_b = Arc::new(AtomicBool::new(false));
    let cancel_c = Arc::new(AtomicBool::new(false));
    let cancel_d = Arc::new(AtomicBool::new(false));
    let cancel_e = Arc::new(AtomicBool::new(false));

    let opts_a = {
        let mut o = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
        o.font_policy = PrintFontPolicy::EmbeddedOnly;
        o
    };
    let opts_b = opts_a.clone();
    let opts_c = opts_a.clone();
    let opts_d = {
        let mut o = opts_a.clone();
        o.gdal_bin = gdal_bin;
        o
    };
    let opts_e = opts_a.clone();

    let h_a = std::thread::spawn(move || execute_print_job("conc-a", &spec_a, &opts_a, cancel_a, |_| {}));
    let cancel_b_runner = cancel_b.clone();
    let h_b = std::thread::spawn(move || execute_print_job("conc-b", &spec_b, &opts_b, cancel_b_runner, |_| {}));
    let h_c = std::thread::spawn(move || execute_print_job("conc-c", &spec_c, &opts_c, cancel_c, |_| {}));
    let h_d = std::thread::spawn(move || execute_print_job("conc-d", &spec_d, &opts_d, cancel_d, |_| {}));
    let h_e = std::thread::spawn(move || execute_print_job("conc-e", &spec_e, &opts_e, cancel_e, |_| {}));

    // Selectively cancel ONLY Job B after 120ms
    std::thread::sleep(Duration::from_millis(120));
    let t_cancel = Instant::now();
    cancel_b.store(true, Ordering::SeqCst);

    let res_b = h_b.join().expect("thread B join");
    let cancel_elapsed = t_cancel.elapsed();
    assert!(matches!(res_b, Err(MapExportError::Cancelled)), "Job B must be cancelled, got {res_b:?}");
    assert!(cancel_elapsed < Duration::from_secs(1), "Job B cancel took {:?}", cancel_elapsed);
    assert!(!path_b.exists());
    assert!(!map_export::job::temp_output_path(&path_b, "conc-b").exists());

    let res_a = h_a.join().expect("thread A join").expect("Job A must succeed");
    let res_c = h_c.join().expect("thread C join").expect("Job C must succeed");
    let res_d = h_d.join().expect("thread D join").expect("Job D must succeed");
    let res_e = h_e.join().expect("thread E join").expect("Job E must succeed");

    assert_eq!(res_a.status, PrintJobStatus::Completed);
    assert_eq!(res_c.status, PrintJobStatus::Completed);
    assert_eq!(res_d.status, PrintJobStatus::Completed);
    assert_eq!(res_e.status, PrintJobStatus::Completed);

    // Check zero failed tiles even with concurrent shared cache writes
    assert_eq!(res_a.failed_tiles, 0, "Job A failed tiles: {}", res_a.failed_tiles);
    assert_eq!(res_c.failed_tiles, 0, "Job C failed tiles: {}", res_c.failed_tiles);
    assert_eq!(res_e.failed_tiles, 0, "Job E failed tiles: {}", res_e.failed_tiles);

    // Verify dimensions and color isolation (no cross-job state bleed)
    let img_a = image::open(&path_a).unwrap().to_rgb8();
    assert_eq!(img_a.dimensions(), (1024, 1024));
    let pa = img_a.get_pixel(512, 400).0; // red polygon interior
    assert!(pa[0] > pa[1] + 80 && pa[0] > pa[2] + 80, "Job A red polygon color bleed: {pa:?}");

    let img_c = image::open(&path_c).unwrap().to_rgb8();
    assert_eq!(img_c.dimensions(), (1024, 1024));
    let pc = img_c.get_pixel(512, 400).0; // green polygon (#16a34a @ 0.85 over [210,230,245] -> ~[50,173,100])
    assert!(pc[1] > pc[0] + 80 && pc[1] > pc[2] + 55, "Job C green polygon color bleed: {pc:?}");

    let f_d = std::fs::File::open(&path_d).unwrap();
    let mut dec_d = tiff::decoder::Decoder::new(f_d).unwrap();
    assert_eq!(dec_d.dimensions().unwrap(), (1024, 1024));

    let img_e = image::open(&path_e).unwrap().to_rgb8();
    assert_eq!(img_e.dimensions(), (1024, 1024));
    let pe = img_e.get_pixel(512, 400).0; // purple polygon interior (high R & B, low G)
    assert!(pe[0] > pe[1] + 40 && pe[2] > pe[1] + 60, "Job E purple polygon color bleed: {pe:?}");
}
