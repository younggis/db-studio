//! Native GPU-rendered SSH terminal widget powered by `vt100` + `egui::Painter`.

use std::num::NonZeroU16;

use egui::{Align2, Color32, Event, FontId, Key, Modifiers, Pos2, Rect, Sense, Ui, Vec2};
use storage_core::remote::RemoteSnippet;
use storage_core::EnvironmentTag;

pub const NATIVE_TERMINAL_SCROLLBACK: usize = 20_000;

pub enum TerminalAction {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    OpenSftp,
    Reconnect,
    Clear,
}

pub struct NativeTerminalTab {
    pub tab_id: String,
    pub session_id: Option<String>,
    pub profile_id: String,
    pub title: String,
    pub env: Option<EnvironmentTag>,
    pub parser: vt100::Parser,
    pub cols: u16,
    pub rows: u16,
    pub scroll_offset: usize,
    pub connected: bool,
    pub connecting: bool,
    pub search_query: String,
    pub last_error: Option<String>,
}

impl NativeTerminalTab {
    pub fn new(
        tab_id: String,
        profile_id: String,
        title: String,
        env: Option<EnvironmentTag>,
    ) -> Self {
        let cols = 100u16;
        let rows = 30u16;
        Self {
            tab_id,
            session_id: None,
            profile_id,
            title,
            env,
            parser: vt100::Parser::new(
                NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN),
                NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN),
                NATIVE_TERMINAL_SCROLLBACK,
            ),
            cols,
            rows,
            scroll_offset: 0,
            connected: false,
            connecting: true,
            search_query: String::new(),
            last_error: None,
        }
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub fn clear_screen(&mut self) {
        self.parser = vt100::Parser::new(
            NonZeroU16::new(self.rows).unwrap_or(NonZeroU16::MIN),
            NonZeroU16::new(self.cols).unwrap_or(NonZeroU16::MIN),
            NATIVE_TERMINAL_SCROLLBACK,
        );
        self.scroll_offset = 0;
    }

    pub fn render(&mut self, ui: &mut Ui, mono_font: FontId, snippets: &[RemoteSnippet]) -> Vec<TerminalAction> {
        let mut actions = Vec::new();

        if matches!(self.env, Some(EnvironmentTag::Prod)) {
            egui::Frame::NONE
                .fill(Color32::from_rgb(220, 38, 38))
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new("⚠ 生产环境终端 — 请谨慎执行写操作或删除命令")
                            .color(Color32::WHITE)
                            .size(11.5)
                            .strong(),
                    );
                });
        }

        // Compact terminal toolbar
        ui.horizontal_wrapped(|ui| {
            let (status_text, status_color) = if self.connected {
                ("已连接", Color32::from_rgb(22, 163, 74))
            } else if self.connecting {
                ("连接中...", Color32::from_rgb(37, 99, 235))
            } else {
                ("已断开", Color32::from_rgb(100, 116, 139))
            };
            ui.colored_label(status_color, format!("● {status_text}"));
            if ui
                .add_enabled(self.connected && self.session_id.is_some(), egui::Button::new("打开 SFTP"))
                .clicked()
            {
                actions.push(TerminalAction::OpenSftp);
            }
            if ui.button("重连").clicked() {
                actions.push(TerminalAction::Reconnect);
            }
            if ui.button("清屏").clicked() {
                actions.push(TerminalAction::Clear);
            }
            ui.menu_button("快捷命令", |ui| {
                for sn in snippets {
                    if ui.button(&sn.name).clicked() {
                        let cmd = if sn.append_newline {
                            format!("{}\r", sn.command)
                        } else {
                            sn.command.clone()
                        };
                        actions.push(TerminalAction::Write(cmd.into_bytes()));
                        ui.close_menu();
                    }
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search_query)
                        .hint_text("搜索...")
                        .desired_width(140.0),
                );
            });
        });

        ui.separator();

        // Terminal canvas
        let avail = ui.available_size().max(Vec2::new(200.0, 140.0));
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        if response.clicked() {
            ui.memory_mut(|m| m.request_focus(response.id));
        }

        let painter = ui.painter_at(rect);
        let default_bg = Color32::from_rgb(15, 23, 42);
        let default_fg = Color32::from_rgb(226, 232, 240);
        painter.rect_filled(rect, 4.0, default_bg);

        // Measure monospace cell size
        let galley = painter.layout_no_wrap("M".into(), mono_font.clone(), default_fg);
        let cell_w = galley.size().x.max(6.0);
        let cell_h = (galley.size().y * 1.18).max(12.0);
        let pad_x = 6.0;
        let pad_y = 4.0;

        let new_cols = (((rect.width() - pad_x * 2.0) / cell_w).floor() as i32).clamp(20, 400) as u16;
        let new_rows = (((rect.height() - pad_y * 2.0) / cell_h).floor() as i32).clamp(6, 200) as u16;
        if new_cols != self.cols || new_rows != self.rows {
            self.cols = new_cols;
            self.rows = new_rows;
            self.parser.screen_mut().set_size(
                NonZeroU16::new(new_rows).unwrap_or(NonZeroU16::MIN),
                NonZeroU16::new(new_cols).unwrap_or(NonZeroU16::MIN),
            );
            actions.push(TerminalAction::Resize {
                cols: new_cols,
                rows: new_rows,
            });
        }

        // Scrollback handling
        let is_alt_screen = self.parser.screen().alternate_screen();
        if response.hovered() {
            let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll_y.abs() > 1.0 {
                let lines = (scroll_y / cell_h).round() as isize;
                if is_alt_screen {
                    let seq = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
                    for _ in 0..lines.unsigned_abs().min(5) {
                        actions.push(TerminalAction::Write(seq.to_vec()));
                    }
                } else {
                    let next = (self.scroll_offset as isize + lines).max(0) as usize;
                    self.parser.screen_mut().set_scrollback(next);
                    self.scroll_offset = self.parser.screen().scrollback();
                }
            }
        }

        // Render screen cells
        let screen = self.parser.screen();
        let search_lower = self.search_query.trim().to_lowercase();
        let cursor_pos = screen.cursor_position();

        for row in 0..self.rows {
            let y = rect.top() + pad_y + (row as f32) * cell_h;
            let row_text = if !search_lower.is_empty() {
                screen.contents_between(row, 0, row, self.cols).to_lowercase()
            } else {
                String::new()
            };
            let row_matches = !search_lower.is_empty() && row_text.contains(&search_lower);

            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let x = rect.left() + pad_x + (col as f32) * cell_w;
                let span_w = if cell.is_wide() { cell_w * 2.0 } else { cell_w };
                let cell_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(span_w, cell_h));

                let mut fg = vt100_color_to_egui(cell.fgcolor(), default_fg);
                let mut bg = vt100_color_to_egui(cell.bgcolor(), default_bg);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 170);
                }
                if bg != default_bg {
                    painter.rect_filled(cell_rect, 0.0, bg);
                } else if row_matches {
                    painter.rect_filled(cell_rect, 0.0, Color32::from_rgba_unmultiplied(234, 179, 8, 55));
                }

                let ch = cell.contents();
                if !ch.is_empty() && ch != " " {
                    painter.text(
                        Pos2::new(x, y + cell_h * 0.5),
                        Align2::LEFT_CENTER,
                        ch,
                        mono_font.clone(),
                        fg,
                    );
                }
                if cell.underline() {
                    painter.line_segment(
                        [
                            Pos2::new(x, y + cell_h - 1.5),
                            Pos2::new(x + span_w, y + cell_h - 1.5),
                        ],
                        egui::Stroke::new(1.0_f32, fg),
                    );
                }
            }
        }

        // Draw cursor block when live at bottom and not hidden
        if self.connected && self.scroll_offset == 0 && !screen.hide_cursor() {
            let (cr, cc) = cursor_pos;
            if cr < self.rows && cc < self.cols {
                let cx = rect.left() + pad_x + (cc as f32) * cell_w;
                let cy = rect.top() + pad_y + (cr as f32) * cell_h;
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(cell_w.max(2.0), cell_h)),
                    0.0,
                    Color32::from_rgba_unmultiplied(56, 189, 248, 160),
                );
            }
        }

        // Keyboard / IME / Paste input when focused
        if self.connected && ui.memory(|m| m.has_focus(response.id)) {
            let app_cursor = self.parser.screen().application_cursor();
            let bracketed = self.parser.screen().bracketed_paste();
            let events = ui.input(|i| i.events.clone());
            for ev in events {
                match ev {
                    Event::Text(text) => {
                        actions.push(TerminalAction::Write(text.into_bytes()));
                    }
                    Event::Ime(egui::ImeEvent::Commit(text)) => {
                        actions.push(TerminalAction::Write(text.into_bytes()));
                    }
                    Event::Paste(text) => {
                        if bracketed {
                            let mut buf = Vec::with_capacity(text.len() + 12);
                            buf.extend_from_slice(b"\x1b[200~");
                            buf.extend_from_slice(text.as_bytes());
                            buf.extend_from_slice(b"\x1b[201~");
                            actions.push(TerminalAction::Write(buf));
                        } else {
                            actions.push(TerminalAction::Write(text.into_bytes()));
                        }
                    }
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if modifiers.ctrl && modifiers.shift && key == Key::C {
                            let txt = self.parser.screen().contents();
                            ui.ctx().copy_text(txt);
                            continue;
                        }
                        if let Some(seq) = encode_egui_key(key, modifiers, app_cursor) {
                            actions.push(TerminalAction::Write(seq));
                        }
                    }
                    _ => {}
                }
            }
        }

        actions
    }
}

