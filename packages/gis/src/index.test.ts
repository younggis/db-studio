import { existsSync, readFileSync } from "node:fs";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import * as childProcess from "node:child_process";
import { EventEmitter } from "node:events";
import os from "node:os";
import path from "node:path";
import { PassThrough } from "node:stream";
import { afterEach, describe, expect, it, vi } from "vitest";
import { appendCrsOptions, appendGeometryValidityOptions, buildFieldProjectionSql, buildGeoJsonStringSubtypeSchemaOverride, buildKmlIdAttributeMapping, buildPostgresColumnTypeOverrides, buildPostgresNumericColumnTypeOverrides, companionFileWarnings, formatConversionWarnings, geoJsonJsonSubtypeImportWarning, GdalService, GisEncodingBlockedError, gisPreviewFeatureLimit, gisPreviewSimplifyTolerance, parseGisDriverCreationOptions, parseGisSpatialExtent, normalizeBaseGeometryType, resolvePostgisGeometryColumn } from "./index.js";

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  return { ...actual, execFile: vi.fn(), spawn: vi.fn(actual.spawn) };
});

const temporaryDirectories: string[] = [];

afterEach(async () => {
  await Promise.all(temporaryDirectories.splice(0).map((directory) => rm(directory, { recursive: true, force: true })));
  vi.restoreAllMocks();
  vi.clearAllMocks();
});


describe("scanFeatureDimensions early stop", () => {
  it("stops the subprocess once all four dimension signatures are seen", async () => {
    const service = new GdalService({ DBSTUDIO_GDAL_BIN: "unused" });
    const scanner = service as unknown as {
      runOgr2Ogr: (args: string[], options: unknown, env: NodeJS.ProcessEnv, onStdout?: (chunk: string) => void) => Promise<void>;
      scanFeatureDimensions: (prepared: { path: string; env: NodeJS.ProcessEnv; openOptions: string[]; cleanup: () => Promise<void> }, sourceLayer: string, spatialFilter: undefined, operationOptions: Record<string, unknown>) => Promise<{ signatures: Set<string>; targetSuffix: string; mixed: boolean }>;
    };
    let aborted = false;
    vi.spyOn(scanner, "runOgr2Ogr").mockImplementation(async (_args, options, _env, onStdout) => {
      const opts = options as { signal: AbortSignal };
      opts.signal.addEventListener("abort", () => { aborted = true; });
      for (const chunk of [
        'WKT\n"POINT (1 2)"\n"POINT Z (1 2 3)"\n"POINT M (1 2 4)"\n"POINT ZM (1 2 3 4)"\n',
        '"POINT (5 6)"\n'.repeat(100),
      ]) {
        if (opts.signal.aborted) break;
        onStdout?.(chunk);
      }
      if (opts.signal.aborted) throw new Error("cancelled");
    });
    const result = await scanner.scanFeatureDimensions(
      { path: "all-dimensions.geojson", env: {}, openOptions: [], cleanup: async () => undefined },
      "mixed", undefined, {},
    );
    expect(aborted).toBe(true);
    expect(result.signatures.size).toBe(4);
    expect(result.targetSuffix).toBe("ZM");
    expect(result.mixed).toBe(true);
  });
});

describe("GDAL driver creation options", () => {
  it("parses safe repeatable NAME=VALUE entries and rejects duplicates or control characters", () => {
    expect(parseGisDriverCreationOptions(["VERSION=1.2", "DESCRIPTION=Main road = test"])).toEqual([
      { name: "VERSION", value: "1.2" },
      { name: "DESCRIPTION", value: "Main road = test" },
    ]);
    expect(() => parseGisDriverCreationOptions(["SPATIAL_INDEX=NO", "spatial_index=YES"]))
      .toThrow("specified more than once");
    expect(() => parseGisDriverCreationOptions(["BAD-NAME=1"]))
      .toThrow("NAME=VALUE");
    expect(() => parseGisDriverCreationOptions(["DESCRIPTION=bad\nvalue"]))
      .toThrow("control characters");
  });
});

describe("GIS spatial filter parsing", () => {
  it("parses finite source-CRS bounds and rejects malformed or inverted extents", () => {
    expect(parseGisSpatialExtent("-1, 2.5, 3, 4")).toEqual({ minX: -1, minY: 2.5, maxX: 3, maxY: 4 });
    expect(() => parseGisSpatialExtent("1,2,3")).toThrow("four finite coordinates");
    expect(() => parseGisSpatialExtent("1,2,1,4")).toThrow("minimum bounds must be smaller");
  });
});

describe("GIS preview budgets", () => {
  it("gives point layers a larger preview sample than lines and polygons", () => {
    expect(gisPreviewFeatureLimit({ geometryType: "3D Point", baseGeometryType: null, geometryFields: [] })).toBe(100_000);
    expect(gisPreviewFeatureLimit({ geometryType: "Line String", baseGeometryType: null, geometryFields: [] })).toBe(40_000);
    expect(gisPreviewFeatureLimit({ geometryType: "Multi Polygon", baseGeometryType: null, geometryFields: [] })).toBe(10_000);
    expect(gisPreviewFeatureLimit({ geometryType: "GeometryCollection", baseGeometryType: null, geometryFields: [] })).toBe(10_000);
    expect(gisPreviewFeatureLimit(undefined)).toBe(10_000);
  });

  it("chooses a subpixel line/polygon simplification tolerance and leaves points exact", () => {
    const extent = { minX: 0, minY: -20, maxX: 400, maxY: 20 };
    expect(gisPreviewSimplifyTolerance({ geometryType: "Polygon", baseGeometryType: null, extent })).toBe(400 / 2_048);
    expect(gisPreviewSimplifyTolerance({ geometryType: "Point", baseGeometryType: null, extent })).toBeUndefined();
    expect(gisPreviewSimplifyTolerance({ geometryType: "Polygon", baseGeometryType: null, extent: null })).toBeUndefined();
  });

  it("allows the 100,000-point preview while keeping its captured output bounded", async () => {
    const { input, service } = await createMapInfoReadFailureFixture();
    const inspection = JSON.stringify({
      driverShortName: "MapInfo File",
      layers: [{
        name: "sample",
        featureCount: 100_000,
        geometryFields: [{ name: "geometry", type: "Point" }],
        fields: [],
      }],
    });
    const calls: Array<{ executable: string; args: string[]; options: { maxBuffer?: number } }> = [];
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const commandArgs = args[1] as string[];
      const options = args[2] as { maxBuffer?: number };
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      calls.push({ executable, args: commandArgs, options });
      callback(null, executable.endsWith("ogrinfo.exe") ? inspection : JSON.stringify({ features: [] }), "");
      return {} as never;
    }) as never);

    const result = await service.previewAttributes(input, { sourceLayer: "sample", sourceEncoding: "UTF-8", limit: 100_000 });
    const ogr2ogr = calls.find((call) => call.executable.endsWith("ogr2ogr.exe"));
    const limitIndex = ogr2ogr?.args.indexOf("-limit") ?? -1;
    expect(ogr2ogr?.args[limitIndex + 1]).toBe("100000");
    expect(ogr2ogr?.options.maxBuffer).toBe(64 * 1024 * 1024);
    expect(result.geometrySimplified).toBe(false);
  });
});

describe("GDAL virtual ZIP inputs", () => {
  it("preserves /vsizip paths and scopes CPL_ZIP_ENCODING to the inspection process", async () => {
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-vsizip-test-"));
    temporaryDirectories.push(directory);
    const bin = path.join(directory, "bin");
    await mkdir(bin);
    await writeFile(path.join(bin, "ogrinfo.exe"), "test executable");
    const input = "/vsizip/F:/datasets/线路.zip/成达高铁/成达高铁.TAB";
    let commandEnvironment: NodeJS.ProcessEnv | undefined;
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const options = args[2] as { env?: NodeJS.ProcessEnv };
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      commandEnvironment = options.env;
      callback(null, JSON.stringify({
        driverShortName: "MapInfo File",
        layers: [{
          name: "成达高铁",
          featureCount: 140,
          geometryFields: [{ name: "geometry", type: "Line String" }],
          fields: [{ name: "名称", type: "String" }],
        }],
      }), "");
      return {} as never;
    }) as never);

    const service = new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "", CPL_ZIP_ENCODING: "CP437" });
    const result = await service.inspect(input, { zipFilenameEncoding: "UTF-8" });

    expect(result.path).toBe(input);
    expect(result.layers[0]?.featureCount).toBe(140);
    expect(result.encoding.source).toBe("unknown");
    expect(commandEnvironment?.CPL_ZIP_ENCODING).toBe("UTF-8");
  });
});

interface GeometryCommandMockOptions {
  issueCount: number;
  sampleFeatures: Array<Record<string, unknown>>;
  gdalError?: string;
}

async function createGeometryCheckService(extension = ".geojson", includeGdalCli = true) {
  const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-geometry-check-test-"));
  temporaryDirectories.push(directory);
  const bin = path.join(directory, "bin");
  await mkdir(bin);
  for (const name of ["ogrinfo.exe", "ogr2ogr.exe", ...(includeGdalCli ? ["gdal.exe"] : [])]) {
    await writeFile(path.join(bin, name), "test executable");
  }
  const input = path.join(directory, `input${extension}`);
  await writeFile(input, JSON.stringify({ type: "FeatureCollection", features: [] }));
  return { directory, input, service: new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "" }) };
}

function mockGeometryCommands(options: GeometryCommandMockOptions) {
  const calls: Array<{ executable: string; args: readonly string[] }> = [];
  vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
    const executable = String(args[0]);
    const commandArgs = args[1] as readonly string[];
    const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
    calls.push({ executable, args: commandArgs });

    let stdout = "";
    let stderr = "";
    let error: NodeJS.ErrnoException | null = null;
    if (executable.endsWith("ogrinfo.exe")) {
      const inspectedOutput = commandArgs.at(-1)?.endsWith("geometry-issues.gpkg") ?? false;
      stdout = JSON.stringify(inspectedOutput
        ? {
          layers: [{ name: "error_location", featureCount: options.issueCount, geometryFields: [{ type: "Point" }], fields: [{ name: "error", type: "String" }] }],
        }
        : {
          driverShortName: "GeoJSON",
          layers: [{ name: "input", featureCount: 3, geometryFields: [{ type: "Polygon" }], fields: [] }],
        });
    } else if (executable.endsWith("gdal.exe")) {
      if (options.gdalError) {
        error = Object.assign(new Error(options.gdalError), { code: "1" });
        stderr = options.gdalError;
      }
    } else if (executable.endsWith("ogr2ogr.exe")) {
      stdout = commandArgs[1] === "CSV"
        ? "geometry_0_feature_count,geometry_0_null_count,geometry_0_empty_count\n3,1,1\n"
        : JSON.stringify({ type: "FeatureCollection", features: options.sampleFeatures });
    } else {
      error = Object.assign(new Error(`Unexpected executable: ${executable}`), { code: "1" });
    }

    callback(error, stdout, stderr);
    return {} as never;
  }) as never);
  return calls;
}

async function geometryCheckTempDirectories() {
  const entries = await readdir(os.tmpdir(), { withFileTypes: true });
  return entries.filter((entry) => entry.isDirectory() && entry.name.startsWith("dbstudio-gis-geometry-check-"))
    .map((entry) => entry.name)
    .sort();
}

async function createMapInfoReadFailureFixture() {
  const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-mapinfo-read-failure-"));
  temporaryDirectories.push(directory);
  const bin = path.join(directory, "bin");
  await mkdir(bin);
  for (const name of ["gdal.exe", "ogrinfo.exe", "ogr2ogr.exe"]) {
    await writeFile(path.join(bin, name), "test executable");
  }
  const input = path.join(directory, "sample.tab");
  const sourceText = [
    "!table",
    "!version 300",
    "!charset Neutral",
    "",
    "Definition Table",
    '  Type NATIVE Charset "Neutral"',
    "  Fields 1",
    "    name Char (20);",
    "",
  ].join("\r\n");
  await writeFile(input, sourceText);
  return {
    directory,
    input,
    sourceText,
    service: new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "" }),
  };
}

