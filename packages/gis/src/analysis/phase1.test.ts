import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { GdalService, SpatialAnalysisService } from "../index.js";
import { compileFieldExpression, FieldExpressionError } from "./expression.js";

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
      properties: { id: 1, name: "A", zone: "north", value: 10 },
      geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
    },
    {
      type: "Feature",
      properties: { id: 2, name: "B", zone: "south", value: 20 },
      geometry: { type: "Polygon", coordinates: [[[117, 39], [118, 39], [118, 40], [117, 40], [117, 39]]] },
    },
  ],
};
const lookup = {
  type: "FeatureCollection",
  features: [
    {
      type: "Feature",
      properties: { zone: "north", label: "北部", weight: 3 },
      geometry: { type: "Polygon", coordinates: [[[116.5, 39.5], [117.5, 39.5], [117.5, 40.5], [116.5, 40.5], [116.5, 39.5]]] },
    },
    {
      type: "Feature",
      properties: { zone: "south", label: "南部", weight: 5 },
      geometry: { type: "Polygon", coordinates: [[[117.5, 39.5], [118.5, 39.5], [118.5, 40.5], [117.5, 40.5], [117.5, 39.5]]] },
    },
  ],
};
const duplicates = {
  type: "FeatureCollection",
  features: [
    { type: "Feature", properties: { code: "X", name: "first" }, geometry: { type: "Point", coordinates: [116, 39] } },
    { type: "Feature", properties: { code: "X", name: "second" }, geometry: { type: "Point", coordinates: [116, 39] } },
    { type: "Feature", properties: { code: "Y", name: "third" }, geometry: { type: "Point", coordinates: [117, 39] } },
  ],
};
const line = {
  type: "FeatureCollection",
  features: [{ type: "Feature", properties: { road: "R1" }, geometry: { type: "LineString", coordinates: [[116, 39], [117, 39], [118, 39]] } }],
};
const splitPoints = {
  type: "FeatureCollection",
  features: [{ type: "Feature", properties: { name: "cut" }, geometry: { type: "Point", coordinates: [117, 39] } }],
};
const splitLine = {
  type: "FeatureCollection",
  features: [{ type: "Feature", properties: { name: "blade" }, geometry: { type: "LineString", coordinates: [[116.5, 38.5], [116.5, 40.5]] } }],
};
const bowtie = {
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { name: "invalid" },
    geometry: { type: "Polygon", coordinates: [[[0, 0], [1, 1], [1, 0], [0, 1], [0, 0]]] },
  }],
};
const sameAttributes = {
  type: "FeatureCollection",
  features: [
    { type: "Feature", properties: { code: "Z", name: "same" }, geometry: { type: "Point", coordinates: [116, 39] } },
    { type: "Feature", properties: { code: "Z", name: "same" }, geometry: { type: "Point", coordinates: [117, 39] } },
  ],
};

let root = "";
let gdal: GdalService;
let analysis: SpatialAnalysisService;
const filePath = (name: string) => path.join(root, "in", name);
const output = (name: string) => path.join(root, "out", name);

describe("field expression compiler safety", () => {
  it("rejects SQL injection and accepts whitelisted field arithmetic/functions", () => {
    expect(() => compileFieldExpression('"value"; DROP TABLE x', ["value"])).toThrow(FieldExpressionError);
    expect(() => compileFieldExpression('"value" -- comment', ["value"])).toThrow(FieldExpressionError);
    expect(() => compileFieldExpression("load_extension('x')", ["value"])).toThrow(FieldExpressionError);
    expect(() => compileFieldExpression('"missing" * 2', ["value"])).toThrow(FieldExpressionError);
    const compiled = compileFieldExpression('ROUND("value" * 2 + 1, 1)', ["value"]);
    expect(compiled.sql).toContain('"value"');
  });
});

