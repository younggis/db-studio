import {
  detectMapCrsKind,
  lonLatToMercator,
  mercatorToLonLat,
  WEB_MERCATOR_MAX_LAT,
  type BasemapLayerConfig,
} from "./basemap-store";
import type {
  OutputFormat,
  PreviewSampleFeature,
  PrintBasemapSpec,
  PrintEstimateResult,
  PrintJobSpec,
  PrintLayerSource,
  PrintLayerSpec,
  PrintSymbolSpec,
} from "./map-print-types";

export const WEB_INLINE_MAX_FEATURES = 2_000;
export const WEB_INLINE_MAX_BYTES = 4 * 1024 * 1024;
export const MAX_VIEWFINDER_SAMPLES = 200;

export interface PaperPreset {
  id: string;
  label: string;
  widthMm: number;
  heightMm: number;
}

export const PAPER_PRESETS: PaperPreset[] = [
  { id: "wall_1m", label: "1m × 1m 墙图 (推荐)", widthMm: 1000, heightMm: 1000 },
  { id: "a4", label: "A4 (210 × 297 mm)", widthMm: 210, heightMm: 297 },
  { id: "a3", label: "A3 (297 × 420 mm)", widthMm: 297, heightMm: 420 },
  { id: "a2", label: "A2 (420 × 594 mm)", widthMm: 420, heightMm: 594 },
  { id: "a1", label: "A1 (594 × 841 mm)", widthMm: 594, heightMm: 841 },
  { id: "a0", label: "A0 (841 × 1189 mm)", widthMm: 841, heightMm: 1189 },
  { id: "custom", label: "自定义尺寸", widthMm: 1000, heightMm: 1000 },
];

export const DPI_PRESETS = [72, 150, 254, 300, 600] as const;

export const SCALE_PRESETS = [
  5_000,
  10_000,
  25_000,
  50_000,
  100_000,
  250_000,
  500_000,
  1_000_000,
] as const;

export const LINE_DASH_PRESETS: Array<{ id: string; label: string; dashArrayMm: number[] }> = [
  { id: "solid", label: "实线", dashArrayMm: [] },
  { id: "dashed", label: "虚线 [3, 2]", dashArrayMm: [3, 2] },
  { id: "dotted", label: "点线 [1, 1.5]", dashArrayMm: [1, 1.5] },
  { id: "dashdot", label: "点划线 [4, 1.5, 1, 1.5]", dashArrayMm: [4, 1.5, 1, 1.5] },
];

export const OUTPUT_FORMAT_EXTENSION: Record<OutputFormat, string> = {
  png: ".png",
  jpeg: ".jpg",
  geotiff: ".tif",
  pdf: ".pdf",
};

export function mmToPx(mm: number, dpi: number): number {
  if (!Number.isFinite(mm) || !Number.isFinite(dpi) || mm <= 0 || dpi <= 0) return 100;
  return Math.max(1, Math.round((mm / 25.4) * dpi));
}

export function pxToMm(px: number, dpi: number): number {
  if (!Number.isFinite(px) || !Number.isFinite(dpi) || px <= 0 || dpi <= 0) return 100;
  return Math.round(((px * 25.4) / dpi) * 10) / 10;
}

export function pxToDpi(px: number, mm: number): number {
  if (!Number.isFinite(px) || !Number.isFinite(mm) || px <= 0 || mm <= 0) return 254;
  return Math.round((px * 25.4) / mm);
}

export function detectPaperPresetId(widthMm: number, heightMm: number): string {
  for (const preset of PAPER_PRESETS) {
    if (preset.id === "custom") continue;
    const sameOrder = Math.abs(preset.widthMm - widthMm) < 0.2 && Math.abs(preset.heightMm - heightMm) < 0.2;
    const swapped = Math.abs(preset.widthMm - heightMm) < 0.2 && Math.abs(preset.heightMm - widthMm) < 0.2;
    if (sameOrder || swapped) return preset.id;
  }
  return "custom";
}

