import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { delimiter } from "node:path";
import { spawnSync } from "node:child_process";

const GDAL_DATA_MARKERS = ["gdalvrt.xsd", "gcs.csv", "pcs.csv"];

/** Adds sibling GDAL/PROJ data paths without changing the caller's environment. */
export function resolveGdalRuntimeEnvironment(source: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const environment = { ...source };
  // Windows commonly exposes PATH as "Path"; spreading process.env into a
  // plain object makes property lookups case-sensitive, so normalize PATH.
  if (!environment.PATH) {
    const pathKey = Object.keys(environment).find((key) => key.toUpperCase() === "PATH");
    if (pathKey) environment.PATH = environment[pathKey];
  }
  const candidates = [environment.DBSTUDIO_GDAL_BIN, ...(environment.PATH ?? "").split(delimiter)]
    .filter((directory): directory is string => Boolean(directory))
    .map((directory) => path.resolve(directory));
  const binaryDirectory = candidates.find((directory) =>
    ["ogr2ogr.exe", "ogr2ogr"].some((name) => existsSync(path.join(directory, name))),
  );
  if (!binaryDirectory) return environment;

  const runtimeRoot = path.resolve(binaryDirectory, "..");
  if (!environment.GDAL_DATA) {
    const dataCandidates = [
      path.join(runtimeRoot, "data"),
      path.join(runtimeRoot, "share", "gdal"),
      path.join(runtimeRoot, "apps", "gdal", "share", "gdal"),
      path.join(runtimeRoot, "apps", "gdal", "share"),
    ];
    const gdalData = dataCandidates.find((directory) =>
      GDAL_DATA_MARKERS.some((marker) => existsSync(path.join(directory, marker))),
    );
    if (gdalData) environment.GDAL_DATA = gdalData;
  }

  const projCandidates = [
    path.join(runtimeRoot, "proj"),
    path.join(runtimeRoot, "share", "proj"),
    path.join(runtimeRoot, "apps", "proj", "share", "proj"),
    path.join(runtimeRoot, "apps", "gdal", "share", "proj"),
    path.join(runtimeRoot, "share"),
  ];
  const projData = environment.PROJ_DATA || environment.PROJ_LIB || projCandidates.find((directory) =>
    existsSync(path.join(directory, "proj.db")),
  );
  if (projData) {
    if (!environment.PROJ_DATA) environment.PROJ_DATA = projData;
    if (!environment.PROJ_LIB) environment.PROJ_LIB = projData;
  }

  return environment;
}

export interface GdalSpatialCapabilities {
  sqliteVersion: string | null;
  spatialiteVersion: string | null;
  geosVersion: string | null;
  sqliteAvailable: boolean;
  spatialiteAvailable: boolean;
  geosAvailable: boolean;
  /** "full" enables SpatiaLite/GEOS analysis operators; "limited" keeps ETL/reproject only. */
  spatialAnalysisMode: "full" | "limited";
  probedAt: string;
}

const PROBE_SQL = "SELECT sqlite_version() AS sqlite_version, spatialite_version() AS spatialite_version, geos_version() AS geos_version";
const capabilityCache = new Map<string, GdalSpatialCapabilities>();

function resolveExecutableIn(env: NodeJS.ProcessEnv, name: string): string | null {
  const extension = process.platform === "win32" ? ".exe" : "";
  const names = [name + extension, name];
  const candidates: string[] = [];
  if (env.DBSTUDIO_GDAL_BIN) {
    for (const fileName of names) candidates.push(path.join(env.DBSTUDIO_GDAL_BIN, fileName));
  }
  for (const directory of (env.PATH ?? "").split(delimiter).filter(Boolean)) {
    for (const fileName of names) candidates.push(path.join(directory, fileName));
  }
  return candidates.find((candidate) => existsSync(candidate)) ?? null;
}

/** Probes the bundled OGR SQLite dialect for SQLite, SpatiaLite and GEOS support. */
export function probeGdalSpatialCapabilities(source: NodeJS.ProcessEnv = process.env): GdalSpatialCapabilities {
  const env = resolveGdalRuntimeEnvironment(source);
  const ogrinfo = resolveExecutableIn(env, "ogrinfo");
  const probedAt = new Date().toISOString();
  if (!ogrinfo) {
    return {
      sqliteVersion: null,
      spatialiteVersion: null,
      geosVersion: null,
      sqliteAvailable: false,
      spatialiteAvailable: false,
      geosAvailable: false,
      spatialAnalysisMode: "limited",
      probedAt,
    };
  }
  const cacheKey = `${ogrinfo}\0${env.GDAL_DATA ?? ""}\0${env.PROJ_DATA ?? env.PROJ_LIB ?? ""}`;
  const cached = capabilityCache.get(cacheKey);
  if (cached) return { ...cached, probedAt: cached.probedAt };
  let directory: string | undefined;
  try {
    directory = mkdtempSync(path.join(os.tmpdir(), "dbstudio-gdal-probe-"));
    const fixture = path.join(directory, "probe.geojson");
    writeFileSync(fixture, JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { id: 1 },
        geometry: { type: "Point", coordinates: [0, 0] },
      }],
    }));
    const result = spawnSync(ogrinfo, [
      "-ro", "-json", "-features", "-dialect", "sqlite", "-sql", PROBE_SQL, fixture,
    ], {
      encoding: "utf8",
      env,
      windowsHide: true,
      timeout: 15_000,
      maxBuffer: 4 * 1024 * 1024,
    });
    let sqliteVersion: string | null = null;
    let spatialiteVersion: string | null = null;
    let geosVersion: string | null = null;
    if (result.status === 0 && result.stdout) {
      try {
        const parsed = JSON.parse(result.stdout) as {
          layers?: Array<{ features?: Array<{ properties?: Record<string, unknown> }> }>;
        };
        const properties = parsed.layers?.[0]?.features?.[0]?.properties ?? {};
        const stringOf = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : null);
        sqliteVersion = stringOf(properties.sqlite_version);
        spatialiteVersion = stringOf(properties.spatialite_version);
        geosVersion = stringOf(properties.geos_version);
      } catch { /* A malformed probe result falls back to "limited". */ }
    }
    const capabilities: GdalSpatialCapabilities = {
      sqliteVersion,
      spatialiteVersion,
      geosVersion,
      sqliteAvailable: Boolean(sqliteVersion),
      spatialiteAvailable: Boolean(spatialiteVersion),
      geosAvailable: Boolean(geosVersion),
      spatialAnalysisMode: spatialiteVersion && geosVersion ? "full" : "limited",
      probedAt,
    };
    capabilityCache.set(cacheKey, capabilities);
    return { ...capabilities };
  } finally {
    if (directory) rmSync(directory, { recursive: true, force: true });
  }
}

export function clearGdalCapabilityCache(): void {
  capabilityCache.clear();
}
