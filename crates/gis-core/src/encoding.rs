//! High-performance DBF & text encoding inspection helpers.
//!
//! Accelerates the two heaviest I/O + byte-scanning paths in `packages/gis/src/encoding.ts`:
//! 1. `find_invalid_dbf_utf8_field`: scans DBF character fields across arbitrarily large
//!    Shapefile `.dbf` files in native Rust without allocating per-record JS Buffers.
//! 2. `validate_text_file_encoding`: streams a text/GeoJSON/CSV file through `encoding_rs`
//!    or SIMD UTF-8 validation to verify whether the entire file is valid in a candidate encoding.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::OnceLock;

use encoding_rs::{
    Encoding, BIG5, EUC_KR, GB18030, GBK, SHIFT_JIS, UTF_8, WINDOWS_1252,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{GisCoreError, Result};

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
/// Bounded attribute-sample window for non-rewritable container analysis,
/// matching the Web `CONTAINER_ENCODING_SAMPLE_LIMIT` (20 rows).
pub const CONTAINER_ENCODING_SAMPLE_LIMIT: usize = 20;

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

/// Extensions whose contents are rewritten in a temporary copy during encoding
/// repair. Everything else (GPKG, FileGDB, Parquet, SQLite, etc.) is treated as
/// a non-rewritable container and only sampled for mojibake detection.
const REWRITABLE_ENCODING_EXTENSIONS: [&str; 12] = [
    ".shp", ".tab", ".csv", ".tsv", ".geojson", ".json", ".geojsonl", ".geojsonseq",
    ".kml", ".gml", ".dxf", ".mif",
];

/// Mirrors `isNonRewritableEncodingSource` in the Web `GdalService`: any source
/// whose extension is not in the rewritable staging set is a non-rewritable
/// container (virtual ZIP paths are handled by the caller when applicable).
pub fn is_non_rewritable_encoding_source(path: &Path) -> bool {
    let extension = path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    !REWRITABLE_ENCODING_EXTENSIONS.contains(&extension.as_str())
}

/// Collects non-empty string attribute values from sampled GDAL rows, mirroring
/// `collectEncodingSamplesFromRows` in the Web `GdalService`.
pub fn collect_encoding_samples_from_rows(rows: &[Map<String, Value>]) -> Vec<(String, String)> {
    let mut samples = Vec::new();
    for row in rows {
        for (field, value) in row {
            if let Value::String(text) = value {
                if !text.is_empty() {
                    samples.push((field.clone(), text.clone()));
                }
            }
        }
    }
    samples
}

/// Result of bounded attribute-sample analysis for a non-rewritable container.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerEncodingAnalysis {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<EncodingRepairSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<EncodingIssue>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl ContainerEncodingAnalysis {
    fn empty() -> Self {
        Self {
            repair: None,
            issue: None,
            warnings: Vec::new(),
        }
    }
}

/// Human-readable warning text for a single layer's container analysis,
/// mirroring `containerEncodingWarnings` in the Web `GdalService`.
pub fn container_encoding_warnings(
    layer: &str,
    repair: Option<&EncodingRepairSummary>,
    issue: Option<&EncodingIssue>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Some(repair) = repair {
        let fields = if repair.fields.is_empty() {
            "unknown fields".to_string()
        } else {
            repair.fields.join(", ")
        };
        let kind = repair
            .kind
            .as_ref()
            .map(|kind| format!(" via {kind}"))
            .unwrap_or_default();
        warnings.push(format!(
            "Layer \"{layer}\" contains reversible mojibake text in a non-rewritable container ({} value(s) in {fields}{kind}); automatic repair was not applied, original values were kept and the source container was not modified.",
            repair.count
        ));
    }
    if let Some(issue) = issue {
        warnings.push(format!(
            "Layer \"{layer}\": {} Original values were kept unchanged; source files are unchanged.",
            issue.message
        ));
    }
    warnings
}

/// Merges per-layer repair summaries across a container, mirroring
/// `mergeContainerRepairSummaries` in the Web `GdalService`. The merged summary
/// is always `applied: false` because containers are never rewritten.
pub fn merge_container_repair_summaries(
    entries: &[(String, EncodingRepairSummary)],
) -> Option<EncodingRepairSummary> {
    if entries.is_empty() {
        return None;
    }
    let mut fields: Vec<String> = Vec::new();
    let mut kinds: Vec<String> = Vec::new();
    let mut layers: Vec<String> = Vec::new();
    let mut samples: Vec<MojibakeRepairSample> = Vec::new();
    let mut count = 0usize;
    let mut confidence_total = 0.0f64;
    let mut confidence_count = 0usize;
    for (layer, repair) in entries {
        layers.push(layer.clone());
        for field in &repair.fields {
            push_unique(&mut fields, field);
        }
        if let Some(kind) = &repair.kind {
            push_unique(&mut kinds, kind);
        }
        count += repair.count;
        if let Some(confidence) = repair.confidence {
            let weight = repair.count.max(1);
            confidence_total += confidence * weight as f64;
            confidence_count += weight;
        }
        for sample in &repair.samples {
            if samples.len() >= MAX_REPAIR_SAMPLES {
                break;
            }
            samples.push(sample.clone());
        }
    }
    let confidence = if confidence_count > 0 {
        Some((confidence_total / confidence_count as f64 * 100.0).round() / 100.0)
    } else {
        None
    };
    Some(EncodingRepairSummary {
        applied: false,
        kind: if kinds.len() == 1 {
            Some(kinds[0].clone())
        } else {
            None
        },
        layers: Some(layers),
        fields,
        count,
        confidence,
        samples,
    })
}

/// Merges per-layer container issues, mirroring `mergeContainerIssues` in the
/// Web `GdalService`. Any `irrecoverable` layer makes the merged issue
/// `irrecoverable`.
pub fn merge_container_issues(issues: &[EncodingIssue]) -> Option<EncodingIssue> {
    if issues.is_empty() {
        return None;
    }
    if issues.len() == 1 {
        return Some(issues[0].clone());
    }
    let mut layers: Vec<String> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut samples: Vec<MojibakeIssueSample> = Vec::new();
    for issue in issues {
        if let Some(layer) = &issue.layer {
            layers.push(layer.clone());
        }
        for field in &issue.fields {
            push_unique(&mut fields, field);
        }
        for sample in &issue.samples {
            if samples.len() >= MAX_ISSUE_SAMPLES {
                break;
            }
            samples.push(sample.clone());
        }
    }
    let layer_list = layers.join(", ");
    let status = if issues.iter().any(|issue| issue.status == "irrecoverable") {
        "irrecoverable"
    } else {
        "uncertain"
    };
    let message = format!(
        "{}{}",
        if layer_list.is_empty() {
            String::new()
        } else {
            format!("Detected garbled text in layers: {layer_list}. ")
        },
        issues
            .iter()
            .map(|issue| issue.message.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    );
    Some(EncodingIssue {
        code: "garbled-text-blocked".to_string(),
        layer: if layer_list.is_empty() {
            None
        } else {
            Some(layer_list)
        },
        status: status.to_string(),
        fields,
        samples,
        message,
    })
}

/// Runs `plan_encoding_repair` over per-layer samples and merges the results
/// plus warning text, mirroring `analyzeContainerEncodingLayers` in the Web
/// `GdalService`. Pure and GDAL-free so it can be unit-tested directly.
pub fn analyze_container_encoding(
    rows_by_layer: &[(String, Vec<(String, String)>)],
) -> ContainerEncodingAnalysis {
    let mut repairs: Vec<(String, EncodingRepairSummary)> = Vec::new();
    let mut issues: Vec<EncodingIssue> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for (layer, samples) in rows_by_layer {
        let (repair, issue) = plan_encoding_repair(samples, Some(layer));
        warnings.extend(container_encoding_warnings(layer, repair.as_ref(), issue.as_ref()));
        if let Some(repair) = repair {
            repairs.push((layer.clone(), repair));
        }
        if let Some(issue) = issue {
            issues.push(issue);
        }
    }
    ContainerEncodingAnalysis {
        repair: merge_container_repair_summaries(&repairs),
        issue: merge_container_issues(&issues),
        warnings,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TextEncodingDetection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_encoding: Option<String>,
    pub source: String,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<EncodingRepairSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<EncodingIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncodingPrepareOptions {
    #[serde(default)]
    pub layers: Vec<String>,
    #[serde(default)]
    pub accept_garbled_text: bool,
    #[serde(default)]
    pub report_only: bool,
}

impl Default for EncodingPrepareOptions {
    fn default() -> Self {
        Self {
            layers: Vec::new(),
            accept_garbled_text: false,
            report_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedEncodingCopy {
    pub path: PathBuf,
    pub env: BTreeMap<String, String>,
    pub open_options: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<EncodingRepairSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<EncodingIssue>,
}

impl PreparedEncodingCopy {
    pub fn cleanup(&self) {
        if let Some(directory) = staging_directory_for_path(&self.path) {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

fn staging_directory_for_path(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let name = parent.file_name()?.to_string_lossy();
    if !name.starts_with("dbstudio-gis-") {
        return None;
    }
    let temp = std::env::temp_dir();
    let parent_canonical = fs::canonicalize(parent).ok();
    let temp_canonical = fs::canonicalize(&temp).ok();
    match (parent_canonical, temp_canonical) {
        (Some(parent_path), Some(temp_path)) if parent_path.parent() == Some(temp_path.as_path()) => {
            Some(parent.to_path_buf())
        }
        _ => None,
    }
}

fn encoding_result(
    source: &str,
    encoding: Option<&str>,
    confidence: Option<f64>,
    warnings: Vec<String>,
) -> TextEncodingDetection {
    let mut detection = TextEncodingDetection {
        declared_encoding: None,
        detected_encoding: None,
        source: source.to_string(),
        confidence,
        warnings,
        repair: None,
        issue: None,
    };
    if let Some(encoding) = encoding {
        if source == "metadata" || source == "format" {
            detection.declared_encoding = Some(encoding.to_string());
        } else {
            detection.detected_encoding = Some(encoding.to_string());
        }
    }
    detection
}

fn encoding_alias(key: &str) -> Option<&'static str> {
    Some(match key {
        "UTF8" | "UTF8SIG" | "65001" => "UTF-8",
        "UTF16" => "UTF-16",
        "UTF16LE" | "1200" => "UTF-16LE",
        "UTF16BE" | "1201" => "UTF-16BE",
        "UTF32LE" => "UTF-32LE",
        "UTF32BE" => "UTF-32BE",
        "GBK" | "CP936" | "GB2312" | "936" => "CP936",
        "GB18030" | "54936" => "GB18030",
        "BIG5" | "CP950" | "950" => "CP950",
        "SHIFTJIS" | "SJIS" | "CP932" | "932" => "CP932",
        "EUCKR" | "CP949" | "949" => "CP949",
        "WINDOWS1250" | "CP1250" | "1250" => "CP1250",
        "WINDOWS1251" | "CP1251" | "1251" => "CP1251",
        "WINDOWS1252" | "CP1252" | "1252" => "CP1252",
        "WINDOWS1253" | "CP1253" | "1253" => "CP1253",
        "WINDOWS1254" | "CP1254" | "1254" => "CP1254",
        "WINDOWS1255" | "CP1255" | "1255" => "CP1255",
        "WINDOWS1256" | "CP1256" | "1256" => "CP1256",
        "WINDOWS1257" | "CP1257" | "1257" => "CP1257",
        "WINDOWS1258" | "CP1258" | "1258" => "CP1258",
        "MACROMAN" | "MACINTOSH" => "MACINTOSH",
        "ISO88591" | "LATIN1" | "28591" => "ISO-8859-1",
        "ISO88592" | "LATIN2" | "28592" => "ISO-8859-2",
        "ISO88595" | "28595" => "ISO-8859-5",
        "ISO88596" | "28596" => "ISO-8859-6",
        "ISO88597" | "28597" => "ISO-8859-7",
        "ISO88598" | "28598" => "ISO-8859-8",
        "ISO88599" | "28599" => "ISO-8859-9",
        "ASCII" | "USASCII" => "ASCII",
        _ => return None,
    })
}

fn canonical_encoding_rs_label(canonical: &str) -> &str {
    match canonical {
        "UTF-8" => "utf-8",
        "CP936" => "gbk",
        "GB18030" => "gb18030",
        "CP950" => "big5",
        "CP932" => "shift_jis",
        "CP949" => "euc-kr",
        "ISO-8859-1" => "windows-1252",
        "CP1250" => "windows-1250",
        "CP1251" => "windows-1251",
        "CP1252" => "windows-1252",
        "CP1253" => "windows-1253",
        "CP1254" => "windows-1254",
        "CP1255" => "windows-1255",
        "CP1256" => "windows-1256",
        "CP1257" => "windows-1257",
        "CP1258" => "windows-1258",
        "CP874" => "windows-874",
        "MACINTOSH" => "macintosh",
        other => other,
    }
}

fn encoding_rs_for(canonical: &str) -> Option<&'static Encoding> {
    match canonical {
        "STATUS" | "UTF-16" | "UTF-16LE" | "UTF-16BE" | "UTF-32LE" | "UTF-32BE" | "ASCII" => None,
        _ => Encoding::for_label(canonical_encoding_rs_label(canonical).as_bytes()),
    }
}

fn is_supported_canonical_encoding(canonical: &str) -> bool {
    matches!(
        canonical,
        "UTF-8"
            | "UTF-16"
            | "UTF-16LE"
            | "UTF-16BE"
            | "UTF-32LE"
            | "UTF-32BE"
            | "ASCII"
    ) || encoding_rs_for(canonical).is_some()
}

pub fn normalize_text_encoding(value: &str) -> Result<String> {
    let mut trimmed = value.trim();
    if trimmed.starts_with('\'') || trimmed.starts_with('"') {
        trimmed = &trimmed[1..];
    }
    if trimmed.ends_with('\'') || trimmed.ends_with('"') {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    if trimmed.is_empty() {
        return Err(GisCoreError::InvalidArgument(
            "Source encoding cannot be empty.".to_string(),
        ));
    }
    let key: String = trimmed
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect();
    let normalized = encoding_alias(&key)
        .map(|encoding| encoding.to_string())
        .or_else(|| encoding_alias(&trimmed.to_ascii_uppercase()).map(|encoding| encoding.to_string()))
        .unwrap_or_else(|| trimmed.to_ascii_uppercase());
    if !is_supported_canonical_encoding(&normalized) {
        return Err(GisCoreError::InvalidArgument(format!(
            "Unsupported text encoding: {value}"
        )));
    }
    Ok(normalized)
}

pub fn to_gdal_encoding_name(value: &str) -> Result<String> {
    let normalized = normalize_text_encoding(value)?;
    Ok(match normalized.as_str() {
        "CP1250" => "WINDOWS-1250".to_string(),
        "CP1251" => "WINDOWS-1251".to_string(),
        "CP1252" => "WINDOWS-1252".to_string(),
        "CP1253" => "WINDOWS-1253".to_string(),
        "CP1254" => "WINDOWS-1254".to_string(),
        "CP1255" => "WINDOWS-1255".to_string(),
        "CP1256" => "WINDOWS-1256".to_string(),
        "CP1258" => "WINDOWS-1258".to_string(),
        _ => normalized,
    })
}

fn decode_strict_text(bytes: &[u8], encoding: &str) -> Option<String> {
    match encoding {
        "ASCII" => {
            if bytes.iter().all(|&byte| byte < 0x80) {
                Some(bytes.iter().map(|&byte| byte as char).collect())
            } else {
                None
            }
        }
        "UTF-8" => decode_strict_with(UTF_8, bytes)
            .map(|decoded| decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded).to_owned()),
        "UTF-16" | "UTF-16LE" => decode_utf16(bytes, true),
        "UTF-16BE" => decode_utf16(bytes, false),
        "UTF-32LE" => decode_utf32(bytes, true),
        "UTF-32BE" => decode_utf32(bytes, false),
        _ => decode_strict_with(encoding_rs_for(encoding)?, bytes),
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| {
            if little_endian {
                u16::from_le_bytes([chunk[0], chunk[1]])
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]])
            }
        })
        .collect();
    let mut output = String::new();
    let mut index = 0;
    while index < units.len() {
        let unit = units[index];
        if (0xd800..=0xdbff).contains(&unit) {
            let low = *units.get(index + 1)?;
            if !(0xdc00..=0xdfff).contains(&low) {
                return None;
            }
            let code = 0x10000 + (((unit - 0xd800) as u32) << 10) + (low - 0xdc00) as u32;
            output.push(char::from_u32(code)?);
            index += 2;
        } else if (0xdc00..=0xdfff).contains(&unit) {
            return None;
        } else {
            output.push(char::from_u32(unit as u32)?);
            index += 1;
        }
    }
    Some(
        output
            .strip_prefix('\u{FEFF}')
            .unwrap_or(&output)
            .to_owned(),
    )
}

fn decode_utf32(bytes: &[u8], little_endian: bool) -> Option<String> {
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut output = String::new();
    for chunk in bytes.chunks_exact(4) {
        let code = if little_endian {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        } else {
            u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        };
        output.push(char::from_u32(code)?);
    }
    Some(
        output
            .strip_prefix('\u{FEFF}')
            .unwrap_or(&output)
            .to_owned(),
    )
}

fn encode_strict_text(text: &str, encoding: &str) -> Option<Vec<u8>> {
    match encoding {
        "ASCII" => {
            if text.chars().all(|character| (character as u32) < 0x80) {
                Some(text.chars().map(|character| character as u8).collect())
            } else {
                None
            }
        }
        "UTF-8" => Some(text.as_bytes().to_vec()),
        "UTF-16" | "UTF-16LE" => Some(encode_utf16(text, true)),
        "UTF-16BE" => Some(encode_utf16(text, false)),
        "UTF-32LE" => Some(encode_utf32(text, true)),
        "UTF-32BE" => Some(encode_utf32(text, false)),
        _ => {
            let encoding = encoding_rs_for(encoding)?;
            let mut encoder = encoding.new_encoder();
            let mut output: Vec<u8> = Vec::with_capacity(text.len() * 2 + 16);
            let mut input = text;
            loop {
                let (result, read) = encoder
                    .encode_from_utf8_to_vec_without_replacement(input, &mut output, true);
                input = &input[read..];
                match result {
                    encoding_rs::EncoderResult::InputEmpty => break,
                    encoding_rs::EncoderResult::OutputFull => output.reserve(64),
                    _ => return None,
                }
            }
            Some(output)
        }
    }
}

fn encode_utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut output = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        if little_endian {
            output.extend_from_slice(&unit.to_le_bytes());
        } else {
            output.extend_from_slice(&unit.to_be_bytes());
        }
    }
    output
}

fn encode_utf32(text: &str, little_endian: bool) -> Vec<u8> {
    let mut output = Vec::with_capacity(text.chars().count() * 4);
    for character in text.chars() {
        let code = character as u32;
        if little_endian {
            output.extend_from_slice(&code.to_le_bytes());
        } else {
            output.extend_from_slice(&code.to_be_bytes());
        }
    }
    output
}

fn decode_lossy_text(bytes: &[u8], encoding: &str) -> String {
    match encoding {
        "ASCII" => bytes.iter().map(|&byte| byte as char).collect(),
        "UTF-8" => String::from_utf8_lossy(bytes).into_owned(),
        "UTF-16" | "UTF-16LE" => {
            let (decoded, _, _) = encoding_rs::UTF_16LE.decode(bytes);
            decoded.into_owned()
        }
        "UTF-16BE" => {
            let (decoded, _, _) = encoding_rs::UTF_16BE.decode(bytes);
            decoded.into_owned()
        }
        "UTF-32LE" | "UTF-32BE" => decode_lossy_utf32(bytes, encoding == "UTF-32LE"),
        _ => match encoding_rs_for(encoding) {
            Some(encoding) => {
                let (decoded, _, _) = encoding.decode(bytes);
                decoded.into_owned()
            }
            None => String::from_utf8_lossy(bytes).into_owned(),
        },
    }
}

fn decode_lossy_utf32(bytes: &[u8], little_endian: bool) -> String {
    let mut output = String::new();
    for chunk in bytes.chunks(4) {
        if chunk.len() == 4 {
            let code = if little_endian {
                u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
            } else {
                u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
            };
            output.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
        }
    }
    output
}

fn is_file_valid_encoding(path: &Path, encoding: &str) -> Result<bool> {
    if encoding == "UTF-8" {
        return Ok(scan_text_file_utf8(path)?.is_valid_utf8);
    }
    let bytes = fs::read(path)?;
    Ok(decode_strict_text(&bytes, encoding).is_some())
}

fn read_header_bytes(path: &Path, length: usize) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; length];
    let read = file.read(&mut buffer)?;
    buffer.truncate(read);
    Ok(buffer)
}

fn detect_bom(header: &[u8]) -> Option<&'static str> {
    if header.len() >= 4
        && header[0] == 0x00
        && header[1] == 0x00
        && header[2] == 0xfe
        && header[3] == 0xff
    {
        return Some("UTF-32BE");
    }
    if header.len() >= 4
        && header[0] == 0xff
        && header[1] == 0xfe
        && header[2] == 0x00
        && header[3] == 0x00
    {
        return Some("UTF-32LE");
    }
    if header.len() >= 3 && header[0] == 0xef && header[1] == 0xbb && header[2] == 0xbf {
        return Some("UTF-8");
    }
    if header.len() >= 2 && header[0] == 0xfe && header[1] == 0xff {
        return Some("UTF-16BE");
    }
    if header.len() >= 2 && header[0] == 0xff && header[1] == 0xfe {
        return Some("UTF-16LE");
    }
    None
}

fn read_decoded_text_sample(path: &Path, encoding: &str) -> Result<Option<String>> {
    let max_bytes = 64 * 1024;
    let bytes = read_header_bytes(path, max_bytes + 4)?;
    for trim in 0..=4usize {
        if bytes.len() <= trim {
            break;
        }
        if let Some(text) = decode_strict_text(&bytes[..bytes.len() - trim], encoding) {
            return Ok(Some(text));
        }
    }
    Ok(None)
}

fn find_companion(file_path: &Path, suffix: &str) -> Option<PathBuf> {
    let parent = match file_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let stem = file_path.file_stem()?.to_string_lossy().to_lowercase();
    let expected = format!("{stem}{}", suffix.to_lowercase());
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name == expected && entry.path().is_file() {
            return Some(entry.path());
        }
    }
    None
}

fn normalize_dxf_code_page(code_page: &str) -> Option<String> {
    let value = code_page.trim();
    if value.eq_ignore_ascii_case("UTF-8") || value.eq_ignore_ascii_case("UTF8") {
        return Some("UTF-8".to_string());
    }
    let upper = value.to_ascii_uppercase();
    let digits = upper
        .strip_prefix("ANSI_")
        .or_else(|| upper.strip_prefix("ANSI-"))?;
    let numeric: u32 = digits.parse().ok()?;
    if numeric == 65001 {
        return Some("UTF-8".to_string());
    }
    if (1250..=1258).contains(&numeric)
        || [437, 850, 852, 866, 874, 932, 936, 949, 950].contains(&numeric)
    {
        return normalize_text_encoding(&format!("CP{numeric}")).ok();
    }
    None
}

fn extract_dxf_code_page(text: &str) -> Option<String> {
    let lines: Vec<String> = split_text_lines(text)
        .into_iter()
        .map(|line| line.content)
        .collect();
    let mut index = 0usize;
    while index + 3 < lines.len() {
        if lines[index].trim() == "9"
            && lines[index + 1].trim().eq_ignore_ascii_case("$DWGCODEPAGE")
            && lines[index + 2].trim() == "3"
        {
            let value = lines[index + 3].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        index += 1;
    }
    None
}

const CONTENT_ENCODING_CANDIDATES: [&str; 22] = [
    "UTF-8",
    "CP936",
    "GB18030",
    "CP950",
    "CP932",
    "CP949",
    "CP1252",
    "ISO-8859-1",
    "CP1250",
    "CP1251",
    "CP1253",
    "CP1254",
    "CP1255",
    "CP1256",
    "CP1257",
    "CP1258",
    "CP874",
    "CP437",
    "CP850",
    "CP852",
    "CP866",
    "MACINTOSH",
];

const CSV_CONTENT_ENCODING_CANDIDATES: [&str; 17] = [
    "UTF-8",
    "GB18030",
    "CP936",
    "CP950",
    "CP932",
    "CP949",
    "CP1252",
    "ISO-8859-1",
    "CP1250",
    "CP1251",
    "CP1253",
    "CP1254",
    "CP1255",
    "CP1256",
    "CP1257",
    "CP1258",
    "CP874",
];

const MAPINFO_CONTENT_ENCODING_CANDIDATES: [&str; 15] = [
    "UTF-8",
    "CP936",
    "CP950",
    "CP1252",
    "ISO-8859-1",
    "CP1250",
    "ISO-8859-2",
    "CP1251",
    "CP1253",
    "CP1254",
    "CP1255",
    "CP1256",
    "CP1257",
    "CP1258",
    "CP874",
];

const MAPINFO_CHARSETS: [(&str, &str); 15] = [
    ("UTF-8", "UTF-8"),
    ("CP936", "WindowsSimpChinese"),
    ("CP950", "WindowsTradChinese"),
    ("CP1252", "WindowsLatin1"),
    ("ISO-8859-1", "WindowsLatin1"),
    ("CP1250", "WindowsLatin2"),
    ("ISO-8859-2", "WindowsLatin2"),
    ("CP1251", "WindowsCyrillic"),
    ("CP1253", "WindowsGreek"),
    ("CP1254", "WindowsTurkish"),
    ("CP1255", "WindowsHebrew"),
    ("CP1256", "WindowsArabic"),
    ("CP1257", "WindowsBalticRim"),
    ("CP1258", "WindowsVietnamese"),
    ("CP874", "WindowsThai"),
];

const SELF_DESCRIBING_VECTOR_EXTENSIONS: [&str; 29] = [
    ".sqlite", ".db", ".gdb", ".fgb", ".parquet", ".arrow", ".feather", ".gml", ".gpx", ".osm",
    ".mvt", ".geojsonl", ".geojsons", ".topojson", ".kmz", ".vrt", ".ods", ".xlsx", ".xlsm",
    ".xls", ".dwg", ".pdf", ".e00", ".sxf", ".vfk", ".jml", ".sqlite3", ".gpkg", ".gml",
];

fn mapinfo_charset_for_encoding(encoding: &str) -> Option<&'static str> {
    MAPINFO_CHARSETS
        .iter()
        .find(|(key, _)| *key == encoding)
        .map(|(_, charset)| *charset)
}

fn dbf_ldid_encoding(ldid: u8) -> Option<&'static str> {
    Some(match ldid {
        0x01 => "CP437",
        0x02 => "CP850",
        0x03 => "CP1252",
        0x04 => "MACINTOSH",
        0x08 => "CP865",
        0x09 => "CP437",
        0x0b => "CP437",
        0x0d => "CP437",
        0x0f => "CP437",
        0x10 => "CP850",
        0x11 => "CP437",
        0x12 => "CP850",
        0x13 => "CP932",
        0x14 => "CP850",
        0x15 => "CP437",
        0x16 => "CP850",
        0x17 => "CP865",
        0x18 => "CP437",
        0x19 => "CP437",
        0x1a => "CP850",
        0x1b => "CP437",
        0x1c => "CP863",
        0x1d => "CP850",
        0x1f => "CP852",
        0x22 => "CP852",
        0x23 => "CP852",
        0x24 => "CP860",
        0x25 => "CP850",
        0x26 => "CP866",
        0x37 => "CP850",
        0x40 => "CP852",
        0x4d => "CP936",
        0x4e => "CP949",
        0x4f => "CP950",
        0x50 => "CP874",
        0x57 => "ISO-8859-1",
        0x58 => "CP1252",
        0x64 => "CP852",
        0x65 => "CP866",
        0x66 => "CP865",
        0x67 => "CP861",
        0x68 => "CP895",
        0x69 => "CP620",
        0x6a => "CP737",
        0x6b => "CP857",
        0x6c => "CP863",
        0x78 => "CP950",
        0x79 => "CP949",
        0x7a => "CP936",
        0x7b => "CP932",
        0x7c => "CP874",
        0x7d => "CP1255",
        0x7e => "CP1256",
        0x86 => "CP737",
        0x87 => "CP852",
        0x88 => "CP857",
        0x96 => "CP10007",
        0x97 => "CP10006",
        0x98 => "CP10029",
        0xc8 => "CP1250",
        0xc9 => "CP1251",
        0xca => "CP1254",
        0xcb => "CP1253",
        0xcc => "CP1257",
        0xcd => "CP1258",
        0xf0 => "CP437",
        0xf1 => "CP850",
        0xf2 => "CP852",
        0xf3 => "CP860",
        0xf4 => "CP863",
        0xf5 => "CP865",
        0xf6 => "CP866",
        0xf7 => "CP1257",
        0xf8 => "CP950",
        0xf9 => "CP949",
        0xfa => "CP936",
        0xfb => "CP932",
        0xfc => "CP874",
        0xfd => "CP1255",
        0xfe => "CP1256",
        _ => return None,
    })
}

fn mojibake_status_name(status: &MojibakeStatus) -> &'static str {
    match status {
        MojibakeStatus::Clean => "clean",
        MojibakeStatus::Repaired => "repaired",
        MojibakeStatus::Uncertain => "uncertain",
        MojibakeStatus::Irrecoverable => "irrecoverable",
    }
}

struct ContentEncodingSelection {
    encoding: String,
    confidence: f64,
    #[allow(dead_code)]
    score: f64,
    #[allow(dead_code)]
    margin: f64,
}

fn decode_strict_text_sample<'a>(
    bytes: &'a [u8],
    encoding: &str,
) -> Option<(&'a [u8], String)> {
    for trim in 0..=3usize {
        if trim >= bytes.len() {
            break;
        }
        let sample = &bytes[..bytes.len() - trim];
        if let Some(text) = decode_strict_text(sample, encoding) {
            return Some((sample, text));
        }
    }
    None
}

fn decoded_text_score(text: &str, sample_bytes: &[u8], encoding: &str) -> f64 {
    let mut score = 0.0f64;
    let mut consecutive_accented = 0i32;
    let common = core_cjk_set();
    for character in text.chars() {
        let code = character as u32;
        if code == 0xfffd {
            score -= 8.0;
            consecutive_accented = 0;
            continue;
        }
        let is_cjk_range = (0x4e00..=0x9fff).contains(&code)
            || (0x3400..=0x4dbf).contains(&code)
            || (0x3040..=0x30ff).contains(&code)
            || (0xac00..=0xd7a3).contains(&code)
            || (0x3000..=0x303f).contains(&code)
            || (0xff01..=0xff60).contains(&code);
        let is_latin_extended = (0x00c0..=0x024f).contains(&code);
        let is_other_script = (0x0370..=0x04ff).contains(&code);
        if is_cjk_range {
            score += if common.contains(&character) { 9.0 } else { 4.0 };
            consecutive_accented = 0;
        } else if is_latin_extended {
            consecutive_accented += 1;
            score += if consecutive_accented >= 2 { -2.0 } else { 1.0 };
        } else if is_other_script {
            score += 2.0;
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
            score += 1.0;
            consecutive_accented = 0;
        } else if (0x0080..=0x00bf).contains(&code) {
            score -= 2.0;
            consecutive_accented = 0;
        } else {
            consecutive_accented = 0;
        }
    }
    if encoding == "UTF-8" && decode_strict_text(sample_bytes, "UTF-8").is_some() {
        score += 10.0;
    }
    score
}