export function normalizeOutputPathExtension(filePath: string, format: OutputFormat): string {
  const trimmed = filePath.trim();
  if (!trimmed) return "";
  const ext = OUTPUT_FORMAT_EXTENSION[format];
  const validExts = format === "jpeg"
    ? [".jpg", ".jpeg"]
    : format === "geotiff"
      ? [".tif", ".tiff"]
      : [ext];
  const lower = trimmed.toLowerCase();
  if (validExts.some((candidate) => lower.endsWith(candidate))) {
    return trimmed;
  }
  const lastSlash = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  const lastDot = trimmed.lastIndexOf(".");
  if (lastDot > lastSlash + 1) {
    return `${trimmed.slice(0, lastDot)}${ext}`;
  }
  return `${trimmed}${ext}`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let val = bytes;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val >= 100 || idx === 0 ? Math.round(val) : val.toFixed(1)} ${units[idx]}`;
}

export function formatDurationMs(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "0 ms";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  const min = Math.floor(ms / 60_000);
  const sec = ((ms % 60_000) / 1000).toFixed(1);
  return `${min}m ${sec}s`;
}

export function basemapConfigToPrintSpec(cfg: BasemapLayerConfig): PrintBasemapSpec {
  const subdomains = (cfg.subdomains ?? "")
    .split(/[,;\s]+/)
    .map((item) => item.trim())
    .filter(Boolean);
  const minZoom = Math.max(0, Math.min(22, Math.floor(cfg.minZoom ?? 0)));
  const maxZoom = Math.max(minZoom, Math.min(22, Math.floor(cfg.maxZoom ?? 19)));
  return {
    enabled: true,
    urlTemplate: cfg.urlTemplate.trim(),
    subdomains,
    zoomMode: "auto",
    fixedZoom: null,
    minZoom,
    maxZoom,
    opacity: typeof cfg.opacity === "number" && Number.isFinite(cfg.opacity)
      ? Math.max(0, Math.min(1, cfg.opacity))
      : 1,
    headers: {},
    maxConcurrency: 6,
    timeoutSec: 15,
    retries: 2,
    cacheDir: null,
  };
}

export function createEmptyBasemapSpec(): PrintBasemapSpec {
  return {
    enabled: false,
    urlTemplate: "",
    subdomains: [],
    zoomMode: "auto",
    fixedZoom: null,
    minZoom: 0,
    maxZoom: 19,
    opacity: 1,
    headers: {},
    maxConcurrency: 6,
    timeoutSec: 15,
    retries: 2,
    cacheDir: null,
  };
}

export function createDefaultSymbol(kind: "point" | "line" | "polygon" = "point"): PrintSymbolSpec {
  if (kind === "line") {
    return {
      type: "line",
      color: "#1677ff",
      widthMm: 0.6,
      dashArrayMm: [],
      lineCap: "round",
      lineJoin: "round",
    };
  }
  if (kind === "polygon") {
    return {
      type: "polygon",
      fillColor: "#1677ff",
      fillOpacity: 0.35,
      strokeColor: "#0958d9",
      strokeWidthMm: 0.5,
      dashArrayMm: [],
    };
  }
  return {
    type: "point",
    shape: "circle",
    iconPath: null,
    sizeMm: 4.0,
    rotationDeg: 0,
    color: "#1677ff",
    strokeColor: "#ffffff",
    strokeWidthMm: 0.4,
  };
}

export function createDefaultLayerSpec(
  source: PrintLayerSource,
  name: string,
  geometryKind: "point" | "line" | "polygon" = "point",
): PrintLayerSpec {
  const id = globalThis.crypto?.randomUUID?.()
    ?? `layer-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  return {
    id,
    name: name.trim() || "矢量图层",
    visible: true,
    opacity: 1.0,
    source,
    style: {
      kind: "single",
      field: null,
      classificationMethod: null,
      defaultSymbol: createDefaultSymbol(geometryKind),
      rules: [],
    },
    label: {
      enabled: false,
      field: "",
      fontFamily: null,
      fontSizePt: 10.0,
      color: "#1f2937",
      haloColor: "#ffffff",
      haloWidthMm: 0.5,
      offsetXMm: 0,
      offsetYMm: 0,
      allowOverlap: false,
    },
  };
}