describe.skipIf(!gdalAvailable)("Phase 1 vector data-management analysis", () => {
  beforeAll(async () => {
    root = await mkdtemp(path.join(os.tmpdir(), "dbstudio-phase1-test-"));
    await mkdir(path.join(root, "in"), { recursive: true });
    await mkdir(path.join(root, "out"), { recursive: true });
    gdal = new GdalService(env);
    analysis = new SpatialAnalysisService({ gdal, tempRoot: path.join(root, "workspaces") });
    await writeFile(filePath("polygons.geojson"), JSON.stringify(polygons));
    await writeFile(filePath("lookup.geojson"), JSON.stringify(lookup));
    await writeFile(filePath("duplicates.geojson"), JSON.stringify(duplicates));
    await writeFile(filePath("lines.geojson"), JSON.stringify(line));
    await writeFile(filePath("splitpoints.geojson"), JSON.stringify(splitPoints));
    await writeFile(filePath("splitline.geojson"), JSON.stringify(splitLine));
    await writeFile(filePath("bowtie.geojson"), JSON.stringify(bowtie));
    await writeFile(filePath("same-attrs.geojson"), JSON.stringify(sameAttributes));
    await writeFile(filePath("points.csv"), "name,x,y\nP1,116.2,39.2\nP2,116.8,39.6\n");
  }, 60_000);

  afterAll(async () => {
    if (root) await rm(root, { recursive: true, force: true });
  });

  it("calculates numeric/string fields safely and joins attributes", async () => {
    const numeric = await analysis.calculateField(filePath("polygons.geojson"), output("calc-num.gpkg"), {
      fieldName: "doubled",
      expression: '"value" * 2 + 1',
    });
    expect(numeric.featureCount).toBe(2);
    expect(numeric.fields.map((field) => field.name)).toContain("doubled");
    const numericPreview = await gdal.previewAttributes(output("calc-num.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    expect(numericPreview.rows.map((row) => Number(row.doubled)).sort((a, b) => a - b)).toEqual([21, 41]);

    const text = await analysis.calculateField(filePath("polygons.geojson"), output("calc-str.gpkg"), {
      fieldName: "title",
      expression: "LOWER(\"zone\") || ':' || \"name\"",
    });
    const textPreview = await gdal.previewAttributes(output("calc-str.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    expect(text.featureCount).toBe(2);
    expect(textPreview.rows.map((row) => row.title).sort()).toEqual(["north:A", "south:B"]);

    await expect(analysis.calculateField(filePath("polygons.geojson"), output("calc-bad.gpkg"), {
      fieldName: "bad",
      expression: '"value"; DROP TABLE x',
    })).rejects.toThrow(/semicolons?/i);

    const joined = await analysis.attributeJoin(filePath("polygons.geojson"), filePath("lookup.geojson"), output("join.gpkg"), {
      targetField: "zone",
      joinField: "zone",
      joinFields: ["zone", "label", "weight"],
    });
    expect(joined.featureCount).toBe(2);
    const joinPreview = await gdal.previewAttributes(output("join.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    const byName = new Map(joinPreview.rows.map((row) => [String(row.name), row]));
    expect(byName.get("A")).toMatchObject({ label: "北部", weight: 3 });
    expect(byName.get("B")).toMatchObject({ label: "南部", weight: 5 });
  }, 120_000);

  it("defines projection, converts XY columns to points and generates points along lines", async () => {
    const defined = await analysis.defineProjection(filePath("polygons.geojson"), output("defined.gpkg"), {
      crs: "EPSG:4326",
    });
    expect(defined.crs).toBe("EPSG:4326");
    expect(defined.featureCount).toBe(2);
    expect(defined.warnings.join(" ")).toMatch(/without transforming/i);

    const xy = await analysis.xyToPoints(filePath("points.csv"), output("xy.gpkg"), {
      xField: "x",
      yField: "y",
      targetCrs: "EPSG:4326",
    });
    expect(xy.featureCount).toBe(2);
    expect(xy.crs).toBe("EPSG:4326");
    const xyInfo = await gdal.inspect(output("xy.gpkg"), { sourceEncoding: "UTF-8" });
    expect(xyInfo.layers[0]?.geometryType).toBe("Point");

    await analysis.reproject(filePath("lines.geojson"), output("lines-proj.gpkg"), { targetCrs: "EPSG:4527" });
    const along = await analysis.pointsAlongLines(output("lines-proj.gpkg"), output("line-points.gpkg"), {
      intervalMeters: 20_000,
      includeEndpoints: true,
    });
    expect(along.featureCount).toBe(10);
    const alongPreview = await gdal.previewAttributes(output("line-points.gpkg"), { limit: 20, sourceEncoding: "UTF-8" });
    expect(alongPreview.rows.map((row) => Number(row.distance_m))[0]).toBe(0);
    expect(Number(alongPreview.rows[alongPreview.rows.length - 1]!.distance_m)).toBeGreaterThan(160_000);
  }, 120_000);

  it("creates metric grids only on projected layers", async () => {
    await analysis.reproject(filePath("polygons.geojson"), output("polys-proj.gpkg"), { targetCrs: "EPSG:4527" });
    const grid = await analysis.createGrid(output("polys-proj.gpkg"), output("grid.gpkg"), { cellSizeMeters: 50_000 });
    expect(grid.featureCount).toBeGreaterThan(0);
    expect(grid.crs).toBe("EPSG:4527");
    expect(grid.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["row_index", "col_index"]));
    await expect(analysis.createGrid(filePath("polygons.geojson"), output("grid-bad.gpkg"), {
      cellSizeMeters: 50_000,
    })).rejects.toThrow(/projected/i);
  }, 120_000);

  it("finds/deletes duplicates and reports topology issues", async () => {
    const found = await analysis.findDuplicates(filePath("duplicates.geojson"), output("dups.gpkg"), { fields: ["code"] });
    expect(found.featureCount).toBe(2);
    expect(found.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["code", "duplicate_count"]));
    const foundPreview = await gdal.previewAttributes(output("dups.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    expect(foundPreview.rows.every((row) => Number(row.duplicate_count) === 2)).toBe(true);

    const deleted = await analysis.deleteDuplicates(filePath("duplicates.geojson"), output("dedup.gpkg"), { fields: ["code"] });
    expect(deleted.featureCount).toBe(2);
    const dedupPreview = await gdal.previewAttributes(output("dedup.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    expect(dedupPreview.rows.map((row) => row.name).sort()).toEqual(["first", "third"]);

    const pointReport = await analysis.topologyCheck(filePath("duplicates.geojson"));
    expect(pointReport.layer).toBe("duplicates");
    expect(pointReport.duplicateGeometryGroups).toBe(1);
    expect(pointReport.duplicateGeometryExtra).toBe(1);
    expect(pointReport.duplicateAttributeGroups).toBe(0);
    expect(pointReport.duplicateAttributeExtra).toBe(0);

    const attributeReport = await analysis.topologyCheck(filePath("same-attrs.geojson"), {
      rules: ["duplicate_geometry", "duplicate_attributes"],
    });
    expect(attributeReport.duplicateGeometryGroups).toBe(0);
    expect(attributeReport.duplicateAttributeGroups).toBe(1);
    expect(attributeReport.duplicateAttributeExtra).toBe(1);

    const lineReport = await analysis.topologyCheck(filePath("lines.geojson"), {
      rules: ["duplicate_geometry", "overlap", "dangling"],
    });
    expect(lineReport.layer).toBe("lines");
    expect(lineReport.danglingEndpoints).toBe(2);

    const invalidReport = await analysis.topologyCheck(filePath("bowtie.geojson"));
    expect(invalidReport.invalidGeometryIssues).toBeGreaterThan(0);
  }, 180_000);

  it("runs identity, symmetric difference and geometry splits", async () => {
    const identity = await analysis.identity(filePath("polygons.geojson"), filePath("lookup.geojson"), output("identity.gpkg"), {
      identityFields: ["zone", "label"],
      joinFieldPrefix: "lk_",
    });
    expect(identity.featureCount).toBe(5);
    expect(identity.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["lk_zone", "lk_label"]));

    const sym = await analysis.symDifference(filePath("polygons.geojson"), filePath("lookup.geojson"), output("symdiff.gpkg"), {
      joinFieldPrefix: "r_",
    });
    expect(sym.featureCount).toBe(4);
    expect(sym.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["r_zone", "r_label", "r_weight"]));

    const splitLineResult = await analysis.splitLineAtPoint(
      filePath("lines.geojson"),
      filePath("splitpoints.geojson"),
      output("split-line.gpkg"),
    );
    expect(splitLineResult.featureCount).toBe(2);
    expect(splitLineResult.fields.map((field) => field.name)).toContain("road");

    const splitPoly = await analysis.splitPolygonByLine(
      filePath("polygons.geojson"),
      filePath("splitline.geojson"),
      output("split-poly.gpkg"),
    );
    expect(splitPoly.featureCount).toBe(3);
    const preview = await gdal.previewAttributes(output("split-poly.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    const names = preview.rows.map((row) => String(row.name));
    expect(names.filter((name) => name === "A")).toHaveLength(2);
    expect(names.filter((name) => name === "B")).toHaveLength(1);
  }, 240_000);
});
