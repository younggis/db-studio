pub mod icon;
pub mod label;

use std::f32::consts::PI;

use gis_core::strtree::BBox;
use serde_json::{Map, Value};
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap,
    PixmapPaint, Rect, Stroke, StrokeDash, Transform,
};

use crate::crs::{mm_to_px_f64, CanvasGeometry};
use crate::render::icon::IconCache;
use crate::spec::{
    parse_hex_color, LineCapStyle, LineJoinStyle, OutputFormat, PointShape, PrintJobSpec,
    PrintLayerSpec, PrintStyleRule, PrintStyleSpec, PrintSymbolSpec, StyleKind,
};
use crate::vector::{FeatureGeom, LoadedLayer};

/// Converts premultiplied RGBA8 pixels (from `tiny_skia::Pixmap`) to straight RGBA8 in place.
pub fn unpremultiply_rgba(data: &mut [u8]) {
    for px in data.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let a32 = a as u32;
            let half = a32 / 2;
            px[0] = (((px[0] as u32) * 255 + half) / a32).min(255) as u8;
            px[1] = (((px[1] as u32) * 255 + half) / a32).min(255) as u8;
            px[2] = (((px[2] as u32) * 255 + half) / a32).min(255) as u8;
        }
    }
}

pub fn init_band_background(pixmap: &mut Pixmap, spec: &PrintJobSpec) {
    let supports_alpha = matches!(spec.output.format, OutputFormat::Png | OutputFormat::GeoTiff);
    if spec.output.transparent_background && supports_alpha {
        pixmap.fill(Color::TRANSPARENT);
    } else {
        let [r, g, b, _] = parse_hex_color(&spec.output.background_color).unwrap_or([255, 255, 255, 255]);
        pixmap.fill(Color::from_rgba8(r, g, b, 255));
    }
}

pub fn build_map_clip_mask(geom: &CanvasGeometry, y_start: u32, band_rows: u32) -> Option<Mask> {
    let map = geom.map_rect;
    let y0 = map.y.max(y_start);
    let y1 = map
        .y
        .saturating_add(map.h)
        .min(y_start.saturating_add(band_rows));
    if y0 >= y1 || map.w == 0 {
        return None;
    }
    let rect = Rect::from_xywh(
        map.x as f32,
        (y0 - y_start) as f32,
        map.w as f32,
        (y1 - y0) as f32,
    )?;
    let path = PathBuilder::from_rect(rect);
    let mut mask = Mask::new(geom.width_px, band_rows)?;
    mask.fill_path(&path, FillRule::Winding, false, Transform::identity());
    Some(mask)
}

pub fn render_vectors_band(
    pixmap: &mut Pixmap,
    clip_mask: Option<&Mask>,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    loaded_layers: &[LoadedLayer],
    icon_cache: &mut IconCache,
    y_start: u32,
    band_rows: u32,
) {
    let dpi = spec.page.dpi;
    let map = geom.map_rect;
    let fit_min_mx = geom.fitted_extent_3857[0];
    let fit_max_my = geom.fitted_extent_3857[3];
    let mpp = geom.meters_per_px;
    let y_end = y_start.saturating_add(band_rows);

    let mut hit_indices: Vec<usize> = Vec::new();

    // Spec order: layers[0] bottom -> layers[n-1] top
    for loaded in loaded_layers {
        let Some(layer_spec) = spec.layers.get(loaded.spec_index) else {
            continue;
        };
        if !layer_spec.visible {
            continue;
        }
        let layer_opacity = layer_spec.opacity.clamp(0.0, 1.0);
        if layer_opacity <= 0.0 {
            continue;
        }

        let pad_px = max_layer_pad_px(layer_spec, dpi);
        let y_top_world = fit_max_my - ((y_start as f64 - map.y as f64 - pad_px) * mpp);
        let y_bot_world = fit_max_my - ((y_end as f64 - map.y as f64 + pad_px) * mpp);
        let x_left_world = fit_min_mx - (pad_px * mpp);
        let x_right_world = fit_min_mx + ((map.w as f64) * mpp) + (pad_px * mpp);

        let query_bbox = BBox::new(x_left_world, y_bot_world, x_right_world, y_top_world);
        hit_indices.clear();
        loaded.tree.query(&query_bbox, &mut hit_indices);
        hit_indices.sort_unstable();
        hit_indices.dedup();

        for &feat_idx in &hit_indices {
            let feat = &loaded.features[feat_idx];
            let sym = resolve_symbol(&layer_spec.style, &feat.props);
            draw_feature_geom(
                pixmap,
                clip_mask,
                &feat.geom,
                sym,
                layer_opacity,
                dpi,
                geom,
                icon_cache,
                y_start,
            );
        }
    }
}

