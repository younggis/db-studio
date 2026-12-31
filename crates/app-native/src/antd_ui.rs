//! Pure-Rust Ant Design 5 widget library rendered directly via `egui::Painter` (zero Web).
//!
//! Replaces default `egui` immediate-mode controls with crisp, pixel-accurate AntD-style
//! equivalents matching `apps/desktop/src/workbench-theme.css`:
//! - `antd_input`: 30px tall, white fill, `#d2d9d4` border, `#315e87` focus ring + soft halo
//! - `antd_checkbox`: 16×16 rounded `4px`, painted checkmark stroke when checked
//! - `antd_switch`: 34×18 pill track with circular white thumb
//! - `antd_button_primary` / `antd_button_default` / `antd_button_danger`
//! - `antd_select`: bordered dropdown with right-aligned vector `ChevronDown` caret
//! - `antd_segmented_item`: elevated white pill inside `#eef2f6` track

use egui::{pos2, vec2, Color32, CornerRadius, FontId, Margin, Rect, Response, Sense, Stroke, StrokeKind, Ui};

use crate::icons::{paint_icon, Icon};
use crate::theme::{BRAND_DANGER, BRAND_SKY, BRAND_SKY_DARK};

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct AntPalette {
    pub brand: Color32,
    pub brand_soft: Color32,
    pub surface: Color32,
    pub subtle: Color32,
    pub track: Color32,
    pub border: Color32,
    pub border_control: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub switch_off: Color32,
}

impl AntPalette {
    pub fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                brand: BRAND_SKY_DARK,
                brand_soft: Color32::from_rgba_unmultiplied(0x8C, 0xB6, 0xDB, 48),
                surface: Color32::from_rgb(0x22, 0x28, 0x26),
                subtle: Color32::from_rgb(0x26, 0x2D, 0x2A),
                track: Color32::from_rgb(0x19, 0x1E, 0x1D),
                border: Color32::from_rgb(0x35, 0x3D, 0x39),
                border_control: Color32::from_rgb(0x47, 0x55, 0x59),
                text: Color32::from_rgb(0xEE, 0xF3, 0xF8),
                text_muted: Color32::from_rgb(0x9A, 0xAA, 0xBC),
                switch_off: Color32::from_rgb(0x47, 0x55, 0x59),
            }
        } else {
            Self {
                brand: BRAND_SKY,
                brand_soft: Color32::from_rgb(0xE8, 0xEF, 0xF6),
                surface: Color32::WHITE,
                subtle: Color32::from_rgb(0xFA, 0xFB, 0xF9),
                track: Color32::from_rgb(0xEE, 0xF2, 0xF6),
                border: Color32::from_rgb(0xCF, 0xD7, 0xD1),
                border_control: Color32::from_rgb(0xB8, 0xC3, 0xBC),
                text: Color32::from_rgb(0x18, 0x1D, 0x1A),
                text_muted: Color32::from_rgb(0x55, 0x62, 0x59),
                switch_off: Color32::from_rgb(0xBF, 0xC7, 0xC2),
            }
        }
    }
}

/// AntD 30px single-line input with visible `#d2d9d4` border, brand hover & focus ring halo.
pub fn antd_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    password: bool,
    dark: bool,
) -> Response {
    antd_input_sized(ui, value, hint, width, 27.0, 12.5, 8.0, password, dark)
}

pub fn antd_input_sized(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    font_size: f32,
    pad_x: f32,
    password: bool,
    dark: bool,
) -> Response {
    let pal = AntPalette::for_theme(dark);
    let inner_w = (width - pad_x * 2.0 - 2.0).max(52.0);
    let desired = vec2(width.max(72.0), height);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());

    let input_rect = Rect::from_min_max(
        pos2(rect.left() + pad_x, rect.top() + 1.0),
        pos2(rect.right() - pad_x, rect.bottom() - 1.0),
    );
    let id = ui.next_auto_id();
    let has_focus = ui.memory(|m| m.has_focus(id));

    let border_col = if has_focus { pal.brand } else { pal.border_control };
    ui.painter().rect_filled(rect, CornerRadius::same(6), pal.surface);
    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border_col), StrokeKind::Inside);

    let mut child_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(input_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child_ui
        .add(
            egui::TextEdit::singleline(value)
                .id(id)
                .frame(false)
                .margin(Margin::ZERO)
                .vertical_align(egui::Align::Center)
                .password(password)
                .desired_width(inner_w)
                .hint_text(hint)
                .font(FontId::proportional(font_size)),
        )
}

/// AntD 16×16 rounded-square checkbox with crisp painted white checkmark.
pub fn antd_checkbox(ui: &mut Ui, checked: &mut bool, label: &str, dark: bool) -> Response {
    let pal = AntPalette::for_theme(dark);
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal.text);
    let gap = if label.is_empty() { 0.0 } else { 7.0 };
    let desired = vec2(16.0 + gap + galley.size().x, 27.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());

    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }

    let box_rect = Rect::from_min_size(pos2(rect.left(), rect.center().y - 8.0), vec2(16.0, 16.0));
    if *checked {
        ui.painter().rect_filled(box_rect, CornerRadius::same(4), pal.brand);
        let p = |nx: f32, ny: f32| pos2(box_rect.left() + nx * 16.0, box_rect.top() + ny * 16.0);
        ui.painter().add(egui::Shape::line(
            vec![p(0.24, 0.52), p(0.43, 0.72), p(0.78, 0.30)],
            Stroke::new(1.9_f32, Color32::WHITE),
        ));
    } else {
        ui.painter().rect_filled(box_rect, CornerRadius::same(4), pal.surface);
        let stroke_col = if resp.hovered() { pal.brand } else { pal.border_control };
        ui.painter().rect_stroke(box_rect, CornerRadius::same(4), Stroke::new(1.2_f32, stroke_col), StrokeKind::Inside);
    }

    if !label.is_empty() {
        ui.painter().galley(
            pos2(box_rect.right() + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            pal.text,
        );
    }
    resp
}

