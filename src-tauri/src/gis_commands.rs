//! Direct Tauri IPC commands backed by `gis-core` (Phase 3).
//!
//! Bypasses the Node sidecar NDJSON pipe for ultra-low-latency desktop
//! vector inspection and attribute/geometry preview, while resolving the
//! bundled `gdal/bin` runtime identically on Modern and Windows Server 2012 R2.

use std::collections::BTreeMap;
use std::path::PathBuf;

use tauri::{AppHandle, Manager, Runtime};

use gis_core::gdal_ffi::{
    gdal_inspect, gdal_preview_attributes, GdalInspectRequest, GdalPreviewRequest,
    NativeInspectResult, NativePreviewResult,
};
use gis_core::EngineInfo;

fn resolve_bundled_gdal_bin<R: Runtime>(app: &AppHandle<R>) -> (Option<String>, BTreeMap<String, String>) {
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

#[tauri::command]
pub fn gis_native_engine_info() -> EngineInfo {
    gis_core::engine_info()
}

#[tauri::command]
pub async fn gis_native_inspect<R: Runtime>(
    app: AppHandle<R>,
    path: String,
    open_options: Option<Vec<String>>,
) -> Result<NativeInspectResult, String> {
    let (gdal_bin, env) = resolve_bundled_gdal_bin(&app);
    let req = GdalInspectRequest {
        path,
        open_options: open_options.unwrap_or_default(),
        gdal_bin,
        env,
    };
    tauri::async_runtime::spawn_blocking(move || gdal_inspect(&req).map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub async fn gis_native_preview<R: Runtime>(
    app: AppHandle<R>,
    path: String,
    layer_name: String,
    limit: usize,
    open_options: Option<Vec<String>>,
) -> Result<NativePreviewResult, String> {
    let (gdal_bin, env) = resolve_bundled_gdal_bin(&app);
    let req = GdalPreviewRequest {
        path,
        layer_name,
        limit: limit.clamp(1, 100_000),
        max_bytes: Some(48 * 1024 * 1024),
        open_options: open_options.unwrap_or_default(),
        gdal_bin,
        env,
    };
    tauri::async_runtime::spawn_blocking(move || {
        gdal_preview_attributes(&req).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}