fn max_layer_pad_px(layer: &PrintLayerSpec, dpi: u32) -> f64 {
    let mut max_pad = symbol_pad_px(&layer.style.default_symbol, dpi);
    for rule in &layer.style.rules {
        max_pad = max_pad.max(symbol_pad_px(&rule.symbol, dpi));
    }
    max_pad + 4.0
}

fn symbol_pad_px(sym: &PrintSymbolSpec, dpi: u32) -> f64 {
    match sym {
        PrintSymbolSpec::Point {
            size_mm,
            stroke_width_mm,
            ..
        } => {
            let size_px = mm_to_px_f64((*size_mm).max(0.5) as f64, dpi);
            let stroke_px = mm_to_px_f64((*stroke_width_mm).max(0.0) as f64, dpi);
            size_px * 0.75 + stroke_px * 0.5
        }
        PrintSymbolSpec::Line { width_mm, .. } => {
            mm_to_px_f64((*width_mm).max(0.1) as f64, dpi) * 0.5 + 2.0
        }
        PrintSymbolSpec::Polygon {
            stroke_width_mm, ..
        } => mm_to_px_f64((*stroke_width_mm).max(0.0) as f64, dpi) * 0.5 + 2.0,
    }
}

pub fn resolve_symbol<'a>(style: &'a PrintStyleSpec, props: &Map<String, Value>) -> &'a PrintSymbolSpec {
    match style.kind {
        StyleKind::Single => &style.default_symbol,
        StyleKind::Categorized => {
            let Some(field) = style.field.as_deref().filter(|s| !s.is_empty()) else {
                return &style.default_symbol;
            };
            let val = props.get(field).unwrap_or(&Value::Null);
            for rule in &style.rules {
                if match_categorized_rule(val, rule) {
                    return &rule.symbol;
                }
            }
            &style.default_symbol
        }
        StyleKind::Graduated => {
            let Some(field) = style.field.as_deref().filter(|s| !s.is_empty()) else {
                return &style.default_symbol;
            };
            let Some(num) = props.get(field).and_then(value_as_f64) else {
                return &style.default_symbol;
            };
            for rule in &style.rules {
                if match_graduated_rule(num, rule) {
                    return &rule.symbol;
                }
            }
            &style.default_symbol
        }
    }
}

fn match_categorized_rule(val: &Value, rule: &PrintStyleRule) -> bool {
    let Some(ref target) = rule.value else {
        return val.is_null();
    };
    if val == target {
        return true;
    }
    match (val, target) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(fa), Some(fb)) => (fa - fb).abs() < 1e-9,
            _ => false,
        },
        (Value::String(a), Value::Number(b)) => {
            a.trim().parse::<f64>().ok().zip(b.as_f64()).is_some_and(|(x, y)| (x - y).abs() < 1e-9)
        }
        (Value::Number(a), Value::String(b)) => {
            a.as_f64().zip(b.trim().parse::<f64>().ok()).is_some_and(|(x, y)| (x - y).abs() < 1e-9)
        }
        _ => false,
    }
}

fn match_graduated_rule(num: f64, rule: &PrintStyleRule) -> bool {
    if !num.is_finite() {
        return false;
    }
    let min_ok = rule.min.map(|m| num >= m).unwrap_or(true);
    let max_ok = rule
        .max
        .map(|m| if rule.inclusive_max { num <= m } else { num < m })
        .unwrap_or(true);
    min_ok && max_ok
}

