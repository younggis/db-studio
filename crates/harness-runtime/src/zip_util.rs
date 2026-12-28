//! Pure-Rust ZIP archive writer and budget-checked reader using crc32fast + flate2.
//! Zero extra crate dependencies; supports Store (0) and Deflate (8).

use std::collections::BTreeSet;
use std::io::{Read, Write};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use harness_core::{ErrorCode, HarnessError};

#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct ZipExtractLimits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
    pub max_depth: usize,
}

impl Default for ZipExtractLimits {
    fn default() -> Self {
        Self {
            max_entries: 1_000,
            max_total_bytes: 128 * 1024 * 1024,
            max_depth: 12,
        }
    }
}

pub fn validate_zip_entry_name(name: &str, max_depth: usize) -> Result<String, HarnessError> {
    let normalized = name.replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains('\0')
        || normalized.contains(':')
    {
        return Err(HarnessError::new(
            ErrorCode::ScopeDenied,
            format!("Unsafe archive entry path '{name}'"),
        ));
    }
    let parts: Vec<&str> = normalized.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.len() > max_depth {
        return Err(HarnessError::new(
            ErrorCode::BudgetExceeded,
            format!("Archive entry '{name}' exceeds max path depth {max_depth}"),
        ));
    }
    for part in &parts {
        if *part == "." || *part == ".." {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                format!("Path traversal in archive entry '{name}'"),
            ));
        }
    }
    Ok(parts.join("/"))
}

pub fn write_zip_bytes(entries: &[ZipEntry]) -> Result<Vec<u8>, HarnessError> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();
    let mut seen = BTreeSet::new();

    for entry in entries {
        let name = validate_zip_entry_name(&entry.name, 32)?;
        if !seen.insert(name.clone()) {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Duplicate archive entry '{name}'"),
            ));
        }
        let name_bytes = name.as_bytes();
        let crc = crc32fast::hash(&entry.data);
        let uncompressed_size = entry.data.len() as u32;

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&entry.data).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Deflate failed: {e}"))
        })?;
        let compressed = encoder.finish().map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Deflate finish failed: {e}"))
        })?;

        let (method, payload): (u16, &[u8]) = if compressed.len() < entry.data.len() {
            (8, &compressed)
        } else {
            (0, &entry.data)
        };
        let compressed_size = payload.len() as u32;
        let local_offset = out.len() as u32;

        // Local file header (30 bytes + name)
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time (deterministic 0)
        out.extend_from_slice(&0x0021u16.to_le_bytes()); // mod date (1980-01-01)
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&compressed_size.to_le_bytes());
        out.extend_from_slice(&uncompressed_size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(payload);

        // Central directory file header (46 bytes + name)
        central_dir.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central_dir.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central_dir.extend_from_slice(&method.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0x0021u16.to_le_bytes());
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&compressed_size.to_le_bytes());
        central_dir.extend_from_slice(&uncompressed_size.to_le_bytes());
        central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central_dir.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central_dir.extend_from_slice(&local_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central_dir.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central_dir);

    // End of central directory record (22 bytes)
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk num
    out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    Ok(out)
}

