import assert from "node:assert/strict";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CoreService } from "../../packages/core/dist/index.js";
import { loadGisNativeAddon } from "../../packages/gis/dist/index.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");
const fixtureDir = path.join(repoRoot, "tests", "fixtures", "gis-edit");
const gdalBin = path.join(repoRoot, "apps", "desktop", "resources", "gdal", "bin");

function makeEnv(engineMode, sqlitePath) {
  return {
    ...process.env,
    DBSTUDIO_DATABASE_TYPE: "sqlite",
    DBSTUDIO_SQLITE_PATH: sqlitePath,
    DBSTUDIO_GDAL_BIN: gdalBin,
    DBSTUDIO_GIS_ENGINE: engineMode,
    PATH: [gdalBin, process.env.PATH].filter(Boolean).join(path.delimiter),
  };
}

const tempDir = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-edit-e2e-"));

try {
  const dbPath = path.join(tempDir, "sample_spatial.sqlite");
  await copyFile(path.join(fixtureDir, "sample_spatial.sqlite"), dbPath);

  const hasNative = Boolean(loadGisNativeAddon(makeEnv("auto", dbPath)));
  const engineModes = hasNative ? ["rust", "cli"] : ["cli"];

  // -------------------------------------------------------------------------
  // 1. Reference Image Loading (R2)
  // -------------------------------------------------------------------------
  const coreDefault = CoreService.fromEnvironment(makeEnv(engineModes[0], dbPath));
  const refImg = await coreDefault.editLoadReferenceImage(
    path.join(fixtureDir, "georef_grid_200x100.png"),
  );
  assert.equal(refImg.width, 200);
  assert.equal(refImg.height, 100);
  assert.equal(refImg.format, "png");
  assert.ok(refImg.dataUrl.startsWith("data:image/png;base64,"));
  console.log("[OK] editLoadReferenceImage verified (200x100 png)");

  // -------------------------------------------------------------------------
  // 2. Vector File Load & Multi-Format Export Roundtrip (AC-1 & AC-4)
  //    Verified under BOTH native addon AND DBSTUDIO_GIS_ENGINE=cli
  // -------------------------------------------------------------------------
  for (const mode of engineModes) {
    const svc = CoreService.fromEnvironment(makeEnv(mode, dbPath));

    const loadedPts = await svc.editLoadFile(path.join(fixtureDir, "edit_points.geojson"));
    assert.equal(loadedPts.sourceKind, "vector_file");
    assert.equal(loadedPts.geometryType, "Point");
    assert.equal(loadedPts.features.length, 4);
    assert.equal(loadedPts.features[0].properties.name, "观测点A");

    const loadedLines = await svc.editLoadFile(path.join(fixtureDir, "edit_lines.geojson"));
    assert.equal(loadedLines.geometryType, "LineString");
    assert.equal(loadedLines.features.length, 3);

    const loadedPolys = await svc.editLoadFile(path.join(fixtureDir, "edit_polygons.geojson"));
    assert.equal(loadedPolys.geometryType, "Polygon");
    assert.equal(loadedPolys.features.length, 2);

    // New custom-schema polygon layer -> export to .geojson, .gpkg, .shp, .fgb -> re-read & assert
    const customLayer = {
      name: `custom_${mode}`,
      geometryType: "Polygon",
      crs: "EPSG:4326",
      fields: [
        { name: "name", dataType: "string", nullable: false },
        { name: "level", dataType: "integer", nullable: false },
        { name: "score", dataType: "real", nullable: true },
        { name: "active", dataType: "boolean", nullable: false },
      ],
      features: [
        {
          clientId: "c1",
          geometry: {
            type: "Polygon",
            coordinates: [[[116.31, 39.91], [116.35, 39.91], [116.35, 39.94], [116.31, 39.94], [116.31, 39.91]]],
          },
          properties: { name: "新建地块甲", level: 3, score: 94.25, active: true },
        },
        {
          clientId: "c2",
          geometry: {
            type: "Polygon",
            coordinates: [[[116.36, 39.91], [116.39, 39.91], [116.39, 39.93], [116.36, 39.91]]],
          },
          properties: { name: "新建地块乙", level: 5, score: 77.5, active: false },
        },
      ],
    };

    for (const ext of ["geojson", "gpkg", "shp", "fgb"]) {
      const outPath = path.join(tempDir, `out_${mode}.${ext}`);
      const exp = await svc.editExportFile({
        layer: customLayer,
        outputPath: outPath,
        targetLayerName: `out_${mode}`,
        ...(ext === "shp" ? { targetEncoding: "UTF-8" } : {}),
      });
      assert.equal(exp.ok, true);

      const reRead = await svc.editLoadFile(outPath, ext === "shp" ? { sourceEncoding: "UTF-8" } : {});
      assert.equal(reRead.features.length, 2, `mode=${mode} ext=${ext} feature count`);
      assert.equal(reRead.geometryType, "Polygon", `mode=${mode} ext=${ext} geom type`);
      const fJia = reRead.features.find((f) => f.properties.name === "新建地块甲");
      const fYi = reRead.features.find((f) => f.properties.name === "新建地块乙");
      assert.ok(fJia, `mode=${mode} ext=${ext} missing 新建地块甲`);
      assert.ok(fYi, `mode=${mode} ext=${ext} missing 新建地块乙`);
      assert.equal(Number(fJia.properties.level), 3, `mode=${mode} ext=${ext} integer`);
      assert.ok(Math.abs(Number(fJia.properties.score) - 94.25) < 1e-6);
      assert.equal(fJia.geometry.type, "Polygon");
      assert.equal(Number(fYi.properties.level), 5);
    }

    // 0-feature schema-preserving export (.gpkg)
    const emptyPath = path.join(tempDir, `empty_${mode}.gpkg`);
    await svc.editExportFile({
      layer: { ...customLayer, name: `empty_${mode}`, features: [] },
      outputPath: emptyPath,
      targetLayerName: `empty_${mode}`,
    });
    const reEmpty = await svc.editLoadFile(emptyPath);
    assert.equal(reEmpty.features.length, 0);
    assert.equal(reEmpty.geometryType, "Polygon");
    for (const fName of ["name", "level", "score", "active"]) {
      assert.ok(reEmpty.fields.some((f) => f.name === fName), `missing empty schema field ${fName}`);
    }
    console.log(`[OK] File load/export roundtrip verified for engine=${mode}`);
  }

  // -------------------------------------------------------------------------
  // 3. Database Load Table / Query, Save as New Table & Write Back (AC-2 & AC-4)
  // -------------------------------------------------------------------------
  const dbSvc = CoreService.fromEnvironment(makeEnv("auto", dbPath));

  // Load Point, LineString, Polygon & Composite-PK tables
  const dbPts = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_points" });
  assert.equal(dbPts.sourceKind, "database_table");
  assert.deepEqual(dbPts.primaryKeys, ["id"]);
  assert.equal(dbPts.features.length, 4);
  assert.equal(dbPts.srid, 4326);

  const dbLines = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_lines" });
  assert.equal(dbLines.geometryType, "LineString");
  assert.equal(dbLines.features.length, 3);

  const dbPolys = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_polygons" });
  assert.equal(dbPolys.geometryType, "Polygon");
  assert.equal(dbPolys.features.length, 2);

  const dbComp = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_composite_items" });
  assert.deepEqual(dbComp.primaryKeys, ["region_code", "item_id"]);
  assert.equal(dbComp.features.length, 3);

  // Read-only query load + truncation + DML rejection
  const qRes = await dbSvc.editLoadDbQuery({
    sql: "SELECT id, name, score, geom FROM edit_points ORDER BY id;",
    limit: 2,
  });
  assert.equal(qRes.sourceKind, "database_query");
  assert.equal(qRes.features.length, 2);
  assert.equal(qRes.truncated, true);
  assert.ok(qRes.omittedRows >= 1);

  await assert.rejects(
    () => dbSvc.editLoadDbQuery({ sql: "DELETE FROM edit_points" }),
    /SELECT|WITH|只读|查询/i,
  );

  // Save as new table -> leaves edit_polygons untouched
  const saveNewRes = await dbSvc.editSaveDbNew({
    schema: "main",
    table: "saved_new_polygons",
    geometryColumn: "geom",
    srid: 4326,
    overwrite: false,
    layer: {
      name: "saved_new_polygons",
      geometryType: "Polygon",
      crs: "EPSG:4326",
      fields: [
        { name: "name", dataType: "string", nullable: false },
        { name: "parcel_no", dataType: "integer", nullable: false },
        { name: "area_ha", dataType: "real", nullable: true },
        { name: "approved", dataType: "boolean", nullable: false },
      ],
      features: [
        {
          clientId: "s1",
          geometry: {
            type: "Polygon",
            coordinates: [[[116.31, 39.91], [116.34, 39.91], [116.34, 39.94], [116.31, 39.94], [116.31, 39.91]]],
          },
          properties: { name: "新表地块", parcel_no: 3001, area_ha: 21.5, approved: true },
        },
      ],
    },
  });
  assert.equal(saveNewRes.insertedRows, 1);

  await assert.rejects(
    () => dbSvc.editSaveDbNew({
      schema: "main",
      table: "saved_new_polygons",
      overwrite: false,
      layer: {
        name: "saved_new_polygons",
        geometryType: "Polygon",
        crs: "EPSG:4326",
        fields: [{ name: "name", dataType: "string", nullable: false }],
        features: [],
      },
    }),
  );

  const reloadedSaved = await dbSvc.editLoadDbTable({ schema: "main", table: "saved_new_polygons" });
  assert.equal(reloadedSaved.features.length, 1);
  assert.equal(reloadedSaved.features[0].properties.name, "新表地块");

  const origPolysAfter = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_polygons" });
  assert.equal(origPolysAfter.features.length, 2);
  assert.deepEqual(origPolysAfter.features, dbPolys.features);

  // Write-back on edit_points (auto PK insert + update + delete)
  const firstPt = dbPts.features[0];
  const lastPt = dbPts.features[3];
  const wbPts = await dbSvc.editWriteDbBack({
    schema: "main",
    table: "edit_points",
    geometryColumn: "geom",
    srid: 4326,
    primaryKeys: dbPts.primaryKeys,
    fields: dbPts.fields,
    inserts: [
      {
        clientId: "wb_ins_1",
        geometry: { type: "Point", coordinates: [116.395, 39.945] },
        properties: { name: "写回新增点", code: "PT-05", level: 4, score: 88.5, active: 1 },
      },
    ],
    updates: [
      {
        clientId: firstPt.clientId,
        primaryKeyValues: firstPt.primaryKeyValues,
        geometry: { type: "Point", coordinates: [116.322, 39.942] },
        properties: { ...firstPt.properties, name: "观测点A_写回", score: 99.0 },
      },
    ],
    deletes: [{ primaryKeyValues: lastPt.primaryKeyValues }],
  });
  assert.equal(wbPts.inserted, 1);
  assert.equal(wbPts.updated, 1);
  assert.equal(wbPts.deleted, 1);
  assert.equal(Number(wbPts.refreshedPrimaryKeys[0]?.primaryKeyValues?.id), 5);

  const dbPtsAfter = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_points" });
  assert.equal(dbPtsAfter.features.length, 4);
  assert.equal(dbPtsAfter.features[0].properties.name, "观测点A_写回");
  assert.deepEqual(dbPtsAfter.features[0].geometry.coordinates, [116.322, 39.942]);
  assert.ok(dbPtsAfter.features.some((f) => Number(f.primaryKeyValues?.id) === 5));
  assert.ok(!dbPtsAfter.features.some((f) => Number(f.primaryKeyValues?.id) === 4));

  // Write-back on composite PK table + atomic rollback check
  const wbComp = await dbSvc.editWriteDbBack({
    schema: "main",
    table: "edit_composite_items",
    geometryColumn: "geom",
    srid: 4326,
    primaryKeys: dbComp.primaryKeys,
    fields: dbComp.fields,
    inserts: [
      {
        clientId: "c_ins",
        primaryKeyValues: { region_code: "BJ-SOUTH", item_id: 102 },
        geometry: { type: "Point", coordinates: [116.355, 39.915] },
        properties: { region_code: "BJ-SOUTH", item_id: 102, label: "南部二号点", weight: 4.5, verified: 1 },
      },
    ],
    updates: [
      {
        clientId: "c_upd",
        primaryKeyValues: { region_code: "BJ-NORTH", item_id: 101 },
        geometry: { type: "Point", coordinates: [116.326, 39.943] },
        properties: { region_code: "BJ-NORTH", item_id: 101, label: "北部一号点_更新", weight: 9.25, verified: 1 },
      },
    ],
    deletes: [{ primaryKeyValues: { region_code: "BJ-NORTH", item_id: 102 } }],
  });
  assert.equal(wbComp.inserted, 1);
  assert.equal(wbComp.updated, 1);
  assert.equal(wbComp.deleted, 1);

  await assert.rejects(() => dbSvc.editWriteDbBack({
    schema: "main",
    table: "edit_composite_items",
    geometryColumn: "geom",
    srid: 4326,
    primaryKeys: dbComp.primaryKeys,
    fields: dbComp.fields,
    inserts: [
      {
        clientId: "c_rb",
        primaryKeyValues: { region_code: "BJ-SOUTH", item_id: 103 },
        geometry: { type: "Point", coordinates: [116.36, 39.92] },
        properties: { region_code: "BJ-SOUTH", item_id: 103, label: "应回滚", weight: 1.0, verified: 0 },
      },
    ],
    updates: [
      {
        clientId: "c_bad",
        primaryKeyValues: { region_code: "NO-SUCH", item_id: 999 },
        geometry: { type: "Point", coordinates: [116.36, 39.92] },
        properties: { region_code: "NO-SUCH", item_id: 999, label: "不存在", weight: 1.0, verified: 0 },
      },
    ],
    deletes: [],
  }));

  const dbCompFinal = await dbSvc.editLoadDbTable({ schema: "main", table: "edit_composite_items" });
  assert.equal(dbCompFinal.features.length, 3);
  assert.ok(!dbCompFinal.features.some((f) => f.primaryKeyValues?.item_id === 103));
  assert.equal(
    dbCompFinal.features.find((f) => f.primaryKeyValues?.region_code === "BJ-SOUTH" && f.primaryKeyValues?.item_id === 101)?.properties?.label,
    "南部一号点",
  );
  console.log("[OK] DB load/save-new/write-back (auto PK + composite PK + rollback) verified");

  // Unsupported engine rejection
  const duckSvc = CoreService.fromDuckDbConfig({ path: ":memory:" });
  await assert.rejects(
    () => duckSvc.editLoadDbTable({ table: "anything" }),
    /不支持空间图层编辑/,
  );
  console.log("[OK] Unsupported engine rejection verified");
} finally {
  await rm(tempDir, { recursive: true, force: true });
}
