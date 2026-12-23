use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::writer::jpeg::encode_rgba_band_to_jpeg_vec;
use crate::writer::BandWriter;
use crate::MapExportError;

struct PdfBandRecord {
    obj_id: usize,
    y_start: u32,
    band_rows: u32,
}

/// Pure Rust streaming PDF 1.7 writer.
/// Each 512px band is JPEG-encoded immediately and streamed as an `/ImK` XObject,
/// avoiding whole-image memory allocation and producing exact 1:1 physical MediaBox dimensions.
pub struct PdfBandWriter {
    writer: BufWriter<File>,
    byte_pos: u64,
    obj_offsets: Vec<(usize, u64)>,
    width: u32,
    height: u32,
    page_w_pt: f64,
    page_h_pt: f64,
    jpeg_quality: u8,
    y_cursor: u32,
    next_obj_id: usize,
    bands: Vec<PdfBandRecord>,
    jpeg_scratch: Vec<u8>,
}

impl PdfBandWriter {
    pub fn new(
        temp_path: &Path,
        width: u32,
        height: u32,
        width_mm: f64,
        height_mm: f64,
        jpeg_quality: u8,
    ) -> Result<Self, MapExportError> {
        let file = File::create(temp_path)?;
        let writer = BufWriter::with_capacity(256 * 1024, file);
        let page_w_pt = (width_mm * 72.0) / 25.4;
        let page_h_pt = (height_mm * 72.0) / 25.4;

        let mut pdf = Self {
            writer,
            byte_pos: 0,
            obj_offsets: Vec::new(),
            width,
            height,
            page_w_pt,
            page_h_pt,
            jpeg_quality,
            y_cursor: 0,
            next_obj_id: 5, // 1=Catalog, 2=Pages, 3=Page, 4=Contents
            bands: Vec::new(),
            jpeg_scratch: Vec::new(),
        };

        pdf.write_raw(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n")?;
        // 1: Catalog
        pdf.begin_obj(1)?;
        pdf.write_raw(b"<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")?;
        // 2: Pages
        pdf.begin_obj(2)?;
        pdf.write_raw(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n")?;

        Ok(pdf)
    }

    fn write_raw(&mut self, data: &[u8]) -> Result<(), MapExportError> {
        self.writer.write_all(data)?;
        self.byte_pos += data.len() as u64;
        Ok(())
    }

    fn begin_obj(&mut self, obj_id: usize) -> Result<(), MapExportError> {
        self.obj_offsets.push((obj_id, self.byte_pos));
        let hdr = format!("{obj_id} 0 obj\n");
        self.write_raw(hdr.as_bytes())
    }
}

impl BandWriter for PdfBandWriter {
    fn write_band(
        &mut self,
        rgba_premul: &mut [u8],
        width: u32,
        band_rows: u32,
    ) -> Result<(), MapExportError> {
        if width != self.width {
            return Err(MapExportError::Render(
                "Band width mismatch in PDF writer".to_string(),
            ));
        }

        encode_rgba_band_to_jpeg_vec(
            rgba_premul,
            width,
            band_rows,
            self.jpeg_quality,
            &mut self.jpeg_scratch,
        )?;

        let obj_id = self.next_obj_id;
        self.next_obj_id += 1;

        self.begin_obj(obj_id)?;
        let dict = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            width,
            band_rows,
            self.jpeg_scratch.len()
        );
        self.write_raw(dict.as_bytes())?;
        let jpeg_bytes = std::mem::take(&mut self.jpeg_scratch);
        let res = self.write_raw(&jpeg_bytes);
        self.jpeg_scratch = jpeg_bytes;
        res?;
        self.write_raw(b"\nendstream\nendobj\n")?;
        self.jpeg_scratch.clear();

        self.bands.push(PdfBandRecord {
            obj_id,
            y_start: self.y_cursor,
            band_rows,
        });
        self.y_cursor += band_rows;

        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), MapExportError> {
        // 4: Page Content Stream stitching each band 1:1
        let mut content = String::with_capacity(self.bands.len() * 64);
        let total_h = self.height.max(1) as f64;
        for (idx, b) in self.bands.iter().enumerate() {
            let y_top_pt = self.page_h_pt * (1.0 - (b.y_start as f64) / total_h);
            let y_bot_pt =
                self.page_h_pt * (1.0 - ((b.y_start + b.band_rows) as f64) / total_h);
            let band_h_pt = (y_top_pt - y_bot_pt).max(0.0);
            content.push_str(&format!(
                "q\n{:.4} 0 0 {:.4} 0 {:.4} cm\n/Im{} Do\nQ\n",
                self.page_w_pt,
                band_h_pt,
                y_bot_pt,
                idx + 1
            ));
        }

        self.begin_obj(4)?;
        let c_hdr = format!(
            "<< /Length {} >>\nstream\n",
            content.len()
        );
        self.write_raw(c_hdr.as_bytes())?;
        self.write_raw(content.as_bytes())?;
        self.write_raw(b"\nendstream\nendobj\n")?;

        // 3: Page object
        let mut xobj_dict = String::new();
        for (idx, b) in self.bands.iter().enumerate() {
            xobj_dict.push_str(&format!("/Im{} {} 0 R ", idx + 1, b.obj_id));
        }
        self.begin_obj(3)?;
        let page_obj = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Resources << /XObject << {}>> >> /Contents 4 0 R >>\nendobj\n",
            self.page_w_pt, self.page_h_pt, xobj_dict
        );
        self.write_raw(page_obj.as_bytes())?;

        // Sort object offsets by object ID and write xref
        self.obj_offsets.sort_by_key(|(id, _)| *id);
        let max_id = self.next_obj_id - 1;
        let xref_offset = self.byte_pos;
        let xref_hdr = format!("xref\n0 {}\n0000000000 65535 f \n", max_id + 1);
        self.write_raw(xref_hdr.as_bytes())?;
        for id in 1..=max_id {
            let off = self
                .obj_offsets
                .iter()
                .find(|(oid, _)| *oid == id)
                .map(|(_, o)| *o)
                .unwrap_or(0);
            let line = format!("{off:010} 00000 n \n");
            self.write_raw(line.as_bytes())?;
        }

        let trailer = format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            max_id + 1,
            xref_offset
        );
        self.write_raw(trailer.as_bytes())?;
        self.writer.flush()?;
        let file = self
            .writer
            .into_inner()
            .map_err(|e| MapExportError::Io(e.into_error()))?;
        file.sync_all()?;
        Ok(())
    }
}
