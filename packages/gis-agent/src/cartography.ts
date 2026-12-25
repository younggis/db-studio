/**
 * #6 Cartography & High-Res Map Export spec builder aligned with
 * `crates/map-export/src/spec.rs` (`PrintJobSpec`) and
 * `crates/gis-agent/src/cartography.rs`.
 */

import { deflateSync } from "node:zlib";
import type { SpatialManifest } from "./harness.js";

export interface RenderableGeoJsonLayer {
  handleId: string;
  features: Array<{
    properties?: Record<string, unknown> | null;
    geometry?: { type?: string; coordinates?: unknown; geometries?: unknown[] } | null;
  }>;
}

export type ClassificationMethod = "single_symbol" | "quantile" | "equal_interval" | "unique_values";
export type BasemapPreset = "osm_light" | "carto_dark" | "satellite_hybrid" | "none";

export interface AutoStyleSpec {
  handleId: string;
  method: ClassificationMethod;
  fieldName?: string;
  palette: string[];
  fillOpacity: number;
  strokeColor: string;
  strokeWidth: number;
  legendTitle: string;
}

export interface PrintJobSpecPayload {
  version: 1;
  title: string;
  subtitle: string;
  extent: {
    mode: "bbox";
    crs: "EPSG:4326" | "EPSG:3857";
    bbox: [number, number, number, number];
  };
  page: {
    preset: "A4" | "A3";
    orientation: "landscape" | "portrait";
    dpi: number;
  };
  output: {
    format: "png" | "pdf" | "svg";
    path: string;
  };
  basemap: {
    enabled: boolean;
    urlTemplate?: string;
    opacity: number;
  };
  layers: Array<{
    id: string;
    name: string;
    visible: boolean;
    style: {
      method: ClassificationMethod;
      fieldName?: string;
      palette: string[];
      fillColor: string;
      fillOpacity: number;
      strokeColor: string;
      strokeWidth: number;
    };
  }>;
  layout: {
    showTitle: boolean;
    showLegend: boolean;
    showScaleBar: boolean;
    showNorthArrow: boolean;
  };
}

const BASEMAP_URLS: Record<BasemapPreset, string | undefined> = {
  osm_light: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
  carto_dark: "https://a.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png",
  satellite_hybrid: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
  none: undefined,
};

export function paletteForRamp(ramp: string): string[] {
  switch (ramp.trim().toLowerCase()) {
    case "blues": return ["#eff3ff", "#bdd7e7", "#6baed6", "#3182bd", "#08519c"];
    case "ylorrd":
    case "heat": return ["#ffffb2", "#fecc5c", "#fd8d3c", "#f03b20", "#bd0026"];
    case "rdylgn":
    case "suitability": return ["#d7191c", "#fdae61", "#ffffbf", "#a6d96a", "#1a9641"];
    default: return ["#440154", "#3b528b", "#21918c", "#5ec962", "#fde725"];
  }
}

export function buildAutoStyle(
  manifest: SpatialManifest,
  fieldName?: string,
  ramp = "viridis",
): AutoStyleSpec {
  const chosenField =
    fieldName?.trim() ||
    manifest.fields.find((f) => /int|real|float|double|num/i.test(f.dataType))?.name;
  const method: ClassificationMethod = chosenField ? "quantile" : "single_symbol";
  const geomUpper = (manifest.geometryType ?? "POLYGON").toUpperCase();
  const fillOpacity = geomUpper.includes("LINE") ? 0 : geomUpper.includes("POINT") ? 0.85 : 0.62;
  const strokeWidth = geomUpper.includes("LINE") ? 2.2 : geomUpper.includes("POINT") ? 1.2 : 1.0;

  return {
    handleId: manifest.handleId,
    method,
    ...(chosenField ? { fieldName: chosenField } : {}),
    palette: paletteForRamp(ramp),
    fillOpacity,
    strokeColor: "#1f2937",
    strokeWidth,
    legendTitle: chosenField ?? manifest.displayName,
  };
}

