use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

use crate::crs::{lon_lat_to_mercator, mm_to_px_f64, pt_to_px_f64, CanvasGeometry};
use crate::font::FontManager;
use crate::spec::{
    parse_hex_color, CornerPosition, NorthArrowPosition, PrintJobSpec, PrintSymbolSpec,
    ScaleBarPosition, StyleKind, WEB_MERCATOR_HALF_WORLD,
};

#[derive(Clone, Copy)]
struct CardBox {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

pub fn render_layout_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    font_mgr: &mut FontManager,
    y_start: u32,
    band_rows: u32,
) {
    let dpi = spec.page.dpi;
    let ys = y_start as f32;
    let band_h = band_rows as f32;

    if spec.layout.show_graticule {
        draw_graticule_band(pixmap, geom, spec, font_mgr, ys, band_h);
    }

    if spec.layout.show_border {
        draw_border_band(pixmap, geom, dpi, ys, band_h);
    }

    if spec.has_visible_title() {
        draw_title_band(pixmap, geom, spec, font_mgr, ys, band_h);
    }

    let pad = (mm_to_px_f64(5.0, dpi) as f32).max(8.0);
    let mut scale_box: Option<CardBox> = None;
    let mut arrow_box: Option<CardBox> = None;

    if spec.layout.show_scale_bar {
        let bx = draw_scale_bar_band(pixmap, geom, spec, font_mgr, pad, ys, band_h);
        scale_box = Some(bx);
    }

    if spec.layout.show_north_arrow {
        let bx = draw_north_arrow_band(pixmap, geom, spec, font_mgr, pad, ys, band_h);
        arrow_box = Some(bx);
    }

    if spec.layout.show_legend {
        draw_legend_band(
            pixmap,
            geom,
            spec,
            font_mgr,
            pad,
            scale_box,
            arrow_box,
            ys,
            band_h,
        );
    }
}

fn band_intersects(y: f32, h: f32, ys: f32, band_h: f32) -> bool {
    y + h >= -2.0 + ys && y <= ys + band_h + 2.0
}

