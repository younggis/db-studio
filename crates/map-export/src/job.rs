use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use tiny_skia::Pixmap;

use crate::crs::compute_canvas_geometry;
use crate::font::FontManager;
use crate::layout::render_layout_band;
use crate::render::icon::IconCache;
use crate::render::label::{plan_labels, render_labels_band};
use crate::render::{
    build_map_clip_mask, init_band_background, render_vectors_band,
};
use crate::spec::{
    estimate_print_job_impl, PrintIssueSeverity, PrintJobProgressEvent, PrintJobSpec,
    PrintJobStatus, DEFAULT_BAND_HEIGHT_PX,
};
use crate::tile::{prefetch_tiles, render_basemap_band, TileStore};
use crate::vector::{load_layer, LoadedLayer};
use crate::writer::create_band_writer;
use crate::{ExportRuntimeOptions, MapExportError};

struct CleanupGuard {
    temp_output: Option<PathBuf>,
    temp_geojsons: Vec<PathBuf>,
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.temp_output {
            let _ = std::fs::remove_file(p);
        }
        for p in &self.temp_geojsons {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn temp_output_path(output_path: &Path, job_id: &str) -> PathBuf {
    let mut os = output_path.as_os_str().to_os_string();
    os.push(format!(".tmp.{job_id}"));
    PathBuf::from(os)
}

pub fn execute_print_job_impl<F>(
    job_id: &str,
    spec: &PrintJobSpec,
    opts: &ExportRuntimeOptions,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<PrintJobProgressEvent, MapExportError>
where
    F: FnMut(PrintJobProgressEvent) + Send,
{
    let started = Instant::now();
    let mut warnings: Vec<String> = Vec::new();
    let mut skipped_geometries: u64 = 0;

    let mut guard = CleanupGuard {
        temp_output: None,
        temp_geojsons: opts.cleanup_temp_geojson_files.clone(),
    };

    let make_event = |status: PrintJobStatus,
                      stage: &str,
                      progress: f32,
                      tiles_done: u32,
                      tiles_total: u32,
                      failed_tiles: u32,
                      bands_done: u32,
                      bands_total: u32,
                      message: String,
                      output_path: Option<String>,
                      output_bytes: Option<u64>,
                      duration_ms: Option<u64>,
                      skipped: u64,
                      warns: &[String],
                      error: Option<String>| PrintJobProgressEvent {
        job_id: job_id.to_string(),
        status,
        stage: stage.to_string(),
        progress,
        tiles_done,
        tiles_total,
        failed_tiles,
        bands_done,
        bands_total,
        message,
        output_path,
        output_bytes,
        duration_ms,
        skipped_geometries: skipped,
        warnings: warns.to_vec(),
        error,
    };

    if cancel.load(Ordering::Relaxed) {
        let ev = make_event(
            PrintJobStatus::Cancelled,
            "cancelled",
            0.0,
            0,
            0,
            0,
            0,
            0,
            "出图任务已取消，未完成的临时文件已清理。".to_string(),
            None,
            None,
            Some(started.elapsed().as_millis() as u64),
            0,
            &warnings,
            None,
        );
        on_progress(ev);
        return Err(MapExportError::Cancelled);
    }

    on_progress(make_event(
        PrintJobStatus::Validating,
        "validating",
        0.02,
        0,
        0,
        0,
        0,
        0,
        "正在校验配图规格与磁盘空间...".to_string(),
        None,
        None,
        None,
        0,
        &warnings,
        None,
    ));

    let est = estimate_print_job_impl(spec, opts);
    for issue in &est.issues {
        if issue.severity == PrintIssueSeverity::Warning {
            warnings.push(issue.message.clone());
        }
    }
    if !est.valid {
        let msg = est
            .issues
            .iter()
            .find(|i| i.severity == PrintIssueSeverity::Error)
            .map(|i| i.message.clone())
            .unwrap_or_else(|| "配图规格校验失败".to_string());
        let ev = make_event(
            PrintJobStatus::Failed,
            "validating",
            0.02,
            0,
            est.tiles_total,
            0,
            0,
            0,
            msg.clone(),
            None,
            None,
            Some(started.elapsed().as_millis() as u64),
            0,
            &warnings,
            Some(msg.clone()),
        );
        on_progress(ev);
        return Err(MapExportError::InvalidSpec(msg));
    }

    let geom = compute_canvas_geometry(spec)
        .ok_or_else(|| MapExportError::InvalidSpec("无法计算有效画布几何参数".to_string()))?;

    let mut tiles_done = 0u32;
    let tiles_total = est.tiles_total;
    let mut failed_tiles = 0u32;
    let mut tile_store = TileStore::new(&spec.basemap, opts.default_tile_cache_dir.as_deref());

    if spec.basemap.is_enabled() {
        if let Some(grid) = geom.tile_grid {
            on_progress(make_event(
                PrintJobStatus::FetchingTiles,
                "fetchingTiles",
                0.05,
                0,
                tiles_total,
                0,
                0,
                0,
                format!("正在并发下载底图瓦片 (0/{tiles_total})..."),
                None,
                None,
                None,
                0,
                &warnings,
                None,
            ));

            match prefetch_tiles(&spec.basemap, grid, &mut tile_store, &cancel, |done, tot, fails| {
                let frac = if tot > 0 { done as f32 / tot as f32 } else { 1.0 };
                on_progress(make_event(
                    PrintJobStatus::FetchingTiles,
                    "fetchingTiles",
                    0.05 + frac * 0.35,
                    done,
                    tot,
                    fails,
                    0,
                    0,
                    format!("正在下载底图瓦片 ({done}/{tot})..."),
                    None,
                    None,
                    None,
                    0,
                    &warnings,
                    None,
                ));
            }) {
                Ok(rep) => {
                    tiles_done = rep.tiles_done;
                    failed_tiles = rep.failed_tiles;
                    if failed_tiles > 0 {
                        if failed_tiles == tiles_total && tiles_total > 0 {
                            warnings.push(format!(
                                "出图已完成，但全部 {tiles_total} 张底图瓦片均下载失败，请检查网络连接、瓦片 URL 模板或自定义 Header（Token/Referer）。"
                            ));
                        } else {
                            warnings.push(format!(
                                "出图已完成，但有 {failed_tiles}/{tiles_total} 张底图瓦片加载失败（已自动使用空白占位）。"
                            ));
                        }
                    }
                }
                Err(MapExportError::Cancelled) => {
                    let ev = make_event(
                        PrintJobStatus::Cancelled,
                        "cancelled",
                        0.05,
                        tiles_done,
                        tiles_total,
                        failed_tiles,
                        0,
                        0,
                        "出图任务已取消，未完成的临时文件已清理。".to_string(),
                        None,
                        None,
                        Some(started.elapsed().as_millis() as u64),
                        0,
                        &warnings,
                        None,
                    );
                    on_progress(ev);
                    return Err(MapExportError::Cancelled);
                }
                Err(e) => return Err(e),
            }
        }
    }

    if cancel.load(Ordering::Relaxed) {
        let ev = make_event(
            PrintJobStatus::Cancelled,
            "cancelled",
            0.40,
            tiles_done,
            tiles_total,
            failed_tiles,
            0,
            0,
            "出图任务已取消，未完成的临时文件已清理。".to_string(),
            None,
            None,
            Some(started.elapsed().as_millis() as u64),
            0,
            &warnings,
            None,
        );
        on_progress(ev);
        return Err(MapExportError::Cancelled);
    }

    on_progress(make_event(
        PrintJobStatus::LoadingLayers,
        "loadingLayers",
        0.42,
        tiles_done,
        tiles_total,
        failed_tiles,
        0,
        0,
        "正在加载与重投影矢量图层...".to_string(),
        None,
        None,
        None,
        0,
        &warnings,
        None,
    ));

    let mut loaded_layers: Vec<LoadedLayer> = Vec::new();
    for (idx, layer) in spec.layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        match load_layer(
            idx,
            &layer.source,
            opts.gdal_bin.as_deref(),
            &opts.gdal_env,
            &cancel,
        ) {
            Ok(loaded) => {
                if loaded.skipped_geometries > 0 {
                    skipped_geometries += loaded.skipped_geometries;
                    warnings.push(format!(
                        "图层「{}」中共有 {} 个空几何或无效几何已在渲染时安全跳过。",
                        layer.name, loaded.skipped_geometries
                    ));
                }
                loaded_layers.push(loaded);
            }
            Err(MapExportError::Cancelled) => {
                let ev = make_event(
                    PrintJobStatus::Cancelled,
                    "cancelled",
                    0.45,
                    tiles_done,
                    tiles_total,
                    failed_tiles,
                    0,
                    0,
                    "出图任务已取消，未完成的临时文件已清理。".to_string(),
                    None,
                    None,
                    Some(started.elapsed().as_millis() as u64),
                    skipped_geometries,
                    &warnings,
                    None,
                );
                on_progress(ev);
                return Err(MapExportError::Cancelled);
            }
            Err(e) => return Err(e),
        }
    }

    let mut font_mgr = FontManager::new(opts.font_policy);
    let mut icon_cache = IconCache::new(font_mgr.is_embedded_only());
    let placed_labels = plan_labels(spec, &geom, &loaded_layers, &mut font_mgr);

    let output_path = PathBuf::from(spec.output.path.trim());
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let tmp_path = temp_output_path(&output_path, job_id);
    guard.temp_output = Some(tmp_path.clone());

    let bands_total = geom.height_px.div_ceil(DEFAULT_BAND_HEIGHT_PX);
    let mut bands_done = 0u32;

    {
        let mut writer = create_band_writer(&tmp_path, spec, &geom, opts.gdal_bin.as_deref())?;
        let full_band_h = geom.height_px.min(DEFAULT_BAND_HEIGHT_PX);
        let mut reusable_pixmap = Pixmap::new(geom.width_px, full_band_h).ok_or_else(|| {
            MapExportError::Render(format!(
                "Failed to allocate band Pixmap {}x{}",
                geom.width_px, full_band_h
            ))
        })?;

        let mut y_start = 0u32;
        while y_start < geom.height_px {
            if cancel.load(Ordering::Relaxed) {
                drop(writer);
                let ev = make_event(
                    PrintJobStatus::Cancelled,
                    "cancelled",
                    0.55 + (bands_done as f32 / bands_total.max(1) as f32) * 0.40,
                    tiles_done,
                    tiles_total,
                    failed_tiles,
                    bands_done,
                    bands_total,
                    "出图任务已取消，未完成的临时文件已清理。".to_string(),
                    None,
                    None,
                    Some(started.elapsed().as_millis() as u64),
                    skipped_geometries,
                    &warnings,
                    None,
                );
                on_progress(ev);
                return Err(MapExportError::Cancelled);
            }

            let band_rows = (geom.height_px - y_start).min(DEFAULT_BAND_HEIGHT_PX);
            let mut tail_pixmap = if band_rows != reusable_pixmap.height() {
                Some(Pixmap::new(geom.width_px, band_rows).ok_or_else(|| {
                    MapExportError::Render(format!(
                        "Failed to allocate tail band Pixmap {}x{}",
                        geom.width_px, band_rows
                    ))
                })?)
            } else {
                None
            };
            let pixmap = tail_pixmap.as_mut().unwrap_or(&mut reusable_pixmap);

            init_band_background(pixmap, spec);
            render_basemap_band(
                pixmap,
                &geom,
                &spec.basemap,
                &mut tile_store,
                y_start,
                band_rows,
            );

            let clip_mask = build_map_clip_mask(&geom, y_start, band_rows);
            render_vectors_band(
                pixmap,
                clip_mask.as_ref(),
                &geom,
                spec,
                &loaded_layers,
                &mut icon_cache,
                y_start,
                band_rows,
            );
            render_labels_band(
                pixmap,
                clip_mask.as_ref(),
                &placed_labels,
                &mut font_mgr,
                y_start,
                band_rows,
            );
            render_layout_band(
                pixmap,
                &geom,
                spec,
                &mut font_mgr,
                y_start,
                band_rows,
            );

            writer.write_band(pixmap.data_mut(), geom.width_px, band_rows)?;

            bands_done += 1;
            y_start += band_rows;

            let frac = bands_done as f32 / bands_total.max(1) as f32;
            on_progress(make_event(
                PrintJobStatus::Rendering,
                "rendering",
                0.55 + frac * 0.40,
                tiles_done,
                tiles_total,
                failed_tiles,
                bands_done,
                bands_total,
                format!("正在渲染与流式写出条带 ({bands_done}/{bands_total})..."),
                None,
                None,
                None,
                skipped_geometries,
                &warnings,
                None,
            ));
        }

        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            let ev = make_event(
                PrintJobStatus::Cancelled,
                "cancelled",
                0.95,
                tiles_done,
                tiles_total,
                failed_tiles,
                bands_done,
                bands_total,
                "出图任务已取消，未完成的临时文件已清理。".to_string(),
                None,
                None,
                Some(started.elapsed().as_millis() as u64),
                skipped_geometries,
                &warnings,
                None,
            );
            on_progress(ev);
            return Err(MapExportError::Cancelled);
        }

        if !icon_cache.warnings.is_empty() {
            warnings.extend(icon_cache.warnings.drain(..));
        }

        on_progress(make_event(
            PrintJobStatus::Finalizing,
            "finalizing",
            0.96,
            tiles_done,
            tiles_total,
            failed_tiles,
            bands_done,
            bands_total,
            "正在刷盘并原子写入目标文件...".to_string(),
            None,
            None,
            None,
            skipped_geometries,
            &warnings,
            None,
        ));

        writer.finish()?;
    }

    if cancel.load(Ordering::Relaxed) {
        let ev = make_event(
            PrintJobStatus::Cancelled,
            "cancelled",
            0.98,
            tiles_done,
            tiles_total,
            failed_tiles,
            bands_done,
            bands_total,
            "出图任务已取消，未完成的临时文件已清理。".to_string(),
            None,
            None,
            Some(started.elapsed().as_millis() as u64),
            skipped_geometries,
            &warnings,
            None,
        );
        on_progress(ev);
        return Err(MapExportError::Cancelled);
    }

    std::fs::rename(&tmp_path, &output_path)?;
    guard.temp_output = None;

    let output_bytes = std::fs::metadata(&output_path).map(|m| m.len()).ok();
    let duration_ms = started.elapsed().as_millis() as u64;
    let out_str = output_path.to_string_lossy().into_owned();

    let final_ev = make_event(
        PrintJobStatus::Completed,
        "completed",
        1.0,
        tiles_done,
        tiles_total,
        failed_tiles,
        bands_done,
        bands_total,
        "出图完成".to_string(),
        Some(out_str),
        output_bytes,
        Some(duration_ms),
        skipped_geometries,
        &warnings,
        None,
    );
    on_progress(final_ev.clone());
    Ok(final_ev)
}