export function buildPrintJobSpec(options: {
  title: string;
  subtitle?: string;
  bbox: [number, number, number, number];
  extentCrs?: string;
  styles: AutoStyleSpec[];
  dpi?: number;
  format?: "png" | "pdf" | "svg";
  basemap?: BasemapPreset;
  outputPath: string;
}): PrintJobSpecPayload {
  const dpi = Math.min(600, Math.max(72, Math.round(options.dpi ?? 300)));
  const basemap = options.basemap ?? "osm_light";
  return {
    version: 1,
    title: options.title,
    subtitle: options.subtitle ?? "",
    extent: {
      mode: "bbox",
      crs: options.extentCrs?.includes("3857") ? "EPSG:3857" : "EPSG:4326",
      bbox: options.bbox,
    },
    page: {
      preset: "A4",
      orientation: "landscape",
      dpi,
    },
    output: {
      format: options.format ?? "png",
      path: options.outputPath,
    },
    basemap: {
      enabled: basemap !== "none",
      ...(BASEMAP_URLS[basemap] ? { urlTemplate: BASEMAP_URLS[basemap] } : {}),
      opacity: 0.9,
    },
    layers: options.styles.map((s) => ({
      id: s.handleId,
      name: s.legendTitle,
      visible: true,
      style: {
        method: s.method,
        ...(s.fieldName ? { fieldName: s.fieldName } : {}),
        palette: s.palette,
        fillColor: s.palette[s.palette.length - 1] ?? "#2563eb",
        fillOpacity: s.fillOpacity,
        strokeColor: s.strokeColor,
        strokeWidth: s.strokeWidth,
      },
    })),
    layout: {
      showTitle: options.title.trim().length > 0,
      showLegend: true,
      showScaleBar: true,
      showNorthArrow: true,
    },
  };
}

function parseHexColor(hex: string, fallback: [number, number, number] = [37, 99, 235]): [number, number, number] {
  const clean = hex.trim().replace(/^#/, "");
  if (clean.length === 6) {
    const r = Number.parseInt(clean.slice(0, 2), 16);
    const g = Number.parseInt(clean.slice(2, 4), 16);
    const b = Number.parseInt(clean.slice(4, 6), 16);
    if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) return [r, g, b];
  }
  return fallback;
}

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i += 1) {
    let c = i;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buf: Uint8Array): number {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c = CRC32_TABLE[(c ^ buf[i]!) & 0xff]! ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length, false);
  for (let i = 0; i < 4; i += 1) out[4 + i] = type.charCodeAt(i);
  out.set(data, 8);
  const crc = crc32(out.subarray(4, 8 + data.length));
  view.setUint32(8 + data.length, crc, false);
  return out;
}

function encodeRgbaPng(width: number, height: number, rgba: Uint8Array): Buffer {
  const stride = width * 4;
  const raw = new Uint8Array((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (stride + 1);
    raw[rowStart] = 0; // filter type None
    raw.set(rgba.subarray(y * stride, (y + 1) * stride), rowStart + 1);
  }
  const ihdr = new Uint8Array(13);
  const ihdrView = new DataView(ihdr.buffer);
  ihdrView.setUint32(0, width, false);
  ihdrView.setUint32(4, height, false);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const compressed = deflateSync(raw, { level: 6 });
  const sig = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]);
  return Buffer.concat([
    sig,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", compressed),
    pngChunk("IEND", new Uint8Array(0)),
  ]);
}

function extractLinesAndPolygons(
  geom: { type?: string; coordinates?: unknown; geometries?: unknown[] } | null | undefined,
  points: Array<[number, number]>,
  lines: Array<Array<[number, number]>>,
  polygons: Array<Array<[number, number]>>,
): void {
  if (!geom || typeof geom !== "object") return;
  const toPair = (p: unknown): [number, number] | null =>
    Array.isArray(p) && typeof p[0] === "number" && typeof p[1] === "number" ? [p[0], p[1]] : null;
  const toRing = (arr: unknown): Array<[number, number]> =>
    Array.isArray(arr) ? arr.map(toPair).filter((v): v is [number, number] => v !== null) : [];

  switch (geom.type) {
    case "Point": {
      const pt = toPair(geom.coordinates);
      if (pt) points.push(pt);
      break;
    }
    case "MultiPoint":
      if (Array.isArray(geom.coordinates)) {
        for (const p of geom.coordinates) {
          const pt = toPair(p);
          if (pt) points.push(pt);
        }
      }
      break;
    case "LineString": {
      const line = toRing(geom.coordinates);
      if (line.length >= 2) lines.push(line);
      break;
    }
    case "MultiLineString":
      if (Array.isArray(geom.coordinates)) {
        for (const l of geom.coordinates) {
          const line = toRing(l);
          if (line.length >= 2) lines.push(line);
        }
      }
      break;
    case "Polygon":
      if (Array.isArray(geom.coordinates) && geom.coordinates.length > 0) {
        const outer = toRing(geom.coordinates[0]);
        if (outer.length >= 3) polygons.push(outer);
      }
      break;
    case "MultiPolygon":
      if (Array.isArray(geom.coordinates)) {
        for (const poly of geom.coordinates) {
          if (Array.isArray(poly) && poly.length > 0) {
            const outer = toRing(poly[0]);
            if (outer.length >= 3) polygons.push(outer);
          }
        }
      }
      break;
    case "GeometryCollection":
      if (Array.isArray(geom.geometries)) {
        for (const child of geom.geometries) {
          extractLinesAndPolygons(
            child as { type?: string; coordinates?: unknown; geometries?: unknown[] },
            points,
            lines,
            polygons,
          );
        }
      }
      break;
  }
}

