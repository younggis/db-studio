import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  AnalysisError,
  AnalysisUnsupportedError,
  GdalService,
  SpatialAnalysisService,
  sanitizeGdalLogText,
} from "../index.js";
import { recommendProjectedCrs } from "./crs.js";
import { PostgisSqlBuilder } from "./postgis-pushdown.js";
import { SqlSafetyError, buildPostgisNearestSql, buildSpatialJoinSql, quoteSqlIdentifier, validateWhereClause } from "./sql.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };
const polygons = {
  type: "FeatureCollection",
  features: [
    {
      type: "Feature",
      properties: { name: "A", zone: "north", value: 10 },
      geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
    },
    {
      type: "Feature",
      properties: { name: "B", zone: "south", value: 20 },
      geometry: { type: "Polygon", coordinates: [[[117, 39], [118, 39], [118, 40], [117, 40], [117, 39]]] },
    },
  ],
};
const points = {
  type: "FeatureCollection",
  features: [
    { type: "Feature", properties: { pid: 10 }, geometry: { type: "Point", coordinates: [116.2, 39.5] } },
    { type: "Feature", properties: { pid: 11 }, geometry: { type: "Point", coordinates: [116.8, 39.5] } },
    { type: "Feature", properties: { pid: 12 }, geometry: { type: "Point", coordinates: [117.5, 39.5] } },
  ],
};
const mask = {
  type: "FeatureCollection",
  features: [
    {
      type: "Feature",
      properties: { maskId: 1 },
      geometry: { type: "Polygon", coordinates: [[[116.5, 39], [117.5, 39], [117.5, 40], [116.5, 40], [116.5, 39]]] },
    },
  ],
};

describe("analysis SQL safety and PostGIS builders", () => {
  it("rejects stacked statements, comments, DDL and subqueries in WHERE clauses", () => {
    expect(validateWhereClause("name = 'A' AND \"zone\" IN ('north')")).toBe("name = 'A' AND \"zone\" IN ('north')");
    expect(() => validateWhereClause("name = 'A'; DROP TABLE roads")).toThrow(SqlSafetyError);
    expect(() => validateWhereClause("name = 'A' -- comment")).toThrow(SqlSafetyError);
    expect(() => validateWhereClause("EXISTS (SELECT 1 FROM sqlite_master)")).toThrow(SqlSafetyError);
    expect(() => validateWhereClause("1 = 1 OR 1 = 1; DELETE FROM x")).toThrow(SqlSafetyError);
    expect(() => validateWhereClause("name = 'unterminated")).toThrow(SqlSafetyError);
  });

  it("quotes identifiers safely and rejects control characters", () => {
    expect(quoteSqlIdentifier('a"b')).toBe('"a""b"');
    expect(() => quoteSqlIdentifier("bad\nname")).toThrow(SqlSafetyError);
    expect(() => quoteSqlIdentifier("")).toThrow(SqlSafetyError);
  });

  it("builds PostGIS pushdown SQL with schema quoting, <-> KNN and ST_DWithin", () => {
    const clip = PostgisSqlBuilder.clip(
      { schema: "public", table: "roads", fields: ["name", "kind"] },
      { dialect: "postgis", maskSql: "SELECT geom FROM public.districts" },
    );
    expect(clip).toContain('"public"."roads"');
    expect(clip).toContain("ST_Intersection");
    expect(clip).toContain("ST_Intersects");
    const filter = PostgisSqlBuilder.spatialFilter(
      { schema: "gis", table: "parcels", fields: ["id"] },
      { schema: "gis", table: "zones", fields: [] },
      "dwithin",
      50,
    );
    expect(filter).toContain("ST_DWithin");
    expect(filter).toContain('"gis"."zones"');
    const nearest = buildPostgisNearestSql({
      schema: "gis", table: "nodes", geometryColumn: "geom", targetTable: "sites", k: 3, maxDistance: 500,
    });
    expect(nearest).toContain("CROSS JOIN LATERAL");
    expect(nearest).toContain("<->");
    expect(nearest).toContain("LIMIT 3");
    expect(nearest).toContain("<= 500");
  });

  it("sanitizes credentials from log text", () => {
    const text = sanitizeGdalLogText(
      "postgresql://alice:supersecret@db.example.com:5432/gis password=topsecret Bearer abc.def sk-abcdefghijklmnop",
    );
    expect(text).not.toContain("supersecret");
    expect(text).not.toContain("topsecret");
    expect(text).not.toContain("abc.def");
    expect(text).not.toContain("sk-abcdefghijklmnop");
    expect(text).toContain("[redacted]");
  });

  it("recommends CGCS2000 3-degree zones for China and UTM elsewhere", () => {
    const china = recommendProjectedCrs([116, 39, 118, 40], "EPSG:4326");
    expect(china).toMatchObject({ epsg: "EPSG:4527", kind: "cgcs2000", zone: 39 });
    const europe = recommendProjectedCrs([8, 48, 9, 49], "EPSG:4326");
    expect(europe).toMatchObject({ epsg: "EPSG:32632", kind: "utm", zone: 32 });
    const south = recommendProjectedCrs([150, -34, 151, -33], "EPSG:4326");
    expect(south.epsg).toBe("EPSG:32756");
    const existing = recommendProjectedCrs([0, 0, 1, 1], "EPSG:4547");
    expect(existing.kind).toBe("existing");
    expect(existing.epsg).toBe("EPSG:4547");
  });

  it("generates spatial join SQL for one_to_one with dedupe window", () => {
    const built = buildSpatialJoinSql({
      targetLayer: "tgt", targetGeometry: "geom", targetFields: ["name"], targetFid: "fid",
      joinLayer: "jn", joinGeometry: "geom", joinFields: ["pid"], joinFid: "fid",
      predicate: "intersects", joinType: "one_to_one",
    });
    expect(built.sql).toContain("ROW_NUMBER() OVER (PARTITION BY a.\"fid\"");
    expect(built.sql).toContain("__dbstudio_rn = 1");
    expect(built.sql).toContain('b."pid" AS "pid"');
  });
});