describe("MapInfo read error guidance", () => {
  it.each([
    [
      "ERROR 1: ReadBytes(): Attempt to read past end of data block.",
      "GDAL could not complete a MapInfo data-block read.",
    ],
    [
      "ERROR 1: Too big nCoordDataSize = 30598648",
      "GDAL rejected the MapInfo coordinate-block size (30598648 bytes).",
    ],
  ])("adds targeted guidance without losing the GDAL error for %s", async (stderr, guidance) => {
    const { input, sourceText, service } = await createMapInfoReadFailureFixture();
    const inspection = JSON.stringify({
      driverShortName: "MapInfo File",
      layers: [{
        name: "sample",
        featureCount: 1,
        geometryFields: [{ name: "geometry", type: "Point" }],
        fields: [{ name: "name", type: "String" }],
      }],
    });
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      if (executable.endsWith("ogrinfo.exe")) {
        callback(null, inspection, "");
      } else {
        callback(Object.assign(new Error("GDAL read failed"), { code: "1" }), "", stderr);
      }
      return {} as never;
    }) as never);

    await expect(service.previewAttributes(input, { sourceLayer: "sample", sourceEncoding: "CP936" }))
      .rejects.toThrow(guidance);
    expect(await readFile(input, "utf8")).toBe(sourceText);
  });

  it("rejects ogrinfo ERROR diagnostics even when the process callback reports success", async () => {
    const { input, sourceText, service } = await createMapInfoReadFailureFixture();
    const inspection = JSON.stringify({
      driverShortName: "MapInfo File",
      layers: [{
        name: "sample",
        featureCount: 0,
        geometryFields: [{ name: "geometry", type: "Line String" }],
        fields: [{ name: "name", type: "String" }],
      }],
    });
    const stderr = "ERROR 1: Too big nCoordDataSize = 30598648";
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      callback(null, inspection, stderr);
      return {} as never;
    }) as never);

    await expect(service.previewAttributes(input, { sourceLayer: "sample", sourceEncoding: "UTF-8" }))
      .rejects.toThrow("GDAL rejected the MapInfo coordinate-block size (30598648 bytes).");
    expect(await readFile(input, "utf8")).toBe(sourceText);
  });

  it("adds the same guidance to a conversion report while retaining the raw GDAL sample", async () => {
    const { directory, input, sourceText, service } = await createMapInfoReadFailureFixture();
    const inspection = JSON.stringify({
      driverShortName: "MapInfo File",
      layers: [{
        name: "sample",
        featureCount: 1,
        geometryFields: [{ name: "geometry", type: "Point" }],
        fields: [{ name: "name", type: "String" }],
      }],
    });
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      if (executable.endsWith("ogrinfo.exe")) {
        callback(null, inspection, "");
      } else {
        callback(Object.assign(new Error("Unexpected executable: " + executable), { code: "1" }), "", "");
      }
      return {} as never;
    }) as never);

    const stderr = "ERROR 1: Too big nCoordDataSize = 30598648";
    vi.mocked(childProcess.spawn).mockImplementation(((...args: unknown[]) => {
      const child = new EventEmitter() as EventEmitter & {
        stderr: PassThrough;
        stdout: PassThrough;
        kill: () => boolean;
      };
      child.stderr = new PassThrough();
      child.stdout = new PassThrough();
      child.kill = () => true;
      void Promise.resolve().then(() => {
        child.stderr.end(stderr);
        child.stdout.end();
        child.emit("close", 1, null);
      });
      return child as never;
    }) as never);

    await expect(service.convert(input, path.join(directory, "converted.gpkg"), { sourceEncoding: "CP936" }))
      .rejects.toMatchObject({
        name: "GisOperationError",
        message: expect.stringContaining("GDAL rejected the MapInfo coordinate-block size (30598648 bytes)."),
        report: {
          status: "failed",
          failedSamples: expect.arrayContaining([stderr]),
        },
      });
    expect(await readFile(input, "utf8")).toBe(sourceText);
  });

  it("fails conversion when ogr2ogr exits zero after a chunked GDAL ERROR diagnostic", async () => {
    const { directory, input, sourceText, service } = await createMapInfoReadFailureFixture();
    const inspection = JSON.stringify({
      driverShortName: "MapInfo File",
      layers: [{
        name: "sample",
        featureCount: 1,
        geometryFields: [{ name: "geometry", type: "Line String" }],
        fields: [{ name: "name", type: "String" }],
      }],
    });
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      if (executable.endsWith("ogrinfo.exe")) callback(null, inspection, "");
      else callback(Object.assign(new Error("Unexpected executable: " + executable), { code: "1" }), "", "");
      return {} as never;
    }) as never);

    const stderr = "ERROR 1: Too big nCoordDataSize = 30598648";
    vi.mocked(childProcess.spawn).mockImplementation((() => {
      const child = new EventEmitter() as EventEmitter & {
        stderr: PassThrough;
        stdout: PassThrough;
        kill: () => boolean;
      };
      child.stderr = new PassThrough();
      child.stdout = new PassThrough();
      child.kill = () => true;
      void Promise.resolve().then(() => {
        child.stderr.write("ERROR ");
        child.stderr.end("1: Too big nCoordDataSize = 30598648");
        child.stdout.end();
        child.emit("close", 0, null);
      });
      return child as never;
    }) as never);

    await expect(service.convert(input, path.join(directory, "converted.gpkg"), { sourceEncoding: "UTF-8" }))
      .rejects.toMatchObject({
        name: "GisOperationError",
        message: expect.stringContaining("GDAL rejected the MapInfo coordinate-block size (30598648 bytes)."),
        report: {
          status: "failed",
          failedSamples: expect.arrayContaining([stderr]),
        },
      });
    expect(await readFile(input, "utf8")).toBe(sourceText);
  });
});

describe("GIS operation diagnostics", () => {
  it("omits feature field values and WKB from GDAL failure samples", async () => {
    const { directory, input, service } = await createMapInfoReadFailureFixture();
    const inspection = JSON.stringify({
      driverShortName: "MapInfo File",
      layers: [{
        name: "sample",
        featureCount: 1,
        geometryFields: [{ name: "geometry", type: "Point" }],
        fields: [{ name: "name", type: "String" }],
      }],
    });
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      if (executable.endsWith("ogrinfo.exe")) {
        callback(null, inspection, "");
      } else {
        callback(Object.assign(new Error("Unexpected executable"), { code: "1" }), "", "");
      }
      return {} as never;
    }) as never);

    const secretValue = "private-customer-name";
    const wkb = "0101000000DEADBEEF";
    const stderr = [
      `ERROR 1: Non UTF-8 content found when writing feature 281017 with field values: name = "${secretValue}", geometry = ${wkb}`,
      `ERROR 1: Failed to write feature 281018 WKB: ${wkb}`,
    ].join("\n");
    vi.mocked(childProcess.spawn).mockImplementation(((...args: unknown[]) => {
      const child = new EventEmitter() as EventEmitter & {
        stderr: PassThrough;
        stdout: PassThrough;
        kill: () => boolean;
      };
      child.stderr = new PassThrough();
      child.stdout = new PassThrough();
      child.kill = () => true;
      void Promise.resolve().then(() => {
        child.stderr.end(stderr);
        child.stdout.end();
        child.emit("close", 1, null);
      });
      return child as never;
    }) as never);

    const failure = await service.convert(input, path.join(directory, "converted.gpkg"), { sourceEncoding: "CP936" })
      .then(() => { throw new Error("Expected conversion to fail"); }, (error: unknown) => error as Error & {
        report?: { failedSamples: string[] };
      });
    const safeDiagnostic = "ERROR 1: Non UTF-8 content found when writing feature [index omitted] [record payload omitted]";
    const safeWkbDiagnostic = "ERROR 1: Failed to write feature [index omitted] [record payload omitted]";
    expect(failure.message).toContain(safeDiagnostic);
    expect(failure.message).toContain(safeWkbDiagnostic);
    expect(failure.message).not.toContain(secretValue);
    expect(failure.message).not.toContain(wkb);
    expect(failure.report?.failedSamples).toEqual([safeDiagnostic, safeWkbDiagnostic]);
  });
});

describe("GIS operation cancellation", () => {
  it("reports cancellation and removes the staged output directory", async () => {
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-cancel-"));
    temporaryDirectories.push(directory);
    const output = path.join(directory, "roads.gpkg");
    const controller = new AbortController();
    controller.abort();

    const service = new GdalService({ PGDATABASE: "test", PGUSER: "test" });
    await expect(service.exportFromPostgres(
      "public.roads",
      output,
      {},
      {},
      { signal: controller.signal },
    )).rejects.toMatchObject({
      name: "GisOperationError",
      report: {
        operation: "export",
        status: "cancelled",
        output,
        successfulFeatures: 0,
      },
    });

    expect(await readdir(directory)).toEqual([]);
  });
});

describe("CSV GIS output", () => {
  it("preserves WKT geometry and staged CRS/type sidecars without overwriting existing companions", async () => {
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-csv-export-test-"));
    temporaryDirectories.push(directory);
    const bin = path.join(directory, "bin");
    await mkdir(bin);
    for (const name of ["gdal.exe", "ogrinfo.exe", "ogr2ogr.exe"]) {
      await writeFile(path.join(bin, name), "test executable");
    }

    const exportCalls: Array<readonly string[]> = [];
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const commandArgs = args[1] as readonly string[];
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      if (!executable.endsWith("ogrinfo.exe")) {
        callback(Object.assign(new Error("Unexpected executable"), { code: "1" }), "", "");
        return {} as never;
      }
      const isPostgres = commandArgs.includes("PG:");
      const stdout = JSON.stringify(isPostgres
        ? { layers: [{ name: "roads", featureCount: 1, crs: "EPSG:3857", geometryFields: [{ name: "geom", type: "Point" }], fields: [{ name: "name", type: "String" }] }] }
        : { driverShortName: "CSV", layers: [{ name: "roads", featureCount: 1, geometryFields: [{ name: "WKT", type: "Point" }], fields: [{ name: "name", type: "String" }], crs: "EPSG:4326" }] });
      callback(null, stdout, "");
      return {} as never;
    }) as never);
    vi.mocked(childProcess.spawn).mockImplementation(((...args: unknown[]) => {
      const commandArgs = args[1] as readonly string[];
      exportCalls.push(commandArgs);
      const output = String(commandArgs[2]);
      const child = new EventEmitter() as EventEmitter & {
        stderr: PassThrough;
        stdout: PassThrough;
        kill: () => boolean;
      };
      child.stderr = new PassThrough();
      child.stdout = new PassThrough();
      child.kill = () => true;
      void Promise.all([
        writeFile(output, 'WKT,name\r\n"POINT (1 2)",road\r\n'),
        writeFile(output.replace(/\.csv$/i, ".csvt"), '"WKT","String"\r\n'),
        writeFile(output.replace(/\.csv$/i, ".prj"), "WGS 84\r\n"),
      ]).then(() => {
        child.stderr.end();
        child.stdout.end();
        child.emit("close", 0, null);
      });
      return child as never;
    }) as never);

    const output = path.join(directory, "roads.csv");
    const existingTypeFile = output.replace(/\.csv$/i, ".csvt");
    await writeFile(existingTypeFile, "keep existing file");
    const service = new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "", PGDATABASE: "test", PGUSER: "test" });
    const connection = { host: "127.0.0.1", port: 5432, database: "test", user: "test", password: "test" };
    await expect(service.exportFromPostgres("public.roads", output, connection)).rejects.toThrow("companion files already exists");
    expect(await readFile(existingTypeFile, "utf8")).toBe("keep existing file");
    await rm(existingTypeFile);

    for (const targetLayerName of ["", "   ", "-unsafe", "unsafe\nname"]) {
      await expect(service.exportFromPostgres("public.roads", output, connection, { targetLayerName }))
        .rejects.toThrow("Output layer name");
    }
    expect(exportCalls).toHaveLength(0);

    await expect(service.exportFromPostgres("public.roads", output, connection, {
      layerCreationOptions: ["GEOMETRY=OTHER"],
    })).rejects.toThrow("is managed by DB Studio");
    expect(exportCalls).toHaveLength(0);

    const result = await service.exportFromPostgres("public.roads", output, connection, {
      targetCrs: "EPSG:4326",
      spatialFilter: { minX: -2, minY: -1, maxX: 3, maxY: 4 },
      layerCreationOptions: ["SEPARATOR=SEMICOLON"],
    });
    expect(exportCalls).toHaveLength(1);
    expect(exportCalls[0]).toEqual(expect.arrayContaining([
      "-f", "CSV", "-nln", "roads", "-lco", "GEOMETRY=AS_WKT", "-lco", "CREATE_CSVT=YES", "-lco", "SEPARATOR=SEMICOLON", "-t_srs", "EPSG:4326",
      "-spat", "-2", "-1", "3", "4",
    ]));
    await expect(readFile(output, "utf8")).resolves.toContain("POINT (1 2)");
    await expect(readFile(existingTypeFile, "utf8")).resolves.toContain("WKT");
    await expect(readFile(output.replace(/\.csv$/i, ".prj"), "utf8")).resolves.toContain("WGS 84");
    expect(result.operationReport?.warnings?.join(" ")).toContain("keep those files with the CSV");

    const renamedOutput = path.join(directory, "roads-renamed.csv");
    await service.exportFromPostgres("public.roads", renamedOutput, connection, { targetLayerName: "transport_network" });
    expect(exportCalls).toHaveLength(2);
    expect(exportCalls[1]).toEqual(expect.arrayContaining(["-f", "CSV", "-nln", "transport_network"]));
  });
});

