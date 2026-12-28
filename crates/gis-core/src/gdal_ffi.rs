//! Dynamic in-process GDAL/OGR C API loader and vector/raster operations.
//!
//! Uses `libloading` to load the bundled `gdal312.dll` (or `gdal*.dll` / `libgdal.so`)
//! at runtime — zero compile-time GDAL SDK dependency, 100% compatible with both
//! Modern Windows and Windows Server 2012 R2, and eliminates CLI subprocess
//! cold-start + text serialization overhead.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::china_crs::{transform_china_coordinate, ChinaCrsKind};
use crate::parallel::par_map;
use crate::{GisCoreError, Result};

pub type GDALDatasetH = *mut c_void;
pub type GDALDriverH = *mut c_void;
pub type GDALRasterBandH = *mut c_void;
pub type OGRLayerH = *mut c_void;
pub type OGRFeatureDefnH = *mut c_void;
pub type OGRFieldDefnH = *mut c_void;
pub type OGRGeomFieldDefnH = *mut c_void;
pub type OGRFeatureH = *mut c_void;
pub type OGRGeometryH = *mut c_void;
pub type OGRSpatialReferenceH = *mut c_void;
pub type OGRCoordinateTransformationH = *mut c_void;

pub const GDAL_OF_READONLY: c_uint = 0x00;
pub const GDAL_OF_RASTER: c_uint = 0x02;
pub const GDAL_OF_VECTOR: c_uint = 0x04;

pub const GF_READ: c_int = 0;
pub const GF_WRITE: c_int = 1;
pub const GDT_BYTE: c_int = 1;
pub const GDT_FLOAT32: c_int = 6;
pub const GDT_FLOAT64: c_int = 7;
pub const OAMS_TRADITIONAL_GIS_ORDER: c_int = 0;

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct OGREnvelope {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
}

pub struct GdalLibrary {
    _lib: libloading::Library,
    pub dll_path: PathBuf,
    // Init & CPL
    pub GDALAllRegister: unsafe extern "C" fn(),
    pub CPLSetConfigOption: unsafe extern "C" fn(*const c_char, *const c_char),
    pub CPLSetThreadLocalConfigOption: unsafe extern "C" fn(*const c_char, *const c_char),
    pub CPLGetLastErrorMsg: unsafe extern "C" fn() -> *const c_char,
    pub VSIFree: unsafe extern "C" fn(*mut c_void),
    // Dataset & Driver
    pub GDALOpenEx: unsafe extern "C" fn(
        *const c_char,
        c_uint,
        *const *const c_char,
        *const *const c_char,
        *const *const c_char,
    ) -> GDALDatasetH,
    pub GDALClose: unsafe extern "C" fn(GDALDatasetH),
    pub GDALGetDatasetDriver: unsafe extern "C" fn(GDALDatasetH) -> GDALDriverH,
    pub GDALGetDriverByName: unsafe extern "C" fn(*const c_char) -> GDALDriverH,
    pub GDALGetDriverShortName: unsafe extern "C" fn(GDALDriverH) -> *const c_char,
    pub GDALGetDriverLongName: unsafe extern "C" fn(GDALDriverH) -> *const c_char,
    pub GDALDatasetGetLayerCount: unsafe extern "C" fn(GDALDatasetH) -> c_int,
    pub GDALDatasetGetLayer: unsafe extern "C" fn(GDALDatasetH, c_int) -> OGRLayerH,
    pub GDALDatasetGetLayerByName: unsafe extern "C" fn(GDALDatasetH, *const c_char) -> OGRLayerH,
    // Layer
    pub OGR_L_GetName: unsafe extern "C" fn(OGRLayerH) -> *const c_char,
    pub OGR_L_GetFIDColumn: unsafe extern "C" fn(OGRLayerH) -> *const c_char,
    pub OGR_L_GetGeometryColumn: unsafe extern "C" fn(OGRLayerH) -> *const c_char,
    pub OGR_L_GetGeomType: unsafe extern "C" fn(OGRLayerH) -> u32,
    pub OGR_L_GetSpatialRef: unsafe extern "C" fn(OGRLayerH) -> OGRSpatialReferenceH,
    pub OGR_L_GetFeatureCount: unsafe extern "C" fn(OGRLayerH, c_int) -> i64,
    pub OGR_L_GetExtent: unsafe extern "C" fn(OGRLayerH, *mut OGREnvelope, c_int) -> c_int,
    pub OGR_L_GetLayerDefn: unsafe extern "C" fn(OGRLayerH) -> OGRFeatureDefnH,
    pub OGR_L_ResetReading: unsafe extern "C" fn(OGRLayerH),
    pub OGR_L_SetSpatialFilterRect: unsafe extern "C" fn(OGRLayerH, f64, f64, f64, f64),
    pub OGR_L_GetNextFeature: unsafe extern "C" fn(OGRLayerH) -> OGRFeatureH,
    // FeatureDefn / FieldDefn
    pub OGR_FD_GetFieldCount: unsafe extern "C" fn(OGRFeatureDefnH) -> c_int,
    pub OGR_FD_GetFieldDefn: unsafe extern "C" fn(OGRFeatureDefnH, c_int) -> OGRFieldDefnH,
    pub OGR_FD_GetGeomFieldCount: unsafe extern "C" fn(OGRFeatureDefnH) -> c_int,
    pub OGR_FD_GetGeomFieldDefn: unsafe extern "C" fn(OGRFeatureDefnH, c_int) -> OGRGeomFieldDefnH,
    pub OGR_Fld_GetNameRef: unsafe extern "C" fn(OGRFieldDefnH) -> *const c_char,
    pub OGR_Fld_GetType: unsafe extern "C" fn(OGRFieldDefnH) -> c_int,
    pub OGR_Fld_GetSubType: unsafe extern "C" fn(OGRFieldDefnH) -> c_int,
    pub OGR_Fld_GetWidth: unsafe extern "C" fn(OGRFieldDefnH) -> c_int,
    pub OGR_Fld_GetPrecision: unsafe extern "C" fn(OGRFieldDefnH) -> c_int,
    pub OGR_Fld_IsNullable: unsafe extern "C" fn(OGRFieldDefnH) -> c_int,
    pub OGR_GFld_GetNameRef: unsafe extern "C" fn(OGRGeomFieldDefnH) -> *const c_char,
    pub OGR_GFld_GetType: unsafe extern "C" fn(OGRGeomFieldDefnH) -> u32,
    // Feature & Geometry
    pub OGR_F_Destroy: unsafe extern "C" fn(OGRFeatureH),
    pub OGR_F_GetFID: unsafe extern "C" fn(OGRFeatureH) -> i64,
    pub OGR_F_GetGeometryRef: unsafe extern "C" fn(OGRFeatureH) -> OGRGeometryH,
    pub OGR_F_IsFieldSetAndNotNull: unsafe extern "C" fn(OGRFeatureH, c_int) -> c_int,
    pub OGR_F_GetFieldAsInteger: unsafe extern "C" fn(OGRFeatureH, c_int) -> c_int,
    pub OGR_F_GetFieldAsInteger64: unsafe extern "C" fn(OGRFeatureH, c_int) -> i64,
    pub OGR_F_GetFieldAsDouble: unsafe extern "C" fn(OGRFeatureH, c_int) -> f64,
    pub OGR_F_GetFieldAsString: unsafe extern "C" fn(OGRFeatureH, c_int) -> *const c_char,
    pub OGR_G_Is3D: unsafe extern "C" fn(OGRGeometryH) -> c_int,
    pub OGR_G_IsMeasured: unsafe extern "C" fn(OGRGeometryH) -> c_int,
    pub OGR_G_IsEmpty: unsafe extern "C" fn(OGRGeometryH) -> c_int,
    pub OGR_G_ExportToJson: unsafe extern "C" fn(OGRGeometryH) -> *mut c_char,
    pub OGR_G_WkbSize: unsafe extern "C" fn(OGRGeometryH) -> c_int,
    pub OGR_G_ExportToWkb: unsafe extern "C" fn(OGRGeometryH, c_int, *mut u8) -> c_int,
    pub OGR_G_CreateFromWkb:
        unsafe extern "C" fn(*const c_void, OGRSpatialReferenceH, *mut OGRGeometryH, c_int) -> c_int,
    pub OGR_G_DestroyGeometry: unsafe extern "C" fn(OGRGeometryH),
    pub OGR_G_GetGeometryType: unsafe extern "C" fn(OGRGeometryH) -> u32,
    pub OGR_G_GetPointCount: unsafe extern "C" fn(OGRGeometryH) -> c_int,
    pub OGR_G_GetGeometryCount: unsafe extern "C" fn(OGRGeometryH) -> c_int,
    pub OGR_G_GetGeometryRef: unsafe extern "C" fn(OGRGeometryH, c_int) -> OGRGeometryH,
    pub OGR_G_GetPointZM:
        unsafe extern "C" fn(OGRGeometryH, c_int, *mut f64, *mut f64, *mut f64, *mut f64),
    pub OGR_G_SetPointZM: unsafe extern "C" fn(OGRGeometryH, c_int, f64, f64, f64, f64),
    pub OGR_G_SetPoint_2D: unsafe extern "C" fn(OGRGeometryH, c_int, f64, f64),
    pub OGR_G_SetPoint: unsafe extern "C" fn(OGRGeometryH, c_int, f64, f64, f64),
    pub OGR_G_GetEnvelope: unsafe extern "C" fn(OGRGeometryH, *mut OGREnvelope),
    // SRS & Coordinate Transformation
    pub OSRNewSpatialReference: unsafe extern "C" fn(*const c_char) -> OGRSpatialReferenceH,
    pub OSRDestroySpatialReference: unsafe extern "C" fn(OGRSpatialReferenceH),
    pub OSRImportFromEPSG: unsafe extern "C" fn(OGRSpatialReferenceH, c_int) -> c_int,
    pub OSRSetFromUserInput: unsafe extern "C" fn(OGRSpatialReferenceH, *const c_char) -> c_int,
    pub OSRSetAxisMappingStrategy: unsafe extern "C" fn(OGRSpatialReferenceH, c_int),
    pub OSRAutoIdentifyEPSG: unsafe extern "C" fn(OGRSpatialReferenceH) -> c_int,
    pub OSRGetAuthorityName:
        unsafe extern "C" fn(OGRSpatialReferenceH, *const c_char) -> *const c_char,
    pub OSRGetAuthorityCode:
        unsafe extern "C" fn(OGRSpatialReferenceH, *const c_char) -> *const c_char,
    pub OSRExportToWkt: unsafe extern "C" fn(OGRSpatialReferenceH, *mut *mut c_char) -> c_int,
    pub OCTNewCoordinateTransformation:
        unsafe extern "C" fn(OGRSpatialReferenceH, OGRSpatialReferenceH) -> OGRCoordinateTransformationH,
    pub OCTDestroyCoordinateTransformation: unsafe extern "C" fn(OGRCoordinateTransformationH),
    pub OCTTransform: unsafe extern "C" fn(
        OGRCoordinateTransformationH,
        c_int,
        *mut f64,
        *mut f64,
        *mut f64,
    ) -> c_int,
    // Vector Translate (in-process ogr2ogr)
    pub GDALVectorTranslateOptionsNew:
        unsafe extern "C" fn(*mut *mut c_char, *mut c_void) -> *mut c_void,
    pub GDALVectorTranslateOptionsFree: unsafe extern "C" fn(*mut c_void),
    pub GDALVectorTranslate: unsafe extern "C" fn(
        *const c_char,
        GDALDatasetH,
        c_int,
        *mut GDALDatasetH,
        *const c_void,
        *mut c_int,
    ) -> GDALDatasetH,
    // Raster
    pub GDALGetRasterXSize: unsafe extern "C" fn(GDALDatasetH) -> c_int,
    pub GDALGetRasterYSize: unsafe extern "C" fn(GDALDatasetH) -> c_int,
    pub GDALGetRasterCount: unsafe extern "C" fn(GDALDatasetH) -> c_int,
    pub GDALGetGeoTransform: unsafe extern "C" fn(GDALDatasetH, *mut f64) -> c_int,
    pub GDALGetProjectionRef: unsafe extern "C" fn(GDALDatasetH) -> *const c_char,
    pub GDALGetSpatialRef: unsafe extern "C" fn(GDALDatasetH) -> OGRSpatialReferenceH,
    pub GDALGetRasterBand: unsafe extern "C" fn(GDALDatasetH, c_int) -> GDALRasterBandH,
    pub GDALGetRasterDataType: unsafe extern "C" fn(GDALRasterBandH) -> c_int,
    pub GDALGetDataTypeName: unsafe extern "C" fn(c_int) -> *const c_char,
    pub GDALGetRasterColorInterpretation: unsafe extern "C" fn(GDALRasterBandH) -> c_int,
    pub GDALGetColorInterpretationName: unsafe extern "C" fn(c_int) -> *const c_char,
    pub GDALGetRasterNoDataValue: unsafe extern "C" fn(GDALRasterBandH, *mut c_int) -> f64,
    pub GDALSetRasterNoDataValue: unsafe extern "C" fn(GDALRasterBandH, f64) -> c_int,
    pub GDALRasterIO: unsafe extern "C" fn(
        GDALRasterBandH,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        *mut c_void,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
    ) -> c_int,
    pub GDALCreate: unsafe extern "C" fn(
        GDALDriverH,
        *const c_char,
        c_int,
        c_int,
        c_int,
        c_int,
        *const *const c_char,
    ) -> GDALDatasetH,
    pub GDALSetGeoTransform: unsafe extern "C" fn(GDALDatasetH, *mut f64) -> c_int,
    pub GDALSetProjection: unsafe extern "C" fn(GDALDatasetH, *const c_char) -> c_int,
    pub GDALFlushCache: unsafe extern "C" fn(GDALDatasetH) -> c_int,
    // Write support for direct OGR creation
    pub GDALDatasetCreateLayer: unsafe extern "C" fn(
        GDALDatasetH,
        *const c_char,
        OGRSpatialReferenceH,
        u32,
        *const *const c_char,
    ) -> OGRLayerH,
    pub OGR_L_CreateField: unsafe extern "C" fn(OGRLayerH, OGRFieldDefnH, c_int) -> c_int,
    pub OGR_L_CreateFeature: unsafe extern "C" fn(OGRLayerH, OGRFeatureH) -> c_int,
    pub OGR_F_Clone: unsafe extern "C" fn(OGRFeatureH) -> OGRFeatureH,
    pub OGR_F_Create: unsafe extern "C" fn(OGRFeatureDefnH) -> OGRFeatureH,
    pub OGR_F_SetFrom: unsafe extern "C" fn(OGRFeatureH, OGRFeatureH, c_int) -> c_int,
    pub OGR_F_SetGeometry: unsafe extern "C" fn(OGRFeatureH, OGRGeometryH) -> c_int,
    pub OGR_L_StartTransaction: unsafe extern "C" fn(OGRLayerH) -> c_int,
    pub OGR_L_CommitTransaction: unsafe extern "C" fn(OGRLayerH) -> c_int,
}