/// AntD 34×18 pill toggle switch with white circular thumb.
pub fn antd_switch(ui: &mut Ui, checked: &mut bool, label: &str, dark: bool) -> Response {
    let pal = AntPalette::for_theme(dark);
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal.text);
    let gap = if label.is_empty() { 0.0 } else { 8.0 };
    let tw = 34.0_f32;
    let th = 18.0_f32;
    let desired = vec2(tw + gap + galley.size().x, 26.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());

    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }

    let track = Rect::from_min_size(pos2(rect.left(), rect.center().y - th * 0.5), vec2(tw, th));
    let track_col = if *checked { pal.brand } else { pal.switch_off };
    ui.painter().rect_filled(track, CornerRadius::same(9), track_col);

    let thumb_x = if *checked { track.right() - 9.0 } else { track.left() + 9.0 };
    ui.painter().circle_filled(pos2(thumb_x, track.center().y + 0.5), 7.0, Color32::from_rgba_unmultiplied(0, 0, 0, 32));
    ui.painter().circle_filled(pos2(thumb_x, track.center().y), 7.0, Color32::WHITE);

    if !label.is_empty() {
        ui.painter().galley(
            pos2(track.right() + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            pal.text,
        );
    }
    resp
}

/// AntD Primary / Default / Danger button (30px tall, 6px radius).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Default,
    Danger,
    Ghost,
}

pub fn antd_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    kind: BtnKind,
    dark: bool,
) -> Response {
    let pad_x = if kind == BtnKind::Ghost { 8.0 } else { 10.0 };
    antd_button_sized(ui, label, icon, kind, 27.0, 12.5, pad_x, dark)
}

pub fn antd_button_sized(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    kind: BtnKind,
    height: f32,
    font_size: f32,
    pad_x: f32,
    dark: bool,
) -> Response {
    let pal = AntPalette::for_theme(dark);
    let enabled = ui.is_enabled();
    let text_col = if !enabled {
        if dark { Color32::from_rgb(0x6B, 0x77, 0x72) } else { Color32::from_rgb(0xBF, 0xBF, 0xBF) }
    } else {
        match kind {
            BtnKind::Primary => Color32::WHITE,
            BtnKind::Danger => BRAND_DANGER,
            BtnKind::Default | BtnKind::Ghost => pal.text,
        }
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(font_size), text_col);
    let iw = if icon.is_some() { 14.0 } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() { 4.0 } else { 0.0 };
    let desired = vec2(pad_x * 2.0 + iw + gap + galley.size().x, height);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    let (fill, stroke) = if !enabled {
        (
            if dark { Color32::from_rgb(0x2A, 0x30, 0x2E) } else { Color32::from_rgb(0xF5, 0xF5, 0xF5) },
            Stroke::new(1.0_f32, if dark { pal.border } else { Color32::from_rgb(0xE0, 0xE0, 0xE0) }),
        )
    } else { match kind {
        BtnKind::Primary => {
            let f = if resp.hovered() {
                Color32::from_rgb(0x26, 0x4D, 0x72)
            } else {
                pal.brand
            };
            (f, Stroke::NONE)
        }
        BtnKind::Danger => {
            let f = if resp.hovered() { Color32::from_rgb(0xFF, 0xF1, 0xF0) } else { pal.surface };
            let s = Stroke::new(1.0_f32, BRAND_DANGER);
            (f, s)
        }
        BtnKind::Default => {
            let f = if resp.hovered() {
                if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) }
            } else {
                pal.surface
            };
            let s = Stroke::new(1.0_f32, if resp.hovered() { pal.brand } else { pal.border_control });
            (f, s)
        }
        BtnKind::Ghost => {
            let f = if resp.hovered() {
                if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) }
            } else {
                Color32::TRANSPARENT
            };
            (f, Stroke::NONE)
        }
    } };

    // Flat workbench style: zero drop shadows (`box-shadow: none !important`)
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, CornerRadius::same(6), stroke, StrokeKind::Inside);
    }

    let mut x = rect.left() + pad_x;
    if let Some(ic) = icon {
        let ir = Rect::from_min_size(pos2(x, rect.center().y - 6.5), vec2(13.0, 13.0));
        paint_icon(ui.painter(), ir, ic, if resp.hovered() && kind == BtnKind::Default { pal.brand } else { text_col });
        x += iw + gap;
    }
    let fg = if resp.hovered() && kind == BtnKind::Default { pal.brand } else { text_col };
    ui.painter().galley(pos2(x, rect.center().y - galley.size().y * 0.5), galley, fg);
    resp
}

/// AntD 30px search input with crisp vector `Icon::Search` on the left and optional shortcut keycap tucked inside on the right.
pub fn antd_search_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    shortcut: Option<&str>,
    width: f32,
    dark: bool,
) -> Response {
    antd_search_input_sized(ui, value, hint, shortcut, width, 26.0, 12.0, false, dark)
}

