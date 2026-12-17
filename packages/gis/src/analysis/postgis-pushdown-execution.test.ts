import { existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import {
  GdalService,
  PostgisPushdownError,
  SpatialAnalysisService,
  compilePostgisOperation,
  type PostgisQueryExecutor,
  type PostgisPushdownTableRef,
} from "../index.js";
import { SqlSafetyError } from "./sql.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-postgis-pushdown-test-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

const roads: PostgisPushdownTableRef = {
  schema: "gis",
  table: "roads",
  geometryColumn: "geom",
  fields: ["name", "kind", "lanes"],
};
const districts: PostgisPushdownTableRef = {
  schema: "gis",
  table: "districts",
  geometryColumn: "geom",
  fields: ["district", "code"],
};

describe("PostGIS SQL compiler", () => {
  it("compiles clip/intersect/difference/union using native PostGIS functions and quoted identifiers", () => {
    const clip = compilePostgisOperation("clip", [roads, districts], {});
    expect(clip.sql).toContain('"gis"."roads" a');
    expect(clip.sql).toContain('"gis"."districts"');
    expect(clip.sql).toContain("ST_Union");
    expect(clip.sql).toContain("ST_Intersection");
    expect(clip.sql).toContain("ST_Intersects");
    expect(clip.sql).toContain("ST_IsEmpty");
    expect(clip.columns.filter((column) => column.geometry).map((column) => column.name)).toEqual(["geom"]);
    expect(clip.columns.filter((column) => !column.geometry).map((column) => column.name)).toEqual(["name", "kind", "lanes"]);

    const intersect = compilePostgisOperation("intersect", [roads, districts], {
      keepFields: ["name", "district"],
      joinFieldPrefix: "d_",
    });
    expect(intersect.sql).toContain("ST_Intersection(a.\"geom\", b.\"geom\")");
    expect(intersect.columns.map((column) => column.name)).toEqual(["name", "d_district", "geom"]);

    const difference = compilePostgisOperation("difference", [roads, districts], {});
    expect(difference.sql).toContain("ST_Difference");
    expect(difference.sql).toContain("NOT ST_IsEmpty");

    const union = compilePostgisOperation("union", [roads, districts], {});
    expect(union.sql).toContain("UNION ALL");
    expect(union.sql).toContain("ST_Union(geom)");
    expect(union.geometryColumn).toBe("geom");
  });

  it("compiles dissolve, buffer, centroid, convex hull and geometry metrics", () => {
    const dissolve = compilePostgisOperation("dissolve", [roads], {
      groupByFields: ["kind"],
      aggregations: [{ op: "count", alias: "parts" }, { op: "sum", field: "lanes", alias: "total_lanes" }],
    });
    expect(dissolve.sql).toContain("ST_UnaryUnion(ST_Collect(");
    expect(dissolve.sql).toContain("COUNT(*) AS \"parts\"");
    expect(dissolve.sql).toContain("SUM(\"lanes\") AS \"total_lanes\"");
    expect(dissolve.sql).toContain('GROUP BY "kind"');

    const buffer = compilePostgisOperation("buffer", [roads], { distanceMeters: 1000, quadSegs: 8 });
    expect(buffer.sql).toContain('ST_Buffer(s."geom", 1000, 8) AS "geom"');

    const dissolveBuffer = compilePostgisOperation("buffer", [roads], { distanceMeters: 500, dissolve: true });
    expect(dissolveBuffer.sql).toContain("ST_UnaryUnion(ST_Collect(ST_Buffer(");
    expect(dissolveBuffer.columns.map((column) => column.name)).toContain("geom");

    const centroid = compilePostgisOperation("centroid", [roads], { pointOnSurface: true });
    expect(centroid.sql).toContain("ST_PointOnSurface(s.\"geom\")");
    const centroidDefault = compilePostgisOperation("centroid", [roads], {});
    expect(centroidDefault.sql).toContain("ST_Centroid(s.\"geom\")");

    const hull = compilePostgisOperation("convex_hull", [roads], { groupByField: "kind" });
    expect(hull.sql).toContain("ST_ConvexHull(ST_Collect(");
    expect(hull.sql).toContain('GROUP BY "kind"');

    const metrics = compilePostgisOperation("calc_geometry", [roads], {
      metrics: ["area_m2", "area_km2", "length_m", "perimeter_m"],
      outputFields: { area_km2: "area_sq_km" },
    });
    expect(metrics.sql).toContain("ST_Area(s.\"geom\")");
    expect(metrics.sql).toContain("/ 1000000.0");
    expect(metrics.sql).toContain("ST_Length(s.\"geom\")");
    expect(metrics.sql).toContain("ST_Perimeter(s.\"geom\")");
    expect(metrics.columns.map((column) => column.name)).toEqual(
      expect.arrayContaining(["area_m2", "area_sq_km", "length_m", "perimeter_m", "geom"]),
    );
  });

  it("compiles filters, spatial joins, nearest neighbor, group stats and merged layers", () => {
    const filter = compilePostgisOperation("spatial_filter", [roads, districts], {
      predicate: "dwithin",
      distanceMeters: 50,
    });
    expect(filter.sql).toContain("EXISTS (SELECT 1 FROM \"gis\".\"districts\" b");
    expect(filter.sql).toContain('ST_DWithin(a."geom", b."geom", 50)');
    expect(() => compilePostgisOperation("spatial_filter", [roads, districts], { predicate: "dwithin" }))
      .toThrow(PostgisPushdownError);

    const join = compilePostgisOperation("spatial_join", [roads, districts], {
      predicate: "intersects",
      joinType: "one_to_one",
      joinFieldPrefix: "d_",
    });
    expect(join.sql).toContain("ROW_NUMBER() OVER (PARTITION BY a.ctid ORDER BY b.ctid)");
    expect(join.sql).toContain("__dbstudio_rn = 1");
    expect(join.sql).toContain('"gis"."districts" b');
    expect(join.sql).toContain('AS "d_district"');
    expect(join.columns.map((column) => column.name)).toContain("d_district");

    const joinMany = compilePostgisOperation("spatial_join", [roads, districts], {
      predicate: "within",
      joinType: "one_to_many",
      joinFields: ["district"],
    });
    expect(joinMany.sql).toContain('ST_Within(a."geom", b."geom")');
    expect(joinMany.sql).not.toContain("__dbstudio_rn");

    const nearest = compilePostgisOperation("nearest_neighbor", [roads, districts], {
      k: 3,
      maxDistanceMeters: 500,
      nearFields: ["district"],
    });
    expect(nearest.sql).toContain("CROSS JOIN LATERAL");
    expect(nearest.sql).toContain("<->");
    expect(nearest.sql).toContain("LIMIT 3");
    expect(nearest.sql).toContain('ST_Distance(a."geom", b."geom") <= 500');
    expect(nearest.columns.map((column) => column.name)).toEqual(
      expect.arrayContaining(["name", "near_district", "geom", "distance"]),
    );

    const stats = compilePostgisOperation("group_stats", [roads], {
      groupByFields: ["kind"],
      metrics: [{ op: "count", alias: "cnt" }, { op: "avg", field: "lanes", alias: "avg_lanes" }],
    });
    expect(stats.geometryColumn).toBeNull();
    expect(stats.sql).toContain('GROUP BY "kind"');
    expect(stats.sql).toContain('AVG("lanes") AS "avg_lanes"');

    const merged = compilePostgisOperation("merge_layers", [
      { ...roads, fields: ["name", "kind"] },
      { schema: "gis", table: "roads_2", geometryColumn: "geom", fields: ["name", "kind", "extra"] },
    ], { fieldUnionMode: "union" });
    expect(merged.sql).toContain("UNION ALL");
    expect(merged.sql).toContain('NULL AS "extra"');
    expect(merged.columns.map((column) => column.name)).toEqual(["name", "kind", "extra", "geom"]);
  });

  it("rejects unsafe identifiers, unknown fields and malicious WHERE clauses", () => {
    expect(() => compilePostgisOperation("clip", [{ ...roads, schema: "gis;DROP TABLE x" }, districts], {}))
      .toThrow(PostgisPushdownError);
    expect(() => compilePostgisOperation("buffer", [roads], { distanceMeters: 1, distanceField: "missing" }))
      .toThrow(expect.objectContaining({ code: "UNKNOWN_FIELD" }));
    expect(() => compilePostgisOperation("attribute_filter", [roads], { whereClause: "1=1; DROP TABLE roads" }))
      .toThrow(SqlSafetyError);
    expect(() => compilePostgisOperation("buffer", [roads], {})).toThrow(PostgisPushdownError);
  });
});

describe.skipIf(!gdalAvailable)("SpatialAnalysisService PostGIS pushdown execution", () => {
  function recordingExecutor(
    handler: (sql: string, options?: { signal?: AbortSignal }) => { columns: string[]; rows: Array<Record<string, unknown>> },
  ): { executor: PostgisQueryExecutor; calls: string[]; closed: () => boolean } {
    const calls: string[] = [];
    let closed = false;
    return {
      calls,
      closed: () => closed,
      executor: {
        async query(sql, options) {
          calls.push(sql);
          const result = handler(sql, options);
          return { ...result, rowCount: result.rows.length };
        },
        async close() { closed = true; },
      },
    };
  }

  const polygonGeoJson = JSON.stringify({
    type: "Polygon",
    coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]],
  });

  it("pushes down clip SQL, executes via injected executor, and writes a local GPKG temp output", async () => {
    const calls: string[] = [];
    const progress: number[] = [];
    const logs: string[] = [];
    const gdal = new GdalService(env);
    const analysis = new SpatialAnalysisService({
      gdal,
      onLog: (entry) => logs.push(`${entry.source}:${entry.text}`),
      tempRoot: path.join(root, "workspaces"),
    });
    const executor: PostgisQueryExecutor = {
      async query(sql) {
        calls.push(sql);
        return {
          columns: ["name", "kind", "__dbstudio_geojson", "__dbstudio_srid"],
          rows: [{ name: "A", kind: "primary", __dbstudio_geojson: polygonGeoJson, __dbstudio_srid: 4547 }],
        };
      },
    };
    const outputPath = path.join(root, "out", "clipped.gpkg");
    mkdirSync(path.dirname(outputPath), { recursive: true });
    const result = await analysis.executePostgisPushdown({
      operation: "clip",
      inputs: [roads, districts],
      args: {},
      output: { kind: "local_file", outputPath, layerName: "clipped" },
      executor,
      onProgress: (percent) => progress.push(percent),
      crsCode: "EPSG:4547",
    });
    expect(result.pushdown).toBe(true);
    expect(result.outputPath).toBe(path.resolve(outputPath));
    expect(result.featureCount).toBe(1);
    expect(result.crs).toBe("EPSG:4547");
    expect(result.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["name", "kind"]));
    expect(existsSync(outputPath)).toBe(true);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toContain("ST_Intersection");
    expect(calls[0]).toContain("ST_AsGeoJSON");
    expect(calls[0]).toContain('"gis"."roads"');
    expect(calls[0]).toContain('"gis"."districts"');
    expect(calls[0]).toContain("ST_SRID");
    expect(logs.some((line) => line.startsWith("sql:") && line.includes("ST_Intersection"))).toBe(true);
    expect(logs.some((line) => line.includes("[PostgreSQL/PostGIS]"))).toBe(true);
    expect(progress).toContain(100);
  }, 60_000);

  it("materializes temp_table output with CREATE TABLE AS analysis SQL", async () => {
    const recorder = recordingExecutor(() => ({ columns: [], rows: [] }));
    const analysis = new SpatialAnalysisService({ env });
    const result = await analysis.executePostgisPushdown({
      operation: "buffer",
      inputs: [roads],
      args: { distanceMeters: 1000 },
      output: { kind: "temp_table", schema: "gis_work", tableName: "roads_buf" },
      executor: recorder.executor,
      crsCode: "EPSG:4547",
    });
    expect(result.tempTable).toEqual({ schema: "gis_work", table: "roads_buf" });
    expect(recorder.calls).toHaveLength(1);
    expect(recorder.calls[0]).toMatch(/^CREATE TABLE "gis_work"\."roads_buf" AS SELECT /);
    expect(recorder.calls[0]).toContain('ST_Buffer(s."geom", 1000, 8)');
    expect(result.outputPath).toBeUndefined();
  });

  it("returns group stats rows directly without geometry wrapping and supports CSV output", async () => {
    const recorder = recordingExecutor(() => ({
      columns: ["kind", "cnt"],
      rows: [{ kind: "primary", cnt: 2 }, { kind: "secondary", cnt: 1 }],
    }));
    const analysis = new SpatialAnalysisService({ env });
    const rows = await analysis.executePostgisPushdown({
      operation: "group_stats",
      inputs: [roads],
      args: { groupByFields: ["kind"], metrics: [{ op: "count", alias: "cnt" }] },
      output: { kind: "local_file", outputPath: path.join(root, "unused.json") },
      executor: recorder.executor,
    });
    expect(rows.rows).toEqual([{ kind: "primary", cnt: 2 }, { kind: "secondary", cnt: 1 }]);
    expect(rows.columns).toEqual(["kind", "cnt"]);
    expect(rows.featureCount).toBe(2);
    expect(recorder.calls[0]).toContain('SELECT "kind", COUNT(*) AS "cnt"');
    expect(recorder.calls[0]).not.toContain("ST_AsGeoJSON");

    const csvPath = path.join(root, "out", "stats.csv");
    const csv = await analysis.executePostgisPushdown({
      operation: "group_stats",
      inputs: [roads],
      args: { groupByFields: ["kind"], metrics: [{ op: "count", alias: "cnt" }] },
      output: { kind: "local_file", outputPath: csvPath },
      executor: recorder.executor,
    });
    expect(csv.outputPath).toBe(path.resolve(csvPath));
    expect(csv.rows).toHaveLength(2);
  });

  it("requires an injected executor and honours pre-aborted signals", async () => {
    const analysis = new SpatialAnalysisService({ env });
    await expect(analysis.executePostgisPushdown({
      operation: "clip",
      inputs: [roads, districts],
      args: {},
      output: { kind: "local_file", outputPath: path.join(root, "x.gpkg") },
      executor: null as never,
    })).rejects.toMatchObject({ code: "EXECUTOR_REQUIRED" });
    const controller = new AbortController();
    controller.abort();
    const recorder = recordingExecutor(() => ({ columns: [], rows: [] }));
    await expect(analysis.executePostgisPushdown({
      operation: "clip",
      inputs: [roads, districts],
      args: {},
      output: { kind: "local_file", outputPath: path.join(root, "x.gpkg") },
      executor: recorder.executor,
      signal: controller.signal,
    })).rejects.toThrow();
    expect(recorder.calls).toHaveLength(0);
  });
});