fn select_content_encoding<S: AsRef<str>>(
    bytes: &[u8],
    raw_candidates: &[S],
    min_score: f64,
    min_margin: f64,
) -> Option<ContentEncodingSelection> {
    if bytes.is_empty() || !bytes.iter().any(|&byte| byte >= 0x80) {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    for raw in raw_candidates {
        if let Ok(encoding) = normalize_text_encoding(raw.as_ref()) {
            if !candidates.contains(&encoding) {
                candidates.push(encoding);
            }
        }
    }
    let mut seen_text: HashSet<String> = HashSet::new();
    let mut scored: Vec<(String, f64, usize)> = Vec::new();
    for (order, encoding) in candidates.iter().enumerate() {
        let Some((sample_bytes, decoded)) = decode_strict_text_sample(bytes, encoding) else {
            continue;
        };
        if decoded.contains('\u{FFFD}') {
            continue;
        }
        if !seen_text.insert(decoded.clone()) {
            continue;
        }
        let score = decoded_text_score(&decoded, sample_bytes, encoding);
        scored.push((encoding.clone(), score, order));
    }
    scored.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.2.cmp(&right.2))
    });
    let (best_encoding, best_score, _) = scored.first()?.clone();
    let second_score = scored.get(1).map(|item| item.1).unwrap_or(0.0);
    let margin = best_score - second_score;
    if best_score < min_score || margin < min_margin {
        return None;
    }
    let confidence = (((0.85 + margin.min(0.13) / 100.0).clamp(0.8, 0.99)) * 100.0).round() / 100.0;
    Some(ContentEncodingSelection {
        encoding: best_encoding,
        confidence,
        score: best_score,
        margin,
    })
}

fn candidates_with(declared: &str, base: &[&str]) -> Vec<String> {
    let mut candidates = Vec::with_capacity(base.len() + 1);
    candidates.push(declared.to_string());
    candidates.extend(base.iter().map(|value| value.to_string()));
    candidates
}

struct DeclaredContentCheck {
    strict_decodable: bool,
    garbled: bool,
    reason: Option<String>,
}

fn inspect_declared_encoding_content(
    sample: &[u8],
    declared_encoding: &str,
    content_label: &str,
    plural: bool,
) -> DeclaredContentCheck {
    let Some((_, text)) = decode_strict_text_sample(sample, declared_encoding) else {
        return DeclaredContentCheck {
            strict_decodable: false,
            garbled: false,
            reason: Some(format!(
                "{content_label} {} not valid {declared_encoding}",
                if plural { "are" } else { "is" }
            )),
        };
    };
    let finding = analyze_text_mojibake(&text);
    if finding.status != MojibakeStatus::Clean || finding.repaired_text.is_some() {
        let detail = finding
            .kind
            .clone()
            .unwrap_or_else(|| mojibake_status_name(&finding.status).to_string());
        return DeclaredContentCheck {
            strict_decodable: true,
            garbled: true,
            reason: Some(format!(
                "{content_label} {} garbled after decoding as {declared_encoding} ({detail})",
                if plural { "appear" } else { "appears" }
            )),
        };
    }
    DeclaredContentCheck {
        strict_decodable: true,
        garbled: false,
        reason: None,
    }
}

fn conflict_reselection_warning(
    declaration: &str,
    check: &DeclaredContentCheck,
    selection: &ContentEncodingSelection,
) -> String {
    format!(
        "{declaration}, but {}; the declaration conflicts with the content. Auto-selected {} from the content sample (confidence {:.0}%); verify the attribute preview before importing.",
        check.reason.as_deref().unwrap_or("the content is not valid"),
        selection.encoding,
        (selection.confidence * 100.0).round()
    )
}

fn is_dbf_sample_decodable(fields: &[Vec<u8>], encoding: &str) -> bool {
    fields
        .iter()
        .all(|field| decode_strict_text(field, encoding).is_some())
}

fn trimmed_field_bytes(field: &[u8]) -> &[u8] {
    let mut end = field.len();
    while end > 0 && (field[end - 1] == 0x20 || field[end - 1] == 0x00) {
        end -= 1;
    }
    &field[..end]
}

fn join_dbf_sample_fields(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut output = Vec::new();
    for field in fields {
        let trimmed = trimmed_field_bytes(field);
        if trimmed.is_empty() {
            continue;
        }
        output.extend_from_slice(trimmed);
        output.push(b' ');
    }
    output
}

struct DbfCharacterSample {
    fields: Vec<Vec<u8>>,
    has_non_ascii: bool,
    warning: Option<String>,
}

fn read_dbf_ldid(dbf_path: &Path) -> Option<u8> {
    let bytes = read_header_bytes(dbf_path, 30).ok()?;
    if bytes.len() >= 30 {
        Some(bytes[29])
    } else {
        None
    }
}

fn read_dbf_character_sample(dbf_path: &Path) -> DbfCharacterSample {
    let bytes = match fs::read(dbf_path) {
        Ok(bytes) => bytes,
        Err(_) => {
            return DbfCharacterSample {
                fields: Vec::new(),
                has_non_ascii: false,
                warning: Some(
                    "No usable DBF character-field sample was available. Specify the source encoding manually."
                        .to_string(),
                ),
            };
        }
    };
    if bytes.len() < 32 {
        return DbfCharacterSample {
            fields: Vec::new(),
            has_non_ascii: false,
            warning: Some(
                "Shapefile DBF is too short to inspect. Specify the source encoding manually."
                    .to_string(),
            ),
        };
    }
    let header_length = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let record_length = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
    if header_length < 33 || record_length < 1 || header_length > 65535 {
        return DbfCharacterSample {
            fields: Vec::new(),
            has_non_ascii: false,
            warning: Some(
                "Shapefile DBF header is invalid; specify the source encoding manually.".to_string(),
            ),
        };
    }
    let descriptor_length = (header_length - 32).min(32768);
    let descriptor_end = (32 + descriptor_length).min(bytes.len());
    let descriptors = &bytes[32..descriptor_end];
    let mut character_fields: Vec<(usize, usize)> = Vec::new();
    let mut field_offset = 1usize;
    let mut offset = 0usize;
    while offset + 32 <= descriptors.len() && descriptors[offset] != 0x0d {
        let field_type = descriptors[offset + 11];
        let field_length = descriptors[offset + 16] as usize;
        if field_type == b'C' && field_length > 0 {
            character_fields.push((field_offset, field_length));
        }
        field_offset += field_length;
        offset += 32;
    }
    if field_offset > record_length {
        return DbfCharacterSample {
            fields: Vec::new(),
            has_non_ascii: false,
            warning: Some(
                "DBF field descriptors exceed the declared record length; specify the source encoding manually."
                    .to_string(),
            ),
        };
    }
    if character_fields.is_empty() || header_length >= bytes.len() {
        return DbfCharacterSample {
            fields: Vec::new(),
            has_non_ascii: false,
            warning: Some(
                "No DBF character fields are available for encoding detection. Specify the source encoding manually."
                    .to_string(),
            ),
        };
    }
    let sample_size = (bytes.len() - header_length).min(4 * 1024 * 1024);
    let records = &bytes[header_length..header_length + sample_size];
    let max_rows = (records.len() / record_length).min(500);
    let mut fields: Vec<Vec<u8>> = Vec::new();
    let mut sampled_bytes = 0usize;
    let mut has_non_ascii = false;
    for row in 0..max_rows {
        if sampled_bytes >= 64 * 1024 {
            break;
        }
        let row_offset = row * record_length;
        if row_offset >= records.len() || records[row_offset] == 0x2a {
            continue;
        }
        let mut stop_row = false;
        for &(value_offset, length) in &character_fields {
            if value_offset + length <= record_length
                && row_offset + value_offset + length <= records.len()
            {
                let value = &records[row_offset + value_offset..row_offset + value_offset + length];
                if sampled_bytes + value.len() > 64 * 1024 {
                    stop_row = true;
                    break;
                }
                fields.push(value.to_vec());
                sampled_bytes += value.len();
                if value.iter().any(|&byte| byte >= 0x80) {
                    has_non_ascii = true;
                }
            }
        }
        if stop_row {
            break;
        }
    }
    if fields.is_empty() {
        DbfCharacterSample {
            fields: Vec::new(),
            has_non_ascii: false,
            warning: Some(
                "No usable DBF character-field sample was available. Specify the source encoding manually."
                    .to_string(),
            ),
        }
    } else {
        DbfCharacterSample {
            fields,
            has_non_ascii,
            warning: None,
        }
    }
}

fn is_dbf_ascii_compatible(dbf_path: &Path) -> (bool, bool) {
    let Ok(bytes) = fs::read(dbf_path) else {
        return (false, false);
    };
    if bytes.len() < 32 {
        return (false, false);
    }
    let record_count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let header_length = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let record_length = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
    if record_count == 0
        || header_length < 33
        || record_length < 1
        || header_length > bytes.len()
        || header_length + record_count.saturating_mul(record_length) > bytes.len()
    {
        return (false, false);
    }
    let descriptors = &bytes[32..header_length.min(bytes.len())];
    let mut character_fields: Vec<(usize, usize)> = Vec::new();
    let mut field_offset = 1usize;
    let mut found_terminator = false;
    let mut offset = 0usize;
    while offset < descriptors.len() {
        if descriptors[offset] == 0x0d {
            found_terminator = true;
            break;
        }
        if offset + 32 > descriptors.len() {
            return (false, false);
        }
        let field_type = descriptors[offset + 11];
        let field_length = descriptors[offset + 16] as usize;
        if field_type == b'C' && field_length > 0 {
            character_fields.push((field_offset, field_length));
        }
        field_offset += field_length;
        offset += 32;
    }
    if !found_terminator || field_offset > record_length || character_fields.is_empty() {
        return (false, false);
    }
    let mut has_nul_padding = false;
    for row in 0..record_count {
        let row_offset = header_length + row * record_length;
        if bytes[row_offset] == 0x2a {
            continue;
        }
        for &(field_offset, field_length) in &character_fields {
            let mut reached_nul_padding = false;
            for index in 0..field_length {
                let byte = bytes[row_offset + field_offset + index];
                if byte == 0 {
                    reached_nul_padding = true;
                    has_nul_padding = true;
                } else if byte >= 0x80 || reached_nul_padding {
                    return (false, false);
                }
            }
        }
    }
    (true, has_nul_padding)
}

fn detect_dbf_text_encoding(dbf_path: &Path) -> Result<TextEncodingDetection> {
    let sample_result = read_dbf_character_sample(dbf_path);
    if sample_result.fields.is_empty() {
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec![sample_result.warning.unwrap_or_else(|| {
                "No usable DBF character-field sample was available. Specify the source encoding manually.".to_string()
            })],
        ));
    }
    if !sample_result.has_non_ascii {
        let (compatible, has_nul_padding) = is_dbf_ascii_compatible(dbf_path);
        if compatible {
            let warning = if has_nul_padding {
                "Complete DBF character fields contain only ASCII bytes with trailing NUL padding; the original code page remains unknown."
            } else {
                "Complete DBF character fields contain only ASCII bytes; the original code page remains unknown."
            };
            return Ok(encoding_result(
                "ascii-compatible",
                Some("UTF-8"),
                None,
                vec![warning.to_string()],
            ));
        }
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["DBF sample contains only ASCII text, but complete-file validation found non-ASCII bytes or unsafe NUL placement. Specify the source encoding manually.".to_string()],
        ));
    }
    let mut sample = Vec::new();
    for field in &sample_result.fields {
        sample.extend_from_slice(field);
    }
    let valid_utf8 = decode_strict_text(&sample, "UTF-8").is_some();
    let selection = select_content_encoding(
        &sample,
        &CSV_CONTENT_ENCODING_CANDIDATES,
        20.0,
        10.0,
    );
    if let Some(selection) = selection {
        let compatible_utf8 = (valid_utf8 && selection.encoding == "UTF-8")
            || (!valid_utf8 && selection.encoding != "UTF-8");
        if compatible_utf8
            && is_dbf_sample_decodable(&sample_result.fields, &selection.encoding)
        {
            return Ok(encoding_result(
                "heuristic",
                Some(&selection.encoding),
                Some(selection.confidence),
                vec![format!(
                    "{} was inferred from DBF character-field samples; detection is heuristic, so verify the preview.",
                    selection.encoding
                )],
            ));
        }
        return Ok(encoding_result(
            "unknown",
            Some(&selection.encoding),
            Some(selection.confidence),
            vec!["DBF character-field samples do not identify one encoding with high confidence. Choose the source encoding manually before importing.".to_string()],
        ));
    }
    Ok(encoding_result(
        "unknown",
        None,
        None,
        vec!["DBF character-field samples do not identify one encoding with high confidence. Choose the source encoding manually before importing.".to_string()],
    ))
}

fn detect_shapefile_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    if let Some(cpg_path) = find_companion(file_path, ".cpg") {
        if let Ok(raw) = fs::read(&cpg_path) {
            let text = String::from_utf8_lossy(&raw);
            let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
            let first = text
                .trim()
                .split(|character| character == '\r' || character == '\n' || character == ';')
                .next()
                .unwrap_or("")
                .trim();
            if !first.is_empty() {
                match normalize_text_encoding(first) {
                    Ok(declared) => {
                        let mut warnings: Vec<String> = Vec::new();
                        let declaration = format!("The Shapefile .cpg declares {declared}");
                        let dbf_path = find_companion(file_path, ".dbf");
                        if let Some(dbf_path) = dbf_path {
                            let ldid = read_dbf_ldid(&dbf_path);
                            if let Some(ldid) = ldid {
                                if ldid != 0 {
                                    if let Some(mapped) = dbf_ldid_encoding(ldid) {
                                        if let Ok(ldid_encoding) = normalize_text_encoding(mapped) {
                                            if ldid_encoding != declared {
                                                warnings.push(format!(
                                                    "The Shapefile .cpg declares {declared}, but DBF LDID declares {ldid_encoding}; .cpg takes precedence, so verify the attribute preview."
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                            let sample = read_dbf_character_sample(&dbf_path);
                            if !sample.fields.is_empty()
                                && declared == "UTF-8"
                                && is_dbf_sample_decodable(&sample.fields, &declared)
                            {
                                if let Ok(Some(invalid)) = find_invalid_dbf_utf8_field(&dbf_path) {
                                    return Ok(TextEncodingDetection {
                                        declared_encoding: Some(declared),
                                        detected_encoding: None,
                                        source: "unknown".to_string(),
                                        confidence: None,
                                        warnings: vec![format!(
                                            "The Shapefile .cpg declares UTF-8, but DBF record {}, field {}, contains invalid UTF-8 bytes. Specify the source encoding manually and verify the attribute preview.",
                                            invalid.record_number, invalid.field_name
                                        )],
                                        repair: None,
                                        issue: None,
                                    });
                                }
                            }
                            if !sample.fields.is_empty() && sample.has_non_ascii {
                                let sample_bytes = join_dbf_sample_fields(&sample.fields);
                                let check = inspect_declared_encoding_content(
                                    &sample_bytes,
                                    &declared,
                                    "sampled DBF character fields",
                                    true,
                                );
                                if !check.strict_decodable || check.garbled {
                                    let candidates = candidates_with(&declared, &CONTENT_ENCODING_CANDIDATES);
                                    let selection = select_content_encoding(
                                        &sample_bytes,
                                        &candidates,
                                        20.0,
                                        10.0,
                                    );
                                    if let Some(selection) = selection {
                                        if selection.encoding != declared {
                                            warnings.push(conflict_reselection_warning(
                                                &declaration,
                                                &check,
                                                &selection,
                                            ));
                                            return Ok(TextEncodingDetection {
                                                declared_encoding: Some(declared),
                                                detected_encoding: Some(selection.encoding.clone()),
                                                source: "heuristic".to_string(),
                                                confidence: Some(selection.confidence),
                                                warnings,
                                                repair: None,
                                                issue: None,
                                            });
                                        }
                                    }
                                    if check.strict_decodable {
                                        warnings.push(format!(
                                            "{declaration}, but {}; no other encoding scored significantly better, so verify the attribute preview.",
                                            check.reason.as_deref().unwrap_or("the content is garbled")
                                        ));
                                        return Ok(encoding_result(
                                            "metadata",
                                            Some(&declared),
                                            Some(1.0),
                                            warnings,
                                        ));
                                    }
                                    warnings.push(format!(
                                        "{declaration}, but {}; the declaration conflicts with the content, and no reliable replacement encoding was identified. Specify the source encoding manually and verify the preview.",
                                        check.reason.as_deref().unwrap_or("the content is not valid")
                                    ));
                                    return Ok(TextEncodingDetection {
                                        declared_encoding: Some(declared),
                                        detected_encoding: None,
                                        source: "unknown".to_string(),
                                        confidence: None,
                                        warnings,
                                        repair: None,
                                        issue: None,
                                    });
                                }
                            }
                        }
                        return Ok(encoding_result(
                            "metadata",
                            Some(&declared),
                            Some(1.0),
                            warnings,
                        ));
                    }
                    Err(_) => {
                        return Ok(encoding_result(
                            "unknown",
                            None,
                            None,
                            vec![format!(
                                "The Shapefile .cpg declaration is not recognized: {first}. Specify the source encoding manually."
                            )],
                        ));
                    }
                }
            }
        }
    }
    let dbf_path = find_companion(file_path, ".dbf");
    let ldid = dbf_path.as_deref().and_then(read_dbf_ldid);
    if let Some(ldid) = ldid {
        if ldid != 0 {
            let ldid_label = format!("DBF LDID 0x{:02X}", ldid);
            if let Some(mapped) = dbf_ldid_encoding(ldid) {
                let Ok(declared) = normalize_text_encoding(mapped) else {
                    return Ok(encoding_result(
                        "unknown",
                        None,
                        None,
                        vec![format!(
                            "{ldid_label} is not mapped. Specify the source encoding manually."
                        )],
                    ));
                };
                let declaration = format!("{ldid_label} maps to {declared}");
                let warnings = vec![format!(
                    "Encoding came from {ldid_label}; LDID declarations can be inaccurate, so confirm the preview."
                )];
                if let Some(dbf_path) = dbf_path.as_deref() {
                    let sample = read_dbf_character_sample(dbf_path);
                    if !sample.fields.is_empty() && sample.has_non_ascii {
                        let sample_bytes = join_dbf_sample_fields(&sample.fields);
                        let check = inspect_declared_encoding_content(
                            &sample_bytes,
                            &declared,
                            "sampled character fields",
                            true,
                        );
                        if !check.strict_decodable || check.garbled {
                            let candidates =
                                candidates_with(&declared, &CONTENT_ENCODING_CANDIDATES);
                            let selection = select_content_encoding(
                                &sample_bytes,
                                &candidates,
                                20.0,
                                10.0,
                            );
                            if let Some(selection) = selection {
                                if selection.encoding != declared {
                                    let mut all_warnings = warnings.clone();
                                    all_warnings.push(conflict_reselection_warning(
                                        &declaration,
                                        &check,
                                        &selection,
                                    ));
                                    return Ok(TextEncodingDetection {
                                        declared_encoding: Some(declared),
                                        detected_encoding: Some(selection.encoding.clone()),
                                        source: "heuristic".to_string(),
                                        confidence: Some(selection.confidence),
                                        warnings: all_warnings,
                                        repair: None,
                                        issue: None,
                                    });
                                }
                            }
                            if check.strict_decodable {
                                let mut all_warnings = warnings.clone();
                                all_warnings.push(format!(
                                    "{declaration}, but {}; no other encoding scored significantly better, so verify the preview.",
                                    check.reason.as_deref().unwrap_or("the content is garbled")
                                ));
                                return Ok(encoding_result(
                                    "metadata",
                                    Some(&declared),
                                    Some(0.95),
                                    all_warnings,
                                ));
                            }
                            let mut all_warnings = warnings.clone();
                            all_warnings.push(format!(
                                "{declaration}, but {}; the declaration conflicts with the content, and no reliable replacement encoding was identified. Specify the source encoding manually and verify the preview.",
                                check.reason.as_deref().unwrap_or("the content is not valid")
                            ));
                            return Ok(TextEncodingDetection {
                                declared_encoding: Some(declared),
                                detected_encoding: None,
                                source: "unknown".to_string(),
                                confidence: None,
                                warnings: all_warnings,
                                repair: None,
                                issue: None,
                            });
                        }
                    } else if !sample.fields.is_empty()
                        && !is_dbf_sample_decodable(&sample.fields, &declared)
                    {
                        return Ok(TextEncodingDetection {
                            declared_encoding: Some(declared.clone()),
                            detected_encoding: None,
                            source: "unknown".to_string(),
                            confidence: None,
                            warnings: vec![format!(
                                "{ldid_label} maps to {declared}, but sampled character fields are not valid {declared}. Specify the source encoding manually and verify the preview."
                            )],
                            repair: None,
                            issue: None,
                        });
                    }
                }
                return Ok(encoding_result(
                    "metadata",
                    Some(&declared),
                    Some(0.95),
                    warnings,
                ));
            }
            return Ok(encoding_result(
                "unknown",
                None,
                None,
                vec![format!(
                    "{ldid_label} is not mapped. Specify the source encoding manually."
                )],
            ));
        }
    }
    if let Some(dbf_path) = dbf_path {
        detect_dbf_text_encoding(&dbf_path)
    } else {
        Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["Shapefile DBF attributes are missing; specify the source encoding manually if attributes are required.".to_string()],
        ))
    }
}

fn mapinfo_dat_sample_start(bytes: &[u8]) -> usize {
    if bytes.len() <= 32 {
        return 0;
    }
    let header = &bytes[..32];
    let first_nul = header.iter().position(|&byte| byte == 0);
    let has_binary = header
        .iter()
        .any(|&byte| (byte < 0x20 && byte != 0) || byte == 0x7f);
    if has_binary || first_nul == Some(0) || first_nul == Some(1) {
        32
    } else {
        0
    }
}

fn sample_mapinfo_tab_dat_text(dat_bytes: &[u8], header: &[u8]) -> Option<Vec<u8>> {
    let header_text = latin1_string(header);
    let field_count = parse_tab_fields_count(&header_text);
    if field_count == 0 || field_count > 256 {
        return None;
    }
    let tab_fields = parse_tab_field_lines(&split_text_lines(&header_text));
    if tab_fields.len() != field_count {
        return None;
    }
    let header_length = 32 + field_count * 32 + 1;
    if dat_bytes.len() < header_length || dat_bytes[header_length - 1] != 0x0d {
        return None;
    }
    let mut widths = Vec::with_capacity(field_count);
    for index in 0..field_count {
        let width = dat_bytes[32 + index * 32 + 16] as usize;
        if width < 1 {
            return None;
        }
        widths.push(width);
    }
    let record_width = 1 + widths.iter().sum::<usize>();
    if record_width < 2 || record_width > 65535 {
        return None;
    }
    let mut runs: Vec<u8> = Vec::new();
    let mut append_run = |run: &[u8]| {
        if run.len() < 2 || run.iter().any(|&byte| byte < 0x20 || byte == 0x7f) {
            return;
        }
        runs.extend_from_slice(run);
        runs.push(b' ');
    };
    for index in 0..field_count {
        let descriptor = &dat_bytes[32 + index * 32..32 + (index + 1) * 32];
        let end = descriptor
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(descriptor.len());
        append_run(&descriptor[..end]);
    }
    let char_indexes: Vec<usize> = tab_fields
        .iter()
        .enumerate()
        .filter(|(_, field)| field.type_word.eq_ignore_ascii_case("char"))
        .map(|(index, _)| index)
        .collect();
    let mut record_start = header_length;
    while record_start + record_width <= dat_bytes.len() {
        if dat_bytes[record_start] != 0x2a {
            let mut field_offset = record_start + 1;
            for (index, &width) in widths.iter().enumerate() {
                if char_indexes.contains(&index) {
                    let mut end = field_offset + width;
                    while end > field_offset && dat_bytes[end - 1] == 0 {
                        end -= 1;
                    }
                    append_run(&dat_bytes[field_offset..end]);
                }
                field_offset += width;
            }
        }
        record_start += record_width;
    }
    Some(runs)
}

fn mapinfo_text_sample(file_path: &Path, header: &[u8]) -> Vec<u8> {
    const SAMPLE_BYTES: usize = 64 * 1024;
    let extension = file_path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if extension == "mif" {
        return read_header_bytes(file_path, SAMPLE_BYTES).unwrap_or_default();
    }
    if let Some(companion) = find_companion(file_path, ".dat") {
        let Ok(bytes) = read_header_bytes(&companion, SAMPLE_BYTES) else {
            return Vec::new();
        };
        if extension == "tab" {
            if let Some(sample) = sample_mapinfo_tab_dat_text(&bytes, header) {
                return sample;
            }
        }
        let mut runs = Vec::new();
        let mut start = mapinfo_dat_sample_start(&bytes);
        while start < bytes.len() {
            let Some(relative) = bytes[start..].iter().position(|&byte| byte == 0) else {
                break;
            };
            let index = start + relative;
            let run = &bytes[start..index];
            start = index + 1;
            if run.len() < 2
                || run
                    .iter()
                    .any(|&byte| byte < 0x20 || byte == 0x7f)
            {
                continue;
            }
            runs.extend_from_slice(run);
            runs.push(b' ');
        }
        return runs;
    }
    let bytes = &header[..header.len().min(SAMPLE_BYTES)];
    let mut runs = Vec::new();
    let mut start = 0usize;
    for index in 0..=bytes.len() {
        if index != bytes.len() && bytes[index] != 0 {
            continue;
        }
        let run = &bytes[start..index];
        start = index + 1;
        if run.len() < 2 || run.iter().any(|&byte| byte < 0x20 || byte == 0x7f) {
            continue;
        }
        runs.extend_from_slice(run);
        runs.push(b' ');
    }
    runs
}

fn mapinfo_charset_to_encoding(charset: &str) -> Option<String> {
    let key: String = charset
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect();
    if key == "NEUTRAL" {
        return None;
    }
    let mapped = match key.as_str() {
        "UTF8" => "UTF-8",
        "WINDOWSSIMPCHINESE" | "WINDOWSCHINESESIMPLIFIED" => "CP936",
        "WINDOWSTRADCHINESE" | "WINDOWSCHINESETRADITIONAL" => "CP950",
        "WINDOWSLATIN1" => "CP1252",
        "WINDOWSLATIN2" => "CP1250",
        "WINDOWSCYRILLIC" => "CP1251",
        "WINDOWSGREEK" => "CP1253",
        "WINDOWSTURKISH" => "CP1254",
        "WINDOWSHEBREW" => "CP1255",
        "WINDOWSARABIC" => "CP1256",
        "WINDOWSBALTICRIM" => "CP1257",
        "WINDOWSVIETNAMESE" => "CP1258",
        "WINDOWSTHAI" => "CP874",
        "CP936" => "CP936",
        "CP950" => "CP950",
        "CP1252" => "CP1252",
        "CP1251" => "CP1251",
        _ => charset,
    };
    normalize_text_encoding(mapped).ok()
}

fn extract_map_info_charset(header: &str) -> Option<String> {
    for line in header.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("!charset") {
            let rest = &trimmed[8..];
            if rest.starts_with([' ', '\t']) {
                let mut rest = rest.trim_start_matches([' ', '\t']);
                if rest.starts_with('"') || rest.starts_with('\'') {
                    rest = &rest[1..];
                }
                let end = rest
                    .find(|character| character == '\r' || character == '\n' || character == '"' || character == '\'')
                    .unwrap_or(rest.len());
                let value = rest[..end].trim();
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    let characters: Vec<char> = header.chars().collect();
    let keyword: Vec<char> = "charset".chars().collect();
    let mut index = 0usize;
    while index + keyword.len() <= characters.len() {
        let matches = keyword
            .iter()
            .enumerate()
            .all(|(offset, expected)| characters[index + offset].eq_ignore_ascii_case(expected));
        let boundary = index == 0
            || !(characters[index - 1].is_ascii_alphanumeric() || characters[index - 1] == '_');
        if matches && boundary {
            let mut cursor = index + keyword.len();
            if cursor < characters.len() && characters[cursor].is_whitespace() {
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                if cursor < characters.len()
                    && (characters[cursor] == '"' || characters[cursor] == '\'')
                {
                    let quote = characters[cursor];
                    cursor += 1;
                    let start = cursor;
                    while cursor < characters.len() && characters[cursor] != quote {
                        cursor += 1;
                    }
                    if cursor < characters.len() {
                        let value: String = characters[start..cursor].iter().collect();
                        if !value.is_empty() {
                            return Some(value);
                        }
                    }
                }
            }
        }
        index += 1;
    }
    None
}

fn detect_map_info_neutral_encoding(
    file_path: &Path,
    header: &[u8],
) -> Result<TextEncodingDetection> {
    let sample = mapinfo_text_sample(file_path, header);
    if sample.is_empty() || !sample.iter().any(|&byte| byte >= 0x80) {
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["MapInfo declares Charset \"Neutral\" and its attribute sample has no non-ASCII text. Specify the source encoding manually if the attribute preview is incorrect.".to_string()],
        ));
    }
    let fallback = ["UTF-8", "CP936", "CP950", "CP932", "CP949"];
    // Match the TS detector (chardet first): a strict UTF-8 attribute sample
    // is UTF-8 even when replacement artifacts make CJK cross-decoding look
    // superficially plausible.
    if let Some(decoded_utf8) = decode_strict_text(&sample, "UTF-8") {
        if decoded_utf8.chars().any(|character| (character as u32) >= 0x80) {
            return Ok(encoding_result(
                "heuristic",
                Some("UTF-8"),
                Some(1.0),
                vec!["UTF-8 was inferred from MapInfo attribute samples because the TAB declares Charset \"Neutral\"; verify the attribute preview before importing.".to_string()],
            ));
        }
    }
    let mut scored: Vec<(String, f64)> = Vec::new();
    for encoding in fallback {
        let Some(canonical) = normalize_text_encoding(encoding).ok() else {
            continue;
        };
        let decoded = decode_lossy_text(&sample, &canonical);
        let score = decoded_text_score(&decoded, &sample, &canonical);
        scored.push((canonical, score));
    }
    scored.sort_by(|left, right| right.1.partial_cmp(&left.1).unwrap_or(Ordering::Equal));
    let Some((best_encoding, best_score)) = scored.first().cloned() else {
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["MapInfo declares Charset \"Neutral\" and its attribute sample does not identify a MapInfo-compatible encoding reliably. Specify the source encoding manually.".to_string()],
        ));
    };
    let second_score = scored.get(1).map(|item| item.1).unwrap_or(0.0);
    if best_score < 20.0 || best_score - second_score < 10.0 {
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["MapInfo declares Charset \"Neutral\" and its attribute sample does not identify a MapInfo-compatible encoding reliably. Specify the source encoding manually.".to_string()],
        ));
    }
    Ok(encoding_result(
        "heuristic",
        Some(&best_encoding),
        Some(0.5),
        vec![format!(
            "{best_encoding} was inferred from MapInfo attribute samples because the TAB declares Charset \"Neutral\"; verify the attribute preview before importing."
        )],
    ))
}

