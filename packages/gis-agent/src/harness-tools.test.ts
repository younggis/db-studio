import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { GdalService } from "@db-studio/gis";
import { createGisToolRegistry, type GisToolRuntime } from "./tools.js";
import { ScopeGuard, createSessionScope, datasetHandleFromInfo } from "./scope.js";
import { computeGeoJsonMetrics } from "./tools/descriptors-harness.js";
import { rewriteSpatialSqlHandleReferences, validateSafeSpatialSql } from "./spatial-sql.js";
import { buildAutoStyle, buildPrintJobSpec } from "./cartography.js";
import { buildSpatialManifest } from "./harness.js";

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-harness-tools-test-"));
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

const parcels = {
  type: "FeatureCollection",
  features: [
    {
      type: "Feature",
      properties: { id: 1, name: "A", score: 90, kind: "residential" },
      geometry: { type: "Polygon", coordinates: [[[104.0, 30.6], [104.2, 30.6], [104.2, 30.8], [104.0, 30.8], [104.0, 30.6]]] },
    },
    {
      type: "Feature",
      properties: { id: 2, name: "B", score: 55, kind: "commercial" },
      geometry: { type: "Polygon", coordinates: [[[104.4, 30.6], [104.8, 30.6], [104.8, 30.7], [104.4, 30.7], [104.4, 30.6]]] },
    },
    {
      type: "Feature",
      properties: { id: 3, name: "C", score: 20, kind: "residential" },
      geometry: { type: "Polygon", coordinates: [[[105.0, 30.6], [105.1, 30.6], [105.1, 30.62], [105.0, 30.62], [105.0, 30.6]]] },
    },
    {
      type: "Feature",
      properties: { id: 4, name: "D", score: 75, kind: "commercial" },
      geometry: {
        type: "Polygon",
        coordinates: [
          [[105.6, 30.6], [106.0, 30.6], [106.0, 30.8], [105.6, 30.8], [105.6, 30.6]],
          [[105.7, 30.65], [105.9, 30.65], [105.9, 30.75], [105.7, 30.75], [105.7, 30.65]],
        ],
      },
    },
  ],
};

function makeRuntime(activeInputs: Awaited<ReturnType<typeof makeHandles>>["handles"]) {
  const scope = createSessionScope({
    sessionId: "harness-tools",
    sessionTempDir: path.join(root, "temp"),
    allowedOutputDir: path.join(root, "exports"),
    activeInputs,
  });
  const ctx: GisToolRuntime = {
    scope,
    guard: new ScopeGuard(scope),
    gdal: new GdalService(realGdalEnv),
    analysis: {} as never,
  };
  return ctx;
}

async function makeHandles() {
  const gdal = new GdalService(realGdalEnv);
  const dir = path.join(root, "fixtures");
  await import("node:fs/promises").then((fs) => fs.mkdir(dir, { recursive: true }));
  const geojsonPath = path.join(dir, "parcels.geojson");
  writeFileSync(geojsonPath, JSON.stringify(parcels));
  const info = await gdal.inspect(geojsonPath);
  const handle = datasetHandleFromInfo("L1", "local_file", geojsonPath, info);
  return { handles: [handle] };
}

describe("spatial SQL handle mapping (pure)", () => {
  it("rewrites bare and quoted handle ids, leaving string literals intact", () => {
    const rewritten = rewriteSpatialSqlHandleReferences(
      `SELECT l1.id, 'L1' AS tag, "L1".score FROM L1 WHERE L1.kind <> 'L1'`,
      { L1: 'parcels "2024"' },
    );
    expect(rewritten).toBe(
      `SELECT "parcels ""2024""".id, 'L1' AS tag, "parcels ""2024""".score FROM "parcels ""2024""" WHERE "parcels ""2024""".kind <> 'L1'`,
    );
  });

  it("still blocks DDL/DML after rewrite", () => {
    expect(() => validateSafeSpatialSql("SELECT * FROM L1; DROP TABLE L1", false, ["L1"])).toThrow(/分号/);
  });
});

describe("Tier 3 micro-op geometry metrics (pure)", () => {
  it("subtracts holes from polygons and handles multipart / multiline geometries", () => {
    const donut = computeGeoJsonMetrics({
      type: "Polygon",
      coordinates: [
        [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]],
        [[3, 3], [5, 3], [5, 5], [3, 5], [3, 3]],
      ],
    });
    expect(donut.area).toBeCloseTo(96);
    expect(donut.perimeter).toBeCloseTo(48);
    expect(donut.vertexCount).toBe(10);

    const multi = computeGeoJsonMetrics({
      type: "MultiPolygon",
      coordinates: [
        [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]], [[2, 2], [4, 2], [4, 4], [2, 4], [2, 2]]],
        [[[100, 0], [104, 0], [104, 4], [100, 4], [100, 0]]],
      ],
    });
    expect(multi.area).toBeCloseTo(96 + 16);
    expect(multi.vertexCount).toBe(15);

    const lines = computeGeoJsonMetrics({ type: "MultiLineString", coordinates: [[[0, 0], [3, 4]], [[0, 0], [0, 2], [2, 2]]] });
    expect(lines.length).toBeCloseTo(5 + 4);
    expect(lines.vertexCount).toBe(5);

    const points = computeGeoJsonMetrics({ type: "MultiPoint", coordinates: [[0, 0], [1, 1], [2, 2]] });
    expect(points.vertexCount).toBe(3);
  });
});

