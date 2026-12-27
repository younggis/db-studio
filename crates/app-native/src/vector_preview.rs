//! Standalone QGIS-like multi-layer vector data preview workspace (`[rust-only]`).
//!
//! Full-dataset GPU rendering:
//! - Loads **100% of features and vertices** via `gdal_preview_attributes_streaming`
//!   with **NO feature cap, NO byte cap, NO sampling, and NO simplification**.
//! - Reports live parsing progress (`已解析 X / Y 要素`) on a background thread and
//!   commits each layer into `map_layers` once completed so the GPU vertex buffer /
//!   triangulation / R-tree spatial index is built exactly once per layer.
//! - Uses the app's unified `antd_ui` controls and configured XYZ basemap list.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Color32, CornerRadius, FontId, RichText, ScrollArea, Stroke, Vec2};
use gis_core::gdal_ffi::{
    gdal_inspect, gdal_preview_attributes_streaming, GdalInspectRequest, GdalPreviewRequest,
};
use serde_json::{Map, Value};

use crate::antd_ui::{antd_button, antd_button_sized, antd_checkbox, antd_select, AntPalette, BtnKind};
use crate::icons::Icon;
use crate::map_view::{
    render_map_canvas_with_basemap, BasemapSpec, MapCanvasState, MapLayer, MapToolMode, TileCache,
};

const STREAM_FIRST_BATCH: usize = 4_096;
const STREAM_NEXT_BATCH: usize = 16_384;

const LAYER_COLORS: [Color32; 10] = [
    Color32::from_rgb(37, 99, 235),
    Color32::from_rgb(22, 163, 74),
    Color32::from_rgb(234, 88, 12),
    Color32::from_rgb(147, 51, 234),
    Color32::from_rgb(8, 145, 178),
    Color32::from_rgb(220, 38, 38),
    Color32::from_rgb(202, 138, 4),
    Color32::from_rgb(219, 39, 119),
    Color32::from_rgb(79, 70, 229),
    Color32::from_rgb(13, 148, 136),
];

#[derive(Debug, Clone)]
pub struct PreviewLayerMeta {
    pub file_path: String,
    pub file_name: String,
    pub layer_name: String,
    pub geometry_type: Option<String>,
    pub crs: Option<String>,
    pub feature_count: usize,
    pub field_names: Vec<String>,
    pub visible: bool,
    pub color: Color32,
    pub bbox: Option<[f64; 4]>,
}

struct LoadedLayerPayload {
    meta: PreviewLayerMeta,
    map_layer: MapLayer,
}

#[derive(Debug, Clone)]
pub struct IdentifyHit {
    pub layer_idx: usize,
    pub layer_name: String,
    pub color: Color32,
    pub feature_idx: usize,
    pub fields: Vec<String>,
    pub properties: Map<String, Value>,
}

enum LoadMsg {
    Progress {
        layer_name: String,
        loaded: usize,
        total: Option<usize>,
    },
    LayerReady(LoadedLayerPayload),
    FileDone(Result<(), String>),
}

pub struct VectorPreviewState {
    pub layers: Vec<PreviewLayerMeta>,
    /// Stored separately and never cloned per frame so GPU drag/pan/zoom stays smooth.
    pub map_layers: Vec<MapLayer>,
    pub canvas: MapCanvasState,
    pub loading_count: usize,
    pub status: String,
    pub hits: Vec<IdentifyHit>,
    pub active_hit_layer_idx: Option<usize>,
    pub active_hit_pos: usize,
    pub identify_open: bool,
    color_seq: usize,
    tx: Sender<LoadMsg>,
    rx: Receiver<LoadMsg>,
}

impl Default for VectorPreviewState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            layers: Vec::new(),
            map_layers: Vec::new(),
            canvas: MapCanvasState::default(),
            loading_count: 0,
            status: "就绪".into(),
            hits: Vec::new(),
            active_hit_layer_idx: None,
            active_hit_pos: 0,
            identify_open: false,
            color_seq: 0,
            tx,
            rx,
        }
    }
}

fn base_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