fn draw_rect_stroke(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [u8; 4],
    stroke_w: f32,
) {
    let Some(rect) = Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let path = PathBuilder::from_rect(rect);
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: stroke_w.max(0.75),
        line_cap: LineCap::Square,
        line_join: LineJoin::Miter,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn draw_rect_fill(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
    let Some(rect) = Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
}

fn draw_line(
    pixmap: &mut Pixmap,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: [u8; 4],
    width: f32,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: width.max(0.5),
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn draw_title_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    font_mgr: &mut FontManager,
    ys: f32,
    band_h: f32,
) {
    let dpi = spec.page.dpi;
    let zone_top = geom.margin_px as f32;
    let zone_h = geom.title_reserve_px as f32;
    if zone_h <= 4.0 || !band_intersects(zone_top, zone_h, ys, band_h) {
        return;
    }

    let title = spec.title.trim();
    let subtitle = spec.subtitle.trim();
    let title_pt = (spec.layout.title_font_size_pt as f64).clamp(6.0, 96.0);
    let sub_pt = (spec.layout.subtitle_font_size_pt as f64).clamp(5.0, 64.0);
    let title_col = parse_hex_color(&spec.layout.title_color).unwrap_or([15, 23, 42, 255]);
    let sub_col = parse_hex_color(&spec.layout.subtitle_color).unwrap_or([71, 85, 105, 255]);
    let title_sz = (pt_to_px_f64(title_pt, dpi) as f32).min(zone_h * 0.72).max(8.0);
    let sub_sz = (pt_to_px_f64(sub_pt, dpi) as f32).min(zone_h * 0.45).max(6.0);
    let center_x = (geom.width_px as f32) * 0.5;

    let title_metrics = if !title.is_empty() {
        Some(font_mgr.measure_text(None, title, title_sz))
    } else {
        None
    };
    let sub_metrics = if !subtitle.is_empty() {
        Some(font_mgr.measure_text(None, subtitle, sub_sz))
    } else {
        None
    };

    let gap = (mm_to_px_f64(1.2, dpi) as f32).max(2.0);
    let total_text_h = title_metrics.map(|m| m.height).unwrap_or(0.0)
        + sub_metrics.map(|m| m.height).unwrap_or(0.0)
        + if title_metrics.is_some() && sub_metrics.is_some() {
            gap
        } else {
            0.0
        };
    let mut cur_y = zone_top + ((zone_h - total_text_h) * 0.5).max(0.0);

    if let Some(tm) = title_metrics {
        let tx = (center_x - tm.width * 0.5).max(4.0);
        font_mgr.draw_text_top_left(
            pixmap,
            None,
            None,
            title,
            tx,
            cur_y - ys,
            title_sz,
            title_col,
            [255, 255, 255, 0],
            0.0,
        );
        cur_y += tm.height + gap;
    }

    if let Some(sm) = sub_metrics {
        let sx = (center_x - sm.width * 0.5).max(4.0);
        font_mgr.draw_text_top_left(
            pixmap,
            None,
            None,
            subtitle,
            sx,
            cur_y - ys,
            sub_sz,
            sub_col,
            [255, 255, 255, 0],
            0.0,
        );
    }
}

fn draw_border_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    dpi: u32,
    ys: f32,
    band_h: f32,
) {
    let m = geom.map_rect;
    let ix = m.x as f32;
    let iy = m.y as f32;
    let iw = m.w as f32;
    let ih = m.h as f32;

    let inner_w = (mm_to_px_f64(0.45, dpi) as f32).max(1.0);
    if band_intersects(iy - inner_w, ih + inner_w * 2.0, ys, band_h) {
        draw_rect_stroke(pixmap, ix, iy - ys, iw, ih, [30, 41, 59, 255], inner_w);
    }

    let gap = (mm_to_px_f64(1.6, dpi) as f32).max(3.0);
    let ox = (ix - gap).max(2.0);
    let oy = (iy - gap).max(2.0);
    let ow = (ix + iw + gap).min((geom.width_px as f32) - 2.0) - ox;
    let oh = (iy + ih + gap).min((geom.height_px as f32) - 2.0) - oy;
    let outer_w = (mm_to_px_f64(0.8, dpi) as f32).max(1.5);
    if ow > 10.0 && oh > 10.0 && band_intersects(oy - outer_w, oh + outer_w * 2.0, ys, band_h) {
        draw_rect_stroke(pixmap, ox, oy - ys, ow, oh, [15, 23, 42, 255], outer_w);
    }
}

fn pick_graticule_step(span_deg: f64) -> f64 {
    let candidates = [
        0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0,
        30.0,
    ];
    let target = (span_deg / 5.5).max(1e-4);
    let mut best = candidates[0];
    let mut best_diff = f64::INFINITY;
    for &c in &candidates {
        let count = span_deg / c;
        let penalty = if (4.0..=8.0).contains(&count) {
            (count - 5.5).abs()
        } else {
            (c - target).abs() * 10.0 + 10.0
        };
        if penalty < best_diff {
            best_diff = penalty;
            best = c;
        }
    }
    best
}

fn format_lon_label(lon: f64, step: f64) -> String {
    let dir = if lon >= 0.0 { "E" } else { "W" };
    let decimals = if step >= 1.0 { 1 } else if step >= 0.1 { 2 } else { 3 };
    format!("{:.*}°{dir}", decimals, lon.abs())
}

fn format_lat_label(lat: f64, step: f64) -> String {
    let dir = if lat >= 0.0 { "N" } else { "S" };
    let decimals = if step >= 1.0 { 1 } else if step >= 0.1 { 2 } else { 3 };
    format!("{:.*}°{dir}", decimals, lat.abs())
}

