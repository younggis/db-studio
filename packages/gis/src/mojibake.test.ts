import { describe, expect, it } from "vitest";
import { readFile } from "node:fs/promises";
import {
  GisEncodingBlockedError,
  analyzeTextMojibake,
  planEncodingRepair,
  type MojibakeStatus,
} from "./encoding.js";

interface MojibakeFixtureCase {
  name?: string;
  input: string;
  status: MojibakeStatus;
  expected?: string;
  kind?: string;
}

interface MojibakeFixture {
  cases: MojibakeFixtureCase[];
}

async function loadFixture(): Promise<MojibakeFixture> {
  const raw = await readFile(new URL("../../../tests/fixtures/encoding/mojibake-cases.json", import.meta.url), "utf8");
  return JSON.parse(raw) as MojibakeFixture;
}

describe("mojibake text analysis", () => {
  it("matches every shared fixture case", async () => {
    const { cases } = await loadFixture();
    expect(cases.length).toBeGreaterThan(0);

    for (const fixture of cases) {
      const finding = analyzeTextMojibake(fixture.input);
      const label = fixture.name ?? JSON.stringify(fixture.input);
      expect(finding.status, label).toBe(fixture.status);
      expect(finding.confidence, label).toBeGreaterThanOrEqual(0);
      expect(finding.confidence, label).toBeLessThanOrEqual(1);
      if (fixture.kind !== undefined) expect(finding.kind, label).toBe(fixture.kind);

      if (fixture.status === "repaired") {
        expect(fixture.expected, `${label} fixture expected`).toBeDefined();
        expect(finding.repairedText, label).toBe(fixture.expected);
        expect(finding.kind, label).toBeTruthy();
      } else {
        expect(finding.repairedText, label).toBeUndefined();
      }

      if (fixture.status === "irrecoverable") {
        expect(finding.kind, label).toBeTruthy();
      }
    }
  });

  it("blocks an isolated replacement character as irrecoverable", () => {
    const finding = analyzeTextMojibake("道路\uFFFD");
    expect(finding.status).toBe("irrecoverable");
    expect(finding.kind).toBeTruthy();
    expect(finding.repairedText).toBeUndefined();

    const plan = planEncodingRepair([{ field: "name", value: "道路\uFFFD" }], "roads");
    expect(plan.repair).toBeUndefined();
    expect(plan.issue).toMatchObject({
      code: "garbled-text-blocked",
      layer: "roads",
      status: "irrecoverable",
      fields: ["name"],
      samples: [{ field: "name", before: "道路\uFFFD" }],
    });
  });

  it("blocks a single isolated replacement character surrounded by ASCII as irrecoverable", () => {
    // The recorded ruling classifies any U+FFFD as irrecoverable (blocking),
    // even a single isolated one in otherwise-clean ASCII text — never
    // warning-only, matching the Global Constraint default-block rule.
    const finding = analyzeTextMojibake("G318-\uFFFD");
    expect(finding.status).toBe("irrecoverable");
    expect(finding.kind).toBeTruthy();
    expect(finding.repairedText).toBeUndefined();

    const plan = planEncodingRepair([{ field: "code", value: "G318-\uFFFD" }], "roads");
    expect(plan.repair).toBeUndefined();
    expect(plan.issue).toMatchObject({
      code: "garbled-text-blocked",
      status: "irrecoverable",
      fields: ["code"],
      samples: [{ field: "code", before: "G318-\uFFFD" }],
    });
  });

  it("returns uncertain for ambiguous candidates instead of guessing", () => {
    const finding = analyzeTextMojibake("¼­¿ï");
    expect(finding.status).toBe("uncertain");
    expect(finding.repairedText).toBeUndefined();
    expect(finding.confidence).toBeLessThanOrEqual(0.5);
  });
});

describe("encoding repair planning", () => {
  it("summarises only repaired and problem samples without mutating the input", () => {
    const samples = [
      { field: "name", value: "合并输出" },
      { field: "name", value: "鍚堝苟杈撳嚭" },
      { field: "note", value: "锟斤拷" },
      { field: "note", value: "G318" },
      { field: "desc", value: "ºÏ²¢Êä³ö" },
    ];
    const snapshot = JSON.stringify(samples);

    const plan = planEncodingRepair(samples, "roads");

    expect(JSON.stringify(samples)).toBe(snapshot);
    expect(plan.repair).toMatchObject({
      applied: true,
      layers: ["roads"],
      fields: ["name", "desc"],
      count: 2,
      samples: [
        { field: "name", before: "鍚堝苟杈撳嚭", after: "合并输出" },
        { field: "desc", before: "ºÏ²¢Êä³ö", after: "合并输出" },
      ],
    });
    expect(plan.repair?.confidence).toBeGreaterThan(0);
    expect(plan.repair?.confidence).toBeLessThanOrEqual(1);

    expect(plan.issue).toMatchObject({
      code: "garbled-text-blocked",
      layer: "roads",
      status: "irrecoverable",
      fields: ["note"],
      samples: [{ field: "note", before: "锟斤拷" }],
    });
    expect(plan.issue?.message).toBeTruthy();
  });

  it("returns no plan for clean or ASCII-only samples", () => {
    expect(planEncodingRepair([
      { field: "name", value: "合并输出" },
      { field: "code", value: "G318" },
      { value: "" },
    ])).toEqual({});
  });

  it("reports uncertain values as an uncertain issue", () => {
    const plan = planEncodingRepair([{ field: "label", value: "¼­¿ï" }], "parcels");
    expect(plan.repair).toBeUndefined();
    expect(plan.issue).toMatchObject({
      code: "garbled-text-blocked",
      layer: "parcels",
      status: "uncertain",
      fields: ["label"],
      samples: [{ field: "label", before: "¼­¿ï" }],
    });
  });

  it("builds a structured blocked error from an encoding issue", () => {
    const plan = planEncodingRepair([{ field: "note", value: "锟斤拷" }]);
    expect(plan.issue).toBeDefined();
    const error = new GisEncodingBlockedError(plan.issue!);
    expect(error).toBeInstanceOf(Error);
    expect(error).toBeInstanceOf(GisEncodingBlockedError);
    expect(error.name).toBe("GisEncodingBlockedError");
    expect(error.code).toBe("garbled-text-blocked");
    expect(error.issue).toBe(plan.issue);
    expect(error.message).toBe(plan.issue!.message);
  });
});