describe("GIS geometry dimension scanning", () => {
  it("classifies XY, Z, M and ZM headers across chunks without retaining long WKT rows", async () => {
    const service = new GdalService({ DBSTUDIO_GDAL_BIN: "unused" });
    const scanner = service as unknown as {
      runOgr2Ogr: (
        args: string[],
        options: unknown,
        env: NodeJS.ProcessEnv,
        onStdout?: (chunk: string) => void,
      ) => Promise<void>;
      scanFeatureDimensions: (
        prepared: { path: string; env: NodeJS.ProcessEnv; openOptions: string[]; cleanup: () => Promise<void> },
        sourceLayer: string,
        spatialFilter: undefined,
        operationOptions: Record<string, unknown>,
      ) => Promise<{
        signatures: Set<string>;
        hasZ: boolean;
        hasM: boolean;
        mixed: boolean;
        hasMissingZ: boolean;
        hasMissingM: boolean;
        targetSuffix: "" | "Z" | "M" | "ZM";
      }>;
    };
    const longRing = `${"1 2 3 4,".repeat(50_000)}1 2 3 4`;
    const longPolygonRow = `"POLYGON ZM ((${longRing}))"\n`;
    const chunks = [
      "WK",
      'T\n"POINT (1 2)"\n"POINT Z',
      ' (3 4 5)"\n"POINT M',
      ' (6 7 8)"\n"POINT Z',
      'M (9 10 11 12)"\n',
    ];
    for (let offset = 0; offset < longPolygonRow.length; offset += 8_192) {
      chunks.push(longPolygonRow.slice(offset, offset + 8_192));
    }
    vi.spyOn(scanner, "runOgr2Ogr").mockImplementation(async (_args, _options, _env, onStdout) => {
      for (const chunk of chunks) onStdout?.(chunk);
    });

    const result = await scanner.scanFeatureDimensions({
      path: "mixed-dimensions.geojson",
      env: {},
      openOptions: [],
      cleanup: async () => undefined,
    }, "mixed", undefined, {});

    expect([...result.signatures]).toEqual(["", "Z", "M", "ZM"]);
    expect(result).toMatchObject({
      hasZ: true,
      hasM: true,
      mixed: true,
      hasMissingZ: true,
      hasMissingM: true,
      targetSuffix: "ZM",
    });
  });
});

describe("GIS geometry repair options", () => {
  it("keeps source geometry unchanged by default and adds GDAL MakeValid only when selected", () => {
    const args: string[] = [];
    appendGeometryValidityOptions(args);
    expect(args).toEqual([]);
    appendGeometryValidityOptions(args, true);
    expect(args).toEqual(["-makevalid"]);
  });
});

describe("GIS geometry validation", () => {
  it("reports bounded issue records with Point and MultiPoint locations", async () => {
    const { input, service } = await createGeometryCheckService();
    const calls = mockGeometryCommands({
      issueCount: 2,
      sampleFeatures: [
        {
          type: "Feature",
          properties: { error: "Self-intersection" },
          geometry: { type: "MultiPoint", coordinates: [[1, 2, 9], [3, 4]] },
        },
        {
          type: "Feature",
          properties: { error: "Too few points" },
          geometry: { type: "Point", coordinates: [5, 6] },
        },
      ],
    });

    const report = await service.checkGeometry(input, { sampleLimit: 2 });

    expect(report).toMatchObject({
      layer: "input",
      featureCount: 3,
      geometryCounts: [{ field: null, featureCount: 3, nullGeometryCount: 1, emptyGeometryCount: 1 }],
      issueCount: 2,
      issuesTruncated: false,
      issues: [
        { reason: "Self-intersection", locations: [{ x: 1, y: 2 }, { x: 3, y: 4 }] },
        { reason: "Too few points", locations: [{ x: 5, y: 6 }] },
      ],
    });
    expect(calls.find((call) => call.executable.endsWith("gdal.exe"))?.args).toEqual([
      "vector", "check-geometry", "--quiet", "--input-layer", "input", "-f", "GPKG",
      input, expect.stringContaining("geometry-issues.gpkg"), "--overwrite",
    ]);
    expect(calls.find((call) => call.executable.endsWith("ogr2ogr.exe") && call.args[1] === "CSV")?.args).toEqual([
      "-f", "CSV", "/vsistdout/", input, "-dialect", "SQLite", "-sql",
      'SELECT COUNT(*) AS "geometry_0_feature_count", COALESCE(SUM(CASE WHEN "geometry" IS NULL THEN 1 ELSE 0 END), 0) AS "geometry_0_null_count", COALESCE(SUM(CASE WHEN ST_IsEmpty("geometry") THEN 1 ELSE 0 END), 0) AS "geometry_0_empty_count" FROM "input"',
    ]);
  });

  it("uses the OGR SQLite geometry-check fallback when the unified GDAL CLI is not bundled", async () => {
    const { input, service } = await createGeometryCheckService(".geojson", false);
    const calls = mockGeometryCommands({
      issueCount: 1,
      sampleFeatures: [{
        type: "Feature",
        properties: { error: "Self-intersection[1 1]" },
        geometry: { type: "Point", coordinates: [0, 0] },
      }],
    });

    const report = await service.checkGeometry(input);

    const validationCall = calls.find((call) => call.executable.endsWith("ogr2ogr.exe") && call.args[1] === "GPKG");
    expect(validationCall?.args).toEqual([
      "-f", "GPKG", expect.stringContaining("geometry-issues.gpkg"), input,
      "-dialect", "SQLite", "-sql",
      'SELECT ST_PointOnSurface("geometry") AS geometry, ST_IsValidReason("geometry") AS error FROM "input" WHERE ST_IsValid("geometry") = 0',
      "-nln", "error_location", "-overwrite",
    ]);
    expect(calls.some((call) => call.executable.endsWith("gdal.exe"))).toBe(false);
    expect(report).toMatchObject({
      issueCount: 1,
      issues: [{ reason: "Self-intersection[1 1]", locations: [{ x: 1, y: 1 }] }],
    });
  });

  it("marks a result truncated when the sample limit hides issue records", async () => {
    const { input, service } = await createGeometryCheckService();
    const calls = mockGeometryCommands({
      issueCount: 4,
      sampleFeatures: [{ type: "Feature", properties: { error: "Self-intersection" }, geometry: { type: "Point", coordinates: [1, 1] } }],
    });

    const report = await service.checkGeometry(input, { sampleLimit: 1 });

    expect(report.issueCount).toBe(4);
    expect(report.issues).toHaveLength(1);
    expect(report.issuesTruncated).toBe(true);
    expect(calls.find((call) => call.executable.endsWith("ogr2ogr.exe") && call.args[1] === "GeoJSON")?.args).toContain("1");
  });

  it("uses gdal vector open-option syntax for Shapefile encoding overrides", async () => {
    const { input, service } = await createGeometryCheckService(".shp");
    const calls = mockGeometryCommands({ issueCount: 0, sampleFeatures: [] });

    await service.checkGeometry(input, { sourceEncoding: "UTF-8" });

    const args = calls.find((call) => call.executable.endsWith("gdal.exe"))?.args ?? [];
    expect(args).toContain("--oo");
    expect(args).toContain("ENCODING=UTF-8");
    expect(args).not.toContain("-oo");
  });

  it("uses ogr2ogr open-option syntax for Shapefile encoding in the fallback", async () => {
    const { input, service } = await createGeometryCheckService(".shp", false);
    const calls = mockGeometryCommands({ issueCount: 0, sampleFeatures: [] });

    await service.checkGeometry(input, { sourceEncoding: "UTF-8" });

    const args = calls.find((call) => call.executable.endsWith("ogr2ogr.exe") && call.args[1] === "GPKG")?.args ?? [];
    expect(args).toContain("-oo");
    expect(args).toContain("ENCODING=UTF-8");
    expect(args).not.toContain("--oo");
  });

  it("rejects invalid sample limits before starting a GDAL process", async () => {
    const { input, service } = await createGeometryCheckService();
    await expect(service.checkGeometry(input, { sampleLimit: 101 })).rejects.toThrow("between 1 and 100");
    expect(childProcess.execFile).not.toHaveBeenCalled();
  });

  it("cleans temporary inputs and issue databases when GDAL validation fails", async () => {
    const { input, service } = await createGeometryCheckService();
    const calls = mockGeometryCommands({ issueCount: 0, sampleFeatures: [], gdalError: "GEOS validation failed" });
    const before = await geometryCheckTempDirectories();

    await expect(service.checkGeometry(input)).rejects.toThrow("GEOS validation failed");

    expect(calls.some((call) => call.executable.endsWith("gdal.exe"))).toBe(true);
    expect(await geometryCheckTempDirectories()).toEqual(before);
  });

  it("warns on reversible container mojibake and blocks irreversible samples in checkGeometry", async () => {
    const { input, service } = await createGeometryCheckService(".gpkg");
    const containerDataset: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [{ name: "roads", featureCount: 3, geometryFields: [{ type: "Point" }], fields: [{ name: "name", type: "String" }] }],
    };
    const reversibleMojibake = "鍚堝苟杈撳嚭";
    const calls: Array<{ executable: string; args: readonly string[] }> = [];
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const commandArgs = args[1] as readonly string[];
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      calls.push({ executable, args: commandArgs });
      let stdout = "";
      let stderr = "";
      let error: NodeJS.ErrnoException | null = null;
      if (executable.endsWith("ogrinfo.exe")) {
        const last = commandArgs.at(-1) ?? "";
        stdout = last.includes("geometry-issues.gpkg")
          ? JSON.stringify({ layers: [{ name: "error_location", featureCount: 0, geometryFields: [{ type: "Point" }], fields: [{ name: "error", type: "String" }] }] })
          : JSON.stringify(containerDataset);
      } else if (executable.endsWith("gdal.exe")) {
        // geometry check succeeds without output
      } else if (executable.endsWith("ogr2ogr.exe")) {
        if (commandArgs[1] === "CSV") {
          stdout = "geometry_0_feature_count,geometry_0_null_count,geometry_0_empty_count\n3,1,1\n";
        } else {
          const layerName = commandArgs.at(-1) ?? "";
          const rows = layerName === "roads"
            ? [{ name: reversibleMojibake }]
            : layerName === "damaged" ? [{ name: "锟斤拷" }] : [];
          stdout = JSON.stringify({
            type: "FeatureCollection",
            features: rows.map((row) => ({ type: "Feature", geometry: { type: "Point", coordinates: [1, 2] }, properties: row })),
          });
        }
      } else {
        error = Object.assign(new Error(`Unexpected executable: ${executable}`), { code: "1" });
      }
      callback(error, stdout, stderr);
      return {} as never;
    }) as never);

    // Reversible mojibake: warning-only, no block, geometry validation proceeds.
    const reversible = await service.checkGeometry(input, { sourceLayer: "roads" });
    expect(reversible.issueCount).toBe(0);
    expect(reversible.warnings.join(" ")).toMatch(/mojibake/i);
    expect(reversible.warnings.join(" ")).toMatch(/non-rewritable|not modified|not rewritten/i);

    // Irreversible samples: default blocks; acceptGarbledText continues with warnings.
    const irreversibleContainer: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [{ name: "damaged", featureCount: 3, geometryFields: [{ type: "Point" }], fields: [{ name: "name", type: "String" }] }],
    };
    const damagedInput = input.replace(".gpkg", "-damaged.gpkg");
    await writeFile(damagedInput, Buffer.alloc(64));
    const damagedCalls: Array<{ executable: string; args: readonly string[] }> = [];
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const commandArgs = args[1] as readonly string[];
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      damagedCalls.push({ executable, args: commandArgs });
      let stdout = "";
      let stderr = "";
      let error: NodeJS.ErrnoException | null = null;
      if (executable.endsWith("ogrinfo.exe")) {
        const last = commandArgs.at(-1) ?? "";
        stdout = last.includes("geometry-issues.gpkg")
          ? JSON.stringify({ layers: [{ name: "error_location", featureCount: 0, geometryFields: [{ type: "Point" }], fields: [{ name: "error", type: "String" }] }] })
          : JSON.stringify(irreversibleContainer);
      } else if (executable.endsWith("gdal.exe")) {
        // success
      } else if (executable.endsWith("ogr2ogr.exe")) {
        if (commandArgs[1] === "CSV") {
          stdout = "geometry_0_feature_count,geometry_0_null_count,geometry_0_empty_count\n3,1,1\n";
        } else {
          const layerName = commandArgs.at(-1) ?? "";
          const rows = layerName === "damaged" ? [{ name: "锟斤拷" }] : [];
          stdout = JSON.stringify({
            type: "FeatureCollection",
            features: rows.map((row) => ({ type: "Feature", geometry: { type: "Point", coordinates: [1, 2] }, properties: row })),
          });
        }
      } else {
        error = Object.assign(new Error(`Unexpected executable: ${executable}`), { code: "1" });
      }
      callback(error, stdout, stderr);
      return {} as never;
    }) as never);

    const blocked = await rejectionOf(service.checkGeometry(damagedInput, { sourceLayer: "damaged" }));
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect((blocked as GisEncodingBlockedError).issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
      layer: "damaged",
    });
    expect(damagedCalls.some((call) => call.executable.endsWith("gdal.exe"))).toBe(false);

    const accepted = await service.checkGeometry(damagedInput, { sourceLayer: "damaged", acceptGarbledText: true });
    expect(accepted.issueCount).toBe(0);
    expect(accepted.warnings.join(" ")).toMatch(/irreversible|garbled|unchanged|kept unchanged/i);
  });
});