export function createDefaultPrintJobSpec(basemap?: BasemapLayerConfig | null): PrintJobSpec {
  return {
    version: 1,
    title: "",
    subtitle: "",
    extent: {
      mode: "bbox",
      crs: "EPSG:4326",
      minX: 116.2,
      minY: 39.8,
      maxX: 116.5,
      maxY: 40.0,
      centerLon: 116.35,
      centerLat: 39.9,
      scaleDenominator: 50_000,
    },
    page: {
      widthMm: 1000,
      heightMm: 1000,
      dpi: 254,
      marginMm: 12,
    },
    output: {
      path: "",
      format: "png",
      jpegQuality: 90,
      geotiffCompression: "lzw",
      transparentBackground: false,
      backgroundColor: "#ffffff",
    },
    basemap: basemap ? basemapConfigToPrintSpec(basemap) : createEmptyBasemapSpec(),
    layers: [],
    layout: {
      showTitle: true,
      showLegend: true,
      legendPosition: "bottom-right",
      showScaleBar: true,
      scaleBarPosition: "bottom-left",
      showNorthArrow: true,
      northArrowPosition: "top-right",
      showBorder: true,
      showGraticule: false,
      titleFontSizePt: 18,
      titleColor: "#111827",
      subtitleFontSizePt: 11,
      subtitleColor: "#4b5563",
      legendScale: 1.0,
      legendOffsetMm: 4.0,
      scaleBarScale: 1.0,
      scaleBarOffsetMm: 4.0,
      northArrowScale: 1.0,
      northArrowOffsetMm: 4.0,
    },
  };
}

/**
 * Contract order: `spec.layers[0]` is bottom-most, `spec.layers[n - 1]` is top-most.
 * UI order: row 0 is top-most, row `n - 1` is bottom-most.
 */
export function reverseLayersForUi<T>(layers: readonly T[]): T[] {
  return [...layers].reverse();
}

export function reverseLayersForSpec<T>(uiLayers: readonly T[]): T[] {
  return [...uiLayers].reverse();
}

export function computeBboxFromCenterScale(
  centerLon: number,
  centerLat: number,
  scaleDenominator: number,
  widthMm: number,
  heightMm: number,
): [number, number, number, number] {
  const clampedLat = Math.max(-WEB_MERCATOR_MAX_LAT, Math.min(WEB_MERCATOR_MAX_LAT, centerLat));
  const centerM = lonLatToMercator(centerLon, clampedLat);
  const cosLat = Math.max(0.05, Math.cos((clampedLat * Math.PI) / 180));
  const groundW = (Math.max(10, widthMm) / 1000) * Math.max(1, scaleDenominator);
  const groundH = (Math.max(10, heightMm) / 1000) * Math.max(1, scaleDenominator);
  const halfMx = (groundW * 0.5) / cosLat;
  const halfMy = (groundH * 0.5) / cosLat;
  const sw = mercatorToLonLat(centerM.x - halfMx, centerM.y - halfMy);
  const ne = mercatorToLonLat(centerM.x + halfMx, centerM.y + halfMy);
  return [
    Number(Math.max(-180, sw.lon).toFixed(6)),
    Number(Math.max(-85.051129, sw.lat).toFixed(6)),
    Number(Math.min(180, ne.lon).toFixed(6)),
    Number(Math.min(85.051129, ne.lat).toFixed(6)),
  ];
}

export function computeCenterScaleFromBbox(
  minX: number,
  minY: number,
  maxX: number,
  maxY: number,
  widthMm: number,
): { centerLon: number; centerLat: number; scaleDenominator: number } {
  const centerLon = Number(((minX + maxX) / 2).toFixed(6));
  const centerLat = Number(((minY + maxY) / 2).toFixed(6));
  const sw = lonLatToMercator(minX, minY);
  const ne = lonLatToMercator(maxX, maxY);
  const cosLat = Math.max(0.05, Math.cos((centerLat * Math.PI) / 180));
  const groundW = Math.max(1, (ne.x - sw.x) * cosLat);
  const scaleDenominator = Math.max(100, Math.round(groundW / (Math.max(10, widthMm) / 1000)));
  return { centerLon, centerLat, scaleDenominator };
}

