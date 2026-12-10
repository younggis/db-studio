import { describe, expect, it } from "vitest";
import { formatSqlDocument } from "./sql-formatting";

describe("formatSqlDocument", () => {
  it("formats clauses and preserves string literals containing commas and keywords", () => {
    const raw = "select id, name, ST_AsText(geom) as wkt from public.roads where road = 'select from, where' and id > 10 order by id desc limit 100;";
    const formatted = formatSqlDocument(raw, "postgres");
    expect(formatted).toContain("SELECT\n  id,\n  name,\n  ST_AsText(geom) AS wkt");
    expect(formatted).toContain("\nFROM public.roads");
    expect(formatted).toContain("\nWHERE road = 'select from, where'");
    expect(formatted).toContain("\n  AND id > 10");
    expect(formatted).toContain("\nORDER BY id DESC");
    expect(formatted).toContain("\nLIMIT 100;");
  });
});
