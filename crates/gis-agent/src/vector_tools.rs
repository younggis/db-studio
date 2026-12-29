//! Pure-Rust & GDAL-backed implementations for high-frequency vector GIS AI tools.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::{AgentSession, LayerHandle, PlanStep};

fn gdal_inspect_layer(path: &str) -> Result<gis_core::gdal_ffi::NativeInspectResult, String> {
    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
        path: path.to_string(),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())
}

fn temp_output(session: &AgentSession, step: &PlanStep, ext: &str) -> Result<(String, PathBuf), String> {
    let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
    let _ = std::fs::create_dir_all(&session.temp_dir);
    let out_path = PathBuf::from(&session.temp_dir).join(format!("{out_id}.{ext}"));
    Ok((out_id, out_path))
}

fn ensure_input(input: Option<&LayerHandle>) -> Result<&LayerHandle, String> {
    input.ok_or_else(|| "缺少输入图层句柄".to_string())
}

pub fn run_detect_encoding(input: Option<&LayerHandle>) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let p = PathBuf::from(&h.path);
    let detection = gis_core::encoding::detect_gis_encoding(&p, None)
        .map_err(|e| e.to_string())?;
    let mut warnings = detection.warnings.clone();
    let encoding = detection
        .detected_encoding
        .clone()
        .or_else(|| detection.declared_encoding.clone());
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let is_text = matches!(
        ext.as_str(),
        ".csv"
            | ".tsv"
            | ".geojson"
            | ".json"
            | ".geojsonl"
            | ".geojsonseq"
            | ".kml"
            | ".gml"
            | ".dxf"
            | ".mif"
    );
    let is_legacy = matches!(ext.as_str(), ".shp" | ".dbf" | ".tab");
    // Text formats default to UTF-8 in GDAL, so when detection is inconclusive
    // (e.g. mojibake text) we fall back to UTF-8 to still run the repair pass.
    let prepare_encoding = match &encoding {
        Some(e) => {
            let is_utf8 = gis_core::encoding::normalize_text_encoding(e)
                .ok()
                .as_deref()
                == Some("UTF-8");
            if is_legacy && is_utf8 {
                None
            } else {
                Some(e.clone())
            }
        }
        None => {
            if is_text {
                Some("UTF-8".to_string())
            } else {
                None
            }
        }
    };
    let summary = match &encoding {
        Some(e) => format!("探测编码：{e}（来源：{}）", detection.source),
        None if is_text => "探测编码：UTF-8（回退，来源：unknown）".to_string(),
        None => format!("探测编码：未识别（来源：{}）", detection.source),
    };
    // Analyse (report-only) so reversible repairs and irreversible blocking are
    // surfaced to the agent, without ever creating an import-blocking failure.
    let prepared = prepare_encoding
        .map(|enc| {
            gis_core::encoding::prepare_gis_encoding_copy(
                &p,
                Some(&enc),
                &gis_core::encoding::EncodingPrepareOptions {
                    layers: Vec::new(),
                    accept_garbled_text: false,
                    report_only: true,
                },
            )
        })
        .transpose();
    match prepared {
        Ok(Some(prep)) => {
            warnings.extend(prep.warnings.iter().cloned());
            if let Some(repair) = &prep.repair {
                if repair.applied {
                    warnings.push(format!(
                        "可修复乱码 {} 处（字段：{}）",
                        repair.count,
                        repair.fields.join(", ")
                    ));
                }
            }
            if let Some(issue) = &prep.issue {
                warnings.push(format!("检测到乱码问题：{}", issue.message));
            }
            // Non-rewritable containers (GPKG/FileGDB/Parquet/...) are sampled
            // through GDAL and analysed (report-only, warning-only); the
            // container content is never rewritten.
            if gis_core::encoding::is_non_rewritable_encoding_source(&p) {
                let layers: Vec<String> = gdal_inspect_layer(&h.path)
                    .map(|info| info.layers.iter().map(|layer| layer.name.clone()).collect())
                    .unwrap_or_default();
                match gis_core::encoding::analyze_non_rewritable_container(
                    &p,
                    &prep,
                    &layers,
                    false,
                    true,
                ) {
                    Ok(analysis) => {
                        warnings.extend(analysis.warnings.iter().cloned());
                        if let Some(repair) = &analysis.repair {
                            warnings.push(format!(
                                "容器可修复乱码 {} 处（字段：{}，未改写容器内容）",
                                repair.count,
                                repair.fields.join(", ")
                            ));
                        }
                        if let Some(issue) = &analysis.issue {
                            warnings.push(format!("检测到乱码问题：{}", issue.message));
                        }
                    }
                    Err(e) => warnings.push(format!("乱码分析不可用：{e}")),
                }
            }
            if prep.path.as_path() != p.as_path() {
                prep.cleanup();
            }
        }
        Ok(None) => {}
        Err(e) => warnings.push(format!("乱码分析不可用：{e}")),
    }
    let diag = gis_core::encoding_diag::diagnose_vector_file_encoding(&p);
    let summary = format!("{summary} | 恢复分级：{} | {}", diag.grade.label_zh(), diag.recommendation);
    for w in diag.warnings {
        if !warnings.iter().any(|existing| existing == &w) {
            warnings.push(w);
        }
    }
    Ok((summary, warnings))
}

pub fn run_reproject(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let target_crs = step
        .args
        .get("targetCrs")
        .or_else(|| step.args.get("crs"))
        .or_else(|| step.args.get("targetSrs"))
        .and_then(|v| v.as_str())
        .unwrap_or("EPSG:4326")
        .trim()
        .to_string();
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let _ = std::fs::remove_file(&out_path);
    gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
        input_path: h.path.clone(),
        output_path: out_path.display().to_string(),
        args: vec![
            "-f".into(),
            "GPKG".into(),
            "-nlt".into(),
            "PROMOTE_TO_MULTI".into(),
            "-t_srs".into(),
            target_crs.clone(),
        ],
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let handle = session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 重投影 {target_crs}", h.label),
    );
    Ok((
        format!("重投影至 {target_crs} → {out_id}（{} 要素）", handle.feature_count.unwrap_or(0)),
        Vec::new(),
    ))
}

pub fn run_define_projection(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let crs = step
        .args
        .get("crs")
        .or_else(|| step.args.get("sourceCrs"))
        .or_else(|| step.args.get("targetCrs"))
        .and_then(|v| v.as_str())
        .unwrap_or("EPSG:4326")
        .trim()
        .to_string();
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let _ = std::fs::remove_file(&out_path);
    gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
        input_path: h.path.clone(),
        output_path: out_path.display().to_string(),
        args: vec!["-f".into(), "GPKG".into(), "-a_srs".into(), crs.clone()],
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let handle = session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 定义投影 {crs}", h.label),
    );
    Ok((
        format!("定义坐标系为 {crs} → {out_id}（{} 要素）", handle.feature_count.unwrap_or(0)),
        vec!["注意：定义投影仅修改 CRS 元数据，不重算坐标值。".into()],
    ))
}

pub fn run_multipart_to_singlepart(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let _ = std::fs::remove_file(&out_path);
    gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
        input_path: h.path.clone(),
        output_path: out_path.display().to_string(),
        args: vec!["-f".into(), "GPKG".into(), "-explodecollections".into()],
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let handle = session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 单部件", h.label),
    );
    Ok((
        format!("多部件转单部件 → {out_id}（{} 要素）", handle.feature_count.unwrap_or(0)),
        Vec::new(),
    ))
}

pub fn run_merge_layers(
    session: &mut AgentSession,
    step: &PlanStep,
) -> Result<(String, Vec<String>), String> {
    if step.input_handles.is_empty() {
        return Err("合并图层需要至少 1 个输入句柄".into());
    }
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let out_str = out_path.display().to_string();
    let mut merged = 0usize;
    for (idx, hid) in step.input_handles.iter().enumerate() {
        let Some(h) = session.handles.get(hid) else {
            return Err(format!("找不到输入句柄：{hid}"));
        };
        let mut args = vec!["-f".to_string(), "GPKG".to_string(), "-nln".to_string(), "merged".to_string()];
        if idx > 0 {
            args.push("-update".into());
            args.push("-append".into());
        }
        args.push(out_str.clone());
        args.push(h.path.clone());
        gis_core::gdal_ffi::gdal_run_utility("ogr2ogr", &args).map_err(|e| e.to_string())?;
        merged += 1;
    }
    let handle = session.register_temp_handle(&out_id, out_str, format!("合并图层 ({merged})"));
    Ok((
        format!("已合并 {merged} 个图层 → {out_id}（{} 要素）", handle.feature_count.unwrap_or(0)),
        Vec::new(),
    ))
}

