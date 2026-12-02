import { describe, expect, it } from "vitest";
import {
  buildPostgisAddGeometryColumnSql,
  buildPostgisConstraintSql,
  buildPostgisSpatialIndexSql,
  buildPostgisSpatialTableSql,
} from "./spatial-ddl.js";

describe("PostGIS spatial DDL drafts", () => {
  it("creates a spatial table, geometry column and optional GiST index", () => {
    expect(buildPostgisSpatialTableSql({
      schema: "public",
      table: "parcel",
      geometryColumn: "shape",
      geometryType: "MULTIPOLYGON",
      srid: 4326,
      dimension: 2,
      spatialIndex: true,
    })).toEqual([
      'CREATE TABLE "public"."parcel" ("id" BIGSERIAL PRIMARY KEY);',
      "SELECT AddGeometryColumn('public', 'parcel', 'shape', 4326, 'MULTIPOLYGON', 2);",
      'CREATE INDEX "sidx_parcel_shape" ON "public"."parcel" USING GIST ("shape");',
    ]);
  });

  it("escapes SQL identifiers and string literals", () => {
    expect(buildPostgisAddGeometryColumnSql({
      schema: "a'b",
      table: 'odd"table',
      geometryColumn: "shape's",
      geometryType: "POINT",
      srid: 0,
      dimension: 3,
      spatialIndex: false,
    })).toEqual(["SELECT AddGeometryColumn('a''b', 'odd\"table', 'shape''s', 0, 'POINT', 3);"]);
    expect(buildPostgisSpatialIndexSql("public", "parcel", "shape")).toContain("USING GIST");
  });

  it("generates primary-key and unique constraints for selected columns", () => {
    expect(buildPostgisConstraintSql("public", "parcel", "id", "primary-key"))
      .toBe('ALTER TABLE "public"."parcel" ADD PRIMARY KEY ("id");');
    expect(buildPostgisConstraintSql("public", "parcel", "external_id", "unique"))
      .toBe('ALTER TABLE "public"."parcel" ADD UNIQUE ("external_id");');
  });

  it("rejects invalid geometry types, SRIDs and dimensions", () => {
    const base = { schema: "public", table: "parcel", geometryColumn: "shape", spatialIndex: false };
    expect(() => buildPostgisAddGeometryColumnSql({ ...base, geometryType: "CURVE" as never, srid: 4326, dimension: 2 }))
      .toThrow("不支持的几何类型");
    expect(() => buildPostgisAddGeometryColumnSql({ ...base, geometryType: "POINT", srid: -1, dimension: 2 }))
      .toThrow("SRID 必须是非负整数");
    expect(() => buildPostgisAddGeometryColumnSql({ ...base, geometryType: "POINT", srid: 4326, dimension: 5 }))
      .toThrow("几何维度必须为 2、3 或 4");
  });
});
