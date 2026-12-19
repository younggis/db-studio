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
                border: Color32::from_rgb(0xE2, 0xE7, 0xE1),
                border_control: Color32::from_rgb(0xD2, 0xD9, 0xD4),
                text: Color32::from_rgb(0x23, 0x29, 0x25),
                text_muted: Color32::from_rgb(0x66, 0x73, 0x6A),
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
    let pal = AntPalette::for_theme(dark);
    let inner_w = (width - 20.0).max(52.0);
    let desired = vec2(width.max(72.0), 30.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());

    let input_rect = rect.shrink2(vec2(10.0, 5.0));
    let id = ui.next_auto_id();
    let has_focus = ui.memory(|m| m.has_focus(id));

    let border_col = if has_focus { pal.brand } else { pal.border_control };
    if has_focus {
        ui.painter().rect_stroke(rect.expand(1.5), CornerRadius::same(7), Stroke::new(2.0_f32, pal.brand_soft), StrokeKind::Outside);
    }
    ui.painter().rect_filled(rect, CornerRadius::same(6), pal.surface);
    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border_col), StrokeKind::Inside);

    ui.put(
        input_rect,
        egui::TextEdit::singleline(value)
            .id(id)
            .frame(false)
            .password(password)
            .desired_width(inner_w)
            .hint_text(hint)
            .font(FontId::proportional(12.0)),
    )
}

/// AntD 16×16 rounded-square checkbox with crisp painted white checkmark.
pub fn antd_checkbox(ui: &mut Ui, checked: &mut bool, label: &str, dark: bool) -> Response {
    let pal = AntPalette::for_theme(dark);
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.0), pal.text);
    let gap = if label.is_empty() { 0.0 } else { 7.0 };
    let desired = vec2(16.0 + gap + galley.size().x, 22.0);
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
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.0), pal.text);
    let gap = if label.is_empty() { 0.0 } else { 8.0 };
    let tw = 34.0_f32;
    let th = 18.0_f32;
    let desired = vec2(tw + gap + galley.size().x, 22.0);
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
    let pal = AntPalette::for_theme(dark);
    let text_col = match kind {
        BtnKind::Primary => Color32::WHITE,
        BtnKind::Danger => BRAND_DANGER,
        BtnKind::Default | BtnKind::Ghost => pal.text,
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.0), text_col);
    let iw = if icon.is_some() { 14.0 } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() { 5.0 } else { 0.0 };
    let pad_x = if kind == BtnKind::Ghost { 8.0 } else { 12.0 };
    let desired = vec2(pad_x * 2.0 + iw + gap + galley.size().x, 30.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    let (fill, stroke) = match kind {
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
            let f = if resp.hovered() { pal.subtle } else { pal.surface };
            let s = Stroke::new(1.0_f32, if resp.hovered() { pal.brand } else { pal.border_control });
            (f, s)
        }
        BtnKind::Ghost => {
            let f = if resp.hovered() { pal.subtle } else { Color32::TRANSPARENT };
            (f, Stroke::NONE)
        }
    };

    // Subtle AntD 5 box-shadow for Primary / Default / Danger buttons
    match kind {
        BtnKind::Primary => {
            let shadow_alpha = if resp.hovered() { 56 } else { 38 };
            ui.painter().rect_filled(
                rect.translate(vec2(0.0, 2.0)),
                CornerRadius::same(6),
                Color32::from_rgba_unmultiplied(0x31, 0x5E, 0x87, shadow_alpha),
            );
            ui.painter().rect_filled(
                rect.translate(vec2(0.0, 1.0)),
                CornerRadius::same(6),
                Color32::from_black_alpha(18),
            );
        }
        BtnKind::Default | BtnKind::Danger => {
            ui.painter().rect_filled(
                rect.translate(vec2(0.0, 1.0)),
                CornerRadius::same(6),
                Color32::from_black_alpha(if dark { 32 } else { 14 }),
            );
        }
        BtnKind::Ghost => {}
    }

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
    let pal = AntPalette::for_theme(dark);
    let desired = vec2(width.max(100.0), 30.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());

    let id = ui.next_auto_id();
    let has_focus = ui.memory(|m| m.has_focus(id));
    let border_col = if has_focus { pal.brand } else { pal.border_control };
    if has_focus {
        ui.painter().rect_stroke(rect.expand(1.5), CornerRadius::same(7), Stroke::new(2.0_f32, pal.brand_soft), StrokeKind::Outside);
    }
    ui.painter().rect_filled(rect.translate(vec2(0.0, 1.0)), CornerRadius::same(6), Color32::from_black_alpha(if dark { 24 } else { 10 }));
    ui.painter().rect_filled(rect, CornerRadius::same(6), pal.surface);
    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border_col), StrokeKind::Inside);

    let icon_rect = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 6.5), vec2(13.0, 13.0));
    paint_icon(ui.painter(), icon_rect, Icon::Search, if has_focus { pal.brand } else { pal.text_muted });

    let kbd_reserve = if let Some(sc) = shortcut {
        let g = ui.painter().layout_no_wrap(sc.to_string(), FontId::proportional(10.0), pal.text_muted);
        let kw = g.size().x + 10.0;
        let kr = Rect::from_min_size(pos2(rect.right() - kw - 6.0, rect.center().y - 9.0), vec2(kw, 18.0));
        ui.painter().rect_filled(kr, CornerRadius::same(4), pal.subtle);
        ui.painter().rect_stroke(kr, CornerRadius::same(4), Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);
        ui.painter().galley(pos2(kr.center().x - g.size().x * 0.5, kr.center().y - g.size().y * 0.5), g, pal.text_muted);
        kw + 10.0
    } else {
        8.0
    };

    let input_rect = Rect::from_min_max(
        pos2(icon_rect.right() + 6.0, rect.top() + 5.0),
        pos2(rect.right() - kbd_reserve, rect.bottom() - 5.0),
    );
    ui.put(
        input_rect,
        egui::TextEdit::singleline(value)
            .id(id)
            .frame(false)
            .desired_width((input_rect.width()).max(40.0))
            .hint_text(hint)
            .font(FontId::proportional(12.0)),
    )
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

