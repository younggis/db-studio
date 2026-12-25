//! Dynamic in-process GEOS C API loader (`geos_c.dll` / `libgeos_c.so`).
//!
//! Uses the thread-safe reentrant `_r` API (`GEOSContextHandle_t`), enabling
//! multi-core parallel geometry operations (`buffer`, `simplify`, `centroid`,
//! `convex_hull`, `make_valid`, `is_valid`, spatial predicates) directly on
//! WKB buffers without temporary GeoPackage staging!

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_int, c_uchar, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::{GisCoreError, Result};

pub type GEOSContextHandle_t = *mut c_void;
pub type GEOSGeometry = *mut c_void;

pub struct GeosLibrary {
    _lib: libloading::Library,
    pub dll_path: PathBuf,
    pub GEOS_init_r: unsafe extern "C" fn() -> GEOSContextHandle_t,
    pub GEOS_finish_r: unsafe extern "C" fn(GEOSContextHandle_t),
    pub GEOSFree_r: unsafe extern "C" fn(GEOSContextHandle_t, *mut c_void),
    pub GEOSGeom_destroy_r: unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry),
    pub GEOSGeomFromWKB_buf_r:
        unsafe extern "C" fn(GEOSContextHandle_t, *const c_uchar, usize) -> GEOSGeometry,
    pub GEOSGeomToWKB_buf_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, *mut usize) -> *mut c_uchar,
    pub GEOSBuffer_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, f64, c_int) -> GEOSGeometry,
    pub GEOSBufferWithStyle_r: unsafe extern "C" fn(
        GEOSContextHandle_t,
        GEOSGeometry,
        f64,
        c_int,
        c_int,
        c_int,
        f64,
    ) -> GEOSGeometry,
    pub GEOSGetCentroid_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry) -> GEOSGeometry,
    pub GEOSConvexHull_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry) -> GEOSGeometry,
    pub GEOSTopologyPreserveSimplify_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, f64) -> GEOSGeometry,
    pub GEOSSimplify_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, f64) -> GEOSGeometry,
    pub GEOSMakeValid_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry) -> GEOSGeometry,
    pub GEOSisValid_r: unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry) -> c_char,
    pub GEOSisValidReason_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry) -> *mut c_char,
    pub GEOSIntersects_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> c_char,
    pub GEOSContains_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> c_char,
    pub GEOSWithin_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> c_char,
    pub GEOSTouches_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> c_char,
    pub GEOSCrosses_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> c_char,
    pub GEOSOverlaps_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> c_char,
    pub GEOSIntersection_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> GEOSGeometry,
    pub GEOSDifference_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry) -> GEOSGeometry,
    pub GEOSDistance_r:
        unsafe extern "C" fn(GEOSContextHandle_t, GEOSGeometry, GEOSGeometry, *mut f64) -> c_int,
}

unsafe impl Send for GeosLibrary {}
unsafe impl Sync for GeosLibrary {}

static GEOS_INSTANCE: OnceLock<std::result::Result<GeosLibrary, String>> = OnceLock::new();

