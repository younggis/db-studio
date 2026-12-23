use std::collections::HashMap;

use gis_core::strtree::BBox;
use serde_json::Value;
use tiny_skia::{Mask, Pixmap};

use crate::crs::{mm_to_px_f64, pt_to_px_f64, CanvasGeometry};
use crate::font::FontManager;
use crate::render::resolve_symbol;
use crate::spec::{parse_hex_color, PrintJobSpec, PrintSymbolSpec};
use crate::vector::{FeatureGeom, LoadedLayer};

#[derive(Debug, Clone)]
pub struct PlacedLabel {
    pub left_x: f32,
    pub top_y: f32,
    pub bound_top_y: f32,
    pub bound_bottom_y: f32,
    pub text: String,
    pub font_family: Option<String>,
    pub size_px: f32,
    pub color: [u8; 4],
    pub halo_color: [u8; 4],
    pub halo_width_px: f32,
}

#[derive(Debug, Clone, Copy)]
struct RectBox {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl RectBox {
    #[inline]
    fn intersects(&self, other: &RectBox) -> bool {
        self.min_x < other.max_x
            && self.max_x > other.min_x
            && self.min_y < other.max_y
            && self.max_y > other.min_y
    }
}

struct CollisionGrid {
    cell_size: f32,
    boxes: Vec<RectBox>,
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl CollisionGrid {
    fn new(cell_size: f32) -> Self {
        Self {
            cell_size: cell_size.max(16.0),
            boxes: Vec::new(),
            cells: HashMap::new(),
        }
    }

    fn try_insert(&mut self, b: RectBox, allow_overlap: bool) -> bool {
        if allow_overlap {
            return true;
        }
        let cx0 = (b.min_x / self.cell_size).floor() as i32;
        let cy0 = (b.min_y / self.cell_size).floor() as i32;
        let cx1 = (b.max_x / self.cell_size).floor() as i32;
        let cy1 = (b.max_y / self.cell_size).floor() as i32;

        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                if let Some(list) = self.cells.get(&(cx, cy)) {
                    for &idx in list {
                        if self.boxes[idx].intersects(&b) {
                            return false;
                        }
                    }
                }
            }
        }

        let idx = self.boxes.len();
        self.boxes.push(b);
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                self.cells.entry((cx, cy)).or_default().push(idx);
            }
        }
        true
    }
}

pub fn plan_labels(
    spec: &PrintJobSpec,
    geom: &CanvasGeometry,
    loaded_layers: &[LoadedLayer],
    font_mgr: &mut FontManager,
) -> Vec<PlacedLabel> {
    let mut placed = Vec::new();
    let mut grid = CollisionGrid::new(96.0);
    let dpi = spec.page.dpi;
    let map = geom.map_rect;

    let map_world = BBox::new(
        geom.fitted_extent_3857[0],
        geom.fitted_extent_3857[1],
        geom.fitted_extent_3857[2],
        geom.fitted_extent_3857[3],
    );
    let map_x0 = map.x as f32;
    let map_y0 = map.y as f32;
    let map_x1 = (map.x + map.w) as f32;
    let map_y1 = (map.y + map.h) as f32;

    // Topmost layers get label priority over lower layers
    let mut hit_indices = Vec::new();
    for loaded in loaded_layers.iter().rev() {
        let Some(layer_spec) = spec.layers.get(loaded.spec_index) else {
            continue;
        };
        if !layer_spec.visible || !layer_spec.label.enabled {
            continue;
        }
        let field = layer_spec.label.field.trim();
        if field.is_empty() {
            continue;
        }
        let layer_opacity = layer_spec.opacity.clamp(0.0, 1.0);
        if layer_opacity <= 0.0 {
            continue;
        }

        let size_px = (pt_to_px_f64(
            (layer_spec.label.font_size_pt as f64).clamp(4.0, 144.0),
            dpi,
        ) as f32)
            .max(4.0);
        let halo_width_px = mm_to_px_f64((layer_spec.label.halo_width_mm as f64).max(0.0), dpi) as f32;
        let off_x_px = mm_to_px_f64(layer_spec.label.offset_x_mm as f64, dpi) as f32;
        let off_y_px = mm_to_px_f64(layer_spec.label.offset_y_mm as f64, dpi) as f32;

        let mut color = parse_hex_color(&layer_spec.label.color).unwrap_or([31, 41, 55, 255]);
        color[3] = ((color[3] as f32) * layer_opacity).round().clamp(0.0, 255.0) as u8;
        let mut halo_color =
            parse_hex_color(&layer_spec.label.halo_color).unwrap_or([255, 255, 255, 255]);
        halo_color[3] = ((halo_color[3] as f32) * layer_opacity)
            .round()
            .clamp(0.0, 255.0) as u8;

        let pad_world = (size_px as f64 * 4.0 + halo_width_px as f64) * geom.meters_per_px;
        let query_bbox = map_world.expanded_by(pad_world);

        hit_indices.clear();
        loaded.tree.query(&query_bbox, &mut hit_indices);
        hit_indices.sort_unstable();
        hit_indices.dedup();

        let family = layer_spec
            .label
            .font_family
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        for &feat_idx in &hit_indices {
            let feat = &loaded.features[feat_idx];
            let Some(text) = extract_label_text(feat.props.get(field)) else {
                continue;
            };
            let Some((ax, ay, is_point)) = feature_anchor(&feat.geom) else {
                continue;
            };

            let px = (map.x as f64 + (ax - geom.fitted_extent_3857[0]) / geom.meters_per_px) as f32;
            let py = (map.y as f64 + (geom.fitted_extent_3857[3] - ay) / geom.meters_per_px) as f32;

            let metrics = font_mgr.measure_text(family.as_deref(), &text, size_px);
            let point_lift = if is_point {
                let sym = resolve_symbol(&layer_spec.style, &feat.props);
                match sym {
                    PrintSymbolSpec::Point { size_mm, .. } => {
                        (mm_to_px_f64((*size_mm as f64).max(0.5), dpi) as f32) * 0.5 + 3.0
                    }
                    _ => 4.0,
                }
            } else {
                0.0
            };

            let left_x = px - metrics.width * 0.5 + off_x_px;
            let top_y = if is_point {
                py - point_lift - metrics.height + off_y_px
            } else {
                py - metrics.height * 0.5 + off_y_px
            };

            let pad = halo_width_px.ceil() + 2.0;
            let bbox = RectBox {
                min_x: left_x - pad,
                min_y: top_y - pad,
                max_x: left_x + metrics.width + pad,
                max_y: top_y + metrics.height + pad,
            };

            // Skip labels completely outside map_rect
            if bbox.max_x < map_x0
                || bbox.min_x > map_x1
                || bbox.max_y < map_y0
                || bbox.min_y > map_y1
            {
                continue;
            }

            if grid.try_insert(bbox, layer_spec.label.allow_overlap) {
                placed.push(PlacedLabel {
                    left_x,
                    top_y,
                    bound_top_y: bbox.min_y,
                    bound_bottom_y: bbox.max_y,
                    text,
                    font_family: family.clone(),
                    size_px,
                    color,
                    halo_color,
                    halo_width_px,
                });
            }
        }
    }

    placed
}