export function computeUnionBounds(
  boundsList: Array<[number, number, number, number] | undefined | null>,
  padRatio = 0.05,
): [number, number, number, number] | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const b of boundsList) {
    if (!b || b.length !== 4 || b.some((v) => !Number.isFinite(v))) continue;
    minX = Math.min(minX, b[0]);
    minY = Math.min(minY, b[1]);
    maxX = Math.max(maxX, b[2]);
    maxY = Math.max(maxY, b[3]);
  }
  if (!Number.isFinite(minX)) return null;
  const spanX = Math.max(maxX - minX, 0.001);
  const spanY = Math.max(maxY - minY, 0.001);
  const padX = spanX * padRatio;
  const padY = spanY * padRatio;
  return [
    Number((minX - padX).toFixed(6)),
    Number((minY - padY).toFixed(6)),
    Number((maxX + padX).toFixed(6)),
    Number((maxY + padY).toFixed(6)),
  ];
}

function sampleRingOrLine(coords: unknown, maxPts = 24): Array<[number, number]> {
  if (!Array.isArray(coords) || coords.length === 0) return [];
  const raw: Array<[number, number]> = [];
  for (const item of coords) {
    if (Array.isArray(item) && typeof item[0] === "number" && typeof item[1] === "number") {
      if (Number.isFinite(item[0]) && Number.isFinite(item[1])) {
        raw.push([item[0], item[1]]);
      }
    }
  }
  if (raw.length <= maxPts) return raw;
  const out: Array<[number, number]> = [];
  for (let i = 0; i < maxPts; i += 1) {
    const idx = Math.round((i * (raw.length - 1)) / (maxPts - 1));
    out.push(raw[idx]!);
  }
  return out;
}

export function extractSamplesFromGeometry(
  geometry: unknown,
  samples: PreviewSampleFeature[],
  budget: { remaining: number },
  boundsAcc: { minX: number; minY: number; maxX: number; maxY: number },
  color?: string,
): void {
  if (budget.remaining <= 0 || !geometry || typeof geometry !== "object") return;
  const geom = geometry as { type?: unknown; coordinates?: unknown; geometries?: unknown };
  const gType = typeof geom.type === "string" ? geom.type : "";
  const expandBounds = (pts: Array<[number, number]>) => {
    for (const [x, y] of pts) {
      boundsAcc.minX = Math.min(boundsAcc.minX, x);
      boundsAcc.minY = Math.min(boundsAcc.minY, y);
      boundsAcc.maxX = Math.max(boundsAcc.maxX, x);
      boundsAcc.maxY = Math.max(boundsAcc.maxY, y);
    }
  };

  if (gType === "Point" && Array.isArray(geom.coordinates)) {
    const [x, y] = geom.coordinates as unknown[];
    if (typeof x === "number" && typeof y === "number" && Number.isFinite(x) && Number.isFinite(y)) {
      const pts: Array<[number, number]> = [[x, y]];
      expandBounds(pts);
      samples.push({ kind: "point", points: pts, color });
      budget.remaining -= 1;
    }
  } else if (gType === "MultiPoint" && Array.isArray(geom.coordinates)) {
    const pts = sampleRingOrLine(geom.coordinates, Math.min(12, budget.remaining));
    if (pts.length > 0) {
      expandBounds(pts);
      for (const pt of pts) {
        if (budget.remaining <= 0) break;
        samples.push({ kind: "point", points: [pt], color });
        budget.remaining -= 1;
      }
    }
  } else if (gType === "LineString" && Array.isArray(geom.coordinates)) {
    const pts = sampleRingOrLine(geom.coordinates, 24);
    if (pts.length >= 2) {
      expandBounds(pts);
      samples.push({ kind: "line", points: pts, color });
      budget.remaining -= 1;
    }
  } else if (gType === "MultiLineString" && Array.isArray(geom.coordinates)) {
    for (const line of geom.coordinates) {
      if (budget.remaining <= 0) break;
      const pts = sampleRingOrLine(line, 20);
      if (pts.length >= 2) {
        expandBounds(pts);
        samples.push({ kind: "line", points: pts, color });
        budget.remaining -= 1;
      }
    }
  } else if (gType === "Polygon" && Array.isArray(geom.coordinates)) {
    const outer = geom.coordinates[0];
    const pts = sampleRingOrLine(outer, 24);
    if (pts.length >= 3) {
      expandBounds(pts);
      samples.push({ kind: "polygon", points: pts, color });
      budget.remaining -= 1;
    }
  } else if (gType === "MultiPolygon" && Array.isArray(geom.coordinates)) {
    for (const poly of geom.coordinates) {
      if (budget.remaining <= 0) break;
      const outer = Array.isArray(poly) ? poly[0] : undefined;
      const pts = sampleRingOrLine(outer, 20);
      if (pts.length >= 3) {
        expandBounds(pts);
        samples.push({ kind: "polygon", points: pts, color });
        budget.remaining -= 1;
      }
    }
  } else if (gType === "GeometryCollection") {
    const children = Array.isArray(geom.geometries)
      ? geom.geometries
      : (Array.isArray(geom.coordinates) ? geom.coordinates : []);
    for (const child of children) {
      if (budget.remaining <= 0) break;
      extractSamplesFromGeometry(child, samples, budget, boundsAcc, color);
    }
  }
}

