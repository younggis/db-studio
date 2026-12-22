//! High-performance DBF & text encoding inspection helpers.
//!
//! Accelerates the two heaviest I/O + byte-scanning paths in `packages/gis/src/encoding.ts`:
//! 1. `find_invalid_dbf_utf8_field`: scans DBF character fields across arbitrarily large
//!    Shapefile `.dbf` files in native Rust without allocating per-record JS Buffers.
//! 2. `validate_text_file_encoding`: streams a text/GeoJSON/CSV file through `encoding_rs`
//!    or SIMD UTF-8 validation to verify whether the entire file is valid in a candidate encoding.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::OnceLock;

use encoding_rs::{
    Encoding, BIG5, EUC_KR, GB18030, GBK, SHIFT_JIS, UTF_8, WINDOWS_1252,
};
use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvalidDbfUtf8Field {
    pub record_number: u32,
    pub field_name: String,
    pub field_length: usize,
    pub non_ascii_bytes: usize,
    pub incomplete_tail_only: bool,
}

#[derive(Debug, Clone)]
struct DbfCharField {
    name: String,
    offset: usize,
    length: usize,
}

fn is_incomplete_utf8_tail_only(bytes: &[u8]) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(_) => false,
        Err(err) => {
            if err.error_len().is_some() {
                // Hard invalid sequence in the middle, not just a truncated tail.
                return false;
            }
            // Truncated valid UTF-8 multi-byte sequence at the end of the fixed-width DBF field.
            err.valid_up_to() < bytes.len()
        }
    }
}

/// Scans a `.dbf` file's character (`C`) fields for invalid UTF-8 byte sequences,
/// matching `findInvalidDbfUtf8Field` in `packages/gis/src/encoding.ts`.
pub fn find_invalid_dbf_utf8_field(dbf_path: &Path) -> Result<Option<InvalidDbfUtf8Field>> {
    let file = File::open(dbf_path)?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);

    let mut header = [0u8; 32];
    if reader.read_exact(&mut header).is_err() {
        return Ok(None);
    }
    let record_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let header_length = u16::from_le_bytes([header[8], header[9]]) as usize;
    let record_length = u16::from_le_bytes([header[10], header[11]]) as usize;

    if header_length < 33 || record_length < 2 || record_count == 0 {
        return Ok(None);
    }

    let desc_bytes_len = header_length - 32;
    let mut desc_buf = vec![0u8; desc_bytes_len];
    if reader.read_exact(&mut desc_buf).is_err() {
        return Ok(None);
    }

    let mut fields: Vec<DbfCharField> = Vec::new();
    let mut field_offset: usize = 1; // byte 0 of each record is the deletion flag
    let mut pos = 0;
    while pos + 32 <= desc_buf.len() {
        if desc_buf[pos] == 0x0d {
            break;
        }
        let field_type = desc_buf[pos + 11];
        let field_len = desc_buf[pos + 16] as usize;
        let raw_name = &desc_buf[pos..pos + 11];
        let name_end = memchr::memchr(0, raw_name).unwrap_or(raw_name.len());
        let name = String::from_utf8_lossy(&raw_name[..name_end])
            .trim()
            .to_string();
        if field_type == b'C' && field_len > 0 && field_offset + field_len <= record_length {
            fields.push(DbfCharField {
                name,
                offset: field_offset,
                length: field_len,
            });
        }
        field_offset += field_len;
        pos += 32;
    }

    if fields.is_empty() {
        return Ok(None);
    }

    let mut record_buf = vec![0u8; record_length];
    for idx in 0..record_count {
        if reader.read_exact(&mut record_buf).is_err() {
            break;
        }
        if record_buf[0] == 0x1a {
            break;
        }
        if record_buf[0] == b'*' {
            continue; // deleted record
        }
        for field in &fields {
            let slice = &record_buf[field.offset..field.offset + field.length];
            // Trim trailing spaces and NUL bytes (standard DBF right-padding)
            let mut end = slice.len();
            while end > 0 && (slice[end - 1] == b' ' || slice[end - 1] == 0) {
                end -= 1;
            }
            let trimmed = &slice[..end];
            if trimmed.is_ascii() {
                continue;
            }
            if std::str::from_utf8(trimmed).is_err() {
                let non_ascii_bytes = trimmed.iter().filter(|&&b| b >= 0x80).count();
                let incomplete_tail_only = is_incomplete_utf8_tail_only(trimmed);
                return Ok(Some(InvalidDbfUtf8Field {
                    record_number: idx + 1,
                    field_name: field.name.clone(),
                    field_length: field.length,
                    non_ascii_bytes,
                    incomplete_tail_only,
                }));
            }
        }
    }

    Ok(None)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEncodingScanResult {
    pub is_valid_utf8: bool,
    pub is_ascii: bool,
    pub has_utf8_bom: bool,
    pub total_bytes: u64,
}

