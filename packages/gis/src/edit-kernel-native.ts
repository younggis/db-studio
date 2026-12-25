import { loadGisNativeAddon, resolveGisEngineMode } from "./native.js";
import {
  DEFAULT_SNAP_CONFIG,
  SnapIndex,
  mapToPixel,
  pixelToMap,
  solveGeoreference,
  validateEditGeometry,
  type EditGeometryType,
  type GeoJsonGeometry,
  type GeorefSolution,
  type GeorefTransformMode,
  type GeometryValidationResult,
  type GroundControlPoint,
  type SnapConfig,
  type SnapExcludeVertex,
  type SnapResult,
} from "./edit-kernel.js";

export function snapPointWithNativeFallback(
  input: {
    cursor: [number, number];
    scale?: number;
    config?: SnapConfig;
    geometries: ReadonlyArray<GeoJsonGeometry | Record<string, unknown> | null | undefined>;
    excludeVertex?: SnapExcludeVertex | null;
  },
  env: NodeJS.ProcessEnv = process.env,
): SnapResult {
  const scale = input.scale ?? 1;
  const rawConfig = input.config ?? DEFAULT_SNAP_CONFIG;
  const config: SnapConfig = {
    ...rawConfig,
    tolerancePx: Number.isFinite(rawConfig.tolerancePx) ? rawConfig.tolerancePx : DEFAULT_SNAP_CONFIG.tolerancePx,
  };
  if (
    !Number.isFinite(input.cursor[0])
    || !Number.isFinite(input.cursor[1])
    || !Number.isFinite(scale)
    || scale <= 0
  ) {
    return {
      snapped: false,
      kind: null,
      point: [input.cursor[0], input.cursor[1]],
      distanceWorld: 0,
      distancePx: 0,
      layerIndex: null,
      featureIndex: null,
      partIndex: null,
      vertexIndex: null,
    };
  }
  if (resolveGisEngineMode(env) !== "cli") {
    const addon = loadGisNativeAddon(env);
    if (addon?.snapPointJson) {
      return JSON.parse(addon.snapPointJson(JSON.stringify({
        cursor: input.cursor,
        scale,
        config,
        geometries: input.geometries,
        excludeVertex: input.excludeVertex ?? null,
      }))) as SnapResult;
    }
  }
  const index = SnapIndex.fromGeometries(input.geometries);
  return index.snap(
    input.cursor,
    scale,
    config,
    input.excludeVertex,
  );
}

export function solveGeorefWithNativeFallback(
  gcps: ReadonlyArray<GroundControlPoint>,
  mode: GeorefTransformMode = "affine",
  imageWidth?: number,
  imageHeight?: number,
  env: NodeJS.ProcessEnv = process.env,
): GeorefSolution {
  const activeGcps: GroundControlPoint[] = [];
  for (const g of gcps) {
    if (!g.enabled) continue;
    if (![g.pixelX, g.pixelY, g.mapX, g.mapY].every(Number.isFinite)) {
      throw new Error(`控制点 ${g.id} 包含无效坐标`);
    }
    activeGcps.push(g);
  }
  if (resolveGisEngineMode(env) !== "cli") {
    const addon = loadGisNativeAddon(env);
    if (addon?.solveGeorefJson) {
      return JSON.parse(addon.solveGeorefJson(JSON.stringify({
        gcps: activeGcps,
        mode,
        imageWidth: imageWidth !== undefined && Number.isFinite(imageWidth) ? imageWidth : null,
        imageHeight: imageHeight !== undefined && Number.isFinite(imageHeight) ? imageHeight : null,
      }))) as GeorefSolution;
    }
  }
  return solveGeoreference(activeGcps, mode, imageWidth, imageHeight);
}

export function applyGeorefPointWithNativeFallback(
  solution: GeorefSolution,
  direction: "pixelToMap" | "mapToPixel",
  x: number,
  y: number,
  env: NodeJS.ProcessEnv = process.env,
): [number, number] {
  if (!Number.isFinite(x) || !Number.isFinite(y)) {
    throw new Error(direction === "pixelToMap" ? "像素坐标必须为有限数值" : "地理坐标必须为有限数值");
  }
  if (solution.mode === "affine" && !solution.affine) {
    throw new Error("Missing affine coefficients in GeorefSolution");
  }
  if (solution.mode === "polynomial2" && !solution.poly2) {
    throw new Error("Missing poly2 coefficients in GeorefSolution");
  }
  if (resolveGisEngineMode(env) !== "cli") {
    const addon = loadGisNativeAddon(env);
    if (addon?.applyGeorefPointJson) {
      const res = JSON.parse(addon.applyGeorefPointJson(JSON.stringify({
        solution,
        direction,
        x,
        y,
      }))) as { x: number; y: number };
      return [res.x, res.y];
    }
  }
  return direction === "pixelToMap" ? pixelToMap(solution, x, y) : mapToPixel(solution, x, y);
}

export function validateEditGeometryWithNativeFallback(
  input: {
    geometry: GeoJsonGeometry | Record<string, unknown>;
    expectedType?: EditGeometryType;
    useGeos?: boolean;
    makeValid?: boolean;
    gdalBin?: string;
  },
  env: NodeJS.ProcessEnv = process.env,
): GeometryValidationResult {
  if (resolveGisEngineMode(env) !== "cli") {
    const addon = loadGisNativeAddon(env);
    if (addon?.validateEditGeometryJson) {
      return JSON.parse(addon.validateEditGeometryJson(JSON.stringify({
        geometry: input.geometry,
        expectedType: input.expectedType ?? null,
        useGeos: input.useGeos ?? true,
        makeValid: input.makeValid ?? false,
        gdalBin: input.gdalBin ?? null,
      }))) as GeometryValidationResult;
    }
  }
  return validateEditGeometry(input.geometry, input.expectedType);
}