fn draw_graticule_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    font_mgr: &mut FontManager,
    ys: f32,
    band_h: f32,
) {
    let dpi = spec.page.dpi;
    let m = geom.map_rect;
    let min_lon = geom.fitted_bbox_4326[0].max(-180.0);
    let min_lat = geom.fitted_bbox_4326[1].max(-85.0);
    let max_lon = geom.fitted_bbox_4326[2].min(180.0);
    let max_lat = geom.fitted_bbox_4326[3].min(85.0);

    let lon_span = (max_lon - min_lon).abs();
    let lat_span = (max_lat - min_lat).abs();
    if lon_span <= 1e-6 || lat_span <= 1e-6 {
        return;
    }

    let lon_step = pick_graticule_step(lon_span);
    let lat_step = pick_graticule_step(lat_span);

    let line_w = (mm_to_px_f64(0.25, dpi) as f32).max(0.75);
    let grid_col = [51, 65, 85, 90];
    let text_sz = (pt_to_px_f64(8.0, dpi) as f32).max(8.0);
    let text_col = [51, 65, 85, 255];

    let map_x0 = m.x as f32;
    let map_y0 = m.y as f32;
    let map_x1 = (m.x + m.w) as f32;
    let map_y1 = (m.y + m.h) as f32;

    let clip_y0 = map_y0.max(ys);
    let clip_y1 = map_y1.min(ys + band_h);

    // Longitude lines
    let first_lon = (min_lon / lon_step).ceil() * lon_step;
    let mut lon = first_lon;
    while lon <= max_lon + 1e-9 {
        let mx = lon * WEB_MERCATOR_HALF_WORLD / 180.0;
        let px = (m.x as f64 + (mx - geom.fitted_extent_3857[0]) / geom.meters_per_px) as f32;
        if px >= map_x0 + 2.0 && px <= map_x1 - 2.0 {
            if clip_y0 < clip_y1 {
                draw_line(pixmap, px, clip_y0 - ys, px, clip_y1 - ys, grid_col, line_w);
            }
            let lbl = format_lon_label(lon, lon_step);
            let met = font_mgr.measure_text(None, &lbl, text_sz);
            let lx = (px - met.width * 0.5).clamp(map_x0, (map_x1 - met.width).max(map_x0));
            let bot_y = map_y1 + (mm_to_px_f64(2.2, dpi) as f32).max(3.0);
            if bot_y + met.height < (geom.height_px as f32) - 1.0
                && band_intersects(bot_y, met.height, ys, band_h)
            {
                font_mgr.draw_text_top_left(
                    pixmap,
                    None,
                    None,
                    &lbl,
                    lx,
                    bot_y - ys,
                    text_sz,
                    text_col,
                    [255, 255, 255, 200],
                    1.0,
                );
            }
        }
        lon += lon_step;
    }

    // Latitude lines
    let first_lat = (min_lat / lat_step).ceil() * lat_step;
    let mut lat = first_lat;
    while lat <= max_lat + 1e-9 {
        let (_, my) = lon_lat_to_mercator(0.0, lat);
        let py = (m.y as f64 + (geom.fitted_extent_3857[3] - my) / geom.meters_per_px) as f32;
        if py >= map_y0 + 2.0 && py <= map_y1 - 2.0 {
            if py >= ys - line_w && py <= ys + band_h + line_w {
                draw_line(pixmap, map_x0, py - ys, map_x1, py - ys, grid_col, line_w);
            }
            let lbl = format_lat_label(lat, lat_step);
            let met = font_mgr.measure_text(None, &lbl, text_sz);
            let ly = (py - met.height * 0.5).clamp(map_y0, (map_y1 - met.height).max(map_y0));
            if band_intersects(ly, met.height, ys, band_h) {
                let lx = if map_x0 >= met.width + 8.0 {
                    map_x0 - met.width - 5.0
                } else {
                    map_x0 + 4.0
                };
                font_mgr.draw_text_top_left(
                    pixmap,
                    None,
                    None,
                    &lbl,
                    lx,
                    ly - ys,
                    text_sz,
                    text_col,
                    [255, 255, 255, 200],
                    1.0,
                );
            }
        }
        lat += lat_step;
    }
}

fn snap_scale_distance_m(target_m: f64) -> f64 {
    let target = target_m.max(1.0);
    let exp = target.log10().floor();
    let pow10 = 10.0f64.powf(exp);
    let norm = target / pow10;
    let nice = if norm < 1.5 {
        1.0
    } else if norm < 3.5 {
        2.0
    } else if norm < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * pow10
}

