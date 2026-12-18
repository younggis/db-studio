import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import {
  GdalService,
  loadGisNativeAddon,
  resolveGisEngineMode,
  type GdalOperationOptions,
  type GisDatasetInfo,
  type GisFieldInfo,
  type GisLayerInfo,
  type GisRasterInfo,
  type GisSpatialExtent,
} from "../index.js";
import { pickGdalEnvMap, resolveNativeGdalBin } from "../native.js";
import { crsCodesEqual, crsEpsgCode, crsUnitOf } from "./crs.js";

const MAX_RAW_RASTER_PIXELS = 8_000_000;
const MAX_RASTER_OUTPUT_PIXELS = 50_000_000;

export type RasterTerrainMode = "slope" | "aspect" | "hillshade" | "TRI" | "TPI" | "roughness";
export type RasterResampleMethod =
  | "nearest" | "bilinear" | "cubic" | "cubicspline" | "lanczos" | "average" | "mode" | "max" | "min" | "med" | "q1" | "q3";
export type RasterInterpolationAlgorithm = "invdist" | "linear" | "nearest" | "average";
export type ZonalStatistic = "count" | "min" | "max" | "sum" | "mean" | "stddev";

export interface RasterTerrainOptions extends GdalOperationOptions {
  mode: RasterTerrainMode;
  band?: number;
  scale?: number;
  percent?: boolean;
  azimuth?: number;
  altitude?: number;
  verticalExaggeration?: number;
  combined?: boolean;
  multidirectional?: boolean;
  computeEdges?: boolean;
  zeroForFlat?: boolean;
  slopeAlgorithm?: "Horn" | "ZevenbergenThorne";
}

export interface RasterContourOptions extends GdalOperationOptions {
  interval?: number;
  base?: number;
  levels?: number[];
  band?: number;
  attributeName?: string;
  layerName?: string;
  threeD?: boolean;
  polygonize?: boolean;
}

export interface VectorToRasterOptions extends GdalOperationOptions {
  sourceLayer?: string;
  templateRasterPath?: string;
  cellSizeMeters?: number;
  valueField?: string;
  burnValue?: number;
  allTouched?: boolean;
  outputType?: "Byte" | "Int16" | "UInt16" | "Int32" | "UInt32" | "Float32" | "Float64";
  nodataValue?: number;
  targetCrs?: string;
}

export interface RasterResampleOptions extends GdalOperationOptions {
  width?: number;
  height?: number;
  xRes?: number;
  yRes?: number;
  resampling?: RasterResampleMethod;
}

export interface RasterMosaicOptions extends GdalOperationOptions {
  targetCrs?: string;
  resampling?: RasterResampleMethod;
}

export interface RasterReclassRule {
  value?: number;
  min?: number;
  max?: number;
  newValue: number;
}

export interface RasterReclassifyOptions extends GdalOperationOptions {
  band?: number;
  rules: RasterReclassRule[];
  nodataValue?: number;
  unmatchedValue?: number;
  outputType?: "Float32" | "Float64";
}

export interface RasterPolygonizeOptions extends GdalOperationOptions {
  band?: number;
  valueField?: string;
  layerName?: string;
  connectivity?: 4 | 8;
  minPixels?: number;
}

export interface RasterRasterizeResult {
  info: GisRasterInfo;
  warnings: string[];
}

export interface RasterExtractValuesOptions extends GdalOperationOptions {
  sourceLayer?: string;
  band?: number;
  fieldName?: string;
  layerName?: string;
}

export interface RasterExtractValuesResult {
  info: GisDatasetInfo;
  fieldName: string;
  totalFeatures: number;
  extractedFeatures: number;
  nodataFeatures: number;
  outsideFeatures: number;
  warnings: string[];
}

export interface RasterZonalStatisticsOptions extends GdalOperationOptions {
  zoneLayer?: string;
  zoneField: string;
  band?: number;
  stats?: ZonalStatistic[];
  allTouched?: boolean;
  maxRows?: number;
}

export interface RasterZonalStatisticsResult {
  zoneField: string;
  stats: ZonalStatistic[];
  rows: Array<Record<string, number>>;
  zoneCount: number;
  pixelCount: number;
  warnings: string[];
}

export interface RasterInterpolationOptions extends GdalOperationOptions {
  sourceLayer?: string;
  zField: string;
  algorithm: RasterInterpolationAlgorithm;
  templateRasterPath?: string;
  cellSizeMeters?: number;
  power?: number;
  smoothing?: number;
  radius?: number;
  minPoints?: number;
  maxPoints?: number;
}

interface RawRasterBand {
  info: GisRasterInfo;
  values: Float64Array;
  header: string;
}

function uniqueFieldName(base: string, fields: string[]): string {
  const used = new Set(fields.map((field) => field.toLocaleLowerCase("en-US")));
  if (!used.has(base.toLocaleLowerCase("en-US"))) return base;
  let index = 2;
  while (used.has(`${base}_${index}`.toLocaleLowerCase("en-US"))) index += 1;
  return `${base}_${index}`;
}

function validatePositive(value: number | undefined, fallback: number, label: string): number {
  if (value === undefined) return fallback;
  if (!Number.isFinite(value) || value <= 0) throw new Error(`${label} must be a positive finite number.`);
  return value;
}

function validateFinite(value: number | undefined, fallback: number, label: string): number {
  if (value === undefined) return fallback;
  if (!Number.isFinite(value)) throw new Error(`${label} must be a finite number.`);
  return value;
}

function sanitizeLayerName(value: string | undefined, fallback: string): string {
  const candidate = (value ?? fallback).trim() || fallback;
  if (candidate.length > 128 || /[\u0000-\u001f\u007f]/.test(candidate)) {
    throw new Error("Output layer name is invalid.");
  }
  return candidate;
}

function sanitizeFieldName(value: string | undefined, fallback: string): string {
  const candidate = (value ?? fallback).trim() || fallback;
  if (candidate.length > 128 || /[\u0000-\u001f\u007f]/.test(candidate)) {
    throw new Error("Output field name is invalid.");
  }
  return candidate;
}

function enviHeaderNumber(header: string, key: string): number | null {
  const regex = new RegExp(`^\\s*${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*=\\s*([^\\r\\n}]+)`, "mi");
  const match = regex.exec(header);
  if (!match) return null;
  const value = Number(match[1]!.trim());
  return Number.isFinite(value) ? value : null;
}

function setEnviHeaderValue(header: string, key: string, value: string): string {
  const regex = new RegExp(`^\\s*${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*=.*$`, "mi");
  if (regex.test(header)) return header.replace(regex, `${key} = ${value}`);
  return `${header.trimEnd()}\n${key} = ${value}\n`;
}

function removeEnviHeaderKey(header: string, key: string): string {
  const regex = new RegExp(`^\\s*${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*=.*\\r?\\n?`, "mi");
  return header.replace(regex, "");
}