pub fn antd_search_input_sized(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    shortcut: Option<&str>,
    width: f32,
    height: f32,
    font_size: f32,
    allow_clear: bool,
    dark: bool,
) -> Response {
    let pal = AntPalette::for_theme(dark);
    let desired = vec2(width.max(100.0), height);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());

    let id = ui.next_auto_id();
    let has_focus = ui.memory(|m| m.has_focus(id));
    let border_col = if has_focus { pal.brand } else { pal.border_control };
    ui.painter().rect_filled(rect, CornerRadius::same(6), pal.surface);
    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border_col), StrokeKind::Inside);

    let roomy = height > 30.0;
    let icon_size = if roomy { 14.0 } else { 13.0 };
    let icon_left = if roomy { 12.0 } else { 8.0 };
    let icon_rect = Rect::from_min_size(
        pos2(rect.left() + icon_left, rect.center().y - icon_size * 0.5),
        vec2(icon_size, icon_size),
    );
    paint_icon(ui.painter(), icon_rect, Icon::Search, if has_focus { pal.brand } else { pal.text_muted });

    let mut kbd_reserve = if let Some(sc) = shortcut {
        let g = ui.painter().layout_no_wrap(sc.to_string(), FontId::proportional(10.0), pal.text_muted);
        let kw = g.size().x + 10.0;
        let kr = Rect::from_min_size(pos2(rect.right() - kw - 6.0, rect.center().y - 9.0), vec2(kw, 18.0));
        ui.painter().rect_filled(kr, CornerRadius::same(4), pal.subtle);
        ui.painter().rect_stroke(kr, CornerRadius::same(4), Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);
        ui.painter().galley(pos2(kr.center().x - g.size().x * 0.5, kr.center().y - g.size().y * 0.5), g, pal.text_muted);
        kw + 10.0
    } else if roomy {
        12.0
    } else {
        8.0
    };
    let show_clear = allow_clear && !value.is_empty();
    if show_clear {
        kbd_reserve += if roomy { 26.0 } else { 22.0 };
    }

    let input_rect = Rect::from_min_max(
        pos2(icon_rect.right() + if roomy { 7.0 } else { 6.0 }, rect.top() + 1.0),
        pos2(rect.right() - kbd_reserve, rect.bottom() - 1.0),
    );
    let resp = {
        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(input_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child_ui.add(
            egui::TextEdit::singleline(value)
                .id(id)
                .frame(false)
                .margin(Margin::ZERO)
                .vertical_align(egui::Align::Center)
                .desired_width((input_rect.width()).max(40.0))
                .hint_text(hint)
                .font(FontId::proportional(font_size)),
        )
    };
    if show_clear {
        let clr_rect = Rect::from_center_size(
            pos2(
                rect.right() - if roomy { 17.0 } else { 12.0 },
                rect.center().y,
            ),
            vec2(18.0, 18.0),
        );
        let clear_resp = ui
            .interact(clr_rect, id.with("clear"), Sense::click())
            .on_hover_text("清除");
        let c = clr_rect.center();
        let fill = if clear_resp.hovered() {
            Color32::from_rgb(0xA8, 0xB0, 0xAC)
        } else {
            Color32::from_rgb(0xBF, 0xBF, 0xBF)
        };
        ui.painter().circle_filled(c, if roomy { 7.0 } else { 5.8 }, fill);
        let r = if roomy { 2.8 } else { 2.3 };
        let x_stroke = Stroke::new(1.3_f32, pal.surface);
        ui.painter().line_segment([pos2(c.x - r, c.y - r), pos2(c.x + r, c.y + r)], x_stroke);
        ui.painter().line_segment([pos2(c.x + r, c.y - r), pos2(c.x - r, c.y + r)], x_stroke);
        if clear_resp.clicked() {
            value.clear();
        }
    }
    resp
}

/// Crisp `24×24` AntD subtle icon button (used in Object Browser header for collapse/expand & refresh).
pub fn antd_icon_btn(ui: &mut Ui, icon: Icon, dark: bool) -> Response {
    let pal = AntPalette::for_theme(dark);
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(5), pal.surface);
        ui.painter().rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0_f32, pal.border_control), StrokeKind::Inside);
    }
    let ic_col = if resp.hovered() { pal.brand } else { pal.text_muted };
    paint_icon(ui.painter(), rect.shrink(5.5), icon, ic_col);
    resp
}

/// Form row label painted at the exact vertical center of 27px AntD inputs/selects/buttons.
pub fn antd_form_label(ui: &mut Ui, text: impl Into<String>, dark: bool) {
    let pal = AntPalette::for_theme(dark);
    let font = FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(text.into(), font, pal.text);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x, 27.0), Sense::hover());
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        pal.text,
    );
}

/// AntD-styled ComboBox dropdown locked to exact `27px` height to align with `antd_input` and `antd_button`.
pub fn antd_select(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    selected_text: &str,
    width: f32,
    dark: bool,
    add_contents: impl FnOnce(&mut Ui),
) {
    antd_select_sized(ui, id_salt, selected_text, width, 27.0, dark, add_contents);
}

pub fn antd_select_sized(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    selected_text: &str,
    width: f32,
    height: f32,
    dark: bool,
    add_contents: impl FnOnce(&mut Ui),
) {
    let pal = AntPalette::for_theme(dark);
    let target_w = width.max(72.0);
    let inner_w = (target_w - 16.0).max(40.0);
    let inner_h = (height - 2.0).max(18.0);
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border_control))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_min_height(inner_h);
            ui.set_max_height(inner_h);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().interact_size.y = inner_h;
                // Remove inner ComboBox gray fill/stroke so the outer AntD Frame is the single crisp border.
                let v = ui.visuals_mut();
                v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
                v.widgets.inactive.bg_stroke = Stroke::NONE;
                v.widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
                v.widgets.hovered.bg_fill = Color32::TRANSPARENT;
                v.widgets.hovered.bg_stroke = Stroke::NONE;
                v.widgets.open.weak_bg_fill = Color32::TRANSPARENT;
                v.widgets.open.bg_fill = Color32::TRANSPARENT;
                v.widgets.open.bg_stroke = Stroke::NONE;
                v.widgets.active.weak_bg_fill = Color32::TRANSPARENT;
                v.widgets.active.bg_fill = Color32::TRANSPARENT;
                v.widgets.active.bg_stroke = Stroke::NONE;
                let caret_col = pal.text_muted;
                egui::ComboBox::from_id_salt(id_salt)
                    .width(inner_w)
                    .height(240.0)
                    .selected_text(RichText_compat(selected_text, pal.text))
                    .icon(move |ui, rect, _visuals, is_open, _above| {
                        let icon = if is_open { Icon::ChevronUp } else { Icon::ChevronDown };
                        paint_icon(ui.painter(), rect.shrink(1.0), icon, caret_col);
                    })
                    .show_ui(ui, add_contents);
            });
        });
}

