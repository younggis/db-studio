use crate::spec::{
    ExtentCrs, ExtentMode, PrintExtentSpec, PrintJobSpec, ZoomMode, TILE_SIZE_PX, TITLE_RESERVE_MM,
    WEB_MERCATOR_HALF_WORLD, WEB_MERCATOR_MAX_LAT, WEB_MERCATOR_WORLD_SIZE,
};
use crate::MapExportError;
use gis_core::china_crs::{transform_china_coordinate, ChinaCrsKind};

#[inline]
pub fn mm_to_px_f64(mm: f64, dpi: u32) -> f64 {
    (mm / 25.4) * (dpi as f64)
}

#[inline]
pub fn mm_to_px_round(mm: f64, dpi: u32) -> u32 {
    mm_to_px_f64(mm, dpi).round().max(0.0) as u32
}

#[inline]
pub fn pt_to_px_f64(pt: f64, dpi: u32) -> f64 {
    (pt / 72.0) * (dpi as f64)
}

#[inline]
pub fn lon_lat_to_mercator(lon: f64, lat: f64) -> (f64, f64) {
    let clamped_lat = lat.clamp(-WEB_MERCATOR_MAX_LAT, WEB_MERCATOR_MAX_LAT);
    let x = lon * WEB_MERCATOR_HALF_WORLD / 180.0;
    let rad = clamped_lat.to_radians();
    let y = ((rad * 0.5 + std::f64::consts::FRAC_PI_4).tan().ln())
        * (WEB_MERCATOR_HALF_WORLD / std::f64::consts::PI);
    (
        x.clamp(-WEB_MERCATOR_HALF_WORLD, WEB_MERCATOR_HALF_WORLD),
        y.clamp(-WEB_MERCATOR_HALF_WORLD, WEB_MERCATOR_HALF_WORLD),
    )
}

#[inline]
pub fn mercator_to_lon_lat(mx: f64, my: f64) -> (f64, f64) {
    let lon = (mx / WEB_MERCATOR_HALF_WORLD) * 180.0;
    let y_rad = (my / WEB_MERCATOR_HALF_WORLD) * std::f64::consts::PI;
    let lat = (2.0 * y_rad.exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
    (lon, lat)
}

#[derive(Debug, Clone, Copy)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct TileGrid {
    pub zoom: u8,
    pub x_min: u32,
    pub x_max: u32,
    pub y_min: u32,
    pub y_max: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
    pub tiles_total: u64,
}

#[derive(Debug, Clone)]
pub struct CanvasGeometry {
    pub width_px: u32,
    pub height_px: u32,
    pub margin_px: u32,
    pub title_reserve_px: u32,
    pub map_rect: PixelRect,
    pub fitted_extent_3857: [f64; 4],
    pub fitted_bbox_4326: [f64; 4],
    pub meters_per_px: f64,
    pub ideal_zoom: Option<f64>,
    pub resolved_zoom: Option<u8>,
    pub lat_clamped: bool,
    pub zoom_clamped: bool,
    pub tile_grid: Option<TileGrid>,
}

