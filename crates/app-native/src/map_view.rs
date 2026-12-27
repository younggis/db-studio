//! Native GPU-accelerated 2D vector map canvas (zero WebView2 / Leaflet).
//!
//! Renders GeoJSON geometries directly via `egui::Painter` / `wgpu`:
//! - Smooth pan & wheel-zoom anchored at cursor
//! - Fit-to-extent & fit-to-geometry helpers
//! - Points, LineStrings, Polygons, Multi*, GeometryCollection
//! - Per-feature thematic colors & radial heatmap mode
//! - Click-to-pick feature selection & amber highlight
//! - Live world coordinate readout, Haversine distance & geodesic/planar area measurement

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use gis_core::strtree::{BBox, StrTree};
use serde_json::{Map, Value};

use crate::gpu_map::{
    self, color_to_rgba_f32, push_f32, push_u32, GpuLayerData, GpuMapCallback, GpuMapLayerEntry,
};
use crate::theme::BRAND_SKY;

type TileKey = (String, u32, u32, u32);
type TileResult = (TileKey, Result<(usize, usize, Vec<u8>), String>);

pub struct TileCache {
    textures: BTreeMap<TileKey, egui::TextureHandle>,
    inflight: BTreeSet<TileKey>,
    failed: BTreeSet<TileKey>,
    tx: Sender<TileResult>,
    rx: Receiver<TileResult>,
}

impl Default for TileCache {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            textures: BTreeMap::new(),
            inflight: BTreeSet::new(),
            failed: BTreeSet::new(),
            tx,
            rx,
        }
    }
}

impl TileCache {
    pub fn poll_uploads(&mut self, ctx: &egui::Context) {
        let mut uploaded = false;
        while let Ok((key, res)) = self.rx.try_recv() {
            self.inflight.remove(&key);
            match res {
                Ok((w, h, rgba)) => {
                    if self.textures.len() >= 160 {
                        if let Some(first_k) = self.textures.keys().next().cloned() {
                            self.textures.remove(&first_k);
                        }
                    }
                    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    let name = format!("xyz_{}_{}_{}", key.1, key.2, key.3);
                    let handle = ctx.load_texture(name, img, egui::TextureOptions::LINEAR);
                    self.textures.insert(key, handle);
                    uploaded = true;
                }
                Err(_) => {
                    self.failed.insert(key);
                }
            }
        }
        if uploaded {
            ctx.request_repaint();
        }
    }

    fn request_tile(&mut self, key: TileKey, url: String, rt: &tokio::runtime::Runtime) {
        if self.textures.contains_key(&key) || self.inflight.contains(&key) || self.failed.contains(&key) {
            return;
        }
        self.inflight.insert(key.clone());
        let tx = self.tx.clone();
        rt.spawn(async move {
            let client = reqwest::Client::builder()
                .user_agent("DB-Studio-Next/0.1")
                .timeout(std::time::Duration::from_secs(8))
                .build();
            let res = match client {
                Ok(c) => match c.get(&url).send().await {
                    Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                        Ok(bytes) => match image::load_from_memory(&bytes) {
                            Ok(dyn_img) => {
                                let rgba = dyn_img.to_rgba8();
                                Ok((rgba.width() as usize, rgba.height() as usize, rgba.into_raw()))
                            }
                            Err(e) => Err(e.to_string()),
                        },
                        Err(e) => Err(e.to_string()),
                    },
                    Ok(resp) => Err(format!("HTTP {}", resp.status())),
                    Err(e) => Err(e.to_string()),
                },
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send((key, res));
        });
    }
}

fn lon_lat_to_tile_f(lon: f64, lat: f64, z: u32) -> (f64, f64) {
    let n = (1u64 << z) as f64;
    let lat_clamped = lat.clamp(-85.05112878, 85.05112878).to_radians();
    let x = (lon + 180.0) / 360.0 * n;
    let y = (1.0 - (lat_clamped.tan() + 1.0 / lat_clamped.cos()).ln() / std::f64::consts::PI) * 0.5 * n;
    (x, y)
}

