//! Node-API v8 native addon for `@db-studio/gis`.

mod napi_ffi;

use std::path::Path;

use napi_ffi::{
    create_js_string, export_fn, get_single_string_arg, napi_callback_info, napi_env, napi_value,
    spawn_async_json, throw_js_error,
};
use serde::Deserialize;

use gis_core::china_crs::{transform_china_coordinate, transform_geojsonseq_file, ChinaCrsKind};
use gis_core::encoding::{find_invalid_dbf_utf8_field, scan_text_file_utf8};
use gis_core::export::{export_rows_to_file, ExportRowsRequest};
use gis_core::gdal_ffi::{
    gdal_china_crs_direct_shift, gdal_inspect, gdal_inspect_raster, gdal_preview_attributes,
    gdal_raster_extract_points, gdal_raster_reclassify, gdal_scan_dimensions,
    gdal_vector_translate, ChinaCrsDirectShiftRequest, GdalInspectRasterRequest,
    GdalInspectRequest, GdalPreviewRequest, GdalScanDimensionsRequest, GdalVectorTranslateRequest,
    RasterExtractPointsRequest, RasterReclassifyRequest,
};
use gis_core::georef::{apply_georef_point_json, solve_georef_json};
use gis_core::layer_edit::validate_edit_geometry_json;
use gis_core::snapping::snap_point_json;
use gis_core::spatial_ops::{
    geos_single_layer_op, geos_spatial_filter, GeosSingleLayerOpRequest, GeosSpatialFilterRequest,
};
use gis_core::wkb::{batch_wkb_hex_to_geojson, BatchWkbRequest};

