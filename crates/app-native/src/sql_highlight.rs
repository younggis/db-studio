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

const REDIS_COMMANDS: &[&str] = &[
    "PING", "ECHO", "AUTH", "SELECT", "INFO", "DBSIZE", "TYPE", "TTL", "PTTL", "EXISTS",
    "GET", "MGET", "SET", "SETEX", "PSETEX", "MSET", "SETNX", "APPEND", "STRLEN", "GETRANGE",
    "INCR", "INCRBY", "DECR", "DECRBY",
    "HGET", "HMGET", "HGETALL", "HKEYS", "HVALS", "HLEN", "HEXISTS", "HSET", "HMSET", "HSETNX",
    "HINCRBY", "HDEL", "HSCAN",
    "LRANGE", "LLEN", "LINDEX", "LPUSH", "RPUSH", "LPOP", "RPOP", "LSET", "LTRIM", "LREM",
    "SMEMBERS", "SCARD", "SISMEMBER", "SADD", "SREM", "SPOP", "SSCAN",
    "ZRANGE", "ZREVRANGE", "ZRANGEBYSCORE", "ZSCORE", "ZCARD", "ZRANK", "ZADD", "ZREM", "ZINCRBY", "ZSCAN",
    "XLEN", "XRANGE", "XREVRANGE", "XINFO", "XADD", "XDEL", "XTRIM",
    "SCAN", "KEYS", "EXPIRE", "PEXPIRE", "EXPIREAT", "PERSIST", "RENAME", "RENAMENX", "COPY",
    "DEL", "UNLINK", "FLUSHDB", "FLUSHALL", "SWAPDB", "PUBLISH",
    "CLIENT", "CONFIG", "ACL", "OBJECT", "TIME", "COMMAND", "SHUTDOWN", "SCRIPT", "BGSAVE", "SAVE",
    "MATCH", "COUNT", "WITHSCORES", "LIST", "KILL", "ID", "GET", "SET", "ENCODING",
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
                default: Color32::from_rgb(0x18, 0x1D, 0x1A), // sharpened dark ink
                keyword: Color32::from_rgb(0x1D, 0x4D, 0x7A), // deeper brand blue for sharp contrast
                string: Color32::from_rgb(0xA3, 0x47, 0x05),  // deeper amber string
                number: Color32::from_rgb(0x6D, 0x28, 0xD9),  // deeper violet number
                comment: Color32::from_rgb(0x52, 0x60, 0x57), // higher-contrast muted comment
            }
        }
    }
}

const CYPHER_KEYWORDS: &[&str] = &[
    "MATCH", "OPTIONAL", "WHERE", "RETURN", "WITH", "AS", "AND", "OR", "NOT", "XOR", "IN",
    "IS", "NULL", "TRUE", "FALSE", "ORDER", "BY", "ASC", "DESC", "SKIP", "LIMIT", "DISTINCT",
    "CREATE", "MERGE", "SET", "REMOVE", "DELETE", "DETACH", "UNWIND", "CALL", "YIELD",
    "UNION", "ALL", "CASE", "WHEN", "THEN", "ELSE", "END", "CONTAINS", "STARTS", "WITH",
    "ENDS", "SHOW", "INDEXES", "CONSTRAINTS", "LABELS", "EXISTS", "COUNT", "COLLECT",
    "SUM", "AVG", "MIN", "MAX", "POINT", "DISTANCE", "ELEMENTID", "ID", "LABELS", "TYPE",
    "NODES", "RELATIONSHIPS", "KEYS", "PROPERTIES", "SHORTESTPATH", "FOREACH",
];

pub fn highlight_sql_job(text: &str, font_id: FontId, dark: bool) -> LayoutJob {
    highlight_with_keywords(text, font_id, dark, SQL_KEYWORDS)
}

pub fn highlight_cypher_job(text: &str, font_id: FontId, dark: bool) -> LayoutJob {
    highlight_with_keywords(text, font_id, dark, CYPHER_KEYWORDS)
}