fn tile_xy_to_lon_lat(x: u32, y: u32, z: u32) -> (f64, f64) {
    let n = (1u64 << z) as f64;
    let lon = x as f64 / n * 360.0 - 180.0;
    let lat_rad = (std::f64::consts::PI * (1.0 - 2.0 * y as f64 / n)).sinh().atan();
    (lon, lat_rad.to_degrees())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapToolMode {
    #[default]
    Select,
    Distance,
    Area,
}

#[derive(Debug, Clone)]
pub struct MapLayer {
    #[allow(dead_code)]
    pub name: String,
    pub geometries: Vec<Value>,
    pub properties: Vec<Map<String, Value>>,
    pub feature_colors: Vec<Color32>,
    pub heatmap: bool,
    pub color: Color32,
    pub visible: bool,
}

#[derive(Debug, Clone)]
struct CachedPolygon {
    outer: Vec<[f64; 2]>,
    tris: Vec<[u32; 3]>,
    holes: Vec<Vec<[f64; 2]>>,
    bbox: [f64; 4],
}

#[derive(Debug, Clone)]
enum CachedPart {
    Point([f64; 2]),
    Line { pts: Vec<[f64; 2]>, bbox: [f64; 4] },
    Polygon(CachedPolygon),
}

#[derive(Debug, Clone)]
struct CachedFeature {
    parts: Vec<CachedPart>,
    heat_pts: Vec<[f64; 2]>,
    bbox: [f64; 4],
}

#[derive(Debug, Clone)]
struct CachedLayer {
    fingerprint: u64,
    features: Vec<CachedFeature>,
    spatial_index: StrTree,
    gpu_data: Arc<GpuLayerData>,
}

#[derive(Debug, Clone)]
pub struct MapCanvasState {
    pub center_x: f64,
    pub center_y: f64,
    pub scale: f64, // screen pixels per world unit
    pub tool_mode: MapToolMode,
    pub measure_pts: Vec<[f64; 2]>,
    pub measurement_finished: bool,
    pub hover_world: Option<[f64; 2]>,
    pub selected_feature: Option<(usize, usize)>, // (layer_idx, feature_idx)
    layer_cache: BTreeMap<usize, CachedLayer>,
}

impl Default for MapCanvasState {
    fn default() -> Self {
        Self {
            center_x: 116.4,
            center_y: 39.9,
            scale: 40.0,
            tool_mode: MapToolMode::Select,
            measure_pts: Vec::new(),
            measurement_finished: false,
            hover_world: None,
            selected_feature: None,
            layer_cache: BTreeMap::new(),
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

    pub fn fit_geometry(&mut self, geom: &Value, viewport: Vec2) {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        expand_geom_bbox(geom, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
        if !min_x.is_finite() || !max_x.is_finite() {
            return;
        }
        self.center_x = 0.5 * (min_x + max_x);
        self.center_y = 0.5 * (min_y + max_y);
        let dx = max_x - min_x;
        let dy = max_y - min_y;
        if dx < 1e-7 && dy < 1e-7 {
            self.scale = self.scale.max(4_000.0).clamp(1e-6, 1e8);
        } else {
            let sx = (viewport.x as f64 * 0.65) / dx.max(1e-6);
            let sy = (viewport.y as f64 * 0.65) / dy.max(1e-6);
            self.scale = sx.min(sy).clamp(1e-6, 1e8);
        }
    }

    pub fn fit_bounds(&mut self, bounds: [f64; 4], viewport: Vec2) {
        let [min_x, min_y, max_x, max_y] = bounds;
        if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
            return;
        }
        self.center_x = 0.5 * (min_x + max_x);
        self.center_y = 0.5 * (min_y + max_y);
        let dx = (max_x - min_x).abs().max(1e-6);
        let dy = (max_y - min_y).abs().max(1e-6);
        let sx = (viewport.x.max(64.0) as f64 * 0.84) / dx;
        let sy = (viewport.y.max(64.0) as f64 * 0.84) / dy;
        self.scale = sx.min(sy).clamp(1e-6, 1e8);
    }

    #[allow(dead_code)]
    pub fn invalidate_layer_cache(&mut self) {
        self.layer_cache.clear();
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

/// Computes polygon area using local equirectangular projection (m²) for WGS84-like coords,
/// or planar Shoelace units² for projected coordinates.
fn polygon_area(pts: &[[f64; 2]]) -> (f64, bool) {
    if pts.len() < 3 {
        return (0.0, true);
    }
    let is_geo = pts.iter().all(|p| p[0].abs() <= 180.0 && p[1].abs() <= 90.0);
    if is_geo {
        let mean_lat = pts.iter().map(|p| p[1]).sum::<f64>() / pts.len() as f64;
        let m_per_deg_lat = 110_574.0_f64;
        let m_per_deg_lon = 111_320.0_f64 * mean_lat.to_radians().cos();
        let mut sum = 0.0_f64;
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            let x1 = a[0] * m_per_deg_lon;
            let y1 = a[1] * m_per_deg_lat;
            let x2 = b[0] * m_per_deg_lon;
            let y2 = b[1] * m_per_deg_lat;
            sum += x1 * y2 - x2 * y1;
        }
        (0.5 * sum.abs(), true)
    } else {
        let mut sum = 0.0_f64;
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            sum += a[0] * b[1] - b[0] * a[1];
        }
        (0.5 * sum.abs(), false)
    }
}

fn dist_point_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn dist_to_polyline(pts: &[Pos2], click: Pos2) -> f32 {
    let mut best = f32::INFINITY;
    for w in pts.windows(2) {
        let d = dist_point_to_segment(click, w[0], w[1]);
        if d < best {
            best = d;
        }
    }
    best
}

fn point_in_polygon(pts: &[Pos2], p: Pos2) -> bool {
    if pts.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let xi = pts[i].x;
        let yi = pts[i].y;
        let xj = pts[j].x;
        let yj = pts[j].y;
        let intersect = ((yi > p.y) != (yj > p.y))
            && (p.x < (xj - xi) * (p.y - yi) / (yj - yi + 1e-6) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn clean_screen_pts(pts: &[Pos2], closed: bool, min_dist_sq: f32) -> Vec<Pos2> {
    let mut out: Vec<Pos2> = Vec::with_capacity(pts.len());
    for &p in pts {
        if !p.x.is_finite() || !p.y.is_finite() {
            continue;
        }
        if let Some(&last) = out.last() {
            if (p - last).length_sq() < min_dist_sq {
                continue;
            }
        }
        out.push(p);
    }
    if closed {
        while out.len() > 2 && (out[out.len() - 1] - out[0]).length_sq() < min_dist_sq {
            out.pop();
        }
    }
    out
}

#[inline]
fn cross_2d(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

#[inline]
fn point_in_tri_strict(p: Pos2, a: Pos2, b: Pos2, c: Pos2) -> bool {
    let c1 = cross_2d(a, b, p);
    let c2 = cross_2d(b, c, p);
    let c3 = cross_2d(c, a, p);
    // Use a tiny negative tolerance so interior points are always caught while
    // vertices touching an adjacent boundary edge do not falsely block valid ears.
    c1 > 1e-6 && c2 > 1e-6 && c3 > 1e-6
}

/// Fast pure-Rust ear-clipping triangulator for arbitrary concave polygons.
/// Uses:
/// 1. O(n) convexity fast-path (fan triangulation).
/// 2. Uniform 2D spatial grid indexing active vertices when `n > 64` + ear AABB
///    fast-rejection, dropping large GIS rings from O(n^3) to near-linear time
///    with 100% exact original vertices.
pub(crate) fn triangulate_ear_clip(pts: &[Pos2]) -> Vec<[u32; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    // Compute signed area to orient indices positively (CCW in screen coords)
    let mut area2 = 0.0_f64;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        area2 += (a.x as f64) * (b.y as f64) - (b.x as f64) * (a.y as f64);
    }
    let indices: Vec<usize> = if area2 >= 0.0 {
        (0..n).collect()
    } else {
        (0..n).rev().collect()
    };

    // Strip consecutive duplicate vertices from the working index list so zero-length
    // edges cannot poison ear tests (original `pts` array indices remain untouched).
    let mut cleaned: Vec<usize> = Vec::with_capacity(n);
    for idx in indices {
        if let Some(&prev_idx) = cleaned.last() {
            if (pts[idx] - pts[prev_idx]).length_sq() <= 1e-8 {
                continue;
            }
        }
        cleaned.push(idx);
    }
    while cleaned.len() > 2 && (pts[cleaned[cleaned.len() - 1]] - pts[cleaned[0]]).length_sq() <= 1e-8 {
        cleaned.pop();
    }
    let mut indices = cleaned;
    if indices.len() < 3 {
        return Vec::new();
    }
    if indices.len() == 3 {
        return vec![[indices[0] as u32, indices[1] as u32, indices[2] as u32]];
    }

    // Remove near-collinear interior vertices from the working list (zero-area ears)
    // so they cannot block valid ears or trigger the degenerate fallback.
    let mut changed = true;
    while changed && indices.len() > 3 {
        changed = false;
        let m = indices.len();
        let mut next = Vec::with_capacity(m);
        for i in 0..m {
            let ia = indices[(i + m - 1) % m];
            let ib = indices[i];
            let ic = indices[(i + 1) % m];
            let a = pts[ia];
            let b = pts[ib];
            let c = pts[ic];
            let ab = b - a;
            let bc = c - b;
            let cr = cross_2d(a, b, c).abs();
            let scale_len = ab.length() * bc.length();
            if cr <= 1e-5 * scale_len.max(1.0) && ab.dot(bc) >= 0.0 {
                changed = true;
                continue;
            }
            next.push(ib);
        }
        if next.len() >= 3 && next.len() < indices.len() {
            indices = next;
        } else {
            break;
        }
    }
    let m0 = indices.len();
    if m0 < 3 {
        return Vec::new();
    }
    if m0 == 3 {
        return vec![[indices[0] as u32, indices[1] as u32, indices[2] as u32]];
    }

    // Fast-path: convex polygon -> O(n) fan triangulation.
    let mut is_convex = true;
    for i in 0..m0 {
        let a = pts[indices[(i + m0 - 1) % m0]];
        let b = pts[indices[i]];
        let c = pts[indices[(i + 1) % m0]];
        if cross_2d(a, b, c) < -1e-6 {
            is_convex = false;
            break;
        }
    }
    if is_convex {
        let mut tris = Vec::with_capacity(m0 - 2);
        let root = indices[0] as u32;
        for i in 1..(m0 - 1) {
            tris.push([root, indices[i] as u32, indices[i + 1] as u32]);
        }
        return tris;
    }

    // Track which original vertices are still alive so spatial grid queries stay O(1).
    let mut alive = vec![true; n];
    // Optional uniform 2D spatial grid for large polygons (n > 64).
    let use_grid = n > 64;
    let (grid_dim, min_x, min_y, inv_w, inv_h, grid): (usize, f32, f32, f32, f32, Vec<Vec<usize>>) =
        if use_grid {
            let mut x0 = f32::INFINITY;
            let mut y0 = f32::INFINITY;
            let mut x1 = f32::NEG_INFINITY;
            let mut y1 = f32::NEG_INFINITY;
            for &p in pts {
                if p.x < x0 { x0 = p.x; }
                if p.y < y0 { y0 = p.y; }
                if p.x > x1 { x1 = p.x; }
                if p.y > y1 { y1 = p.y; }
            }
            let dim = ((n as f32).sqrt().round() as usize).clamp(8, 64);
            let span_x = (x1 - x0).max(1e-6);
            let span_y = (y1 - y0).max(1e-6);
            let iw = dim as f32 / span_x;
            let ih = dim as f32 / span_y;
            let mut cells = vec![Vec::<usize>::new(); dim * dim];
            for &idx in &indices {
                let p = pts[idx];
                let cx = ((p.x - x0) * iw).floor().clamp(0.0, (dim - 1) as f32) as usize;
                let cy = ((p.y - y0) * ih).floor().clamp(0.0, (dim - 1) as f32) as usize;
                cells[cy * dim + cx].push(idx);
            }
            (dim, x0, y0, iw, ih, cells)
        } else {
            (0, 0.0, 0.0, 0.0, 0.0, Vec::new())
        };

    let mut tris = Vec::with_capacity(n - 2);
    let max_guard = n.saturating_mul(2) + 8;
    let mut guard = 0usize;
    let mut start = 0usize;

    while indices.len() > 3 && guard < max_guard {
        guard += 1;
        let m = indices.len();
        let mut clipped = false;
        let base_i = start % m;
        for step in 0..m {
            let i = (base_i + step) % m;
            let ia = indices[(i + m - 1) % m];
            let ib = indices[i];
            let ic = indices[(i + 1) % m];
            let a = pts[ia];
            let b = pts[ib];
            let c = pts[ic];
            if cross_2d(a, b, c) <= 1e-6 {
                continue;
            }
            let ear_min_x = a.x.min(b.x).min(c.x);
            let ear_max_x = a.x.max(b.x).max(c.x);
            let ear_min_y = a.y.min(b.y).min(c.y);
            let ear_max_y = a.y.max(b.y).max(c.y);

            let mut has_inside = false;
            if use_grid {
                let cx0 = ((ear_min_x - min_x) * inv_w).floor().clamp(0.0, (grid_dim - 1) as f32) as usize;
                let cx1 = ((ear_max_x - min_x) * inv_w).floor().clamp(0.0, (grid_dim - 1) as f32) as usize;
                let cy0 = ((ear_min_y - min_y) * inv_h).floor().clamp(0.0, (grid_dim - 1) as f32) as usize;
                let cy1 = ((ear_max_y - min_y) * inv_h).floor().clamp(0.0, (grid_dim - 1) as f32) as usize;
                'grid_check: for cy in cy0..=cy1 {
                    let row = cy * grid_dim;
                    for cx in cx0..=cx1 {
                        for &ip in &grid[row + cx] {
                            if !alive[ip] || ip == ia || ip == ib || ip == ic {
                                continue;
                            }
                            let p = pts[ip];
                            if p.x < ear_min_x || p.x > ear_max_x || p.y < ear_min_y || p.y > ear_max_y {
                                continue;
                            }
                            if point_in_tri_strict(p, a, b, c) {
                                has_inside = true;
                                break 'grid_check;
                            }
                        }
                    }
                }
            } else {
                for &ip in &indices {
                    if ip == ia || ip == ib || ip == ic {
                        continue;
                    }
                    let p = pts[ip];
                    if p.x < ear_min_x || p.x > ear_max_x || p.y < ear_min_y || p.y > ear_max_y {
                        continue;
                    }
                    if point_in_tri_strict(p, a, b, c) {
                        has_inside = true;
                        break;
                    }
                }
            }
            if !has_inside {
                tris.push([ia as u32, ib as u32, ic as u32]);
                alive[ib] = false;
                indices.remove(i);
                start = i;
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Degenerate / self-intersecting ring fallback: remove the sharpest convex or collinear vertex
            let mut best_i = 0usize;
            let mut best_cross = f32::NEG_INFINITY;
            for i in 0..m {
                let ia = indices[(i + m - 1) % m];
                let ib = indices[i];
                let ic = indices[(i + 1) % m];
                let cr = cross_2d(pts[ia], pts[ib], pts[ic]);
                if cr > best_cross {
                    best_cross = cr;
                    best_i = i;
                }
            }
            let ia = indices[(best_i + m - 1) % m];
            let ib = indices[best_i];
            let ic = indices[(best_i + 1) % m];
            if best_cross > 1e-6 {
                tris.push([ia as u32, ib as u32, ic as u32]);
            }
            alive[ib] = false;
            indices.remove(best_i);
            start = best_i;
        }
    }
    if indices.len() == 3 {
        tris.push([indices[0] as u32, indices[1] as u32, indices[2] as u32]);
    }
    tris
}

fn draw_segments_spike_free(painter: &egui::Painter, pts: &[Pos2], closed: bool, stroke: Stroke) {
    if pts.len() < 2 {
        return;
    }
    for w in pts.windows(2) {
        painter.line_segment([w[0], w[1]], stroke);
    }
    if closed && pts.len() >= 3 {
        painter.line_segment([pts[pts.len() - 1], pts[0]], stroke);
    }
}

fn draw_dashed_segments(painter: &egui::Painter, pts: &[Pos2], closed: bool, stroke: Stroke) {
    if pts.len() < 2 {
        return;
    }
    let draw_edge = |start: Pos2, end: Pos2| {
        let delta = end - start;
        let length = delta.length();
        if length <= f32::EPSILON {
            return;
        }
        let direction = delta / length;
        let mut offset = 0.0;
        while offset < length {
            let dash_end = (offset + 6.0).min(length);
            painter.line_segment([start + direction * offset, start + direction * dash_end], stroke);
            offset += 10.0;
        }
    };
    for pair in pts.windows(2) {
        draw_edge(pair[0], pair[1]);
    }
    if closed && pts.len() >= 3 {
        draw_edge(pts[pts.len() - 1], pts[0]);
    }
}

pub fn measurement_value_text(state: &MapCanvasState) -> Option<String> {
    match state.tool_mode {
        MapToolMode::Distance if state.measure_pts.len() >= 2 => {
            let total_km = state.measure_pts.windows(2).map(|w| haversine_km(w[0], w[1])).sum::<f64>();
            Some(if total_km < 1.0 {
                format!("{:.1} m", total_km * 1000.0)
            } else {
                format!("{total_km:.3} km")
            })
        }
        MapToolMode::Area if state.measure_pts.len() >= 3 => {
            let (area, is_geo) = polygon_area(&state.measure_pts);
            Some(if is_geo {
                if area >= 1_000_000.0 {
                    format!("{:.3} km²", area / 1_000_000.0)
                } else {
                    format!("{area:.1} m²")
                }
            } else {
                format!("{area:.2} u²")
            })
        }
        _ => None,
    }
}

#[allow(dead_code)]
pub fn render_map_canvas(ui: &mut egui::Ui, state: &mut MapCanvasState, layers: &[MapLayer], height: f32) {
    render_map_canvas_inner(ui, state, layers, height, None);
}

/// Rendering spec for a configured basemap layer (name already resolved by caller).
#[derive(Debug, Clone, Copy)]
pub struct BasemapSpec<'a> {
    pub url_template: &'a str,
    /// Comma-separated subdomain list for `{s}` placeholders; empty falls back to a/b/c.
    pub subdomains: &'a str,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub opacity: f32,
}

pub fn render_map_canvas_with_basemap(
    ui: &mut egui::Ui,
    state: &mut MapCanvasState,
    layers: &[MapLayer],
    height: f32,
    basemap: Option<BasemapSpec<'_>>,
    tile_cache: &mut TileCache,
    rt: &tokio::runtime::Runtime,
) {
    render_map_canvas_inner(ui, state, layers, height, basemap.map(|s| (s, tile_cache, rt)));
}

#[inline]
fn fnv_update(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn hash_geom_summary(geom: &Value, hash: &mut u64) {
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    fnv_update(hash, gtype.as_bytes());
    if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
        fnv_update(hash, &arr.len().to_le_bytes());
        if let Some(first) = arr.first() {
            if let Some(f) = first.as_f64() {
                fnv_update(hash, &f.to_bits().to_le_bytes());
            } else if let Some(sub) = first.as_array() {
                fnv_update(hash, &sub.len().to_le_bytes());
                if let Some(v0) = sub.first().and_then(|v| v.as_f64()) {
                    fnv_update(hash, &v0.to_bits().to_le_bytes());
                }
            }
        }
        if let Some(last) = arr.last() {
            if let Some(f) = last.as_f64() {
                fnv_update(hash, &f.to_bits().to_le_bytes());
            }
        }
    }
    if let Some(Value::Array(geoms)) = geom.get("geometries") {
        fnv_update(hash, &geoms.len().to_le_bytes());
        if let Some(first) = geoms.first() {
            hash_geom_summary(first, hash);
        }
        if geoms.len() > 1 {
            if let Some(last) = geoms.last() {
                hash_geom_summary(last, hash);
            }
        }
    }
}

fn layer_fingerprint(layer: &MapLayer) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    fnv_update(&mut hash, layer.name.as_bytes());
    fnv_update(&mut hash, &layer.geometries.len().to_le_bytes());
    fnv_update(&mut hash, &layer.feature_colors.len().to_le_bytes());
    fnv_update(&mut hash, &layer.color.to_array());
    fnv_update(&mut hash, &[layer.heatmap as u8]);
    for c in &layer.feature_colors {
        fnv_update(&mut hash, &c.to_array());
    }
    for geom in &layer.geometries {
        hash_geom_summary(geom, &mut hash);
    }
    hash
}

#[inline]
fn empty_bbox() -> [f64; 4] {
    [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY]
}

#[inline]
fn expand_bbox_pt(bbox: &mut [f64; 4], x: f64, y: f64) {
    if x < bbox[0] { bbox[0] = x; }
    if y < bbox[1] { bbox[1] = y; }
    if x > bbox[2] { bbox[2] = x; }
    if y > bbox[3] { bbox[3] = y; }
}

#[inline]
fn expand_bbox_box(dst: &mut [f64; 4], src: &[f64; 4]) {
    if src[0].is_finite() && src[2].is_finite() {
        expand_bbox_pt(dst, src[0], src[1]);
        expand_bbox_pt(dst, src[2], src[3]);
    }
}

#[inline]
fn bbox_intersects(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

fn extract_world_ring(coords: Option<&Value>, closed: bool) -> (Vec<[f64; 2]>, [f64; 4]) {
    let Some(arr) = coords.and_then(|v| v.as_array()) else {
        return (Vec::new(), empty_bbox());
    };
    let mut pts = Vec::with_capacity(arr.len());
    let mut bbox = empty_bbox();
    for item in arr {
        if let Some(c) = item.as_array() {
            if let (Some(x), Some(y)) = (
                c.first().and_then(|v| v.as_f64()),
                c.get(1).and_then(|v| v.as_f64()),
            ) {
                if x.is_finite() && y.is_finite() {
                    pts.push([x, y]);
                    expand_bbox_pt(&mut bbox, x, y);
                }
            }
        }
    }
    if closed {
        while pts.len() > 2 && pts[pts.len() - 1] == pts[0] {
            pts.pop();
        }
    }
    (pts, bbox)
}

/// Triangulate a world-space ring normalized to `[-512, 512]` around its bbox
/// center so ear-clipping epsilons are completely scale-invariant across WGS84
/// degrees (`0.0001°`), Web Mercator meters (`1e7`), and local CAD coordinates.
/// Only executes once when the layer changes (never per frame).
fn triangulate_world_ring(outer: &[[f64; 2]], bbox: [f64; 4]) -> Vec<[u32; 3]> {
    if outer.len() < 3 || !bbox[0].is_finite() || !bbox[2].is_finite() {
        return Vec::new();
    }
    let cx = 0.5 * (bbox[0] + bbox[2]);
    let cy = 0.5 * (bbox[1] + bbox[3]);
    let span = (bbox[2] - bbox[0]).max(bbox[3] - bbox[1]);
    if !span.is_finite() || span <= 1e-12 {
        return Vec::new();
    }
    let inv = 1024.0 / span;
    let local: Vec<Pos2> = outer
        .iter()
        .map(|p| Pos2::new(((p[0] - cx) * inv) as f32, ((p[1] - cy) * inv) as f32))
        .collect();
    triangulate_ear_clip(&local)
}

fn push_cached_geom(geom: &Value, parts: &mut Vec<CachedPart>, feat_bbox: &mut [f64; 4]) {
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match gtype {
        "Point" => {
            if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if let (Some(x), Some(y)) = (
                    arr.first().and_then(|v| v.as_f64()),
                    arr.get(1).and_then(|v| v.as_f64()),
                ) {
                    if x.is_finite() && y.is_finite() {
                        expand_bbox_pt(feat_bbox, x, y);
                        parts.push(CachedPart::Point([x, y]));
                    }
                }
            }
        }
        "MultiPoint" => {
            if let Some(pts) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for pt in pts {
                    if let Some(arr) = pt.as_array() {
                        if let (Some(x), Some(y)) = (
                            arr.first().and_then(|v| v.as_f64()),
                            arr.get(1).and_then(|v| v.as_f64()),
                        ) {
                            if x.is_finite() && y.is_finite() {
                                expand_bbox_pt(feat_bbox, x, y);
                                parts.push(CachedPart::Point([x, y]));
                            }
                        }
                    }
                }
            }
        }
        "LineString" => {
            let (pts, bbox) = extract_world_ring(geom.get("coordinates"), false);
            if pts.len() >= 2 {
                expand_bbox_box(feat_bbox, &bbox);
                parts.push(CachedPart::Line { pts, bbox });
            }
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for line in lines {
                    let (pts, bbox) = extract_world_ring(Some(line), false);
                    if pts.len() >= 2 {
                        expand_bbox_box(feat_bbox, &bbox);
                        parts.push(CachedPart::Line { pts, bbox });
                    }
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if let Some(outer_val) = rings.first() {
                    let (outer, bbox) = extract_world_ring(Some(outer_val), true);
                    if outer.len() >= 3 {
                        let tris = triangulate_world_ring(&outer, bbox);
                        let holes = rings
                            .iter()
                            .skip(1)
                            .filter_map(|hv| {
                                let (h, _) = extract_world_ring(Some(hv), true);
                                (h.len() >= 3).then_some(h)
                            })
                            .collect();
                        expand_bbox_box(feat_bbox, &bbox);
                        parts.push(CachedPart::Polygon(CachedPolygon { outer, tris, holes, bbox }));
                    }
                }
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for poly in polys {
                    if let Some(rings) = poly.as_array() {
                        if let Some(outer_val) = rings.first() {
                            let (outer, bbox) = extract_world_ring(Some(outer_val), true);
                            if outer.len() >= 3 {
                                let tris = triangulate_world_ring(&outer, bbox);
                                let holes = rings
                                    .iter()
                                    .skip(1)
                                    .filter_map(|hv| {
                                        let (h, _) = extract_world_ring(Some(hv), true);
                                        (h.len() >= 3).then_some(h)
                                    })
                                    .collect();
                                expand_bbox_box(feat_bbox, &bbox);
                                parts.push(CachedPart::Polygon(CachedPolygon { outer, tris, holes, bbox }));
                            }
                        }
                    }
                }
            }
        }
        "GeometryCollection" => {
            if let Some(Value::Array(geoms)) = geom.get("geometries") {
                for g in geoms {
                    push_cached_geom(g, parts, feat_bbox);
                }
            }
        }
        _ => {}
    }
}

fn pack_line_segment(
    buf: &mut Vec<u8>,
    origin: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
    rgba: [f32; 4],
    width_px: f32,
) {
    push_f32(buf, (a[0] - origin[0]) as f32);
    push_f32(buf, (a[1] - origin[1]) as f32);
    push_f32(buf, (b[0] - origin[0]) as f32);
    push_f32(buf, (b[1] - origin[1]) as f32);
    push_f32(buf, rgba[0]);
    push_f32(buf, rgba[1]);
    push_f32(buf, rgba[2]);
    push_f32(buf, rgba[3]);
    push_f32(buf, width_px);
}

fn build_gpu_layer_data(layer: &MapLayer, features: &[CachedFeature], fingerprint: u64) -> Arc<GpuLayerData> {
    let mut layer_bbox = empty_bbox();
    for feat in features {
        expand_bbox_box(&mut layer_bbox, &feat.bbox);
    }
    let origin = if layer_bbox[0].is_finite() && layer_bbox[2].is_finite() {
        [0.5 * (layer_bbox[0] + layer_bbox[2]), 0.5 * (layer_bbox[1] + layer_bbox[3])]
    } else {
        [0.0, 0.0]
    };

    let mut data = GpuLayerData {
        fingerprint,
        origin,
        ..Default::default()
    };

    if layer.heatmap {
        let mut heat_count = 0usize;
        for feat in features {
            heat_count += feat.heat_pts.len();
        }
        data.heat_instances.reserve(heat_count * 12);
        for feat in features {
            for &[x, y] in &feat.heat_pts {
                push_f32(&mut data.heat_instances, (x - origin[0]) as f32);
                push_f32(&mut data.heat_instances, (y - origin[1]) as f32);
                push_f32(&mut data.heat_instances, 26.0);
                data.heat_count += 1;
            }
        }
        return Arc::new(data);
    }

    // Pre-reserve buffer capacity to avoid repeated reallocations on large layers.
    let mut est_fill_verts = 0usize;
    let mut est_fill_indices = 0usize;
    let mut est_lines = 0usize;
    let mut est_points = 0usize;
    for feat in features {
        for part in &feat.parts {
            match part {
                CachedPart::Point(_) => est_points += 1,
                CachedPart::Line { pts, .. } => est_lines += pts.len().saturating_sub(1),
                CachedPart::Polygon(poly) => {
                    est_fill_verts += poly.outer.len();
                    est_fill_indices += poly.tris.len() * 3;
                    est_lines += poly.outer.len();
                    for hole in &poly.holes {
                        est_lines += hole.len();
                    }
                }
            }
        }
    }
    data.fill_verts.reserve(est_fill_verts * 24);
    data.fill_indices.reserve(est_fill_indices * 4);
    data.line_instances.reserve(est_lines * 36);
    data.point_instances.reserve(est_points * 32);

    let mut fill_vert_count: u32 = 0;
    for (fi, feat) in features.iter().enumerate() {
        let col = layer.feature_colors.get(fi).copied().unwrap_or(layer.color);
        let stroke_rgba = color_to_rgba_f32(col);
        let fill_rgba = color_to_rgba_f32(Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 65));
        let single_point = feat.parts.len() == 1;

        for part in &feat.parts {
            match part {
                CachedPart::Point([x, y]) => {
                    push_f32(&mut data.point_instances, (*x - origin[0]) as f32);
                    push_f32(&mut data.point_instances, (*y - origin[1]) as f32);
                    push_f32(&mut data.point_instances, stroke_rgba[0]);
                    push_f32(&mut data.point_instances, stroke_rgba[1]);
                    push_f32(&mut data.point_instances, stroke_rgba[2]);
                    push_f32(&mut data.point_instances, stroke_rgba[3]);
                    push_f32(&mut data.point_instances, 4.0);
                    push_f32(&mut data.point_instances, if single_point { 1.2 } else { 0.0 });
                    data.point_count += 1;
                }
                CachedPart::Line { pts, .. } => {
                    for w in pts.windows(2) {
                        pack_line_segment(&mut data.line_instances, origin, w[0], w[1], stroke_rgba, 1.8);
                        data.line_count += 1;
                    }
                }
                CachedPart::Polygon(poly) => {
                    if !poly.tris.is_empty() {
                        let base = fill_vert_count;
                        for p in &poly.outer {
                            push_f32(&mut data.fill_verts, (p[0] - origin[0]) as f32);
                            push_f32(&mut data.fill_verts, (p[1] - origin[1]) as f32);
                            push_f32(&mut data.fill_verts, fill_rgba[0]);
                            push_f32(&mut data.fill_verts, fill_rgba[1]);
                            push_f32(&mut data.fill_verts, fill_rgba[2]);
                            push_f32(&mut data.fill_verts, fill_rgba[3]);
                            fill_vert_count += 1;
                        }
                        for &[a, b, c] in &poly.tris {
                            push_u32(&mut data.fill_indices, base + a);
                            push_u32(&mut data.fill_indices, base + b);
                            push_u32(&mut data.fill_indices, base + c);
                            data.fill_index_count += 3;
                        }
                    }
                    if poly.outer.len() >= 2 {
                        for w in poly.outer.windows(2) {
                            pack_line_segment(&mut data.line_instances, origin, w[0], w[1], stroke_rgba, 1.5);
                            data.line_count += 1;
                        }
                        if poly.outer.len() >= 3 {
                            pack_line_segment(
                                &mut data.line_instances,
                                origin,
                                poly.outer[poly.outer.len() - 1],
                                poly.outer[0],
                                stroke_rgba,
                                1.5,
                            );
                            data.line_count += 1;
                        }
                    }
                    for hole in &poly.holes {
                        if hole.len() >= 2 {
                            for w in hole.windows(2) {
                                pack_line_segment(&mut data.line_instances, origin, w[0], w[1], stroke_rgba, 1.5);
                                data.line_count += 1;
                            }
                            if hole.len() >= 3 {
                                pack_line_segment(
                                    &mut data.line_instances,
                                    origin,
                                    hole[hole.len() - 1],
                                    hole[0],
                                    stroke_rgba,
                                    1.5,
                                );
                                data.line_count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    Arc::new(data)
}

fn build_cached_layer(layer: &MapLayer, fingerprint: u64) -> CachedLayer {
    let mut features = Vec::with_capacity(layer.geometries.len());
    let mut index_items = Vec::with_capacity(layer.geometries.len());
    for (fi, geom) in layer.geometries.iter().enumerate() {
        let mut parts = Vec::new();
        let mut bbox = empty_bbox();
        push_cached_geom(geom, &mut parts, &mut bbox);
        let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let heat_pts = if gtype == "Point" || gtype == "MultiPoint" {
            parts
                .iter()
                .filter_map(|p| match p {
                    CachedPart::Point(xy) => Some(*xy),
                    _ => None,
                })
                .collect()
        } else if bbox[0].is_finite() && bbox[2].is_finite() {
            vec![[0.5 * (bbox[0] + bbox[2]), 0.5 * (bbox[1] + bbox[3])]]
        } else {
            Vec::new()
        };
        if bbox[0].is_finite() && bbox[2].is_finite() {
            index_items.push((BBox::new(bbox[0], bbox[1], bbox[2], bbox[3]), fi));
        }
        features.push(CachedFeature { parts, heat_pts, bbox });
    }
    let spatial_index = StrTree::build(index_items);
    let gpu_data = build_gpu_layer_data(layer, &features, fingerprint);
    CachedLayer { fingerprint, features, spatial_index, gpu_data }
}

fn hit_test_cached(
    state: &MapCanvasState,
    rect: Rect,
    feature: &CachedFeature,
    view_bbox: [f64; 4],
    click: Pos2,
) -> bool {
    if !bbox_intersects(&feature.bbox, &view_bbox) {
        return false;
    }
    for part in &feature.parts {
        match part {
            CachedPart::Point([x, y]) => {
                if state.to_screen(rect, *x, *y).distance(click) <= 10.0 {
                    return true;
                }
            }
            CachedPart::Line { pts, bbox } => {
                if !bbox_intersects(bbox, &view_bbox) {
                    continue;
                }
                let screen: Vec<Pos2> = pts.iter().map(|p| state.to_screen(rect, p[0], p[1])).collect();
                if dist_to_polyline(&screen, click) <= 8.0 {
                    return true;
                }
            }
            CachedPart::Polygon(poly) => {
                if !bbox_intersects(&poly.bbox, &view_bbox) {
                    continue;
                }
                let screen: Vec<Pos2> = poly.outer.iter().map(|p| state.to_screen(rect, p[0], p[1])).collect();
                if point_in_polygon(&screen, click) || dist_to_polyline(&screen, click) <= 6.0 {
                    return true;
                }
            }
        }
    }
    false
}

fn draw_cached_feature(
    painter: &egui::Painter,
    fill_mesh: &mut egui::Mesh,
    state: &MapCanvasState,
    rect: Rect,
    view_bbox: [f64; 4],
    feature: &CachedFeature,
    color: Color32,
    highlight: bool,
) {
    if !bbox_intersects(&feature.bbox, &view_bbox) {
        return;
    }
    let col = if highlight { Color32::from_rgb(0xF5, 0x9E, 0x0B) } else { color };
    let line_w = if highlight { 2.8_f32 } else { 1.6_f32 };
    let poly_w = if highlight { 2.8_f32 } else { 1.6_f32 };
    let pt_r = 3.2_f32;
    let fill_alpha = if highlight { 61 } else { 46 };
    let fill_color = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), fill_alpha);

    for part in &feature.parts {
        match part {
            CachedPart::Point([x, y]) => {
                let p = state.to_screen(rect, *x, *y);
                if rect.expand(10.0).contains(p) {
                    painter.circle_filled(p, pt_r, col);
                    painter.circle_stroke(p, pt_r, Stroke::new(1.0_f32, Color32::WHITE));
                }
            }
            CachedPart::Line { pts, bbox } => {
                if !bbox_intersects(bbox, &view_bbox) {
                    continue;
                }
                let raw: Vec<Pos2> = pts.iter().map(|p| state.to_screen(rect, p[0], p[1])).collect();
                // Preserve all vertices on screen; only filter non-finite and exact duplicates.
                let screen = clean_screen_pts(&raw, false, 1e-4);
                draw_segments_spike_free(painter, &screen, false, Stroke::new(line_w, col));
            }
            CachedPart::Polygon(poly) => {
                if !bbox_intersects(&poly.bbox, &view_bbox) {
                    continue;
                }
                let p_min = state.to_screen(rect, poly.bbox[0], poly.bbox[3]);
                let p_max = state.to_screen(rect, poly.bbox[2], poly.bbox[1]);
                let px_w = (p_max.x - p_min.x).abs();
                let px_h = (p_max.y - p_min.y).abs();
                if px_w < 1.25 && px_h < 1.25 {
                    let c = Pos2::new((p_min.x + p_max.x) * 0.5, (p_min.y + p_max.y) * 0.5);
                    if rect.expand(2.0).contains(c) {
                        painter.circle_filled(c, 0.9_f32.max(px_w.max(px_h) * 0.5 + 0.55), col);
                    }
                    continue;
                }
                let screen: Vec<Pos2> = poly.outer.iter().map(|p| state.to_screen(rect, p[0], p[1])).collect();
                if !poly.tris.is_empty() {
                    if fill_mesh.vertices.len() + screen.len() > 50_000 {
                        let flushed = std::mem::take(fill_mesh);
                        painter.add(egui::Shape::mesh(flushed));
                    }
                    let base = fill_mesh.vertices.len() as u32;
                    for &pos in &screen {
                        fill_mesh.vertices.push(egui::epaint::Vertex {
                            pos,
                            uv: egui::epaint::WHITE_UV,
                            color: fill_color,
                        });
                    }
                    for &[a, b, c] in &poly.tris {
                        fill_mesh.add_triangle(base + a, base + b, base + c);
                    }
                }
                // Preserve every original vertex when rendering visible polygon outlines
                // so zooming in reveals full geometric detail.
                let outline = clean_screen_pts(&screen, true, 1e-4);
                let outline_ref = if outline.len() >= 3 { &outline } else { &screen };
                draw_segments_spike_free(painter, outline_ref, true, Stroke::new(poly_w, col));
                for hole in &poly.holes {
                    let raw_hole: Vec<Pos2> = hole.iter().map(|p| state.to_screen(rect, p[0], p[1])).collect();
                    if raw_hole.len() >= 3 {
                        let dedup_hole = clean_screen_pts(&raw_hole, true, 1e-4);
                        let hole_ref = if dedup_hole.len() >= 3 { &dedup_hole } else { &raw_hole };
                        draw_segments_spike_free(painter, hole_ref, true, Stroke::new(poly_w, col));
                    }
                }
            }
        }
    }
}

#[allow(dead_code)]
fn draw_cached_heatmap(
    painter: &egui::Painter,
    state: &MapCanvasState,
    rect: Rect,
    feature: &CachedFeature,
) {
    for &[x, y] in &feature.heat_pts {
        let p = state.to_screen(rect, x, y);
        if rect.expand(30.0).contains(p) {
            painter.circle_filled(p, 26.0, Color32::from_rgba_unmultiplied(250, 204, 21, 20));
            painter.circle_filled(p, 16.0, Color32::from_rgba_unmultiplied(249, 115, 22, 36));
            painter.circle_filled(p, 7.5, Color32::from_rgba_unmultiplied(220, 38, 38, 72));
        }
    }
}

fn render_map_canvas_inner(
    ui: &mut egui::Ui,
    state: &mut MapCanvasState,
    layers: &[MapLayer],
    height: f32,
    basemap: Option<(BasemapSpec<'_>, &mut TileCache, &tokio::runtime::Runtime)>,
) {
    let desired = Vec2::new(ui.available_width(), height.max(180.0));
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let pointer_in_map = ui
        .ctx()
        .input(|i| i.pointer.hover_pos().map(|p| rect.contains(p)).unwrap_or(false));
    if pointer_in_map {
        let cur_frame = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::new("gx_last_map_rect"), rect);
            d.insert_temp(egui::Id::new("gx_map_hovered_frame"), cur_frame);
        });
    }
    let painter = ui.painter_at(rect);

    // Subtle map background & grid
    let bg = if ui.visuals().dark_mode {
        Color32::from_rgb(0x29, 0x2F, 0x2D)
    } else {
        Color32::from_rgb(0xFA, 0xFB, 0xF9)
    };
    let grid_color = if ui.visuals().dark_mode {
        Color32::from_rgb(0x35, 0x3D, 0x39)
    } else {
        Color32::from_rgb(0xE2, 0xE7, 0xE1)
    };
    painter.rect_filled(rect, 0.0, bg);
    let step = 64.0_f32;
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

    // Async Web Mercator XYZ Basemap Tile Rendering (WGS84 / EPSG:4326 view)
    if let Some((spec, cache, rt)) = basemap {
        let tpl = spec.url_template;
        if !tpl.trim().is_empty() && state.center_x.abs() <= 180.0 && state.center_y.abs() <= 85.1 {
            let max_z = (spec.max_zoom as i32).clamp(1, 18);
            let min_z = (spec.min_zoom as i32).clamp(1, max_z);
            let z = ((state.scale * 360.0 / 256.0).log2().round() as i32).clamp(min_z, max_z) as u32;
            let n = (1u32 << z).max(1);
            let tl = state.to_world(rect, rect.left_top());
            let br = state.to_world(rect, rect.right_bottom());
            let (tx0, ty0) = lon_lat_to_tile_f(tl[0].clamp(-180.0, 180.0), tl[1].clamp(-85.05, 85.05), z);
            let (tx1, ty1) = lon_lat_to_tile_f(br[0].clamp(-180.0, 180.0), br[1].clamp(-85.05, 85.05), z);
            let x_min = (tx0.min(tx1).floor() as i64).clamp(0, n as i64 - 1) as u32;
            let x_max = (tx0.max(tx1).floor() as i64).clamp(0, n as i64 - 1) as u32;
            let y_min = (ty0.min(ty1).floor() as i64).clamp(0, n as i64 - 1) as u32;
            let y_max = (ty0.max(ty1).floor() as i64).clamp(0, n as i64 - 1) as u32;
            let subdomains: Vec<&str> = spec
                .subdomains
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let opacity = spec.opacity.clamp(0.05, 1.0);
            let tint = Color32::from_white_alpha((opacity * 255.0).round().clamp(0.0, 255.0) as u8);
            let mut drawn = 0usize;
            'tiles: for ty in y_min..=y_max {
                for tx in x_min..=x_max {
                    if drawn >= 36 {
                        break 'tiles;
                    }
                    drawn += 1;
                    let (lon_w, lat_n) = tile_xy_to_lon_lat(tx, ty, z);
                    let (lon_e, lat_s) = tile_xy_to_lon_lat(tx + 1, ty + 1, z);
                    let p_tl = state.to_screen(rect, lon_w, lat_n);
                    let p_br = state.to_screen(rect, lon_e, lat_s);
                    let tile_rect = Rect::from_min_max(p_tl, p_br);
                    let key: TileKey = (tpl.to_string(), z, tx, ty);
                    if let Some(tex) = cache.textures.get(&key) {
                        painter.image(
                            tex.id(),
                            tile_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            tint,
                        );
                    } else {
                        let sub = if subdomains.is_empty() {
                            ["a", "b", "c"][(tx as usize + ty as usize) % 3]
                        } else {
                            subdomains[(tx as usize + ty as usize) % subdomains.len()]
                        };
                        let url = tpl
                            .replace("{z}", &z.to_string())
                            .replace("{x}", &tx.to_string())
                            .replace("{y}", &ty.to_string())
                            .replace("{s}", sub);
                        cache.request_tile(key, url, rt);
                    }
                }
            }
        }
    }

    // Keep cached flattened geometry & triangulation in sync with visible layers.
    state.layer_cache.retain(|&idx, _| idx < layers.len());
    for (li, layer) in layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        let fp = layer_fingerprint(layer);
        let needs_rebuild = state
            .layer_cache
            .get(&li)
            .map(|c| c.fingerprint != fp)
            .unwrap_or(true);
        if needs_rebuild {
            state.layer_cache.insert(li, build_cached_layer(layer, fp));
        }
    }

    // Pan & wheel zoom
    if response.dragged() && state.tool_mode == MapToolMode::Select {
        let delta = response.drag_delta();
        state.center_x -= delta.x as f64 / state.scale;
        state.center_y += delta.y as f64 / state.scale;
    }
    if let Some(hover) = response.hover_pos() {
        let world = state.to_world(rect, hover);
        state.hover_world = Some(world);
        if response.hovered() {
            // Consume scroll deltas so parent ScrollAreas (e.g. GIS Exchange page)
            // do not scroll while zooming the map canvas.
            let scroll = ui.input_mut(|i| {
                let dy = if i.smooth_scroll_delta.y != 0.0 {
                    i.smooth_scroll_delta.y
                } else {
                    i.raw_scroll_delta.y
                };
                if dy != 0.0 || i.smooth_scroll_delta.y != 0.0 || i.raw_scroll_delta.y != 0.0 {
                    i.smooth_scroll_delta = Vec2::ZERO;
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.events.retain(|e| !matches!(e, egui::Event::MouseWheel { .. }));
                }
                dy
            });
            if scroll != 0.0 {
                let factor = (1.0 + (scroll as f64 * 0.0025)).clamp(0.7, 1.4);
                state.scale = (state.scale * factor).clamp(1e-6, 1e8);
                let after = state.to_world(rect, hover);
                state.center_x += world[0] - after[0];
                state.center_y += world[1] - after[1];
            }
        }
    }

    // World-space viewport bbox (with small margin) for fast culling & hit-testing.
    let tl_w = state.to_world(rect, rect.left_top() - Vec2::splat(16.0));
    let br_w = state.to_world(rect, rect.right_bottom() + Vec2::splat(16.0));
    let view_bbox = [
        tl_w[0].min(br_w[0]),
        tl_w[1].min(br_w[1]),
        tl_w[0].max(br_w[0]),
        tl_w[1].max(br_w[1]),
    ];

    if let Some(hover) = response.hover_pos() {
        if response.clicked() {
            let world = state.to_world(rect, hover);
            match state.tool_mode {
                MapToolMode::Select => {
                    let tol_w = (12.0_f64 / state.scale).max(1e-9);
                    let pick_bbox = BBox::new(
                        world[0] - tol_w,
                        world[1] - tol_w,
                        world[0] + tol_w,
                        world[1] + tol_w,
                    );
                    let mut candidates: Vec<usize> = Vec::new();
                    let mut hit: Option<(usize, usize)> = None;
                    'outer: for (li, layer) in layers.iter().enumerate().rev() {
                        if !layer.visible {
                            continue;
                        }
                        if let Some(cached) = state.layer_cache.get(&li) {
                            candidates.clear();
                            cached.spatial_index.query(&pick_bbox, &mut candidates);
                            candidates.sort_unstable_by(|a, b| b.cmp(a));
                            for &fi in &candidates {
                                if let Some(feat) = cached.features.get(fi) {
                                    if hit_test_cached(state, rect, feat, view_bbox, hover) {
                                        hit = Some((li, fi));
                                        break 'outer;
                                    }
                                }
                            }
                        }
                    }
                    state.selected_feature = hit;
                }
                MapToolMode::Distance | MapToolMode::Area => {
                    if state.measurement_finished {
                        state.measure_pts.clear();
                    }
                    state.measure_pts.push(world);
                    state.measurement_finished = false;
                }
            }
        }
    }

    // Render visible vector & heatmap layers directly from persistent GPU buffers (`wgpu`).
    // Pan and wheel-zoom only update a 32-byte uniform buffer per layer — zero CPU
    // vertex projection or mesh rebuilding per frame.
    let mut gpu_entries: Vec<GpuMapLayerEntry> = Vec::new();
    for (li, layer) in layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        let Some(cached) = state.layer_cache.get(&li) else {
            continue;
        };
        if !cached.gpu_data.is_empty() {
            gpu_entries.push(GpuMapLayerEntry {
                slot: li,
                data: Arc::clone(&cached.gpu_data),
            });
        }
    }
    if !gpu_entries.is_empty() {
        let callback = GpuMapCallback {
            canvas_id: (state as *const MapCanvasState as usize) as u64,
            center_x: state.center_x,
            center_y: state.center_y,
            scale: state.scale,
            viewport: [rect.width(), rect.height()],
            layers: gpu_entries,
        };
        painter.add(gpu_map::make_gpu_map_shape(rect, callback));
    }

    // Highlight selected feature on top via egui painter
    let mut fill_mesh = egui::Mesh::default();
    if let Some((li, fi)) = state.selected_feature {
        if let Some(layer) = layers.get(li) {
            if layer.visible {
                if let Some(feat) = state.layer_cache.get(&li).and_then(|c| c.features.get(fi)) {
                    draw_cached_feature(
                        &painter,
                        &mut fill_mesh,
                        state,
                        rect,
                        view_bbox,
                        feat,
                        Color32::from_rgb(0xF5, 0x9E, 0x0B),
                        true,
                    );
                    if !fill_mesh.is_empty() {
                        painter.add(egui::Shape::mesh(std::mem::take(&mut fill_mesh)));
                    }
                }
            }
        }
    }

    // Measurement overlay (Distance polyline or Area polygon)
    let measure_stroke = Color32::from_rgb(0xD9, 0x77, 0x06);
    let measure_point = Color32::from_rgb(0xF5, 0x9E, 0x0B);
    if state.measure_pts.len() >= 2 {
        let screen_pts: Vec<Pos2> = state
            .measure_pts
            .iter()
            .map(|p| state.to_screen(rect, p[0], p[1]))
            .collect();
        if state.tool_mode == MapToolMode::Area && screen_pts.len() >= 3 {
            let fill_alpha = if state.measurement_finished { 61 } else { 41 };
            let fill = Color32::from_rgba_unmultiplied(measure_point.r(), measure_point.g(), measure_point.b(), fill_alpha);
            // Use the same spike-free ear-clipping triangulator as vector polygons
            // so concave measurement polygons never render with rays.
            let tris = triangulate_ear_clip(&screen_pts);
            if !tris.is_empty() {
                let mut mesh = egui::Mesh::default();
                for &pos in &screen_pts {
                    mesh.vertices.push(egui::epaint::Vertex { pos, uv: egui::epaint::WHITE_UV, color: fill });
                }
                for [a, b, c] in tris {
                    mesh.add_triangle(a, b, c);
                }
                painter.add(egui::Shape::mesh(mesh));
            }
            if state.measurement_finished {
                draw_segments_spike_free(&painter, &screen_pts, true, Stroke::new(2.0_f32, measure_stroke));
            } else {
                draw_dashed_segments(&painter, &screen_pts, true, Stroke::new(2.0_f32, measure_stroke));
            }
        } else {
            if state.measurement_finished {
                draw_segments_spike_free(&painter, &screen_pts, false, Stroke::new(2.0_f32, measure_stroke));
            } else {
                draw_dashed_segments(&painter, &screen_pts, false, Stroke::new(2.0_f32, measure_stroke));
            }
        }
    }
    for pt in &state.measure_pts {
        let sp = state.to_screen(rect, pt[0], pt[1]);
        painter.circle_filled(sp, 4.0, measure_point);
        painter.circle_stroke(sp, 4.0, Stroke::new(1.5_f32, Color32::WHITE));
    }

    // HUD overlay
    let mut hud = String::new();
    if let Some([lx, ly]) = state.hover_world {
        hud.push_str(&format!("{lx:.5}, {ly:.5}"));
    }
    if let Some(value) = measurement_value_text(state) {
        let label = if state.tool_mode == MapToolMode::Distance { "距离" } else { "面积" };
        hud.push_str(&format!("  |  {label}: {value}"));
    }
    if !hud.is_empty() {
        let hud_w = (hud.chars().count() as f32 * 7.2 + 24.0).clamp(180.0, (rect.width() - 16.0).max(180.0));
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.bottom() - 28.0), Vec2::new(hud_w, 22.0)),
            4.0,
            Color32::from_rgba_unmultiplied(15, 23, 42, 195),
        );
        painter.text(
            Pos2::new(rect.left() + 14.0, rect.bottom() - 17.0),
            egui::Align2::LEFT_CENTER,
            hud,
            egui::FontId::monospace(11.0),
            Color32::WHITE,
        );
    }

    painter.rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(BRAND_SKY.r(), BRAND_SKY.g(), BRAND_SKY.b(), 80)),
        egui::StrokeKind::Inside,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasemapCrs {
    Epsg4326,
    Epsg3857,
    Disabled,
}

