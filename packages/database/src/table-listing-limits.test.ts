import { describe, expect, it } from "vitest";
import { isTableListTruncated, MAX_TABLE_LIST_LIMIT, normalizeTableListLimit } from "./adapter";

describe("normalizeTableListLimit", () => {
  it("bounds an unspecified limit to the default ceiling", () => {
    expect(normalizeTableListLimit(undefined)).toBe(MAX_TABLE_LIST_LIMIT);
  });

  it("keeps zero as an explicit request for the complete list", () => {
    expect(normalizeTableListLimit(0)).toBe(0);
  });

  it("clamps a negative limit to the unlimited escape hatch", () => {
    expect(normalizeTableListLimit(-10)).toBe(0);
  });

  it("clamps a limit above the ceiling", () => {
    expect(normalizeTableListLimit(999_999)).toBe(MAX_TABLE_LIST_LIMIT);
  });

  it("truncates a fractional limit towards zero", () => {
    expect(normalizeTableListLimit(12.9)).toBe(12);
  });

  it("treats a non-finite limit as the default ceiling", () => {
    expect(normalizeTableListLimit(Number.NaN)).toBe(MAX_TABLE_LIST_LIMIT);
    expect(normalizeTableListLimit(Number.POSITIVE_INFINITY)).toBe(MAX_TABLE_LIST_LIMIT);
  });

  it("passes a valid limit through unchanged", () => {
    expect(normalizeTableListLimit(2_000)).toBe(2_000);
    expect(normalizeTableListLimit(1)).toBe(1);
  });
});

describe("isTableListTruncated", () => {
  it("reports truncation when a bounded listing filled the limit", () => {
    expect(isTableListTruncated(2_000, 2_000)).toBe(true);
  });

  it("does not report truncation for a partial page", () => {
    expect(isTableListTruncated(1_999, 2_000)).toBe(false);
  });

  it("does not report truncation when no limit was applied", () => {
    expect(isTableListTruncated(10_000, 0)).toBe(false);
  });
});
