//! Native GPU-accelerated 2D vector map canvas (zero WebView2 / Leaflet).
//!
//! Renders GeoJSON geometries directly via `egui::Painter` / `wgpu`:
//! - Smooth pan & wheel-zoom anchored at cursor
//! - Fit-to-extent button
//! - Points, LineStrings, Polygons, Multi*, GeometryCollection
//! - Live world coordinate readout & Haversine distance measurement mode

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use serde_json::Value;

use crate::theme::{BRAND_EMERALD, BRAND_SKY};

#[derive(Debug, Clone)]
pub struct MapLayer {
    pub name: String,
    pub geometries: Vec<Value>,
    pub color: Color32,
    pub visible: bool,
}

#[derive(Debug, Clone)]
pub struct MapCanvasState {
    pub center_x: f64,
    pub center_y: f64,
    pub scale: f64, // screen pixels per world unit
    pub measure_mode: bool,
    pub measure_pts: Vec<[f64; 2]>,
    pub hover_world: Option<[f64; 2]>,
}

impl Default for MapCanvasState {
    fn default() -> Self {
        Self {
            center_x: 116.4,
            center_y: 39.9,
            scale: 40.0,
            measure_mode: false,
            measure_pts: Vec::new(),
            hover_world: None,
        }
    }
}

impl MapCanvasState {
    pub fn fit_layers(&mut self, layers: &[MapLayer], viewport: Vec2) {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;

        for layer in layers {
            if !layer.visible {
                continue;
            }
            for geom in &layer.geometries {
                expand_geom_bbox(geom, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
            }
        }
        if !min_x.is_finite() || !max_x.is_finite() {
            return;
        }
        self.center_x = 0.5 * (min_x + max_x);
        self.center_y = 0.5 * (min_y + max_y);
        let dx = (max_x - min_x).max(1e-6);
        let dy = (max_y - min_y).max(1e-6);
        let sx = (viewport.x as f64 * 0.82) / dx;
        let sy = (viewport.y as f64 * 0.82) / dy;
        self.scale = sx.min(sy).clamp(1e-6, 1e8);
    }

    #[inline]
    fn to_screen(&self, rect: Rect, wx: f64, wy: f64) -> Pos2 {
        let cx = rect.center().x as f64;
        let cy = rect.center().y as f64;
        Pos2::new(
            (cx + (wx - self.center_x) * self.scale) as f32,
            (cy - (wy - self.center_y) * self.scale) as f32,
        )
    }

    #[inline]
    fn to_world(&self, rect: Rect, p: Pos2) -> [f64; 2] {
        let cx = rect.center().x as f64;
        let cy = rect.center().y as f64;
        [
            self.center_x + (p.x as f64 - cx) / self.scale,
            self.center_y - (p.y as f64 - cy) / self.scale,
        ]
    }
}

fn expand_coords_bbox(val: &Value, min_x: &mut f64, min_y: &mut f64, max_x: &mut f64, max_y: &mut f64) {
    let Some(arr) = val.as_array() else { return };
    if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
        let x = arr[0].as_f64().unwrap_or(0.0);
        let y = arr[1].as_f64().unwrap_or(0.0);
        if x.is_finite() && y.is_finite() {
            if x < *min_x { *min_x = x; }
            if y < *min_y { *min_y = y; }
            if x > *max_x { *max_x = x; }
            if y > *max_y { *max_y = y; }
        }
        return;
    }
    for child in arr {
        expand_coords_bbox(child, min_x, min_y, max_x, max_y);
    }
}

fn expand_geom_bbox(geom: &Value, min_x: &mut f64, min_y: &mut f64, max_x: &mut f64, max_y: &mut f64) {
    if let Some(coords) = geom.get("coordinates") {
        expand_coords_bbox(coords, min_x, min_y, max_x, max_y);
    }
    if let Some(Value::Array(geoms)) = geom.get("geometries") {
        for g in geoms {
            expand_geom_bbox(g, min_x, min_y, max_x, max_y);
        }
    }
}

fn haversine_km(a: [f64; 2], b: [f64; 2]) -> f64 {
    let r = 6371.0_f64;
    let dlat = (b[1] - a[1]).to_radians();
    let dlon = (b[0] - a[0]).to_radians();
    let lat1 = a[1].to_radians();
    let lat2 = b[1].to_radians();
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

fn draw_geom(
    painter: &egui::Painter,
    state: &MapCanvasState,
    rect: Rect,
    geom: &Value,
    color: Color32,
) {
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match gtype {
        "Point" => {
            if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if arr.len() >= 2 {
                    if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                        let p = state.to_screen(rect, x, y);
                        if rect.expand(8.0).contains(p) {
                            painter.circle_filled(p, 4.0, color);
                            painter.circle_stroke(p, 4.0, Stroke::new(1.2_f32, Color32::WHITE));
                        }
                    }
                }
            }
        }
        "MultiPoint" => {
            if let Some(pts) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for pt in pts {
                    if let Some(arr) = pt.as_array() {
                        if let (Some(x), Some(y)) = (arr.first().and_then(|v| v.as_f64()), arr.get(1).and_then(|v| v.as_f64())) {
                            let p = state.to_screen(rect, x, y);
                            if rect.expand(8.0).contains(p) {
                                painter.circle_filled(p, 3.5, color);
                            }
                        }
                    }
                }
            }
        }
        "LineString" => {
            draw_ring(painter, state, rect, geom.get("coordinates"), Stroke::new(1.8_f32, color), None);
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for line in lines {
                    draw_ring(painter, state, rect, Some(line), Stroke::new(1.8_f32, color), None);
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 65);
                if let Some(outer) = rings.first() {
                    draw_ring(painter, state, rect, Some(outer), Stroke::new(1.5_f32, color), Some(fill));
                }
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 65);
                for poly in polys {
                    if let Some(outer) = poly.as_array().and_then(|r| r.first()) {
                        draw_ring(painter, state, rect, Some(outer), Stroke::new(1.5_f32, color), Some(fill));
                    }
                }
            }
        }
        "GeometryCollection" => {
            if let Some(Value::Array(geoms)) = geom.get("geometries") {
                for g in geoms {
                    draw_geom(painter, state, rect, g, color);
                }
            }
        }
        _ => {}
    }
}

