// WGS-84 ellipsoidal (geodesic) distance and area measurements.
// Converts EPSG:3857 (Web Mercator) points back to WGS-84 (lon, lat) before measuring
// so results always reflect true Earth-surface distance/area rather than projection distortion.

import { mercatorToLonLat, type MapCrsKind } from "./basemap-store";

export interface MeasurePoint {
  x: number;
  y: number;
}

const DEG_TO_RAD = Math.PI / 180;

// WGS-84 ellipsoid constants
const WGS84_A = 6378137.0; // semi-major axis (m)
const WGS84_F = 1 / 298.257223563; // flattening
const WGS84_B = WGS84_A * (1 - WGS84_F); // semi-minor axis (m)
const WGS84_E2 = 2 * WGS84_F - WGS84_F * WGS84_F; // first eccentricity squared
const WGS84_E = Math.sqrt(WGS84_E2);
// WGS-84 mean radius for antipodal fallback
const WGS84_MEAN_R = 6371008.7714;
// WGS-84 authalic radius (radius of sphere with identical surface area to WGS-84 ellipsoid)
const WGS84_AUTHALIC_R = 6371007.180918475;

function clampLat(lat: number): number {
  return Math.max(-90, Math.min(90, lat));
}

function toLonLat(point: MeasurePoint, crsKind: MapCrsKind): { lon: number; lat: number } {
  if (crsKind === "3857") {
    const { lon, lat } = mercatorToLonLat(point.x, point.y);
    return { lon, lat: clampLat(lat) };
  }
  return { lon: point.x, lat: clampLat(point.y) };
}

function haversineMeters(lon1Deg: number, lat1Deg: number, lon2Deg: number, lat2Deg: number): number {
  const lat1 = lat1Deg * DEG_TO_RAD;
  const lat2 = lat2Deg * DEG_TO_RAD;
  const dLat = (lat2Deg - lat1Deg) * DEG_TO_RAD;
  const dLon = (lon2Deg - lon1Deg) * DEG_TO_RAD;
  const sinDLat = Math.sin(dLat / 2);
  const sinDLon = Math.sin(dLon / 2);
  const a = sinDLat * sinDLat + Math.cos(lat1) * Math.cos(lat2) * sinDLon * sinDLon;
  return 2 * WGS84_MEAN_R * Math.atan2(Math.sqrt(a), Math.sqrt(Math.max(0, 1 - a)));
}

/**
 * Vincenty's inverse formula on the WGS-84 ellipsoid (accuracy ~0.5 mm).
 * Falls back to Haversine only for nearly-antipodal point pairs where Vincenty diverges.
 */
export function geodesicSegmentMeters(lon1Deg: number, lat1Deg: number, lon2Deg: number, lat2Deg: number): number {
  const phi1 = clampLat(lat1Deg) * DEG_TO_RAD;
  const phi2 = clampLat(lat2Deg) * DEG_TO_RAD;
  const L = (lon2Deg - lon1Deg) * DEG_TO_RAD;

  if (Math.abs(phi1 - phi2) < 1e-13 && Math.abs(L) < 1e-13) return 0;

  const U1 = Math.atan((1 - WGS84_F) * Math.tan(phi1));
  const U2 = Math.atan((1 - WGS84_F) * Math.tan(phi2));
  const sinU1 = Math.sin(U1);
  const cosU1 = Math.cos(U1);
  const sinU2 = Math.sin(U2);
  const cosU2 = Math.cos(U2);

  let lambda = L;
  let sinSigma = 0;
  let cosSigma = 0;
  let sigma = 0;
  let cosSqAlpha = 0;
  let cos2SigmaM = 0;

  let converged = false;
  for (let iter = 0; iter < 100; iter += 1) {
    const sinLambda = Math.sin(lambda);
    const cosLambda = Math.cos(lambda);
    const term1 = cosU2 * sinLambda;
    const term2 = cosU1 * sinU2 - sinU1 * cosU2 * cosLambda;
    sinSigma = Math.hypot(term1, term2);
    if (sinSigma === 0) return 0; // coincident points
    cosSigma = sinU1 * sinU2 + cosU1 * cosU2 * cosLambda;
    sigma = Math.atan2(sinSigma, cosSigma);
    const sinAlpha = (cosU1 * cosU2 * sinLambda) / sinSigma;
    cosSqAlpha = 1 - sinAlpha * sinAlpha;
    cos2SigmaM = cosSqAlpha !== 0 ? cosSigma - (2 * sinU1 * sinU2) / cosSqAlpha : 0;
    const C = (WGS84_F / 16) * cosSqAlpha * (4 + WGS84_F * (4 - 3 * cosSqAlpha));
    const prevLambda = lambda;
    lambda = L + (1 - C) * WGS84_F * sinAlpha * (
      sigma + C * sinSigma * (cos2SigmaM + C * cosSigma * (-1 + 2 * cos2SigmaM * cos2SigmaM))
    );
    if (Math.abs(lambda - prevLambda) <= 1e-12) {
      converged = true;
      break;
    }
  }

  if (!converged) {
    return haversineMeters(lon1Deg, lat1Deg, lon2Deg, lat2Deg);
  }

  const uSq = (cosSqAlpha * (WGS84_A * WGS84_A - WGS84_B * WGS84_B)) / (WGS84_B * WGS84_B);
  const A = 1 + (uSq / 16384) * (4096 + uSq * (-768 + uSq * (320 - 175 * uSq)));
  const B = (uSq / 1024) * (256 + uSq * (-128 + uSq * (74 - 47 * uSq)));
  const deltaSigma = B * sinSigma * (
    cos2SigmaM + (B / 4) * (
      cosSigma * (-1 + 2 * cos2SigmaM * cos2SigmaM)
      - (B / 6) * cos2SigmaM * (-3 + 4 * sinSigma * sinSigma) * (-3 + 4 * cos2SigmaM * cos2SigmaM)
    )
  );
  return WGS84_B * A * (sigma - deltaSigma);
}