/// Streams a text file in 256 KiB chunks to verify full-file UTF-8 / ASCII validity
/// in native speed without loading the whole file into JS memory.
pub fn scan_text_file_utf8(file_path: &Path) -> Result<TextEncodingScanResult> {
    let mut reader = BufReader::with_capacity(256 * 1024, File::open(file_path)?);
    let mut buf = vec![0u8; 256 * 1024];
    let mut carry: [u8; 4] = [0; 4];
    let mut carry_len: usize = 0;
    let mut total_bytes: u64 = 0;
    let mut is_ascii = true;
    let mut is_valid_utf8 = true;
    let mut has_utf8_bom = false;
    let mut first_chunk = true;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            if carry_len > 0 {
                is_valid_utf8 = false;
            }
            break;
        }
        if first_chunk {
            first_chunk = false;
            if n >= 3 && buf[0] == 0xef && buf[1] == 0xbb && buf[2] == 0xbf {
                has_utf8_bom = true;
            }
        }
        total_bytes += n as u64;
        let chunk = &buf[..n];
        if is_ascii && !chunk.is_ascii() {
            is_ascii = false;
        }
        if !is_valid_utf8 {
            continue;
        }

        let mut combined_storage;
        let slice: &[u8] = if carry_len > 0 {
            combined_storage = Vec::with_capacity(carry_len + n);
            combined_storage.extend_from_slice(&carry[..carry_len]);
            combined_storage.extend_from_slice(chunk);
            carry_len = 0;
            &combined_storage
        } else {
            chunk
        };

        match std::str::from_utf8(slice) {
            Ok(_) => {}
            Err(err) => {
                if err.error_len().is_none() {
                    let rem = &slice[err.valid_up_to()..];
                    if rem.len() <= 4 {
                        carry[..rem.len()].copy_from_slice(rem);
                        carry_len = rem.len();
                    } else {
                        is_valid_utf8 = false;
                    }
                } else {
                    is_valid_utf8 = false;
                }
            }
        }
    }

    Ok(TextEncodingScanResult {
        is_valid_utf8,
        is_ascii,
        has_utf8_bom,
        total_bytes,
    })
}

const MIN_SCORE_GAIN: f64 = 3.0;
const MIN_CANDIDATE_MARGIN: f64 = 1.5;
const UTF8_DECODE_BONUS: f64 = 8.0;
const GARBLED_TEXT_ISSUE_THRESHOLD: usize = 0;
const MAX_REPAIR_SAMPLES: usize = 8;
const MAX_ISSUE_SAMPLES: usize = 8;

const CORE_CJK_CHARS: &str = "的一是在不了有和人这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能下过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实加量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处队南给色光门即保治北造百规热领七海口东导器压志世金增争济阶油思术极交受联什认六共权收证改清己美再采转更单风切打白教速花带安场身车例真务具万每目至达走积示议声报斗完类八离华名确才科张信马节话米整空元况今集温传土许步群广石记需段研界拉林律叫且究观越织装影算低持音众书布复容儿须际商非验连断深难近矿千周委素技备半办青省列习响约支般史感劳便团往酸历市克何除消构府称太准精值号率族维划选标写存候毛亲快效斯院查江型眼王按格养易置派层片始却专状育厂京识适属圆包火住调满县局照参红细引听该铁价严龙飞川村镇乡街桥湖公园风景名胜坝州藏羌彝臺臺灣縣區鎮鄉號國東門長開關萬廣華龍飛車馬風雲電點線圖體學機發經實無義動點產種進著過這為時來們與關條結問建軍變總級統處給導壓濟術聯權證單場車務萬達積議聲報類離確張節話傳許廣記研織裝眾書復須際驗斷礦備辦響歷構稱準維劃標寫親院查養置層專廠識適圓調滿縣照參紅細聽鐵價嚴橋園景勝";