/**
 * Pure-Node RGBA PNG rasterizer for Web/Standalone thematic map preview & export.
 * Zero external native dependencies (uses Node built-in `zlib`).
 */
export function renderThematicMapPng(
  spec: PrintJobSpecPayload,
  layers: RenderableGeoJsonLayer[],
): Buffer {
  const isHighRes = spec.page.dpi >= 200;
  const width = isHighRes ? 1600 : 960;
  const height = isHighRes ? 1120 : 640;
  const pad = Math.round(width * 0.06);
  const mapLeft = pad;
  const mapTop = pad;
  const mapRight = width - pad;
  const mapBottom = height - pad;
  const mapW = Math.max(1, mapRight - mapLeft);
  const mapH = Math.max(1, mapBottom - mapTop);

  const isDark = Boolean(spec.basemap.urlTemplate?.includes("dark"));
  const bg: [number, number, number] = isDark ? [15, 23, 42] : [248, 250, 252];
  const gridCol: [number, number, number] = isDark ? [30, 41, 59] : [226, 232, 240];
  const frameCol: [number, number, number] = isDark ? [71, 85, 105] : [148, 163, 184];

  const rgba = new Uint8Array(width * height * 4);
  for (let i = 0; i < width * height; i += 1) {
    rgba[i * 4] = bg[0];
    rgba[i * 4 + 1] = bg[1];
    rgba[i * 4 + 2] = bg[2];
    rgba[i * 4 + 3] = 255;
  }

  const blendPixel = (x: number, y: number, r: number, g: number, b: number, alpha: number) => {
    const ix = Math.round(x);
    const iy = Math.round(y);
    if (ix < 0 || ix >= width || iy < 0 || iy >= height) return;
    const idx = (iy * width + ix) * 4;
    const a = Math.max(0, Math.min(1, alpha));
    const inv = 1 - a;
    rgba[idx] = Math.round(r * a + rgba[idx]! * inv);
    rgba[idx + 1] = Math.round(g * a + rgba[idx + 1]! * inv);
    rgba[idx + 2] = Math.round(b * a + rgba[idx + 2]! * inv);
    rgba[idx + 3] = 255;
  };

  const drawLine = (
    x0: number,
    y0: number,
    x1: number,
    y1: number,
    col: [number, number, number],
    alpha: number,
    thick = 1,
  ) => {
    const dx = x1 - x0;
    const dy = y1 - y0;
    const steps = Math.max(1, Math.ceil(Math.max(Math.abs(dx), Math.abs(dy))));
    const half = Math.max(0, Math.floor((thick - 1) / 2));
    for (let s = 0; s <= steps; s += 1) {
      const px = x0 + (dx * s) / steps;
      const py = y0 + (dy * s) / steps;
      for (let ox = -half; ox <= half; ox += 1) {
        for (let oy = -half; oy <= half; oy += 1) {
          blendPixel(px + ox, py + oy, col[0], col[1], col[2], alpha);
        }
      }
    }
  };

  const fillPolygon = (pts: Array<[number, number]>, col: [number, number, number], alpha: number) => {
    if (pts.length < 3) return;
    let minY = height;
    let maxY = 0;
    for (const [, y] of pts) {
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    const yStart = Math.max(mapTop, Math.floor(minY));
    const yEnd = Math.min(mapBottom, Math.ceil(maxY));
    for (let y = yStart; y <= yEnd; y += 1) {
      const xs: number[] = [];
      for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
        const [xi, yi] = pts[i]!;
        const [xj, yj] = pts[j]!;
        if ((yi > y) !== (yj > y)) {
          xs.push(xi + ((y - yi) * (xj - xi)) / (yj - yi));
        }
      }
      xs.sort((a, b) => a - b);
      for (let k = 0; k + 1 < xs.length; k += 2) {
        const x0 = Math.max(mapLeft, Math.floor(xs[k]!));
        const x1 = Math.min(mapRight, Math.ceil(xs[k + 1]!));
        for (let x = x0; x <= x1; x += 1) {
          blendPixel(x, y, col[0], col[1], col[2], alpha);
        }
      }
    }
  };

  // Subtle graticule grid
  const gridDivs = 6;
  for (let i = 1; i < gridDivs; i += 1) {
    const gx = mapLeft + (mapW * i) / gridDivs;
    const gy = mapTop + (mapH * i) / gridDivs;
    drawLine(gx, mapTop, gx, mapBottom, gridCol, 0.9, 1);
    drawLine(mapLeft, gy, mapRight, gy, gridCol, 0.9, 1);
  }

  // Compute unified projection bbox
  let [minX, minY, maxX, maxY] = spec.extent.bbox;
  if (!(maxX > minX) || !(maxY > minY)) {
    minX = 0;
    minY = 0;
    maxX = 1;
    maxY = 1;
  }
  const spanX = maxX - minX;
  const spanY = maxY - minY;
  const scale = Math.min((mapW * 0.92) / spanX, (mapH * 0.92) / spanY);
  const offX = mapLeft + (mapW - spanX * scale) * 0.5;
  const offY = mapTop + (mapH - spanY * scale) * 0.5;
  const project = (x: number, y: number): [number, number] => [
    offX + (x - minX) * scale,
    mapBottom - (offY - mapTop) - (y - minY) * scale,
  ];

  // Render vector layers
  const layerMap = new Map(layers.map((l) => [l.handleId, l]));
  for (const layerSpec of spec.layers) {
    if (!layerSpec.visible) continue;
    const data = layerMap.get(layerSpec.id);
    if (!data) continue;
    const palette = layerSpec.style.palette.length > 0 ? layerSpec.style.palette : [layerSpec.style.fillColor];
    const strokeCol = parseHexColor(layerSpec.style.strokeColor, [31, 41, 55]);
    const strokeThick = Math.max(1, Math.round(layerSpec.style.strokeWidth));

    data.features.forEach((feat, idx) => {
      const colorHex = palette[idx % palette.length] ?? layerSpec.style.fillColor;
      const fillCol = parseHexColor(colorHex);
      const pts: Array<[number, number]> = [];
      const lns: Array<Array<[number, number]>> = [];
      const polys: Array<Array<[number, number]>> = [];
      extractLinesAndPolygons(feat.geometry, pts, lns, polys);

      for (const poly of polys) {
        const projected = poly.map(([x, y]) => project(x, y));
        if (layerSpec.style.fillOpacity > 0) {
          fillPolygon(projected, fillCol, layerSpec.style.fillOpacity);
        }
        for (let i = 0; i + 1 < projected.length; i += 1) {
          drawLine(projected[i]![0], projected[i]![1], projected[i + 1]![0], projected[i + 1]![1], strokeCol, 0.9, strokeThick);
        }
      }
      for (const line of lns) {
        const projected = line.map(([x, y]) => project(x, y));
        for (let i = 0; i + 1 < projected.length; i += 1) {
          drawLine(projected[i]![0], projected[i]![1], projected[i + 1]![0], projected[i + 1]![1], fillCol, 0.95, Math.max(2, strokeThick));
        }
      }
      for (const [x, y] of pts) {
        const [px, py] = project(x, y);
        const r = Math.max(3, Math.round(strokeThick * 2.5));
        for (let ox = -r; ox <= r; ox += 1) {
          for (let oy = -r; oy <= r; oy += 1) {
            if (ox * ox + oy * oy <= r * r) {
              blendPixel(px + ox, py + oy, fillCol[0], fillCol[1], fillCol[2], 0.95);
            }
          }
        }
      }
    });
  }

  // Neatline frame
  drawLine(mapLeft, mapTop, mapRight, mapTop, frameCol, 1, 2);
  drawLine(mapRight, mapTop, mapRight, mapBottom, frameCol, 1, 2);
  drawLine(mapRight, mapBottom, mapLeft, mapBottom, frameCol, 1, 2);
  drawLine(mapLeft, mapBottom, mapLeft, mapTop, frameCol, 1, 2);

  // Cartographic north arrow (top-right inside neatline)
  if (spec.layout.showNorthArrow) {
    const nx = mapRight - 28;
    const ny = mapTop + 34;
    const arrowCol: [number, number, number] = isDark ? [226, 232, 240] : [30, 41, 59];
    fillPolygon([[nx, ny - 16], [nx - 7, ny + 8], [nx, ny + 2]], arrowCol, 0.95);
    fillPolygon([[nx, ny - 16], [nx + 7, ny + 8], [nx, ny + 2]], frameCol, 0.75);
  }

  // Scale bar (bottom-left inside neatline)
  if (spec.layout.showScaleBar) {
    const sx = mapLeft + 20;
    const sy = mapBottom - 20;
    const barW = Math.round(mapW * 0.14);
    const barCol: [number, number, number] = isDark ? [226, 232, 240] : [30, 41, 59];
    drawLine(sx, sy, sx + barW, sy, barCol, 1, 3);
    drawLine(sx, sy - 5, sx, sy + 5, barCol, 1, 2);
    drawLine(sx + barW, sy - 5, sx + barW, sy + 5, barCol, 1, 2);
  }

  // Legend color ramp swatches (bottom-right inside neatline)
  if (spec.layout.showLegend && spec.layers.length > 0) {
    const palette = spec.layers[0]!.style.palette;
    const sw = 18;
    const sh = 12;
    const lx = mapRight - 20 - palette.length * (sw + 4);
    const ly = mapBottom - 26;
    palette.forEach((hex, idx) => {
      const col = parseHexColor(hex);
      const x0 = lx + idx * (sw + 4);
      fillPolygon([[x0, ly], [x0 + sw, ly], [x0 + sw, ly + sh], [x0, ly + sh]], col, 0.95);
    });
  }

  return encodeRgbaPng(width, height, rgba);
}