pub fn compute_raw_extent_3857(
    extent: &PrintExtentSpec,
    width_mm: f64,
    height_mm: f64,
) -> Option<([f64; 4], bool)> {
    match extent.mode {
        ExtentMode::Bbox => {
            let min_x = extent.min_x?;
            let min_y = extent.min_y?;
            let max_x = extent.max_x?;
            let max_y = extent.max_y?;
            if !min_x.is_finite()
                || !min_y.is_finite()
                || !max_x.is_finite()
                || !max_y.is_finite()
                || min_x >= max_x
                || min_y >= max_y
            {
                return None;
            }
            match extent.crs {
                ExtentCrs::Epsg4326 => {
                    let lat_clamped =
                        min_y < -WEB_MERCATOR_MAX_LAT || max_y > WEB_MERCATOR_MAX_LAT;
                    let (mx0, my0) = lon_lat_to_mercator(min_x, min_y);
                    let (mx1, my1) = lon_lat_to_mercator(max_x, max_y);
                    Some(([mx0.min(mx1), my0.min(my1), mx0.max(mx1), my0.max(my1)], lat_clamped))
                }
                ExtentCrs::Epsg3857 => Some(([min_x, min_y, max_x, max_y], false)),
            }
        }
        ExtentMode::CenterScale => {
            let center_lon = extent.center_lon?;
            let center_lat = extent.center_lat?;
            let scale = extent.scale_denominator?;
            if !center_lon.is_finite()
                || !center_lat.is_finite()
                || !scale.is_finite()
                || scale <= 0.0
                || !width_mm.is_finite()
                || !height_mm.is_finite()
                || width_mm <= 0.0
                || height_mm <= 0.0
            {
                return None;
            }
            let lat_clamped = center_lat.abs() > WEB_MERCATOR_MAX_LAT;
            let clamped_lat = center_lat.clamp(-WEB_MERCATOR_MAX_LAT, WEB_MERCATOR_MAX_LAT);
            let (cx, cy) = lon_lat_to_mercator(center_lon, clamped_lat);
            let ground_w = (width_mm / 1000.0) * scale;
            let ground_h = (height_mm / 1000.0) * scale;
            let cos_lat = clamped_lat.to_radians().cos().max(1e-6);
            let half_mx = (ground_w * 0.5) / cos_lat;
            let half_my = (ground_h * 0.5) / cos_lat;
            Some(([cx - half_mx, cy - half_my, cx + half_mx, cy + half_my], lat_clamped))
        }
    }
}

pub fn compute_tile_grid(fitted_extent_3857: [f64; 4], zoom: u8) -> TileGrid {
    let z = zoom.min(22);
    let n = 1u64 << z;
    let h = WEB_MERCATOR_HALF_WORLD;
    let tile_span = WEB_MERCATOR_WORLD_SIZE / (n as f64);
    let eps = 1e-9 * tile_span;

    let min_mx = fitted_extent_3857[0].clamp(-h, h);
    let min_my = fitted_extent_3857[1].clamp(-h, h);
    let max_mx = fitted_extent_3857[2].clamp(-h, h);
    let max_my = fitted_extent_3857[3].clamp(-h, h);

    let x_min = (((min_mx + h) / tile_span).floor()).clamp(0.0, (n - 1) as f64) as u32;
    let x_max =
        (((max_mx - eps + h) / tile_span).floor()).clamp(x_min as f64, (n - 1) as f64) as u32;
    let y_min = (((h - max_my) / tile_span).floor()).clamp(0.0, (n - 1) as f64) as u32;
    let y_max =
        (((h - min_my - eps) / tile_span).floor()).clamp(y_min as f64, (n - 1) as f64) as u32;

    let tiles_x = x_max - x_min + 1;
    let tiles_y = y_max - y_min + 1;
    let tiles_total = (tiles_x as u64) * (tiles_y as u64);

    TileGrid {
        zoom: z,
        x_min,
        x_max,
        y_min,
        y_max,
        tiles_x,
        tiles_y,
        tiles_total,
    }
}