fn draw_ring(
    painter: &egui::Painter,
    state: &MapCanvasState,
    rect: Rect,
    coords: Option<&Value>,
    stroke: Stroke,
    fill: Option<Color32>,
) {
    let Some(arr) = coords.and_then(|v| v.as_array()) else { return };
    if arr.len() < 2 {
        return;
    }
    let mut pts: Vec<Pos2> = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(c) = item.as_array() {
            if let (Some(x), Some(y)) = (c.first().and_then(|v| v.as_f64()), c.get(1).and_then(|v| v.as_f64())) {
                pts.push(state.to_screen(rect, x, y));
            }
        }
    }
    if pts.len() < 2 {
        return;
    }
    if let Some(fill_color) = fill {
        if pts.len() >= 3 {
            painter.add(egui::Shape::convex_polygon(pts.clone(), fill_color, stroke));
            return;
        }
    }
    painter.add(egui::Shape::line(pts, stroke));
}

pub fn render_map_canvas(ui: &mut egui::Ui, state: &mut MapCanvasState, layers: &[MapLayer], height: f32) {
    let desired = Vec2::new(ui.available_width(), height.max(180.0));
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    // Subtle map background & grid
    let bg = if ui.visuals().dark_mode {
        Color32::from_rgb(13, 21, 38)
    } else {
        Color32::from_rgb(241, 247, 252)
    };
    let grid_color = if ui.visuals().dark_mode {
        Color32::from_rgba_unmultiplied(148, 163, 184, 24)
    } else {
        Color32::from_rgba_unmultiplied(2, 132, 199, 28)
    };
    painter.rect_filled(rect, 8.0, bg);
    let step = 48.0_f32;
    let mut x = rect.left();
    while x < rect.right() {
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0_f32, grid_color));
        x += step;
    }
    let mut y = rect.top();
    while y < rect.bottom() {
        painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0_f32, grid_color));
        y += step;
    }

    // Pan & wheel zoom
    if response.dragged() && !state.measure_mode {
        let delta = response.drag_delta();
        state.center_x -= delta.x as f64 / state.scale;
        state.center_y += delta.y as f64 / state.scale;
    }
    if let Some(hover) = response.hover_pos() {
        let world = state.to_world(rect, hover);
        state.hover_world = Some(world);
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            let factor = (1.0 + (scroll as f64 * 0.0025)).clamp(0.7, 1.4);
            state.scale = (state.scale * factor).clamp(1e-6, 1e8);
            let after = state.to_world(rect, hover);
            state.center_x += world[0] - after[0];
            state.center_y += world[1] - after[1];
        }
        if state.measure_mode && response.clicked() {
            state.measure_pts.push(world);
        }
    }

    // Render all visible vector layers
    for layer in layers {
        if !layer.visible {
            continue;
        }
        for geom in &layer.geometries {
            draw_geom(&painter, state, rect, geom, layer.color);
        }
    }

    // Measurement overlay
    if state.measure_pts.len() >= 2 {
        let screen_pts: Vec<Pos2> = state
            .measure_pts
            .iter()
            .map(|p| state.to_screen(rect, p[0], p[1]))
            .collect();
        painter.add(egui::Shape::line(screen_pts, Stroke::new(2.0_f32, BRAND_EMERALD)));
    }
    for pt in &state.measure_pts {
        painter.circle_filled(state.to_screen(rect, pt[0], pt[1]), 4.5, BRAND_EMERALD);
    }

    // HUD overlay
    let mut hud = String::new();
    if let Some([lx, ly]) = state.hover_world {
        hud.push_str(&format!("{lx:.5}, {ly:.5}"));
    }
    if state.measure_pts.len() >= 2 {
        let mut total_km = 0.0;
        for w in state.measure_pts.windows(2) {
            total_km += haversine_km(w[0], w[1]);
        }
        hud.push_str(&format!("  |  测量总距: {total_km:.3} km"));
    }
    if !hud.is_empty() {
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.bottom() - 28.0), Vec2::new(290.0, 22.0)),
            4.0,
            Color32::from_rgba_unmultiplied(15, 23, 42, 185),
        );
        painter.text(
            Pos2::new(rect.left() + 14.0, rect.bottom() - 17.0),
            egui::Align2::LEFT_CENTER,
            hud,
            egui::FontId::monospace(11.0),
            Color32::WHITE,
        );
    }

    painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(BRAND_SKY.r(), BRAND_SKY.g(), BRAND_SKY.b(), 80)), egui::StrokeKind::Inside);
}