/**
 * Converts geodetic latitude (rad) to authalic latitude sine sin(beta) on WGS-84.
 * Integrating spherical excess in authalic latitude yields exact ellipsoidal polygon area.
 */
function sinAuthalicLat(phiRad: number): number {
  const sinPhi = Math.sin(phiRad);
  const eSinPhi = WGS84_E * sinPhi;
  const q = (1 - WGS84_E2) * (
    sinPhi / (1 - eSinPhi * eSinPhi)
    - (1 / (2 * WGS84_E)) * Math.log((1 - eSinPhi) / (1 + eSinPhi))
  );
  const qP = (1 - WGS84_E2) * (
    1 / (1 - WGS84_E2)
    - (1 / (2 * WGS84_E)) * Math.log((1 - WGS84_E) / (1 + WGS84_E))
  );
  return Math.max(-1, Math.min(1, q / qP));
}

function normalizeDeltaLon(dLon: number): number {
  if (dLon > Math.PI) return dLon - 2 * Math.PI;
  if (dLon < -Math.PI) return dLon + 2 * Math.PI;
  return dLon;
}

/**
 * Total geodesic length of a polyline in meters.
 */
export function geodesicPolylineMeters(points: readonly MeasurePoint[], crsKind: MapCrsKind): number {
  if (points.length < 2) return 0;
  let total = 0;
  for (let i = 1; i < points.length; i += 1) {
    const a = toLonLat(points[i - 1]!, crsKind);
    const b = toLonLat(points[i]!, crsKind);
    total += geodesicSegmentMeters(a.lon, a.lat, b.lon, b.lat);
  }
  return total;
}

/**
 * Geodesic (WGS-84 ellipsoidal) area of a closed polygon in square meters.
 * Uses Chamberlain & Duquette's spherical excess formula evaluated with WGS-84 authalic latitude.
 */
export function geodesicPolygonAreaSqMeters(points: readonly MeasurePoint[], crsKind: MapCrsKind): number {
  if (points.length < 3) return 0;
  const ring = points.map((p) => {
    const ll = toLonLat(p, crsKind);
    return {
      lonRad: ll.lon * DEG_TO_RAD,
      sinBeta: sinAuthalicLat(ll.lat * DEG_TO_RAD),
    };
  });

  let sum = 0;
  const n = ring.length;
  for (let i = 0; i < n; i += 1) {
    const curr = ring[i]!;
    const next = ring[(i + 1) % n]!;
    const dLon = normalizeDeltaLon(next.lonRad - curr.lonRad);
    sum += dLon * (2 + curr.sinBeta + next.sinBeta);
  }
  return Math.abs(sum) * (WGS84_AUTHALIC_R * WGS84_AUTHALIC_R) / 2;
}

export function formatGeodesicDistance(meters: number): string {
  if (!Number.isFinite(meters) || meters < 0) return "0 m";
  if (meters >= 1000) {
    return `${(meters / 1000).toLocaleString(undefined, { maximumFractionDigits: 3 })} km`;
  }
  return `${meters.toLocaleString(undefined, { maximumFractionDigits: 2 })} m`;
}

export function formatGeodesicArea(sqMeters: number): string {
  if (!Number.isFinite(sqMeters) || sqMeters < 0) return "0 m²";
  if (sqMeters >= 1_000_000) {
    return `${(sqMeters / 1_000_000).toLocaleString(undefined, { maximumFractionDigits: 4 })} km²`;
  }
  return `${sqMeters.toLocaleString(undefined, { maximumFractionDigits: 2 })} m²`;
}