fn format_distance_label(meters: f64) -> String {
    if meters >= 1000.0 {
        let km = meters / 1000.0;
        if (km - km.round()).abs() < 1e-6 {
            format!("{:.0} km", km)
        } else {
            format!("{:.1} km", km)
        }
    } else {
        format!("{:.0} m", meters)
    }
}

fn draw_scale_bar_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    font_mgr: &mut FontManager,
    pad: f32,
    ys: f32,
    band_h: f32,
) -> CardBox {
    let dpi = spec.page.dpi;
    let m = geom.map_rect;
    let s = (spec.layout.scale_bar_scale as f64).clamp(0.5, 2.5);
    let off = (mm_to_px_f64((spec.layout.scale_bar_offset_mm as f64).max(0.0), dpi) as f32).max(pad.min(2.0));
    let center_lat = 0.5 * (geom.fitted_bbox_4326[1] + geom.fitted_bbox_4326[3]);
    let cos_lat = center_lat.to_radians().cos().abs().max(1e-4);
    let ground_mpp = geom.meters_per_px * cos_lat;

    let min_bar_px = mm_to_px_f64(25.0 * s, dpi);
    let max_bar_px = mm_to_px_f64(80.0 * s, dpi).min((m.w as f64) * 0.55).max(min_bar_px);
    let target_px = ((m.w as f64) * 0.22 * s).clamp(min_bar_px, max_bar_px);

    let total_m = snap_scale_distance_m(target_px * ground_mpp);
    let bar_w = (total_m / ground_mpp)
        .clamp(24.0, (m.w as f64 * 0.65).max(24.0)) as f32;
    let bar_h = (mm_to_px_f64(2.4 * s, dpi) as f32).max(6.0);
    let text_sz = (pt_to_px_f64(8.5 * s, dpi) as f32).max(8.0);

    let right_lbl = format_distance_label(total_m);
    let zero_met = font_mgr.measure_text(None, "0", text_sz);
    let right_met = font_mgr.measure_text(None, &right_lbl, text_sz);

    let inner_pad = (mm_to_px_f64(2.5 * s, dpi) as f32).max(6.0);
    let card_w = bar_w + right_met.width * 0.5 + inner_pad * 2.0 + 4.0;
    let card_h = bar_h + zero_met.height + inner_pad * 2.0 + 4.0;

    let card_x = match spec.layout.scale_bar_position {
        ScaleBarPosition::BottomLeft => (m.x as f32) + off,
        ScaleBarPosition::BottomRight => (m.x + m.w) as f32 - off - card_w,
    };
    let card_y = (m.y + m.h) as f32 - off - card_h;

    if band_intersects(card_y, card_h, ys, band_h) {
        draw_rect_fill(pixmap, card_x, card_y - ys, card_w, card_h, [255, 255, 255, 225]);
        draw_rect_stroke(pixmap, card_x, card_y - ys, card_w, card_h, [203, 213, 225, 255], 1.0);

        let bar_x = card_x + inner_pad;
        let bar_y = card_y + inner_pad + zero_met.height + 4.0;
        let seg_w = bar_w / 4.0;
        for i in 0..4 {
            let col = if i % 2 == 0 {
                [15, 23, 42, 255]
            } else {
                [255, 255, 255, 255]
            };
            draw_rect_fill(pixmap, bar_x + (i as f32) * seg_w, bar_y - ys, seg_w, bar_h, col);
        }
        draw_rect_stroke(pixmap, bar_x, bar_y - ys, bar_w, bar_h, [15, 23, 42, 255], 1.0);

        let lbl_y = card_y + inner_pad;
        font_mgr.draw_text_top_left(
            pixmap,
            None,
            None,
            "0",
            bar_x,
            lbl_y - ys,
            text_sz,
            [15, 23, 42, 255],
            [255, 255, 255, 0],
            0.0,
        );
        font_mgr.draw_text_top_left(
            pixmap,
            None,
            None,
            &right_lbl,
            (bar_x + bar_w - right_met.width * 0.6).max(bar_x + 12.0),
            lbl_y - ys,
            text_sz,
            [15, 23, 42, 255],
            [255, 255, 255, 0],
            0.0,
        );
    }

    CardBox {
        x: card_x,
        y: card_y,
        w: card_w,
        h: card_h,
    }
}

