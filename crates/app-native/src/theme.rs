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

    // Match workbench-theme.css:
    //   --wb-font-sans: "Segoe UI", "Microsoft YaHei", "PingFang SC", sans-serif;
    //   --wb-font-mono: "JetBrains Mono", "Cascadia Mono", Consolas, "Courier New", monospace;
    let sans_latin = ["C:\\Windows\\Fonts\\segoeui.ttf"];
    let mono_latin = [
        "C:\\Windows\\Fonts\\CascadiaMono.ttf",
        "C:\\Windows\\Fonts\\consola.ttf",
    ];
    let cjk_candidates = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ];

    let mut prop_stack: Vec<String> = Vec::new();
    let mut mono_stack: Vec<String> = Vec::new();
    let mut editor_mono_stack: Vec<String> = Vec::new();

    for path in sans_latin {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            prop_stack.push("segoe_ui".to_owned());
            break;
        }
    }
    for path in mono_latin {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert("cascadia_mono".to_owned(), Arc::new(FontData::from_owned(bytes.clone())));
            mono_stack.push("cascadia_mono".to_owned());
            // Editor variant shifts glyph baseline slightly downward inside fixed 20px rows so
            // text sits visually centered within selection highlight bands and aligned to gutter numbers.
            let mut editor_data = FontData::from_owned(bytes);
            editor_data.tweak = egui::FontTweak {
                baseline_offset_factor: 0.135,
                ..Default::default()
            };
            fonts.font_data.insert("cascadia_mono_editor".to_owned(), Arc::new(editor_data));
            editor_mono_stack.push("cascadia_mono_editor".to_owned());
            break;
        }
    }
    for path in cjk_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert("cjk".to_owned(), Arc::new(FontData::from_owned(bytes)));
            prop_stack.push("cjk".to_owned());
            mono_stack.push("cjk".to_owned());
            editor_mono_stack.push("cjk".to_owned());
            break;
        }
    }

    if !prop_stack.is_empty() {
        let existing = fonts.families.entry(FontFamily::Proportional).or_default();
        let tail = std::mem::take(existing);
        prop_stack.extend(tail);
        *existing = prop_stack;
    }
    if !mono_stack.is_empty() {
        let existing = fonts.families.entry(FontFamily::Monospace).or_default();
        let tail = std::mem::take(existing);
        mono_stack.extend(tail);
        *existing = mono_stack;
    }
    let mono_tail = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    if editor_mono_stack.is_empty() {
        editor_mono_stack = mono_tail;
    } else {
        editor_mono_stack.extend(mono_tail);
    }
    fonts
        .families
        .insert(FontFamily::Name(std::sync::Arc::from("editor_mono")), editor_mono_stack);

    ctx.set_fonts(fonts);
}

/// Monospace font used by the SQL code editor (visually centered in 20px rows).
pub fn editor_mono_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(std::sync::Arc::from("editor_mono")))
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    if dark {
        let border = Color32::from_rgb(0x35, 0x3D, 0x39);                // dark --wb-border: #353d39
        let border_strong = Color32::from_rgb(0x50, 0x5E, 0x57);         // dark --wb-border-strong: #505e57
        let text = Color32::from_rgb(0xE7, 0xED, 0xF4);                  // dark --wb-text: #e7edf4
        visuals.panel_fill = Color32::from_rgb(0x1E, 0x24, 0x22);        // dark --wb-bg-sidebar / header
        visuals.window_fill = Color32::from_rgb(0x22, 0x28, 0x26);       // dark --wb-bg-surface
        visuals.window_stroke = Stroke::new(1.0_f32, border);
        visuals.faint_bg_color = Color32::from_rgb(0x29, 0x2F, 0x2D);    // dark --wb-bg-subtle: #292f2d
        visuals.extreme_bg_color = Color32::from_rgb(0x22, 0x28, 0x26);  // dark --wb-bg-surface
        visuals.override_text_color = Some(text);
        visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(0x22, 0x28, 0x26);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x26, 0x2D, 0x2A);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x22, 0x28, 0x26);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, border_strong);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x31, 0x39, 0x36); // dark --wb-bg-hover: #313936
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x31, 0x39, 0x36);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY_DARK);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.open.bg_fill = Color32::from_rgb(0x22, 0x28, 0x26);
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY_DARK);
        visuals.widgets.active.bg_fill = Color32::from_rgb(0x35, 0x42, 0x3C);       // dark --wb-bg-selected: #35423c
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY_DARK);
        visuals.selection.bg_fill = Color32::from_rgb(0x2A, 0x3B, 0x49);            // dark --wb-brand-soft: #2a3b49
        visuals.selection.stroke = Stroke::new(1.0_f32, BRAND_SKY_DARK);
    } else {
        let border = Color32::from_rgb(0xE2, 0xE7, 0xE1);                // --wb-border: #e2e7e1
        let input_border = Color32::from_rgb(0xCB, 0xD3, 0xCD);          // --wb-border-strong: #cbd3cd
        let text = Color32::from_rgb(0x23, 0x29, 0x25);                  // --wb-text: #232925
        visuals.panel_fill = Color32::from_rgb(0xF4, 0xF6, 0xF2);        // --wb-bg-app / sidebar / header
        visuals.window_fill = Color32::WHITE;                            // --wb-bg-surface
        visuals.window_stroke = Stroke::new(1.0_f32, border);
        visuals.faint_bg_color = Color32::from_rgb(0xFA, 0xFB, 0xF9);    // --wb-bg-subtle
        visuals.extreme_bg_color = Color32::WHITE;                       // crisp white input surface
        visuals.override_text_color = Some(text);
        visuals.widgets.noninteractive.bg_fill = Color32::WHITE;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
        visuals.widgets.inactive.bg_fill = Color32::WHITE;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, input_border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xED, 0xF1, 0xED); // --wb-bg-hover: #edf1ed
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(0xED, 0xF1, 0xED);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.widgets.open.weak_bg_fill = Color32::WHITE;
        visuals.widgets.open.bg_fill = Color32::WHITE;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.widgets.active.bg_fill = Color32::from_rgb(0xE8, 0xEF, 0xF6);       // --wb-brand-soft: #e8eff6
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, BRAND_SKY);
        visuals.selection.bg_fill = Color32::from_rgb(0xE8, 0xEF, 0xF6);
        visuals.selection.stroke = Stroke::new(1.0_f32, BRAND_SKY);
    }
    // Flat design matching workbench-theme.css (`box-shadow: none !important`)
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 2],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 48 } else { 18 }),
    };
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.window_corner_radius = CornerRadius::same(6);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.combo_height = 240.0;
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.text_styles.insert(TextStyle::Heading, FontId::new(15.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Body, FontId::new(12.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Button, FontId::new(12.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace));
    style.text_styles.insert(TextStyle::Small, FontId::new(11.0, FontFamily::Proportional));
    ctx.set_style(style);
}
