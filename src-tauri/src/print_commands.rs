//! Tauri IPC commands for large-format map layout & background print export.
//!
//! Bridges `window.dbStudio.mapPrint` in the desktop WebView to the shared
//! `crates/map-export` engine, manages cancellation tokens, resolves bundled
//! GDAL/PROJ paths and tile cache directories, and sweeps orphan session temp files.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use map_export::{
    classify_layer_rules, estimate_print_job, execute_print_job, inspect_layer_fields,
    ExportRuntimeOptions, GraduatedMethod, LayerFieldSummary, MapExportError, OutputFormat,
    PrintEstimateResult, PrintFontPolicy, PrintJobProgressEvent, PrintJobSpec, PrintJobStatus,
    PrintLayerSource, PrintStyleRule, PrintSymbolSpec, PrintIssueSeverity, RuntimePlatform,
    StyleKind,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_dialog::DialogExt;

const MAP_PRINT_TEMP_SUBDIR: &str = "dbstudio-map-print";
const TEMP_FILE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const PROGRESS_THROTTLE_MS: u64 = 80;

pub struct MapPrintManager {
    jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    temp_dir: PathBuf,
}

impl MapPrintManager {
    pub fn new() -> Self {
        let temp_dir = std::env::temp_dir().join(MAP_PRINT_TEMP_SUBDIR);
        let _ = std::fs::create_dir_all(&temp_dir);
        sweep_expired_temp_files(&temp_dir, TEMP_FILE_TTL);
        Self {
            jobs: Mutex::new(HashMap::new()),
            temp_dir,
        }
    }

    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir
    }

    fn register_job(&self, job_id: &str) -> Arc<AtomicBool> {
        let token = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.jobs.lock() {
            guard.insert(job_id.to_string(), Arc::clone(&token));
        }
        token
    }

    fn cancel_job(&self, job_id: &str) -> bool {
        if let Ok(guard) = self.jobs.lock() {
            if let Some(token) = guard.get(job_id) {
                token.store(true, Ordering::SeqCst);
                return true;
            }
        }
        false
    }

    fn remove_job(&self, job_id: &str) {
        if let Ok(mut guard) = self.jobs.lock() {
            guard.remove(job_id);
        }
    }
}

impl Default for MapPrintManager {
    fn default() -> Self {
        Self::new()
    }
}

