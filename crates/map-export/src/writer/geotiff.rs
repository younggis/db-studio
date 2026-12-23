use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;

use gis_core::gdal_ffi::GdalGeoTiffWriter;
use gis_core::GisCoreError;
use tiff::encoder::compression::{CompressionAlgorithm, Deflate, Lzw};
use tiff::encoder::{TiffEncoder, TiffKind, TiffKindBig, TiffKindStandard};
use tiff::tags::Tag;

use crate::crs::CanvasGeometry;
use crate::render::unpremultiply_rgba;
use crate::spec::{GeoTiffCompression, DEFAULT_BAND_HEIGHT_PX};
use crate::writer::BandWriter;
use crate::MapExportError;

pub struct GeoTiffBandWriter {
    inner: GeoTiffBackend,
    transparent: bool,
    rgb_buf: Vec<u8>,
}

enum GeoTiffBackend {
    Gdal {
        writer: GdalGeoTiffWriter,
        y_offset: i32,
    },
    RustFallback(RustGeoTiffHandle),
}

struct RustGeoTiffHandle {
    tx: Option<SyncSender<Vec<u8>>>,
    recycle_rx: Receiver<Vec<u8>>,
    join: Option<JoinHandle<Result<(), MapExportError>>>,
}

impl GeoTiffBandWriter {
    pub fn new(
        temp_path: &Path,
        geom: &CanvasGeometry,
        compression: GeoTiffCompression,
        transparent: bool,
        gdal_bin: Option<&str>,
    ) -> Result<Self, MapExportError> {
        let gt = [
            geom.fitted_extent_3857[0],
            geom.meters_per_px,
            0.0,
            geom.fitted_extent_3857[3],
            0.0,
            -geom.meters_per_px,
        ];
        let bands = if transparent { 4 } else { 3 };
        let comp_str = match compression {
            GeoTiffCompression::Lzw => "LZW",
            GeoTiffCompression::Deflate => "DEFLATE",
            GeoTiffCompression::None => "NONE",
        };
        let path_str = temp_path.to_string_lossy().into_owned();

        match GdalGeoTiffWriter::create(
            &path_str,
            geom.width_px as i32,
            geom.height_px as i32,
            bands,
            comp_str,
            gt,
            3857,
            gdal_bin,
        ) {
            Ok(writer) => Ok(Self {
                inner: GeoTiffBackend::Gdal {
                    writer,
                    y_offset: 0,
                },
                transparent,
                rgb_buf: Vec::new(),
            }),
            Err(GisCoreError::GdalUnavailable(_)) => {
                Self::new_rust_fallback(temp_path, geom, compression, transparent)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn new_rust_fallback(
        temp_path: &Path,
        geom: &CanvasGeometry,
        compression: GeoTiffCompression,
        transparent: bool,
    ) -> Result<Self, MapExportError> {
        let handle = spawn_rust_geotiff_thread(
            temp_path.to_path_buf(),
            geom.width_px,
            geom.height_px,
            geom.fitted_extent_3857[0],
            geom.fitted_extent_3857[3],
            geom.meters_per_px,
            compression,
            transparent,
        )?;
        Ok(Self {
            inner: GeoTiffBackend::RustFallback(handle),
            transparent,
            rgb_buf: Vec::new(),
        })
    }
}

impl BandWriter for GeoTiffBandWriter {
    fn write_band(
        &mut self,
        rgba_premul: &mut [u8],
        width: u32,
        band_rows: u32,
    ) -> Result<(), MapExportError> {
        let expected = (width as usize) * (band_rows as usize) * 4;
        if rgba_premul.len() < expected {
            return Err(MapExportError::Render(
                "Band buffer smaller than expected for GeoTIFF".to_string(),
            ));
        }
        let slice = &mut rgba_premul[..expected];

        if self.transparent {
            unpremultiply_rgba(slice);
        } else {
            let rgb_len = (width as usize) * (band_rows as usize) * 3;
            self.rgb_buf.resize(rgb_len, 0);
            for (src, dst) in slice.chunks_exact(4).zip(self.rgb_buf.chunks_exact_mut(3)) {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
            }
        }

        match &mut self.inner {
            GeoTiffBackend::Gdal { writer, y_offset } => {
                let bytes: &[u8] = if self.transparent { slice } else { &self.rgb_buf };
                writer.write_band(*y_offset, band_rows as i32, bytes)?;
                *y_offset += band_rows as i32;
                Ok(())
            }
            GeoTiffBackend::RustFallback(handle) => {
                let mut send_buf = handle.recycle_rx.try_recv().unwrap_or_default();
                if self.transparent {
                    send_buf.clear();
                    send_buf.extend_from_slice(slice);
                } else {
                    send_buf.clear();
                    send_buf.extend_from_slice(&self.rgb_buf);
                }
                let tx = handle.tx.as_ref().ok_or_else(|| {
                    MapExportError::Render("GeoTIFF writer channel closed".to_string())
                })?;
                tx.send(send_buf).map_err(|_| {
                    MapExportError::Render("GeoTIFF fallback worker terminated".to_string())
                })?;
                Ok(())
            }
        }
    }

    fn finish(self: Box<Self>) -> Result<(), MapExportError> {
        match self.inner {
            GeoTiffBackend::Gdal { writer, .. } => {
                writer.finish()?;
                Ok(())
            }
            GeoTiffBackend::RustFallback(mut handle) => {
                drop(handle.tx.take());
                if let Some(join) = handle.join.take() {
                    join.join().map_err(|_| {
                        MapExportError::Render("GeoTIFF fallback thread panicked".to_string())
                    })??;
                }
                Ok(())
            }
        }
    }
}

impl Drop for RustGeoTiffHandle {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_rust_geotiff_thread(
    temp_path: std::path::PathBuf,
    width: u32,
    height: u32,
    fit_min_mx: f64,
    fit_max_my: f64,
    meters_per_px: f64,
    compression: GeoTiffCompression,
    transparent: bool,
) -> Result<RustGeoTiffHandle, MapExportError> {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(0);
    let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), MapExportError>>(1);

    let join = std::thread::spawn(move || {
        let file = match File::create(&temp_path) {
            Ok(f) => f,
            Err(e) => {
                let _ = init_tx.send(Err(e.into()));
                return Ok(());
            }
        };
        let writer = BufWriter::with_capacity(256 * 1024, file);
        let bands = if transparent { 4u64 } else { 3u64 };
        let raw_bytes = (width as u64) * (height as u64) * bands;
        let use_big = raw_bytes > 3_758_096_384; // > 3.5 GiB

        let _ = init_tx.send(Ok(()));

        if use_big {
            let mut tiff = TiffEncoder::new_big(writer)
                .map_err(|e| MapExportError::Render(format!("BigTIFF init failed: {e}")))?;
            write_tiff_stream::<_, TiffKindBig>(
                &mut tiff,
                width,
                height,
                fit_min_mx,
                fit_max_my,
                meters_per_px,
                compression,
                transparent,
                &rx,
                &recycle_tx,
            )?;
        } else {
            let mut tiff = TiffEncoder::new(writer)
                .map_err(|e| MapExportError::Render(format!("TIFF init failed: {e}")))?;
            write_tiff_stream::<_, TiffKindStandard>(
                &mut tiff,
                width,
                height,
                fit_min_mx,
                fit_max_my,
                meters_per_px,
                compression,
                transparent,
                &rx,
                &recycle_tx,
            )?;
        }

        Ok(())
    });

    init_rx
        .recv()
        .map_err(|_| MapExportError::Render("GeoTIFF worker failed to initialize".to_string()))??;

    Ok(RustGeoTiffHandle {
        tx: Some(tx),
        recycle_rx,
        join: Some(join),
    })
}

#[allow(clippy::too_many_arguments)]
fn write_tiff_stream<W: std::io::Write + std::io::Seek, K: TiffKind>(
    tiff: &mut TiffEncoder<W, K>,
    width: u32,
    height: u32,
    fit_min_mx: f64,
    fit_max_my: f64,
    meters_per_px: f64,
    compression: GeoTiffCompression,
    transparent: bool,
    rx: &Receiver<Vec<u8>>,
    recycle_tx: &SyncSender<Vec<u8>>,
) -> Result<(), MapExportError> {
    let mut dir = tiff
        .image_directory()
        .map_err(|e| MapExportError::Render(format!("TIFF IFD init failed: {e}")))?;

    let comp_tag: u16 = match compression {
        GeoTiffCompression::None => 1,
        GeoTiffCompression::Lzw => 5,
        GeoTiffCompression::Deflate => 8,
    };

    dir.write_tag(Tag::ImageWidth, width)
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::ImageLength, height)
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::Compression, comp_tag)
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::PhotometricInterpretation, 2u16) // RGB
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::RowsPerStrip, DEFAULT_BAND_HEIGHT_PX)
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::PlanarConfiguration, 1u16) // Chunky
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::XResolution, tiff::encoder::Rational { n: 1, d: 1 })
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::YResolution, tiff::encoder::Rational { n: 1, d: 1 })
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    dir.write_tag(Tag::ResolutionUnit, 1u16)
        .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;

    if transparent {
        dir.write_tag(Tag::SamplesPerPixel, 4u16)
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
        dir.write_tag(Tag::BitsPerSample, &[8u16, 8, 8, 8][..])
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
        dir.write_tag(Tag::SampleFormat, &[1u16, 1, 1, 1][..])
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
        dir.write_tag(Tag::ExtraSamples, &[2u16][..]) // Unassociated alpha
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    } else {
        dir.write_tag(Tag::SamplesPerPixel, 3u16)
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
        dir.write_tag(Tag::BitsPerSample, &[8u16, 8, 8][..])
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
        dir.write_tag(Tag::SampleFormat, &[1u16, 1, 1][..])
            .map_err(|e| MapExportError::Render(format!("TIFF tag error: {e}")))?;
    }

    // Standard GeoTIFF Tags (EPSG:3857)
    let pixel_scale = [meters_per_px, meters_per_px, 0.0f64];
    let tiepoint = [0.0f64, 0.0, 0.0, fit_min_mx, fit_max_my, 0.0];
    let geo_keys: [u16; 16] = [
        1, 1, 0, 3, // GeoTIFF v1.1.0, 3 keys
        1024, 0, 1, 1, // GTModelTypeGeoKey = ModelTypeProjected
        1025, 0, 1, 1, // GTRasterTypeGeoKey = RasterPixelIsArea
        3072, 0, 1, 3857, // ProjectedCSTypeGeoKey = EPSG:3857
    ];
    dir.write_tag(Tag::Unknown(33550), &pixel_scale[..])
        .map_err(|e| MapExportError::Render(format!("GeoTIFF 33550 tag error: {e}")))?;
    dir.write_tag(Tag::Unknown(33922), &tiepoint[..])
        .map_err(|e| MapExportError::Render(format!("GeoTIFF 33922 tag error: {e}")))?;
    dir.write_tag(Tag::Unknown(34735), &geo_keys[..])
        .map_err(|e| MapExportError::Render(format!("GeoTIFF 34735 tag error: {e}")))?;

    let mut strip_offsets: Vec<K::OffsetType> = Vec::new();
    let mut strip_byte_counts: Vec<K::OffsetType> = Vec::new();
    let mut comp_buf: Vec<u8> = Vec::new();

    while let Ok(buf) = rx.recv() {
        let payload: &[u8] = match compression {
            GeoTiffCompression::None => &buf,
            GeoTiffCompression::Lzw => {
                comp_buf.clear();
                Lzw.write_to(&mut comp_buf, &buf)
                    .map_err(|e| MapExportError::Render(format!("TIFF LZW failed: {e}")))?;
                &comp_buf
            }
            GeoTiffCompression::Deflate => {
                comp_buf.clear();
                Deflate::default()
                    .write_to(&mut comp_buf, &buf)
                    .map_err(|e| MapExportError::Render(format!("TIFF Deflate failed: {e}")))?;
                &comp_buf
            }
        };

        let offset = dir
            .write_data(payload)
            .map_err(|e| MapExportError::Render(format!("TIFF strip write failed: {e}")))?;
        let off_k = K::convert_offset(offset)
            .map_err(|e| MapExportError::Render(format!("TIFF offset overflow: {e}")))?;
        let cnt_k = K::convert_offset(payload.len() as u64)
            .map_err(|e| MapExportError::Render(format!("TIFF strip count overflow: {e}")))?;
        strip_offsets.push(off_k);
        strip_byte_counts.push(cnt_k);

        let _ = recycle_tx.try_send(buf);
    }

    dir.write_tag(Tag::StripOffsets, K::convert_slice(&strip_offsets))
        .map_err(|e| MapExportError::Render(format!("TIFF StripOffsets error: {e}")))?;
    dir.write_tag(Tag::StripByteCounts, K::convert_slice(&strip_byte_counts))
        .map_err(|e| MapExportError::Render(format!("TIFF StripByteCounts error: {e}")))?;
    dir.finish_with_offsets()
        .map_err(|e| MapExportError::Render(format!("TIFF finish error: {e}")))?;

    Ok(())
}