#[allow(non_snake_case)]
fn RichText_compat(s: &str, col: Color32) -> egui::RichText {
    egui::RichText::new(s).size(12.0).color(col)
}

/// Apply clean AntD visual overrides inside a scope (for `DragValue`, scrollbars, radio/selectable text, popups).
pub fn apply_antd_scope_visuals(ui: &mut Ui, dark: bool) {
    let pal = AntPalette::for_theme(dark);
    let v = ui.visuals_mut();
    v.override_text_color = Some(pal.text);
    v.extreme_bg_color = pal.surface;
    v.faint_bg_color = pal.subtle;
    v.widgets.inactive.bg_fill = pal.surface;
    v.widgets.inactive.weak_bg_fill = pal.surface;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border_control);
    v.widgets.inactive.corner_radius = CornerRadius::same(6);
    v.widgets.hovered.bg_fill = pal.subtle;
    v.widgets.hovered.weak_bg_fill = pal.subtle;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.brand);
    v.widgets.hovered.corner_radius = CornerRadius::same(6);
    v.widgets.active.bg_fill = pal.brand_soft;
    v.widgets.active.weak_bg_fill = pal.brand_soft;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.brand);
    v.widgets.active.corner_radius = CornerRadius::same(6);
    v.selection.bg_fill = pal.brand_soft;
    v.selection.stroke = Stroke::new(1.0_f32, pal.brand);
}

/// AntD 5 modal card frame (`10px` radius, `1px` border, soft drop shadow, zero outer margin for edge-to-edge header/footer dividers).
pub fn antd_modal_frame(dark: bool) -> egui::Frame {
    let pal = AntPalette::for_theme(dark);
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::ZERO)
        .shadow(egui::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 120 } else { 32 }),
        })
}

/// Crisp vector close button (`28×28`, rounded `6px`, hover tint) used in AntD modal headers.
pub fn antd_close_button(ui: &mut Ui, dark: bool) -> Response {
    let pal = AntPalette::for_theme(dark);
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let resp = resp.on_hover_text("关闭 (Esc)");
    if resp.hovered() {
        let bg = if dark { Color32::from_rgb(0x32, 0x3B, 0x37) } else { Color32::from_rgb(0xF0, 0xF3, 0xF0) };
        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    }
    let col = if resp.hovered() { pal.text } else { pal.text_muted };
    let r = 5.0_f32;
    let c = rect.center();
    let s = Stroke::new(1.5_f32, col);
    ui.painter().line_segment([pos2(c.x - r, c.y - r), pos2(c.x + r, c.y + r)], s);
    ui.painter().line_segment([pos2(c.x + r, c.y - r), pos2(c.x - r, c.y + r)], s);
    resp
}

/// Edge-to-edge AntD modal header bar (`Icon` + left-aligned semibold title + right `×` + `1px` bottom border).
/// Reserves explicit width for the close button so long subtitles wrap cleanly without colliding.
/// Returns `true` if the close button was clicked.
pub fn antd_modal_header(
    ui: &mut Ui,
    width: f32,
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    dark: bool,
) -> bool {
    let pal = AntPalette::for_theme(dark);
    let mut closed = false;

    egui::Frame::new()
        .fill(pal.surface)
        .corner_radius(CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 })
        .inner_margin(Margin::symmetric(20, 12))
        .show(ui, |ui| {
            let content_w = (width - 40.0).max(160.0);
            ui.set_width(content_w);
            ui.horizontal(|ui| {
                if let Some(ic) = icon {
                    let (badge, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    ui.painter().rect_filled(badge, CornerRadius::same(6), pal.brand_soft);
                    paint_icon(ui.painter(), badge.shrink(5.5), ic, pal.brand);
                    ui.add_space(4.0);
                }
                let text_max_w = (content_w - if icon.is_some() { 38.0 } else { 0.0 } - 38.0).max(80.0);
                ui.allocate_ui(vec2(text_max_w, 34.0), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(egui::RichText::new(title).size(14.5).strong().color(pal.text));
                        if let Some(sub) = subtitle {
                            ui.add(egui::Label::new(egui::RichText::new(sub).size(11.0).color(pal.text_muted)).wrap());
                        }
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if antd_close_button(ui, dark).clicked() {
                        closed = true;
                    }
                });
            });
        });

    let (line_rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().line_segment([line_rect.left_top(), line_rect.right_top()], Stroke::new(1.0_f32, pal.border));
    closed
}