export function extractViewfinderSamplesFromGeoJson(
  featureCollection: Record<string, unknown>,
  maxFeatures = MAX_VIEWFINDER_SAMPLES,
  color?: string,
): { samples: PreviewSampleFeature[]; bounds?: [number, number, number, number] } {
  const rawFeatures = Array.isArray(featureCollection.features) ? featureCollection.features : [];
  const samples: PreviewSampleFeature[] = [];
  const budget = { remaining: Math.max(1, Math.min(MAX_VIEWFINDER_SAMPLES, maxFeatures)) };
  const boundsAcc = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity };
  const step = rawFeatures.length > budget.remaining ? rawFeatures.length / budget.remaining : 1;

  for (let i = 0; i < rawFeatures.length && budget.remaining > 0; i += step) {
    const feat = rawFeatures[Math.floor(i)] as { geometry?: unknown } | undefined;
    if (feat?.geometry) {
      extractSamplesFromGeometry(feat.geometry, samples, budget, boundsAcc, color);
    }
  }

  const bounds: [number, number, number, number] | undefined = Number.isFinite(boundsAcc.minX)
    ? [boundsAcc.minX, boundsAcc.minY, boundsAcc.maxX, boundsAcc.maxY]
    : undefined;
  return { samples, bounds };
}

export function parseLoadedTemplateJson(rawJson: string): { spec: PrintJobSpec; warnings: string[] } {
  const parsed = JSON.parse(rawJson) as Partial<PrintJobSpec> | null;
  if (!parsed || typeof parsed !== "object") {
    throw new Error("模板文件不是有效的 JSON 对象。");
  }
  const base = createDefaultPrintJobSpec(null);
  const warnings: string[] = [];

  const basemapRaw = (parsed.basemap ?? {}) as Partial<PrintBasemapSpec>;
  const urlTemplate = typeof basemapRaw.urlTemplate === "string" ? basemapRaw.urlTemplate : "";
  const basemapEnabled = typeof basemapRaw.enabled === "boolean"
    ? basemapRaw.enabled
    : Boolean(urlTemplate.trim());

  const layersRaw = Array.isArray(parsed.layers) ? parsed.layers : [];
  const layers: PrintLayerSpec[] = layersRaw.map((item, idx) => {
    const l = (item ?? {}) as Partial<PrintLayerSpec>;
    return {
      id: typeof l.id === "string" && l.id ? l.id : `tpl-layer-${idx + 1}`,
      name: typeof l.name === "string" && l.name ? l.name : `图层 ${idx + 1}`,
      visible: l.visible !== false,
      opacity: typeof l.opacity === "number" ? l.opacity : 1,
      source: l.source ?? { kind: "localFile", path: "" },
      style: {
        kind: l.style?.kind ?? "single",
        field: l.style?.field ?? null,
        classificationMethod: l.style?.classificationMethod ?? null,
        defaultSymbol: l.style?.defaultSymbol ?? createDefaultSymbol("point"),
        rules: Array.isArray(l.style?.rules) ? l.style!.rules : [],
      },
      label: {
        ...createDefaultLayerSpec({ kind: "localFile", path: "" }, "tmp").label,
        ...(l.label ?? {}),
      },
    };
  });

  if (parsed.version !== undefined && parsed.version !== 1) {
    warnings.push(`模板版本号为 ${String(parsed.version)}，已按 v1 兼容字段导入。`);
  }

  const spec: PrintJobSpec = {
    version: 1,
    title: typeof parsed.title === "string" ? parsed.title : "",
    subtitle: typeof parsed.subtitle === "string" ? parsed.subtitle : "",
    extent: { ...base.extent, ...(parsed.extent ?? {}) },
    page: { ...base.page, ...(parsed.page ?? {}) },
    output: { ...base.output, ...(parsed.output ?? {}) },
    basemap: {
      ...base.basemap,
      ...basemapRaw,
      enabled: basemapEnabled,
      subdomains: Array.isArray(basemapRaw.subdomains) ? basemapRaw.subdomains : [],
      headers: basemapRaw.headers && typeof basemapRaw.headers === "object" ? basemapRaw.headers : {},
    },
    layers,
    layout: { ...base.layout, ...(parsed.layout ?? {}) },
  };

  return { spec, warnings };
}

