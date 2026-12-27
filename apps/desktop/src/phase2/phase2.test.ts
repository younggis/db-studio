import { beforeEach, describe, expect, it } from "vitest";
import { diffResultSnapshots, type PinnedResultSnapshot } from "./result-diff";
import { profileColumn } from "./column-profile";
import {
  bindParameterizedSql,
  extractSqlParameters,
  sanitizeTemplateForStorage,
} from "./parameterized-sql";
import { joinLocalWithQueryResult, parseCsvToDataset } from "./local-file-query";
import {
  duplicateExchangeProfile,
  preflightExchangeProfile,
  type GisExchangeProfile,
} from "./exchange-profiles";

describe("Phase 2 — B1 Result Pinning & Snapshot Diff", () => {
  const base: PinnedResultSnapshot = {
    resultId: "r1",
    label: "修复前",
    capturedAt: 1000,
    columns: ["road_id", "name", "length_m", "note"],
    rows: [
      { road_id: 1, name: "A路", length_m: 100.0001, note: null },
      { road_id: 2, name: "B路", length_m: 200, note: "" },
      { road_id: 3, name: "C路", length_m: 300, note: "old" },
    ],
    truncated: false,
  };

  it("ignores row reordering, respects float tolerance, and distinguishes NULL vs empty string", () => {
    const reordered: PinnedResultSnapshot = {
      ...base,
      resultId: "r2",
      label: "修复后",
      rows: [
        { road_id: 3, name: "C路", length_m: 300, note: "new" },
        { road_id: 2, name: "B路", length_m: 200, note: null }, // "" -> null MUST be detected
        { road_id: 1, name: "A路", length_m: 100.0002, note: null }, // within 0.001 tolerance
      ],
    };

    const report = diffResultSnapshots(base, reordered, {
      keyColumns: ["road_id"],
      floatTolerance: 0.001,
    });
    expect(report.added).toHaveLength(0);
    expect(report.removed).toHaveLength(0);
    expect(report.unchangedCount).toBe(1); // road_id = 1
    expect(report.modified).toHaveLength(2); // road_id = 2 and 3
  });

  it("reports duplicate/null keys as anomalies and blocks false deletions on truncated previews", () => {
    const truncatedAfter: PinnedResultSnapshot = {
      ...base,
      resultId: "r3",
      truncated: true,
      rows: [
        { road_id: 1, name: "A路", length_m: 100.0001, note: null },
        { road_id: 1, name: "A路重复", length_m: 100.0001, note: null },
        { road_id: null, name: "空键", length_m: 0, note: null },
      ],
    };
    const report = diffResultSnapshots(base, truncatedAfter, { keyColumns: ["road_id"] });
    expect(report.indeterminateDueToTruncation).toBe(true);
    expect(report.removed).toHaveLength(0); // never falsely reports road_id 2 & 3 as deleted
    expect(report.anomalies.map((a) => a.reason)).toEqual(["duplicate-key", "null-key"]);
  });
});

describe("Phase 2 — B2 Column Profiling", () => {
  it("computes missing rate, top values, quantiles, histogram, and explicit scope", () => {
    const rows = [
      { score: 10, day: "2026-12-01" },
      { score: 20, day: "2026-12-01" },
      { score: 30, day: "2026-12-02" },
      { score: 40, day: "2026-12-02" },
      { score: null, day: "2026-12-02" },
    ];
    const p = profileColumn(rows, "score", { scope: "sampled-preview" });
    expect(p.scope).toBe("sampled-preview");
    expect(p.missingRate).toBeCloseTo(0.2);
    expect(p.quantiles?.p50).toBe(25);
    expect(p.histogram && p.histogram.length).toBeGreaterThan(0);

    const t = profileColumn(rows, "day");
    expect(t.timeDistribution).toEqual([
      { bucket: "2026-12-01", count: 2 },
      { bucket: "2026-12-02", count: 3 },
    ]);
  });
});