fn detect_map_info_encoding(file_path: &Path, extension: &str) -> Result<TextEncodingDetection> {
    let header_bytes = read_header_bytes(file_path, 4096).unwrap_or_default();
    if header_bytes.is_empty() && !file_path.exists() {
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["MapInfo has no recognized Charset declaration. Specify the source encoding manually before importing.".to_string()],
        ));
    }
    let header = latin1_string(&header_bytes);
    if let Some(charset) = extract_map_info_charset(&header) {
        if let Some(normalized) = mapinfo_charset_to_encoding(&charset) {
            let sample = mapinfo_text_sample(file_path, &header_bytes);
            if !sample.is_empty() && sample.iter().any(|&byte| byte >= 0x80) {
                let declaration = format!(
                    "{} declares Charset \"{}\" ({normalized})",
                    if extension == ".tab" { "MapInfo TAB" } else { "MapInfo MIF" },
                    charset.trim()
                );
                let check = inspect_declared_encoding_content(
                    &sample,
                    &normalized,
                    "sampled MapInfo attribute text",
                    false,
                );
                if !check.strict_decodable || check.garbled {
                    let candidates =
                        candidates_with(&normalized, &MAPINFO_CONTENT_ENCODING_CANDIDATES);
                    let selection =
                        select_content_encoding(&sample, &candidates, 20.0, 10.0);
                    if let Some(selection) = selection {
                        if selection.encoding != normalized {
                            return Ok(TextEncodingDetection {
                                declared_encoding: Some(normalized),
                                detected_encoding: Some(selection.encoding.clone()),
                                source: "heuristic".to_string(),
                                confidence: Some(selection.confidence),
                                warnings: vec![conflict_reselection_warning(
                                    &declaration,
                                    &check,
                                    &selection,
                                )],
                                repair: None,
                                issue: None,
                            });
                        }
                    }
                    if check.strict_decodable {
                        return Ok(encoding_result(
                            "metadata",
                            Some(&normalized),
                            Some(1.0),
                            vec![format!(
                                "{declaration}, but {}; no other MapInfo-compatible encoding scored significantly better, so verify the attribute preview.",
                                check.reason.as_deref().unwrap_or("the content is garbled")
                            )],
                        ));
                    }
                    return Ok(TextEncodingDetection {
                        declared_encoding: Some(normalized),
                        detected_encoding: None,
                        source: "unknown".to_string(),
                        confidence: None,
                        warnings: vec![format!(
                            "{declaration}, but {}; the declaration conflicts with the attribute content, and no reliable replacement encoding was identified. Specify the source encoding manually and verify the preview.",
                            check.reason.as_deref().unwrap_or("the content is not valid")
                        )],
                        repair: None,
                        issue: None,
                    });
                }
            }
            return Ok(encoding_result(
                "metadata",
                Some(&normalized),
                Some(1.0),
                Vec::new(),
            ));
        }
        let inferred = detect_map_info_neutral_encoding(file_path, &header_bytes)?;
        if inferred.source == "heuristic" {
            return Ok(inferred);
        }
        let detail = inferred
            .warnings
            .first()
            .cloned()
            .unwrap_or_else(|| {
                "Specify the source encoding manually if the attribute preview is incorrect."
                    .to_string()
            });
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec![format!(
                "MapInfo declares Charset \"{}\"; {detail}",
                charset.trim()
            )],
        ));
    }
    let inferred = detect_map_info_neutral_encoding(file_path, &header_bytes)?;
    if inferred.source == "heuristic" {
        return Ok(inferred);
    }
    let mut warnings = vec![
        "MapInfo has no recognized Charset declaration. Specify the source encoding manually before importing.".to_string(),
    ];
    warnings.extend(inferred.warnings);
    Ok(encoding_result("unknown", None, None, warnings))
}

fn detect_dxf_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    let header_bytes = read_header_bytes(file_path, 65_536).unwrap_or_default();
    let header = latin1_string(&header_bytes);
    if let Some(code_page) = extract_dxf_codepage_metadata(&header) {
        match map_dxf_codepage_metadata(&code_page) {
            Some(normalized) => {
                return Ok(encoding_result(
                    "metadata",
                    Some(&normalized),
                    Some(1.0),
                    Vec::new(),
                ));
            }
            None => {
                return Ok(encoding_result(
                    "unknown",
                    None,
                    None,
                    vec![format!(
                        "DXF declares an unsupported $DWGCODEPAGE value: {code_page}. Specify the source encoding manually."
                    )],
                ));
            }
        }
    }
    Ok(encoding_result(
        "unknown",
        None,
        None,
        vec!["DXF has no recognized $DWGCODEPAGE declaration. Specify the source encoding manually before importing.".to_string()],
    ))
}

fn extract_dxf_codepage_metadata(header: &str) -> Option<String> {
    let lines: Vec<&str> = header
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut index = 0usize;
    while index + 3 < lines.len() {
        if lines[index].trim() == "9"
            && lines[index + 1].trim().eq_ignore_ascii_case("$DWGCODEPAGE")
            && lines[index + 2].trim() == "3"
        {
            let value = lines[index + 3].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        index += 1;
    }
    None
}

fn map_dxf_codepage_metadata(code_page: &str) -> Option<String> {
    let value = code_page.trim();
    let upper = value.to_ascii_uppercase();
    let digits = upper
        .strip_prefix("ANSI_")
        .or_else(|| upper.strip_prefix("ANSI-"))?;
    normalize_text_encoding(&format!("CP{digits}")).ok()
}

fn detect_heuristic_text_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    let sample = read_header_bytes(file_path, 256 * 1024)?;
    if !sample.iter().any(|&byte| byte >= 0x80) {
        let bytes = fs::read(file_path)?;
        let ascii_compatible = bytes.iter().all(|&byte| byte != 0 && byte < 0x80);
        if ascii_compatible {
            return Ok(encoding_result(
                "ascii-compatible",
                Some("UTF-8"),
                None,
                vec!["The complete CSV contains only non-NUL ASCII bytes. UTF-8 and supported ASCII-compatible encodings decode its content identically; the original source encoding remains unknown.".to_string()],
            ));
        }
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["The initial CSV sample is ASCII-only, but complete-file validation found non-ASCII or NUL bytes. Specify the source encoding manually.".to_string()],
        ));
    }
    let selection = select_content_encoding(
        &sample,
        &CSV_CONTENT_ENCODING_CANDIDATES,
        20.0,
        10.0,
    );
    match selection {
        Some(selection) => {
            if is_file_valid_encoding(file_path, &selection.encoding)? {
                return Ok(encoding_result(
                    "heuristic",
                    Some(&selection.encoding),
                    Some(selection.confidence),
                    vec![format!(
                        "{} was inferred from a bounded text sample and strict decoding validated the complete file; verify the attribute preview before importing.",
                        selection.encoding
                    )],
                ));
            }
            Ok(encoding_result(
                "unknown",
                Some(&selection.encoding),
                Some(selection.confidence),
                vec![format!(
                    "{} is the best full-file-decodable encoding candidate ({:.0}%) from a bounded text sample, but the confidence margin or validation is insufficient. Specify the source encoding manually and verify the attribute preview.",
                    selection.encoding,
                    (selection.confidence * 100.0).round()
                )],
            ))
        }
        None => Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["Text sample has no usable encoding candidate. Specify the source encoding manually.".to_string()],
        )),
    }
}

fn extract_xml_declared_encoding(header: &str) -> Option<String> {
    let trimmed = header.trim_start();
    if !trimmed.to_ascii_lowercase().starts_with("<?xml") {
        return None;
    }
    let end = trimmed.find('>')?;
    let declaration = &trimmed[..end];
    let characters: Vec<char> = declaration.chars().collect();
    let keyword: Vec<char> = "encoding".chars().collect();
    let mut index = 0usize;
    while index + keyword.len() <= characters.len() {
        let matches = keyword
            .iter()
            .enumerate()
            .all(|(offset, expected)| characters[index + offset].eq_ignore_ascii_case(expected));
        if matches {
            let mut cursor = index + keyword.len();
            while cursor < characters.len() && characters[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor < characters.len() && characters[cursor] == '=' {
                cursor += 1;
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                if cursor < characters.len()
                    && (characters[cursor] == '"' || characters[cursor] == '\'')
                {
                    let quote = characters[cursor];
                    cursor += 1;
                    let start = cursor;
                    while cursor < characters.len() && characters[cursor] != quote {
                        cursor += 1;
                    }
                    if cursor < characters.len() {
                        return Some(characters[start..cursor].iter().collect());
                    }
                }
            }
        }
        index += 1;
    }
    None
}

fn detect_csv_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    let header_bytes = read_header_bytes(file_path, 4096)?;
    let Some(bom_encoding) = detect_bom(&header_bytes) else {
        return detect_heuristic_text_encoding(file_path);
    };
    if !matches!(bom_encoding, "UTF-8" | "UTF-16LE" | "UTF-16BE") {
        return Ok(encoding_result(
            "unknown",
            None,
            None,
            vec![format!(
                "CSV declares {bom_encoding} with a byte-order mark, which is not supported for automatic CSV decoding. Choose a supported source encoding manually."
            )],
        ));
    }
    if !is_file_valid_encoding(file_path, bom_encoding)? {
        return Ok(TextEncodingDetection {
            declared_encoding: Some(bom_encoding.to_string()),
            detected_encoding: None,
            source: "unknown".to_string(),
            confidence: None,
            warnings: vec![format!(
                "CSV text contains invalid {bom_encoding} byte sequences. Choose the source encoding manually before importing."
            )],
            repair: None,
            issue: None,
        });
    }
    if let Some(text) = read_decoded_text_sample(file_path, bom_encoding)? {
        let finding = analyze_text_mojibake(&text);
        if finding.status != MojibakeStatus::Clean || finding.repaired_text.is_some() {
            let detail = finding
                .kind
                .clone()
                .unwrap_or_else(|| mojibake_status_name(&finding.status).to_string());
            return Ok(encoding_result(
                "metadata",
                Some(bom_encoding),
                Some(1.0),
                vec![format!(
                    "CSV text contains a {bom_encoding} byte-order mark, but the decoded sample appears garbled ({detail}). Verify the attribute preview before importing."
                )],
            ));
        }
    }
    Ok(encoding_result(
        "metadata",
        Some(bom_encoding),
        Some(1.0),
        Vec::new(),
    ))
}

fn detect_json_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    let header_bytes = read_header_bytes(file_path, 4096)?;
    let bom_encoding = detect_bom(&header_bytes);
    let detected_encoding = bom_encoding.unwrap_or("UTF-8");
    if !is_file_valid_encoding(file_path, detected_encoding)? {
        return Ok(TextEncodingDetection {
            declared_encoding: bom_encoding.map(str::to_string),
            detected_encoding: None,
            source: "unknown".to_string(),
            confidence: None,
            warnings: vec![format!(
                "JSON text contains invalid {detected_encoding} byte sequences. Choose the source encoding manually before importing."
            )],
            repair: None,
            issue: None,
        });
    }
    if let Some(bom) = bom_encoding {
        if let Some(text) = read_decoded_text_sample(file_path, bom)? {
            let finding = analyze_text_mojibake(&text);
            if finding.status != MojibakeStatus::Clean || finding.repaired_text.is_some() {
                let detail = finding
                    .kind
                    .clone()
                    .unwrap_or_else(|| mojibake_status_name(&finding.status).to_string());
                return Ok(encoding_result(
                    "metadata",
                    Some(bom),
                    Some(1.0),
                    vec![format!(
                        "JSON text contains a {bom} byte-order mark, but the decoded sample appears garbled ({detail}). Verify the attribute preview before importing."
                    )],
                ));
            }
        }
    }
    Ok(encoding_result(
        "metadata",
        Some(detected_encoding),
        Some(1.0),
        Vec::new(),
    ))
}

fn detect_kml_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    let header_bytes = read_header_bytes(file_path, 4096)?;
    let header = latin1_string(&header_bytes);
    if let Some(bom) = detect_bom(&header_bytes) {
        if let Some(text) = read_decoded_text_sample(file_path, bom)? {
            let finding = analyze_text_mojibake(&text);
            if finding.status != MojibakeStatus::Clean || finding.repaired_text.is_some() {
                let detail = finding
                    .kind
                    .clone()
                    .unwrap_or_else(|| mojibake_status_name(&finding.status).to_string());
                return Ok(encoding_result(
                    "metadata",
                    Some(bom),
                    Some(1.0),
                    vec![format!(
                        "KML text contains a {bom} byte-order mark, but the decoded sample appears garbled ({detail}). Verify the attribute preview before importing."
                    )],
                ));
            }
        }
        return Ok(encoding_result(
            "metadata",
            Some(bom),
            Some(1.0),
            Vec::new(),
        ));
    }
    if let Some(declared) = extract_xml_declared_encoding(&header) {
        return match normalize_text_encoding(&declared) {
            Ok(normalized) => Ok(encoding_result(
                "metadata",
                Some(&normalized),
                Some(1.0),
                Vec::new(),
            )),
            Err(_) => Ok(encoding_result(
                "unknown",
                None,
                None,
                vec![format!(
                    "KML XML declares an unsupported encoding: {declared}."
                )],
            )),
        };
    }
    Ok(encoding_result(
        "metadata",
        Some("UTF-8"),
        Some(1.0),
        Vec::new(),
    ))
}

fn detect_declared_or_heuristic_encoding(file_path: &Path) -> Result<TextEncodingDetection> {
    let extension = file_path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    match extension.as_str() {
        ".shp" => detect_shapefile_encoding(file_path),
        ".tab" | ".mif" => detect_map_info_encoding(file_path, &extension),
        ".dxf" => detect_dxf_encoding(file_path),
        ".csv" => detect_csv_encoding(file_path),
        ".geojson" | ".json" => detect_json_encoding(file_path),
        ".kml" => detect_kml_encoding(file_path),
        ".gpkg" => {
            let header = read_header_bytes(file_path, 64).unwrap_or_default();
            let sqlite_encoding = if header.len() >= 60 {
                u32::from_be_bytes([header[56], header[57], header[58], header[59]])
            } else {
                1
            };
            let encoding = match sqlite_encoding {
                2 => "UTF-16LE",
                3 => "UTF-16BE",
                _ => "UTF-8",
            };
            Ok(encoding_result(
                "metadata",
                Some(encoding),
                Some(1.0),
                Vec::new(),
            ))
        }
        _ if SELF_DESCRIBING_VECTOR_EXTENSIONS.contains(&extension.as_str()) => {
            Ok(encoding_result(
                "format",
                Some("UTF-8"),
                Some(1.0),
                vec![format!(
                    "{} stores text internally; a source encoding override is not applicable to this format.",
                    extension[1..].to_ascii_uppercase()
                )],
            ))
        }
        _ => Ok(encoding_result(
            "unknown",
            None,
            None,
            vec!["No encoding metadata reader is available for this format.".to_string()],
        )),
    }
}

pub fn detect_gis_encoding(
    path: &Path,
    user_override: Option<&str>,
) -> Result<TextEncodingDetection> {
    let automatic = detect_declared_or_heuristic_encoding(path)?;
    let Some(override_value) = user_override.filter(|value| !value.trim().is_empty()) else {
        return Ok(automatic);
    };
    let normalized = normalize_text_encoding(override_value)?;
    let extension = path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let supports_text_transcoding =
        extension == ".geojson" || extension == ".json" || extension == ".csv";
    if extension == ".pbf" {
        if normalized != "UTF-8" {
            return Err(GisCoreError::InvalidArgument(
                "PBF input accepts only UTF-8 as an explicit source encoding.".to_string(),
            ));
        }
        let mut warnings = automatic.warnings.clone();
        warnings.push(
            "Source encoding was explicitly set to UTF-8; verify the attribute preview before importing."
                .to_string(),
        );
        return Ok(TextEncodingDetection {
            declared_encoding: None,
            detected_encoding: Some(normalized),
            source: "user".to_string(),
            confidence: Some(1.0),
            warnings,
            repair: None,
            issue: None,
        });
    }
    if extension != ".shp"
        && extension != ".tab"
        && !supports_text_transcoding
        && automatic
            .declared_encoding
            .as_deref()
            .and_then(|declared| normalize_text_encoding(declared).ok())
            .as_deref()
            != Some(normalized.as_str())
    {
        return Err(GisCoreError::InvalidArgument(format!(
            "{} format manages its text encoding internally and does not support a {normalized} override.",
            if extension.is_empty() {
                "This"
            } else {
                extension.as_str()
            }
        )));
    }
    let mut warnings = automatic.warnings.clone();
    warnings.push(format!(
        "Source encoding was explicitly set to {normalized}; verify the attribute preview before importing."
    ));
    if supports_text_transcoding && normalized != "UTF-8" {
        warnings.push(format!(
            "The {} source will be transcoded into a UTF-8 temporary copy; the original file will not be changed.",
            if extension == ".csv" { "CSV" } else { "JSON" }
        ));
    }
    Ok(TextEncodingDetection {
        declared_encoding: automatic.declared_encoding,
        detected_encoding: Some(normalized),
        source: "user".to_string(),
        confidence: Some(1.0),
        warnings,
        repair: None,
        issue: None,
    })
}

static STAGING_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn create_temp_staging_dir(prefix: &str) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    for _ in 0..128 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let counter = STAGING_DIR_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let directory = base.join(format!(
            "{prefix}{}-{nanos}-{counter}",
            std::process::id()
        ));
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(GisCoreError::InvalidArgument(
        "Could not create a temporary staging directory.".to_string(),
    ))
}

fn latin1_string(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| byte as char).collect()
}

fn string_to_latin1_bytes(text: &str) -> Vec<u8> {
    text.chars()
        .map(|character| {
            let code = character as u32;
            if code <= 0xff {
                code as u8
            } else {
                b'?'
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
struct TextLine {
    content: String,
    ending: String,
}

fn split_text_lines(text: &str) -> Vec<TextLine> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index] != b'\r' && bytes[index] != b'\n' {
            index += 1;
        }
        let content = text[start..index].to_string();
        let mut ending = String::new();
        if index < bytes.len() {
            if bytes[index] == b'\r' && index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                ending = "\r\n".to_string();
                index += 2;
            } else {
                ending = (bytes[index] as char).to_string();
                index += 1;
            }
        }
        lines.push(TextLine { content, ending });
    }
    lines
}

fn join_text_lines(lines: &[TextLine]) -> String {
    let mut output = String::new();
    for line in lines {
        output.push_str(&line.content);
        output.push_str(&line.ending);
    }
    output
}

#[derive(Default)]
struct RepairAccumulator {
    samples: Vec<(Option<String>, String)>,
    collisions: Vec<(Option<String>, String)>,
}

fn repair_text_value(
    accumulator: &mut RepairAccumulator,
    value: &str,
    field: Option<&str>,
) -> String {
    if value.is_empty() {
        return String::new();
    }
    let finding = analyze_text_mojibake(value);
    match finding.status {
        MojibakeStatus::Repaired => {
            if let Some(repaired) = finding.repaired_text {
                accumulator
                    .samples
                    .push((field.map(str::to_string), value.to_string()));
                return repaired;
            }
        }
        MojibakeStatus::Uncertain | MojibakeStatus::Irrecoverable => {
            accumulator
                .samples
                .push((field.map(str::to_string), value.to_string()));
        }
        MojibakeStatus::Clean => {}
    }
    value.to_string()
}

fn analyze_text_only(accumulator: &mut RepairAccumulator, value: &str, field: Option<&str>) {
    if value.is_empty() {
        return;
    }
    let finding = analyze_text_mojibake(value);
    if matches!(
        finding.status,
        MojibakeStatus::Uncertain | MojibakeStatus::Irrecoverable
    ) {
        accumulator
            .samples
            .push((field.map(str::to_string), value.to_string()));
    }
}

struct DelimitedCell {
    row: usize,
    col: usize,
    start: usize,
    end: usize,
    value: String,
    quoted: bool,
}

fn scan_delimited_cells(text: &str, delimiter: char) -> Vec<DelimitedCell> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let len = text.len();
    let mut cells = Vec::new();
    let mut index = 0usize;
    let mut row = 0usize;
    let mut col = 0usize;
    while index < chars.len() {
        let start = chars[index].0;
        let mut value = String::new();
        let mut quoted = false;
        if chars[index].1 == '"' {
            quoted = true;
            index += 1;
            while index < chars.len() {
                let character = chars[index].1;
                if character == '"' {
                    if index + 1 < chars.len() && chars[index + 1].1 == '"' {
                        value.push('"');
                        index += 2;
                        continue;
                    }
                    index += 1;
                    break;
                }
                value.push(character);
                index += 1;
            }
            while index < chars.len()
                && chars[index].1 != delimiter
                && chars[index].1 != '\r'
                && chars[index].1 != '\n'
            {
                value.push(chars[index].1);
                index += 1;
            }
        } else {
            while index < chars.len()
                && chars[index].1 != delimiter
                && chars[index].1 != '\r'
                && chars[index].1 != '\n'
            {
                value.push(chars[index].1);
                index += 1;
            }
        }
        let end = if index < chars.len() { chars[index].0 } else { len };
        cells.push(DelimitedCell {
            row,
            col,
            start,
            end,
            value,
            quoted,
        });
        if index < chars.len() {
            let character = chars[index].1;
            if character == delimiter {
                index += 1;
                col += 1;
                continue;
            }
            if character == '\r' {
                if index + 1 < chars.len() && chars[index + 1].1 == '\n' {
                    index += 2;
                } else {
                    index += 1;
                }
            } else if character == '\n' {
                index += 1;
            }
            row += 1;
            col = 0;
        }
    }
    cells
}

struct TextEdit {
    start: usize,
    end: usize,
    replacement: String,
}

fn apply_text_edits(text: &str, mut edits: Vec<TextEdit>) -> String {
    if edits.is_empty() {
        return text.to_string();
    }
    edits.sort_by_key(|edit| edit.start);
    let mut result = String::new();
    let mut cursor = 0usize;
    for edit in edits {
        if edit.start < cursor || edit.end > text.len() || edit.start > edit.end {
            continue;
        }
        result.push_str(&text[cursor..edit.start]);
        result.push_str(&edit.replacement);
        cursor = edit.end;
    }
    result.push_str(&text[cursor..]);
    result
}

fn encode_delimited_cell(value: &str, delimiter: char, quoted: bool) -> String {
    let needs_quote = quoted
        || value.contains(delimiter)
        || value.contains('"')
        || value.contains('\r')
        || value.contains('\n');
    if !needs_quote {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn repair_delimited_table(
    text: &str,
    delimiter: char,
    accumulator: &mut RepairAccumulator,
    header_row: bool,
    initial_fields: Option<Vec<String>>,
) -> String {
    let cells = scan_delimited_cells(text, delimiter);
    let mut edits: Vec<TextEdit> = Vec::new();
    let mut fields: Vec<String> = initial_fields.unwrap_or_default();
    if header_row {
        for cell in &cells {
            if cell.row != 0 {
                continue;
            }
            let repaired = repair_text_value(accumulator, &cell.value, Some("header"));
            if repaired != cell.value {
                edits.push(TextEdit {
                    start: cell.start,
                    end: cell.end,
                    replacement: encode_delimited_cell(&repaired, delimiter, cell.quoted),
                });
            }
            if fields.len() <= cell.col {
                fields.resize(cell.col + 1, String::new());
            }
            fields[cell.col] = repaired;
        }
    }
    for cell in &cells {
        if header_row && cell.row == 0 {
            continue;
        }
        let field = fields
            .get(cell.col)
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("column {}", cell.col + 1));
        let repaired = repair_text_value(accumulator, &cell.value, Some(&field));
        if repaired != cell.value {
            edits.push(TextEdit {
                start: cell.start,
                end: cell.end,
                replacement: encode_delimited_cell(&repaired, delimiter, cell.quoted),
            });
        }
    }
    apply_text_edits(text, edits)
}

#[allow(dead_code)]
enum JsonNode {
    String {
        start: usize,
        end: usize,
        value: String,
    },
    Number {
        start: usize,
        end: usize,
    },
    Literal {
        start: usize,
        end: usize,
    },
    Array {
        start: usize,
        end: usize,
        elements: Vec<JsonNode>,
    },
    Object {
        start: usize,
        end: usize,
        entries: Vec<JsonProperty>,
    },
}

struct JsonProperty {
    key: String,
    key_start: usize,
    key_end: usize,
    value: JsonNode,
}

struct JsonSyntaxParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    index: usize,
}

type JsonParseResult<T> = std::result::Result<T, String>;

impl<'a> JsonSyntaxParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            index: 0,
        }
    }

    fn parse(mut self) -> JsonParseResult<JsonNode> {
        self.skip_whitespace();
        let value = self.parse_value()?;
        self.skip_whitespace();
        if self.index != self.bytes.len() {
            self.fail("Unexpected trailing content")?;
        }
        Ok(value)
    }

    fn fail<T>(&self, message: &str) -> JsonParseResult<T> {
        Err(format!("Invalid JSON at position {}: {message}", self.index))
    }

    fn skip_whitespace(&mut self) {
        while self.index < self.bytes.len() {
            match self.bytes[self.index] {
                b' ' | b'\t' | b'\r' | b'\n' => self.index += 1,
                _ => break,
            }
        }
    }

    fn parse_value(&mut self) -> JsonParseResult<JsonNode> {
        if self.index >= self.bytes.len() {
            return self.fail("Unexpected end of input");
        }
        match self.bytes[self.index] {
            b'"' => self.parse_string(),
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => {
                if self.text[self.index..].starts_with("true") {
                    let start = self.index;
                    self.index += 4;
                    return Ok(JsonNode::Literal {
                        start,
                        end: self.index,
                    });
                }
                if self.text[self.index..].starts_with("false") {
                    let start = self.index;
                    self.index += 5;
                    return Ok(JsonNode::Literal {
                        start,
                        end: self.index,
                    });
                }
                if self.text[self.index..].starts_with("null") {
                    let start = self.index;
                    self.index += 4;
                    return Ok(JsonNode::Literal {
                        start,
                        end: self.index,
                    });
                }
                let character = self.text[self.index..]
                    .chars()
                    .next()
                    .unwrap_or('\u{FFFD}');
                self.fail(&format!("Unexpected character {character:?}"))
            }
        }
    }

    fn parse_string(&mut self) -> JsonParseResult<JsonNode> {
        let start = self.index;
        self.index += 1;
        let mut value = String::new();
        while self.index < self.bytes.len() {
            let byte = self.bytes[self.index];
            if byte == b'"' {
                self.index += 1;
                return Ok(JsonNode::String {
                    start,
                    end: self.index,
                    value,
                });
            }
            if byte == b'\\' {
                self.index += 1;
                if self.index >= self.bytes.len() {
                    return self.fail("Unterminated escape sequence");
                }
                let escaped = self.bytes[self.index];
                self.index += 1;
                match escaped {
                    b'"' => value.push('"'),
                    b'\\' => value.push('\\'),
                    b'/' => value.push('/'),
                    b'b' => value.push('\u{0008}'),
                    b'f' => value.push('\u{000C}'),
                    b'n' => value.push('\n'),
                    b'r' => value.push('\r'),
                    b't' => value.push('\t'),
                    b'u' => {
                        let Some(unit) = self.parse_hex4()? else {
                            return self.fail("Invalid unicode escape");
                        };
                        if (0xd800..=0xdbff).contains(&unit) {
                            if self.index + 1 < self.bytes.len()
                                && self.bytes[self.index] == b'\\'
                                && self.bytes[self.index + 1] == b'u'
                            {
                                self.index += 2;
                                let Some(low) = self.parse_hex4()? else {
                                    return self.fail("Invalid unicode escape");
                                };
                                if (0xdc00..=0xdfff).contains(&low) {
                                    let code = 0x10000
                                        + (((unit - 0xd800) as u32) << 10)
                                        + (low - 0xdc00) as u32;
                                    value.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                                } else {
                                    value.push('\u{FFFD}');
                                }
                            } else {
                                value.push('\u{FFFD}');
                            }
                        } else if let Some(character) = char::from_u32(unit as u32) {
                            value.push(character);
                        } else {
                            value.push('\u{FFFD}');
                        }
                    }
                    _ => return self.fail("Invalid escape sequence"),
                }
                continue;
            }
            if byte < 0x20 {
                return self.fail("Unescaped control character");
            }
            if byte < 0x80 {
                value.push(byte as char);
                self.index += 1;
            } else {
                let character = self.text[self.index..].chars().next().unwrap_or('\u{FFFD}');
                value.push(character);
                self.index += character.len_utf8();
            }
        }
        self.fail("Unterminated string")
    }

    fn parse_hex4(&mut self) -> JsonParseResult<Option<u16>> {
        if self.index + 4 > self.bytes.len() {
            return Ok(None);
        }
        let mut value: u16 = 0;
        for offset in 0..4 {
            let byte = self.bytes[self.index + offset];
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u16,
                b'a'..=b'f' => (byte - b'a' + 10) as u16,
                b'A'..=b'F' => (byte - b'A' + 10) as u16,
                _ => return Ok(None),
            };
            value = (value << 4) | digit;
        }
        self.index += 4;
        Ok(Some(value))
    }

    fn parse_number(&mut self) -> JsonParseResult<JsonNode> {
        let start = self.index;
        let bytes = self.bytes;
        if self.index < bytes.len() && bytes[self.index] == b'-' {
            self.index += 1;
        }
        if self.index >= bytes.len() {
            return self.fail("Invalid number");
        }
        if bytes[self.index] == b'0' {
            self.index += 1;
        } else if bytes[self.index].is_ascii_digit() {
            while self.index < bytes.len() && bytes[self.index].is_ascii_digit() {
                self.index += 1;
            }
        } else {
            return self.fail("Invalid number");
        }
        if self.index < bytes.len() && bytes[self.index] == b'.' {
            self.index += 1;
            let digit_start = self.index;
            while self.index < bytes.len() && bytes[self.index].is_ascii_digit() {
                self.index += 1;
            }
            if self.index == digit_start {
                return self.fail("Invalid number");
            }
        }
        if self.index < bytes.len() && (bytes[self.index] == b'e' || bytes[self.index] == b'E') {
            self.index += 1;
            if self.index < bytes.len()
                && (bytes[self.index] == b'+' || bytes[self.index] == b'-')
            {
                self.index += 1;
            }
            let digit_start = self.index;
            while self.index < bytes.len() && bytes[self.index].is_ascii_digit() {
                self.index += 1;
            }
            if self.index == digit_start {
                return self.fail("Invalid number");
            }
        }
        Ok(JsonNode::Number {
            start,
            end: self.index,
        })
    }

    fn parse_array(&mut self) -> JsonParseResult<JsonNode> {
        let start = self.index;
        self.index += 1;
        self.skip_whitespace();
        let mut elements = Vec::new();
        if self.index < self.bytes.len() && self.bytes[self.index] == b']' {
            self.index += 1;
            return Ok(JsonNode::Array {
                start,
                end: self.index,
                elements,
            });
        }
        while self.index < self.bytes.len() {
            self.skip_whitespace();
            elements.push(self.parse_value()?);
            self.skip_whitespace();
            if self.index >= self.bytes.len() {
                break;
            }
            match self.bytes[self.index] {
                b',' => {
                    self.index += 1;
                }
                b']' => {
                    self.index += 1;
                    return Ok(JsonNode::Array {
                        start,
                        end: self.index,
                        elements,
                    });
                }
                _ => return self.fail("Expected ',' or ']'"),
            }
        }
        self.fail("Unterminated array")
    }

    fn parse_object(&mut self) -> JsonParseResult<JsonNode> {
        let start = self.index;
        self.index += 1;
        self.skip_whitespace();
        let mut entries = Vec::new();
        if self.index < self.bytes.len() && self.bytes[self.index] == b'}' {
            self.index += 1;
            return Ok(JsonNode::Object {
                start,
                end: self.index,
                entries,
            });
        }
        while self.index < self.bytes.len() {
            self.skip_whitespace();
            if self.index >= self.bytes.len() || self.bytes[self.index] != b'"' {
                return self.fail("Expected property name");
            }
            let key_node = self.parse_string()?;
            let (key, key_start, key_end) = match key_node {
                JsonNode::String { start, end, value } => (value, start, end),
                _ => unreachable!(),
            };
            self.skip_whitespace();
            if self.index >= self.bytes.len() || self.bytes[self.index] != b':' {
                return self.fail("Expected ':'");
            }
            self.index += 1;
            self.skip_whitespace();
            let value = self.parse_value()?;
            entries.push(JsonProperty {
                key,
                key_start,
                key_end,
                value,
            });
            self.skip_whitespace();
            if self.index >= self.bytes.len() {
                break;
            }
            match self.bytes[self.index] {
                b',' => {
                    self.index += 1;
                }
                b'}' => {
                    self.index += 1;
                    return Ok(JsonNode::Object {
                        start,
                        end: self.index,
                        entries,
                    });
                }
                _ => return self.fail("Expected ',' or '}'"),
            }
        }
        self.fail("Unterminated object")
    }
}