const CODECS: [CodecKind; 8] = [
    CodecKind::Utf8,
    CodecKind::Gbk,
    CodecKind::Gb18030,
    CodecKind::Big5,
    CodecKind::Sjis,
    CodecKind::EucKr,
    CodecKind::Latin1,
    CodecKind::Cp1252,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MojibakeStatus {
    Clean,
    Repaired,
    Uncertain,
    Irrecoverable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MojibakeFinding {
    pub status: MojibakeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repaired_text: Option<String>,
    pub confidence: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MojibakeRepairSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MojibakeIssueSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub before: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EncodingRepairSummary {
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<String>>,
    pub fields: Vec<String>,
    pub count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    pub samples: Vec<MojibakeRepairSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EncodingIssue {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    pub status: String,
    pub fields: Vec<String>,
    pub samples: Vec<MojibakeIssueSample>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodecKind {
    Utf8,
    Gbk,
    Gb18030,
    Big5,
    Sjis,
    EucKr,
    Latin1,
    Cp1252,
}

impl CodecKind {
    fn name(self) -> &'static str {
        match self {
            CodecKind::Utf8 => "utf8",
            CodecKind::Gbk => "gbk",
            CodecKind::Gb18030 => "gb18030",
            CodecKind::Big5 => "big5",
            CodecKind::Sjis => "sjis",
            CodecKind::EucKr => "euckr",
            CodecKind::Latin1 => "latin1",
            CodecKind::Cp1252 => "cp1252",
        }
    }

    fn encode_strict(self, text: &str) -> Option<Vec<u8>> {
        match self {
            CodecKind::Utf8 => Some(text.as_bytes().to_vec()),
            CodecKind::Gbk | CodecKind::Gb18030 => {
                encode_from_reverse_map(text, dbcs_map(CodecKind::Gbk))
            }
            CodecKind::Big5 => encode_from_reverse_map(text, dbcs_map(CodecKind::Big5)),
            CodecKind::Sjis => encode_from_reverse_map(text, dbcs_map(CodecKind::Sjis)),
            CodecKind::EucKr => encode_from_reverse_map(text, dbcs_map(CodecKind::EucKr)),
            CodecKind::Latin1 => {
                let mut bytes = Vec::with_capacity(text.len());
                for character in text.chars() {
                    let code = character as u32;
                    if code > 0xff {
                        return None;
                    }
                    bytes.push(code as u8);
                }
                Some(bytes)
            }
            CodecKind::Cp1252 => encode_from_reverse_map(text, cp1252_encoding()),
        }
    }

    fn decode_strict(self, bytes: &[u8]) -> Option<String> {
        match self {
            CodecKind::Utf8 => decode_strict_with(UTF_8, bytes)
                // WHATWG TextDecoder strips a leading UTF-8 BOM when `ignoreBOM` is false.
                .map(|decoded| decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded).to_owned()),
            CodecKind::Gbk => decode_strict_with(GBK, bytes),
            CodecKind::Gb18030 => decode_strict_with(GB18030, bytes),
            CodecKind::Big5 => decode_strict_with(BIG5, bytes),
            CodecKind::Sjis => decode_strict_with(SHIFT_JIS, bytes),
            CodecKind::EucKr => decode_strict_with(EUC_KR, bytes),
            CodecKind::Latin1 => Some(bytes.iter().map(|&byte| byte as char).collect()),
            CodecKind::Cp1252 => decode_strict_with(WINDOWS_1252, bytes),
        }
    }
}

fn decode_strict_with(encoding: &'static Encoding, bytes: &[u8]) -> Option<String> {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|decoded| decoded.into_owned())
}

fn dbcs_map(kind: CodecKind) -> &'static HashMap<char, u32> {
    static GBK_MAP: OnceLock<HashMap<char, u32>> = OnceLock::new();
    static BIG5_MAP: OnceLock<HashMap<char, u32>> = OnceLock::new();
    static SJIS_MAP: OnceLock<HashMap<char, u32>> = OnceLock::new();
    static EUCKR_MAP: OnceLock<HashMap<char, u32>> = OnceLock::new();

    match kind {
        CodecKind::Gbk => GBK_MAP.get_or_init(|| {
            let leads: Vec<u8> = (0x81..=0xfe).collect();
            let trails: Vec<u8> = (0x40..=0x7e).chain(0x80..=0xfe).collect();
            build_dbcs_reverse_map(GBK, &leads, &trails)
        }),
        CodecKind::Big5 => BIG5_MAP.get_or_init(|| {
            let leads: Vec<u8> = (0x81..=0xfe).collect();
            let trails: Vec<u8> = (0x40..=0x7e).chain(0xa1..=0xfe).collect();
            build_dbcs_reverse_map(BIG5, &leads, &trails)
        }),
        CodecKind::Sjis => SJIS_MAP.get_or_init(|| {
            let leads: Vec<u8> = (0x81..=0x9f).chain(0xe0..=0xfc).collect();
            let trails: Vec<u8> = (0x40..=0x7e).chain(0x80..=0xfc).collect();
            build_dbcs_reverse_map(SHIFT_JIS, &leads, &trails)
        }),
        CodecKind::EucKr => EUCKR_MAP.get_or_init(|| {
            let leads: Vec<u8> = (0x81..=0xfe).collect();
            let trails: Vec<u8> = (0x41..=0x5a)
                .chain(0x61..=0x7a)
                .chain(0x81..=0xfe)
                .collect();
            build_dbcs_reverse_map(EUC_KR, &leads, &trails)
        }),
        _ => unreachable!("dbcs_map called with non-DBCS codec"),
    }
}

fn build_dbcs_reverse_map(
    encoding: &'static Encoding,
    leads: &[u8],
    trails: &[u8],
) -> HashMap<char, u32> {
    let mut map = HashMap::new();
    for byte in 0u8..=0x7f {
        map.insert(byte as char, byte as u32);
    }
    for byte in 0x80u8..=0xff {
        if let Some(decoded) = decode_strict_with(encoding, &[byte]) {
            let mut chars = decoded.chars();
            if let (Some(character), None) = (chars.next(), chars.next()) {
                map.entry(character).or_insert(byte as u32);
            }
        }
    }
    for &lead in leads {
        for &trail in trails {
            if let Some(decoded) = decode_strict_with(encoding, &[lead, trail]) {
                let mut chars = decoded.chars();
                if let (Some(character), None) = (chars.next(), chars.next()) {
                    map.entry(character)
                        .or_insert(((lead as u32) << 8) | trail as u32);
                }
            }
        }
    }
    map
}

fn cp1252_encoding() -> &'static HashMap<char, u32> {
    static CP1252_MAP: OnceLock<HashMap<char, u32>> = OnceLock::new();
    CP1252_MAP.get_or_init(|| {
        let mut map = HashMap::new();
        for byte in 0u8..=0xff {
            let bytes = [byte];
            let (decoded, _) = WINDOWS_1252.decode_without_bom_handling(&bytes);
            let mut chars = decoded.chars();
            if let (Some(character), None) = (chars.next(), chars.next()) {
                map.entry(character).or_insert(byte as u32);
            }
        }
        map
    })
}

fn encode_from_reverse_map(text: &str, map: &HashMap<char, u32>) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() + 4);
    for character in text.chars() {
        let value = *map.get(&character)?;
        if value <= 0xff {
            bytes.push(value as u8);
        } else {
            bytes.push(((value >> 8) & 0xff) as u8);
            bytes.push((value & 0xff) as u8);
        }
    }
    Some(bytes)
}

