//! #6 Cartography & High-Res Map Export tool specs aligned with
//! `crates/map-export/src/spec.rs` (`PrintJobSpec`).
//!
//! Enables AI agents to auto-style spatial layers from `SpatialManifest`
//! metadata, build `PrintJobSpec` JSON payloads for headless QA previews or
//! publication-ready PNG/PDF/SVG exports, and apply multi-turn visual
//! refinements.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness::SpatialManifest;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationMethod {
    SingleSymbol,
    Quantile,
    EqualInterval,
    UniqueValues,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BasemapPreset {
    OsmLight,
    CartoDark,
    SatelliteHybrid,
    None,
}

impl BasemapPreset {
    pub fn tile_url(self) -> Option<&'static str> {
        match self {
            BasemapPreset::OsmLight => Some("https://tile.openstreetmap.org/{z}/{x}/{y}.png"),
            BasemapPreset::CartoDark => Some("https://a.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png"),
            BasemapPreset::SatelliteHybrid => Some("https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}"),
            BasemapPreset::None => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoStyleSpec {
    pub handle_id: String,
    pub method: ClassificationMethod,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_name: Option<String>,
    pub palette: Vec<String>,
    pub fill_opacity: f64,
    pub stroke_color: String,
    pub stroke_width: f64,
    pub legend_title: String,
}

pub fn palette_for_ramp(ramp: &str) -> Vec<String> {
    match ramp.trim().to_ascii_lowercase().as_str() {
        "blues" => vec!["#eff3ff", "#bdd7e7", "#6baed6", "#3182bd", "#08519c"],
        "ylorrd" | "heat" => vec!["#ffffb2", "#fecc5c", "#fd8d3c", "#f03b20", "#bd0026"],
        "rdylgn" | "suitability" => vec!["#d7191c", "#fdae61", "#ffffbf", "#a6d96a", "#1a9641"],
        "viridis" | _ => vec!["#440154", "#3b528b", "#21918c", "#5ec962", "#fde725"],
    }
    .into_iter()
    .map(String::from)
    .collect()
}

/// Automatically derives a clean cartographic style from a `SpatialManifest`.
pub fn build_auto_style(
    manifest: &SpatialManifest,
    field_name: Option<&str>,
    ramp: &str,
) -> AutoStyleSpec {
    let chosen_field = field_name.map(String::from).or_else(|| {
        manifest
            .fields
            .iter()
            .find(|f| {
                let dt = f.data_type.to_ascii_lowercase();
                dt.contains("int") || dt.contains("real") || dt.contains("float") || dt.contains("double") || dt.contains("num")
            })
            .map(|f| f.name.clone())
    });

    let method = if chosen_field.is_some() {
        ClassificationMethod::Quantile
    } else {
        ClassificationMethod::SingleSymbol
    };

    let geom_upper = manifest
        .geometry_type
        .as_deref()
        .unwrap_or("POLYGON")
        .to_ascii_uppercase();
    let (fill_opacity, stroke_width) = if geom_upper.contains("LINE") {
        (0.0, 2.2)
    } else if geom_upper.contains("POINT") {
        (0.85, 1.2)
    } else {
        (0.62, 1.0)
    };

    AutoStyleSpec {
        handle_id: manifest.handle_id.clone(),
        method,
        field_name: chosen_field.clone(),
        palette: palette_for_ramp(ramp),
        fill_opacity,
        stroke_color: "#1f2937".into(),
        stroke_width,
        legend_title: chosen_field.unwrap_or_else(|| manifest.display_name.clone()),
    }
}

/// Builds a `PrintJobSpec`-compatible JSON payload directly consumable by
/// `crates/map-export`.
pub fn build_print_job_spec_json(
    title: &str,
    subtitle: &str,
    bbox: [f64; 4],
    extent_crs: &str,
    styles: &[AutoStyleSpec],
    dpi: u32,
    format: &str,
    basemap: BasemapPreset,
    output_path: &str,
) -> Value {
    let clamped_dpi = dpi.clamp(72, 600);
    let layers: Vec<Value> = styles
        .iter()
        .map(|s| {
            json!({
                "id": s.handle_id,
                "name": s.legend_title,
                "visible": true,
                "style": {
                    "method": s.method,
                    "fieldName": s.field_name,
                    "palette": s.palette,
                    "fillColor": s.palette.last().cloned().unwrap_or_else(|| "#2563eb".into()),
                    "fillOpacity": s.fill_opacity,
                    "strokeColor": s.stroke_color,
                    "strokeWidth": s.stroke_width,
                }
            })
        })
        .collect();

    json!({
        "version": 1,
        "title": title,
        "subtitle": subtitle,
        "extent": {
            "mode": "bbox",
            "crs": if extent_crs.contains("3857") { "EPSG:3857" } else { "EPSG:4326" },
            "bbox": bbox,
        },
        "page": {
            "preset": "A4",
            "orientation": "landscape",
            "dpi": clamped_dpi,
        },
        "output": {
            "format": format.to_ascii_lowercase(),
            "path": output_path,
        },
        "basemap": {
            "enabled": basemap != BasemapPreset::None,
            "urlTemplate": basemap.tile_url(),
            "opacity": 0.9,
        },
        "layers": layers,
        "layout": {
            "showTitle": !title.trim().is_empty(),
            "showLegend": true,
            "showScaleBar": true,
            "showNorthArrow": true,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ManifestCrs, ManifestField};

    #[test]
    fn builds_valid_print_job_spec_with_auto_style() {
        let manifest = SpatialManifest {
            handle_id: "T2".into(),
            display_name: "suitability.gpkg".into(),
            source_kind: "temp_layer".into(),
            crs: ManifestCrs { epsg: Some(4326), code: Some("EPSG:4326".into()), unit: "degree".into() },
            bbox: Some([116.2, 39.8, 116.5, 40.0]),
            geometry_type: Some("Polygon".into()),
            feature_count: Some(150),
            invalid_geometry_count: None,
            null_geometry_count: None,
            encoding: None,
            fields: vec![ManifestField { name: "score".into(), data_type: "Real".into(), null_rate: 0.0 }],
            cross_layer_warnings: vec![],
        };
        let style = build_auto_style(&manifest, None, "suitability");
        assert_eq!(style.method, ClassificationMethod::Quantile);
        assert_eq!(style.field_name.as_deref(), Some("score"));

        let spec = build_print_job_spec_json(
            "选址适宜性评价专题图",
            "Spatial Harness 自动成图",
            [116.2, 39.8, 116.5, 40.0],
            "EPSG:4326",
            &[style],
            300,
            "png",
            BasemapPreset::CartoDark,
            "/tmp/suitability_300dpi.png",
        );
        assert_eq!(spec["page"]["dpi"], 300);
        assert_eq!(spec["layout"]["showLegend"], true);
        assert_eq!(spec["layers"].as_array().unwrap().len(), 1);
    }
}
