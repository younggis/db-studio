//! Modern light/dark theme and automatic CJK font loading for DB Studio Next.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals};
use std::sync::Arc;

// Aligned token-for-token with apps/desktop/src/workbench-theme.css
pub const BRAND_SKY: Color32 = Color32::from_rgb(0x31, 0x5E, 0x87);      // --wb-brand: #315e87
pub const BRAND_SKY_DARK: Color32 = Color32::from_rgb(0x8C, 0xB6, 0xDB); // dark --wb-brand: #8cb6db
pub const BRAND_EMERALD: Color32 = Color32::from_rgb(0x00, 0xB4, 0x2A);  // --wb-success: #00b42a
#[allow(dead_code)]
pub const BRAND_SLATE: Color32 = Color32::from_rgb(0x23, 0x29, 0x25);    // --wb-text: #232925
pub const BRAND_WARN: Color32 = Color32::from_rgb(0xFF, 0x7D, 0x00);     // --wb-warning: #ff7d00
pub const BRAND_DANGER: Color32 = Color32::from_rgb(0xF5, 0x3F, 0x3F);   // --wb-danger: #f53f3f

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
        let border = Color32::from_rgb(0x47, 0x55, 0x59);
        let text = Color32::from_rgb(0xEE, 0xF3, 0xF8);
        visuals.panel_fill = Color32::from_rgb(0x1E, 0x24, 0x22);        // --wb-bg-sidebar / header
        visuals.window_fill = Color32::from_rgb(0x22, 0x28, 0x26);       // --wb-bg-surface
        visuals.faint_bg_color = Color32::from_rgb(0x26, 0x2D, 0x2A);    // --wb-bg-toolbar
        visuals.extreme_bg_color = Color32::from_rgb(0x18, 0x1D, 0x1C);  // clear input contrast
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x35, 0x3D, 0x39));
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x26, 0x2D, 0x2A);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x18, 0x1D, 0x1C);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x31, 0x39, 0x36);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY_DARK);
        visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, BRAND_SKY_DARK);
        visuals.selection.bg_fill = Color32::from_rgb(0x35, 0x42, 0x3C); // --wb-bg-selected
        visuals.selection.stroke = Stroke::new(1.0_f32, BRAND_SKY_DARK);
    } else {
        let border = Color32::from_rgb(0xE2, 0xE7, 0xE1);
        let input_border = Color32::from_rgb(0xD2, 0xD9, 0xD4); // Crisp AntD-style control border
        let text = Color32::from_rgb(0x23, 0x29, 0x25);
        visuals.panel_fill = Color32::from_rgb(0xF4, 0xF6, 0xF2);        // --wb-bg-app / sidebar
        visuals.window_fill = Color32::WHITE;                            // --wb-bg-surface
        visuals.window_stroke = Stroke::new(1.0_f32, border);
        visuals.faint_bg_color = Color32::from_rgb(0xFA, 0xFB, 0xF9);    // --wb-bg-subtle
        visuals.extreme_bg_color = Color32::from_rgb(0xFC, 0xFD, 0xFC);  // crisp white input surface
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
        visuals.widgets.inactive.bg_fill = Color32::WHITE;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, input_border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xF3, 0xF6, 0xF3);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(0xF3, 0xF6, 0xF3);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.widgets.open.weak_bg_fill = Color32::WHITE;
        visuals.widgets.open.bg_fill = Color32::WHITE;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.widgets.active.bg_fill = Color32::from_rgb(0xE8, 0xEF, 0xF6);
        visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, BRAND_SKY);
        visuals.selection.bg_fill = Color32::from_rgb(0xE6, 0xED, 0xE7); // --wb-bg-selected
        visuals.selection.stroke = Stroke::new(1.0_f32, BRAND_SKY);
    }
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.window_corner_radius = CornerRadius::same(8);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.combo_height = 240.0;
    style.spacing.item_spacing = egui::vec2(6.0, 5.0);
    style.text_styles.insert(TextStyle::Heading, FontId::new(16.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Body, FontId::new(12.5, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Button, FontId::new(12.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace));
    style.text_styles.insert(TextStyle::Small, FontId::new(11.0, FontFamily::Proportional));
    ctx.set_style(style);
}