/// AntD-styled ComboBox dropdown locked to exact `30px` height to align with `antd_input` and `antd_button`.
pub fn antd_select(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    selected_text: &str,
    width: f32,
    dark: bool,
    add_contents: impl FnOnce(&mut Ui),
) {
    let pal = AntPalette::for_theme(dark);
    let target_w = width.max(72.0);
    let inner_w = (target_w - 16.0).max(40.0);
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border_control))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_min_height(28.0);
            ui.set_max_height(28.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().interact_size.y = 28.0;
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
    let modal_resp = egui::Modal::new(egui::Id::new(id_salt))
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
                    add_body(ui);
                });

            if let Some(footer_fn) = add_footer {
                antd_modal_footer(ui, width, dark, footer_fn);
            }
        });

    close_clicked || modal_resp.should_close()
}

/// Draggable floating AntD popup window (no backdrop dim — ideal for bottom-right `GIS AI 助手`).
/// Returns `true` if the user clicked the header `×` close button.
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
        .resizable(true)
        .frame(antd_modal_frame(dark))
        .current_pos(cur_pos)
        .default_size(vec2(width, height))
        .show(ctx, |ui| {
            let cur_w = ui.available_width().max(380.0);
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

                    // Header (~58px): close (`×`) on the LEFT per desktop convention
                    egui::Frame::new()
                        .fill(pal.surface)
                        .inner_margin(Margin::symmetric(20, 12))
                        .show(ui, |ui| {
                            ui.set_min_height(34.0);
                            ui.set_width((drawer_w - 40.0).max(200.0));
                            ui.horizontal(|ui| {
                                if antd_close_button(ui, dark).clicked() {
                                    should_close = true;
                                }
                                ui.add_space(4.0);
                                if let Some(ic) = icon {
                                    paint_icon(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(9.0, 13.0), vec2(16.0, 16.0)), ic, pal.brand);
                                    ui.add_space(22.0);
                                }
                                let right_reserve = if header_extra.is_some() { 130.0 } else { 8.0 };
                                let title_w = (drawer_w - 40.0 - 36.0 - right_reserve - if icon.is_some() { 26.0 } else { 0.0 }).max(80.0);
                                ui.allocate_ui(vec2(title_w, 34.0), |ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.label(egui::RichText::new(title).size(15.0).strong().color(pal.text));
                                        if let Some(sub) = subtitle {
                                            ui.add(egui::Label::new(egui::RichText::new(sub).size(11.0).color(pal.text_muted)).truncate());
                                        }
                                    });
                                });
                                if let Some(extra_fn) = header_extra {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), extra_fn);
                                }
                            });
                        });

                    let (line_rect, _) = ui.allocate_exact_size(vec2(drawer_w, 1.0), Sense::hover());
                    ui.painter().line_segment([line_rect.left_top(), line_rect.right_top()], Stroke::new(1.0_f32, pal.border));

                    // Body (24px horizontal padding, fills remaining height with scrolling)
                    let body_h = (drawer_h - 62.0).max(120.0);
                    egui::ScrollArea::vertical()
                        .id_salt((id_salt, "drawer_scroll"))
                        .max_height(body_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .fill(pal.surface)
                                .inner_margin(Margin::symmetric(24, 18))
                                .show(ui, |ui| {
                                    ui.set_width((drawer_w - 48.0).max(180.0));
                                    ui.spacing_mut().item_spacing.y = 10.0;
                                    add_body(ui);
                                });
                        });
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
    Warning,
    Danger,
}