describe("Phase 2 — B3 Parameterized SQL", () => {
  it("extracts parameters while ignoring ::casts, binds safely, blocks missing params, and strips secrets", () => {
    const sql = "SELECT * FROM {{tbl}} WHERE status IN (:statuses) AND created_at >= :start::date AND city = 'a:b'";
    expect(extractSqlParameters(sql)).toEqual(["tbl", "statuses", "start"]);

    const bound = bindParameterizedSql(
      sql,
      [
        { name: "tbl", type: "identifier", required: true },
        { name: "statuses", type: "multi-select", required: true },
        { name: "start", type: "date", required: true },
      ],
      { tbl: "public.roads", statuses: ["open", "fixed"], start: "2026-01-01" },
      "postgres",
    );
    expect(bound.boundSql).toContain(`"public"."roads"`);
    expect(bound.boundSql).toContain(`$1, $2`);
    expect(bound.boundValues).toEqual(["open", "fixed", "2026-01-01"]);

    expect(() =>
      bindParameterizedSql("SELECT * FROM t WHERE id = :id", [{ name: "id", type: "number", required: true }], {}),
    ).toThrow(/缺少必填参数/);

    const sanitized = sanitizeTemplateForStorage({
      id: "t1",
      name: "Auth check",
      sql: "SELECT :api_password",
      params: [{ name: "api_password", type: "string", defaultValue: "top-secret" }],
      updatedAt: 1,
    });
    expect(sanitized.params[0]?.defaultValue).toBeUndefined();
    expect(sanitized.params[0]?.sensitive).toBe(true);
  });
});

describe("Phase 2 — B4 Local File Query & Multi-Source Join", () => {
  it("parses CSV with type inference, skipped row accounting, and joins with DB results", () => {
    const csv = "road_id,grade,length\n1,A,12.5\n2,B,30.0\nbad_row_only_one_col\n";
    const ds = parseCsvToDataset("roads.csv", csv);
    expect(ds.inferredTypes).toEqual({ road_id: "integer", grade: "string", length: "number" });
    expect(ds.skippedRows).toBe(1);

    const joined = joinLocalWithQueryResult(
      [{ road_id: 1, name: "长安街" }, { road_id: 99, name: "未知路" }],
      ["road_id", "name"],
      ds,
      { leftKey: "road_id", rightKey: "road_id", joinType: "left" },
    );
    expect(joined.rows).toHaveLength(2);
    expect(joined.rows[0]?.grade).toBe("A");
    expect(joined.rows[1]?.grade).toBeNull();
  });
});

describe("Phase 2 — B5 GIS Exchange Profiles", () => {
  beforeEach(() => undefined);

  it("duplicates profile cleanly and triggers preflight reconfirmation on schema/target/overwrite changes", () => {
    const profile: GisExchangeProfile = {
      id: "p1",
      name: "道路入库方案",
      encoding: "UTF-8",
      sourceCrs: "EPSG:4326",
      targetCrs: "EPSG:4326",
      writeStrategy: "overwrite",
      targetConnectionId: "conn-1",
      targetTable: "public.roads",
      geomColumn: "geom",
      checkGeometry: true,
      fixInvalidGeometry: true,
      createSpatialIndex: true,
      fieldMappings: [
        { sourceField: "road_id", targetField: "road_id", include: true },
        { sourceField: "old_col", targetField: "old_col", include: true },
      ],
      history: [{ at: 1, sourcePath: "a.shp", targetConnectionId: "conn-1", targetTable: "public.roads", status: "succeeded" }],
      updatedAt: 1,
    };

    const copy = duplicateExchangeProfile(profile);
    expect(copy.id).not.toBe(profile.id);
    expect(copy.history).toHaveLength(0);

    const diff = preflightExchangeProfile(profile, ["road_id", "new_col"], {
      connectionId: "conn-2",
      table: "public.roads_v2",
    });
    expect(diff.needsReconfirmation).toBe(true);
    expect(diff.missingSourceFields).toEqual(["old_col"]);
    expect(diff.addedSourceFields).toEqual(["new_col"]);
    expect(diff.targetChanged).toBe(true);
    expect(diff.overwriteWarning).toBe(true);
  });
});
