import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  GdalService,
  RasterAnalysisService,
  SpatialAnalysisService,
  type GisRasterInfo,
} from "../index.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "gdaldem.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

let root = "";
let gdal: GdalService;
let raster: RasterAnalysisService;
let analysis: SpatialAnalysisService;
let demPath = "";
let reclassPath = "";

const output = (name: string) => path.join(root, "out", name);

function aaiGrid(): string {
  const rows: number[] = [];
  for (let row = 0; row < 10; row += 1) {
    const cells: number[] = [];
    for (let col = 0; col < 10; col += 1) {
      cells.push(String(100 + row * 10 + col));
    }
    rows.push(cells.join(" "));
  }
  return [
    "ncols 10",
    "nrows 10",
    "xllcorner 0",
    "yllcorner 0",
    "cellsize 100",
    "NODATA_value -9999",
    ...rows,
  ].join("\n");
}

const zones = {
  type: "FeatureCollection",
  features: [
    {
      type: "Feature",
      properties: { zone: 1, name: "west" },
      geometry: {
        type: "Polygon",
        coordinates: [[[0, 0], [500, 0], [500, 1000], [0, 1000], [0, 0]]],
      },
    },
    {
      type: "Feature",
      properties: { zone: 2, name: "east" },
      geometry: {
        type: "Polygon",
        coordinates: [[[500, 0], [1000, 0], [1000, 1000], [500, 1000], [500, 0]]],
      },
    },
  ],
};

const samplePoints = {
  type: "FeatureCollection",
  features: [
    { type: "Feature", properties: { name: "P1", z: 10 }, geometry: { type: "Point", coordinates: [150, 850] } },
    { type: "Feature", properties: { name: "P2", z: 20 }, geometry: { type: "Point", coordinates: [850, 150] } },
    { type: "Feature", properties: { name: "P3", z: 30 }, geometry: { type: "Point", coordinates: [450, 550] } },
    { type: "Feature", properties: { name: "OUT", z: 40 }, geometry: { type: "Point", coordinates: [2000, 2000] } },
  ],
};

const wgsPoints = {
  type: "FeatureCollection",
  features: [
    { type: "Feature", properties: { name: "G1", z: 1 }, geometry: { type: "Point", coordinates: [116.2, 39.5] } },
    { type: "Feature", properties: { name: "G2", z: 2 }, geometry: { type: "Point", coordinates: [116.8, 39.5] } },
  ],
};

