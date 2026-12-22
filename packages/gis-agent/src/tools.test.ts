import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it, vi } from "vitest";
import { GdalService, SpatialAnalysisService, type GdalPostgresConnection } from "@db-studio/gis";
import { createGisToolRegistry, type GisToolRuntime } from "./tools.js";
import { ScopeGuard, createSessionScope, datasetHandleFromRasterInfo } from "./scope.js";
import type { DatasetHandle } from "./types.js";

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-ai-tools-test-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../apps/desktop/resources/gdal/bin",
);
const realGdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "gdaldem.exe")) ? fixtureGdalBin : "");
const realGdalEnv = {
  ...process.env,
  DBSTUDIO_GDAL_BIN: realGdalBin,
  PATH: `${realGdalBin}${path.delimiter}${process.env.PATH ?? ""}`,
};

const handle: DatasetHandle = {
  handleId: "L1",
  kind: "local_file",
  displayName: "roads.geojson",
  resolvedPath: path.join(root, "roads.geojson"),
  layerName: "roads",
  metadata: {
    driver: "GeoJSON",
    geometryType: "LineString",
    featureCount: 5,
    crsCode: "EPSG:4326",
    crsUnit: "degree",
    bbox: [116, 39, 117, 40],
    plain: true,
    fields: [{ name: "name", type: "String" }],
  } as never,
};

function runtimeWith(
  scope: ReturnType<typeof createSessionScope>,
  resolveConnection?: (connectionId: string) => Promise<GdalPostgresConnection | undefined>,
): { ctx: GisToolRuntime; resolveSpy: ReturnType<typeof vi.fn> } {
  const resolveSpy = vi.fn(resolveConnection ?? (async () => undefined));
  const gdal = {
    importToPostgres: vi.fn(async () => ({
      operation: "import",
      status: "completed",
      input: "in",
      output: "public.roads",
      featureCount: 5,
      successfulFeatures: 5,
      failedFeatures: 0,
      failedSamples: [],
      warnings: [],
    })),
    inspectPostgresTable: vi.fn(),
    exportFromPostgres: vi.fn(),
    inspect: vi.fn(),
  } as unknown as GdalService;
  return {
    resolveSpy,
    ctx: {
      scope,
      guard: new ScopeGuard(scope),
      gdal,
      analysis: {} as never,
      resolveConnection: resolveSpy as never,
    },
  };
}

