export type CrsUnit = "degree" | "meter" | "unknown";

const DEGREE_EPSG = new Set([
  "4326", "4490", "4258", "4269", "4214", "4610", "4612", "4167", "4283", "4230", "4322", "4979", "4267", "4277",
]);

/**
 * Compacts verbose WKT CRS definitions to a stable EPSG/auth label when the
 * definition exposes a root authority or is the standard unnamed WGS 84 WKT
 * emitted by MapInfo TAB files. Other WKT definitions are returned unchanged.
 */
export function compactCrsDefinition(crs: string | null | undefined): string | null {
  if (!crs) return null;
  const text = crs.trim();
  if (!text) return null;
  if (/^EPSG:\d+$/i.test(text)) return text.toUpperCase();
  if (!/^(?:GEOGCRS|GEODCRS|PROJCRS|GEOGCS|PROJCS|COMPOUNDCRS|BOUNDCRS|ENGCRS|VERTCRS)\s*\[/i.test(text)) {
    const urn = /^urn:ogc:def:crs:EPSG::?(\d+)$/i.exec(text);
    return urn ? `EPSG:${urn[1]}` : text;
  }
  const rootAuthority = /,\s*(?:ID\s*\[\s*"EPSG"\s*,\s*"?(\d+)"?\s*\]|AUTHORITY\s*\[\s*"EPSG"\s*,\s*"(\d+)"\s*\])\s*\]\s*$/i.exec(text);
  const rootCode = rootAuthority?.[1] ?? rootAuthority?.[2];
  if (rootCode) return `EPSG:${rootCode}`;
  if (/(?:GEOGCRS|GEOGCS)\s*\[/i.test(text)
    && /WGS[ _]?84|World Geodetic System 1984/i.test(text)
    && /CS\s*\[\s*ellipsoidal\s*,\s*2\s*\]|GEOGCS\s*\[\s*"GCS_WGS_1984"/i.test(text)) {
    return "EPSG:4326";
  }
  return text;
}

/** Normalizes common CRS labels such as "EPSG:4326", WKT authorities, or URNs. */
export function normalizeCrsCode(crs: string | null | undefined): string | null {
  const normalized = compactCrsDefinition(crs);
  if (!normalized) return null;
  const head = normalized.trim();
  if (!head) return null;
  const urn = /EPSG:+([0-9]+)/i.exec(head);
  if (urn) return `EPSG:${urn[1]}`;
  const epsg = /^EPSG[:\s]+([0-9]+)$/i.exec(head);
  if (epsg) return `EPSG:${epsg[1]}`;
  return head;
}

export function crsEpsgCode(crs: string | null | undefined): string | null {
  const normalized = normalizeCrsCode(crs);
  if (!normalized) return null;
  const match = /^EPSG:([0-9]+)$/i.exec(normalized);
  return match?.[1] ?? null;
}

export function crsUnitOf(crs: string | null | undefined): CrsUnit {
  if (!crs) return "unknown";
  const text = crs.trim();
  if (!text) return "unknown";
  if (/\b(?:degree|degrees|longlat|latlong|geographic)\b/i.test(text) || /\+proj=(?:longlat|latlong|lonlat)/i.test(text)) {
    return "degree";
  }
  if (/\b(?:metre|meter|metres|meters|projected)\b/i.test(text) || /\+proj=(?!longlat|latlong|lonlat)[a-z0-9_]+/i.test(text)) {
    return "meter";
  }
  const code = crsEpsgCode(text);
  if (code) {
    if (DEGREE_EPSG.has(code)) return "degree";
    if (/^3(?:26|27)[0-9]{2}$/.test(code)) return "meter";
    if (code >= "4491" && code <= "4554" && code !== "4490") return "meter";
    if (code === "3857" || code === "3395" || code === "900913") return "meter";
    const numeric = Number(code);
    if (numeric >= 2000 && numeric < 32700) return "meter";
  }
  return "unknown";
}

export function crsCodesEqual(a: string | null | undefined, b: string | null | undefined): boolean {
  const left = normalizeCrsCode(a);
  const right = normalizeCrsCode(b);
  if (!left || !right) return false;
  return left.toUpperCase() === right.toUpperCase();
}

export interface ProjectedCrsRecommendation {
  /** Recommended EPSG code in the form EPSG:xxxx. */
  epsg: string;
  kind: "cgcs2000" | "utm" | "existing" | "fallback";
  zone?: number;
  centralMeridian?: number;
  reason: string;
}

/**
 * Deterministically recommends a metric projected CRS for a layer extent.
 * China mainland extents use CGCS2000 3-degree Gauss-Kruger (EPSG:4513-4533);
 * other extents use the WGS 84 / UTM zone containing the extent centre.
 */
export function recommendProjectedCrs(
  bbox: readonly [number, number, number, number] | { minX: number; minY: number; maxX: number; maxY: number } | null | undefined,
  sourceCrs?: string | null,
): ProjectedCrsRecommendation {
  if (sourceCrs && crsUnitOf(sourceCrs) === "meter") {
    return {
      epsg: normalizeCrsCode(sourceCrs) ?? sourceCrs,
      kind: "existing",
      reason: "源图层已是投影坐标系（米制），无需重投影。",
    };
  }
  const extent: { minX: number; minY: number; maxX: number; maxY: number } | null | undefined = bbox == null
    ? null
    : Array.isArray(bbox)
      ? { minX: Number(bbox[0]), minY: Number(bbox[1]), maxX: Number(bbox[2]), maxY: Number(bbox[3]) }
      : bbox as { minX: number; minY: number; maxX: number; maxY: number };
  if (!extent || ![extent.minX, extent.minY, extent.maxX, extent.maxY].every((value) => Number.isFinite(value))) {
    return {
      epsg: "EPSG:3857",
      kind: "fallback",
      reason: "缺少有效的图层范围，回退到 Web Mercator（EPSG:3857）；建议提供范围或显式指定目标投影。",
    };
  }
  let centerX = (extent.minX + extent.maxX) / 2;
  let centerY = (extent.minY + extent.maxY) / 2;
  if (Math.abs(centerX) > 180 || Math.abs(centerY) > 90) {
    return {
      epsg: "EPSG:3857",
      kind: "fallback",
      reason: "图层范围超出经纬度范围但不属于可识别的米制 CRS，回退到 EPSG:3857。",
    };
  }
  // Normalize longitude centre into [-180, 180].
  if (centerX > 180) centerX -= 360;
  if (centerX < -180) centerX += 360;
  if (centerX >= 73 && centerX <= 135.5 && centerY >= 17 && centerY <= 54) {
    const zone = Math.min(45, Math.max(25, Math.round(centerX / 3)));
    const code = 4513 + (zone - 25);
    return {
      epsg: `EPSG:${code}`,
      kind: "cgcs2000",
      zone,
      centralMeridian: zone * 3,
      reason: `范围位于中国区域（中心经度 ${centerX.toFixed(3)}°），推荐 CGCS2000 3 度带 ${zone} 带（EPSG:${code}，中央经线 ${zone * 3}°E）。`,
    };
  }
  const zone = Math.min(60, Math.max(1, Math.floor((centerX + 180) / 6) + 1));
  const code = centerY >= 0 ? 32600 + zone : 32700 + zone;
  return {
    epsg: `EPSG:${code}`,
    kind: "utm",
    zone,
    centralMeridian: -183 + zone * 6,
    reason: `范围位于 UTM ${zone} 带（${centerY >= 0 ? "北半球" : "南半球"}），推荐 EPSG:${code}。`,
  };
}

export function guessCrsUnitFromCrs(crs: string | null | undefined): CrsUnit {
  return crsUnitOf(crs);
}