fn draw_north_arrow_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    font_mgr: &mut FontManager,
    pad: f32,
    ys: f32,
    band_h: f32,
) -> CardBox {
    let dpi = spec.page.dpi;
    let m = geom.map_rect;
    let s = (spec.layout.north_arrow_scale as f64).clamp(0.5, 2.5);
    let off = (mm_to_px_f64((spec.layout.north_arrow_offset_mm as f64).max(0.0), dpi) as f32).max(pad.min(2.0));
    let card_size = (mm_to_px_f64(14.0 * s, dpi) as f32).max(24.0);
    let card_x = match spec.layout.north_arrow_position {
        NorthArrowPosition::TopLeft => (m.x as f32) + off,
        NorthArrowPosition::TopRight => (m.x + m.w) as f32 - off - card_size,
    };
    let card_y = (m.y as f32) + off;

    if band_intersects(card_y, card_size, ys, band_h) {
        draw_rect_fill(pixmap, card_x, card_y - ys, card_size, card_size, [255, 255, 255, 225]);
        draw_rect_stroke(pixmap, card_x, card_y - ys, card_size, card_size, [203, 213, 225, 255], 1.0);

        let text_sz = (card_size * 0.28).max(8.0);
        let met = font_mgr.measure_text(None, "N", text_sz);
        let cx = card_x + card_size * 0.5;
        let top_n_y = card_y + card_size * 0.08;
        font_mgr.draw_text_top_left(
            pixmap,
            None,
            None,
            "N",
            cx - met.width * 0.5,
            top_n_y - ys,
            text_sz,
            [15, 23, 42, 255],
            [255, 255, 255, 0],
            0.0,
        );

        let tip_y = card_y + card_size * 0.36 - ys;
        let bot_y = card_y + card_size * 0.88 - ys;
        let notch_y = card_y + card_size * 0.74 - ys;
        let half_w = card_size * 0.20;

        // Left dark half
        let mut pb_l = PathBuilder::new();
        pb_l.move_to(cx, tip_y);
        pb_l.line_to(cx - half_w, bot_y);
        pb_l.line_to(cx, notch_y);
        pb_l.close();
        if let Some(p) = pb_l.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(15, 23, 42, 255);
            paint.anti_alias = true;
            pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }

        // Right light half + outline
        let mut pb_r = PathBuilder::new();
        pb_r.move_to(cx, tip_y);
        pb_r.line_to(cx + half_w, bot_y);
        pb_r.line_to(cx, notch_y);
        pb_r.close();
        if let Some(p) = pb_r.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(226, 232, 240, 255);
            paint.anti_alias = true;
            pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);

            let mut stroke_p = Paint::default();
            stroke_p.set_color_rgba8(15, 23, 42, 255);
            stroke_p.anti_alias = true;
            let stroke = Stroke {
                width: 1.0,
                ..Stroke::default()
            };
            pixmap.stroke_path(&p, &stroke_p, &stroke, Transform::identity(), None);
        }
    }

    CardBox {
        x: card_x,
        y: card_y,
        w: card_size,
        h: card_size,
    }
}

enum LegendRow<'a> {
    Header(String),
    Item {
        label: String,
        symbol: &'a PrintSymbolSpec,
    },
}