unsafe impl Send for GdalLibrary {}
unsafe impl Sync for GdalLibrary {}

static GDAL_INSTANCE: OnceLock<std::result::Result<GdalLibrary, String>> = OnceLock::new();
// Serialize GDAL dataset open/translate calls that touch non-thread-local driver state.
pub(crate) static GDAL_CONFIG_LOCK: Mutex<()> = Mutex::new(());

fn push_bundled_gdal_candidates(dirs: &mut Vec<PathBuf>, base: &Path) {
    dirs.push(base.to_path_buf());
    let mut cur = Some(base);
    for _ in 0..6 {
        let Some(anc) = cur else { break };
        dirs.push(anc.join("gdal").join("bin"));
        dirs.push(anc.join("resources").join("gdal").join("bin"));
        dirs.push(anc.join("apps").join("desktop").join("resources").join("gdal").join("bin"));
        dirs.push(anc.join("src-tauri").join("target").join("release").join("gdal").join("bin"));
        dirs.push(anc.join("src-tauri").join("target").join("debug").join("gdal").join("bin"));
        cur = anc.parent();
    }
}

fn find_gdal_dll(gdal_bin: Option<&str>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = gdal_bin {
        if !dir.trim().is_empty() {
            dirs.push(PathBuf::from(dir));
        }
    }
    if let Ok(env_bin) = std::env::var("DBSTUDIO_GDAL_BIN") {
        if !env_bin.trim().is_empty() {
            dirs.push(PathBuf::from(env_bin));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            push_bundled_gdal_candidates(&mut dirs, exe_dir);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_bundled_gdal_candidates(&mut dirs, &cwd);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for part in std::env::split_paths(&path_var) {
            dirs.push(part);
        }
    }

    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        #[cfg(windows)]
        {
            for exact in ["gdal312.dll", "gdal311.dll", "gdal310.dll", "gdal309.dll", "gdal.dll"] {
                let candidate = dir.join(exact);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if name.starts_with("gdal") && name.ends_with(".dll") && entry.path().is_file()
                    {
                        return Some(entry.path());
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            for exact in ["libgdal.so", "libgdal.so.36", "libgdal.so.35", "libgdal.so.34"] {
                let candidate = dir.join(exact);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let candidate = dir.join("libgdal.dylib");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        for sys in [
            "/usr/lib/x86_64-linux-gnu/libgdal.so",
            "/usr/lib/libgdal.so",
            "/usr/local/lib/libgdal.so",
        ] {
            let p = PathBuf::from(sys);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

unsafe fn load_library(path: &Path) -> std::result::Result<libloading::Library, String> {
    #[cfg(windows)]
    {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR (0x100) | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000)
        // Supported on Windows Vista / Server 2008 / Server 2012 R2 / Win10 / Win11.
        const FLAGS: u32 = 0x0000_0100 | 0x0000_1000;
        libloading::os::windows::Library::load_with_flags(path, FLAGS)
            .map(libloading::Library::from)
            .map_err(|e| format!("Failed to load {}: {e}", path.display()))
    }
    #[cfg(not(windows))]
    {
        libloading::Library::new(path)
            .map_err(|e| format!("Failed to load {}: {e}", path.display()))
    }
}

macro_rules! sym {
    ($lib:expr, $name:literal) => {{
        *$lib
            .get(concat!($name, "\0").as_bytes())
            .map_err(|e| format!("Missing GDAL symbol {}: {e}", $name))?
    }};
}

pub fn gdal(gdal_bin: Option<&str>) -> Result<&'static GdalLibrary> {
    let res = GDAL_INSTANCE.get_or_init(|| {
        let dll_path = find_gdal_dll(gdal_bin)
            .ok_or_else(|| "Could not locate gdal312.dll / libgdal.so in DBSTUDIO_GDAL_BIN or PATH".to_string())?;
        unsafe {
            let lib = load_library(&dll_path)?;
            let loaded = GdalLibrary {
                GDALAllRegister: sym!(lib, "GDALAllRegister"),
                CPLSetConfigOption: sym!(lib, "CPLSetConfigOption"),
                CPLSetThreadLocalConfigOption: sym!(lib, "CPLSetThreadLocalConfigOption"),
                CPLGetLastErrorMsg: sym!(lib, "CPLGetLastErrorMsg"),
                VSIFree: sym!(lib, "VSIFree"),
                GDALOpenEx: sym!(lib, "GDALOpenEx"),
                GDALClose: sym!(lib, "GDALClose"),
                GDALGetDatasetDriver: sym!(lib, "GDALGetDatasetDriver"),
                GDALGetDriverByName: sym!(lib, "GDALGetDriverByName"),
                GDALGetDriverShortName: sym!(lib, "GDALGetDriverShortName"),
                GDALGetDriverLongName: sym!(lib, "GDALGetDriverLongName"),
                GDALDatasetGetLayerCount: sym!(lib, "GDALDatasetGetLayerCount"),
                GDALDatasetGetLayer: sym!(lib, "GDALDatasetGetLayer"),
                GDALDatasetGetLayerByName: sym!(lib, "GDALDatasetGetLayerByName"),
                OGR_L_GetName: sym!(lib, "OGR_L_GetName"),
                OGR_L_GetFIDColumn: sym!(lib, "OGR_L_GetFIDColumn"),
                OGR_L_GetGeometryColumn: sym!(lib, "OGR_L_GetGeometryColumn"),
                OGR_L_GetGeomType: sym!(lib, "OGR_L_GetGeomType"),
                OGR_L_GetSpatialRef: sym!(lib, "OGR_L_GetSpatialRef"),
                OGR_L_GetFeatureCount: sym!(lib, "OGR_L_GetFeatureCount"),
                OGR_L_GetExtent: sym!(lib, "OGR_L_GetExtent"),
                OGR_L_GetLayerDefn: sym!(lib, "OGR_L_GetLayerDefn"),
                OGR_L_ResetReading: sym!(lib, "OGR_L_ResetReading"),
                OGR_L_SetSpatialFilterRect: sym!(lib, "OGR_L_SetSpatialFilterRect"),
                OGR_L_GetNextFeature: sym!(lib, "OGR_L_GetNextFeature"),
                OGR_FD_GetFieldCount: sym!(lib, "OGR_FD_GetFieldCount"),
                OGR_FD_GetFieldDefn: sym!(lib, "OGR_FD_GetFieldDefn"),
                OGR_FD_GetGeomFieldCount: sym!(lib, "OGR_FD_GetGeomFieldCount"),
                OGR_FD_GetGeomFieldDefn: sym!(lib, "OGR_FD_GetGeomFieldDefn"),
                OGR_Fld_GetNameRef: sym!(lib, "OGR_Fld_GetNameRef"),
                OGR_Fld_GetType: sym!(lib, "OGR_Fld_GetType"),
                OGR_Fld_GetSubType: sym!(lib, "OGR_Fld_GetSubType"),
                OGR_Fld_GetWidth: sym!(lib, "OGR_Fld_GetWidth"),
                OGR_Fld_GetPrecision: sym!(lib, "OGR_Fld_GetPrecision"),
                OGR_Fld_IsNullable: sym!(lib, "OGR_Fld_IsNullable"),
                OGR_GFld_GetNameRef: sym!(lib, "OGR_GFld_GetNameRef"),
                OGR_GFld_GetType: sym!(lib, "OGR_GFld_GetType"),
                OGR_F_Destroy: sym!(lib, "OGR_F_Destroy"),
                OGR_F_GetFID: sym!(lib, "OGR_F_GetFID"),
                OGR_F_GetGeometryRef: sym!(lib, "OGR_F_GetGeometryRef"),
                OGR_F_IsFieldSetAndNotNull: sym!(lib, "OGR_F_IsFieldSetAndNotNull"),
                OGR_F_GetFieldAsInteger: sym!(lib, "OGR_F_GetFieldAsInteger"),
                OGR_F_GetFieldAsInteger64: sym!(lib, "OGR_F_GetFieldAsInteger64"),
                OGR_F_GetFieldAsDouble: sym!(lib, "OGR_F_GetFieldAsDouble"),
                OGR_F_GetFieldAsString: sym!(lib, "OGR_F_GetFieldAsString"),
                OGR_G_Is3D: sym!(lib, "OGR_G_Is3D"),
                OGR_G_IsMeasured: sym!(lib, "OGR_G_IsMeasured"),
                OGR_G_IsEmpty: sym!(lib, "OGR_G_IsEmpty"),
                OGR_G_ExportToJson: sym!(lib, "OGR_G_ExportToJson"),
                OGR_G_WkbSize: sym!(lib, "OGR_G_WkbSize"),
                OGR_G_ExportToWkb: sym!(lib, "OGR_G_ExportToWkb"),
                OGR_G_CreateFromWkb: sym!(lib, "OGR_G_CreateFromWkb"),
                OGR_G_DestroyGeometry: sym!(lib, "OGR_G_DestroyGeometry"),
                OGR_G_GetGeometryType: sym!(lib, "OGR_G_GetGeometryType"),
                OGR_G_GetPointCount: sym!(lib, "OGR_G_GetPointCount"),
                OGR_G_GetGeometryCount: sym!(lib, "OGR_G_GetGeometryCount"),
                OGR_G_GetGeometryRef: sym!(lib, "OGR_G_GetGeometryRef"),
                OGR_G_GetPointZM: sym!(lib, "OGR_G_GetPointZM"),
                OGR_G_SetPointZM: sym!(lib, "OGR_G_SetPointZM"),
                OGR_G_SetPoint_2D: sym!(lib, "OGR_G_SetPoint_2D"),
                OGR_G_SetPoint: sym!(lib, "OGR_G_SetPoint"),
                OGR_G_GetEnvelope: sym!(lib, "OGR_G_GetEnvelope"),
                OSRNewSpatialReference: sym!(lib, "OSRNewSpatialReference"),
                OSRDestroySpatialReference: sym!(lib, "OSRDestroySpatialReference"),
                OSRImportFromEPSG: sym!(lib, "OSRImportFromEPSG"),
                OSRSetFromUserInput: sym!(lib, "OSRSetFromUserInput"),
                OSRSetAxisMappingStrategy: sym!(lib, "OSRSetAxisMappingStrategy"),
                OSRAutoIdentifyEPSG: sym!(lib, "OSRAutoIdentifyEPSG"),
                OSRGetAuthorityName: sym!(lib, "OSRGetAuthorityName"),
                OSRGetAuthorityCode: sym!(lib, "OSRGetAuthorityCode"),
                OSRExportToWkt: sym!(lib, "OSRExportToWkt"),
                OCTNewCoordinateTransformation: sym!(lib, "OCTNewCoordinateTransformation"),
                OCTDestroyCoordinateTransformation: sym!(lib, "OCTDestroyCoordinateTransformation"),
                OCTTransform: sym!(lib, "OCTTransform"),
                GDALVectorTranslateOptionsNew: sym!(lib, "GDALVectorTranslateOptionsNew"),
                GDALVectorTranslateOptionsFree: sym!(lib, "GDALVectorTranslateOptionsFree"),
                GDALVectorTranslate: sym!(lib, "GDALVectorTranslate"),
                GDALGetRasterXSize: sym!(lib, "GDALGetRasterXSize"),
                GDALGetRasterYSize: sym!(lib, "GDALGetRasterYSize"),
                GDALGetRasterCount: sym!(lib, "GDALGetRasterCount"),
                GDALGetGeoTransform: sym!(lib, "GDALGetGeoTransform"),
                GDALGetProjectionRef: sym!(lib, "GDALGetProjectionRef"),
                GDALGetSpatialRef: sym!(lib, "GDALGetSpatialRef"),
                GDALGetRasterBand: sym!(lib, "GDALGetRasterBand"),
                GDALGetRasterDataType: sym!(lib, "GDALGetRasterDataType"),
                GDALGetDataTypeName: sym!(lib, "GDALGetDataTypeName"),
                GDALGetRasterColorInterpretation: sym!(lib, "GDALGetRasterColorInterpretation"),
                GDALGetColorInterpretationName: sym!(lib, "GDALGetColorInterpretationName"),
                GDALGetRasterNoDataValue: sym!(lib, "GDALGetRasterNoDataValue"),
                GDALSetRasterNoDataValue: sym!(lib, "GDALSetRasterNoDataValue"),
                GDALRasterIO: sym!(lib, "GDALRasterIO"),
                GDALCreate: sym!(lib, "GDALCreate"),
                GDALSetGeoTransform: sym!(lib, "GDALSetGeoTransform"),
                GDALSetProjection: sym!(lib, "GDALSetProjection"),
                GDALFlushCache: sym!(lib, "GDALFlushCache"),
                GDALDatasetCreateLayer: sym!(lib, "GDALDatasetCreateLayer"),
                OGR_L_CreateField: sym!(lib, "OGR_L_CreateField"),
                OGR_L_CreateFeature: sym!(lib, "OGR_L_CreateFeature"),
                OGR_F_Clone: sym!(lib, "OGR_F_Clone"),
                OGR_F_Create: sym!(lib, "OGR_F_Create"),
                OGR_F_SetFrom: sym!(lib, "OGR_F_SetFrom"),
                OGR_F_SetGeometry: sym!(lib, "OGR_F_SetGeometry"),
                OGR_L_StartTransaction: sym!(lib, "OGR_L_StartTransaction"),
                OGR_L_CommitTransaction: sym!(lib, "OGR_L_CommitTransaction"),
                _lib: lib,
                dll_path: dll_path.clone(),
            };
            // Auto-configure bundled GDAL_DATA and PROJ_DATA relative to `.../gdal/bin/gdal*.dll`.
            // Support both upstream layouts: `<root>/share/{gdal,proj}` and the desktop
            // resource bundle layout `<root>/{data,proj}`.
            if let Some(gdal_root) = dll_path.parent().and_then(|p| p.parent()) {
                let gdal_data = [
                    gdal_root.join("share").join("gdal"),
                    gdal_root.join("data"),
                ]
                .into_iter()
                .find(|p| p.is_dir());
                if let Some(gdal_data) = gdal_data {
                    if let Ok(c_val) = CString::new(gdal_data.to_string_lossy().as_bytes()) {
                        if let Ok(c_key) = CString::new("GDAL_DATA") {
                            (loaded.CPLSetConfigOption)(c_key.as_ptr(), c_val.as_ptr());
                        }
                    }
                    std::env::set_var("GDAL_DATA", &gdal_data);
                }
                let proj_data = [
                    gdal_root.join("share").join("proj"),
                    gdal_root.join("proj"),
                ]
                .into_iter()
                .find(|p| p.is_dir());
                if let Some(proj_data) = proj_data {
                    if let Ok(c_val) = CString::new(proj_data.to_string_lossy().as_bytes()) {
                        if let Ok(c_key) = CString::new("PROJ_DATA") {
                            (loaded.CPLSetConfigOption)(c_key.as_ptr(), c_val.as_ptr());
                        }
                        if let Ok(c_key) = CString::new("PROJ_LIB") {
                            (loaded.CPLSetConfigOption)(c_key.as_ptr(), c_val.as_ptr());
                        }
                    }
                    std::env::set_var("PROJ_DATA", &proj_data);
                    std::env::set_var("PROJ_LIB", &proj_data);
                }
            }
            (loaded.GDALAllRegister)();
            Ok(loaded)
        }
    });
    res.as_ref()
        .map_err(|msg| GisCoreError::GdalUnavailable(msg.clone()))
}

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

fn apply_runtime_env(lib: &GdalLibrary, env_overrides: &BTreeMap<String, String>) {
    for key in [
        "GDAL_DATA",
        "PROJ_DATA",
        "PROJ_LIB",
        "SHAPE_ENCODING",
        "OGR_ZIP_ENCODING",
        "CPL_ZIP_ENCODING",
    ] {
        if let Some(val) = env_overrides.get(key) {
            if let (Ok(ck), Ok(cv)) = (CString::new(key), CString::new(val.as_str())) {
                unsafe { (lib.CPLSetThreadLocalConfigOption)(ck.as_ptr(), cv.as_ptr()) };
            }
        }
    }
}

fn clear_thread_local_env(lib: &GdalLibrary, env_overrides: &BTreeMap<String, String>) {
    for key in [
        "SHAPE_ENCODING",
        "OGR_ZIP_ENCODING",
        "CPL_ZIP_ENCODING",
    ] {
        if env_overrides.contains_key(key) {
            if let Ok(ck) = CString::new(key) {
                unsafe { (lib.CPLSetThreadLocalConfigOption)(ck.as_ptr(), ptr::null()) };
            }
        }
    }
}

fn ogr_geom_type_name(wkb_type: u32) -> Option<(String, bool, bool, u8, String)> {
    // Strip OGR 2.5D (0x80000000), Measured (0x40000000), ISO Z (+1000), ISO M (+2000), ISO ZM (+3000).
    let has_25d = (wkb_type & 0x8000_0000) != 0;
    let has_m_flag = (wkb_type & 0x4000_0000) != 0;
    let masked = wkb_type & 0x0fff_ffff;
    let iso_z = (1000..2000).contains(&masked) || (3000..4000).contains(&masked);
    let iso_m = (2000..3000).contains(&masked) || (3000..4000).contains(&masked);
    let has_z = has_25d || iso_z;
    let has_m = has_m_flag || iso_m;
    let base_code = masked % 1000;

    let base_name = match base_code {
        0 => return None, // Unknown
        1 => "Point",
        2 => "LineString",
        3 => "Polygon",
        4 => "MultiPoint",
        5 => "MultiLineString",
        6 => "MultiPolygon",
        7 => "GeometryCollection",
        8 => "CircularString",
        9 => "CompoundCurve",
        10 => "CurvePolygon",
        11 => "MultiCurve",
        12 => "MultiSurface",
        15 => "PolyhedralSurface",
        16 => "TIN",
        17 => "Triangle",
        100 => return None, // wkbNone
        _ => "Unknown",
    };

    let full_name = match (has_z, has_m) {
        (true, true) => format!("3D Measured {base_name}"),
        (true, false) => format!("3D {base_name}"),
        (false, true) => format!("Measured {base_name}"),
        (false, false) => base_name.to_string(),
    };
    let dim = 2 + u8::from(has_z) + u8::from(has_m);
    let normalized_base = base_name.to_string();

    Some((full_name, has_z, has_m, dim, normalized_base))
}

/// Build GeoPackage-safe layer creation options (`FID` / `GEOMETRY_NAME`) when
/// source attribute names collide with GeoPackage's reserved default columns.
/// Matches the TypeScript `geoPackageFidColumnName` / `geoPackageGeometryColumnName`
/// helpers so native and CLI paths produce the same schema.
pub(crate) unsafe fn gpkg_layer_creation_options(
    lib: &GdalLibrary,
    src_defn: OGRFeatureDefnH,
    driver_name: &str,
) -> Vec<CString> {
    let mut options = Vec::new();
    if !driver_name.eq_ignore_ascii_case("GPKG") || src_defn.is_null() {
        return options;
    }
    let mut field_names = BTreeSet::new();
    let fc = (lib.OGR_FD_GetFieldCount)(src_defn);
    for fi in 0..fc {
        let fd = (lib.OGR_FD_GetFieldDefn)(src_defn, fi);
        if fd.is_null() {
            continue;
        }
        let name = cstr_to_string((lib.OGR_Fld_GetNameRef)(fd)).to_ascii_lowercase();
        field_names.insert(name);
    }
    if field_names.contains("fid") {
        let mut suffix = 2usize;
        loop {
            let candidate = format!("fid_{suffix}");
            if !field_names.contains(&candidate) {
                if let Ok(opt) = CString::new(format!("FID={candidate}")) {
                    options.push(opt);
                }
                break;
            }
            suffix += 1;
        }
    }
    if field_names.contains("geom") {
        let mut suffix = 1usize;
        loop {
            let candidate = if suffix == 1 {
                "geometry".to_string()
            } else {
                format!("geometry_{suffix}")
            };
            if !field_names.contains(&candidate) {
                if let Ok(opt) = CString::new(format!("GEOMETRY_NAME={candidate}")) {
                    options.push(opt);
                }
                break;
            }
            suffix += 1;
        }
    }
    options
}

pub(crate) unsafe fn create_output_layer(
    lib: &GdalLibrary,
    dst_ds: GDALDatasetH,
    layer_name: *const c_char,
    srs: OGRSpatialReferenceH,
    geom_type: u32,
    driver_name: &str,
    src_defn: OGRFeatureDefnH,
) -> OGRLayerH {
    let owned = gpkg_layer_creation_options(lib, src_defn, driver_name);
    let mut ptrs: Vec<*const c_char> = owned.iter().map(|option| option.as_ptr()).collect();
    ptrs.push(ptr::null());
    (lib.GDALDatasetCreateLayer)(dst_ds, layer_name, srs, geom_type, ptrs.as_ptr())
}

fn ogr_field_type_name(ft: c_int) -> &'static str {
    match ft {
        0 => "Integer",
        1 => "IntegerList",
        2 => "Real",
        3 => "RealList",
        4 => "String",
        5 => "StringList",
        8 => "Binary",
        9 => "Date",
        10 => "Time",
        11 => "DateTime",
        12 => "Integer64",
        13 => "Integer64List",
        _ => "String",
    }
}

fn ogr_field_subtype_name(st: c_int) -> Option<&'static str> {
    match st {
        1 => Some("Boolean"),
        2 => Some("Int16"),
        3 => Some("Float32"),
        4 => Some("JSON"),
        5 => Some("UUID"),
        _ => None,
    }
}

unsafe fn extract_crs(lib: &GdalLibrary, srs: OGRSpatialReferenceH) -> Option<String> {
    if srs.is_null() {
        return None;
    }
    let _ = (lib.OSRAutoIdentifyEPSG)(srs);
    let auth_name = cstr_to_string((lib.OSRGetAuthorityName)(srs, ptr::null()));
    let auth_code = cstr_to_string((lib.OSRGetAuthorityCode)(srs, ptr::null()));
    if !auth_name.is_empty() && !auth_code.is_empty() {
        return Some(format!("{auth_name}:{auth_code}"));
    }
    let mut wkt_ptr: *mut c_char = ptr::null_mut();
    if (lib.OSRExportToWkt)(srs, &mut wkt_ptr) == 0 && !wkt_ptr.is_null() {
        let wkt = cstr_to_string(wkt_ptr);
        (lib.VSIFree)(wkt_ptr as *mut c_void);
        if !wkt.trim().is_empty() {
            return Some(wkt);
        }
    }
    None
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdalInspectRequest {
    pub path: String,
    #[serde(default)]
    pub open_options: Vec<String>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeFieldInfo {
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precision: Option<i32>,
    pub nullable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeGeomFieldInfo {
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub geom_type: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeExtent {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeLayerInfo {
    pub name: String,
    pub fid_column_name: Option<String>,
    pub geometry_type: Option<String>,
    pub geometry_fields: Vec<NativeGeomFieldInfo>,
    pub crs: Option<String>,
    pub feature_count: Option<i64>,
    pub extent: Option<NativeExtent>,
    pub fields: Vec<NativeFieldInfo>,
    pub has_z: bool,
    pub has_m: bool,
    pub coordinate_dimension: u8,
    pub base_geometry_type: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeInspectResult {
    pub driver_short_name: String,
    pub driver_long_name: String,
    pub layers: Vec<NativeLayerInfo>,
}

pub fn gdal_inspect(req: &GdalInspectRequest) -> Result<NativeInspectResult> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    let c_path = CString::new(req.path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Path contains NUL byte".into()))?;
    let c_opts: Vec<CString> = req
        .open_options
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    let mut opt_ptrs: Vec<*const c_char> = c_opts.iter().map(|s| s.as_ptr()).collect();
    opt_ptrs.push(ptr::null());

    let result = unsafe {
        let ds = (lib.GDALOpenEx)(
            c_path.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            if c_opts.is_empty() {
                ptr::null()
            } else {
                opt_ptrs.as_ptr()
            },
            ptr::null(),
        );
        if ds.is_null() {
            let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
            return Err(GisCoreError::GdalError(if err.is_empty() {
                format!("Unable to open vector dataset: {}", req.path)
            } else {
                err
            }));
        }

        let drv = (lib.GDALGetDatasetDriver)(ds);
        let driver_short_name = if drv.is_null() {
            "Unknown".to_string()
        } else {
            cstr_to_string((lib.GDALGetDriverShortName)(drv))
        };
        let driver_long_name = if drv.is_null() {
            String::new()
        } else {
            cstr_to_string((lib.GDALGetDriverLongName)(drv))
        };

        let layer_count = (lib.GDALDatasetGetLayerCount)(ds);
        let mut layers = Vec::with_capacity(layer_count.max(0) as usize);

        for idx in 0..layer_count {
            let layer = (lib.GDALDatasetGetLayer)(ds, idx);
            if layer.is_null() {
                continue;
            }
            let name = cstr_to_string((lib.OGR_L_GetName)(layer));
            let fid_raw = cstr_to_string((lib.OGR_L_GetFIDColumn)(layer));
            let fid_column_name = if fid_raw.is_empty() {
                None
            } else {
                Some(fid_raw)
            };

            let wkb_type = (lib.OGR_L_GetGeomType)(layer);
            let (geometry_type, has_z, has_m, coordinate_dimension, base_geometry_type) =
                match ogr_geom_type_name(wkb_type) {
                    Some((full, z, m, dim, base)) => (Some(full), z, m, dim, Some(base)),
                    None => (None, false, false, 2, None),
                };

            let crs = extract_crs(lib, (lib.OGR_L_GetSpatialRef)(layer));
            let count_raw = (lib.OGR_L_GetFeatureCount)(layer, 1);
            let feature_count = if count_raw >= 0 { Some(count_raw) } else { None };

            let mut env = OGREnvelope::default();
            let extent = if (lib.OGR_L_GetExtent)(layer, &mut env, 1) == 0
                && env.min_x.is_finite()
                && env.min_y.is_finite()
                && env.max_x.is_finite()
                && env.max_y.is_finite()
            {
                Some(NativeExtent {
                    min_x: env.min_x,
                    min_y: env.min_y,
                    max_x: env.max_x,
                    max_y: env.max_y,
                })
            } else {
                None
            };

            let defn = (lib.OGR_L_GetLayerDefn)(layer);
            let mut fields = Vec::new();
            let mut geometry_fields = Vec::new();
            if !defn.is_null() {
                let fc = (lib.OGR_FD_GetFieldCount)(defn);
                for fi in 0..fc {
                    let fd = (lib.OGR_FD_GetFieldDefn)(defn, fi);
                    if fd.is_null() {
                        continue;
                    }
                    let fname = cstr_to_string((lib.OGR_Fld_GetNameRef)(fd));
                    let ftype = ogr_field_type_name((lib.OGR_Fld_GetType)(fd)).to_string();
                    let sub_type =
                        ogr_field_subtype_name((lib.OGR_Fld_GetSubType)(fd)).map(String::from);
                    let width_raw = (lib.OGR_Fld_GetWidth)(fd);
                    let prec_raw = (lib.OGR_Fld_GetPrecision)(fd);
                    let nullable = (lib.OGR_Fld_IsNullable)(fd) != 0;
                    fields.push(NativeFieldInfo {
                        name: fname,
                        field_type: ftype,
                        sub_type,
                        width: if width_raw > 0 { Some(width_raw) } else { None },
                        precision: if prec_raw > 0 { Some(prec_raw) } else { None },
                        nullable,
                    });
                }

                let gfc = (lib.OGR_FD_GetGeomFieldCount)(defn);
                for gi in 0..gfc {
                    let gfd = (lib.OGR_FD_GetGeomFieldDefn)(defn, gi);
                    if gfd.is_null() {
                        continue;
                    }
                    let gname = cstr_to_string((lib.OGR_GFld_GetNameRef)(gfd));
                    let gtype = ogr_geom_type_name((lib.OGR_GFld_GetType)(gfd)).map(|v| v.0);
                    geometry_fields.push(NativeGeomFieldInfo {
                        name: if gname.is_empty() { None } else { Some(gname) },
                        geom_type: gtype,
                    });
                }
            }

            layers.push(NativeLayerInfo {
                name,
                fid_column_name,
                geometry_type,
                geometry_fields,
                crs,
                feature_count,
                extent,
                fields,
                has_z,
                has_m,
                coordinate_dimension,
                base_geometry_type,
            });
        }

        (lib.GDALClose)(ds);
        Ok(NativeInspectResult {
            driver_short_name,
            driver_long_name,
            layers,
        })
    };

    clear_thread_local_env(lib, &req.env);
    result
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdalScanDimensionsRequest {
    pub path: String,
    pub layer_name: String,
    #[serde(default)]
    pub open_options: Vec<String>,
    #[serde(default)]
    pub spatial_filter: Option<[f64; 4]>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeDimensionScanResult {
    pub signatures: Vec<String>,
    pub has_z: bool,
    pub has_m: bool,
    pub mixed: bool,
    pub has_missing_z: bool,
    pub has_missing_m: bool,
    pub target_suffix: String,
}

/// Scans feature Z/M dimensions in-process via `OGR_G_Is3D` / `OGR_G_IsMeasured`,
/// avoiding spawning `ogr2ogr -f CSV -lco GEOMETRY=AS_WKT`.
pub fn gdal_scan_dimensions(req: &GdalScanDimensionsRequest) -> Result<NativeDimensionScanResult> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    let c_path = CString::new(req.path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Path contains NUL byte".into()))?;
    let c_layer = CString::new(req.layer_name.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Layer name contains NUL byte".into()))?;
    let c_opts: Vec<CString> = req
        .open_options
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    let mut opt_ptrs: Vec<*const c_char> = c_opts.iter().map(|s| s.as_ptr()).collect();
    opt_ptrs.push(ptr::null());

    let outcome = unsafe {
        let ds = (lib.GDALOpenEx)(
            c_path.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            if c_opts.is_empty() {
                ptr::null()
            } else {
                opt_ptrs.as_ptr()
            },
            ptr::null(),
        );
        if ds.is_null() {
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let layer = (lib.GDALDatasetGetLayerByName)(ds, c_layer.as_ptr());
        if layer.is_null() {
            (lib.GDALClose)(ds);
            return Err(GisCoreError::GdalError(format!(
                "Layer '{}' not found",
                req.layer_name
            )));
        }

        if let Some([min_x, min_y, max_x, max_y]) = req.spatial_filter {
            (lib.OGR_L_SetSpatialFilterRect)(layer, min_x, min_y, max_x, max_y);
        }
        (lib.OGR_L_ResetReading)(layer);

        let mut signatures: BTreeSet<String> = BTreeSet::new();
        let mut has_z = false;
        let mut has_m = false;

        loop {
            let feat = (lib.OGR_L_GetNextFeature)(layer);
            if feat.is_null() {
                break;
            }
            let geom = (lib.OGR_F_GetGeometryRef)(feat);
            if !geom.is_null() {
                let fz = (lib.OGR_G_Is3D)(geom) != 0;
                let fm = (lib.OGR_G_IsMeasured)(geom) != 0;
                has_z |= fz;
                has_m |= fm;
                let sig = match (fz, fm) {
                    (true, true) => "ZM",
                    (true, false) => "Z",
                    (false, true) => "M",
                    (false, false) => "",
                };
                signatures.insert(sig.to_string());
            }
            (lib.OGR_F_Destroy)(feat);
            if signatures.len() >= 4 {
                break;
            }
        }

        (lib.GDALClose)(ds);

        let target_suffix = match (has_z, has_m) {
            (true, true) => "ZM",
            (true, false) => "Z",
            (false, true) => "M",
            (false, false) => "",
        }
        .to_string();
        let has_missing_z = has_z && signatures.iter().any(|s| !s.contains('Z'));
        let has_missing_m = has_m && signatures.iter().any(|s| !s.contains('M'));
        let mixed = signatures.len() > 1;

        Ok(NativeDimensionScanResult {
            signatures: signatures.into_iter().collect(),
            has_z,
            has_m,
            mixed,
            has_missing_z,
            has_missing_m,
            target_suffix,
        })
    };

    clear_thread_local_env(lib, &req.env);
    outcome
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdalPreviewRequest {
    pub path: String,
    pub layer_name: String,
    pub limit: usize,
    #[serde(default)]
    pub max_bytes: Option<usize>,
    #[serde(default)]
    pub open_options: Vec<String>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePreviewResult {
    pub rows: Vec<Map<String, Value>>,
    pub geometries: Vec<Value>,
    pub truncated_by_bytes: bool,
}

/// Reads up to `limit` features directly via GDAL C API without spawning `ogr2ogr`
/// or hitting the 64 MiB stdout buffer ceiling.
pub fn gdal_preview_attributes(req: &GdalPreviewRequest) -> Result<NativePreviewResult> {
    // No intermediate batches or extra rows/geometries vectors in one-shot mode.
    gdal_preview_attributes_streaming(req, usize::MAX, usize::MAX, |_| true)
}

/// Streams vector preview features in progressive batches using binary WKB export
/// so large files display their first batch immediately while the rest loads.
/// Returns the final remaining batch. Returning `false` from `on_batch` stops early.
pub fn gdal_preview_attributes_streaming<F>(
    req: &GdalPreviewRequest,
    first_batch_size: usize,
    batch_size: usize,
    mut on_batch: F,
) -> Result<NativePreviewResult>
where
    F: FnMut(NativePreviewResult) -> bool,
{
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    let c_path = CString::new(req.path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Path contains NUL byte".into()))?;
    let c_layer = CString::new(req.layer_name.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Layer name contains NUL byte".into()))?;
    let c_opts: Vec<CString> = req
        .open_options
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    let mut opt_ptrs: Vec<*const c_char> = c_opts.iter().map(|s| s.as_ptr()).collect();
    opt_ptrs.push(ptr::null());

    let max_bytes = req.max_bytes.unwrap_or(512 * 1024 * 1024);

    let outcome = unsafe {
        let ds = (lib.GDALOpenEx)(
            c_path.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            if c_opts.is_empty() {
                ptr::null()
            } else {
                opt_ptrs.as_ptr()
            },
            ptr::null(),
        );
        if ds.is_null() {
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let mut layer = (lib.GDALDatasetGetLayerByName)(ds, c_layer.as_ptr());
        if layer.is_null() {
            // Fallback to first layer when layer name differs (e.g. GPKG/GeoJSON auto-named layers).
            layer = (lib.GDALDatasetGetLayer)(ds, 0);
        }
        if layer.is_null() {
            (lib.GDALClose)(ds);
            return Err(GisCoreError::GdalError(format!(
                "Layer '{}' not found",
                req.layer_name
            )));
        }

        let defn = (lib.OGR_L_GetLayerDefn)(layer);
        let field_count = if defn.is_null() {
            0
        } else {
            (lib.OGR_FD_GetFieldCount)(defn)
        };
        let mut field_meta: Vec<(String, c_int, c_int)> = Vec::with_capacity(field_count.max(0) as usize);
        for fi in 0..field_count {
            let fd = (lib.OGR_FD_GetFieldDefn)(defn, fi);
            let name = cstr_to_string((lib.OGR_Fld_GetNameRef)(fd));
            let ftype = (lib.OGR_Fld_GetType)(fd);
            let subtype = (lib.OGR_Fld_GetSubType)(fd);
            field_meta.push((name, ftype, subtype));
        }

        (lib.OGR_L_ResetReading)(layer);
        // Fast non-forced header count (O(1) on Shapefile/GeoPackage) to pre-allocate once.
        let fast_count = (lib.OGR_L_GetFeatureCount)(layer, 0);
        let target_total = if fast_count > 0 {
            (fast_count as usize).min(req.limit)
        } else {
            req.limit.min(4096)
        };
        let init_cap = target_total.min(first_batch_size.max(1));
        let mut rows = Vec::with_capacity(init_cap);
        let mut geometries = Vec::with_capacity(init_cap);
        let mut wkb_buf: Vec<u8> = Vec::with_capacity(256);
        let mut used_bytes: usize = 0;
        let mut total_emitted: usize = 0;
        let mut current_batch_limit = first_batch_size.max(1);
        let mut truncated_by_bytes = false;

        while total_emitted + rows.len() < req.limit {
            let feat = (lib.OGR_L_GetNextFeature)(layer);
            if feat.is_null() {
                break;
            }

            // Count the property keys and scalar payload as well as text and WKB.
            let mut props = Map::with_capacity(field_meta.len());
            for (fi, (fname, ftype, subtype)) in field_meta.iter().enumerate() {
                used_bytes = used_bytes.saturating_add(fname.len()+3);
                let idx = fi as c_int;
                if (lib.OGR_F_IsFieldSetAndNotNull)(feat, idx) == 0 {
                    used_bytes = used_bytes.saturating_add(4);
                    props.insert(fname.clone(), Value::Null);
                    continue;
                }
                let val = match *ftype {
                    0 => {
                        let v = (lib.OGR_F_GetFieldAsInteger)(feat, idx);
                        if *subtype == 1 {
                            Value::Bool(v != 0)
                        } else {
                            Value::from(v)
                        }
                    }
                    12 => {
                        let v = (lib.OGR_F_GetFieldAsInteger64)(feat, idx);
                        Value::from(v)
                    }
                    2 => {
                        let v = (lib.OGR_F_GetFieldAsDouble)(feat, idx);
                        serde_json::Number::from_f64(v)
                            .map(Value::Number)
                            .unwrap_or(Value::Null)
                    }
                    _ => {
                        let s = cstr_to_string((lib.OGR_F_GetFieldAsString)(feat, idx));
                        Value::String(s)
                    }
                };
                used_bytes = used_bytes.saturating_add(match &val {
                    Value::String(text) => text.len() + 2,
                    Value::Bool(_) => 5,
                    _ => 8,
                });
                if used_bytes > max_bytes {break;}
                props.insert(fname.clone(), val);
            }

            if used_bytes > max_bytes {
                (lib.OGR_F_Destroy)(feat);
                truncated_by_bytes = true;
                break;
            }
            // Binary WKB export into a reused buffer avoids GDAL GeoJSON formatting +
            // `serde_json::from_str` text parsing (5x-15x faster on dense vector files).
            let geom = (lib.OGR_F_GetGeometryRef)(feat);
            let geom_val = if geom.is_null() {
                Value::Null
            } else {
                let wkb_size = (lib.OGR_G_WkbSize)(geom);
                let parsed = if wkb_size > 0 {
                    let sz = wkb_size as usize;
                    if sz > max_bytes.saturating_sub(used_bytes) {
                        (lib.OGR_F_Destroy)(feat);
                        truncated_by_bytes = true;
                        break;
                    }
                    if wkb_buf.len() < sz {
                        wkb_buf.resize(sz, 0);
                    }
                    // 1 = wkbNDR (little-endian)
                    if (lib.OGR_G_ExportToWkb)(geom, 1, wkb_buf.as_mut_ptr()) == 0 {
                        crate::wkb::parse_wkb_bytes(&wkb_buf[..sz], 0.0)
                            .ok()
                            .map(|r| {used_bytes += sz; r.geometry})
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(g) = parsed {
                    g
                } else {
                    let json_ptr = (lib.OGR_G_ExportToJson)(geom);
                    if json_ptr.is_null() {
                        Value::Null
                    } else {
                        let s = cstr_to_string(json_ptr);
                        (lib.VSIFree)(json_ptr as *mut c_void);
                        used_bytes = used_bytes.saturating_add(s.len());
                        serde_json::from_str(&s).unwrap_or(Value::Null)
                    }
                }
            };

            (lib.OGR_F_Destroy)(feat);
            if used_bytes > max_bytes {
                truncated_by_bytes = true;
                break;
            }
            rows.push(props);
            geometries.push(geom_val);

            if rows.len() >= current_batch_limit && total_emitted + rows.len() < req.limit {
                let batch_len = rows.len();
                let next_cap = batch_size.max(1).min(req.limit - total_emitted - batch_len);
                let batch = NativePreviewResult {
                    rows: std::mem::replace(&mut rows, Vec::with_capacity(next_cap)),
                    geometries: std::mem::replace(&mut geometries, Vec::with_capacity(next_cap)),
                    truncated_by_bytes: false,
                };
                total_emitted += batch_len;
                current_batch_limit = batch_size.max(1);
                if !on_batch(batch) {
                    break;
                }
            }
        }

        (lib.GDALClose)(ds);
        Ok(NativePreviewResult {
            rows,
            geometries,
            truncated_by_bytes,
        })
    };

    clear_thread_local_env(lib, &req.env);
    outcome
}

// ---------------------------------------------------------------------------
// Phase 2: In-process Vector Translate & Direct China CRS Geometry Shifting
// ---------------------------------------------------------------------------

/// Shifts all coordinates of an `OGRGeometryH` in-place (Point, LineString,
/// LinearRing, Polygon, Multi*, GeometryCollection) preserving Z and M values.
unsafe fn shift_ogr_geometry_in_place(
    lib: &GdalLibrary,
    geom: OGRGeometryH,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
) {
    if geom.is_null() || from == to {
        return;
    }
    let sub_count = (lib.OGR_G_GetGeometryCount)(geom);
    if sub_count > 0 {
        for i in 0..sub_count {
            let child = (lib.OGR_G_GetGeometryRef)(geom, i);
            shift_ogr_geometry_in_place(lib, child, from, to);
        }
        return;
    }
    let pt_count = (lib.OGR_G_GetPointCount)(geom);
    if pt_count <= 0 {
        return;
    }
    let is_3d = (lib.OGR_G_Is3D)(geom) != 0;
    let is_m = (lib.OGR_G_IsMeasured)(geom) != 0;
    for i in 0..pt_count {
        let (mut x, mut y, mut z, mut m) = (0.0, 0.0, 0.0, 0.0);
        (lib.OGR_G_GetPointZM)(geom, i, &mut x, &mut y, &mut z, &mut m);
        let (nx, ny) = transform_china_coordinate(x, y, from, to);
        if is_3d && is_m {
            (lib.OGR_G_SetPointZM)(geom, i, nx, ny, z, m);
        } else if is_3d {
            (lib.OGR_G_SetPoint)(geom, i, nx, ny, z);
        } else if is_m {
            (lib.OGR_G_SetPointZM)(geom, i, nx, ny, 0.0, m);
        } else {
            (lib.OGR_G_SetPoint_2D)(geom, i, nx, ny);
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdalVectorTranslateRequest {
    pub input_path: String,
    pub output_path: String,
    /// Equivalent `ogr2ogr` CLI arguments (excluding binary name, output, and input).
    pub args: Vec<String>,
    #[serde(default)]
    pub open_options: Vec<String>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Runs `GDALVectorTranslate` in-process (the exact C library backend behind `ogr2ogr`),
/// eliminating subprocess spawn latency while preserving 100% `ogr2ogr` option parity.
pub fn gdal_vector_translate(req: &GdalVectorTranslateRequest) -> Result<()> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    if let Some(parent) = std::path::Path::new(&req.output_path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let c_in = CString::new(req.input_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Input path contains NUL".into()))?;
    let c_out = CString::new(req.output_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Output path contains NUL".into()))?;

    let c_open_opts: Vec<CString> = req
        .open_options
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    let mut open_ptrs: Vec<*const c_char> = c_open_opts.iter().map(|s| s.as_ptr()).collect();
    open_ptrs.push(ptr::null());

    // Support `--config KEY VALUE` pairs in args by applying them as thread-local GDAL
    // configuration options before invoking GDALVectorTranslateOptionsNew.
    let mut config_opts: Vec<(CString, CString)> = Vec::new();
    let mut filtered_args: Vec<&str> = Vec::new();
    let mut ai = 0usize;
    while ai < req.args.len() {
        let arg = req.args[ai].as_str();
        if arg == "--config" && ai + 2 < req.args.len() {
            if let (Ok(k), Ok(v)) = (
                CString::new(req.args[ai + 1].as_str()),
                CString::new(req.args[ai + 2].as_str()),
            ) {
                config_opts.push((k, v));
            }
            ai += 3;
        } else if let Some(kv) = arg.strip_prefix("--config=") {
            if let Some((k, v)) = kv.split_once('=') {
                if let (Ok(ck), Ok(cv)) = (CString::new(k), CString::new(v)) {
                    config_opts.push((ck, cv));
                }
            }
            ai += 1;
        } else {
            filtered_args.push(arg);
            ai += 1;
        }
    }
    for (k, v) in &config_opts {
        unsafe { (lib.CPLSetThreadLocalConfigOption)(k.as_ptr(), v.as_ptr()) };
    }

    let c_args: Vec<CString> = filtered_args
        .iter()
        .filter_map(|s| CString::new(*s).ok())
        .collect();
    let mut arg_ptrs: Vec<*mut c_char> = c_args.iter().map(|s| s.as_ptr() as *mut c_char).collect();
    arg_ptrs.push(ptr::null_mut());

    let outcome = unsafe {
        let mut src_ds = (lib.GDALOpenEx)(
            c_in.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            if c_open_opts.is_empty() {
                ptr::null()
            } else {
                open_ptrs.as_ptr()
            },
            ptr::null(),
        );
        if src_ds.is_null() {
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let opts = (lib.GDALVectorTranslateOptionsNew)(arg_ptrs.as_mut_ptr(), ptr::null_mut());
        if opts.is_null() {
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let mut usage_err: c_int = 0;
        let out_ds = (lib.GDALVectorTranslate)(
            c_out.as_ptr(),
            ptr::null_mut(),
            1,
            &mut src_ds,
            opts,
            &mut usage_err,
        );
        // Capture last GDAL error BEFORE freeing options / closing src_ds (which may clear it).
        let err_msg = if out_ds.is_null() {
            cstr_to_string((lib.CPLGetLastErrorMsg)())
        } else {
            String::new()
        };
        (lib.GDALVectorTranslateOptionsFree)(opts);
        (lib.GDALClose)(src_ds);

        if out_ds.is_null() {
            return Err(GisCoreError::GdalError(if err_msg.is_empty() {
                format!("GDALVectorTranslate failed (usage_error={usage_err})")
            } else {
                err_msg
            }));
        }
        (lib.GDALClose)(out_ds);
        Ok(())
    };

    clear_thread_local_env(lib, &req.env);
    for (k, _) in &config_opts {
        unsafe { (lib.CPLSetThreadLocalConfigOption)(k.as_ptr(), ptr::null()) };
    }
    outcome
}

// ---------------------------------------------------------------------------
// Phase 2: Streaming Block-Based Raster Analysis (breaks the 8M pixel cap!)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterReclassRule {
    pub value: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub new_value: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterReclassifyRequest {
    pub input_path: String,
    pub output_path: String,
    #[serde(default = "default_band")]
    pub band: i32,
    pub rules: Vec<RasterReclassRule>,
    pub nodata_value: Option<f64>,
    pub unmatched_value: Option<f64>,
    #[serde(default)]
    pub output_float64: bool,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

fn default_band() -> i32 {
    1
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterReclassifyResult {
    pub width: i32,
    pub height: i32,
    pub total_pixels: u64,
    pub matched_pixels: u64,
    pub nodata_pixels: u64,
}

/// Streams a raster in horizontal strips (256 rows per strip) using GDAL C API
/// and reclassifies pixels across all CPU cores with O(strip_size) memory —
/// supports 100M+ pixel rasters without hitting the 8M Node.js heap ceiling.
pub fn gdal_raster_reclassify(req: &RasterReclassifyRequest) -> Result<RasterReclassifyResult> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    if let Some(parent) = std::path::Path::new(&req.output_path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let c_in = CString::new(req.input_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Input path contains NUL".into()))?;
    let c_out = CString::new(req.output_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Output path contains NUL".into()))?;
    let c_gtiff = CString::new("GTiff").unwrap();
    let c_co1 = CString::new("COMPRESS=DEFLATE").unwrap();
    let c_co2 = CString::new("TILED=YES").unwrap();
    let co_ptrs = [c_co1.as_ptr(), c_co2.as_ptr(), ptr::null()];

    let outcome = unsafe {
        let src_ds = (lib.GDALOpenEx)(
            c_in.as_ptr(),
            GDAL_OF_RASTER | GDAL_OF_READONLY,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        if src_ds.is_null() {
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let width = (lib.GDALGetRasterXSize)(src_ds);
        let height = (lib.GDALGetRasterYSize)(src_ds);
        let src_band = (lib.GDALGetRasterBand)(src_ds, req.band);
        if src_band.is_null() || width <= 0 || height <= 0 {
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Invalid raster dimensions or band".into()));
        }

        let mut has_nodata: c_int = 0;
        let src_nodata = (lib.GDALGetRasterNoDataValue)(src_band, &mut has_nodata);
        let out_nodata = req.nodata_value.unwrap_or(-9999.0);

        let drv = (lib.GDALGetDriverByName)(c_gtiff.as_ptr());
        let data_type = if req.output_float64 {
            GDT_FLOAT64
        } else {
            GDT_FLOAT32
        };
        let dst_ds = (lib.GDALCreate)(
            drv,
            c_out.as_ptr(),
            width,
            height,
            1,
            data_type,
            co_ptrs.as_ptr(),
        );
        if dst_ds.is_null() {
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let mut gt = [0.0f64; 6];
        if (lib.GDALGetGeoTransform)(src_ds, gt.as_mut_ptr()) == 0 {
            let _ = (lib.GDALSetGeoTransform)(dst_ds, gt.as_mut_ptr());
        }
        let proj = (lib.GDALGetProjectionRef)(src_ds);
        if !proj.is_null() {
            let _ = (lib.GDALSetProjection)(dst_ds, proj);
        }
        let dst_band = (lib.GDALGetRasterBand)(dst_ds, 1);
        let _ = (lib.GDALSetRasterNoDataValue)(dst_band, out_nodata);

        const STRIP_ROWS: i32 = 256;
        let mut matched_pixels: u64 = 0;
        let mut nodata_pixels: u64 = 0;

        let mut y = 0;
        while y < height {
            let rows = STRIP_ROWS.min(height - y);
            let count = (width as usize) * (rows as usize);
            let mut in_buf = vec![0.0f64; count];
            let err = (lib.GDALRasterIO)(
                src_band,
                GF_READ,
                0,
                y,
                width,
                rows,
                in_buf.as_mut_ptr() as *mut c_void,
                width,
                rows,
                GDT_FLOAT64,
                0,
                0,
            );
            if err != 0 {
                (lib.GDALClose)(dst_ds);
                (lib.GDALClose)(src_ds);
                return Err(GisCoreError::GdalError("GDALRasterIO read failed".into()));
            }

            // Reclassify strip in parallel across rows.
            let rules = &req.rules;
            let unmatched = req.unmatched_value;
            let row_indices: Vec<usize> = (0..rows as usize).collect();
            let row_results: Vec<(Vec<f64>, u64, u64)> = par_map(&row_indices, 16, |&r| {
                let start = r * (width as usize);
                let slice = &in_buf[start..start + (width as usize)];
                let mut out_row = Vec::with_capacity(width as usize);
                let mut r_matched = 0u64;
                let mut r_nodata = 0u64;
                for &v in slice {
                    let is_nd = !v.is_finite()
                        || (has_nodata != 0 && (v == src_nodata || (v - src_nodata).abs() < 1e-12));
                    if is_nd {
                        out_row.push(out_nodata);
                        r_nodata += 1;
                        continue;
                    }
                    let mut mapped: Option<f64> = None;
                    // Check exact value rules first, then half-open [min, max) range rules
                    // to match packages/gis/src/analysis/raster.ts pixel-for-pixel.
                    for rule in rules {
                        if let Some(exact) = rule.value {
                            if v == exact {
                                mapped = Some(rule.new_value);
                                break;
                            }
                        }
                    }
                    if mapped.is_none() {
                        for rule in rules {
                            if rule.value.is_none() {
                                let ok_min = rule.min.map(|m| v >= m).unwrap_or(true);
                                let ok_max = rule.max.map(|m| v < m).unwrap_or(true);
                                if ok_min && ok_max {
                                    mapped = Some(rule.new_value);
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(nv) = mapped {
                        out_row.push(nv);
                        r_matched += 1;
                    } else if let Some(uv) = unmatched {
                        out_row.push(uv);
                    } else {
                        out_row.push(v);
                    }
                }
                (out_row, r_matched, r_nodata)
            });

            let mut out_buf = Vec::with_capacity(count);
            for (mut row_vec, m, nd) in row_results {
                matched_pixels += m;
                nodata_pixels += nd;
                out_buf.append(&mut row_vec);
            }

            let werr = (lib.GDALRasterIO)(
                dst_band,
                GF_WRITE,
                0,
                y,
                width,
                rows,
                out_buf.as_mut_ptr() as *mut c_void,
                width,
                rows,
                GDT_FLOAT64,
                0,
                0,
            );
            if werr != 0 {
                (lib.GDALClose)(dst_ds);
                (lib.GDALClose)(src_ds);
                return Err(GisCoreError::GdalError("GDALRasterIO write failed".into()));
            }
            y += rows;
        }

        (lib.GDALClose)(dst_ds);
        (lib.GDALClose)(src_ds);

        Ok(RasterReclassifyResult {
            width,
            height,
            total_pixels: (width as u64) * (height as u64),
            matched_pixels,
            nodata_pixels,
        })
    };

    clear_thread_local_env(lib, &req.env);
    outcome
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterExtractPointsRequest {
    pub raster_path: String,
    #[serde(default = "default_band")]
    pub band: i32,
    pub points: Vec<[f64; 2]>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterExtractPointsResult {
    pub values: Vec<Option<f64>>,
    pub extracted: usize,
    pub nodata: usize,
    pub outside: usize,
}

/// Samples raster band values at arbitrary `(x, y)` point coordinates directly
/// via `GDALRasterIO` 1×1 pixel reads — O(N_points) with zero full-raster load!
pub fn gdal_raster_extract_points(
    req: &RasterExtractPointsRequest,
) -> Result<RasterExtractPointsResult> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    let c_in = CString::new(req.raster_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Raster path contains NUL".into()))?;

    let outcome = unsafe {
        let ds = (lib.GDALOpenEx)(
            c_in.as_ptr(),
            GDAL_OF_RASTER | GDAL_OF_READONLY,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        if ds.is_null() {
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let width = (lib.GDALGetRasterXSize)(ds);
        let height = (lib.GDALGetRasterYSize)(ds);
        let band = (lib.GDALGetRasterBand)(ds, req.band);
        let mut gt = [0.0f64; 6];
        if band.is_null() || (lib.GDALGetGeoTransform)(ds, gt.as_mut_ptr()) != 0 {
            (lib.GDALClose)(ds);
            return Err(GisCoreError::GdalError(
                "Raster lacks valid geotransform or band".into(),
            ));
        }

        let det = gt[1] * gt[5] - gt[2] * gt[4];
        if det.abs() < 1e-18 {
            (lib.GDALClose)(ds);
            return Err(GisCoreError::GdalError("Singular raster geotransform".into()));
        }

        let mut has_nodata: c_int = 0;
        let nodata_val = (lib.GDALGetRasterNoDataValue)(band, &mut has_nodata);

        let mut values = Vec::with_capacity(req.points.len());
        let mut extracted = 0usize;
        let mut nodata = 0usize;
        let mut outside = 0usize;

        for &[px, py] in &req.points {
            let dx = px - gt[0];
            let dy = py - gt[3];
            let col = ((gt[5] * dx - gt[2] * dy) / det).floor() as i32;
            let row = ((-gt[4] * dx + gt[1] * dy) / det).floor() as i32;
            if col < 0 || col >= width || row < 0 || row >= height {
                outside += 1;
                values.push(None);
                continue;
            }
            let mut sample = 0.0f64;
            let err = (lib.GDALRasterIO)(
                band,
                GF_READ,
                col,
                row,
                1,
                1,
                (&mut sample as *mut f64) as *mut c_void,
                1,
                1,
                GDT_FLOAT64,
                0,
                0,
            );
            if err != 0
                || !sample.is_finite()
                || (has_nodata != 0 && (sample == nodata_val || (sample - nodata_val).abs() < 1e-12))
            {
                nodata += 1;
                values.push(None);
            } else {
                extracted += 1;
                values.push(Some(sample));
            }
        }

        (lib.GDALClose)(ds);
        Ok(RasterExtractPointsResult {
            values,
            extracted,
            nodata,
            outside,
        })
    };

    clear_thread_local_env(lib, &req.env);
    outcome
}

/// Helper: shifts all geometries of an existing vector dataset in-place to a new
/// output dataset without writing intermediate `.geojsonl` text files!
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChinaCrsDirectShiftRequest {
    pub input_path: String,
    pub output_path: String,
    pub driver_name: String,
    pub layer_name: Option<String>,
    pub from: ChinaCrsKind,
    pub to: ChinaCrsKind,
    #[serde(default)]
    pub open_options: Vec<String>,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

pub fn gdal_china_crs_direct_shift(req: &ChinaCrsDirectShiftRequest) -> Result<u64> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    if let Some(parent) = std::path::Path::new(&req.output_path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let c_in = CString::new(req.input_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Input path contains NUL".into()))?;
    let c_out = CString::new(req.output_path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Output path contains NUL".into()))?;
    let c_drv = CString::new(req.driver_name.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Driver name contains NUL".into()))?;

    let c_open_opts: Vec<CString> = req
        .open_options
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    let mut open_ptrs: Vec<*const c_char> = c_open_opts.iter().map(|s| s.as_ptr()).collect();
    open_ptrs.push(ptr::null());

    let outcome = unsafe {
        let src_ds = (lib.GDALOpenEx)(
            c_in.as_ptr(),
            GDAL_OF_VECTOR | GDAL_OF_READONLY,
            ptr::null(),
            if c_open_opts.is_empty() {
                ptr::null()
            } else {
                open_ptrs.as_ptr()
            },
            ptr::null(),
        );
        if src_ds.is_null() {
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let src_layer = if let Some(ref name) = req.layer_name {
            let cname = CString::new(name.as_str()).unwrap();
            (lib.GDALDatasetGetLayerByName)(src_ds, cname.as_ptr())
        } else {
            (lib.GDALDatasetGetLayer)(src_ds, 0)
        };
        if src_layer.is_null() {
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError("Source layer not found".into()));
        }

        let drv = (lib.GDALGetDriverByName)(c_drv.as_ptr());
        if drv.is_null() {
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError(format!(
                "Output driver '{}' not available",
                req.driver_name
            )));
        }
        let dst_ds = (lib.GDALCreate)(drv, c_out.as_ptr(), 0, 0, 0, 0, ptr::null());
        if dst_ds.is_null() {
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }

        let src_name = (lib.OGR_L_GetName)(src_layer);
        let src_srs = (lib.OGR_L_GetSpatialRef)(src_layer);
        let src_gtype = (lib.OGR_L_GetGeomType)(src_layer);
        let src_defn = (lib.OGR_L_GetLayerDefn)(src_layer);
        let dst_layer = crate::gdal_ffi::create_output_layer(
            lib,
            dst_ds,
            src_name,
            src_srs,
            src_gtype,
            &req.driver_name,
            src_defn,
        );
        if dst_layer.is_null() {
            (lib.GDALClose)(dst_ds);
            (lib.GDALClose)(src_ds);
            return Err(GisCoreError::GdalError(cstr_to_string(
                (lib.CPLGetLastErrorMsg)(),
            )));
        }
        let field_count = (lib.OGR_FD_GetFieldCount)(src_defn);
        for fi in 0..field_count {
            let fd = (lib.OGR_FD_GetFieldDefn)(src_defn, fi);
            let _ = (lib.OGR_L_CreateField)(dst_layer, fd, 1);
        }

        let dst_defn = (lib.OGR_L_GetLayerDefn)(dst_layer);
        let _ = (lib.OGR_L_StartTransaction)(dst_layer);
        (lib.OGR_L_ResetReading)(src_layer);

        let mut count = 0u64;
        loop {
            let src_feat = (lib.OGR_L_GetNextFeature)(src_layer);
            if src_feat.is_null() {
                break;
            }
            let dst_feat = (lib.OGR_F_Create)(dst_defn);
            let _ = (lib.OGR_F_SetFrom)(dst_feat, src_feat, 1);
            let geom = (lib.OGR_F_GetGeometryRef)(dst_feat);
            if !geom.is_null() {
                shift_ogr_geometry_in_place(lib, geom, req.from, req.to);
            }
            let err = (lib.OGR_L_CreateFeature)(dst_layer, dst_feat);
            (lib.OGR_F_Destroy)(dst_feat);
            (lib.OGR_F_Destroy)(src_feat);
            if err != 0 {
                (lib.GDALClose)(dst_ds);
                (lib.GDALClose)(src_ds);
                return Err(GisCoreError::GdalError(cstr_to_string(
                    (lib.CPLGetLastErrorMsg)(),
                )));
            }
            count += 1;
        }
        let _ = (lib.OGR_L_CommitTransaction)(dst_layer);
        (lib.GDALClose)(dst_ds);
        (lib.GDALClose)(src_ds);
        Ok(count)
    };

    clear_thread_local_env(lib, &req.env);
    outcome
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdalInspectRasterRequest {
    pub path: String,
    #[serde(default)]
    pub gdal_bin: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeRasterBandInfo {
    pub band: i32,
    #[serde(rename = "type")]
    pub data_type: Option<String>,
    pub color_interpretation: Option<String>,
    pub no_data_value: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeRasterInfo {
    pub driver_short_name: String,
    pub driver_long_name: String,
    pub width: i32,
    pub height: i32,
    pub band_count: i32,
    pub bands: Vec<NativeRasterBandInfo>,
    pub crs: Option<String>,
    pub extent: Option<NativeExtent>,
    pub pixel_size: Option<[f64; 2]>,
}

/// Inspects a raster dataset in-process via GDAL C API — eliminates `gdalinfo.exe`
/// subprocess spawns (reducing raster inspect from ~3–10s to <10ms).
pub fn gdal_inspect_raster(req: &GdalInspectRasterRequest) -> Result<NativeRasterInfo> {
    let lib = gdal(req.gdal_bin.as_deref())?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    apply_runtime_env(lib, &req.env);

    let c_path = CString::new(req.path.as_str())
        .map_err(|_| GisCoreError::InvalidArgument("Path contains NUL byte".into()))?;

    let outcome = unsafe {
        let ds = (lib.GDALOpenEx)(
            c_path.as_ptr(),
            GDAL_OF_RASTER | GDAL_OF_READONLY,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        if ds.is_null() {
            let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
            return Err(GisCoreError::GdalError(if err.is_empty() {
                format!("Unable to open raster dataset: {}", req.path)
            } else {
                err
            }));
        }

        let drv = (lib.GDALGetDatasetDriver)(ds);
        let driver_short_name = if drv.is_null() {
            "Unknown".to_string()
        } else {
            cstr_to_string((lib.GDALGetDriverShortName)(drv))
        };
        let driver_long_name = if drv.is_null() {
            String::new()
        } else {
            cstr_to_string((lib.GDALGetDriverLongName)(drv))
        };

        let width = (lib.GDALGetRasterXSize)(ds);
        let height = (lib.GDALGetRasterYSize)(ds);
        let band_count = (lib.GDALGetRasterCount)(ds);

        let mut bands = Vec::with_capacity(band_count.max(0) as usize);
        for b in 1..=band_count {
            let band = (lib.GDALGetRasterBand)(ds, b);
            if band.is_null() {
                continue;
            }
            let dt = (lib.GDALGetRasterDataType)(band);
            let dt_name = cstr_to_string((lib.GDALGetDataTypeName)(dt));
            let ci = (lib.GDALGetRasterColorInterpretation)(band);
            let ci_name = cstr_to_string((lib.GDALGetColorInterpretationName)(ci));
            let mut has_nd: c_int = 0;
            let nd_val = (lib.GDALGetRasterNoDataValue)(band, &mut has_nd);
            bands.push(NativeRasterBandInfo {
                band: b,
                data_type: if dt_name.is_empty() { None } else { Some(dt_name) },
                color_interpretation: if ci_name.is_empty() { None } else { Some(ci_name) },
                no_data_value: if has_nd != 0 && nd_val.is_finite() {
                    Some(nd_val)
                } else {
                    None
                },
            });
        }

        let srs = (lib.GDALGetSpatialRef)(ds);
        let crs = extract_crs(lib, srs);

        let mut gt = [0.0f64; 6];
        let (extent, pixel_size) = if (lib.GDALGetGeoTransform)(ds, gt.as_mut_ptr()) == 0 {
            let corners = [
                (gt[0], gt[3]),
                (gt[0] + width as f64 * gt[1], gt[3] + width as f64 * gt[4]),
                (gt[0] + height as f64 * gt[2], gt[3] + height as f64 * gt[5]),
                (
                    gt[0] + width as f64 * gt[1] + height as f64 * gt[2],
                    gt[3] + width as f64 * gt[4] + height as f64 * gt[5],
                ),
            ];
            let min_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
            let max_x = corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, f64::max);
            let min_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
            let max_y = corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
            let ext = if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
                Some(NativeExtent { min_x, min_y, max_x, max_y })
            } else {
                None
            };
            let px = gt[1];
            let py = gt[5];
            let ps = if px.is_finite() && py.is_finite() && (px != 0.0 || py != 0.0) {
                Some([px, py])
            } else {
                None
            };
            (ext, ps)
        } else {
            (None, None)
        };

        (lib.GDALClose)(ds);
        Ok(NativeRasterInfo {
            driver_short_name,
            driver_long_name,
            width,
            height,
            band_count,
            bands,
            crs,
            extent,
            pixel_size,
        })
    };

    clear_thread_local_env(lib, &req.env);
    outcome
}


// ---------------------------------------------------------------------------
// GDAL utility discovery + generic raster band reader (for catalog raster tools)
// ---------------------------------------------------------------------------

/// Directory containing the loaded GDAL DLL (which also ships bundled GDAL CLI utilities).
pub fn gdal_bin_dir() -> Option<PathBuf> {
    find_gdal_dll(None).and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// Resolves a bundled GDAL CLI utility (e.g. `gdaldem`, `gdalwarp`) next to the GDAL DLL or on PATH.
pub fn gdal_tool_path(tool: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{tool}.exe") } else { tool.to_string() };
    if let Some(dir) = gdal_bin_dir() {
        let cand = dir.join(&exe);
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for part in std::env::split_paths(&path_var) {
            let cand = part.join(&exe);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Runs a bundled GDAL CLI utility with GDAL_DATA/PROJ_DATA configured, capturing stdout/stderr.
pub fn gdal_run_utility(tool: &str, args: &[String]) -> Result<String> {
    let exe = gdal_tool_path(tool)
        .ok_or_else(|| GisCoreError::GdalUnavailable(format!("GDAL utility '{tool}' not found")))?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(args);
    if let Some(dir) = exe.parent() {
        if let Some(root) = dir.parent() {
            if let Some(gdal_data) = [root.join("share").join("gdal"), root.join("data")]
                .into_iter()
                .find(|p| p.is_dir())
            {
                cmd.env("GDAL_DATA", &gdal_data);
            }
            if let Some(proj_data) = [root.join("share").join("proj"), root.join("proj")]
                .into_iter()
                .find(|p| p.is_dir())
            {
                cmd.env("PROJ_DATA", &proj_data);
                cmd.env("PROJ_LIB", &proj_data);
            }
        }
        if let Ok(path_var) = std::env::var("PATH") {
            let sep = if cfg!(windows) { ";" } else { ":" };
            cmd.env("PATH", format!("{}{}{}", dir.display(), sep, path_var));
        } else {
            cmd.env("PATH", dir);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd
        .output()
        .map_err(|e| GisCoreError::GdalError(format!("Failed to run {}: {e}", exe.display())))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        let msg = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit code {:?}", out.status.code())
        };
        return Err(GisCoreError::GdalError(format!("{tool} failed: {msg}")));
    }
    Ok(if stdout.is_empty() {
        stderr
    } else if stderr.is_empty() {
        stdout
    } else {
        format!("{stdout}\n{stderr}")
    })
}

#[derive(Debug, Clone)]
pub struct RasterBandArray {
    pub width: i32,
    pub height: i32,
    pub geotransform: [f64; 6],
    pub crs: Option<String>,
    pub nodata: Option<f64>,
    pub values: Vec<f64>,
}

/// Reads an entire raster band into a row-major `f64` buffer for local analysis.
/// Refuses rasters above `max_pixels` to keep memory bounded.
pub fn gdal_read_raster_band(path: &str, band_no: i32, max_pixels: u64) -> Result<RasterBandArray> {
    let lib = gdal(None)?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    let c_path = CString::new(path).map_err(|_| GisCoreError::InvalidArgument("Raster path contains NUL".into()))?;
    let outcome = unsafe {
        let ds = (lib.GDALOpenEx)(
            c_path.as_ptr(),
            GDAL_OF_RASTER | GDAL_OF_READONLY,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        if ds.is_null() {
            let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
            return Err(GisCoreError::GdalError(if err.is_empty() {
                format!("Unable to open raster dataset: {path}")
            } else {
                err
            }));
        }
        let width = (lib.GDALGetRasterXSize)(ds);
        let height = (lib.GDALGetRasterYSize)(ds);
        let band = (lib.GDALGetRasterBand)(ds, band_no);
        let mut gt = [0.0f64; 6];
        if band.is_null() || width <= 0 || height <= 0 {
            (lib.GDALClose)(ds);
            return Err(GisCoreError::GdalError("Invalid raster dimensions or band".into()));
        }
        if (width as u64) * (height as u64) > max_pixels {
            (lib.GDALClose)(ds);
            return Err(GisCoreError::GdalError(format!(
                "Raster {}x{} exceeds analysis limit {} pixels",
                width, height, max_pixels
            )));
        }
        let has_gt = (lib.GDALGetGeoTransform)(ds, gt.as_mut_ptr()) == 0;
        let srs = (lib.GDALGetSpatialRef)(ds);
        let crs = extract_crs(lib, srs);
        let mut has_nd: c_int = 0;
        let nd = (lib.GDALGetRasterNoDataValue)(band, &mut has_nd);
        let nodata = if has_nd != 0 && nd.is_finite() { Some(nd) } else { None };
        let count = (width as usize) * (height as usize);
        let mut buf = vec![0.0f64; count];
        let err = (lib.GDALRasterIO)(
            band,
            GF_READ,
            0,
            0,
            width,
            height,
            buf.as_mut_ptr() as *mut c_void,
            width,
            height,
            GDT_FLOAT64,
            0,
            0,
        );
        (lib.GDALClose)(ds);
        if err != 0 {
            return Err(GisCoreError::GdalError("GDALRasterIO read failed".into()));
        }
        Ok(RasterBandArray {
            width,
            height,
            geotransform: if has_gt { gt } else { [0.0, 1.0, 0.0, 0.0, 0.0, 1.0] },
            crs,
            nodata,
            values: buf,
        })
    };
    outcome
}

/// Transforms parallel `xs` / `ys` coordinate slices in-place from `source_crs`
/// (any OSR user input such as `"EPSG:32650"`, WKT, or PROJ string) to `target_epsg`
/// using `OAMS_TRADITIONAL_GIS_ORDER` (lon/x first, lat/y second).
pub fn gdal_transform_coords_to_epsg(
    source_crs: &str,
    target_epsg: i32,
    xs: &mut [f64],
    ys: &mut [f64],
    gdal_bin: Option<&str>,
) -> Result<()> {
    if xs.len() != ys.len() {
        return Err(GisCoreError::InvalidArgument(
            "Coordinate slice lengths do not match".into(),
        ));
    }
    if xs.is_empty() {
        return Ok(());
    }
    let lib = gdal(gdal_bin)?;
    let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
    let c_src = CString::new(source_crs.trim())
        .map_err(|_| GisCoreError::InvalidArgument("CRS string contains NUL".into()))?;

    unsafe {
        let src_srs = (lib.OSRNewSpatialReference)(ptr::null());
        let dst_srs = (lib.OSRNewSpatialReference)(ptr::null());
        if src_srs.is_null() || dst_srs.is_null() {
            if !src_srs.is_null() {
                (lib.OSRDestroySpatialReference)(src_srs);
            }
            if !dst_srs.is_null() {
                (lib.OSRDestroySpatialReference)(dst_srs);
            }
            return Err(GisCoreError::GdalError(
                "Failed to allocate OGRSpatialReference".into(),
            ));
        }

        let src_ok = (lib.OSRSetFromUserInput)(src_srs, c_src.as_ptr()) == 0;
        let dst_ok = (lib.OSRImportFromEPSG)(dst_srs, target_epsg) == 0;
        if !src_ok || !dst_ok {
            let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
            (lib.OSRDestroySpatialReference)(src_srs);
            (lib.OSRDestroySpatialReference)(dst_srs);
            return Err(GisCoreError::GdalError(if err.is_empty() {
                format!("Failed to parse CRS '{source_crs}' or target EPSG:{target_epsg}")
            } else {
                err
            }));
        }

        (lib.OSRSetAxisMappingStrategy)(src_srs, OAMS_TRADITIONAL_GIS_ORDER);
        (lib.OSRSetAxisMappingStrategy)(dst_srs, OAMS_TRADITIONAL_GIS_ORDER);

        let ct = (lib.OCTNewCoordinateTransformation)(src_srs, dst_srs);
        if ct.is_null() {
            let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
            (lib.OSRDestroySpatialReference)(src_srs);
            (lib.OSRDestroySpatialReference)(dst_srs);
            return Err(GisCoreError::GdalError(if err.is_empty() {
                format!("Failed to create coordinate transformation from '{source_crs}' to EPSG:{target_epsg}")
            } else {
                err
            }));
        }

        let count = c_int::try_from(xs.len()).map_err(|_| {
            (lib.OCTDestroyCoordinateTransformation)(ct);
            (lib.OSRDestroySpatialReference)(src_srs);
            (lib.OSRDestroySpatialReference)(dst_srs);
            GisCoreError::InvalidArgument("Too many coordinates in single transform batch".into())
        })?;

        let ok = (lib.OCTTransform)(ct, count, xs.as_mut_ptr(), ys.as_mut_ptr(), ptr::null_mut());
        (lib.OCTDestroyCoordinateTransformation)(ct);
        (lib.OSRDestroySpatialReference)(src_srs);
        (lib.OSRDestroySpatialReference)(dst_srs);

        if ok == 0 {
            let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
            return Err(GisCoreError::GdalError(if err.is_empty() {
                format!("OCTTransform failed from '{source_crs}' to EPSG:{target_epsg}")
            } else {
                err
            }));
        }
    }

    Ok(())
}

/// Streaming GeoTIFF writer backed by GDAL `GTiff` driver with `GDAL_CACHEMAX=64`,
/// `TILED=YES`, `512x512` blocks, `BIGTIFF=IF_SAFER`, and per-band `GDALFlushCache`.
pub struct GdalGeoTiffWriter {
    lib: &'static GdalLibrary,
    ds: GDALDatasetH,
    width: i32,
    height: i32,
    bands: i32,
}

unsafe impl Send for GdalGeoTiffWriter {}

impl GdalGeoTiffWriter {
    pub fn create(
        path: &str,
        width: i32,
        height: i32,
        bands: i32,
        compression: &str,
        mut geotransform: [f64; 6],
        epsg: i32,
        gdal_bin: Option<&str>,
    ) -> Result<Self> {
        if width <= 0 || height <= 0 || (bands != 3 && bands != 4) {
            return Err(GisCoreError::InvalidArgument(
                "Invalid GeoTIFF dimensions or band count".into(),
            ));
        }
        let lib = gdal(gdal_bin)?;
        let _guard = GDAL_CONFIG_LOCK.lock().unwrap();

        let c_cache_key = CString::new("GDAL_CACHEMAX").unwrap();
        let c_cache_val = CString::new("64").unwrap();
        unsafe { (lib.CPLSetThreadLocalConfigOption)(c_cache_key.as_ptr(), c_cache_val.as_ptr()) };

        let c_drv = CString::new("GTiff").unwrap();
        let c_path = CString::new(path)
            .map_err(|_| GisCoreError::InvalidArgument("Output path contains NUL".into()))?;

        let mut opts = vec![
            CString::new("TILED=YES").unwrap(),
            CString::new("BLOCKXSIZE=512").unwrap(),
            CString::new("BLOCKYSIZE=512").unwrap(),
            CString::new(format!("COMPRESS={compression}")).unwrap(),
            CString::new("BIGTIFF=IF_SAFER").unwrap(),
        ];
        if bands == 4 {
            opts.push(CString::new("ALPHA=YES").unwrap());
        }
        let mut opt_ptrs: Vec<*const c_char> = opts.iter().map(|s| s.as_ptr()).collect();
        opt_ptrs.push(ptr::null());

        unsafe {
            let drv = (lib.GDALGetDriverByName)(c_drv.as_ptr());
            if drv.is_null() {
                return Err(GisCoreError::GdalError(
                    "GDAL GTiff driver is not available".into(),
                ));
            }
            let ds = (lib.GDALCreate)(
                drv,
                c_path.as_ptr(),
                width,
                height,
                bands,
                GDT_BYTE,
                opt_ptrs.as_ptr(),
            );
            if ds.is_null() {
                let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
                return Err(GisCoreError::GdalError(if err.is_empty() {
                    format!("GDALCreate(GTiff) failed for {path}")
                } else {
                    err
                }));
            }

            if (lib.GDALSetGeoTransform)(ds, geotransform.as_mut_ptr()) != 0 {
                let err = cstr_to_string((lib.CPLGetLastErrorMsg)());
                (lib.GDALClose)(ds);
                return Err(GisCoreError::GdalError(format!(
                    "GDALSetGeoTransform failed: {err}"
                )));
            }

            let srs = (lib.OSRNewSpatialReference)(ptr::null());
            if !srs.is_null() {
                if (lib.OSRImportFromEPSG)(srs, epsg) == 0 {
                    let mut wkt_ptr: *mut c_char = ptr::null_mut();
                    if (lib.OSRExportToWkt)(srs, &mut wkt_ptr) == 0 && !wkt_ptr.is_null() {
                        let _ = (lib.GDALSetProjection)(ds, wkt_ptr);
                        (lib.VSIFree)(wkt_ptr as *mut c_void);
                    }
                }
                (lib.OSRDestroySpatialReference)(srs);
            }

            Ok(Self {
                lib,
                ds,
                width,
                height,
                bands,
            })
        }
    }

    pub fn write_band(&mut self, y_offset: i32, band_rows: i32, interleaved_bytes: &[u8]) -> Result<()> {
        if self.ds.is_null() {
            return Err(GisCoreError::GdalError("GeoTIFF dataset already closed".into()));
        }
        let expected = (self.width as usize) * (band_rows as usize) * (self.bands as usize);
        if interleaved_bytes.len() < expected || y_offset < 0 || y_offset + band_rows > self.height {
            return Err(GisCoreError::InvalidArgument(
                "Invalid GeoTIFF band slice or y_offset".into(),
            ));
        }

        let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
        let c_cache_key = CString::new("GDAL_CACHEMAX").unwrap();
        let c_cache_val = CString::new("64").unwrap();
        unsafe {
            (self.lib.CPLSetThreadLocalConfigOption)(c_cache_key.as_ptr(), c_cache_val.as_ptr());
            let pixel_space = self.bands;
            let line_space = self.width * self.bands;
            for b in 0..self.bands {
                let band_h = (self.lib.GDALGetRasterBand)(self.ds, b + 1);
                if band_h.is_null() {
                    return Err(GisCoreError::GdalError("Null GDAL raster band".into()));
                }
                let ptr = interleaved_bytes.as_ptr().add(b as usize) as *mut c_void;
                let rc = (self.lib.GDALRasterIO)(
                    band_h,
                    GF_WRITE,
                    0,
                    y_offset,
                    self.width,
                    band_rows,
                    ptr,
                    self.width,
                    band_rows,
                    GDT_BYTE,
                    pixel_space,
                    line_space,
                );
                if rc != 0 {
                    let err = cstr_to_string((self.lib.CPLGetLastErrorMsg)());
                    return Err(GisCoreError::GdalError(format!(
                        "GDALRasterIO(GF_WRITE) failed: {err}"
                    )));
                }
            }
            let _ = (self.lib.GDALFlushCache)(self.ds);
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        if !self.ds.is_null() {
            let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
            unsafe {
                let _ = (self.lib.GDALFlushCache)(self.ds);
                (self.lib.GDALClose)(self.ds);
            }
            self.ds = ptr::null_mut();
        }
        Ok(())
    }
}

impl Drop for GdalGeoTiffWriter {
    fn drop(&mut self) {
        if !self.ds.is_null() {
            let _guard = GDAL_CONFIG_LOCK.lock().unwrap();
            unsafe {
                (self.lib.GDALClose)(self.ds);
            }
            self.ds = ptr::null_mut();
        }
    }
}