/// Edge-to-edge AntD modal footer bar (`1px` top divider, subtle `#fafbf9` tint, right-aligned buttons).
pub fn antd_modal_footer(
    ui: &mut Ui,
    width: f32,
    dark: bool,
    add_contents: impl FnOnce(&mut Ui),
) {
    let pal = AntPalette::for_theme(dark);
    let (line_rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().line_segment([line_rect.left_top(), line_rect.right_top()], Stroke::new(1.0_f32, pal.border));

    egui::Frame::new()
        .fill(pal.subtle)
        .corner_radius(CornerRadius { nw: 0, ne: 0, sw: 10, se: 10 })
        .inner_margin(Margin::symmetric(20, 12))
        .show(ui, |ui| {
            ui.set_width((width - 40.0).max(160.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add_contents);
        });
}

/// Centered AntD 5 Modal with soft dimmed backdrop, crisp header, padded body, and optional footer.
/// Returns `true` if the user closed the modal (via `×`, backdrop click, or `Esc`).
pub fn antd_modal_show(
    ctx: &egui::Context,
    id_salt: &str,
    width: f32,
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    dark: bool,
    add_body: impl FnOnce(&mut Ui),
    add_footer: Option<impl FnOnce(&mut Ui)>,
) -> bool {
    let pal = AntPalette::for_theme(dark);
    let backdrop = if dark {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 128)
    } else {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 72)
    };

    let mut close_clicked = false;
    // AntD Modal defaults to `top: 100px` (not vertically centered): anchor the
    // card near the top-center of the workbench so every dialog aligns with the
    // desktop app instead of jumping vertically with its content height.
    let modal_area = egui::Modal::default_area(egui::Id::new(id_salt))
        .anchor(egui::Align2::CENTER_TOP, vec2(0.0, 131.0));
    let modal_resp = egui::Modal::new(egui::Id::new(id_salt))
        .area(modal_area)
        .backdrop_color(backdrop)
        .frame(antd_modal_frame(dark))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            apply_antd_scope_visuals(ui, dark);

            if antd_modal_header(ui, width, icon, title, subtitle, dark) {
                close_clicked = true;
            }

            egui::Frame::new()
                .fill(pal.surface)
                .inner_margin(Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_width((width - 40.0).max(160.0));
                    ui.spacing_mut().item_spacing.y = 6.0;
                    // Keep tall forms (e.g. expanded TLS + SSH security options) inside
                    // the viewport with an internal vertical scroll area.
                    let body_max_h = (ctx.screen_rect().height() - 330.0).max(220.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("antd_modal_body_scroll", id_salt))
                        .max_height(body_max_h)
                        .show(ui, |ui| {
                            ui.set_width((width - 40.0).max(160.0));
                            add_body(ui);
                        });
                });

            if let Some(footer_fn) = add_footer {
                antd_modal_footer(ui, width, dark, footer_fn);
            }
        });

    close_clicked || modal_resp.should_close()
}

/// Draggable floating AntD popup window (no backdrop dim — ideal for bottom-right `GIS AI 助手`).
/// Returns `true` if the user clicked the header `×` close button.
#[allow(dead_code)]
pub fn antd_floating_show(
    ctx: &egui::Context,
    id_salt: &str,
    width: f32,
    height: f32,
    _anchor: egui::Align2,
    offset: [f32; 2],
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    dark: bool,
    add_body: impl FnOnce(&mut Ui),
) -> bool {
    let pal = AntPalette::for_theme(dark);
    let mut close_clicked = false;
    let screen = ctx.screen_rect();
    let default_pos = pos2(
        (screen.right() - width + offset[0]).max(16.0),
        (screen.bottom() - height + offset[1]).max(48.0),
    );
    let win_id = egui::Id::new(id_salt);
    let pos_id = win_id.with("pos");
    let cur_pos = ctx.data_mut(|d| *d.get_temp_mut_or(pos_id, default_pos));
    let mut next_pos = cur_pos;

    egui::Window::new(id_salt)
        .id(win_id)
        .title_bar(false)
        .collapsible(false)
        .movable(false)
        .resizable(false)
        .frame(antd_modal_frame(dark))
        .current_pos(cur_pos)
        .fixed_size(vec2(width, height))
        .show(ctx, |ui| {
            let cur_w = ui.available_width().max(380.0);
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            apply_antd_scope_visuals(ui, dark);

            // Header bar doubles as a smooth drag handle (click & drag anywhere outside the `×` button)
            let header_start = ui.cursor().min;
            if antd_modal_header(ui, cur_w, icon, title, subtitle, dark) {
                close_clicked = true;
            }
            let drag_rect = Rect::from_min_max(
                header_start,
                pos2(header_start.x + (cur_w - 52.0).max(80.0), header_start.y + 52.0),
            );
            let drag_resp = ui.interact(drag_rect, win_id.with("header_drag"), Sense::drag());
            if drag_resp.dragged() {
                let d = drag_resp.drag_delta();
                next_pos = pos2(
                    (cur_pos.x + d.x).clamp(4.0, (screen.right() - 120.0).max(4.0)),
                    (cur_pos.y + d.y).clamp(4.0, (screen.bottom() - 80.0).max(4.0)),
                );
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if drag_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }

            egui::Frame::new()
                .fill(pal.surface)
                .corner_radius(CornerRadius { nw: 0, ne: 0, sw: 10, se: 10 })
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width((cur_w - 32.0).max(160.0));
                    ui.spacing_mut().item_spacing.y = 6.0;
                    add_body(ui);
                });
        });

    if next_pos != cur_pos {
        ctx.data_mut(|d| d.insert_temp(pos_id, next_pos));
    }

    close_clicked
}