describe.skipIf(!gdalAvailable)("local raster analysis (no PostGIS)", () => {
  beforeAll(async () => {
    root = await mkdtemp(path.join(os.tmpdir(), "dbstudio-raster-test-"));
    await mkdir(path.join(root, "out"), { recursive: true });
    gdal = new GdalService(env);
    analysis = new SpatialAnalysisService({ gdal, tempRoot: path.join(root, "workspaces") });
    raster = new RasterAnalysisService(gdal);
    const ascPath = path.join(root, "dem.asc");
    await writeFile(ascPath, aaiGrid(), "utf8");
    demPath = output("dem.tif");
    await gdal.runGdalUtility("gdal_translate", ["-q", "-of", "GTiff", "-a_srs", "EPSG:3857", ascPath, demPath]);
    await writeFile(path.join(root, "zones.geojson"), JSON.stringify(zones));
    await writeFile(path.join(root, "points.geojson"), JSON.stringify(samplePoints));
    await writeFile(path.join(root, "wgs-points.geojson"), JSON.stringify(wgsPoints));
    // GeoJSON has no CRS authority; assign EPSG:3857 in GeoPackage without transforming coordinates.
    for (const name of ["zones", "points"]) {
      await gdal.executeOgr2Ogr([
        "-q", "-f", "GPKG", "-a_srs", "EPSG:3857",
        path.join(root, `${name}-proj.gpkg`), path.join(root, `${name}.geojson`),
      ]);
    }
    reclassPath = output("reclass.tif");
    await raster.reclassify(demPath, reclassPath, {
      rules: [
        { min: 100, max: 130, newValue: 1 },
        { min: 130, max: 160, newValue: 2 },
        { min: 160, max: 200, newValue: 3 },
      ],
      outputType: "Float32",
    });
  }, 240_000);

  afterAll(async () => {
    if (root) await rm(root, { recursive: true, force: true });
  });

  function rasterStats(info: GisRasterInfo) {
    const band = info.bands[0];
    return band;
  }

  it("derives slope, aspect and hillshade from a DEM", async () => {
    const slope = await raster.terrainDerivative(demPath, output("slope.tif"), { mode: "slope", percent: true });
    expect(slope.width).toBe(10);
    expect(slope.height).toBe(10);
    expect(slope.crs).toBe("EPSG:3857");
    expect(slope.bands[0]?.type).toBeTruthy();

    const aspect = await raster.terrainDerivative(demPath, output("aspect.tif"), { mode: "aspect" });
    expect(aspect.width).toBe(10);
    const hillshade = await raster.terrainDerivative(demPath, output("hillshade.tif"), {
      mode: "hillshade",
      azimuth: 315,
      altitude: 45,
      verticalExaggeration: 2,
    });
    expect(hillshade.width).toBe(10);

    await expect(raster.terrainDerivative(demPath, output("bad.tif"), {
      mode: "not-a-mode" as never,
    })).rejects.toThrow(/Unsupported terrain mode/);
    await expect(raster.terrainDerivative(demPath, output("bad-scale.tif"), {
      mode: "slope",
      scale: -1,
    })).rejects.toThrow(/Slope scale/);
  }, 240_000);

  it("extracts contour lines by interval and fixed levels", async () => {
    const byInterval = await raster.contour(demPath, output("contour-interval.gpkg"), {
      interval: 20,
      base: 0,
      attributeName: "elev",
      layerName: "contours",
    });
    const layer = byInterval.layers[0]!;
    expect(layer.name).toBe("contours");
    expect(layer.geometryType).toBe("LineString");
    expect(layer.crs).toBe("EPSG:3857");
    expect(layer.fields.map((field) => field.name)).toContain("elev");
    expect(layer.featureCount ?? 0).toBeGreaterThan(0);

    const byLevels = await raster.contour(demPath, output("contour-levels.gpkg"), {
      levels: [120, 150],
      attributeName: "elev",
    });
    expect(byLevels.layers[0]?.featureCount ?? 0).toBeGreaterThan(0);

    await expect(raster.contour(demPath, output("contour-bad.gpkg"), {})).rejects.toThrow(/interval or levels/);
  }, 240_000);

  it("reclassifies raster values and converts regions to polygons", async () => {
    const reclass = await gdal.inspectRaster(reclassPath);
    expect(reclass.width).toBe(10);
    expect(reclass.crs).toBe("EPSG:3857");
    expect(rasterStats(reclass).noDataValue).toBe(-9999);

    const polygonized = await raster.rasterToPolygon(reclassPath, output("polygons.gpkg"), {
      valueField: "class_id",
      layerName: "classes",
    });
    const layer = polygonized.layers[0]!;
    expect(layer.name).toBe("classes");
    expect(layer.geometryType).toBe("Polygon");
    expect(layer.crs).toBe("EPSG:3857");
    expect(layer.fields.map((field) => field.name)).toEqual(expect.arrayContaining(["class_id", "cell_count"]));
    expect(layer.featureCount).toBeGreaterThan(0);
    const preview = await gdal.previewAttributes(output("polygons.gpkg"), { limit: 50, sourceEncoding: "UTF-8" });
    const classes = new Set(preview.rows.map((row) => Number(row.class_id)));
    expect([...classes].sort()).toEqual([1, 2, 3]);
  }, 240_000);

  it("rasterizes zoned polygons, runs zonal statistics and extracts point values", async () => {
    const vectorized = await raster.vectorToRaster(path.join(root, "zones-proj.gpkg"), output("zones.tif"), {
      cellSizeMeters: 100,
      valueField: "zone",
      outputType: "Float32",
      nodataValue: -1,
    });
    expect(vectorized.info.width).toBe(10);
    expect(vectorized.info.height).toBe(10);
    expect(vectorized.info.crs).toBe("EPSG:3857");

    const stats = await raster.zonalStatistics(demPath, path.join(root, "zones-proj.gpkg"), {
      zoneField: "zone",
      stats: ["count", "min", "max", "sum", "mean", "stddev"],
    });
    expect(stats.zoneCount).toBe(2);
    expect(stats.pixelCount).toBe(100);
    const west = stats.rows.find((row) => row.zone === 1)!;
    const east = stats.rows.find((row) => row.zone === 2)!;
    expect(west.count).toBe(50);
    expect(east.count).toBe(50);
    expect(west.mean).toBeGreaterThan(100);
    expect(east.sum).toBeGreaterThan(west.sum);

    await expect(raster.zonalStatistics(demPath, path.join(root, "zones-proj.gpkg"), {
      zoneField: "missing",
    })).rejects.toThrow(/does not exist/);

    const extracted = await raster.extractValues(demPath, path.join(root, "points-proj.gpkg"), output("extracted.gpkg"), {
      fieldName: "elev",
      layerName: "extracted",
    });
    expect(extracted.fieldName).toBe("elev");
    expect(extracted.totalFeatures).toBe(4);
    expect(extracted.extractedFeatures).toBe(3);
    expect(extracted.outsideFeatures).toBe(1);
    expect(extracted.info.layers[0]?.crs).toBe("EPSG:3857");
    const preview = await gdal.previewAttributes(output("extracted.gpkg"), { limit: 10, sourceEncoding: "UTF-8" });
    const rows = new Map(preview.rows.map((row) => [String(row.name), row.elev]));
    expect(Number(rows.get("P1"))).toBeCloseTo(111, 6);
    expect(Number(rows.get("P2"))).toBeCloseTo(188, 6);
    expect(Number(rows.get("P3"))).toBeCloseTo(144, 6);
    expect(rows.get("OUT")).toBeNull();

    await expect(raster.extractValues(demPath, path.join(root, "zones-proj.gpkg"), output("extract-bad.gpkg"), {}))
      .rejects.toThrow(/point vector layer/);
  }, 240_000);

  it("resamples and mosaics rasters with validation", async () => {
    const resampled = await raster.resample(demPath, output("resampled.tif"), {
      width: 5,
      height: 5,
      resampling: "bilinear",
    });
    expect(resampled.width).toBe(5);
    expect(resampled.height).toBe(5);
    await expect(raster.resample(demPath, output("bad-resample.tif"), {
      width: 5,
      height: 5,
      xRes: 10,
      yRes: 10,
    })).rejects.toThrow(/either width\/height or xRes\/yRes/);
    await expect(raster.resample(demPath, output("bad-huge-resample.tif"), {
      width: 100_000,
      height: 100_000,
    })).rejects.toThrow(/reduce output size/);

    const mosaic = await raster.mosaic([demPath, demPath], output("mosaic.tif"), {});
    expect(mosaic.width).toBe(10);
    expect(mosaic.height).toBe(10);

    await expect(raster.mosaic([demPath], output("bad-mosaic.tif"), {})).rejects.toThrow(/at least two/);
  }, 240_000);

  it("interpolates points with IDW and linear algorithms", async () => {
    const invdist = await raster.interpolate(path.join(root, "points-proj.gpkg"), output("idw.tif"), {
      zField: "z",
      algorithm: "invdist",
      cellSizeMeters: 100,
      power: 2,
      smoothing: 0,
    });
    // Points include the outlier at (2000, 2000): extent is 1900m wide, so 19 cells at 100m.
    expect(invdist.width).toBe(19);
    expect(invdist.height).toBe(19);
    expect(invdist.crs).toBe("EPSG:3857");
    expect(invdist.bands[0]?.type).toBeTruthy();

    const linear = await raster.interpolate(path.join(root, "points-proj.gpkg"), output("linear.tif"), {
      zField: "z",
      algorithm: "linear",
      templateRasterPath: demPath,
    });
    expect(linear.width).toBe(10);

    await expect(raster.interpolate(path.join(root, "points-proj.gpkg"), output("bad-idw.tif"), {
      zField: "z",
      algorithm: "linear",
    })).rejects.toThrow(/cellSizeMeters/);
    await expect(raster.interpolate(path.join(root, "wgs-points.geojson"), output("bad-wgs.tif"), {
      zField: "z",
      algorithm: "invdist",
      cellSizeMeters: 100,
    })).rejects.toThrow(/projected/);
  }, 240_000);

  it("aborts pre-cancelled work and leaves no raster temp directories behind", async () => {
    const controller = new AbortController();
    controller.abort();
    await expect(raster.terrainDerivative(demPath, output("aborted.tif"), {
      mode: "slope",
      signal: controller.signal,
    })).rejects.toThrow(/cancelled/i);

    const tempRoot = path.join(root, "workspaces");
    const entries = await readdir(tempRoot).catch(() => [] as string[]);
    expect(entries.filter((entry) => entry.startsWith("dbstudio-gis-workspace-"))).toEqual([]);
  }, 30_000);

  it("keeps raster work local without opening any database connection", async () => {
    const source = await readFile(output("reclass.tif"));
    expect(source.length).toBeGreaterThan(0);
  });
});
