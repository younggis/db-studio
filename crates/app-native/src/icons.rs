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
    MapPin,
    Ruler,
    Polygon,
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
    ScanSearch,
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
    Wifi,
    #[allow(dead_code)]
    Bot,
    Copy,
    Columns,
    Star,
    Check,
    X,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = Stroke::new(1.5_f32, color);
    let thin = Stroke::new(1.35_f32, color);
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
            // Crisp Lucide-style crescent moon
            let outer = vec![
                p(0.56, 0.14),
                p(0.40, 0.18),
                p(0.26, 0.28),
                p(0.18, 0.43),
                p(0.18, 0.60),
                p(0.26, 0.75),
                p(0.41, 0.84),
                p(0.58, 0.85),
                p(0.74, 0.78),
                p(0.84, 0.65),
                p(0.68, 0.66),
                p(0.53, 0.60),
                p(0.44, 0.47),
                p(0.44, 0.31),
                p(0.56, 0.14),
            ];
            painter.add(egui::Shape::line(outer, s));
        }
        Icon::Sun => {
            painter.circle_stroke(pos2(cx, cy), w * 0.21, s);
            for (dx, dy) in [
                (0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0),
                (-0.707, -0.707), (0.707, -0.707), (-0.707, 0.707), (0.707, 0.707),
            ] {
                painter.line_segment(
                    [
                        pos2(cx + dx * w * 0.31, cy + dy * h * 0.31),
                        pos2(cx + dx * w * 0.42, cy + dy * h * 0.42),
                    ],
                    thin,
                );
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
        Icon::MapPin => {
            // Lucide `MapPinned`: teardrop location pin + inner circle + compact map base
            let pin_pts = vec![
                p(0.50, 0.72),
                p(0.33, 0.50),
                p(0.28, 0.38),
                p(0.31, 0.26),
                p(0.40, 0.17),
                p(0.50, 0.14),
                p(0.60, 0.17),
                p(0.69, 0.26),
                p(0.72, 0.38),
                p(0.67, 0.50),
                p(0.50, 0.72),
            ];
            painter.add(egui::Shape::line(pin_pts, s));
            painter.circle_stroke(p(0.50, 0.36), w * 0.09, thin);
            // Map base tray underneath pin tip
            let base_pts = vec![p(0.26, 0.66), p(0.16, 0.84), p(0.84, 0.84), p(0.74, 0.66)];
            painter.add(egui::Shape::line(base_pts, thin));
        }
        Icon::Ruler => {
            painter.rect_stroke(Rect::from_min_max(p(0.14, 0.32), p(0.86, 0.68)), CornerRadius::same(2), thin, StrokeKind::Middle);
            for (x, y) in [(0.30, 0.58), (0.46, 0.48), (0.62, 0.58), (0.78, 0.48)] {
                painter.line_segment([p(x, 0.32), p(x, y)], thin);
            }
        }
        Icon::Polygon => {
            let pts = vec![p(0.48, 0.14), p(0.82, 0.36), p(0.72, 0.78), p(0.30, 0.84), p(0.16, 0.42), p(0.48, 0.14)];
            painter.add(egui::Shape::line(pts, thin));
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
            // Lucide Wand2-style magic wand with sparkle tips.
            painter.line_segment([p(0.20, 0.80), p(0.62, 0.38)], s);
            painter.line_segment([p(0.28, 0.84), p(0.70, 0.42)], thin);
            painter.line_segment([p(0.76, 0.12), p(0.76, 0.30)], thin);
            painter.line_segment([p(0.67, 0.21), p(0.85, 0.21)], thin);
            painter.line_segment([p(0.24, 0.16), p(0.24, 0.28)], thin);
            painter.line_segment([p(0.18, 0.22), p(0.30, 0.22)], thin);
            painter.circle_filled(p(0.80, 0.66), 1.1, color);
        }
        Icon::Wifi => {
            // Lucide Wifi-style signal arcs + dot (used for connection test action).
            painter.circle_filled(p(0.50, 0.78), 1.15, color);
            for (r, a0, a1) in [(0.24_f32, 0.20_f32, 0.80_f32), (0.44_f32, 0.14_f32, 0.86_f32)] {
                let mut pts = Vec::with_capacity(12);
                for k in 0..=10 {
                    let t = k as f32 / 10.0;
                    let ang = std::f32::consts::PI * (a0 + (a1 - a0) * t);
                    pts.push(pos2(cx + r * w * ang.cos(), cy - r * h * ang.sin() + h * 0.12));
                }
                painter.add(egui::Shape::line(pts, thin));
            }
        }
        Icon::Download => {
            painter.line_segment([p(0.50, 0.18), p(0.50, 0.66)], s);
            painter.add(egui::Shape::line(vec![p(0.32, 0.50), p(0.50, 0.68), p(0.68, 0.50)], s));
            painter.line_segment([p(0.20, 0.82), p(0.80, 0.82)], s);
        }
        Icon::Sparkles => {
            // Crisp 4-point Lucide sparkle star + tiny secondary twinkle
            let star = vec![
                p(0.46, 0.14),
                p(0.55, 0.41),
                p(0.82, 0.50),
                p(0.55, 0.59),
                p(0.46, 0.86),
                p(0.37, 0.59),
                p(0.10, 0.50),
                p(0.37, 0.41),
                p(0.46, 0.14),
            ];
            painter.add(egui::Shape::line(star, thin));
            painter.line_segment([p(0.80, 0.16), p(0.80, 0.30)], thin);
            painter.line_segment([p(0.73, 0.23), p(0.87, 0.23)], thin);
        }
        Icon::History => {
            painter.circle_stroke(pos2(cx, cy), w * 0.35, thin);
            painter.line_segment([pos2(cx, cy), p(0.50, 0.28)], s);
            painter.line_segment([pos2(cx, cy), p(0.34, 0.58)], s);
        }
        Icon::Refresh => {
            // Lucide `RefreshCw`: two mirrored curved arrows.
            let upper = vec![
                p(0.13, 0.50),
                p(0.17, 0.34),
                p(0.29, 0.20),
                p(0.48, 0.125),
                p(0.67, 0.16),
                p(0.80, 0.26),
                p(0.875, 0.36),
            ];
            painter.add(egui::Shape::line(upper, thin));
            painter.add(egui::Shape::line(vec![p(0.875, 0.125), p(0.875, 0.36), p(0.65, 0.36)], thin));
            let lower = vec![
                p(0.875, 0.50),
                p(0.83, 0.66),
                p(0.71, 0.80),
                p(0.52, 0.875),
                p(0.33, 0.84),
                p(0.20, 0.74),
                p(0.125, 0.64),
            ];
            painter.add(egui::Shape::line(lower, thin));
            painter.add(egui::Shape::line(vec![p(0.125, 0.875), p(0.125, 0.64), p(0.35, 0.64)], thin));
        }
        Icon::Lock => {
            // Lucide `Lock`: rounded padlock body + smooth closed U-shackle arch
            painter.rect_stroke(Rect::from_min_max(p(0.20, 0.46), p(0.80, 0.86)), CornerRadius::same(2), s, StrokeKind::Middle);
            let arch = vec![
                p(0.32, 0.46),
                p(0.32, 0.32),
                p(0.36, 0.22),
                p(0.43, 0.16),
                p(0.50, 0.15),
                p(0.57, 0.16),
                p(0.64, 0.22),
                p(0.68, 0.32),
                p(0.68, 0.46),
            ];
            painter.add(egui::Shape::line(arch, s));
            painter.circle_filled(p(0.50, 0.65), (w * 0.065).max(1.1), color);
        }
        Icon::Unlock => {
            // Lucide `Unlock`: rounded padlock body + smooth open U-shackle lifted on right
            painter.rect_stroke(Rect::from_min_max(p(0.20, 0.46), p(0.80, 0.86)), CornerRadius::same(2), s, StrokeKind::Middle);
            let arch = vec![
                p(0.32, 0.46),
                p(0.32, 0.32),
                p(0.36, 0.22),
                p(0.43, 0.16),
                p(0.50, 0.15),
                p(0.58, 0.17),
                p(0.65, 0.24),
                p(0.68, 0.31),
            ];
            painter.add(egui::Shape::line(arch, s));
            painter.circle_filled(p(0.50, 0.65), (w * 0.065).max(1.1), color);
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
        Icon::ScanSearch => {
            // Lucide `ScanSearch`: 4 corner viewfinder brackets + centered search glass
            painter.add(egui::Shape::line(vec![p(0.14, 0.32), p(0.14, 0.18), p(0.30, 0.18)], thin));
            painter.add(egui::Shape::line(vec![p(0.70, 0.18), p(0.86, 0.18), p(0.86, 0.32)], thin));
            painter.add(egui::Shape::line(vec![p(0.14, 0.68), p(0.14, 0.82), p(0.30, 0.82)], thin));
            painter.add(egui::Shape::line(vec![p(0.70, 0.82), p(0.86, 0.82), p(0.86, 0.68)], thin));
            painter.circle_stroke(p(0.46, 0.46), w * 0.16, s);
            painter.line_segment([p(0.58, 0.58), p(0.71, 0.71)], s);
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
        Icon::Check => {
            painter.circle_stroke(p(0.50, 0.50), w * 0.38, s);
            painter.add(egui::Shape::line(vec![p(0.33, 0.51), p(0.45, 0.63), p(0.68, 0.38)], s));
        }
        Icon::Copy => {
            painter.rect_stroke(Rect::from_min_max(p(0.34, 0.16), p(0.84, 0.68)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(p(0.16, 0.32), p(0.66, 0.84)), CornerRadius::same(2), thin, StrokeKind::Middle);
        }
        Icon::Columns => {
            painter.rect_stroke(Rect::from_min_max(p(0.14, 0.18), p(0.86, 0.82)), CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.line_segment([p(0.38, 0.18), p(0.38, 0.82)], thin);
            painter.line_segment([p(0.62, 0.18), p(0.62, 0.82)], thin);
        }
        Icon::Star => {
            let cx = rect.center().x;
            let cy = rect.center().y;
            let outer = w * 0.40;
            let inner = outer * 0.46;
            let mut pts = Vec::with_capacity(11);
            for i in 0..10 {
                let ang = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let rr = if i % 2 == 0 { outer } else { inner };
                pts.push(pos2(cx + rr * ang.cos(), cy + rr * ang.sin()));
            }
            pts.push(pts[0]);
            painter.add(egui::Shape::line(pts, thin));
        }
        Icon::X => {
            painter.circle_stroke(p(0.50, 0.50), w * 0.38, s);
            painter.line_segment([p(0.36, 0.36), p(0.64, 0.64)], s);
            painter.line_segment([p(0.64, 0.36), p(0.36, 0.64)], s);
        }
    }
}

/// Compact Lucide-style toolbar button with vector icon + optional label.
pub fn tool_btn(ui: &mut Ui, icon: Icon, label: Option<&str>, color: Color32, active: bool) -> Response {
    // Matches workbench-theme.css: 26px control height, 14px Lucide-style icon,
    // 6px gap and 8px horizontal padding (topbar overrides padding via spacing).
    let icon_size = 14.0_f32;
    let pad_x = if label.is_some() { 6.0_f32 } else { 5.0_f32 };
    let gap = if label.is_some() { 4.0 } else { 0.0 };
    let text_galley = label.map(|t| {
        ui.painter().layout_no_wrap(t.to_string(), egui::FontId::proportional(11.0), color)
    });
    let text_w = text_galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
    let desired = vec2(pad_x * 2.0 + icon_size + gap + text_w, 26.0);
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