export function renderThematicMapSvg(
  spec: PrintJobSpecPayload,
  layers: RenderableGeoJsonLayer[],
): string {
  const width = 1200;
  const height = 800;
  const pad = 64;
  const mapW = width - pad * 2;
  const mapH = height - pad * 2;
  const isDark = Boolean(spec.basemap.urlTemplate?.includes("dark"));
  const bg = isDark ? "#0f172a" : "#f8fafc";
  const fg = isDark ? "#e2e8f0" : "#1e293b";
  let [minX, minY, maxX, maxY] = spec.extent.bbox;
  if (!(maxX > minX) || !(maxY > minY)) {
    minX = 0; minY = 0; maxX = 1; maxY = 1;
  }
  const scale = Math.min((mapW * 0.92) / (maxX - minX), (mapH * 0.92) / (maxY - minY));
  const offX = pad + (mapW - (maxX - minX) * scale) * 0.5;
  const offY = pad + (mapH - (maxY - minY) * scale) * 0.5;
  const proj = (x: number, y: number) =>
    `${(offX + (x - minX) * scale).toFixed(2)},${(height - offY - (y - minY) * scale).toFixed(2)}`;

  const parts: string[] = [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">`,
    `<rect width="${width}" height="${height}" fill="${bg}"/>`,
    `<rect x="${pad}" y="${pad}" width="${mapW}" height="${mapH}" fill="none" stroke="#94a3b8" stroke-width="1.5"/>`,
  ];
  const layerMap = new Map(layers.map((l) => [l.handleId, l]));
  for (const ls of spec.layers) {
    if (!ls.visible) continue;
    const data = layerMap.get(ls.id);
    if (!data) continue;
    const palette = ls.style.palette.length > 0 ? ls.style.palette : [ls.style.fillColor];
    data.features.forEach((feat, idx) => {
      const fill = palette[idx % palette.length] ?? ls.style.fillColor;
      const pts: Array<[number, number]> = [];
      const lns: Array<Array<[number, number]>> = [];
      const polys: Array<Array<[number, number]>> = [];
      extractLinesAndPolygons(feat.geometry, pts, lns, polys);
      for (const poly of polys) {
        parts.push(`<polygon points="${poly.map(([x, y]) => proj(x, y)).join(" ")}" fill="${fill}" fill-opacity="${ls.style.fillOpacity}" stroke="${ls.style.strokeColor}" stroke-width="${ls.style.strokeWidth}"/>`);
      }
      for (const line of lns) {
        parts.push(`<polyline points="${line.map(([x, y]) => proj(x, y)).join(" ")}" fill="none" stroke="${fill}" stroke-width="${Math.max(2, ls.style.strokeWidth)}"/>`);
      }
      for (const [x, y] of pts) {
        const [cx, cy] = proj(x, y).split(",");
        parts.push(`<circle cx="${cx}" cy="${cy}" r="4" fill="${fill}" stroke="${ls.style.strokeColor}" stroke-width="1"/>`);
      }
    });
  }
  if (spec.layout.showTitle && spec.title) {
    const safeTitle = spec.title.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    parts.push(`<text x="${pad}" y="${pad - 20}" fill="${fg}" font-family="sans-serif" font-size="22" font-weight="700">${safeTitle}</text>`);
  }
  parts.push("</svg>");
  return parts.join("\n");
}