pub fn detect_basemap_crs(crs: &str) -> BasemapCrs {
    match crate::map_editor::detect_editor_crs_kind(crs) {
        crate::map_editor::EditorCrsKind::Geographic4326 => BasemapCrs::Epsg4326,
        crate::map_editor::EditorCrsKind::WebMercator3857 => BasemapCrs::Epsg3857,
        crate::map_editor::EditorCrsKind::OtherProjected => BasemapCrs::Disabled,
    }
}

const MERCATOR_M_RADIUS: f64 = 6_378_137.0;
const MERCATOR_M_LIMIT: f64 = 20_037_508.342_789_244;

#[inline]
fn mercator_to_lon_lat(mx: f64, my: f64) -> (f64, f64) {
    let lon = (mx / MERCATOR_M_RADIUS).to_degrees().clamp(-180.0, 180.0);
    let lat = (2.0 * (my / MERCATOR_M_RADIUS).exp().atan() - std::f64::consts::FRAC_PI_2)
        .to_degrees()
        .clamp(-85.051_128_78, 85.051_128_78);
    (lon, lat)
}

#[inline]
fn lon_lat_to_mercator(lon: f64, lat: f64) -> (f64, f64) {
    let clamped = lat.clamp(-85.051_128_78, 85.051_128_78);
    let mx = (lon.to_radians() * MERCATOR_M_RADIUS).clamp(-MERCATOR_M_LIMIT, MERCATOR_M_LIMIT);
    let my = ((std::f64::consts::FRAC_PI_4 + 0.5 * clamped.to_radians()).tan().ln() * MERCATOR_M_RADIUS)
        .clamp(-MERCATOR_M_LIMIT, MERCATOR_M_LIMIT);
    (mx, my)
}

