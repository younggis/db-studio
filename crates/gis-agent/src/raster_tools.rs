//! Raster catalog tool implementations (terrain/contour/rasterize/resample/mosaic/
//! polygonize/zonal statistics/interpolation) backed by bundled GDAL CLI utilities
//! and local Rust algorithms, ported from the desktop RasterAnalysisService.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::{AgentSession, LayerHandle, PlanStep};

const MAX_RASTER_OUTPUT_PIXELS: u64 = 50_000_000;
const MAX_RAW_RASTER_PIXELS: u64 = 16_000_000;

fn arg_str(args: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = args.get(*k) {
            if let Some(s) = v.as_str() {
                if !s.trim().is_empty() {
                    return Some(s.trim().to_string());
                }
            } else if v.is_number() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn arg_f64(args: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(v) = args.get(*k) {
            if let Some(n) = v.as_f64() {
                return Some(n);
            }
            if let Some(s) = v.as_str() {
                if let Ok(n) = s.trim().parse::<f64>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn arg_i64(args: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    arg_f64(args, keys).map(|v| v as i64)
}

fn arg_bool(args: &Map<String, Value>, keys: &[&str]) -> Option<bool> {
    for k in keys {
        if let Some(v) = args.get(*k) {
            if let Some(b) = v.as_bool() {
                return Some(b);
            }
            if let Some(s) = v.as_str() {
                match s.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" => return Some(true),
                    "false" | "0" | "no" => return Some(false),
                    _ => {}
                }
            }
        }
    }
    None
}

fn resolve_handle_or_path(session: &AgentSession, value: &str) -> String {
    session
        .handles
        .get(value)
        .map(|h| h.path.clone())
        .unwrap_or_else(|| value.to_string())
}

fn inspect_raster(path: &str) -> Result<gis_core::gdal_ffi::NativeRasterInfo, String> {
    gis_core::gdal_ffi::gdal_inspect_raster(&gis_core::gdal_ffi::GdalInspectRasterRequest {
        path: path.to_string(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())
}

fn inspect_vector(path: &str) -> Result<gis_core::gdal_ffi::NativeInspectResult, String> {
    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
        path: path.to_string(),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())
}

fn select_vector_layer<'a>(
    info: &'a gis_core::gdal_ffi::NativeInspectResult,
    source_layer: Option<&str>,
) -> Result<&'a gis_core::gdal_ffi::NativeLayerInfo, String> {
    if let Some(name) = source_layer.filter(|s| !s.trim().is_empty()) {
        info.layers
            .iter()
            .find(|l| l.name == name)
            .ok_or_else(|| format!("未找到矢量图层 '{name}'"))
    } else {
        info.layers
            .first()
            .ok_or_else(|| "矢量数据不包含图层".to_string())
    }
}

fn epsg_code(crs: &str) -> Option<u32> {
    let up = crs.to_ascii_uppercase();
    let idx = up.find("EPSG:")?;
    let digits: String = up[idx + 5..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn crs_equal(a: &str, b: &str) -> bool {
    match (epsg_code(a), epsg_code(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a.trim().eq_ignore_ascii_case(b.trim()),
    }
}

fn is_geographic_crs(crs: &str) -> bool {
    if let Some(code) = epsg_code(crs) {
        if (4000..5000).contains(&code) {
            return true;
        }
    }
    let up = crs.to_ascii_uppercase();
    up.contains("GEOGCS") || up.contains("GEOGCRS")
}

fn unique_temp_path(session: &AgentSession, prefix: &str, ext: &str) -> PathBuf {
    let _ = std::fs::create_dir_all(&session.temp_dir);
    let mut idx = session.next_temp;
    loop {
        let cand = PathBuf::from(&session.temp_dir).join(format!("{prefix}_{idx}.{ext}"));
        if !cand.exists() {
            return cand;
        }
        idx += 1;
    }
}

fn run_utility(tool: &str, args: &[String]) -> Result<String, String> {
    gis_core::gdal_ffi::gdal_run_utility(tool, args).map_err(|e| e.to_string())
}

fn read_band(path: &str, band: i32, max_pixels: u64) -> Result<gis_core::gdal_ffi::RasterBandArray, String> {
    gis_core::gdal_ffi::gdal_read_raster_band(path, band, max_pixels).map_err(|e| e.to_string())
}

/// Reprojects a vector dataset to `target_crs` via ogr2ogr when needed.
/// Returns `(prepared_path, layer_name, warnings)`.
fn reproject_vector_for_raster(
    session: &AgentSession,
    vector_path: &str,
    source_layer: Option<&str>,
    source_crs: Option<&str>,
    target_crs: Option<&str>,
    prefix: &str,
) -> Result<(String, String, Vec<String>), String> {
    let mut warnings = Vec::new();
    let info = inspect_vector(vector_path)?;
    let layer = select_vector_layer(&info, source_layer)?;
    let layer_name = layer.name.clone();
    let src = source_crs.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let target = target_crs.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let Some(target) = target else {
        warnings.push("目标栅格没有 CRS；矢量坐标未做投影转换。".into());
        return Ok((vector_path.to_string(), layer_name, warnings));
    };
    match src {
        Some(src) if !src.is_empty() => {
            if crs_equal(&src, &target) {
                return Ok((vector_path.to_string(), layer_name, warnings));
            }
        }
        _ => {
            warnings.push("源矢量缺少 CRS 定义，按目标栅格 CRS 的原坐标值处理。".into());
            return Ok((vector_path.to_string(), layer_name, warnings));
        }
    }
    let dir = PathBuf::from(&session.temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    let out_path = dir.join(format!("{prefix}_reprojected.gpkg"));
    let _ = std::fs::remove_file(&out_path);
    let mut args: Vec<String> = vec![
        "-q".into(),
        "-f".into(),
        "GPKG".into(),
        "-t_srs".into(),
        target,
        out_path.display().to_string(),
        vector_path.to_string(),
    ];
    if !layer_name.is_empty() {
        args.push(layer_name);
    }
    run_utility("ogr2ogr", &args)?;
    let out_info = inspect_vector(&out_path.display().to_string())?;
    let out_layer = out_info
        .layers
        .first()
        .map(|l| l.name.clone())
        .unwrap_or_default();
    Ok((out_path.display().to_string(), out_layer, warnings))
}

fn require_output(step: &PlanStep, ext: &str, session: &AgentSession) -> Result<(String, PathBuf), String> {
    let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
    let out_path = PathBuf::from(&session.temp_dir).join(format!("{out_id}.{ext}"));
    let _ = std::fs::create_dir_all(Path::new(&session.temp_dir));
    let _ = std::fs::remove_file(&out_path);
    Ok((out_id, out_path))
}

// ---------------------------------------------------------------------------
// Terrain
// ---------------------------------------------------------------------------

pub(crate) fn run_terrain(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = input.ok_or("缺少输入栅格句柄")?;
    let (out_id, out_path) = require_output(step, "tif", session)?;
    let band = arg_i64(&step.args, &["band"]).unwrap_or(1) as i32;
    let mode_raw = arg_str(&step.args, &["mode", "terrainMode", "terrain_mode"]).unwrap_or_else(|| "slope".into());
    let mode = match mode_raw.to_ascii_lowercase().as_str() {
        "slope" => "slope",
        "aspect" => "aspect",
        "hillshade" => "hillshade",
        "tri" => "TRI",
        "tpi" => "TPI",
        "roughness" => "roughness",
        other => return Err(format!("不支持的地形分析模式：{other}")),
    };
    let mut cli: Vec<String> = vec![mode.to_string()];
    if band > 1 || step.args.contains_key("band") {
        cli.push("-b".into());
        cli.push(band.to_string());
    }
    if arg_bool(&step.args, &["computeEdges"]).unwrap_or(false) {
        cli.push("-compute_edges".into());
    }
    match mode {
        "slope" => {
            if let Some(scale) = arg_f64(&step.args, &["scale"]) {
                if !scale.is_finite() || scale <= 0.0 {
                    return Err("坡度 scale 必须为正数".into());
                }
                cli.push("-s".into());
                cli.push(scale.to_string());
            }
            if arg_bool(&step.args, &["percent"]).unwrap_or(false) {
                cli.push("-p".into());
            }
            if let Some(alg) = arg_str(&step.args, &["algorithm", "slopeAlgorithm"]) {
                cli.push("-alg".into());
                cli.push(alg);
            }
        }
        "aspect" => {
            if arg_bool(&step.args, &["zeroForFlat"]).unwrap_or(false) {
                cli.push("-zero_for_flat".into());
            }
        }
        "hillshade" => {
            if let Some(v) = arg_f64(&step.args, &["azimuth"]) {
                cli.push("-az".into());
                cli.push(v.to_string());
            }
            if let Some(v) = arg_f64(&step.args, &["altitude"]) {
                cli.push("-alt".into());
                cli.push(v.to_string());
            }
            if let Some(v) = arg_f64(&step.args, &["verticalExaggeration"]) {
                if !v.is_finite() || v <= 0.0 {
                    return Err("verticalExaggeration 必须为正数".into());
                }
                cli.push("-z".into());
                cli.push(v.to_string());
            }
            if arg_bool(&step.args, &["combined"]).unwrap_or(false) {
                cli.push("-combined".into());
            }
            if arg_bool(&step.args, &["multidirectional"]).unwrap_or(false) {
                cli.push("-multidirectional".into());
            }
        }
        _ => {}
    }
    cli.push(h.path.clone());
    cli.push(out_path.display().to_string());
    run_utility("gdaldem", &cli)?;
    let info = inspect_raster(&out_path.display().to_string())?;
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 地形分析 {mode}", h.label),
    );
    Ok((
        format!("地形分析完成：{mode}，{}×{}，输出 {out_id}", info.width, info.height),
        Vec::new(),
    ))
}

// ---------------------------------------------------------------------------
// Contour
// ---------------------------------------------------------------------------

pub(crate) fn run_contour(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = input.ok_or("缺少输入栅格句柄")?;
    let (out_id, out_path) = require_output(step, "gpkg", session)?;
    let band = arg_i64(&step.args, &["band"]).unwrap_or(1) as i32;
    let levels: Vec<f64> = step
        .args
        .get("levels")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_f64()).collect())
        .unwrap_or_default();
    let interval = arg_f64(&step.args, &["interval"]);
    if interval.is_none() && levels.is_empty() {
        return Err("生成等高线需要 interval 或 levels".into());
    }
    if let Some(interval) = interval {
        if !interval.is_finite() || interval <= 0.0 {
            return Err("等高线 interval 必须为正数".into());
        }
    }
    let layer_name = arg_str(&step.args, &["layerName", "layer_name"]).unwrap_or_else(|| "contour".into());
    let attribute = arg_str(&step.args, &["attributeName", "attribute_name"]).unwrap_or_else(|| "elevation".into());
    let mut cli: Vec<String> = vec![
        "-f".into(),
        "GPKG".into(),
        "-nln".into(),
        layer_name,
        "-a".into(),
        attribute,
        "-b".into(),
        band.to_string(),
    ];
    if !levels.is_empty() {
        for level in &levels {
            if !level.is_finite() {
                return Err("等高线 levels 必须为有限数值".into());
            }
            cli.push("-fl".into());
            cli.push(level.to_string());
        }
    } else if let Some(interval) = interval {
        cli.push("-i".into());
        cli.push(interval.to_string());
        if let Some(base) = arg_f64(&step.args, &["base"]) {
            cli.push("-off".into());
            cli.push(base.to_string());
        }
    }
    if arg_bool(&step.args, &["threeD", "three_d"]).unwrap_or(false) {
        cli.push("-3d".into());
    }
    if arg_bool(&step.args, &["polygonize"]).unwrap_or(false) {
        cli.push("-p".into());
    }
    cli.push(h.path.clone());
    cli.push(out_path.display().to_string());
    run_utility("gdal_contour", &cli)?;
    let info = inspect_vector(&out_path.display().to_string())?;
    let count = info.layers.first().and_then(|l| l.feature_count).unwrap_or(0);
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 等高线", h.label),
    );
    Ok((
        format!("等高线提取完成：{count} 个要素 → {out_id}"),
        Vec::new(),
    ))
}

// ---------------------------------------------------------------------------
// Vector -> Raster
// ---------------------------------------------------------------------------

pub(crate) fn run_vector_to_raster(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = input.ok_or("缺少输入矢量句柄")?;
    let (out_id, out_path) = require_output(step, "tif", session)?;
    let vinfo = inspect_vector(&h.path)?;
    let source_layer_arg = arg_str(&step.args, &["sourceLayer", "source_layer", "layerName", "layer"]);
    let layer = select_vector_layer(&vinfo, source_layer_arg.as_deref())?;
    let value_field = arg_str(&step.args, &["valueField", "value_field", "burnField", "burn_field"]);
    if let Some(field) = &value_field {
        if !layer.fields.iter().any(|f| f.name == *field) {
            return Err(format!("燃烧字段 '{field}' 不存在于图层 '{}'", layer.name));
        }
    }
    let output_type = arg_str(&step.args, &["outputType", "output_type"]).unwrap_or_else(|| "Float32".into());
    let allowed_types = ["Byte", "Int16", "UInt16", "Int32", "UInt32", "Float32", "Float64"];
    if !allowed_types.contains(&output_type.as_str()) {
        return Err(format!("不支持的栅格输出类型 '{output_type}'"));
    }
    let nodata = arg_f64(&step.args, &["nodataValue", "nodata_value"]).unwrap_or(if output_type == "Byte" { 255.0 } else { -9999.0 });
    if !nodata.is_finite() {
        return Err("nodataValue 必须为有限数值".into());
    }
    let mut warnings: Vec<String> = Vec::new();
    let template_arg = arg_str(
        &step.args,
        &["templateRasterPath", "templateRasterHandle", "templateHandle", "templatePath", "template"],
    );
    let (ext, width, height, crs, prepared_path, prepared_layer) = if let Some(template) = template_arg {
        let tpath = resolve_handle_or_path(session, &template);
        let ti = inspect_raster(&tpath)?;
        let ext = ti.extent.clone().ok_or("模板栅格缺少有效范围")?;
        let (pp, pl, w) = reproject_vector_for_raster(
            session,
            &h.path,
            Some(&layer.name),
            layer.crs.as_deref(),
            ti.crs.as_deref(),
            &format!("vor_{out_id}"),
        )?;
        warnings.extend(w);
        (ext, ti.width, ti.height, ti.crs.clone(), pp, pl)
    } else {
        let cell = arg_f64(&step.args, &["cellSizeMeters", "cellSize", "cell_size"])
            .filter(|v| v.is_finite() && *v > 0.0)
            .ok_or("未提供模板栅格时必须提供正数 cellSizeMeters")?;
        let target_crs = arg_str(&step.args, &["targetCrs", "dstCrs", "crs"]).or_else(|| layer.crs.clone());
        let (pp, pl, w) = reproject_vector_for_raster(
            session,
            &h.path,
            Some(&layer.name),
            layer.crs.as_deref(),
            target_crs.as_deref(),
            &format!("vor_{out_id}"),
        )?;
        warnings.extend(w);
        let pinfo = inspect_vector(&pp)?;
        let player = pinfo
            .layers
            .iter()
            .find(|l| l.name == pl)
            .or_else(|| pinfo.layers.first())
            .ok_or("重投影后的矢量图层缺失")?;
        let ext = player.extent.clone().ok_or("矢量图层缺少有效范围")?;
        let crs_use = target_crs.or_else(|| player.crs.clone());
        if crs_use.as_deref().map(is_geographic_crs).unwrap_or(false) {
            return Err("使用 cellSizeMeters 栅格化需要投影坐标系（或提供模板栅格）".into());
        }
        let span_x = ext.max_x - ext.min_x;
        let span_y = ext.max_y - ext.min_y;
        if span_x <= 0.0 || span_y <= 0.0 {
            return Err("矢量范围宽或高为 0".into());
        }
        let width = ((span_x / cell) - 1e-9).ceil().max(1.0) as i32;
        let height = ((span_y / cell) - 1e-9).ceil().max(1.0) as i32;
        if (width as u64) * (height as u64) > MAX_RASTER_OUTPUT_PIXELS {
            return Err(format!("栅格化输出 {width}×{height} 超过上限"));
        }
        (ext, width, height, crs_use, pp, pl)
    };
    let mut cli: Vec<String> = vec![
        "-of".into(),
        "GTiff".into(),
        "-ot".into(),
        output_type,
        "-te".into(),
        ext.min_x.to_string(),
        ext.min_y.to_string(),
        ext.max_x.to_string(),
        ext.max_y.to_string(),
        "-ts".into(),
        width.to_string(),
        height.to_string(),
        "-init".into(),
        nodata.to_string(),
        "-a_nodata".into(),
        nodata.to_string(),
    ];
    if let Some(crs) = crs.filter(|c| !c.trim().is_empty()) {
        cli.push("-a_srs".into());
        cli.push(crs);
    }
    if arg_bool(&step.args, &["allTouched", "all_touched"]).unwrap_or(false) {
        cli.push("-at".into());
    }
    if let Some(field) = value_field {
        cli.push("-a".into());
        cli.push(field);
    } else {
        let burn = arg_f64(&step.args, &["burnValue", "burn_value"]).unwrap_or(1.0);
        cli.push("-burn".into());
        cli.push(burn.to_string());
    }
    if !prepared_layer.is_empty() {
        cli.push("-l".into());
        cli.push(prepared_layer);
    }
    cli.push(prepared_path);
    cli.push(out_path.display().to_string());
    run_utility("gdal_rasterize", &cli)?;
    let info = inspect_raster(&out_path.display().to_string())?;
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 矢量栅格化", h.label),
    );
    Ok((
        format!("矢量栅格化完成：{}×{}，输出 {out_id}", info.width, info.height),
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// Resample
// ---------------------------------------------------------------------------

pub(crate) fn run_resample(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = input.ok_or("缺少输入栅格句柄")?;
    let (out_id, out_path) = require_output(step, "tif", session)?;
    let method = arg_str(&step.args, &["resampling", "resampleMethod", "method"]).unwrap_or_else(|| "nearest".into());
    let methods = [
        "nearest", "bilinear", "cubic", "cubicspline", "lanczos", "average", "mode", "max", "min", "med", "q1", "q3",
    ];
    if !methods.contains(&method.as_str()) {
        return Err(format!("不支持的重采样方法 '{method}'"));
    }
    let width = arg_i64(&step.args, &["width"]);
    let height = arg_i64(&step.args, &["height"]);
    let xres = arg_f64(&step.args, &["xRes", "xres"]);
    let yres = arg_f64(&step.args, &["yRes", "yres"]);
    let has_size = width.is_some() || height.is_some();
    let has_res = xres.is_some() || yres.is_some();
    if has_size && has_res {
        return Err("width/height 与 xRes/yRes 不能同时指定".into());
    }
    if !has_size && !has_res {
        return Err("重采样需要 width/height 或 xRes/yRes".into());
    }
    let mut cli: Vec<String> = vec![
        "-overwrite".into(),
        "-q".into(),
        "-of".into(),
        "GTiff".into(),
        "-co".into(),
        "TILED=YES".into(),
        "-co".into(),
        "COMPRESS=DEFLATE".into(),
        "-r".into(),
        method.clone(),
    ];
    if has_size {
        let w = width.filter(|v| *v > 0).ok_or("width 必须为正整数")?;
        let hgt = height.filter(|v| *v > 0).ok_or("height 必须为正整数")?;
        if (w as u64) * (hgt as u64) > MAX_RASTER_OUTPUT_PIXELS {
            return Err(format!("重采样输出 {w}×{hgt} 超过上限"));
        }
        cli.push("-ts".into());
        cli.push(w.to_string());
        cli.push(hgt.to_string());
    } else {
        let xr = xres.filter(|v| v.is_finite() && *v > 0.0).ok_or("xRes 必须为正数")?;
        let yr = yres.filter(|v| v.is_finite() && *v > 0.0).ok_or("yRes 必须为正数")?;
        cli.push("-tr".into());
        cli.push(xr.to_string());
        cli.push(yr.to_string());
    }
    cli.push(h.path.clone());
    cli.push(out_path.display().to_string());
    run_utility("gdalwarp", &cli)?;
    let info = inspect_raster(&out_path.display().to_string())?;
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 重采样 {method}", h.label),
    );
    Ok((
        format!(
            "栅格重采样完成：{}×{}（{method}），输出 {out_id}",
            info.width, info.height
        ),
        Vec::new(),
    ))
}

// ---------------------------------------------------------------------------
// Mosaic
// ---------------------------------------------------------------------------

pub(crate) fn run_mosaic(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let mut refs: Vec<String> = Vec::new();
    for key in ["inputs", "sourceHandles", "inputHandles", "rasterHandles", "source_handles"] {
        if let Some(arr) = step.args.get(key).and_then(|v| v.as_array()) {
            for v in arr {
                if let Some(s) = v.as_str() {
                    if !s.trim().is_empty() {
                        refs.push(s.trim().to_string());
                    }
                }
            }
        }
    }
    let mut paths: Vec<String> = Vec::new();
    for key in ["inputPaths", "rasterPaths", "paths"] {
        if let Some(arr) = step.args.get(key).and_then(|v| v.as_array()) {
            for v in arr {
                if let Some(s) = v.as_str() {
                    if !s.trim().is_empty() {
                        paths.push(s.trim().to_string());
                    }
                }
            }
        }
    }
    if refs.is_empty() && paths.is_empty() {
        refs.extend(step.input_handles.iter().cloned().filter(|s| !s.trim().is_empty()));
        if refs.is_empty() {
            if let Some(h) = input {
                refs.push(h.id.clone());
            }
        }
    }
    for r in refs {
        let p = resolve_handle_or_path(session, &r);
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    if paths.len() < 2 {
        return Err("栅格镶嵌至少需要两幅输入栅格".into());
    }
    if paths.len() > 128 {
        return Err("栅格镶嵌单次最多支持 128 幅栅格".into());
    }
    let (out_id, out_path) = require_output(step, "tif", session)?;
    let target_crs = arg_str(&step.args, &["targetCrs", "dstCrs"]);
    let resampling = arg_str(&step.args, &["resampling", "resampleMethod"]).unwrap_or_else(|| "nearest".into());
    let methods = [
        "nearest", "bilinear", "cubic", "cubicspline", "lanczos", "average", "mode", "max", "min", "med", "q1", "q3",
    ];
    if !methods.contains(&resampling.as_str()) {
        return Err(format!("不支持的重采样方法 '{resampling}'"));
    }
    let mut crs_list: Vec<String> = Vec::new();
    for p in &paths {
        let info = inspect_raster(p)?;
        if let Some(c) = info.crs.clone() {
            if !c.trim().is_empty() {
                crs_list.push(c);
            }
        }
    }
    if crs_list.len() > 1 && target_crs.is_none() {
        let first = &crs_list[0];
        if crs_list.iter().any(|c| !crs_equal(c, first)) {
            return Err("镶嵌输入 CRS 不一致，请提供 targetCrs".into());
        }
    }
    let vrt_path = unique_temp_path(session, &format!("mosaic_{out_id}"), "vrt");
    let _ = std::fs::remove_file(&vrt_path);
    let mut vrt_args: Vec<String> = vec!["-q".into(), "-overwrite".into(), vrt_path.display().to_string()];
    vrt_args.extend(paths.iter().cloned());
    run_utility("gdalbuildvrt", &vrt_args)?;
    let run_result = if let Some(tc) = target_crs {
        let args: Vec<String> = vec![
            "-overwrite".into(),
            "-q".into(),
            "-of".into(),
            "GTiff".into(),
            "-co".into(),
            "TILED=YES".into(),
            "-co".into(),
            "COMPRESS=DEFLATE".into(),
            "-r".into(),
            resampling,
            "-t_srs".into(),
            tc,
            vrt_path.display().to_string(),
            out_path.display().to_string(),
        ];
        run_utility("gdalwarp", &args)
    } else {
        let args: Vec<String> = vec![
            "-q".into(),
            "-of".into(),
            "GTiff".into(),
            "-co".into(),
            "TILED=YES".into(),
            "-co".into(),
            "COMPRESS=DEFLATE".into(),
            vrt_path.display().to_string(),
            out_path.display().to_string(),
        ];
        run_utility("gdal_translate", &args)
    };
    let _ = std::fs::remove_file(&vrt_path);
    run_result?;
    let info = inspect_raster(&out_path.display().to_string())?;
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("镶嵌成果（{} 幅）", paths.len()),
    );
    Ok((
        format!(
            "栅格镶嵌完成：{} 幅 → {}×{}，输出 {out_id}",
            paths.len(),
            info.width,
            info.height
        ),
        Vec::new(),
    ))
}

// ---------------------------------------------------------------------------
// Raster -> Polygon
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct GridEdge {
    from_x: i32,
    from_y: i32,
    to_x: i32,
    to_y: i32,
    dir: u8,
}

fn ring_signed_area(points: &[(f64, f64)]) -> f64 {
    let mut area = 0.0;
    for i in 0..points.len() {
        let (x1, y1) = points[i];
        let (x2, y2) = points[(i + 1) % points.len()];
        area += x1 * y2 - x2 * y1;
    }
    area / 2.0
}

fn point_in_ring(x: f64, y: f64, ring: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (xi, yi) = ring[i];
        let (xj, yj) = ring[j];
        let intersects = ((yi > y) != (yj > y))
            && (x < (xj - xi) * (y - yi) / (yj - yi + if (yj - yi).abs() < 1e-30 { 1e-30 } else { 0.0 }) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn extract_region_rings(edges: &[GridEdge]) -> Vec<Vec<(f64, f64)>> {
    let mut outgoing: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (idx, edge) in edges.iter().enumerate() {
        outgoing.entry((edge.from_x, edge.from_y)).or_default().push(idx);
    }
    let mut used = vec![false; edges.len()];
    let mut rings: Vec<Vec<(f64, f64)>> = Vec::new();
    let preference = |incoming: u8| -> [u8; 4] {
        [(incoming + 1) % 4, incoming, (incoming + 3) % 4, (incoming + 2) % 4]
    };
    for start_idx in 0..edges.len() {
        if used[start_idx] {
            continue;
        }
        let start = edges[start_idx];
        let mut ring: Vec<(f64, f64)> = vec![(start.from_x as f64, start.from_y as f64)];
        let mut current_idx = start_idx;
        let mut current = start;
        used[current_idx] = true;
        let mut guard = 0usize;
        while guard < edges.len() + 2 {
            guard += 1;
            ring.push((current.to_x as f64, current.to_y as f64));
            if current.to_x == start.from_x && current.to_y == start.from_y {
                break;
            }
            let candidates: Vec<usize> = outgoing
                .get(&(current.to_x, current.to_y))
                .map(|list| list.iter().copied().filter(|i| !used[*i]).collect())
                .unwrap_or_default();
            if candidates.is_empty() {
                break;
            }
            let mut chosen = candidates[0];
            if candidates.len() > 1 {
                for direction in preference(current.dir) {
                    if let Some(found) = candidates.iter().copied().find(|i| edges[*i].dir == direction) {
                        chosen = found;
                        break;
                    }
                }
            }
            current_idx = chosen;
            current = edges[current_idx];
            used[current_idx] = true;
        }
        if ring.len() >= 4 && ring[0].0 == ring[ring.len() - 1].0 && ring[0].1 == ring[ring.len() - 1].1 {
            ring.pop();
            rings.push(ring);
        }
    }
    rings
}

fn json_number(v: f64) -> Value {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e15 {
        Value::from(v as i64)
    } else {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

fn world_coord(v: f64) -> f64 {
    (v * 1e9).round() / 1e9
}

struct PolygonFeature {
    value: f64,
    cell_count: usize,
    geometry: Value,
}

fn polygonize_values(
    values: &[f64],
    width: usize,
    height: usize,
    min_x: f64,
    max_y: f64,
    cell_w: f64,
    cell_h: f64,
    nodata: Option<f64>,
    connectivity: u8,
    min_pixels: usize,
) -> Vec<PolygonFeature> {
    let total = width * height;
    let is_nodata = |v: f64| -> bool {
        !v.is_finite() || nodata.is_some_and(|nd| v == nd || (v - nd).abs() < 1e-12)
    };
    let mut labels: Vec<i32> = vec![-1; total];
    let neighbors: &[(i32, i32)] = if connectivity == 8 {
        &[(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (-1, 1), (1, -1), (1, 1)]
    } else {
        &[(-1, 0), (1, 0), (0, -1), (0, 1)]
    };
    let to_world = |gx: f64, gy: f64| -> (f64, f64) {
        (
            world_coord(min_x + gx * cell_w),
            world_coord(max_y - gy * cell_h),
        )
    };
    let mut out: Vec<PolygonFeature> = Vec::new();
    let mut queue: VecDeque<usize> = VecDeque::new();
    for start in 0..total {
        if labels[start] != -1 {
            continue;
        }
        let start_value = values[start];
        if is_nodata(start_value) {
            labels[start] = -2;
            continue;
        }
        let region_id = out.len() as i32 + 1;
        queue.clear();
        queue.push_back(start);
        labels[start] = region_id;
        let mut cells: Vec<usize> = Vec::new();
        while let Some(current) = queue.pop_front() {
            cells.push(current);
            let row = (current / width) as i32;
            let col = (current % width) as i32;
            for &(dc, dr) in neighbors {
                let nc = col + dc;
                let nr = row + dr;
                if nc < 0 || nr < 0 || nc >= width as i32 || nr >= height as i32 {
                    continue;
                }
                let next = (nr as usize) * width + (nc as usize);
                if labels[next] != -1 {
                    continue;
                }
                let next_value = values[next];
                if is_nodata(next_value) || next_value != start_value {
                    continue;
                }
                labels[next] = region_id;
                queue.push_back(next);
            }
        }
        let cell_count = cells.len();
        if cell_count < min_pixels.max(1) {
            continue;
        }
        let mut edges: Vec<GridEdge> = Vec::new();
        for &cell in &cells {
            let row = (cell / width) as i32;
            let col = (cell % width) as i32;
            let top = if row > 0 { values[((row - 1) as usize) * width + col as usize] } else { f64::NAN };
            let bottom = if (row as usize) + 1 < height { values[((row + 1) as usize) * width + col as usize] } else { f64::NAN };
            let left = if col > 0 { values[(row as usize) * width + (col - 1) as usize] } else { f64::NAN };
            let right = if (col as usize) + 1 < width { values[(row as usize) * width + (col + 1) as usize] } else { f64::NAN };
            if row == 0 || is_nodata(top) || top != start_value {
                edges.push(GridEdge { from_x: col, from_y: row, to_x: col + 1, to_y: row, dir: 0 });
            }
            if (col as usize) + 1 >= width || is_nodata(right) || right != start_value {
                edges.push(GridEdge { from_x: col + 1, from_y: row, to_x: col + 1, to_y: row + 1, dir: 1 });
            }
            if (row as usize) + 1 >= height || is_nodata(bottom) || bottom != start_value {
                edges.push(GridEdge { from_x: col + 1, from_y: row + 1, to_x: col, to_y: row + 1, dir: 2 });
            }
            if col == 0 || is_nodata(left) || left != start_value {
                edges.push(GridEdge { from_x: col, from_y: row + 1, to_x: col, to_y: row, dir: 3 });
            }
        }
        let grid_rings = extract_region_rings(&edges);
        struct Outer {
            ring: Vec<(f64, f64)>,
            area: f64,
            holes: Vec<Vec<(f64, f64)>>,
        }
        let mut outers: Vec<Outer> = Vec::new();
        let mut holes: Vec<Vec<(f64, f64)>> = Vec::new();
        for ring in grid_rings {
            let area = ring_signed_area(&ring);
            if area > 0.0 {
                outers.push(Outer { ring, area, holes: Vec::new() });
            } else if area < 0.0 {
                holes.push(ring);
            }
        }
        for hole in holes {
            let cx = hole.iter().map(|p| p.0).sum::<f64>() / hole.len() as f64;
            let cy = hole.iter().map(|p| p.1).sum::<f64>() / hole.len() as f64;
            let owner = outers
                .iter_mut()
                .filter(|o| point_in_ring(cx, cy, &o.ring))
                .min_by(|a, b| a.area.abs().partial_cmp(&b.area.abs()).unwrap_or(Ordering::Equal));
            if let Some(owner) = owner {
                owner.holes.push(hole);
            }
        }
        let mut polygons: Vec<Value> = Vec::new();
        for outer in outers {
            let mut exterior: Vec<Value> = outer
                .ring
                .iter()
                .map(|&(gx, gy)| {
                    let (x, y) = to_world(gx, gy);
                    json!([x, y])
                })
                .collect();
            if let Some(first) = exterior.first().cloned() {
                exterior.push(first);
            }
            let mut rings_json: Vec<Value> = vec![Value::Array(exterior)];
            for hole in outer.holes {
                let mut ring: Vec<Value> = hole
                    .iter()
                    .map(|&(gx, gy)| {
                        let (x, y) = to_world(gx, gy);
                        json!([x, y])
                    })
                    .collect();
                if let Some(first) = ring.first().cloned() {
                    ring.push(first);
                }
                rings_json.push(Value::Array(ring));
            }
            polygons.push(Value::Array(rings_json));
        }
        if polygons.is_empty() {
            continue;
        }
        let geometry = if polygons.len() == 1 {
            json!({"type": "Polygon", "coordinates": polygons[0]})
        } else {
            json!({"type": "MultiPolygon", "coordinates": polygons})
        };
        out.push(PolygonFeature {
            value: start_value,
            cell_count,
            geometry,
        });
    }
    out
}

pub(crate) fn run_raster_to_polygon(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = input.ok_or("缺少输入栅格句柄")?;
    let (out_id, out_path) = require_output(step, "gpkg", session)?;
    let band = arg_i64(&step.args, &["band"]).unwrap_or(1) as i32;
    let connectivity = if arg_i64(&step.args, &["connectivity"]).unwrap_or(4) == 8 { 8u8 } else { 4u8 };
    let min_pixels = arg_i64(&step.args, &["minPixels", "min_pixels"]).unwrap_or(1).max(1) as usize;
    let value_field = arg_str(&step.args, &["valueField", "value_field"]).unwrap_or_else(|| "value".into());
    let layer_name = arg_str(&step.args, &["layerName", "layer_name"]).unwrap_or_else(|| "polygons".into());
    let info = inspect_raster(&h.path)?;
    let ext = info.extent.clone().ok_or("栅格缺少有效范围")?;
    let band_data = read_band(&h.path, band, MAX_RAW_RASTER_PIXELS)?;
    let width = band_data.width as usize;
    let height = band_data.height as usize;
    if width == 0 || height == 0 || band_data.values.len() != width * height {
        return Err("栅格尺寸无效或读取像元数量不匹配".into());
    }
    let cell_w = (ext.max_x - ext.min_x) / width as f64;
    let cell_h = (ext.max_y - ext.min_y) / height as f64;
    let features = polygonize_values(
        &band_data.values,
        width,
        height,
        ext.min_x,
        ext.max_y,
        cell_w,
        cell_h,
        band_data.nodata,
        connectivity,
        min_pixels,
    );
    if features.is_empty() {
        return Err("栅格未生成任何有效多边形要素".into());
    }
    let crs = band_data.crs.clone().or_else(|| info.crs.clone());
    let geojson_path = unique_temp_path(session, &format!("polygonize_{out_id}"), "geojson");
    let feature_values: Vec<Value> = features
        .iter()
        .map(|f| {
            let mut props = Map::new();
            props.insert(value_field.clone(), json_number(f.value));
            props.insert("cell_count".into(), json!(f.cell_count));
            json!({"type": "Feature", "properties": Value::Object(props), "geometry": f.geometry})
        })
        .collect();
    let fc = json!({"type": "FeatureCollection", "features": feature_values});
    std::fs::write(&geojson_path, serde_json::to_string(&fc).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut cli: Vec<String> = vec![
        "-q".into(),
        "-f".into(),
        "GPKG".into(),
        "-nln".into(),
        layer_name,
        "-lco".into(),
        "SPATIAL_INDEX=YES".into(),
    ];
    if let Some(crs) = crs.filter(|c| !c.trim().is_empty()) {
        cli.push("-a_srs".into());
        cli.push(crs);
    }
    cli.push(out_path.display().to_string());
    cli.push(geojson_path.display().to_string());
    let res = run_utility("ogr2ogr", &cli);
    let _ = std::fs::remove_file(&geojson_path);
    res?;
    let vinfo = inspect_vector(&out_path.display().to_string())?;
    let count = vinfo.layers.first().and_then(|l| l.feature_count).unwrap_or(0);
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 栅格矢量化", h.label),
    );
    Ok((
        format!(
            "栅格转多边形完成：{} 个要素（{}×{} 像元），输出 {out_id}",
            count, width, height
        ),
        Vec::new(),
    ))
}

// ---------------------------------------------------------------------------
// Zonal statistics
// ---------------------------------------------------------------------------

pub(crate) fn run_zonal_statistics(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let explicit_raster = arg_str(&step.args, &["rasterPath", "raster_path", "rasterHandle", "raster_handle"]);
    let raster_path = if let Some(r) = &explicit_raster {
        resolve_handle_or_path(session, r)
    } else if let Some(h) = input {
        h.path.clone()
    } else {
        return Err("gis_zonal_statistics 需要栅格输入句柄或 rasterPath".into());
    };
    let zone_ref = if let Some(z) = arg_str(
        &step.args,
        &["zoneHandle", "zonesHandle", "zonePath", "zonesPath", "vectorHandle", "vectorPath"],
    ) {
        Some(z)
    } else {
        step.input_handles
            .iter()
            .find(|id| {
                let p = session
                    .handles
                    .get(*id)
                    .map(|h| h.path.clone())
                    .unwrap_or_else(|| (*id).clone());
                p != raster_path
            })
            .cloned()
    }
    .ok_or("gis_zonal_statistics 需要分区矢量图层（zoneHandle/zonePath 或第二个输入句柄）")?;
    let zone_path = resolve_handle_or_path(session, &zone_ref);
    let zone_field = arg_str(&step.args, &["zoneField", "zone_field"])
        .ok_or("gis_zonal_statistics 需要 zoneField")?;
    let band = arg_i64(&step.args, &["band"]).unwrap_or(1) as i32;
    let allowed_stats = ["count", "min", "max", "sum", "mean", "stddev"];
    let stats: Vec<String> = match step.args.get("stats").and_then(|v| v.as_array()) {
        Some(arr) => {
            let mut out: Vec<String> = Vec::new();
            for v in arr {
                if let Some(s) = v.as_str() {
                    if !out.iter().any(|x| x == s) {
                        out.push(s.to_string());
                    }
                }
            }
            out
        }
        None => allowed_stats.iter().map(|s| s.to_string()).collect(),
    };
    if stats.is_empty() {
        return Err("gis_zonal_statistics 至少需要一个统计项".into());
    }
    for stat in &stats {
        if !allowed_stats.contains(&stat.as_str()) {
            return Err(format!("不支持的统计项 '{stat}'"));
        }
    }
    let info = inspect_raster(&raster_path)?;
    let ext = info.extent.clone().ok_or("源栅格缺少有效范围")?;
    let zone_info = inspect_vector(&zone_path)?;
    let zone_layer = select_vector_layer(&zone_info, arg_str(&step.args, &["sourceLayer", "source_layer"]).as_deref())?;
    if !zone_layer.fields.iter().any(|f| f.name == zone_field) {
        return Err(format!("分区字段 '{zone_field}' 不存在于图层 '{}'", zone_layer.name));
    }
    let mut warnings: Vec<String> = Vec::new();
    let (prepared_path, prepared_layer, w) = reproject_vector_for_raster(
        session,
        &zone_path,
        Some(&zone_layer.name),
        zone_layer.crs.as_deref(),
        info.crs.as_deref(),
        &format!("zonal_{}", short_id(session)),
    )?;
    warnings.extend(w);
    let zone_tif = unique_temp_path(session, "zonal_zones", "tif");
    let _ = std::fs::remove_file(&zone_tif);
    let sentinel = -999999.0;
    let mut cli: Vec<String> = vec![
        "-of".into(),
        "GTiff".into(),
        "-ot".into(),
        "Float64".into(),
        "-te".into(),
        ext.min_x.to_string(),
        ext.min_y.to_string(),
        ext.max_x.to_string(),
        ext.max_y.to_string(),
        "-ts".into(),
        info.width.to_string(),
        info.height.to_string(),
        "-init".into(),
        sentinel.to_string(),
        "-a_nodata".into(),
        sentinel.to_string(),
    ];
    if let Some(crs) = info.crs.as_ref().filter(|c| !c.trim().is_empty()) {
        cli.push("-a_srs".into());
        cli.push(crs.clone());
    }
    cli.push("-a".into());
    cli.push(zone_field.clone());
    if arg_bool(&step.args, &["allTouched", "all_touched"]).unwrap_or(false) {
        cli.push("-at".into());
    }
    if !prepared_layer.is_empty() {
        cli.push("-l".into());
        cli.push(prepared_layer);
    }
    cli.push(prepared_path);
    cli.push(zone_tif.display().to_string());
    let rasterize_res = run_utility("gdal_rasterize", &cli);
    if let Err(e) = rasterize_res {
        let _ = std::fs::remove_file(&zone_tif);
        return Err(e.to_string());
    }
    let values = read_band(&raster_path, band, MAX_RAW_RASTER_PIXELS)?;
    let zone_values = read_band(&zone_tif.display().to_string(), 1, MAX_RAW_RASTER_PIXELS);
    let _ = std::fs::remove_file(&zone_tif);
    let zone_values = zone_values?;
    if values.values.len() != zone_values.values.len() {
        return Err("分区栅格与源栅格尺寸不一致".into());
    }
    struct Accum {
        count: u64,
        sum: f64,
        sum_sq: f64,
        min: f64,
        max: f64,
    }
    let mut acc: BTreeMap<u64, (f64, Accum)> = BTreeMap::new();
    let mut pixel_count: u64 = 0;
    let src_nodata = values.nodata;
    for i in 0..values.values.len() {
        let zone = zone_values.values[i];
        if !zone.is_finite() || zone == sentinel || (zone_values.nodata.is_some_and(|nd| zone == nd)) {
            continue;
        }
        let v = values.values[i];
        if !v.is_finite() || src_nodata.is_some_and(|nd| v == nd || (v - nd).abs() < 1e-12) {
            continue;
        }
        pixel_count += 1;
        let entry = acc.entry(zone.to_bits()).or_insert_with(|| {
            (
                zone,
                Accum { count: 0, sum: 0.0, sum_sq: 0.0, min: v, max: v },
            )
        });
        let a = &mut entry.1;
        a.count += 1;
        a.sum += v;
        a.sum_sq += v * v;
        if v < a.min {
            a.min = v;
        }
        if v > a.max {
            a.max = v;
        }
    }
    let mut zone_items: Vec<(f64, Accum)> = acc.into_values().collect();
    zone_items.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    let zone_count = zone_items.len();
    let max_rows = arg_i64(&step.args, &["maxRows", "max_rows"]).unwrap_or(10_000).clamp(1, 50_000) as usize;
    if zone_count > max_rows {
        warnings.push(format!("分区统计结果已截断为前 {max_rows} 个分区（共 {zone_count} 个）"));
    }
    let mut rows: Vec<Value> = Vec::new();
    for (zone, a) in zone_items.into_iter().take(max_rows) {
        let mean = a.sum / a.count as f64;
        let variance = (a.sum_sq / a.count as f64 - mean * mean).max(0.0);
        let mut row = Map::new();
        row.insert(zone_field.clone(), json_number(zone));
        if stats.iter().any(|s| s == "count") {
            row.insert("count".into(), json!(a.count));
        }
        if stats.iter().any(|s| s == "min") {
            row.insert("min".into(), json_number(a.min));
        }
        if stats.iter().any(|s| s == "max") {
            row.insert("max".into(), json_number(a.max));
        }
        if stats.iter().any(|s| s == "sum") {
            row.insert("sum".into(), json_number(a.sum));
        }
        if stats.iter().any(|s| s == "mean") {
            row.insert("mean".into(), json_number(mean));
        }
        if stats.iter().any(|s| s == "stddev") {
            row.insert("stddev".into(), json_number(variance.sqrt()));
        }
        rows.push(Value::Object(row));
    }
    let preview: Vec<&Value> = rows.iter().take(20).collect();
    let preview_json = serde_json::to_string(&preview).map_err(|e| e.to_string())?;
    Ok((
        format!(
            "分区统计完成：{zone_count} 个分区，有效像元 {pixel_count}；字段 {zone_field}；统计项 {}；结果 {preview_json}",
            stats.join(",")
        ),
        warnings,
    ))
}

fn short_id(session: &AgentSession) -> String {
    session.id.chars().take(8).collect()
}

// ---------------------------------------------------------------------------
// Interpolation
// ---------------------------------------------------------------------------

pub(crate) fn run_interpolate_raster(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let point_path = if let Some(h) = input {
        h.path.clone()
    } else {
        let p = arg_str(&step.args, &["pointPath", "sourcePath", "vectorPath", "sourceHandle"])
            .ok_or("gis_interpolate_raster 需要点矢量输入")?;
        resolve_handle_or_path(session, &p)
    };
    let (out_id, out_path) = require_output(step, "tif", session)?;
    let vinfo = inspect_vector(&point_path)?;
    let layer = select_vector_layer(&vinfo, arg_str(&step.args, &["sourceLayer", "source_layer"]).as_deref())?;
    if !layer.geometry_type.as_deref().unwrap_or("").to_ascii_lowercase().contains("point") {
        return Err("空间插值需要点矢量图层".into());
    }
    let z_field = arg_str(&step.args, &["zField", "z_field", "zValueField", "valueField", "field"])
        .ok_or("gis_interpolate_raster 需要 zField")?;
    if !layer.fields.iter().any(|f| f.name == z_field) {
        return Err(format!("Z 字段 '{z_field}' 不存在于图层 '{}'", layer.name));
    }
    let algorithm = arg_str(&step.args, &["algorithm", "method"]).unwrap_or_else(|| "invdist".into());
    if !["invdist", "linear", "nearest", "average"].contains(&algorithm.as_str()) {
        return Err(format!("不支持的插值算法 '{algorithm}'"));
    }
    let mut parts: Vec<String> = vec![algorithm.clone()];
    if algorithm == "invdist" || algorithm == "average" {
        if algorithm == "invdist" {
            if let Some(power) = arg_f64(&step.args, &["power"]) {
                if !power.is_finite() || power <= 0.0 {
                    return Err("IDW power 必须为正数".into());
                }
                parts.push(format!("power={power}"));
            }
            if let Some(smoothing) = arg_f64(&step.args, &["smoothing"]) {
                if !smoothing.is_finite() || smoothing < 0.0 {
                    return Err("IDW smoothing 必须为非负数".into());
                }
                parts.push(format!("smoothing={smoothing}"));
            }
        }
        if let Some(radius) = arg_f64(&step.args, &["radius"]) {
            if !radius.is_finite() || radius <= 0.0 {
                return Err("搜索半径必须为正数".into());
            }
            parts.push(format!("radius1={radius}"));
            parts.push(format!("radius2={radius}"));
        }
        if let Some(m) = arg_i64(&step.args, &["minPoints", "min_points"]) {
            parts.push(format!("min_points={}", m.max(1)));
        }
        if let Some(m) = arg_i64(&step.args, &["maxPoints", "max_points"]) {
            parts.push(format!("max_points={}", m.max(1)));
        }
    }
    let algorithm_spec = parts.join(":");
    let template_arg = arg_str(
        &step.args,
        &["templateRasterPath", "templateRasterHandle", "templateHandle", "templatePath", "template"],
    );
    let (ext, width, height, crs) = if let Some(template) = template_arg {
        let tpath = resolve_handle_or_path(session, &template);
        let ti = inspect_raster(&tpath)?;
        let ext = ti.extent.clone().ok_or("模板栅格缺少有效范围")?;
        (ext, ti.width, ti.height, ti.crs.clone())
    } else {
        let cell = arg_f64(&step.args, &["cellSizeMeters", "cellSize", "cell_size"])
            .filter(|v| v.is_finite() && *v > 0.0)
            .ok_or("未提供模板栅格时必须提供正数 cellSizeMeters")?;
        let ext = layer.extent.clone().ok_or("输入点图层缺少有效范围")?;
        if layer.crs.as_deref().map(is_geographic_crs).unwrap_or(false) {
            return Err("使用 cellSizeMeters 插值需要投影点图层，或提供模板栅格".into());
        }
        let span_x = ext.max_x - ext.min_x;
        let span_y = ext.max_y - ext.min_y;
        if span_x <= 0.0 || span_y <= 0.0 {
            return Err("输入点范围宽或高为 0".into());
        }
        let width = ((span_x / cell) - 1e-9).ceil().max(1.0) as i32;
        let height = ((span_y / cell) - 1e-9).ceil().max(1.0) as i32;
        if (width as u64) * (height as u64) > MAX_RAW_RASTER_PIXELS * 2 {
            return Err(format!("插值网格 {width}×{height} 超过本地分析上限"));
        }
        (ext, width, height, layer.crs.clone())
    };
    let mut warnings: Vec<String> = Vec::new();
    let (prepared_path, prepared_layer, w) = reproject_vector_for_raster(
        session,
        &point_path,
        Some(&layer.name),
        layer.crs.as_deref(),
        crs.as_deref(),
        &format!("interp_{out_id}"),
    )?;
    warnings.extend(w);
    let mut cli: Vec<String> = vec![
        "-of".into(),
        "GTiff".into(),
        "-ot".into(),
        "Float32".into(),
        "-zfield".into(),
        z_field,
        "-a".into(),
        algorithm_spec,
        "-txe".into(),
        ext.min_x.to_string(),
        ext.max_x.to_string(),
        "-tye".into(),
        ext.min_y.to_string(),
        ext.max_y.to_string(),
        "-outsize".into(),
        width.to_string(),
        height.to_string(),
        "-co".into(),
        "TILED=YES".into(),
        "-co".into(),
        "COMPRESS=DEFLATE".into(),
    ];
    if let Some(crs) = crs.filter(|c| !c.trim().is_empty()) {
        cli.push("-a_srs".into());
        cli.push(crs);
    }
    if !prepared_layer.is_empty() {
        cli.push("-l".into());
        cli.push(prepared_layer);
    }
    cli.push(prepared_path);
    cli.push(out_path.display().to_string());
    run_utility("gdal_grid", &cli)?;
    let info = inspect_raster(&out_path.display().to_string())?;
    session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 空间插值 {algorithm}", layer.name),
    );
    Ok((
        format!(
            "空间插值完成：{algorithm}，{}×{}，输出 {out_id}",
            info.width, info.height
        ),
        warnings,
    ))
}