/// Right-docked AntD 5 Drawer matching `apps/desktop`:
/// - Anchored to the right edge from menu-bar bottom (`top_offset`) down to viewport bottom
/// - Neutral gray dimmed backdrop (click outside or press `Esc` to close)
/// - `~58px` header with **close (`×`) on the LEFT**, icon badge, bold title, optional subtitle & extra right actions
/// - `24px` horizontal body padding filling the remaining drawer height
#[allow(clippy::too_many_arguments)]
pub fn antd_drawer_show(
    ctx: &egui::Context,
    id_salt: &str,
    width: f32,
    top_offset: f32,
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    dark: bool,
    compact_header: bool,
    flush_body: bool,
    header_extra: Option<impl FnOnce(&mut Ui)>,
    add_body: impl FnOnce(&mut Ui),
) -> bool {
    let pal = AntPalette::for_theme(dark);
    let screen = ctx.screen_rect();
    let drawer_w = width.min((screen.width() - 40.0).max(320.0));
    let drawer_y = (screen.top() + top_offset).clamp(screen.top(), screen.bottom() - 120.0);
    let drawer_h = (screen.bottom() - drawer_y).max(200.0);
    let drawer_rect = Rect::from_min_size(pos2(screen.right() - drawer_w, drawer_y), vec2(drawer_w, drawer_h));

    let backdrop_col = if dark {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 125)
    } else {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 62)
    };
    let mut should_close = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        should_close = true;
    }

    // Neutral gray backdrop covering the workbench below the menu bar
    egui::Area::new(egui::Id::new(id_salt).with("drawer_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(pos2(screen.left(), drawer_y))
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(screen.width(), drawer_h), Sense::click());
            ui.painter().rect_filled(rect, CornerRadius::ZERO, backdrop_col);
            if resp.clicked() {
                should_close = true;
            }
        });

    egui::Area::new(egui::Id::new(id_salt).with("drawer_panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(drawer_rect.min)
        .show(ctx, |ui| {
            ui.set_min_size(vec2(drawer_w, drawer_h));
            ui.set_max_size(vec2(drawer_w, drawer_h));
            egui::Frame::new()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::ZERO)
                .shadow(egui::Shadow {
                    offset: [-6, 0],
                    blur: 20,
                    spread: 0,
                    color: Color32::from_black_alpha(if dark { 110 } else { 28 }),
                })
                .inner_margin(Margin::ZERO)
                .show(ui, |ui| {
                    ui.set_min_size(vec2(drawer_w, drawer_h));
                    ui.set_max_size(vec2(drawer_w, drawer_h));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    apply_antd_scope_visuals(ui, dark);

                    // Header: close (`×`) on the LEFT per desktop convention
                    let header_margin = if compact_header {
                        Margin { left: 24, right: 24, top: 18, bottom: 22 }
                    } else if flush_body {
                        Margin { left: 18, right: 18, top: 14, bottom: 7 }
                    } else {
                        Margin::symmetric(20, 12)
                    };
                    let header_content_w = if compact_header {
                        (drawer_w - 48.0).max(200.0)
                    } else if flush_body {
                        (drawer_w - 36.0).max(200.0)
                    } else {
                        (drawer_w - 40.0).max(200.0)
                    };
                    let header_resp = egui::Frame::new()
                        .fill(pal.surface)
                        .inner_margin(header_margin)
                        .show(ui, |ui| {
                            if compact_header {
                                // Desktop `.ai-drawer-title`: 30px icon badge + 12px title + 9px mono subtitle (wraps).
                                ui.set_width(header_content_w);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    if antd_close_button(ui, dark).clicked() {
                                        should_close = true;
                                    }
                                    ui.add_space(4.0);
                                    if let Some(ic) = icon {
                                        let (badge_resp, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                                        let badge_bg = if dark { Color32::from_rgb(0x24, 0x35, 0x32) } else { Color32::from_rgb(0xEC, 0xF5, 0xF1) };
                                        let badge_border = if dark { Color32::from_rgb(0x35, 0x4A, 0x44) } else { Color32::from_rgb(0xCF, 0xE3, 0xDC) };
                                        let badge_icon = if dark { Color32::from_rgb(0x7F, 0xC4, 0xAE) } else { Color32::from_rgb(0x31, 0x7F, 0x72) };
                                        ui.painter().rect_filled(badge_resp, CornerRadius::same(8), badge_bg);
                                        ui.painter().rect_stroke(badge_resp, CornerRadius::same(8), Stroke::new(1.0_f32, badge_border), StrokeKind::Inside);
                                        paint_icon(ui.painter(), badge_resp.shrink(7.5), ic, badge_icon);
                                        ui.add_space(8.0);
                                    }
                                    let right_reserve = if header_extra.is_some() { 142.0 } else { 8.0 };
                                    let title_w = (header_content_w
                                        - 28.0
                                        - 4.0
                                        - if icon.is_some() { 38.0 } else { 0.0 }
                                        - right_reserve)
                                        .max(80.0);
                                    let sub_font = egui::FontId::monospace(9.0);
                                    let sub_col = if dark { pal.text_muted } else { Color32::from_rgb(0x8B, 0x99, 0x95) };
                                    let sub_h = subtitle
                                        .map(|sub| ui.painter().layout(sub.to_string(), sub_font.clone(), sub_col, title_w).size().y)
                                        .unwrap_or(0.0);
                                    let block_h = 16.0 + if subtitle.is_some() { 2.0 + sub_h } else { 0.0 };
                                    ui.allocate_ui(vec2(title_w, block_h.max(30.0)), |ui| {
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 4.0;
                                            ui.label(egui::RichText::new(title).size(12.0).strong().color(if dark { Color32::from_rgb(0xE7, 0xEF, 0xEC) } else { Color32::from_rgb(0x33, 0x4D, 0x4A) }));
                                            if let Some(sub) = subtitle {
                                                ui.add(egui::Label::new(egui::RichText::new(sub).font(sub_font).color(sub_col)).wrap());
                                            }
                                        });
                                    });
                                    if let Some(extra_fn) = header_extra {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), extra_fn);
                                    }
                                });
                            } else {
                                ui.set_min_height(34.0);
                                ui.set_width(header_content_w);
                                ui.horizontal(|ui| {
                                    if flush_body {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                    }
                                    if antd_close_button(ui, dark).clicked() {
                                        should_close = true;
                                    }
                                    ui.add_space(4.0);
                                    if let Some(ic) = icon {
                                        paint_icon(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(9.0, 13.0), vec2(16.0, 16.0)), ic, pal.brand);
                                        ui.add_space(22.0);
                                    }
                                    let right_reserve = if header_extra.is_some() { 130.0 } else { 8.0 };
                                    let title_w = (header_content_w - 36.0 - right_reserve - if icon.is_some() { 26.0 } else { 0.0 }).max(80.0);
                                    let title_font = if flush_body { 16.0 } else { 15.0 };
                                    ui.allocate_ui_with_layout(
                                        vec2(title_w, 34.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.vertical(|ui| {
                                                if flush_body {
                                                    ui.add_space(3.2);
                                                }
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                ui.label(egui::RichText::new(title).size(title_font).strong().color(pal.text));
                                                if let Some(sub) = subtitle {
                                                    ui.add(egui::Label::new(egui::RichText::new(sub).size(11.0).color(pal.text_muted)).truncate());
                                                }
                                            });
                                        },
                                    );
                                    if let Some(extra_fn) = header_extra {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), extra_fn);
                                    }
                                });
                            }
                        });
                    let header_h = header_resp.response.rect.height();

                    let (line_rect, _) = ui.allocate_exact_size(vec2(drawer_w, 1.0), Sense::hover());
                    ui.painter().line_segment([line_rect.left_top(), line_rect.right_top()], Stroke::new(1.0_f32, pal.border));

                    // Body (24px horizontal padding, fills remaining height with scrolling)
                    let body_h = (drawer_h - header_h - 1.0).max(120.0);
                    if flush_body {
                        ui.allocate_ui_with_layout(
                            vec2(drawer_w, body_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(vec2(drawer_w, body_h));
                                ui.set_max_size(vec2(drawer_w, body_h));
                                add_body(ui);
                            },
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt((id_salt, "drawer_scroll"))
                            .max_height(body_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                egui::Frame::new()
                                    .fill(pal.surface)
                                    .inner_margin(if compact_header { Margin::symmetric(24, 24) } else { Margin::symmetric(24, 18) })
                                    .show(ui, |ui| {
                                        ui.set_width((drawer_w - 48.0).max(180.0));
                                        ui.spacing_mut().item_spacing.y = 10.0;
                                        add_body(ui);
                                    });
                            });
                    }
                });
        });

    should_close
}

