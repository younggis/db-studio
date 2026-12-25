//! Phase 3: In-memory multi-core spatial operations using GDAL WKB + GEOS `_r` + STR-tree.
//!
//! Eliminates `TempGpkgWorkspace` disk staging and single-threaded SpatiaLite SQL
//! overhead for high-frequency vector operations (`buffer`, `centroid`, `convex_hull`,
//! `simplify`, `fix_geometry`, `check_geometry`, `spatial_filter`).

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;

use serde::{Deserialize, Serialize};

use crate::gdal_ffi::{
    create_output_layer, gdal, GdalLibrary, OGREnvelope, OGRGeometryH, GDAL_OF_READONLY,
    GDAL_OF_VECTOR,
};
use crate::geos_ffi::{geos, GeosCtx};
use crate::parallel::par_try_map;
use crate::strtree::{BBox, StrTree};
use crate::{GisCoreError, Result};

const WKB_NDR: i32 = 1; // Little-endian WKB

unsafe fn ogr_geom_to_wkb(lib: &GdalLibrary, geom: OGRGeometryH) -> Option<Vec<u8>> {
    if geom.is_null() {
        return None;
    }
    let size = (lib.OGR_G_WkbSize)(geom);
    if size <= 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if (lib.OGR_G_ExportToWkb)(geom, WKB_NDR, buf.as_mut_ptr()) != 0 {
        return None;
    }
    Some(buf)
}

