//! Lightweight pure-Rust SQL syntax highlighter for `egui::TextEdit`.
//!
//! Colors are aligned with `apps/desktop/src/workbench-theme.css`.

use egui::text::LayoutJob;
use egui::{Color32, FontId, TextFormat};

const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "JOIN", "INNER", "LEFT", "RIGHT", "FULL", "OUTER", "CROSS",
    "ON", "AS", "AND", "OR", "NOT", "IN", "IS", "NULL", "TRUE", "FALSE", "LIKE", "ILIKE",
    "ORDER", "BY", "GROUP", "HAVING", "LIMIT", "OFFSET", "TOP", "DISTINCT", "UNION", "ALL",
    "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE", "TABLE", "VIEW", "INDEX",
    "DROP", "ALTER", "TRUNCATE", "BEGIN", "COMMIT", "ROLLBACK", "CASE", "WHEN", "THEN", "ELSE",
    "END", "WITH", "EXISTS", "BETWEEN", "ASC", "DESC", "PRIMARY", "KEY", "DEFAULT", "CAST",
    "COUNT", "SUM", "AVG", "MIN", "MAX", "COALESCE", "ST_ASGEOJSON", "ST_ASTEXT", "ST_BUFFER",
    "ST_INTERSECTS", "ST_AREA", "ST_LENGTH", "ST_SRID", "POSTGIS_VERSION",
];

#[derive(Debug, Clone, Copy)]
struct Palette {
    default: Color32,
    keyword: Color32,
    string: Color32,
    number: Color32,
    comment: Color32,
}

impl Palette {
    fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                default: Color32::from_rgb(0xEE, 0xF3, 0xF8),
                keyword: Color32::from_rgb(0x8C, 0xB6, 0xDB), // dark --wb-brand
                string: Color32::from_rgb(0xF5, 0xB7, 0x62),
                number: Color32::from_rgb(0xC4, 0xB5, 0xFD),
                comment: Color32::from_rgb(0x7A, 0x8A, 0x82),
            }
        } else {
            Self {
                default: Color32::from_rgb(0x23, 0x29, 0x25), // --wb-text
                keyword: Color32::from_rgb(0x31, 0x5E, 0x87), // --wb-brand
                string: Color32::from_rgb(0xB4, 0x53, 0x09),  // --wb-code-string
                number: Color32::from_rgb(0x7C, 0x3A, 0xED),  // --wb-code-number
                comment: Color32::from_rgb(0x66, 0x73, 0x6A), // --wb-text-muted
            }
        }
    }
}

pub fn highlight_sql_job(text: &str, font_id: FontId, dark: bool) -> LayoutJob {
    let pal = Palette::for_theme(dark);
    let mut job = LayoutJob::default();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // Line comment: -- ...
        if bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            job.append(&text[start..i], 0.0, TextFormat { font_id: font_id.clone(), color: pal.comment, italics: true, line_height: Some(20.0), valign: egui::Align::Center, ..Default::default() });
            continue;
        }
        // Block comment: /* ... */
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            job.append(&text[start..i], 0.0, TextFormat { font_id: font_id.clone(), color: pal.comment, italics: true, line_height: Some(20.0), valign: egui::Align::Center, ..Default::default() });
            continue;
        }
        // Single-quoted string literal
        if bytes[i] == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            job.append(&text[start..i], 0.0, TextFormat { font_id: font_id.clone(), color: pal.string, line_height: Some(20.0), valign: egui::Align::Center, ..Default::default() });
            continue;
        }
        // Number literal
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            job.append(&text[start..i], 0.0, TextFormat { font_id: font_id.clone(), color: pal.number, line_height: Some(20.0), valign: egui::Align::Center, ..Default::default() });
            continue;
        }
        // Identifier or SQL keyword
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            let upper = word.to_ascii_uppercase();
            let color = if SQL_KEYWORDS.contains(&upper.as_str()) {
                pal.keyword
            } else {
                pal.default
            };
            job.append(word, 0.0, TextFormat { font_id: font_id.clone(), color, line_height: Some(20.0), valign: egui::Align::Center, ..Default::default() });
            continue;
        }
        // Any other UTF-8 char
        let ch = text[i..].chars().next().unwrap();
        let next = i + ch.len_utf8();
        job.append(&text[i..next], 0.0, TextFormat { font_id: font_id.clone(), color: pal.default, line_height: Some(20.0), valign: egui::Align::Center, ..Default::default() });
        i = next;
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_keywords_strings_comments_and_numbers() {
        let sql = "SELECT id, 'hello' AS msg -- note\nFROM roads WHERE id >= 42;";
        let job = highlight_sql_job(sql, FontId::monospace(12.0), false);
        assert_eq!(job.text, sql);
        assert!(job.sections.len() >= 8);
    }
}