/// Top-aligned form field label with optional red required asterisk (`*`).
pub fn antd_field_label(ui: &mut Ui, label: &str, required: bool, dark: bool) {
    let pal = AntPalette::for_theme(dark);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        if required {
            ui.label(egui::RichText::new("*").size(12.0).color(BRAND_DANGER));
        }
        ui.label(egui::RichText::new(label).size(12.0).color(pal.text));
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Info,
    Success,
    Warning,
    Danger,
}

/// AntD alert banner with crisp icon, tinted background, and 1px border.
pub fn antd_alert(ui: &mut Ui, kind: AlertKind, text: &str, dark: bool) {
    let (bg, border, fg, icon) = match (kind, dark) {
        (AlertKind::Info, false) => (Color32::from_rgb(0xE8, 0xF1, 0xF8), Color32::from_rgb(0xBF, 0xD4, 0xE6), Color32::from_rgb(0x1E, 0x3A, 0x52), Icon::Info),
        (AlertKind::Info, true) => (Color32::from_rgb(0x1C, 0x2A, 0x36), Color32::from_rgb(0x31, 0x52, 0x6E), Color32::from_rgb(0xC9, 0xDE, 0xF2), Icon::Info),
        (AlertKind::Success, false) => (Color32::from_rgb(0xF6, 0xFF, 0xED), Color32::from_rgb(0xB7, 0xEB, 0x8F), Color32::from_rgb(0x13, 0x52, 0x00), Icon::Check),
        (AlertKind::Success, true) => (Color32::from_rgb(0x16, 0x2B, 0x1E), Color32::from_rgb(0x27, 0x49, 0x33), Color32::from_rgb(0x95, 0xDE, 0x64), Icon::Check),
        (AlertKind::Warning, false) => (Color32::from_rgb(0xFF, 0xF7, 0xE8), Color32::from_rgb(0xFF, 0xD5, 0x91), Color32::from_rgb(0x8A, 0x4B, 0x00), Icon::AlertTriangle),
        (AlertKind::Warning, true) => (Color32::from_rgb(0x36, 0x2A, 0x1A), Color32::from_rgb(0x6E, 0x50, 0x24), Color32::from_rgb(0xFF, 0xD0, 0x8A), Icon::AlertTriangle),
        (AlertKind::Danger, false) => (Color32::from_rgb(0xFF, 0xF1, 0xF0), Color32::from_rgb(0xFF, 0xCC, 0xC7), Color32::from_rgb(0xA8, 0x07, 0x1A), Icon::AlertTriangle),
        (AlertKind::Danger, true) => (Color32::from_rgb(0x3A, 0x1E, 0x1F), Color32::from_rgb(0x6E, 0x31, 0x33), Color32::from_rgb(0xFF, 0xB3, 0xAE), Icon::AlertTriangle),
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                paint_icon(ui.painter(), ir, icon, fg);
                ui.add_space(2.0);
                ui.add(egui::Label::new(egui::RichText::new(text).size(11.5).color(fg)).wrap());
            });
        });
}

/// Centered AntD empty state with subtle Inbox icon and muted description.
pub fn antd_empty_state(ui: &mut Ui, message: &str, min_height: f32, dark: bool) {
    let pal = AntPalette::for_theme(dark);
    let w = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, min_height.max(88.0)), Sense::hover());
    let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.center().y - 12.0), vec2(34.0, 34.0));
    paint_icon(ui.painter(), icon_rect, Icon::Inbox, Color32::from_rgba_unmultiplied(pal.text_muted.r(), pal.text_muted.g(), pal.text_muted.b(), 120));
    ui.painter().text(
        pos2(rect.center().x, rect.center().y + 18.0),
        egui::Align2::CENTER_CENTER,
        message,
        FontId::proportional(12.5),
        pal.text_muted,
    );
}

/// AntD underline tab bar with active bottom brand indicator.
/// Returns `true` if a tab was clicked and changed.
pub fn antd_underline_tabs(ui: &mut Ui, tabs: &[&str], active: &mut usize, dark: bool) -> bool {
    let pal = AntPalette::for_theme(dark);
    let mut changed = false;
    let w = ui.available_width();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (idx, label) in tabs.iter().enumerate() {
            let is_act = idx == *active;
            let col = if is_act { pal.brand } else { pal.text_muted };
            let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.0), col);
            let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 4.0, 32.0), Sense::click());
            if resp.clicked() && !is_act {
                *active = idx;
                changed = true;
            }
            let draw_col = if is_act || resp.hovered() { pal.brand } else { pal.text };
            ui.painter().galley(pos2(rect.left() + 2.0, rect.center().y - g.size().y * 0.5), g, draw_col);
            if is_act {
                ui.painter().line_segment(
                    [pos2(rect.left(), rect.bottom() - 1.0), pos2(rect.right(), rect.bottom() - 1.0)],
                    Stroke::new(2.0_f32, pal.brand),
                );
            }
        }
    });
    let (line_rect, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().line_segment([line_rect.left_top(), line_rect.right_top()], Stroke::new(1.0_f32, pal.border));
    changed
}

