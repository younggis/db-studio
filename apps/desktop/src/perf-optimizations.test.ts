import { describe, expect, it } from "vitest";
import { tokenizeSqlIncremental, LexState } from "./sql-highlight";
import { enforceInactiveTabResultBudget, trimQueryResultToPreview } from "./tab-result-budget";
import { isLegacyLiteEnvironment } from "./legacy-lite";
import { computeWorkbenchPageState } from "./dom-watch";
import type { QueryResult } from "@db-studio/shared";

function makeResult(rowCount: number): QueryResult {
  return {
    columns: ["id"],
    rows: Array.from({ length: rowCount }, (_, i) => ({ id: i })),
    rowCount,
  };
}

describe("sql-highlight incremental tokenizer", () => {
  it("highlights keywords, functions, strings, comments, numbers, and operators", () => {
    const sql = "SELECT ST_Area(geom), 'it''s', 42 -- comment\nFROM \"roads\" WHERE id = 1;";
    const pass = tokenizeSqlIncremental(sql, null);
    expect(pass.lines).toHaveLength(2);
    expect(pass.lines[0]!.spans).toEqual([
      { type: "keyword", text: "SELECT" },
      { type: "plain", text: " " },
      { type: "function", text: "ST_Area" },
      { type: "operator", text: "(" },
      { type: "plain", text: "geom" },
      { type: "operator", text: ")," },
      { type: "plain", text: " " },
      { type: "string", text: "'it''s'" },
      { type: "operator", text: "," },
      { type: "plain", text: " " },
      { type: "number", text: "42" },
      { type: "plain", text: " " },
      { type: "comment", text: "-- comment" },
    ]);
    expect(pass.lines[1]!.spans[0]).toEqual({ type: "keyword", text: "FROM" });
    expect(pass.lines[1]!.spans[2]).toEqual({ type: "ident", text: '"roads"' });
  });

  it("propagates multi-line block comments and reuses unchanged line entries on edits", () => {
    const initial = "SELECT 1;\n/* multi\nline */\nSELECT 2;";
    const pass1 = tokenizeSqlIncremental(initial, null);
    expect(pass1.lines[1]!.endState).toBe(LexState.BlockComment);
    expect(pass1.lines[2]!.endState).toBe(LexState.Normal);

    // Edit line 0 only; lines 1-3 must reuse the exact same cached entry objects.
    const edited = "SELECT 100;\n/* multi\nline */\nSELECT 2;";
    const pass2 = tokenizeSqlIncremental(edited, pass1);
    expect(pass2.lines[1]).toBe(pass1.lines[1]);
    expect(pass2.lines[2]).toBe(pass1.lines[2]);
    expect(pass2.lines[3]).toBe(pass1.lines[3]);

    // Inserting a line at the top still reuses all shifted lines in O(1).
    const inserted = "-- header\n" + edited;
    const pass3 = tokenizeSqlIncremental(inserted, pass2);
    expect(pass3.lines[1]).toBe(pass2.lines[0]);
    expect(pass3.lines[4]).toBe(pass2.lines[3]);
  });
});

describe("tab-result-budget", () => {
  it("keeps the active tab and recent inactive tabs untouched while trimming older tabs over budget", () => {
    const tabs = [
      { id: "active", result: makeResult(5000) },
      { id: "recent", result: makeResult(3000) },
      { id: "old", result: makeResult(3000) },
    ];
    const next = enforceInactiveTabResultBudget(tabs, "active", ["active", "recent", "old"], {
      maxInactiveRows: 4000,
      trimToRows: 200,
    });
    expect(next).not.toBe(tabs);
    expect(next[0]!.result!.rows).toHaveLength(5000);
    expect(next[1]!.result!.rows).toHaveLength(3000);
    expect(next[2]!.result!.rows).toHaveLength(200);
    expect(next[2]!.result!.preview?.omittedRows).toBe(2800);
  });

  it("returns the exact same tabs reference when within budget", () => {
    const tabs = [
      { id: "a", result: makeResult(1000) },
      { id: "b", result: makeResult(1000) },
    ];
    const next = enforceInactiveTabResultBudget(tabs, "a", ["a", "b"], { maxInactiveRows: 4000 });
    expect(next).toBe(tabs);
  });

  it("accumulates omittedRows when trimming an already-previewed result", () => {
    const r = makeResult(500);
    r.preview = { omittedRows: 100, omittedCells: 2 };
    const trimmed = trimQueryResultToPreview(r, 200);
    expect(trimmed.rows).toHaveLength(200);
    expect(trimmed.preview?.omittedRows).toBe(400);
    expect(trimmed.preview?.omittedCells).toBe(2);
  });
});

describe("legacy-lite environment detection", () => {
  it("detects Windows Server 2012 R2 (NT 6.3) and WebView2 109", () => {
    expect(isLegacyLiteEnvironment("Mozilla/5.0 (Windows NT 6.3; Win64; x64) AppleWebKit/537.36 Chrome/120.0.0.0")).toBe(true);
    expect(isLegacyLiteEnvironment("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/109.0.1518.78 Edg/109.0.1518.78")).toBe(true);
    expect(isLegacyLiteEnvironment("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Edg/131.0.0.0")).toBe(false);
    expect(isLegacyLiteEnvironment("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0.0.0", "1")).toBe(true);
    expect(isLegacyLiteEnvironment("Mozilla/5.0 (Windows NT 6.3; Win64; x64) Chrome/109.0.0.0", "0")).toBe(false);
  });
});

describe("dom-watch pure page state derivation", () => {
  it("detects SQL vs GIS page and selected connection card without layout reads", () => {
    const sqlBtn = { textContent: "SQL 编辑器", className: "ant-btn ant-btn-primary" };
    const card1 = {
      dataset: { connectionId: "c1" },
      classList: { contains: (c: string) => c === "selected" },
      querySelector: () => ({ textContent: "Prod PG" }),
    };
    const fakeRoot = {
      querySelector(sel: string) {
        if (sel === ".workspace-head") return { querySelectorAll: () => [sqlBtn] };
        if (sel === ".query-workspace") return {};
        return null;
      },
      querySelectorAll(sel: string) {
        if (sel === ".connection-card[data-connection-id]") return [card1];
        return [];
      },
    } as unknown as ParentNode;
    const fakeBody = { classList: { contains: () => false } as unknown as DOMTokenList };

    const state = computeWorkbenchPageState(fakeRoot, fakeBody);
    expect(state.showSql).toBe(true);
    expect(state.showTreeOnly).toBe(false);
    expect(state.gis).toBe(false);
    expect(state.selectedCardId).toBe("c1");
    expect(state.selectedCardName).toBe("Prod PG");
    expect(state.cardSignature).toBe("c1");
  });
});
