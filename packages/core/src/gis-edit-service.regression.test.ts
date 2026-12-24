import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { SqliteAdapter } from "@db-studio/database";
import {
  editLoadDbTable,
  editSaveDbNew,
  editWriteDbBack,
  validateReadonlySpatialQuery,
} from "./gis-edit-service.js";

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
});