/// Crisp `24×24` AntD subtle delete icon button (red on hover).
pub fn antd_trash_btn(ui: &mut Ui, dark: bool) -> Response {
    let pal = AntPalette::for_theme(dark);
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if resp.hovered() {
        let bg = if dark { Color32::from_rgb(0x3A, 0x1E, 0x1F) } else { Color32::from_rgb(0xFF, 0xF1, 0xF0) };
        ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
    }
    let col = if resp.hovered() { BRAND_DANGER } else { pal.text_muted };
    paint_icon(ui.painter(), rect.shrink(5.5), Icon::Trash, col);
    resp
}

/// Configures an egui popup/context menu to match DB Studio desktop `.tree-context-menu`:
/// borderless rows, compact 2px vertical spacing, crisp neutral slate hover (`#f0f4f8`),
/// and flush submenu buttons with no outer button frame.
pub fn antd_context_menu_style(ui: &mut Ui, dark: bool) {
    ui.set_min_width(196.0);
    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
    ui.spacing_mut().button_padding = vec2(10.0, 5.0);
    ui.spacing_mut().interact_size.y = 26.0;
    let hover_bg = if dark {
        Color32::from_rgb(0x2D, 0x36, 0x33)
    } else {
        Color32::from_rgb(0xF0, 0xF4, 0xF8)
    };
    let fg = if dark {
        Color32::from_rgb(0xEE, 0xF3, 0xF8)
    } else {
        Color32::from_rgb(0x20, 0x2B, 0x38)
    };
    let v = ui.visuals_mut();
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, fg);
    v.widgets.inactive.corner_radius = CornerRadius::same(6);

    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.hovered.weak_bg_fill = hover_bg;
    v.widgets.hovered.bg_fill = hover_bg;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, fg);
    v.widgets.hovered.corner_radius = CornerRadius::same(6);

    v.widgets.open.bg_stroke = Stroke::NONE;
    v.widgets.open.weak_bg_fill = hover_bg;
    v.widgets.open.bg_fill = hover_bg;
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, fg);
    v.widgets.open.corner_radius = CornerRadius::same(6);

    v.widgets.active.bg_stroke = Stroke::NONE;
    v.widgets.active.weak_bg_fill = hover_bg;
    v.widgets.active.bg_fill = hover_bg;
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, fg);
    v.widgets.active.corner_radius = CornerRadius::same(6);
}

/// Thin 1px divider inside context menus matching desktop `.tree-context-divider`.
pub fn antd_menu_divider(ui: &mut Ui, dark: bool) {
    let w = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 9.0), Sense::hover());
    let col = if dark {
        Color32::from_rgb(0x35, 0x3D, 0x39)
    } else {
        Color32::from_rgb(0xE6, 0xEB, 0xF0)
    };
    let y = rect.center().y;
    ui.painter().line_segment(
        [pos2(rect.left() + 6.0, y), pos2(rect.right() - 6.0, y)],
        Stroke::new(1.0_f32, col),
    );
}

/// Nested submenu row styled identically to `antd_menu_item` (no default egui button border).
pub fn antd_submenu(ui: &mut Ui, label: &str, dark: bool, add_contents: impl FnOnce(&mut Ui)) {
    antd_context_menu_style(ui, dark);
    ui.menu_button(egui::RichText::new(label).size(12.0), |ui| {
        antd_context_menu_style(ui, dark);
        add_contents(ui);
    });
}

/// Desktop-matched context menu row (`.tree-context-item`) with optional left icon,
/// right-aligned shortcut hint, neutral slate hover (`#f0f4f8`), and danger tint (`#c42b1c`).
pub fn antd_menu_item(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    shortcut: Option<&str>,
    danger: bool,
    dark: bool,
) -> Response {
    let pal = AntPalette::for_theme(dark);
    let fg = if danger {
        if dark { Color32::from_rgb(0xF8, 0x71, 0x71) } else { Color32::from_rgb(0xC4, 0x2B, 0x1C) }
    } else if dark {
        Color32::from_rgb(0xEE, 0xF3, 0xF8)
    } else {
        Color32::from_rgb(0x20, 0x2B, 0x38)
    };
    let desired_w = ui.available_width().max(186.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(desired_w, 26.0), Sense::click());
    if resp.hovered() {
        let bg = if danger {
            if dark { Color32::from_rgb(0x3A, 0x1E, 0x1F) } else { Color32::from_rgb(0xFF, 0xF1, 0xF0) }
        } else if dark {
            Color32::from_rgb(0x2D, 0x36, 0x33)
        } else {
            Color32::from_rgb(0xF0, 0xF4, 0xF8)
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    }
    let mut x = rect.left() + 10.0;
    if let Some(ic) = icon {
        let ir = Rect::from_min_size(pos2(x, rect.center().y - 6.0), vec2(12.0, 12.0));
        paint_icon(ui.painter(), ir, ic, if danger { fg } else { pal.text_muted });
        x += 19.0;
    }
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.5), fg);
    ui.painter().galley(pos2(x, rect.center().y - g.size().y * 0.5), g, fg);
    if let Some(sc) = shortcut {
        let sg = ui.painter().layout_no_wrap(sc.to_string(), FontId::proportional(11.0), pal.text_muted);
        ui.painter().galley(pos2(rect.right() - sg.size().x - 10.0, rect.center().y - sg.size().y * 0.5), sg, pal.text_muted);
    }
    resp
}