pub fn compute_canvas_geometry(spec: &PrintJobSpec) -> Option<CanvasGeometry> {
    if !spec.page.width_mm.is_finite()
        || !spec.page.height_mm.is_finite()
        || !spec.page.margin_mm.is_finite()
        || spec.page.width_mm <= 0.0
        || spec.page.height_mm <= 0.0
        || spec.page.dpi == 0
    {
        return None;
    }

    let width_px = mm_to_px_round(spec.page.width_mm, spec.page.dpi);
    let height_px = mm_to_px_round(spec.page.height_mm, spec.page.dpi);
    let margin_px = mm_to_px_round(spec.page.margin_mm, spec.page.dpi);
    let title_reserve_px = if spec.has_visible_title() {
        mm_to_px_round(TITLE_RESERVE_MM, spec.page.dpi)
    } else {
        0
    };

    let map_w = width_px.saturating_sub(margin_px.saturating_mul(2)).max(1);
    let map_h = height_px
        .saturating_sub(margin_px.saturating_mul(2))
        .saturating_sub(title_reserve_px)
        .max(1);

    let map_rect = PixelRect {
        x: margin_px,
        y: margin_px.saturating_add(title_reserve_px),
        w: map_w,
        h: map_h,
    };

    let (raw_ext, lat_clamped) =
        compute_raw_extent_3857(&spec.extent, spec.page.width_mm, spec.page.height_mm)?;

    let dx = (raw_ext[2] - raw_ext[0]).max(1.0);
    let dy = (raw_ext[3] - raw_ext[1]).max(1.0);
    let meters_per_px = (dx / (map_w as f64)).max(dy / (map_h as f64));

    let cx = 0.5 * (raw_ext[0] + raw_ext[2]);
    let cy = 0.5 * (raw_ext[1] + raw_ext[3]);
    let fit_half_x = 0.5 * (map_w as f64) * meters_per_px;
    let fit_half_y = 0.5 * (map_h as f64) * meters_per_px;

    let fitted_extent_3857 = [
        cx - fit_half_x,
        cy - fit_half_y,
        cx + fit_half_x,
        cy + fit_half_y,
    ];

    let h = WEB_MERCATOR_HALF_WORLD;
    let (lon0, lat0) = mercator_to_lon_lat(
        fitted_extent_3857[0].clamp(-h, h),
        fitted_extent_3857[1].clamp(-h, h),
    );
    let (lon1, lat1) = mercator_to_lon_lat(
        fitted_extent_3857[2].clamp(-h, h),
        fitted_extent_3857[3].clamp(-h, h),
    );
    let fitted_bbox_4326 = [lon0, lat0, lon1, lat1];

    let ideal_z = (WEB_MERCATOR_WORLD_SIZE / (TILE_SIZE_PX * meters_per_px)).log2();

    let (ideal_zoom, resolved_zoom, zoom_clamped, tile_grid) = if spec.basemap.is_enabled() {
        let min_z = spec.basemap.min_zoom.min(22);
        let max_z = spec.basemap.max_zoom.min(22);
        let (resolved, clamped) = match spec.basemap.zoom_mode {
            ZoomMode::Auto => {
                let raw = (ideal_z - 0.25).ceil();
                let lo = min_z.min(max_z) as f64;
                let hi = max_z.max(min_z) as f64;
                let clamped = raw < lo || raw > hi;
                let z = raw.clamp(lo, hi) as u8;
                (Some(z), clamped)
            }
            ZoomMode::Fixed => match spec.basemap.fixed_zoom {
                Some(z) if z <= 22 => (Some(z), false),
                _ => (None, false),
            },
        };
        let grid = resolved.map(|z| compute_tile_grid(fitted_extent_3857, z));
        (Some(ideal_z), resolved, clamped, grid)
    } else {
        (Some(ideal_z), None, false, None)
    };

    Some(CanvasGeometry {
        width_px,
        height_px,
        margin_px,
        title_reserve_px,
        map_rect,
        fitted_extent_3857,
        fitted_bbox_4326,
        meters_per_px,
        ideal_zoom,
        resolved_zoom,
        lat_clamped,
        zoom_clamped,
        tile_grid,
    })
}

#[derive(Debug, Clone)]
pub enum CrsTransformKind {
    Wgs84To3857,
    Identity3857,
    ChinaTo3857(ChinaCrsKind),
    GdalTo3857(String),
}

pub struct CrsTransformer {
    kind: CrsTransformKind,
    gdal_bin: Option<String>,
}

impl CrsTransformer {
    pub fn from_source_crs(source_crs: Option<&str>, gdal_bin: Option<&str>) -> Self {
        let kind = classify_crs(source_crs);
        Self {
            kind,
            gdal_bin: gdal_bin.map(ToOwned::to_owned),
        }
    }

    pub fn is_fast_rust_path(&self) -> bool {
        !matches!(self.kind, CrsTransformKind::GdalTo3857(_))
    }