fn format_attr(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => "NULL".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(other) => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn expand_bbox_value(geom: &Value, bb: &mut Option<[f64; 4]>) {
    fn expand_pt(pt: [f64; 2], bb: &mut Option<[f64; 4]>) {
        if !pt[0].is_finite() || !pt[1].is_finite() {
            return;
        }
        *bb = Some(match *bb {
            None => [pt[0], pt[1], pt[0], pt[1]],
            Some([x0, y0, x1, y1]) => [x0.min(pt[0]), y0.min(pt[1]), x1.max(pt[0]), y1.max(pt[1])],
        });
    }
    fn walk_coords(v: &Value, bb: &mut Option<[f64; 4]>) {
        if let Some(arr) = v.as_array() {
            if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
                if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                    expand_pt([x, y], bb);
                }
            } else {
                for child in arr {
                    walk_coords(child, bb);
                }
            }
        }
    }
    if let Some(coords) = geom.get("coordinates") {
        walk_coords(coords, bb);
    }
    if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
        for g in geoms {
            expand_bbox_value(g, bb);
        }
    }
}

fn point_to_segment_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-18 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = ax + t * dx;
    let cy = ay + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn point_in_ring(px: f64, py: f64, ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (ring[i][0], ring[i][1]);
        let (xj, yj) = (ring[j][0], ring[j][1]);
        if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-18) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn parse_pts(arr: &[Value]) -> Vec<[f64; 2]> {
    arr.iter()
        .filter_map(|v| {
            let a = v.as_array()?;
            Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
        })
        .collect()
}

fn geom_hits_world(geom: &Value, px: f64, py: f64, tol: f64) -> bool {
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if gtype == "GeometryCollection" {
        if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
            return geoms.iter().any(|g| geom_hits_world(g, px, py, tol));
        }
        return false;
    }
    let Some(coords) = geom.get("coordinates").and_then(|v| v.as_array()) else {
        return false;
    };
    match gtype {
        "Point" => {
            if let (Some(x), Some(y)) = (
                coords.first().and_then(|v| v.as_f64()),
                coords.get(1).and_then(|v| v.as_f64()),
            ) {
                return ((px - x).powi(2) + (py - y).powi(2)).sqrt() <= tol * 1.3;
            }
            false
        }
        "MultiPoint" => coords.iter().any(|v| {
            v.as_array()
                .and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)))
                .map(|(x, y)| ((px - x).powi(2) + (py - y).powi(2)).sqrt() <= tol * 1.3)
                .unwrap_or(false)
        }),
        "LineString" => {
            let pts = parse_pts(coords);
            pts.windows(2)
                .any(|w| point_to_segment_dist(px, py, w[0][0], w[0][1], w[1][0], w[1][1]) <= tol)
        }
        "MultiLineString" => coords.iter().any(|line| {
            let Some(arr) = line.as_array() else { return false };
            let pts = parse_pts(arr);
            pts.windows(2)
                .any(|w| point_to_segment_dist(px, py, w[0][0], w[0][1], w[1][0], w[1][1]) <= tol)
        }),
        "Polygon" => {
            let Some(outer_arr) = coords.first().and_then(|v| v.as_array()) else {
                return false;
            };
            let outer = parse_pts(outer_arr);
            if !point_in_ring(px, py, &outer) {
                return false;
            }
            for hole_val in coords.iter().skip(1) {
                if let Some(ha) = hole_val.as_array() {
                    let hole = parse_pts(ha);
                    if point_in_ring(px, py, &hole) {
                        return false;
                    }
                }
            }
            true
        }
        "MultiPolygon" => coords.iter().any(|poly_val| {
            let Some(rings) = poly_val.as_array() else { return false };
            let Some(outer_arr) = rings.first().and_then(|v| v.as_array()) else { return false };
            let outer = parse_pts(outer_arr);
            if !point_in_ring(px, py, &outer) {
                return false;
            }
            for hole_val in rings.iter().skip(1) {
                if let Some(ha) = hole_val.as_array() {
                    let hole = parse_pts(ha);
                    if point_in_ring(px, py, &hole) {
                        return false;
                    }
                }
            }
            true
        }),
        _ => false,
    }
}

