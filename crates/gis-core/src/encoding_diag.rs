//! Byte-first encoding detection and three-tier mojibake diagnosis inspired by RecodeX.
//!
//! Core safety principle: strictly distinguish between
//! - `ReversibleCandidate`: strict round-trip inverse encoding path verified
//! - `PartialLoss`: `U+FFFD` / replacement markers present alongside surviving bytes
//! - `Unrecoverable`: zero-residual `U+FFFD` replacement bytes (cannot be recovered losslessly)
//!
//! Never mutates source files and never fabricates text for physically destroyed bytes.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use encoding_rs::{BIG5, EUC_KR, GB18030, GBK, SHIFT_JIS, UTF_8, WINDOWS_1252};
use serde::{Deserialize, Serialize};

/// Common mojibake rendering of UTF-8 `U+FFFD` (`EF BF BD`) when misread as GBK/CP936.
pub const REPLACEMENT_MOJIBAKE_MARKER: &str = "锟斤拷";

/// Three-tier recovery boundary classification (aligned with RecodeX).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryGrade {
    /// Clean text or strict encoding verified; no loss detected.
    Clean,
    /// Strict reversible inverse path found (e.g. UTF-8 bytes misread as GBK/Latin-1).
    ReversibleCandidate,
    /// Replacement markers present alongside surviving non-replacement characters.
    PartialLoss,
    /// Pure/dominant `U+FFFD` (`EF BF BD`) replacement artifacts; lossless recovery impossible.
    Unrecoverable,
}

impl RecoveryGrade {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Clean => "正常",
            Self::ReversibleCandidate => "可逆乱码候选",
            Self::PartialLoss => "部分有损（含残留字节）",
            Self::Unrecoverable => "物理不可恢复（含 U+FFFD 替换符）",
        }
    }
}

/// One strictly decodable encoding hypothesis and its uncalibrated ranking score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncodingCandidate {
    pub encoding: String,
    /// Ranking score in `[0.0, 1.0]` (for ordering, not a calibrated probability).
    pub score: f32,
    pub reasons: Vec<String>,
}

/// Byte-level detection output with ambiguity metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionReport {
    pub candidates: Vec<EncodingCandidate>,
    pub bom: Option<String>,
    pub is_ascii: bool,
    pub ambiguous: bool,
    /// Count of UTF-8 replacement sequence `0xEF 0xBF 0xBD` (`U+FFFD`) in raw bytes.
    pub utf8_fffd_count: usize,
}

impl DetectionReport {
    pub fn best(&self) -> Option<&EncodingCandidate> {
        self.candidates.first()
    }
}

/// Reversible single-step text diagnosis result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextRecoveryDiagnosis {
    pub grade: RecoveryGrade,
    pub suggested_text: Option<String>,
    pub path_note: Option<String>,
    pub warning: Option<String>,
}

/// High-level encoding diagnosis report for a vector file (`.tab`, `.shp`/`.dbf`, `.geojson`, etc.).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorEncodingReport {
    pub format: String,
    pub declared_encoding: Option<String>,
    pub grade: RecoveryGrade,
    pub detection: DetectionReport,
    pub recommendation: String,
    pub warnings: Vec<String>,
}

fn count_utf8_fffd(bytes: &[u8]) -> usize {
    bytes.windows(3).filter(|w| *w == [0xEF, 0xBF, 0xBD]).count()
}

fn detect_bom(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        Some("UTF-8-BOM")
    } else if bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        Some("UTF-32LE")
    } else if bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        Some("UTF-32BE")
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        Some("UTF-16LE")
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        Some("UTF-16BE")
    } else {
        None
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3000..=0x303F | 0xFF00..=0xFFEF
    )
}