fn render_basemap_tiles_with_crs(
    painter: &egui::Painter,
    rect: Rect,
    state: &MapCanvasState,
    spec: BasemapSpec<'_>,
    crs: BasemapCrs,
    cache: &mut TileCache,
    rt: &tokio::runtime::Runtime,
) {
    let tpl = spec.url_template;
    if tpl.trim().is_empty() || crs == BasemapCrs::Disabled {
        return;
    }
    let max_z = (spec.max_zoom as i32).clamp(1, 19);
    let min_z = (spec.min_zoom as i32).clamp(1, max_z);
    let tl_w = state.to_world(rect, rect.left_top());
    let br_w = state.to_world(rect, rect.right_bottom());

    let (z, tl_ll, br_ll) = match crs {
        BasemapCrs::Epsg4326 => {
            if state.center_x.abs() > 180.0 || state.center_y.abs() > 85.5 {
                return;
            }
            let z = ((state.scale * 360.0 / 256.0).log2().round() as i32).clamp(min_z, max_z) as u32;
            (
                z,
                (tl_w[0].clamp(-180.0, 180.0), tl_w[1].clamp(-85.05, 85.05)),
                (br_w[0].clamp(-180.0, 180.0), br_w[1].clamp(-85.05, 85.05)),
            )
        }
        BasemapCrs::Epsg3857 => {
            let z = ((state.scale * (2.0 * MERCATOR_M_LIMIT) / 256.0).log2().round() as i32)
                .clamp(min_z, max_z) as u32;
            (
                z,
                mercator_to_lon_lat(tl_w[0], tl_w[1]),
                mercator_to_lon_lat(br_w[0], br_w[1]),
            )
        }
        BasemapCrs::Disabled => return,
    };

    let n = (1u32 << z).max(1);
    let (tx0, ty0) = lon_lat_to_tile_f(tl_ll.0, tl_ll.1, z);
    let (tx1, ty1) = lon_lat_to_tile_f(br_ll.0, br_ll.1, z);
    let x_min = (tx0.min(tx1).floor() as i64).clamp(0, n as i64 - 1) as u32;
    let x_max = (tx0.max(tx1).floor() as i64).clamp(0, n as i64 - 1) as u32;
    let y_min = (ty0.min(ty1).floor() as i64).clamp(0, n as i64 - 1) as u32;
    let y_max = (ty0.max(ty1).floor() as i64).clamp(0, n as i64 - 1) as u32;
    let subdomains: Vec<&str> = spec
        .subdomains
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let opacity = spec.opacity.clamp(0.05, 1.0);
    let tint = Color32::from_white_alpha((opacity * 255.0).round().clamp(0.0, 255.0) as u8);
    let mut drawn = 0usize;
    'tiles: for ty in y_min..=y_max {
        for tx in x_min..=x_max {
            if drawn >= 48 {
                break 'tiles;
            }
            drawn += 1;
            let (lon_w, lat_n) = tile_xy_to_lon_lat(tx, ty, z);
            let (lon_e, lat_s) = tile_xy_to_lon_lat(tx + 1, ty + 1, z);
            let (p_tl, p_br) = match crs {
                BasemapCrs::Epsg4326 => (
                    state.to_screen(rect, lon_w, lat_n),
                    state.to_screen(rect, lon_e, lat_s),
                ),
                BasemapCrs::Epsg3857 => {
                    let (mx_w, my_n) = lon_lat_to_mercator(lon_w, lat_n);
                    let (mx_e, my_s) = lon_lat_to_mercator(lon_e, lat_s);
                    (
                        state.to_screen(rect, mx_w, my_n),
                        state.to_screen(rect, mx_e, my_s),
                    )
                }
                BasemapCrs::Disabled => unreachable!(),
            };
            let tile_rect = Rect::from_min_max(p_tl, p_br);
            let key: TileKey = (tpl.to_string(), z, tx, ty);
            if let Some(tex) = cache.textures.get(&key) {
                painter.image(
                    tex.id(),
                    tile_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    tint,
                );
            } else {
                let sub = if subdomains.is_empty() {
                    ["a", "b", "c"][(tx as usize + ty as usize) % 3]
                } else {
                    subdomains[(tx as usize + ty as usize) % subdomains.len()]
                };
                let url = tpl
                    .replace("{z}", &z.to_string())
                    .replace("{x}", &tx.to_string())
                    .replace("{y}", &ty.to_string())
                    .replace("{s}", sub);
                cache.request_tile(key, url, rt);
            }
        }
    }
}