describe("PostGIS tool credential isolation and authorization", () => {
  it("rejects unauthorized/read-only connection IDs before resolving credentials", async () => {
    const scope = createSessionScope({
      sessionId: "tools-auth",
      allowedOutputDir: path.join(root, "exports"),
      sessionTempDir: path.join(root, "temp"),
      authorizedConnections: { "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] } },
    });
    scope.activeInputs.set("L1", handle);
    const { ctx, resolveSpy } = runtimeWith(scope, async () => ({ host: "h", database: "db", user: "u", password: "secret" }));
    const registry = createGisToolRegistry();
    await expect(registry.execute("gis_import_postgis", {
      sourceHandle: "L1", connectionId: "pg-ro", schema: "gis", tableName: "roads", mode: "create",
    }, ctx)).rejects.toMatchObject({ code: "CONNECTION_READ_ONLY" });
    expect(resolveSpy).not.toHaveBeenCalled();

    await expect(registry.execute("gis_import_postgis", {
      sourceHandle: "L1", connectionId: "postgres://user:password@host/db", schema: "public", tableName: "roads",
    }, ctx)).rejects.toMatchObject({ code: "CONNECTION_NOT_AUTHORIZED" });
    expect(resolveSpy).not.toHaveBeenCalled();

    await expect(registry.execute("gis_import_postgis", {
      sourceHandle: "L1", connectionId: "pg-ro", schema: "secret_schema", tableName: "roads",
    }, ctx)).rejects.toMatchObject({ code: "CONNECTION_READ_ONLY" });
    expect(resolveSpy).not.toHaveBeenCalled();
  });

  it("injects credentials only inside the sidecar resolver and never returns them in tool results", async () => {
    const scope = createSessionScope({
      sessionId: "tools-rw",
      allowedOutputDir: path.join(root, "exports"),
      sessionTempDir: path.join(root, "temp"),
      authorizedConnections: { "pg-rw": { mode: "read_write", allowedSchemas: ["public", "gis_work"] } },
    });
    scope.activeInputs.set("L1", handle);
    const secretConnection: GdalPostgresConnection = {
      host: "db.internal", port: 5432, database: "gis", user: "agent", password: "super-secret-password",
    };
    const { ctx, resolveSpy } = runtimeWith(scope, async () => secretConnection);
    const registry = createGisToolRegistry();
    const outcome = await registry.execute("gis_import_postgis", {
      sourceHandle: "L1", connectionId: "pg-rw", schema: "gis_work", tableName: "roads_clipped", mode: "overwrite",
    }, ctx);
    expect(resolveSpy).toHaveBeenCalledWith("pg-rw");
    const importCall = (ctx.gdal as unknown as { importToPostgres: ReturnType<typeof vi.fn> }).importToPostgres;
    expect(importCall).toHaveBeenCalledTimes(1);
    expect(importCall.mock.calls[0]![2]).toEqual(secretConnection);
    expect(JSON.stringify(outcome)).not.toContain("super-secret-password");
    expect(outcome.outputHandle).toBeUndefined();
    expect(outcome.summary).toContain("gis_work.roads_clipped");
  });

  it("rejects table/schema identifiers that are not plain SQL identifiers", async () => {
    const scope = createSessionScope({
      sessionId: "tools-ident",
      allowedOutputDir: path.join(root, "exports"),
      sessionTempDir: path.join(root, "temp"),
      authorizedConnections: { "pg-rw": { mode: "read_write" } },
    });
    scope.activeInputs.set("L1", handle);
    const { ctx, resolveSpy } = runtimeWith(scope, async () => ({}));
    const registry = createGisToolRegistry();
    await expect(registry.execute("gis_import_postgis", {
      sourceHandle: "L1", connectionId: "pg-rw", schema: "public", tableName: "roads; DROP TABLE x",
    }, ctx)).rejects.toThrow(/plain SQL identifiers/);
    expect(resolveSpy).not.toHaveBeenCalled();
  });

  it("supports multi-engine gis_import_database and gis_export_database through databaseTransfer with ScopeGuard", async () => {
    const scope = createSessionScope({
      sessionId: "tools-multi-db",
      allowedOutputDir: path.join(root, "exports"),
      sessionTempDir: path.join(root, "temp"),
      authorizedConnections: {
        "mysql-rw": { mode: "read_write", allowedSchemas: ["gis_db"] },
        "oracle-ro": { mode: "read_only", allowedSchemas: ["GIS_USER"] },
      },
    });
    scope.activeInputs.set("L1", handle);
    const { ctx } = runtimeWith(scope);
    const importSpy = vi.fn(async (input) => ({
      engine: "mysql",
      table: `${input.schema}.${input.tableName}`,
      status: "completed",
      featureCount: 12,
      successfulFeatures: 12,
      failedFeatures: 0,
      warnings: [],
    }));
    const exportSpy = vi.fn(async (input) => ({
      engine: "oracle",
      outputPath: input.outputPath,
      featureCount: 8,
      crs: "EPSG:4326",
      warnings: [],
    }));
    ctx.databaseTransfer = { importToDatabase: importSpy, exportFromDatabase: exportSpy };

    const registry = createGisToolRegistry();
    await expect(registry.execute("gis_import_database", {
      sourceHandle: "L1", connectionId: "oracle-ro", schema: "GIS_USER", tableName: "ROADS",
    }, ctx)).rejects.toMatchObject({ code: "CONNECTION_READ_ONLY" });
    await expect(registry.execute("gis_import_database", {
      sourceHandle: "L1", connectionId: "mysql-rw", schema: "forbidden_db", tableName: "roads",
    }, ctx)).rejects.toMatchObject({ code: "SCHEMA_NOT_AUTHORIZED" });

    const imported = await registry.execute("gis_import_database", {
      sourceHandle: "L1", connectionId: "mysql-rw", schema: "gis_db", tableName: "roads", mode: "overwrite",
    }, ctx);
    expect(importSpy).toHaveBeenCalledTimes(1);
    expect(imported.data.engine).toBe("mysql");
    expect(imported.summary).toContain("gis_db.roads");

    const exported = await registry.execute("gis_export_database", {
      connectionId: "oracle-ro", schema: "GIS_USER", table: "ROADS", outputFilename: "oracle_roads.geojson",
    }, ctx);
    expect(exportSpy).toHaveBeenCalledTimes(1);
    expect(exported.data.engine).toBe("oracle");
    expect(exported.outputPath).toContain("oracle_roads.geojson");
  });
});

describe.skipIf(!realGdalBin)("local raster agent tools (no PostGIS)", () => {
  it("chains raster tools through temp handles and blocks wrong handle kinds", async () => {
    const gdal = new GdalService(realGdalEnv);
    const demDir = path.join(root, "raster-tools");
    const ascPath = path.join(demDir, "dem.asc");
    const demPath = path.join(demDir, "dem.tif");
    mkdirSync(demDir, { recursive: true });
    writeFileSync(ascPath, [
      "ncols 4",
      "nrows 4",
      "xllcorner 0",
      "yllcorner 0",
      "cellsize 100",
      "NODATA_value -9999",
      "100 110 120 130",
      "110 120 130 140",
      "120 130 140 150",
      "130 140 150 160",
    ].join("\n"), "utf8");
    await gdal.runGdalUtility("gdal_translate", ["-q", "-of", "GTiff", "-a_srs", "EPSG:3857", ascPath, demPath]);
    const rasterInfo = await gdal.inspectRaster(demPath);
    const rasterHandle = datasetHandleFromRasterInfo("L1", "local_file", demPath, rasterInfo);
    const vectorHandle: DatasetHandle = {
      handleId: "L2",
      kind: "local_file",
      displayName: "points.geojson",
      resolvedPath: path.join(demDir, "points.geojson"),
      layerName: "points",
      metadata: {
        driver: "GeoJSON",
        geometryType: "Point",
        featureCount: 1,
        crsCode: "EPSG:3857",
        crsUnit: "meter",
        bbox: [0, 0, 100, 100],
        fields: [{ name: "z", type: "Real" }],
      },
    };
    const scope = createSessionScope({
      sessionId: "raster-tools",
      allowedOutputDir: path.join(root, "raster-exports"),
      sessionTempDir: path.join(demDir, "temp"),
      activeInputs: [rasterHandle, vectorHandle],
    });
    const ctx: GisToolRuntime = {
      scope,
      guard: new ScopeGuard(scope),
      gdal,
      analysis: {} as never,
    };
    const registry = createGisToolRegistry();

    const slope = await registry.execute("gis_raster_terrain", {
      sourceHandle: "L1",
      mode: "slope",
      percent: true,
    }, ctx);
    expect(slope.outputHandle).toBe("T1");
    expect(slope.summary).toContain("地形分析");
    expect(slope.data.width).toBe(4);
    const slopeHandle = scope.tempLayers.get("T1")!;
    expect(slopeHandle.resolvedPath && existsSync(slopeHandle.resolvedPath)).toBe(true);

    const reclassified = await registry.execute("gis_raster_reclassify", {
      sourceHandle: "T1",
      rules: [{ max: 200, newValue: 1 }, { min: 200, newValue: 2 }],
    }, ctx);
    expect(reclassified.outputHandle).toBe("T2");

    const resampled = await registry.execute("gis_raster_resample", {
      sourceHandle: "T2",
      width: 2,
      height: 2,
      resampling: "average",
    }, ctx);
    expect(resampled.outputHandle).toBe("T3");
    expect(resampled.data.width).toBe(2);

    await expect(registry.execute("gis_raster_terrain", {
      sourceHandle: "L2",
      mode: "slope",
    }, ctx)).rejects.toThrow(/不是栅格图层/);
  }, 300_000);
});

describe.skipIf(!realGdalBin)("local vector agent tools parity", () => {
  it("executes Delaunay, polygons-to-lines, lines-to-polygons and minimum bounding box as temp layers", async () => {
    const gdal = new GdalService(realGdalEnv);
    const dir = path.join(root, "vector-tools");
    mkdirSync(dir, { recursive: true });
    const inputs = {
      points: {
        type: "FeatureCollection",
        features: [
          { type: "Feature", properties: { pid: 1 }, geometry: { type: "Point", coordinates: [116, 39] } },
          { type: "Feature", properties: { pid: 2 }, geometry: { type: "Point", coordinates: [117, 39] } },
          { type: "Feature", properties: { pid: 3 }, geometry: { type: "Point", coordinates: [116.5, 40] } },
          { type: "Feature", properties: { pid: 4 }, geometry: { type: "Point", coordinates: [116.5, 39.5] } },
        ],
      },
      polygons: {
        type: "FeatureCollection",
        features: [{
          type: "Feature",
          properties: { name: "A" },
          geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
        }],
      },
      lines: {
        type: "FeatureCollection",
        features: [
          { type: "Feature", properties: { name: "open" }, geometry: { type: "LineString", coordinates: [[116, 39], [117, 39], [117, 40], [116, 40]] } },
          { type: "Feature", properties: { name: "closed" }, geometry: { type: "LineString", coordinates: [[118, 39], [119, 39], [119, 40], [118, 39]] } },
        ],
      },
    };
    const toHandle = (handleId: string, name: keyof typeof inputs): DatasetHandle => {
      const filePath = path.join(dir, `${name}.geojson`);
      writeFileSync(filePath, JSON.stringify(inputs[name]));
      return {
        handleId,
        kind: "local_file",
        displayName: `${name}.geojson`,
        resolvedPath: filePath,
        layerName: name,
        metadata: {
          driver: "GeoJSON",
          geometryType: name === "points" ? "Point" : name === "lines" ? "LineString" : "Polygon",
          featureCount: inputs[name].features.length,
          crsCode: "EPSG:4326",
          crsUnit: "degree",
          bbox: [116, 39, 119, 40],
          plain: true,
          fields: [{ name: "name", type: "String" }],
        } as never,
      };
    };
    const scope = createSessionScope({
      sessionId: "vector-tools",
      allowedOutputDir: path.join(dir, "exports"),
      sessionTempDir: path.join(dir, "temp"),
      activeInputs: [toHandle("L1", "points"), toHandle("L2", "polygons"), toHandle("L3", "lines")],
    });
    const ctx: GisToolRuntime = {
      scope,
      guard: new ScopeGuard(scope),
      gdal,
      analysis: new SpatialAnalysisService({ gdal, tempRoot: scope.sessionTempDir }),
    };
    const registry = createGisToolRegistry();

    const triangles = await registry.execute("gis_delaunay_triangulation", { sourceHandle: "L1" }, ctx);
    expect(triangles.outputHandle).toBe("T1");
    expect(triangles.data.featureCount).toBe(3);

    const boundaries = await registry.execute("gis_polygons_to_lines", { sourceHandle: "L2" }, ctx);
    expect(boundaries.outputHandle).toBe("T2");
    expect(boundaries.data.featureCount).toBe(1);
    expect((boundaries.data.fields as Array<{ name: string }>).map((field) => field.name)).toContain("_ring_index");

    const closed = await registry.execute("gis_lines_to_polygons", { sourceHandle: "L3" }, ctx);
    expect(closed.outputHandle).toBe("T3");
    expect(closed.data.featureCount).toBe(2);

    const boxes = await registry.execute("gis_minimum_bounding_box", { sourceHandle: "L2" }, ctx);
    expect(boxes.outputHandle).toBe("T4");
    expect(boxes.data.featureCount).toBe(1);
    expect((boxes.data.fields as Array<{ name: string }>).map((field) => field.name)).toEqual(
      expect.arrayContaining(["mb_width", "mb_height", "mb_area"]),
    );
  }, 180_000);
});