describe.skipIf(!realGdalBin)("Spatial Harness Tier 2/3 + cartography tool execution (real GDAL)", () => {
  it("executes gis_spatial_sql with handle ids, chains temp handles, and blocks injection", async () => {
    const { handles } = await makeHandles();
    const ctx = makeRuntime(handles);
    const registry = createGisToolRegistry();

    const first = await registry.execute(
      "gis_spatial_sql",
      { sourceHandle: "L1", sql: "SELECT id, name, score FROM L1 WHERE score > 50 ORDER BY score DESC" },
      ctx,
    );
    expect(first.outputHandle).toBe("T1");
    expect(first.data.featureCount).toBe(3);
    const t1 = ctx.scope.tempLayers.get("T1")!;
    expect(t1.resolvedPath && existsSync(t1.resolvedPath)).toBe(true);
    expect(t1.resolvedPath!.toLowerCase().endsWith(".gpkg")).toBe(true);
    expect(t1.metadata.featureCount).toBe(3);

    // Chained query on the materialized T* handle by logical handle id.
    const second = await registry.execute(
      "gis_spatial_sql",
      { sourceHandle: "T1", sql: "SELECT * FROM T1 WHERE score >= 75" },
      ctx,
    );
    expect(second.outputHandle).toBe("T2");
    expect(second.data.featureCount).toBe(2);

    await expect(
      registry.execute("gis_spatial_sql", { sourceHandle: "L1", sql: "SELECT * FROM L1; DROP TABLE L1" }, ctx),
    ).rejects.toThrow(/分号|只读/);
    // The blocked SQL must not produce another handle.
    expect(ctx.scope.tempLayers.size).toBe(2);
  }, 300_000);

  it("executes gis_micro_op and materializes new field + filtered features", async () => {
    const { handles } = await makeHandles();
    const ctx = makeRuntime(handles);
    const registry = createGisToolRegistry();
    const spec = {
      name: "阈值打分",
      outputField: "suitability",
      baseValue: 0,
      rules: [{ kind: "threshold_bonus", field: "score", op: "gt", threshold: 60, delta: 100 }],
      clampMin: 0,
      clampMax: 100,
      keepMinValue: 90,
    };
    const result = await registry.execute("gis_micro_op", { sourceHandle: "L1", spec }, ctx);
    expect(result.outputHandle).toBe("T1");
    expect(result.data.keptCount).toBe(2);
    expect(result.data.totalCount).toBe(4);
    const out = ctx.scope.tempLayers.get("T1")!;
    const fc = JSON.parse(readFileSync(out.resolvedPath!, "utf8")) as {
      features: Array<{ properties: Record<string, unknown> }>;
    };
    expect(fc.features).toHaveLength(2);
    for (const feature of fc.features) expect(feature.properties.suitability).toBe(100);
  }, 300_000);

  it("builds auto styles and PrintJobSpec preview / high-res export payloads", async () => {
    const { handles } = await makeHandles();
    const ctx = makeRuntime(handles);
    const registry = createGisToolRegistry();
    const manifest = buildSpatialManifest(handles[0]!);

    const style = buildAutoStyle(manifest, "score", "suitability");
    expect(style.method).toBe("quantile");
    expect(style.fieldName).toBe("score");
    const spec = buildPrintJobSpec({
      title: "t", bbox: manifest.bbox!, styles: [style], dpi: 300, outputPath: "/tmp/x.png",
    });
    expect(spec.layout).toMatchObject({ showLegend: true, showScaleBar: true, showNorthArrow: true });
    expect(spec.page.dpi).toBe(300);

    const styled = await registry.execute("gis_map_auto_style", { sourceHandle: "L1", fieldName: "score", ramp: "suitability" }, ctx);
    expect((styled.data.style as { fieldName: string }).fieldName).toBe("score");

    const preview = await registry.execute("gis_map_render_preview", { sourceHandles: ["L1"], title: "预览", basemap: "none" }, ctx);
    const previewSpec = preview.data.printJobSpec as { page: { dpi: number }; layers: unknown[] };
    expect(previewSpec.page.dpi).toBe(96);
    expect(previewSpec.layers).toHaveLength(1);
    expect(preview.warnings.join(" ")).toContain("PrintJobSpec");
    expect(existsSync(String(preview.data.specPath))).toBe(true);
    expect(preview.data.rendered).toBe(false);

    const highres = await registry.execute(
      "gis_map_export_highres",
      { sourceHandles: ["L1"], title: "高清", outputFilename: "thematic.png", basemap: "none", dpi: 300 },
      ctx,
    );
    const highSpec = highres.data.printJobSpec as { page: { dpi: number }; output: { path: string } };
    expect(highSpec.page.dpi).toBe(300);
    expect(highSpec.output.path.endsWith("thematic.png")).toBe(true);
    expect(existsSync(String(highres.data.specPath))).toBe(true);
    expect(highres.warnings.join(" ")).toContain("Rust 原生");
    expect(registry.get("gis_map_export_highres")!.risk).toBe("L3");
  }, 300_000);
});