describe("GIS companion-file checks", () => {
  it("reports missing Shapefile index, attributes and CRS sidecars case-insensitively", () => {
    expect(companionFileWarnings("Roads.SHP", ["roads.shp"])).toEqual([
      "Shapefile sidecar missing: roads.shx (shape index).",
      "Shapefile sidecar missing: roads.dbf (attribute table).",
      "Shapefile CRS sidecar missing: roads.prj/.qpj; specify the source CRS before transforming coordinates.",
    ]);
  });

  it("accepts either supported projection sidecar and checks MapInfo TAB data files", () => {
    expect(companionFileWarnings("roads.shp", ["ROADS.SHP", "roads.shx", "roads.dbf", "roads.qpj"])).toEqual([]);
    expect(companionFileWarnings("districts.tab", ["districts.TAB", "districts.id"])).toEqual([
      "MapInfo TAB sidecar missing: districts.dat (attribute data).",
      "MapInfo TAB sidecar missing: districts.map (geometry data).",
    ]);
  });
});

describe("GIS field mapping", () => {
  const layer = {
    name: "source layer",
    geometryType: "Point",
    crs: "EPSG:4326",
    featureCount: 1,
    extent: null,
    fields: [{ name: "名称", type: "String" }, { name: "rank", type: "Integer" }],
  };

  it("builds a quoted OGR SQL projection with field aliases and type casts", () => {
    expect(buildFieldProjectionSql(layer, [
      { source: "名称", target: "display name" },
      { source: "rank", target: "rank", targetType: "integer64" },
    ])).toBe('SELECT "名称" AS "display name", CAST("rank" AS bigint) AS "rank" FROM "source layer"');
  });

  it("keeps the original import path when all mappings are unchanged", () => {
    expect(buildFieldProjectionSql(layer, [{ source: "名称", target: "名称" }])).toBeUndefined();
  });

  it("omits unchecked fields when include is false and preserves geometry if all attributes are omitted", () => {
    expect(buildFieldProjectionSql(layer, [
      { source: "名称", target: "名称", include: true },
      { source: "rank", target: "rank", include: false },
    ])).toBe('SELECT "名称" FROM "source layer"');

    const geomLayer = { ...layer, geometryFields: [{ name: "geom", type: "Point" }] };
    expect(buildFieldProjectionSql(geomLayer, [
      { source: "名称", target: "名称", include: false },
      { source: "rank", target: "rank", include: false },
    ])).toBe('SELECT "geom" FROM "source layer"');
  });

  it("widens narrow string fields for MapInfo and keeps the geometry column in the projection", () => {
    const tabLayer = {
      ...layer,
      name: "metro",
      geometryFields: [{ name: "geom", type: "Line String" }],
      fields: [
        { name: "线路", type: "String", width: 10 },
        { name: "编号", type: "String", width: 60 },
        { name: "direction", type: "String", width: 254 },
      ],
    };

    expect(buildFieldProjectionSql(tabLayer, [], { stringWidth: 254, includeGeometry: true }))
      .toBe('SELECT CAST("线路" AS character(254)) AS "线路", CAST("编号" AS character(254)) AS "编号", "direction", "geom" FROM "metro"');
  });

  it("maps a KML string id field to a collision-free attribute name", () => {
    const idLayer = {
      ...layer,
      fields: [{ name: "id", type: "String" }, { name: "source_id", type: "String" }],
    };
    expect(buildKmlIdAttributeMapping(idLayer)).toEqual({ source: "id", target: "source_id_2" });
    expect(buildKmlIdAttributeMapping(
      { ...layer, fields: [{ name: "id", type: "String" }, { name: "name", type: "String" }] },
      [{ source: "name", target: "source_id" }],
    )).toEqual({ source: "id", target: "source_id_2" });
    expect(buildKmlIdAttributeMapping(idLayer, [{ source: "id", target: "feature_code" }])).toBeUndefined();
  });

  it("applies the automatic KML id alias to the PostGIS export projection", async () => {
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-kml-id-export-test-"));
    temporaryDirectories.push(directory);
    const bin = path.join(directory, "bin");
    await mkdir(bin);
    for (const name of ["gdal.exe", "ogrinfo.exe", "ogr2ogr.exe"]) {
      await writeFile(path.join(bin, name), "test executable");
    }

    const exportCalls: Array<readonly string[]> = [];
    vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
      const executable = String(args[0]);
      const commandArgs = args[1] as readonly string[];
      const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
      if (executable.endsWith("ogrinfo.exe")) {
        const isPostgres = commandArgs.includes("PG:");
        const stdout = JSON.stringify(isPostgres
          ? {
            layers: [{
              name: "roads",
              featureCount: 2,
              geometryFields: [{ type: "Line String" }],
              fields: [{ name: "id", type: "String" }, { name: "name", type: "String" }],
            }],
          }
          : {
            driverShortName: "KML",
            layers: [{
              name: "roads",
              featureCount: 2,
              geometryFields: [{ type: "Line String" }],
              fields: [{ name: "source_id", type: "String" }, { name: "name", type: "String" }],
            }],
          });
        callback(null, stdout, "");
        return {} as never;
      }
      callback(Object.assign(new Error("Unexpected executable"), { code: "1" }), "", "");
      return {} as never;
    }) as never);
    vi.mocked(childProcess.spawn).mockImplementation(((...args: unknown[]) => {
      const commandArgs = args[1] as readonly string[];
      exportCalls.push(commandArgs);
      const child = new EventEmitter() as EventEmitter & {
        stderr: PassThrough;
        stdout: PassThrough;
        kill: () => boolean;
      };
      child.stderr = new PassThrough();
      child.stdout = new PassThrough();
      child.kill = () => true;
      void writeFile(String(commandArgs[2]), "<kml/>").then(() => {
        child.stderr.end();
        child.stdout.end();
        child.emit("close", 0, null);
      });
      return child as never;
    }) as never);

    const output = path.join(directory, "roads.kml");
    const service = new GdalService({
      DBSTUDIO_GDAL_BIN: bin,
      PATH: "",
      PGDATABASE: "test",
      PGUSER: "test",
      PGPASSWORD: "test",
    });
    const result = await service.exportFromPostgres(
      "public.roads",
      output,
      { host: "127.0.0.1", port: 5432, database: "test", user: "test", password: "test" },
    );

    const commandArgs = exportCalls[0];
    expect(commandArgs).toBeDefined();
    const sqlIndex = commandArgs!.indexOf("-sql");
    expect(sqlIndex).toBeGreaterThanOrEqual(0);
    expect(commandArgs![sqlIndex + 1]).toContain('"id" AS "source_id"');
    expect(commandArgs).toContain("OGRSQL");
    expect(result.operationReport?.warnings?.join(" ")).toMatch(/exported as source_id so its value can round-trip/);
  });

  it("rejects unknown fields, duplicate targets and unsupported types", () => {
    expect(() => buildFieldProjectionSql(layer, [{ source: "missing", target: "renamed" }])).toThrow("source field was not found");
    expect(() => buildFieldProjectionSql(layer, [{ source: "名称", target: "rank" }])).toThrow("target field name is duplicated");
    expect(() => buildFieldProjectionSql(layer, [
      { source: "rank", target: "rank", targetType: "binary" as never },
    ])).toThrow("target field type is not supported");
  });

  it("overrides JSON subtypes at GeoJSON source read time for explicit string mappings", () => {
    const jsonLayer = {
      ...layer,
      fields: [
        { name: "grid_id", type: "String", subType: "JSON" },
        { name: "label", type: "String" },
      ],
    };
    expect(buildGeoJsonStringSubtypeSchemaOverride(jsonLayer, [
      { source: "grid_id", target: "grid_id", targetType: "string" },
      { source: "label", target: "label", targetType: "string" },
    ])).toBe(JSON.stringify({
      layers: [{
        name: "source layer",
        schemaType: "Patch",
        fields: [{ name: "grid_id", type: "String", subType: "None" }],
      }],
    }));
    expect(buildGeoJsonStringSubtypeSchemaOverride(jsonLayer, [])).toBeUndefined();
  });

  it("identifies unmapped GeoJSON JSON-subtype fields after PostGIS rejects JSON input", () => {
    const jsonLayer = {
      ...layer,
      fields: [
        { name: "city_id", type: "String", subType: "JSON" },
        { name: "county_id", type: "String", subType: "JSON" },
        { name: "label", type: "String" },
      ],
    };
    const warning = geoJsonJsonSubtypeImportWarning(
      jsonLayer,
      [{ source: "city_id", target: "city_id", targetType: "string" }],
      'PostGIS COPY failed (invalid input syntax for type json) at field "county_id"',
    );

    expect(warning).toContain("Unmapped JSON-subtype fields: county_id.");
    expect(warning).toContain("--field-type <field>=string");
    expect(warning).toContain("stores numbers and other scalar values as text rather than JSON");
    expect(geoJsonJsonSubtypeImportWarning(
      jsonLayer,
      jsonLayer.fields.slice(0, 2).map((field) => ({ source: field.name, target: field.name, targetType: "string" as const })),
      "invalid input syntax for type json",
    )).toBeUndefined();
    expect(geoJsonJsonSubtypeImportWarning(jsonLayer, [], "database connection failed")).toBeUndefined();
  });
});

describe("PostGIS numeric precision mapping", () => {
  const layer = {
    name: "source layer",
    geometryType: "Point",
    crs: "EPSG:4326",
    featureCount: 1,
    extent: null,
    fields: [
      { name: "decimal_value", type: "Real", width: 12, precision: 11 },
      { name: "integer_value", type: "Integer", width: 8, precision: 0 },
      { name: "float_without_scale", type: "Real", width: 14, precision: 0 },
    ],
  };

  it("uses unconstrained NUMERIC for real fields with source scale", () => {
    expect(buildPostgresNumericColumnTypeOverrides(layer)).toEqual({
      option: "COLUMN_TYPES=decimal_value=NUMERIC",
      skippedFields: [],
    });
  });

  it("applies a rename and respects an explicit target type", () => {
    expect(buildPostgresNumericColumnTypeOverrides(layer, [
      { source: "decimal_value", target: "safe_decimal" },
      { source: "integer_value", target: "exact_integer", targetType: "real" },
    ])).toEqual({ option: "COLUMN_TYPES=safe_decimal=NUMERIC", skippedFields: [] });
  });

  it("skips field names that cannot be represented in GDAL COLUMN_TYPES syntax", () => {
    const unsafeLayer = {
      ...layer,
      fields: [{ name: "decimal,value", type: "Real", width: 12, precision: 11 }],
    };
    expect(buildPostgresNumericColumnTypeOverrides(unsafeLayer)).toEqual({
      skippedFields: ["decimal,value"],
    });
  });

  it("forces explicitly mapped JSON subtype fields to PostgreSQL VARCHAR", () => {
    const jsonLayer = {
      ...layer,
      fields: [{ name: "grid_id", type: "String", subType: "JSON" }],
    };
    expect(buildPostgresColumnTypeOverrides(jsonLayer, [
      { source: "grid_id", target: "grid_id", targetType: "string" },
    ])).toEqual({
      option: "COLUMN_TYPES=grid_id=VARCHAR",
      skippedFields: [],
      numericFields: [],
      stringFields: ["grid_id"],
    });
  });

  it("supports explicit string targetWidth and skips excluded fields", () => {
    const textLayer = {
      ...layer,
      fields: [
        { name: "name", type: "String", width: 50 },
        { name: "code", type: "Integer" },
        { name: "ignored", type: "String", width: 20 },
      ],
    };
    expect(buildPostgresColumnTypeOverrides(textLayer, [
      { source: "name", target: "name", targetWidth: 500 },
      { source: "code", target: "code_str", targetType: "string", targetWidth: 64 },
      { source: "ignored", target: "ignored", targetType: "string", include: false },
    ])).toEqual({
      option: "COLUMN_TYPES=name=VARCHAR(500),code_str=VARCHAR(64)",
      skippedFields: [],
      numericFields: [],
      stringFields: ["name", "code_str"],
    });
    expect(buildFieldProjectionSql(textLayer, [
      { source: "name", target: "name", targetWidth: 500 },
      { source: "code", target: "code_str", targetType: "string", targetWidth: 64 },
      { source: "ignored", target: "ignored", include: false },
    ])).toBe('SELECT CAST("name" AS character(500)) AS "name", CAST("code" AS character(64)) AS "code_str" FROM "source layer"');
  });
});