fn value_as_f64(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

#[inline]
fn world_to_band_px(mx: f64, my: f64, geom: &CanvasGeometry, y_start: u32) -> (f32, f32) {
    let px = geom.map_rect.x as f64 + (mx - geom.fitted_extent_3857[0]) / geom.meters_per_px;
    let py = geom.map_rect.y as f64 + (geom.fitted_extent_3857[3] - my) / geom.meters_per_px
        - (y_start as f64);
    (px as f32, py as f32)
}

fn draw_feature_geom(
    pixmap: &mut Pixmap,
    clip_mask: Option<&Mask>,
    geom_item: &FeatureGeom,
    sym: &PrintSymbolSpec,
    layer_opacity: f32,
    dpi: u32,
    canvas: &CanvasGeometry,
    icon_cache: &mut IconCache,
    y_start: u32,
) {
    match geom_item {
        FeatureGeom::Point(mx, my) => {
            let (px, py) = world_to_band_px(*mx, *my, canvas, y_start);
            draw_point_symbol(pixmap, clip_mask, px, py, sym, layer_opacity, dpi, icon_cache);
        }
        FeatureGeom::MultiPoint(pts) => {
            for (mx, my) in pts {
                let (px, py) = world_to_band_px(*mx, *my, canvas, y_start);
                draw_point_symbol(pixmap, clip_mask, px, py, sym, layer_opacity, dpi, icon_cache);
            }
        }
        FeatureGeom::LineString(pts) => {
            draw_line_rings(pixmap, clip_mask, std::slice::from_ref(pts), sym, layer_opacity, dpi, canvas, y_start);
        }
        FeatureGeom::MultiLineString(lines) => {
            draw_line_rings(pixmap, clip_mask, lines, sym, layer_opacity, dpi, canvas, y_start);
        }
        FeatureGeom::Polygon(rings) => {
            draw_polygon_rings(pixmap, clip_mask, rings, sym, layer_opacity, dpi, canvas, y_start);
        }
        FeatureGeom::MultiPolygon(polys) => {
            for rings in polys {
                draw_polygon_rings(pixmap, clip_mask, rings, sym, layer_opacity, dpi, canvas, y_start);
            }
        }
        FeatureGeom::Collection(items) => {
            for sub in items {
                draw_feature_geom(pixmap, clip_mask, sub, sym, layer_opacity, dpi, canvas, icon_cache, y_start);
            }
        }
    }
}

fn paint_from_hex(hex: &str, opacity_mul: f32) -> Option<Paint<'static>> {
    let [r, g, b, a] = parse_hex_color(hex)?;
    let alpha = ((a as f32 / 255.0) * opacity_mul.clamp(0.0, 1.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    if alpha == 0 {
        return None;
    }
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, alpha);
    paint.anti_alias = true;
    Some(paint)
}

fn draw_point_symbol(
    pixmap: &mut Pixmap,
    clip_mask: Option<&Mask>,
    px: f32,
    py: f32,
    sym: &PrintSymbolSpec,
    layer_opacity: f32,
    dpi: u32,
    icon_cache: &mut IconCache,
) {
    let (shape, icon_path, size_mm, rotation_deg, color_hex, stroke_hex, stroke_mm) = match sym {
        PrintSymbolSpec::Point {
            shape,
            icon_path,
            size_mm,
            rotation_deg,
            color,
            stroke_color,
            stroke_width_mm,
        } => (
            *shape,
            icon_path.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            *size_mm,
            *rotation_deg,
            color.as_str(),
            stroke_color.as_str(),
            *stroke_width_mm,
        ),
        PrintSymbolSpec::Line { color, width_mm, .. } => (
            PointShape::Circle,
            None,
            (*width_mm).max(2.0),
            0.0,
            color.as_str(),
            "#ffffff",
            0.3,
        ),
        PrintSymbolSpec::Polygon {
            fill_color,
            stroke_color,
            stroke_width_mm,
            ..
        } => (
            PointShape::Circle,
            None,
            4.0,
            0.0,
            fill_color.as_str(),
            stroke_color.as_str(),
            *stroke_width_mm,
        ),
    };

    let size_px = (mm_to_px_f64(size_mm.max(0.5) as f64, dpi) as f32).max(1.0);
    if let Some(ip) = icon_path {
        let target_u32 = size_px.round().clamp(2.0, 2048.0) as u32;
        if let Some(icon_pm) = icon_cache.get_or_load(ip, target_u32) {
            let half = (target_u32 as f32) * 0.5;
            let xform = if rotation_deg.abs() > 0.001 {
                Transform::from_translate(-half, -half)
                    .post_rotate(rotation_deg)
                    .post_translate(px, py)
            } else {
                Transform::from_translate(px - half, py - half)
            };
            let paint = PixmapPaint {
                opacity: layer_opacity,
                blend_mode: tiny_skia::BlendMode::SourceOver,
                quality: FilterQuality::Bilinear,
            };
            pixmap.draw_pixmap(0, 0, icon_pm.as_ref().as_ref(), &paint, xform, clip_mask);
            return;
        }
    }

    let r = size_px * 0.5;
    let Some(path) = build_point_shape_path(shape, r) else {
        return;
    };

    let xform = if rotation_deg.abs() > 0.001 {
        Transform::from_rotate(rotation_deg).post_translate(px, py)
    } else {
        Transform::from_translate(px, py)
    };

    if let Some(paint) = paint_from_hex(color_hex, layer_opacity) {
        pixmap.fill_path(&path, &paint, FillRule::Winding, xform, clip_mask);
    }

    if stroke_mm > 0.0 {
        if let Some(paint) = paint_from_hex(stroke_hex, layer_opacity) {
            let stroke_w = (mm_to_px_f64(stroke_mm as f64, dpi) as f32).max(0.5);
            let stroke = Stroke {
                width: stroke_w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, xform, clip_mask);
        }
    }
}

fn build_point_shape_path(shape: PointShape, r: f32) -> Option<Path> {
    match shape {
        PointShape::Circle => PathBuilder::from_circle(0.0, 0.0, r),
        PointShape::Square => {
            let rect = Rect::from_xywh(-r, -r, r * 2.0, r * 2.0)?;
            Some(PathBuilder::from_rect(rect))
        }
        PointShape::Diamond => {
            let mut pb = PathBuilder::new();
            pb.move_to(0.0, -r);
            pb.line_to(r, 0.0);
            pb.line_to(0.0, r);
            pb.line_to(-r, 0.0);
            pb.close();
            pb.finish()
        }
        PointShape::Triangle => {
            let mut pb = PathBuilder::new();
            let dx = r * 0.866_025_4;
            let dy = r * 0.5;
            pb.move_to(0.0, -r);
            pb.line_to(dx, dy);
            pb.line_to(-dx, dy);
            pb.close();
            pb.finish()
        }
        PointShape::Star => {
            let mut pb = PathBuilder::new();
            let inner = r * 0.42;
            for i in 0..10 {
                let rad = -PI * 0.5 + (i as f32) * (PI / 5.0);
                let dist = if i % 2 == 0 { r } else { inner };
                let x = rad.cos() * dist;
                let y = rad.sin() * dist;
                if i == 0 {
                    pb.move_to(x, y);
                } else {
                    pb.line_to(x, y);
                }
            }
            pb.close();
            pb.finish()
        }
        PointShape::Cross => {
            let a = r * 0.30;
            let mut pb = PathBuilder::new();
            pb.move_to(-a, -r);
            pb.line_to(a, -r);
            pb.line_to(a, -a);
            pb.line_to(r, -a);
            pb.line_to(r, a);
            pb.line_to(a, a);
            pb.line_to(a, r);
            pb.line_to(-a, r);
            pb.line_to(-a, a);
            pb.line_to(-r, a);
            pb.line_to(-r, -a);
            pb.line_to(-a, -a);
            pb.close();
            pb.finish()
        }
    }
}

fn draw_line_rings(
    pixmap: &mut Pixmap,
    clip_mask: Option<&Mask>,
    lines: &[Vec<(f64, f64)>],
    sym: &PrintSymbolSpec,
    layer_opacity: f32,
    dpi: u32,
    canvas: &CanvasGeometry,
    y_start: u32,
) {
    let (color_hex, width_mm, dash_mm, line_cap, line_join) = match sym {
        PrintSymbolSpec::Line {
            color,
            width_mm,
            dash_array_mm,
            line_cap,
            line_join,
        } => (
            color.as_str(),
            *width_mm,
            dash_array_mm.as_slice(),
            *line_cap,
            *line_join,
        ),
        PrintSymbolSpec::Polygon {
            stroke_color,
            stroke_width_mm,
            dash_array_mm,
            ..
        } => (
            stroke_color.as_str(),
            *stroke_width_mm,
            dash_array_mm.as_slice(),
            LineCapStyle::Round,
            LineJoinStyle::Round,
        ),
        PrintSymbolSpec::Point { color, .. } => (
            color.as_str(),
            0.6,
            &[][..],
            LineCapStyle::Round,
            LineJoinStyle::Round,
        ),
    };

    let Some(paint) = paint_from_hex(color_hex, layer_opacity) else {
        return;
    };

    let mut pb = PathBuilder::new();
    let mut has_seg = false;
    for line in lines {
        if line.len() < 2 {
            continue;
        }
        let (x0, y0) = world_to_band_px(line[0].0, line[0].1, canvas, y_start);
        pb.move_to(x0, y0);
        for &(mx, my) in &line[1..] {
            let (px, py) = world_to_band_px(mx, my, canvas, y_start);
            pb.line_to(px, py);
        }
        has_seg = true;
    }
    if !has_seg {
        return;
    }
    let Some(path) = pb.finish() else {
        return;
    };

    let width_px = (mm_to_px_f64(width_mm.max(0.05) as f64, dpi) as f32).max(0.5);
    let dash = build_stroke_dash(dash_mm, dpi);
    let stroke = Stroke {
        width: width_px,
        line_cap: map_line_cap(line_cap),
        line_join: map_line_join(line_join),
        dash,
        ..Stroke::default()
    };

    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), clip_mask);
}

