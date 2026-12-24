import { describe, expect, it } from "vitest";
import { runSpatialEvalSuite } from "./benchmark-suite.js";

describe("Spatial Eval Harness (#9 Deterministic Benchmark Suite)", () => {
  const results = runSpatialEvalSuite();

  for (const item of results) {
    it(`[${item.id}] (${item.category}) ${item.name}`, () => {
      expect(item.passed, item.detail).toBe(true);
    });
  }

  it("achieves 100% deterministic pass rate across all Spatial Harness gates", () => {
    const failed = results.filter((r) => !r.passed);
    expect(failed).toEqual([]);
  });
});