fn find_hits_across_layers(
    metas: &[PreviewLayerMeta],
    map_layers: &[MapLayer],
    wx: f64,
    wy: f64,
    tol: f64,
) -> Vec<IdentifyHit> {
    let mut found = Vec::new();
    for (layer_idx, (meta, ml)) in metas.iter().zip(map_layers.iter()).enumerate().rev() {
        if !meta.visible {
            continue;
        }
        if let Some([x0, y0, x1, y1]) = meta.bbox {
            if wx < x0 - tol || wx > x1 + tol || wy < y0 - tol || wy > y1 + tol {
                continue;
            }
        }
        for (feat_idx, geom) in ml.geometries.iter().enumerate() {
            if geom_hits_world(geom, wx, wy, tol) {
                let props = ml.properties.get(feat_idx).cloned().unwrap_or_default();
                let fields = if !meta.field_names.is_empty() {
                    meta.field_names.clone()
                } else {
                    props.keys().cloned().collect()
                };
                found.push(IdentifyHit {
                    layer_idx,
                    layer_name: meta.layer_name.clone(),
                    color: meta.color,
                    feature_idx: feat_idx,
                    fields,
                    properties: props,
                });
            }
        }
    }
    found
}

impl VectorPreviewState {
    pub fn queue_paths(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        self.loading_count += paths.len();
        self.status = format!("正在全量解析 {} 个矢量数据源…", paths.len());
        let tx = self.tx.clone();
        let base_color_seq = self.color_seq;
        self.color_seq += paths.len().max(1);
        std::thread::spawn(move || {
            for (p_idx, path) in paths.into_iter().enumerate() {
                let res = (|| -> Result<(), String> {
                    let inspect = gdal_inspect(&GdalInspectRequest {
                        path: path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .map_err(|e| format!("{}: {e}", base_name(&path)))?;

                    if inspect.layers.is_empty() {
                        return Err(format!("{} 未检测到可读图层", base_name(&path)));
                    }

                    for (l_idx, lyr) in inspect.layers.into_iter().enumerate() {
                        let expected_total = lyr
                            .feature_count
                            .and_then(|c| if c >= 0 { Some(c as usize) } else { None });
                        let mut all_geoms: Vec<Value> = expected_total
                            .map(Vec::with_capacity)
                            .unwrap_or_default();
                        let mut all_rows: Vec<Map<String, Value>> = expected_total
                            .map(Vec::with_capacity)
                            .unwrap_or_default();
                        let mut bbox = lyr
                            .extent
                            .as_ref()
                            .map(|ex| [ex.min_x, ex.min_y, ex.max_x, ex.max_y]);
                        let compute_bbox = bbox.is_none();

                        let req = GdalPreviewRequest {
                            path: path.clone(),
                            layer_name: lyr.name.clone(),
                            // FULL dataset: no feature limit, no byte cap, no sampling, no simplification.
                            limit: usize::MAX,
                            max_bytes: Some(usize::MAX),
                            open_options: Vec::new(),
                            gdal_bin: None,
                            env: BTreeMap::new(),
                        };

                        let progress_tx = tx.clone();
                        let layer_name_for_progress = lyr.name.clone();
                        let tail = gdal_preview_attributes_streaming(
                            &req,
                            STREAM_FIRST_BATCH,
                            STREAM_NEXT_BATCH,
                            |batch| {
                                if compute_bbox {
                                    for g in &batch.geometries {
                                        expand_bbox_value(g, &mut bbox);
                                    }
                                }
                                all_geoms.extend(batch.geometries);
                                all_rows.extend(batch.rows);
                                let _ = progress_tx.send(LoadMsg::Progress {
                                    layer_name: layer_name_for_progress.clone(),
                                    loaded: all_geoms.len(),
                                    total: expected_total,
                                });
                                true
                            },
                        )
                        .map_err(|e| format!("{}[{}]: {e}", base_name(&path), lyr.name))?;

                        if compute_bbox {
                            for g in &tail.geometries {
                                expand_bbox_value(g, &mut bbox);
                            }
                        }
                        all_geoms.extend(tail.geometries);
                        all_rows.extend(tail.rows);

                        let color = LAYER_COLORS[(base_color_seq + p_idx + l_idx) % LAYER_COLORS.len()];
                        let feature_count = all_geoms.len();
                        let field_names: Vec<String> = lyr.fields.into_iter().map(|f| f.name).collect();

                        let map_layer = MapLayer {
                            name: lyr.name.clone(),
                            geometries: all_geoms,
                            properties: all_rows,
                            feature_colors: Vec::new(),
                            heatmap: false,
                            color,
                            visible: true,
                        };

                        let meta = PreviewLayerMeta {
                            file_path: path.clone(),
                            file_name: base_name(&path),
                            layer_name: lyr.name,
                            geometry_type: lyr.geometry_type,
                            crs: lyr.crs,
                            feature_count,
                            field_names,
                            visible: true,
                            color,
                            bbox,
                        };
                        let _ = tx.send(LoadMsg::LayerReady(LoadedLayerPayload { meta, map_layer }));
                    }
                    Ok(())
                })();
                let _ = tx.send(LoadMsg::FileDone(res));
            }
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context, viewport_hint: Vec2) {
        let mut added_any = false;
        const MAX_MSGS_PER_FRAME: usize = 32;
        let mut drained = 0usize;
        while drained < MAX_MSGS_PER_FRAME {
            let Ok(msg) = self.rx.try_recv() else { break; };
            drained += 1;
            match msg {
                LoadMsg::Progress {
                    layer_name,
                    loaded,
                    total,
                } => {
                    self.status = match total {
                        Some(t) if t > 0 => format!("正在全量加载 {layer_name}：{loaded} / {t} 要素…"),
                        _ => format!("正在全量加载 {layer_name}：{loaded} 要素…"),
                    };
                }
                LoadMsg::LayerReady(mut item) => {
                    let dup = self
                        .layers
                        .iter()
                        .any(|l| l.file_path == item.meta.file_path && l.layer_name == item.meta.layer_name);
                    if !dup {
                        let c = LAYER_COLORS[self.color_seq % LAYER_COLORS.len()];
                        self.color_seq += 1;
                        item.meta.color = c;
                        item.map_layer.color = c;
                        self.layers.push(item.meta);
                        self.map_layers.push(item.map_layer);
                        added_any = true;
                    }
                    let total_feats: usize = self.layers.iter().map(|l| l.feature_count).sum();
                    self.status = format!("已全量加载 {} 个图层 · 共 {} 要素", self.layers.len(), total_feats);
                }
                LoadMsg::FileDone(res) => {
                    self.loading_count = self.loading_count.saturating_sub(1);
                    if let Err(e) = res {
                        self.status = format!("加载失败：{e}");
                    }
                }
            }
            ctx.request_repaint();
        }
        if added_any {
            self.canvas.fit_layers(&self.map_layers, viewport_hint);
        }
    }

    fn fit_bbox(&mut self, bb: [f64; 4], viewport: Vec2) {
        self.canvas.center_x = 0.5 * (bb[0] + bb[2]);
        self.canvas.center_y = 0.5 * (bb[1] + bb[3]);
        let dx = (bb[2] - bb[0]).max(1e-6);
        let dy = (bb[3] - bb[1]).max(1e-6);
        let sx = (viewport.x as f64 * 0.82) / dx;
        let sy = (viewport.y as f64 * 0.82) / dy;
        self.canvas.scale = sx.min(sy).clamp(1e-6, 1e8);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        ui: &mut egui::Ui,
        dark: bool,
        basemap_options: &[(String, String, u8)],
        selected_basemap: &mut String,
        basemap_spec: Option<BasemapSpec<'_>>,
        tile_cache: &mut TileCache,
        rt: &tokio::runtime::Runtime,
    ) {
        let pal = AntPalette::for_theme(dark);
        let est_viewport = Vec2::new(
            (ui.available_width() - 320.0).max(360.0),
            (ui.available_height() - 60.0).max(320.0),
        );
        self.poll(ui.ctx(), est_viewport);

        // Handle drag & drop of vector files onto the window
        let dropped: Vec<String> = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.as_ref().map(|p| p.to_string_lossy().into_owned()))
                .collect()
        });
        if !dropped.is_empty() {
            self.queue_paths(dropped);
        }

        let mut remove_idx: Option<usize> = None;
        let mut zoom_bbox: Option<[f64; 4]> = None;

        // ---- Left Panel: QGIS-style Layer List ----
        egui::SidePanel::left("vp_layer_sidebar")
            .resizable(true)
            .default_width(285.0)
            .min_width(220.0)
            .max_width(420.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(egui::Margin::same(8))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("图层列表 ({})", self.layers.len()))
                            .strong()
                            .size(13.0)
                            .color(pal.text),
                    );
                    if self.loading_count > 0 {
                        ui.spinner();
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                    if antd_button_sized(ui, "添加文件", Some(Icon::Plus), BtnKind::Primary, 26.0, 11.5, 8.0, dark).clicked() {
                        if let Some(paths) = rfd::FileDialog::new()
                            .add_filter(
                                "矢量文件",
                                &["shp", "geojson", "json", "gpkg", "kml", "tab", "mif", "fgb", "gml", "sqlite", "parquet"],
                            )
                            .pick_files()
                        {
                            self.queue_paths(paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect());
                        }
                    }
                    if antd_button_sized(ui, "添加目录", Some(Icon::FolderOpen), BtnKind::Default, 26.0, 11.5, 8.0, dark).clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.queue_paths(vec![dir.to_string_lossy().into_owned()]);
                        }
                    }
                    if !self.layers.is_empty() {
                        let all_vis = self.layers.iter().all(|l| l.visible);
                        let toggle_lbl = if all_vis { "全不选" } else { "全选" };
                        if antd_button_sized(ui, toggle_lbl, None, BtnKind::Default, 24.0, 11.0, 6.0, dark).clicked() {
                            let target = !all_vis;
                            for (meta, ml) in self.layers.iter_mut().zip(self.map_layers.iter_mut()) {
                                meta.visible = target;
                                ml.visible = target;
                            }
                        }
                        if antd_button_sized(ui, "清空", Some(Icon::Trash), BtnKind::Danger, 24.0, 11.0, 6.0, dark).clicked() {
                            self.layers.clear();
                            self.map_layers.clear();
                            self.hits.clear();
                            self.identify_open = false;
                            self.active_hit_layer_idx = None;
                            self.canvas.selected_feature = None;
                            self.status = "已清空".into();
                        }
                    }
                });
                ui.add_space(6.0);
                ui.separator();

                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if self.layers.is_empty() {
                        ui.add_space(20.0);
                        ui.label(
                            RichText::new("点击「添加文件」可一次选择多个矢量文件，或直接将矢量文件拖放到此处（全量 GPU 渲染，不采样、不简化）。")
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    }
                    for (idx, meta) in self.layers.iter_mut().enumerate() {
                        egui::Frame::NONE
                            .fill(if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xF8, 0xFA, 0xFC) })
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let mut vis = meta.visible;
                                    if antd_checkbox(ui, &mut vis, "", dark).changed() {
                                        meta.visible = vis;
                                        if let Some(ml) = self.map_layers.get_mut(idx) {
                                            ml.visible = vis;
                                        }
                                    }
                                    let (sr, _) = ui.allocate_exact_size(Vec2::new(11.0, 11.0), egui::Sense::hover());
                                    ui.painter().rect_filled(sr, CornerRadius::same(3), meta.color);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.add(egui::Label::new(RichText::new(&meta.layer_name).strong().size(12.0).color(pal.text)).truncate());
                                        ui.add(egui::Label::new(RichText::new(&meta.file_name).size(10.5).color(pal.text_muted)).truncate())
                                            .on_hover_text(&meta.file_path);
                                    });
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                                    if let Some(gt) = &meta.geometry_type {
                                        ui.label(RichText::new(gt).size(10.5).color(pal.brand));
                                    }
                                    ui.label(RichText::new(format!("{} 要素（全量）", meta.feature_count)).size(10.5).color(pal.text_muted));
                                    if let Some(crs) = &meta.crs {
                                        ui.add(egui::Label::new(RichText::new(crs).size(10.0).color(pal.text_muted)).truncate())
                                            .on_hover_text(crs);
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if antd_button_sized(ui, "删", None, BtnKind::Default, 20.0, 10.5, 5.0, dark)
                                            .on_hover_text("移除图层")
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }
                                        if meta.bbox.is_some()
                                            && antd_button_sized(ui, "定位", None, BtnKind::Default, 20.0, 10.5, 5.0, dark)
                                                .on_hover_text("缩放到该图层")
                                                .clicked()
                                        {
                                            zoom_bbox = meta.bbox;
                                        }
                                    });
                                });
                            });
                        ui.add_space(5.0);
                    }
                });
            });

        if let Some(idx) = remove_idx {
            if idx < self.layers.len() {
                self.layers.remove(idx);
            }
            if idx < self.map_layers.len() {
                self.map_layers.remove(idx);
            }
            self.hits.clear();
            self.identify_open = false;
            self.active_hit_layer_idx = None;
            self.canvas.selected_feature = None;
        }
        if let Some(bb) = zoom_bbox {
            self.fit_bbox(bb, est_viewport);
        }

        // ---- Right Panel: Identify Attributes Popup (when open) ----
        if self.identify_open && !self.hits.is_empty() {
            egui::SidePanel::right("vp_identify_panel")
                .resizable(true)
                .default_width(330.0)
                .min_width(260.0)
                .max_width(480.0)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.surface)
                        .inner_margin(egui::Margin::same(10))
                        .stroke(Stroke::new(1.0_f32, pal.border)),
                )
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("要素属性（{} 条命中）", self.hits.len()))
                                .strong()
                                .size(13.0)
                                .color(pal.text),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if antd_button_sized(ui, "关闭", None, BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                self.identify_open = false;
                                self.canvas.selected_feature = None;
                            }
                        });
                    });
                    ui.add_space(6.0);

                    let mut layer_groups: Vec<(usize, String, Color32, usize)> = Vec::new();
                    let mut seen: HashMap<usize, usize> = HashMap::new();
                    for h in &self.hits {
                        if let Some(&pos) = seen.get(&h.layer_idx) {
                            layer_groups[pos].3 += 1;
                        } else {
                            seen.insert(h.layer_idx, layer_groups.len());
                            layer_groups.push((h.layer_idx, h.layer_name.clone(), h.color, 1));
                        }
                    }

                    if layer_groups.len() > 1 {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                            for (lidx, lname, _lcol, count) in &layer_groups {
                                let active = self.active_hit_layer_idx == Some(*lidx);
                                let lbl = format!("{lname} ({count})");
                                let kind = if active { BtnKind::Primary } else { BtnKind::Default };
                                if antd_button_sized(ui, &lbl, None, kind, 22.0, 11.0, 6.0, dark).clicked() {
                                    self.active_hit_layer_idx = Some(*lidx);
                                    if let Some(first_pos) = self.hits.iter().position(|h| h.layer_idx == *lidx) {
                                        self.active_hit_pos = first_pos;
                                    }
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }

                    if self.active_hit_pos >= self.hits.len() {
                        self.active_hit_pos = 0;
                    }
                    let current = self.hits[self.active_hit_pos].clone();
                    self.active_hit_layer_idx = Some(current.layer_idx);
                    self.canvas.selected_feature = Some((current.layer_idx, current.feature_idx));

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} · #{}", current.layer_name, current.feature_idx + 1))
                                .strong()
                                .size(11.5)
                                .color(current.color),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled_ui(self.hits.len() > 1, |ui| {
                                    antd_button_sized(ui, "下一页 >", None, BtnKind::Default, 22.0, 11.0, 6.0, dark)
                                })
                                .inner
                                .clicked()
                            {
                                self.active_hit_pos = (self.active_hit_pos + 1) % self.hits.len();
                                self.active_hit_layer_idx = Some(self.hits[self.active_hit_pos].layer_idx);
                            }
                            ui.label(
                                RichText::new(format!("{} / {}", self.active_hit_pos + 1, self.hits.len()))
                                    .size(11.5)
                                    .color(pal.text_muted),
                            );
                            if ui
                                .add_enabled_ui(self.hits.len() > 1, |ui| {
                                    antd_button_sized(ui, "< 上一页", None, BtnKind::Default, 22.0, 11.0, 6.0, dark)
                                })
                                .inner
                                .clicked()
                            {
                                self.active_hit_pos = (self.active_hit_pos + self.hits.len() - 1) % self.hits.len();
                                self.active_hit_layer_idx = Some(self.hits[self.active_hit_pos].layer_idx);
                            }
                        });
                    });
                    ui.separator();

                    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        egui::Grid::new("vp_attr_grid")
                            .num_columns(2)
                            .striped(true)
                            .spacing([8.0, 4.0])
                            .show(ui, |ui| {
                                for field in &current.fields {
                                    let val_str = format_attr(current.properties.get(field));
                                    ui.label(RichText::new(field).strong().size(11.5).color(pal.text_muted));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(val_str)
                                                .font(FontId::monospace(11.0))
                                                .color(pal.text),
                                        )
                                        .wrap(),
                                    );
                                    ui.end_row();
                                }
                            });
                    });
                });
        }

        // ---- Center Panel: Unified Toolbar + Full-Dataset GPU Map Canvas ----
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.surface).inner_margin(egui::Margin::same(6)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new(&self.status).size(11.5).color(pal.text_muted));
                    ui.label(RichText::new("左键拖拽漫游 · 滚轮缩放 · 点击查询属性").size(11.0).color(pal.text_muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if antd_button(ui, "全图", Some(Icon::Maximize), BtnKind::Default, dark)
                            .on_hover_text("缩放至所有可见图层")
                            .clicked()
                            && !self.map_layers.is_empty()
                        {
                            self.canvas.fit_layers(&self.map_layers, est_viewport);
                        }
                        if antd_button(ui, "−", None, BtnKind::Default, dark)
                            .on_hover_text("缩小一级")
                            .clicked()
                        {
                            self.canvas.scale = (self.canvas.scale * 0.5).clamp(1e-6, 1e8);
                        }
                        if antd_button(ui, "+", None, BtnKind::Default, dark)
                            .on_hover_text("放大一级")
                            .clicked()
                        {
                            self.canvas.scale = (self.canvas.scale * 2.0).clamp(1e-6, 1e8);
                        }
                        let bm_lbl = selected_basemap.clone();
                        antd_select(ui, "vp_basemap_cb", &bm_lbl, 128.0, dark, |ui| {
                            ui.selectable_value(selected_basemap, "无底图".into(), "无底图");
                            for (name, _, _) in basemap_options {
                                ui.selectable_value(selected_basemap, name.clone(), name);
                            }
                        });
                    });
                });
                ui.add_space(4.0);

                let map_h = (ui.available_height() - 6.0).max(260.0);
                let prev_selected = self.canvas.selected_feature;
                render_map_canvas_with_basemap(
                    ui,
                    &mut self.canvas,
                    &self.map_layers,
                    map_h,
                    basemap_spec,
                    tile_cache,
                    rt,
                );

                if self.canvas.tool_mode == MapToolMode::Select
                    && self.canvas.selected_feature != prev_selected
                {
                    if let Some([wx, wy]) = self.canvas.hover_world {
                        let tol = (10.0 / self.canvas.scale.max(1e-9)).max(1e-6);
                        let found = find_hits_across_layers(&self.layers, &self.map_layers, wx, wy, tol);
                        if !found.is_empty() {
                            self.active_hit_layer_idx = Some(found[0].layer_idx);
                            self.active_hit_pos = 0;
                            self.hits = found;
                            self.identify_open = true;
                        } else if let Some((li, fi)) = self.canvas.selected_feature {
                            if let (Some(meta), Some(ml)) = (self.layers.get(li), self.map_layers.get(li)) {
                                let props = ml.properties.get(fi).cloned().unwrap_or_default();
                                let fields = if !meta.field_names.is_empty() {
                                    meta.field_names.clone()
                                } else {
                                    props.keys().cloned().collect()
                                };
                                self.hits = vec![IdentifyHit {
                                    layer_idx: li,
                                    layer_name: meta.layer_name.clone(),
                                    color: meta.color,
                                    feature_idx: fi,
                                    fields,
                                    properties: props,
                                }];
                                self.active_hit_layer_idx = Some(li);
                                self.active_hit_pos = 0;
                                self.identify_open = true;
                            }
                        }
                    }
                }
            });
    }
}