fn json_stringify(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonEntryKind {
    Normal,
    Properties,
    Features,
    Opaque,
}

fn classify_json_entry(entry: &JsonProperty, structural: bool) -> JsonEntryKind {
    if !structural {
        return JsonEntryKind::Normal;
    }
    match entry.key.as_str() {
        "properties" => JsonEntryKind::Properties,
        "features" => JsonEntryKind::Features,
        "geometry" | "geometries" | "coordinates" | "crs" | "bbox" | "type" => {
            JsonEntryKind::Opaque
        }
        _ => JsonEntryKind::Normal,
    }
}

fn analyze_json_node_only(
    node: &JsonNode,
    accumulator: &mut RepairAccumulator,
    field: Option<&str>,
) {
    match node {
        JsonNode::String { value, .. } => analyze_text_only(accumulator, value, field),
        JsonNode::Array { elements, .. } => {
            for element in elements {
                analyze_json_node_only(element, accumulator, field);
            }
        }
        JsonNode::Object { entries, .. } => {
            for entry in entries {
                analyze_text_only(accumulator, &entry.key, Some(&entry.key));
                analyze_json_node_only(&entry.value, accumulator, Some(&entry.key));
            }
        }
        JsonNode::Number { .. } | JsonNode::Literal { .. } => {}
    }
}

fn repair_json_ast_node(
    node: &JsonNode,
    geo_json: bool,
    accumulator: &mut RepairAccumulator,
    field: Option<&str>,
    in_properties: bool,
    edits: &mut Vec<TextEdit>,
) {
    match node {
        JsonNode::String { start, end, value } => {
            let repaired = repair_text_value(accumulator, value, field);
            if repaired != *value {
                edits.push(TextEdit {
                    start: *start,
                    end: *end,
                    replacement: json_stringify(&repaired),
                });
            }
        }
        JsonNode::Array { elements, .. } => {
            for element in elements {
                repair_json_ast_node(
                    element,
                    geo_json,
                    accumulator,
                    field,
                    in_properties,
                    edits,
                );
            }
        }
        JsonNode::Object { entries, .. } => {
            let structural = geo_json && !in_properties;
            let kinds: Vec<JsonEntryKind> = entries
                .iter()
                .map(|entry| classify_json_entry(entry, structural))
                .collect();
            let final_keys: Vec<String> = entries
                .iter()
                .zip(kinds.iter())
                .map(|(entry, kind)| {
                    if *kind != JsonEntryKind::Normal || entry.key.is_empty() {
                        return entry.key.clone();
                    }
                    let finding = analyze_text_mojibake(&entry.key);
                    if finding.status == MojibakeStatus::Repaired {
                        if let Some(repaired) = finding.repaired_text {
                            return repaired;
                        }
                    }
                    entry.key.clone()
                })
                .collect();
            let mut final_key_counts: HashMap<String, usize> = HashMap::new();
            for key in &final_keys {
                *final_key_counts.entry(key.clone()).or_insert(0) += 1;
            }
            for (index, entry) in entries.iter().enumerate() {
                match kinds[index] {
                    JsonEntryKind::Opaque => {
                        analyze_json_node_only(&entry.value, accumulator, Some(&entry.key));
                    }
                    JsonEntryKind::Properties => {
                        repair_json_ast_node(
                            &entry.value,
                            geo_json,
                            accumulator,
                            None,
                            true,
                            edits,
                        );
                    }
                    JsonEntryKind::Features => {
                        repair_json_ast_node(
                            &entry.value,
                            true,
                            accumulator,
                            None,
                            false,
                            edits,
                        );
                    }
                    JsonEntryKind::Normal => {
                        let mut effective_key = entry.key.clone();
                        if !entry.key.is_empty() {
                            let finding = analyze_text_mojibake(&entry.key);
                            if finding.status == MojibakeStatus::Repaired {
                                if let Some(repaired_key) = finding.repaired_text {
                                    if final_key_counts.get(&repaired_key).copied().unwrap_or(0) > 1
                                    {
                                        accumulator.collisions.push((
                                            Some(entry.key.clone()),
                                            entry.key.clone(),
                                        ));
                                    } else {
                                        accumulator.samples.push((
                                            Some(repaired_key.clone()),
                                            entry.key.clone(),
                                        ));
                                        edits.push(TextEdit {
                                            start: entry.key_start,
                                            end: entry.key_end,
                                            replacement: json_stringify(&repaired_key),
                                        });
                                        effective_key = repaired_key;
                                    }
                                }
                            } else if matches!(
                                finding.status,
                                MojibakeStatus::Uncertain | MojibakeStatus::Irrecoverable
                            ) {
                                accumulator
                                    .samples
                                    .push((Some(entry.key.clone()), entry.key.clone()));
                            }
                        }
                        repair_json_ast_node(
                            &entry.value,
                            geo_json,
                            accumulator,
                            Some(&effective_key),
                            in_properties,
                            edits,
                        );
                    }
                }
            }
        }
        JsonNode::Number { .. } | JsonNode::Literal { .. } => {}
    }
}

fn json_property<'a>(node: &'a JsonNode, name: &str) -> Option<&'a JsonNode> {
    let JsonNode::Object { entries, .. } = node else {
        return None;
    };
    let mut found = None;
    for entry in entries {
        if entry.key == name {
            found = Some(&entry.value);
        }
    }
    found
}

fn looks_like_geojson_node(node: &JsonNode) -> bool {
    if !matches!(node, JsonNode::Object { .. }) {
        return false;
    }
    if let Some(JsonNode::String { value, .. }) = json_property(node, "type") {
        let lower = value.to_lowercase();
        if matches!(
            lower.as_str(),
            "featurecollection"
                | "feature"
                | "point"
                | "multipoint"
                | "linestring"
                | "multilinestring"
                | "polygon"
                | "multipolygon"
                | "geometrycollection"
        ) {
            return true;
        }
    }
    if matches!(json_property(node, "features"), Some(JsonNode::Array { .. })) {
        return true;
    }
    if let Some(geometry) = json_property(node, "geometry") {
        if matches!(geometry, JsonNode::Object { .. } | JsonNode::Array { .. }) {
            return true;
        }
    }
    matches!(json_property(node, "coordinates"), Some(JsonNode::Array { .. }))
}

fn repair_json_document(
    text: &str,
    force_geojson: bool,
    accumulator: &mut RepairAccumulator,
) -> Result<String> {
    let root = JsonSyntaxParser::new(text)
        .parse()
        .map_err(GisCoreError::InvalidArgument)?;
    let geo_json = force_geojson || looks_like_geojson_node(&root);
    let mut edits = Vec::new();
    repair_json_ast_node(
        &root,
        geo_json,
        accumulator,
        None,
        !geo_json,
        &mut edits,
    );
    if edits.is_empty() {
        return Ok(text.to_string());
    }
    edits.sort_by_key(|edit| edit.start);
    Ok(apply_text_edits(text, edits))
}

fn repair_json_lines(text: &str, accumulator: &mut RepairAccumulator) -> Result<String> {
    let mut output = String::new();
    for line in split_text_lines(text) {
        if line.content.trim().is_empty() {
            output.push_str(&line.content);
        } else {
            output.push_str(&repair_json_document(&line.content, true, accumulator)?);
        }
        output.push_str(&line.ending);
    }
    Ok(output)
}

fn escape_xml_ampersands(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut output = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] != '&' {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        let rest: String = chars[index + 1..].iter().collect();
        let valid = if rest.starts_with("amp;")
            || rest.starts_with("lt;")
            || rest.starts_with("gt;")
            || rest.starts_with("quot;")
            || rest.starts_with("apos;")
        {
            true
        } else if let Some(after_hash) = rest.strip_prefix('#') {
            if let Some(after_x) = after_hash
                .strip_prefix('x')
                .or_else(|| after_hash.strip_prefix('X'))
            {
                let digits: String = after_x
                    .chars()
                    .take_while(|character| character.is_ascii_hexdigit())
                    .collect();
                !digits.is_empty() && after_x[digits.len()..].starts_with(';')
            } else {
                let digits: String = after_hash
                    .chars()
                    .take_while(|character| character.is_ascii_digit())
                    .collect();
                !digits.is_empty() && after_hash[digits.len()..].starts_with(';')
            }
        } else {
            false
        };
        if valid {
            output.push('&');
        } else {
            output.push_str("&amp;");
        }
        index += 1;
    }
    output
}

fn escape_xml_text(value: &str) -> String {
    escape_xml_ampersands(value)
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_xml_attribute(value: &str, quote: char) -> String {
    let escaped = escape_xml_ampersands(value).replace('<', "&lt;");
    if quote == '"' {
        escaped.replace('"', "&quot;")
    } else {
        escaped.replace('\'', "&apos;")
    }
}

fn repair_xml_text_segment(
    segment: &str,
    accumulator: &mut RepairAccumulator,
    field: &str,
    escape_entities: bool,
) -> String {
    if segment.is_empty() {
        return segment.to_string();
    }
    let leading_len = segment.len() - segment.trim_start().len();
    let trailing_len = segment.len() - segment.trim_end().len();
    let end = segment.len() - trailing_len;
    if end <= leading_len {
        return segment.to_string();
    }
    let core = &segment[leading_len..end];
    let repaired = repair_text_value(accumulator, core, Some(field));
    if repaired == core {
        return segment.to_string();
    }
    let mut output = String::new();
    output.push_str(&segment[..leading_len]);
    if escape_entities {
        output.push_str(&escape_xml_text(&repaired));
    } else {
        output.push_str(&repaired);
    }
    output.push_str(&segment[end..]);
    output
}

fn repair_xml_attributes(tag: &str, accumulator: &mut RepairAccumulator) -> String {
    if tag.starts_with("</") {
        return tag.to_string();
    }
    let bytes = tag.as_bytes();
    let mut name_end = 1usize;
    while name_end < bytes.len()
        && !bytes[name_end].is_ascii_whitespace()
        && bytes[name_end] != b'/'
        && bytes[name_end] != b'>'
    {
        name_end += 1;
    }
    let mut result = String::from(&tag[..name_end]);
    let mut cursor = name_end;
    let mut search = name_end;
    while search < bytes.len() {
        let Some(relative) = bytes[search..]
            .iter()
            .position(|byte| byte.is_ascii_whitespace())
        else {
            break;
        };
        let ws_start = search + relative;
        let mut cursor_pos = ws_start;
        while cursor_pos < bytes.len() && bytes[cursor_pos].is_ascii_whitespace() {
            cursor_pos += 1;
        }
        let attr_start = cursor_pos;
        while cursor_pos < bytes.len()
            && !bytes[cursor_pos].is_ascii_whitespace()
            && bytes[cursor_pos] != b'='
            && bytes[cursor_pos] != b'/'
            && bytes[cursor_pos] != b'>'
        {
            cursor_pos += 1;
        }
        if cursor_pos == attr_start {
            search = ws_start + 1;
            continue;
        }
        let attr_name = &tag[attr_start..cursor_pos];
        while cursor_pos < bytes.len() && bytes[cursor_pos].is_ascii_whitespace() {
            cursor_pos += 1;
        }
        if cursor_pos >= bytes.len() || bytes[cursor_pos] != b'=' {
            search = ws_start + 1;
            continue;
        }
        cursor_pos += 1;
        while cursor_pos < bytes.len() && bytes[cursor_pos].is_ascii_whitespace() {
            cursor_pos += 1;
        }
        if cursor_pos >= bytes.len() || (bytes[cursor_pos] != b'"' && bytes[cursor_pos] != b'\'') {
            search = ws_start + 1;
            continue;
        }
        let quote_byte = bytes[cursor_pos];
        let quote = quote_byte as char;
        let quote_start = cursor_pos;
        cursor_pos += 1;
        let value_start = cursor_pos;
        while cursor_pos < bytes.len() && bytes[cursor_pos] != quote_byte {
            cursor_pos += 1;
        }
        if cursor_pos >= bytes.len() {
            search = ws_start + 1;
            continue;
        }
        let raw_value = &tag[value_start..cursor_pos];
        let quoted_end = cursor_pos + 1;
        result.push_str(&tag[cursor..ws_start]);
        let repaired = repair_text_value(accumulator, raw_value, Some(attr_name));
        if repaired == raw_value {
            result.push_str(&tag[ws_start..quoted_end]);
        } else {
            result.push_str(&tag[ws_start..quote_start]);
            result.push(quote);
            result.push_str(&escape_xml_attribute(&repaired, quote));
            result.push(quote);
        }
        cursor = quoted_end;
        search = quoted_end;
    }
    result.push_str(&tag[cursor..]);
    result
}

fn replace_xml_declaration_encoding(instruction: &str) -> String {
    let characters: Vec<char> = instruction.chars().collect();
    let keyword: Vec<char> = "encoding".chars().collect();
    let mut index = 0usize;
    while index + keyword.len() <= characters.len() {
        let matches = keyword
            .iter()
            .enumerate()
            .all(|(offset, expected)| characters[index + offset].eq_ignore_ascii_case(expected));
        let boundary = index == 0
            || !(characters[index - 1].is_ascii_alphanumeric() || characters[index - 1] == '_');
        if matches && boundary {
            let mut cursor = index + keyword.len();
            while cursor < characters.len() && characters[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor < characters.len() && characters[cursor] == '=' {
                cursor += 1;
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                if cursor < characters.len()
                    && (characters[cursor] == '"' || characters[cursor] == '\'')
                {
                    let quote = characters[cursor];
                    let value_start = cursor + 1;
                    let mut value_end = value_start;
                    while value_end < characters.len() && characters[value_end] != quote {
                        value_end += 1;
                    }
                    if value_end < characters.len() {
                        let mut output: String = characters[..value_start].iter().collect();
                        output.push_str("UTF-8");
                        output.extend(characters[value_end..].iter());
                        return output;
                    }
                }
            }
        }
        index += 1;
    }
    instruction.to_string()
}

fn repair_xml_document(text: &str, accumulator: &mut RepairAccumulator) -> String {
    let bytes = text.as_bytes();
    let mut output = String::new();
    let mut index = 0usize;
    while index < text.len() {
        let Some(relative) = text[index..].find('<') else {
            output.push_str(&repair_xml_text_segment(
                &text[index..],
                accumulator,
                "text",
                true,
            ));
            break;
        };
        let tag_start = index + relative;
        if tag_start > index {
            output.push_str(&repair_xml_text_segment(
                &text[index..tag_start],
                accumulator,
                "text",
                true,
            ));
        }
        if text[tag_start..].starts_with("<!--") {
            let Some(end_rel) = text[tag_start + 4..].find("-->") else {
                output.push_str(&text[tag_start..]);
                break;
            };
            let end = tag_start + 4 + end_rel;
            output.push_str(&text[tag_start..end + 3]);
            index = end + 3;
            continue;
        }
        if text[tag_start..].starts_with("<![CDATA[") {
            let Some(end_rel) = text[tag_start + 9..].find("]]>") else {
                output.push_str(&text[tag_start..]);
                break;
            };
            let end = tag_start + 9 + end_rel;
            output.push_str("<![CDATA[");
            output.push_str(&repair_xml_text_segment(
                &text[tag_start + 9..end],
                accumulator,
                "text",
                false,
            ));
            output.push_str("]]>");
            index = end + 3;
            continue;
        }
        if text[tag_start..].starts_with("<?") {
            let Some(end_rel) = text[tag_start + 2..].find("?>") else {
                output.push_str(&text[tag_start..]);
                break;
            };
            let end = tag_start + 2 + end_rel;
            let mut instruction = text[tag_start..end + 2].to_string();
            if instruction
                .to_ascii_lowercase()
                .starts_with("<?xml")
            {
                instruction = replace_xml_declaration_encoding(&instruction);
            }
            output.push_str(&instruction);
            index = end + 2;
            continue;
        }
        if text[tag_start..].starts_with("<!") {
            let mut depth = 0i32;
            let mut end: Option<usize> = None;
            let mut cursor = tag_start + 2;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b'[' => depth += 1,
                    b']' => depth = (depth - 1).max(0),
                    b'>' if depth == 0 => {
                        end = Some(cursor);
                        break;
                    }
                    _ => {}
                }
                cursor += 1;
            }
            let Some(end) = end else {
                output.push_str(&text[tag_start..]);
                break;
            };
            output.push_str(&text[tag_start..end + 1]);
            index = end + 1;
            continue;
        }
        let mut end: Option<usize> = None;
        let mut quote: Option<u8> = None;
        let mut cursor = tag_start + 1;
        while cursor < bytes.len() {
            let byte = bytes[cursor];
            if let Some(active_quote) = quote {
                if byte == active_quote {
                    quote = None;
                }
                cursor += 1;
                continue;
            }
            if byte == b'"' || byte == b'\'' {
                quote = Some(byte);
                cursor += 1;
                continue;
            }
            if byte == b'>' {
                end = Some(cursor);
                break;
            }
            cursor += 1;
        }
        let Some(end) = end else {
            output.push_str(&text[tag_start..]);
            break;
        };
        let tag = &text[tag_start..end + 1];
        output.push_str(&repair_xml_attributes(tag, accumulator));
        index = end + 1;
    }
    output
}

fn repair_dxf_document(
    text: &str,
    accumulator: &mut RepairAccumulator,
    ensure_codepage: bool,
) -> String {
    let lines = split_text_lines(text);
    let mut output: Vec<TextLine> = Vec::new();
    let mut expect_codepage_value = false;
    let mut saw_codepage = false;
    let mut index = 0usize;
    while index < lines.len() {
        let code_line = &lines[index];
        let Some(value_line) = lines.get(index + 1) else {
            output.push(code_line.clone());
            break;
        };
        let code = code_line.content.trim().to_string();
        let mut value = value_line.content.clone();
        if expect_codepage_value && code == "3" {
            value = "UTF-8".to_string();
            expect_codepage_value = false;
        } else {
            let is_code_page_declaration =
                code == "9" && value.trim().eq_ignore_ascii_case("$DWGCODEPAGE");
            if is_code_page_declaration {
                saw_codepage = true;
            }
            expect_codepage_value = is_code_page_declaration;
            if !is_code_page_declaration {
                value = repair_text_value(
                    accumulator,
                    &value,
                    Some(&format!("group {code}")),
                );
            }
        }
        output.push(code_line.clone());
        output.push(TextLine {
            content: value,
            ending: value_line.ending.clone(),
        });
        index += 2;
    }
    if ensure_codepage && !saw_codepage {
        let eol = lines
            .iter()
            .find(|line| !line.ending.is_empty())
            .map(|line| line.ending.clone())
            .unwrap_or_else(|| "\n".to_string());
        let make_line = |content: &str| TextLine {
            content: content.to_string(),
            ending: eol.clone(),
        };
        let mut header_section_start: Option<usize> = None;
        let mut position = 0usize;
        while position + 3 < output.len() {
            if output[position].content.trim() == "0"
                && output[position + 1].content.trim().eq_ignore_ascii_case("SECTION")
                && output[position + 2].content.trim() == "2"
                && output[position + 3].content.trim().eq_ignore_ascii_case("HEADER")
            {
                header_section_start = Some(position + 4);
                break;
            }
            position += 2;
        }
        if let Some(start) = header_section_start {
            let inserted = [
                make_line("9"),
                make_line("$DWGCODEPAGE"),
                make_line("3"),
                make_line("UTF-8"),
            ];
            output.splice(start..start, inserted);
        } else {
            let inserted = [
                make_line("0"),
                make_line("SECTION"),
                make_line("2"),
                make_line("HEADER"),
                make_line("9"),
                make_line("$DWGCODEPAGE"),
                make_line("3"),
                make_line("UTF-8"),
                make_line("0"),
                make_line("ENDSEC"),
            ];
            output.splice(0..0, inserted);
        }
    }
    join_text_lines(&output)
}

fn repair_mif_quoted_strings(line: &str, accumulator: &mut RepairAccumulator) -> String {
    if !line.contains('"') {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut output = String::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let Some(relative) = line[index..].find('"') else {
            output.push_str(&line[index..]);
            break;
        };
        let quote = index + relative;
        output.push_str(&line[index..=quote]);
        let mut cursor = quote + 1;
        let mut value = String::new();
        while cursor < bytes.len() {
            if bytes[cursor] == b'"' {
                if cursor + 1 < bytes.len() && bytes[cursor + 1] == b'"' {
                    value.push('"');
                    cursor += 2;
                    continue;
                }
                break;
            }
            let character = line[cursor..].chars().next().unwrap_or('\u{FFFD}');
            value.push(character);
            cursor += character.len_utf8();
        }
        if cursor >= bytes.len() {
            output.push_str(&line[quote + 1..]);
            break;
        }
        let repaired = repair_text_value(accumulator, &value, Some("text"));
        if repaired == value {
            output.push_str(&line[quote + 1..cursor]);
        } else {
            output.push_str(&repaired.replace('"', "\"\""));
        }
        output.push('"');
        index = cursor + 1;
    }
    output
}

fn detect_mif_delimiter(text: &str) -> char {
    let characters: Vec<char> = text.chars().collect();
    let keyword: Vec<char> = "delimiter".chars().collect();
    let mut index = 0usize;
    while index + keyword.len() <= characters.len() {
        let matches = keyword
            .iter()
            .enumerate()
            .all(|(offset, expected)| characters[index + offset].eq_ignore_ascii_case(expected));
        let boundary = index == 0
            || !(characters[index - 1].is_ascii_alphanumeric() || characters[index - 1] == '_');
        if matches && boundary {
            let mut cursor = index + keyword.len();
            while cursor < characters.len() && characters[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor < characters.len() && characters[cursor] == '"' {
                cursor += 1;
                let start = cursor;
                while cursor < characters.len() && characters[cursor] != '"' {
                    cursor += 1;
                }
                if cursor > start {
                    let value: String = characters[start..cursor].iter().collect();
                    if value == "\\t" {
                        return '\t';
                    }
                    if let Some(first) = value.chars().next() {
                        return first;
                    }
                }
                return ',';
            }
        }
        index += 1;
    }
    ','
}

fn parse_mif_column_line(content: &str) -> Option<(String, String, bool, String)> {
    let indent_len = content.len() - content.trim_start_matches([' ', '\t']).len();
    let indent = content[..indent_len].to_string();
    let rest = &content[indent_len..];
    if rest.is_empty() {
        return None;
    }
    let (raw_name, after_name) = if rest.starts_with('"') {
        let bytes = rest.as_bytes();
        let mut cursor = 1usize;
        let mut name = String::from("\"");
        while cursor < bytes.len() {
            if bytes[cursor] == b'"' {
                if cursor + 1 < bytes.len() && bytes[cursor + 1] == b'"' {
                    name.push_str("\"\"");
                    cursor += 2;
                    continue;
                }
                name.push('"');
                cursor += 1;
                break;
            }
            let character = rest[cursor..].chars().next().unwrap_or('\u{FFFD}');
            name.push(character);
            cursor += character.len_utf8();
        }
        (name, &rest[cursor..])
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        (rest[..end].to_string(), &rest[end..])
    };
    if !after_name.starts_with([' ', '\t']) {
        return None;
    }
    let trimmed = after_name.trim_start_matches([' ', '\t']);
    const TYPES: [&str; 11] = [
        "Char", "Integer", "SmallInt", "LargeInt", "Decimal", "Float", "DateTime", "Date",
        "Time", "Logical", "Blob",
    ];
    let type_word = TYPES.iter().find(|keyword| {
        trimmed.len() >= keyword.len()
            && trimmed[..keyword.len()].eq_ignore_ascii_case(keyword)
            && (trimmed.len() == keyword.len()
                || !(trimmed.as_bytes()[keyword.len()].is_ascii_alphanumeric()
                    || trimmed.as_bytes()[keyword.len()] == b'_'))
    })?;
    let _ = type_word;
    Some((indent, raw_name, rest.starts_with('"'), after_name.to_string()))
}

fn repair_mif_document(
    text: &str,
    accumulator: &mut RepairAccumulator,
) -> (String, Vec<String>) {
    let lines = split_text_lines(text);
    let mut columns: Vec<String> = Vec::new();
    let mut header_lines: Vec<String> = Vec::new();
    let mut data_line: Option<TextLine> = None;
    let mut data_index = 0usize;
    for (index, line) in lines.iter().enumerate() {
        if line.content.trim().eq_ignore_ascii_case("Data") {
            data_line = Some(line.clone());
            data_index = index;
            break;
        }
        let mut content = line.content.clone();
        let trimmed_start = content.trim_start_matches([' ', '\t']);
        if trimmed_start.len() >= 7
            && trimmed_start[..7].eq_ignore_ascii_case("charset")
            && trimmed_start[7..].starts_with([' ', '\t'])
        {
            let rest = trimmed_start[7..].trim_start_matches([' ', '\t']);
            if rest.starts_with('"') {
                if let Some(close_rel) = rest[1..].find('"') {
                    let quote_pos = content.find('"').unwrap_or(0);
                    let close_pos = quote_pos + 1 + close_rel;
                    content =
                        format!("{}UTF-8{}", &content[..quote_pos + 1], &content[close_pos..]);
                }
            }
        } else if let Some((indent, raw_name, is_quoted, rest)) =
            parse_mif_column_line(&content)
        {
            let name = if is_quoted && raw_name.len() >= 2 {
                raw_name[1..raw_name.len() - 1].replace("\"\"", "\"")
            } else {
                raw_name.clone()
            };
            let repaired = repair_text_value(accumulator, &name, Some("column"));
            if repaired != name {
                let encoded = if is_quoted || repaired.chars().any(char::is_whitespace) {
                    format!("\"{}\"", repaired.replace('"', "\"\""))
                } else {
                    repaired.clone()
                };
                content = format!("{indent}{encoded}{rest}");
            }
            columns.push(repaired);
        } else {
            content = repair_mif_quoted_strings(&content, accumulator);
        }
        header_lines.push(format!("{}{}", content, line.ending));
    }
    let Some(data_line) = data_line else {
        return (header_lines.concat(), columns);
    };
    let data_lines = &lines[data_index..];
    let header_end = data_line.content.len() + data_line.ending.len();
    let remainder = join_text_lines(data_lines);
    let remainder = &remainder[header_end.min(remainder.len())..];
    let delimiter = detect_mif_delimiter(text);
    let repaired_remainder = repair_delimited_table(
        remainder,
        delimiter,
        accumulator,
        false,
        Some(columns.clone()),
    );
    let mut output = header_lines.concat();
    output.push_str(&data_line.content);
    output.push_str(&data_line.ending);
    output.push_str(&repaired_remainder);
    (output, columns)
}

fn find_companion_case_insensitive_local(file_path: &Path, suffix: &str) -> Option<PathBuf> {
    find_companion(file_path, suffix)
}

fn build_text_staging_warnings(
    repair: Option<&EncodingRepairSummary>,
    issue: Option<&EncodingIssue>,
) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    if let Some(repair) = repair {
        let fields = if repair.fields.is_empty() {
            "unknown fields".to_string()
        } else {
            repair.fields.join(", ")
        };
        let kind = repair
            .kind
            .as_ref()
            .map(|kind| format!(" via {kind}"))
            .unwrap_or_default();
        warnings.push(format!(
            "Mojibake text was repaired in a UTF-8 temporary copy ({} value(s) in {fields}{kind}); source files are unchanged.",
            repair.count
        ));
    }
    if let Some(issue) = issue {
        warnings.push(format!(
            "{} Original values were kept unchanged; source files are unchanged.",
            issue.message
        ));
    }
    warnings
}

fn build_repair_staging_warnings(
    repair: Option<&EncodingRepairSummary>,
    issue: Option<&EncodingIssue>,
    copy_label: &str,
) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    if let Some(repair) = repair {
        let fields = if repair.fields.is_empty() {
            "unknown fields".to_string()
        } else {
            repair.fields.join(", ")
        };
        let kind = repair
            .kind
            .as_ref()
            .map(|kind| format!(" via {kind}"))
            .unwrap_or_default();
        warnings.push(format!(
            "Mojibake text was repaired in a temporary {copy_label} copy ({} value(s) in {fields}{kind}); source files are unchanged.",
            repair.count
        ));
    }
    if let Some(issue) = issue {
        warnings.push(format!(
            "{} Original values were kept unchanged; source files are unchanged.",
            issue.message
        ));
    }
    warnings
}

fn merge_encoding_issues(
    primary: Option<&EncodingIssue>,
    fallback_status: &str,
    fallback_fields: Vec<String>,
    fallback_samples: Vec<MojibakeIssueSample>,
    fallback_message: String,
) -> EncodingIssue {
    let mut fields: Vec<String> = primary.map(|issue| issue.fields.clone()).unwrap_or_default();
    for field in fallback_fields {
        push_unique(&mut fields, &field);
    }
    let mut samples: Vec<MojibakeIssueSample> = primary
        .map(|issue| issue.samples.clone())
        .unwrap_or_default();
    for sample in fallback_samples {
        if samples.len() >= MAX_ISSUE_SAMPLES {
            break;
        }
        samples.push(sample);
    }
    EncodingIssue {
        code: "garbled-text-blocked".to_string(),
        layer: primary.and_then(|issue| issue.layer.clone()),
        status: if primary.map(|issue| issue.status.as_str()) == Some("irrecoverable") {
            "irrecoverable".to_string()
        } else {
            fallback_status.to_string()
        },
        fields,
        samples,
        message: match primary {
            Some(primary) => format!("{} {fallback_message}", primary.message),
            None => fallback_message,
        },
    }
}

fn plan_encoding_repair_optional(
    samples: &[(Option<String>, String)],
    layer: Option<&str>,
) -> (Option<EncodingRepairSummary>, Option<EncodingIssue>) {
    let mapped: Vec<(String, String)> = samples
        .iter()
        .map(|(field, value)| (field.clone().unwrap_or_default(), value.clone()))
        .collect();
    plan_encoding_repair(&mapped, layer)
}

