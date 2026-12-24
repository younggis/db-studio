//! High-performance native GIS core for DB Studio.
//!
//! Architecture:
//! - Pure Rust + `std::thread::scope` multi-core parallelization for CPU-bound hot paths
//!   (China CRS coordinate shifts, DBF/text encoding detection & UTF-8 tail repair,
//!   flat STR-tree spatial index).
//! - Dynamic in-process FFI (`libloading`) to the bundled GDAL (`gdal312.dll` /
//!   `libgdal.so`) and GEOS (`geos_c.dll` / `libgeos_c.so`) shared libraries.
//! - Designed for both Modern Windows (10/11 / Server 2016+) and Legacy
//!   Windows Server 2012 R2 (NT 6.2/6.3), as well as Linux/Docker.

pub mod china_crs;
pub mod encoding;
pub mod encoding_diag;
pub mod export;
pub mod gdal_ffi;
pub mod georef;
pub mod geos_ffi;
pub mod layer_edit;
pub mod parallel;
pub mod snapping;
pub mod spatial_ops;
pub mod strtree;
pub mod wkb;

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum GisCoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("GDAL library unavailable: {0}")]
    GdalUnavailable(String),
    #[error("GEOS library unavailable: {0}")]
    GeosUnavailable(String),
    #[error("GDAL operation failed: {0}")]
    GdalError(String),
    #[error("GEOS operation failed: {0}")]
    GeosError(String),
    #[error("Invalid argument: {0}")]
    InvalidArgument(String),
    #[error("Encoding blocked: {}", .0.message)]
    EncodingBlocked(encoding::EncodingIssue),
    #[error("Operation cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, GisCoreError>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub rust_edition: &'static str,
    pub rayon_threads: usize,
    pub platform: &'static str,
    pub arch: &'static str,
}

pub fn engine_info() -> EngineInfo {
    EngineInfo {
        name: "dbstudio-gis-core",
        version: env!("CARGO_PKG_VERSION"),
        rust_edition: "2021",
        rayon_threads: parallel::worker_count(),
        platform: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_info_reports_valid_metadata() {
        let info = engine_info();
        assert_eq!(info.name, "dbstudio-gis-core");
        assert!(info.rayon_threads >= 1);
    }
}