    pub fn transform_coords(
        &self,
        xs: &mut [f64],
        ys: &mut [f64],
    ) -> Result<(), MapExportError> {
        if xs.len() != ys.len() {
            return Err(MapExportError::Gis(
                "Coordinate slice lengths do not match".to_string(),
            ));
        }
        match &self.kind {
            CrsTransformKind::Identity3857 => Ok(()),
            CrsTransformKind::Wgs84To3857 => {
                for (x, y) in xs.iter_mut().zip(ys.iter_mut()) {
                    let (mx, my) = lon_lat_to_mercator(*x, *y);
                    *x = mx;
                    *y = my;
                }
                Ok(())
            }
            CrsTransformKind::ChinaTo3857(from) => {
                for (x, y) in xs.iter_mut().zip(ys.iter_mut()) {
                    let (lon, lat) = transform_china_coordinate(*x, *y, *from, ChinaCrsKind::WGS84);
                    let (mx, my) = lon_lat_to_mercator(lon, lat);
                    *x = mx;
                    *y = my;
                }
                Ok(())
            }
            CrsTransformKind::GdalTo3857(crs_str) => {
                gis_core::gdal_ffi::gdal_transform_coords_to_epsg(
                    crs_str,
                    3857,
                    xs,
                    ys,
                    self.gdal_bin.as_deref(),
                )?;
                Ok(())
            }
        }
    }
}

pub fn classify_crs(source_crs: Option<&str>) -> CrsTransformKind {
    let Some(raw) = source_crs.map(str::trim).filter(|s| !s.is_empty()) else {
        return CrsTransformKind::Wgs84To3857;
    };
    let upper = raw.to_ascii_uppercase();
    if upper == "EPSG:4326"
        || upper == "WGS84"
        || upper == "WGS 84"
        || upper == "OGC:CRS84"
        || upper == "CRS:84"
        || upper == "CRS84"
        || upper == "EPSG:4490"
        || upper == "CGCS2000"
        || upper == "CHINA GEODETIC COORDINATE SYSTEM 2000"
    {
        return CrsTransformKind::Wgs84To3857;
    }
    if upper == "EPSG:3857"
        || upper == "EPSG:900913"
        || upper == "EPSG:3785"
        || upper == "EPSG:102100"
        || upper == "ESRI:102100"
    {
        return CrsTransformKind::Identity3857;
    }
    if upper == "GCJ02" || upper == "GCJ-02" {
        return CrsTransformKind::ChinaTo3857(ChinaCrsKind::GCJ02);
    }
    if upper == "BD09" || upper == "BD-09" || upper == "BD09LL" {
        return CrsTransformKind::ChinaTo3857(ChinaCrsKind::BD09);
    }
    CrsTransformKind::GdalTo3857(raw.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::*;

    #[test]
    fn wall_map_1m_at_254dpi_computes_10k_and_z17() {
        let spec = PrintJobSpec {
            version: 1,
            title: "".to_string(),
            subtitle: "".to_string(),
            extent: PrintExtentSpec {
                mode: ExtentMode::Bbox,
                crs: ExtentCrs::Epsg4326,
                min_x: Some(116.35),
                min_y: Some(39.88),
                max_x: Some(116.46),
                max_y: Some(39.96),
                ..Default::default()
            },
            page: PrintPageSpec::default(), // 1000mm x 1000mm @ 254 dpi, margin 12mm
            output: PrintOutputSpec {
                path: "out.png".to_string(),
                ..Default::default()
            },
            basemap: PrintBasemapSpec {
                enabled: Some(true),
                url_template: "https://example.com/{z}/{x}/{y}.png".to_string(),
                ..Default::default()
            },
            layers: Vec::new(),
            layout: PrintLayoutSpec::default(),
        };
        let g = compute_canvas_geometry(&spec).expect("valid geometry");
        assert_eq!(g.width_px, 10_000);
        assert_eq!(g.height_px, 10_000);
        assert_eq!(g.margin_px, 120);
        assert_eq!(g.title_reserve_px, 0);
        assert_eq!(g.map_rect.w, 9_760);
        assert_eq!(g.map_rect.h, 9_760);
        assert!(g.resolved_zoom == Some(17) || g.resolved_zoom == Some(16));
    }
}