fn core_cjk_set() -> &'static HashSet<char> {
    static CORE: OnceLock<HashSet<char>> = OnceLock::new();
    CORE.get_or_init(|| CORE_CJK_CHARS.chars().collect())
}

fn gb2312_level1_set() -> &'static HashSet<char> {
    static LEVEL1: OnceLock<HashSet<char>> = OnceLock::new();
    LEVEL1.get_or_init(|| {
        let mut chars = HashSet::new();
        for high in 0xb0u8..=0xd7 {
            for low in 0xa1u8..=0xfe {
                if high == 0xd7 && low > 0xf9 {
                    break;
                }
                if let Some(decoded) = decode_strict_with(GBK, &[high, low]) {
                    let mut iter = decoded.chars();
                    if let (Some(character), None) = (iter.next(), iter.next()) {
                        chars.insert(character);
                    }
                }
            }
        }
        chars
    })
}

fn is_cp1252_special(code: u32) -> bool {
    matches!(
        code,
        0x20ac
            | 0x201a
            | 0x0192
            | 0x201e
            | 0x2026
            | 0x2020
            | 0x2021
            | 0x02c6
            | 0x2030
            | 0x0160
            | 0x2039
            | 0x0152
            | 0x017d
            | 0x2018
            | 0x2019
            | 0x201c
            | 0x201d
            | 0x2022
            | 0x2013
            | 0x2014
            | 0x02dc
            | 0x2122
            | 0x0161
            | 0x203a
            | 0x0153
            | 0x017e
            | 0x0178
    )
}

fn code_point_length(text: &str) -> usize {
    text.chars().count()
}

fn has_non_ascii(text: &str) -> bool {
    text.chars().any(|character| character as u32 >= 0x80)
}

fn score_text(text: &str) -> f64 {
    let mut total = 0.0f64;
    let mut count = 0usize;
    let mut consecutive_accented = 0i32;
    let core = core_cjk_set();
    let level1 = gb2312_level1_set();
    for character in text.chars() {
        count += 1;
        let code = character as u32;
        if code == 0xfffd {
            total -= 8.0;
            consecutive_accented = 0;
            continue;
        }
        let is_latin_extended = (0x00c0..=0x024f).contains(&code);
        let is_other_script = (0x0370..=0x04ff).contains(&code);
        if (0x3040..=0x30ff).contains(&code) {
            total += 4.0;
            consecutive_accented = 0;
        } else if (0xff61..=0xff9f).contains(&code) {
            total += 2.0;
            consecutive_accented = 0;
        } else if (0xac00..=0xd7a3).contains(&code) {
            total += 4.0;
            consecutive_accented = 0;
        } else if (0x4e00..=0x9fff).contains(&code) || (0x3400..=0x4dbf).contains(&code) {
            total += if core.contains(&character) {
                9.0
            } else if level1.contains(&character) {
                5.0
            } else {
                0.0
            };
            consecutive_accented = 0;
        } else if (0x3000..=0x303f).contains(&code) || (0xff00..=0xff60).contains(&code) {
            total += 2.0;
            consecutive_accented = 0;
        } else if is_latin_extended {
            consecutive_accented += 1;
            total += if consecutive_accented >= 2 { -2.0 } else { 1.0 };
        } else if is_other_script {
            total += 2.0;
            consecutive_accented = 0;
        } else if matches!(
            character,
            'A'..='Z'
                | 'a'..='z'
                | '0'..='9'
                | ' '
                | '.'
                | ','
                | ':'
                | ';'
                | '_'
                | '\\'
                | '/'
                | '('
                | ')'
                | '-'
        ) {
            total += 1.0;
            consecutive_accented = 0;
        } else if (0x0080..=0x009f).contains(&code) {
            total -= 4.0;
            consecutive_accented = 0;
        } else if (0x00a0..=0x00bf).contains(&code) {
            total -= 2.0;
            consecutive_accented = 0;
        } else {
            consecutive_accented = 0;
        }
    }
    if count == 0 {
        0.0
    } else {
        total / count as f64
    }
}

fn has_mojibake_signal(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    if characters
        .iter()
        .any(|&character| (0x80..=0x9f).contains(&(character as u32)))
    {
        return true;
    }
    let mut extended = 0usize;
    let mut symbol = 0usize;
    for &character in &characters {
        let code = character as u32;
        if (0x00c0..=0x024f).contains(&code) {
            extended += 1;
        }
        if (0x00a1..=0x00bf).contains(&code) || is_cp1252_special(code) {
            symbol += 1;
        }
    }
    if (extended >= 1 && symbol >= 1) || symbol >= 2 || extended >= 2 {
        return true;
    }
    let cjk: Vec<char> = characters
        .iter()
        .copied()
        .filter(|&character| is_cjk(character as u32))
        .collect();
    if cjk.len() >= 2 {
        let core = core_cjk_set();
        let level1 = gb2312_level1_set();
        let uncommon = cjk
            .iter()
            .filter(|character| !core.contains(character) && !level1.contains(character))
            .count();
        if uncommon >= 2 && (uncommon as f64 / cjk.len() as f64) >= 0.5 {
            return true;
        }
    }
    false
}

fn is_cjk(code: u32) -> bool {
    (0x4e00..=0x9fff).contains(&code) || (0x3400..=0x4dbf).contains(&code)
}