export interface MissingAssetsResult {
  missingSourceLayerIds: Set<string>;
  missingIconLayerIds: Set<string>;
}

export function findMissingAssetsFromEstimate(
  spec: PrintJobSpec,
  estimate: PrintEstimateResult | null,
): MissingAssetsResult {
  const missingSourceLayerIds = new Set<string>();
  const missingIconLayerIds = new Set<string>();
  if (!estimate) return { missingSourceLayerIds, missingIconLayerIds };

  for (const issue of estimate.issues) {
    if (issue.code !== "ERR_SOURCE_FILE_MISSING") continue;
    const isIconIssue = Boolean(
      (issue.field && issue.field.includes("iconPath"))
      || issue.message.includes("图标"),
    );

    let matchedByField = false;
    if (issue.field) {
      const m = /^layers\[(\d+)\]/.exec(issue.field);
      if (m) {
        const layer = spec.layers[Number(m[1])];
        if (layer) {
          matchedByField = true;
          if (isIconIssue) missingIconLayerIds.add(layer.id);
          else missingSourceLayerIds.add(layer.id);
        }
      }
    }

    if (!matchedByField) {
      for (const layer of spec.layers) {
        if (
          (layer.source.kind === "localFile" || layer.source.kind === "geojsonFile")
          && layer.source.path
          && issue.message.includes(layer.source.path)
        ) {
          missingSourceLayerIds.add(layer.id);
        }
        if (
          layer.style.defaultSymbol.type === "point"
          && layer.style.defaultSymbol.iconPath
          && issue.message.includes(layer.style.defaultSymbol.iconPath)
        ) {
          missingIconLayerIds.add(layer.id);
        }
      }
    }
  }
  return { missingSourceLayerIds, missingIconLayerIds };
}

export function findMissingLayerIdsFromEstimate(
  spec: PrintJobSpec,
  estimate: PrintEstimateResult | null,
): Set<string> {
  const { missingSourceLayerIds, missingIconLayerIds } = findMissingAssetsFromEstimate(spec, estimate);
  return new Set([...missingSourceLayerIds, ...missingIconLayerIds]);
}

export function normalizeExtentToWgs84(
  extent: { minX: number; minY: number; maxX: number; maxY: number } | null | undefined,
  crsText?: string | null,
): [number, number, number, number] | null {
  if (!extent) return null;
  const { minX, minY, maxX, maxY } = extent;
  if (![minX, minY, maxX, maxY].every(Number.isFinite)) return null;
  const kind = detectMapCrsKind({ crsText: crsText ?? undefined, bounds: extent });
  if (kind === "4326") {
    return [minX, minY, maxX, maxY];
  }
  if (kind === "3857") {
    const sw = mercatorToLonLat(minX, minY);
    const ne = mercatorToLonLat(maxX, maxY);
    return [
      Number(sw.lon.toFixed(6)),
      Number(sw.lat.toFixed(6)),
      Number(ne.lon.toFixed(6)),
      Number(ne.lat.toFixed(6)),
    ];
  }
  return null;
}
