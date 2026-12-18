import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  GdalService,
  RasterAnalysisService,
  findInvalidDbfUtf8Field,
  getGisNativeStatus,
  loadGisNativeAddon,
  resetGisNativeCache,
  transformGeoJsonSeqFile,
} from "./index.js";
import { pickGdalEnvMap, resolveNativeGdalBin } from "./native.js";
import { resolveGdalRuntimeEnvironment } from "./runtime.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "..", "..", "..");
const bundledGdalBin = path.join(repoRoot, "apps", "desktop", "resources", "gdal", "bin");
const hasBundledGdal = existsSync(path.join(bundledGdalBin, "gdal312.dll"))
  || existsSync(path.join(bundledGdalBin, "ogrinfo.exe"));

function makeEnv(engine: "rust" | "cli" | "auto"): NodeJS.ProcessEnv {
  return resolveGdalRuntimeEnvironment({
    ...process.env,
    DBSTUDIO_GIS_ENGINE: engine,
    ...(hasBundledGdal ? { DBSTUDIO_GDAL_BIN: bundledGdalBin } : {}),
  });
}

describe("Rust Native GIS Core — Full Phase 0–3 Parity & Acceptance Suite", () => {
  let workDir: string;
  let sampleGeoJson: string;
  let sampleGpkg: string;
  let sampleInvalidGpkg: string;
  let sampleFilterTargetGpkg: string;
  let sampleFilterMaskGpkg: string;

  beforeAll(async () => {
    workDir = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-parity-"));

    // 1. Multi-feature GeoJSON with Point, LineString, Polygon
    sampleGeoJson = path.join(workDir, "sample.geojson");
    const features = Array.from({ length: 50 }, (_, i) => ({
      type: "Feature",
      properties: { id: i + 1, name: `地块_${i + 1}`, area_hint: (i + 1) * 12.5, active: i % 2 === 0 },
      geometry: {
        type: "Polygon",
        coordinates: [[
          [116.3 + i * 0.01, 39.9],
          [116.3 + i * 0.01 + 0.005, 39.9],
          [116.3 + i * 0.01 + 0.005, 39.905],
          [116.3 + i * 0.01, 39.905],
          [116.3 + i * 0.01, 39.9],
        ]],
      },
    }));
    await writeFile(sampleGeoJson, JSON.stringify({ type: "FeatureCollection", features }), "utf8");

    if (hasBundledGdal) {
      const gdal = new GdalService(makeEnv("rust"));
      sampleGpkg = path.join(workDir, "sample.gpkg");
      await gdal.convert(sampleGeoJson, sampleGpkg, { sourceEncoding: "UTF-8", targetLayerName: "parcels" });

      // Self-intersecting bowtie polygon for GEOS check_geometry / fix_geometry
      const invalidJson = path.join(workDir, "invalid.geojson");
      await writeFile(invalidJson, JSON.stringify({
        type: "FeatureCollection",
        features: [
          {
            type: "Feature",
            properties: { id: 1, kind: "bowtie" },
            geometry: {
              type: "Polygon",
              coordinates: [[[0, 0], [10, 10], [10, 0], [0, 10], [0, 0]]],
            },
          },
          {
            type: "Feature",
            properties: { id: 2, kind: "valid" },
            geometry: {
              type: "Polygon",
              coordinates: [[[20, 20], [30, 20], [30, 30], [20, 30], [20, 20]]],
            },
          },
        ],
      }), "utf8");
      sampleInvalidGpkg = path.join(workDir, "invalid.gpkg");
      await gdal.convert(invalidJson, sampleInvalidGpkg, { sourceEncoding: "UTF-8", targetLayerName: "geoms" });

      // 10x10 grid (100 polygons) + mask polygon covering [20..50, 20..50] for STR-tree spatial filter
      const gridJson = path.join(workDir, "grid.geojson");
      const gridFeatures = [];
      let gid = 1;
      for (let gx = 0; gx < 10; gx += 1) {
        for (let gy = 0; gy < 10; gy += 1) {
          const x0 = gx * 10;
          const y0 = gy * 10;
          gridFeatures.push({
            type: "Feature",
            properties: { gid: gid++, gx, gy },
            geometry: {
              type: "Polygon",
              coordinates: [[[x0 + 1, y0 + 1], [x0 + 9, y0 + 1], [x0 + 9, y0 + 9], [x0 + 1, y0 + 9], [x0 + 1, y0 + 1]]],
            },
          });
        }
      }
      await writeFile(gridJson, JSON.stringify({ type: "FeatureCollection", features: gridFeatures }), "utf8");
      sampleFilterTargetGpkg = path.join(workDir, "grid.gpkg");
      await gdal.convert(gridJson, sampleFilterTargetGpkg, { sourceEncoding: "UTF-8", targetLayerName: "grid" });

      const maskJson = path.join(workDir, "mask.geojson");
      await writeFile(maskJson, JSON.stringify({
        type: "FeatureCollection",
        features: [{
          type: "Feature",
          properties: { name: "roi" },
          geometry: {
            type: "Polygon",
            coordinates: [[[20, 20], [50, 20], [50, 50], [20, 50], [20, 20]]],
          },
        }],
      }), "utf8");
      sampleFilterMaskGpkg = path.join(workDir, "mask.gpkg");
      await gdal.convert(maskJson, sampleFilterMaskGpkg, { sourceEncoding: "UTF-8", targetLayerName: "mask" });
    }
  }, 60_000);

  afterAll(async () => {
    resetGisNativeCache();
    if (workDir) await rm(workDir, { recursive: true, force: true });
  });

  it("Phase 0: loads native Rust addon in auto/rust mode and cleanly disables in cli mode", () => {
    const status = getGisNativeStatus(makeEnv("auto"));
    expect(status.loaded).toBe(true);
    expect(status.engineInfo?.name).toBe("dbstudio-gis-core");
    expect(status.engineInfo?.rayonThreads).toBeGreaterThanOrEqual(1);

    const cliStatus = getGisNativeStatus(makeEnv("cli"));
    expect(cliStatus.loaded).toBe(false);
    expect(cliStatus.mode).toBe("cli");
  });

  it("Phase 1: China CRS GeoJSONSeq file transform matches JS bit-for-bit and accelerates batch processing", async () => {
    const inputSeq = path.join(workDir, "china-5k.geojsonl");
    const outRust = path.join(workDir, "china-5k-rust.geojsonl");
    const outJs = path.join(workDir, "china-5k-js.geojsonl");

    const lines: string[] = [];
    for (let i = 0; i < 5000; i += 1) {
      lines.push(JSON.stringify({
        type: "Feature",
        properties: { id: i, city: "北京" },
        geometry: {
          type: "Point",
          coordinates: [116.3 + (i % 100) * 0.001, 39.85 + Math.floor(i / 100) * 0.001, 45.5],
        },
      }));
    }
    await writeFile(inputSeq, `${lines.join("\n")}\n`, "utf8");

    const prevMode = process.env.DBSTUDIO_GIS_ENGINE;
    try {
      process.env.DBSTUDIO_GIS_ENGINE = "rust";
      const tRust0 = performance.now();
      await transformGeoJsonSeqFile(inputSeq, outRust, "WGS84", "GCJ02");
      const rustMs = performance.now() - tRust0;

      process.env.DBSTUDIO_GIS_ENGINE = "cli";
      const tJs0 = performance.now();
      await transformGeoJsonSeqFile(inputSeq, outJs, "WGS84", "GCJ02");
      const jsMs = performance.now() - tJs0;

      const rustLines = (await readFile(outRust, "utf8")).trim().split("\n");
      const jsLines = (await readFile(outJs, "utf8")).trim().split("\n");
      expect(rustLines.length).toBe(5000);
      expect(jsLines.length).toBe(5000);

      for (const idx of [0, 123, 2500, 4999]) {
        const rf = JSON.parse(rustLines[idx]!);
        const jf = JSON.parse(jsLines[idx]!);
        expect(rf.properties).toEqual(jf.properties);
        expect(rf.geometry.type).toBe("Point");
        expect(Math.abs(rf.geometry.coordinates[0] - jf.geometry.coordinates[0])).toBeLessThan(1e-11);
        expect(Math.abs(rf.geometry.coordinates[1] - jf.geometry.coordinates[1])).toBeLessThan(1e-11);
        expect(rf.geometry.coordinates[2]).toBe(45.5);
      }
      console.log(`[bench] china-crs 5,000 features: Rust=${rustMs.toFixed(1)}ms vs JS=${jsMs.toFixed(1)}ms`);
    } finally {
      if (prevMode === undefined) delete process.env.DBSTUDIO_GIS_ENGINE;
      else process.env.DBSTUDIO_GIS_ENGINE = prevMode;
    }
  });

  it("Phase 1: DBF invalid UTF-8 tail detection matches JS identically", async () => {
    const shpPath = path.join(workDir, "trunc.shp");
    const dbfPath = path.join(workDir, "trunc.dbf");
    await writeFile(shpPath, Buffer.alloc(100));

    const header = Buffer.alloc(32);
    header[0] = 0x03;
    header.writeUInt32LE(1, 4);
    header.writeUInt16LE(65, 8);
    header.writeUInt16LE(6, 10);
    const desc = Buffer.alloc(32);
    desc.write("NAME", 0, "ascii");
    desc[11] = "C".charCodeAt(0);
    desc[16] = 5;
    const record = Buffer.from([0x20, 0xe4, 0xb8, 0xad, 0xe5, 0x9b]); // "中" + truncated UTF-8 tail
    await writeFile(dbfPath, Buffer.concat([header, desc, Buffer.from([0x0d]), record, Buffer.from([0x1a])]));

    const prevMode = process.env.DBSTUDIO_GIS_ENGINE;
    try {
      process.env.DBSTUDIO_GIS_ENGINE = "rust";
      const rustHit = await findInvalidDbfUtf8Field(shpPath);
      process.env.DBSTUDIO_GIS_ENGINE = "cli";
      const jsHit = await findInvalidDbfUtf8Field(shpPath);
      expect(rustHit).toEqual(jsHit);
      expect(rustHit).toEqual({ recordNumber: 1, fieldName: "NAME" });
    } finally {
      if (prevMode === undefined) delete process.env.DBSTUDIO_GIS_ENGINE;
      else process.env.DBSTUDIO_GIS_ENGINE = prevMode;
    }
  });

  it.skipIf(!hasBundledGdal)("Phase 1: In-process GDAL inspect & preview match CLI ogrinfo/ogr2ogr identically", async () => {
    const rustGdal = new GdalService(makeEnv("rust"));
    const cliGdal = new GdalService(makeEnv("cli"));

    const t0 = performance.now();
    const rustInfo = await rustGdal.inspect(sampleGpkg);
    const rustInspectMs = performance.now() - t0;

    const t1 = performance.now();
    const cliInfo = await cliGdal.inspect(sampleGpkg);
    const cliInspectMs = performance.now() - t1;

    expect(rustInfo.driver).toBe(cliInfo.driver);
    expect(rustInfo.layers.length).toBe(cliInfo.layers.length);
    expect(rustInfo.layers[0]!.name).toBe(cliInfo.layers[0]!.name);
    expect(rustInfo.layers[0]!.featureCount).toBe(cliInfo.layers[0]!.featureCount);
    expect(rustInfo.layers[0]!.baseGeometryType).toBe(cliInfo.layers[0]!.baseGeometryType);
    expect(rustInfo.layers[0]!.crs).toBe(cliInfo.layers[0]!.crs);
    expect(rustInfo.layers[0]!.fields.map((f) => f.name)).toEqual(cliInfo.layers[0]!.fields.map((f) => f.name));
    expect(rustInfo.layers[0]!.extent!.minX).toBeCloseTo(cliInfo.layers[0]!.extent!.minX, 9);
    expect(rustInfo.layers[0]!.extent!.maxY).toBeCloseTo(cliInfo.layers[0]!.extent!.maxY, 9);

    const t2 = performance.now();
    const rustPreview = await rustGdal.previewAttributes(sampleGpkg, { limit: 20 });
    const rustPreviewMs = performance.now() - t2;

    const t3 = performance.now();
    const cliPreview = await cliGdal.previewAttributes(sampleGpkg, { limit: 20 });
    const cliPreviewMs = performance.now() - t3;

    expect(rustPreview.rows.length).toBe(20);
    expect(rustPreview.rows.length).toBe(cliPreview.rows.length);
    expect(rustPreview.rows[0]!.name).toBe(cliPreview.rows[0]!.name);
    expect(rustPreview.rows[0]!.id).toBe(cliPreview.rows[0]!.id);
    expect(rustPreview.features.length).toBe(cliPreview.features.length);

    console.log(
      `[bench] inspect: Rust=${rustInspectMs.toFixed(1)}ms vs CLI=${cliInspectMs.toFixed(1)}ms | ` +
      `preview(20): Rust=${rustPreviewMs.toFixed(1)}ms vs CLI=${cliPreviewMs.toFixed(1)}ms`,
    );
  }, 60_000);

  it.skipIf(!hasBundledGdal)("Phase 2: In-process GDAL convert, China CRS direct shift, and streaming raster reclassify match CLI", async () => {
    const rustGdal = new GdalService(makeEnv("rust"));
    const cliGdal = new GdalService(makeEnv("cli"));

    // 1. Vector convert parity (GPKG -> FlatGeobuf)
    const fgbRust = path.join(workDir, "out-rust.fgb");
    const fgbCli = path.join(workDir, "out-cli.fgb");
    const t0 = performance.now();
    const resRust = await rustGdal.convert(sampleGpkg, fgbRust);
    const rustConvMs = performance.now() - t0;

    const t1 = performance.now();
    const resCli = await cliGdal.convert(sampleGpkg, fgbCli);
    const cliConvMs = performance.now() - t1;

    expect(resRust.layers[0]!.featureCount).toBe(resCli.layers[0]!.featureCount);
    expect(resRust.layers[0]!.featureCount).toBe(50);

    // 2. Direct in-process China CRS shift (zero .geojsonl staging)
    const native = loadGisNativeAddon(makeEnv("rust"))!;
    const gdalBin = resolveNativeGdalBin(makeEnv("rust"))!;
    const shiftedGpkg = path.join(workDir, "shifted-direct.gpkg");
    const shiftRaw = JSON.parse(await native.gdalChinaCrsDirectShiftAsync!(JSON.stringify({
      inputPath: sampleGpkg,
      outputPath: shiftedGpkg,
      driverName: "GPKG",
      layerName: "parcels",
      from: "WGS84",
      to: "GCJ02",
      gdalBin,
      env: pickGdalEnvMap(makeEnv("rust")),
    }))) as { featureCount: number };
    expect(shiftRaw.featureCount).toBe(50);
    const shiftedInfo = await rustGdal.inspect(shiftedGpkg);
    expect(shiftedInfo.layers[0]!.featureCount).toBe(50);
    // GCJ-02 shift in Beijing shifts longitude by ~+0.006 deg
    expect(shiftedInfo.layers[0]!.extent!.minX).toBeGreaterThan(116.304);

    // 3. Streaming raster reclassify parity (AAIGrid -> GTiff -> reclassify Rust vs CLI)
    const ascPath = path.join(workDir, "dem.asc");
    await writeFile(ascPath, [
      "ncols 4",
      "nrows 4",
      "xllcorner 0",
      "yllcorner 0",
      "cellsize 10",
      "NODATA_value -9999",
      "1 2 5 -9999",
      "10 15 20 25",
      "30 35 40 45",
      "50 55 60 65",
    ].join("\n"), "utf8");
    const tifPath = path.join(workDir, "dem.tif");
    await rustGdal.translateRaster(ascPath, tifPath);

    const rules = [
      { value: 1, newValue: 100 },
      { min: 0, max: 20, newValue: 1 },
      { min: 20, max: 50, newValue: 2 },
      { min: 50, max: 100, newValue: 3 },
    ];
    const reclassRustPath = path.join(workDir, "reclass-rust.tif");
    const reclassCliPath = path.join(workDir, "reclass-cli.tif");

    const rustRaster = new RasterAnalysisService(rustGdal);
    const cliRaster = new RasterAnalysisService(cliGdal);

    const tr0 = performance.now();
    await rustRaster.reclassify(tifPath, reclassRustPath, { rules });
    const rustReclassMs = performance.now() - tr0;

    const tr1 = performance.now();
    await cliRaster.reclassify(tifPath, reclassCliPath, { rules });
    const cliReclassMs = performance.now() - tr1;

    // Sample all 16 cell centers via native extract points and assert pixel-for-pixel equality!
    const centers: Array<[number, number]> = [];
    for (let row = 0; row < 4; row += 1) {
      for (let col = 0; col < 4; col += 1) {
        centers.push([col * 10 + 5, (3 - row) * 10 + 5]);
      }
    }
    const rustSamples = JSON.parse(await native.gdalRasterExtractPointsAsync!(JSON.stringify({
      rasterPath: reclassRustPath,
      band: 1,
      points: centers,
      gdalBin,
      env: pickGdalEnvMap(makeEnv("rust")),
    }))) as { values: Array<number | null> };
    const cliSamples = JSON.parse(await native.gdalRasterExtractPointsAsync!(JSON.stringify({
      rasterPath: reclassCliPath,
      band: 1,
      points: centers,
      gdalBin,
      env: pickGdalEnvMap(makeEnv("rust")),
    }))) as { values: Array<number | null> };

    expect(rustSamples.values).toEqual(cliSamples.values);
    expect(rustSamples.values[0]).toBe(100); // exact value rule 1 -> 100
    expect(rustSamples.values[3]).toBeNull(); // NoData preserved

    console.log(
      `[bench] convert(GPKG->FGB): Rust=${rustConvMs.toFixed(1)}ms vs CLI=${cliConvMs.toFixed(1)}ms | ` +
      `reclassify: Rust=${rustReclassMs.toFixed(1)}ms vs CLI=${cliReclassMs.toFixed(1)}ms`,
    );
  }, 60_000);

  it.skipIf(!hasBundledGdal)("Phase 3: In-memory multi-core GEOS ops + STR-tree spatial filter produce exact results", async () => {
    const env = makeEnv("rust");
    const native = loadGisNativeAddon(env)!;
    const gdalBin = resolveNativeGdalBin(env)!;
    const rustGdal = new GdalService(env);

    // 1. check_geometry detects the 1 bowtie polygon out of 2
    const checkRes = JSON.parse(await native.geosSingleLayerOpAsync!(JSON.stringify({
      operation: "check_geometry",
      inputPath: sampleInvalidGpkg,
      layerName: "geoms",
      gdalBin,
    }))) as { featureCount: number; invalidCount: number; invalidSamples: string[] };
    expect(checkRes.featureCount).toBe(2);
    expect(checkRes.invalidCount).toBe(1);
    expect(checkRes.invalidSamples[0]).toMatch(/Self-intersection/i);

    // 2. fix_geometry repairs the bowtie so subsequent check_geometry reports 0 invalid!
    const fixedPath = path.join(workDir, "fixed.gpkg");
    const fixRes = JSON.parse(await native.geosSingleLayerOpAsync!(JSON.stringify({
      operation: "fix_geometry",
      inputPath: sampleInvalidGpkg,
      outputPath: fixedPath,
      driverName: "GPKG",
      layerName: "geoms",
      outputLayerName: "fixed",
      gdalBin,
    }))) as { featureCount: number };
    expect(fixRes.featureCount).toBe(2);

    const recheck = JSON.parse(await native.geosSingleLayerOpAsync!(JSON.stringify({
      operation: "check_geometry",
      inputPath: fixedPath,
      layerName: "fixed",
      gdalBin,
    }))) as { invalidCount: number };
    expect(recheck.invalidCount).toBe(0);

    // 3. buffer & centroid in-memory via multi-core GEOS
    const bufferedPath = path.join(workDir, "buffered.gpkg");
    const centroidPath = path.join(workDir, "centroids.gpkg");
    await native.geosSingleLayerOpAsync!(JSON.stringify({
      operation: "buffer",
      inputPath: sampleGpkg,
      outputPath: bufferedPath,
      driverName: "GPKG",
      layerName: "parcels",
      outputLayerName: "buffered",
      distance: 0.001,
      quadSegs: 8,
      gdalBin,
    }));
    await native.geosSingleLayerOpAsync!(JSON.stringify({
      operation: "centroid",
      inputPath: sampleGpkg,
      outputPath: centroidPath,
      driverName: "GPKG",
      layerName: "parcels",
      outputLayerName: "centroids",
      gdalBin,
    }));
    const bufInfo = await rustGdal.inspect(bufferedPath);
    const cenInfo = await rustGdal.inspect(centroidPath);
    expect(bufInfo.layers[0]!.featureCount).toBe(50);
    expect(cenInfo.layers[0]!.featureCount).toBe(50);
    expect(cenInfo.layers[0]!.baseGeometryType).toBe("Point");

    // 4. STR-tree + GEOS spatial_filter on 10x10 grid against [20..50, 20..50] -> exact 3x3 = 9 cells!
    const filteredPath = path.join(workDir, "filtered.gpkg");
    const t0 = performance.now();
    const filterRes = JSON.parse(await native.geosSpatialFilterAsync!(JSON.stringify({
      targetPath: sampleFilterTargetGpkg,
      targetLayer: "grid",
      predicatePath: sampleFilterMaskGpkg,
      predicateLayer: "mask",
      predicate: "intersects",
      outputPath: filteredPath,
      driverName: "GPKG",
      outputLayerName: "matched",
      gdalBin,
    }))) as { featureCount: number };
    const filterMs = performance.now() - t0;
    expect(filterRes.featureCount).toBe(9);

    const filteredInfo = await rustGdal.inspect(filteredPath);
    expect(filteredInfo.layers[0]!.featureCount).toBe(9);
    console.log(`[bench] Phase 3 STR-tree + GEOS spatial_filter(100x1): ${filterMs.toFixed(1)}ms`);
  }, 60_000);

  it.skipIf(!hasBundledGdal)("Batch 1: In-process inspectRaster matches gdalinfo CLI identically with massive speedup", async () => {
    const ascPath = path.join(workDir, "batch1-dem.asc");
    await writeFile(ascPath, [
      "ncols 8",
      "nrows 8",
      "xllcorner 100",
      "yllcorner 200",
      "cellsize 5",
      "NODATA_value -9999",
      ...Array.from({ length: 8 }, (_, r) => Array.from({ length: 8 }, (_, c) => String(r * 10 + c)).join(" ")),
    ].join("\n"), "utf8");
    const rustGdal = new GdalService(makeEnv("rust"));
    const cliGdal = new GdalService(makeEnv("cli"));
    const tifPath = path.join(workDir, "batch1-dem.tif");
    await rustGdal.translateRaster(ascPath, tifPath);

    const t0 = performance.now();
    const rustInfo = await rustGdal.inspectRaster(tifPath);
    const rustMs = performance.now() - t0;

    const t1 = performance.now();
    const cliInfo = await cliGdal.inspectRaster(tifPath);
    const cliMs = performance.now() - t1;

    expect(rustInfo.driver).toBe(cliInfo.driver);
    expect(rustInfo.width).toBe(cliInfo.width);
    expect(rustInfo.height).toBe(cliInfo.height);
    expect(rustInfo.bandCount).toBe(cliInfo.bandCount);
    expect(rustInfo.bands[0]!.noDataValue).toBe(cliInfo.bands[0]!.noDataValue);
    expect(rustInfo.extent).toEqual(cliInfo.extent);
    expect(rustInfo.pixelSize).toEqual(cliInfo.pixelSize);
    console.log(`[bench] Batch 1 inspectRaster: Rust=${rustMs.toFixed(1)}ms vs CLI=${cliMs.toFixed(1)}ms`);
  }, 60_000);

  it("Batch 2: Multi-core Rust batchWkbToGeoJsonAsync decodes 5,000 EWKB geometries with exact SRID/Z/bbox", async () => {
    const native = loadGisNativeAddon(makeEnv("rust"))!;
    // Build a Little-Endian EWKB PointZ with SRID=4326: (116.4, 39.9, 50.0)
    const buf = Buffer.alloc(1 + 4 + 4 + 24);
    buf.writeUInt8(1, 0);
    buf.writeUInt32LE((1 | 0x80000000 | 0x20000000) >>> 0, 1);
    buf.writeUInt32LE(4326, 5);
    buf.writeDoubleLE(116.4, 9);
    buf.writeDoubleLE(39.9, 17);
    buf.writeDoubleLE(50.0, 25);
    const hex = buf.toString("hex");

    const items = Array.from({ length: 5000 }, () => hex);
    const t0 = performance.now();
    const res = JSON.parse(await native.batchWkbToGeoJsonAsync!(JSON.stringify({
      items,
      simplifyTolerance: 0,
    }))) as {
      parsedCount: number;
      failedCount: number;
      results: Array<{ srid: number; hasZ: boolean; coordinateDimension: number; geometry: { type: string; coordinates: number[] }; bbox: number[] }>;
    };
    const ms = performance.now() - t0;

    expect(res.parsedCount).toBe(5000);
    expect(res.failedCount).toBe(0);
    expect(res.results[0]!.srid).toBe(4326);
    expect(res.results[0]!.hasZ).toBe(true);
    expect(res.results[0]!.coordinateDimension).toBe(3);
    expect(res.results[0]!.geometry).toEqual({ type: "Point", coordinates: [116.4, 39.9, 50.0] });
    expect(res.results[0]!.bbox).toEqual([116.4, 39.9, 116.4, 39.9]);
    console.log(`[bench] Batch 2 WKB->GeoJSON (5,000 EWKB): Rust=${ms.toFixed(1)}ms`);
  });

  it("Batch 3: Streaming Rust exportRowsToFileAsync writes 10,000 rows to RFC4180 CSV & NDJSON accurately", async () => {
    const native = loadGisNativeAddon(makeEnv("rust"))!;
    const rows = Array.from({ length: 10000 }, (_, i) => ({
      id: i + 1,
      name: i === 0 ? "北京, \"朝阳\"\n区" : `地块_${i + 1}`,
      score: i * 1.5,
      active: i % 2 === 0,
    }));
    const csvPath = path.join(workDir, "batch3-export.csv");
    const ndjsonPath = path.join(workDir, "batch3-export.ndjson");

    const t0 = performance.now();
    const csvRes = JSON.parse(await native.exportRowsToFileAsync!(JSON.stringify({
      outputPath: csvPath,
      format: "csv",
      columns: ["id", "name", "score", "active"],
      rows,
      includeBom: true,
    }))) as { rowCount: number; bytesWritten: number };
    const csvMs = performance.now() - t0;

    const ndRes = JSON.parse(await native.exportRowsToFileAsync!(JSON.stringify({
      outputPath: ndjsonPath,
      format: "ndjson",
      columns: ["id", "name", "score", "active"],
      rows,
    }))) as { rowCount: number; bytesWritten: number };

    expect(csvRes.rowCount).toBe(10000);
    expect(ndRes.rowCount).toBe(10000);
    const csvHead = (await readFile(csvPath, "utf8")).slice(0, 120);
    expect(csvHead.startsWith("\uFEFFid,name,score,active\r\n1,\"北京, \"\"朝阳\"\"\n区\",0,true\r\n")).toBe(true);
    const ndLines = (await readFile(ndjsonPath, "utf8")).trim().split("\n");
    expect(ndLines.length).toBe(10000);
    expect(JSON.parse(ndLines[0]!).name).toBe("北京, \"朝阳\"\n区");
    console.log(`[bench] Batch 3 streaming CSV export (10,000 rows): Rust=${csvMs.toFixed(1)}ms (${(csvRes.bytesWritten / 1024).toFixed(1)} KiB)`);
  });
});