fn push_bundled_geos_candidates(dirs: &mut Vec<PathBuf>, base: &Path) {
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

fn find_geos_dll(gdal_bin: Option<&str>) -> Option<PathBuf> {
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
            push_bundled_geos_candidates(&mut dirs, exe_dir);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_bundled_geos_candidates(&mut dirs, &cwd);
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
            let candidate = dir.join("geos_c.dll");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        #[cfg(target_os = "linux")]
        {
            for name in ["libgeos_c.so", "libgeos_c.so.1"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let candidate = dir.join("libgeos_c.dylib");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        for sys in [
            "/usr/lib/x86_64-linux-gnu/libgeos_c.so.1",
            "/usr/lib/libgeos_c.so.1",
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
            .map_err(|e| format!("Missing GEOS symbol {}: {e}", $name))?
    }};
}

pub fn geos(gdal_bin: Option<&str>) -> Result<&'static GeosLibrary> {
    let res = GEOS_INSTANCE.get_or_init(|| {
        let dll_path = find_geos_dll(gdal_bin)
            .ok_or_else(|| "Could not locate geos_c.dll / libgeos_c.so".to_string())?;
        unsafe {
            let lib = load_library(&dll_path)?;
            Ok(GeosLibrary {
                GEOS_init_r: sym!(lib, "GEOS_init_r"),
                GEOS_finish_r: sym!(lib, "GEOS_finish_r"),
                GEOSFree_r: sym!(lib, "GEOSFree_r"),
                GEOSGeom_destroy_r: sym!(lib, "GEOSGeom_destroy_r"),
                GEOSGeomFromWKB_buf_r: sym!(lib, "GEOSGeomFromWKB_buf_r"),
                GEOSGeomToWKB_buf_r: sym!(lib, "GEOSGeomToWKB_buf_r"),
                GEOSBuffer_r: sym!(lib, "GEOSBuffer_r"),
                GEOSBufferWithStyle_r: sym!(lib, "GEOSBufferWithStyle_r"),
                GEOSGetCentroid_r: sym!(lib, "GEOSGetCentroid_r"),
                GEOSConvexHull_r: sym!(lib, "GEOSConvexHull_r"),
                GEOSTopologyPreserveSimplify_r: sym!(lib, "GEOSTopologyPreserveSimplify_r"),
                GEOSSimplify_r: sym!(lib, "GEOSSimplify_r"),
                GEOSMakeValid_r: sym!(lib, "GEOSMakeValid_r"),
                GEOSisValid_r: sym!(lib, "GEOSisValid_r"),
                GEOSisValidReason_r: sym!(lib, "GEOSisValidReason_r"),
                GEOSIntersects_r: sym!(lib, "GEOSIntersects_r"),
                GEOSContains_r: sym!(lib, "GEOSContains_r"),
                GEOSWithin_r: sym!(lib, "GEOSWithin_r"),
                GEOSTouches_r: sym!(lib, "GEOSTouches_r"),
                GEOSCrosses_r: sym!(lib, "GEOSCrosses_r"),
                GEOSOverlaps_r: sym!(lib, "GEOSOverlaps_r"),
                GEOSIntersection_r: sym!(lib, "GEOSIntersection_r"),
                GEOSDifference_r: sym!(lib, "GEOSDifference_r"),
                GEOSDistance_r: sym!(lib, "GEOSDistance_r"),
                _lib: lib,
                dll_path,
            })
        }
    });
    res.as_ref()
        .map_err(|msg| GisCoreError::GeosUnavailable(msg.clone()))
}

/// RAII thread-local GEOS reentrant context handle.
pub struct GeosCtx<'a> {
    pub lib: &'a GeosLibrary,
    pub handle: GEOSContextHandle_t,
}

impl<'a> GeosCtx<'a> {
    pub fn new(lib: &'a GeosLibrary) -> Result<Self> {
        let handle = unsafe { (lib.GEOS_init_r)() };
        if handle.is_null() {
            return Err(GisCoreError::GeosError("GEOS_init_r returned null".into()));
        }
        Ok(Self { lib, handle })
    }

    pub fn from_wkb(&self, wkb: &[u8]) -> Result<GEOSGeometry> {
        let g = unsafe { (self.lib.GEOSGeomFromWKB_buf_r)(self.handle, wkb.as_ptr(), wkb.len()) };
        if g.is_null() {
            return Err(GisCoreError::GeosError("Failed to parse WKB in GEOS".into()));
        }
        Ok(g)
    }

    pub fn to_wkb(&self, geom: GEOSGeometry) -> Result<Vec<u8>> {
        let mut size: usize = 0;
        let ptr = unsafe { (self.lib.GEOSGeomToWKB_buf_r)(self.handle, geom, &mut size) };
        if ptr.is_null() || size == 0 {
            return Err(GisCoreError::GeosError("Failed to export WKB from GEOS".into()));
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, size) };
        let out = slice.to_vec();
        unsafe { (self.lib.GEOSFree_r)(self.handle, ptr as *mut c_void) };
        Ok(out)
    }

    pub fn destroy(&self, geom: GEOSGeometry) {
        if !geom.is_null() {
            unsafe { (self.lib.GEOSGeom_destroy_r)(self.handle, geom) };
        }
    }

    pub fn is_valid_reason(&self, geom: GEOSGeometry) -> Option<String> {
        let valid = unsafe { (self.lib.GEOSisValid_r)(self.handle, geom) };
        if valid == 1 {
            return None;
        }
        let ptr = unsafe { (self.lib.GEOSisValidReason_r)(self.handle, geom) };
        if ptr.is_null() {
            return Some("Invalid geometry".to_string());
        }
        let reason = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { (self.lib.GEOSFree_r)(self.handle, ptr as *mut c_void) };
        Some(reason)
    }
}

impl Drop for GeosCtx<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.lib.GEOS_finish_r)(self.handle) };
        }
    }
}