/// AntD alert banner with crisp icon, tinted background, and 1px border.
pub fn antd_alert(ui: &mut Ui, kind: AlertKind, text: &str, dark: bool) {
    let (bg, border, fg, icon) = match (kind, dark) {
        (AlertKind::Info, false) => (Color32::from_rgb(0xE8, 0xF1, 0xF8), Color32::from_rgb(0xBF, 0xD4, 0xE6), Color32::from_rgb(0x1E, 0x3A, 0x52), Icon::Info),
        (AlertKind::Info, true) => (Color32::from_rgb(0x1C, 0x2A, 0x36), Color32::from_rgb(0x31, 0x52, 0x6E), Color32::from_rgb(0xC9, 0xDE, 0xF2), Icon::Info),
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
        FontId::proportional(12.0),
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

/// AntD-styled context menu row with optional left icon, right-aligned shortcut hint, and danger tint.
pub fn antd_menu_item(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    shortcut: Option<&str>,
    danger: bool,
    dark: bool,
) -> Response {
    let pal = AntPalette::for_theme(dark);
    let fg = if danger { BRAND_DANGER } else { pal.text };
    let desired_w = ui.available_width().max(186.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(desired_w, 28.0), Sense::click());
    if resp.hovered() {
        let bg = if danger {
            if dark { Color32::from_rgb(0x3A, 0x1E, 0x1F) } else { Color32::from_rgb(0xFF, 0xF1, 0xF0) }
        } else {
            pal.brand_soft
        };
        ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
    }
    let mut x = rect.left() + 8.0;
    if let Some(ic) = icon {
        let ir = Rect::from_min_size(pos2(x, rect.center().y - 6.5), vec2(13.0, 13.0));
        paint_icon(ui.painter(), ir, ic, if danger { BRAND_DANGER } else { pal.text_muted });
        x += 20.0;
    } else {
        x += 2.0;
    }
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.0), fg);
    ui.painter().galley(pos2(x, rect.center().y - g.size().y * 0.5), g, fg);
    if let Some(sc) = shortcut {
        let sg = ui.painter().layout_no_wrap(sc.to_string(), FontId::proportional(10.5), pal.text_muted);
        ui.painter().galley(pos2(rect.right() - sg.size().x - 8.0, rect.center().y - sg.size().y * 0.5), sg, pal.text_muted);
    }
    resp
}
