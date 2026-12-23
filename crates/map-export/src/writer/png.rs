use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::render::unpremultiply_rgba;
use crate::writer::BandWriter;
use crate::MapExportError;

pub struct PngBandWriter {
    stream_writer: png::StreamWriter<'static, BufWriter<File>>,
    transparent: bool,
    rgb_buf: Vec<u8>,
}

impl PngBandWriter {
    pub fn new(
        temp_path: &Path,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> Result<Self, MapExportError> {
        let file = File::create(temp_path)?;
        let buf_writer = BufWriter::with_capacity(256 * 1024, file);
        let mut encoder = png::Encoder::new(buf_writer, width, height);
        encoder.set_color(if transparent {
            png::ColorType::Rgba
        } else {
            png::ColorType::Rgb
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);

        let info_writer = encoder
            .write_header()
            .map_err(|e| MapExportError::Render(format!("PNG header write failed: {e}")))?;
        let stream_writer = info_writer
            .into_stream_writer()
            .map_err(|e| MapExportError::Render(format!("PNG stream writer init failed: {e}")))?;

        Ok(Self {
            stream_writer,
            transparent,
            rgb_buf: Vec::new(),
        })
    }
}

impl BandWriter for PngBandWriter {
    fn write_band(
        &mut self,
        rgba_premul: &mut [u8],
        width: u32,
        band_rows: u32,
    ) -> Result<(), MapExportError> {
        let expected = (width as usize) * (band_rows as usize) * 4;
        if rgba_premul.len() < expected {
            return Err(MapExportError::Render(
                "Band buffer smaller than expected".to_string(),
            ));
        }
        let slice = &mut rgba_premul[..expected];

        if self.transparent {
            unpremultiply_rgba(slice);
            self.stream_writer
                .write_all(slice)
                .map_err(|e| MapExportError::Render(format!("PNG write failed: {e}")))?;
        } else {
            let rgb_len = (width as usize) * (band_rows as usize) * 3;
            self.rgb_buf.resize(rgb_len, 0);
            for (src, dst) in slice.chunks_exact(4).zip(self.rgb_buf.chunks_exact_mut(3)) {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
            }
            self.stream_writer
                .write_all(&self.rgb_buf)
                .map_err(|e| MapExportError::Render(format!("PNG write failed: {e}")))?;
        }

        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), MapExportError> {
        self.stream_writer
            .finish()
            .map_err(|e| MapExportError::Render(format!("PNG finish failed: {e}")))?;
        Ok(())
    }
}