fn sweep_expired_temp_files(dir: &Path, ttl: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if let Ok(age) = now.duration_since(modified) {
            if age >= ttl {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn resolve_bundled_gdal_bin<R: Runtime>(
    app: &AppHandle<R>,
) -> (Option<String>, BTreeMap<String, String>) {
    let mut env_map = BTreeMap::new();
    let mut bin_dir: Option<PathBuf> = None;

    if let Ok(resource_dir) = app.path().resource_dir() {
        let candidate = resource_dir.join("gdal").join("bin");
        if candidate.is_dir() {
            bin_dir = Some(candidate);
        }
    }
    if bin_dir.is_none() {
        if let Ok(env_bin) = std::env::var("DBSTUDIO_GDAL_BIN") {
            let p = PathBuf::from(env_bin);
            if p.is_dir() {
                bin_dir = Some(p);
            }
        }
    }

    if let Some(ref bin) = bin_dir {
        if let Some(root) = bin.parent() {
            let data = root.join("data");
            if data.is_dir() {
                env_map.insert("GDAL_DATA".into(), data.display().to_string());
            }
            let proj = root.join("proj");
            if proj.is_dir() {
                let p = proj.display().to_string();
                env_map.insert("PROJ_DATA".into(), p.clone());
                env_map.insert("PROJ_LIB".into(), p);
            }
        }
    }

    (bin_dir.map(|p| p.display().to_string()), env_map)
}

fn build_runtime_options<R: Runtime>(app: &AppHandle<R>) -> ExportRuntimeOptions {
    let (gdal_bin, gdal_env) = resolve_bundled_gdal_bin(app);
    let default_tile_cache_dir = app
        .path()
        .app_local_data_dir()
        .ok()
        .map(|d| d.join("map-tile-cache"))
        .or_else(|| Some(std::env::temp_dir().join("dbstudio-map-tile-cache")));
    let font_policy = match std::env::var("DBSTUDIO_MAP_FORCE_EMBEDDED_FONT").as_deref() {
        Ok("1") | Ok("true") => PrintFontPolicy::EmbeddedOnly,
        _ => PrintFontPolicy::SystemThenEmbedded,
    };

    ExportRuntimeOptions {
        platform: RuntimePlatform::Web,
        gdal_bin,
        gdal_env,
        default_tile_cache_dir,
        font_policy,
        cleanup_temp_geojson_files: Vec::new(),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapPrintStartResult {
    pub job_id: String,
}

#[tauri::command]
pub async fn map_print_estimate<R: Runtime>(
    app: AppHandle<R>,
    spec: PrintJobSpec,
) -> Result<PrintEstimateResult, String> {
    let opts = build_runtime_options(&app);
    tauri::async_runtime::spawn_blocking(move || estimate_print_job(&spec, &opts))
        .await
        .map_err(|e| format!("Task join error: {e}"))
}

#[tauri::command]
pub async fn map_print_start<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, MapPrintManager>,
    spec: PrintJobSpec,
) -> Result<MapPrintStartResult, String> {
    let opts = build_runtime_options(&app);
    let spec_for_est = spec.clone();
    let opts_for_est = opts.clone();
    let estimate = tauri::async_runtime::spawn_blocking(move || {
        estimate_print_job(&spec_for_est, &opts_for_est)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?;

    if !estimate.valid {
        let first_err = estimate
            .issues
            .iter()
            .find(|issue| issue.severity == PrintIssueSeverity::Error)
            .map(|issue| issue.message.clone())
            .unwrap_or_else(|| "出图参数校验未通过，请检查配置。".to_string());
        return Err(first_err);
    }

    let job_id = uuid::Uuid::new_v4().to_string();
    let cancel_token = state.register_job(&job_id);

    let app_handle = app.clone();
    let thread_job_id = job_id.clone();
    std::thread::Builder::new()
        .name(format!("map-print-{}", &thread_job_id[..8.min(thread_job_id.len())]))
        .spawn(move || {
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let mut last_progress: f32 = -1.0;
            let mut last_status: Option<PrintJobStatus> = None;
            let mut emitted_terminal = false;

            let queued_event = PrintJobProgressEvent {
                job_id: thread_job_id.clone(),
                status: PrintJobStatus::Queued,
                stage: "queued".to_string(),
                progress: 0.0,
                tiles_done: 0,
                tiles_total: estimate.tiles_total,
                failed_tiles: 0,
                bands_done: 0,
                bands_total: 0,
                message: "出图任务已入队，正在启动后台渲染…".to_string(),
                output_path: None,
                output_bytes: None,
                duration_ms: None,
                skipped_geometries: 0,
                warnings: Vec::new(),
                error: None,
            };
            let _ = app_handle.emit("map-print://progress", &queued_event);

            let result = execute_print_job(
                &thread_job_id,
                &spec,
                &opts,
                cancel_token,
                |ev| {
                    let is_terminal = matches!(
                        ev.status,
                        PrintJobStatus::Completed
                            | PrintJobStatus::Failed
                            | PrintJobStatus::Cancelled
                    );
                    let status_changed = last_status != Some(ev.status);
                    let progress_changed = (ev.progress - last_progress).abs() >= 0.01;
                    let elapsed_ms = last_emit.elapsed().as_millis() as u64;

                    if is_terminal
                        || status_changed
                        || (elapsed_ms >= PROGRESS_THROTTLE_MS && progress_changed)
                        || elapsed_ms >= 350
                    {
                        let _ = app_handle.emit("map-print://progress", &ev);
                        last_emit = Instant::now();
                        last_progress = ev.progress;
                        last_status = Some(ev.status);
                        if is_terminal {
                            emitted_terminal = true;
                        }
                    }
                },
            );

            if !emitted_terminal {
                match result {
                    Ok(final_ev) => {
                        let _ = app_handle.emit("map-print://progress", &final_ev);
                    }
                    Err(MapExportError::Cancelled) => {
                        let ev = PrintJobProgressEvent {
                            job_id: thread_job_id.clone(),
                            status: PrintJobStatus::Cancelled,
                            stage: "cancelled".to_string(),
                            progress: last_progress.max(0.0),
                            tiles_done: 0,
                            tiles_total: estimate.tiles_total,
                            failed_tiles: 0,
                            bands_done: 0,
                            bands_total: 0,
                            message: "出图任务已取消，未完成的临时文件已清理。".to_string(),
                            output_path: None,
                            output_bytes: None,
                            duration_ms: None,
                            skipped_geometries: 0,
                            warnings: Vec::new(),
                            error: None,
                        };
                        let _ = app_handle.emit("map-print://progress", &ev);
                    }
                    Err(err) => {
                        let ev = PrintJobProgressEvent {
                            job_id: thread_job_id.clone(),
                            status: PrintJobStatus::Failed,
                            stage: "failed".to_string(),
                            progress: last_progress.max(0.0),
                            tiles_done: 0,
                            tiles_total: estimate.tiles_total,
                            failed_tiles: 0,
                            bands_done: 0,
                            bands_total: 0,
                            message: format!("出图失败：{err}"),
                            output_path: None,
                            output_bytes: None,
                            duration_ms: None,
                            skipped_geometries: 0,
                            warnings: Vec::new(),
                            error: Some(err.to_string()),
                        };
                        let _ = app_handle.emit("map-print://progress", &ev);
                    }
                }
            }

            app_handle.state::<MapPrintManager>().remove_job(&thread_job_id);
        })
        .map_err(|e| {
            state.remove_job(&job_id);
            format!("无法启动后台出图线程: {e}")
        })?;

    Ok(MapPrintStartResult { job_id })
}

#[tauri::command]
pub fn map_print_cancel(state: State<'_, MapPrintManager>, job_id: String) -> Result<bool, String> {
    Ok(state.cancel_job(&job_id))
}

#[tauri::command]
pub fn map_print_open_output(path: String, reveal_in_folder: Option<bool>) -> Result<(), String> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err(format!("输出文件不存在：{}", target.display()));
    }
    let reveal = reveal_in_folder.unwrap_or(false);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let path_str = target.to_string_lossy().to_string();
        if path_str.contains('"') || path_str.contains('\n') || path_str.contains('\r') {
            return Err("输出路径包含不支持的字符。".to_string());
        }
        if reveal {
            std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{path_str}\""))
                .spawn()
                .map_err(|e| format!("无法打开资源管理器: {e}"))?;
        } else {
            std::process::Command::new("cmd.exe")
                .args(["/C", "start", "", &path_str])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("无法打开输出文件: {e}"))?;
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(&target);
        cmd.spawn().map_err(|e| format!("无法打开输出路径: {e}"))?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let open_target = if reveal {
            target.parent().unwrap_or(target.as_path())
        } else {
            target.as_path()
        };
        std::process::Command::new("xdg-open")
            .arg(open_target)
            .spawn()
            .map_err(|e| format!("无法打开输出路径: {e}"))?;
    }

    Ok(())
}

#[tauri::command]
pub async fn map_print_pick_output_path<R: Runtime>(
    app: AppHandle<R>,
    format: OutputFormat,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    let (filter_name, exts): (&str, Vec<&str>) = match format {
        OutputFormat::Png => ("PNG 高清图像", vec!["png"]),
        OutputFormat::Jpeg => ("JPEG 高清图像", vec!["jpg", "jpeg"]),
        OutputFormat::GeoTiff => ("GeoTIFF 地理栅格", vec!["tif", "tiff"]),
        OutputFormat::Pdf => ("PDF 矢量/印刷排版", vec!["pdf"]),
    };
    let default_file = default_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("map-export.{}", exts[0]));

    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut dialog = app
        .dialog()
        .file()
        .set_title("选择出图保存路径")
        .set_file_name(&default_file)
        .add_filter(filter_name, &exts);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    dialog.save_file(move |picked| {
        let res = picked.map(|p| p.into_path().map_err(|e| e.to_string()));
        let _ = tx.send(res);
    });

    let recv = tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|e| format!("Dialog task error: {e}"))?
        .map_err(|e| format!("Dialog channel closed: {e}"))?;

    match recv {
        Some(Ok(path)) => Ok(Some(path.display().to_string())),
        Some(Err(err)) => Err(err),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn map_print_pick_icon<R: Runtime>(app: AppHandle<R>) -> Result<Option<String>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut dialog = app
        .dialog()
        .file()
        .set_title("选择点符号图标 (PNG / SVG)")
        .add_filter("图标文件 (PNG / SVG)", &["png", "svg"]);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    dialog.pick_file(move |picked| {
        let res = picked.map(|p| p.into_path().map_err(|e| e.to_string()));
        let _ = tx.send(res);
    });

    let recv = tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|e| format!("Dialog task error: {e}"))?
        .map_err(|e| format!("Dialog channel closed: {e}"))?;

    match recv {
        Some(Ok(path)) => Ok(Some(path.display().to_string())),
        Some(Err(err)) => Err(err),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn map_print_load_template<R: Runtime>(
    app: AppHandle<R>,
) -> Result<Option<String>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut dialog = app
        .dialog()
        .file()
        .set_title("加载配图模板 (.mapprint.json)")
        .add_filter("配图模板 JSON", &["json"]);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    dialog.pick_file(move |picked| {
        let res = picked.map(|p| p.into_path().map_err(|e| e.to_string()));
        let _ = tx.send(res);
    });

    let recv = tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|e| format!("Dialog task error: {e}"))?
        .map_err(|e| format!("Dialog channel closed: {e}"))?;

    match recv {
        Some(Ok(path)) => tauri::async_runtime::spawn_blocking(move || {
            std::fs::read_to_string(&path).map_err(|e| format!("读取模板失败：{e}"))
        })
        .await
        .map_err(|e| format!("Task join error: {e}"))?
        .map(Some),
        Some(Err(err)) => Err(err),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn map_print_save_template<R: Runtime>(
    app: AppHandle<R>,
    content: String,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    let default_file = default_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "template.mapprint.json".to_string());

    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut dialog = app
        .dialog()
        .file()
        .set_title("保存配图模板 (.mapprint.json)")
        .set_file_name(&default_file)
        .add_filter("配图模板 JSON", &["json"]);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    dialog.save_file(move |picked| {
        let res = picked.map(|p| p.into_path().map_err(|e| e.to_string()));
        let _ = tx.send(res);
    });

    let recv = tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(|e| format!("Dialog task error: {e}"))?
        .map_err(|e| format!("Dialog channel closed: {e}"))?;

    match recv {
        Some(Ok(path)) => {
            let final_path = if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| !n.ends_with(".json"))
                .unwrap_or(false)
            {
                PathBuf::from(format!("{}.mapprint.json", path.display()))
            } else {
                path
            };
            let display = final_path.display().to_string();
            tauri::async_runtime::spawn_blocking(move || {
                std::fs::write(&final_path, content.as_bytes())
                    .map_err(|e| format!("保存模板失败：{e}"))
            })
            .await
            .map_err(|e| format!("Task join error: {e}"))??;
            Ok(Some(display))
        }
        Some(Err(err)) => Err(err),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn map_print_inspect_fields<R: Runtime>(
    app: AppHandle<R>,
    source: PrintLayerSource,
) -> Result<Vec<LayerFieldSummary>, String> {
    let (gdal_bin, _env) = resolve_bundled_gdal_bin(&app);
    tauri::async_runtime::spawn_blocking(move || {
        inspect_layer_fields(&source, gdal_bin.as_deref()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub async fn map_print_classify_layer<R: Runtime>(
    app: AppHandle<R>,
    source: PrintLayerSource,
    field: String,
    kind: StyleKind,
    method: GraduatedMethod,
    class_count: usize,
    base_symbol: PrintSymbolSpec,
) -> Result<Vec<PrintStyleRule>, String> {
    let (gdal_bin, _env) = resolve_bundled_gdal_bin(&app);
    tauri::async_runtime::spawn_blocking(move || {
        classify_layer_rules(
            &source,
            &field,
            kind,
            method,
            class_count,
            &base_symbol,
            gdal_bin.as_deref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub async fn map_print_stage_temp_geojson(
    state: State<'_, MapPrintManager>,
    content: String,
) -> Result<String, String> {
    let temp_dir = state.temp_dir().to_path_buf();
    let filename = format!("stage_{}.geojson", uuid::Uuid::new_v4());
    let dest = temp_dir.join(filename);
    let dest_display = dest.display().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&temp_dir).map_err(|e| format!("创建临时目录失败：{e}"))?;
        std::fs::write(&dest, content.as_bytes()).map_err(|e| format!("写入临时 GeoJSON 失败：{e}"))
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))??;
    Ok(dest_display)
}

#[tauri::command]
pub async fn map_print_cleanup_temp(
    state: State<'_, MapPrintManager>,
    paths: Vec<String>,
) -> Result<u32, String> {
    let temp_dir = state.temp_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(canon_dir) = std::fs::canonicalize(&temp_dir) else {
            return 0u32;
        };
        let mut removed = 0u32;
        for raw in paths {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let p = PathBuf::from(trimmed);
            let Ok(canon_file) = std::fs::canonicalize(&p) else {
                continue;
            };
            if canon_file.starts_with(&canon_dir)
                && canon_file != canon_dir
                && canon_file.is_file()
                && std::fs::remove_file(&canon_file).is_ok()
            {
                removed += 1;
            }
        }
        removed
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))
}