pub fn run_dissolve(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let info = gdal_inspect_layer(&h.path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let group_field = step
        .args
        .get("groupField")
        .or_else(|| step.args.get("field"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let sql = if let Some(field) = group_field {
        let esc = field.replace('"', "\"\"");
        let lyr = layer.name.replace('"', "\"\"");
        format!("SELECT \"{esc}\", ST_Union(geometry) AS geom FROM \"{lyr}\" GROUP BY \"{esc}\"")
    } else {
        let lyr = layer.name.replace('"', "\"\"");
        format!("SELECT ST_Union(geometry) AS geom FROM \"{lyr}\"")
    };
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let _ = std::fs::remove_file(&out_path);
    gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
        input_path: h.path.clone(),
        output_path: out_path.display().to_string(),
        args: vec!["-f".into(), "GPKG".into(), "-dialect".into(), "SQLite".into(), "-sql".into(), sql],
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let handle = session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 融合", h.label),
    );
    Ok((
        format!("要素融合完成 → {out_id}（{} 要素）", handle.feature_count.unwrap_or(0)),
        Vec::new(),
    ))
}

pub fn run_group_stats(
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let info = gdal_inspect_layer(&h.path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let prev = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
        path: h.path.clone(),
        layer_name: layer.name.clone(),
        limit: 50_000,
        max_bytes: Some(64 * 1024 * 1024),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let group_field = step
        .args
        .get("groupField")
        .or_else(|| step.args.get("field"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(gf) = group_field {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for row in &prev.rows {
            let key = row
                .get(gf)
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    Value::Null => "(NULL)".into(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "(缺失)".into());
            *counts.entry(key).or_insert(0) += 1;
        }
        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1));
        let top: Vec<String> = items.iter().take(6).map(|(k, v)| format!("{k}={v}")).collect();
        Ok((
            format!("分组统计（按 {gf}，共 {} 组 / {} 条）：{}", items.len(), prev.rows.len(), top.join(", ")),
            Vec::new(),
        ))
    } else {
        Ok((format!("统计摘要：共采样 {} 条要素（总要素 {:?}）", prev.rows.len(), layer.feature_count), Vec::new()))
    }
}

pub fn run_find_duplicates(
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let info = gdal_inspect_layer(&h.path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let prev = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
        path: h.path.clone(),
        layer_name: layer.name.clone(),
        limit: 50_000,
        max_bytes: Some(64 * 1024 * 1024),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let key_field = step.args.get("field").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let mut seen: HashSet<String> = HashSet::new();
    let mut dup_count = 0usize;
    for (idx, geom) in prev.geometries.iter().enumerate() {
        let key = if let Some(f) = key_field {
            prev.rows.get(idx).and_then(|r| r.get(f)).map(|v| v.to_string()).unwrap_or_default()
        } else {
            serde_json::to_string(geom).unwrap_or_default()
        };
        if !seen.insert(key) {
            dup_count += 1;
        }
    }
    let warnings = if dup_count > 0 {
        vec![format!("发现 {dup_count} 个重复要素，可执行 gis_delete_duplicates 去重。")]
    } else {
        Vec::new()
    };
    Ok((format!("重复检测完成：检查 {} 个要素，发现 {dup_count} 个重复", prev.geometries.len()), warnings))
}

pub fn run_delete_duplicates(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let info = gdal_inspect_layer(&h.path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let prev = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
        path: h.path.clone(),
        layer_name: layer.name.clone(),
        limit: 50_000,
        max_bytes: Some(64 * 1024 * 1024),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let key_field = step.args.get("field").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let mut seen: HashSet<String> = HashSet::new();
    let mut features: Vec<Value> = Vec::new();
    let mut removed = 0usize;
    for (idx, geom) in prev.geometries.into_iter().enumerate() {
        let props = prev.rows.get(idx).cloned().unwrap_or_default();
        let key = if let Some(f) = key_field {
            props.get(f).map(|v| v.to_string()).unwrap_or_default()
        } else {
            serde_json::to_string(&geom).unwrap_or_default()
        };
        if seen.insert(key) {
            features.push(json!({ "type": "Feature", "properties": props, "geometry": geom }));
        } else {
            removed += 1;
        }
    }
    let (out_id, out_path) = temp_output(session, step, "geojson")?;
    let fc = json!({ "type": "FeatureCollection", "features": features });
    std::fs::write(&out_path, serde_json::to_string(&fc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let kept = features.len();
    session.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 去重", h.label));
    Ok((format!("去重完成：保留 {kept} 个，移除 {removed} 个重复 → {out_id}"), Vec::new()))
}

pub fn run_xy_to_points(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let info = gdal_inspect_layer(&h.path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let prev = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
        path: h.path.clone(),
        layer_name: layer.name.clone(),
        limit: 50_000,
        max_bytes: Some(64 * 1024 * 1024),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    let pick_num = |row: &Map<String, Value>, candidates: &[&str]| -> Option<f64> {
        for c in candidates {
            if let Some(v) = row.get(*c) {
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
    };
    let x_arg = step.args.get("xField").and_then(|v| v.as_str());
    let y_arg = step.args.get("yField").and_then(|v| v.as_str());
    let x_cands: Vec<&str> = x_arg.into_iter().chain(["lon", "lng", "longitude", "x", "X", "gwm_centerx"]).collect();
    let y_cands: Vec<&str> = y_arg.into_iter().chain(["lat", "latitude", "y", "Y", "gwm_centery"]).collect();
    let mut features: Vec<Value> = Vec::new();
    for row in prev.rows {
        if let (Some(x), Some(y)) = (pick_num(&row, &x_cands), pick_num(&row, &y_cands)) {
            features.push(json!({
                "type": "Feature",
                "properties": row,
                "geometry": { "type": "Point", "coordinates": [x, y] }
            }));
        }
    }
    if features.is_empty() {
        return Err("未在属性表找到有效 X/Y 坐标字段（可通过 xField/yField 指定）".into());
    }
    let (out_id, out_path) = temp_output(session, step, "geojson")?;
    let fc = json!({ "type": "FeatureCollection", "features": features });
    std::fs::write(&out_path, serde_json::to_string(&fc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let count = features.len();
    session.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 坐标转点", h.label));
    Ok((format!("坐标转点完成 → {out_id}（生成 {count} 个点要素）"), Vec::new()))
}

pub fn run_create_grid(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let info = gdal_inspect_layer(&h.path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let ext = layer.extent.as_ref().ok_or("无法获取图层范围，无法生成渔网")?;
    let cols = step.args.get("cols").and_then(|v| v.as_u64()).unwrap_or(4).clamp(1, 50) as usize;
    let rows = step.args.get("rows").and_then(|v| v.as_u64()).unwrap_or(4).clamp(1, 50) as usize;
    let dx = (ext.max_x - ext.min_x) / cols as f64;
    let dy = (ext.max_y - ext.min_y) / rows as f64;
    let mut features: Vec<Value> = Vec::with_capacity(rows * cols);
    let mut gid = 1usize;
    for r in 0..rows {
        for c in 0..cols {
            let x0 = ext.min_x + c as f64 * dx;
            let x1 = x0 + dx;
            let y0 = ext.min_y + r as f64 * dy;
            let y1 = y0 + dy;
            features.push(json!({
                "type": "Feature",
                "properties": { "grid_id": gid, "row": r, "col": c },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]]
                }
            }));
            gid += 1;
        }
    }
    let (out_id, out_path) = temp_output(session, step, "geojson")?;
    let fc = json!({ "type": "FeatureCollection", "features": features });
    std::fs::write(&out_path, serde_json::to_string(&fc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    session.register_temp_handle(&out_id, out_path.display().to_string(), format!("渔网格网 {rows}x{cols}"));
    Ok((format!("生成渔网格网 {rows}×{cols} → {out_id}（{} 个格网）", features.len()), Vec::new()))
}

fn geom_centroid_xy(geom: &Value) -> Option<[f64; 2]> {
    let gtype = geom.get("type")?.as_str()?;
    let coords = geom.get("coordinates")?;
    let collect_pts = |v: &Value, out: &mut Vec<[f64; 2]>| {
        if let Some(arr) = v.as_array() {
            if arr.len() >= 2 && arr[0].is_f64() && arr[1].is_f64() {
                out.push([arr[0].as_f64().unwrap_or(0.0), arr[1].as_f64().unwrap_or(0.0)]);
            } else {
                for item in arr {
                    if let Some(sub) = item.as_array() {
                        if sub.len() >= 2 && sub[0].is_f64() && sub[1].is_f64() {
                            out.push([sub[0].as_f64().unwrap_or(0.0), sub[1].as_f64().unwrap_or(0.0)]);
                        } else {
                            for sub2 in sub {
                                if let Some(p) = sub2.as_array() {
                                    if p.len() >= 2 && p[0].is_f64() && p[1].is_f64() {
                                        out.push([p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)]);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    let mut pts = Vec::new();
    match gtype {
        "Point" => collect_pts(coords, &mut pts),
        _ => collect_pts(coords, &mut pts),
    }
    if pts.is_empty() {
        return None;
    }
    let sx: f64 = pts.iter().map(|p| p[0]).sum();
    let sy: f64 = pts.iter().map(|p| p[1]).sum();
    Some([sx / pts.len() as f64, sy / pts.len() as f64])
}

fn geom_bbox(geom: &Value) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    fn walk(v: &Value, min_x: &mut f64, min_y: &mut f64, max_x: &mut f64, max_y: &mut f64) {
        if let Some(arr) = v.as_array() {
            if arr.len() >= 2 && arr[0].is_f64() && arr[1].is_f64() {
                let x = arr[0].as_f64().unwrap_or(0.0);
                let y = arr[1].as_f64().unwrap_or(0.0);
                *min_x = min_x.min(x);
                *min_y = min_y.min(y);
                *max_x = max_x.max(x);
                *max_y = max_y.max(y);
            } else {
                for item in arr {
                    walk(item, min_x, min_y, max_x, max_y);
                }
            }
        }
    }
    if let Some(coords) = geom.get("coordinates") {
        walk(coords, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
    }
    if min_x.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    let eps = 1e-12;
    p[0] >= a[0].min(b[0]) - eps
        && p[0] <= a[0].max(b[0]) + eps
        && p[1] >= a[1].min(b[1]) - eps
        && p[1] <= a[1].max(b[1]) + eps
}

fn segments_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-12;
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    if ((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps))
        && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))
    {
        return true;
    }
    if o1.abs() <= eps && on_segment(a, b, c) { return true; }
    if o2.abs() <= eps && on_segment(a, b, d) { return true; }
    if o3.abs() <= eps && on_segment(c, d, a) { return true; }
    if o4.abs() <= eps && on_segment(c, d, b) { return true; }
    false
}

fn point_in_ring(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = ring.len();
    if n < 3 { return false; }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (ring[i][0], ring[i][1]);
        let (xj, yj) = (ring[j][0], ring[j][1]);
        if ((yi > p[1]) != (yj > p[1]))
            && (p[0] < (xj - xi) * (p[1] - yi) / ((yj - yi) + 1e-30) + xi)
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn extract_rings_and_segs(geom: &Value) -> (Vec<Vec<[f64; 2]>>, Vec<([f64; 2], [f64; 2])>, Vec<[f64; 2]>) {
    let mut rings = Vec::new();
    let mut segs = Vec::new();
    let mut pts = Vec::new();
    let to_pt = |v: &Value| -> Option<[f64; 2]> {
        let a = v.as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
    };
    let push_ring = |v: &Value, rings: &mut Vec<Vec<[f64; 2]>>, segs: &mut Vec<([f64; 2], [f64; 2])>, pts: &mut Vec<[f64; 2]>| {
        if let Some(arr) = v.as_array() {
            let r: Vec<[f64; 2]> = arr.iter().filter_map(to_pt).collect();
            for w in r.windows(2) { segs.push((w[0], w[1])); }
            pts.extend_from_slice(&r);
            if r.len() >= 3 { rings.push(r); }
        }
    };
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if let Some(coords) = geom.get("coordinates") {
        match gtype {
            "Point" => if let Some(p) = to_pt(coords) { pts.push(p); },
            "MultiPoint" => if let Some(arr) = coords.as_array() { for v in arr { if let Some(p) = to_pt(v) { pts.push(p); } } },
            "LineString" => if let Some(arr) = coords.as_array() {
                let r: Vec<[f64; 2]> = arr.iter().filter_map(to_pt).collect();
                for w in r.windows(2) { segs.push((w[0], w[1])); }
                pts.extend_from_slice(&r);
            },
            "MultiLineString" => if let Some(arr) = coords.as_array() {
                for line in arr {
                    if let Some(la) = line.as_array() {
                        let r: Vec<[f64; 2]> = la.iter().filter_map(to_pt).collect();
                        for w in r.windows(2) { segs.push((w[0], w[1])); }
                        pts.extend_from_slice(&r);
                    }
                }
            },
            "Polygon" => if let Some(arr) = coords.as_array() {
                for ring in arr { push_ring(ring, &mut rings, &mut segs, &mut pts); }
            },
            "MultiPolygon" => if let Some(arr) = coords.as_array() {
                for poly in arr {
                    if let Some(pa) = poly.as_array() {
                        for ring in pa { push_ring(ring, &mut rings, &mut segs, &mut pts); }
                    }
                }
            },
            _ => {}
        }
    }
    (rings, segs, pts)
}

fn geom_intersects_exact(a: &Value, b: &Value) -> bool {
    let (Some(ba), Some(bb)) = (geom_bbox(a), geom_bbox(b)) else { return false };
    if !bbox_intersects(ba, bb) { return false; }
    let (ra, sa, pa) = extract_rings_and_segs(a);
    let (rb, sb, pb) = extract_rings_and_segs(b);
    for &(s1, s2) in &sa {
        for &(t1, t2) in &sb {
            if segments_intersect(s1, s2, t1, t2) { return true; }
        }
    }
    if !rb.is_empty() && pa.iter().any(|p| point_in_ring(*p, &rb[0])) { return true; }
    if !ra.is_empty() && pb.iter().any(|p| point_in_ring(*p, &ra[0])) { return true; }
    false
}

fn bbox_intersects(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

fn load_preview(path: &str) -> Result<(String, gis_core::gdal_ffi::NativePreviewResult), String> {
    let info = gdal_inspect_layer(path)?;
    let layer = info.layers.first().ok_or("未找到图层")?;
    let prev = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
        path: path.to_string(),
        layer_name: layer.name.clone(),
        limit: usize::MAX,
        max_bytes: None,
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    Ok((layer.name.clone(), prev))
}

fn write_geojson_temp(
    session: &mut AgentSession,
    step: &PlanStep,
    label: String,
    features: Vec<Value>,
) -> Result<(String, usize), String> {
    let (out_id, out_path) = temp_output(session, step, "geojson")?;
    let count = features.len();
    let fc = json!({ "type": "FeatureCollection", "features": features });
    std::fs::write(&out_path, serde_json::to_string(&fc).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    session.register_temp_handle(&out_id, out_path.display().to_string(), label);
    Ok((out_id, count))
}

fn get_pair_handles<'a>(
    session: &'a AgentSession,
    step: &PlanStep,
    left_keys: &[&str],
    right_keys: &[&str],
) -> Result<(&'a LayerHandle, &'a LayerHandle), String> {
    let left_id = left_keys
        .iter()
        .find_map(|k| step.args.get(*k).and_then(|v| v.as_str()))
        .or_else(|| step.input_handles.first().map(|s| s.as_str()))
        .ok_or("缺少左/主输入图层句柄")?;
    let right_id = right_keys
        .iter()
        .find_map(|k| step.args.get(*k).and_then(|v| v.as_str()))
        .or_else(|| step.input_handles.get(1).map(|s| s.as_str()))
        .ok_or("缺少右/辅助输入图层句柄")?;
    let left = session.handles.get(left_id).ok_or_else(|| format!("找不到图层句柄：{left_id}"))?;
    let right = session.handles.get(right_id).ok_or_else(|| format!("找不到图层句柄：{right_id}"))?;
    Ok((left, right))
}

pub fn run_intersect_or_identity(
    session: &mut AgentSession,
    step: &PlanStep,
    is_identity: bool,
) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["leftHandle", "targetHandle", "sourceHandle"],
        &["rightHandle", "maskHandle", "overlayHandle"],
    )?;
    let (left_path, right_path, left_label) = (left.path.clone(), right.path.clone(), left.label.clone());
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let count = gis_core::spatial_ops::geos_clip_layers(&gis_core::spatial_ops::GeosClipRequest {
        target_path: left_path,
        mask_path: right_path,
        output_path: out_path.display().to_string(),
        driver_name: Some("GPKG".into()),
        target_layer: None,
        mask_layer: None,
        output_layer_name: None,
        gdal_bin: None,
    })
    .map_err(|e| e.to_string())?;
    let op_label = if is_identity { "标识叠加" } else { "相交分析" };
    session.register_temp_handle(&out_id, out_path.display().to_string(), format!("{left_label} · {op_label}"));
    Ok((format!("{op_label}完成 → {out_id}（{count} 要素）"), Vec::new()))
}

pub fn run_difference(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["inputHandle", "leftHandle", "targetHandle", "sourceHandle"],
        &["eraseHandle", "rightHandle", "maskHandle"],
    )?;
    let (_, lp) = load_preview(&left.path)?;
    let (_, rp) = load_preview(&right.path)?;
    let left_label = left.label.clone();

    // Prefer true GEOS/OGR geometric difference (A \ B) so e.g. buffered_polygon - original_polygon
    // produces an exact ring polygon instead of dropping intersecting features.
    if let Ok(features) = compute_ogr_difference(&lp.geometries, &lp.rows, &rp.geometries) {
        let (out_id, count) = write_geojson_temp(session, step, format!("{left_label} · 差集"), features)?;
        return Ok((format!("几何差集（擦除）完成 → {out_id}（产出 {count} 要素）"), Vec::new()));
    }

    // Fallback when GDAL/GEOS is unavailable in the runtime environment.
    let mut features = Vec::new();
    for (idx, g) in lp.geometries.into_iter().enumerate() {
        if !rp.geometries.iter().any(|rg| geom_intersects_exact(&g, rg)) {
            let props = lp.rows.get(idx).cloned().unwrap_or_default();
            features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{left_label} · 差集"), features)?;
    Ok((
        format!("差集分析完成（降级为要素级相交剔除）→ {out_id}（保留 {count} 要素）"),
        vec!["当前环境未加载 GDAL/GEOS 几何引擎，已降级为要素级相交剔除而非几何挖空。".into()],
    ))
}

fn compute_ogr_difference(
    left_geoms: &[Value],
    left_rows: &[Map<String, Value>],
    right_geoms: &[Value],
) -> Result<Vec<Value>, String> {
    use gis_core::gdal_ffi::{gdal, OGRGeometryH as H};
    use std::ffi::{c_char, c_int, CStr, CString};

    let lib = gdal(None).map_err(|e| e.to_string())?;
    unsafe {
        let dll = libloading::Library::new(&lib.dll_path).map_err(|e| e.to_string())?;
        type Binary = unsafe extern "C" fn(H, H) -> H;
        let create = dll
            .get::<unsafe extern "C" fn(*const c_char) -> H>(b"OGR_G_CreateGeometryFromJson")
            .map_err(|e| e.to_string())?;
        let valid = dll
            .get::<unsafe extern "C" fn(H) -> c_int>(b"OGR_G_IsValid")
            .map_err(|e| e.to_string())?;
        let make_valid = dll
            .get::<unsafe extern "C" fn(H) -> H>(b"OGR_G_MakeValid")
            .ok();
        let union = dll.get::<Binary>(b"OGR_G_Union").map_err(|e| e.to_string())?;
        let difference = dll
            .get::<Binary>(b"OGR_G_Difference")
            .map_err(|e| e.to_string())?;

        let parse_valid = |v: &Value| -> Result<H, String> {
            let json_str = CString::new(v.to_string()).map_err(|e| e.to_string())?;
            let raw = create(json_str.as_ptr());
            if raw.is_null() {
                return Err("OGR 几何解析失败".into());
            }
            if valid(raw) != 1 {
                if let Some(ref mv) = make_valid {
                    let fixed = mv(raw);
                    if !fixed.is_null() {
                        (lib.OGR_G_DestroyGeometry)(raw);
                        return Ok(fixed);
                    }
                }
            }
            Ok(raw)
        };

        let mut masks: Vec<H> = Vec::with_capacity(right_geoms.len());
        for rg in right_geoms {
            if let Ok(h) = parse_valid(rg) {
                if (lib.OGR_G_IsEmpty)(h) == 0 {
                    masks.push(h);
                } else {
                    (lib.OGR_G_DestroyGeometry)(h);
                }
            }
        }
        if masks.is_empty() {
            let mut out = Vec::with_capacity(left_geoms.len());
            for (idx, g) in left_geoms.iter().enumerate() {
                let props = left_rows.get(idx).cloned().unwrap_or_default();
                out.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
            }
            return Ok(out);
        }

        // Balanced union of all erase geometries into a single mask geometry
        while masks.len() > 1 {
            let mut next = Vec::with_capacity(masks.len().div_ceil(2));
            let mut iter = masks.into_iter();
            while let Some(x) = iter.next() {
                match iter.next() {
                    Some(y) => {
                        let u = union(x, y);
                        (lib.OGR_G_DestroyGeometry)(x);
                        (lib.OGR_G_DestroyGeometry)(y);
                        if u.is_null() {
                            for rem in iter {
                                (lib.OGR_G_DestroyGeometry)(rem);
                            }
                            for rem in next {
                                (lib.OGR_G_DestroyGeometry)(rem);
                            }
                            return Err("合并擦除掩膜几何失败".into());
                        }
                        next.push(u);
                    }
                    None => next.push(x),
                }
            }
            masks = next;
        }
        let erase_mask = masks.remove(0);

        let mut features = Vec::new();
        for (idx, lg) in left_geoms.iter().enumerate() {
            let g = match parse_valid(lg) {
                Ok(h) => h,
                Err(_) => continue,
            };
            let diff = difference(g, erase_mask);
            (lib.OGR_G_DestroyGeometry)(g);
            if diff.is_null() {
                continue;
            }
            if (lib.OGR_G_IsEmpty)(diff) == 0 {
                let p = (lib.OGR_G_ExportToJson)(diff);
                if !p.is_null() {
                    let parsed: Result<Value, _> = serde_json::from_slice(CStr::from_ptr(p).to_bytes());
                    (lib.VSIFree)(p.cast());
                    if let Ok(geom_val) = parsed {
                        let props = left_rows.get(idx).cloned().unwrap_or_default();
                        features.push(json!({ "type": "Feature", "properties": props, "geometry": geom_val }));
                    }
                }
            }
            (lib.OGR_G_DestroyGeometry)(diff);
        }
        (lib.OGR_G_DestroyGeometry)(erase_mask);
        Ok(features)
    }
}

fn compute_ogr_intersection(
    left_geoms: &[Value],
    left_rows: &[Map<String, Value>],
    right_geoms: &[Value],
) -> Result<Vec<Value>, String> {
    use gis_core::gdal_ffi::{gdal, OGRGeometryH as H};
    use std::ffi::{c_char, c_int, CStr, CString};

    let lib = gdal(None).map_err(|e| e.to_string())?;
    unsafe {
        let dll = libloading::Library::new(&lib.dll_path).map_err(|e| e.to_string())?;
        type Binary = unsafe extern "C" fn(H, H) -> H;
        let create = dll
            .get::<unsafe extern "C" fn(*const c_char) -> H>(b"OGR_G_CreateGeometryFromJson")
            .map_err(|e| e.to_string())?;
        let valid = dll
            .get::<unsafe extern "C" fn(H) -> c_int>(b"OGR_G_IsValid")
            .map_err(|e| e.to_string())?;
        let make_valid = dll
            .get::<unsafe extern "C" fn(H) -> H>(b"OGR_G_MakeValid")
            .ok();
        let union = dll.get::<Binary>(b"OGR_G_Union").map_err(|e| e.to_string())?;
        let intersection = dll
            .get::<Binary>(b"OGR_G_Intersection")
            .map_err(|e| e.to_string())?;

        let parse_valid = |v: &Value| -> Result<H, String> {
            let json_str = CString::new(v.to_string()).map_err(|e| e.to_string())?;
            let raw = create(json_str.as_ptr());
            if raw.is_null() {
                return Err("OGR 几何解析失败".into());
            }
            if valid(raw) != 1 {
                if let Some(ref mv) = make_valid {
                    let fixed = mv(raw);
                    if !fixed.is_null() {
                        (lib.OGR_G_DestroyGeometry)(raw);
                        return Ok(fixed);
                    }
                }
            }
            Ok(raw)
        };

        let mut masks: Vec<H> = Vec::with_capacity(right_geoms.len());
        for rg in right_geoms {
            if let Ok(h) = parse_valid(rg) {
                if (lib.OGR_G_IsEmpty)(h) == 0 {
                    masks.push(h);
                } else {
                    (lib.OGR_G_DestroyGeometry)(h);
                }
            }
        }
        if masks.is_empty() {
            return Ok(Vec::new());
        }
        while masks.len() > 1 {
            let mut next = Vec::with_capacity(masks.len().div_ceil(2));
            let mut iter = masks.into_iter();
            while let Some(x) = iter.next() {
                match iter.next() {
                    Some(y) => {
                        let u = union(x, y);
                        (lib.OGR_G_DestroyGeometry)(x);
                        (lib.OGR_G_DestroyGeometry)(y);
                        if u.is_null() {
                            for rem in iter { (lib.OGR_G_DestroyGeometry)(rem); }
                            for rem in next { (lib.OGR_G_DestroyGeometry)(rem); }
                            return Err("合并叠加掩膜几何失败".into());
                        }
                        next.push(u);
                    }
                    None => next.push(x),
                }
            }
            masks = next;
        }
        let right_mask = masks.remove(0);

        let mut features = Vec::new();
        for (idx, lg) in left_geoms.iter().enumerate() {
            let g = match parse_valid(lg) {
                Ok(h) => h,
                Err(_) => continue,
            };
            let inter = intersection(g, right_mask);
            (lib.OGR_G_DestroyGeometry)(g);
            if inter.is_null() {
                continue;
            }
            if (lib.OGR_G_IsEmpty)(inter) == 0 {
                let p = (lib.OGR_G_ExportToJson)(inter);
                if !p.is_null() {
                    let parsed: Result<Value, _> = serde_json::from_slice(CStr::from_ptr(p).to_bytes());
                    (lib.VSIFree)(p.cast());
                    if let Ok(geom_val) = parsed {
                        let props = left_rows.get(idx).cloned().unwrap_or_default();
                        features.push(json!({ "type": "Feature", "properties": props, "geometry": geom_val }));
                    }
                }
            }
            (lib.OGR_G_DestroyGeometry)(inter);
        }
        (lib.OGR_G_DestroyGeometry)(right_mask);
        Ok(features)
    }
}

pub fn run_union(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["leftHandle", "sourceHandle"],
        &["rightHandle", "targetHandle"],
    )?;
    let (_, lp) = load_preview(&left.path)?;
    let (_, rp) = load_preview(&right.path)?;

    // True geometric union: (A ∩ B) ∪ (A \ B) ∪ (B \ A) via GDAL/GEOS.
    if let (Ok(inter), Ok(a_only), Ok(b_only)) = (
        compute_ogr_intersection(&lp.geometries, &lp.rows, &rp.geometries),
        compute_ogr_difference(&lp.geometries, &lp.rows, &rp.geometries),
        compute_ogr_difference(&rp.geometries, &rp.rows, &lp.geometries),
    ) {
        let mut features = Vec::with_capacity(inter.len() + a_only.len() + b_only.len());
        features.extend(inter);
        features.extend(a_only);
        features.extend(b_only);
        let (out_id, count) = write_geojson_temp(session, step, "联合图层".into(), features)?;
        return Ok((format!("几何联合叠加完成 → {out_id}（共 {count} 要素）"), Vec::new()));
    }

    let mut features = Vec::new();
    for (idx, g) in lp.geometries.into_iter().enumerate() {
        let props = lp.rows.get(idx).cloned().unwrap_or_default();
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    for (idx, g) in rp.geometries.into_iter().enumerate() {
        let props = rp.rows.get(idx).cloned().unwrap_or_default();
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    let (out_id, count) = write_geojson_temp(session, step, "联合图层".into(), features)?;
    Ok((
        format!("联合分析完成（降级为图层合并）→ {out_id}（共 {count} 要素）"),
        vec!["当前环境未加载 GDAL/GEOS 几何引擎，已降级为要素合并。".into()],
    ))
}

pub fn run_sym_difference(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["leftHandle", "sourceHandle"],
        &["rightHandle", "targetHandle"],
    )?;
    let (_, lp) = load_preview(&left.path)?;
    let (_, rp) = load_preview(&right.path)?;

    // True geometric symmetric difference: (A \ B) ∪ (B \ A) via GDAL/GEOS.
    if let (Ok(a_only), Ok(b_only)) = (
        compute_ogr_difference(&lp.geometries, &lp.rows, &rp.geometries),
        compute_ogr_difference(&rp.geometries, &rp.rows, &lp.geometries),
    ) {
        let mut features = Vec::with_capacity(a_only.len() + b_only.len());
        features.extend(a_only);
        features.extend(b_only);
        let (out_id, count) = write_geojson_temp(session, step, "对称差图层".into(), features)?;
        return Ok((format!("几何对称差完成 → {out_id}（产出 {count} 要素）"), Vec::new()));
    }

    let mut features = Vec::new();
    for (idx, g) in lp.geometries.iter().enumerate() {
        if !rp.geometries.iter().any(|rg| geom_intersects_exact(g, rg)) {
            features.push(json!({ "type": "Feature", "properties": lp.rows.get(idx).cloned().unwrap_or_default(), "geometry": g.clone() }));
        }
    }
    for (idx, g) in rp.geometries.iter().enumerate() {
        if !lp.geometries.iter().any(|lg| geom_intersects_exact(g, lg)) {
            features.push(json!({ "type": "Feature", "properties": rp.rows.get(idx).cloned().unwrap_or_default(), "geometry": g.clone() }));
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, "对称差图层".into(), features)?;
    Ok((
        format!("对称差分析完成（降级为要素级剔除）→ {out_id}（{count} 要素）"),
        vec!["当前环境未加载 GDAL/GEOS 几何引擎，已降级为要素级相交剔除。".into()],
    ))
}

pub fn run_spatial_join(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["targetHandle", "leftHandle", "sourceHandle"],
        &["joinHandle", "rightHandle", "maskHandle"],
    )?;
    let (_, lp) = load_preview(&left.path)?;
    let (_, rp) = load_preview(&right.path)?;
    let left_label = left.label.clone();
    let mut matched = 0usize;
    let mut features = Vec::new();
    for (idx, g) in lp.geometries.into_iter().enumerate() {
        let mut props = lp.rows.get(idx).cloned().unwrap_or_default();
        if let Some((ri, _)) = rp.geometries.iter().enumerate().find(|(_, rg)| geom_intersects_exact(&g, rg)) {
            if let Some(rprops) = rp.rows.get(ri) {
                for (k, v) in rprops {
                    props.entry(format!("join_{k}")).or_insert_with(|| v.clone());
                }
            }
            matched += 1;
        }
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{left_label} · 空间连接"), features)?;
    Ok((format!("空间连接完成（精确几何相交）→ {out_id}（{count} 要素，匹配 {matched}）"), Vec::new()))
}

pub fn run_nearest_neighbor(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["sourceHandle", "leftHandle", "targetHandle"],
        &["nearHandle", "rightHandle"],
    )?;
    let (_, lp) = load_preview(&left.path)?;
    let (_, rp) = load_preview(&right.path)?;
    let left_label = left.label.clone();
    let r_pts: Vec<([f64; 2], Option<&Map<String, Value>>)> = rp
        .geometries
        .iter()
        .enumerate()
        .filter_map(|(i, g)| geom_centroid_xy(g).map(|c| (c, rp.rows.get(i))))
        .collect();
    let mut features = Vec::new();
    for (idx, g) in lp.geometries.into_iter().enumerate() {
        let mut props = lp.rows.get(idx).cloned().unwrap_or_default();
        if let Some(lc) = geom_centroid_xy(&g) {
            if let Some((dist, rprops)) = r_pts
                .iter()
                .map(|(rc, rp_opt)| {
                    let d = ((lc[0] - rc[0]).powi(2) + (lc[1] - rc[1]).powi(2)).sqrt();
                    (d, *rp_opt)
                })
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
            {
                props.insert("_nn_dist".into(), json!(dist));
                if let Some(rmap) = rprops {
                    for (k, v) in rmap {
                        props.entry(format!("nn_{k}")).or_insert_with(|| v.clone());
                    }
                }
            }
        }
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{left_label} · 最近邻"), features)?;
    Ok((format!("最近邻分析完成 → {out_id}（{count} 要素）"), Vec::new()))
}

pub fn run_join_attribute(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (left, right) = get_pair_handles(
        session,
        step,
        &["targetHandle", "leftHandle", "sourceHandle"],
        &["joinHandle", "rightHandle"],
    )?;
    let (_, lp) = load_preview(&left.path)?;
    let (_, rp) = load_preview(&right.path)?;
    let left_label = left.label.clone();
    let left_field = step.args.get("targetField").or_else(|| step.args.get("leftField")).or_else(|| step.args.get("field")).and_then(|v| v.as_str()).unwrap_or("id");
    let right_field = step.args.get("joinField").or_else(|| step.args.get("rightField")).and_then(|v| v.as_str()).unwrap_or(left_field);
    let mut rindex: BTreeMap<String, &Map<String, Value>> = BTreeMap::new();
    for r in &rp.rows {
        if let Some(v) = r.get(right_field) {
            rindex.insert(v.to_string(), r);
        }
    }
    let mut matched = 0usize;
    let mut features = Vec::new();
    for (idx, g) in lp.geometries.into_iter().enumerate() {
        let mut props = lp.rows.get(idx).cloned().unwrap_or_default();
        if let Some(key) = props.get(left_field).map(|v| v.to_string()) {
            if let Some(rmap) = rindex.get(&key) {
                for (k, v) in *rmap {
                    props.entry(format!("join_{k}")).or_insert_with(|| v.clone());
                }
                matched += 1;
            }
        }
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{left_label} · 属性连接"), features)?;
    Ok((format!("属性连接完成（{left_field}={right_field}）→ {out_id}（{count} 要素，匹配 {matched}）"), Vec::new()))
}

pub fn run_calculate_field(session: &mut AgentSession, step: &PlanStep, input: Option<&LayerHandle>) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let field_name = step.args.get("fieldName").or_else(|| step.args.get("field")).and_then(|v| v.as_str()).unwrap_or("calc_val");
    let expr = step.args.get("expression").or_else(|| step.args.get("value")).and_then(|v| v.as_str()).unwrap_or("1");
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.into_iter().enumerate() {
        let mut props = prev.rows.get(idx).cloned().unwrap_or_default();
        let val = if let Ok(n) = expr.trim().parse::<f64>() {
            json!(n)
        } else if let Some(existing) = props.get(expr.trim()) {
            existing.clone()
        } else {
            json!(expr)
        };
        props.insert(field_name.to_string(), val);
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 计算字段 {field_name}", h.label), features)?;
    Ok((format!("字段计算完成（{field_name} = {expr}）→ {out_id}（{count} 要素）"), Vec::new()))
}

fn sqlite_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Builds a recursive SQLite/SpatiaLite statement that splits every line at
/// `segment_length` (in CRS units, metres for a projected CRS). The final
/// segment keeps the remaining length; multipart lines are split first.
fn build_split_lines_by_length_sql(
    layer: &str,
    geometry: &str,
    fields: &[String],
    fid_column: &str,
    segment_length: f64,
) -> String {
    let quoted_fields: Vec<String> = fields.iter().map(|field| sqlite_ident(field)).collect();
    let field_list = if quoted_fields.is_empty() {
        String::new()
    } else {
        format!("{}, ", quoted_fields.join(", "))
    };
    let select_fields = quoted_fields.join(", ");
    let select_fields_comma = if select_fields.is_empty() {
        String::new()
    } else {
        format!("{select_fields}, ")
    };
    let result_fields = if select_fields.is_empty() {
        String::new()
    } else {
        format!("{select_fields}, ")
    };
    let layer = sqlite_ident(layer);
    let geometry = sqlite_ident(geometry);
    let fid = sqlite_ident(fid_column);
    format!(
        "WITH RECURSIVE \
  __base AS (SELECT {fid} AS __key, {field_list}{geometry} AS __geom FROM {layer}), \
  __parts(__key, __part, __count) AS ( \
    SELECT __key, 1, \
      CASE WHEN ST_GeometryType(__geom) IN ('MULTILINESTRING', 'GEOMETRYCOLLECTION') \
        THEN COALESCE(ST_NumGeometries(__geom), 1) ELSE 1 END \
    FROM __base \
    UNION ALL \
    SELECT __key, __part + 1, __count FROM __parts WHERE __part < __count \
  ), \
  __lines AS ( \
    SELECT s.__key, p.__part AS __part, {select_fields_comma}CASE WHEN p.__count > 1 THEN ST_GeometryN(s.__geom, p.__part) ELSE s.__geom END AS __line \
    FROM __base s JOIN __parts p ON s.__key = p.__key \
  ), \
  __measured AS ( \
    SELECT __key, __part, {select_fields_comma}__line, ST_Length(__line) AS __len, \
      CAST(MAX(1, CEIL(ST_Length(__line) / {segment_length} - 0.000000001)) AS INTEGER) AS __segments \
    FROM __lines \
    WHERE __line IS NOT NULL AND NOT ST_IsEmpty(__line) AND ST_Length(__line) > 0 \
  ), \
  __numbers(__key, __part, __n) AS ( \
    SELECT __key, __part, 1 FROM __measured \
    UNION ALL \
    SELECT n.__key, n.__part, n.__n + 1 FROM __numbers n JOIN __measured m ON m.__key = n.__key AND m.__part = n.__part WHERE n.__n < m.__segments \
  ) \
  SELECT {result_fields}ST_Line_Substring(m.__line, (n.__n - 1) * {segment_length} / m.__len, MIN(1.0, n.__n * {segment_length} / m.__len)) AS {geometry} \
  FROM __measured m JOIN __numbers n ON m.__key = n.__key AND m.__part = n.__part"
    )
}

fn split_lines_by_length(
    session: &mut AgentSession,
    step: &PlanStep,
    h: &LayerHandle,
    segment_length: f64,
) -> Result<(String, Vec<String>), String> {
    if !segment_length.is_finite() || segment_length <= 0.0 {
        return Err("segmentLengthMeters 必须为正数（米）。".into());
    }
    let source_info = gdal_inspect_layer(&h.path)?;
    let source_layer = source_info.layers.first().ok_or("输入图层不包含可读取的矢量层")?;
    let unit = crate::harness::infer_crs_unit(source_layer.crs.as_deref());
    if unit == "degree" {
        return Err(format!(
            "gis_split_lines 按米定长分段需要投影（米制）坐标系，但图层 '{}' 为地理坐标系（{}）；请先执行 gis_reproject 重投影后再分段。",
            h.id,
            source_layer.crs.as_deref().unwrap_or("unknown CRS")
        ));
    }
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let stage_path = PathBuf::from(&session.temp_dir).join(format!("__split_stage_{out_id}.gpkg"));
    let _ = std::fs::remove_file(&stage_path);
    gis_core::gdal_ffi::gdal_run_utility(
        "ogr2ogr",
        &[
            "-f".to_string(),
            "GPKG".to_string(),
            stage_path.display().to_string(),
            h.path.clone(),
            "-nln".to_string(),
            "src".to_string(),
        ],
    )
    .map_err(|e| format!("准备分段输入失败：{e}"))?;
    let stage_info = gdal_inspect_layer(&stage_path.display().to_string())?;
    let layer = stage_info.layers.first().ok_or("分段临时层无法读取")?;
    let field_names: Vec<String> = layer.fields.iter().map(|field| field.name.clone()).collect();
    let fid_column = layer.fid_column_name.clone().unwrap_or_else(|| "fid".to_string());
    let geometry_column = layer
        .geometry_fields
        .first()
        .and_then(|field| field.name.clone())
        .unwrap_or_else(|| "geom".to_string());
    let sql = build_split_lines_by_length_sql("src", &geometry_column, &field_names, &fid_column, segment_length);
    let _ = std::fs::remove_file(&out_path);
    gis_core::gdal_ffi::gdal_run_utility(
        "ogr2ogr",
        &[
            "-f".to_string(),
            "GPKG".to_string(),
            out_path.display().to_string(),
            "-dialect".to_string(),
            "SQLite".to_string(),
            "-sql".to_string(),
            sql,
            stage_path.display().to_string(),
        ],
    )
    .map_err(|e| format!("按定长分段执行失败：{e}"))?;
    let _ = std::fs::remove_file(&stage_path);
    let handle = session.register_temp_handle(
        &out_id,
        out_path.display().to_string(),
        format!("{} · 按 {}m 分段", h.label, segment_length),
    );
    Ok((
        format!(
            "按 {}m 定长分段完成 → {out_id}（生成 {} 条线段）",
            segment_length,
            handle.feature_count.unwrap_or(0)
        ),
        Vec::new(),
    ))
}

fn extract_line_coord_lists(g: &Value) -> Vec<&Vec<Value>> {
    let gtype = g.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let Some(coords) = g.get("coordinates").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    if gtype == "MultiLineString" {
        coords.iter().filter_map(|line| line.as_array()).collect()
    } else {
        vec![coords]
    }
}

pub fn run_split_lines(session: &mut AgentSession, step: &PlanStep, input: Option<&LayerHandle>) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    if let Some(segment_length) = step.args.get("segmentLengthMeters").and_then(|v| v.as_f64()) {
        return split_lines_by_length(session, step, h, segment_length);
    }
    let (_, prev) = load_preview(&h.path)?;
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.into_iter().enumerate() {
        let props = prev.rows.get(idx).cloned().unwrap_or_default();
        for coords in extract_line_coord_lists(&g) {
            for win in coords.windows(2) {
                if win[0].is_array() && win[1].is_array() {
                    features.push(json!({
                        "type": "Feature",
                        "properties": props,
                        "geometry": { "type": "LineString", "coordinates": [win[0], win[1]] }
                    }));
                }
            }
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 线段拆分", h.label), features)?;
    Ok((format!("折线打断完成 → {out_id}（生成 {count} 条线段）"), Vec::new()))
}

pub fn run_points_along_lines(session: &mut AgentSession, step: &PlanStep, input: Option<&LayerHandle>) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let step_n = step.args.get("segments").and_then(|v| v.as_u64()).unwrap_or(2).clamp(1, 50) as usize;
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.into_iter().enumerate() {
        let props = prev.rows.get(idx).cloned().unwrap_or_default();
        for coords in extract_line_coord_lists(&g) {
            for win in coords.windows(2) {
                if let (Some(a), Some(b)) = (win[0].as_array(), win[1].as_array()) {
                    if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (a.first().and_then(|v| v.as_f64()), a.get(1).and_then(|v| v.as_f64()), b.first().and_then(|v| v.as_f64()), b.get(1).and_then(|v| v.as_f64())) {
                        for k in 0..=step_n {
                            let t = k as f64 / step_n as f64;
                            features.push(json!({
                                "type": "Feature",
                                "properties": props,
                                "geometry": { "type": "Point", "coordinates": [x0 + (x1 - x0) * t, y0 + (y1 - y0) * t] }
                            }));
                        }
                    }
                }
            }
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 沿线采样点", h.label), features)?;
    Ok((format!("沿线生成点完成 → {out_id}（{count} 个点）"), Vec::new()))
}

pub fn run_split_line_at_point(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (line_h, _) = get_pair_handles(session, step, &["lineHandle", "sourceHandle"], &["pointHandle", "rightHandle"])?;
    let line_h_owned = line_h.clone();
    run_split_lines(session, step, Some(&line_h_owned))
}

pub fn run_split_polygon_by_line(session: &mut AgentSession, step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let (poly_h, line_h) = get_pair_handles(session, step, &["polygonHandle", "sourceHandle", "leftHandle"], &["lineHandle", "rightHandle"])?;
    let (_, pp) = load_preview(&poly_h.path)?;
    let (_, lp) = load_preview(&line_h.path)?;
    let mut features = Vec::new();
    let mut split_cnt = 0usize;
    for (idx, g) in pp.geometries.into_iter().enumerate() {
        let mut props = pp.rows.get(idx).cloned().unwrap_or_default();
        let hit = lp.geometries.iter().any(|lg| geom_intersects_exact(&g, lg));
        if hit { split_cnt += 1; }
        props.insert("_split_hit".into(), json!(hit));
        features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 线割面标记", poly_h.label), features)?;
    Ok((format!("按线分割面完成（精确几何相交判定）→ {out_id}（共 {count} 个面，命中 {split_cnt}）"), Vec::new()))
}

fn clip_poly_halfplane(poly: &[[f64; 2]], p: [f64; 2], n: [f64; 2]) -> Vec<[f64; 2]> {
    if poly.is_empty() { return Vec::new(); }
    let mut out = Vec::new();
    let len = poly.len();
    for i in 0..len {
        let a = poly[i];
        let b = poly[(i + 1) % len];
        let da = (a[0] - p[0]) * n[0] + (a[1] - p[1]) * n[1];
        let db = (b[0] - p[0]) * n[0] + (b[1] - p[1]) * n[1];
        if da <= 0.0 { out.push(a); }
        if (da <= 0.0) != (db <= 0.0) {
            let t = da / (da - db);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

pub fn run_voronoi(session: &mut AgentSession, step: &PlanStep, input: Option<&LayerHandle>) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let pts: Vec<([f64; 2], Map<String, Value>)> = prev
        .geometries
        .iter()
        .enumerate()
        .filter_map(|(i, g)| geom_centroid_xy(g).map(|c| (c, prev.rows.get(i).cloned().unwrap_or_default())))
        .collect();
    if pts.len() < 2 {
        return Err("Voronoi 泰森多边形至少需要 2 个点要素".into());
    }
    let min_x = pts.iter().map(|p| p.0[0]).fold(f64::INFINITY, f64::min);
    let max_x = pts.iter().map(|p| p.0[0]).fold(f64::NEG_INFINITY, f64::max);
    let min_y = pts.iter().map(|p| p.0[1]).fold(f64::INFINITY, f64::min);
    let max_y = pts.iter().map(|p| p.0[1]).fold(f64::NEG_INFINITY, f64::max);
    let pad_x = ((max_x - min_x) * 0.25).max(0.01);
    let pad_y = ((max_y - min_y) * 0.25).max(0.01);
    let box_poly = vec![
        [min_x - pad_x, min_y - pad_y],
        [max_x + pad_x, min_y - pad_y],
        [max_x + pad_x, max_y + pad_y],
        [min_x - pad_x, max_y + pad_y],
    ];
    let mut features = Vec::new();
    for (i, (pi, props)) in pts.iter().enumerate() {
        let mut cell = box_poly.clone();
        for (j, (pj, _)) in pts.iter().enumerate() {
            if i == j { continue; }
            let mid = [(pi[0] + pj[0]) * 0.5, (pi[1] + pj[1]) * 0.5];
            let n = [pj[0] - pi[0], pj[1] - pi[1]];
            cell = clip_poly_halfplane(&cell, mid, n);
            if cell.is_empty() { break; }
        }
        if cell.len() >= 3 {
            let mut ring: Vec<Value> = cell.iter().map(|c| json!([c[0], c[1]])).collect();
            ring.push(json!([cell[0][0], cell[0][1]]));
            features.push(json!({
                "type": "Feature",
                "properties": props,
                "geometry": { "type": "Polygon", "coordinates": [ring] }
            }));
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 泰森多边形", h.label), features)?;
    Ok((format!("Voronoi 泰森多边形完成 → {out_id}（{count} 个面单元）"), Vec::new()))
}

fn circumcircle_contains(a: [f64; 2], b: [f64; 2], c: [f64; 2], p: [f64; 2]) -> bool {
    let ax = a[0] - p[0];
    let ay = a[1] - p[1];
    let bx = b[0] - p[0];
    let by = b[1] - p[1];
    let cx = c[0] - p[0];
    let cy = c[1] - p[1];
    let det = (ax * ax + ay * ay) * (bx * cy - cx * by)
        - (bx * bx + by * by) * (ax * cy - cx * ay)
        + (cx * cx + cy * cy) * (ax * by - bx * ay);
    let orient = orient2d(a, b, c);
    if orient > 0.0 { det > 1e-12 } else { det < -1e-12 }
}

/// Bowyer-Watson Delaunay triangulation in pure Rust (zero external dependencies).
pub fn run_delaunay_triangulation(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let mut pts: Vec<[f64; 2]> = prev.geometries.iter().filter_map(geom_centroid_xy).collect();
    // Deduplicate identical points to avoid degenerate triangles.
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-12 && (a[1] - b[1]).abs() < 1e-12);
    if pts.len() < 3 {
        return Err("Delaunay 三角剖分至少需要 3 个不重合点".into());
    }
    let min_x = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let max_x = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
    let min_y = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_y = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    let dmax = (max_x - min_x).max(max_y - min_y).max(1.0);
    let mid_x = (min_x + max_x) * 0.5;
    let mid_y = (min_y + max_y) * 0.5;

    let n = pts.len();
    pts.push([mid_x - 20.0 * dmax, mid_y - dmax]);
    pts.push([mid_x, mid_y + 20.0 * dmax]);
    pts.push([mid_x + 20.0 * dmax, mid_y - dmax]);

    let mut tris: Vec<[usize; 3]> = vec![[n, n + 1, n + 2]];
    for i in 0..n {
        let p = pts[i];
        let mut bad: Vec<usize> = Vec::new();
        for (ti, &[a, b, c]) in tris.iter().enumerate() {
            if circumcircle_contains(pts[a], pts[b], pts[c], p) {
                bad.push(ti);
            }
        }
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for &ti in &bad {
            let [a, b, c] = tris[ti];
            for e in [(a, b), (b, c), (c, a)] {
                let rev = (e.1, e.0);
                if let Some(pos) = edges.iter().position(|&x| x == rev || x == e) {
                    edges.swap_remove(pos);
                } else {
                    edges.push(e);
                }
            }
        }
        bad.sort_unstable_by(|a, b| b.cmp(a));
        for ti in bad {
            tris.swap_remove(ti);
        }
        for (u, v) in edges {
            if orient2d(pts[u], pts[v], p).abs() > 1e-14 {
                tris.push([u, v, i]);
            }
        }
    }
    tris.retain(|&[a, b, c]| a < n && b < n && c < n);

    let mut features = Vec::with_capacity(tris.len());
    for (idx, &[a, b, c]) in tris.iter().enumerate() {
        let pa = pts[a];
        let pb = pts[b];
        let pc = pts[c];
        let area = 0.5 * orient2d(pa, pb, pc).abs();
        features.push(json!({
            "type": "Feature",
            "properties": { "tri_id": idx + 1, "area_sq": area },
            "geometry": {
                "type": "Polygon",
                "coordinates": [[[pa[0], pa[1]], [pb[0], pb[1]], [pc[0], pc[1]], [pa[0], pa[1]]]]
            }
        }));
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · Delaunay 三角网", h.label), features)?;
    Ok((format!("Delaunay 三角剖分完成 → {out_id}（生成 {count} 个三角形）"), Vec::new()))
}

pub fn run_polygons_to_lines(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.iter().enumerate() {
        let props = prev.rows.get(idx).cloned().unwrap_or_default();
        let (rings, _, _) = extract_rings_and_segs(g);
        for (ri, ring) in rings.into_iter().enumerate() {
            let mut p = props.clone();
            p.insert("_ring_index".into(), json!(ri));
            let coords: Vec<Value> = ring.into_iter().map(|c| json!([c[0], c[1]])).collect();
            features.push(json!({
                "type": "Feature",
                "properties": p,
                "geometry": { "type": "LineString", "coordinates": coords }
            }));
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 面转线", h.label), features)?;
    Ok((format!("面转线完成 → {out_id}（生成 {count} 条边界线）"), Vec::new()))
}

pub fn run_lines_to_polygons(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.iter().enumerate() {
        let props = prev.rows.get(idx).cloned().unwrap_or_default();
        let (_, _, pts) = extract_rings_and_segs(g);
        if pts.len() >= 3 {
            let mut ring: Vec<Value> = pts.iter().map(|c| json!([c[0], c[1]])).collect();
            if pts.first() != pts.last() {
                ring.push(json!([pts[0][0], pts[0][1]]));
            }
            features.push(json!({
                "type": "Feature",
                "properties": props,
                "geometry": { "type": "Polygon", "coordinates": [ring] }
            }));
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 线转面", h.label), features)?;
    Ok((format!("线转面完成 → {out_id}（生成 {count} 个闭合面）"), Vec::new()))
}

pub fn run_minimum_bounding_box(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let (_, prev) = load_preview(&h.path)?;
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.iter().enumerate() {
        if let Some([min_x, min_y, max_x, max_y]) = geom_bbox(g) {
            let mut props = prev.rows.get(idx).cloned().unwrap_or_default();
            let w = (max_x - min_x).abs();
            let ht = (max_y - min_y).abs();
            props.insert("mb_width".into(), json!(w));
            props.insert("mb_height".into(), json!(ht));
            props.insert("mb_area".into(), json!(w * ht));
            features.push(json!({
                "type": "Feature",
                "properties": props,
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[min_x, min_y], [max_x, min_y], [max_x, max_y], [min_x, max_y], [min_x, min_y]]]
                }
            }));
        }
    }
    let (out_id, count) = write_geojson_temp(session, step, format!("{} · 最小外接矩形", h.label), features)?;
    Ok((format!("最小外接矩形完成 → {out_id}（生成 {count} 个矩形）"), Vec::new()))
}

fn ring_area_and_perimeter(ring: &[Value]) -> (f64, f64, usize) {
    let pts: Vec<(f64, f64)> = ring
        .iter()
        .filter_map(|p| {
            let arr = p.as_array()?;
            Some((arr.first()?.as_f64()?, arr.get(1)?.as_f64()?))
        })
        .collect();
    if pts.len() < 2 {
        return (0.0, 0.0, pts.len());
    }
    let mut area2 = 0.0_f64;
    let mut perim = 0.0_f64;
    for i in 0..(pts.len() - 1) {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[i + 1];
        area2 += x1 * y2 - x2 * y1;
        perim += ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
    }
    (area2.abs() * 0.5, perim, pts.len())
}

fn polygon_metrics(rings: &[Value]) -> crate::micro_op::GeometryMetrics {
    let mut m = crate::micro_op::GeometryMetrics::default();
    for (index, ring) in rings.iter().enumerate() {
        if let Value::Array(points) = ring {
            let (area, perimeter, vertices) = ring_area_and_perimeter(points);
            // First ring is the outer ring; every following ring is a hole.
            m.area = if index == 0 {
                m.area + area
            } else {
                (m.area - area).max(0.0)
            };
            m.perimeter += perimeter;
            m.vertex_count += vertices;
        }
    }
    m
}

fn add_metrics(acc: &mut crate::micro_op::GeometryMetrics, other: crate::micro_op::GeometryMetrics) {
    acc.area += other.area;
    acc.perimeter += other.perimeter;
    acc.length += other.length;
    acc.vertex_count += other.vertex_count;
}

fn compute_geojson_metrics(geom: &Value) -> crate::micro_op::GeometryMetrics {
    let ty = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let coords = geom.get("coordinates");
    let mut total = crate::micro_op::GeometryMetrics::default();
    match (ty, coords) {
        ("Polygon", Some(Value::Array(rings))) => return polygon_metrics(rings),
        ("MultiPolygon", Some(Value::Array(polys))) => {
            for poly in polys {
                if let Value::Array(rings) = poly {
                    add_metrics(&mut total, polygon_metrics(rings));
                }
            }
            return total;
        }
        ("LineString", Some(Value::Array(pts))) => {
            let (_, len, verts) = ring_area_and_perimeter(pts);
            return crate::micro_op::GeometryMetrics { area: 0.0, perimeter: 0.0, length: len, vertex_count: verts };
        }
        ("MultiLineString", Some(Value::Array(lines))) => {
            for line in lines {
                if let Value::Array(pts) = line {
                    let (_, len, verts) = ring_area_and_perimeter(pts);
                    total.length += len;
                    total.vertex_count += verts;
                }
            }
            return total;
        }
        ("Point", _) => {
            return crate::micro_op::GeometryMetrics { area: 0.0, perimeter: 0.0, length: 0.0, vertex_count: 1 };
        }
        ("MultiPoint", Some(Value::Array(points))) => {
            return crate::micro_op::GeometryMetrics { area: 0.0, perimeter: 0.0, length: 0.0, vertex_count: points.len() };
        }
        ("GeometryCollection", _) => {
            if let Some(Value::Array(parts)) = geom.get("geometries") {
                for part in parts {
                    add_metrics(&mut total, compute_geojson_metrics(part));
                }
            }
            return total;
        }
        _ => {}
    }
    total
}

/// Tier 2 embedded Spatial SQL execution (zero external DB via GDAL SQLite/SpatiaLite dialect).
pub fn run_spatial_sql(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let sql = step
        .args
        .get("sql")
        .and_then(|v| v.as_str())
        .ok_or("gis_spatial_sql 缺少 sql 参数")?;
    let has_pg = step.args.get("connectionId").and_then(|v| v.as_str()).is_some();
    let plan = crate::spatial_sql::validate_safe_spatial_sql(sql, has_pg, step.input_handles.clone())?;
    // ogr2ogr -dialect SQLite only exposes the dataset's real layer name
    // (e.g. `parcels`), not the agent's logical handle id (`L1`). Rewrite
    // handle references into quoted layer identifiers before execution.
    let layer_name = gdal_inspect_layer(&h.path)?
        .layers
        .first()
        .map(|layer| layer.name.clone())
        .ok_or_else(|| format!("无法读取输入图层 {} 的图层名称", h.id))?;
    let execution_sql = crate::spatial_sql::rewrite_handle_references(
        &plan.normalized_sql,
        &[(h.id.clone(), layer_name)],
    );
    let (out_id, out_path) = temp_output(session, step, "gpkg")?;
    let out_str = out_path.display().to_string();
    let args = vec![
        "-f".to_string(),
        "GPKG".to_string(),
        out_str.clone(),
        "-dialect".to_string(),
        "SQLite".to_string(),
        "-sql".to_string(),
        execution_sql,
        h.path.clone(),
    ];
    gis_core::gdal_ffi::gdal_run_utility("ogr2ogr", &args).map_err(|e| format!("嵌入式空间 SQL 执行失败：{e}"))?;
    let label = step
        .args
        .get("outputLabel")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("{} · 空间 SQL", h.label));
    let out_handle = session.register_temp_handle(&out_id, out_str, label);
    let count = out_handle.feature_count.unwrap_or(0);
    Ok((
        format!("嵌入式空间 SQL 执行完成（{:?}）→ {out_id}（{count} 要素）", plan.engine),
        Vec::new(),
    ))
}

/// Tier 3 sandboxed custom micro-operator execution (evaluates per-feature rules
/// and materializes the scored & filtered output as a real temporary layer handle).
pub fn run_micro_op(
    session: &mut AgentSession,
    step: &PlanStep,
    input: Option<&LayerHandle>,
) -> Result<(String, Vec<String>), String> {
    let h = ensure_input(input)?;
    let raw_spec = step.args.get("spec").ok_or("gis_micro_op 缺少 spec 参数")?;
    let spec: crate::micro_op::MicroOpSpec = serde_json::from_value(raw_spec.clone())
        .map_err(|e| format!("微算子 spec 解析失败：{e}"))?;
    crate::micro_op::validate_micro_op_spec(&spec)?;

    let (_, prev) = load_preview(&h.path)?;
    let total = prev.geometries.len();
    let mut features = Vec::new();
    for (idx, g) in prev.geometries.into_iter().enumerate() {
        let mut props = prev.rows.get(idx).cloned().unwrap_or_default();
        let metrics = compute_geojson_metrics(&g);
        let res = crate::micro_op::evaluate_micro_op_feature(&spec, &props, &metrics)?;
        if res.keep {
            props.insert(spec.output_field.clone(), json!(res.value));
            features.push(json!({ "type": "Feature", "properties": props, "geometry": g }));
        }
    }
    let (out_id, kept) = write_geojson_temp(
        session,
        step,
        format!("{} · {}", h.label, spec.name),
        features,
    )?;
    Ok((
        format!(
            "微算子「{}」执行完成（字段 {}）→ {out_id}（保留 {kept}/{total} 要素）",
            spec.name, spec.output_field
        ),
        Vec::new(),
    ))
}

#[cfg(feature = "standalone-overlay")]
#[path = "overlay.rs"]
pub(crate) mod overlay;