fn merge_collision_issues(
    plan_issue: Option<EncodingIssue>,
    collisions: &[(Option<String>, String)],
    layer: Option<&str>,
) -> Option<EncodingIssue> {
    if collisions.is_empty() {
        return plan_issue;
    }
    let mut fields: Vec<String> = plan_issue
        .as_ref()
        .map(|issue| issue.fields.clone())
        .unwrap_or_default();
    let mut samples: Vec<MojibakeIssueSample> = plan_issue
        .as_ref()
        .map(|issue| issue.samples.clone())
        .unwrap_or_default();
    for (field, value) in collisions {
        if let Some(field) = field {
            push_unique(&mut fields, field);
        }
        if samples.len() < MAX_ISSUE_SAMPLES {
            samples.push(MojibakeIssueSample {
                field: field.clone(),
                before: value.clone(),
            });
        }
    }
    let resolved_layer = plan_issue
        .as_ref()
        .and_then(|issue| issue.layer.clone())
        .or_else(|| layer.map(str::to_string));
    let collision_message = format!(
        "{} property name repair(s) would collide with an existing key and were not applied; the original names and values were kept.",
        collisions.len()
    );
    let status = if plan_issue
        .as_ref()
        .map(|issue| issue.status.as_str())
        == Some("irrecoverable")
    {
        "irrecoverable".to_string()
    } else {
        "uncertain".to_string()
    };
    let message = match &plan_issue {
        Some(issue) => format!("{} {}", issue.message, collision_message),
        None => format!(
            "Detected garbled text with ambiguous property name repairs: {collision_message} Verify the source encoding or explicitly confirm continuing."
        ),
    };
    Some(EncodingIssue {
        code: "garbled-text-blocked".to_string(),
        layer: resolved_layer,
        status,
        fields,
        samples,
        message,
    })
}

fn is_text_staging_extension(extension: &str) -> bool {
    matches!(
        extension,
        ".csv"
            | ".tsv"
            | ".geojson"
            | ".json"
            | ".geojsonl"
            | ".geojsonseq"
            | ".kml"
            | ".gml"
            | ".dxf"
            | ".mif"
    )
}

fn stage_text_format_input(
    file_path: &Path,
    extension: &str,
    encoding: &str,
    layer: Option<&str>,
) -> Result<PreparedEncodingCopy> {
    let ext = extension.to_lowercase();
    let source_bytes = fs::read(file_path)?;
    let decoded_main = decode_strict_text(&source_bytes, encoding).ok_or_else(|| {
        GisCoreError::InvalidArgument(format!(
            "The source file contains byte sequences that are invalid for {encoding}."
        ))
    })?;
    let mut accumulator = RepairAccumulator::default();
    let dxf_codepage = if ext == ".dxf" {
        extract_dxf_code_page(&decoded_main)
    } else {
        None
    };
    let mut output_main = decoded_main.clone();
    let mut companion_outputs: Vec<(String, String)> = Vec::new();
    match ext.as_str() {
        ".csv" | ".tsv" => {
            output_main = repair_delimited_table(
                &decoded_main,
                if ext == ".tsv" { '\t' } else { ',' },
                &mut accumulator,
                true,
                None,
            );
        }
        ".json" | ".geojson" => {
            output_main =
                repair_json_document(&decoded_main, ext == ".geojson", &mut accumulator)?;
        }
        ".geojsonl" | ".geojsonseq" => {
            output_main = repair_json_lines(&decoded_main, &mut accumulator)?;
        }
        ".kml" | ".gml" => {
            output_main = repair_xml_document(&decoded_main, &mut accumulator);
        }
        ".dxf" => {
            let ensure_codepage = dxf_codepage.is_none() && encoding != "UTF-8";
            output_main = repair_dxf_document(&decoded_main, &mut accumulator, ensure_codepage);
        }
        ".mif" => {
            let (mif_text, columns) = repair_mif_document(&decoded_main, &mut accumulator);
            output_main = mif_text;
            if let Some(mid_path) = find_companion_case_insensitive_local(file_path, ".mid") {
                let mid_bytes = fs::read(&mid_path)?;
                let decoded_mid = decode_strict_text(&mid_bytes, encoding).ok_or_else(|| {
                    GisCoreError::InvalidArgument(format!(
                        "The source file contains byte sequences that are invalid for {encoding}."
                    ))
                })?;
                let delimiter = detect_mif_delimiter(&decoded_main);
                let repaired_mid = repair_delimited_table(
                    &decoded_mid,
                    delimiter,
                    &mut accumulator,
                    false,
                    Some(columns),
                );
                if let Some(name) = mid_path.file_name() {
                    companion_outputs
                        .push((name.to_string_lossy().into_owned(), repaired_mid));
                }
            }
        }
        _ => {}
    }
    let (plan_repair, plan_issue) = plan_encoding_repair_optional(&accumulator.samples, layer);
    let repair = plan_repair;
    let issue = merge_collision_issues(plan_issue, &accumulator.collisions, layer);
    let warnings = build_text_staging_warnings(repair.as_ref(), issue.as_ref());
    let declared_dxf_encoding = dxf_codepage.as_deref().and_then(normalize_dxf_code_page);
    let dxf_declaration_matches = declared_dxf_encoding.as_deref() == Some(encoding);
    let dxf_needs_encoding_stage = ext == ".dxf"
        && (if encoding != "UTF-8" {
            !dxf_declaration_matches
        } else {
            dxf_codepage.is_some() && !dxf_declaration_matches
        });
    let should_stage = if ext == ".dxf" {
        dxf_needs_encoding_stage || repair.is_some() || issue.is_some()
    } else {
        encoding != "UTF-8" || repair.is_some() || issue.is_some()
    };
    if !should_stage {
        return Ok(PreparedEncodingCopy {
            path: file_path.to_path_buf(),
            env: BTreeMap::new(),
            open_options: Vec::new(),
            warnings,
            repair,
            issue,
        });
    }
    let directory = create_temp_staging_dir("dbstudio-gis-text-")?;
    let Some(file_name) = file_path.file_name() else {
        let _ = fs::remove_dir_all(&directory);
        return Err(GisCoreError::InvalidArgument(
            "Input path has no file name.".to_string(),
        ));
    };
    let staged_path = directory.join(file_name);
    let write_result = (|| -> Result<()> {
        fs::write(&staged_path, output_main.as_bytes())?;
        for (name, content) in &companion_outputs {
            fs::write(directory.join(name), content.as_bytes())?;
        }
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_dir_all(&directory);
        return Err(error);
    }
    Ok(PreparedEncodingCopy {
        path: staged_path,
        env: BTreeMap::new(),
        open_options: Vec::new(),
        warnings,
        repair,
        issue,
    })
}

struct StagedVectorResult {
    path: PathBuf,
    warnings: Vec<String>,
    repair: Option<EncodingRepairSummary>,
    issue: Option<EncodingIssue>,
}

fn undecodable_text_sample(bytes: &[u8], encoding: &str) -> String {
    let text = decode_lossy_text(bytes, encoding);
    if text.contains('\u{FFFD}') {
        text
    } else {
        format!("\u{FFFD}{text}")
    }
}

fn cpg_name_for_encoding(encoding: &str) -> &str {
    match encoding {
        "CP1250" => "WINDOWS-1250",
        "CP1251" => "WINDOWS-1251",
        "CP1252" => "WINDOWS-1252",
        "CP1253" => "WINDOWS-1253",
        "CP1254" => "WINDOWS-1254",
        "CP1255" => "WINDOWS-1255",
        "CP1256" => "WINDOWS-1256",
        "CP1258" => "WINDOWS-1258",
        other => other,
    }
}

fn ldid_for_encoding(encoding: &str) -> u8 {
    match encoding {
        "CP437" => 0x01,
        "CP850" => 0x02,
        "CP1252" => 0x03,
        "MACINTOSH" => 0x04,
        "CP866" => 0x26,
        "CP936" => 0x4d,
        "CP949" => 0x4e,
        "CP950" => 0x4f,
        "CP874" => 0x50,
        "ISO-8859-1" => 0x57,
        "CP1250" => 0xc8,
        "CP1251" => 0xc9,
        "CP1254" => 0xca,
        "CP1253" => 0xcb,
        "CP1257" => 0xcc,
        "CP1258" => 0xcd,
        _ => 0,
    }
}

#[derive(Clone)]
struct DbfField {
    index: usize,
    descriptor_offset: usize,
    name: String,
    field_type: char,
    length: usize,
    offset: usize,
}

struct ParsedDbf {
    header_length: usize,
    record_length: usize,
    record_count: usize,
    fields: Vec<DbfField>,
    trailer: Vec<u8>,
}

fn dbf_field_name(descriptor: &[u8], encoding: &str, index: usize) -> String {
    let raw_name = &descriptor[..descriptor.len().min(11)];
    let name_end = raw_name
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(raw_name.len());
    let name_bytes = &raw_name[..name_end];
    if name_bytes
        .iter()
        .all(|&byte| (0x20..=0x7e).contains(&byte))
    {
        return latin1_string(name_bytes);
    }
    if let Some(decoded) = decode_strict_text(name_bytes, encoding) {
        let trimmed = decoded.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!("field {}", index + 1)
}

fn parse_dbf(bytes: &[u8], encoding: &str) -> Option<ParsedDbf> {
    if bytes.len() < 33 {
        return None;
    }
    let record_count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let header_length = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let record_length = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
    if header_length < 33 || header_length > bytes.len() || record_length < 1 {
        return None;
    }
    let mut fields: Vec<DbfField> = Vec::new();
    let mut descriptor_offset = 32usize;
    let mut field_offset = 1usize;
    let mut found_terminator = false;
    while descriptor_offset < header_length {
        if bytes[descriptor_offset] == 0x0d {
            found_terminator = true;
            break;
        }
        if descriptor_offset + 32 > header_length {
            return None;
        }
        let field_type = bytes[descriptor_offset + 11] as char;
        let length = bytes[descriptor_offset + 16] as usize;
        if length < 1 {
            return None;
        }
        fields.push(DbfField {
            index: fields.len(),
            descriptor_offset,
            name: dbf_field_name(
                &bytes[descriptor_offset..descriptor_offset + 32],
                encoding,
                fields.len(),
            ),
            field_type,
            length,
            offset: field_offset,
        });
        field_offset += length;
        descriptor_offset += 32;
    }
    if !found_terminator || field_offset != record_length {
        return None;
    }
    let data_end = header_length.checked_add(record_count.checked_mul(record_length)?)?;
    if data_end > bytes.len() {
        return None;
    }
    Some(ParsedDbf {
        header_length,
        record_length,
        record_count,
        fields,
        trailer: bytes[data_end..].to_vec(),
    })
}

fn trimmed_dbf_end(raw: &[u8]) -> usize {
    let mut end = raw.len();
    while end > 0 && (raw[end - 1] == 0x20 || raw[end - 1] == 0x00) {
        end -= 1;
    }
    end
}

fn encode_dbf_descriptor_name(
    name: &str,
    encoding: &str,
    fallback: &str,
    used_names: &mut HashSet<String>,
) -> [u8; 11] {
    let encode_within_limit = |text: &str| -> Option<Vec<u8>> {
        let mut output: Vec<u8> = Vec::new();
        for character in text.chars() {
            let encoded = encode_strict_text(&character.to_string(), encoding)?;
            if output.len() + encoded.len() > 11 {
                break;
            }
            output.extend_from_slice(&encoded);
        }
        if output.is_empty() {
            None
        } else {
            Some(output)
        }
    };
    let mut encoded_name = encode_within_limit(name);
    let conflicted = encoded_name
        .as_ref()
        .map(|bytes| {
            used_names.contains(
                &latin1_string(bytes)
                    .to_ascii_lowercase(),
            )
        })
        .unwrap_or(true);
    if encoded_name.is_none() || conflicted {
        encoded_name = encode_within_limit(fallback).or_else(|| {
            let bytes: Vec<u8> = fallback
                .bytes()
                .take(11)
                .collect();
            if bytes.is_empty() {
                None
            } else {
                Some(bytes)
            }
        });
    }
    let encoded_name = encoded_name.unwrap_or_else(|| b"field".to_vec());
    used_names.insert(latin1_string(&encoded_name).to_ascii_lowercase());
    let mut descriptor = [0u8; 11];
    let copied = encoded_name.len().min(11);
    descriptor[..copied].copy_from_slice(&encoded_name[..copied]);
    descriptor
}

fn find_companion_file_in_directory(
    directory: &Path,
    base_name: &str,
    suffix: &str,
) -> Option<PathBuf> {
    let expected = format!("{}{}", base_name.to_lowercase(), suffix.to_lowercase());
    let entries = fs::read_dir(directory).ok()?;
    for entry in entries.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        if entry.file_name().to_string_lossy().to_lowercase() == expected {
            return Some(entry.path());
        }
    }
    None
}

fn staged_cpg_path(output_directory: &Path, base_name: &str) -> PathBuf {
    let expected = format!("{}.cpg", base_name.to_lowercase());
    if let Ok(entries) = fs::read_dir(output_directory) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().to_lowercase() == expected {
                return entry.path();
            }
        }
    }
    output_directory.join(format!("{base_name}.cpg"))
}

fn copy_staged_shapefile(
    source_directory: &Path,
    base_name: &str,
    input_extension: &str,
    output_directory: &Path,
    dbf_path: &Path,
) -> Result<Option<PathBuf>> {
    fs::create_dir_all(output_directory)?;
    let prefix = format!("{}.", base_name.to_lowercase());
    let mut companions: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(source_directory)?.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.to_lowercase().starts_with(&prefix) {
            companions.push((file_name, entry.path()));
        }
    }
    let expected_input = format!("{}{}", base_name.to_lowercase(), input_extension.to_lowercase());
    if !companions
        .iter()
        .any(|(name, _)| name.to_lowercase() == expected_input)
    {
        return Ok(None);
    }
    if !companions.iter().any(|(name, _)| {
        Some(name.to_lowercase())
            == dbf_path
                .file_name()
                .map(|value| value.to_string_lossy().to_lowercase())
    }) {
        return Ok(None);
    }
    for (name, source_path) in &companions {
        fs::copy(source_path, output_directory.join(name))?;
    }
    Ok(Some(
        output_directory.join(format!("{base_name}{input_extension}")),
    ))
}

fn stage_repaired_shapefile(file_path: &Path, encoding: &str) -> Result<StagedVectorResult> {
    let parent = file_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let base_name = file_path
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let input_extension = file_path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let original = || StagedVectorResult {
        path: file_path.to_path_buf(),
        warnings: Vec::new(),
        repair: None,
        issue: None,
    };
    let Some(dbf_path) = find_companion_file_in_directory(&parent, &base_name, ".dbf") else {
        return Ok(original());
    };
    let bytes = fs::read(&dbf_path)?;
    let Some(parsed) = parse_dbf(&bytes, encoding) else {
        return Ok(original());
    };
    let character_fields: Vec<&DbfField> = parsed
        .fields
        .iter()
        .filter(|field| field.field_type == 'C')
        .collect();
    if character_fields.is_empty() {
        return Ok(original());
    }

    let mut samples: Vec<(Option<String>, String)> = Vec::new();
    let mut undecodable: Vec<(Option<String>, String)> = Vec::new();
    let mut repairs: HashMap<(usize, usize), String> = HashMap::new();
    for row in 0..parsed.record_count {
        let row_start = parsed.header_length + row * parsed.record_length;
        if bytes[row_start] == 0x2a {
            continue;
        }
        for field in &character_fields {
            let raw = &bytes[row_start + field.offset..row_start + field.offset + field.length];
            let end = trimmed_dbf_end(raw);
            if end == 0 {
                continue;
            }
            let raw_text = &raw[..end];
            let Some(text) = decode_strict_text(raw_text, encoding) else {
                undecodable.push((
                    Some(field.name.clone()),
                    undecodable_text_sample(raw_text, encoding),
                ));
                continue;
            };
            let finding = analyze_text_mojibake(&text);
            if finding.status == MojibakeStatus::Repaired {
                if let Some(repaired_text) = finding.repaired_text {
                    repairs.insert((row, field.index), repaired_text);
                    samples.push((Some(field.name.clone()), text));
                }
            } else if matches!(
                finding.status,
                MojibakeStatus::Uncertain | MojibakeStatus::Irrecoverable
            ) {
                samples.push((Some(field.name.clone()), text));
            }
        }
    }
    if !samples.is_empty() {
        samples.extend(undecodable);
    } else if !undecodable.is_empty() {
        return Ok(original());
    }
    if samples.is_empty() {
        return Ok(original());
    }
    let (plan_repair, plan_issue) = plan_encoding_repair_optional(&samples, None);
    let output_directory = create_temp_staging_dir("dbstudio-gis-dbf-")?;
    if plan_repair.is_none() {
        let staged = match copy_staged_shapefile(
            &parent,
            &base_name,
            &input_extension,
            &output_directory,
            &dbf_path,
        ) {
            Ok(Some(staged)) => staged,
            Ok(None) => {
                let _ = fs::remove_dir_all(&output_directory);
                return Ok(original());
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&output_directory);
                return Err(error);
            }
        };
        if let Err(error) = fs::write(
            staged_cpg_path(&output_directory, &base_name),
            cpg_name_for_encoding(encoding),
        ) {
            let _ = fs::remove_dir_all(&output_directory);
            return Err(error.into());
        }
        return Ok(StagedVectorResult {
            path: staged,
            warnings: build_repair_staging_warnings(None, plan_issue.as_ref(), "Shapefile DBF"),
            repair: None,
            issue: plan_issue,
        });
    }
    let repair = plan_repair.unwrap();
    let mut source_widths: HashMap<usize, usize> = HashMap::new();
    for field in &character_fields {
        source_widths.insert(field.index, field.length);
    }
    let mut source_fits = true;
    let mut width_keys: Vec<&(usize, usize)> = repairs.keys().collect();
    width_keys.sort();
    for key in width_keys {
        let text = &repairs[key];
        let Some(encoded) = encode_strict_text(text, encoding) else {
            source_fits = false;
            break;
        };
        let field_index = key.1;
        let next_width = source_widths
            .get(&field_index)
            .copied()
            .unwrap_or(0)
            .max(encoded.len());
        if next_width > 254 {
            source_fits = false;
            break;
        }
        source_widths.insert(field_index, next_width);
    }
    let mut new_record_length = 1usize
        + parsed
            .fields
            .iter()
            .map(|field| {
                if field.field_type == 'C' {
                    source_widths
                        .get(&field.index)
                        .copied()
                        .unwrap_or(field.length)
                } else {
                    field.length
                }
            })
            .sum::<usize>();
    if new_record_length > 65535 {
        source_fits = false;
    }
    let mut target_encoding = encoding.to_string();
    let mut widths = source_widths;
    if !source_fits {
        target_encoding = "UTF-8".to_string();
        widths = HashMap::new();
        for field in &character_fields {
            widths.insert(field.index, field.length);
        }
        let mut utf8_fits = true;
        'rows: for row in 0..parsed.record_count {
            let row_start = parsed.header_length + row * parsed.record_length;
            if bytes[row_start] == 0x2a {
                continue;
            }
            for field in &character_fields {
                let text: String = if let Some(repaired) = repairs.get(&(row, field.index)) {
                    repaired.clone()
                } else {
                    let raw = &bytes[row_start + field.offset..row_start + field.offset + field.length];
                    let end = trimmed_dbf_end(raw);
                    if end == 0 {
                        continue;
                    }
                    match decode_strict_text(&raw[..end], encoding) {
                        Some(decoded) => decoded,
                        None => {
                            utf8_fits = false;
                            break 'rows;
                        }
                    }
                };
                let Some(encoded) = encode_strict_text(&text, &target_encoding) else {
                    utf8_fits = false;
                    break 'rows;
                };
                let next_width = widths
                    .get(&field.index)
                    .copied()
                    .unwrap_or(field.length)
                    .max(encoded.len());
                if next_width > 254 {
                    utf8_fits = false;
                    break 'rows;
                }
                widths.insert(field.index, next_width);
            }
        }
        new_record_length = 1usize
            + parsed
                .fields
                .iter()
                .map(|field| {
                    if field.field_type == 'C' {
                        widths
                            .get(&field.index)
                            .copied()
                            .unwrap_or(field.length)
                    } else {
                        field.length
                    }
                })
                .sum::<usize>();
        if utf8_fits && new_record_length > 65535 {
            utf8_fits = false;
        }
        if !utf8_fits {
            let _ = fs::remove_dir_all(&output_directory);
            let message = "Mojibake repair for Shapefile DBF cannot be written losslessly without truncation because a repaired field exceeds the DBF width or record-size limit. Original values were kept and no truncated copy was written; source files are unchanged.".to_string();
            let fallback = merge_encoding_issues(
                plan_issue.as_ref(),
                "uncertain",
                repair.fields.clone(),
                repair
                    .samples
                    .iter()
                    .map(|sample| MojibakeIssueSample {
                        field: sample.field.clone(),
                        before: sample.before.clone(),
                    })
                    .collect(),
                message.clone(),
            );
            return Ok(StagedVectorResult {
                path: file_path.to_path_buf(),
                warnings: vec![message],
                repair: None,
                issue: Some(fallback),
            });
        }
    }

    let staged = match copy_staged_shapefile(
        &parent,
        &base_name,
        &input_extension,
        &output_directory,
        &dbf_path,
    ) {
        Ok(Some(staged)) => staged,
        Ok(None) => {
            let _ = fs::remove_dir_all(&output_directory);
            return Ok(original());
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&output_directory);
            return Err(error);
        }
    };
    let write_result = (|| -> Result<()> {
        let mut header = bytes[..parsed.header_length].to_vec();
        header[10..12].copy_from_slice(&(new_record_length as u16).to_le_bytes());
        header[29] = ldid_for_encoding(&target_encoding);
        if target_encoding != encoding {
            let mut used_names: HashSet<String> = HashSet::new();
            for field in &parsed.fields {
                let descriptor = &bytes[field.descriptor_offset..field.descriptor_offset + 11];
                if !descriptor.iter().any(|&byte| byte >= 0x80) {
                    used_names.insert(field.name.to_lowercase());
                }
            }
            for field in &parsed.fields {
                let descriptor = &bytes[field.descriptor_offset..field.descriptor_offset + 11];
                if !descriptor.iter().any(|&byte| byte >= 0x80) {
                    continue;
                }
                let alias = encode_dbf_descriptor_name(
                    &field.name,
                    &target_encoding,
                    &format!("field {}", field.index + 1),
                    &mut used_names,
                );
                for byte in &mut header[field.descriptor_offset..field.descriptor_offset + 11] {
                    *byte = 0;
                }
                header[field.descriptor_offset..field.descriptor_offset + 11].copy_from_slice(&alias);
            }
        }
        for field in &character_fields {
            let width = widths
                .get(&field.index)
                .copied()
                .unwrap_or(field.length);
            if width != field.length {
                header[field.descriptor_offset + 16] = width as u8;
            }
        }
        let mut records_out: Vec<u8> = Vec::with_capacity(parsed.record_count * new_record_length);
        for row in 0..parsed.record_count {
            let row_start = parsed.header_length + row * parsed.record_length;
            let original_row = &bytes[row_start..row_start + parsed.record_length];
            let mut next_row = vec![0x20u8; new_record_length];
            next_row[0] = original_row[0];
            let mut new_offset = 1usize;
            for field in &parsed.fields {
                let original_raw =
                    &original_row[field.offset..field.offset + field.length];
                let width = if field.field_type == 'C' {
                    widths.get(&field.index).copied().unwrap_or(field.length)
                } else {
                    field.length
                };
                if field.field_type != 'C' || original_row[0] == 0x2a {
                    let copied = original_raw.len().min(width);
                    next_row[new_offset..new_offset + copied]
                        .copy_from_slice(&original_raw[..copied]);
                } else {
                    let repaired = repairs.get(&(row, field.index));
                    if target_encoding == encoding && repaired.is_none() {
                        next_row[new_offset..new_offset + width]
                            .copy_from_slice(original_raw);
                    } else {
                        let text: String = if let Some(repaired) = repaired {
                            repaired.clone()
                        } else {
                            let end = trimmed_dbf_end(original_raw);
                            if end == 0 {
                                String::new()
                            } else {
                                decode_strict_text(&original_raw[..end], encoding).ok_or_else(|| {
                                    GisCoreError::InvalidArgument(
                                        "The staged DBF field could not be decoded again.".to_string(),
                                    )
                                })?
                            }
                        };
                        let encoded =
                            encode_strict_text(&text, &target_encoding).ok_or_else(|| {
                                GisCoreError::InvalidArgument(
                                    "The staged DBF field could not be rewritten within the widened field width.".to_string(),
                                )
                            })?;
                        if encoded.len() > width {
                            return Err(GisCoreError::InvalidArgument(
                                "The staged DBF field could not be rewritten within the widened field width.".to_string(),
                            ));
                        }
                        next_row[new_offset..new_offset + encoded.len()]
                            .copy_from_slice(&encoded);
                    }
                }
                new_offset += width;
            }
            records_out.extend_from_slice(&next_row);
        }
        let staged_dbf_path = output_directory.join(
            dbf_path
                .file_name()
                .ok_or_else(|| GisCoreError::InvalidArgument("DBF path has no file name.".to_string()))?,
        );
        let mut new_dbf = Vec::with_capacity(header.len() + records_out.len() + parsed.trailer.len());
        new_dbf.extend_from_slice(&header);
        new_dbf.extend_from_slice(&records_out);
        new_dbf.extend_from_slice(&parsed.trailer);
        fs::write(&staged_dbf_path, &new_dbf)?;
        fs::write(
            staged_cpg_path(&output_directory, &base_name),
            cpg_name_for_encoding(&target_encoding),
        )?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_dir_all(&output_directory);
        return Err(error);
    }
    Ok(StagedVectorResult {
        path: staged,
        warnings: build_repair_staging_warnings(
            Some(&repair),
            plan_issue.as_ref(),
            "Shapefile DBF",
        ),
        repair: Some(repair),
        issue: plan_issue,
    })
}

const PUNCTUATION_WARNING: &str = "MapInfo TAB field names contained unsupported ASCII characters; an isolated copy replaces punctuation with underscores and prefixes leading digits. The source files are unchanged.";

#[derive(Clone)]
struct TabFieldParts {
    indent: String,
    raw_name: String,
    type_word: String,
    type_and_terminator: String,
    char_width: Option<usize>,
}

#[derive(Clone)]
struct ParsedTabField {
    line_index: usize,
    indent: String,
    raw_name: String,
    type_word: String,
    type_and_terminator: String,
    char_width: Option<usize>,
}

fn tab_type_keywords() -> [&'static str; 11] {
    [
        "Char", "Integer", "SmallInt", "LargeInt", "Decimal", "Float", "DateTime", "Date", "Time",
        "Logical", "Blob",
    ]
}

fn match_tab_type_keyword_at(content: &str, position: usize) -> Option<String> {
    let bytes = content.as_bytes();
    for keyword in tab_type_keywords() {
        let end = position + keyword.len();
        if end <= bytes.len()
            && content[position..end].eq_ignore_ascii_case(keyword)
            && (end == bytes.len()
                || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_'))
        {
            return Some(content[position..end].to_string());
        }
    }
    None
}

fn extract_char_width(type_and_terminator: &str) -> Option<usize> {
    let bytes = type_and_terminator.as_bytes();
    let characters: Vec<char> = type_and_terminator.chars().collect();
    let keyword: Vec<char> = "char".chars().collect();
    let mut index = 0usize;
    while index + keyword.len() <= characters.len() {
        let matches = keyword
            .iter()
            .enumerate()
            .all(|(offset, expected)| characters[index + offset].eq_ignore_ascii_case(expected));
        let before_boundary = index == 0
            || !(characters[index - 1].is_ascii_alphanumeric() || characters[index - 1] == '_');
        let after = index + keyword.len();
        let after_boundary = after >= characters.len()
            || !(characters[after].is_ascii_alphanumeric() || characters[after] == '_');
        if matches && before_boundary && after_boundary {
            let mut cursor = after;
            while cursor < characters.len() && characters[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor < characters.len() && characters[cursor] == '(' {
                cursor += 1;
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                let start = cursor;
                while cursor < characters.len() && characters[cursor].is_ascii_digit() {
                    cursor += 1;
                }
                if cursor > start {
                    let digits: String = characters[start..cursor].iter().collect();
                    if let Ok(width) = digits.parse::<usize>() {
                        return Some(width);
                    }
                }
            }
        }
        index += 1;
    }
    let _ = bytes;
    None
}

fn parse_tab_field_content(content: &str) -> Option<TabFieldParts> {
    let trimmed_end = content.trim_end_matches([' ', '\t']);
    if !trimmed_end.ends_with(';') {
        return None;
    }
    let indent_len = content.len() - content.trim_start_matches([' ', '\t']).len();
    let indent = content[..indent_len].to_string();
    let bytes = content.as_bytes();
    for position in indent_len..bytes.len() {
        if bytes[position] != b' ' && bytes[position] != b'\t' {
            continue;
        }
        let mut cursor = position;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            continue;
        }
        if let Some(type_word) = match_tab_type_keyword_at(content, cursor) {
            let raw_name = content[indent_len..position].to_string();
            let type_and_terminator = content[position..].to_string();
            let char_width = if type_word.eq_ignore_ascii_case("char") {
                extract_char_width(&type_and_terminator)
            } else {
                None
            };
            return Some(TabFieldParts {
                indent,
                raw_name,
                type_word,
                type_and_terminator,
                char_width,
            });
        }
    }
    None
}

fn parse_tab_field_lines(lines: &[TextLine]) -> Vec<ParsedTabField> {
    let mut fields = Vec::new();
    for (line_index, line) in lines.iter().enumerate() {
        if let Some(parts) = parse_tab_field_content(&line.content) {
            fields.push(ParsedTabField {
                line_index,
                indent: parts.indent,
                raw_name: parts.raw_name,
                type_word: parts.type_word,
                type_and_terminator: parts.type_and_terminator,
                char_width: parts.char_width,
            });
        }
    }
    fields
}

fn replace_char_width_in_type(type_text: &str, width: usize) -> String {
    let characters: Vec<char> = type_text.chars().collect();
    let keyword: Vec<char> = "char".chars().collect();
    let mut index = 0usize;
    while index + keyword.len() <= characters.len() {
        let matches = keyword
            .iter()
            .enumerate()
            .all(|(offset, expected)| characters[index + offset].eq_ignore_ascii_case(expected));
        let before_boundary = index == 0
            || !(characters[index - 1].is_ascii_alphanumeric() || characters[index - 1] == '_');
        let after = index + keyword.len();
        let after_boundary = after >= characters.len()
            || !(characters[after].is_ascii_alphanumeric() || characters[after] == '_');
        if matches && before_boundary && after_boundary {
            let mut cursor = after;
            while cursor < characters.len() && characters[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor < characters.len() && characters[cursor] == '(' {
                cursor += 1;
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                let digit_start = cursor;
                while cursor < characters.len() && characters[cursor].is_ascii_digit() {
                    cursor += 1;
                }
                if cursor > digit_start {
                    let mut output: String = characters[..digit_start].iter().collect();
                    output.push_str(&width.to_string());
                    output.extend(characters[cursor..].iter());
                    return output;
                }
            }
        }
        index += 1;
    }
    type_text.to_string()
}

fn is_tab_charset_line(content: &str) -> bool {
    let trimmed = content.trim_start_matches([' ', '\t']);
    if trimmed.len() < 8 || !trimmed[..8].eq_ignore_ascii_case("!charset") {
        return false;
    }
    if trimmed.len() == 8 {
        return true;
    }
    let next = trimmed.as_bytes()[8];
    !(next.is_ascii_alphanumeric() || next == b'_')
}

fn tab_charset_line_prefix(content: &str) -> Option<String> {
    let indent_len = content.len() - content.trim_start_matches([' ', '\t']).len();
    let bytes = content.as_bytes();
    if indent_len + 8 > bytes.len() {
        return None;
    }
    if !content[indent_len..indent_len + 8].eq_ignore_ascii_case("!charset") {
        return None;
    }
    let mut cursor = indent_len + 8;
    let whitespace_start = cursor;
    while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
        cursor += 1;
    }
    if cursor == whitespace_start {
        return None;
    }
    Some(content[..cursor].to_string())
}

fn is_tab_version_line(content: &str) -> bool {
    let trimmed = content.trim_start_matches([' ', '\t']);
    trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("!version")
}

fn parse_tab_version_line(content: &str) -> Option<(usize, usize)> {
    let indent_len = content.len() - content.trim_start_matches([' ', '\t']).len();
    let bytes = content.as_bytes();
    if indent_len + 8 > bytes.len() {
        return None;
    }
    if !content[indent_len..indent_len + 8].eq_ignore_ascii_case("!version") {
        return None;
    }
    let mut cursor = indent_len + 8;
    let ws_start = cursor;
    while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
        cursor += 1;
    }
    if cursor == ws_start {
        return None;
    }
    let digits_start = cursor;
    while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
        cursor += 1;
    }
    if cursor == digits_start {
        return None;
    }
    Some((digits_start, cursor))
}