function selectLayer(info: GisDatasetInfo, requestedLayer: string | undefined): GisLayerInfo {
  const layer = requestedLayer
    ? info.layers.find((candidate) => candidate.name === requestedLayer)
    : info.layers[0];
  if (!layer) {
    throw new Error(`Layer '${requestedLayer ?? "(default)"}' was not found. Available layers: ${info.layers.map((item) => item.name).join(", ") || "(none)"}.`);
  }
  return layer;
}

function rasterBandNoData(info: GisRasterInfo, band: number): number | null {
  const value = info.bands[band - 1]?.noDataValue;
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function validateBand(info: GisRasterInfo, band: number | undefined): number {
  const selected = band ?? 1;
  if (!Number.isInteger(selected) || selected < 1 || selected > Math.max(1, info.bandCount)) {
    throw new Error(`Band ${String(band)} is out of range (1-${Math.max(1, info.bandCount)}).`);
  }
  return selected;
}

function rasterGridFromInfo(info: GisRasterInfo): { width: number; height: number; minX: number; minY: number; maxX: number; maxY: number; cellWidth: number; cellHeight: number } {
  if (!info.extent || !info.width || !info.height) {
    throw new Error("Raster has no valid extent or size.");
  }
  const { minX, minY, maxX, maxY } = info.extent;
  return {
    width: info.width,
    height: info.height,
    minX, minY, maxX, maxY,
    cellWidth: (maxX - minX) / info.width,
    cellHeight: (maxY - minY) / info.height,
  };
}

function samplePixel(values: Float64Array, info: GisRasterInfo, x: number, y: number): { inside: boolean; value: number | null } {
  const grid = rasterGridFromInfo(info);
  if (grid.cellWidth === 0 || grid.cellHeight === 0) return { inside: false, value: null };
  const col = Math.floor((x - grid.minX) / grid.cellWidth);
  const row = Math.floor((grid.maxY - y) / grid.cellHeight);
  if (col < 0 || row < 0 || col >= grid.width || row >= grid.height) return { inside: false, value: null };
  const raw = values[row * grid.width + col]!;
  if (!Number.isFinite(raw)) return { inside: true, value: null };
  const noData = rasterBandNoData(info, 1);
  if (noData !== null && raw === noData) return { inside: true, value: null };
  return { inside: true, value: raw };
}

function formatWorldCoordinate(value: number): number {
  return Number(value.toFixed(9));
}

function pointInRing(x: number, y: number, ring: Array<[number, number]>): boolean {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    const xi = ring[i]![0];
    const yi = ring[i]![1];
    const xj = ring[j]![0];
    const yj = ring[j]![1];
    const intersects = ((yi > y) !== (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi || 1e-30) + xi);
    if (intersects) inside = !inside;
  }
  return inside;
}

function ringSignedArea(points: Array<[number, number]>): number {
  let area = 0;
  for (let index = 0; index < points.length; index += 1) {
    const [x1, y1] = points[index]!;
    const [x2, y2] = points[(index + 1) % points.length]!;
    area += x1 * y2 - x2 * y1;
  }
  return area / 2;
}

interface GridEdge { fromX: number; fromY: number; toX: number; toY: number; dir: 0 | 1 | 2 | 3 }

function edgeDirection(edge: { fromX: number; fromY: number; toX: number; toY: number }): 0 | 1 | 2 | 3 {
  if (edge.toX > edge.fromX) return 0;
  if (edge.toY > edge.fromY) return 1;
  if (edge.toX < edge.fromX) return 2;
  return 3;
}

function extractRegionRings(edges: GridEdge[]): Array<Array<[number, number]>> {
  const outgoing = new Map<string, number[]>();
  edges.forEach((edge, index) => {
    const key = `${edge.fromX},${edge.fromY}`;
    const list = outgoing.get(key);
    if (list) list.push(index);
    else outgoing.set(key, [index]);
  });
  const used = new Uint8Array(edges.length);
  const rings: Array<Array<[number, number]>> = [];
  const preference = (incoming: 0 | 1 | 2 | 3): number[] => [(incoming + 1) % 4, incoming, (incoming + 3) % 4, (incoming + 2) % 4];
  for (let startIndex = 0; startIndex < edges.length; startIndex += 1) {
    if (used[startIndex]) continue;
    const start = edges[startIndex]!;
    const ring: Array<[number, number]> = [[start.fromX, start.fromY]];
    let currentIndex = startIndex;
    let current = start;
    used[currentIndex] = 1;
    let guard = 0;
    while (guard < edges.length + 2) {
      guard += 1;
      ring.push([current.toX, current.toY]);
      if (current.toX === start.fromX && current.toY === start.fromY) break;
      const candidates = (outgoing.get(`${current.toX},${current.toY}`) ?? []).filter((index) => !used[index]);
      if (candidates.length === 0) break;
      const incoming = edgeDirection(current);
      let chosen = candidates[0]!;
      if (candidates.length > 1) {
        for (const direction of preference(incoming)) {
          const match = candidates.find((index) => edges[index]!.dir === direction);
          if (match !== undefined) { chosen = match; break; }
        }
      }
      currentIndex = chosen;
      current = edges[currentIndex]!;
      used[currentIndex] = 1;
    }
    if (ring.length >= 4 && ring[0]![0] === ring[ring.length - 1]![0] && ring[0]![1] === ring[ring.length - 1]![1]) {
      ring.pop();
      rings.push(ring);
    }
  }
  return rings;
}

interface RasterPolygonFeature {
  value: number;
  cellCount: number;
  geometry: { type: "Polygon"; coordinates: number[][][] } | { type: "MultiPolygon"; coordinates: number[][][][] };
}