fn text_quality_score(text: &str, base: f32) -> (f32, Vec<String>) {
    let total = text.chars().count().max(1) as f32;
    let cjk = text.chars().filter(|&c| is_cjk(c)).count() as f32;
    let ctrl = text
        .chars()
        .filter(|&c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        .count() as f32;
    let fffd = text.chars().filter(|&c| c == '\u{FFFD}').count() as f32;
    let cjk_ratio = cjk / total;
    let mut score = base + (cjk_ratio * 0.42).min(0.42) - (ctrl / total) * 0.5 - (fffd / total) * 0.8;
    let mut reasons = Vec::new();
    if cjk > 0.0 {
        reasons.push(format!("含 {} 个常用中文/全角字符", cjk as usize));
    }
    if fffd > 0.0 {
        reasons.push(format!("含 {} 个 U+FFFD 替换符", fffd as usize));
    }
    if text.contains(REPLACEMENT_MOJIBAKE_MARKER) {
        score -= 0.45;
        reasons.push("含典型有损替换乱码标记「锟斤拷」".into());
    }
    (score.clamp(0.0, 1.0), reasons)
}

fn decode_strict(enc: &'static encoding_rs::Encoding, bytes: &[u8]) -> Option<String> {
    let (cow, _, had_errors) = enc.decode(bytes);
    if had_errors {
        None
    } else {
        Some(cow.into_owned())
    }
}

/// Detect candidate encodings from raw bytes using strict decoding + script heuristics.
pub fn detect_encoding_bytes(bytes: &[u8]) -> DetectionReport {
    let utf8_fffd_count = count_utf8_fffd(bytes);
    if bytes.is_ascii() {
        return DetectionReport {
            candidates: vec![EncodingCandidate {
                encoding: "ASCII".into(),
                score: 1.0,
                reasons: vec!["全部字节位于 7-bit ASCII 范围".into()],
            }],
            bom: None,
            is_ascii: true,
            ambiguous: false,
            utf8_fffd_count: 0,
        };
    }

    if let Some(bom) = detect_bom(bytes) {
        return DetectionReport {
            candidates: vec![EncodingCandidate {
                encoding: bom.into(),
                score: 1.0,
                reasons: vec![format!("识别到起始 BOM：{bom}")],
            }],
            bom: Some(bom.into()),
            is_ascii: false,
            ambiguous: false,
            utf8_fffd_count,
        };
    }

    let mut candidates = Vec::new();
    let mut try_enc = |name: &str, enc: &'static encoding_rs::Encoding, base: f32| {
        if let Some(text) = decode_strict(enc, bytes) {
            let (score, mut reasons) = text_quality_score(&text, base);
            reasons.insert(0, format!("{name} 严格解码通过"));
            candidates.push(EncodingCandidate {
                encoding: name.into(),
                score,
                reasons,
            });
        }
    };

    try_enc("UTF-8", UTF_8, 0.56);
    try_enc("GB18030", GB18030, 0.46);
    try_enc("CP936", GBK, 0.44);
    try_enc("Big5", BIG5, 0.36);
    try_enc("Shift_JIS", SHIFT_JIS, 0.34);
    try_enc("EUC-KR", EUC_KR, 0.33);
    try_enc("Windows-1252", WINDOWS_1252, 0.18);

    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let ambiguous = candidates.len() >= 2 && (candidates[0].score - candidates[1].score).abs() < 0.08;

    DetectionReport {
        candidates,
        bom: None,
        is_ascii: false,
        ambiguous,
        utf8_fffd_count,
    }
}

/// Diagnose a visible text string for reversible mojibake or unrecoverable `U+FFFD` loss.
pub fn diagnose_text_encoding(text: &str) -> TextRecoveryDiagnosis {
    let fffd_count = text.chars().filter(|&c| c == '\u{FFFD}').count();
    let has_marker = text.contains(REPLACEMENT_MOJIBAKE_MARKER);
    if fffd_count > 0 || has_marker {
        let non_loss = text
            .chars()
            .filter(|&c| c != '\u{FFFD}' && !c.is_whitespace())
            .count();
        let grade = if non_loss == 0 {
            RecoveryGrade::Unrecoverable
        } else {
            RecoveryGrade::PartialLoss
        };
        return TextRecoveryDiagnosis {
            grade,
            suggested_text: None,
            path_note: None,
            warning: Some(format!(
                "检测到 {fffd_count} 个 U+FFFD 替换符{}；原字节在替换时已物理丢失，禁止自动盲推覆写。",
                if has_marker { "及「锟斤拷」标记" } else { "" }
            )),
        };
    }

    let (base_score, _) = text_quality_score(text, 0.4);
    let mut best: Option<(f32, String, String)> = None;

    // Try single-step strict inverse paths: misread-encoding -> encode back -> decode as UTF-8.
    for (enc_name, enc) in [("GBK/CP936", GBK), ("GB18030", GB18030), ("Windows-1252", WINDOWS_1252)] {
        let (encoded, _, had_err) = enc.encode(text);
        if had_err {
            continue;
        }
        if let Some(decoded) = decode_strict(UTF_8, &encoded) {
            if decoded != text {
                let (cand_score, _) = text_quality_score(&decoded, 0.52);
                if cand_score > base_score + 0.12 {
                    if best.as_ref().is_none_or(|b| cand_score > b.0) {
                        best = Some((
                            cand_score,
                            decoded,
                            format!("按 {enc_name} 逆向编码回原始字节 → 严格 UTF-8 解码"),
                        ));
                    }
                }
            }
        }
    }

    if let Some((_, suggested, note)) = best {
        TextRecoveryDiagnosis {
            grade: RecoveryGrade::ReversibleCandidate,
            suggested_text: Some(suggested),
            path_note: Some(note),
            warning: None,
        }
    } else {
        TextRecoveryDiagnosis {
            grade: RecoveryGrade::Clean,
            suggested_text: None,
            path_note: None,
            warning: None,
        }
    }
}

fn read_sample(path: &Path, max_bytes: usize) -> Vec<u8> {
    let Ok(mut f) = File::open(path) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    buf
}

