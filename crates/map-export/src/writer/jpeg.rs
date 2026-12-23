use std::f32::consts::PI;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::writer::BandWriter;
use crate::MapExportError;

/// Zig-zag scan order from 8x8 natural row-major indices to zig-zag index.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10,
    17, 24, 32, 25, 18, 11, 4, 5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

/// Standard JPEG Annex K Luminance quantization table (natural row-major order).
const STD_LUMINANCE_QT: [u32; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61,
    12, 12, 14, 19, 26, 58, 60, 55,
    14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77,
    24, 35, 55, 64, 81, 104, 113, 92,
    49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// Standard JPEG Annex K Chrominance quantization table (natural row-major order).
const STD_CHROMINANCE_QT: [u32; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99,
    18, 21, 26, 66, 99, 99, 99, 99,
    24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
];

// Standard JPEG Annex K Huffman tables
const STD_DC_LUM_NRCODES: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const STD_DC_LUM_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

const STD_DC_CHR_NRCODES: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const STD_DC_CHR_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

const STD_AC_LUM_NRCODES: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const STD_AC_LUM_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12,
    0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08,
    0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16,
    0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
    0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
    0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79,
    0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98,
    0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6,
    0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4,
    0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea,
    0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

const STD_AC_CHR_NRCODES: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const STD_AC_CHR_VALUES: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21,
    0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91,
    0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34,
    0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38,
    0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58,
    0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78,
    0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96,
    0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4,
    0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2,
    0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9,
    0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

#[derive(Clone, Copy, Default)]
struct HuffCode {
    code: u16,
    len: u8,
}

fn build_huffman_lut(nrcodes: &[u8; 16], values: &[u8]) -> [HuffCode; 256] {
    let mut lut = [HuffCode::default(); 256];
    let mut code: u16 = 0;
    let mut val_idx = 0usize;
    for (bits_minus_1, &count) in nrcodes.iter().enumerate() {
        let bit_len = (bits_minus_1 + 1) as u8;
        for _ in 0..count {
            let sym = values[val_idx] as usize;
            lut[sym] = HuffCode { code, len: bit_len };
            code += 1;
            val_idx += 1;
        }
        code <<= 1;
    }
    lut
}

fn build_scaled_qt(base: &[u32; 64], quality: u8) -> [u8; 64] {
    let q = (quality as u32).clamp(1, 100);
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    let mut out = [0u8; 64];
    for i in 0..64 {
        let v = ((base[i] * scale + 50) / 100).clamp(1, 255);
        out[i] = v as u8;
    }
    out
}

fn build_dct_basis() -> [[f32; 8]; 8] {
    let mut t = [[0.0f32; 8]; 8];
    let inv_sqrt2 = 1.0 / 2.0f32.sqrt();
    for u in 0..8 {
        let cu = if u == 0 { inv_sqrt2 } else { 1.0 };
        for x in 0..8 {
            t[u][x] = 0.5 * cu * (((2 * x + 1) * u) as f32 * PI / 16.0).cos();
        }
    }
    t
}

pub fn encode_rgba_band_to_jpeg_vec(
    rgba_premul: &[u8],
    width: u32,
    band_rows: u32,
    quality: u8,
    out: &mut Vec<u8>,
) -> Result<(), MapExportError> {
    if width == 0 || band_rows == 0 || width > 65535 || band_rows > 65535 {
        return Err(MapExportError::InvalidSpec(format!(
            "JPEG strip dimensions {width}x{band_rows} out of baseline range"
        )));
    }
    let expected = (width as usize) * (band_rows as usize) * 4;
    if rgba_premul.len() < expected {
        return Err(MapExportError::Render(
            "Band buffer smaller than expected for JPEG strip".to_string(),
        ));
    }

    out.clear();
    let qt_lum = build_scaled_qt(&STD_LUMINANCE_QT, quality);
    let qt_chr = build_scaled_qt(&STD_CHROMINANCE_QT, quality);
    let mut core = JpegEncoderCore::new(out, width, band_rows, qt_lum, qt_chr)?;
    let row_bytes = (width as usize) * 3;
    let rgba_row_bytes = (width as usize) * 4;
    let mut strip_rgb = vec![0u8; 16 * row_bytes];
    let mut src_row = 0usize;
    let total_rows = band_rows as usize;
    while src_row < total_rows {
        let rows_in_mcu = (total_rows - src_row).min(16);
        let src_start = src_row * rgba_row_bytes;
        let src_end = (src_row + rows_in_mcu) * rgba_row_bytes;
        for (src, dst) in rgba_premul[src_start..src_end]
            .chunks_exact(4)
            .zip(strip_rgb[..rows_in_mcu * row_bytes].chunks_exact_mut(3))
        {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
        }
        core.encode_mcu_strip(&strip_rgb, rows_in_mcu as u32)?;
        src_row += rows_in_mcu;
    }
    core.finish_stream()?;
    Ok(())
}

/// Pure Rust streaming Baseline JPEG (4:2:0) encoder.
/// Processes 16-row MCU strips directly into a buffered file stream (peak buffer < 2 MiB).
pub struct JpegBandWriter {
    core: JpegEncoderCore<BufWriter<File>>,
    width: u32,
    strip_rgb: Vec<u8>,
    carry_rows: u32,
}

impl JpegBandWriter {
    pub fn new(
        temp_path: &Path,
        width: u32,
        height: u32,
        quality: u8,
    ) -> Result<Self, MapExportError> {
        if width == 0 || height == 0 || width > 65535 || height > 65535 {
            return Err(MapExportError::InvalidSpec(format!(
                "JPEG dimensions {width}x{height} out of baseline range (1..=65535)"
            )));
        }
        let file = File::create(temp_path)?;
        let writer = BufWriter::with_capacity(256 * 1024, file);
        let qt_lum = build_scaled_qt(&STD_LUMINANCE_QT, quality);
        let qt_chr = build_scaled_qt(&STD_CHROMINANCE_QT, quality);
        let core = JpegEncoderCore::new(writer, width, height, qt_lum, qt_chr)?;

        Ok(Self {
            core,
            width,
            strip_rgb: vec![0u8; 16 * (width as usize) * 3],
            carry_rows: 0,
        })
    }
}

impl BandWriter for JpegBandWriter {
    fn write_band(
        &mut self,
        rgba_premul: &mut [u8],
        width: u32,
        band_rows: u32,
    ) -> Result<(), MapExportError> {
        if width != self.width {
            return Err(MapExportError::Render(
                "Band width mismatch in JPEG writer".to_string(),
            ));
        }
        let expected = (width as usize) * (band_rows as usize) * 4;
        if rgba_premul.len() < expected {
            return Err(MapExportError::Render(
                "Band buffer smaller than expected".to_string(),
            ));
        }

        let row_bytes = (width as usize) * 3;
        let rgba_row_bytes = (width as usize) * 4;
        let mut src_row = 0usize;
        let total_in_rows = band_rows as usize;

        while src_row < total_in_rows {
            let need = (16 - self.carry_rows as usize).min(total_in_rows - src_row);
            let dst_start = (self.carry_rows as usize) * row_bytes;
            let src_start = src_row * rgba_row_bytes;
            let src_end = (src_row + need) * rgba_row_bytes;
            for (src, dst) in rgba_premul[src_start..src_end]
                .chunks_exact(4)
                .zip(self.strip_rgb[dst_start..dst_start + need * row_bytes].chunks_exact_mut(3))
            {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
            }
            self.carry_rows += need as u32;
            src_row += need;

            if self.carry_rows == 16 {
                self.core.encode_mcu_strip(&self.strip_rgb, 16)?;
                self.carry_rows = 0;
            }
        }

        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), MapExportError> {
        if self.carry_rows > 0 {
            let avail = self.carry_rows;
            self.core.encode_mcu_strip(&self.strip_rgb, avail)?;
            self.carry_rows = 0;
        }
        self.core.finish_stream()?;
        let mut writer = self.core.into_inner();
        writer.flush()?;
        let file = writer
            .into_inner()
            .map_err(|e| MapExportError::Io(e.into_error()))?;
        file.sync_all()?;
        Ok(())
    }
}

struct JpegEncoderCore<W: Write> {
    writer: W,
    width: u32,
    inv_qt_lum_zz: [f32; 64],
    inv_qt_chr_zz: [f32; 64],
    dc_lum_lut: [HuffCode; 256],
    dc_chr_lut: [HuffCode; 256],
    ac_lum_lut: [HuffCode; 256],
    ac_chr_lut: [HuffCode; 256],
    dct_t: [[f32; 8]; 8],
    prev_dc: [i32; 3],
    bit_buf: u32,
    bit_count: u8,
}

impl<W: Write> JpegEncoderCore<W> {
    fn new(
        mut writer: W,
        width: u32,
        height: u32,
        qt_lum: [u8; 64],
        qt_chr: [u8; 64],
    ) -> Result<Self, MapExportError> {
        let mut inv_qt_lum_zz = [0.0f32; 64];
        let mut inv_qt_chr_zz = [0.0f32; 64];
        for zz in 0..64 {
            let nat = ZIGZAG[zz];
            inv_qt_lum_zz[zz] = 1.0 / (qt_lum[nat] as f32);
            inv_qt_chr_zz[zz] = 1.0 / (qt_chr[nat] as f32);
        }

        write_jpeg_headers(&mut writer, width as u16, height as u16, &qt_lum, &qt_chr)?;

        Ok(Self {
            writer,
            width,
            inv_qt_lum_zz,
            inv_qt_chr_zz,
            dc_lum_lut: build_huffman_lut(&STD_DC_LUM_NRCODES, &STD_DC_LUM_VALUES),
            dc_chr_lut: build_huffman_lut(&STD_DC_CHR_NRCODES, &STD_DC_CHR_VALUES),
            ac_lum_lut: build_huffman_lut(&STD_AC_LUM_NRCODES, &STD_AC_LUM_VALUES),
            ac_chr_lut: build_huffman_lut(&STD_AC_CHR_NRCODES, &STD_AC_CHR_VALUES),
            dct_t: build_dct_basis(),
            prev_dc: [0; 3],
            bit_buf: 0,
            bit_count: 0,
        })
    }

    fn finish_stream(&mut self) -> Result<(), MapExportError> {
        self.flush_bits()?;
        self.writer.write_all(&[0xFF, 0xD9])?; // EOI
        Ok(())
    }

    fn into_inner(self) -> W {
        self.writer
    }

    fn encode_mcu_strip(&mut self, rgb_rows: &[u8], avail_rows: u32) -> Result<(), MapExportError> {
        let w = self.width as usize;
        let stride = w * 3;
        let mcus_x = w.div_ceil(16);

        let mut y_block = [0.0f32; 64];
        let mut cb_block = [0.0f32; 64];
        let mut cr_block = [0.0f32; 64];

        for mcu_x in 0..mcus_x {
            let base_x = mcu_x * 16;

            // 4 Luminance blocks: (0,0), (8,0), (0,8), (8,8)
            for by in 0..2 {
                for bx in 0..2 {
                    let ox = base_x + bx * 8;
                    let oy = by * 8;
                    for dy in 0..8 {
                        let sy = (oy + dy).min((avail_rows as usize).saturating_sub(1));
                        let row_off = sy * stride;
                        for dx in 0..8 {
                            let sx = (ox + dx).min(w - 1);
                            let idx = row_off + sx * 3;
                            let r = rgb_rows[idx] as f32;
                            let g = rgb_rows[idx + 1] as f32;
                            let b = rgb_rows[idx + 2] as f32;
                            y_block[dy * 8 + dx] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                        }
                    }
                    self.encode_block(0, &y_block, true)?;
                }
            }

            // Cb & Cr 8x8 blocks (2x2 average over 16x16 MCU)
            for cy in 0..8 {
                let sy0 = (cy * 2).min((avail_rows as usize).saturating_sub(1));
                let sy1 = (cy * 2 + 1).min((avail_rows as usize).saturating_sub(1));
                let row0 = sy0 * stride;
                let row1 = sy1 * stride;
                for cx in 0..8 {
                    let sx0 = (base_x + cx * 2).min(w - 1);
                    let sx1 = (base_x + cx * 2 + 1).min(w - 1);

                    let i00 = row0 + sx0 * 3;
                    let i10 = row0 + sx1 * 3;
                    let i01 = row1 + sx0 * 3;
                    let i11 = row1 + sx1 * 3;

                    let r = 0.25
                        * (rgb_rows[i00] as f32
                            + rgb_rows[i10] as f32
                            + rgb_rows[i01] as f32
                            + rgb_rows[i11] as f32);
                    let g = 0.25
                        * (rgb_rows[i00 + 1] as f32
                            + rgb_rows[i10 + 1] as f32
                            + rgb_rows[i01 + 1] as f32
                            + rgb_rows[i11 + 1] as f32);
                    let b = 0.25
                        * (rgb_rows[i00 + 2] as f32
                            + rgb_rows[i10 + 2] as f32
                            + rgb_rows[i01 + 2] as f32
                            + rgb_rows[i11 + 2] as f32);

                    let pos = cy * 8 + cx;
                    cb_block[pos] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                    cr_block[pos] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                }
            }

            self.encode_block(1, &cb_block, false)?;
            self.encode_block(2, &cr_block, false)?;
        }

        Ok(())
    }

    fn encode_block(
        &mut self,
        comp_idx: usize,
        spatial: &[f32; 64],
        is_lum: bool,
    ) -> Result<(), MapExportError> {
        // 2D Forward DCT: tmp = T * spatial, dct = tmp * T^T
        let mut tmp = [0.0f32; 64];
        for i in 0..8 {
            let ti = &self.dct_t[i];
            for j in 0..8 {
                let mut sum = 0.0f32;
                for k in 0..8 {
                    sum += ti[k] * spatial[k * 8 + j];
                }
                tmp[i * 8 + j] = sum;
            }
        }

        let mut dct = [0.0f32; 64];
        for i in 0..8 {
            let row = &tmp[i * 8..(i + 1) * 8];
            for j in 0..8 {
                let tj = &self.dct_t[j];
                let mut sum = 0.0f32;
                for k in 0..8 {
                    sum += row[k] * tj[k];
                }
                dct[i * 8 + j] = sum;
            }
        }

        let inv_qt = if is_lum {
            &self.inv_qt_lum_zz
        } else {
            &self.inv_qt_chr_zz
        };

        let mut zz_q = [0i32; 64];
        for zz in 0..64 {
            zz_q[zz] = (dct[ZIGZAG[zz]] * inv_qt[zz]).round() as i32;
        }

        let dc_lut = if is_lum {
            self.dc_lum_lut
        } else {
            self.dc_chr_lut
        };
        let ac_lut = if is_lum {
            self.ac_lum_lut
        } else {
            self.ac_chr_lut
        };

        // Encode DC diff
        let diff = zz_q[0] - self.prev_dc[comp_idx];
        self.prev_dc[comp_idx] = zz_q[0];
        if diff == 0 {
            let hc = dc_lut[0];
            self.write_bits(hc.code, hc.len)?;
        } else {
            let (cat, bits) = encode_vli(diff);
            let hc = dc_lut[cat as usize];
            self.write_bits(hc.code, hc.len)?;
            self.write_bits(bits, cat)?;
        }

        // Encode AC coefficients
        let mut last_nonzero = 63usize;
        while last_nonzero > 0 && zz_q[last_nonzero] == 0 {
            last_nonzero -= 1;
        }
        if last_nonzero == 0 {
            let eob = ac_lut[0x00];
            self.write_bits(eob.code, eob.len)?;
            return Ok(());
        }

        let mut i = 1usize;
        while i <= last_nonzero {
            let mut zeros = 0usize;
            while i <= last_nonzero && zz_q[i] == 0 {
                zeros += 1;
                i += 1;
            }
            while zeros >= 16 {
                let zrl = ac_lut[0xF0];
                self.write_bits(zrl.code, zrl.len)?;
                zeros -= 16;
            }
            let (cat, bits) = encode_vli(zz_q[i]);
            let sym = ((zeros as u8) << 4) | cat;
            let hc = ac_lut[sym as usize];
            self.write_bits(hc.code, hc.len)?;
            self.write_bits(bits, cat)?;
            i += 1;
        }

        if last_nonzero < 63 {
            let eob = ac_lut[0x00];
            self.write_bits(eob.code, eob.len)?;
        }

        Ok(())
    }

    #[inline]
    fn write_bits(&mut self, bits: u16, count: u8) -> Result<(), MapExportError> {
        if count == 0 {
            return Ok(());
        }
        self.bit_buf = (self.bit_buf << count) | ((bits as u32) & ((1u32 << count) - 1));
        self.bit_count += count;
        while self.bit_count >= 8 {
            self.bit_count -= 8;
            let byte = ((self.bit_buf >> self.bit_count) & 0xFF) as u8;
            self.writer.write_all(&[byte])?;
            if byte == 0xFF {
                self.writer.write_all(&[0x00])?;
            }
        }
        Ok(())
    }

    fn flush_bits(&mut self) -> Result<(), MapExportError> {
        if self.bit_count > 0 {
            let pad = 8 - self.bit_count;
            let pad_bits = ((1u16) << pad) - 1;
            self.write_bits(pad_bits, pad)?;
        }
        Ok(())
    }
}

#[inline]
fn encode_vli(val: i32) -> (u8, u16) {
    let abs_v = val.unsigned_abs();
    let bits = (32 - abs_v.leading_zeros()) as u8;
    let code = if val >= 0 {
        val as u16
    } else {
        ((val - 1) & ((1i32 << bits) - 1)) as u16
    };
    (bits, code)
}

fn write_jpeg_headers<W: Write>(
    w: &mut W,
    width: u16,
    height: u16,
    qt_lum: &[u8; 64],
    qt_chr: &[u8; 64],
) -> Result<(), MapExportError> {
    // SOI
    w.write_all(&[0xFF, 0xD8])?;

    // APP0 (JFIF 1.01)
    w.write_all(&[
        0xFF, 0xE0, 0x00, 0x10,
        b'J', b'F', b'I', b'F', 0x00,
        0x01, 0x01, 0x00,
        0x00, 0x01, 0x00, 0x01,
        0x00, 0x00,
    ])?;

    // DQT (Luminance id=0, Chrominance id=1) in zig-zag order
    write_dqt(w, 0, qt_lum)?;
    write_dqt(w, 1, qt_chr)?;

    // SOF0 (Baseline DCT, 3 components YCbCr 4:2:0)
    w.write_all(&[
        0xFF, 0xC0, 0x00, 0x11,
        8, // 8 bits/sample
        (height >> 8) as u8, (height & 0xFF) as u8,
        (width >> 8) as u8, (width & 0xFF) as u8,
        3,
        1, 0x22, 0, // Y: 2x2 sampling, QT 0
        2, 0x11, 1, // Cb: 1x1 sampling, QT 1
        3, 0x11, 1, // Cr: 1x1 sampling, QT 1
    ])?;

    // DHT (4 standard tables)
    write_dht(w, 0x00, &STD_DC_LUM_NRCODES, &STD_DC_LUM_VALUES)?;
    write_dht(w, 0x10, &STD_AC_LUM_NRCODES, &STD_AC_LUM_VALUES)?;
    write_dht(w, 0x01, &STD_DC_CHR_NRCODES, &STD_DC_CHR_VALUES)?;
    write_dht(w, 0x11, &STD_AC_CHR_NRCODES, &STD_AC_CHR_VALUES)?;

    // SOS
    w.write_all(&[
        0xFF, 0xDA, 0x00, 0x0C,
        3,
        1, 0x00, // Y: DC 0, AC 0
        2, 0x11, // Cb: DC 1, AC 1
        3, 0x11, // Cr: DC 1, AC 1
        0x00, 0x3F, 0x00,
    ])?;

    Ok(())
}

fn write_dqt<W: Write>(w: &mut W, table_id: u8, qt_nat: &[u8; 64]) -> Result<(), MapExportError> {
    w.write_all(&[0xFF, 0xDB, 0x00, 67, table_id])?;
    let mut zz_bytes = [0u8; 64];
    for zz in 0..64 {
        zz_bytes[zz] = qt_nat[ZIGZAG[zz]];
    }
    w.write_all(&zz_bytes)?;
    Ok(())
}

fn write_dht<W: Write>(
    w: &mut W,
    ht_info: u8,
    nrcodes: &[u8; 16],
    values: &[u8],
) -> Result<(), MapExportError> {
    let len = (2 + 1 + 16 + values.len()) as u16;
    w.write_all(&[0xFF, 0xC4, (len >> 8) as u8, (len & 0xFF) as u8, ht_info])?;
    w.write_all(nrcodes)?;
    w.write_all(values)?;
    Ok(())
}