describe("GIS CRS arguments", () => {
  const source = { layers: [{ crs: "EPSG:4326" }] } as Parameters<typeof appendCrsOptions>[1];

  it("assigns a lone source CRS without requesting a coordinate transformation", () => {
    const args: string[] = [];
    appendCrsOptions(args, source, { sourceCrs: "EPSG:4326" });
    expect(args).toEqual(["-a_srs", "EPSG:4326"]);
  });

  it("uses source and target CRS options when transforming coordinates", () => {
    const args: string[] = [];
    appendCrsOptions(args, source, { sourceCrs: "EPSG:4326", targetCrs: "EPSG:3857" });
    expect(args).toEqual(["-s_srs", "EPSG:4326", "-t_srs", "EPSG:3857"]);
  });

  it("passes an explicit PROJ operation only alongside a target CRS", () => {
    const args: string[] = [];
    appendCrsOptions(args, source, {
      sourceCrs: "EPSG:4326", targetCrs: "EPSG:3857",
      coordinateOperation: "+proj=pipeline +step +proj=unitconvert +xy_in=deg +xy_out=rad",
    });
    expect(args).toEqual([
      "-s_srs", "EPSG:4326", "-t_srs", "EPSG:3857", "-ct", "+proj=pipeline +step +proj=unitconvert +xy_in=deg +xy_out=rad",
    ]);
    expect(() => appendCrsOptions([], source, { coordinateOperation: "+proj=pipeline" })).toThrow("requires a target CRS");
    expect(() => appendCrsOptions([], source, { targetCrs: "EPSG:3857", coordinateOperation: "pipeline\n+step" })).toThrow("without control characters");
  });

  it("requires a source CRS when transforming an unreferenced dataset", () => {
    const args: string[] = [];
    const unreferenced = { layers: [{ crs: null }] } as Parameters<typeof appendCrsOptions>[1];
    expect(() => appendCrsOptions(args, unreferenced, { targetCrs: "EPSG:3857" }))
      .toThrow("Source CRS is missing");
  });
});

describe("GIS conversion limitation reports", () => {
  it("reports documented Shapefile, MapInfo and GeoJSON constraints", () => {
    const layer = {
      name: "roads",
      geometryType: "GeometryCollection",
      crs: "EPSG:4326",
      featureCount: 2,
      extent: null,
      fields: [{ name: "occurred_at", type: "DateTime" }],
    };
    expect(formatConversionWarnings("roads.shp", [layer]).join(" ")).toMatch(/10 characters/);
    expect(formatConversionWarnings("roads.shp", [layer]).join(" ")).toMatch(/GeometryCollection/);
    expect(formatConversionWarnings("roads.tab", [layer]).join(" ")).toMatch(/supports Integer, Real and String/);
    expect(formatConversionWarnings("roads.tab", [layer]).join(" ")).toMatch(/format-limited precision/);
    expect(formatConversionWarnings("roads.geojson").join(" ")).toMatch(/RFC 7946/);
    expect(formatConversionWarnings("roads.geojson").join(" ")).toMatch(/17 decimal places/);
    expect(formatConversionWarnings("roads.geojson").join(" ")).not.toMatch(/defaults to 7 coordinate decimal places/);
    expect(formatConversionWarnings("roads.dxf").join(" ")).toMatch(/no OGR georeferencing information/);
    expect(formatConversionWarnings("roads.dxf").join(" ")).toMatch(/generic database attributes or styling may not be preserved/);
    expect(formatConversionWarnings("roads.dxf").join(" ")).toMatch(/normally ANSI_1252/);
    expect(formatConversionWarnings("roads.dxf", [{
      name: "entities",
      geometryType: "Point",
      crs: null,
      featureCount: 1,
      extent: null,
      fields: [{ name: "EntityHandle", type: "String" }],
    }]).join(" ")).toMatch(/EntityHandle values are CAD entity identifiers.*source handle values do not round-trip/);
    expect(formatConversionWarnings("roads.dxf", [layer]).join(" ")).not.toMatch(/EntityHandle values/);
    expect(formatConversionWarnings("roads.gpkg")).toEqual([]);
  });

  it("warns when a source attribute conflicts with GeoPackage's default geometry column", () => {
    const layer = {
      name: "roads",
      geometryType: "Line String",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [
        { name: "geom", type: "String" },
        { name: "geometry", type: "String" },
        { name: "geometry_2", type: "String" },
      ],
    };

    expect(formatConversionWarnings("roads.gpkg", [layer]).join(" "))
      .toContain('geometry column will be named "geometry_3" to preserve that attribute');
    expect(formatConversionWarnings("roads.gpkg", [{ ...layer, fields: [{ name: "description", type: "String" }] }]))
      .toEqual([]);
  });

  it("renames the PostGIS default geometry column when a source attribute is named geom", () => {
    const layer = {
      name: "roads",
      geometryType: "Multi LineString",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [
        { name: "geom", type: "String" },
        { name: "geometry", type: "String" },
        { name: "geometry_2", type: "String" },
      ],
    };
    expect(resolvePostgisGeometryColumn(layer, undefined)).toEqual({ geometryColumn: "geometry_3", renamedFromDefault: true });
    expect(resolvePostgisGeometryColumn({ ...layer, fields: [{ name: "name", type: "String" }] }, undefined))
      .toEqual({ geometryColumn: "geom", renamedFromDefault: false });
    expect(resolvePostgisGeometryColumn(layer, undefined, [{ source: "geom", target: "shape" }]))
      .toEqual({ geometryColumn: "geom", renamedFromDefault: false });
    expect(resolvePostgisGeometryColumn(layer, "shape")).toEqual({ geometryColumn: "shape", renamedFromDefault: false });
    expect(() => resolvePostgisGeometryColumn(layer, "geom")).toThrow(/conflicts with a source attribute/);
  });

  it("warns when a source attribute conflicts with GeoPackage's default feature id column", () => {
    const layer = {
      name: "roads",
      geometryType: "Line String",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [
        { name: "FID", type: "Integer64" },
        { name: "fid_2", type: "String" },
      ],
    };

    expect(formatConversionWarnings("roads.gpkg", [layer]).join(" "))
      .toContain('feature id column will be named "fid_3" to preserve that attribute');
  });

  it("warns about MapInfo column-name limits and respects explicit field renames", () => {
    const layer = {
      name: "road attributes",
      geometryType: "Point",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [
        { name: "隧道覆盖CGI(5G)", type: "String" },
        { name: "1leading", type: "String" },
        { name: "x".repeat(32), type: "String" },
      ],
    };
    const warnings = formatConversionWarnings("roads.tab", [layer]).join(" ");
    expect(warnings).toMatch(/MapInfo column names allow at most 31/);
    expect(warnings).toContain("隧道覆盖CGI(5G)");
    expect(warnings).toContain("1leading");
    expect(warnings).toContain("x".repeat(32));

    const mappedWarnings = formatConversionWarnings("roads.tab", [layer], [
      { source: "隧道覆盖CGI(5G)", target: "tunnel_cgi_5g" },
      { source: "1leading", target: "leading_1" },
      { source: "x".repeat(32), target: "short_name" },
    ]).join(" ");
    expect(mappedWarnings).not.toMatch(/MapInfo column names allow at most 31/);
  });

  it("warns when a string id field is mapped to the KML Placemark identifier", () => {
    const layer = {
      name: "KML source",
      geometryType: "Point",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [{ name: "id", type: "String" }],
    };
    expect(formatConversionWarnings("output.kml", [layer]).join(" ")).toMatch(/map it to a different output field/);
    expect(formatConversionWarnings("output.kml", [layer], [{ source: "id", target: "source_id" }]).join(" "))
      .toMatch(/exported as source_id so its value can round-trip/);
  });

  it("warns when KML-reserved attributes may be renamed and accepts explicit safe names", () => {
    const layer = {
      name: "KML source",
      geometryType: "Polygon",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [
        { name: "extrude", type: "Integer" },
        { name: "tessellate", type: "Integer" },
        { name: "visibility", type: "Integer" },
        { name: "description", type: "String" },
      ],
    };
    expect(formatConversionWarnings("output.kml", [layer]).join(" "))
      .toMatch(/KML reserves extrude, tessellate, visibility.*numeric suffix/);
    const mappings = [
      { source: "extrude", target: "extrude_attribute" },
      { source: "tessellate", target: "tessellate_attribute" },
      { source: "visibility", target: "visibility_attribute" },
    ];
    expect(formatConversionWarnings("output.kml", [layer], mappings).join(" "))
      .not.toMatch(/KML reserves/);
  });

  it("reports Z and M dimension loss for formats that cannot preserve them", () => {
    const measuredLayer = {
      name: "measured roads",
      geometryType: "LineStringZM",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [],
    };
    const geoJsonWarnings = formatConversionWarnings("roads.geojson", [measuredLayer]);
    expect(geoJsonWarnings).toContain(
      "GeoJSON output does not preserve M (measure) ordinates; those values will be dropped from layers: measured roads.",
    );
    expect(geoJsonWarnings.join(" ")).not.toMatch(/drop Z/i);
    expect(formatConversionWarnings("roads.kml", [measuredLayer])).toContain(
      "KML output does not preserve M (measure) ordinates; those values will be dropped from layers: measured roads.",
    );
    const tabWarnings = formatConversionWarnings("roads.tab", [measuredLayer]).join(" ");
    expect(tabWarnings).toMatch(/drop Z \(elevation\) ordinates/);
    expect(tabWarnings).toMatch(/does not preserve M \(measure\) ordinates/);
    expect(formatConversionWarnings("roads.shp", [measuredLayer]).join(" ")).not.toMatch(/drop [ZM]/i);
    expect(formatConversionWarnings("roads.gpkg", [measuredLayer])).toEqual([]);
    const genericLayer = { ...measuredLayer, geometryType: "Geometry" };
    expect(formatConversionWarnings("roads.geojson", [genericLayer]).join(" ")).toMatch(/generic geometry layers may contain M values/);
    expect(formatConversionWarnings("roads.tab", [genericLayer]).join(" ")).toMatch(/generic geometry layers may contain Z\/M ordinates/);
  });

  it("rejects projected output CRS for RFC 7946 GeoJSON before invoking GDAL", async () => {
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-rfc7946-"));
    temporaryDirectories.push(directory);
    const input = path.join(directory, "input.geojson");
    const output = path.join(directory, "output.geojson");
    await writeFile(input, "{}");

    await expect(new GdalService().convert(input, output, { targetCrs: "EPSG:3857" }))
      .rejects.toThrow("RFC 7946 GeoJSON output uses WGS 84");
  });

  it("rejects projected output CRS for GeoJSON Sequence and GPX before invoking GDAL", async () => {
    const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-wgs84-"));
    temporaryDirectories.push(directory);
    const input = path.join(directory, "input.geojson");
    await writeFile(input, "{}");

    await expect(new GdalService().convert(input, path.join(directory, "output.geojsonl"), { targetCrs: "EPSG:3857" }))
      .rejects.toThrow("GeoJSON Sequence output uses WGS 84");
    await expect(new GdalService().convert(input, path.join(directory, "output.gpx"), { targetCrs: "EPSG:3857" }))
      .rejects.toThrow("GPX output uses WGS 84");
  });

  it("documents export limitations for the expanded output formats", () => {
    const layer = {
      name: "roads",
      geometryType: "LineStringZM",
      crs: "EPSG:4326",
      featureCount: 1,
      extent: null,
      fields: [],
    };
    expect(formatConversionWarnings("roads.mif", [layer]).join(" ")).toMatch(/\.mid sidecar/);
    expect(formatConversionWarnings("roads.mid", [layer]).join(" ")).toMatch(/MapInfo MIF\/MID output is 2D/);
    expect(formatConversionWarnings("roads.mid", [layer]).join(" ")).toMatch(/does not preserve M \(measure\) ordinates/);
    expect(formatConversionWarnings("roads.sqlite", [layer]).join(" ")).toMatch(/geometry_columns/);
    expect(formatConversionWarnings("roads.gpx", [layer]).join(" ")).toMatch(/point\/line geometry families/);
    expect(formatConversionWarnings("roads.gml", [layer]).join(" ")).toMatch(/namespace-aware clients/);
    expect(formatConversionWarnings("roads.fgb", [layer]).join(" ")).toMatch(/one geometry type per layer/);
    expect(formatConversionWarnings("roads.parquet", [layer]).join(" ")).toMatch(/WKB columns/);
    expect(formatConversionWarnings("roads.arrow", [layer]).join(" ")).toMatch(/WKB columns/);
    expect(formatConversionWarnings("roads.jsonfg", [layer]).join(" ")).toMatch(/CRS-aware coordinates/);
    expect(formatConversionWarnings("roads.gdb", [layer]).join(" ")).toMatch(/directory; move or copy the whole folder/);
    expect(formatConversionWarnings("roads.geojsonl", [layer]).join(" ")).toMatch(/RFC 7946 WGS 84/);
  });
});