fn replace_tab_charset_quotes(text: &str, charset: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let keyword: Vec<char> = "charset".chars().collect();
    let mut output = String::new();
    let mut index = 0usize;
    while index < characters.len() {
        let boundary = index == 0
            || !(characters[index - 1].is_ascii_alphanumeric() || characters[index - 1] == '_');
        if boundary && index + keyword.len() <= characters.len() {
            let matches = keyword
                .iter()
                .enumerate()
                .all(|(offset, expected)| {
                    characters[index + offset].eq_ignore_ascii_case(expected)
                });
            if matches {
                let mut cursor = index + keyword.len();
                let ws_start = cursor;
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                if cursor > ws_start
                    && cursor < characters.len()
                    && characters[cursor] == '"'
                {
                    let mut close = cursor + 1;
                    while close < characters.len() && characters[close] != '"' {
                        close += 1;
                    }
                    if close < characters.len() {
                        output.extend(characters[index..=cursor].iter());
                        output.push_str(charset);
                        output.push('"');
                        index = close + 1;
                        continue;
                    }
                }
            }
        }
        output.push(characters[index]);
        index += 1;
    }
    output
}

fn rewrite_tab_charset(text: &str, charset: &str, is_utf8: bool) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut current = replace_tab_charset_quotes(text, charset);
    let had_charset_line = split_text_lines(&current)
        .iter()
        .any(|line| is_tab_charset_line(&line.content));
    if had_charset_line {
        let mut lines = split_text_lines(&current);
        for line in &mut lines {
            if let Some(prefix) = tab_charset_line_prefix(&line.content) {
                line.content = format!("{prefix}{charset}");
                break;
            }
        }
        current = join_text_lines(&lines);
    }
    if !had_charset_line {
        let mut lines = split_text_lines(&current);
        if let Some(position) = lines
            .iter()
            .position(|line| is_tab_version_line(&line.content))
        {
            lines.insert(
                position + 1,
                TextLine {
                    content: format!("!charset {charset}"),
                    ending: eol.to_string(),
                },
            );
        } else {
            let mut next_lines = vec![TextLine {
                content: format!("!charset {charset}"),
                ending: eol.to_string(),
            }];
            next_lines.extend(lines);
            lines = next_lines;
        }
        current = join_text_lines(&lines);
    }
    if is_utf8 {
        let mut lines = split_text_lines(&current);
        let mut found_version = false;
        for line in &mut lines {
            if let Some((digits_start, digits_end)) = parse_tab_version_line(&line.content) {
                found_version = true;
                let current_version: u32 = line.content[digits_start..digits_end]
                    .parse()
                    .unwrap_or(0);
                let next_version = current_version.max(1520);
                if next_version != current_version {
                    line.content = format!(
                        "{}{}{}",
                        &line.content[..digits_start],
                        next_version,
                        &line.content[digits_end..]
                    );
                }
                break;
            }
        }
        if !found_version {
            if let Some(position) = lines
                .iter()
                .position(|line| is_tab_charset_line(&line.content))
            {
                lines.insert(
                    position,
                    TextLine {
                        content: "!version 1520".to_string(),
                        ending: eol.to_string(),
                    },
                );
            } else {
                lines.insert(
                    0,
                    TextLine {
                        content: "!version 1520".to_string(),
                        ending: eol.to_string(),
                    },
                );
            }
        }
        current = join_text_lines(&lines);
    }
    current
}

fn normalize_map_info_field_names(header: &[u8], encoding: Option<&str>) -> (Vec<u8>, bool) {
    let text = latin1_string(header);
    let lines = split_text_lines(&text);
    let mut output_lines: Vec<TextLine> = Vec::new();
    let mut used_names: HashSet<String> = HashSet::new();
    let mut changed = false;
    for line in lines {
        if let Some(parts) = parse_tab_field_content(&line.content) {
            let original_name = parts.raw_name.clone();
            let mut name = original_name.clone();
            if encoding == Some("UTF-8")
                && original_name.chars().any(|character| (character as u32) >= 0x80)
            {
                let raw_bytes = string_to_latin1_bytes(&original_name);
                if std::str::from_utf8(&raw_bytes).is_err() {
                    name = raw_bytes
                        .iter()
                        .map(|&byte| {
                            if (0x20..=0x7e).contains(&byte) {
                                byte as char
                            } else {
                                '_'
                            }
                        })
                        .collect();
                }
            }
            name = name
                .chars()
                .map(|character| {
                    let code = character as u32;
                    if (0x20..=0x3f).contains(&code) {
                        if character.is_ascii_alphanumeric() || character == '_' {
                            character
                        } else {
                            '_'
                        }
                    } else {
                        character
                    }
                })
                .collect();
            if name
                .chars()
                .next()
                .map(|character| character.is_ascii_digit())
                .unwrap_or(false)
            {
                name = format!("_{name}");
            }
            if name.is_empty() {
                name = "_field".to_string();
            }
            let base_name = name.clone();
            let mut suffix = 2u32;
            while used_names.contains(&name.to_lowercase()) {
                name = format!("{base_name}_{suffix}");
                suffix += 1;
            }
            used_names.insert(name.to_lowercase());
            if name != original_name {
                changed = true;
            }
            let content = format!("{}{}{}", parts.indent, name, parts.type_and_terminator);
            output_lines.push(TextLine {
                content,
                ending: line.ending,
            });
        } else {
            output_lines.push(line);
        }
    }
    if changed {
        (
            string_to_latin1_bytes(&join_text_lines(&output_lines)),
            true,
        )
    } else {
        (header.to_vec(), false)
    }
}

fn replace_map_info_field_names(header: &str, names: &[String]) -> String {
    let lines = split_text_lines(header);
    let mut output_lines: Vec<TextLine> = Vec::new();
    let mut index = 0usize;
    for line in lines {
        if let Some(parts) = parse_tab_field_content(&line.content) {
            let replacement = names.get(index).cloned();
            index += 1;
            let original_is_ascii = parts
                .raw_name
                .chars()
                .all(|character| (0x20..=0x7e).contains(&(character as u32)));
            if let Some(replacement) = replacement {
                if !original_is_ascii {
                    output_lines.push(TextLine {
                        content: format!(
                            "{}{}{}",
                            parts.indent, replacement, parts.type_and_terminator
                        ),
                        ending: line.ending,
                    });
                    continue;
                }
            }
            output_lines.push(line);
        } else {
            output_lines.push(line);
        }
    }
    join_text_lines(&output_lines)
}

fn map_info_field_names_from_dat(bytes: &[u8], count: usize) -> Vec<String> {
    let mut names = Vec::new();
    for index in 0..count {
        let offset = 32 + index * 32;
        if offset + 32 > bytes.len() {
            break;
        }
        let descriptor = &bytes[offset..offset + 32];
        let Some(terminator) = descriptor.iter().position(|&byte| byte == 0) else {
            break;
        };
        if terminator < 1 {
            break;
        }
        let name = latin1_string(&descriptor[..terminator]);
        if name
            .chars()
            .any(|character| (character as u32) <= 0x1f || character == '"' || character == ';')
        {
            break;
        }
        names.push(name);
    }
    names
}

#[derive(Clone)]
struct ParsedTabDat {
    field_widths: Vec<usize>,
    records_start: usize,
    record_width: usize,
    record_count: usize,
    trailer: Vec<u8>,
}

fn parse_tab_dat(bytes: &[u8], field_count: usize) -> Option<ParsedTabDat> {
    let header_length = 32 + field_count * 32 + 1;
    if bytes.len() < header_length {
        return None;
    }
    if bytes[header_length - 1] != 0x0d {
        return None;
    }
    let mut field_widths = Vec::with_capacity(field_count);
    for index in 0..field_count {
        // Byte 16 stores the field's stored width; byte 17 carries Decimal scale.
        let width = bytes[32 + index * 32 + 16] as usize;
        if width < 1 {
            return None;
        }
        field_widths.push(width);
    }
    let record_width = 1 + field_widths.iter().sum::<usize>();
    if record_width < 2 || record_width > 65535 {
        return None;
    }
    let remaining = bytes.len() - header_length;
    let (record_count, trailer) = if remaining == 0 {
        (0, Vec::new())
    } else if remaining % record_width == 0 {
        (remaining / record_width, Vec::new())
    } else if remaining >= 1
        && bytes[bytes.len() - 1] == 0x1a
        && (remaining - 1) % record_width == 0
    {
        (
            (remaining - 1) / record_width,
            vec![0x1a],
        )
    } else {
        return None;
    };
    Some(ParsedTabDat {
        field_widths,
        records_start: header_length,
        record_width,
        record_count,
        trailer,
    })
}

fn recover_tab_dat_for_fallback(
    bytes: &[u8],
    field_count: usize,
    tab_fields: &[ParsedTabField],
) -> Option<ParsedTabDat> {
    if field_count == 0 || field_count > 256 || tab_fields.len() != field_count {
        return None;
    }
    let header_length = 32 + field_count * 32 + 1;
    if bytes.len() < header_length || bytes[header_length - 1] != 0x0d {
        return None;
    }
    let mut field_widths = Vec::with_capacity(field_count);
    for index in 0..field_count {
        // Byte 16 stores the field's stored width; byte 17 carries Decimal scale.
        let width = bytes[32 + index * 32 + 16] as usize;
        if width < 1 {
            return None;
        }
        field_widths.push(width);
    }
    let record_width = 1 + field_widths.iter().sum::<usize>();
    if record_width < 2 || record_width > 65535 {
        return None;
    }
    let remaining = bytes.len() - header_length;
    let mut usable = remaining;
    if remaining > 0
        && bytes[bytes.len() - 1] == 0x1a
        && (remaining - 1) % record_width == 0
    {
        usable = remaining - 1;
    }
    Some(ParsedTabDat {
        field_widths,
        records_start: header_length,
        record_width,
        record_count: usable / record_width,
        trailer: if usable < remaining {
            bytes[bytes.len() - (remaining - usable)..].to_vec()
        } else {
            Vec::new()
        },
    })
}

fn trimmed_tab_value_end(bytes: &[u8], offset: usize, width: usize) -> usize {
    let mut end = offset + width;
    while end > offset && bytes[end - 1] == 0 {
        end -= 1;
    }
    end
}

fn tab_companion_entries(file_path: &Path) -> Result<(PathBuf, Vec<String>)> {
    let source_directory = file_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let base_name = file_path
        .file_stem()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let prefix = format!("{base_name}.");
    let suffix_set = [".tab", ".dat", ".map", ".id", ".ind"];
    let mut entries = Vec::new();
    for entry in fs::read_dir(&source_directory)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        if lower.starts_with(&prefix) {
            let suffix = &lower[prefix.len() - 1..];
            if suffix_set.contains(&suffix) {
                entries.push(name);
            }
        }
    }
    Ok((source_directory, entries))
}

fn copy_companions(
    source_directory: &Path,
    entries: &[String],
    output_directory: &Path,
) -> Result<()> {
    fs::create_dir_all(output_directory)?;
    for entry in entries {
        fs::copy(
            source_directory.join(entry),
            output_directory.join(entry),
        )?;
    }
    Ok(())
}

fn parse_tab_fields_count(header_text: &str) -> usize {
    for line in header_text.split('\n') {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("fields") {
            let after = &trimmed[6..];
            if after.starts_with([' ', '\t']) {
                let digits: String = after
                    .trim_start_matches([' ', '\t'])
                    .chars()
                    .take_while(|character| character.is_ascii_digit())
                    .collect();
                if let Ok(value) = digits.parse::<usize>() {
                    return value;
                }
            }
        }
    }
    0
}

fn stage_header_only(
    source_directory: &Path,
    entries: &[String],
    tab_entry: &str,
    output_directory: &Path,
    header: &[u8],
    target_encoding: &str,
    charset: &str,
    warnings: Vec<String>,
) -> Result<StagedVectorResult> {
    copy_companions(source_directory, entries, output_directory)?;
    let tab_path = output_directory.join(tab_entry);
    let rewritten = rewrite_tab_charset(
        &latin1_string(header),
        charset,
        target_encoding == "UTF-8",
    );
    fs::write(&tab_path, string_to_latin1_bytes(&rewritten))?;
    Ok(StagedVectorResult {
        path: tab_path,
        warnings,
        repair: None,
        issue: None,
    })
}

fn stage_repaired_mapinfo_tab(
    file_path: &Path,
    output_directory: &Path,
    encoding: Option<&str>,
) -> Result<StagedVectorResult> {
    let original_header = fs::read(file_path)?;
    let (source_directory, entries) = tab_companion_entries(file_path)?;
    let tab_entry = entries
        .iter()
        .find(|entry| entry.to_lowercase().ends_with(".tab"))
        .cloned()
        .ok_or_else(|| GisCoreError::InvalidArgument("MapInfo TAB header was not found.".to_string()))?;
    let dat_entry = entries
        .iter()
        .find(|entry| entry.to_lowercase().ends_with(".dat"))
        .cloned();
    let dat_bytes = dat_entry
        .as_ref()
        .and_then(|entry| fs::read(source_directory.join(entry)).ok());
    let original_header_text = latin1_string(&original_header);
    let field_count = parse_tab_fields_count(&original_header_text);
    let mut header_for_rewrite = original_header.clone();
    if let Some(encoding) = encoding {
        if mapinfo_charset_for_encoding(encoding).is_some() {
            if let (Some(_), Some(dat)) = (&dat_entry, dat_bytes.as_ref()) {
                if field_count > 0 && field_count <= 256 {
                    let names =
                        map_info_field_names_from_dat(&dat[..dat.len().min(4096)], field_count);
                    if names.len() == field_count {
                        let mut joined: Vec<u8> = Vec::new();
                        for (index, name) in names.iter().enumerate() {
                            if index > 0 {
                                joined.push(b' ');
                            }
                            joined.extend_from_slice(&string_to_latin1_bytes(name));
                        }
                        if decode_strict_text(&joined, encoding).is_some() {
                            header_for_rewrite = string_to_latin1_bytes(&replace_map_info_field_names(
                                &original_header_text,
                                &names,
                            ));
                        }
                    }
                }
            }
        }
    }

    let original = || StagedVectorResult {
        path: file_path.to_path_buf(),
        warnings: Vec::new(),
        repair: None,
        issue: None,
    };

    let Some(encoding) = encoding else {
        let (normalized_header, changed) =
            normalize_map_info_field_names(&header_for_rewrite, None);
        if !changed {
            return Ok(original());
        }
        copy_companions(&source_directory, &entries, output_directory)?;
        let tab_path = output_directory.join(&tab_entry);
        fs::write(&tab_path, &normalized_header)?;
        return Ok(StagedVectorResult {
            path: tab_path,
            warnings: vec![PUNCTUATION_WARNING.to_string()],
            repair: None,
            issue: None,
        });
    };

    let Some(source_charset) = mapinfo_charset_for_encoding(encoding) else {
        return Err(GisCoreError::InvalidArgument(format!(
            "MapInfo TAB cannot apply the {encoding} encoding override."
        )));
    };

    let header_lines = split_text_lines(&latin1_string(&header_for_rewrite));
    let tab_fields = parse_tab_field_lines(&header_lines);
    let mut parsed_dat: Option<ParsedTabDat> = None;
    let mut parsed_candidate: Option<ParsedTabDat> = None;
    if field_count > 0 && field_count <= 256 && dat_bytes.is_some() && tab_fields.len() == field_count
    {
        if let Some(dat) = dat_bytes.as_ref() {
            if let Some(candidate) = parse_tab_dat(dat, field_count) {
                let mut compatible = true;
                for index in 0..field_count {
                    let field_line = &tab_fields[index];
                    if field_line.type_word.eq_ignore_ascii_case("char")
                        && field_line.char_width != Some(candidate.field_widths[index])
                    {
                        compatible = false;
                        break;
                    }
                }
                if compatible {
                    parsed_dat = Some(candidate.clone());
                }
                parsed_candidate = Some(candidate);
            }
        }
    }
    let mut char_field_indexes: HashSet<usize> = HashSet::new();
    for index in 0..field_count {
        if tab_fields
            .get(index)
            .map(|field| field.type_word.eq_ignore_ascii_case("char"))
            .unwrap_or(false)
        {
            char_field_indexes.insert(index);
        }
    }
    let fallback_field_name = |index: usize| format!("field {}", index + 1);

    if parsed_dat.is_none() || dat_bytes.is_none() {
        let (normalized_header, normalized_changed) =
            normalize_map_info_field_names(&header_for_rewrite, Some(encoding));
        let mut warnings: Vec<String> = Vec::new();
        if let Some(_) = &dat_entry {
            let message = match (&dat_bytes, &parsed_candidate) {
                (Some(_), Some(_)) => "The MapInfo TAB .dat file does not match the .tab field schema; attribute values were not scanned for encoding repair and the isolated copy was not fully validated. Source files are unchanged.",
                (Some(_), None) => "The MapInfo TAB .dat file could not be parsed; attribute values were not scanned for encoding repair and the isolated copy was not fully validated. Source files are unchanged.",
                (None, _) => "The MapInfo TAB .dat file could not be read; attribute values were not scanned for encoding repair and the isolated copy was not fully validated. Source files are unchanged.",
            };
            warnings.push(message.to_string());
        }
        let mut fallback_issue: Option<EncodingIssue> = None;
        let fallback_dat = parsed_candidate.clone().or_else(|| {
            dat_bytes
                .as_ref()
                .and_then(|dat| recover_tab_dat_for_fallback(dat, field_count, &tab_fields))
        });
        if let (Some(fallback_dat), Some(dat)) = (fallback_dat, dat_bytes.as_ref()) {
            let mut fallback_samples: Vec<(Option<String>, String)> = Vec::new();
            for row in 0..fallback_dat.record_count {
                let record_start = fallback_dat.records_start + row * fallback_dat.record_width;
                if record_start >= dat.len() || dat[record_start] == 0x2a {
                    continue;
                }
                let mut field_offset = record_start + 1;
                for index in 0..field_count {
                    let width = fallback_dat.field_widths[index];
                    if char_field_indexes.contains(&index) {
                        let end = trimmed_tab_value_end(dat, field_offset, width);
                        if end > field_offset && end <= dat.len() {
                            let raw_value = &dat[field_offset..end];
                            let field = Some(fallback_field_name(index));
                            match decode_strict_text(raw_value, encoding) {
                                None => fallback_samples.push((
                                    field,
                                    undecodable_text_sample(raw_value, encoding),
                                )),
                                Some(decoded) => {
                                    let finding = analyze_text_mojibake(&decoded);
                                    if finding.status != MojibakeStatus::Clean {
                                        fallback_samples.push((field, decoded));
                                    }
                                }
                            }
                        }
                    }
                    field_offset += width;
                }
            }
            let (fallback_repair, fallback_plan_issue) =
                plan_encoding_repair_optional(&fallback_samples, None);
            fallback_issue = fallback_plan_issue;
            if let Some(issue) = &fallback_issue {
                warnings.extend(build_repair_staging_warnings(
                    None,
                    Some(issue),
                    "MapInfo TAB",
                ));
            } else if fallback_repair.is_some() {
                warnings.push("MapInfo TAB attribute values contain mojibake that was not repaired because the .dat file could not be rewritten losslessly; source files are unchanged.".to_string());
            }
        }
        if normalized_changed {
            warnings.push(PUNCTUATION_WARNING.to_string());
        }
        let staged = stage_header_only(
            &source_directory,
            &entries,
            &tab_entry,
            output_directory,
            &normalized_header,
            encoding,
            source_charset,
            warnings,
        )?;
        return Ok(StagedVectorResult {
            path: staged.path,
            warnings: staged.warnings,
            repair: None,
            issue: fallback_issue,
        });
    }

    let parsed_dat = parsed_dat.unwrap();
    let dat = dat_bytes.unwrap();
    let mut samples: Vec<(Option<String>, String)> = Vec::new();
    let mut field_name_repairs: HashMap<usize, String> = HashMap::new();
    let mut decoded_field_names: Vec<Option<String>> = vec![None; field_count];
    for index in 0..field_count {
        let field_line = &tab_fields[index];
        let raw_name = string_to_latin1_bytes(&field_line.raw_name);
        let decoded = decode_strict_text(&raw_name, encoding);
        decoded_field_names[index] = decoded.clone();
        let Some(decoded) = decoded else {
            samples.push((
                Some("field name".to_string()),
                undecodable_text_sample(&raw_name, encoding),
            ));
            continue;
        };
        if decoded.is_empty() {
            continue;
        }
        let finding = analyze_text_mojibake(&decoded);
        if finding.status == MojibakeStatus::Repaired {
            if let Some(repaired) = finding.repaired_text {
                field_name_repairs.insert(index, repaired);
                samples.push((Some("field name".to_string()), decoded));
            }
        } else if matches!(
            finding.status,
            MojibakeStatus::Uncertain | MojibakeStatus::Irrecoverable
        ) {
            samples.push((Some("field name".to_string()), decoded));
        }
    }
    let mut data_repairs: HashMap<(usize, usize), String> = HashMap::new();
    for row in 0..parsed_dat.record_count {
        let record_start = parsed_dat.records_start + row * parsed_dat.record_width;
        if record_start >= dat.len() || dat[record_start] == 0x2a {
            continue;
        }
        let mut field_offset = record_start + 1;
        for index in 0..field_count {
            let width = parsed_dat.field_widths[index];
            if char_field_indexes.contains(&index) {
                let end = trimmed_tab_value_end(&dat, field_offset, width);
                if end > field_offset && end <= dat.len() {
                    let field = decoded_field_names[index]
                        .clone()
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| format!("field {}", index + 1));
                    let raw_value = &dat[field_offset..end];
                    match decode_strict_text(raw_value, encoding) {
                        None => samples.push((
                            Some(field),
                            undecodable_text_sample(raw_value, encoding),
                        )),
                        Some(decoded) if !decoded.is_empty() => {
                            let finding = analyze_text_mojibake(&decoded);
                            if finding.status == MojibakeStatus::Repaired {
                                if let Some(repaired) = finding.repaired_text {
                                    data_repairs.insert((row, index), repaired);
                                    samples.push((Some(field), decoded));
                                }
                            } else if matches!(
                                finding.status,
                                MojibakeStatus::Uncertain | MojibakeStatus::Irrecoverable
                            ) {
                                samples.push((Some(field), decoded));
                            }
                        }
                        _ => {}
                    }
                }
            }
            field_offset += width;
        }
    }
    let (plan_repair, plan_issue) = plan_encoding_repair_optional(&samples, None);
    if plan_repair.is_none() && plan_issue.is_none() {
        let (normalized_header, changed) =
            normalize_map_info_field_names(&header_for_rewrite, Some(encoding));
        let warnings = if changed {
            vec![PUNCTUATION_WARNING.to_string()]
        } else {
            Vec::new()
        };
        return stage_header_only(
            &source_directory,
            &entries,
            &tab_entry,
            output_directory,
            &normalized_header,
            encoding,
            source_charset,
            warnings,
        );
    }
    if plan_repair.is_none() {
        let (normalized_header, changed) =
            normalize_map_info_field_names(&header_for_rewrite, Some(encoding));
        let mut warnings = build_repair_staging_warnings(
            None,
            plan_issue.as_ref(),
            "MapInfo TAB",
        );
        if changed {
            warnings.push(PUNCTUATION_WARNING.to_string());
        }
        let staged = stage_header_only(
            &source_directory,
            &entries,
            &tab_entry,
            output_directory,
            &normalized_header,
            encoding,
            source_charset,
            warnings,
        )?;
        return Ok(StagedVectorResult {
            path: staged.path,
            warnings: staged.warnings,
            repair: None,
            issue: plan_issue,
        });
    }
    let repair = plan_repair.unwrap();
    let compute_target = |target_encoding: &str| -> Option<(Vec<usize>, Vec<Option<String>>)> {
        let mut widths = parsed_dat.field_widths.clone();
        if target_encoding == encoding {
            for ((_row, field_index), text) in &data_repairs {
                let encoded = encode_strict_text(text, target_encoding)?;
                let next_width = widths[*field_index].max(encoded.len());
                if next_width > 254 {
                    return None;
                }
                widths[*field_index] = next_width;
            }
        } else {
            for row in 0..parsed_dat.record_count {
                let record_start = parsed_dat.records_start + row * parsed_dat.record_width;
                if record_start >= dat.len() || dat[record_start] == 0x2a {
                    continue;
                }
                let mut field_offset = record_start + 1;
                for index in 0..field_count {
                    let width = parsed_dat.field_widths[index];
                    if char_field_indexes.contains(&index) {
                        let repaired = data_repairs.get(&(row, index));
                        let text: String = if let Some(repaired) = repaired {
                            repaired.clone()
                        } else {
                            let end = trimmed_tab_value_end(&dat, field_offset, width);
                            if end == field_offset {
                                String::new()
                            } else {
                                decode_strict_text(&dat[field_offset..end], encoding)?
                            }
                        };
                        let encoded = encode_strict_text(&text, target_encoding)?;
                        let next_width = widths[index].max(encoded.len());
                        if next_width > 254 {
                            return None;
                        }
                        widths[index] = next_width;
                    }
                    field_offset += width;
                }
            }
        }
        let mut encoded_names: Vec<Option<String>> = vec![None; field_count];
        for index in 0..field_count {
            if let Some(repaired) = field_name_repairs.get(&index) {
                let encoded = encode_strict_text(repaired, target_encoding)?;
                encoded_names[index] = Some(latin1_string(&encoded));
            } else if target_encoding != encoding {
                if let Some(Some(decoded)) = decoded_field_names.get(index) {
                    let encoded = encode_strict_text(decoded, target_encoding)?;
                    encoded_names[index] = Some(latin1_string(&encoded));
                }
            }
        }
        let new_record_width = 1 + widths.iter().sum::<usize>();
        if new_record_width > 65535 {
            return None;
        }
        Some((widths, encoded_names))
    };
    let mut target_encoding = encoding.to_string();
    let mut target_plan = compute_target(&target_encoding);
    if target_plan.is_none() && encoding != "UTF-8" {
        target_encoding = "UTF-8".to_string();
        target_plan = compute_target(&target_encoding);
    }
    let Some((new_widths, encoded_names)) = target_plan else {
        let message = "Mojibake repair for MapInfo TAB cannot be written losslessly without truncation because a repaired field cannot be encoded or exceeds the MapInfo field width or record-size limit. Original values were kept and no truncated copy was written; source files are unchanged.".to_string();
        let fallback = merge_encoding_issues(
            plan_issue.as_ref(),
            "uncertain",
            repair.fields.clone(),
            repair
                .samples
                .iter()
                .map(|sample| MojibakeIssueSample {
                    field: sample.field.clone(),
                    before: sample.before.clone(),
                })
                .collect(),
            message.clone(),
        );
        return Ok(StagedVectorResult {
            path: file_path.to_path_buf(),
            warnings: vec![message],
            repair: None,
            issue: Some(fallback),
        });
    };
    let old_widths = parsed_dat.field_widths.clone();
    let new_record_width = 1 + new_widths.iter().sum::<usize>();
    let mut header_and_descriptors =
        dat[..parsed_dat.records_start.min(dat.len())].to_vec();
    if header_and_descriptors.len() >= 12 {
        header_and_descriptors[10..12]
            .copy_from_slice(&(new_record_width as u16).to_le_bytes());
    }
    for index in 0..field_count {
        if new_widths[index] != old_widths[index] {
            let offset = 32 + index * 32 + 16;
            if offset + 2 <= header_and_descriptors.len() {
                // MapInfo DAT field descriptor byte 16 holds the 1-byte stored
                // width and byte 17 the decimal scale (0 for Char); bytes 18-19
                // are reserved. Write only the width byte and zero the scale,
                // preserving the reserved bytes instead of a 4-byte overwrite.
                header_and_descriptors[offset] = new_widths[index] as u8;
                header_and_descriptors[offset + 1] = 0;
            }
        }
    }
    let mut records_out: Vec<u8> =
        Vec::with_capacity(parsed_dat.record_count * new_record_width);
    for row in 0..parsed_dat.record_count {
        let record_start = parsed_dat.records_start + row * parsed_dat.record_width;
        let flag = if record_start < dat.len() {
            dat[record_start]
        } else {
            0x20
        };
        let mut new_record = vec![0u8; new_record_width];
        new_record[0] = flag;
        let mut old_offset = record_start + 1;
        let mut new_offset = 1usize;
        for index in 0..field_count {
            let old_width = old_widths[index];
            let new_width = new_widths[index];
            if old_offset + old_width > dat.len() {
                break;
            }
            let original_raw = &dat[old_offset..old_offset + old_width];
            if !char_field_indexes.contains(&index) {
                let copied = original_raw.len().min(new_width);
                new_record[new_offset..new_offset + copied]
                    .copy_from_slice(&original_raw[..copied]);
            } else if flag == 0x2a {
                let copied = old_width.min(new_width);
                new_record[new_offset..new_offset + copied]
                    .copy_from_slice(&original_raw[..copied]);
            } else if let Some(repaired) = data_repairs.get(&(row, index)) {
                let encoded = encode_strict_text(repaired, &target_encoding).ok_or_else(|| {
                    GisCoreError::InvalidArgument(
                        "The staged MapInfo TAB value could not be rewritten within the widened field width.".to_string(),
                    )
                })?;
                if encoded.len() > new_width {
                    return Err(GisCoreError::InvalidArgument(
                        "The staged MapInfo TAB value could not be rewritten within the widened field width.".to_string(),
                    ));
                }
                new_record[new_offset..new_offset + encoded.len()]
                    .copy_from_slice(&encoded);
            } else if target_encoding == encoding {
                new_record[new_offset..new_offset + old_width]
                    .copy_from_slice(original_raw);
            } else {
                let end = trimmed_tab_value_end(&dat, old_offset, old_width);
                let text = if end == old_offset {
                    String::new()
                } else {
                    decode_strict_text(&dat[old_offset..end], encoding).ok_or_else(|| {
                        GisCoreError::InvalidArgument(
                            "The staged MapInfo TAB value could not be decoded again.".to_string(),
                        )
                    })?
                };
                let encoded = encode_strict_text(&text, &target_encoding).ok_or_else(|| {
                    GisCoreError::InvalidArgument(
                        "The staged MapInfo TAB value could not be rewritten within the widened field width.".to_string(),
                    )
                })?;
                if encoded.len() > new_width {
                    return Err(GisCoreError::InvalidArgument(
                        "The staged MapInfo TAB value could not be rewritten within the widened field width.".to_string(),
                    ));
                }
                new_record[new_offset..new_offset + encoded.len()]
                    .copy_from_slice(&encoded);
            }
            old_offset += old_width;
            new_offset += new_width;
        }
        records_out.extend_from_slice(&new_record);
    }
    let mut new_dat = Vec::with_capacity(
        header_and_descriptors.len() + records_out.len() + parsed_dat.trailer.len(),
    );
    new_dat.extend_from_slice(&header_and_descriptors);
    new_dat.extend_from_slice(&records_out);
    new_dat.extend_from_slice(&parsed_dat.trailer);

    let mut updated_lines = header_lines;
    for index in 0..field_count {
        let field_line = &tab_fields[index];
        let encoded_name = encoded_names[index]
            .clone()
            .unwrap_or_else(|| field_line.raw_name.clone());
        let mut type_and_terminator = field_line.type_and_terminator.clone();
        if char_field_indexes.contains(&index) && new_widths[index] != old_widths[index] {
            type_and_terminator =
                replace_char_width_in_type(&type_and_terminator, new_widths[index]);
        }
        if let Some(line) = updated_lines.get_mut(field_line.line_index) {
            line.content = format!(
                "{}{}{}",
                field_line.indent, encoded_name, type_and_terminator
            );
        }
    }
    let assembled_header = join_text_lines(&updated_lines);
    let (normalized_header, normalized_changed) = normalize_map_info_field_names(
        &string_to_latin1_bytes(&assembled_header),
        if target_encoding == "UTF-8" {
            Some("UTF-8")
        } else {
            None
        },
    );
    let target_charset =
        mapinfo_charset_for_encoding(&target_encoding).unwrap_or(&target_encoding);
    let rewritten_tab = rewrite_tab_charset(
        &latin1_string(&normalized_header),
        target_charset,
        target_encoding == "UTF-8",
    );
    copy_companions(&source_directory, &entries, output_directory)?;
    let staged_tab_path = output_directory.join(&tab_entry);
    fs::write(&staged_tab_path, string_to_latin1_bytes(&rewritten_tab))?;
    if let Some(dat_entry) = &dat_entry {
        fs::write(output_directory.join(dat_entry), &new_dat)?;
    }
    let mut warnings = build_repair_staging_warnings(
        Some(&repair),
        plan_issue.as_ref(),
        "MapInfo TAB",
    );
    if normalized_changed {
        warnings.push(PUNCTUATION_WARNING.to_string());
    }
    Ok(StagedVectorResult {
        path: staged_tab_path,
        warnings,
        repair: Some(repair),
        issue: plan_issue,
    })
}