/// Produce a RecodeX-style encoding diagnosis report for a vector file on disk.
pub fn diagnose_vector_file_encoding(path: &Path) -> VectorEncodingReport {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let mut declared: Option<String> = None;
    let mut warnings: Vec<String> = Vec::new();

    let scan_target = if ext == "shp" || ext == "dbf" {
        let cpg = path.with_extension("cpg");
        if let Ok(s) = std::fs::read_to_string(&cpg) {
            let t = s.trim();
            if !t.is_empty() {
                declared = Some(t.to_string());
            }
        }
        if ext == "dbf" {
            path.to_path_buf()
        } else {
            path.with_extension("dbf")
        }
    } else if ext == "tab" {
        if let Ok(hdr) = std::fs::read(path) {
            let text = String::from_utf8_lossy(&hdr);
            for line in text.lines() {
                let lower = line.trim().to_ascii_lowercase();
                if lower.starts_with("!charset ") {
                    declared = Some(line.trim()[9..].trim().to_string());
                    break;
                }
            }
            if declared.as_deref().is_some_and(|d| d.eq_ignore_ascii_case("Neutral")) {
                warnings.push("MapInfo TAB 声明为 Neutral（未指定字符集），GDAL 默认不应用 SHAPE_ENCODING。".into());
            }
        }
        path.with_extension("dat")
    } else {
        path.to_path_buf()
    };

    let bytes = read_sample(
        if scan_target.exists() { &scan_target } else { path },
        256 * 1024,
    );
    let detection = detect_encoding_bytes(&bytes);
    let mut grade = RecoveryGrade::Clean;

    if detection.utf8_fffd_count > 0 {
        grade = RecoveryGrade::PartialLoss;
        warnings.push(format!(
            "在原始字节中检测到 {} 处 UTF-8 U+FFFD 替换序列 (0xEF 0xBF 0xBD)；若为上游有损导出所致，则无法无损还原。",
            detection.utf8_fffd_count
        ));
    } else if let Ok(txt) = std::str::from_utf8(&bytes) {
        if txt.contains(REPLACEMENT_MOJIBAKE_MARKER) {
            grade = RecoveryGrade::PartialLoss;
            warnings.push("检测到「锟斤拷」典型有损替换乱码标记，禁止盲目覆盖。".into());
        }
    }

    let recommendation = if grade == RecoveryGrade::PartialLoss || grade == RecoveryGrade::Unrecoverable {
        "文件含物理损坏的替换字节：切勿强行转码覆写；请回到上游数据源重导，或按编码字段/空间连接做字典回填。".into()
    } else if let Some(best) = detection.best() {
        if detection.ambiguous {
            format!("存在多个候选编码（首选 {}，分值 {:.2}），建议人工抽样复核。", best.encoding, best.score)
        } else {
            format!("建议使用编码：{}（排序分值 {:.2}）", best.encoding, best.score)
        }
    } else {
        "未能通过严格编解码器识别，建议手动指定 GB18030 / CP936 / UTF-8 测试。".into()
    };

    VectorEncodingReport {
        format: ext.to_ascii_uppercase(),
        declared_encoding: declared,
        grade,
        detection,
        recommendation,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_utf8_and_gbk_chinese_bytes() {
        let utf8_bytes = "甘孜藏族自治州318国道".as_bytes();
        let rep = detect_encoding_bytes(utf8_bytes);
        assert_eq!(rep.best().map(|c| c.encoding.as_str()), Some("UTF-8"));
        assert_eq!(rep.utf8_fffd_count, 0);

        let (gbk_bytes, _, err) = GBK.encode("甘孜藏族自治州318国道");
        assert!(!err);
        let rep_gbk = detect_encoding_bytes(&gbk_bytes);
        let top = rep_gbk.best().expect("gbk candidate").encoding.as_str();
        assert!(top == "GB18030" || top == "CP936", "unexpected top={top}");
    }

    #[test]
    fn diagnoses_reversible_mojibake_and_blocks_fffd() {
        // UTF-8 bytes for "中文地名" misread as GBK -> "涓枃鍦板悕"
        let diag = diagnose_text_encoding("涓枃鍦板悕");
        assert_eq!(diag.grade, RecoveryGrade::ReversibleCandidate);
        assert_eq!(diag.suggested_text.as_deref(), Some("中文地名"));

        // Lossy replacement character U+FFFD must never be fabricated over.
        let lossy = diagnose_text_encoding("甘孜\u{FFFD}\u{FFFD}β\u{FFFD}");
        assert_eq!(lossy.grade, RecoveryGrade::PartialLoss);
        assert!(lossy.suggested_text.is_none());
        assert!(lossy.warning.is_some());

        let pure_lossy = diagnose_text_encoding("\u{FFFD}\u{FFFD}\u{FFFD}");
        assert_eq!(pure_lossy.grade, RecoveryGrade::Unrecoverable);
        assert!(pure_lossy.suggested_text.is_none());
    }
}