pub struct ReferenceOverlay<'a> {
    pub texture_id: egui::TextureId,
    pub image_width: f64,
    pub image_height: f64,
    pub solution: &'a gis_core::georef::GeorefSolution,
    pub opacity: f32,
}

fn render_reference_overlay(
    painter: &egui::Painter,
    rect: Rect,
    state: &MapCanvasState,
    overlay: &ReferenceOverlay<'_>,
) {
    if overlay.image_width <= 0.0 || overlay.image_height <= 0.0 {
        return;
    }
    let grid: usize = match overlay.solution.mode {
        gis_core::georef::GeorefTransformMode::Affine => 1,
        gis_core::georef::GeorefTransformMode::Polynomial2 => 8,
    };
    let alpha = (overlay.opacity.clamp(0.05, 1.0) * 255.0).round() as u8;
    let tint = Color32::from_white_alpha(alpha);
    let mut mesh = egui::Mesh::with_texture(overlay.texture_id);
    let cols = grid + 1;
    for j in 0..=grid {
        let v_frac = j as f64 / grid as f64;
        let py = v_frac * overlay.image_height;
        for i in 0..=grid {
            let u_frac = i as f64 / grid as f64;
            let px = u_frac * overlay.image_width;
            let Ok([wx, wy]) = gis_core::georef::pixel_to_map(overlay.solution, px, py) else {
                return;
            };
            if !wx.is_finite() || !wy.is_finite() {
                return;
            }
            let pos = state.to_screen(rect, wx, wy);
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv: Pos2::new(u_frac as f32, v_frac as f32),
                color: tint,
            });
        }
    }
    for j in 0..grid {
        for i in 0..grid {
            let tl = (j * cols + i) as u32;
            let tr = tl + 1;
            let bl = ((j + 1) * cols + i) as u32;
            let br = bl + 1;
            mesh.add_triangle(tl, tr, br);
            mesh.add_triangle(tl, br, bl);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub struct EditorCanvasOverlay<'a> {
    pub edit_revision: u64,
    pub selected_feature_idx: Option<usize>,
    pub selected_vertex: Option<(usize, usize)>,
    pub show_vertices: bool,
    pub show_midpoints: bool,
    pub sketch_points: &'a [[f64; 2]],
    pub is_polygon: bool,
    pub drag_preview_geometry: Option<&'a Value>,
    pub gcps: &'a [gis_core::georef::GroundControlPoint],
    pub last_snap: Option<&'a gis_core::snapping::SnapResult>,
    pub allow_left_drag_pan: bool,
    pub drag_captured: bool,
}

#[derive(Debug, Default, Clone)]
pub struct EditorCanvasEvents {
    pub scale_px_per_world: f64,
    #[allow(dead_code)]
    pub viewport: Vec2,
    pub hover_world: Option<[f64; 2]>,
    pub clicked_world: Option<[f64; 2]>,
    pub double_clicked: bool,
    pub secondary_clicked_world: Option<[f64; 2]>,
    pub dragged_world: Option<[f64; 2]>,
    pub drag_stopped_world: Option<[f64; 2]>,
}

pub fn render_map_canvas_editor(
    ui: &mut egui::Ui,
    state: &mut MapCanvasState,
    layers: &[MapLayer],
    height: f32,
    basemap: Option<BasemapSpec<'_>>,
    basemap_crs: BasemapCrs,
    tile_cache: &mut TileCache,
    rt: &tokio::runtime::Runtime,
    reference_overlay: Option<ReferenceOverlay<'_>>,
    overlay: EditorCanvasOverlay<'_>,
    mut on_drag_start: impl FnMut([f64; 2], f64) -> bool,
) -> EditorCanvasEvents {
    let desired = Vec2::new(ui.available_width(), height.max(240.0));
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let pointer_in_map = ui
        .ctx()
        .input(|i| i.pointer.hover_pos().map(|p| rect.contains(p)).unwrap_or(false));
    if pointer_in_map {
        let cur_frame = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::new("gx_last_map_rect"), rect);
            d.insert_temp(egui::Id::new("gx_map_hovered_frame"), cur_frame);
        });
    }
    let painter = ui.painter_at(rect);

    let bg = if ui.visuals().dark_mode {
        Color32::from_rgb(0x29, 0x2F, 0x2D)
    } else {
        Color32::from_rgb(0xFA, 0xFB, 0xF9)
    };
    let grid_color = if ui.visuals().dark_mode {
        Color32::from_rgb(0x35, 0x3D, 0x39)
    } else {
        Color32::from_rgb(0xE2, 0xE7, 0xE1)
    };
    painter.rect_filled(rect, 0.0, bg);
    let step = 64.0_f32;
    let mut gx = rect.left();
    while gx < rect.right() {
        painter.line_segment([Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())], Stroke::new(1.0_f32, grid_color));
        gx += step;
    }
    let mut gy = rect.top();
    while gy < rect.bottom() {
        painter.line_segment([Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)], Stroke::new(1.0_f32, grid_color));
        gy += step;
    }

    // 1. XYZ basemap tiles (when CRS is 4326/4490/3857)
    if let Some(spec) = basemap {
        render_basemap_tiles_with_crs(&painter, rect, state, spec, basemap_crs, tile_cache, rt);
    }

    // 2. Georeferenced ReferenceOverlay (strictly above basemap tiles and below editable vector layers)
    if let Some(ref ref_ov) = reference_overlay {
        render_reference_overlay(&painter, rect, state, ref_ov);
    }

    // Sync cached geometry & GPU buffers (mixing edit_revision so vertex edits always rebuild!)
    state.layer_cache.retain(|&idx, _| idx < layers.len());
    for (li, layer) in layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        let fp = layer_fingerprint(layer) ^ overlay.edit_revision.wrapping_mul(0x9e3779b97f4a7c15);
        let needs_rebuild = state
            .layer_cache
            .get(&li)
            .map(|c| c.fingerprint != fp)
            .unwrap_or(true);
        if needs_rebuild {
            state.layer_cache.insert(li, build_cached_layer(layer, fp));
        }
    }

    // Pointer interaction: wheel zoom, middle-drag pan, and tool drag dispatch
    let mut events = EditorCanvasEvents {
        scale_px_per_world: state.scale,
        viewport: rect.size(),
        ..Default::default()
    };

    let mut just_captured = false;
    if response.drag_started_by(egui::PointerButton::Primary) {
        let press_pos = ui
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.hover_pos())
            .unwrap_or(rect.center());
        let start_world = state.to_world(rect, press_pos);
        just_captured = on_drag_start(start_world, state.scale);
    }

    let is_dragging_editor = overlay.drag_captured || just_captured;
    if response.dragged_by(egui::PointerButton::Middle)
        || (response.dragged_by(egui::PointerButton::Primary)
            && !is_dragging_editor
            && overlay.allow_left_drag_pan)
    {
        let delta = response.drag_delta();
        state.center_x -= delta.x as f64 / state.scale;
        state.center_y += delta.y as f64 / state.scale;
    } else if response.dragged_by(egui::PointerButton::Primary) && is_dragging_editor {
        if let Some(pos) = response.hover_pos().or_else(|| response.interact_pointer_pos()) {
            events.dragged_world = Some(state.to_world(rect, pos));
        }
    }

    if response.drag_stopped_by(egui::PointerButton::Primary) && is_dragging_editor {
        if let Some(pos) = response.hover_pos().or_else(|| response.interact_pointer_pos()) {
            events.drag_stopped_world = Some(state.to_world(rect, pos));
        }
    }

    if let Some(hover) = response.hover_pos() {
        let world = state.to_world(rect, hover);
        state.hover_world = Some(world);
        events.hover_world = Some(world);
        if response.hovered() {
            let scroll = ui.input_mut(|i| {
                let dy = if i.smooth_scroll_delta.y != 0.0 {
                    i.smooth_scroll_delta.y
                } else {
                    i.raw_scroll_delta.y
                };
                if dy != 0.0 || i.smooth_scroll_delta.y != 0.0 || i.raw_scroll_delta.y != 0.0 {
                    i.smooth_scroll_delta = Vec2::ZERO;
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.events.retain(|e| !matches!(e, egui::Event::MouseWheel { .. }));
                }
                dy
            });
            if scroll != 0.0 {
                let factor = (1.0 + (scroll as f64 * 0.0025)).clamp(0.7, 1.4);
                state.scale = (state.scale * factor).clamp(1e-6, 1e8);
                let after = state.to_world(rect, hover);
                state.center_x += world[0] - after[0];
                state.center_y += world[1] - after[1];
                events.scale_px_per_world = state.scale;
            }
        }
        if response.double_clicked() {
            events.double_clicked = true;
        } else if response.clicked() {
            events.clicked_world = Some(world);
        }
        if response.secondary_clicked() {
            events.secondary_clicked_world = Some(world);
        }
    }

    let tl_w = state.to_world(rect, rect.left_top() - Vec2::splat(16.0));
    let br_w = state.to_world(rect, rect.right_bottom() + Vec2::splat(16.0));
    let view_bbox = [
        tl_w[0].min(br_w[0]),
        tl_w[1].min(br_w[1]),
        tl_w[0].max(br_w[0]),
        tl_w[1].max(br_w[1]),
    ];

    // 3. Editable vector layers via GPU (`wgpu`)
    let mut gpu_entries: Vec<GpuMapLayerEntry> = Vec::new();
    for (li, layer) in layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        let Some(cached) = state.layer_cache.get(&li) else {
            continue;
        };
        if !cached.gpu_data.is_empty() {
            gpu_entries.push(GpuMapLayerEntry {
                slot: li,
                data: Arc::clone(&cached.gpu_data),
            });
        }
    }
    if !gpu_entries.is_empty() {
        let callback = GpuMapCallback {
            canvas_id: (state as *const MapCanvasState as usize) as u64,
            center_x: state.center_x,
            center_y: state.center_y,
            scale: state.scale,
            viewport: [rect.width(), rect.height()],
            layers: gpu_entries,
        };
        painter.add(gpu_map::make_gpu_map_shape(rect, callback));
    }

    // 4. Selected feature highlight + vertex handles + segment midpoint handles
    let mut fill_mesh = egui::Mesh::default();
    if let Some(fi) = overlay.selected_feature_idx {
        if let Some(feat) = state.layer_cache.get(&0).and_then(|c| c.features.get(fi)) {
            draw_cached_feature(
                &painter,
                &mut fill_mesh,
                state,
                rect,
                view_bbox,
                feat,
                Color32::from_rgb(0xF5, 0x9E, 0x0B),
                true,
            );
            if !fill_mesh.is_empty() {
                painter.add(egui::Shape::mesh(std::mem::take(&mut fill_mesh)));
            }
        }
        if overlay.show_vertices {
            if let Some(geom) = overlay
                .drag_preview_geometry
                .or_else(|| layers.first().and_then(|l| l.geometries.get(fi)))
            {
                let parts = crate::map_editor::extract_editable_parts(geom);
                for part in &parts {
                    if !part.is_point && part.coords.len() >= 2 && overlay.show_midpoints {
                        for seg_idx in 0..(part.coords.len() - 1) {
                            let a = state.to_screen(rect, part.coords[seg_idx][0], part.coords[seg_idx][1]);
                            let b = state.to_screen(rect, part.coords[seg_idx + 1][0], part.coords[seg_idx + 1][1]);
                            if a.distance(b) >= 16.0 {
                                let mid = Pos2::new(0.5 * (a.x + b.x), 0.5 * (a.y + b.y));
                                painter.circle_filled(mid, 5.0, Color32::from_rgba_unmultiplied(255, 255, 255, 220));
                                painter.circle_stroke(mid, 5.0, Stroke::new(1.1_f32, Color32::from_rgb(0x02, 0x84, 0xC7)));
                                painter.line_segment([mid + Vec2::new(-2.5, 0.0), mid + Vec2::new(2.5, 0.0)], Stroke::new(1.2_f32, Color32::from_rgb(0x02, 0x84, 0xC7)));
                                painter.line_segment([mid + Vec2::new(0.0, -2.5), mid + Vec2::new(0.0, 2.5)], Stroke::new(1.2_f32, Color32::from_rgb(0x02, 0x84, 0xC7)));
                            }
                        }
                    }
                    let count = if part.is_closed_ring && part.coords.len() >= 2 {
                        part.coords.len() - 1
                    } else {
                        part.coords.len()
                    };
                    for v_idx in 0..count {
                        let [wx, wy] = part.coords[v_idx];
                        let sp = state.to_screen(rect, wx, wy);
                        let is_sel_v = overlay.selected_vertex == Some((part.part_index, v_idx));
                        let size = if is_sel_v { 8.5 } else { 6.5 };
                        let vr = Rect::from_center_size(sp, Vec2::splat(size));
                        painter.rect_filled(
                            vr,
                            1.5,
                            if is_sel_v { Color32::from_rgb(0xF5, 0x9E, 0x0B) } else { Color32::WHITE },
                        );
                        painter.rect_stroke(
                            vr,
                            1.5,
                            Stroke::new(1.6_f32, if is_sel_v { Color32::WHITE } else { Color32::from_rgb(0x1D, 0x4E, 0xD8) }),
                            egui::StrokeKind::Outside,
                        );
                    }
                }
            }
        }
    }

    // 5. Active drag preview geometry (dashed outline)
    if let Some(preview_geom) = overlay.drag_preview_geometry {
        let parts = crate::map_editor::extract_editable_parts(preview_geom);
        let stroke = Stroke::new(2.0_f32, Color32::from_rgb(0x06, 0xB6, 0xD4));
        for part in &parts {
            if part.is_point {
                if let Some(&[wx, wy]) = part.coords.first() {
                    let sp = state.to_screen(rect, wx, wy);
                    painter.circle_stroke(sp, 6.0, stroke);
                }
            } else {
                let spts: Vec<Pos2> = part.coords.iter().map(|p| state.to_screen(rect, p[0], p[1])).collect();
                draw_dashed_segments(&painter, &spts, false, stroke);
            }
        }
    }

    // 6. Rubber-band sketch
    if !overlay.sketch_points.is_empty() {
        let sketch_stroke = Stroke::new(2.0_f32, Color32::from_rgb(0x02, 0x84, 0xC7));
        let sketch_dash = Stroke::new(1.6_f32, Color32::from_rgb(0x38, 0xBD, 0xF8));
        let mut spts: Vec<Pos2> = overlay
            .sketch_points
            .iter()
            .map(|p| state.to_screen(rect, p[0], p[1]))
            .collect();
        draw_segments_spike_free(&painter, &spts, false, sketch_stroke);
        let cursor_world = overlay
            .last_snap
            .filter(|s| s.snapped)
            .map(|s| s.point)
            .or(events.hover_world);
        if let Some(cw) = cursor_world {
            let c_pos = state.to_screen(rect, cw[0], cw[1]);
            if let Some(&last_pos) = spts.last() {
                draw_dashed_segments(&painter, &[last_pos, c_pos], false, sketch_dash);
            }
            if overlay.is_polygon && spts.len() >= 2 {
                draw_dashed_segments(&painter, &[c_pos, spts[0]], false, sketch_dash);
                spts.push(c_pos);
                let fill = Color32::from_rgba_unmultiplied(0x38, 0xBD, 0xF8, 36);
                let tris = triangulate_ear_clip(&spts);
                if !tris.is_empty() {
                    let mut mesh = egui::Mesh::default();
                    for &pos in &spts {
                        mesh.vertices.push(egui::epaint::Vertex { pos, uv: egui::epaint::WHITE_UV, color: fill });
                    }
                    for [a, b, c] in tris {
                        mesh.add_triangle(a, b, c);
                    }
                    painter.add(egui::Shape::mesh(mesh));
                }
            }
        }
        for p in overlay.sketch_points {
            let sp = state.to_screen(rect, p[0], p[1]);
            painter.circle_filled(sp, 4.0, Color32::from_rgb(0x02, 0x84, 0xC7));
            painter.circle_stroke(sp, 4.0, Stroke::new(1.5_f32, Color32::WHITE));
        }
    }

    // 7. Georeferencing GCP markers on map
    for gcp in overlay.gcps {
        let sp = state.to_screen(rect, gcp.map_x, gcp.map_y);
        if rect.expand(24.0).contains(sp) {
            let col = if gcp.enabled {
                Color32::from_rgb(0x10, 0xB9, 0x81)
            } else {
                Color32::from_rgb(0x94, 0xA3, 0xB8)
            };
            painter.line_segment([sp + Vec2::new(-7.0, 0.0), sp + Vec2::new(7.0, 0.0)], Stroke::new(1.5_f32, col));
            painter.line_segment([sp + Vec2::new(0.0, -7.0), sp + Vec2::new(0.0, 7.0)], Stroke::new(1.5_f32, col));
            painter.circle_stroke(sp, 4.5, Stroke::new(1.5_f32, col));
            painter.text(
                sp + Vec2::new(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                &gcp.id,
                egui::FontId::proportional(10.5),
                col,
            );
        }
    }

    // 8. ArcMap-style Snap Target Indicator (Square + "端点", Circle + "顶点", Diamond + "边")
    if let Some(snap) = overlay.last_snap {
        if snap.snapped {
            if let Some(kind) = snap.kind {
                let sp = state.to_screen(rect, snap.point[0], snap.point[1]);
                let snap_col = Color32::from_rgb(0x00, 0xE5, 0xFF);
                let halo_stroke = Stroke::new(3.4_f32, Color32::from_rgba_unmultiplied(15, 23, 42, 210));
                let main_stroke = Stroke::new(1.8_f32, snap_col);
                let label = match kind {
                    gis_core::snapping::SnapKind::Endpoint => {
                        let r = Rect::from_center_size(sp, Vec2::splat(10.0));
                        painter.rect_stroke(r, 1.0, halo_stroke, egui::StrokeKind::Middle);
                        painter.rect_stroke(r, 1.0, main_stroke, egui::StrokeKind::Middle);
                        "端点"
                    }
                    gis_core::snapping::SnapKind::Vertex => {
                        painter.circle_stroke(sp, 5.5, halo_stroke);
                        painter.circle_stroke(sp, 5.5, main_stroke);
                        "顶点"
                    }
                    gis_core::snapping::SnapKind::Edge => {
                        let d = 6.5_f32;
                        let pts = vec![
                            sp + Vec2::new(0.0, -d),
                            sp + Vec2::new(d, 0.0),
                            sp + Vec2::new(0.0, d),
                            sp + Vec2::new(-d, 0.0),
                            sp + Vec2::new(0.0, -d),
                        ];
                        painter.add(egui::Shape::line(pts.clone(), halo_stroke));
                        painter.add(egui::Shape::line(pts, main_stroke));
                        "边"
                    }
                };
                let badge_rect = Rect::from_min_size(sp + Vec2::new(10.0, -20.0), Vec2::new(34.0, 17.0));
                painter.rect_filled(badge_rect, 3.0, Color32::from_rgba_unmultiplied(15, 23, 42, 215));
                painter.rect_stroke(badge_rect, 3.0, Stroke::new(1.0_f32, snap_col), egui::StrokeKind::Inside);
                painter.text(
                    badge_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(10.0),
                    snap_col,
                );
            }
        }
    }

    // 9. Editor HUD
    let mut hud = String::new();
    if let Some([lx, ly]) = events.hover_world.or(state.hover_world) {
        hud.push_str(&format!("{lx:.5}, {ly:.5}"));
    }
    if let Some(snap) = overlay.last_snap {
        if snap.snapped {
            if let Some(k) = snap.kind {
                let k_txt = match k {
                    gis_core::snapping::SnapKind::Endpoint => "捕捉: 端点",
                    gis_core::snapping::SnapKind::Vertex => "捕捉: 顶点",
                    gis_core::snapping::SnapKind::Edge => "捕捉: 边",
                };
                hud.push_str(&format!("  |  {k_txt}"));
            }
        }
    }
    if !hud.is_empty() {
        let hud_w = (hud.chars().count() as f32 * 7.2 + 24.0).clamp(180.0, (rect.width() - 16.0).max(180.0));
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.bottom() - 28.0), Vec2::new(hud_w, 22.0)),
            4.0,
            Color32::from_rgba_unmultiplied(15, 23, 42, 195),
        );
        painter.text(
            Pos2::new(rect.left() + 14.0, rect.bottom() - 17.0),
            egui::Align2::LEFT_CENTER,
            hud,
            egui::FontId::monospace(11.0),
            Color32::WHITE,
        );
    }

    painter.rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(BRAND_SKY.r(), BRAND_SKY.g(), BRAND_SKY.b(), 80)),
        egui::StrokeKind::Inside,
    );

    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_layer(geometries: Vec<Value>) -> MapLayer {
        MapLayer {
            name: "test_layer".into(),
            geometries,
            properties: Vec::new(),
            feature_colors: Vec::new(),
            heatmap: false,
            color: BRAND_SKY,
            visible: true,
        }
    }

    #[test]
    fn caches_all_geometry_types_and_triangulates_polygons() {
        let layer = sample_layer(vec![
            json!({ "type": "Point", "coordinates": [116.4, 39.9] }),
            json!({ "type": "MultiPoint", "coordinates": [[116.0, 39.0], [117.0, 40.0]] }),
            json!({ "type": "LineString", "coordinates": [[116.0, 39.0], [116.5, 39.5], [117.0, 40.0]] }),
            // Concave L-shaped polygon with explicit closing vertex and one hole
            json!({
                "type": "Polygon",
                "coordinates": [
                    [[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [1.0, 1.0], [1.0, 4.0], [0.0, 4.0], [0.0, 0.0]],
                    [[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8], [0.2, 0.2]]
                ]
            }),
            json!({
                "type": "GeometryCollection",
                "geometries": [
                    { "type": "Point", "coordinates": [10.0, 20.0] },
                    { "type": "LineString", "coordinates": [[10.0, 20.0], [11.0, 21.0]] }
                ]
            }),
        ]);

        let fp = layer_fingerprint(&layer);
        let cached = build_cached_layer(&layer, fp);
        assert_eq!(cached.features.len(), 5);
        assert_eq!(cached.features[0].parts.len(), 1);
        assert_eq!(cached.features[1].parts.len(), 2);
        assert_eq!(cached.features[2].parts.len(), 1);
        assert_eq!(cached.features[4].parts.len(), 2);

        match &cached.features[3].parts[0] {
            CachedPart::Polygon(poly) => {
                assert_eq!(poly.outer.len(), 6, "closing duplicate should be stripped");
                assert_eq!(poly.holes.len(), 1);
                assert_eq!(poly.tris.len(), 4, "6-vertex simple polygon triangulates to 4 triangles");
                for &[a, b, c] in &poly.tris {
                    assert!((a as usize) < poly.outer.len());
                    assert!((b as usize) < poly.outer.len());
                    assert!((c as usize) < poly.outer.len());
                }
            }
            _ => panic!("expected polygon part"),
        }
    }

    #[test]
    fn fingerprint_is_stable_on_clone_and_changes_on_edit() {
        let layer_a = sample_layer(vec![json!({ "type": "Point", "coordinates": [116.4, 39.9] })]);
        let layer_b = layer_a.clone();
        let layer_c = sample_layer(vec![json!({ "type": "Point", "coordinates": [116.5, 39.9] })]);
        assert_eq!(layer_fingerprint(&layer_a), layer_fingerprint(&layer_b));
        assert_ne!(layer_fingerprint(&layer_a), layer_fingerprint(&layer_c));
    }

    #[test]
    fn bbox_culling_and_cached_hit_test_work() {
        let layer = sample_layer(vec![json!({
            "type": "Polygon",
            "coordinates": [[[100.0, 20.0], [102.0, 20.0], [102.0, 22.0], [100.0, 22.0], [100.0, 20.0]]]
        })]);
        let cached = build_cached_layer(&layer, layer_fingerprint(&layer));
        let state = MapCanvasState {
            center_x: 101.0,
            center_y: 21.0,
            scale: 100.0,
            ..Default::default()
        };
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0));
        let view_bbox = [98.0, 19.0, 104.0, 23.0];
        assert!(hit_test_cached(&state, rect, &cached.features[0], view_bbox, rect.center()));
        assert!(!hit_test_cached(&state, rect, &cached.features[0], [0.0, 0.0, 1.0, 1.0], rect.center()));
    }

    #[test]
    fn grid_triangulation_handles_large_concave_star() {
        let count = 200;
        let pts: Vec<Pos2> = (0..count)
            .map(|i| {
                let angle = (i as f32) * std::f32::consts::TAU / (count as f32);
                let r = if i % 2 == 0 { 100.0 } else { 45.0 };
                Pos2::new(r * angle.cos(), r * angle.sin())
            })
            .collect();
        let tris = triangulate_ear_clip(&pts);
        assert_eq!(tris.len(), count - 2);
        for &[a, b, c] in &tris {
            assert!((a as usize) < count);
            assert!((b as usize) < count);
            assert!((c as usize) < count);
        }
    }

    #[test]
    fn triangulates_tiny_wgs84_concave_polygon_without_gaps() {
        // Real Chengdu-scale WGS84 polygon (~0.002° span where raw cross_2d << 1e-4)
        let outer = vec![
            [103.9550, 30.6840],
            [103.9570, 30.6840],
            [103.9570, 30.6845],
            [103.9556, 30.6845],
            [103.9556, 30.6860],
            [103.9550, 30.6860],
        ];
        let mut bbox = empty_bbox();
        for p in &outer {
            expand_bbox_pt(&mut bbox, p[0], p[1]);
        }
        let tris = triangulate_world_ring(&outer, bbox);
        assert_eq!(tris.len(), outer.len() - 2);

        let poly_area2: f64 = (0..outer.len())
            .map(|i| {
                let a = outer[i];
                let b = outer[(i + 1) % outer.len()];
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            .abs();
        let tri_area2_sum: f64 = tris
            .iter()
            .map(|&[i, j, k]| {
                let a = outer[i as usize];
                let b = outer[j as usize];
                let c = outer[k as usize];
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
            })
            .sum();
        assert!((poly_area2 - tri_area2_sum).abs() < poly_area2 * 1e-6);
    }
}