unsafe fn wkb_to_ogr_geom(lib: &GdalLibrary, wkb: &[u8]) -> Option<OGRGeometryH> {
    let mut geom: OGRGeometryH = ptr::null_mut();
    let err = (lib.OGR_G_CreateFromWkb)(
        wkb.as_ptr() as *const c_void,
        ptr::null_mut(),
        &mut geom,
        wkb.len() as i32,
    );
    if err != 0 || geom.is_null() {
        return None;
    }
    Some(geom)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeosSingleLayerOpRequest {
    pub operation: String, // "buffer" | "centroid" | "convex_hull" | "simplify" | "fix_geometry" | "check_geometry"
    pub input_path: String,
    pub output_path: Option<String>,
    pub driver_name: Option<String>,
    pub layer_name: Option<String>,
    pub output_layer_name: Option<String>,
    pub distance: Option<f64>,
    pub quad_segs: Option<i32>,
    pub tolerance: Option<f64>,
    #[serde(default)]
    pub preserve_topology: bool,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeosSingleLayerOpResult {
    pub feature_count: usize,
    pub invalid_count: usize,
    pub invalid_samples: Vec<String>,
}

/// Executes a single-layer geometry transformation or validity check in memory
/// across all CPU cores using reentrant GEOS `_r` contexts.
pub fn geos_single_layer_op(req: &GeosSingleLayerOpRequest) -> Result<GeosSingleLayerOpResult> {
    geos_single_layer_op_with_cap(req, None)
}

/// Same as [`geos_single_layer_op`], with an optional buffer cap style
/// (`round` default / `flat` / `square`). `flat` keeps line endpoints exactly
/// at the original start/end (no rounded cap extension).
pub fn geos_single_layer_op_with_cap(
    req: &GeosSingleLayerOpRequest,
    cap_style: Option<&str>,
) -> Result<GeosSingleLayerOpResult> {
    let gdal_lib = gdal(req.gdal_bin.as_deref())?;
    let geos_lib = geos(req.gdal_bin.as_deref())?;

    let c_in = CString::new(req.input_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Input path contains NUL".into()))?;

    // 1. Read all WKB geometries from GDAL in-process under GDAL_CONFIG_LOCK.
    let mut wkbs: Vec<Option<Vec<u8>>> = Vec::new();
    {
        let _gdal_guard = crate::gdal_ffi::GDAL_CONFIG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe {
            let src_ds = (gdal_lib.GDALOpenEx)(
                c_in.as_ptr(),
                GDAL_OF_VECTOR | GDAL_OF_READONLY,
                ptr::null(),
                ptr::null(),
                ptr::null(),
            );
            if src_ds.is_null() {
                return Err(GisCoreError::GdalError("Unable to open input dataset".into()));
            }
            let src_layer = if let Some(ref name) = req.layer_name {
                let cname = CString::new(name.as_str()).unwrap();
                (gdal_lib.GDALDatasetGetLayerByName)(src_ds, cname.as_ptr())
            } else {
                (gdal_lib.GDALDatasetGetLayer)(src_ds, 0)
            };
            if src_layer.is_null() {
                (gdal_lib.GDALClose)(src_ds);
                return Err(GisCoreError::GdalError("Source layer not found".into()));
            }
            (gdal_lib.OGR_L_ResetReading)(src_layer);
            loop {
                let feat = (gdal_lib.OGR_L_GetNextFeature)(src_layer);
                if feat.is_null() {
                    break;
                }
                let geom = (gdal_lib.OGR_F_GetGeometryRef)(feat);
                wkbs.push(ogr_geom_to_wkb(gdal_lib, geom));
                (gdal_lib.OGR_F_Destroy)(feat);
            }
            (gdal_lib.GDALClose)(src_ds);
        }
    }

    // 2. Check-only mode: multi-core parallel GEOSisValid_r.
    if req.operation == "check_geometry" {
        let reasons: Vec<Option<String>> = par_try_map(&wkbs, 64, |maybe_wkb| -> Result<Option<String>> {
            let Some(wkb) = maybe_wkb else {
                return Ok(None);
            };
            let ctx = GeosCtx::new(geos_lib)?;
            let g = ctx.from_wkb(wkb)?;
            let reason = ctx.is_valid_reason(g);
            ctx.destroy(g);
            Ok(reason)
        })?;
        let mut invalid_count = 0usize;
        let mut invalid_samples = Vec::new();
        for reason in reasons.into_iter().flatten() {
            invalid_count += 1;
            if invalid_samples.len() < 200 {
                invalid_samples.push(reason);
            }
        }
        return Ok(GeosSingleLayerOpResult {
            feature_count: wkbs.len(),
            invalid_count,
            invalid_samples,
        });
    }

    // 3. Transform geometries in parallel across CPU cores!
    let op = req.operation.as_str();
    let distance = req.distance.unwrap_or(0.0);
    let quad_segs = req.quad_segs.unwrap_or(8);
    let tolerance = req.tolerance.unwrap_or(0.0);
    let preserve_topology = req.preserve_topology;
    // GEOS C API constants: GEOSBUF_CAP_ROUND=1, FLAT=2, SQUARE=3; JOIN_ROUND=1.
    let cap_code: i32 = match cap_style.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("flat") => 2,
        Some("square") => 3,
        _ => 1,
    };

    let transformed_wkbs: Vec<Option<Vec<u8>>> =
        par_try_map(&wkbs, 64, |maybe_wkb| -> Result<Option<Vec<u8>>> {
            let Some(wkb) = maybe_wkb else {
                return Ok(None);
            };
            let ctx = GeosCtx::new(geos_lib)?;
            let g = ctx.from_wkb(wkb)?;
            let out_g = unsafe {
                match op {
                    "buffer" => {
                        if cap_style.is_some() {
                            (geos_lib.GEOSBufferWithStyle_r)(
                                ctx.handle, g, distance, quad_segs, cap_code, 1, 5.0,
                            )
                        } else {
                            (geos_lib.GEOSBuffer_r)(ctx.handle, g, distance, quad_segs)
                        }
                    }
                    "centroid" => (geos_lib.GEOSGetCentroid_r)(ctx.handle, g),
                    "convex_hull" => (geos_lib.GEOSConvexHull_r)(ctx.handle, g),
                    "simplify" => {
                        if preserve_topology {
                            (geos_lib.GEOSTopologyPreserveSimplify_r)(ctx.handle, g, tolerance)
                        } else {
                            (geos_lib.GEOSSimplify_r)(ctx.handle, g, tolerance)
                        }
                    }
                    "fix_geometry" => (geos_lib.GEOSMakeValid_r)(ctx.handle, g),
                    other => {
                        ctx.destroy(g);
                        return Err(GisCoreError::InvalidArgument(format!(
                            "Unsupported GEOS operation: {other}"
                        )));
                    }
                }
            };
            ctx.destroy(g);
            if out_g.is_null() {
                return Ok(None);
            }
            let out_wkb = ctx.to_wkb(out_g)?;
            ctx.destroy(out_g);
            Ok(Some(out_wkb))
        })?;

    // 4. Write output dataset preserving all attributes & CRS.
    let output_path = req
        .output_path
        .as_deref()
        .ok_or_else(|| GisCoreError::InvalidArgument("outputPath is required".into()))?;
    let driver_name = req.driver_name.as_deref().unwrap_or("GPKG");
    let c_out = CString::new(output_path)
        .map_err(|_| GisCoreError::InvalidArgument("Output path contains NUL".into()))?;
    let c_drv = CString::new(driver_name)
        .map_err(|_| GisCoreError::InvalidArgument("Driver name contains NUL".into()))?;

    let _gdal_guard = crate::gdal_ffi::GDAL_CONFIG_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(output_path);
    let _ = std::fs::remove_file(format!("{output_path}-wal"));
    let _ = std::fs::remove_file(format!("{output_path}-shm"));
    unsafe {
        let src_ds = (gdal_lib.GDALOpenEx)(
            c_in.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        if src_ds.is_null() {
            return Err(GisCoreError::GdalError("Unable to reopen input dataset".into()));
        }
        let src_layer = if let Some(ref name) = req.layer_name {
            let cname = CString::new(name.as_str()).unwrap();
            (gdal_lib.GDALDatasetGetLayerByName)(src_ds, cname.as_ptr())
        } else {
            (gdal_lib.GDALDatasetGetLayer)(src_ds, 0)
        };
        if src_layer.is_null() {
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Source layer not found".into()));
        }
        let drv = (gdal_lib.GDALGetDriverByName)(c_drv.as_ptr());
        if drv.is_null() {
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError(format!("GDAL driver not found: {driver_name}")));
        }
        let dst_ds = (gdal_lib.GDALCreate)(drv, c_out.as_ptr(), 0, 0, 0, 0, ptr::null());
        if dst_ds.is_null() {
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Unable to create output dataset".into()));
        }

        let out_layer_c = req
            .output_layer_name
            .as_deref()
            .and_then(|s| CString::new(s).ok());
        let layer_name_ptr: *const c_char = out_layer_c
            .as_ref()
            .map(|c| c.as_ptr())
            .unwrap_or_else(|| (gdal_lib.OGR_L_GetName)(src_layer));
        let src_srs = (gdal_lib.OGR_L_GetSpatialRef)(src_layer);
        let src_defn = (gdal_lib.OGR_L_GetLayerDefn)(src_layer);
        // Use wkbUnknown (0) when geometry type can change (e.g. buffer/centroid/convex_hull/make_valid).
        let out_gtype: u32 = match op {
            "centroid" => 1,      // wkbPoint
            "buffer" => 6,        // wkbMultiPolygon / Polygon compatible via 0
            _ => 0,               // wkbUnknown
        };
        let dst_layer = create_output_layer(
            gdal_lib,
            dst_ds,
            layer_name_ptr,
            src_srs,
            if out_gtype == 6 { 0 } else { out_gtype },
            req.driver_name.as_deref().unwrap_or("GPKG"),
            src_defn,
        );
        if dst_layer.is_null() {
            (gdal_lib.GDALClose)(dst_ds);
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Unable to create output layer".into()));
        }

        let field_count = (gdal_lib.OGR_FD_GetFieldCount)(src_defn);
        for fi in 0..field_count {
            let fd = (gdal_lib.OGR_FD_GetFieldDefn)(src_defn, fi);
            let _ = (gdal_lib.OGR_L_CreateField)(dst_layer, fd, 1);
        }

        let dst_defn = (gdal_lib.OGR_L_GetLayerDefn)(dst_layer);
        let _ = (gdal_lib.OGR_L_StartTransaction)(dst_layer);
        (gdal_lib.OGR_L_ResetReading)(src_layer);

        let mut written = 0usize;
        let mut write_error: Option<String> = None;
        for maybe_out_wkb in &transformed_wkbs {
            let src_feat = (gdal_lib.OGR_L_GetNextFeature)(src_layer);
            if src_feat.is_null() {
                break;
            }
            let dst_feat = (gdal_lib.OGR_F_Create)(dst_defn);
            let _ = (gdal_lib.OGR_F_SetFrom)(dst_feat, src_feat, 1);
            if let Some(wkb) = maybe_out_wkb {
                if let Some(ogr_g) = wkb_to_ogr_geom(gdal_lib, wkb) {
                    let _ = (gdal_lib.OGR_F_SetGeometry)(dst_feat, ogr_g);
                    (gdal_lib.OGR_G_DestroyGeometry)(ogr_g);
                }
            }
            let err = (gdal_lib.OGR_L_CreateFeature)(dst_layer, dst_feat);
            (gdal_lib.OGR_F_Destroy)(dst_feat);
            (gdal_lib.OGR_F_Destroy)(src_feat);
            if err == 0 {
                written += 1;
            } else {
                let message = CStr::from_ptr((gdal_lib.CPLGetLastErrorMsg)())
                    .to_string_lossy()
                    .into_owned();
                if write_error.is_none() {
                    write_error = Some(message);
                }
            }
        }
        let _ = (gdal_lib.OGR_L_CommitTransaction)(dst_layer);
        (gdal_lib.GDALClose)(dst_ds);
        (gdal_lib.GDALClose)(src_ds);
        if let Some(message) = write_error {
            return Err(GisCoreError::GdalError(format!(
                "Unable to write output feature: {message}"
            )));
        }

        Ok(GeosSingleLayerOpResult {
            feature_count: written,
            invalid_count: 0,
            invalid_samples: Vec::new(),
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeosSpatialFilterRequest {
    pub target_path: String,
    pub target_layer: Option<String>,
    pub predicate_path: String,
    pub predicate_layer: Option<String>,
    pub predicate: String, // "intersects" | "contains" | "within" | "touches" | "crosses" | "overlaps" | "dwithin"
    pub distance: Option<f64>,
    pub output_path: String,
    pub driver_name: Option<String>,
    pub output_layer_name: Option<String>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
}

/// STR-tree + multi-core GEOS `_r` spatial filter — avoids staging two layers
/// into a temporary GeoPackage!
pub fn geos_spatial_filter(req: &GeosSpatialFilterRequest) -> Result<usize> {
    let gdal_lib = gdal(req.gdal_bin.as_deref())?;
    let geos_lib = geos(req.gdal_bin.as_deref())?;

    let read_wkb_and_bboxes = |path: &str, layer_opt: Option<&str>| -> Result<Vec<(Option<Vec<u8>>, Option<BBox>)>> {
        let c_path = CString::new(path)
            .map_err(|_| GisCoreError::InvalidArgument("Path contains NUL".into()))?;
        let mut out = Vec::new();
        unsafe {
            let ds = (gdal_lib.GDALOpenEx)(
                c_path.as_ptr(),
                GDAL_OF_VECTOR | GDAL_OF_READONLY,
                ptr::null(),
                ptr::null(),
                ptr::null(),
            );
            if ds.is_null() {
                return Err(GisCoreError::GdalError(format!("Unable to open {path}")));
            }
            let layer = if let Some(name) = layer_opt {
                let cname = CString::new(name).unwrap();
                (gdal_lib.GDALDatasetGetLayerByName)(ds, cname.as_ptr())
            } else {
                (gdal_lib.GDALDatasetGetLayer)(ds, 0)
            };
            if layer.is_null() {
                (gdal_lib.GDALClose)(ds);
                return Err(GisCoreError::GdalError("Layer not found".into()));
            }
            (gdal_lib.OGR_L_ResetReading)(layer);
            loop {
                let feat = (gdal_lib.OGR_L_GetNextFeature)(layer);
                if feat.is_null() {
                    break;
                }
                let geom = (gdal_lib.OGR_F_GetGeometryRef)(feat);
                if geom.is_null() {
                    out.push((None, None));
                } else {
                    let mut env = OGREnvelope::default();
                    (gdal_lib.OGR_G_GetEnvelope)(geom, &mut env);
                    let bbox = BBox::new(env.min_x, env.min_y, env.max_x, env.max_y);
                    out.push((ogr_geom_to_wkb(gdal_lib, geom), Some(bbox)));
                }
                (gdal_lib.OGR_F_Destroy)(feat);
            }
            (gdal_lib.GDALClose)(ds);
        }
        Ok(out)
    };

    let targets = read_wkb_and_bboxes(&req.target_path, req.target_layer.as_deref())?;
    let preds = read_wkb_and_bboxes(&req.predicate_path, req.predicate_layer.as_deref())?;

    let mut tree_items = Vec::with_capacity(preds.len());
    for (idx, (_, maybe_bbox)) in preds.iter().enumerate() {
        if let Some(b) = maybe_bbox {
            tree_items.push((*b, idx));
        }
    }
    let tree = StrTree::build(tree_items);
    let pred_name = req.predicate.as_str();
    let dist = req.distance.unwrap_or(0.0);

    let matches: Vec<bool> = par_try_map(&targets, 64, |(maybe_wkb, maybe_bbox)| -> Result<bool> {
        let (Some(wkb), Some(bbox)) = (maybe_wkb, maybe_bbox) else {
            return Ok(false);
        };
        let query_box = if pred_name == "dwithin" {
            bbox.expanded_by(dist)
        } else {
            *bbox
        };
        let mut candidates = Vec::new();
        tree.query(&query_box, &mut candidates);
        if candidates.is_empty() {
            return Ok(false);
        }
        let ctx = GeosCtx::new(geos_lib)?;
        let g_target = ctx.from_wkb(wkb)?;
        let mut matched = false;
        for cand_idx in candidates {
            let Some(ref pred_wkb) = preds[cand_idx].0 else {
                continue;
            };
            let g_pred = ctx.from_wkb(pred_wkb)?;
            let ok = unsafe {
                match pred_name {
                    "intersects" => (geos_lib.GEOSIntersects_r)(ctx.handle, g_target, g_pred) == 1,
                    "contains" => (geos_lib.GEOSContains_r)(ctx.handle, g_target, g_pred) == 1,
                    "within" => (geos_lib.GEOSWithin_r)(ctx.handle, g_target, g_pred) == 1,
                    "touches" => (geos_lib.GEOSTouches_r)(ctx.handle, g_target, g_pred) == 1,
                    "crosses" => (geos_lib.GEOSCrosses_r)(ctx.handle, g_target, g_pred) == 1,
                    "overlaps" => (geos_lib.GEOSOverlaps_r)(ctx.handle, g_target, g_pred) == 1,
                    "dwithin" => {
                        let mut d = f64::INFINITY;
                        (geos_lib.GEOSDistance_r)(ctx.handle, g_target, g_pred, &mut d) == 1
                            && d <= dist
                    }
                    _ => false,
                }
            };
            ctx.destroy(g_pred);
            if ok {
                matched = true;
                break;
            }
        }
        ctx.destroy(g_target);
        Ok(matched)
    })?;

    // Write only matching features from target dataset.
    let c_in = CString::new(req.target_path.as_str()).unwrap();
    let c_out = CString::new(req.output_path.as_str()).unwrap();
    let c_drv = CString::new(req.driver_name.as_deref().unwrap_or("GPKG")).unwrap();

    let mut written = 0usize;
    unsafe {
        let src_ds = (gdal_lib.GDALOpenEx)(
            c_in.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        let src_layer = if let Some(ref name) = req.target_layer {
            let cname = CString::new(name.as_str()).unwrap();
            (gdal_lib.GDALDatasetGetLayerByName)(src_ds, cname.as_ptr())
        } else {
            (gdal_lib.GDALDatasetGetLayer)(src_ds, 0)
        };
        let drv = (gdal_lib.GDALGetDriverByName)(c_drv.as_ptr());
        let dst_ds = (gdal_lib.GDALCreate)(drv, c_out.as_ptr(), 0, 0, 0, 0, ptr::null());
        let out_layer_c = req
            .output_layer_name
            .as_deref()
            .and_then(|s| CString::new(s).ok());
        let layer_name_ptr: *const c_char = out_layer_c
            .as_ref()
            .map(|c| c.as_ptr())
            .unwrap_or_else(|| (gdal_lib.OGR_L_GetName)(src_layer));
        let src_defn = (gdal_lib.OGR_L_GetLayerDefn)(src_layer);
        let dst_layer = create_output_layer(
            gdal_lib,
            dst_ds,
            layer_name_ptr,
            (gdal_lib.OGR_L_GetSpatialRef)(src_layer),
            (gdal_lib.OGR_L_GetGeomType)(src_layer),
            req.driver_name.as_deref().unwrap_or("GPKG"),
            src_defn,
        );
        if dst_layer.is_null() {
            (gdal_lib.GDALClose)(dst_ds);
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Unable to create filter output layer".into()));
        }
        let fc = (gdal_lib.OGR_FD_GetFieldCount)(src_defn);
        for fi in 0..fc {
            let _ = (gdal_lib.OGR_L_CreateField)(
                dst_layer,
                (gdal_lib.OGR_FD_GetFieldDefn)(src_defn, fi),
                1,
            );
        }
        let dst_defn = (gdal_lib.OGR_L_GetLayerDefn)(dst_layer);
        let _ = (gdal_lib.OGR_L_StartTransaction)(dst_layer);
        (gdal_lib.OGR_L_ResetReading)(src_layer);

        let mut write_error: Option<String> = None;
        for &keep in &matches {
            let src_feat = (gdal_lib.OGR_L_GetNextFeature)(src_layer);
            if src_feat.is_null() {
                break;
            }
            if keep {
                let dst_feat = (gdal_lib.OGR_F_Create)(dst_defn);
                let _ = (gdal_lib.OGR_F_SetFrom)(dst_feat, src_feat, 1);
                let err = (gdal_lib.OGR_L_CreateFeature)(dst_layer, dst_feat);
                (gdal_lib.OGR_F_Destroy)(dst_feat);
                if err == 0 {
                    written += 1;
                } else if write_error.is_none() {
                    write_error = Some(
                        CStr::from_ptr((gdal_lib.CPLGetLastErrorMsg)())
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
            (gdal_lib.OGR_F_Destroy)(src_feat);
        }
        let _ = (gdal_lib.OGR_L_CommitTransaction)(dst_layer);
        (gdal_lib.GDALClose)(dst_ds);
        (gdal_lib.GDALClose)(src_ds);
        if let Some(message) = write_error {
            return Err(GisCoreError::GdalError(format!(
                "Unable to write filter feature: {message}"
            )));
        }
    }

    Ok(written)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeosClipRequest {
    pub target_path: String,
    #[serde(default)]
    pub target_layer: Option<String>,
    pub mask_path: String,
    #[serde(default)]
    pub mask_layer: Option<String>,
    pub output_path: String,
    #[serde(default)]
    pub driver_name: Option<String>,
    #[serde(default)]
    pub output_layer_name: Option<String>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
}

/// Clips every target feature against all mask geometries in memory via GEOS
/// `GEOSIntersection_r`, preserving the target schema and CRS in a GPKG output.
pub fn geos_clip_layers(req: &GeosClipRequest) -> Result<usize> {
    let gdal_lib = gdal(req.gdal_bin.as_deref())?;
    let geos_lib = geos(req.gdal_bin.as_deref())?;
    let c_mask = CString::new(req.mask_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Mask path contains NUL".into()))?;
    let c_mask_layer = req.mask_layer.as_ref().and_then(|s| CString::new(s.as_str()).ok());

    // 1. Read all mask geometries as WKB.
    let mut mask_wkbs: Vec<Vec<u8>> = Vec::new();
    unsafe {
        let mask_ds = (gdal_lib.GDALOpenEx)(
            c_mask.as_ptr(), GDAL_OF_VECTOR | GDAL_OF_READONLY, ptr::null(), ptr::null(), ptr::null(),
        );
        if mask_ds.is_null() {
            return Err(GisCoreError::GdalError("Unable to open mask dataset".into()));
        }
        let mask_layer = if let Some(ref c) = c_mask_layer {
            (gdal_lib.GDALDatasetGetLayerByName)(mask_ds, c.as_ptr())
        } else {
            (gdal_lib.GDALDatasetGetLayer)(mask_ds, 0)
        };
        if mask_layer.is_null() {
            (gdal_lib.GDALClose)(mask_ds);
            return Err(GisCoreError::GdalError("Mask layer not found".into()));
        }
        (gdal_lib.OGR_L_ResetReading)(mask_layer);
        loop {
            let feat = (gdal_lib.OGR_L_GetNextFeature)(mask_layer);
            if feat.is_null() { break; }
            let geom = (gdal_lib.OGR_F_GetGeometryRef)(feat);
            if let Some(wkb) = ogr_geom_to_wkb(gdal_lib, geom) {
                mask_wkbs.push(wkb);
            }
            (gdal_lib.OGR_F_Destroy)(feat);
        }
        (gdal_lib.GDALClose)(mask_ds);
    }
    if mask_wkbs.is_empty() {
        return Err(GisCoreError::InvalidArgument("Mask layer has no geometries".into()));
    }

    let c_in = CString::new(req.target_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Target path contains NUL".into()))?;
    let c_out = CString::new(req.output_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Output path contains NUL".into()))?;
    let c_drv = CString::new(req.driver_name.as_deref().unwrap_or("GPKG"))
        .map_err(|_| GisCoreError::InvalidArgument("Driver contains NUL".into()))?;
    let c_target_layer = req.target_layer.as_ref().and_then(|s| CString::new(s.as_str()).ok());

    let mut written = 0usize;
    unsafe {
        let src_ds = (gdal_lib.GDALOpenEx)(
            c_in.as_ptr(), GDAL_OF_VECTOR | GDAL_OF_READONLY, ptr::null(), ptr::null(), ptr::null(),
        );
        if src_ds.is_null() {
            return Err(GisCoreError::GdalError("Unable to open target dataset".into()));
        }
        let src_layer = if let Some(ref c) = c_target_layer {
            (gdal_lib.GDALDatasetGetLayerByName)(src_ds, c.as_ptr())
        } else {
            (gdal_lib.GDALDatasetGetLayer)(src_ds, 0)
        };
        if src_layer.is_null() {
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Target layer not found".into()));
        }
        let drv = (gdal_lib.GDALGetDriverByName)(c_drv.as_ptr());
        let dst_ds = (gdal_lib.GDALCreate)(drv, c_out.as_ptr(), 0, 0, 0, 0, ptr::null());
        if dst_ds.is_null() {
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Unable to create clip output dataset".into()));
        }
        let out_layer_c = req.output_layer_name.as_ref().and_then(|s| CString::new(s.as_str()).ok());
        let layer_name_ptr: *const c_char = out_layer_c.as_ref().map(|c| c.as_ptr())
            .unwrap_or_else(|| (gdal_lib.OGR_L_GetName)(src_layer));
        let src_srs = (gdal_lib.OGR_L_GetSpatialRef)(src_layer);
        let src_defn = (gdal_lib.OGR_L_GetLayerDefn)(src_layer);
        let dst_layer = create_output_layer(
            gdal_lib,
            dst_ds,
            layer_name_ptr,
            src_srs,
            0,
            req.driver_name.as_deref().unwrap_or("GPKG"),
            src_defn,
        );
        if dst_layer.is_null() {
            (gdal_lib.GDALClose)(dst_ds);
            (gdal_lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Unable to create clip output layer".into()));
        }
        let field_count = (gdal_lib.OGR_FD_GetFieldCount)(src_defn);
        for fi in 0..field_count {
            let fd = (gdal_lib.OGR_FD_GetFieldDefn)(src_defn, fi);
            let _ = (gdal_lib.OGR_L_CreateField)(dst_layer, fd, 1);
        }
        let dst_defn = (gdal_lib.OGR_L_GetLayerDefn)(dst_layer);
        let ctx = GeosCtx::new(geos_lib)?;
        let mask_geoms: Vec<_> = mask_wkbs.iter().filter_map(|wkb| ctx.from_wkb(wkb).ok()).collect();
        let _ = (gdal_lib.OGR_L_StartTransaction)(dst_layer);
        (gdal_lib.OGR_L_ResetReading)(src_layer);
        loop {
            let src_feat = (gdal_lib.OGR_L_GetNextFeature)(src_layer);
            if src_feat.is_null() { break; }
            let geom = (gdal_lib.OGR_F_GetGeometryRef)(src_feat);
            if let Some(t_wkb) = ogr_geom_to_wkb(gdal_lib, geom) {
                if let Ok(t_geom) = ctx.from_wkb(&t_wkb) {
                    for mg in &mask_geoms {
                        let inter = (geos_lib.GEOSIntersection_r)(ctx.handle, t_geom, *mg);
                        if inter.is_null() { continue; }
                        if let Ok(out_wkb) = ctx.to_wkb(inter) {
                            if out_wkb.len() > 16 {
                                if let Some(ogr_g) = wkb_to_ogr_geom(gdal_lib, &out_wkb) {
                                    let dst_feat = (gdal_lib.OGR_F_Create)(dst_defn);
                                    let _ = (gdal_lib.OGR_F_SetFrom)(dst_feat, src_feat, 1);
                                    let _ = (gdal_lib.OGR_F_SetGeometry)(dst_feat, ogr_g);
                                    (gdal_lib.OGR_G_DestroyGeometry)(ogr_g);
                                    let _ = (gdal_lib.OGR_L_CreateFeature)(dst_layer, dst_feat);
                                    (gdal_lib.OGR_F_Destroy)(dst_feat);
                                    written += 1;
                                }
                            }
                        }
                        ctx.destroy(inter);
                    }
                    ctx.destroy(t_geom);
                }
            }
            (gdal_lib.OGR_F_Destroy)(src_feat);
        }
        for g in mask_geoms { ctx.destroy(g); }
        let _ = (gdal_lib.OGR_L_CommitTransaction)(dst_layer);
        (gdal_lib.GDALClose)(dst_ds);
        (gdal_lib.GDALClose)(src_ds);
    }
    Ok(written)
}
