import { describe, expect, it } from "vitest";
import { buildPostgisProcessingSql } from "./postgis-processing.js";

describe("buildPostgisProcessingSql", () => {
  const base = {
    schema: "odd schema", table: "roads\"main", geometryColumn: "shape\"src", outputColumn: "result_geom",
    columns: [
      { name: "id", dataType: "integer" },
      { name: "name", dataType: "character varying" },
      { name: "shape\"src", dataType: "geometry" },
    ],
  };

  it("builds a safe buffer query using the selected geometry field", () => {
    expect(buildPostgisProcessingSql({ ...base, operation: "buffer", value: 250 })).toBe([
      'SELECT src.*, ST_Buffer(src."shape""src", 250) AS "result_geom"',
      'FROM "odd schema"."roads""main" AS src;',
    ].join("\n"));
  });

  it("builds topology-preserving simplify, centroid, and coordinate transform expressions", () => {
    expect(buildPostgisProcessingSql({ ...base, operation: "simplify", value: 0.5 })).toContain("ST_SimplifyPreserveTopology(src.\"shape\"\"src\", 0.5)");
    expect(buildPostgisProcessingSql({ ...base, operation: "centroid" })).toContain("ST_Centroid(src.\"shape\"\"src\")");
    expect(buildPostgisProcessingSql({ ...base, operation: "transform", value: 3857 })).toContain("ST_Transform(src.\"shape\"\"src\", 3857)");
  });

  it("generates clip SQL with a spatial join against an overlay layer", () => {
    const sql = buildPostgisProcessingSql({
      ...base, operation: "clip",
      overlay: { schema: "mask data", table: "zones", geometryColumn: "outline" },
    });
    expect(sql).toContain('ST_Intersection(src."shape""src", mask."outline") AS "result_geom"');
    expect(sql).toContain('JOIN "mask data"."zones" AS mask ON ST_Intersects(src."shape""src", mask."outline")');
    expect(sql).toContain("WHERE NOT ST_IsEmpty(");
  });

  it("dissolves all features or groups by a quoted attribute", () => {
    const all = buildPostgisProcessingSql({ ...base, operation: "dissolve" });
    const grouped = buildPostgisProcessingSql({ ...base, operation: "dissolve", groupBy: "region\"code" });
    expect(all).toContain("ST_UnaryUnion(ST_Collect(src.\"shape\"\"src\"))");
    expect(grouped).toContain('SELECT src."region""code", ST_UnaryUnion');
    expect(grouped).toContain('GROUP BY src."region""code"');
  });

  it("merges matching attributes and normalizes source geometries into one output field", () => {
    const sql = buildPostgisProcessingSql({
      ...base, operation: "merge",
      secondary: {
        schema: "other", table: "roads_2", geometryColumn: "geom", geography: true,
        columns: [
          { name: "id", dataType: "integer" },
          { name: "name", dataType: "character varying" },
          { name: "geom", dataType: "geography" },
          { name: "rank", dataType: "text" },
        ],
      },
    });
    expect(sql).toContain('SELECT src."id", src."name", src."shape""src" AS "result_geom"');
    expect(sql).toContain('SELECT other."id", other."name", (other."geom")::geometry AS "result_geom"');
    expect(sql).toContain('UNION ALL');
    expect(sql).not.toContain('"rank"');
  });

  it("adds polygonize and geometry validation or repair queries", () => {
    expect(buildPostgisProcessingSql({ ...base, operation: "polygonize" })).toContain("ST_Polygonize(src.\"shape\"\"src\")");
    const validate = buildPostgisProcessingSql({ ...base, operation: "validate" });
    expect(validate).toContain("ST_IsValidReason(src.\"shape\"\"src\") AS validity_reason");
    expect(validate).toContain("WHERE src.\"shape\"\"src\" IS NULL OR NOT ST_IsValid");
    expect(buildPostgisProcessingSql({ ...base, operation: "make-valid" })).toContain("ST_MakeValid(src.\"shape\"\"src\") AS \"result_geom\"");
  });

  it("uses geography-aware buffer and casts geography for planar operations", () => {
    const geography = { ...base, geography: true };
    expect(buildPostgisProcessingSql({ ...geography, operation: "buffer", value: 100 })).toContain('ST_Buffer(src."shape""src", 100)');
    expect(buildPostgisProcessingSql({ ...geography, operation: "simplify", value: 0.01 })).toContain('ST_SimplifyPreserveTopology((src."shape""src")::geometry, 0.01)');
  });

  it("rejects invalid numeric values and missing operands", () => {
    expect(() => buildPostgisProcessingSql({ ...base, operation: "buffer", value: NaN })).toThrow("有效的数值");
    expect(() => buildPostgisProcessingSql({ ...base, operation: "simplify", value: -1 })).toThrow("简化容差");
    expect(() => buildPostgisProcessingSql({ ...base, operation: "transform", value: 0 })).toThrow("目标 SRID");
    expect(() => buildPostgisProcessingSql({ ...base, operation: "clip" })).toThrow("叠加图层");
    expect(() => buildPostgisProcessingSql({ ...base, operation: "merge" })).toThrow("第二个图层");
    expect(() => buildPostgisProcessingSql({ ...base, outputColumn: "  ", operation: "buffer", value: 1 })).toThrow("输出几何列");
  });
});