#[allow(clippy::too_many_arguments)]
fn draw_legend_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    spec: &PrintJobSpec,
    font_mgr: &mut FontManager,
    pad: f32,
    scale_box: Option<CardBox>,
    arrow_box: Option<CardBox>,
    ys: f32,
    band_h: f32,
) {
    let dpi = spec.page.dpi;
    let m = geom.map_rect;

    let mut rows: Vec<LegendRow<'_>> = Vec::new();
    for layer in spec.layers.iter().rev() {
        if !layer.visible {
            continue;
        }
        if layer.style.kind == StyleKind::Single || layer.style.rules.is_empty() {
            rows.push(LegendRow::Item {
                label: layer.name.clone(),
                symbol: &layer.style.default_symbol,
            });
        } else {
            rows.push(LegendRow::Header(layer.name.clone()));
            let max_rules = 16usize;
            for rule in layer.style.rules.iter().take(max_rules) {
                rows.push(LegendRow::Item {
                    label: rule.label.clone(),
                    symbol: &rule.symbol,
                });
            }
            if layer.style.rules.len() > max_rules {
                rows.push(LegendRow::Header(format!(
                    "… 共 {} 项",
                    layer.style.rules.len()
                )));
            }
        }
    }

    if rows.is_empty() {
        return;
    }

    let s = (spec.layout.legend_scale as f64).clamp(0.5, 2.5);
    let off = (mm_to_px_f64((spec.layout.legend_offset_mm as f64).max(0.0), dpi) as f32).max(pad.min(2.0));
    let title_sz = (pt_to_px_f64(10.0 * s, dpi) as f32).max(9.0);
    let item_sz = (pt_to_px_f64(8.5 * s, dpi) as f32).max(8.0);
    let inner_pad = (mm_to_px_f64(3.0 * s, dpi) as f32).max(6.0);
    let swatch_w = (mm_to_px_f64(5.5 * s, dpi) as f32).max(10.0);
    let swatch_h = (mm_to_px_f64(3.6 * s, dpi) as f32).max(8.0);
    let row_gap = (mm_to_px_f64(1.6 * s, dpi) as f32).max(3.0);

    let title_met = font_mgr.measure_text(None, "图例", title_sz);
    let mut max_text_w = title_met.width;
    let mut content_h = title_met.height + row_gap * 1.5;

    for row in &rows {
        match row {
            LegendRow::Header(txt) => {
                let met = font_mgr.measure_text(None, txt, item_sz);
                max_text_w = max_text_w.max(met.width);
                content_h += met.height + row_gap;
            }
            LegendRow::Item { label, .. } => {
                let met = font_mgr.measure_text(None, label, item_sz);
                max_text_w = max_text_w.max(swatch_w + 8.0 + met.width);
                content_h += met.height.max(swatch_h) + row_gap;
            }
        }
    }

    let card_w = (max_text_w + inner_pad * 2.0 + 4.0).min((m.w as f32) * 0.45);
    let card_h = (content_h + inner_pad * 2.0).min((m.h as f32) * 0.75);

    let mut card_x = match spec.layout.legend_position {
        CornerPosition::TopLeft | CornerPosition::BottomLeft => (m.x as f32) + off,
        CornerPosition::TopRight | CornerPosition::BottomRight => {
            (m.x + m.w) as f32 - off - card_w
        }
    };
    let mut card_y = match spec.layout.legend_position {
        CornerPosition::TopLeft | CornerPosition::TopRight => (m.y as f32) + off,
        CornerPosition::BottomLeft | CornerPosition::BottomRight => {
            (m.y + m.h) as f32 - off - card_h
        }
    };

    // Avoid overlapping ScaleBar or NorthArrow if placed in the same corner
    if let Some(sb) = scale_box {
        if boxes_overlap(card_x, card_y, card_w, card_h, sb.x, sb.y, sb.w, sb.h) {
            card_y = (sb.y - 6.0 - card_h).max((m.y as f32) + pad);
        }
    }
    if let Some(na) = arrow_box {
        if boxes_overlap(card_x, card_y, card_w, card_h, na.x, na.y, na.w, na.h) {
            card_y = (na.y + na.h + 6.0).min((m.y + m.h) as f32 - pad - card_h);
        }
    }
    card_x = card_x.clamp(m.x as f32 + 2.0, ((m.x + m.w) as f32 - card_w - 2.0).max(m.x as f32));

    if !band_intersects(card_y, card_h, ys, band_h) {
        return;
    }

    draw_rect_fill(pixmap, card_x, card_y - ys, card_w, card_h, [255, 255, 255, 232]);
    draw_rect_stroke(pixmap, card_x, card_y - ys, card_w, card_h, [203, 213, 225, 255], 1.0);

    let mut cur_y = card_y + inner_pad;
    let max_y = card_y + card_h - inner_pad * 0.5;
    let x0 = card_x + inner_pad;

    if band_intersects(cur_y, title_met.height, ys, band_h) {
        font_mgr.draw_text_top_left(
            pixmap,
            None,
            None,
            "图例",
            x0,
            cur_y - ys,
            title_sz,
            [15, 23, 42, 255],
            [255, 255, 255, 0],
            0.0,
        );
    }
    cur_y += title_met.height + row_gap * 1.5;

    for row in &rows {
        if cur_y >= max_y {
            break;
        }
        match row {
            LegendRow::Header(txt) => {
                let met = font_mgr.measure_text(None, txt, item_sz);
                if band_intersects(cur_y, met.height, ys, band_h) {
                    font_mgr.draw_text_top_left(
                        pixmap,
                        None,
                        None,
                        txt,
                        x0,
                        cur_y - ys,
                        item_sz,
                        [51, 65, 85, 255],
                        [255, 255, 255, 0],
                        0.0,
                    );
                }
                cur_y += met.height + row_gap;
            }
            LegendRow::Item { label, symbol } => {
                let met = font_mgr.measure_text(None, label, item_sz);
                let rh = met.height.max(swatch_h);
                if band_intersects(cur_y, rh, ys, band_h) {
                    draw_legend_swatch(
                        pixmap,
                        symbol,
                        x0,
                        cur_y + (rh - swatch_h) * 0.5 - ys,
                        swatch_w,
                        swatch_h,
                    );
                    font_mgr.draw_text_top_left(
                        pixmap,
                        None,
                        None,
                        label,
                        x0 + swatch_w + 8.0,
                        cur_y + (rh - met.height) * 0.5 - ys,
                        item_sz,
                        [30, 41, 59, 255],
                        [255, 255, 255, 0],
                        0.0,
                    );
                }
                cur_y += rh + row_gap;
            }
        }
    }
}