fn draw_polygon_rings(
    pixmap: &mut Pixmap,
    clip_mask: Option<&Mask>,
    rings: &[Vec<(f64, f64)>],
    sym: &PrintSymbolSpec,
    layer_opacity: f32,
    dpi: u32,
    canvas: &CanvasGeometry,
    y_start: u32,
) {
    let (fill_hex, fill_opacity, stroke_hex, stroke_mm, dash_mm) = match sym {
        PrintSymbolSpec::Polygon {
            fill_color,
            fill_opacity,
            stroke_color,
            stroke_width_mm,
            dash_array_mm,
        } => (
            fill_color.as_str(),
            *fill_opacity,
            stroke_color.as_str(),
            *stroke_width_mm,
            dash_array_mm.as_slice(),
        ),
        PrintSymbolSpec::Line {
            color,
            width_mm,
            dash_array_mm,
            ..
        } => (color.as_str(), 0.25, color.as_str(), *width_mm, dash_array_mm.as_slice()),
        PrintSymbolSpec::Point {
            color,
            stroke_color,
            stroke_width_mm,
            ..
        } => (color.as_str(), 0.35, stroke_color.as_str(), *stroke_width_mm, &[][..]),
    };

    let mut pb = PathBuilder::new();
    let mut has_ring = false;
    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        let (x0, y0) = world_to_band_px(ring[0].0, ring[0].1, canvas, y_start);
        pb.move_to(x0, y0);
        for &(mx, my) in &ring[1..] {
            let (px, py) = world_to_band_px(mx, my, canvas, y_start);
            pb.line_to(px, py);
        }
        pb.close();
        has_ring = true;
    }
    if !has_ring {
        return;
    }
    let Some(path) = pb.finish() else {
        return;
    };

    let eff_fill_opacity = fill_opacity.clamp(0.0, 1.0) * layer_opacity;
    if eff_fill_opacity > 0.0 {
        if let Some(paint) = paint_from_hex(fill_hex, eff_fill_opacity) {
            pixmap.fill_path(&path, &paint, FillRule::EvenOdd, Transform::identity(), clip_mask);
        }
    }

    if stroke_mm > 0.0 {
        if let Some(paint) = paint_from_hex(stroke_hex, layer_opacity) {
            let stroke_w = (mm_to_px_f64(stroke_mm as f64, dpi) as f32).max(0.5);
            let stroke = Stroke {
                width: stroke_w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                dash: build_stroke_dash(dash_mm, dpi),
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), clip_mask);
        }
    }
}

fn build_stroke_dash(dash_mm: &[f32], dpi: u32) -> Option<StrokeDash> {
    if dash_mm.is_empty() {
        return None;
    }
    let mut intervals: Vec<f32> = dash_mm
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|mm| (mm_to_px_f64(mm as f64, dpi) as f32).max(0.5))
        .collect();
    if intervals.is_empty() {
        return None;
    }
    if intervals.len() % 2 == 1 {
        let len = intervals.len();
        intervals.extend_from_within(..len);
    }
    StrokeDash::new(intervals, 0.0)
}

fn map_line_cap(cap: LineCapStyle) -> LineCap {
    match cap {
        LineCapStyle::Butt => LineCap::Butt,
        LineCapStyle::Round => LineCap::Round,
        LineCapStyle::Square => LineCap::Square,
    }
}

fn map_line_join(join: LineJoinStyle) -> LineJoin {
    match join {
        LineJoinStyle::Miter => LineJoin::Miter,
        LineJoinStyle::Round => LineJoin::Round,
        LineJoinStyle::Bevel => LineJoin::Bevel,
    }
}
