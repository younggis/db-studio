//! Reference image georeferencing solver (`Affine` 1st-order & `Polynomial2` 2nd-order).
//!
//! Solves ordinary least-squares normal equations with coordinate centering & scaling
//! for high numerical stability across both geographic (`EPSG:4326`) and projected
//! (`EPSG:3857` / UTM) coordinates.

use serde::{Deserialize, Serialize};

use crate::{GisCoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroundControlPoint {
    pub id: String,
    pub pixel_x: f64,
    pub pixel_y: f64,
    pub map_x: f64,
    pub map_y: f64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum GeorefTransformMode {
    #[default]
    Affine,
    Polynomial2,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AffineCoeffs {
    /// Forward: X = a[0] + a[1] * u + a[2] * v
    pub a: [f64; 3],
    /// Forward: Y = b[0] + b[1] * u + b[2] * v
    pub b: [f64; 3],
    /// Inverse: u = inv_a[0] + inv_a[1] * X + inv_a[2] * Y
    pub inv_a: [f64; 3],
    /// Inverse: v = inv_b[0] + inv_b[1] * X + inv_b[2] * Y
    pub inv_b: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Poly2Coeffs {
    /// X = a[0] + a[1]*u + a[2]*v + a[3]*u^2 + a[4]*u*v + a[5]*v^2
    pub a: [f64; 6],
    /// Y = b[0] + b[1]*u + b[2]*v + b[3]*u^2 + b[4]*u*v + b[5]*v^2
    pub b: [f64; 6],
    /// Linearized inverse seed for Newton-Raphson `map_to_pixel`.
    pub seed_inv_a: [f64; 3],
    pub seed_inv_b: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GcpResidual {
    pub id: String,
    pub dx: f64,
    pub dy: f64,
    pub error_dist: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GeorefCorners {
    pub top_left: [f64; 2],
    pub top_right: [f64; 2],
    pub bottom_right: [f64; 2],
    pub bottom_left: [f64; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GeorefSolution {
    pub mode: GeorefTransformMode,
    pub enabled_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affine: Option<AffineCoeffs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poly2: Option<Poly2Coeffs>,
    pub residuals: Vec<GcpResidual>,
    pub rms_error: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corners: Option<GeorefCorners>,
}

fn solve_linear_system<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    let mut max_diag = 0.0f64;
    for i in 0..N {
        max_diag = max_diag.max(a[i][i].abs());
    }
    if max_diag <= 1e-18 {
        return None;
    }

    for col in 0..N {
        let mut pivot_row = col;
        let mut pivot_val = a[col][col].abs();
        for row in (col + 1)..N {
            let v = a[row][col].abs();
            if v > pivot_val {
                pivot_val = v;
                pivot_row = row;
            }
        }
        if pivot_val <= 1e-12 * max_diag.max(1.0) || !pivot_val.is_finite() {
            return None;
        }
        if pivot_row != col {
            a.swap(col, pivot_row);
            b.swap(col, pivot_row);
        }

        let diag = a[col][col];
        for row in (col + 1)..N {
            let factor = a[row][col] / diag;
            if factor == 0.0 {
                continue;
            }
            a[row][col] = 0.0;
            for k in (col + 1)..N {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }

    let mut x = [0.0f64; N];
    for i in (0..N).rev() {
        let mut sum = b[i];
        for k in (i + 1)..N {
            sum -= a[i][k] * x[k];
        }
        let val = sum / a[i][i];
        if !val.is_finite() {
            return None;
        }
        x[i] = val;
    }
    Some(x)
}

fn invert_affine(a: [f64; 3], b: [f64; 3]) -> Result<([f64; 3], [f64; 3])> {
    let det = a[1] * b[2] - a[2] * b[1];
    let scale = (a[1].abs() + a[2].abs()).max(1e-12) * (b[1].abs() + b[2].abs()).max(1e-12);
    if !det.is_finite() || det.abs() <= 1e-14 * scale.min(1.0) || det.abs() < 1e-18 {
        return Err(GisCoreError::InvalidArgument(
            "仿射变换矩阵奇异或退化，无法求逆".into(),
        ));
    }
    let inv_a = [
        (-b[2] * a[0] + a[2] * b[0]) / det,
        b[2] / det,
        -a[2] / det,
    ];
    let inv_b = [
        (b[1] * a[0] - a[1] * b[0]) / det,
        -b[1] / det,
        a[1] / det,
    ];
    Ok((inv_a, inv_b))
}

fn solve_affine_internal(active: &[&GroundControlPoint]) -> Result<AffineCoeffs> {
    if active.len() < 3 {
        return Err(GisCoreError::InvalidArgument(
            "仿射配准至少需要 3 个已启用的控制点".into(),
        ));
    }
    let n = active.len() as f64;
    let u0 = active.iter().map(|g| g.pixel_x).sum::<f64>() / n;
    let v0 = active.iter().map(|g| g.pixel_y).sum::<f64>() / n;
    let x0 = active.iter().map(|g| g.map_x).sum::<f64>() / n;
    let y0 = active.iter().map(|g| g.map_y).sum::<f64>() / n;

    let scale_u = active
        .iter()
        .map(|g| (g.pixel_x - u0).abs())
        .fold(0.0f64, f64::max)
        .max(1.0);
    let scale_v = active
        .iter()
        .map(|g| (g.pixel_y - v0).abs())
        .fold(0.0f64, f64::max)
        .max(1.0);

    let mut ata = [[0.0f64; 3]; 3];
    let mut atx = [0.0f64; 3];
    let mut aty = [0.0f64; 3];

    for g in active {
        let du = (g.pixel_x - u0) / scale_u;
        let dv = (g.pixel_y - v0) / scale_v;
        let dx = g.map_x - x0;
        let dy = g.map_y - y0;
        let row = [1.0, du, dv];
        for i in 0..3 {
            for j in 0..3 {
                ata[i][j] += row[i] * row[j];
            }
            atx[i] += row[i] * dx;
            aty[i] += row[i] * dy;
        }
    }

    let cx = solve_linear_system(ata, atx).ok_or_else(|| {
        GisCoreError::InvalidArgument("控制点共线或分布退化，无法求解仿射变换".into())
    })?;
    let cy = solve_linear_system(ata, aty).ok_or_else(|| {
        GisCoreError::InvalidArgument("控制点共线或分布退化，无法求解仿射变换".into())
    })?;

    let a1 = cx[1] / scale_u;
    let a2 = cx[2] / scale_v;
    let a0 = x0 + cx[0] - a1 * u0 - a2 * v0;

    let b1 = cy[1] / scale_u;
    let b2 = cy[2] / scale_v;
    let b0 = y0 + cy[0] - b1 * u0 - b2 * v0;

    let a = [a0, a1, a2];
    let b = [b0, b1, b2];
    let (inv_a, inv_b) = invert_affine(a, b).map_err(|_| {
        GisCoreError::InvalidArgument("控制点共线或目标坐标退化，无法求解仿射变换".into())
    })?;

    Ok(AffineCoeffs { a, b, inv_a, inv_b })
}

fn expand_poly2(c: [f64; 6], offset: f64, u0: f64, v0: f64, su: f64, sv: f64) -> [f64; 6] {
    // du = su * (u - u0) = pu * u + qu
    // dv = sv * (v - v0) = pv * v + qv
    let pu = su;
    let qu = -su * u0;
    let pv = sv;
    let qv = -sv * v0;

    let out0 = offset
        + c[0]
        + c[1] * qu
        + c[2] * qv
        + c[3] * qu * qu
        + c[4] * qu * qv
        + c[5] * qv * qv;
    let out1 = c[1] * pu + c[3] * 2.0 * pu * qu + c[4] * pu * qv;
    let out2 = c[2] * pv + c[4] * qu * pv + c[5] * 2.0 * pv * qv;
    let out3 = c[3] * pu * pu;
    let out4 = c[4] * pu * pv;
    let out5 = c[5] * pv * pv;
    [out0, out1, out2, out3, out4, out5]
}

fn solve_poly2_internal(active: &[&GroundControlPoint]) -> Result<Poly2Coeffs> {
    if active.len() < 6 {
        return Err(GisCoreError::InvalidArgument(
            "二阶多项式配准至少需要 6 个已启用的控制点".into(),
        ));
    }
    let affine_seed = solve_affine_internal(active)?;

    let n = active.len() as f64;
    let u0 = active.iter().map(|g| g.pixel_x).sum::<f64>() / n;
    let v0 = active.iter().map(|g| g.pixel_y).sum::<f64>() / n;
    let x0 = active.iter().map(|g| g.map_x).sum::<f64>() / n;
    let y0 = active.iter().map(|g| g.map_y).sum::<f64>() / n;

    let max_du = active
        .iter()
        .map(|g| (g.pixel_x - u0).abs())
        .fold(0.0f64, f64::max)
        .max(1.0);
    let max_dv = active
        .iter()
        .map(|g| (g.pixel_y - v0).abs())
        .fold(0.0f64, f64::max)
        .max(1.0);
    let su = 1.0 / max_du;
    let sv = 1.0 / max_dv;

    let mut ata = [[0.0f64; 6]; 6];
    let mut atx = [0.0f64; 6];
    let mut aty = [0.0f64; 6];

    for g in active {
        let du = (g.pixel_x - u0) * su;
        let dv = (g.pixel_y - v0) * sv;
        let dx = g.map_x - x0;
        let dy = g.map_y - y0;
        let row = [1.0, du, dv, du * du, du * dv, dv * dv];
        for i in 0..6 {
            for j in 0..6 {
                ata[i][j] += row[i] * row[j];
            }
            atx[i] += row[i] * dx;
            aty[i] += row[i] * dy;
        }
    }

    let cx = solve_linear_system(ata, atx).ok_or_else(|| {
        GisCoreError::InvalidArgument("控制点分布退化或共线，无法求解二阶多项式变换".into())
    })?;
    let cy = solve_linear_system(ata, aty).ok_or_else(|| {
        GisCoreError::InvalidArgument("控制点分布退化或共线，无法求解二阶多项式变换".into())
    })?;

    let a = expand_poly2(cx, x0, u0, v0, su, sv);
    let b = expand_poly2(cy, y0, u0, v0, su, sv);

    Ok(Poly2Coeffs {
        a,
        b,
        seed_inv_a: affine_seed.inv_a,
        seed_inv_b: affine_seed.inv_b,
    })
}

pub fn solve_georeference(
    gcps: &[GroundControlPoint],
    mode: GeorefTransformMode,
    image_width: Option<f64>,
    image_height: Option<f64>,
) -> Result<GeorefSolution> {
    let mut active: Vec<&GroundControlPoint> = Vec::new();
    for g in gcps {
        if !g.enabled {
            continue;
        }
        if !g.pixel_x.is_finite()
            || !g.pixel_y.is_finite()
            || !g.map_x.is_finite()
            || !g.map_y.is_finite()
        {
            return Err(GisCoreError::InvalidArgument(format!(
                "控制点 {} 包含无效坐标",
                g.id
            )));
        }
        active.push(g);
    }

    let (affine, poly2) = match mode {
        GeorefTransformMode::Affine => (Some(solve_affine_internal(&active)?), None),
        GeorefTransformMode::Polynomial2 => (None, Some(solve_poly2_internal(&active)?)),
    };

    let mut solution = GeorefSolution {
        mode,
        enabled_count: active.len(),
        affine,
        poly2,
        residuals: Vec::with_capacity(active.len()),
        rms_error: 0.0,
        corners: None,
    };

    let mut sum_sq = 0.0f64;
    for g in &active {
        let [pred_x, pred_y] = pixel_to_map(&solution, g.pixel_x, g.pixel_y)?;
        let dx = pred_x - g.map_x;
        let dy = pred_y - g.map_y;
        let err = dx.hypot(dy);
        sum_sq += dx * dx + dy * dy;
        solution.residuals.push(GcpResidual {
            id: g.id.clone(),
            dx,
            dy,
            error_dist: err,
        });
    }
    solution.rms_error = (sum_sq / (active.len() as f64)).sqrt();

    if let (Some(w), Some(h)) = (image_width, image_height) {
        if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
            solution.corners = Some(GeorefCorners {
                top_left: pixel_to_map(&solution, 0.0, 0.0)?,
                top_right: pixel_to_map(&solution, w, 0.0)?,
                bottom_right: pixel_to_map(&solution, w, h)?,
                bottom_left: pixel_to_map(&solution, 0.0, h)?,
            });
        }
    }

    Ok(solution)
}

pub fn pixel_to_map(solution: &GeorefSolution, pixel_x: f64, pixel_y: f64) -> Result<[f64; 2]> {
    if !pixel_x.is_finite() || !pixel_y.is_finite() {
        return Err(GisCoreError::InvalidArgument(
            "像素坐标必须为有限数值".into(),
        ));
    }
    match solution.mode {
        GeorefTransformMode::Affine => {
            let c = solution.affine.as_ref().ok_or_else(|| {
                GisCoreError::InvalidArgument("Missing affine coefficients in GeorefSolution".into())
            })?;
            let x = c.a[0] + c.a[1] * pixel_x + c.a[2] * pixel_y;
            let y = c.b[0] + c.b[1] * pixel_x + c.b[2] * pixel_y;
            Ok([x, y])
        }
        GeorefTransformMode::Polynomial2 => {
            let c = solution.poly2.as_ref().ok_or_else(|| {
                GisCoreError::InvalidArgument("Missing poly2 coefficients in GeorefSolution".into())
            })?;
            let u = pixel_x;
            let v = pixel_y;
            let u2 = u * u;
            let uv = u * v;
            let v2 = v * v;
            let x = c.a[0] + c.a[1] * u + c.a[2] * v + c.a[3] * u2 + c.a[4] * uv + c.a[5] * v2;
            let y = c.b[0] + c.b[1] * u + c.b[2] * v + c.b[3] * u2 + c.b[4] * uv + c.b[5] * v2;
            Ok([x, y])
        }
    }
}

pub fn map_to_pixel(solution: &GeorefSolution, map_x: f64, map_y: f64) -> Result<[f64; 2]> {
    if !map_x.is_finite() || !map_y.is_finite() {
        return Err(GisCoreError::InvalidArgument(
            "地理坐标必须为有限数值".into(),
        ));
    }
    match solution.mode {
        GeorefTransformMode::Affine => {
            let c = solution.affine.as_ref().ok_or_else(|| {
                GisCoreError::InvalidArgument("Missing affine coefficients in GeorefSolution".into())
            })?;
            let u = c.inv_a[0] + c.inv_a[1] * map_x + c.inv_a[2] * map_y;
            let v = c.inv_b[0] + c.inv_b[1] * map_x + c.inv_b[2] * map_y;
            Ok([u, v])
        }
        GeorefTransformMode::Polynomial2 => {
            let c = solution.poly2.as_ref().ok_or_else(|| {
                GisCoreError::InvalidArgument("Missing poly2 coefficients in GeorefSolution".into())
            })?;
            let mut u = c.seed_inv_a[0] + c.seed_inv_a[1] * map_x + c.seed_inv_a[2] * map_y;
            let mut v = c.seed_inv_b[0] + c.seed_inv_b[1] * map_x + c.seed_inv_b[2] * map_y;
            for _ in 0..16 {
                let fx = c.a[0] + c.a[1] * u + c.a[2] * v + c.a[3] * u * u + c.a[4] * u * v + c.a[5] * v * v - map_x;
                let fy = c.b[0] + c.b[1] * u + c.b[2] * v + c.b[3] * u * u + c.b[4] * u * v + c.b[5] * v * v - map_y;
                if fx.abs() < 1e-12 && fy.abs() < 1e-12 {
                    break;
                }
                let j11 = c.a[1] + 2.0 * c.a[3] * u + c.a[4] * v;
                let j12 = c.a[2] + c.a[4] * u + 2.0 * c.a[5] * v;
                let j21 = c.b[1] + 2.0 * c.b[3] * u + c.b[4] * v;
                let j22 = c.b[2] + c.b[4] * u + 2.0 * c.b[5] * v;
                let det = j11 * j22 - j12 * j21;
                if det.abs() < 1e-18 || !det.is_finite() {
                    break;
                }
                let du = (j22 * fx - j12 * fy) / det;
                let dv = (-j21 * fx + j11 * fy) / det;
                u -= du;
                v -= dv;
                if du.abs() < 1e-9 && dv.abs() < 1e-9 {
                    break;
                }
            }
            Ok([u, v])
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SolveGeorefRequest {
    pub gcps: Vec<GroundControlPoint>,
    #[serde(default)]
    pub mode: GeorefTransformMode,
    #[serde(default)]
    pub image_width: Option<f64>,
    #[serde(default)]
    pub image_height: Option<f64>,
}

pub fn solve_georef_json(request_json: &str) -> Result<String> {
    let req: SolveGeorefRequest = serde_json::from_str(request_json)
        .map_err(|e| GisCoreError::InvalidArgument(format!("Invalid georef request JSON: {e}")))?;
    let sol = solve_georeference(&req.gcps, req.mode, req.image_width, req.image_height)?;
    Ok(serde_json::to_string(&sol)?)
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplyGeorefDirection {
    PixelToMap,
    MapToPixel,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyGeorefPointRequest {
    pub solution: GeorefSolution,
    pub direction: ApplyGeorefDirection,
    pub x: f64,
    pub y: f64,
}

pub fn apply_georef_point_json(request_json: &str) -> Result<String> {
    let req: ApplyGeorefPointRequest = serde_json::from_str(request_json)
        .map_err(|e| GisCoreError::InvalidArgument(format!("Invalid apply georef request JSON: {e}")))?;
    let out = match req.direction {
        ApplyGeorefDirection::PixelToMap => pixel_to_map(&req.solution, req.x, req.y)?,
        ApplyGeorefDirection::MapToPixel => map_to_pixel(&req.solution, req.x, req.y)?,
    };
    Ok(serde_json::to_string(&serde_json::json!({ "x": out[0], "y": out[1] }))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gcp(id: &str, px: f64, py: f64, mx: f64, my: f64) -> GroundControlPoint {
        GroundControlPoint {
            id: id.into(),
            pixel_x: px,
            pixel_y: py,
            map_x: mx,
            map_y: my,
            enabled: true,
        }
    }

    #[test]
    fn solves_exact_affine_and_inverse_with_corners() {
        // Known affine: X = 116.3 + 0.001 * u, Y = 40.0 - 0.001 * v
        let gcps = vec![
            gcp("1", 0.0, 0.0, 116.3, 40.0),
            gcp("2", 200.0, 0.0, 116.5, 40.0),
            gcp("3", 200.0, 100.0, 116.5, 39.9),
            gcp("4", 0.0, 100.0, 116.3, 39.9),
        ];
        let sol = solve_georeference(&gcps, GeorefTransformMode::Affine, Some(200.0), Some(100.0)).unwrap();
        assert!(sol.rms_error < 1e-12);
        let mapped = pixel_to_map(&sol, 100.0, 50.0).unwrap();
        assert!((mapped[0] - 116.4).abs() < 1e-9);
        assert!((mapped[1] - 39.95).abs() < 1e-9);

        let inv = map_to_pixel(&sol, 116.4, 39.95).unwrap();
        assert!((inv[0] - 100.0).abs() < 1e-9);
        assert!((inv[1] - 50.0).abs() < 1e-9);

        let corners = sol.corners.unwrap();
        assert!((corners.bottom_right[0] - 116.5).abs() < 1e-9);
        assert!((corners.bottom_right[1] - 39.9).abs() < 1e-9);
    }

    #[test]
    fn rejects_collinear_gcps() {
        let gcps = vec![
            gcp("1", 0.0, 0.0, 10.0, 10.0),
            gcp("2", 10.0, 10.0, 20.0, 20.0),
            gcp("3", 20.0, 20.0, 30.0, 30.0),
        ];
        let err = solve_georeference(&gcps, GeorefTransformMode::Affine, None, None).unwrap_err();
        assert!(err.to_string().contains("共线"));
    }

    #[test]
    fn solves_polynomial2_and_inverts_cleanly() {
        // Quadratic warp: X = 100 + 0.5*u + 0.1*v + 0.001*u^2, Y = 200 - 0.5*v + 0.0005*u*v
        let pts = [
            (0.0, 0.0),
            (100.0, 0.0),
            (200.0, 0.0),
            (0.0, 100.0),
            (100.0, 50.0),
            (200.0, 100.0),
            (50.0, 80.0),
        ];
        let gcps: Vec<GroundControlPoint> = pts
            .iter()
            .enumerate()
            .map(|(i, &(u, v))| {
                let x = 100.0 + 0.5 * u + 0.1 * v + 0.001 * u * u;
                let y = 200.0 - 0.5 * v + 0.0005 * u * v;
                gcp(&format!("p{i}"), u, v, x, y)
            })
            .collect();
        let sol = solve_georeference(&gcps, GeorefTransformMode::Polynomial2, None, None).unwrap();
        assert!(sol.rms_error < 1e-9);
        let mapped = pixel_to_map(&sol, 120.0, 60.0).unwrap();
        let back = map_to_pixel(&sol, mapped[0], mapped[1]).unwrap();
        assert!((back[0] - 120.0).abs() < 1e-6);
        assert!((back[1] - 60.0).abs() < 1e-6);
    }
}
