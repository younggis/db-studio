//! Lightweight, zero-dependency Markdown renderer for `egui`.
//! Renders LLM responses (headings, GFM tables, lists, blockquotes, **bold**, and `inline code`)
//! cleanly in the Spatial Harness thinking card without exposing raw Markdown syntax.

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, Stroke, TextFormat};
use eframe::egui::text::LayoutJob;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading { level: u8, text: String },
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    Bullet(String),
    Numbered { prefix: String, text: String },
    Quote(String),
    Paragraph(String),
    Divider,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSpan {
    Plain(String),
    Bold(String),
    Code(String),
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| c == '|' || c == '-' || c == ':' || c == ' ' || c == '\t')
}

fn split_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if let Some(rest) = s.strip_suffix('|') {
        s = rest;
    }
    s.split('|').map(|c| c.trim().to_string()).collect()
}

pub fn parse_markdown_blocks(input: &str) -> Vec<MdBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // Horizontal rule
        if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-' || c == ' ')
                || trimmed.chars().all(|c| c == '*' || c == ' '))
            && trimmed.chars().filter(|c| *c == '-' || *c == '*').count() >= 3
        {
            blocks.push(MdBlock::Divider);
            i += 1;
            continue;
        }
        // Headings (# .. ####)
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|&c| c == '#').count().min(4) as u8;
            let rest = trimmed[level as usize..].trim();
            if !rest.is_empty() {
                blocks.push(MdBlock::Heading {
                    level,
                    text: rest.to_string(),
                });
                i += 1;
                continue;
            }
        }
        // GFM Table: header row + separator row
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let headers = split_table_row(trimmed);
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let row_line = lines[i].trim();
                if row_line.is_empty() || !row_line.contains('|') {
                    break;
                }
                rows.push(split_table_row(row_line));
                i += 1;
            }
            blocks.push(MdBlock::Table { headers, rows });
            continue;
        }
        // Blockquote
        if let Some(rest) = trimmed.strip_prefix('>') {
            let mut quote_lines = vec![rest.trim().to_string()];
            i += 1;
            while i < lines.len() {
                if let Some(next_q) = lines[i].trim().strip_prefix('>') {
                    quote_lines.push(next_q.trim().to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MdBlock::Quote(quote_lines.join("\n")));
            continue;
        }
        // Unordered list
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            blocks.push(MdBlock::Bullet(rest.trim().to_string()));
            i += 1;
            continue;
        }
        // Ordered list (e.g. "1. foo")
        let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && digits <= 3 {
            let after = &trimmed[digits..];
            if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
                blocks.push(MdBlock::Numbered {
                    prefix: format!("{}.", &trimmed[..digits]),
                    text: rest.trim().to_string(),
                });
                i += 1;
                continue;
            }
        }
        // Paragraph
        blocks.push(MdBlock::Paragraph(trimmed.to_string()));
        i += 1;
    }

    blocks
}

pub fn parse_inline_spans(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0usize;
    let mut buf = String::new();

    let flush_plain = |buf: &mut String, spans: &mut Vec<InlineSpan>| {
        if !buf.is_empty() {
            spans.push(InlineSpan::Plain(std::mem::take(buf)));
        }
    };

    while i < n {
        // Bold **...**
        if i + 1 < n && chars[i] == '*' && chars[i + 1] == '*' {
            if let Some(end_rel) = (i + 2..n.saturating_sub(1))
                .find(|&j| chars[j] == '*' && chars[j + 1] == '*')
            {
                flush_plain(&mut buf, &mut spans);
                let inner: String = chars[i + 2..end_rel].iter().collect();
                if !inner.is_empty() {
                    spans.push(InlineSpan::Bold(inner));
                }
                i = end_rel + 2;
                continue;
            }
        }
        // Inline code `...`
        if chars[i] == '`' {
            if let Some(end_rel) = (i + 1..n).find(|&j| chars[j] == '`') {
                flush_plain(&mut buf, &mut spans);
                let inner: String = chars[i + 1..end_rel].iter().collect();
                if !inner.is_empty() {
                    spans.push(InlineSpan::Code(inner));
                }
                i = end_rel + 1;
                continue;
            }
        }
        buf.push(chars[i]);
        i += 1;
    }
    flush_plain(&mut buf, &mut spans);
    spans
}

fn build_inline_job(
    text: &str,
    size: f32,
    fg: Color32,
    accent: Color32,
    code_bg: Color32,
    base_bold: bool,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    for span in parse_inline_spans(text) {
        match span {
            InlineSpan::Plain(s) => {
                job.append(
                    &s,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(size),
                        color: fg,
                        ..Default::default()
                    },
                );
            }
            InlineSpan::Bold(s) => {
                job.append(
                    &s,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(if base_bold { size } else { size + 0.3 }),
                        color: if base_bold { fg } else { accent },
                        ..Default::default()
                    },
                );
            }
            InlineSpan::Code(s) => {
                job.append(
                    &format!(" {s} "),
                    0.0,
                    TextFormat {
                        font_id: FontId::monospace((size - 0.8).max(9.5)),
                        color: accent,
                        background: code_bg,
                        ..Default::default()
                    },
                );
            }
        }
    }
    job
}