pub fn read_zip_bytes(bytes: &[u8], limits: ZipExtractLimits) -> Result<Vec<ZipEntry>, HarnessError> {
    if bytes.len() < 22 {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            "Invalid ZIP archive: file too small",
        ));
    }

    // Locate EOCD signature 0x06054b50 scanning backward from end (up to 65557 bytes)
    let min_pos = bytes.len().saturating_sub(65557);
    let mut eocd_pos = None;
    let mut i = bytes.len() - 22;
    loop {
        if u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) == 0x06054b50 {
            eocd_pos = Some(i);
            break;
        }
        if i == min_pos {
            break;
        }
        i -= 1;
    }
    let eocd = eocd_pos.ok_or_else(|| {
        HarnessError::new(ErrorCode::InvalidParams, "Invalid ZIP archive: EOCD not found")
    })?;

    let entry_count = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        bytes[eocd + 12],
        bytes[eocd + 13],
        bytes[eocd + 14],
        bytes[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;

    if entry_count > limits.max_entries {
        return Err(HarnessError::new(
            ErrorCode::BudgetExceeded,
            format!(
                "ZIP archive has {} entries, exceeding limit {}",
                entry_count, limits.max_entries
            ),
        ));
    }
    if cd_offset + cd_size > bytes.len() {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            "Invalid ZIP archive: central directory out of bounds",
        ));
    }

    let mut entries = Vec::with_capacity(entry_count);
    let mut seen = BTreeSet::new();
    let mut total_uncompressed = 0u64;
    let mut pos = cd_offset;

    for _ in 0..entry_count {
        if pos + 46 > bytes.len()
            || u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                != 0x02014b50
        {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Invalid ZIP central directory entry",
            ));
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let expected_crc = u32::from_le_bytes([
            bytes[pos + 16],
            bytes[pos + 17],
            bytes[pos + 18],
            bytes[pos + 19],
        ]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as usize;
        let uncomp_size = u32::from_le_bytes([
            bytes[pos + 24],
            bytes[pos + 25],
            bytes[pos + 26],
            bytes[pos + 27],
        ]) as u64;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;

        if pos + 46 + name_len + extra_len + comment_len > bytes.len() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Truncated ZIP central directory entry",
            ));
        }
        let raw_name = std::str::from_utf8(&bytes[pos + 46..pos + 46 + name_len]).map_err(|_| {
            HarnessError::new(ErrorCode::InvalidParams, "Non-UTF-8 ZIP entry name")
        })?;
        pos += 46 + name_len + extra_len + comment_len;

        if raw_name.ends_with('/') {
            continue;
        }
        let name = validate_zip_entry_name(raw_name, limits.max_depth)?;
        if !seen.insert(name.clone()) {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Duplicate ZIP entry '{name}'"),
            ));
        }

        total_uncompressed = total_uncompressed.saturating_add(uncomp_size);
        if total_uncompressed > limits.max_total_bytes {
            return Err(HarnessError::new(
                ErrorCode::BudgetExceeded,
                format!(
                    "ZIP uncompressed size exceeds limit of {} bytes",
                    limits.max_total_bytes
                ),
            ));
        }

        if local_offset + 30 > bytes.len()
            || u32::from_le_bytes([
                bytes[local_offset],
                bytes[local_offset + 1],
                bytes[local_offset + 2],
                bytes[local_offset + 3],
            ]) != 0x04034b50
        {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Invalid ZIP local file header",
            ));
        }
        let lh_name_len =
            u16::from_le_bytes([bytes[local_offset + 26], bytes[local_offset + 27]]) as usize;
        let lh_extra_len =
            u16::from_le_bytes([bytes[local_offset + 28], bytes[local_offset + 29]]) as usize;
        let data_start = local_offset + 30 + lh_name_len + lh_extra_len;
        let data_end = data_start.saturating_add(comp_size);
        if data_end > bytes.len() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Truncated ZIP entry payload",
            ));
        }
        let compressed_slice = &bytes[data_start..data_end];
        let mut data = Vec::new();
        match method {
            0 => data.extend_from_slice(compressed_slice),
            8 => {
                let mut dec = DeflateDecoder::new(compressed_slice)
                    .take(limits.max_total_bytes.saturating_add(1));
                dec.read_to_end(&mut data).map_err(|e| {
                    HarnessError::new(ErrorCode::InvalidParams, format!("Deflate decode error: {e}"))
                })?;
                if data.len() as u64 > limits.max_total_bytes {
                    return Err(HarnessError::new(
                        ErrorCode::BudgetExceeded,
                        "Decompressed ZIP entry exceeded byte budget",
                    ));
                }
            }
            other => {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Unsupported ZIP compression method {other}"),
                ));
            }
        }
        let actual_crc = crc32fast::hash(&data);
        if actual_crc != expected_crc {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("CRC32 mismatch for ZIP entry '{name}'"),
            ));
        }
        entries.push(ZipEntry { name, data });
    }

    Ok(entries)
}
