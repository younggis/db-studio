import { existsSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import path, { delimiter } from "node:path";
import { fileURLToPath } from "node:url";

export type GisEngineMode = "auto" | "rust" | "cli";

export interface GisNativeEngineInfo {
  name: string;
  version: string;
  rustEdition: string;
  rayonThreads: number;
  platform: string;
  arch: string;
}

export interface GisNativeAddon {
  engineInfoJson(): string;
  // Phase 1
  transformChinaCoordinateJson?(requestJson: string): string;
  transformGeoJsonSeqFileAsync?(requestJson: string): Promise<string>;
  findInvalidDbfUtf8Json?(requestJson: string): string;
  scanTextUtf8Json?(requestJson: string): string;
  gdalInspectAsync?(requestJson: string): Promise<string>;
  gdalScanDimensionsAsync?(requestJson: string): Promise<string>;
  gdalPreviewAttributesAsync?(requestJson: string): Promise<string>;
  // Phase 2
  gdalInspectRasterAsync?(requestJson: string): Promise<string>;
  gdalConvertVectorAsync?(requestJson: string): Promise<string>;
  gdalChinaCrsDirectShiftAsync?(requestJson: string): Promise<string>;
  gdalRasterReclassifyAsync?(requestJson: string): Promise<string>;
  gdalRasterExtractPointsAsync?(requestJson: string): Promise<string>;
  // Phase 3
  geosSingleLayerOpAsync?(requestJson: string): Promise<string>;
  geosSpatialFilterAsync?(requestJson: string): Promise<string>;
  // Batch 2 & 3
  batchWkbToGeoJsonAsync?(requestJson: string): Promise<string>;
  exportRowsToFileAsync?(requestJson: string): Promise<string>;
  // GIS Exchange Layer Editing, Georeferencing & Snapping
  snapPointJson?(requestJson: string): string;
  solveGeorefJson?(requestJson: string): string;
  applyGeorefPointJson?(requestJson: string): string;
  validateEditGeometryJson?(requestJson: string): string;
}

export interface GisNativeStatus {
  mode: GisEngineMode;
  loaded: boolean;
  addonPath: string | null;
  engineInfo: GisNativeEngineInfo | null;
  loadError: string | null;
}

export function resolveGisEngineMode(env: NodeJS.ProcessEnv = process.env): GisEngineMode {
  const raw = env.DBSTUDIO_GIS_ENGINE?.trim().toLowerCase();
  if (raw === "cli" || raw === "legacy" || raw === "off" || raw === "0") return "cli";
  if (raw === "rust" || raw === "native" || raw === "force") return "rust";
  return "auto";
}

function nativeAddonFilename(): string {
  return `gis-native.${process.platform}-${process.arch}.node`;
}

function candidateAddonPaths(env: NodeJS.ProcessEnv): string[] {
  const filename = nativeAddonFilename();
  const candidates: string[] = [];
  if (env.DBSTUDIO_GIS_NATIVE_PATH?.trim()) {
    candidates.push(path.resolve(env.DBSTUDIO_GIS_NATIVE_PATH.trim()));
  }
  const here = path.dirname(fileURLToPath(import.meta.url));
  candidates.push(
    path.resolve(here, "..", "native", filename),
    path.resolve(here, "native", filename),
    path.resolve(here, "node_modules", "@db-studio", "gis", "native", filename),
    path.resolve(process.cwd(), "packages", "gis", "native", filename),
  );
  return [...new Set(candidates)];
}

let cachedAttempted = false;
let cachedAddon: GisNativeAddon | null = null;
let cachedPath: string | null = null;
let cachedInfo: GisNativeEngineInfo | null = null;
let cachedError: string | null = null;

export function resetGisNativeCache(): void {
  cachedAttempted = false;
  cachedAddon = null;
  cachedPath = null;
  cachedInfo = null;
  cachedError = null;
}

export function loadGisNativeAddon(env: NodeJS.ProcessEnv = process.env): GisNativeAddon | null {
  const mode = resolveGisEngineMode(env);
  if (mode === "cli") return null;

  if (!cachedAttempted) {
    cachedAttempted = true;
    const req = createRequire(import.meta.url);
    for (const candidate of candidateAddonPaths(env)) {
      if (!existsSync(candidate)) continue;
      try {
        const loaded = req(candidate) as GisNativeAddon;
        const info = JSON.parse(loaded.engineInfoJson()) as GisNativeEngineInfo;
        cachedAddon = loaded;
        cachedPath = candidate;
        cachedInfo = info;
        cachedError = null;
        break;
      } catch (error) {
        cachedError = error instanceof Error ? error.message : String(error);
      }
    }
    if (!cachedAddon && !cachedError) {
      cachedError = `Native GIS addon (${nativeAddonFilename()}) not found in search paths.`;
    }
  }

  if (mode === "rust" && !cachedAddon) {
    throw new Error(`DBSTUDIO_GIS_ENGINE=rust was requested, but native addon failed to load: ${cachedError ?? "unknown error"}`);
  }

  return cachedAddon;
}

export function getGisNativeStatus(env: NodeJS.ProcessEnv = process.env): GisNativeStatus {
  const mode = resolveGisEngineMode(env);
  if (mode === "cli") {
    return {
      mode,
      loaded: false,
      addonPath: null,
      engineInfo: null,
      loadError: null,
    };
  }
  const addon = loadGisNativeAddon(env);
  return {
    mode,
    loaded: Boolean(addon),
    addonPath: cachedPath,
    engineInfo: cachedInfo,
    loadError: cachedError,
  };
}

function dirHasGdalLibrary(dir: string): boolean {
  if (!existsSync(dir)) return false;
  try {
    const entries = readdirSync(dir);
    if (process.platform === "win32") {
      return entries.some((name) => /^gdal\d*\.dll$/i.test(name));
    }
    if (process.platform === "darwin") {
      return entries.some((name) => /^libgdal(\.\d+)*\.dylib$/i.test(name));
    }
    return entries.some((name) => /^libgdal\.so(\.\d+)*$/i.test(name));
  } catch {
    return false;
  }
}

/**
 * Resolves the GDAL bin directory containing `gdal312.dll` / `libgdal.so` for
 * the given process env. Returns `null` if the env points to a mock CLI stub
 * without a real shared library, allowing transparent CLI fallback in tests.
 */
export function resolveNativeGdalBin(env: NodeJS.ProcessEnv = process.env): string | null {
  const candidates: string[] = [];
  if (env.DBSTUDIO_GDAL_BIN?.trim()) {
    candidates.push(path.resolve(env.DBSTUDIO_GDAL_BIN.trim()));
  }
  for (const dir of (env.PATH ?? "").split(delimiter).filter(Boolean)) {
    candidates.push(path.resolve(dir));
  }
  for (const dir of candidates) {
    const hasOgr = process.platform === "win32"
      ? existsSync(path.join(dir, "ogrinfo.exe")) || existsSync(path.join(dir, "ogr2ogr.exe"))
      : existsSync(path.join(dir, "ogrinfo")) || existsSync(path.join(dir, "ogr2ogr"));
    if (hasOgr) {
      // If the first directory on PATH/DBSTUDIO_GDAL_BIN with ogrinfo is a mock
      // stub without gdal*.dll, do not bypass it.
      return dirHasGdalLibrary(dir) ? dir : null;
    }
    if (dirHasGdalLibrary(dir)) return dir;
  }
  return null;
}

export function pickGdalEnvMap(env: NodeJS.ProcessEnv): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of ["GDAL_DATA", "PROJ_DATA", "PROJ_LIB", "SHAPE_ENCODING", "OGR_ZIP_ENCODING", "CPL_ZIP_ENCODING"]) {
    const val = env[key];
    if (typeof val === "string" && val.length > 0) out[key] = val;
  }
  return out;
}
