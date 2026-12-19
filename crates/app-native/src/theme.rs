//! Modern light/dark theme and automatic CJK font loading for DB Studio Next.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals};
use std::sync::Arc;

pub const BRAND_SKY: Color32 = Color32::from_rgb(2, 132, 199);      // #0284C7
pub const BRAND_EMERALD: Color32 = Color32::from_rgb(16, 185, 129); // #10B981
#[allow(dead_code)]
pub const BRAND_SLATE: Color32 = Color32::from_rgb(15, 23, 42);     // #0F172A
pub const BRAND_WARN: Color32 = Color32::from_rgb(245, 158, 11);    // #F59E0B
pub const BRAND_DANGER: Color32 = Color32::from_rgb(239, 68, 68);   // #EF4444

pub fn install_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates: &[&str] = &[
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push("cjk".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("cjk".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    if dark {
        visuals.panel_fill = Color32::from_rgb(15, 23, 42);
        visuals.window_fill = Color32::from_rgb(19, 28, 49);
        visuals.faint_bg_color = Color32::from_rgb(23, 35, 58);
        visuals.extreme_bg_color = Color32::from_rgb(10, 16, 30);
        visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(2, 132, 199, 95);
        visuals.selection.stroke = Stroke::new(1.0_f32, BRAND_SKY);
    } else {
        visuals.panel_fill = Color32::from_rgb(248, 250, 252);
        visuals.window_fill = Color32::WHITE;
        visuals.faint_bg_color = Color32::from_rgb(241, 245, 249);
        visuals.extreme_bg_color = Color32::WHITE;
        visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(2, 132, 199, 50);
        visuals.selection.stroke = Stroke::new(1.0_f32, BRAND_SKY);
    }
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(TextStyle::Heading, FontId::new(17.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Button, FontId::new(12.5, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace));
    style.text_styles.insert(TextStyle::Small, FontId::new(11.0, FontFamily::Proportional));
    ctx.set_style(style);
}