function polygonizeValues(
  info: GisRasterInfo,
  values: Float64Array,
  band: number,
  connectivity: 4 | 8,
  minPixels: number,
): RasterPolygonFeature[] {
  const grid = rasterGridFromInfo(info);
  const { width, height } = grid;
  const total = width * height;
  const noData = rasterBandNoData(info, band);
  const isNoData = (value: number) => !Number.isFinite(value) || (noData !== null && value === noData);
  const labels = new Int32Array(total);
  labels.fill(-1);
  const queue = new Int32Array(total);
  const features: RasterPolygonFeature[] = [];
  const neighborOffsets: Array<[number, number]> = connectivity === 8
    ? [[-1, 0], [1, 0], [0, -1], [0, 1], [-1, -1], [-1, 1], [1, -1], [1, 1]]
    : [[-1, 0], [1, 0], [0, -1], [0, 1]];
  const toWorld = (gx: number, gy: number): [number, number] => [
    formatWorldCoordinate(grid.minX + gx * grid.cellWidth),
    formatWorldCoordinate(grid.maxY - gy * grid.cellHeight),
  ];

  for (let start = 0; start < total; start += 1) {
    if (labels[start] !== -1) continue;
    const startValue = values[start]!;
    if (isNoData(startValue)) { labels[start] = -2; continue; }
    const regionId = features.length;
    let head = 0;
    let tail = 0;
    queue[tail++] = start;
    labels[start] = regionId;
    while (head < tail) {
      const current = queue[head++]!;
      const row = Math.floor(current / width);
      const col = current - row * width;
      for (const [dc, dr] of neighborOffsets) {
        const nc = col + dc;
        const nr = row + dr;
        if (nc < 0 || nr < 0 || nc >= width || nr >= height) continue;
        const next = nr * width + nc;
        if (labels[next] !== -1) continue;
        const nextValue = values[next]!;
        if (isNoData(nextValue) || nextValue !== startValue) continue;
        labels[next] = regionId;
        queue[tail++] = next;
      }
    }
    const cellCount = tail;
    if (cellCount < minPixels) {
      features.push({ value: startValue, cellCount, geometry: { type: "Polygon", coordinates: [] } });
      // Mark placeholder to keep region ids aligned; filtered out below.
      continue;
    }
    const edges: GridEdge[] = [];
    for (let index = 0; index < cellCount; index += 1) {
      const cell = queue[index]!;
      const row = Math.floor(cell / width);
      const col = cell - row * width;
      const top = row > 0 ? values[(row - 1) * width + col]! : NaN;
      const bottom = row + 1 < height ? values[(row + 1) * width + col]! : NaN;
      const left = col > 0 ? values[row * width + col - 1]! : NaN;
      const right = col + 1 < width ? values[row * width + col + 1]! : NaN;
      if (row === 0 || isNoData(top) || top !== startValue) {
        edges.push({ fromX: col, fromY: row, toX: col + 1, toY: row, dir: 0 });
      }
      if (col === width - 1 || isNoData(right) || right !== startValue) {
        edges.push({ fromX: col + 1, fromY: row, toX: col + 1, toY: row + 1, dir: 1 });
      }
      if (row === height - 1 || isNoData(bottom) || bottom !== startValue) {
        edges.push({ fromX: col + 1, fromY: row + 1, toX: col, toY: row + 1, dir: 2 });
      }
      if (col === 0 || isNoData(left) || left !== startValue) {
        edges.push({ fromX: col, fromY: row + 1, toX: col, toY: row, dir: 3 });
      }
    }
    const gridRings = extractRegionRings(edges);
    const outerRings: Array<{ ring: Array<[number, number]>; area: number; holes: Array<Array<[number, number]>> }> = [];
    const holeRings: Array<Array<[number, number]>> = [];
    for (const ring of gridRings) {
      const area = ringSignedArea(ring);
      if (area > 0) outerRings.push({ ring, area, holes: [] });
      else if (area < 0) holeRings.push(ring);
    }
    for (const hole of holeRings) {
      const cx = hole.reduce((sum, point) => sum + point[0], 0) / hole.length;
      const cy = hole.reduce((sum, point) => sum + point[1], 0) / hole.length;
      const owner = outerRings
        .filter((outer) => pointInRing(cx, cy, outer.ring))
        .sort((a, b) => Math.abs(a.area) - Math.abs(b.area))[0];
      if (owner) owner.holes.push(hole);
    }
    const polygons = outerRings.map((outer) => {
      const exterior = outer.ring.map(([gx, gy]) => toWorld(gx, gy));
      exterior.push([...exterior[0]!] as [number, number]);
      const holes = outer.holes.map((hole) => {
        const ring = hole.map(([gx, gy]) => toWorld(gx, gy));
        ring.push([...ring[0]!] as [number, number]);
        return ring;
      });
      return [exterior, ...holes];
    });
    if (polygons.length === 0) continue;
    const geometry = polygons.length === 1
      ? { type: "Polygon" as const, coordinates: polygons[0]! }
      : { type: "MultiPolygon" as const, coordinates: polygons };
    features.push({ value: startValue, cellCount, geometry });
  }
  return features.filter((feature) => feature.cellCount >= minPixels && (feature.geometry.type === "MultiPolygon" ? feature.geometry.coordinates.length > 0 : feature.geometry.coordinates.length > 0));
}

export class RasterAnalysisService {
  constructor(private readonly gdal: GdalService) {}

