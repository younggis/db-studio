import { execFile } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { describe, expect, it } from "vitest";
import { SqliteAdapter, type DatabaseAdapter } from "@db-studio/database";
import { GdalService } from "@db-studio/gis";
import { CoreService } from "./index.js";
import {
  editExportFile,
  editLoadDbTable,
  editLoadFile,
  editLoadReferenceImage,
  editSaveDbNew,
  editWriteDbBack,
  geojsonToWkb,
  validateReadonlySpatialQuery,
} from "./gis-edit-service.js";

const execFileAsync = promisify(execFile);
const gdalBin = fileURLToPath(new URL("../../../apps/desktop/resources/gdal/bin", import.meta.url));
const fixtureDir = fileURLToPath(new URL("../../../tests/fixtures/gis-edit", import.meta.url));

describe("gis-edit-service adversarial regression probes", () => {
  it("preserves MultiPolygon with interior ring (hole), MultiPoint, and MultiLineString across save/load/write-back", async () => {
    const tmp = await mkdtemp(path.join(os.tmpdir(), "dbstudio-core-reg-multi-"));
    try {
      const dbPath = path.join(tmp, "multi.sqlite");
      const adapter = new SqliteAdapter({ path: dbPath });
      try {
        const multiPoly = {
          type: "MultiPolygon",
          coordinates: [
            [
              [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]],
              [[2, 2], [2, 8], [8, 8], [8, 2], [2, 2]],
            ],
            [
              [[20, 0], [25, 0], [25, 5], [20, 5], [20, 0]],
            ],
          ],
        };
        await editSaveDbNew(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "multi_polys",
          geometryColumn: "geom",
          srid: 4326,
          layer: {
            name: "multi_polys",
            geometryType: "MultiPolygon",
            crs: "EPSG:4326",
            fields: [{ name: "label", dataType: "string", nullable: true }],
            features: [
              { clientId: "mp1", geometry: multiPoly, properties: { label: "with_hole" } },
              { clientId: "mp2", geometry: null, properties: { label: null } },
            ],
          },
        });

        const loaded = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "multi_polys" });
        expect(loaded.features).toHaveLength(2);
        expect(loaded.features[0]?.geometry).toEqual(multiPoly);
        expect(loaded.features[1]?.geometry).toBeNull();
        expect(loaded.features[1]?.properties.label).toBeNull();

        await editSaveDbNew(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "multi_pts",
          geometryColumn: "geom",
          srid: 4326,
          layer: {
            name: "multi_pts",
            geometryType: "MultiPoint",
            crs: "EPSG:4326",
            fields: [{ name: "label", dataType: "string", nullable: true }],
            features: [
              { clientId: "p1", geometry: { type: "MultiPoint", coordinates: [[1, 2], [3, 4]] }, properties: { label: "pts" } },
            ],
          },
        });
        const loadedPts = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "multi_pts" });
        expect(loadedPts.features[0]?.geometry).toEqual({
          type: "MultiPoint",
          coordinates: [[1, 2], [3, 4]],
        });

        await editSaveDbNew(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "multi_lines",
          geometryColumn: "geom",
          srid: 4326,
          layer: {
            name: "multi_lines",
            geometryType: "MultiLineString",
            crs: "EPSG:4326",
            fields: [{ name: "label", dataType: "string", nullable: true }],
            features: [
              {
                clientId: "l1",
                geometry: { type: "MultiLineString", coordinates: [[[0, 0], [1, 1]], [[2, 2], [3, 3]]] },
                properties: { label: "lines" },
              },
            ],
          },
        });
        const loadedLines = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "multi_lines" });
        expect(loadedLines.features[0]?.geometry).toEqual({
          type: "MultiLineString",
          coordinates: [[[0, 0], [1, 1]], [[2, 2], [3, 3]]],
        });

        // Write-back on MultiPolygon table
        await editWriteDbBack(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "multi_polys",
          geometryColumn: "geom",
          srid: 4326,
          primaryKeys: loaded.primaryKeys,
          fields: loaded.fields,
          inserts: [],
          updates: [
            {
              clientId: loaded.features[1]!.clientId,
              primaryKeyValues: loaded.features[1]!.primaryKeyValues,
              geometry: multiPoly,
              properties: { label: "filled" },
            },
          ],
          deletes: [],
        });
        const reloaded = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "multi_polys" });
        expect(reloaded.features[1]?.geometry).toEqual(multiPoly);
      } finally {
        await adapter.close();
      }
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
  });

  it("rejects writable CTE / nested DML queries and accepts trailing semicolon + comment", () => {
    expect(() =>
      validateReadonlySpatialQuery("WITH deleted AS (DELETE FROM edit_points RETURNING *) SELECT * FROM deleted"),
    ).toThrow(/只读|DELETE|INSERT|UPDATE/i);
    expect(() =>
      validateReadonlySpatialQuery("WITH upd AS (UPDATE edit_points SET name='x' RETURNING *) SELECT * FROM upd"),
    ).toThrow(/只读|DELETE|INSERT|UPDATE/i);
    expect(() =>
      validateReadonlySpatialQuery("SELECT * FROM (DELETE FROM edit_points) t"),
    ).toThrow(/只读|DELETE|INSERT|UPDATE/i);

    expect(
      validateReadonlySpatialQuery("SELECT id, name, geom FROM edit_points; -- trailing comment"),
    ).toBe("SELECT id, name, geom FROM edit_points");
    expect(
      validateReadonlySpatialQuery("SELECT id, name, geom FROM edit_points; /* trailing block */"),
    ).toBe("SELECT id, name, geom FROM edit_points");
  });

  it("overwrites an existing plain SQLite table lacking geometry_columns metadata", async () => {
    const tmp = await mkdtemp(path.join(os.tmpdir(), "dbstudio-core-reg-plain-"));
    try {
      const dbPath = path.join(tmp, "plain.sqlite");
      const adapter = new SqliteAdapter({ path: dbPath });
      try {
        await adapter.query('CREATE TABLE "plain_tbl" (id INTEGER PRIMARY KEY, name TEXT, geom BLOB)');
        await editSaveDbNew(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "plain_tbl",
          geometryColumn: "geom",
          srid: 4326,
          overwrite: true,
          layer: {
            name: "plain_tbl",
            geometryType: "Point",
            crs: "EPSG:4326",
            fields: [{ name: "name", dataType: "string", nullable: true }],
            features: [
              { clientId: "p1", geometry: { type: "Point", coordinates: [116.3, 39.9] }, properties: { name: "ok" } },
            ],
          },
        });
        const loaded = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "plain_tbl" });
        expect(loaded.features).toHaveLength(1);
        expect(loaded.features[0]?.properties.name).toBe("ok");
      } finally {
        await adapter.close();
      }
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
  });

  it("filters reserved geom/geometry attribute fields on editLoadFile and roundtrips through editExportFile", async () => {
    const tmp = await mkdtemp(path.join(os.tmpdir(), "dbstudio-core-reg-reserved-geom-"));
    try {
      const inputPath = path.join(tmp, "with_reserved_geom.geojson");
      const outputGpkg = path.join(tmp, "roundtrip.gpkg");
      const outputGeoJson = path.join(tmp, "roundtrip.geojson");
      await writeFile(
        inputPath,
        JSON.stringify({
          type: "FeatureCollection",
          name: "reserved_geom_layer",
          features: [
            {
              type: "Feature",
              geometry: { type: "Point", coordinates: [116.4, 39.9] },
              properties: {
                geom: "POINT(0 0)",
                GEOMETRY: "extra",
                name: "valid_attr",
              },
            },
          ],
        }),
        "utf8",
      );

      const gis = new GdalService({ DBSTUDIO_GDAL_BIN: gdalBin });
      const loaded = await editLoadFile(gis, inputPath);
      expect(loaded.fields.map((f) => f.name)).toEqual(["name"]);
      expect(loaded.features).toHaveLength(1);
      expect(loaded.features[0]?.properties).toEqual({ name: "valid_attr" });
      expect(Object.hasOwn(loaded.features[0]!.properties, "geom")).toBe(false);
      expect(Object.hasOwn(loaded.features[0]!.properties, "GEOMETRY")).toBe(false);

      await editExportFile(gis, {
        layer: {
          name: loaded.name,
          geometryType: loaded.geometryType,
          crs: loaded.crs ?? "EPSG:4326",
          fields: loaded.fields,
          features: loaded.features,
        },
        outputPath: outputGpkg,
      });
      await editExportFile(gis, {
        layer: {
          name: loaded.name,
          geometryType: loaded.geometryType,
          crs: loaded.crs ?? "EPSG:4326",
          fields: loaded.fields,
          features: loaded.features,
        },
        outputPath: outputGeoJson,
      });

      const reloaded = await editLoadFile(gis, outputGpkg);
      expect(reloaded.fields.some((f) => /^(?:geom|geometry)$/i.test(f.name))).toBe(false);
      expect(reloaded.features).toHaveLength(1);
      expect(reloaded.features[0]?.properties.name).toBe("valid_attr");
      expect(reloaded.features[0]?.geometry).toEqual({ type: "Point", coordinates: [116.4, 39.9] });
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
  }, 30_000);

  it("resolves Oracle default schema from CURRENT_SCHEMA or connection config user when schema is omitted", async () => {
    const pointWkb = geojsonToWkb({ type: "Point", coordinates: [121.47, 31.23] });

    const createOracleStub = (opts: { configUser?: string; currentSchema?: string }) => {
      const seenSchemas: { findTable?: string; getTableColumns?: string; identityOwner?: string } = {};
      const stub = {
        ...(opts.configUser ? { config: { user: opts.configUser } } : {}),
        findTable: async (table: string, schema?: string) => {
          seenSchemas.findTable = schema;
          return { schema: schema ?? "", name: table, type: "table" as const };
        },
        getTableColumns: async (_table: string, schema?: string) => {
          seenSchemas.getTableColumns = schema;
          return [
            { name: "ID", dataType: "NUMBER", nullable: false, defaultValue: null, primaryKey: true, ordinalPosition: 1 },
            { name: "NAME", dataType: "VARCHAR2", nullable: true, defaultValue: null, primaryKey: false, ordinalPosition: 2 },
            { name: "SHAPE", dataType: "MDSYS.SDO_GEOMETRY", nullable: true, defaultValue: null, primaryKey: false, ordinalPosition: 3 },
          ];
        },
        query: async (sql: string, parameters: unknown[] = []) => {
          if (/SYS_CONTEXT\s*\(\s*'USERENV'\s*,\s*'CURRENT_SCHEMA'/i.test(sql)) {
            if (opts.currentSchema) {
              return { columns: ["schema"], rows: [{ schema: opts.currentSchema }], rowCount: 1 };
            }
            throw new Error("DUAL query disabled in stub");
          }
          if (/all_tab_identity_cols/i.test(sql)) {
            seenSchemas.identityOwner = String(parameters[0] ?? "");
            return { columns: ["name"], rows: [{ name: "ID" }], rowCount: 1 };
          }
          return {
            columns: ["ID", "NAME", "__dbstudio_geom_wkb", "__dbstudio_geom_srid", "__dbstudio_geom_gtype", "__dbstudio_geom_vertices"],
            rows: [
              {
                ID: 7,
                NAME: "shanghai",
                __dbstudio_geom_wkb: pointWkb,
                __dbstudio_geom_srid: 4326,
                __dbstudio_geom_gtype: 2001,
                __dbstudio_geom_vertices: null,
              },
            ],
            rowCount: 1,
          };
        },
      } as unknown as DatabaseAdapter;
      return { stub, seenSchemas };
    };

    const byCurrentSchema = createOracleStub({ currentSchema: "gis_owner" });
    const loadedA = await editLoadDbTable(byCurrentSchema.stub, "oracle", { schema: "", table: "CITIES" });
    expect(byCurrentSchema.seenSchemas).toEqual({
      findTable: "GIS_OWNER",
      getTableColumns: "GIS_OWNER",
      identityOwner: "GIS_OWNER",
    });
    expect(loadedA.schema).toBe("GIS_OWNER");
    expect(loadedA.fields.find((f) => f.name === "ID")?.autoGenerated).toBe(true);
    expect(loadedA.features[0]?.geometry).toEqual({ type: "Point", coordinates: [121.47, 31.23] });

    const byConfigUser = createOracleStub({ configUser: "scott" });
    const loadedB = await editLoadDbTable(byConfigUser.stub, "oracle", { table: "CITIES" });
    expect(byConfigUser.seenSchemas).toEqual({
      findTable: "SCOTT",
      getTableColumns: "SCOTT",
      identityOwner: "SCOTT",
    });
    expect(loadedB.schema).toBe("SCOTT");
    expect(loadedB.fields.find((f) => f.name === "ID")?.autoGenerated).toBe(true);
  });

  it("exports 0-feature layers when fields include fid/FID (including DB roundtrip auto-fid tables)", async () => {
    const tmp = await mkdtemp(path.join(os.tmpdir(), "dbstudio-core-reg-empty-fid-"));
    try {
      const gis = new GdalService({ DBSTUDIO_GDAL_BIN: gdalBin });

      // Direct 0-feature export with lowercase/uppercase fid field
      const emptyGpkg = path.join(tmp, "empty_fid.gpkg");
      await editExportFile(gis, {
        layer: {
          name: "empty_fid_layer",
          geometryType: "Polygon",
          crs: "EPSG:4326",
          fields: [
            { name: "fid", dataType: "integer", nullable: false, primaryKey: true, autoGenerated: true },
            { name: "name", dataType: "string", nullable: true },
          ],
          features: [],
        },
        outputPath: emptyGpkg,
      });
      const reloaded = await editLoadFile(gis, emptyGpkg);
      expect(reloaded.features).toHaveLength(0);
      expect(reloaded.fields.some((f) => f.name === "name")).toBe(true);

      // DB table auto-created with fid -> editLoadDbTable -> 0-feature editExportFile
      const dbPath = path.join(tmp, "saved.gpkg");
      const adapter = new SqliteAdapter({ path: dbPath });
      try {
        await editSaveDbNew(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "pts_auto_fid",
          geometryColumn: "geom",
          srid: 4326,
          layer: {
            name: "pts_auto_fid",
            geometryType: "Point",
            crs: "EPSG:4326",
            fields: [{ name: "name", dataType: "string", nullable: true }],
            features: [{ clientId: "p1", geometry: { type: "Point", coordinates: [116.3, 39.9] }, properties: { name: "a" } }],
          },
        });
        const fromDb = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "pts_auto_fid" });
        const zeroOut = path.join(tmp, "db_zero.geojson");
        await editExportFile(gis, {
          layer: {
            name: fromDb.name,
            geometryType: fromDb.geometryType,
            crs: fromDb.crs ?? "EPSG:4326",
            fields: fromDb.fields,
            features: [],
          },
          outputPath: zeroOut,
        });
        const reloadedZero = await editLoadFile(gis, zeroOut);
        expect(reloadedZero.features).toHaveLength(0);
      } finally {
        await adapter.close();
      }
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
  }, 30_000);

  it("preserves composite primary keys across editSaveDbNew -> editLoadDbTable", async () => {
    const tmp = await mkdtemp(path.join(os.tmpdir(), "dbstudio-core-reg-comp-pk-"));
    try {
      const dbPath = path.join(tmp, "comp.sqlite");
      const adapter = new SqliteAdapter({ path: dbPath });
      try {
        await editSaveDbNew(adapter, "sqlite", dbPath, {
          schema: "main",
          table: "comp_out",
          geometryColumn: "geom",
          srid: 4326,
          layer: {
            name: "comp_out",
            geometryType: "Point",
            crs: "EPSG:4326",
            fields: [
              { name: "k1", dataType: "string", nullable: false, primaryKey: true },
              { name: "k2", dataType: "integer", nullable: false, primaryKey: true },
            ],
            features: [
              { clientId: "c1", geometry: { type: "Point", coordinates: [116.3, 39.9] }, properties: { k1: "A", k2: 1 } },
            ],
          },
        });
        const reloaded = await editLoadDbTable(adapter, "sqlite", { schema: "main", table: "comp_out" });
        expect(reloaded.primaryKeys).toEqual(["k1", "k2"]);
      } finally {
        await adapter.close();
      }
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
  });

  it("allows REPLACE(...) calls, DML inside string literals/quoted identifiers, and enforces ref-image & engine guards", async () => {
    expect(validateReadonlySpatialQuery("SELECT 'DELETE FROM t' AS s, REPLACE(name, 'a', 'b') AS r, geom FROM t")).toContain("REPLACE(");
    expect(validateReadonlySpatialQuery('SELECT "delete", [update], `insert`, geom FROM t; -- ok')).toBe('SELECT "delete", [update], `insert`, geom FROM t');

    const tmp = await mkdtemp(path.join(os.tmpdir(), "dbstudio-core-reg-ref-"));
    try {
      const gis = new GdalService({ DBSTUDIO_GDAL_BIN: gdalBin });
      const tifPath = path.join(tmp, "ref.tif");
      await execFileAsync(path.join(gdalBin, "gdal_translate.exe"), [
        "-of", "GTiff",
        path.join(fixtureDir, "georef_grid_200x100.png"),
        tifPath,
      ], { env: { ...process.env, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` } });
      const tifLoaded = await editLoadReferenceImage(gis, tifPath);
      expect(tifLoaded.format).toBe("png");
      expect(tifLoaded.width).toBeGreaterThan(0);

      const badPng = path.join(tmp, "bad.png");
      await writeFile(badPng, Buffer.from("not-a-png"));
      await expect(editLoadReferenceImage(gis, badPng)).rejects.toThrow(/PNG/);

      const bigDimPng = path.join(tmp, "big_dim.png");
      await writeFile(bigDimPng, Buffer.from([
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a,
        0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x13, 0x88, 0x00, 0x00, 0x13, 0x88,
        0x08, 0x02, 0x00, 0x00, 0x00,
      ]));
      await expect(editLoadReferenceImage(gis, bigDimPng)).rejects.toThrow(/4096px/);

      for (const svc of [
        CoreService.fromRedisConfig({ host: "127.0.0.1", port: 6379 }),
        CoreService.fromDuckDbConfig({ path: ":memory:" }),
        CoreService.fromClickHouseConfig({ host: "127.0.0.1", port: 8123 }),
        CoreService.fromTrinoConfig({ host: "127.0.0.1", port: 8080, user: "t", catalog: "c", schema: "s" }),
        CoreService.fromElasticsearchConfig({ host: "127.0.0.1", port: 9200 }),
      ]) {
        await expect(svc.editLoadDbTable({ table: "t" })).rejects.toThrow(/不支持空间图层编辑/);
      }
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
  }, 30_000);
});
