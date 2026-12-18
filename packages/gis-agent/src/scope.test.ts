import { existsSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import {
  ScopeGuard,
  ScopeViolationError,
  buildScopeSummary,
  companionPathsFor,
  createSessionScope,
  datasetHandleFromInfo,
  defaultAllowedOutputDir,
} from "./scope.js";
import {
  evaluateGuardrails,
  previewFormatGuardrailWarnings,
  substituteHandles,
  topologyCheckpointOptions,
} from "./guardrails.js";
import {
  buildScopeContext,
  sanitizePreviewForModel,
  sanitizeValueForModel,
  summarizeGeometry,
  trimToolHistory,
} from "./context.js";
import type { AgentToolMessage, DatasetHandle, DatasetHandleId, SessionScope } from "./types.js";

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-ai-scope-test-"));
afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

function makeHandle(
  handleId: DatasetHandleId,
  overrides: Partial<DatasetHandle> = {},
  meta: Partial<DatasetHandle["metadata"]> = {},
): DatasetHandle {
  return {
    handleId,
    kind: "local_file",
    displayName: `${handleId.toLowerCase()}.geojson`,
    resolvedPath: path.join(root, `${handleId.toLowerCase()}.geojson`),
    layerName: "layer",
    metadata: {
      driver: "GeoJSON",
      geometryType: "Polygon",
      featureCount: 10,
      crsCode: "EPSG:4326",
      crsUnit: "degree",
      bbox: [116, 39, 117, 40],
      fields: [
        { name: "name", type: "String" },
        { name: "zone", type: "String" },
        { name: "value", type: "Integer" },
      ],
      ...meta,
    },
    ...overrides,
  };
}

function makeScope(handles: DatasetHandle[], overrides: Partial<SessionScope> = {}): { scope: SessionScope; guard: ScopeGuard } {
  const scope = createSessionScope({
    sessionId: "test-session",
    activeInputs: handles,
    allowedOutputDir: path.join(root, "exports"),
    sessionTempDir: path.join(root, "session-temp"),
    authorizedConnections: {
      "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] },
      "pg-rw": { mode: "read_write", allowedSchemas: ["public", "gis_work"] },
    },
  });
  return { scope: { ...scope, ...overrides }, guard: new ScopeGuard(scope) };
}

describe("ScopeGuard input whitelist and companion expansion", () => {
  it("resolves active and temporary handles and rejects unknown handles", () => {
    const l1 = makeHandle("L1");
    const { guard } = makeScope([l1]);
    expect(guard.resolveHandle("L1").handleId).toBe("L1");
    expect(() => guard.resolveHandle("L9")).toThrow(ScopeViolationError);
    expect(() => guard.resolveHandle("../etc/passwd")).toThrow(/Unknown dataset handle/);
    const tempId = guard.nextTempHandleId();
    expect(tempId).toBe("T1");
    const tempPath = guard.resolveTempPath("T1_clip.gpkg");
    guard.registerTempLayer({
      ...l1,
      handleId: tempId,
      kind: "temp_layer",
      displayName: "T1_clip.gpkg",
      resolvedPath: tempPath,
    });
    expect(guard.resolveHandle("T1").resolvedPath).toBe(tempPath);
    expect(guard.nextTempHandleId()).toBe("T2");
  });

  it("expands Shapefile/TAB/GeoPackage companion files for reads and rejects unrelated paths", () => {
    const shpDir = path.join(root, "shp");
    mkdirSync(shpDir, { recursive: true });
    const shp = path.join(shpDir, "roads.shp");
    for (const name of ["roads.shp", "roads.dbf", "roads.shx", "roads.prj", "roads.cpg", "roads.qix", "other.dbf"]) {
      writeFileSync(path.join(shpDir, name), "");
    }
    const companions = companionPathsFor(shp);
    expect(companions.sort()).toEqual(
      [path.join(shpDir, "roads.cpg"), path.join(shpDir, "roads.dbf"), path.join(shpDir, "roads.prj"), path.join(shpDir, "roads.qix"), path.join(shpDir, "roads.shx")].sort(),
    );
    const handle = makeHandle("L1", {
      resolvedPath: shp,
      companionPaths: companions,
      displayName: "roads.shp",
    });
    const { guard } = makeScope([handle]);
    expect(guard.assertReadableInputPath(path.join(shpDir, "roads.dbf"))).toBe(path.join(shpDir, "roads.dbf"));
    expect(() => guard.assertReadableInputPath(path.join(shpDir, "other.dbf"))).toThrow(ScopeViolationError);
    expect(() => guard.assertReadableInputPath(path.join(shpDir, "..", "outside.shp"))).toThrow(ScopeViolationError);

    const tabDir = path.join(root, "tab");
    mkdirSync(tabDir, { recursive: true });
    for (const name of ["region.tab", "region.dat", "region.map", "region.id", "region.ind"]) {
      writeFileSync(path.join(tabDir, name), "");
    }
    expect(companionPathsFor(path.join(tabDir, "region.tab"))).toHaveLength(4);

    const gpkgDir = path.join(root, "gpkg");
    mkdirSync(gpkgDir, { recursive: true });
    for (const name of ["data.gpkg", "data.gpkg-wal", "data.gpkg-shm"]) {
      writeFileSync(path.join(gpkgDir, name), "");
    }
    expect(companionPathsFor(path.join(gpkgDir, "data.gpkg"))).toHaveLength(2);
    expect(existsSync(path.join(gpkgDir, "data.gpkg-wal"))).toBe(true);
  });
});

describe("ScopeGuard output sandbox", () => {
  it("blocks path traversal and absolute output paths outside the sandbox", () => {
    const { guard } = makeScope([makeHandle("L1")]);
    const inside = guard.resolveExportPath("result.gpkg");
    expect(inside.startsWith(path.join(root, "exports"))).toBe(true);
    expect(() => guard.resolveExportPath("../escape.gpkg")).toThrow(ScopeViolationError);
    expect(() => guard.resolveExportPath("nested/../../escape.gpkg")).toThrow(/sandbox/);
    expect(() => guard.resolveExportPath(path.join(os.tmpdir(), "dbstudio-outside.gpkg"))).toThrow(/sandbox/);
    expect(() => guard.resolveExportPath("bad\u0000name.gpkg")).toThrow(ScopeViolationError);

    const temp = guard.resolveTempPath("T1_clip.gpkg");
    expect(temp.startsWith(path.join(root, "session-temp"))).toBe(true);
    expect(() => guard.resolveTempPath("../escape.gpkg")).toThrow(/sandbox/);
    expect(() => guard.resolveTempPath(path.join(root, "absolute.gpkg"))).toThrow(ScopeViolationError);
    expect(() => guard.registerTempLayer(makeHandle("T2", {
      kind: "temp_layer",
      resolvedPath: path.join(root, "exports", "outside-temp.gpkg"),
    }))).toThrow(ScopeViolationError);
  });

  it("auto-suffixes existing outputs unless overwrite is explicitly enabled", () => {
    const { guard } = makeScope([makeHandle("L1")]);
    const first = guard.resolveExportPath("roads.gpkg");
    writeFileSync(first, "existing");
    expect(guard.resolveExportPath("roads.gpkg")).toBe(path.join(root, "exports", "roads_1.gpkg"));
    expect(() => guard.resolveExportPath("roads.gpkg", { uniqueIfExists: false })).toThrow(/overwrite is disabled/);
    expect(guard.resolveExportPath("roads.gpkg", { allowOverwrite: true })).toBe(first);
  });

  it("rejects symlink escape from an allowed output directory", () => {
    const { guard } = makeScope([makeHandle("L1")]);
    const outside = path.join(root, "outside-dir");
    mkdirSync(outside, { recursive: true });
    const link = path.join(root, "exports", "link-out");
    try {
      symlinkSync(outside, link, process.platform === "win32" ? "junction" : "dir");
    } catch {
      return; // Symlink privileges are unavailable on this host.
    }
    expect(() => guard.resolveExportPath("link-out/escape.gpkg")).toThrow(/symbolic link|sandbox/i);
  });

  it("enforces authorized connections, modes and schema allowlists", () => {
    const { guard } = makeScope([makeHandle("L1")]);
    expect(guard.authorizeConnection("pg-rw", "read_write", "gis_work").mode).toBe("read_write");
    expect(() => guard.authorizeConnection("pg-rw", "read_write", "secret_schema")).toThrow(/schema/);
    expect(() => guard.authorizeConnection("pg-ro", "read_write", "gis")).toThrow(/read-only/);
    expect(() => guard.authorizeConnection("unknown", "read_only")).toThrow(/not authorized/);
    expect(() => guard.authorizeConnection("postgres://user:pass@host/db", "read_only")).toThrow(/not authorized/);
  });

  it("redacts secrets in arguments and log text", () => {
    const { guard } = makeScope([makeHandle("L1")]);
    const redacted = guard.redactArgs({
      password: "p@ss",
      connectionString: "postgres://u:p@h/db",
      nested: { apiKey: "sk-1234567890abcdef", note: "password=secret token=abc" },
    }) as Record<string, unknown>;
    expect(redacted.password).toBe("[redacted]");
    expect(redacted.connectionString).toBe("[redacted]");
    const nested = redacted.nested as Record<string, unknown>;
    expect(nested.apiKey).toBe("[redacted]");
    expect(String(nested.note)).not.toContain("secret");
    expect(String(nested.note)).not.toContain("token=abc");
    expect(guard.sanitizeLogText("postgresql://alice:hunter2@host/db Bearer xyz12345 sk-abcdefghijk")).not.toMatch(/hunter2|xyz12345|sk-abcdefghijk/);
  });
});

describe("Dataset handle metadata and scope context", () => {
  it("builds handles from inspect metadata with CRS unit and fields", () => {
    const handle = datasetHandleFromInfo("L1", "local_file", path.join(root, "polys.geojson"), {
      path: path.join(root, "polys.geojson"),
      format: "GeoJSON",
      driver: "GeoJSON",
      layers: [{
        name: "polys",
        geometryType: "Polygon",
        crs: "EPSG:4326",
        featureCount: 2,
        extent: { minX: 116, minY: 39, maxX: 118, maxY: 40 },
        fields: [{ name: "name", type: "String" }, { name: "value", type: "Integer", width: 10 }],
      }],
      encoding: { detectedEncoding: "UTF-8" } as never,
    });
    expect(handle).toMatchObject({
      handleId: "L1",
      kind: "local_file",
      displayName: "polys.geojson",
      layerName: "polys",
      resolvedPath: path.resolve(root, "polys.geojson"),
    });
    expect(handle.metadata).toMatchObject({
      driver: "GeoJSON",
      geometryType: "Polygon",
      featureCount: 2,
      crsCode: "EPSG:4326",
      crsUnit: "degree",
      bbox: [116, 39, 118, 40],
      encoding: "UTF-8",
    });
    expect(handle.metadata.fields).toEqual([{ name: "name", type: "String" }, { name: "value", type: "Integer", width: 10 }]);
  });

  it("builds a model-safe scope summary/context without local paths or credentials", () => {
    const handle = makeHandle("L1");
    const { scope } = makeScope([handle]);
    const summary = buildScopeSummary(scope);
    expect(summary.activeInputs).toHaveLength(1);
    expect(summary.activeInputs[0]).not.toHaveProperty("resolvedPath");
    const context = buildScopeContext(summary);
    expect(context).toContain("L1");
    expect(context).toContain("EPSG:4326");
    expect(context).toContain("pg-rw");
    expect(context).not.toContain(root);
    expect(context).not.toMatch(/password\s*=/i);
  });

  it("computes a default allowed output sibling directory", () => {
    expect(defaultAllowedOutputDir([path.join(root, "roads.shp")])).toBe(path.join(root, "roads-export"));
    expect(defaultAllowedOutputDir([])).toContain("dbstudio-gis-exports");
  });
});

describe("Domain guardrails", () => {
  it("plans deterministic reprojection for degree-based buffer/metrics/nearest operations", () => {
    const { scope } = makeScope([makeHandle("L1"), makeHandle("L2", {}, { bbox: [117, 39, 118, 40] })]);
    const buffer = evaluateGuardrails({ toolName: "gis_buffer", args: { sourceHandle: "L1", distanceMeters: 500 }, scope });
    expect(buffer.reprojections).toHaveLength(1);
    expect(buffer.reprojections[0]).toMatchObject({ handleId: "L1", targetCrs: "EPSG:4527" });
    expect(buffer.warnings.join(" ")).toContain("EPSG:4527");
    const calc = evaluateGuardrails({ toolName: "gis_calc_geometry", args: { sourceHandle: "L1", metrics: ["area_m2"] }, scope });
    expect(calc.reprojections[0]?.targetCrs).toBe("EPSG:4527");
    const nearest = evaluateGuardrails({ toolName: "gis_nearest_neighbor", args: { targetHandle: "L1", nearHandle: "L2" }, scope });
    expect(nearest.reprojections.map((item) => item.handleId).sort()).toEqual(["L1", "L2"]);
    const dwithin = evaluateGuardrails({
      toolName: "gis_spatial_join",
      args: { targetHandle: "L1", joinHandle: "L2", predicate: "dwithin", distanceMeters: 100 },
      scope,
    });
    expect(dwithin.reprojections.map((item) => item.handleId).sort()).toEqual(["L1", "L2"]);
  });

  it("plans reprojection for multi-layer CRS mismatches and raises ambiguity for missing CRS", () => {
    const { scope } = makeScope([
      makeHandle("L1"),
      makeHandle("L2", {}, { crsCode: "EPSG:4490", crsUnit: "degree" }),
      makeHandle("L3", {}, { crsCode: null, crsUnit: "unknown" }),
    ]);
    const clip = evaluateGuardrails({
      toolName: "gis_clip",
      args: { inputHandle: "L1", maskHandle: "L2" },
      scope,
    });
    expect(clip.reprojections.map((item) => item.handleId)).toEqual(["L2"]);
    expect(clip.reprojections[0]?.targetCrs).toBe("EPSG:4326");
    expect(clip.warnings.join(" ")).toContain("CRS 不一致");
    const missing = evaluateGuardrails({
      toolName: "gis_clip",
      args: { inputHandle: "L1", maskHandle: "L3" },
      scope,
    });
    expect(missing.ambiguities[0]?.id).toBe("missing_crs_L3");
    expect(missing.ambiguities[0]?.options.some((option) => option.id === "specify_source_crs")).toBe(true);
    const metricMissing = evaluateGuardrails({ toolName: "gis_buffer", args: { sourceHandle: "L3", distanceMeters: 10 }, scope });
    expect(metricMissing.ambiguities.some((item) => item.id === "missing_crs_L3")).toBe(true);
  });

  it("blocks raster handles on vector-only tools while allowing local raster analysis tools", () => {
    const raster = makeHandle("L1", { displayName: "dem.tif" }, {
      driver: "GeoTIFF",
      geometryType: "Raster",
      featureCount: 0,
      fields: [],
      raster: { width: 10, height: 10, bandCount: 1, bands: [], pixelSize: [100, -100] },
    });
    const vector = makeHandle("L2");
    const { scope } = makeScope([raster, vector]);

    const blocked = evaluateGuardrails({
      toolName: "gis_intersect",
      args: { leftHandle: "L2", rightHandle: "L1" },
      scope,
    });
    expect(blocked.blockedReason ?? "").toContain("gis_raster");

    const allowed = evaluateGuardrails({
      toolName: "gis_raster_terrain",
      args: { sourceHandle: "L1", mode: "slope" },
      scope,
    });
    expect(allowed.blockedReason).toBeUndefined();

    const clipAllowed = evaluateGuardrails({
      toolName: "gis_clip",
      args: { inputHandle: "L1", maskHandle: "L2" },
      scope,
    });
    expect(clipAllowed.blockedReason).toBeUndefined();
  });

  it("requires projected CRS for metric grid and points-along-lines tools", () => {
    const { scope } = makeScope([makeHandle("L1")]);
    const points = evaluateGuardrails({
      toolName: "gis_points_along_lines",
      args: { sourceHandle: "L1", intervalMeters: 1000 },
      scope,
    });
    expect(points.reprojections.map((item) => item.handleId)).toEqual(["L1"]);
    expect(points.reprojections[0]?.targetCrs).toBe("EPSG:4527");
    const grid = evaluateGuardrails({
      toolName: "gis_create_grid",
      args: { sourceHandle: "L1", cellSizeMeters: 1000 },
      scope,
    });
    expect(grid.reprojections.map((item) => item.handleId)).toEqual(["L1"]);
  });

  it("flags invalid geometry before overlays and provides recommended repair option", () => {
    const { scope } = makeScope([makeHandle("L1"), makeHandle("L2")]);
    const result = evaluateGuardrails({
      toolName: "gis_intersect",
      args: { leftHandle: "L1", rightHandle: "L2" },
      scope,
      geometryIssues: { L1: 0, L2: 3 },
    });
    expect(result.topologyIssues).toEqual([{ handleId: "L2", issueCount: 3 }]);
    expect(result.warnings.join(" ")).toContain("L2(3 处)");
    const options = topologyCheckpointOptions();
    expect(options.find((option) => option.id === "fix_geometry")?.recommended).toBe(true);
    expect(options.some((option) => option.id === "export_invalid")).toBe(true);
  });

  it("predicts format conversion warnings for Shapefile/TAB/KML exports", () => {
    const longName = makeHandle("L1", {}, {
      fields: [{ name: "a_very_long_field_name", type: "String" }],
    });
    const warnings = previewFormatGuardrailWarnings("out.shp", "shp", [longName]);
    expect(warnings.join(" ")).toContain("10 characters");
    expect(warnings.join(" ")).toContain("GeoPackage");
    expect(previewFormatGuardrailWarnings("out.gpkg", "gpkg", [longName])).toEqual([]);
    const kml = previewFormatGuardrailWarnings("out.kml", "kml", [longName]);
    expect(kml.join(" ")).toContain("EPSG:4326");
  });

  it("substitutes exact handle IDs without touching unrelated text", () => {
    expect(substituteHandles(
      { sourceHandle: "L1", list: ["L2", "L1"], outputFilename: "L1_copy.gpkg" },
      { L1: "T1" },
    )).toEqual({ sourceHandle: "T1", list: ["L2", "T1"], outputFilename: "L1_copy.gpkg" });
  });
});

describe("Context trimming and geometry stripping", () => {
  it("summarizes GeoJSON/WKT geometry without coordinates", () => {
    expect(summarizeGeometry({
      type: "Polygon",
      coordinates: [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]],
    })).toBe("Polygon(5 vertices)");
    expect(summarizeGeometry("LINESTRING (0 0, 1 1, 2 2)")).toBe("LINESTRING(3 vertices)");
    expect(summarizeGeometry(null)).toBe("null");
  });

  it("strips geometry and secrets from tool output and caps preview rows", () => {
    const sanitized = sanitizeValueForModel({
      rows: [
        { name: "A", geom: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 39]]] } },
        { name: "B", geometry: "POLYGON ((116 39, 117 39, 117 40, 116 39))" },
      ],
      apiKey: "sk-secret123456",
      longText: "x".repeat(3_000),
    }, { maxStringLength: 100 }) as Record<string, unknown>;
    expect(sanitized.apiKey).toBe("[redacted]");
    expect(String(sanitized.longText).length).toBeLessThan(140);
    const rows = sanitized.rows as Array<Record<string, unknown>>;
    expect(rows[0]!.geom).toBe("Polygon(4 vertices)");
    expect(rows[1]!.geometry).toBe("POLYGON(4 vertices)");
    expect(JSON.stringify(sanitized)).not.toContain("116");

    const preview = sanitizePreviewForModel({
      layer: "roads",
      featureCount: 100,
      fields: [{ name: "name", type: "String" }],
      rows: Array.from({ length: 30 }, (_, index) => ({ name: `row-${index}`, geometry: "POINT (116 39)" })),
      features: Array.from({ length: 10 }, () => ({ geometry: { type: "Point", coordinates: [116, 39] } })),
      warnings: ["warn"],
      requiresUserChoice: false,
    }, 5) as Record<string, unknown>;
    expect((preview.rows as unknown[]).length).toBe(5);
    expect(preview.geometryFeatures).toEqual(["Point(1 vertices)", "Point(1 vertices)", "Point(1 vertices)"]);
    expect(JSON.stringify(preview)).not.toContain("116");
  });

  it("compacts tool results older than 6 rounds while keeping handle/CRS/warnings", () => {
    const messages: AgentToolMessage[] = [{ role: "system", content: "sys" }, { role: "user", content: "do work" }];
    for (let round = 1; round <= 8; round += 1) {
      const callId = `call-${round}`;
      messages.push({
        role: "assistant",
        content: null,
        tool_calls: [{ id: callId, type: "function", function: { name: "gis_inspect", arguments: "{}" } }],
      });
      messages.push({
        role: "tool",
        tool_call_id: callId,
        content: JSON.stringify({
          handleId: `L${round}`,
          crs: "EPSG:4326",
          warnings: [`warn-${round}`],
          rows: Array.from({ length: 50 }, () => ({ long: "x".repeat(500) })),
          featureCount: 1000 + round,
        }),
      });
    }
    const trimmed = trimToolHistory(messages, 6);
    const toolMessages = trimmed.filter((message): message is Extract<AgentToolMessage, { role: "tool" }> => message.role === "tool");
    expect(toolMessages).toHaveLength(8);
    const first = toolMessages[0]!.content;
    expect(first).toMatch(/^\[compacted round 1\]/);
    expect(first.length).toBeLessThan(900);
    expect(first).toContain("L1");
    expect(first).toContain("EPSG:4326");
    expect(first).toContain("warn-1");
    expect(toolMessages[7]!.content.length).toBeGreaterThan(1_000);
    expect(trimmed[0]).toEqual(messages[0]);
  });
});