  private async readBandRaw(filePath: string, band: number, options: GdalOperationOptions = {}): Promise<RawRasterBand> {
    const info = await this.gdal.inspectRaster(filePath);
    const selectedBand = validateBand(info, band);
    const grid = rasterGridFromInfo(info);
    const pixels = grid.width * grid.height;
    if (pixels > MAX_RAW_RASTER_PIXELS) {
      throw new Error(
        `栅格 ${grid.width}×${grid.height}（${pixels} 像素）超过本地内存栅格分析上限 ${MAX_RAW_RASTER_PIXELS} 像素；请先裁剪或重采样后再执行该操作。`,
      );
    }
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-raster-raw-"));
    try {
      const dataPath = path.join(directory, "band.dat");
      await this.gdal.runGdalUtility("gdal_translate", [
        "-q", "-of", "ENVI", "-ot", "Float64", "-b", String(selectedBand), path.resolve(filePath), dataPath,
      ], { signal: options.signal });
      const header = await readFile(path.join(directory, "band.hdr"), "utf8");
      const samples = enviHeaderNumber(header, "samples");
      const lines = enviHeaderNumber(header, "lines");
      const dataType = enviHeaderNumber(header, "data type");
      const byteOrder = enviHeaderNumber(header, "byte order") ?? 0;
      if (samples !== grid.width || lines !== grid.height) {
        throw new Error("暂时无法读取栅格原始窗口：导出波段尺寸与元数据不一致。");
      }
      if (dataType !== 5) throw new Error(`Unexpected ENVI export data type ${String(dataType)}.`);
      const raw = await readFile(dataPath);
      if (raw.length < pixels * 8) throw new Error("栅格原始波段数据不完整。");
      const copy = Buffer.from(raw.subarray(0, pixels * 8));
      if (byteOrder === 1) {
        for (let offset = 0; offset < copy.length; offset += 8) {
          for (let byteIndex = 0; byteIndex < 4; byteIndex += 1) {
            const left = copy[offset + byteIndex]!;
            copy[offset + byteIndex] = copy[offset + 7 - byteIndex]!;
            copy[offset + 7 - byteIndex] = left;
          }
        }
      }
      const values = new Float64Array(copy.buffer, copy.byteOffset, pixels);
      return { info, values, header };
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  private async writeBandRaw(
    template: RawRasterBand,
    values: Float64Array,
    outputPath: string,
    options: GdalOperationOptions & { nodataValue?: number | null; outputType?: "Float32" | "Float64" } = {},
  ): Promise<GisRasterInfo> {
    const grid = rasterGridFromInfo(template.info);
    if (values.length !== grid.width * grid.height) throw new Error("Raster output pixel count mismatch.");
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-raster-write-"));
    try {
      const dataPath = path.join(directory, "out.dat");
      const headerPath = path.join(directory, "out.hdr");
      const outputType = options.outputType ?? "Float32";
      let header = template.header;
      header = setEnviHeaderValue(header, "samples", String(grid.width));
      header = setEnviHeaderValue(header, "lines", String(grid.height));
      header = setEnviHeaderValue(header, "bands", "1");
      header = setEnviHeaderValue(header, "header offset", "0");
      header = setEnviHeaderValue(header, "data type", outputType === "Float32" ? "4" : "5");
      header = setEnviHeaderValue(header, "interleave", "bsq");
      header = setEnviHeaderValue(header, "byte order", "0");
      const noData = options.nodataValue !== undefined && options.nodataValue !== null && Number.isFinite(options.nodataValue)
        ? options.nodataValue
        : null;
      if (noData !== null) header = setEnviHeaderValue(header, "data ignore value", String(noData));
      else header = removeEnviHeaderKey(header, "data ignore value");
      await writeFile(headerPath, header, "utf8");
      if (outputType === "Float32") {
        const converted = new Float32Array(values.length);
        for (let index = 0; index < values.length; index += 1) converted[index] = values[index]!;
        await writeFile(dataPath, Buffer.from(converted.buffer, converted.byteOffset, converted.byteLength));
      } else {
        await writeFile(dataPath, Buffer.from(values.buffer, values.byteOffset, values.byteLength));
      }
      await mkdir(path.dirname(outputPath), { recursive: true });
      await rm(outputPath, { force: true }).catch(() => undefined);
      await this.gdal.runGdalUtility("gdal_translate", [
        "-q", "-of", "GTiff", "-ot", outputType,
        ...(noData !== null ? ["-a_nodata", String(noData)] : []),
        "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE",
        ...(outputType === "Float32" ? ["-co", "PREDICTOR=3"] : []),
        dataPath, outputPath,
      ], { signal: options.signal });
      return this.gdal.inspectRaster(outputPath);
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  private async reprojectVectorForRaster(
    vectorPath: string,
    sourceLayerName: string | undefined,
    sourceCrs: string | null,
    targetCrs: string | null,
    directory: string,
    options: GdalOperationOptions = {},
  ): Promise<{ path: string; layerName: string; warnings: string[] }> {
    const warnings: string[] = [];
    if (!targetCrs) {
      return { path: vectorPath, layerName: sourceLayerName ?? "", warnings: ["目标栅格没有 CRS；矢量坐标未做投影转换。"] };
    }
    if (!sourceCrs) warnings.push("源矢量缺少 CRS 定义，按目标栅格 CRS 的原坐标值处理。");
    else if (crsCodesEqual(sourceCrs, targetCrs)) {
      const info = await this.gdal.inspect(vectorPath, { sourceEncoding: "UTF-8" });
      return { path: vectorPath, layerName: selectLayer(info, sourceLayerName).name, warnings };
    }
    if (!sourceCrs) {
      const info = await this.gdal.inspect(vectorPath, { sourceEncoding: "UTF-8" });
      return { path: vectorPath, layerName: selectLayer(info, sourceLayerName).name, warnings };
    }
    const outputPath = path.join(directory, "vector-in-raster-crs.gpkg");
    const args = [
      "-q", "-f", "GPKG", "-t_srs", targetCrs, outputPath, vectorPath,
      ...(sourceLayerName ? [sourceLayerName] : []),
    ];
    await this.gdal.executeOgr2Ogr(args, { signal: options.signal });
    const info = await this.gdal.inspect(outputPath, { sourceEncoding: "UTF-8" });
    return { path: outputPath, layerName: info.layers[0]?.name ?? "", warnings };
  }

  async terrainDerivative(
    inputPath: string,
    outputPath: string,
    options: RasterTerrainOptions,
  ): Promise<GisRasterInfo> {
    const info = await this.gdal.inspectRaster(inputPath);
    const band = validateBand(info, options.band);
    const modeNames: Record<RasterTerrainMode, string> = {
      slope: "slope",
      aspect: "aspect",
      hillshade: "hillshade",
      TRI: "TRI",
      TPI: "TPI",
      roughness: "roughness",
    };
    const mode = modeNames[options.mode];
    if (!mode) throw new Error(`Unsupported terrain mode '${String(options.mode)}'.`);
    const args: string[] = [mode];
    if (band > 1 || options.band !== undefined) args.push("-b", String(band));
    if (options.computeEdges) args.push("-compute_edges");
    if (mode === "slope") {
      if (options.scale !== undefined) args.push("-s", String(validatePositive(options.scale, 1, "Slope scale")));
      if (options.percent) args.push("-p");
      if (options.slopeAlgorithm) args.push("-alg", options.slopeAlgorithm);
    } else if (mode === "aspect") {
      if (options.zeroForFlat) args.push("-zero_for_flat");
    } else if (mode === "hillshade") {
      if (options.azimuth !== undefined) args.push("-az", String(validateFinite(options.azimuth, 315, "Hillshade azimuth")));
      if (options.altitude !== undefined) args.push("-alt", String(validateFinite(options.altitude, 45, "Hillshade altitude")));
      if (options.verticalExaggeration !== undefined) args.push("-z", String(validatePositive(options.verticalExaggeration, 1, "Vertical exaggeration")));
      if (options.combined) args.push("-combined");
      if (options.multidirectional) args.push("-multidirectional");
    }
    args.push(path.resolve(inputPath), path.resolve(outputPath));
    await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
    await rm(outputPath, { force: true }).catch(() => undefined);
    await this.gdal.runGdalUtility("gdaldem", args, { signal: options.signal });
    return this.gdal.inspectRaster(outputPath);
  }

  async contour(
    inputPath: string,
    outputPath: string,
    options: RasterContourOptions = {},
  ): Promise<GisDatasetInfo> {
    const info = await this.gdal.inspectRaster(inputPath);
    const band = validateBand(info, options.band);
    const interval = options.interval;
    const levels = options.levels;
    if (interval === undefined && (!levels || levels.length === 0)) {
      throw new Error("Contour generation requires interval or levels.");
    }
    if (interval !== undefined && (!Number.isFinite(interval) || interval <= 0)) {
      throw new Error("Contour interval must be a positive finite number.");
    }
    if (options.base !== undefined && !Number.isFinite(options.base)) throw new Error("Contour base must be finite.");
    if (levels && (levels.length > 2_000 || levels.some((level) => !Number.isFinite(level)))) {
      throw new Error("Contour levels must be a list of at most 2000 finite numbers.");
    }
    const layerName = sanitizeLayerName(options.layerName, "contour");
    const attributeName = sanitizeFieldName(options.attributeName, "elevation");
    const args = ["-f", "GPKG", "-nln", layerName, "-a", attributeName, "-b", String(band)];
    void info;
    if (levels && levels.length > 0) {
      for (const level of levels) args.push("-fl", String(level));
    } else if (interval !== undefined) {
      args.push("-i", String(interval));
      if (options.base !== undefined) args.push("-off", String(options.base));
    }
    if (options.threeD) args.push("-3d");
    if (options.polygonize) args.push("-p");
    args.push(path.resolve(inputPath), path.resolve(outputPath));
    await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
    await rm(outputPath, { force: true }).catch(() => undefined);
    await this.gdal.runGdalUtility("gdal_contour", args, { signal: options.signal });
    return this.gdal.inspect(outputPath, { sourceEncoding: "UTF-8" });
  }

  async vectorToRaster(
    vectorPath: string,
    outputPath: string,
    options: VectorToRasterOptions = {},
  ): Promise<RasterRasterizeResult> {
    const vectorInfo = await this.gdal.inspect(vectorPath, { sourceEncoding: "UTF-8" });
    const vectorLayer = selectLayer(vectorInfo, options.sourceLayer);
    if (options.valueField && !vectorLayer.fields.some((field) => field.name === options.valueField)) {
      throw new Error(`Burn field '${options.valueField}' does not exist in ${vectorLayer.name}.`);
    }
    const outputType = options.outputType ?? "Float32";
    const allowedTypes = ["Byte", "Int16", "UInt16", "Int32", "UInt32", "Float32", "Float64"];
    if (!allowedTypes.includes(outputType)) throw new Error(`Unsupported rasterize outputType '${String(options.outputType)}'.`);
    const nodataValue = options.nodataValue ?? (outputType === "Byte" ? 255 : -9999);
    if (!Number.isFinite(nodataValue)) throw new Error("Rasterize nodataValue must be finite.");
    const warnings: string[] = [];
    let templateInfo: GisRasterInfo | null = null;
    if (options.templateRasterPath) {
      templateInfo = await this.gdal.inspectRaster(options.templateRasterPath);
    }
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-rasterize-"));
    try {
      let extent: GisSpatialExtent | null = null;
      let width = 0;
      let height = 0;
      let crs: string | null = null;
      if (templateInfo) {
        if (!templateInfo.extent) throw new Error("Template raster has no valid extent.");
        extent = templateInfo.extent;
        width = templateInfo.width;
        height = templateInfo.height;
        crs = templateInfo.crs;
      } else {
        const cellSize = validatePositive(options.cellSizeMeters, 0, "Cell size");
        if (!cellSize) throw new Error("Vector to raster requires cellSizeMeters when no template raster is provided.");
        crs = options.targetCrs ?? vectorLayer.crs;
      }
      const prepared = await this.reprojectVectorForRaster(
        vectorPath,
        vectorLayer.name,
        vectorLayer.crs,
        crs,
        directory,
        options,
      );
      warnings.push(...prepared.warnings);
      if (!templateInfo) {
        // Compute extent/size in the target CRS after any vector reprojection.
        const preparedInfo = await this.gdal.inspect(prepared.path, { sourceEncoding: "UTF-8" });
        const targetLayer = preparedInfo.layers.find((candidate) => candidate.name === prepared.layerName) ?? preparedInfo.layers[0];
        if (!targetLayer) throw new Error("Reprojected vector layer is missing for rasterization.");
        if (!targetLayer.extent || ![targetLayer.extent.minX, targetLayer.extent.minY, targetLayer.extent.maxX, targetLayer.extent.maxY].every(Number.isFinite)) {
          throw new Error("Vector layer has no valid extent for rasterization.");
        }
        crs = crs ?? targetLayer.crs;
        if (crsUnitOf(crs ?? targetLayer.crs) === "degree") {
          throw new Error("Vector to raster with metric cellSizeMeters requires a projected target CRS.");
        }
        const cellSize = validatePositive(options.cellSizeMeters, 0, "Cell size");
        extent = targetLayer.extent;
        const spanX = extent.maxX - extent.minX;
        const spanY = extent.maxY - extent.minY;
        if (spanX <= 0 || spanY <= 0) throw new Error("Vector extent has zero width or height.");
        width = Math.max(1, Math.ceil(spanX / cellSize - 1e-9));
        height = Math.max(1, Math.ceil(spanY / cellSize - 1e-9));
      }
      if (!extent || width < 1 || height < 1) throw new Error("Invalid rasterization extent or output size.");
      if (width * height > MAX_RASTER_OUTPUT_PIXELS) {
        throw new Error(`Rasterization would create ${width * height} pixels; increase cell size or clip input.`);
      }
      const args = [
        "-of", "GTiff", "-ot", outputType,
        "-te", String(extent.minX), String(extent.minY), String(extent.maxX), String(extent.maxY),
        "-ts", String(width), String(height),
        "-init", String(nodataValue), "-a_nodata", String(nodataValue),
        ...(crs ? ["-a_srs", crs] : []),
        ...(options.allTouched ? ["-at"] : []),
        ...(options.valueField ? ["-a", options.valueField] : ["-burn", String(options.burnValue ?? 1)]),
        ...(prepared.layerName ? ["-l", prepared.layerName] : []),
        prepared.path, path.resolve(outputPath),
      ];
      await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
      await rm(outputPath, { force: true }).catch(() => undefined);
      await this.gdal.runGdalUtility("gdal_rasterize", args, { signal: options.signal });
      const info = await this.gdal.inspectRaster(outputPath);
      return { info, warnings };
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  async resample(
    inputPath: string,
    outputPath: string,
    options: RasterResampleOptions = {},
  ): Promise<GisRasterInfo> {
    const info = await this.gdal.inspectRaster(inputPath);
    const rasterMethods = ["nearest", "bilinear", "cubic", "cubicspline", "lanczos", "average", "mode", "max", "min", "med", "q1", "q3"];
    const resampling = options.resampling ?? "nearest";
    if (!rasterMethods.includes(resampling)) throw new Error(`Unsupported resampling method '${String(options.resampling)}'.`);
    const hasSize = options.width !== undefined || options.height !== undefined;
    const hasResolution = options.xRes !== undefined || options.yRes !== undefined;
    if (hasSize && hasResolution) throw new Error("Specify either width/height or xRes/yRes, not both.");
    if (!hasSize && !hasResolution) throw new Error("Resampling requires width/height or xRes/yRes.");
    const args = ["-overwrite", "-q", "-of", "GTiff", "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE", "-r", resampling];
    if (hasSize) {
      if (!Number.isInteger(options.width) || !Number.isInteger(options.height) || (options.width ?? 0) <= 0 || (options.height ?? 0) <= 0) {
        throw new Error("Resampling width and height must both be positive integers.");
      }
      if ((options.width as number) * (options.height as number) > MAX_RASTER_OUTPUT_PIXELS) {
        throw new Error(`Resampling would create ${(options.width as number) * (options.height as number)} pixels; reduce output size.`);
      }
      args.push("-ts", String(options.width), String(options.height));
    } else {
      const xRes = validatePositive(options.xRes, 0, "xRes");
      const yRes = validatePositive(options.yRes, 0, "yRes");
      if (!xRes || !yRes) throw new Error("Resampling xRes and yRes must both be positive.");
      if (info.extent) {
        const estimateWidth = Math.ceil((info.extent.maxX - info.extent.minX) / xRes - 1e-9);
        const estimateHeight = Math.ceil((info.extent.maxY - info.extent.minY) / yRes - 1e-9);
        if (estimateWidth * estimateHeight > MAX_RASTER_OUTPUT_PIXELS) {
          throw new Error(`Resampling would create about ${estimateWidth * estimateHeight} pixels; increase resolution or clip input.`);
        }
      }
      args.push("-tr", String(xRes), String(yRes));
    }
    args.push(path.resolve(inputPath), path.resolve(outputPath));
    await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
    await rm(outputPath, { force: true }).catch(() => undefined);
    await this.gdal.runGdalUtility("gdalwarp", args, { signal: options.signal });
    const outInfo = await this.gdal.inspectRaster(outputPath);
    if (outInfo.width * outInfo.height > MAX_RASTER_OUTPUT_PIXELS) {
      throw new Error("Resampled raster exceeds the safety output size limit.");
    }
    void info;
    return outInfo;
  }

  async mosaic(
    inputPaths: string[],
    outputPath: string,
    options: RasterMosaicOptions = {},
  ): Promise<GisRasterInfo> {
    if (!Array.isArray(inputPaths) || inputPaths.length < 2) {
      throw new Error("Mosaic requires at least two raster inputs.");
    }
    if (inputPaths.length > 128) {
      throw new Error("Mosaic supports at most 128 raster inputs per call.");
    }
    const infos = await Promise.all(inputPaths.map((inputPath) => this.gdal.inspectRaster(inputPath)));
    const crsValues = infos.map((info) => info.crs).filter((crs): crs is string => Boolean(crs));
    const allSameCrs = crsValues.every((crs) => crsCodesEqual(crs, crsValues[0]));
    if (!allSameCrs && !options.targetCrs) {
      throw new Error("Mosaic inputs use different CRS; provide targetCrs.");
    }
    const resampling = options.resampling ?? "nearest";
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-raster-mosaic-"));
    try {
      const vrtPath = path.join(directory, "mosaic.vrt");
      await this.gdal.runGdalUtility("gdalbuildvrt", ["-q", "-overwrite", vrtPath, ...inputPaths.map((item) => path.resolve(item))], { signal: options.signal });
      await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
      await rm(outputPath, { force: true }).catch(() => undefined);
      if (options.targetCrs) {
        await this.gdal.runGdalUtility("gdalwarp", [
          "-overwrite", "-q", "-of", "GTiff", "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE",
          "-r", resampling, "-t_srs", options.targetCrs, vrtPath, path.resolve(outputPath),
        ], { signal: options.signal });
      } else {
        await this.gdal.runGdalUtility("gdal_translate", [
          "-q", "-of", "GTiff", "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE",
          vrtPath, path.resolve(outputPath),
        ], { signal: options.signal });
      }
      return this.gdal.inspectRaster(outputPath);
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  async reclassify(
    inputPath: string,
    outputPath: string,
    options: RasterReclassifyOptions,
  ): Promise<GisRasterInfo> {
    const rules = options.rules;
    if (!Array.isArray(rules) || rules.length === 0) throw new Error("Raster reclassify requires at least one rule.");
    if (rules.length > 10_000) throw new Error("Too many reclassify rules.");
    for (const rule of rules) {
      if (!rule || !Number.isFinite(rule.newValue)) throw new Error("Each reclassify rule requires a finite newValue.");
      const hasValue = rule.value !== undefined;
      const hasRange = rule.min !== undefined || rule.max !== undefined;
      if (!hasValue && !hasRange) throw new Error("Each reclassify rule requires value or min/max.");
      if (hasValue && !Number.isFinite(rule.value)) throw new Error("Reclassify rule value must be finite.");
      if (rule.min !== undefined && !Number.isFinite(rule.min)) throw new Error("Reclassify rule min must be finite.");
      if (rule.max !== undefined && !Number.isFinite(rule.max)) throw new Error("Reclassify rule max must be finite.");
      if (rule.min !== undefined && rule.max !== undefined && rule.min >= rule.max) throw new Error("Reclassify rule requires min < max.");
    }
    const band = options.band ?? 1;
    const outputType = options.outputType ?? "Float32";
    if (!["Float32", "Float64"].includes(outputType)) throw new Error("Reclassify outputType must be Float32 or Float64.");
    if (options.nodataValue !== undefined && !Number.isFinite(options.nodataValue)) {
      throw new Error("Reclassify nodataValue must be finite.");
    }
    if (options.unmatchedValue !== undefined && !Number.isFinite(options.unmatchedValue)) {
      throw new Error("Reclassify unmatchedValue must be finite.");
    }

    // Phase 2 native streaming path: strip-based GDALRasterIO + multi-core Rust,
    // lifting the 8M pixel Node.js heap ceiling with pixel-exact parity.
    const runtimeEnv = this.gdal.getRuntimeEnv();
    const native = loadGisNativeAddon(runtimeEnv);
    const nativeGdalBin = native?.gdalRasterReclassifyAsync ? resolveNativeGdalBin(runtimeEnv) : null;
    if (native?.gdalRasterReclassifyAsync && nativeGdalBin && !options.signal?.aborted) {
      try {
        const sourceInfo = await this.gdal.inspectRaster(inputPath);
        const sourceNoData = rasterBandNoData(sourceInfo, band);
        const outputNoData = options.nodataValue !== undefined
          ? options.nodataValue
          : sourceNoData !== null ? sourceNoData : -9999;
        const unmatched = options.unmatchedValue !== undefined ? options.unmatchedValue : outputNoData;
        await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
        await native.gdalRasterReclassifyAsync(JSON.stringify({
          inputPath: path.resolve(inputPath),
          outputPath: path.resolve(outputPath),
          band,
          rules,
          nodataValue: outputNoData,
          unmatchedValue: unmatched,
          outputFloat64: outputType === "Float64",
          gdalBin: nativeGdalBin,
          env: pickGdalEnvMap(runtimeEnv),
        }));
        return this.gdal.inspectRaster(outputPath);
      } catch (nativeError) {
        if (resolveGisEngineMode(runtimeEnv) === "rust") throw nativeError;
      }
    }

    const raw = await this.readBandRaw(inputPath, band, options);
    const sourceNoData = rasterBandNoData(raw.info, band);
    const outputNoData = options.nodataValue !== undefined
      ? options.nodataValue
      : sourceNoData !== null ? sourceNoData : -9999;
    if (!Number.isFinite(outputNoData)) throw new Error("Reclassify nodataValue must be finite.");
    const unmatched = options.unmatchedValue !== undefined ? options.unmatchedValue : outputNoData;
    if (!Number.isFinite(unmatched)) throw new Error("Reclassify unmatchedValue must be finite.");
    const exactRules = rules.filter((rule) => rule.value !== undefined);
    const rangeRules = rules.filter((rule) => rule.value === undefined);
    const output = new Float64Array(raw.values.length);
    for (let index = 0; index < raw.values.length; index += 1) {
      const value = raw.values[index]!;
      if (!Number.isFinite(value) || (sourceNoData !== null && value === sourceNoData)) {
        output[index] = outputNoData;
        continue;
      }
      const exact = exactRules.find((rule) => value === rule.value);
      if (exact) { output[index] = exact.newValue; continue; }
      const range = rangeRules.find((rule) =>
        (rule.min === undefined || value >= rule.min)
        && (rule.max === undefined || value < rule.max));
      output[index] = range ? range.newValue : unmatched;
    }
    return this.writeBandRaw(raw, output, outputPath, {
      signal: options.signal,
      nodataValue: outputNoData,
      outputType,
    });
  }

  async rasterToPolygon(
    inputPath: string,
    outputPath: string,
    options: RasterPolygonizeOptions = {},
  ): Promise<GisDatasetInfo> {
    const band = options.band ?? 1;
    const raw = await this.readBandRaw(inputPath, band, options);
    const connectivity = options.connectivity === 8 ? 8 : 4;
    const minPixels = options.minPixels === undefined ? 1 : Math.max(1, Math.trunc(options.minPixels));
    const features = polygonizeValues(raw.info, raw.values, band, connectivity, minPixels);
    const valueField = sanitizeFieldName(options.valueField, "value");
    const layerName = sanitizeLayerName(options.layerName, "polygons");
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-raster-polygonize-"));
    try {
      const geoJsonPath = path.join(directory, "polygons.geojson");
      const featureCollection = {
        type: "FeatureCollection",
        features: features.map((feature) => ({
          type: "Feature",
          properties: { [valueField]: feature.value, cell_count: feature.cellCount },
          geometry: feature.geometry,
        })),
      };
      await writeFile(geoJsonPath, JSON.stringify(featureCollection), "utf8");
      await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
      await rm(outputPath, { force: true }).catch(() => undefined);
      const args = [
        "-q", "-f", "GPKG", "-nln", layerName, "-lco", "SPATIAL_INDEX=YES",
        ...(raw.info.crs ? ["-a_srs", raw.info.crs] : []),
        path.resolve(outputPath), geoJsonPath,
      ];
      await this.gdal.executeOgr2Ogr(args, { signal: options.signal });
      return this.gdal.inspect(outputPath, { sourceEncoding: "UTF-8" });
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  async extractValues(
    rasterPath: string,
    pointPath: string,
    outputPath: string,
    options: RasterExtractValuesOptions = {},
  ): Promise<RasterExtractValuesResult> {
    const raw = await this.readBandRaw(rasterPath, options.band ?? 1, options);
    const pointInfo = await this.gdal.inspect(pointPath, { sourceEncoding: "UTF-8" });
    const pointLayer = selectLayer(pointInfo, options.sourceLayer);
    if (!/point/i.test(pointLayer.geometryType ?? "")) {
      throw new Error("Extract raster values requires a point vector layer.");
    }
    if ((pointLayer.featureCount ?? 0) > 50_000) {
      throw new Error("Extract raster values supports up to 50,000 points per call.");
    }
    const warnings: string[] = [];
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-extract-values-"));
    try {
      const prepared = await this.reprojectVectorForRaster(
        pointPath,
        pointLayer.name,
        pointLayer.crs,
        raw.info.crs,
        directory,
        options,
      );
      warnings.push(...prepared.warnings);
      const sourcePath = prepared.path;
      const sourceLayerName = prepared.layerName || pointLayer.name;
      const preview = await this.gdal.previewAttributes(sourcePath, {
        sourceLayer: sourceLayerName,
        limit: Math.max(1, Math.min(50_000, pointLayer.featureCount ?? 1_000)),
        sourceEncoding: "UTF-8",
      });
      const fields = preview.fields.map((field) => field.name);
      const fieldName = uniqueFieldName(sanitizeFieldName(options.fieldName, "raster_value"), fields);
      const layerName = sanitizeLayerName(options.layerName, "extracted_points");
      let extracted = 0;
      let nodata = 0;
      let outside = 0;
      const geoJsonFeatures = preview.rows.map((row, index) => {
        const geometry = preview.features[index]?.geometry as { type?: string; coordinates?: unknown } | undefined;
        let sampled: number | null = null;
        if (geometry?.type === "Point" && Array.isArray(geometry.coordinates) && geometry.coordinates.length >= 2) {
          const x = Number(geometry.coordinates[0]);
          const y = Number(geometry.coordinates[1]);
          const sample = samplePixel(raw.values, raw.info, x, y);
          if (!sample.inside) outside += 1;
          else if (sample.value === null) nodata += 1;
          else { sampled = sample.value; extracted += 1; }
        } else {
          outside += 1;
        }
        return {
          type: "Feature",
          properties: { ...row, [fieldName]: sampled },
          geometry,
        };
      });
      const geoJsonPath = path.join(directory, "extracted.geojson");
      await writeFile(geoJsonPath, JSON.stringify({ type: "FeatureCollection", features: geoJsonFeatures }), "utf8");
      await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
      await rm(outputPath, { force: true }).catch(() => undefined);
      await this.gdal.executeOgr2Ogr([
        "-q", "-f", "GPKG", "-nln", layerName, "-lco", "SPATIAL_INDEX=YES",
        ...(raw.info.crs ? ["-a_srs", raw.info.crs] : []),
        path.resolve(outputPath), geoJsonPath,
      ], { signal: options.signal });
      const info = await this.gdal.inspect(outputPath, { sourceEncoding: "UTF-8" });
      return {
        info,
        fieldName,
        totalFeatures: preview.rows.length,
        extractedFeatures: extracted,
        nodataFeatures: nodata,
        outsideFeatures: outside,
        warnings,
      };
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  async zonalStatistics(
    rasterPath: string,
    zonePath: string,
    options: RasterZonalStatisticsOptions,
  ): Promise<RasterZonalStatisticsResult> {
    if (!options.zoneField?.trim()) throw new Error("Zonal statistics requires zoneField.");
    const raw = await this.readBandRaw(rasterPath, options.band ?? 1, options);
    const zoneInfo = await this.gdal.inspect(zonePath, { sourceEncoding: "UTF-8" });
    const zoneLayer = selectLayer(zoneInfo, options.zoneLayer);
    const zoneField = zoneLayer.fields.find((field) => field.name === options.zoneField);
    if (!zoneField) throw new Error(`Zone field '${options.zoneField}' does not exist in layer '${zoneLayer.name}'.`);
    const allowedStats: ZonalStatistic[] = ["count", "min", "max", "sum", "mean", "stddev"];
    const stats = options.stats === undefined ? [...allowedStats] : [...new Set(options.stats)];
    for (const stat of stats) if (!allowedStats.includes(stat)) throw new Error(`Unsupported zonal statistic '${String(stat)}'.`);
    if (stats.length === 0) throw new Error("Zonal statistics requires at least one statistic.");
    const grid = rasterGridFromInfo(raw.info);
    const warnings: string[] = [];
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-zonal-"));
    try {
      const prepared = await this.reprojectVectorForRaster(
        zonePath,
        zoneLayer.name,
        zoneLayer.crs,
        raw.info.crs,
        directory,
        options,
      );
      warnings.push(...prepared.warnings);
      const zoneRasterPath = path.join(directory, "zones.tif");
      const sentinel = -999999;
      const rasterizeArgs = [
        "-of", "GTiff", "-ot", "Float64",
        "-te", String(grid.minX), String(grid.minY), String(grid.maxX), String(grid.maxY),
        "-ts", String(grid.width), String(grid.height),
        "-init", String(sentinel), "-a_nodata", String(sentinel),
        ...(raw.info.crs ? ["-a_srs", raw.info.crs] : []),
        "-a", options.zoneField,
        ...(options.allTouched ? ["-at"] : []),
        ...(prepared.layerName ? ["-l", prepared.layerName] : []),
        prepared.path, zoneRasterPath,
      ];
      await this.gdal.runGdalUtility("gdal_rasterize", rasterizeArgs, { signal: options.signal });
      const zoneRaw = await this.readBandRaw(zoneRasterPath, 1, options);
      if (zoneRaw.values.length !== raw.values.length) throw new Error("Zone raster grid does not match source raster grid.");
      const band = options.band ?? 1;
      const sourceNoData = rasterBandNoData(raw.info, band);
      interface Accumulator { count: number; sum: number; sumSq: number; min: number; max: number }
      const accumulators = new Map<number, Accumulator>();
      let pixelCount = 0;
      for (let index = 0; index < raw.values.length; index += 1) {
        const zone = zoneRaw.values[index]!;
        if (!Number.isFinite(zone) || zone === sentinel) continue;
        const value = raw.values[index]!;
        if (!Number.isFinite(value) || (sourceNoData !== null && value === sourceNoData)) continue;
        pixelCount += 1;
        let accumulator = accumulators.get(zone);
        if (!accumulator) {
          accumulator = { count: 0, sum: 0, sumSq: 0, min: value, max: value };
          accumulators.set(zone, accumulator);
        }
        accumulator.count += 1;
        accumulator.sum += value;
        accumulator.sumSq += value * value;
        if (value < accumulator.min) accumulator.min = value;
        if (value > accumulator.max) accumulator.max = value;
      }
      const maxRows = Math.max(1, Math.min(50_000, Math.trunc(options.maxRows ?? 10_000)));
      const zoneValues = [...accumulators.keys()].sort((a, b) => a - b);
      const rows = zoneValues.slice(0, maxRows).map((zone) => {
        const accumulator = accumulators.get(zone)!;
        const mean = accumulator.sum / accumulator.count;
        const variance = Math.max(0, accumulator.sumSq / accumulator.count - mean * mean);
        const row: Record<string, number> = { [options.zoneField]: zone };
        if (stats.includes("count")) row.count = accumulator.count;
        if (stats.includes("min")) row.min = accumulator.min;
        if (stats.includes("max")) row.max = accumulator.max;
        if (stats.includes("sum")) row.sum = accumulator.sum;
        if (stats.includes("mean")) row.mean = mean;
        if (stats.includes("stddev")) row.stddev = Math.sqrt(variance);
        return row;
      });
      if (zoneValues.length > maxRows) warnings.push(`zonal statistics truncated to first ${maxRows} zones of ${zoneValues.length}.`);
      return {
        zoneField: options.zoneField,
        stats,
        rows,
        zoneCount: accumulators.size,
        pixelCount,
        warnings,
      };
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  async interpolate(
    pointPath: string,
    outputPath: string,
    options: RasterInterpolationOptions,
  ): Promise<GisRasterInfo> {
    const vectorInfo = await this.gdal.inspect(pointPath, { sourceEncoding: "UTF-8" });
    const layer = selectLayer(vectorInfo, options.sourceLayer);
    if (!/point/i.test(layer.geometryType ?? "")) throw new Error("Interpolation requires a point vector layer.");
    if (!layer.fields.some((field) => field.name === options.zField)) {
      throw new Error(`Z field '${options.zField}' does not exist in layer '${layer.name}'.`);
    }
    const algorithms: RasterInterpolationAlgorithm[] = ["invdist", "linear", "nearest", "average"];
    if (!algorithms.includes(options.algorithm)) throw new Error(`Unsupported interpolation algorithm '${String(options.algorithm)}'.`);
    const warnings: string[] = [];
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-grid-"));
    try {
      let extent: GisSpatialExtent | null;
      let width: number;
      let height: number;
      let crs: string | null;
      if (options.templateRasterPath) {
        const template = await this.gdal.inspectRaster(options.templateRasterPath);
        if (!template.extent) throw new Error("Template raster has no valid extent.");
        extent = template.extent;
        width = template.width;
        height = template.height;
        crs = template.crs;
      } else {
        if (!layer.extent || ![layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY].every(Number.isFinite)) {
          throw new Error("Input points have no valid extent.");
        }
        if (crsUnitOf(layer.crs) === "degree") {
          throw new Error("Interpolation with cellSizeMeters requires projected input points, or provide templateRasterHandle.");
        }
        if (options.cellSizeMeters === undefined) throw new Error("Interpolation requires cellSizeMeters or templateRasterHandle.");
        const cellSize = validatePositive(options.cellSizeMeters, 0, "Cell size");
        extent = layer.extent;
        width = Math.max(1, Math.ceil((extent.maxX - extent.minX) / cellSize - 1e-9));
        height = Math.max(1, Math.ceil((extent.maxY - extent.minY) / cellSize - 1e-9));
        crs = layer.crs;
      }
      if (!extent || width < 1 || height < 1) throw new Error("Invalid interpolation grid extent or size.");
      if (width * height > MAX_RAW_RASTER_PIXELS * 2) {
        throw new Error(`Interpolation grid ${width}×${height} is too large for local analysis.`);
      }
      const prepared = await this.reprojectVectorForRaster(
        pointPath,
        layer.name,
        layer.crs,
        crs,
        directory,
        options,
      );
      warnings.push(...prepared.warnings);
      const algorithmParts: string[] = [options.algorithm];
      if (options.algorithm === "invdist" || options.algorithm === "average") {
        if (options.power !== undefined && options.algorithm === "invdist") {
          if (!Number.isFinite(options.power) || options.power <= 0) throw new Error("IDW power must be positive.");
          algorithmParts.push(`power=${options.power}`);
        }
        if (options.smoothing !== undefined && options.algorithm === "invdist") {
          if (!Number.isFinite(options.smoothing) || options.smoothing < 0) throw new Error("IDW smoothing must be non-negative.");
          algorithmParts.push(`smoothing=${options.smoothing}`);
        }
        if (options.radius !== undefined) {
          const radius = validatePositive(options.radius, 0, "Search radius");
          algorithmParts.push(`radius1=${radius}`, `radius2=${radius}`);
        }
        if (options.minPoints !== undefined) algorithmParts.push(`min_points=${Math.max(1, Math.trunc(options.minPoints))}`);
        if (options.maxPoints !== undefined) algorithmParts.push(`max_points=${Math.max(1, Math.trunc(options.maxPoints))}`);
      }
      const args = [
        "-of", "GTiff", "-ot", "Float32",
        "-zfield", options.zField, "-a", algorithmParts.join(":"),
        "-txe", String(extent.minX), String(extent.maxX),
        "-tye", String(extent.minY), String(extent.maxY),
        "-outsize", String(width), String(height),
        "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE",
        ...(crs ? ["-a_srs", crs] : []),
        ...(prepared.layerName ? ["-l", prepared.layerName] : []),
        prepared.path, path.resolve(outputPath),
      ];
      await mkdir(path.dirname(path.resolve(outputPath)), { recursive: true });
      await rm(outputPath, { force: true }).catch(() => undefined);
      await this.gdal.runGdalUtility("gdal_grid", args, { signal: options.signal });
      const out = await this.gdal.inspectRaster(outputPath);
      void warnings;
      return out;
    } finally {
      await rm(directory, { recursive: true, force: true }).catch(() => undefined);
    }
  }
}