fn mixes_incompatible_scripts(text: &str) -> bool {
    let mut has_cjk = false;
    let mut has_kana = false;
    let mut has_hangul = false;
    let mut has_other = false;
    for character in text.chars() {
        let code = character as u32;
        if (0xac00..=0xd7a3).contains(&code) {
            has_hangul = true;
        } else if (0x3040..=0x30ff).contains(&code) || (0xff61..=0xff9f).contains(&code) {
            has_kana = true;
        } else if is_cjk(code) {
            has_cjk = true;
        } else if (0x0370..=0x04ff).contains(&code) {
            has_other = true;
        }
    }
    if has_hangul && (has_cjk || has_kana || has_other) {
        return true;
    }
    if has_other && (has_cjk || has_kana) {
        return true;
    }
    false
}

struct RepairCandidate {
    text: String,
    score: f64,
    path: Vec<String>,
}

struct FrontierState {
    text: String,
    path: Vec<String>,
}

fn find_repair_candidates(text: &str) -> Vec<RepairCandidate> {
    let original_length = code_point_length(text);
    let mut frontier: Vec<FrontierState> = vec![FrontierState {
        text: text.to_string(),
        path: Vec::new(),
    }];
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(text.to_string());
    let mut best_by_text: HashMap<String, usize> = HashMap::new();
    let mut best: Vec<RepairCandidate> = Vec::new();

    for depth in 0..2 {
        let mut next: Vec<FrontierState> = Vec::new();
        for state in &frontier {
            let state_length = code_point_length(&state.text);
            for encoder in CODECS {
                if encoder == CodecKind::Utf8 {
                    continue;
                }
                let Some(bytes) = encoder.encode_strict(&state.text) else {
                    continue;
                };
                if !bytes.iter().any(|&byte| byte >= 0x80) {
                    continue;
                }
                for decoder in CODECS {
                    if decoder == encoder {
                        continue;
                    }
                    let Some(decoded) = decoder.decode_strict(&bytes) else {
                        continue;
                    };
                    if decoded == state.text || decoded == text {
                        continue;
                    }
                    if !has_non_ascii(&decoded) || decoded.contains('\u{FFFD}') {
                        continue;
                    }
                    let decoded_length = code_point_length(&decoded);
                    if decoded_length > state_length || decoded_length > original_length {
                        continue;
                    }
                    if mixes_incompatible_scripts(&decoded) {
                        continue;
                    }
                    let mut path = state.path.clone();
                    path.push(format!("{}->{}", encoder.name(), decoder.name()));
                    let score = score_text(&decoded)
                        + if decoder == CodecKind::Utf8 {
                            UTF8_DECODE_BONUS
                        } else {
                            0.0
                        };
                    if let Some(&index) = best_by_text.get(&decoded) {
                        if path.len() < best[index].path.len() {
                            best[index].path = path.clone();
                        }
                    } else {
                        let index = best.len();
                        best_by_text.insert(decoded.clone(), index);
                        best.push(RepairCandidate {
                            text: decoded.clone(),
                            score,
                            path: path.clone(),
                        });
                    }
                    if depth == 0 && !seen.contains(&decoded) && has_mojibake_signal(&decoded) {
                        seen.insert(decoded.clone());
                        next.push(FrontierState { text: decoded, path });
                    }
                }
            }
        }
        frontier = next;
    }

    best.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.path.len().cmp(&right.path.len()))
    });
    best
}

/// Analyzes a single text value for mojibake and returns a repair decision.
///
/// Mirrors `analyzeTextMojibake` in `packages/gis/src/mojibake.ts`.
pub fn analyze_text_mojibake(text: &str) -> MojibakeFinding {
    if text.is_empty() {
        return MojibakeFinding {
            status: MojibakeStatus::Clean,
            kind: None,
            repaired_text: None,
            confidence: 1.0,
            reason: Some("Empty text.".to_string()),
        };
    }
    if !has_non_ascii(text) {
        return MojibakeFinding {
            status: MojibakeStatus::Clean,
            kind: None,
            repaired_text: None,
            confidence: 1.0,
            reason: Some("ASCII-only text.".to_string()),
        };
    }
    if text.contains("\u{FFFD}\u{FFFD}") {
        return MojibakeFinding {
            status: MojibakeStatus::Irrecoverable,
            kind: Some("replacement-character-run".to_string()),
            repaired_text: None,
            confidence: 1.0,
            reason: Some(
                "Consecutive U+FFFD replacement characters cannot be repaired.".to_string(),
            ),
        };
    }
    if text.contains("锟斤拷") {
        return MojibakeFinding {
            status: MojibakeStatus::Irrecoverable,
            kind: Some("gbk-replacement-artifact".to_string()),
            repaired_text: None,
            confidence: 1.0,
            reason: Some(
                "The text contains the GBK replacement artifact 锟斤拷, which cannot be repaired."
                    .to_string(),
            ),
        };
    }
    if text.contains("ï¿½") {
        return MojibakeFinding {
            status: MojibakeStatus::Irrecoverable,
            kind: Some("latin1-replacement-artifact".to_string()),
            repaired_text: None,
            confidence: 1.0,
            reason: Some(
                "The text contains the Latin-1 replacement artifact ï¿½, which cannot be repaired."
                    .to_string(),
            ),
        };
    }
    if text.contains('\u{FFFD}') {
        return MojibakeFinding {
            status: MojibakeStatus::Irrecoverable,
            kind: Some("replacement-character".to_string()),
            repaired_text: None,
            confidence: 1.0,
            reason: Some(
                "The text contains a U+FFFD replacement character, which cannot be repaired."
                    .to_string(),
            ),
        };
    }
    if !has_mojibake_signal(text) {
        return MojibakeFinding {
            status: MojibakeStatus::Clean,
            kind: None,
            repaired_text: None,
            confidence: 0.9,
            reason: Some("No mojibake signal detected.".to_string()),
        };
    }

    let current_score = score_text(text);
    let candidates = find_repair_candidates(text);
    if candidates.is_empty() {
        return MojibakeFinding {
            status: MojibakeStatus::Clean,
            kind: None,
            repaired_text: None,
            confidence: 0.8,
            reason: Some("No valid encoding repair candidate.".to_string()),
        };
    }
    let best = &candidates[0];
    let second = candidates.get(1);
    let gain = best.score - current_score;
    let margin = best.score - second.map(|candidate| candidate.score).unwrap_or(current_score);
    if gain < MIN_SCORE_GAIN {
        return MojibakeFinding {
            status: MojibakeStatus::Clean,
            kind: None,
            repaired_text: None,
            confidence: 0.8,
            reason: Some("Encoding repair score gain is too small.".to_string()),
        };
    }
    if margin < MIN_CANDIDATE_MARGIN {
        return MojibakeFinding {
            status: MojibakeStatus::Uncertain,
            kind: None,
            repaired_text: None,
            confidence: 0.5,
            reason: Some("Ambiguous encoding repair candidates; refusing to guess.".to_string()),
        };
    }
    let confidence =
        (((0.6 + gain / 20.0 + margin / 10.0) * 100.0).round() / 100.0).clamp(0.0, 0.99);
    let kind = best.path.join("+");
    MojibakeFinding {
        status: MojibakeStatus::Repaired,
        kind: Some(kind.clone()),
        repaired_text: Some(best.text.clone()),
        confidence,
        reason: Some(format!("Re-encoded mojibake repaired via {kind}.")),
    }
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|existing| existing == value) {
        values.push(value.to_string());
    }
}

