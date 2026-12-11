import { describe, expect, it } from "vitest";
import {
  buildCompletionIndex,
  isCitusShardTableName,
  queryCompletionIndex,
  type SqlCompletionSuggestion,
} from "./sql-completion";

describe("sql-completion index", () => {
  it("detects Citus shard table names", () => {
    expect(isCitusShardTableName("events_102008")).toBe(true);
    expect(isCitusShardTableName("roads_1020099")).toBe(true);
    expect(isCitusShardTableName("roads_2026")).toBe(false);
    expect(isCitusShardTableName("s217")).toBe(false);
  });

  it("matches prefix before substring and skips exact match", () => {
    const index = buildCompletionIndex([
      { label: "roads", kind: "table" },
      { label: "roads_buffer", kind: "table" },
      { label: "my_roads_v2", kind: "table" },
      { label: "ST_Buffer", kind: "function" },
    ]);
    const matches = queryCompletionIndex(index, "roads", 8);
    expect(matches.map((m) => m.label)).toEqual(["roads_buffer", "my_roads_v2"]);
  });

  it("filters Citus shard tables on large catalogs (>2000 tables) and queries fast", () => {
    const items: SqlCompletionSuggestion[] = [
      { label: "events", kind: "table" },
      { label: "road_segments", kind: "table" },
    ];
    for (let i = 0; i < 6000; i += 1) {
      items.push({ label: `events_${102000 + i}`, kind: "table" });
    }
    const index = buildCompletionIndex(items);
    expect(index.all.some((i) => i.label === "events_102008")).toBe(false);
    expect(index.all.some((i) => i.label === "events")).toBe(true);

    const start = performance.now();
    const matches = queryCompletionIndex(index, "ro", 8);
    const elapsedMs = performance.now() - start;
    expect(matches.map((m) => m.label)).toEqual(["road_segments"]);
    expect(elapsedMs).toBeLessThan(15);
  });
});