fn highlight_with_keywords(text: &str, font_id: FontId, dark: bool, keywords: &[&str]) -> LayoutJob {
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
            let color = if keywords.contains(&upper.as_str()) {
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

pub fn highlight_redis_job(text: &str, font_id: FontId, dark: bool) -> LayoutJob {
    let pal = Palette::for_theme(dark);
    let mut job = LayoutJob::default();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start {
            let mut ws = i;
            while ws < len && (bytes[ws] == b' ' || bytes[ws] == b'\t' || bytes[ws] == b'\r') {
                ws += 1;
            }
            let is_comment = ws < len
                && (bytes[ws] == b'#'
                    || (ws + 1 < len && bytes[ws] == b'-' && bytes[ws + 1] == b'-')
                    || (ws + 1 < len && bytes[ws] == b'/' && bytes[ws + 1] == b'/'));
            if is_comment {
                let start = i;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                job.append(
                    &text[start..i],
                    0.0,
                    TextFormat {
                        font_id: font_id.clone(),
                        color: pal.comment,
                        italics: true,
                        line_height: Some(20.0),
                        valign: egui::Align::Center,
                        ..Default::default()
                    },
                );
                continue;
            }
        }
        // Single-quoted or double-quoted string literal
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && quote == b'"' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            job.append(
                &text[start..i],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: pal.string,
                    line_height: Some(20.0),
                    valign: egui::Align::Center,
                    ..Default::default()
                },
            );
            continue;
        }
        // Number literal (standalone or prefixed with '-' when not flag)
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            job.append(
                &text[start..i],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: pal.number,
                    line_height: Some(20.0),
                    valign: egui::Align::Center,
                    ..Default::default()
                },
            );
            continue;
        }
        // Command or key token
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b':') {
                i += 1;
            }
            let word = &text[start..i];
            let color = if !word.contains(':') && REDIS_COMMANDS.contains(&word.to_ascii_uppercase().as_str()) {
                pal.keyword
            } else {
                pal.default
            };
            job.append(
                word,
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color,
                    line_height: Some(20.0),
                    valign: egui::Align::Center,
                    ..Default::default()
                },
            );
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        let next = i + ch.len_utf8();
        job.append(
            &text[i..next],
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color: pal.default,
                line_height: Some(20.0),
                valign: egui::Align::Center,
                ..Default::default()
            },
        );
        i = next;
    }
    job
}

/// Applies a selection background color over `byte_range` without altering syntax colors.
pub fn apply_selection_background(
    job: &mut LayoutJob,
    byte_range: std::ops::Range<usize>,
    bg: Color32,
) {
    let text_len = job.text.len();
    let sel_start = byte_range.start.min(text_len);
    let sel_end = byte_range.end.min(text_len);
    if sel_start >= sel_end {
        return;
    }

    let old_sections = std::mem::take(&mut job.sections);
    let mut new_sections = Vec::with_capacity(old_sections.len() + 2);
    for section in old_sections {
        let s = section.byte_range.start;
        let e = section.byte_range.end;
        if e <= sel_start || s >= sel_end {
            new_sections.push(section);
            continue;
        }
        if s < sel_start {
            new_sections.push(egui::text::LayoutSection {
                leading_space: section.leading_space,
                byte_range: s..sel_start,
                format: section.format.clone(),
            });
        }
        let mut mid_fmt = section.format.clone();
        mid_fmt.background = bg;
        new_sections.push(egui::text::LayoutSection {
            leading_space: if s < sel_start { 0.0 } else { section.leading_space },
            byte_range: s.max(sel_start)..e.min(sel_end),
            format: mid_fmt,
        });
        if e > sel_end {
            new_sections.push(egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: sel_end..e,
                format: section.format,
            });
        }
    }
    job.sections = new_sections;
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

    #[test]
    fn highlights_redis_commands_comments_and_quoted_keys() {
        let script = "# Redis inspect\nSELECT 1\nHSCAN \"user:1\" 0 COUNT 50";
        let job = highlight_redis_job(script, FontId::monospace(12.0), true);
        assert_eq!(job.text, script);
        assert!(job.sections.len() >= 6);
    }

    #[test]
    fn applies_selection_background_across_sections() {
        let sql = "SELECT id FROM roads";
        let mut job = highlight_sql_job(sql, FontId::monospace(12.0), false);
        let bg = Color32::from_rgba_unmultiplied(0x16, 0x77, 0xFF, 56);
        apply_selection_background(&mut job, 3..14, bg);
        assert_eq!(job.text, sql);
        let covered: Vec<_> = job
            .sections
            .iter()
            .filter(|s| s.format.background == bg)
            .map(|s| s.byte_range.clone())
            .collect();
        assert!(!covered.is_empty());
        assert_eq!(covered.first().unwrap().start, 3);
        assert_eq!(covered.last().unwrap().end, 14);
    }
}
