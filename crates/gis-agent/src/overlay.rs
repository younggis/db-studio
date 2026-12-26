//! Two-input WGS84 operations for the standalone template protocol.
use super::*;
use gis_core::gdal_ffi::{gdal, GdalLibrary, OGRGeometryH as H};
use std::ffi::{c_char, c_int, CStr, CString};

struct Geometry(H, &'static GdalLibrary);
impl Drop for Geometry {
    fn drop(&mut self) {
        // Every instance owns one non-null OGR result.
        unsafe { (self.1.OGR_G_DestroyGeometry)(self.0) }
    }
}
impl Geometry {
    fn new(raw: H, lib: &'static GdalLibrary) -> Result<Self, String> {
        if raw.is_null() {
            return Err("几何运算失败".into());
        }
        Ok(Self(raw, lib))
    }
    fn json(&self) -> Result<Value, String> {
        unsafe {
            let p = (self.1.OGR_G_ExportToJson)(self.0);
            if p.is_null() {
                return Err("无法导出几何".into());
            }
            let value =
                serde_json::from_slice(CStr::from_ptr(p).to_bytes()).map_err(|e| e.to_string());
            (self.1.VSIFree)(p.cast());
            value
        }
    }
}

pub(crate) fn run(
    session: &mut AgentSession,
    step: &PlanStep,
) -> Result<(String, Vec<String>), String> {
    let tool = step.tool_name.as_str();
    if !matches!(
        tool,
        "gis_clip" | "gis_intersect" | "gis_difference" | "gis_spatial_join"
    ) {
        return Err("不支持的叠加工具".into());
    }
    let (left, right) = get_pair_handles(session, step, &["sourceHandle"], &["maskHandle"])?;
    if left.id == right.id
        || [left, right]
            .iter()
            .any(|h| h.crs.as_deref() != Some("EPSG:4326"))
    {
        return Err("需要两个独立的 WGS84 图层".into());
    }
    let read_layer = |handle: &LayerHandle| -> Result<_, String> {
        let data =
            gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
                path: handle.path.clone(),
                layer_name: String::new(),
                limit: 100_001,
                max_bytes: Some(32 * 1024 * 1024),
                open_options: Vec::new(),
                gdal_bin: None,
                env: Default::default(),
            })
            .map_err(|e| e.to_string())?;
        if data.truncated_by_bytes
            || data.rows.len() > 100_000
            || data.rows.len() != data.geometries.len()
            || handle.feature_count.is_some_and(|n| n != data.rows.len())
        {
            return Err("输入不完整或超过图层处理预算".into());
        }
        Ok(data)
    };
    let a = read_layer(left)?;
    let b = read_layer(right)?;
    if b.rows.is_empty() || a.rows.len().saturating_mul(b.rows.len()) > 2_000_000 {
        return Err("辅助图层为空或超过双图层处理预算".into());
    }
    let lib = gdal(None).map_err(|e| e.to_string())?;
    let mut features = Vec::new();
    let mut budget = 64usize * 1024 * 1024;
    // Resolve optional OGR C functions only in the already loaded GDAL module.
    // Symbols and owned geometry handles remain scoped to this library.
    unsafe {
        let dll = libloading::Library::new(&lib.dll_path).map_err(|e| e.to_string())?;
        macro_rules! sym {
            ($name:literal,$ty:ty) => {
                dll.get::<$ty>($name).map_err(|e| e.to_string())?
            };
        }
        type Binary = unsafe extern "C" fn(H, H) -> H;
        let create = sym!(
            b"OGR_G_CreateGeometryFromJson",
            unsafe extern "C" fn(*const c_char) -> H
        );
        let valid = sym!(b"OGR_G_IsValid", unsafe extern "C" fn(H) -> c_int);
        let intersects = sym!(b"OGR_G_Intersects", unsafe extern "C" fn(H, H) -> c_int);
        let union = sym!(b"OGR_G_Union", Binary);
        let intersection = sym!(b"OGR_G_Intersection", Binary);
        let difference = sym!(b"OGR_G_Difference", Binary);
        let parse = |v: &Value| -> Result<Geometry, String> {
            let json = CString::new(v.to_string()).map_err(|e| e.to_string())?;
            let g = Geometry::new(create(json.as_ptr()), lib)?;
            if valid(g.0) != 1 || (lib.OGR_G_IsEmpty)(g.0) != 0 {
                return Err("请先修复无效几何".into());
            }
            Ok(g)
        };
        let mut masks = Vec::<Geometry>::new();
        for v in &b.geometries {
            let g = parse(v)?;
            if matches!(tool, "gis_clip" | "gis_difference") {
                if !matches!(v["type"].as_str(), Some("Polygon" | "MultiPolygon")) {
                    return Err("需要面掩膜".into());
                }
            }
            masks.push(g);
        }
        // A balanced reduction avoids repeatedly unioning an ever-growing mask.
        if matches!(tool, "gis_clip" | "gis_difference") {
            while masks.len() > 1 {
                let mut next = Vec::with_capacity(masks.len().div_ceil(2));
                let mut iter = masks.into_iter();
                while let Some(x) = iter.next() {
                    next.push(match iter.next() {
                        Some(y) => Geometry::new(union(x.0, y.0), lib)?,
                        None => x,
                    });
                }
                masks = next;
            }
        }
        let mut emit = |geometry: Value, properties: Map<String, Value>| -> Result<(), String> {
            let feature = json!({"type":"Feature","geometry":geometry,"properties":properties});
            budget = budget
                .checked_sub(feature.to_string().len())
                .ok_or("结果超过64 MiB")?;
            features.push(feature);
            Ok(())
        };
        for (v, row) in a.geometries.iter().zip(a.rows) {
            let g = parse(v)?;
            let mut props = row.clone();
            for (idx, m) in masks.iter().enumerate() {
                if tool != "gis_difference" && intersects(g.0, m.0) == 0 {
                    continue;
                }
                if matches!(tool, "gis_intersect" | "gis_spatial_join") {
                    for (key, value) in &b.rows[idx] {
                        if props.insert(format!("join_{key}"), value.clone()).is_some() {
                            return Err("连接字段重名".into());
                        }
                    }
                    if tool == "gis_spatial_join" {
                        break;
                    }
                }
                let out = Geometry::new(
                    if tool == "gis_difference" {
                        difference(g.0, m.0)
                    } else {
                        intersection(g.0, m.0)
                    },
                    lib,
                )?;
                if (lib.OGR_G_IsEmpty)(out.0) == 0 {
                    emit(out.json()?, props.clone())?
                }
                if tool == "gis_intersect" {
                    props = row.clone();
                }
            }
            if tool == "gis_spatial_join" {
                emit(v.clone(), props)?
            }
        }
    }
    let (id, count) = write_geojson_temp(session, step, step.title.clone(), features)?;
    Ok((format!("叠加完成 → {id}（{count} 要素）"), Vec::new()))
}