pub fn prepare_gis_encoding_copy(
    path: &Path,
    encoding: Option<&str>,
    options: &EncodingPrepareOptions,
) -> Result<PreparedEncodingCopy> {
    let normalized = match encoding {
        Some(value) if !value.trim().is_empty() => Some(normalize_text_encoding(value)?),
        _ => None,
    };
    let extension = path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let env: BTreeMap<String, String> = BTreeMap::new();
    let passthrough = || PreparedEncodingCopy {
        path: path.to_path_buf(),
        env: env.clone(),
        open_options: Vec::new(),
        warnings: Vec::new(),
        repair: None,
        issue: None,
    };
    if extension == ".shp" {
        let Some(source_encoding) = normalized.as_deref() else {
            return Ok(passthrough());
        };
        let staged = stage_repaired_shapefile(path, source_encoding)?;
        let is_staged = staged.path != path;
        if let Some(issue) = &staged.issue {
            if !options.accept_garbled_text && !options.report_only {
                if is_staged {
                    if let Some(directory) = staging_directory_for_path(&staged.path) {
                        let _ = fs::remove_dir_all(directory);
                    }
                }
                return Err(GisCoreError::EncodingBlocked(issue.clone()));
            }
        }
        let mut open_encoding = source_encoding.to_string();
        if is_staged {
            if let Some(cpg_path) = find_companion(&staged.path, ".cpg") {
                if let Ok(raw) = fs::read(&cpg_path) {
                    let text = String::from_utf8_lossy(&raw);
                    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
                    let first = text
                        .trim()
                        .split(|character| character == '\r' || character == '\n' || character == ';')
                        .next()
                        .unwrap_or("")
                        .trim();
                    if !first.is_empty() {
                        if let Ok(parsed) = normalize_text_encoding(first) {
                            open_encoding = parsed;
                        }
                    }
                }
            }
        }
        return Ok(PreparedEncodingCopy {
            path: staged.path,
            env,
            open_options: vec![format!(
                "ENCODING={}",
                to_gdal_encoding_name(&open_encoding)?
            )],
            warnings: staged.warnings,
            repair: staged.repair,
            issue: staged.issue,
        });
    }
    if normalized.is_none() && extension != ".tab" {
        return Ok(passthrough());
    }
    if let Some(source_encoding) = normalized.as_deref() {
        if is_text_staging_extension(&extension) {
            let layer = if options.layers.len() == 1 {
                Some(options.layers[0].as_str())
            } else {
                None
            };
            let staged = stage_text_format_input(path, &extension, source_encoding, layer)?;
            if let Some(issue) = &staged.issue {
                if !options.accept_garbled_text && !options.report_only {
                    if staged.path != path {
                        if let Some(directory) = staging_directory_for_path(&staged.path) {
                            let _ = fs::remove_dir_all(directory);
                        }
                    }
                    return Err(GisCoreError::EncodingBlocked(issue.clone()));
                }
            }
            return Ok(staged);
        }
    }
    if extension == ".tab" {
        let Some(source_encoding) = normalized.as_deref() else {
            let directory = match create_temp_staging_dir("dbstudio-gis-tab-") {
                Ok(directory) => directory,
                Err(error) => return Err(error),
            };
            let staged = match stage_repaired_mapinfo_tab(path, &directory, None) {
                Ok(staged) => staged,
                Err(error) => {
                    let _ = fs::remove_dir_all(&directory);
                    return Err(error);
                }
            };
            if staged.path == path {
                let _ = fs::remove_dir_all(&directory);
            }
            return Ok(PreparedEncodingCopy {
                path: staged.path,
                env,
                open_options: Vec::new(),
                warnings: staged.warnings,
                repair: staged.repair,
                issue: staged.issue,
            });
        };
        if mapinfo_charset_for_encoding(source_encoding).is_none() {
            return Err(GisCoreError::InvalidArgument(format!(
                "MapInfo TAB cannot apply the {source_encoding} encoding override. Choose UTF-8, GBK/CP936, Big5/CP950, or a supported Windows/ISO-8859 charset."
            )));
        }
        let directory = match create_temp_staging_dir("dbstudio-gis-tab-") {
            Ok(directory) => directory,
            Err(error) => return Err(error),
        };
        let staged = match stage_repaired_mapinfo_tab(path, &directory, Some(source_encoding)) {
            Ok(staged) => staged,
            Err(error) => {
                let _ = fs::remove_dir_all(&directory);
                return Err(error);
            }
        };
        let is_staged = staged.path != path;
        if !is_staged {
            let _ = fs::remove_dir_all(&directory);
        }
        if let Some(issue) = &staged.issue {
            if !options.accept_garbled_text && !options.report_only {
                if is_staged {
                    let _ = fs::remove_dir_all(&directory);
                }
                return Err(GisCoreError::EncodingBlocked(issue.clone()));
            }
        }
        return Ok(PreparedEncodingCopy {
            path: staged.path,
            env,
            open_options: Vec::new(),
            warnings: staged.warnings,
            repair: staged.repair,
            issue: staged.issue,
        });
    }
    if matches!(
        extension.as_str(),
        ".geojson" | ".json" | ".kml" | ".mif" | ".gpkg"
    ) || SELF_DESCRIBING_VECTOR_EXTENSIONS.contains(&extension.as_str())
    {
        return Ok(passthrough());
    }
    if let Some(source_encoding) = normalized.as_deref() {
        if source_encoding != "UTF-8" {
            return Err(GisCoreError::InvalidArgument(format!(
                "{extension} format manages text encoding internally and does not support a {source_encoding} override."
            )));
        }
    }
    Ok(passthrough())
}

