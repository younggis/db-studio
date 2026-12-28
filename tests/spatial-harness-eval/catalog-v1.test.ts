import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { createGisToolRegistry } from "../../packages/gis-agent/src/tools/registry.js";

interface V1ToolSnapshotEntry {
  name: string;
  category: string;
  rustRisk: "L1" | "L2" | "L3";
  tsRisk: "L1" | "L2" | "L3";
  producesOutput: boolean;
  requiresDatabase: boolean;
}

interface V1Snapshot {
  schemaVersion: number;
  expectedCount: number;
  knownDifferences: Array<{
    tool: string;
    kind: string;
    rust: string;
    ts: string;
    note: string;
  }>;
  tools: V1ToolSnapshotEntry[];
}

const snapshotPath = path.resolve(
  import.meta.dirname,
  "fixtures/v1/gis-tools.json",
);

function loadSnapshot(): V1Snapshot {
  return JSON.parse(fs.readFileSync(snapshotPath, "utf8")) as V1Snapshot;
}

describe("V1 GIS tool catalog snapshot parity (T01)", () => {
  it("keeps exactly 63 unique built-in TS tools matching the V1 snapshot", () => {
    const snapshot = loadSnapshot();
    const registry = createGisToolRegistry();
    const actualList = registry.list();
    const actualNames = actualList.map((t) => t.name).sort();
    const expectedNames = snapshot.tools.map((t) => t.name).sort();

    expect(snapshot.expectedCount).toBe(63);
    expect(actualNames).toHaveLength(63);
    expect(new Set(actualNames).size).toBe(63);

    const missingInTs = expectedNames.filter((n) => !actualNames.includes(n));
    const extraInTs = actualNames.filter((n) => !expectedNames.includes(n));
    expect({ missingInTs, extraInTs }).toEqual({
      missingInTs: [],
      extraInTs: [],
    });
  });

  it("matches TS risk levels and explicitly tracks known Rust/TS differences", () => {
    const snapshot = loadSnapshot();
    const registry = createGisToolRegistry();

    const riskMismatches: Array<{ name: string; expected: string; actual: string }> = [];
    for (const entry of snapshot.tools) {
      const desc = registry.get(entry.name);
      expect(desc, `missing tool ${entry.name}`).toBeDefined();
      if (desc && desc.risk !== entry.tsRisk) {
        riskMismatches.push({
          name: entry.name,
          expected: entry.tsRisk,
          actual: desc.risk,
        });
      }
    }
    expect(riskMismatches).toEqual([]);

    // Known difference: gis_find_duplicates is L1 in Rust and L2 in TS.
    const dupDiff = snapshot.knownDifferences.find(
      (d) => d.tool === "gis_find_duplicates" && d.kind === "risk_level",
    );
    expect(dupDiff).toBeDefined();
    expect(registry.get("gis_find_duplicates")?.risk).toBe("L2");
  });

  it("counts plugin tools separately from the 63 built-in tools", () => {
    const baseRegistry = createGisToolRegistry();
    const withPlugin = createGisToolRegistry([
      {
        name: "gis_custom_plugin_probe",
        risk: "L1",
        description: "Test plugin tool",
        inputSchema: { type: "object", properties: {}, additionalProperties: false },
        execute: async () => ({ summary: "ok" }),
      },
    ]);
    expect(baseRegistry.list()).toHaveLength(63);
    expect(withPlugin.list()).toHaveLength(64);
    expect(withPlugin.has("gis_custom_plugin_probe")).toBe(true);
  });
});
