//! Crisp Lucide-style vector icon painter using `egui::Painter`.
//!
//! Avoids inconsistent Unicode emoji / tofu rendering on Windows fonts
//! and matches the 1.25px stroke Lucide icon aesthetic of DB Studio.

use egui::{pos2, vec2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Database,
    Moon,
    Sun,
    Maximize,
    Activity,
    Archive,
    DataSync,
    SchemaSync,
    TableDesign,
    Clock,
    BarChart,
    Sliders,
    Map,
    ShieldCheck,
    Help,
    Code,
    Play,
    Plus,
    FolderOpen,
    Save,
    Format,
    Download,
    Sparkles,
    History,
    Refresh,
    Lock,
    Unlock,
    Inbox,
    Layers,
    Braces,
    ChevronUp,
    ChevronDown,
    ChevronRight,
    Search,
    Upload,
    FileUp,
    Trash,
    Eye,
    EyeOff,
    Info,
    AlertTriangle,
    Expand,
    Shrink,
    Table,
    Folder,
    Bot,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    let thin = Stroke::new(1.1_f32, color);
    let cx = rect.center().x;
    let cy = rect.center().y;
    let w = rect.width();
    let h = rect.height();
    let p = |nx: f32, ny: f32| pos2(rect.left() + nx * w, rect.top() + ny * h);

    match icon {
        Icon::Database => {
            // Cylinder: top ellipse-like rect + sides + bottom + mid band
            painter.rect_stroke(Rect::from_min_max(p(0.18, 0.16), p(0.82, 0.36)), CornerRadius::same(4), thin, StrokeKind::Middle);
            painter.line_segment([p(0.18, 0.26), p(0.18, 0.78)], thin);
            painter.line_segment([p(0.82, 0.26), p(0.82, 0.78)], thin);
            painter.line_segment([p(0.18, 0.54), p(0.82, 0.54)], thin);
            painter.line_segment([p(0.24, 0.84), p(0.76, 0.84)], thin);
        }
        Icon::Moon => {
            painter.circle_stroke(pos2(cx, cy), w * 0.34, s);
            painter.circle_filled(pos2(cx + w * 0.14, cy - h * 0.10), w * 0.22, Color32::TRANSPARENT);
            painter.line_segment([p(0.58, 0.18), p(0.46, 0.50)], thin);
            painter.line_segment([p(0.46, 0.50), p(0.76, 0.62)], thin);
        }
        Icon::Sun => {
            painter.circle_stroke(pos2(cx, cy), w * 0.22, s);
            for (dx, dy) in [(0.0, -0.38), (0.0, 0.38), (-0.38, 0.0), (0.38, 0.0)] {
                painter.line_segment([pos2(cx + dx * w * 0.72, cy + dy * h * 0.72), pos2(cx + dx * w, cy + dy * h)], thin);
            }
        }
        Icon::Maximize => {
            painter.line_segment([p(0.20, 0.38), p(0.20, 0.20)], s);
            painter.line_segment([p(0.20, 0.20), p(0.38, 0.20)], s);
            painter.line_segment([p(0.80, 0.38), p(0.80, 0.20)], s);
            painter.line_segment([p(0.80, 0.20), p(0.62, 0.20)], s);
            painter.line_segment([p(0.20, 0.62), p(0.20, 0.80)], s);
            painter.line_segment([p(0.20, 0.80), p(0.38, 0.80)], s);
            painter.line_segment([p(0.80, 0.62), p(0.80, 0.80)], s);
            painter.line_segment([p(0.80, 0.80), p(0.62, 0.80)], s);
        }
        Icon::Activity => {
            let pts = vec![p(0.10, 0.52), p(0.30, 0.52), p(0.42, 0.20), p(0.58, 0.80), p(0.70, 0.52), p(0.90, 0.52)];
            painter.add(egui::Shape::line(pts, s));
        }
        Icon::Archive => {
            painter.rect_stroke(Rect::from_min_max(p(0.14, 0.18), p(0.86, 0.36)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(p(0.20, 0.36), p(0.80, 0.82)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.40, 0.54), p(0.60, 0.54)], s);
        }
        Icon::DataSync => {
            painter.line_segment([p(0.20, 0.34), p(0.80, 0.34)], s);
            painter.line_segment([p(0.66, 0.20), p(0.80, 0.34)], s);
            painter.line_segment([p(0.66, 0.48), p(0.80, 0.34)], s);
            painter.line_segment([p(0.80, 0.66), p(0.20, 0.66)], s);
            painter.line_segment([p(0.34, 0.52), p(0.20, 0.66)], s);
            painter.line_segment([p(0.34, 0.80), p(0.20, 0.66)], s);
        }
        Icon::SchemaSync => {
            painter.rect_stroke(Rect::from_min_max(p(0.14, 0.18), p(0.44, 0.48)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(p(0.56, 0.52), p(0.86, 0.82)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.46, 0.33), p(0.70, 0.33)], thin);
            painter.line_segment([p(0.70, 0.33), p(0.70, 0.50)], thin);
        }
        Icon::TableDesign => {
            painter.rect_stroke(Rect::from_min_max(p(0.16, 0.18), p(0.84, 0.82)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.16, 0.40), p(0.84, 0.40)], thin);
            painter.line_segment([p(0.42, 0.18), p(0.42, 0.82)], thin);
            painter.line_segment([p(0.16, 0.61), p(0.84, 0.61)], thin);
        }
        Icon::Clock => {
            painter.circle_stroke(pos2(cx, cy), w * 0.36, thin);
            painter.line_segment([pos2(cx, cy), p(0.50, 0.28)], s);
            painter.line_segment([pos2(cx, cy), p(0.68, 0.56)], s);
        }
        Icon::BarChart => {
            painter.line_segment([p(0.16, 0.82), p(0.84, 0.82)], thin);
            painter.rect_filled(Rect::from_min_max(p(0.22, 0.52), p(0.36, 0.80)), CornerRadius::same(1), color);
            painter.rect_filled(Rect::from_min_max(p(0.44, 0.26), p(0.58, 0.80)), CornerRadius::same(1), color);
            painter.rect_filled(Rect::from_min_max(p(0.66, 0.40), p(0.80, 0.80)), CornerRadius::same(1), color);
        }
        Icon::Sliders => {
            painter.line_segment([p(0.16, 0.30), p(0.84, 0.30)], thin);
            painter.line_segment([p(0.16, 0.52), p(0.84, 0.52)], thin);
            painter.line_segment([p(0.16, 0.74), p(0.84, 0.74)], thin);
            painter.circle_filled(p(0.36, 0.30), 2.1, color);
            painter.circle_filled(p(0.64, 0.52), 2.1, color);
            painter.circle_filled(p(0.44, 0.74), 2.1, color);
        }
        Icon::Map => {
            let pts = vec![p(0.14, 0.24), p(0.38, 0.16), p(0.62, 0.26), p(0.86, 0.18), p(0.86, 0.76), p(0.62, 0.84), p(0.38, 0.74), p(0.14, 0.82), p(0.14, 0.24)];
            painter.add(egui::Shape::line(pts, thin));
            painter.line_segment([p(0.38, 0.16), p(0.38, 0.74)], thin);
            painter.line_segment([p(0.62, 0.26), p(0.62, 0.84)], thin);
        }
        Icon::ShieldCheck => {
            let pts = vec![p(0.50, 0.14), p(0.82, 0.26), p(0.80, 0.58), p(0.50, 0.86), p(0.20, 0.58), p(0.18, 0.26), p(0.50, 0.14)];
            painter.add(egui::Shape::line(pts, thin));
            painter.add(egui::Shape::line(vec![p(0.36, 0.50), p(0.46, 0.60), p(0.66, 0.38)], s));
        }
        Icon::Help => {
            painter.circle_stroke(pos2(cx, cy), w * 0.36, thin);
            painter.text(pos2(cx, cy), egui::Align2::CENTER_CENTER, "?", egui::FontId::proportional(w * 0.62), color);
        }
        Icon::Code => {
            painter.add(egui::Shape::line(vec![p(0.34, 0.28), p(0.16, 0.50), p(0.34, 0.72)], s));
            painter.add(egui::Shape::line(vec![p(0.66, 0.28), p(0.84, 0.50), p(0.66, 0.72)], s));
            painter.line_segment([p(0.56, 0.22), p(0.44, 0.78)], thin);
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(vec![p(0.28, 0.18), p(0.82, 0.50), p(0.28, 0.82)], color, Stroke::NONE));
        }
        Icon::Plus => {
            painter.line_segment([p(0.50, 0.20), p(0.50, 0.80)], s);
            painter.line_segment([p(0.20, 0.50), p(0.80, 0.50)], s);
        }
        Icon::FolderOpen => {
            let pts = vec![p(0.14, 0.26), p(0.40, 0.26), p(0.48, 0.36), p(0.86, 0.36), p(0.86, 0.78), p(0.14, 0.78), p(0.14, 0.26)];
            painter.add(egui::Shape::line(pts, thin));
        }
        Icon::Save => {
            painter.rect_stroke(Rect::from_min_max(p(0.18, 0.18), p(0.82, 0.82)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(p(0.32, 0.18), p(0.66, 0.40)), CornerRadius::same(1), thin, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(p(0.30, 0.56), p(0.70, 0.82)), CornerRadius::same(1), thin, StrokeKind::Middle);
        }
        Icon::Format => {
            painter.line_segment([p(0.18, 0.28), p(0.82, 0.28)], s);
            painter.line_segment([p(0.30, 0.50), p(0.82, 0.50)], s);
            painter.line_segment([p(0.18, 0.72), p(0.68, 0.72)], s);
        }
        Icon::Download => {
            painter.line_segment([p(0.50, 0.18), p(0.50, 0.66)], s);
            painter.add(egui::Shape::line(vec![p(0.32, 0.50), p(0.50, 0.68), p(0.68, 0.50)], s));
            painter.line_segment([p(0.20, 0.82), p(0.80, 0.82)], s);
        }
        Icon::Sparkles => {
            painter.line_segment([p(0.50, 0.14), p(0.50, 0.86)], s);
            painter.line_segment([p(0.14, 0.50), p(0.86, 0.50)], s);
            painter.line_segment([p(0.28, 0.28), p(0.72, 0.72)], thin);
            painter.line_segment([p(0.72, 0.28), p(0.28, 0.72)], thin);
        }
        Icon::History => {
            painter.circle_stroke(pos2(cx, cy), w * 0.35, thin);
            painter.line_segment([pos2(cx, cy), p(0.50, 0.28)], s);
            painter.line_segment([pos2(cx, cy), p(0.34, 0.58)], s);
        }
        Icon::Refresh => {
            painter.circle_stroke(pos2(cx, cy), w * 0.33, thin);
            painter.add(egui::Shape::line(vec![p(0.68, 0.16), p(0.82, 0.32), p(0.64, 0.36)], s));
        }
        Icon::Lock => {
            painter.rect_stroke(Rect::from_min_max(p(0.24, 0.46), p(0.76, 0.84)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(p(0.34, 0.18), p(0.66, 0.46)), CornerRadius::same(4), thin, StrokeKind::Middle);
        }
        Icon::Unlock => {
            painter.rect_stroke(Rect::from_min_max(p(0.24, 0.46), p(0.76, 0.84)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.34, 0.46), p(0.34, 0.24)], thin);
            painter.line_segment([p(0.34, 0.24), p(0.64, 0.24)], thin);
        }
        Icon::Inbox => {
            let pts = vec![p(0.22, 0.24), p(0.78, 0.24), p(0.88, 0.56), p(0.88, 0.78), p(0.12, 0.78), p(0.12, 0.56), p(0.22, 0.24)];
            painter.add(egui::Shape::line(pts, s));
            painter.add(egui::Shape::line(vec![p(0.12, 0.56), p(0.34, 0.56), p(0.42, 0.66), p(0.58, 0.66), p(0.66, 0.56), p(0.88, 0.56)], thin));
        }
        Icon::Layers => {
            painter.add(egui::Shape::line(vec![p(0.50, 0.16), p(0.84, 0.34), p(0.50, 0.52), p(0.16, 0.34), p(0.50, 0.16)], thin));
            painter.add(egui::Shape::line(vec![p(0.16, 0.54), p(0.50, 0.72), p(0.84, 0.54)], thin));
            painter.add(egui::Shape::line(vec![p(0.16, 0.70), p(0.50, 0.86), p(0.84, 0.70)], thin));
        }
        Icon::Braces => {
            painter.text(pos2(cx, cy), egui::Align2::CENTER_CENTER, "{}", egui::FontId::monospace(w * 0.72), color);
        }
        Icon::ChevronUp => {
            painter.add(egui::Shape::line(vec![p(0.24, 0.62), p(0.50, 0.36), p(0.76, 0.62)], s));
        }
        Icon::ChevronDown => {
            painter.add(egui::Shape::line(vec![p(0.24, 0.38), p(0.50, 0.64), p(0.76, 0.38)], s));
        }
        Icon::ChevronRight => {
            painter.add(egui::Shape::line(vec![p(0.38, 0.24), p(0.64, 0.50), p(0.38, 0.76)], s));
        }
        Icon::Search => {
            painter.circle_stroke(p(0.44, 0.44), w * 0.26, s);
            painter.line_segment([p(0.63, 0.63), p(0.84, 0.84)], s);
        }
        Icon::Upload => {
            painter.line_segment([p(0.50, 0.68), p(0.50, 0.18)], s);
            painter.add(egui::Shape::line(vec![p(0.30, 0.36), p(0.50, 0.16), p(0.70, 0.36)], s));
            painter.add(egui::Shape::line(vec![p(0.18, 0.64), p(0.18, 0.82), p(0.82, 0.82), p(0.82, 0.64)], thin));
        }
        Icon::FileUp => {
            painter.add(egui::Shape::line(
                vec![p(0.24, 0.14), p(0.62, 0.14), p(0.78, 0.30), p(0.78, 0.86), p(0.24, 0.86), p(0.24, 0.14)],
                thin,
            ));
            painter.add(egui::Shape::line(vec![p(0.62, 0.14), p(0.62, 0.30), p(0.78, 0.30)], thin));
            painter.line_segment([p(0.51, 0.72), p(0.51, 0.44)], s);
            painter.add(egui::Shape::line(vec![p(0.38, 0.56), p(0.51, 0.42), p(0.64, 0.56)], s));
        }
        Icon::Trash => {
            painter.line_segment([p(0.18, 0.28), p(0.82, 0.28)], s);
            painter.line_segment([p(0.38, 0.18), p(0.62, 0.18)], thin);
            painter.rect_stroke(Rect::from_min_max(p(0.26, 0.28), p(0.74, 0.84)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.42, 0.42), p(0.42, 0.72)], thin);
            painter.line_segment([p(0.58, 0.42), p(0.58, 0.72)], thin);
        }
        Icon::Eye => {
            painter.add(egui::Shape::line(vec![p(0.12, 0.50), p(0.32, 0.28), p(0.68, 0.28), p(0.88, 0.50)], thin));
            painter.add(egui::Shape::line(vec![p(0.12, 0.50), p(0.32, 0.72), p(0.68, 0.72), p(0.88, 0.50)], thin));
            painter.circle_stroke(pos2(cx, cy), w * 0.14, s);
        }
        Icon::EyeOff => {
            painter.add(egui::Shape::line(vec![p(0.12, 0.50), p(0.32, 0.28), p(0.68, 0.28), p(0.88, 0.50)], thin));
            painter.add(egui::Shape::line(vec![p(0.12, 0.50), p(0.32, 0.72), p(0.68, 0.72), p(0.88, 0.50)], thin));
            painter.line_segment([p(0.18, 0.82), p(0.82, 0.18)], s);
        }
        Icon::Info => {
            painter.circle_stroke(pos2(cx, cy), w * 0.38, s);
            painter.circle_filled(p(0.50, 0.33), w * 0.055, color);
            painter.line_segment([p(0.50, 0.46), p(0.50, 0.70)], s);
        }
        Icon::AlertTriangle => {
            painter.add(egui::Shape::line(vec![p(0.50, 0.16), p(0.86, 0.82), p(0.14, 0.82), p(0.50, 0.16)], s));
            painter.line_segment([p(0.50, 0.38), p(0.50, 0.60)], s);
            painter.circle_filled(p(0.50, 0.72), w * 0.05, color);
        }
        Icon::Expand => {
            painter.line_segment([p(0.58, 0.20), p(0.80, 0.20)], s);
            painter.line_segment([p(0.80, 0.20), p(0.80, 0.42)], s);
            painter.line_segment([p(0.54, 0.46), p(0.80, 0.20)], thin);
            painter.line_segment([p(0.42, 0.80), p(0.20, 0.80)], s);
            painter.line_segment([p(0.20, 0.80), p(0.20, 0.58)], s);
            painter.line_segment([p(0.46, 0.54), p(0.20, 0.80)], thin);
        }
        Icon::Shrink => {
            painter.line_segment([p(0.56, 0.44), p(0.80, 0.20)], thin);
            painter.line_segment([p(0.56, 0.26), p(0.56, 0.44)], s);
            painter.line_segment([p(0.56, 0.44), p(0.74, 0.44)], s);
            painter.line_segment([p(0.44, 0.56), p(0.20, 0.80)], thin);
            painter.line_segment([p(0.44, 0.74), p(0.44, 0.56)], s);
            painter.line_segment([p(0.44, 0.56), p(0.26, 0.56)], s);
        }
        Icon::Table => {
            painter.rect_stroke(Rect::from_min_max(p(0.16, 0.20), p(0.84, 0.80)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.16, 0.42), p(0.84, 0.42)], thin);
            painter.line_segment([p(0.44, 0.42), p(0.44, 0.80)], thin);
        }
        Icon::Folder => {
            let pts = vec![p(0.16, 0.28), p(0.42, 0.28), p(0.50, 0.38), p(0.84, 0.38), p(0.84, 0.78), p(0.16, 0.78), p(0.16, 0.28)];
            painter.add(egui::Shape::line(pts, thin));
        }
        Icon::Bot => {
            painter.rect_stroke(Rect::from_min_max(p(0.20, 0.34), p(0.80, 0.78)), CornerRadius::same(4), thin, StrokeKind::Middle);
            painter.line_segment([p(0.50, 0.16), p(0.50, 0.34)], thin);
            painter.circle_filled(p(0.50, 0.15), w * 0.055, color);
            painter.circle_filled(p(0.38, 0.54), w * 0.055, color);
            painter.circle_filled(p(0.62, 0.54), w * 0.055, color);
        }
    }
}

/// Compact Lucide-style toolbar button with vector icon + optional label.
pub fn tool_btn(ui: &mut Ui, icon: Icon, label: Option<&str>, color: Color32, active: bool) -> Response {
    let icon_size = 13.0_f32;
    let pad_x = 4.0_f32;
    let gap = if label.is_some() { 3.5 } else { 0.0 };
    let text_galley = label.map(|t| {
        ui.painter().layout_no_wrap(t.to_string(), egui::FontId::proportional(11.0), color)
    });
    let text_w = text_galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
    let desired = vec2(pad_x * 2.0 + icon_size + gap + text_w, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    if active {
        ui.painter().rect_filled(rect, CornerRadius::same(5), ui.visuals().selection.bg_fill);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(5), ui.visuals().widgets.hovered.bg_fill);
    }

    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + pad_x, rect.center().y - icon_size * 0.5),
        vec2(icon_size, icon_size),
    );
    paint_icon(ui.painter(), icon_rect, icon, color);

    if let Some(galley) = text_galley {
        let tx = icon_rect.right() + gap;
        let ty = rect.center().y - galley.size().y * 0.5;
        ui.painter().galley(pos2(tx, ty), galley, color);
    }
    resp
}