/// Samples a bounded attribute window (20 rows) from each target layer of a
/// non-rewritable container via GDAL and analyses it for reversible mojibake
/// (warning-only) and irreversible damage (blocks unless `accept_garbled_text`
/// or `report_only`). The container is never rewritten.
///
/// Returns `Ok` with an empty analysis for rewritable sources or when no layers
/// are scoped. Callers decide whether a GDAL sampling error should surface as a
/// warning or a hard failure.
pub fn analyze_non_rewritable_container(
    path: &Path,
    prepared: &PreparedEncodingCopy,
    layers: &[String],
    accept_garbled_text: bool,
    report_only: bool,
) -> Result<ContainerEncodingAnalysis> {
    if !is_non_rewritable_encoding_source(path) || layers.is_empty() {
        return Ok(ContainerEncodingAnalysis::empty());
    }
    let mut rows_by_layer: Vec<(String, Vec<(String, String)>)> = Vec::with_capacity(layers.len());
    for layer in layers {
        let preview = crate::gdal_ffi::gdal_preview_attributes(&crate::gdal_ffi::GdalPreviewRequest {
            path: prepared.path.display().to_string(),
            layer_name: layer.clone(),
            limit: CONTAINER_ENCODING_SAMPLE_LIMIT,
            max_bytes: Some(48 * 1024 * 1024),
            open_options: prepared.open_options.clone(),
            gdal_bin: None,
            env: prepared.env.clone(),
        })?;
        rows_by_layer.push((layer.clone(), collect_encoding_samples_from_rows(&preview.rows)));
    }
    let analysis = analyze_container_encoding(&rows_by_layer);
    if let Some(issue) = &analysis.issue {
        if !accept_garbled_text && !report_only {
            return Err(GisCoreError::EncodingBlocked(issue.clone()));
        }
    }
    Ok(analysis)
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
    fn blocks_single_isolated_replacement_character_surrounded_by_ascii() {
        // The recorded ruling classifies any U+FFFD as irrecoverable (blocking),
        // even a single isolated one in otherwise-clean ASCII text — never
        // warning-only, matching the Global Constraint default-block rule.
        let finding = analyze_text_mojibake("G318-\u{FFFD}");
        assert_eq!(finding.status, MojibakeStatus::Irrecoverable);
        assert!(finding.kind.as_deref().is_some_and(|kind| !kind.is_empty()));
        assert_eq!(finding.repaired_text, None);

        let (repair, issue) = plan_encoding_repair(
            &[("code".to_string(), "G318-\u{FFFD}".to_string())],
            Some("roads"),
        );
        assert!(repair.is_none());
        let issue = issue.expect("isolated replacement sample yields issue");
        assert_eq!(issue.code, "garbled-text-blocked");
        assert_eq!(issue.status, "irrecoverable");
        assert_eq!(issue.fields, vec!["code".to_string()]);
        assert_eq!(issue.samples[0].field.as_deref(), Some("code"));
        assert_eq!(issue.samples[0].before, "G318-\u{FFFD}");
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
    fn classifies_rewritable_and_non_rewritable_sources() {
        assert!(!is_non_rewritable_encoding_source(Path::new("roads.shp")));
        assert!(!is_non_rewritable_encoding_source(Path::new("roads.tab")));
        assert!(!is_non_rewritable_encoding_source(Path::new("roads.geojson")));
        assert!(is_non_rewritable_encoding_source(Path::new("roads.gpkg")));
        assert!(is_non_rewritable_encoding_source(Path::new("roads.gdb")));
        assert!(is_non_rewritable_encoding_source(Path::new("roads.parquet")));
        // Directory-based containers carry no extension.
        assert!(is_non_rewritable_encoding_source(Path::new("roads.gdb")));
    }

    #[test]
    fn collects_non_empty_string_samples_from_rows() {
        let mut row = Map::new();
        row.insert("name".to_string(), Value::String("道路".to_string()));
        row.insert("rank".to_string(), Value::from(3));
        row.insert("blank".to_string(), Value::String(String::new()));
        row.insert("missing".to_string(), Value::Null);
        let samples = collect_encoding_samples_from_rows(&[row]);
        assert_eq!(samples, vec![("name".to_string(), "道路".to_string())]);
    }

    #[test]
    fn analyzes_container_reversible_mojibake_as_warning_only() {
        let analysis = analyze_container_encoding(&[(
            "roads".to_string(),
            vec![("name".to_string(), "鍚堝苟杈撳嚭".to_string())],
        )]);
        assert!(analysis.issue.is_none());
        let repair = analysis.repair.expect("reversible mojibake summary");
        assert!(!repair.applied);
        assert_eq!(repair.fields, vec!["name".to_string()]);
        assert_eq!(repair.count, 1);
        assert!(analysis
            .warnings
            .iter()
            .any(|warning| warning.contains("non-rewritable container")));
    }

    #[test]
    fn analyzes_container_irreversible_mojibake_as_issue() {
        let analysis = analyze_container_encoding(&[(
            "roads".to_string(),
            vec![("name".to_string(), "锟斤拷".to_string())],
        )]);
        assert!(analysis.repair.is_none());
        let issue = analysis.issue.expect("irreversible container issue");
        assert_eq!(issue.code, "garbled-text-blocked");
        assert_eq!(issue.status, "irrecoverable");
        assert_eq!(issue.layer.as_deref(), Some("roads"));
        assert!(analysis
            .warnings
            .iter()
            .any(|warning| warning.contains("kept unchanged")));
    }

    #[test]
    fn merges_multi_layer_container_analysis_with_layer_scope() {
        let analysis = analyze_container_encoding(&[
            ("clean".to_string(), vec![("name".to_string(), "正常中文".to_string())]),
            ("damaged".to_string(), vec![("name".to_string(), "锟斤拷".to_string())]),
        ]);
        let repair = analysis.repair;
        assert!(repair.is_none());
        let issue = analysis.issue.expect("damaged layer yields merged issue");
        assert_eq!(issue.status, "irrecoverable");
        assert_eq!(issue.layer.as_deref(), Some("damaged"));
        assert_eq!(issue.fields, vec!["name".to_string()]);
    }

    #[test]
    fn empty_container_analysis_has_no_repair_issue_or_warnings() {
        let analysis = analyze_container_encoding(&[]);
        assert!(analysis.repair.is_none());
        assert!(analysis.issue.is_none());
        assert!(analysis.warnings.is_empty());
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

    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let counter = TEST_DIR_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "gis-core-encoding-test-{label}-{}-{nanos}-{counter}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            TestDir(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn encode_bytes(text: &str, encoding: &'static encoding_rs::Encoding) -> Vec<u8> {
        let (bytes, _, had_errors) = encoding.encode(text);
        assert!(!had_errors, "fixture text must encode losslessly");
        bytes.into_owned()
    }

    fn gbk_bytes(text: &str) -> Vec<u8> {
        encode_bytes(text, encoding_rs::GBK)
    }

    fn cp1252_bytes(text: &str) -> Vec<u8> {
        text.chars()
            .map(|character| {
                let code = character as u32;
                assert!(code <= 0xff, "fixture character must fit in a single byte");
                code as u8
            })
            .collect()
    }

    struct DbfDef {
        name: Vec<u8>,
        kind: u8,
        length: usize,
    }

    fn dbf_def(name: &str, kind: u8, length: usize) -> DbfDef {
        DbfDef {
            name: name.as_bytes().to_vec(),
            kind,
            length,
        }
    }

    fn make_dbf(fields: &[DbfDef], rows: &[Vec<Vec<u8>>], ldid: u8) -> Vec<u8> {
        let header_len = 32 + fields.len() * 32 + 1;
        let record_len = 1 + fields.iter().map(|field| field.length).sum::<usize>();
        let mut out = Vec::new();
        let mut header = [0u8; 32];
        header[0] = 0x03;
        header[4..8].copy_from_slice(&(rows.len() as u32).to_le_bytes());
        header[8..10].copy_from_slice(&(header_len as u16).to_le_bytes());
        header[10..12].copy_from_slice(&(record_len as u16).to_le_bytes());
        header[29] = ldid;
        out.extend_from_slice(&header);
        for field in fields {
            let mut descriptor = [0u8; 32];
            let name_len = field.name.len().min(11);
            descriptor[..name_len].copy_from_slice(&field.name[..name_len]);
            descriptor[11] = field.kind;
            descriptor[16] = field.length as u8;
            out.extend_from_slice(&descriptor);
        }
        out.push(0x0d);
        for row in rows {
            let mut record = vec![b' '; record_len];
            let mut offset = 1usize;
            for (index, field) in fields.iter().enumerate() {
                if let Some(cell) = row.get(index) {
                    let copied = cell.len().min(field.length);
                    record[offset..offset + copied].copy_from_slice(&cell[..copied]);
                }
                offset += field.length;
            }
            out.extend_from_slice(&record);
        }
        out.push(0x1a);
        out
    }

    fn make_dbf_rows(field_length: usize, values: &[Vec<u8>]) -> Vec<Vec<Vec<u8>>> {
        let width = field_length.max(1);
        values
            .iter()
            .map(|value| {
                let mut padded = value.clone();
                padded.resize(width, b' ');
                vec![padded]
            })
            .collect()
    }

    fn make_tab(
        fields: &[(Vec<u8>, &str, usize)],
        charset: &str,
        version: u32,
    ) -> Vec<u8> {
        let mut out = format!(
            "!table\r\n!version {version}\r\n!charset {charset}\r\n\r\nDefinition Table\r\n  Type NATIVE Charset \"{charset}\"\r\n  Fields {}\r\n",
            fields.len()
        )
        .into_bytes();
        for (name, kind, width) in fields {
            out.extend_from_slice(b"    ");
            out.extend_from_slice(name);
            let type_text = if *kind == "Integer" {
                "Integer".to_string()
            } else {
                format!("Char ({width})")
            };
            out.extend_from_slice(format!(" {type_text} ;\r\n").as_bytes());
        }
        out
    }

    fn make_tab_dat(fields: &[(&[u8], usize)], rows: &[Vec<Vec<u8>>]) -> Vec<u8> {
        let header_len = 32 + fields.len() * 32 + 1;
        let record_len = 1 + fields.iter().map(|field| field.1).sum::<usize>();
        let mut out = vec![0u8; 32];
        out[0] = 0x03;
        out[1] = 0x63;
        out[4..8].copy_from_slice(&(rows.len() as u32).to_le_bytes());
        out[8..10].copy_from_slice(&(header_len as u16).to_le_bytes());
        out[10..12].copy_from_slice(&(record_len as u16).to_le_bytes());
        for (name, width) in fields {
            let mut descriptor = [0u8; 32];
            let name_len = name.len().min(10);
            descriptor[..name_len].copy_from_slice(&name[..name_len]);
            descriptor[11] = 0x43;
            descriptor[16] = *width as u8;
            descriptor[17] = 0;
            out.extend_from_slice(&descriptor);
        }
        out.push(0x0d);
        for row in rows {
            let mut record = vec![0u8; record_len];
            record[0] = 0x20;
            let mut offset = 1usize;
            for (index, field) in fields.iter().enumerate() {
                if let Some(value) = row.get(index) {
                    let copied = value.len().min(field.1);
                    record[offset..offset + copied].copy_from_slice(&value[..copied]);
                }
                offset += field.1;
            }
            out.extend_from_slice(&record);
        }
        out.push(0x1a);
        out
    }

    fn default_options() -> EncodingPrepareOptions {
        EncodingPrepareOptions {
            layers: Vec::new(),
            accept_garbled_text: false,
            report_only: false,
        }
    }

    #[test]
    fn detects_dbf_cpg_conflict_and_reselects_cp936() {
        let dir = TestDir::new("dbf-conflict");
        let shape = dir.file("roads.shp");
        std::fs::write(&shape, [0u8]).unwrap();
        std::fs::write(dir.file("roads.cpg"), "UTF-8\r\n").unwrap();
        let rows = vec![gbk_bytes("北京市路"); 20];
        let dbf = make_dbf(
            &[dbf_def("NAME", b'C', 30)],
            &make_dbf_rows(30, &rows),
            0,
        );
        let dbf_path = dir.file("roads.dbf");
        std::fs::write(&dbf_path, &dbf).unwrap();

        let detected = detect_gis_encoding(&shape, None).unwrap();
        assert_eq!(detected.source, "heuristic");
        assert_eq!(detected.declared_encoding.as_deref(), Some("UTF-8"));
        assert_eq!(detected.detected_encoding.as_deref(), Some("CP936"));
        assert!(detected.confidence.unwrap() >= 0.8);
        let warning = detected.warnings.join("\n");
        assert!(warning.contains("sampled DBF character fields are not valid UTF-8"));
        assert!(warning.contains("declares UTF-8"));
        assert!(warning.contains("conflict"));
        assert!(warning.to_lowercase().contains("auto-selected cp936"));

        let overridden = detect_gis_encoding(&shape, Some("GBK")).unwrap();
        assert_eq!(overridden.source, "user");
        assert_eq!(overridden.declared_encoding.as_deref(), Some("UTF-8"));
        assert_eq!(overridden.detected_encoding.as_deref(), Some("CP936"));
        assert_eq!(overridden.confidence, Some(1.0));
        assert!(overridden
            .warnings
            .iter()
            .any(|warning| warning.contains("not valid UTF-8")));
        assert!(overridden
            .warnings
            .iter()
            .any(|warning| warning.contains("explicitly set to CP936")));
        assert_eq!(std::fs::read(&dbf_path).unwrap(), dbf);
    }

    #[test]
    fn detects_dbf_heuristic_and_ldid_conflicts() {
        let dir = TestDir::new("dbf-heuristic");
        let shape = dir.file("roads.shp");
        std::fs::write(&shape, [0u8]).unwrap();
        let rows = vec![gbk_bytes("北京市路"); 20];
        std::fs::write(
            dir.file("roads.dbf"),
            make_dbf(&[dbf_def("NAME", b'C', 30)], &make_dbf_rows(30, &rows), 0),
        )
        .unwrap();

        let heuristic = detect_gis_encoding(&shape, None).unwrap();
        assert_eq!(heuristic.source, "heuristic");
        assert_eq!(heuristic.detected_encoding.as_deref(), Some("GB18030"));
        assert!(heuristic.confidence.unwrap() >= 0.8);

        let ldid_dir = TestDir::new("dbf-ldid");
        let ldid_shape = ldid_dir.file("roads.shp");
        std::fs::write(&ldid_shape, [0u8]).unwrap();
        std::fs::write(
            ldid_dir.file("roads.dbf"),
            make_dbf(&[dbf_def("NAME", b'C', 30)], &make_dbf_rows(30, &rows), 0x57),
        )
        .unwrap();
        let ldid = detect_gis_encoding(&ldid_shape, None).unwrap();
        assert_eq!(ldid.source, "heuristic");
        assert_eq!(ldid.declared_encoding.as_deref(), Some("ISO-8859-1"));
        assert_eq!(ldid.detected_encoding.as_deref(), Some("CP936"));
        let warning = ldid.warnings.join("\n");
        assert!(warning.contains("DBF LDID 0x57"));
        assert!(warning.to_lowercase().contains("auto-selected cp936"));
    }

    #[test]
    fn detects_tab_neutral_and_charset_conflicts() {
        let dir = TestDir::new("tab-detect");
        let tab = dir.file("roads.tab");
        let fields = [
            (b"name".to_vec(), "Char", 40usize),
            (b"city".to_vec(), "Char", 40usize),
        ];
        std::fs::write(&tab, make_tab(&fields, "Neutral", 900)).unwrap();
        let mut dat = vec![0u8; 32];
        dat[0] = 0x02;
        dat.extend_from_slice(&gbk_bytes("北京市路"));
        dat.push(0);
        dat.extend_from_slice(&gbk_bytes("道路名称"));
        dat.push(0);
        std::fs::write(dir.file("roads.dat"), dat).unwrap();

        let neutral = detect_gis_encoding(&tab, None).unwrap();
        assert_eq!(neutral.source, "heuristic");
        assert_eq!(neutral.detected_encoding.as_deref(), Some("CP936"));
        assert!(neutral.warnings[0].contains("Neutral"));

        let conflict_dir = TestDir::new("tab-conflict");
        let conflict_tab = conflict_dir.file("roads.tab");
        std::fs::write(
            &conflict_tab,
            make_tab(&fields, "WindowsSimpChinese", 900),
        )
        .unwrap();
        let mut utf8_dat = vec![0u8; 32];
        utf8_dat.extend_from_slice("北京市路".as_bytes());
        utf8_dat.push(0);
        utf8_dat.extend_from_slice("道路名称".as_bytes());
        utf8_dat.push(0);
        std::fs::write(conflict_dir.file("roads.dat"), utf8_dat).unwrap();

        let detected = detect_gis_encoding(&conflict_tab, None).unwrap();
        assert_eq!(detected.source, "heuristic");
        assert_eq!(detected.declared_encoding.as_deref(), Some("CP936"));
        assert_eq!(detected.detected_encoding.as_deref(), Some("UTF-8"));
        let warning = detected.warnings.join("\n");
        assert!(warning.contains("WindowsSimpChinese"));
        assert!(warning.contains("conflict"));
        assert!(warning.to_lowercase().contains("auto-selected utf-8"));

        let mif = dir.file("roads.mif");
        let mut mif_bytes =
            b"Version 300\r\nCharset \"WindowsSimpChinese\"\r\nDelimiter \",\"\r\nColumns 1\r\n  name Char(40)\r\nData\r\n".to_vec();
        mif_bytes.extend_from_slice("北京市路".as_bytes());
        mif_bytes.extend_from_slice(b"\r\n");
        std::fs::write(&mif, mif_bytes).unwrap();
        let mif_detected = detect_gis_encoding(&mif, None).unwrap();
        assert_eq!(mif_detected.source, "heuristic");
        assert_eq!(mif_detected.declared_encoding.as_deref(), Some("CP936"));
        assert_eq!(mif_detected.detected_encoding.as_deref(), Some("UTF-8"));
        assert!(mif_detected
            .warnings
            .join("\n")
            .contains("WindowsSimpChinese"));
    }

    #[test]
    fn samples_real_width_tab_dat_without_crossing_field_boundaries() {
        let dir = TestDir::new("tab-sample-boundary");
        let tab = dir.file("roads.tab");
        let tab_text = "!table\r\n!version 900\r\n!charset WindowsSimpChinese\r\n\r\nDefinition Table\r\n  Type NATIVE Charset \"WindowsSimpChinese\"\r\n  Fields 3\r\n    id LargeInt ;\r\n    path Char (8) ;\r\n    name Char (8) ;\r\n";
        let original_tab = tab_text.as_bytes().to_vec();
        let original_dat = make_tab_dat(
            &[(b"id", 8), (b"path", 8), (b"name", 8)],
            &[
                vec![
                    vec![1, 0, 0, 0, 0, 0, 0, 0],
                    b"abcdefgh".to_vec(),
                    gbk_bytes("道路名称"),
                ],
                vec![
                    vec![0x81, 0x21, 0, 0, 0, 0, 0, 0],
                    b"ijklmnop".to_vec(),
                    gbk_bytes("道路名称"),
                ],
            ],
        );
        std::fs::write(&tab, &original_tab).unwrap();
        std::fs::write(dir.file("roads.dat"), &original_dat).unwrap();

        let detected = detect_gis_encoding(&tab, None).unwrap();
        assert_eq!(detected.source, "metadata");
        assert_eq!(detected.declared_encoding.as_deref(), Some("CP936"));
        assert_eq!(detected.confidence, Some(1.0));
        assert!(detected.detected_encoding.is_none());
        assert!(detected.warnings.is_empty());
        assert_eq!(std::fs::read(&tab).unwrap(), original_tab);
        assert_eq!(std::fs::read(dir.file("roads.dat")).unwrap(), original_dat);
    }

    #[test]
    fn scans_real_width_tab_decimal_float_and_largeint_fields() {
        let dir = TestDir::new("tab-real-widths");
        let tab = dir.file("roads.tab");
        let tab_text = "!table\r\n!version 900\r\n!charset Neutral\r\n\r\nDefinition Table\r\n  Type NATIVE Charset \"Neutral\"\r\n  Fields 5\r\n    id LargeInt ;\r\n    name Char (40) ;\r\n    length_km Decimal (20,15) ;\r\n    area Float ;\r\n    layer Char (40) ;\r\n";
        let original_tab = tab_text.as_bytes().to_vec();
        let mut decimal_bytes = vec![b' '; 20];
        decimal_bytes[..16].copy_from_slice(b"3.68216100000000");
        let area_bytes = vec![0u8; 8];
        let utf8_mojibake = "合并输出".as_bytes().to_vec();
        let original_dat = make_tab_dat(
            &[
                (b"id", 8),
                (b"name", 40),
                (b"length_km", 20),
                (b"area", 8),
                (b"layer", 40),
            ],
            &[vec![
                vec![1, 2, 3, 4, 5, 6, 7, 8],
                utf8_mojibake,
                decimal_bytes.clone(),
                area_bytes.clone(),
                gbk_bytes("道路名称"),
            ]],
        );
        let mut original_dat = original_dat;
        // Decimal descriptor byte 17 carries scale 15 alongside width byte 16.
        original_dat[32 + 2 * 32 + 17] = 15;
        std::fs::write(&tab, &original_tab).unwrap();
        std::fs::write(dir.file("roads.dat"), &original_dat).unwrap();

        let prepared =
            prepare_gis_encoding_copy(&tab, Some("GBK"), &default_options()).unwrap();
        assert_ne!(prepared.path, tab);
        assert!(!prepared
            .warnings
            .iter()
            .any(|warning| warning.contains("could not be parsed") || warning.contains("not scanned")));
        let repair = prepared.repair.as_ref().expect("TAB repair summary");
        assert!(repair.applied);
        let staged_dir = prepared.path.parent().unwrap().to_path_buf();
        let staged_dat = std::fs::read(staged_dir.join("roads.dat")).unwrap();
        let records_start = 32 + 5 * 32 + 1;
        assert_eq!(staged_dat[records_start], 0x20);
        let name_start = records_start + 1 + 8;
        let name_end = name_start + 40;
        let mut trimmed_name_end = name_end;
        while trimmed_name_end > name_start && staged_dat[trimmed_name_end - 1] == 0 {
            trimmed_name_end -= 1;
        }
        assert_eq!(
            &staged_dat[name_start..trimmed_name_end],
            gbk_bytes("合并输出").as_slice()
        );
        let decimal_start = name_end;
        assert_eq!(
            &staged_dat[decimal_start..decimal_start + 20],
            decimal_bytes.as_slice()
        );
        let area_start = decimal_start + 20;
        assert_eq!(&staged_dat[area_start..area_start + 8], area_bytes.as_slice());
        let layer_start = area_start + 8;
        let layer_end = layer_start + 40;
        let mut trimmed_layer_end = layer_end;
        while trimmed_layer_end > layer_start && staged_dat[trimmed_layer_end - 1] == 0 {
            trimmed_layer_end -= 1;
        }
        assert_eq!(
            &staged_dat[layer_start..trimmed_layer_end],
            gbk_bytes("道路名称").as_slice()
        );
        assert_eq!(std::fs::read(&tab).unwrap(), original_tab);
        assert_eq!(std::fs::read(dir.file("roads.dat")).unwrap(), original_dat);
        prepared.cleanup();
        assert!(!staged_dir.exists());
    }

    #[test]
    fn detects_neutral_tab_utf8_replacements_as_utf8_and_blocks_irrecoverable() {
        let dir = TestDir::new("tab-neutral-utf8-lossy");
        let tab = dir.file("roads.tab");
        let fields = vec![
            (b"name".to_vec(), "Char", 40usize),
            (b"layer".to_vec(), "Char", 40usize),
        ];
        let original_tab = make_tab(&fields, "Neutral", 900);
        let replacement = "\u{FFFD}\u{FFFD}".as_bytes().to_vec();
        let original_dat = make_tab_dat(
            &[(b"name", 40), (b"layer", 40)],
            &[vec![replacement, "合并输出".as_bytes().to_vec()]],
        );
        std::fs::write(&tab, &original_tab).unwrap();
        std::fs::write(dir.file("roads.dat"), &original_dat).unwrap();

        let detected = detect_gis_encoding(&tab, None).unwrap();
        assert_eq!(detected.source, "heuristic");
        assert_eq!(detected.detected_encoding.as_deref(), Some("UTF-8"));
        assert!(detected.warnings[0].contains("Neutral"));
        assert_eq!(std::fs::read(&tab).unwrap(), original_tab);
        assert_eq!(std::fs::read(dir.file("roads.dat")).unwrap(), original_dat);

        match prepare_gis_encoding_copy(&tab, Some("UTF-8"), &default_options()) {
            Err(crate::GisCoreError::EncodingBlocked(issue)) => {
                assert_eq!(issue.code, "garbled-text-blocked");
                assert_eq!(issue.status, "irrecoverable");
                assert!(issue.fields.contains(&"name".to_string()));
            }
            other => panic!("expected EncodingBlocked, got {other:?}"),
        }
        let report = EncodingPrepareOptions {
            report_only: true,
            ..default_options()
        };
        let reported = prepare_gis_encoding_copy(&tab, Some("UTF-8"), &report).unwrap();
        assert_eq!(reported.issue.as_ref().unwrap().status, "irrecoverable");
        assert!(!reported
            .warnings
            .iter()
            .any(|warning| warning.contains("repaired in")));
        reported.cleanup();
        let accept = EncodingPrepareOptions {
            accept_garbled_text: true,
            ..default_options()
        };
        let accepted = prepare_gis_encoding_copy(&tab, Some("UTF-8"), &accept).unwrap();
        assert_eq!(accepted.issue.as_ref().unwrap().status, "irrecoverable");
        assert!(accepted
            .warnings
            .iter()
            .any(|warning| warning.to_lowercase().contains("irreversible")));
        accepted.cleanup();
        assert_eq!(std::fs::read(&tab).unwrap(), original_tab);
        assert_eq!(std::fs::read(dir.file("roads.dat")).unwrap(), original_dat);
    }

    #[test]
    fn detects_dxf_codepage_and_csv_text_samples() {
        let dir = TestDir::new("text-detect");
        let dxf = dir.file("labels.dxf");
        std::fs::write(
            &dxf,
            "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\nANSI_1252\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n",
        )
        .unwrap();
        let detected_dxf = detect_gis_encoding(&dxf, None).unwrap();
        assert_eq!(detected_dxf.source, "metadata");
        assert_eq!(detected_dxf.declared_encoding.as_deref(), Some("CP1252"));
        assert_eq!(detected_dxf.confidence, Some(1.0));

        let bom_csv = dir.file("bom.csv");
        let mut bom = vec![0xef, 0xbb, 0xbf];
        bom.extend_from_slice("name,value\r\n".as_bytes());
        std::fs::write(&bom_csv, bom).unwrap();
        let bom_result = detect_gis_encoding(&bom_csv, None).unwrap();
        assert_eq!(bom_result.source, "metadata");
        assert_eq!(bom_result.declared_encoding.as_deref(), Some("UTF-8"));

        let garbled_csv = dir.file("garbled.csv");
        let mut garbled_bytes = vec![0xef, 0xbb, 0xbf];
        garbled_bytes.extend_from_slice("name\r\n鍚堝苟杈撳嚭\r\n".as_bytes());
        std::fs::write(&garbled_csv, garbled_bytes).unwrap();
        let garbled = detect_gis_encoding(&garbled_csv, None).unwrap();
        assert_eq!(garbled.source, "metadata");
        assert_eq!(garbled.declared_encoding.as_deref(), Some("UTF-8"));
        assert!(garbled
            .warnings
            .iter()
            .any(|warning| warning.contains("appears garbled") || warning.contains("invalid UTF-8")));

        let gbk_csv = dir.file("legacy.csv");
        let mut legacy = "name,city\r\n".as_bytes().to_vec();
        legacy.extend_from_slice(&gbk_bytes("北京市路"));
        legacy.push(b',');
        legacy.extend_from_slice(&gbk_bytes("道路名称"));
        legacy.extend_from_slice(b"\r\n");
        std::fs::write(&gbk_csv, legacy).unwrap();
        let heuristic = detect_gis_encoding(&gbk_csv, None).unwrap();
        assert_eq!(heuristic.source, "heuristic");
        assert_eq!(heuristic.detected_encoding.as_deref(), Some("GB18030"));
        assert!(heuristic.warnings[0].contains("complete file"));

        let ascii_csv = dir.file("ascii.csv");
        std::fs::write(&ascii_csv, "name,value\nroad,1\n").unwrap();
        let ascii = detect_gis_encoding(&ascii_csv, None).unwrap();
        assert_eq!(ascii.source, "ascii-compatible");
        assert_eq!(ascii.detected_encoding.as_deref(), Some("UTF-8"));
        assert_eq!(ascii.confidence, None);
    }

    #[test]
    fn prepares_csv_repair_copy_and_blocks_irrecoverable_text() {
        let dir = TestDir::new("csv-prepare");
        let csv = dir.file("garbled.csv");
        let original = "name,note\r\n\"鍚堝苟杈撳嚭\",\"line1\nline2\"\r\n\"正常中文\",\"第一行\r\n第二行\"\r\n"
            .as_bytes()
            .to_vec();
        std::fs::write(&csv, &original).unwrap();

        let prepared = prepare_gis_encoding_copy(&csv, Some("UTF-8"), &default_options()).unwrap();
        assert_ne!(prepared.path, csv);
        assert_eq!(
            std::fs::read_to_string(&prepared.path).unwrap(),
            "name,note\r\n\"合并输出\",\"line1\nline2\"\r\n\"正常中文\",\"第一行\r\n第二行\"\r\n"
        );
        let repair = prepared.repair.clone().unwrap();
        assert!(repair.applied);
        assert_eq!(repair.fields, vec!["name".to_string()]);
        assert_eq!(repair.count, 1);
        assert_eq!(repair.samples[0].before, "鍚堝苟杈撳嚭");
        assert_eq!(repair.samples[0].after, "合并输出");
        assert!(prepared
            .warnings
            .iter()
            .any(|warning| warning.to_lowercase().contains("repaired")));
        assert_eq!(std::fs::read(&csv).unwrap(), original);
        let staged_path = prepared.path.clone();
        prepared.cleanup();
        assert!(!staged_path.exists());

        let bad = dir.file("irrecoverable.csv");
        let bad_original = "name,city\r\n\"锟斤拷\",\"ï¿½\"\r\n".as_bytes().to_vec();
        std::fs::write(&bad, &bad_original).unwrap();

        match prepare_gis_encoding_copy(&bad, Some("UTF-8"), &default_options()) {
            Err(crate::GisCoreError::EncodingBlocked(issue)) => {
                assert_eq!(issue.code, "garbled-text-blocked");
                assert_eq!(issue.status, "irrecoverable");
                assert!(issue.fields.contains(&"name".to_string()));
                assert!(issue.fields.contains(&"city".to_string()));
                assert!(issue.samples.iter().any(|sample| sample.before == "锟斤拷"));
                assert!(issue.samples.iter().any(|sample| sample.before == "ï¿½"));
                let message = crate::GisCoreError::EncodingBlocked(issue).to_string();
                assert!(message.contains("garbled"));
            }
            other => panic!("expected EncodingBlocked, got {other:?}"),
        }

        let report = EncodingPrepareOptions {
            report_only: true,
            ..default_options()
        };
        let reported = prepare_gis_encoding_copy(&bad, Some("UTF-8"), &report).unwrap();
        assert_eq!(
            std::fs::read_to_string(&reported.path).unwrap(),
            "name,city\r\n\"锟斤拷\",\"ï¿½\"\r\n"
        );
        let reported_issue = reported.issue.clone().unwrap();
        assert_eq!(reported_issue.status, "irrecoverable");
        assert_eq!(std::fs::read(&bad).unwrap(), bad_original);
        let reported_path = reported.path.clone();
        reported.cleanup();
        assert!(!reported_path.exists());

        let accept = EncodingPrepareOptions {
            accept_garbled_text: true,
            ..default_options()
        };
        let accepted = prepare_gis_encoding_copy(&bad, Some("UTF-8"), &accept).unwrap();
        assert_eq!(accepted.issue.as_ref().unwrap().code, "garbled-text-blocked");
        assert!(accepted
            .warnings
            .iter()
            .any(|warning| warning.to_lowercase().contains("irreversible")));
        assert_eq!(std::fs::read(&bad).unwrap(), bad_original);
        let accepted_path = accepted.path.clone();
        accepted.cleanup();
        assert!(!accepted_path.exists());
    }

    #[test]
    fn prepares_geojson_and_text_format_repairs_without_changing_source() {
        let dir = TestDir::new("geojson-prepare");
        let geojson = dir.file("precise.geojson");
        let raw = "{ \"type\": \"Feature\", \"features\": [ { \"type\": \"Feature\", \"properties\": { \
\"id\": 9007199254740993, \"precise\": 1.2345678901234567890123456789, \"name\": \"鍚堝苟杈撳嚭\", \"合并输出\": \"clean\" }, \
\"geometry\": { \"type\": \"Point\", \"coordinates\": [ 116.40000000000000001, 39.90000000000000001 ] } } ] }";
        let original = raw.as_bytes().to_vec();
        std::fs::write(&geojson, &original).unwrap();

        let prepared = prepare_gis_encoding_copy(&geojson, Some("UTF-8"), &default_options()).unwrap();
        assert_ne!(prepared.path, geojson);
        assert_eq!(
            std::fs::read_to_string(&prepared.path).unwrap(),
            raw.replace("鍚堝苟杈撳嚭", "合并输出")
        );
        assert_eq!(prepared.repair.as_ref().unwrap().count, 1);
        assert_eq!(std::fs::read(&geojson).unwrap(), original);
        let staged = prepared.path.clone();
        prepared.cleanup();
        assert!(!staged.exists());

        let collision = dir.file("collision.geojson");
        let collision_raw = "{\"type\":\"Feature\",\"properties\":{\"鍚堝苟杈撳嚭\":\"first\",\"合并输出\":\"second\"},\"geometry\":null}";
        std::fs::write(&collision, collision_raw).unwrap();
        match prepare_gis_encoding_copy(&collision, Some("UTF-8"), &default_options()) {
            Err(crate::GisCoreError::EncodingBlocked(issue)) => {
                assert_eq!(issue.status, "uncertain");
                assert!(issue
                    .fields
                    .contains(&"鍚堝苟杈撳嚭".to_string()));
                assert!(issue.samples.iter().any(|sample| sample.before == "鍚堝苟杈撳嚭"));
            }
            other => panic!("expected collision EncodingBlocked, got {other:?}"),
        }
        let report = EncodingPrepareOptions {
            report_only: true,
            ..default_options()
        };
        let reported = prepare_gis_encoding_copy(&collision, Some("UTF-8"), &report).unwrap();
        assert_eq!(std::fs::read_to_string(&reported.path).unwrap(), collision_raw);
        assert_eq!(reported.issue.as_ref().unwrap().status, "uncertain");
        reported.cleanup();

        let kml = dir.file("places.kml");
        let kml_raw = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<kml><Placemark><name>鍚堝苟杈撳嚭</name><Data name=\"name\"><value>鍚堝苟杈撳嚭</value></Data></Placemark></kml>";
        std::fs::write(&kml, kml_raw).unwrap();
        let prepared_kml = prepare_gis_encoding_copy(&kml, Some("UTF-8"), &default_options()).unwrap();
        let staged_kml = std::fs::read_to_string(&prepared_kml.path).unwrap();
        assert!(staged_kml.contains("<name>合并输出</name>"));
        assert!(staged_kml.contains("<value>合并输出</value>"));
        assert_eq!(std::fs::read_to_string(&kml).unwrap(), kml_raw);
        prepared_kml.cleanup();
    }

    #[test]
    fn stages_clean_gbk_dxf_as_utf8_with_codepage_header() {
        let dir = TestDir::new("dxf-prepare");
        let dxf = dir.file("labels.dxf");
        let mut original = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n1\r\n".to_vec();
        original.extend_from_slice(&gbk_bytes("道路名称"));
        original.extend_from_slice(b"\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n");
        std::fs::write(&dxf, &original).unwrap();

        let prepared = prepare_gis_encoding_copy(&dxf, Some("CP936"), &default_options()).unwrap();
        assert_ne!(prepared.path, dxf);
        assert!(prepared.repair.is_none());
        assert!(prepared.issue.is_none());
        let staged = std::fs::read_to_string(&prepared.path).unwrap();
        assert!(staged.contains("道路名称"));
        assert!(staged.contains("$DWGCODEPAGE"));
        assert!(staged.contains("3\r\nUTF-8"));
        assert_eq!(std::fs::read(&dxf).unwrap(), original);
        let staged = prepared.path.clone();
        prepared.cleanup();
        assert!(!staged.exists());
    }

    #[test]
    fn prepares_dbf_repair_copy_with_widening_and_blocking() {
        let dir = TestDir::new("dbf-prepare");
        let shape = dir.file("roads.shp");
        let dbf = dir.file("roads.dbf");
        let original_shp = vec![0u8, 1, 2, 3, 4];
        let original_shx = vec![5u8, 6, 7];
        let original_qix = vec![8u8, 9];
        let original_cpg = "Windows-1252".to_string();
        std::fs::write(&shape, &original_shp).unwrap();
        std::fs::write(dir.file("roads.shx"), &original_shx).unwrap();
        std::fs::write(dir.file("roads.qix"), &original_qix).unwrap();
        std::fs::write(dir.file("roads.cpg"), &original_cpg).unwrap();
        let mojibake = "ºÏ²¢Êä³ö";
        let mut padded = cp1252_bytes(mojibake);
        padded.extend_from_slice(b"  ");
        let original_dbf = make_dbf(
            &[dbf_def("NAME", b'C', 10)],
            &[vec![padded.clone()]],
            0,
        );
        std::fs::write(&dbf, &original_dbf).unwrap();

        let prepared =
            prepare_gis_encoding_copy(&shape, Some("CP1252"), &default_options()).unwrap();
        assert_ne!(prepared.path, shape);
        assert_eq!(prepared.open_options, vec!["ENCODING=UTF-8".to_string()]);
        let staged_dir = prepared.path.parent().unwrap().to_path_buf();
        assert_eq!(
            std::fs::read_to_string(staged_dir.join("roads.cpg")).unwrap(),
            "UTF-8"
        );
        let staged_dbf = std::fs::read(staged_dir.join("roads.dbf")).unwrap();
        assert_eq!(u16::from_le_bytes([staged_dbf[8], staged_dbf[9]]), 65);
        assert_eq!(u16::from_le_bytes([staged_dbf[10], staged_dbf[11]]), 13);
        assert_eq!(staged_dbf[32 + 16], 12);
        let header_len = 65usize;
        assert_eq!(
            std::str::from_utf8(&staged_dbf[header_len + 1..header_len + 1 + 12]).unwrap(),
            "合并输出"
        );
        assert_eq!(staged_dbf.last().copied(), Some(0x1a));
        let repair = prepared.repair.clone().unwrap();
        assert!(repair.applied);
        assert_eq!(repair.fields, vec!["NAME".to_string()]);
        assert_eq!(repair.samples[0].before, mojibake);
        assert_eq!(repair.samples[0].after, "合并输出");
        assert_eq!(
            std::fs::read(staged_dir.join("roads.shp")).unwrap(),
            original_shp
        );
        assert_eq!(
            std::fs::read(staged_dir.join("roads.shx")).unwrap(),
            original_shx
        );
        assert_eq!(
            std::fs::read(staged_dir.join("roads.qix")).unwrap(),
            original_qix
        );
        assert_eq!(std::fs::read(&shape).unwrap(), original_shp);
        assert_eq!(std::fs::read(&dbf).unwrap(), original_dbf);
        assert_eq!(
            std::fs::read_to_string(dir.file("roads.cpg")).unwrap(),
            original_cpg
        );
        prepared.cleanup();
        assert!(!staged_dir.exists());

        let bad_dir = TestDir::new("dbf-block");
        let bad_shape = bad_dir.file("roads.shp");
        let bad_dbf = bad_dir.file("roads.dbf");
        std::fs::write(&bad_shape, [1u8]).unwrap();
        std::fs::write(bad_dir.file("roads.cpg"), "UTF-8").unwrap();
        let mut garbled_row = "锟斤拷".as_bytes().to_vec();
        garbled_row.resize(40, b' ');
        let bad_original = make_dbf(
            &[dbf_def("NAME", b'C', 40)],
            &[vec![garbled_row]],
            0,
        );
        std::fs::write(&bad_dbf, &bad_original).unwrap();
        match prepare_gis_encoding_copy(&bad_shape, Some("UTF-8"), &default_options()) {
            Err(crate::GisCoreError::EncodingBlocked(issue)) => {
                assert_eq!(issue.status, "irrecoverable");
                assert_eq!(issue.fields, vec!["NAME".to_string()]);
                assert_eq!(issue.samples[0].before, "锟斤拷");
            }
            other => panic!("expected EncodingBlocked, got {other:?}"),
        }
        assert_eq!(std::fs::read(&bad_dbf).unwrap(), bad_original);

        let report = EncodingPrepareOptions {
            report_only: true,
            ..default_options()
        };
        let reported = prepare_gis_encoding_copy(&bad_shape, Some("UTF-8"), &report).unwrap();
        assert_ne!(reported.path, bad_shape);
        assert!(reported.repair.is_none());
        assert_eq!(reported.issue.as_ref().unwrap().status, "irrecoverable");
        let reported_path = reported.path.clone();
        let reported_dir = reported_path.parent().unwrap().to_path_buf();
        reported.cleanup();
        assert!(!reported_dir.exists());
        assert_eq!(std::fs::read(&bad_dbf).unwrap(), bad_original);
    }

    #[test]
    fn prepares_tab_repair_copy_with_charset_and_lossless_fallback() {
        let dir = TestDir::new("tab-prepare");
        let tab = dir.file("roads.tab");
        let fields = vec![(b"name".to_vec(), "Char", 8usize)];
        let original_tab = make_tab(&fields, "WindowsLatin1", 900);
        let mojibake = "ºÏ²¢Êä³ö";
        let original_dat = make_tab_dat(
            &[(b"name", 8)],
            &[vec![cp1252_bytes(mojibake)]],
        );
        let original_map = vec![3u8, 3, 3];
        let original_id = vec![4u8, 4];
        std::fs::write(&tab, &original_tab).unwrap();
        std::fs::write(dir.file("roads.dat"), &original_dat).unwrap();
        std::fs::write(dir.file("roads.map"), &original_map).unwrap();
        std::fs::write(dir.file("roads.id"), &original_id).unwrap();

        let prepared =
            prepare_gis_encoding_copy(&tab, Some("CP1252"), &default_options()).unwrap();
        assert_ne!(prepared.path, tab);
        let staged_dir = prepared.path.parent().unwrap().to_path_buf();
        let staged_tab = String::from_utf8_lossy(&std::fs::read(&prepared.path).unwrap()).into_owned();
        assert!(staged_tab.contains("!charset UTF-8"));
        assert!(staged_tab.contains("!version 1520"));
        assert!(staged_tab.contains("Charset \"UTF-8\""));
        assert!(staged_tab.contains("name Char (12) ;"));
        assert!(!staged_tab.contains("WindowsLatin1"));
        let staged_dat = std::fs::read(staged_dir.join("roads.dat")).unwrap();
        assert_eq!(staged_dat.len(), 32 + 32 + 1 + 1 + 12 + 1);
        // Byte 16 stores the widened 1-byte width; byte 17 the decimal scale (0
        // for Char) — the rewrite must not corrupt the reserved bytes 18-19.
        assert_eq!(staged_dat[32 + 16], 12);
        assert_eq!(staged_dat[32 + 17], 0);
        let row = &staged_dat[65..65 + 13];
        assert_eq!(std::str::from_utf8(&row[1..13]).unwrap(), "合并输出");
        assert_eq!(
            std::fs::read(staged_dir.join("roads.map")).unwrap(),
            original_map
        );
        assert_eq!(
            std::fs::read(staged_dir.join("roads.id")).unwrap(),
            original_id
        );
        let repair = prepared.repair.clone().unwrap();
        assert!(repair.applied);
        assert_eq!(repair.fields, vec!["name".to_string()]);
        assert_eq!(repair.samples[0].before, mojibake);
        assert_eq!(repair.samples[0].after, "合并输出");
        assert_eq!(std::fs::read(&tab).unwrap(), original_tab);
        assert_eq!(std::fs::read(dir.file("roads.dat")).unwrap(), original_dat);
        prepared.cleanup();
        assert!(!staged_dir.exists());

        let clean_dir = TestDir::new("tab-clean");
        let clean_tab = clean_dir.file("roads.tab");
        let clean_fields = vec![(b"name".to_vec(), "Char", 40usize)];
        let clean_original_tab = make_tab(&clean_fields, "Neutral", 300);
        let clean_dat = make_tab_dat(
            &[(b"name", 40)],
            &[vec!["北京市路".as_bytes().to_vec()]],
        );
        std::fs::write(&clean_tab, &clean_original_tab).unwrap();
        std::fs::write(clean_dir.file("roads.dat"), &clean_dat).unwrap();
        let clean =
            prepare_gis_encoding_copy(&clean_tab, Some("UTF-8"), &default_options()).unwrap();
        assert_ne!(clean.path, clean_tab);
        let staged_clean = String::from_utf8_lossy(&std::fs::read(&clean.path).unwrap()).into_owned();
        assert!(staged_clean.contains("!charset UTF-8"));
        assert!(staged_clean.contains("!version 1520"));
        assert!(!staged_clean.contains("Neutral"));
        assert_eq!(std::fs::read(&clean_tab).unwrap(), clean_original_tab);
        let clean_dir_path = clean.path.parent().unwrap().to_path_buf();
        clean.cleanup();
        assert!(!clean_dir_path.exists());

        let fallback_dir = TestDir::new("tab-fallback");
        let fallback_tab = fallback_dir.file("roads.tab");
        let fallback_fields = vec![(b"name".to_vec(), "Char", 254usize)];
        let fallback_original_tab = make_tab(&fallback_fields, "WindowsLatin1", 900);
        let long_mojibake = "ºÏ²¢Êä³ö".repeat(31);
        let fallback_dat = make_tab_dat(
            &[(b"name", 254)],
            &[vec![cp1252_bytes(&long_mojibake)]],
        );
        std::fs::write(&fallback_tab, &fallback_original_tab).unwrap();
        std::fs::write(fallback_dir.file("roads.dat"), &fallback_dat).unwrap();
        match prepare_gis_encoding_copy(&fallback_tab, Some("CP1252"), &default_options()) {
            Err(crate::GisCoreError::EncodingBlocked(issue)) => {
                assert_eq!(issue.status, "uncertain");
                assert_eq!(issue.fields, vec!["name".to_string()]);
            }
            other => panic!("expected lossless TAB fallback block, got {other:?}"),
        }
        let report = EncodingPrepareOptions {
            report_only: true,
            ..default_options()
        };
        let reported =
            prepare_gis_encoding_copy(&fallback_tab, Some("CP1252"), &report).unwrap();
        assert_eq!(reported.path, fallback_tab);
        assert!(reported.repair.is_none());
        assert_eq!(reported.issue.as_ref().unwrap().status, "uncertain");
        assert!(reported
            .warnings
            .iter()
            .any(|warning| warning.to_lowercase().contains("losslessly")));
        assert_eq!(std::fs::read(&fallback_tab).unwrap(), fallback_original_tab);
        assert_eq!(std::fs::read(fallback_dir.file("roads.dat")).unwrap(), fallback_dat);
    }

    #[test]
    fn preserves_tab_dat_reserved_descriptor_bytes_when_widening_char_fields() {
        let dir = TestDir::new("tab-reserved-bytes");
        let tab = dir.file("roads.tab");
        let fields = vec![(b"name".to_vec(), "Char", 8usize)];
        let original_tab = make_tab(&fields, "WindowsLatin1", 900);
        let mojibake = "ºÏ²¢Êä³ö";
        let mut original_dat = make_tab_dat(
            &[(b"name", 8)],
            &[vec![cp1252_bytes(mojibake)]],
        );
        // Patch the reserved descriptor bytes 18-19 with a sentinel so we can
        // prove the rewrite no longer overwrites them with a 4-byte width write.
        original_dat[32 + 18] = 0xab;
        original_dat[32 + 19] = 0xcd;
        std::fs::write(&tab, &original_tab).unwrap();
        std::fs::write(dir.file("roads.dat"), &original_dat).unwrap();

        let prepared =
            prepare_gis_encoding_copy(&tab, Some("CP1252"), &default_options()).unwrap();
        assert_ne!(prepared.path, tab);
        let staged_dir = prepared.path.parent().unwrap().to_path_buf();
        let staged_dat = std::fs::read(staged_dir.join("roads.dat")).unwrap();
        assert_eq!(staged_dat[32 + 16], 12);
        assert_eq!(staged_dat[32 + 17], 0);
        assert_eq!(staged_dat[32 + 18], 0xab);
        assert_eq!(staged_dat[32 + 19], 0xcd);
        assert_eq!(std::fs::read(&tab).unwrap(), original_tab);
        assert_eq!(std::fs::read(dir.file("roads.dat")).unwrap(), original_dat);
        prepared.cleanup();
        assert!(!staged_dir.exists());
    }

    #[test]
    fn stages_mif_and_mid_repairs_without_changing_source() {
        let dir = TestDir::new("mif-prepare");
        let mif = dir.file("roads.mif");
        let mid = dir.file("roads.mid");
        let mif_raw = "Version 300\r\nCharset \"UTF-8\"\r\nDelimiter \",\"\r\nColumns 1\r\n    name Char(40)\r\nData\r\n\"鍚堝苟杈撳嚭\"\r\n";
        let mid_raw = "\"鍚堝苟杈撳嚭\"\r\n";
        std::fs::write(&mif, mif_raw).unwrap();
        std::fs::write(&mid, mid_raw).unwrap();

        let prepared =
            prepare_gis_encoding_copy(&mif, Some("UTF-8"), &default_options()).unwrap();
        assert_ne!(prepared.path, mif);
        assert!(prepared.repair.as_ref().unwrap().applied);
        let staged_mif = std::fs::read_to_string(&prepared.path).unwrap();
        assert!(staged_mif.contains("\"合并输出\""));
        let staged_mid = prepared
            .path
            .parent()
            .unwrap()
            .join("roads.mid");
        assert_eq!(std::fs::read_to_string(staged_mid).unwrap(), "\"合并输出\"\r\n");
        assert_eq!(std::fs::read_to_string(&mif).unwrap(), mif_raw);
        assert_eq!(std::fs::read_to_string(&mid).unwrap(), mid_raw);
        let staged_dir = prepared.path.parent().unwrap().to_path_buf();
        prepared.cleanup();
        assert!(!staged_dir.exists());
    }

    #[test]
    fn parses_largeint_mif_columns_and_keeps_data_fields_aligned() {
        let dir = TestDir::new("mif-largeint-columns");
        let mif = dir.file("roads.mif");
        let mid = dir.file("roads.mid");
        let mif_raw = "Version 300\r\nCharset \"UTF-8\"\r\nDelimiter \",\"\r\nColumns 3\r\n    name Char(40)\r\n    osm_id LargeInt\r\n    layer Char(40)\r\nData\r\n\"鍚堝苟杈撳嚭\",42,\"鍚堝苟杈撳嚭\"\r\n";
        let mid_raw = "\"鍚堝苟杈撳嚭\",42,\"鍚堝苟杈撳嚭\"\r\n";
        std::fs::write(&mif, mif_raw).unwrap();
        std::fs::write(&mid, mid_raw).unwrap();

        let prepared =
            prepare_gis_encoding_copy(&mif, Some("UTF-8"), &default_options()).unwrap();
        assert_ne!(prepared.path, mif);
        let repair = prepared.repair.as_ref().unwrap();
        assert!(repair.applied);
        assert_eq!(repair.fields, vec!["name".to_string(), "layer".to_string()]);
        // The same row is repaired once in the MIF Data section and once in the companion MID.
        assert_eq!(repair.count, 4);
        let staged_mif = std::fs::read_to_string(&prepared.path).unwrap();
        assert!(staged_mif.contains("\"合并输出\",42,\"合并输出\""));
        assert!(staged_mif.contains("    osm_id LargeInt\r\n"));
        let staged_mid = prepared
            .path
            .parent()
            .unwrap()
            .join("roads.mid");
        assert_eq!(
            std::fs::read_to_string(staged_mid).unwrap(),
            "\"合并输出\",42,\"合并输出\"\r\n"
        );
        assert_eq!(std::fs::read_to_string(&mif).unwrap(), mif_raw);
        assert_eq!(std::fs::read_to_string(&mid).unwrap(), mid_raw);
        let staged_dir = prepared.path.parent().unwrap().to_path_buf();
        prepared.cleanup();
        assert!(!staged_dir.exists());
    }

    #[test]
    fn blocks_geojson_opaque_artifacts_and_supports_report_only() {
        let dir = TestDir::new("geojson-opaque");
        let geojson = dir.file("opaque.geojson");
        let raw = "{\"type\":\"FeatureCollection\",\"crs\":{\"type\":\"name\",\"properties\":{\"name\":\"锟斤拷\"}},\"features\":[{\"type\":\"Feature\",\"properties\":{\"name\":\"road\"},\"geometry\":{\"type\":\"Point\",\"coordinates\":[116.4,39.9],\"foreignMember\":\"ï¿½\"}}]}";
        std::fs::write(&geojson, raw).unwrap();
        match prepare_gis_encoding_copy(&geojson, Some("UTF-8"), &default_options()) {
            Err(crate::GisCoreError::EncodingBlocked(issue)) => {
                assert_eq!(issue.status, "irrecoverable");
                assert!(issue.fields.contains(&"name".to_string()));
                assert!(issue.fields.contains(&"foreignMember".to_string()));
                assert!(issue.samples.iter().any(|sample| sample.before == "锟斤拷"));
                assert!(issue.samples.iter().any(|sample| sample.before == "ï¿½"));
            }
            other => panic!("expected EncodingBlocked, got {other:?}"),
        }
        let report = EncodingPrepareOptions {
            report_only: true,
            ..default_options()
        };
        let reported = prepare_gis_encoding_copy(&geojson, Some("UTF-8"), &report).unwrap();
        assert_eq!(std::fs::read_to_string(&reported.path).unwrap(), raw);
        assert_eq!(
            reported.issue.as_ref().unwrap().status,
            "irrecoverable"
        );
        assert_eq!(std::fs::read_to_string(&geojson).unwrap(), raw);
        reported.cleanup();
    }
}
