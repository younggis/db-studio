// Local basemap configuration store and Web Mercator (EPSG:3857) Google XYZ
// tile math shared by SQL SpatialResultPanel and GIS Exchange GisPreviewMap.

export interface BasemapLayerConfig {
  id: string;
  name: string;
  urlTemplate: string;
  subdomains?: string;
  minZoom?: number;
  maxZoom?: number;
  opacity?: number;
  enabled: boolean;
}

export interface BasemapExample {
  name: string;
  urlTemplate: string;
  subdomains?: string;
  minZoom: number;
  maxZoom: number;
  description: string;
}

export const BASEMAP_STORAGE_KEY = "db-studio:basemaps:v1";
export const BASEMAP_ACTIVE_STORAGE_KEY = "db-studio:basemap-active:v1";
export const BASEMAPS_CHANGED_EVENT = "db-studio:basemaps-changed";

export const WEB_MERCATOR_HALF_WORLD = 20037508.342789244;
export const WEB_MERCATOR_MAX_LAT = 85.0511287798066;

export const BASEMAP_EXAMPLES: BasemapExample[] = [
  {
    name: "OpenStreetMap 标准底图",
    urlTemplate: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
    minZoom: 0,
    maxZoom: 19,
    description: "OSM 官方标准 XYZ 切片（Web 墨卡托 / Google 切片规则）",
  },
  {
    name: "OpenStreetMap（多子域样例）",
    urlTemplate: "https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png",
    subdomains: "a,b,c",
    minZoom: 0,
    maxZoom: 19,
    description: "支持 {s} 子域轮询的 XYZ 切片模板样例",
  },
  {
    name: "内网自定义 XYZ 底图（样例）",
    urlTemplate: "http://10.0.0.10:8080/tiles/{z}/{x}/{y}.png",
    minZoom: 0,
    maxZoom: 18,
    description: "局域网自建瓦片服务示例（请替换为实际内网地址）",
  },
];

function sanitizeConfig(raw: unknown, index: number): BasemapLayerConfig | null {
  if (!raw || typeof raw !== "object") return null;
  const item = raw as Partial<BasemapLayerConfig>;
  const name = typeof item.name === "string" ? item.name.trim() : "";
  const urlTemplate = typeof item.urlTemplate === "string" ? item.urlTemplate.trim() : "";
  if (!name && !urlTemplate) return null;
  const minZoom = typeof item.minZoom === "number" && Number.isFinite(item.minZoom)
    ? Math.max(0, Math.min(22, Math.floor(item.minZoom)))
    : 0;
  const maxZoom = typeof item.maxZoom === "number" && Number.isFinite(item.maxZoom)
    ? Math.max(minZoom, Math.min(22, Math.floor(item.maxZoom)))
    : 19;
  const opacity = typeof item.opacity === "number" && Number.isFinite(item.opacity)
    ? Math.max(0.1, Math.min(1, item.opacity))
    : 1;
  return {
    id: typeof item.id === "string" && item.id.trim() ? item.id.trim() : `basemap-${index + 1}`,
    name: name || `底图 ${index + 1}`,
    urlTemplate,
    subdomains: typeof item.subdomains === "string" ? item.subdomains.trim() : "",
    minZoom,
    maxZoom,
    opacity,
    enabled: item.enabled !== false,
  };
}

export function loadBasemaps(): BasemapLayerConfig[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(BASEMAP_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed
      .map((item, idx) => sanitizeConfig(item, idx))
      .filter((item): item is BasemapLayerConfig => item !== null);
  } catch {
    return [];
  }
}

export function saveBasemaps(items: BasemapLayerConfig[]): BasemapLayerConfig[] {
  const cleaned = items
    .map((item, idx) => sanitizeConfig(item, idx))
    .filter((item): item is BasemapLayerConfig => item !== null);
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(BASEMAP_STORAGE_KEY, JSON.stringify(cleaned));
      window.dispatchEvent(new CustomEvent(BASEMAPS_CHANGED_EVENT));
    } catch { /* ignore storage quota errors */ }
  }
  return cleaned;
}