fn encode_egui_key(key: Key, mods: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    if mods.ctrl && !mods.alt && !mods.shift {
        let ctrl = match key {
            Key::A => Some(0x01u8),
            Key::B => Some(0x02),
            Key::C => Some(0x03),
            Key::D => Some(0x04),
            Key::E => Some(0x05),
            Key::F => Some(0x06),
            Key::G => Some(0x07),
            Key::H => Some(0x08),
            Key::I => Some(0x09),
            Key::J => Some(0x0A),
            Key::K => Some(0x0B),
            Key::L => Some(0x0C),
            Key::M => Some(0x0D),
            Key::N => Some(0x0E),
            Key::O => Some(0x0F),
            Key::P => Some(0x10),
            Key::Q => Some(0x11),
            Key::R => Some(0x12),
            Key::S => Some(0x13),
            Key::T => Some(0x14),
            Key::U => Some(0x15),
            Key::V => Some(0x16),
            Key::W => Some(0x17),
            Key::X => Some(0x18),
            Key::Y => Some(0x19),
            Key::Z => Some(0x1A),
            _ => None,
        };
        if let Some(byte) = ctrl {
            return Some(vec![byte]);
        }
    }

    let bytes: &[u8] = match key {
        Key::Enter => b"\r",
        Key::Backspace => b"\x7f",
        Key::Tab => b"\t",
        Key::Escape => b"\x1b",
        Key::ArrowUp => if app_cursor { b"\x1bOA" } else { b"\x1b[A" },
        Key::ArrowDown => if app_cursor { b"\x1bOB" } else { b"\x1b[B" },
        Key::ArrowRight => if app_cursor { b"\x1bOC" } else { b"\x1b[C" },
        Key::ArrowLeft => if app_cursor { b"\x1bOD" } else { b"\x1b[D" },
        Key::Home => b"\x1b[H",
        Key::End => b"\x1b[F",
        Key::PageUp => b"\x1b[5~",
        Key::PageDown => b"\x1b[6~",
        Key::Delete => b"\x1b[3~",
        Key::Insert => b"\x1b[2~",
        Key::F1 => b"\x1bOP",
        Key::F2 => b"\x1bOQ",
        Key::F3 => b"\x1bOR",
        Key::F4 => b"\x1bOS",
        Key::F5 => b"\x1b[15~",
        Key::F6 => b"\x1b[17~",
        Key::F7 => b"\x1b[18~",
        Key::F8 => b"\x1b[19~",
        Key::F9 => b"\x1b[20~",
        Key::F10 => b"\x1b[21~",
        Key::F11 => b"\x1b[23~",
        Key::F12 => b"\x1b[24~",
        _ => return None,
    };
    Some(bytes.to_vec())
}

fn vt100_color_to_egui(color: vt100::Color, fallback: Color32) -> Color32 {
    match color {
        vt100::Color::Default => fallback,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(idx) => ansi_256_color(idx),
    }
}

fn ansi_256_color(idx: u8) -> Color32 {
    const ANSI16: [(u8, u8, u8); 16] = [
        (30, 41, 59),
        (239, 68, 68),
        (34, 197, 94),
        (234, 179, 8),
        (59, 130, 246),
        (168, 85, 247),
        (6, 182, 212),
        (226, 232, 240),
        (100, 116, 139),
        (248, 113, 113),
        (74, 222, 128),
        (250, 204, 21),
        (96, 165, 250),
        (192, 132, 252),
        (34, 211, 238),
        (248, 250, 252),
    ];
    if idx < 16 {
        let (r, g, b) = ANSI16[idx as usize];
        return Color32::from_rgb(r, g, b);
    }
    if idx < 232 {
        let n = idx - 16;
        let r = n / 36;
        let g = (n % 36) / 6;
        let b = n % 6;
        let map = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        return Color32::from_rgb(map(r), map(g), map(b));
    }
    let gray = 8 + (idx - 232) * 10;
    Color32::from_rgb(gray, gray, gray)
}