pub fn render_labels_band(
    pixmap: &mut Pixmap,
    clip_mask: Option<&Mask>,
    placed_labels: &[PlacedLabel],
    font_mgr: &mut FontManager,
    y_start: u32,
    band_rows: u32,
) {
    let ys = y_start as f32;
    let ye = y_start.saturating_add(band_rows) as f32;

    for lbl in placed_labels {
        if lbl.bound_bottom_y < ys || lbl.bound_top_y > ye {
            continue;
        }
        font_mgr.draw_text_top_left(
            pixmap,
            clip_mask,
            lbl.font_family.as_deref(),
            &lbl.text,
            lbl.left_x,
            lbl.top_y - ys,
            lbl.size_px,
            lbl.color,
            lbl.halo_color,
            lbl.halo_width_px,
        );
    }
}

fn extract_label_text(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn feature_anchor(geom: &FeatureGeom) -> Option<(f64, f64, bool)> {
    match geom {
        FeatureGeom::Point(x, y) => Some((*x, *y, true)),
        FeatureGeom::MultiPoint(pts) => pts.first().map(|&(x, y)| (x, y, true)),
        FeatureGeom::LineString(pts) => line_midpoint(pts).map(|(x, y)| (x, y, false)),
        FeatureGeom::MultiLineString(lines) => {
            let best = lines
                .iter()
                .max_by(|a, b| line_length(a).total_cmp(&line_length(b)))?;
            line_midpoint(best).map(|(x, y)| (x, y, false))
        }
        FeatureGeom::Polygon(rings) => rings
            .first()
            .and_then(|r| polygon_centroid(r))
            .map(|(x, y)| (x, y, false)),
        FeatureGeom::MultiPolygon(polys) => {
            let best = polys
                .iter()
                .filter_map(|p| p.first())
                .max_by(|a, b| polygon_abs_area(a).total_cmp(&polygon_abs_area(b)))?;
            polygon_centroid(best).map(|(x, y)| (x, y, false))
        }
        FeatureGeom::Collection(items) => items.iter().find_map(feature_anchor),
    }
}

fn line_length(pts: &[(f64, f64)]) -> f64 {
    let mut len = 0.0;
    for w in pts.windows(2) {
        len += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
    }
    len
}

fn line_midpoint(pts: &[(f64, f64)]) -> Option<(f64, f64)> {
    if pts.is_empty() {
        return None;
    }
    if pts.len() == 1 {
        return Some(pts[0]);
    }
    let total = line_length(pts);
    if total <= 1e-9 {
        return Some(pts[0]);
    }
    let half = total * 0.5;
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let seg = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        if acc + seg >= half && seg > 1e-9 {
            let t = (half - acc) / seg;
            return Some((
                w[0].0 + (w[1].0 - w[0].0) * t,
                w[0].1 + (w[1].1 - w[0].1) * t,
            ));
        }
        acc += seg;
    }
    pts.last().copied()
}

fn polygon_abs_area(ring: &[(f64, f64)]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let (x0, y0) = ring[i];
        let (x1, y1) = ring[(i + 1) % ring.len()];
        sum += x0 * y1 - x1 * y0;
    }
    (sum * 0.5).abs()
}

fn polygon_centroid(ring: &[(f64, f64)]) -> Option<(f64, f64)> {
    if ring.len() < 3 {
        return ring.first().copied();
    }
    let mut area2 = 0.0;
    let mut cx = 0.0;
    let mut cy = 0.0;
    for i in 0..ring.len() {
        let (x0, y0) = ring[i];
        let (x1, y1) = ring[(i + 1) % ring.len()];
        let cross = x0 * y1 - x1 * y0;
        area2 += cross;
        cx += (x0 + x1) * cross;
        cy += (y0 + y1) * cross;
    }
    if area2.abs() < 1e-9 {
        let n = ring.len() as f64;
        let sx: f64 = ring.iter().map(|p| p.0).sum();
        let sy: f64 = ring.iter().map(|p| p.1).sum();
        return Some((sx / n, sy / n));
    }
    Some((cx / (3.0 * area2), cy / (3.0 * area2)))
}
