pub mod geotiff;
pub mod jpeg;
pub mod pdf;
pub mod png;

use std::path::Path;

use crate::crs::CanvasGeometry;
use crate::spec::{OutputFormat, PrintJobSpec};
use crate::MapExportError;

pub trait BandWriter {
    fn write_band(
        &mut self,
        rgba_premul: &mut [u8],
        width: u32,
        band_rows: u32,
    ) -> Result<(), MapExportError>;

    fn finish(self: Box<Self>) -> Result<(), MapExportError>;
}

pub fn create_band_writer(
    temp_path: &Path,
    spec: &PrintJobSpec,
    geom: &CanvasGeometry,
    gdal_bin: Option<&str>,
) -> Result<Box<dyn BandWriter>, MapExportError> {
    match spec.output.format {
        OutputFormat::Png => {
            let w = png::PngBandWriter::new(
                temp_path,
                geom.width_px,
                geom.height_px,
                spec.output.transparent_background,
            )?;
            Ok(Box::new(w))
        }
        OutputFormat::Jpeg => {
            let w = jpeg::JpegBandWriter::new(
                temp_path,
                geom.width_px,
                geom.height_px,
                spec.output.jpeg_quality,
            )?;
            Ok(Box::new(w))
        }
        OutputFormat::GeoTiff => {
            let w = geotiff::GeoTiffBandWriter::new(
                temp_path,
                geom,
                spec.output.geotiff_compression,
                spec.output.transparent_background,
                gdal_bin,
            )?;
            Ok(Box::new(w))
        }
        OutputFormat::Pdf => {
            let w = pdf::PdfBandWriter::new(
                temp_path,
                geom.width_px,
                geom.height_px,
                spec.page.width_mm,
                spec.page.height_mm,
                spec.output.jpeg_quality,
            )?;
            Ok(Box::new(w))
        }
    }
}