/// Plans text repairs and blocking issues for field samples `(field, value)`.
///
/// Mirrors `planEncodingRepair` in `packages/gis/src/mojibake.ts`.
pub fn plan_encoding_repair(
    samples: &[(String, String)],
    layer: Option<&str>,
) -> (Option<EncodingRepairSummary>, Option<EncodingIssue>) {
    let mut repair_fields: Vec<String> = Vec::new();
    let mut repair_kinds: Vec<String> = Vec::new();
    let mut repair_samples: Vec<MojibakeRepairSample> = Vec::new();
    let mut repair_confidences: Vec<f64> = Vec::new();
    let mut repair_count = 0usize;

    let mut issue_fields: Vec<String> = Vec::new();
    let mut issue_samples: Vec<MojibakeIssueSample> = Vec::new();
    let mut issue_count = 0usize;
    let mut has_irrecoverable = false;

    for (field, value) in samples {
        let finding = analyze_text_mojibake(value);
        let has_field = !field.is_empty();
        if finding.status == MojibakeStatus::Repaired {
            if let Some(repaired_text) = &finding.repaired_text {
                repair_count += 1;
                if has_field {
                    push_unique(&mut repair_fields, field);
                }
                if let Some(kind) = finding.kind.as_deref().filter(|kind| !kind.is_empty()) {
                    push_unique(&mut repair_kinds, kind);
                }
                repair_confidences.push(finding.confidence);
                if repair_samples.len() < MAX_REPAIR_SAMPLES {
                    repair_samples.push(MojibakeRepairSample {
                        field: if has_field { Some(field.clone()) } else { None },
                        before: value.clone(),
                        after: repaired_text.clone(),
                    });
                }
            }
        } else if finding.status == MojibakeStatus::Uncertain
            || finding.status == MojibakeStatus::Irrecoverable
        {
            issue_count += 1;
            if has_field {
                push_unique(&mut issue_fields, field);
            }
            if finding.status == MojibakeStatus::Irrecoverable {
                has_irrecoverable = true;
            }
            if issue_samples.len() < MAX_ISSUE_SAMPLES {
                issue_samples.push(MojibakeIssueSample {
                    field: if has_field { Some(field.clone()) } else { None },
                    before: value.clone(),
                });
            }
        }
    }

    let trimmed_layer = layer.filter(|value| !value.is_empty());
    let repair = if repair_count > 0 {
        let kind = if repair_kinds.len() == 1 {
            Some(repair_kinds[0].clone())
        } else {
            None
        };
        let average_confidence =
            repair_confidences.iter().sum::<f64>() / repair_confidences.len() as f64;
        let confidence = (average_confidence * 100.0).round() / 100.0;
        Some(EncodingRepairSummary {
            applied: true,
            kind,
            layers: trimmed_layer.map(|layer| vec![layer.to_string()]),
            fields: repair_fields,
            count: repair_count,
            confidence: Some(confidence),
            samples: repair_samples,
        })
    } else {
        None
    };

    let issue = if issue_count > GARBLED_TEXT_ISSUE_THRESHOLD {
        let status = if has_irrecoverable {
            "irrecoverable"
        } else {
            "uncertain"
        };
        let message = if has_irrecoverable {
            format!(
                "Detected {issue_count} garbled text sample(s) containing irreversible replacement artifacts. Provide a clean source file or explicitly confirm continuing."
            )
        } else {
            format!(
                "Detected {issue_count} garbled text sample(s) with ambiguous repairs. Verify the source encoding or explicitly confirm continuing."
            )
        };
        Some(EncodingIssue {
            code: "garbled-text-blocked".to_string(),
            layer: trimmed_layer.map(|layer| layer.to_string()),
            status: status.to_string(),
            fields: issue_fields,
            samples: issue_samples,
            message,
        })
    } else {
        None
    };

    (repair, issue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn detects_truncated_utf8_tail_in_dbf() {
        let dir = std::env::temp_dir().join("gis-core-dbf-test");
        std::fs::create_dir_all(&dir).unwrap();
        let dbf = dir.join("trunc.dbf");
        let mut f = File::create(&dbf).unwrap();

        // 32-byte header: 1 record, header_len = 65 (32 + 32 + 1), record_len = 6 (1 + 5)
        let mut header = [0u8; 32];
        header[0] = 0x03;
        header[4..8].copy_from_slice(&1u32.to_le_bytes());
        header[8..10].copy_from_slice(&65u16.to_le_bytes());
        header[10..12].copy_from_slice(&6u16.to_le_bytes());
        f.write_all(&header).unwrap();

        // 32-byte field descriptor: NAME, type 'C', len 5
        let mut desc = [0u8; 32];
        desc[0..4].copy_from_slice(b"NAME");
        desc[11] = b'C';
        desc[16] = 5;
        f.write_all(&desc).unwrap();
        f.write_all(&[0x0d]).unwrap();

        // Record: ' ' + "中" (3 bytes E4 B8 AD) + truncated first 2 bytes of "国" (E5 9B)
        f.write_all(&[b' ', 0xe4, 0xb8, 0xad, 0xe5, 0x9b]).unwrap();
        f.write_all(&[0x1a]).unwrap();
        drop(f);

        let found = find_invalid_dbf_utf8_field(&dbf).unwrap().unwrap();
        assert_eq!(found.record_number, 1);
        assert_eq!(found.field_name, "NAME");
        assert!(found.incomplete_tail_only);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Deserialize)]
    struct MojibakeFixture {
        cases: Vec<MojibakeFixtureCase>,
    }

    #[derive(Deserialize)]
    struct MojibakeFixtureCase {
        name: Option<String>,
        input: String,
        status: MojibakeStatus,
        expected: Option<String>,
        kind: Option<String>,
    }

    fn load_mojibake_fixture() -> MojibakeFixture {
        serde_json::from_str(include_str!("../../../tests/fixtures/encoding/mojibake-cases.json"))
            .expect("shared mojibake fixture parses")
    }

    #[test]
    fn matches_shared_mojibake_fixture_cases() {
        let fixture = load_mojibake_fixture();
        assert!(!fixture.cases.is_empty());
        for case in &fixture.cases {
            let label = case
                .name
                .clone()
                .unwrap_or_else(|| format!("{:?}", case.input));
            let finding = analyze_text_mojibake(&case.input);
            assert_eq!(finding.status, case.status, "{label}");
            assert!(
                (0.0..=1.0).contains(&finding.confidence),
                "{label}: confidence {}",
                finding.confidence
            );
            if let Some(kind) = &case.kind {
                assert_eq!(finding.kind.as_deref(), Some(kind.as_str()), "{label}");
            }
            if case.status == MojibakeStatus::Repaired {
                let expected = case
                    .expected
                    .as_deref()
                    .unwrap_or_else(|| panic!("{label}: repaired fixture needs expected text"));
                assert_eq!(finding.repaired_text.as_deref(), Some(expected), "{label}");
                assert!(
                    finding.kind.as_deref().is_some_and(|kind| !kind.is_empty()),
                    "{label}: repaired finding needs kind"
                );
            } else {
                assert_eq!(finding.repaired_text, None, "{label}");
            }
            if case.status == MojibakeStatus::Irrecoverable {
                assert!(
                    finding.kind.as_deref().is_some_and(|kind| !kind.is_empty()),
                    "{label}: irrecoverable finding needs kind"
                );
            }
        }
    }

    #[test]
    fn scores_traditional_place_name_characters_like_ts() {
        for character in ['點', '關', '車', '縣'] {
            assert_eq!(score_text(&character.to_string()), 9.0, "{character}");
        }
        assert_eq!(score_text("景點"), 9.0);
        assert_eq!(score_text("花蓮縣"), 6.0);
        assert!((score_text("停車場") - 23.0 / 3.0).abs() < 1e-12);
        assert_eq!(score_text("與關條結"), 9.0);
        assert_eq!(score_text("滿縣照"), 9.0);
        assert_eq!(score_text("動點產種"), 9.0);
        for text in ["景點", "花蓮縣", "停車場", "與關條結", "滿縣照", "動點產種"] {
            assert!(!has_mojibake_signal(text), "{text}");
            let finding = analyze_text_mojibake(text);
            assert_eq!(finding.status, MojibakeStatus::Clean, "{text}");
            assert_eq!(finding.kind, None, "{text}");
            assert_eq!(finding.repaired_text, None, "{text}");
            assert_eq!(finding.confidence, 0.9, "{text}");
            assert_eq!(
                finding.reason.as_deref(),
                Some("No mojibake signal detected."),
                "{text}"
            );
        }
        let (repair, issue) = plan_encoding_repair(
            &[
                ("name".to_string(), "景點".to_string()),
                ("note".to_string(), "花蓮縣".to_string()),
            ],
            Some("roads"),
        );
        assert!(repair.is_none());
        assert!(issue.is_none());
    }

    #[test]
    fn blocks_isolated_replacement_character_as_irrecoverable() {
        let finding = analyze_text_mojibake("道路\u{FFFD}");
        assert_eq!(finding.status, MojibakeStatus::Irrecoverable);
        assert!(finding.kind.as_deref().is_some_and(|kind| !kind.is_empty()));
        assert_eq!(finding.repaired_text, None);

        let (repair, issue) = plan_encoding_repair(
            &[("name".to_string(), "道路\u{FFFD}".to_string())],
            Some("roads"),
        );
        assert!(repair.is_none());
        let issue = issue.expect("irrecoverable sample yields issue");
        assert_eq!(issue.code, "garbled-text-blocked");
        assert_eq!(issue.layer.as_deref(), Some("roads"));
        assert_eq!(issue.status, "irrecoverable");
        assert_eq!(issue.fields, vec!["name".to_string()]);
        assert_eq!(issue.samples.len(), 1);
        assert_eq!(issue.samples[0].field.as_deref(), Some("name"));
        assert_eq!(issue.samples[0].before, "道路\u{FFFD}");
    }

    #[test]
    fn returns_uncertain_for_ambiguous_candidates_instead_of_guessing() {
        let finding = analyze_text_mojibake("¼­¿ï");
        assert_eq!(finding.status, MojibakeStatus::Uncertain);
        assert_eq!(finding.repaired_text, None);
        assert!(finding.confidence <= 0.5);
    }

    #[test]
    fn plans_repairs_and_issues_for_mixed_samples() {
        let samples = vec![
            ("name".to_string(), "合并输出".to_string()),
            ("name".to_string(), "鍚堝苟杈撳嚭".to_string()),
            ("note".to_string(), "锟斤拷".to_string()),
            ("note".to_string(), "G318".to_string()),
            ("desc".to_string(), "ºÏ²¢Êä³ö".to_string()),
        ];

        let (repair, issue) = plan_encoding_repair(&samples, Some("roads"));

        let repair = repair.expect("mixed samples include repairable values");
        assert!(repair.applied);
        assert_eq!(repair.layers, Some(vec!["roads".to_string()]));
        assert_eq!(
            repair.fields,
            vec!["name".to_string(), "desc".to_string()]
        );
        assert_eq!(repair.count, 2);
        let confidence = repair.confidence.expect("summary confidence");
        assert!(confidence > 0.0 && confidence <= 1.0);
        assert_eq!(repair.samples.len(), 2);
        assert_eq!(repair.samples[0].field.as_deref(), Some("name"));
        assert_eq!(repair.samples[0].before, "鍚堝苟杈撳嚭");
        assert_eq!(repair.samples[0].after, "合并输出");
        assert_eq!(repair.samples[1].field.as_deref(), Some("desc"));
        assert_eq!(repair.samples[1].before, "ºÏ²¢Êä³ö");
        assert_eq!(repair.samples[1].after, "合并输出");

        let issue = issue.expect("mixed samples include damaged values");
        assert_eq!(issue.code, "garbled-text-blocked");
        assert_eq!(issue.layer.as_deref(), Some("roads"));
        assert_eq!(issue.status, "irrecoverable");
        assert_eq!(issue.fields, vec!["note".to_string()]);
        assert_eq!(issue.samples.len(), 1);
        assert_eq!(issue.samples[0].field.as_deref(), Some("note"));
        assert_eq!(issue.samples[0].before, "锟斤拷");
        assert!(!issue.message.is_empty());
    }

    #[test]
    fn returns_no_plan_for_clean_or_ascii_samples() {
        let samples = vec![
            ("name".to_string(), "合并输出".to_string()),
            ("code".to_string(), "G318".to_string()),
            (String::new(), String::new()),
        ];
        let (repair, issue) = plan_encoding_repair(&samples, None);
        assert!(repair.is_none());
        assert!(issue.is_none());
    }

    #[test]
    fn reports_uncertain_values_as_an_uncertain_issue() {
        let (repair, issue) =
            plan_encoding_repair(&[("label".to_string(), "¼­¿ï".to_string())], Some("parcels"));
        assert!(repair.is_none());
        let issue = issue.expect("uncertain sample yields issue");
        assert_eq!(issue.code, "garbled-text-blocked");
        assert_eq!(issue.layer.as_deref(), Some("parcels"));
        assert_eq!(issue.status, "uncertain");
        assert_eq!(issue.fields, vec!["label".to_string()]);
        assert_eq!(issue.samples.len(), 1);
        assert_eq!(issue.samples[0].field.as_deref(), Some("label"));
        assert_eq!(issue.samples[0].before, "¼­¿ï");
    }

    #[test]
    fn serializes_findings_and_summaries_with_camel_case_fields() {
        let finding = analyze_text_mojibake("鍚堝苟杈撳嚭");
        let value = serde_json::to_value(&finding).unwrap();
        assert_eq!(value["status"], "repaired");
        assert!(value.get("repairedText").is_some());
        assert!(value.get("repaired_text").is_none());
        assert!(value.get("kind").is_some());
        assert!(value.get("reason").is_some());

        let clean = serde_json::to_value(analyze_text_mojibake("G318")).unwrap();
        assert_eq!(clean["status"], "clean");
        assert!(clean.get("repairedText").is_none());
        assert!(clean.get("kind").is_none());
    }
}