export function loadActiveBasemapId(): string {
  if (typeof window === "undefined") return "";
  try {
    return window.localStorage.getItem(BASEMAP_ACTIVE_STORAGE_KEY) ?? "";
  } catch {
    return "";
  }
}

export function saveActiveBasemapId(id: string): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(BASEMAP_ACTIVE_STORAGE_KEY, id);
  } catch { /* ignore */ }
}

export function validateXyzUrlTemplate(urlTemplate: string): string | null {
  const trimmed = urlTemplate.trim();
  if (!trimmed) return "请输入切片 URL 模板。";
  if (!/^https?:\/\//i.test(trimmed)) return "切片 URL 必须以 http:// 或 https:// 开头。";
  if (!trimmed.includes("{z}") || !trimmed.includes("{x}") || !trimmed.includes("{y}")) {
    return "切片 URL 模板必须包含 {z}、{x} 和 {y} 占位符（Google XYZ 切片规则）。";
  }
  return null;
}

export function lonLatToMercator(lon: number, lat: number): { x: number; y: number } {
  const clampedLat = Math.max(-WEB_MERCATOR_MAX_LAT, Math.min(WEB_MERCATOR_MAX_LAT, lat));
  const x = (lon * WEB_MERCATOR_HALF_WORLD) / 180;
  const rad = (clampedLat * Math.PI) / 180;
  const y = (Math.log(Math.tan(Math.PI / 4 + rad / 2)) * WEB_MERCATOR_HALF_WORLD) / Math.PI;
  return { x, y };
}

export function mercatorToLonLat(x: number, y: number): { lon: number; lat: number } {
  const lon = (x / WEB_MERCATOR_HALF_WORLD) * 180;
  const lat = ((2 * Math.atan(Math.exp((y * Math.PI) / WEB_MERCATOR_HALF_WORLD)) - Math.PI / 2) * 180) / Math.PI;
  return { lon, lat };
}

export type MapCrsKind = "4326" | "3857" | "other";

export function detectMapCrsKind(options: {
  srid?: number | null;
  crsText?: string;
  bounds?: { minX: number; minY: number; maxX: number; maxY: number };
}): MapCrsKind {
  const { srid, crsText, bounds } = options;
  if (srid === 3857 || srid === 900913 || srid === 3785) return "3857";
  if (srid === 4326 || srid === 4490) return "4326";
  if (crsText) {
    if (/(?:3857|900913|3785|pseudo.?mercator|web.?mercator)/i.test(crsText)) return "3857";
    if (/(?:4326|4490|wgs.?84|cgcs2000)/i.test(crsText)) return "4326";
  }
  if (bounds) {
    if (bounds.minX >= -185 && bounds.maxX <= 185 && bounds.minY >= -92 && bounds.maxY <= 92) {
      return "4326";
    }
    if (
      Math.abs(bounds.minX) <= WEB_MERCATOR_HALF_WORLD * 1.05
      && Math.abs(bounds.maxX) <= WEB_MERCATOR_HALF_WORLD * 1.05
      && Math.abs(bounds.minY) <= WEB_MERCATOR_HALF_WORLD * 1.05
      && Math.abs(bounds.maxY) <= WEB_MERCATOR_HALF_WORLD * 1.05
      && (Math.abs(bounds.maxX) > 1000 || Math.abs(bounds.maxY) > 1000)
    ) {
      return "3857";
    }
  }
  return "other";
}

export interface XyzTileSpec {
  key: string;
  z: number;
  x: number;
  y: number;
  minMx: number;
  maxMx: number;
  minMy: number;
  maxMy: number;
  url: string;
}

export function formatXyzTileUrl(config: BasemapLayerConfig, z: number, x: number, y: number): string {
  const subs = (config.subdomains ?? "")
    .split(/[,;\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const sub = subs.length > 0 ? subs[Math.abs(x + y) % subs.length]! : "a";
  return config.urlTemplate
    .replaceAll("{z}", String(z))
    .replaceAll("{x}", String(x))
    .replaceAll("{y}", String(y))
    .replaceAll("{s}", sub);
}

/**
 * Compute visible Google XYZ tiles (Web Mercator EPSG:3857) for a viewport
 * showing `mercatorExtent` across `viewportWidth` x `viewportHeight` pixels.
 */
export function computeVisibleXyzTiles(
  config: BasemapLayerConfig,
  mercatorExtent: { minX: number; minY: number; maxX: number; maxY: number },
  viewportWidth: number,
  viewportHeight: number,
  maxTiles = 96,
): XyzTileSpec[] {
  if (viewportWidth <= 0 || viewportHeight <= 0) return [];
  const spanX = Math.max(mercatorExtent.maxX - mercatorExtent.minX, 1);
  const worldSize = WEB_MERCATOR_HALF_WORLD * 2;
  const minZoom = Math.max(0, config.minZoom ?? 0);
  const maxZoom = Math.max(minZoom, config.maxZoom ?? 19);
  const idealZoom = Math.round(Math.log2((worldSize * viewportWidth) / (256 * spanX)));
  let z = Math.max(minZoom, Math.min(maxZoom, idealZoom));

  const buildAtZoom = (zoom: number): XyzTileSpec[] => {
    const n = 2 ** zoom;
    const tileSpan = worldSize / n;
    const clampedMinX = Math.max(-WEB_MERCATOR_HALF_WORLD, Math.min(WEB_MERCATOR_HALF_WORLD, mercatorExtent.minX));
    const clampedMaxX = Math.max(-WEB_MERCATOR_HALF_WORLD, Math.min(WEB_MERCATOR_HALF_WORLD, mercatorExtent.maxX));
    const clampedMinY = Math.max(-WEB_MERCATOR_HALF_WORLD, Math.min(WEB_MERCATOR_HALF_WORLD, mercatorExtent.minY));
    const clampedMaxY = Math.max(-WEB_MERCATOR_HALF_WORLD, Math.min(WEB_MERCATOR_HALF_WORLD, mercatorExtent.maxY));

    const xMin = Math.max(0, Math.min(n - 1, Math.floor((clampedMinX + WEB_MERCATOR_HALF_WORLD) / tileSpan)));
    const xMax = Math.max(0, Math.min(n - 1, Math.floor((clampedMaxX + WEB_MERCATOR_HALF_WORLD) / tileSpan)));
    // Google XYZ: y = 0 at north (+WEB_MERCATOR_HALF_WORLD), increases southward.
    const yMin = Math.max(0, Math.min(n - 1, Math.floor((WEB_MERCATOR_HALF_WORLD - clampedMaxY) / tileSpan)));
    const yMax = Math.max(0, Math.min(n - 1, Math.floor((WEB_MERCATOR_HALF_WORLD - clampedMinY) / tileSpan)));

    const total = (xMax - xMin + 1) * (yMax - yMin + 1);
    if (total > maxTiles && zoom > minZoom) return [];

    const tiles: XyzTileSpec[] = [];
    for (let x = xMin; x <= xMax; x += 1) {
      const minMx = -WEB_MERCATOR_HALF_WORLD + x * tileSpan;
      const maxMx = minMx + tileSpan;
      for (let y = yMin; y <= yMax; y += 1) {
        const maxMy = WEB_MERCATOR_HALF_WORLD - y * tileSpan;
        const minMy = maxMy - tileSpan;
        tiles.push({
          key: `${config.id}:${zoom}/${x}/${y}`,
          z: zoom,
          x,
          y,
          minMx,
          maxMx,
          minMy,
          maxMy,
          url: formatXyzTileUrl(config, zoom, x, y),
        });
      }
    }
    return tiles;
  };

  while (z >= minZoom) {
    const tiles = buildAtZoom(z);
    if (tiles.length > 0 || z === minZoom) return tiles;
    z -= 1;
  }
  return [];
}