describe("normalizeBaseGeometryType", () => {
  it("strips leading 3D prefix", () => {
    expect(normalizeBaseGeometryType("3D Point")).toBe("Point");
    expect(normalizeBaseGeometryType("3D Polygon")).toBe("Polygon");
    expect(normalizeBaseGeometryType("3D Multi Polygon")).toBe("MultiPolygon");
  });

  it("strips trailing Z/M/ZM markers", () => {
    expect(normalizeBaseGeometryType("Point Z")).toBe("Point");
    expect(normalizeBaseGeometryType("LineString M")).toBe("LineString");
    expect(normalizeBaseGeometryType("Polygon ZM")).toBe("Polygon");
    expect(normalizeBaseGeometryType("Point 25D")).toBe("Point");
  });

  it("strips Measured prefix", () => {
    expect(normalizeBaseGeometryType("Measured Line String")).toBe("LineString");
    expect(normalizeBaseGeometryType("Measured Polygon")).toBe("Polygon");
  });

  it("normalises multi-word OGR type names", () => {
    expect(normalizeBaseGeometryType("Line String")).toBe("LineString");
    expect(normalizeBaseGeometryType("Multi Polygon")).toBe("MultiPolygon");
    expect(normalizeBaseGeometryType("Geometry Collection")).toBe("GeometryCollection");
  });

  it("handles curve and surface types", () => {
    expect(normalizeBaseGeometryType("CircularString Z")).toBe("CircularString");
    expect(normalizeBaseGeometryType("CurvePolygon ZM")).toBe("CurvePolygon");
    expect(normalizeBaseGeometryType("TIN")).toBe("TIN");
    expect(normalizeBaseGeometryType("PolyhedralSurface")).toBe("PolyhedralSurface");
  });

  it("returns null for null input", () => {
    expect(normalizeBaseGeometryType(null)).toBeNull();
    expect(normalizeBaseGeometryType("")).toBeNull();
  });

  it("preserves plain types unchanged", () => {
    expect(normalizeBaseGeometryType("Point")).toBe("Point");
    expect(normalizeBaseGeometryType("Polygon")).toBe("Polygon");
    expect(normalizeBaseGeometryType("MultiLineString")).toBe("MultiLineString");
  });
});

interface EncodingMockDataset {
  driverShortName: string;
  layers: Array<{
    name: string;
    featureCount?: number;
    geometryFields?: Array<{ name?: string | null; type?: string | null }>;
    fields?: Array<{ name: string; type: string }>;
    crs?: string | null;
  }>;
}

function parseSimpleCsvRows(filePath: string): Array<Record<string, unknown>> {
  const text = readFileSync(filePath, "utf8").replace(/^\uFEFF/, "");
  const lines = text.split(/\r?\n/).filter((line) => line.length > 0);
  const header = (lines.shift() ?? "").split(",");
  return lines.map((line) => {
    const cells = line.split(",");
    return Object.fromEntries(header.map((name, index) => [name, cells[index] ?? ""]));
  });
}

function mockEncodingGdal(options: {
  dataset: EncodingMockDataset;
  rowsByLayer?: Record<string, Array<Record<string, unknown>>>;
  rowsFromInputPath?: (filePath: string, layerName: string) => Array<Record<string, unknown>>;
  outputDataset?: EncodingMockDataset;
  outputPath?: string;
  outputContent?: (outputPath: string, extension: string, commandArgs: string[]) => string | undefined;
}): { spawnCalls: string[][] } {
  const spawnCalls: string[][] = [];
  vi.mocked(childProcess.execFile).mockImplementation(((...args: unknown[]) => {
    const executable = String(args[0]);
    const commandArgs = args[1] as string[];
    const callback = args[3] as (error: NodeJS.ErrnoException | null, stdout: string, stderr: string) => void;
    let stdout = "";
    let stderr = "";
    let error: NodeJS.ErrnoException | null = null;
    if (executable.endsWith("ogrinfo.exe")) {
      const last = commandArgs.at(-1) ?? "";
      const isOutputInspection = Boolean(options.outputDataset) && (
        last.includes(".dbstudio-gis-")
        || (options.outputPath !== undefined && path.resolve(last) === path.resolve(options.outputPath))
      );
      if (commandArgs.includes("PG:")) {
        stdout = JSON.stringify({
          layers: [{ name: "result", featureCount: 0, geometryFields: [], fields: [] }],
        });
      } else if (isOutputInspection) {
        stdout = JSON.stringify(options.outputDataset);
      } else {
        stdout = JSON.stringify(options.dataset);
      }
    } else if (executable.endsWith("ogr2ogr.exe")) {
      if (commandArgs[1] === "GeoJSON" && commandArgs[2] === "/vsistdout/") {
        const layerName = commandArgs.at(-1) ?? "";
        const inputPath = commandArgs.at(-2) ?? "";
        const rows = options.rowsByLayer?.[layerName]
          ?? options.rowsFromInputPath?.(inputPath, layerName)
          ?? [];
        stdout = JSON.stringify({
          type: "FeatureCollection",
          features: rows.map((row) => ({
            type: "Feature",
            geometry: { type: "Point", coordinates: [1, 2] },
            properties: row,
          })),
        });
      } else {
        error = Object.assign(new Error(`Unexpected ogr2ogr arguments: ${commandArgs.join(" ")}`), { code: "1" });
      }
    } else {
      error = Object.assign(new Error(`Unexpected executable: ${executable}`), { code: "1" });
    }
    callback(error, stdout, stderr);
    return {} as never;
  }) as never);
  vi.mocked(childProcess.spawn).mockImplementation(((...args: unknown[]) => {
    const commandArgs = args[1] as string[];
    spawnCalls.push(commandArgs);
    const child = new EventEmitter() as EventEmitter & {
      stderr: PassThrough;
      stdout: PassThrough;
      kill: () => boolean;
    };
    child.stderr = new PassThrough();
    child.stdout = new PassThrough();
    child.kill = () => true;
    void Promise.resolve().then(async () => {
      const output = commandArgs[2];
      if (output && output !== "PG:" && !output.startsWith("/vsistdout/")) {
        try {
          await mkdir(path.dirname(output), { recursive: true });
          const extension = path.extname(output).toLowerCase();
          const layerName = options.dataset.layers[0]?.name ?? "roads";
          const rows = options.rowsByLayer?.[layerName] ?? [];
          const content = options.outputContent?.(output, extension, commandArgs) ?? (
            extension === ".geojson" || extension === ".json"
              ? '{"type":"FeatureCollection","features":[]}'
              : extension === ".csv"
                ? "name\r\n"
                : extension === ".geojsonl" || extension === ".geojsonseq"
                  ? rows.map((row) => JSON.stringify({
                    type: "Feature",
                    geometry: { type: "Point", coordinates: [120, 30] },
                    properties: row,
                  })).join("\n") + (rows.length > 0 ? "\n" : "")
                  : "");
          await writeFile(output, content);
        } catch { /* The mocked operation only needs a readable artifact for commit/readback. */ }
      }
      child.stderr.end();
      child.stdout.end();
      child.emit("close", 0, null);
    });
    return child as never;
  }) as never);
  return { spawnCalls };
}

async function createEncodingIndexFixture() {
  const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-encoding-index-test-"));
  temporaryDirectories.push(directory);
  const bin = path.join(directory, "bin");
  await mkdir(bin);
  for (const name of ["gdal.exe", "ogrinfo.exe", "ogr2ogr.exe"]) {
    await writeFile(path.join(bin, name), "test executable");
  }
  return {
    directory,
    service: new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "", PGDATABASE: "test", PGUSER: "test" }),
  };
}

function makeEncodingDbf(rows: string[], fieldLength = 40): Buffer {
  const headerLength = 32 + 32 + 1;
  const recordLength = fieldLength + 1;
  const header = Buffer.alloc(32);
  header[0] = 0x03;
  header.writeUInt32LE(rows.length, 4);
  header.writeUInt16LE(headerLength, 8);
  header.writeUInt16LE(recordLength, 10);
  const descriptor = Buffer.alloc(32);
  descriptor.write("NAME", 0, "ascii");
  descriptor[11] = "C".charCodeAt(0);
  descriptor[16] = fieldLength;
  const terminator = Buffer.from([0x0d]);
  const records = rows.map((hex) => {
    const record = Buffer.alloc(recordLength, 0x20);
    record[0] = 0x20;
    Buffer.from(hex, "hex").copy(record, 1, 0, fieldLength);
    return record;
  });
  return Buffer.concat([header, descriptor, terminator, ...records, Buffer.from([0x1a])]);
}

function makeEncodingTabDat(value: Buffer, width = 40): Buffer {
  const header = Buffer.alloc(32, 0);
  header[0] = 0x03;
  header[1] = 0x63;
  header.writeUInt32LE(1, 4);
  header.writeUInt16LE(32 + 32 + 1, 8);
  header.writeUInt16LE(1 + width, 10);
  const descriptor = Buffer.alloc(32, 0);
  Buffer.from("name", "latin1").copy(descriptor, 0);
  descriptor[11] = 0x43;
  descriptor.writeUInt32LE(width, 16);
  const record = Buffer.alloc(1 + width, 0);
  record[0] = 0x20;
  value.copy(record, 1, 0, Math.min(value.length, width));
  return Buffer.concat([header, descriptor, Buffer.from([0x0d]), record, Buffer.from([0x1a])]);
}

function makeEncodingTab(): Buffer {
  return Buffer.from(
    "!table\r\n!version 900\r\n!charset WindowsSimpChinese\r\n\r\nDefinition Table\r\n"
    + "  Type NATIVE Charset \"WindowsSimpChinese\"\r\n  Fields 1\r\n    name Char (40) ;\r\n",
    "ascii",
  );
}

async function rejectionOf(promise: Promise<unknown>): Promise<unknown> {
  try {
    await promise;
  } catch (error) {
    return error;
  }
  throw new Error("Expected promise to reject.");
}

const csvLayer = {
  name: "roads",
  featureCount: 1,
  geometryFields: [{ name: "geometry", type: "Point" }],
  fields: [{ name: "name", type: "String" }],
  crs: "EPSG:4326",
};
const csvDataset: EncodingMockDataset = { driverShortName: "CSV", layers: [csvLayer] };
const geojsonOutputDataset: EncodingMockDataset = {
  driverShortName: "GeoJSON",
  layers: [{ name: "roads", featureCount: 1, geometryFields: [{ name: "geometry", type: "Point" }], fields: [{ name: "name", type: "String" }], crs: "EPSG:4326" }],
};
const postgresConnection = { host: "127.0.0.1", port: 5432, database: "test", user: "test", password: "test" };