describe.skipIf(!gdalAvailable)("GDAL spatial analysis integration", () => {
  let root: string;
  let gdal: GdalService;
  let analysis: SpatialAnalysisService;
  const output = (name: string) => path.join(root, "out", name);

  beforeAll(async () => {
    root = await mkdtemp(path.join(os.tmpdir(), "dbstudio-analysis-test-"));
    await mkdir(path.join(root, "out"), { recursive: true });
    await writeFile(path.join(root, "polys.geojson"), JSON.stringify(polygons));
    await writeFile(path.join(root, "points.geojson"), JSON.stringify(points));
    await writeFile(path.join(root, "mask.geojson"), JSON.stringify(mask));
    await writeFile(path.join(root, "near.geojson"), JSON.stringify({
      type: "FeatureCollection",
      features: [
        { type: "Feature", properties: { nid: 1 }, geometry: { type: "Point", coordinates: [116.0, 39.5] } },
        { type: "Feature", properties: { nid: 2 }, geometry: { type: "Point", coordinates: [118.0, 39.5] } },
      ],
    }));
    await writeFile(path.join(root, "polys2.geojson"), JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "C", zone: "east", kind: "new" },
        geometry: { type: "Polygon", coordinates: [[[118, 39], [119, 39], [119, 40], [118, 40], [118, 39]]] },
      }],
    }));
    await writeFile(path.join(root, "invalid.geojson"), JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "bowtie" },
        geometry: { type: "Polygon", coordinates: [[[0, 0], [1, 1], [1, 0], [0, 1], [0, 0]]] },
      }],
    }));
    await writeFile(path.join(root, "multipart.geojson"), JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "multi" },
        geometry: {
          type: "MultiPolygon",
          coordinates: [
            [[[116, 39], [116.2, 39], [116.2, 39.2], [116, 39.2], [116, 39]]],
            [[[116.5, 39], [116.7, 39], [116.7, 39.2], [116.5, 39.2], [116.5, 39]]],
          ],
        },
      }],
    }));
    gdal = new GdalService(env);
    analysis = new SpatialAnalysisService({ gdal, tempRoot: path.join(root, "workspaces") });
  }, 240_000);

  afterAll(async () => {
    if (root) await rm(root, { recursive: true, force: true });
  });

  it("probes SQLite/SpatiaLite/GEOS capabilities through runtimeStatus", () => {
    const status = gdal.runtimeStatus();
    expect(status.available).toBe(true);
    expect(status.spatialAnalysisMode).toBe("full");
    expect(status.spatial?.sqliteVersion).toMatch(/^\d+\./);
    expect(status.spatial?.spatialiteVersion).toMatch(/^\d+\./);
    expect(status.spatial?.geosVersion).toBeTruthy();
  }, 30_000);

  it("logs sanitized ogr2ogr commands and completions", async () => {
    const entries: Array<{ event: string; text: string; args?: string[] }> = [];
    const logged = new GdalService(env, { onLog: (entry) => entries.push(entry) });
    const target = output("logged.gpkg");
    await logged.convert(
      path.join(root, "polys.geojson"),
      target,
      { sourceEncoding: "UTF-8" },
    );
    expect(entries.some((entry) => entry.event === "ogr2ogr:start" && entry.text.includes("ogr2ogr"))).toBe(true);
    expect(entries.some((entry) => entry.event === "ogr2ogr:done" && /completed/.test(entry.text))).toBe(true);
    expect(entries.some((entry) => entry.args?.some((arg) => arg.includes("--config") || arg.includes("SECRET")))).toBe(false);
  }, 20_000);

  it("reprojects polygons to a metric CRS and rejects degree-based buffers/metrics", async () => {
    const projected = output("projected.gpkg");
    const result = await analysis.reproject(path.join(root, "polys.geojson"), projected, { targetCrs: "EPSG:4527" });
    expect(result.featureCount).toBe(2);
    expect(result.crs).toBe("EPSG:4527");
    const pointsProjected = output("points-projected.gpkg");
    await analysis.reproject(path.join(root, "points.geojson"), pointsProjected, { targetCrs: "EPSG:4527" });
    await expect(analysis.buffer(path.join(root, "polys.geojson"), output("bad-buffer.gpkg"), { distanceMeters: 100 }))
      .rejects.toMatchObject({ code: "CRS_REQUIRES_PROJECTION" });
    await expect(analysis.calcGeometry(path.join(root, "polys.geojson"), output("bad-metrics.gpkg"), { metrics: ["area_m2"] }))
      .rejects.toMatchObject({ code: "CRS_REQUIRES_PROJECTION" });
  }, 240_000);

  it("reprojects MapInfo layers with an attribute named fid, splits lines by length and supports flat buffer caps", async () => {
    const linesPath = path.join(root, "lines-fid.geojson");
    await writeFile(linesPath, JSON.stringify({
      type: "FeatureCollection",
      features: [
        { type: "Feature", properties: { fid: 1, name: "main" }, geometry: { type: "LineString", coordinates: [[116, 30], [118, 30]] } },
        { type: "Feature", properties: { fid: 0, name: "dup-a" }, geometry: { type: "LineString", coordinates: [[116.1, 30.1], [116.2, 30.1]] } },
        { type: "Feature", properties: { fid: 0, name: "dup-b" }, geometry: { type: "LineString", coordinates: [[116.3, 30.1], [116.4, 30.1]] } },
      ],
    }));
    const tabPath = output("lines-fid.tab");
    await gdal.convert(linesPath, tabPath, { sourceEncoding: "UTF-8" });
    const projected = output("lines-fid-projected.gpkg");
    const reprojected = await analysis.reproject(tabPath, projected, { targetCrs: "EPSG:4527" });
    expect(reprojected.featureCount).toBe(3);
    expect(reprojected.crs).toBe("EPSG:4527");
    expect(reprojected.fields.map((field) => field.name)).toContain("fid");
    const fixed = output("lines-fid-fixed.gpkg");
    expect((await analysis.fixGeometry(tabPath, fixed)).featureCount).toBe(3);

    const split = output("lines-split.gpkg");
    const splitResult = await analysis.splitLinesByLength(projected, split, { segmentLengthMeters: 20_000 });
    expect(splitResult.featureCount).toBeGreaterThan(3);
    expect(splitResult.geometryType?.toLowerCase()).toContain("line");
    const splitMetrics = output("lines-split-metrics.gpkg");
    await analysis.calcGeometry(split, splitMetrics, { metrics: ["length_m"] });
    const metricPreview = await gdal.previewAttributes(splitMetrics, { limit: 1_000, sourceEncoding: "UTF-8" });
    const lengths = metricPreview.rows.map((row) => Number(row.length_m)).filter(Number.isFinite);
    expect(Math.max(...lengths)).toBeLessThanOrEqual(20_000.01);

    const flat = output("lines-buffer-flat.gpkg");
    const flatResult = await analysis.buffer(split, flat, { distanceMeters: 20, capStyle: "flat" });
    expect(flatResult.featureCount).toBe(splitResult.featureCount);
    const round = output("lines-buffer-round.gpkg");
    await analysis.buffer(split, round, { distanceMeters: 20, capStyle: "round" });
    const totalArea = async (pathValue: string) => {
      const metricsPath = `${pathValue}.metrics.gpkg`;
      await analysis.calcGeometry(pathValue, metricsPath, { metrics: ["area_m2"] });
      const preview = await gdal.previewAttributes(metricsPath, { limit: 1_000, sourceEncoding: "UTF-8" });
      return preview.rows.reduce((sum, row) => sum + Number(row.area_m2), 0);
    };
    expect(await totalArea(flat)).toBeLessThan(await totalArea(round));
  }, 240_000);

  it("buffers in meters, optionally dissolves, and computes geometry metrics", async () => {
    const projected = path.join(root, "out", "projected.gpkg");
    const buffered = output("buffered.gpkg");
    const bufferResult = await analysis.buffer(projected, buffered, { distanceMeters: 1000, quadSegs: 8 });
    expect(bufferResult.featureCount).toBe(2);
    expect(bufferResult.geometryType?.toLowerCase()).toContain("polygon");
    const dissolved = output("buffered-dissolved.gpkg");
    const dissolvedResult = await analysis.buffer(projected, dissolved, { distanceMeters: 1000, dissolve: true });
    expect(dissolvedResult.featureCount).toBe(1);

    const metrics = output("metrics.gpkg");
    const metricsResult = await analysis.calcGeometry(projected, metrics, {
      metrics: ["area_m2", "area_km2", "length_m", "perimeter_m"],
    });
    expect(metricsResult.featureCount).toBe(2);
    expect(metricsResult.fields.map((field) => field.name)).toEqual(
      expect.arrayContaining(["area_m2", "area_km2", "length_m", "perimeter_m"]),
    );
    const preview = await gdal.previewAttributes(metrics, { limit: 5, sourceEncoding: "UTF-8" });
    const first = preview.rows[0]!;
    expect(Number(first.area_km2)).toBeGreaterThan(8_000);
    expect(Number(first.area_km2)).toBeLessThan(11_000);
    expect(Number(first.perimeter_m)).toBeGreaterThan(100_000);
  }, 240_000);

  it("clips, intersects, differences and unions layers via SpatiaLite SQL", async () => {
    const clipped = output("clipped.gpkg");
    const clipResult = await analysis.clip(
      path.join(root, "polys.geojson"),
      path.join(root, "mask.geojson"),
      clipped,
    );
    expect(clipResult.featureCount).toBe(2);

    const intersected = output("intersected.gpkg");
    const intersectResult = await analysis.intersect(
      path.join(root, "polys.geojson"),
      path.join(root, "mask.geojson"),
      intersected,
      { keepFields: ["name"] },
    );
    expect(intersectResult.featureCount).toBe(2);
    expect(intersectResult.fields.map((field) => field.name)).toContain("name");
    expect(intersectResult.fields.map((field) => field.name)).not.toContain("zone");

    const differenced = output("difference.gpkg");
    const differenceResult = await analysis.difference(
      path.join(root, "polys.geojson"),
      path.join(root, "mask.geojson"),
      differenced,
    );
    expect(differenceResult.featureCount).toBeGreaterThanOrEqual(1);

    const unioned = output("union.gpkg");
    const unionResult = await analysis.union(
      path.join(root, "polys.geojson"),
      path.join(root, "mask.geojson"),
      unioned,
    );
    expect(unionResult.featureCount).toBe(1);
  }, 240_000);

  it("joins, filters, finds nearest neighbours, dissolves, centroids and convex hulls", async () => {
    const joined = output("joined.gpkg");
    const joinMany = await analysis.spatialJoin(
      path.join(root, "polys.geojson"),
      path.join(root, "points.geojson"),
      joined,
      { predicate: "contains" },
    );
    expect(joinMany.featureCount).toBe(3);
    const joinedOne = output("joined-one.gpkg");
    const joinOne = await analysis.spatialJoin(
      path.join(root, "polys.geojson"),
      path.join(root, "points.geojson"),
      joinedOne,
      { predicate: "contains", joinType: "one_to_one" },
    );
    expect(joinOne.featureCount).toBe(2);

    const filtered = output("filtered.gpkg");
    const filterResult = await analysis.spatialFilter(
      path.join(root, "polys.geojson"),
      path.join(root, "points.geojson"),
      filtered,
      { predicate: "intersects" },
    );
    expect(filterResult.featureCount).toBe(2);

    const pointsProjected = output("nearest-target.gpkg");
    await analysis.reproject(path.join(root, "points.geojson"), pointsProjected, { targetCrs: "EPSG:4527" });
    const nearProjected = output("near-target.gpkg");
    await analysis.reproject(path.join(root, "near.geojson"), nearProjected, { targetCrs: "EPSG:4527" });
    const nearest = output("nearest.gpkg");
    const nearestResult = await analysis.nearestNeighbor(
      pointsProjected,
      nearProjected,
      nearest,
      { k: 1, maxDistanceMeters: 500_000 },
    );
    expect(nearestResult.featureCount).toBe(3);
    expect(nearestResult.fields.map((field) => field.name)).toContain("distance");
    const nearestPreview = await gdal.previewAttributes(nearest, { limit: 5, sourceEncoding: "UTF-8" });
    expect(Number(nearestPreview.rows[0]!.distance)).toBeGreaterThan(0);

    const dissolved = output("dissolved.gpkg");
    const dissolveResult = await analysis.dissolve(path.join(root, "polys.geojson"), dissolved, {
      groupByFields: ["zone"],
      aggregations: [{ op: "count", alias: "parts" }],
    });
    expect(dissolveResult.featureCount).toBe(2);
    expect(dissolveResult.fields.map((field) => field.name)).toContain("parts");

    const centroids = output("centroids.gpkg");
    const centroidResult = await analysis.centroid(path.join(root, "polys.geojson"), centroids);
    expect(centroidResult.featureCount).toBe(2);
    expect(centroidResult.geometryType?.toLowerCase()).toContain("point");

    const hulls = output("hulls.gpkg");
    const hullResult = await analysis.convexHull(path.join(root, "polys.geojson"), hulls, { groupByField: "zone" });
    expect(hullResult.featureCount).toBe(2);
  }, 240_000);

  it("filters attributes, computes group statistics and repairs/simplifies/explodes geometry", async () => {
    const filtered = output("attribute-filtered.gpkg");
    const attrResult = await analysis.attributeFilter(path.join(root, "polys.geojson"), filtered, {
      whereClause: "\"name\" = 'A'",
    });
    expect(attrResult.featureCount).toBe(1);
    await expect(analysis.attributeFilter(path.join(root, "polys.geojson"), output("injected.gpkg"), {
      whereClause: "1 = 1; DROP TABLE polys",
    })).rejects.toThrow(SqlSafetyError);

    const stats = await analysis.groupStats(path.join(root, "polys.geojson"), {
      groupByFields: ["zone"],
      metrics: [
        { op: "count", alias: "feature_count" },
        { op: "sum", field: "value", alias: "total_value" },
        { op: "avg", field: "value", alias: "avg_value" },
      ],
    });
    expect(stats.rowCount).toBe(2);
    const north = stats.rows.find((row) => row.zone === "north")!;
    expect(Number(north.feature_count)).toBe(1);
    expect(Number(north.total_value)).toBe(10);
    expect(Number(north.avg_value)).toBe(10);

    const invalidCheck = await gdal.checkGeometry(path.join(root, "invalid.geojson"));
    expect(invalidCheck.issueCount).toBeGreaterThan(0);
    const fixed = output("fixed.gpkg");
    const fixedResult = await analysis.fixGeometry(path.join(root, "invalid.geojson"), fixed, { dropEmpty: true });
    expect(fixedResult.featureCount).toBe(1);

    const simplified = output("simplified.gpkg");
    const simplifyResult = await analysis.simplify(path.join(root, "polys.geojson"), simplified, { tolerance: 0.01 });
    expect(simplifyResult.featureCount).toBe(2);

    const exploded = output("exploded.gpkg");
    const explodeResult = await analysis.multipartToSinglepart(path.join(root, "multipart.geojson"), exploded);
    expect(explodeResult.featureCount).toBe(2);
  }, 240_000);

  it("merges same-CRS layers with field union and rejects incompatible merges", async () => {
    const merged = output("merged.gpkg");
    const result = await analysis.mergeLayers(
      [path.join(root, "polys.geojson"), path.join(root, "polys2.geojson")],
      merged,
      { fieldUnionMode: "union" },
    );
    expect(result.featureCount).toBe(3);
    expect(result.fields.map((field) => field.name)).toContain("kind");
    await expect(analysis.mergeLayers(
      [path.join(root, "polys.geojson"), path.join(root, "out", "projected.gpkg")],
      output("merged-bad.gpkg"),
    )).rejects.toMatchObject({ code: "CRS_MISMATCH" });
  }, 240_000);

  it("builds Delaunay triangles, polygon boundaries, closed lines and bounding boxes", async () => {
    const delaunayPointsPath = path.join(root, "delaunay-points.geojson");
    await writeFile(delaunayPointsPath, JSON.stringify({
      type: "FeatureCollection",
      features: [
        { type: "Feature", properties: { pid: 1 }, geometry: { type: "Point", coordinates: [116, 39] } },
        { type: "Feature", properties: { pid: 2 }, geometry: { type: "Point", coordinates: [117, 39] } },
        { type: "Feature", properties: { pid: 3 }, geometry: { type: "Point", coordinates: [116.5, 40] } },
        { type: "Feature", properties: { pid: 4 }, geometry: { type: "Point", coordinates: [116.5, 39.5] } },
      ],
    }));
    const triangles = output("delaunay.gpkg");
    const triangleResult = await analysis.delaunayTriangulation(delaunayPointsPath, triangles);
    expect(triangleResult.featureCount).toBe(3);
    expect(triangleResult.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["tri_id", "area_sq"]));
    const trianglePreview = await gdal.previewAttributes(triangles, { limit: 5, sourceEncoding: "UTF-8" });
    expect(Number(trianglePreview.rows[0]!.area_sq)).toBeGreaterThan(0);
    await expect(analysis.delaunayTriangulation(
      path.join(root, "polys.geojson"),
      output("delaunay-too-few.gpkg"),
    )).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

    const boundaries = output("boundaries.gpkg");
    const boundaryResult = await analysis.polygonsToLines(path.join(root, "polys.geojson"), boundaries);
    expect(boundaryResult.featureCount).toBe(2);
    expect(boundaryResult.geometryType?.toLowerCase()).toContain("line");
    expect(boundaryResult.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["name", "_ring_index"]));

    const linesPath = path.join(root, "lines.geojson");
    await writeFile(linesPath, JSON.stringify({
      type: "FeatureCollection",
      features: [
        {
          type: "Feature",
          properties: { name: "open" },
          geometry: { type: "LineString", coordinates: [[116, 39], [117, 39], [117, 40], [116, 40]] },
        },
        {
          type: "Feature",
          properties: { name: "closed" },
          geometry: { type: "LineString", coordinates: [[118, 39], [119, 39], [119, 40], [118, 39]] },
        },
        {
          type: "Feature",
          properties: { name: "too-short" },
          geometry: { type: "LineString", coordinates: [[120, 39], [121, 39]] },
        },
      ],
    }));
    const closed = output("closed-polygons.gpkg");
    const closedResult = await analysis.linesToPolygons(linesPath, closed);
    expect(closedResult.featureCount).toBe(2);
    expect(closedResult.geometryType?.toLowerCase()).toContain("polygon");
    expect(closedResult.fields.map((field) => field.name)).toContain("name");

    const boxes = output("bounding-boxes.gpkg");
    const boxResult = await analysis.minimumBoundingBox(path.join(root, "polys.geojson"), boxes);
    expect(boxResult.featureCount).toBe(2);
    expect(boxResult.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["mb_width", "mb_height", "mb_area"]));
    const boxPreview = await gdal.previewAttributes(boxes, { limit: 5, sourceEncoding: "UTF-8" });
    const boxRow = boxPreview.rows.find((row) => row.name === "A")!;
    expect(Number(boxRow.mb_width)).toBeCloseTo(1, 6);
    expect(Number(boxRow.mb_height)).toBeCloseTo(1, 6);
    expect(Number(boxRow.mb_area)).toBeCloseTo(1, 6);
  }, 240_000);

  it("reports unsupported Voronoi explicitly and aborts pre-cancelled work", async () => {
    await expect(analysis.voronoi(
      path.join(root, "points.geojson"),
      output("voronoi.gpkg"),
    )).rejects.toBeInstanceOf(AnalysisUnsupportedError);

    const controller = new AbortController();
    controller.abort();
    await expect(analysis.reproject(path.join(root, "polys.geojson"), output("aborted.gpkg"), {
      targetCrs: "EPSG:4527",
      signal: controller.signal,
    })).rejects.toThrow();
  }, 20_000);

  it("cleans up staging workspaces after analysis", async () => {
    const workspaceRoot = path.join(root, "workspaces");
    const entries = await readdir(workspaceRoot).catch(() => []);
    expect(entries.filter((entry) => entry.startsWith("dbstudio-gis-workspace-"))).toEqual([]);
  });
});
