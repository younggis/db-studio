import { describe, expect, it, vi } from "vitest";
import { fullVectorText, vectorSummary, vectorType } from "./vector-cell";

describe("vector cells", () => {
  it("recognizes only the pgvector type and bounds the visible value", () => {
    expect(vectorType("VECTOR (1536)")?.[1]).toBe("1536");
    expect(vectorType("tsvector")).toBeNull();
    expect(vectorSummary([0.12345, -0.2, 1, 2], "vector")).toBe("[0.1235, -0.2, 1, …] (4d)");
    expect(vectorSummary(JSON.stringify(Array(1536).fill(1)), "vector")).toBe("[1, 1, 1, …] (1536d)");
    expect(vectorSummary("[]", "json")).toBeUndefined();
    expect(vectorSummary(null, "vector")).toBeUndefined();
  });
  it("hydrates the original cached value only when copying, never a preview", async () => {
    const cell = { __dbStudioDeferred: true, preview: "[1,2,3,4…" };
    const load = vi.fn(async () => "[1,2,3,4]");
    expect(vectorSummary(cell, "vector(4)")).toBe("[1, 2, 3, …] (4d)");
    expect(await fullVectorText([1,2], load)).toBe("[1,2]");
    expect(load).not.toHaveBeenCalled();
    expect(await fullVectorText(cell, load)).toBe("[1,2,3,4]");
    await expect(fullVectorText(cell, async () => null)).rejects.toThrow();
    await expect(fullVectorText("[1, 2, …]", load)).rejects.toThrow();
  });
});