unsafe extern "C" fn engine_info_sync(env: napi_env, _info: napi_callback_info) -> napi_value {
    let info = gis_core::engine_info();
    match serde_json::to_string(&info) {
        Ok(json) => create_js_string(env, &json),
        Err(err) => throw_js_error(env, &err.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoordReq {
    lng: f64,
    lat: f64,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
}

unsafe extern "C" fn transform_china_coord_sync(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    let req: CoordReq = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => return throw_js_error(env, &e.to_string()),
    };
    let (lng, lat) = transform_china_coordinate(req.lng, req.lat, req.from, req.to);
    match serde_json::to_string(&[lng, lat]) {
        Ok(json) => create_js_string(env, &json),
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeoJsonSeqReq {
    input_path: String,
    output_path: String,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
}

unsafe extern "C" fn transform_geojsonseq_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_transform_geojsonseq", move || {
        let req: GeoJsonSeqReq = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let count = transform_geojsonseq_file(
            Path::new(&req.input_path),
            Path::new(&req.output_path),
            req.from,
            req.to,
        )
        .map_err(|e| e.to_string())?;
        serde_json::to_string(&serde_json::json!({ "featureCount": count }))
            .map_err(|e| e.to_string())
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathReq {
    path: String,
}

unsafe extern "C" fn find_invalid_dbf_utf8_sync(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    let req: PathReq = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => return throw_js_error(env, &e.to_string()),
    };
    match find_invalid_dbf_utf8_field(Path::new(&req.path)) {
        Ok(found) => match serde_json::to_string(&found) {
            Ok(json) => create_js_string(env, &json),
            Err(e) => throw_js_error(env, &e.to_string()),
        },
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

unsafe extern "C" fn scan_text_utf8_sync(env: napi_env, info: napi_callback_info) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    let req: PathReq = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => return throw_js_error(env, &e.to_string()),
    };
    match scan_text_file_utf8(Path::new(&req.path)) {
        Ok(res) => match serde_json::to_string(&res) {
            Ok(json) => create_js_string(env, &json),
            Err(e) => throw_js_error(env, &e.to_string()),
        },
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

unsafe extern "C" fn gdal_inspect_async(env: napi_env, info: napi_callback_info) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_inspect", move || {
        let req: GdalInspectRequest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = gdal_inspect(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn gdal_scan_dimensions_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_scan_dimensions", move || {
        let req: GdalScanDimensionsRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = gdal_scan_dimensions(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn gdal_preview_async(env: napi_env, info: napi_callback_info) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_preview", move || {
        let req: GdalPreviewRequest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = gdal_preview_attributes(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn gdal_convert_vector_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_convert_vector", move || {
        let req: GdalVectorTranslateRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        gdal_vector_translate(&req).map_err(|e| e.to_string())?;
        Ok("{\"ok\":true}".to_string())
    })
}

unsafe extern "C" fn gdal_china_crs_direct_shift_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_china_crs_direct_shift", move || {
        let req: ChinaCrsDirectShiftRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let count = gdal_china_crs_direct_shift(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&serde_json::json!({ "featureCount": count }))
            .map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn gdal_raster_reclassify_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_raster_reclassify", move || {
        let req: RasterReclassifyRequest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = gdal_raster_reclassify(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn gdal_raster_extract_points_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_raster_extract_points", move || {
        let req: RasterExtractPointsRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = gdal_raster_extract_points(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn geos_single_layer_op_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_geos_single_layer_op", move || {
        let req: GeosSingleLayerOpRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = geos_single_layer_op(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn geos_spatial_filter_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_geos_spatial_filter", move || {
        let req: GeosSpatialFilterRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let written = geos_spatial_filter(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&serde_json::json!({ "featureCount": written }))
            .map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn gdal_inspect_raster_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_gdal_inspect_raster", move || {
        let req: GdalInspectRasterRequest =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = gdal_inspect_raster(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn batch_wkb_to_geojson_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_batch_wkb_to_geojson", move || {
        let req: BatchWkbRequest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = batch_wkb_hex_to_geojson(&req);
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn export_rows_to_file_async(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    spawn_async_json(env, "gis_export_rows_to_file", move || {
        let req: ExportRowsRequest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let res = export_rows_to_file(&req).map_err(|e| e.to_string())?;
        serde_json::to_string(&res).map_err(|e| e.to_string())
    })
}

unsafe extern "C" fn snap_point_sync(env: napi_env, info: napi_callback_info) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    match snap_point_json(&raw) {
        Ok(json) => create_js_string(env, &json),
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

unsafe extern "C" fn solve_georef_sync(env: napi_env, info: napi_callback_info) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    match solve_georef_json(&raw) {
        Ok(json) => create_js_string(env, &json),
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

unsafe extern "C" fn apply_georef_point_sync(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    match apply_georef_point_json(&raw) {
        Ok(json) => create_js_string(env, &json),
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

unsafe extern "C" fn validate_edit_geometry_sync(
    env: napi_env,
    info: napi_callback_info,
) -> napi_value {
    let raw = match get_single_string_arg(env, info) {
        Ok(s) => s,
        Err(e) => return throw_js_error(env, &e),
    };
    match validate_edit_geometry_json(&raw) {
        Ok(json) => create_js_string(env, &json),
        Err(e) => throw_js_error(env, &e.to_string()),
    }
}

#[no_mangle]
pub unsafe extern "C" fn napi_register_module_v1(
    env: napi_env,
    exports: napi_value,
) -> napi_value {
    export_fn(env, exports, "engineInfoJson", engine_info_sync);
    export_fn(
        env,
        exports,
        "transformChinaCoordinateJson",
        transform_china_coord_sync,
    );
    export_fn(
        env,
        exports,
        "transformGeoJsonSeqFileAsync",
        transform_geojsonseq_async,
    );
    export_fn(
        env,
        exports,
        "findInvalidDbfUtf8Json",
        find_invalid_dbf_utf8_sync,
    );
    export_fn(env, exports, "scanTextUtf8Json", scan_text_utf8_sync);
    export_fn(env, exports, "gdalInspectAsync", gdal_inspect_async);
    export_fn(
        env,
        exports,
        "gdalScanDimensionsAsync",
        gdal_scan_dimensions_async,
    );
    export_fn(env, exports, "gdalPreviewAttributesAsync", gdal_preview_async);
    export_fn(
        env,
        exports,
        "gdalConvertVectorAsync",
        gdal_convert_vector_async,
    );
    export_fn(
        env,
        exports,
        "gdalChinaCrsDirectShiftAsync",
        gdal_china_crs_direct_shift_async,
    );
    export_fn(
        env,
        exports,
        "gdalRasterReclassifyAsync",
        gdal_raster_reclassify_async,
    );
    export_fn(
        env,
        exports,
        "gdalRasterExtractPointsAsync",
        gdal_raster_extract_points_async,
    );
    export_fn(
        env,
        exports,
        "geosSingleLayerOpAsync",
        geos_single_layer_op_async,
    );
    export_fn(
        env,
        exports,
        "geosSpatialFilterAsync",
        geos_spatial_filter_async,
    );
    export_fn(
        env,
        exports,
        "gdalInspectRasterAsync",
        gdal_inspect_raster_async,
    );
    export_fn(
        env,
        exports,
        "batchWkbToGeoJsonAsync",
        batch_wkb_to_geojson_async,
    );
    export_fn(
        env,
        exports,
        "exportRowsToFileAsync",
        export_rows_to_file_async,
    );
    export_fn(env, exports, "snapPointJson", snap_point_sync);
    export_fn(env, exports, "solveGeorefJson", solve_georef_sync);
    export_fn(env, exports, "applyGeorefPointJson", apply_georef_point_sync);
    export_fn(
        env,
        exports,
        "validateEditGeometryJson",
        validate_edit_geometry_sync,
    );
    exports
}
