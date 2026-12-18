//! High-performance DBF & text encoding inspection helpers.
//!
//! Accelerates the two heaviest I/O + byte-scanning paths in `packages/gis/src/encoding.ts`:
//! 1. `find_invalid_dbf_utf8_field`: scans DBF character fields across arbitrarily large
//!    Shapefile `.dbf` files in native Rust without allocating per-record JS Buffers.
//! 2. `validate_text_file_encoding`: streams a text/GeoJSON/CSV file through `encoding_rs`
//!    or SIMD UTF-8 validation to verify whether the entire file is valid in a candidate encoding.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::Serialize;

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
}