fn draw_legend_swatch(
    pixmap: &mut Pixmap,
    sym: &PrintSymbolSpec,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    match sym {
        PrintSymbolSpec::Point {
            color,
            stroke_color,
            ..
        } => {
            let fill = parse_hex_color(color).unwrap_or([22, 119, 255, 255]);
            let stroke = parse_hex_color(stroke_color).unwrap_or([255, 255, 255, 255]);
            let r = (w.min(h) * 0.42).max(3.0);
            if let Some(path) = PathBuilder::from_circle(x + w * 0.5, y + h * 0.5, r) {
                let mut fp = Paint::default();
                fp.set_color_rgba8(fill[0], fill[1], fill[2], fill[3]);
                fp.anti_alias = true;
                pixmap.fill_path(&path, &fp, FillRule::Winding, Transform::identity(), None);

                let mut sp = Paint::default();
                sp.set_color_rgba8(stroke[0], stroke[1], stroke[2], stroke[3]);
                sp.anti_alias = true;
                pixmap.stroke_path(
                    &path,
                    &sp,
                    &Stroke {
                        width: 1.0,
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
        PrintSymbolSpec::Line { color, .. } => {
            let col = parse_hex_color(color).unwrap_or([22, 119, 255, 255]);
            let cy = y + h * 0.5;
            draw_line(pixmap, x, cy, x + w, cy, col, (h * 0.25).clamp(1.5, 4.0));
        }
        PrintSymbolSpec::Polygon {
            fill_color,
            fill_opacity,
            stroke_color,
            ..
        } => {
            let mut fc = parse_hex_color(fill_color).unwrap_or([22, 119, 255, 255]);
            fc[3] = ((fc[3] as f32) * fill_opacity.clamp(0.0, 1.0)).round() as u8;
            let sc = parse_hex_color(stroke_color).unwrap_or([9, 88, 217, 255]);
            draw_rect_fill(pixmap, x, y, w, h, fc);
            draw_rect_stroke(pixmap, x, y, w, h, sc, 1.0);
        }
    }
}

fn boxes_overlap(
    ax: f32,
    ay: f32,
    aw: f32,
    ah: f32,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
) -> bool {
    ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by
}

#[allow(dead_code)]
fn _unused_color_check() -> Color {
    Color::TRANSPARENT
}