describe("GdalService encoding repair integration", () => {
  it("previews reversible mojibake CSV rows from the repaired temporary copy and reports repair metadata", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const csv = path.join(directory, "garbled.csv");
    const original = Buffer.from("\uFEFFname,note\r\n鍚堝苟杈撳嚭,正常中文\r\n", "utf8");
    await writeFile(csv, original);
    const rowsFromInputPath = (inputPath: string) => {
      expect(inputPath).not.toBe(csv);
      return parseSimpleCsvRows(inputPath);
    };
    mockEncodingGdal({ dataset: csvDataset, rowsFromInputPath });

    const preview = await service.previewAttributes(csv);

    expect(preview.requiresUserChoice).toBe(false);
    expect(preview.encodingIssue).toBeUndefined();
    expect(preview.rows).toEqual([{ name: "合并输出", note: "正常中文" }]);
    expect(preview.warnings.join(" ")).toMatch(/repaired/i);
    expect(preview.encoding.repair).toMatchObject({ applied: true, fields: ["name"], count: 1 });
    expect(await readFile(csv)).toEqual(original);
  });

  it("repairs explicit-source-encoding reversible values in preview and keeps source bytes unchanged across operations", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const csv = path.join(directory, "garbled-explicit.csv");
    const original = Buffer.from("name\r\n鍚堝苟杈撳嚭\r\n", "utf8");
    await writeFile(csv, original);
    mockEncodingGdal({
      dataset: csvDataset,
      rowsFromInputPath: (inputPath) => parseSimpleCsvRows(inputPath),
    });

    const preview = await service.previewAttributes(csv, { sourceEncoding: "UTF-8" });
    expect(preview.requiresUserChoice).toBe(false);
    expect(preview.rows[0]?.name).toBe("合并输出");
    expect(preview.encoding.repair?.applied).toBe(true);
    expect(preview.warnings.join(" ")).toMatch(/repaired/i);

    const output = path.join(directory, "garbled-out.geojson");
    const conversionMock = mockEncodingGdal({
      dataset: csvDataset,
      outputDataset: geojsonOutputDataset,
    });
    const converted = await service.convert(csv, output, { sourceEncoding: "UTF-8" });
    expect(converted.operationReport?.warnings?.join(" ")).toMatch(/repaired/i);
    expect(conversionMock.spawnCalls).toHaveLength(1);
    expect(conversionMock.spawnCalls[0]).not.toContain(csv);
    expect(await readFile(csv)).toEqual(original);

    const database = path.join(directory, "garbled.sqlite");
    const sqliteMock = mockEncodingGdal({
      dataset: csvDataset,
      outputPath: database,
      outputDataset: { driverShortName: "GPKG", layers: [{ ...csvLayer, name: "roads" }] },
    });
    const imported = await service.importToSqlite(csv, database, "roads", "geopackage", { sourceEncoding: "UTF-8" });
    expect(imported.warnings?.join(" ")).toMatch(/repaired/i);
    expect(sqliteMock.spawnCalls).toHaveLength(1);
    expect(sqliteMock.spawnCalls[0]).not.toContain(csv);
    expect(await readFile(csv)).toEqual(original);
  });

  it("blocks irrecoverable CSV in preview, convert and imports unless acceptGarbledText is set", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const csv = path.join(directory, "irrecoverable.csv");
    const original = Buffer.from("name\r\n锟斤拷\r\n", "utf8");
    await writeFile(csv, original);
    const rowsByLayer = { roads: [{ name: "锟斤拷" }] };
    mockEncodingGdal({ dataset: csvDataset, rowsByLayer });

    const preview = await service.previewAttributes(csv, { sourceEncoding: "UTF-8" });
    expect(preview.requiresUserChoice).toBe(true);
    expect(preview.encodingIssue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
      fields: ["name"],
    });
    expect(preview.warnings.join(" ")).toMatch(/garbled|irreversible|garbled-text/i);
    expect(preview.warnings.join(" ")).toMatch(/Original values were kept|garbled/i);
    expect(await readFile(csv)).toEqual(original);

    const convertOutput = path.join(directory, "blocked.geojson");
    let convertMock = mockEncodingGdal({ dataset: csvDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const convertError = await rejectionOf(service.convert(csv, convertOutput, { sourceEncoding: "UTF-8" }));
    expect(convertError).toBeInstanceOf(GisEncodingBlockedError);
    expect((convertError as GisEncodingBlockedError).code).toBe("garbled-text-blocked");
    expect((convertError as GisEncodingBlockedError).issue.status).toBe("irrecoverable");
    expect(convertMock.spawnCalls).toHaveLength(0);
    expect(await readFile(csv)).toEqual(original);

    convertMock = mockEncodingGdal({ dataset: csvDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const acceptedConversion = await service.convert(csv, path.join(directory, "accepted.geojson"), {
      sourceEncoding: "UTF-8",
      acceptGarbledText: true,
    });
    expect(acceptedConversion.operationReport?.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(convertMock.spawnCalls).toHaveLength(1);
    expect(await readFile(csv)).toEqual(original);

    let postgresMock = mockEncodingGdal({ dataset: csvDataset, rowsByLayer });
    const postgresError = await rejectionOf(service.importToPostgres(csv, "public.roads", postgresConnection, { sourceEncoding: "UTF-8" }));
    expect(postgresError).toBeInstanceOf(GisEncodingBlockedError);
    expect(postgresMock.spawnCalls).toHaveLength(0);

    postgresMock = mockEncodingGdal({ dataset: csvDataset, rowsByLayer });
    const acceptedPostgres = await service.importToPostgres(csv, "public.roads", postgresConnection, {
      sourceEncoding: "UTF-8",
      acceptGarbledText: true,
    });
    expect(acceptedPostgres.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(postgresMock.spawnCalls).toHaveLength(1);

    const database = path.join(directory, "blocked.sqlite");
    let sqliteMock = mockEncodingGdal({
      dataset: csvDataset,
      rowsByLayer,
      outputPath: database,
      outputDataset: { driverShortName: "GPKG", layers: [{ ...csvLayer, name: "roads" }] },
    });
    const sqliteError = await rejectionOf(service.importToSqlite(csv, database, "roads", "geopackage", { sourceEncoding: "UTF-8" }));
    expect(sqliteError).toBeInstanceOf(GisEncodingBlockedError);
    expect(sqliteMock.spawnCalls).toHaveLength(0);
    expect(await readFile(csv)).toEqual(original);

    sqliteMock = mockEncodingGdal({
      dataset: csvDataset,
      rowsByLayer,
      outputPath: database,
      outputDataset: { driverShortName: "GPKG", layers: [{ ...csvLayer, name: "roads" }] },
    });
    const acceptedSqlite = await service.importToSqlite(csv, database, "roads", "geopackage", {
      sourceEncoding: "UTF-8",
      acceptGarbledText: true,
    });
    expect(acceptedSqlite.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(sqliteMock.spawnCalls).toHaveLength(1);
    expect(await readFile(csv)).toEqual(original);
  });

  it("blocks irrecoverable DBF text by default and continues with acceptGarbledText", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const shape = path.join(directory, "roads.shp");
    const dbf = path.join(directory, "roads.dbf");
    await writeFile(shape, Buffer.from([1, 2, 3]));
    await writeFile(path.join(directory, "roads.shx"), Buffer.from([4, 5, 6]));
    await writeFile(path.join(directory, "roads.cpg"), "UTF-8");
    const garbled = "锟斤拷";
    const originalDbf = makeEncodingDbf([Buffer.concat([
      Buffer.from(garbled, "utf8"),
      Buffer.alloc(40 - Buffer.byteLength(garbled, "utf8"), 0x20),
    ]).toString("hex")]);
    await writeFile(dbf, originalDbf);
    const shapefileDataset: EncodingMockDataset = {
      driverShortName: "ESRI Shapefile",
      layers: [{
        name: "roads",
        featureCount: 1,
        geometryFields: [{ name: "geometry", type: "Point" }],
        fields: [{ name: "NAME", type: "String" }],
        crs: "EPSG:4326",
      }],
    };
    mockEncodingGdal({ dataset: shapefileDataset, rowsByLayer: { roads: [{ NAME: garbled }] } });

    const preview = await service.previewAttributes(shape, { sourceEncoding: "UTF-8" });
    expect(preview.requiresUserChoice).toBe(true);
    expect(preview.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable", fields: ["NAME"] });
    expect(await readFile(dbf)).toEqual(originalDbf);
    expect(await readFile(shape)).toEqual(Buffer.from([1, 2, 3]));

    let conversionMock = mockEncodingGdal({ dataset: shapefileDataset, rowsByLayer: { roads: [{ NAME: garbled }] }, outputDataset: geojsonOutputDataset });
    const blocked = await rejectionOf(service.convert(shape, path.join(directory, "roads-out.geojson"), { sourceEncoding: "UTF-8" }));
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect(conversionMock.spawnCalls).toHaveLength(0);

    conversionMock = mockEncodingGdal({ dataset: shapefileDataset, rowsByLayer: { roads: [{ NAME: garbled }] }, outputDataset: geojsonOutputDataset });
    const accepted = await service.convert(shape, path.join(directory, "roads-accepted.geojson"), {
      sourceEncoding: "UTF-8",
      acceptGarbledText: true,
    });
    expect(accepted.operationReport?.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(conversionMock.spawnCalls).toHaveLength(1);
    expect(await readFile(dbf)).toEqual(originalDbf);
  });

  it("blocks irrecoverable MapInfo TAB text by default and continues with acceptGarbledText", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const tab = path.join(directory, "roads.tab");
    const dat = path.join(directory, "roads.dat");
    const map = path.join(directory, "roads.map");
    const originalTab = makeEncodingTab();
    const originalDat = makeEncodingTabDat(Buffer.from("efbfbdefbfbd", "hex"));
    const originalMap = Buffer.from([7, 7, 7]);
    await writeFile(tab, originalTab);
    await writeFile(dat, originalDat);
    await writeFile(map, originalMap);
    const tabDataset: EncodingMockDataset = {
      driverShortName: "MapInfo File",
      layers: [{
        name: "roads",
        featureCount: 1,
        geometryFields: [{ name: "geometry", type: "Point" }],
        fields: [{ name: "name", type: "String" }],
        crs: "EPSG:4326",
      }],
    };
    mockEncodingGdal({ dataset: tabDataset, rowsByLayer: { roads: [{ name: "锟斤拷" }] } });

    const preview = await service.previewAttributes(tab, { sourceEncoding: "GBK" });
    expect(preview.requiresUserChoice).toBe(true);
    expect(preview.encodingIssue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable", fields: ["name"] });
    expect(await readFile(tab)).toEqual(originalTab);
    expect(await readFile(dat)).toEqual(originalDat);
    expect(await readFile(map)).toEqual(originalMap);

    let conversionMock = mockEncodingGdal({ dataset: tabDataset, rowsByLayer: { roads: [{ name: "锟斤拷" }] }, outputDataset: geojsonOutputDataset });
    const blocked = await rejectionOf(service.convert(tab, path.join(directory, "tab-out.geojson"), { sourceEncoding: "GBK" }));
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect(conversionMock.spawnCalls).toHaveLength(0);

    conversionMock = mockEncodingGdal({ dataset: tabDataset, rowsByLayer: { roads: [{ name: "锟斤拷" }] }, outputDataset: geojsonOutputDataset });
    const accepted = await service.convert(tab, path.join(directory, "tab-accepted.geojson"), {
      sourceEncoding: "GBK",
      acceptGarbledText: true,
    });
    expect(accepted.operationReport?.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(conversionMock.spawnCalls).toHaveLength(1);
    expect(await readFile(tab)).toEqual(originalTab);
    expect(await readFile(dat)).toEqual(originalDat);
  });

  it("scopes multi-layer container encoding checks to the selected layer and leaves container bytes unchanged", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const gpkg = path.join(directory, "multi.gpkg");
    const original = Buffer.alloc(64);
    await writeFile(gpkg, original);
    const multiDataset: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [
        { name: "clean", featureCount: 1, geometryFields: [{ name: "geometry", type: "Point" }], fields: [{ name: "name", type: "String" }], crs: "EPSG:4326" },
        { name: "damaged", featureCount: 1, geometryFields: [{ name: "geometry", type: "Point" }], fields: [{ name: "name", type: "String" }], crs: "EPSG:4326" },
      ],
    };
    const rowsByLayer = {
      clean: [{ name: "正常中文" }],
      damaged: [{ name: "锟斤拷" }],
    };
    mockEncodingGdal({ dataset: multiDataset, rowsByLayer });

    const cleanPreview = await service.previewAttributes(gpkg, { sourceLayer: "clean" });
    expect(cleanPreview.requiresUserChoice).toBe(false);
    expect(cleanPreview.encodingIssue).toBeUndefined();
    expect(cleanPreview.warnings.join(" ")).not.toMatch(/garbled|irreversible/i);

    const damagedPreview = await service.previewAttributes(gpkg, { sourceLayer: "damaged" });
    expect(damagedPreview.requiresUserChoice).toBe(true);
    expect(damagedPreview.encodingIssue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
      layer: "damaged",
      fields: ["name"],
    });

    let conversionMock = mockEncodingGdal({ dataset: multiDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const cleanConverted = await service.convert(gpkg, path.join(directory, "clean.geojson"), { sourceLayer: "clean" });
    expect(cleanConverted.operationReport?.warnings?.join(" ")).not.toMatch(/garbled|irreversible/i);
    expect(conversionMock.spawnCalls).toHaveLength(1);

    conversionMock = mockEncodingGdal({ dataset: multiDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const blocked = await rejectionOf(service.convert(gpkg, path.join(directory, "damaged.geojson"), { sourceLayer: "damaged" }));
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect((blocked as GisEncodingBlockedError).issue.layer).toBe("damaged");
    expect(conversionMock.spawnCalls).toHaveLength(0);

    conversionMock = mockEncodingGdal({ dataset: multiDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const blockedAll = await rejectionOf(service.convert(gpkg, path.join(directory, "all.geojson")));
    expect(blockedAll).toBeInstanceOf(GisEncodingBlockedError);
    expect((blockedAll as GisEncodingBlockedError).issue.layer).toContain("damaged");
    expect(conversionMock.spawnCalls).toHaveLength(0);
    expect(await readFile(gpkg)).toEqual(original);
  });

  it("passes reversible mojibake in a non-rewritable container with warnings only and does not rewrite values", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const gpkg = path.join(directory, "reversible.gpkg");
    const original = Buffer.alloc(64);
    await writeFile(gpkg, original);
    const containerDataset: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [{ ...csvLayer, name: "roads" }],
    };
    const mojibake = "鍚堝苟杈撳嚭";
    mockEncodingGdal({ dataset: containerDataset, rowsByLayer: { roads: [{ name: mojibake }] } });

    const preview = await service.previewAttributes(gpkg);
    expect(preview.requiresUserChoice).toBe(false);
    expect(preview.encodingIssue).toBeUndefined();
    expect(preview.rows[0]?.name).toBe(mojibake);
    expect(preview.encoding.repair).toMatchObject({ applied: false, fields: ["name"], count: 1 });
    expect(preview.warnings.join(" ")).toMatch(/mojibake/i);
    expect(preview.warnings.join(" ")).toMatch(/non-rewritable|not modified|not rewritten/i);
    expect(await readFile(gpkg)).toEqual(original);

    const conversionMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer: { roads: [{ name: mojibake }] }, outputDataset: geojsonOutputDataset });
    const converted = await service.convert(gpkg, path.join(directory, "reversible-out.geojson"));
    expect(converted.operationReport?.warnings?.join(" ")).toMatch(/mojibake/i);
    expect(converted.operationReport?.warnings?.join(" ")).toMatch(/non-rewritable|not modified|not rewritten/i);
    expect(conversionMock.spawnCalls).toHaveLength(1);
    expect(conversionMock.spawnCalls[0]).toContain(gpkg);
    expect(await readFile(gpkg)).toEqual(original);
  });

  it("blocks irrecoverable samples in a non-rewritable container unless acceptGarbledText is set", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const gpkg = path.join(directory, "damaged-container.gpkg");
    const original = Buffer.alloc(64);
    await writeFile(gpkg, original);
    const containerDataset: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [{ ...csvLayer, name: "roads" }],
    };
    const rowsByLayer = { roads: [{ name: "锟斤拷" }] };
    mockEncodingGdal({ dataset: containerDataset, rowsByLayer });

    const preview = await service.previewAttributes(gpkg);
    expect(preview.requiresUserChoice).toBe(true);
    expect(preview.encodingIssue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
      layer: "roads",
      fields: ["name"],
    });

    let conversionMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const blocked = await rejectionOf(service.convert(gpkg, path.join(directory, "blocked-container.geojson")));
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect((blocked as GisEncodingBlockedError).issue.layer).toBe("roads");
    expect(conversionMock.spawnCalls).toHaveLength(0);

    conversionMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const accepted = await service.convert(gpkg, path.join(directory, "accepted-container.geojson"), { acceptGarbledText: true });
    expect(accepted.operationReport?.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(conversionMock.spawnCalls).toHaveLength(1);

    let postgresMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer });
    const postgresBlocked = await rejectionOf(service.importToPostgres(gpkg, "public.roads", postgresConnection));
    expect(postgresBlocked).toBeInstanceOf(GisEncodingBlockedError);
    expect(postgresMock.spawnCalls).toHaveLength(0);

    postgresMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer });
    const postgresAccepted = await service.importToPostgres(gpkg, "public.roads", postgresConnection, { acceptGarbledText: true });
    expect(postgresAccepted.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(postgresMock.spawnCalls).toHaveLength(1);
    expect(await readFile(gpkg)).toEqual(original);
  });

  it("preserves reversible container warnings through China CRS staging and does not auto-repair staged text", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const gpkg = path.join(directory, "china-reversible.gpkg");
    const original = Buffer.alloc(64);
    await writeFile(gpkg, original);
    const containerDataset: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [{ ...csvLayer, name: "roads" }],
    };
    const mojibake = "鍚堝苟杈撳嚭";
    const rowsByLayer = { roads: [{ name: mojibake }] };

    const conversionMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const converted = await service.convert(gpkg, path.join(directory, "china-reversible-out.geojson"), { targetCrs: "GCJ02" });
    const warnings = converted.operationReport?.warnings?.join(" ") ?? "";
    expect(warnings).toMatch(/non-rewritable container/i);
    expect(warnings).toMatch(/mojibake/i);
    expect(warnings).toMatch(/not applied/i);
    expect(warnings).not.toMatch(/Mojibake text was repaired/i);
    expect(conversionMock.spawnCalls).toHaveLength(2);
    const spawnedArguments = conversionMock.spawnCalls.flat();
    const stagedPath = spawnedArguments.find((arg) => /dbstudio-china-crs-.*shifted\.geojsonl$/.test(arg));
    expect(stagedPath).toBeTruthy();
    expect(spawnedArguments.some((arg) => arg.includes("dbstudio-gis-text-"))).toBe(false);
    expect(existsSync(stagedPath!)).toBe(false);
    expect(await readFile(gpkg)).toEqual(original);

    const postgresMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer });
    const imported = await service.importToPostgres(gpkg, "public.roads", postgresConnection, { targetCrs: "GCJ02" });
    const importWarnings = imported.warnings?.join(" ") ?? "";
    expect(importWarnings).toMatch(/non-rewritable container/i);
    expect(importWarnings).toMatch(/mojibake/i);
    expect(importWarnings).toMatch(/not applied/i);
    expect(importWarnings).not.toMatch(/Mojibake text was repaired/i);
    expect(postgresMock.spawnCalls).toHaveLength(2);
    const postgresArguments = postgresMock.spawnCalls.flat();
    const postgresStagedPath = postgresArguments.find((arg) => /dbstudio-china-crs-.*shifted\.geojsonl$/.test(arg));
    expect(postgresStagedPath).toBeTruthy();
    expect(postgresArguments.some((arg) => arg.includes("dbstudio-gis-text-"))).toBe(false);
    expect(existsSync(postgresStagedPath!)).toBe(false);
    expect(await readFile(gpkg)).toEqual(original);

    const database = path.join(directory, "china-reversible.sqlite");
    const sqliteMock = mockEncodingGdal({
      dataset: containerDataset,
      rowsByLayer,
      outputPath: database,
      outputDataset: { driverShortName: "GPKG", layers: [{ ...csvLayer, name: "roads" }] },
    });
    const sqliteImported = await service.importToSqlite(gpkg, database, "roads", "geopackage", { targetCrs: "GCJ02" });
    const sqliteWarnings = sqliteImported.warnings?.join(" ") ?? "";
    expect(sqliteWarnings).toMatch(/non-rewritable container/i);
    expect(sqliteWarnings).toMatch(/mojibake/i);
    expect(sqliteWarnings).toMatch(/not applied/i);
    expect(sqliteWarnings).not.toMatch(/Mojibake text was repaired/i);
    expect(sqliteMock.spawnCalls).toHaveLength(2);
    expect(sqliteMock.spawnCalls.flat().some((arg) => arg.includes("dbstudio-gis-text-"))).toBe(false);
    expect(await readFile(gpkg)).toEqual(original);
  });

  it("blocks irreversible container text through China CRS staging unless accepted and retains warnings", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const gpkg = path.join(directory, "china-damaged.gpkg");
    const original = Buffer.alloc(64);
    await writeFile(gpkg, original);
    const containerDataset: EncodingMockDataset = {
      driverShortName: "GPKG",
      layers: [{ ...csvLayer, name: "roads" }],
    };
    const rowsByLayer = { roads: [{ name: "锟斤拷" }] };

    let conversionMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const blocked = await rejectionOf(service.convert(gpkg, path.join(directory, "china-blocked.geojson"), { targetCrs: "GCJ02" }));
    expect(blocked).toBeInstanceOf(GisEncodingBlockedError);
    expect((blocked as GisEncodingBlockedError).issue.layer).toBe("roads");
    expect(conversionMock.spawnCalls).toHaveLength(0);
    expect(await readFile(gpkg)).toEqual(original);

    conversionMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputDataset: geojsonOutputDataset });
    const accepted = await service.convert(gpkg, path.join(directory, "china-accepted.geojson"), {
      targetCrs: "GCJ02",
      acceptGarbledText: true,
    });
    const warnings = accepted.operationReport?.warnings?.join(" ") ?? "";
    expect(warnings).toMatch(/Layer "roads":.*irreversible/i);
    expect(warnings).not.toMatch(/Mojibake text was repaired/i);
    expect(conversionMock.spawnCalls).toHaveLength(2);
    const spawnedArguments = conversionMock.spawnCalls.flat();
    const stagedPath = spawnedArguments.find((arg) => /dbstudio-china-crs-.*shifted\.geojsonl$/.test(arg));
    expect(stagedPath).toBeTruthy();
    expect(spawnedArguments.some((arg) => arg.includes("dbstudio-gis-text-"))).toBe(false);
    expect(existsSync(stagedPath!)).toBe(false);
    expect(await readFile(gpkg)).toEqual(original);

    let postgresMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer });
    const postgresBlocked = await rejectionOf(service.importToPostgres(gpkg, "public.roads", postgresConnection, { targetCrs: "GCJ02" }));
    expect(postgresBlocked).toBeInstanceOf(GisEncodingBlockedError);
    expect(postgresMock.spawnCalls).toHaveLength(0);

    postgresMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer });
    const postgresAccepted = await service.importToPostgres(gpkg, "public.roads", postgresConnection, {
      targetCrs: "GCJ02",
      acceptGarbledText: true,
    });
    const postgresWarnings = postgresAccepted.warnings?.join(" ") ?? "";
    expect(postgresWarnings).toMatch(/Layer "roads":.*irreversible/i);
    expect(postgresWarnings).not.toMatch(/Mojibake text was repaired/i);
    expect(postgresMock.spawnCalls).toHaveLength(2);
    const postgresArguments = postgresMock.spawnCalls.flat();
    const postgresStagedPath = postgresArguments.find((arg) => /dbstudio-china-crs-.*shifted\.geojsonl$/.test(arg));
    expect(postgresStagedPath).toBeTruthy();
    expect(postgresArguments.some((arg) => arg.includes("dbstudio-gis-text-"))).toBe(false);
    expect(existsSync(postgresStagedPath!)).toBe(false);
    expect(await readFile(gpkg)).toEqual(original);

    const database = path.join(directory, "china-damaged.sqlite");
    const outputDataset: EncodingMockDataset = { driverShortName: "GPKG", layers: [{ ...csvLayer, name: "roads" }] };
    let sqliteMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputPath: database, outputDataset });
    const sqliteBlocked = await rejectionOf(service.importToSqlite(gpkg, database, "roads", "geopackage", { targetCrs: "GCJ02" }));
    expect(sqliteBlocked).toBeInstanceOf(GisEncodingBlockedError);
    expect(sqliteMock.spawnCalls).toHaveLength(0);

    sqliteMock = mockEncodingGdal({ dataset: containerDataset, rowsByLayer, outputPath: database, outputDataset });
    const sqliteAccepted = await service.importToSqlite(gpkg, database, "roads", "geopackage", {
      targetCrs: "GCJ02",
      acceptGarbledText: true,
    });
    const sqliteWarnings = sqliteAccepted.warnings?.join(" ") ?? "";
    expect(sqliteWarnings).toMatch(/Layer "roads":.*irreversible/i);
    expect(sqliteWarnings).not.toMatch(/Mojibake text was repaired/i);
    expect(sqliteMock.spawnCalls).toHaveLength(2);
    const sqliteArguments = sqliteMock.spawnCalls.flat();
    const sqliteStagedPath = sqliteArguments.find((arg) => /dbstudio-china-crs-.*shifted\.geojsonl$/.test(arg));
    expect(sqliteStagedPath).toBeTruthy();
    expect(sqliteArguments.some((arg) => arg.includes("dbstudio-gis-text-"))).toBe(false);
    expect(existsSync(sqliteStagedPath!)).toBe(false);
    expect(await readFile(gpkg)).toEqual(original);
  });

  it("rewrites exported MapInfo TAB charset declarations to match the target encoding", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const input = path.join(directory, "roads-source.geojson");
    await writeFile(input, JSON.stringify({ type: "FeatureCollection", features: [] }));
    const sourceDataset: EncodingMockDataset = {
      driverShortName: "GeoJSON",
      layers: [{ ...csvLayer, name: "roads" }],
    };
    const tabOutputDataset: EncodingMockDataset = {
      driverShortName: "MapInfo File",
      layers: [{ ...csvLayer, name: "roads" }],
    };
    const mismatchedTabHeader = '!table\n!version 900\n!charset Neutral\n\nDefinition Table\n  Type NATIVE Charset "Neutral"\n  Fields 1\n    name Char (20) ;\n';
    const cases = [
      { targetEncoding: "GBK", expectedLco: "ENCODING=CP936", charset: "WindowsSimpChinese", expectedVersion: null },
      { targetEncoding: "UTF-8", expectedLco: "ENCODING=UTF-8", charset: "UTF-8", expectedVersion: "1520" },
    ] as const;
    for (const entry of cases) {
      const output = path.join(directory, `roads-${entry.targetEncoding}.tab`);
      const mock = mockEncodingGdal({
        dataset: sourceDataset,
        outputDataset: tabOutputDataset,
        outputContent: (_outputPath, extension) => extension === ".tab" ? mismatchedTabHeader : undefined,
      });

      await service.convert(input, output, { targetEncoding: entry.targetEncoding });

      const tab = await readFile(output, "latin1");
      expect(tab).toContain(`!charset ${entry.charset}`);
      expect(tab).toContain(`Charset "${entry.charset}"`);
      expect(tab).not.toContain("Neutral");
      if (entry.expectedVersion) expect(tab).toContain(`!version ${entry.expectedVersion}`);
      expect(mock.spawnCalls).toHaveLength(1);
      expect(mock.spawnCalls[0]!.join(" ")).toContain(entry.expectedLco);
    }
  });

  it("reports garbled text in inspect without blocking the dataset", async () => {
    const { directory, service } = await createEncodingIndexFixture();
    const csv = path.join(directory, "inspect-irrecoverable.csv");
    const original = Buffer.from("name\r\n锟斤拷\r\n", "utf8");
    await writeFile(csv, original);
    const { spawnCalls } = mockEncodingGdal({ dataset: csvDataset, rowsByLayer: { roads: [{ name: "锟斤拷" }] } });

    const info = await service.inspect(csv, { sourceEncoding: "UTF-8" });

    expect(info.driver).toBe("CSV");
    expect(info.encoding.issue).toMatchObject({ code: "garbled-text-blocked", status: "irrecoverable" });
    expect(info.warnings?.join(" ")).toMatch(/garbled|irreversible/i);
    expect(spawnCalls).toHaveLength(0);
    expect(await readFile(csv)).toEqual(original);
  });
});
