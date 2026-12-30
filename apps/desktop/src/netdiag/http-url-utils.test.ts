import { describe, expect, it } from "vitest";
import { computeLineDiff, joinUrlQuery, splitUrlQuery, tryPrettyJson } from "./http-url-utils";

describe("http-url-utils", () => {
  it("splits query parameters and decodes UTF-8 values", () => {
    const res = splitUrlQuery(
      "http://223.86.3.47:28080/api/pyapi/mvt/lteshange?z=13&granularityLabel=%E6%9C%88&empty=",
    );
    expect(res.base).toBe("http://223.86.3.47:28080/api/pyapi/mvt/lteshange");
    expect(res.items).toEqual([
      { key: "z", value: "13", enabled: true },
      { key: "granularityLabel", value: "月", enabled: true },
      { key: "empty", value: "", enabled: true },
    ]);
  });

  it("joins enabled query parameters while preserving {{var}} placeholders", () => {
    const url = joinUrlQuery("{{BASE}}/api/data", [
      { key: "token", value: "{{TOKEN}}", enabled: true },
      { key: "disabled", value: "1", enabled: false },
      { key: "label", value: "月", enabled: true },
      { key: "  ", value: "skip", enabled: true },
    ]);
    expect(url).toBe("{{BASE}}/api/data?token={{TOKEN}}&label=%E6%9C%88");
  });

  it("returns base URL when no enabled params remain", () => {
    expect(
      joinUrlQuery("http://127.0.0.1:8080/ping", [{ key: "a", value: "1", enabled: false }]),
    ).toBe("http://127.0.0.1:8080/ping");
  });

  it("pretty-prints valid JSON and leaves invalid text intact", () => {
    expect(tryPrettyJson('{"a":1}')).toBe('{\n  "a": 1\n}');
    expect(tryPrettyJson("not-json")).toBe("not-json");
  });

  it("computes line diff between baseline and current responses", () => {
    const diff = computeLineDiff("line1\nold\nline3", "line1\nnew\nline3");
    expect(diff).toEqual([
      { kind: "same", text: "line1" },
      { kind: "removed", text: "old" },
      { kind: "added", text: "new" },
      { kind: "same", text: "line3" },
    ]);
  });
});