#[allow(clippy::too_many_arguments)]
pub fn render_markdown(
    ui: &mut egui::Ui,
    md: &str,
    dark: bool,
    accent: Color32,
    fg: Color32,
    muted: Color32,
    border_col: Color32,
    subtle_bg: Color32,
) {
    let code_bg = if dark {
        Color32::from_rgb(0x1E, 0x29, 0x3B)
    } else {
        Color32::from_rgb(0xEC, 0xF2, 0xF9)
    };
    let header_bg = if dark {
        Color32::from_rgb(0x1E, 0x26, 0x2B)
    } else {
        Color32::from_rgb(0xF1, 0xF5, 0xF9)
    };
    let quote_bg = if dark {
        Color32::from_rgb(0x1C, 0x24, 0x2A)
    } else {
        Color32::from_rgb(0xF8, 0xFA, 0xFC)
    };

    let blocks = parse_markdown_blocks(md);
    for (idx, block) in blocks.iter().enumerate() {
        match block {
            MdBlock::Heading { level, text } => {
                if idx > 0 {
                    ui.add_space(5.0);
                }
                let size = match level {
                    1 => 13.5,
                    2 => 12.5,
                    _ => 11.5,
                };
                let job = build_inline_job(text, size, fg, accent, code_bg, true);
                ui.add(egui::Label::new(job).wrap());
                ui.add_space(2.0);
            }
            MdBlock::Divider => {
                ui.add_space(3.0);
                ui.separator();
                ui.add_space(3.0);
            }
            MdBlock::Paragraph(text) => {
                let job = build_inline_job(text, 11.0, fg, accent, code_bg, false);
                ui.add(egui::Label::new(job).wrap());
                ui.add_space(2.0);
            }
            MdBlock::Bullet(text) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("•").size(11.0).color(accent));
                    let job = build_inline_job(text, 11.0, fg, accent, code_bg, false);
                    ui.add(egui::Label::new(job).wrap());
                });
            }
            MdBlock::Numbered { prefix, text } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(prefix).strong().size(11.0).color(accent));
                    let job = build_inline_job(text, 11.0, fg, accent, code_bg, false);
                    ui.add(egui::Label::new(job).wrap());
                });
            }
            MdBlock::Quote(text) => {
                ui.add_space(2.0);
                egui::Frame::new()
                    .fill(quote_bg)
                    .stroke(Stroke::new(1.0, border_col))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(9, 5))
                    .show(ui, |ui| {
                        let job = build_inline_job(text, 10.5, muted, accent, code_bg, false);
                        ui.add(egui::Label::new(job).wrap());
                    });
                ui.add_space(2.0);
            }
            MdBlock::Table { headers, rows } => {
                ui.add_space(3.0);
                egui::Frame::new()
                    .fill(subtle_bg)
                    .stroke(Stroke::new(1.0, border_col))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        let grid_id = ui.id().with(("md_table", idx));
                        egui::Grid::new(grid_id)
                            .striped(true)
                            .spacing([12.0, 4.0])
                            .show(ui, |ui| {
                                for h in headers {
                                    egui::Frame::new()
                                        .fill(header_bg)
                                        .corner_radius(CornerRadius::same(3))
                                        .inner_margin(Margin::symmetric(5, 2))
                                        .show(ui, |ui| {
                                            let job = build_inline_job(h, 10.5, fg, accent, code_bg, true);
                                            ui.add(egui::Label::new(job));
                                        });
                                }
                                ui.end_row();
                                for row in rows {
                                    for c in 0..headers.len() {
                                        let cell = row.get(c).map(String::as_str).unwrap_or("");
                                        let job = build_inline_job(cell, 10.5, fg, accent, code_bg, false);
                                        ui.add(egui::Label::new(job).wrap());
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.add_space(3.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_tables_and_lists() {
        let md = "## ✓ 任务完成\n\n| 句柄 | 要素数 |\n|---|---|\n| **T1** | 10711 |\n\n- 第一项\n> 备注";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(blocks.len(), 4);
        assert!(matches!(&blocks[0], MdBlock::Heading { level: 2, text } if text.contains("任务完成")));
        assert!(matches!(&blocks[1], MdBlock::Table { headers, rows } if headers.len() == 2 && rows.len() == 1));
        assert!(matches!(&blocks[2], MdBlock::Bullet(t) if t == "第一项"));
        assert!(matches!(&blocks[3], MdBlock::Quote(t) if t == "备注"));
    }

    #[test]
    fn parses_bold_and_inline_code_spans() {
        let spans = parse_inline_spans("生成 **T2** 图层（`capStyle=flat`）");
        assert_eq!(
            spans,
            vec![
                InlineSpan::Plain("生成 ".into()),
                InlineSpan::Bold("T2".into()),
                InlineSpan::Plain(" 图层（".into()),
                InlineSpan::Code("capStyle=flat".into()),
                InlineSpan::Plain("）".into()),
            ]
        );
    }
}
