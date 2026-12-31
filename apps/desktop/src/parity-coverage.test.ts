import { readFileSync, existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { TABLE_IMPORT_ENCODING_OPTIONS, databaseEngines, getEngineDefaultPort, normalizeTableImportEncoding } from "@db-studio/shared";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "../../..");
const read = (rel: string) => readFileSync(path.join(ROOT, rel), "utf8");

// Guards the authoritative dual-end feature inventory (A-U) against doc/code drift
// and guarantees the full-coverage test entry points stay wired.
describe("feature inventory & full-coverage test contract", () => {
  const inventory = read("docs/parity-audit/feature-inventory.md");
  const lines = inventory.split(/\r?\n/);

  it("uses one unified 6-column dual-end schema across all feature tables", () => {
    const canon = "| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |";
    const headers = lines.filter((l) => l.startsWith("| ID |"));
    expect(headers.length).toBe(21);
    for (const h of headers) expect(h).toBe(canon);
    const rows = lines.filter((l) => /^\| [A-U]\d{2} \|/.test(l));
    for (const r of rows) expect(r.match(/\|/g)?.length).toBe(7);
  });

  it("tracks all 288 feature IDs with the expected module counts", () => {
    const counts: Record<string, number> = {};
    const ids: string[] = [];
    for (const line of lines) {
      const m = /^\| ([A-U]\d{2}) \|/.exec(line);
      if (!m) continue;
      ids.push(m[1]);
      counts[m[1][0]] = (counts[m[1][0]] ?? 0) + 1;
    }
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids.length).toBe(289);
    expect(counts).toMatchObject({
      A: 12, B: 22, C: 18, D: 35, E: 15, F: 18, G: 10, H: 12, I: 16, J: 10, K: 18,
      L: 24, M: 10, N: 9, O: 6, P: 4, Q: 8, R: 10, S: 19, T: 6, U: 7,
    });
  });

  it("contains no stale tool/engine/port/shell status markers", () => {
    for (const stale of ["середине", "58 工具目录", "17 引擎定义", "MariaDB 3307", "源码就绪 / 外壳未挂载"]) {
      expect(inventory).not.toContain(stale);
    }
    expect(inventory).toContain("65 个注册 V1 工具");
    expect(inventory).toContain("152 项 V2 工具全集");
  });

  it("keeps remaining dual-end differences explicitly tracked in Q", () => {
    for (const id of ["Q02", "Q04", "Q05", "Q06", "Q08"]) {
      expect(lines.some((l) => l.startsWith(`| ${id} |`))).toBe(true);
    }
    expect(lines.some((l) => l.startsWith("| Q01 |") && l.includes("已关闭"))).toBe(true);
  });

  it("matches code constants for B08/J08/L01 (25 engines, MariaDB 3306)", () => {
    expect(databaseEngines).toHaveLength(25);
    expect(getEngineDefaultPort("mariadb")).toBe(3306);
    expect(getEngineDefaultPort("postgres")).toBe(5432);
  });
});

// N01-N08 / R01-R10 previously had zero automated Web IPC coverage.
describe("netdiag & remote Tauri IPC parity", () => {
  const rustCommands = (src: string, prefix: string) =>
    new Set([...src.matchAll(new RegExp(`pub (?:async )?fn (${prefix}[a-z0-9_]+)`, "g"))].map((m) => m[1]));
  const tsCommands = (src: string, prefix: string) =>
    new Set([...src.matchAll(new RegExp(`["'](${prefix}[a-z0-9_]+)["']`, "g"))].map((m) => m[1]));

  it("exposes the exact same 35 netdiag commands on Rust and Web bridge", () => {
    const rust = rustCommands(read("src-tauri/src/netdiag_commands.rs"), "netdiag_");
    const web = tsCommands(read("apps/desktop/src/netdiag/netdiag-bridge.ts"), "netdiag_");
    expect(rust.size).toBe(35);
    expect([...web].sort()).toEqual([...rust].sort());
    expect(rust.has("netdiag_host_alive")).toBe(true);
    expect(rust.has("netdiag_prefill_and_diagnose")).toBe(false); // N08 uses openNetDiag + host:port prefill
  });

  it("exposes the exact same 25 remote commands on Rust and Web bridge", () => {
    const rust = rustCommands(read("src-tauri/src/remote_commands.rs"), "remote_");
    const web = tsCommands(read("apps/desktop/src/remote/remote-bridge.ts"), "remote_");
    expect(rust.size).toBe(25);
    expect([...web].sort()).toEqual([...rust].sort());
  });
});

// Regression guards for user-reported issues:
// UF-002 SQL editor mouse cursor invisible; object-browser "导入数据" must import
// CSV/Excel/JSON into a relational table with explicit source encoding (not GIS vector import).
describe("user-reported regression guards", () => {
  it("keeps a visible cursor over the SQL editor textarea (UF-002)", () => {
    const css = read("apps/desktop/src/sql-workbench.css");
    const inputRule = [...css.matchAll(/^\.wb-sql-input\s*\{([^}]*)\}/gm)].map((m) => m[1]).join("\n");
    expect(inputRule).not.toMatch(/cursor:\s*none/i);
    expect(inputRule).toMatch(/cursor:\s*url\("data:image\/svg\+xml[^"]+"\)\s+12 16,\s*text/i);
    expect(inputRule).toMatch(/caret-color:/i);
    expect(read("apps/desktop/src/sql-workbench.css")).toMatch(/\.wb-sql-editor\s*\{[^}]*cursor:\s*url\("data:image\/svg\+xml/);
    const editor = read("apps/desktop/src/SqlCodeEditor.tsx");
    expect(editor).not.toContain("cursorWakeTimerRef");
    expect(editor).not.toContain("pointerMayBeHiddenRef");
    const rustMain = read("crates/app-native/src/main.rs");
    expect(rustMain).toContain("ui.ctx().set_cursor_icon(egui::CursorIcon::Text)");
    expect(rustMain).toContain("text_cursor::install(frame)");
    const rustCursor = read("crates/app-native/src/text_cursor.rs");
    expect(rustCursor).toContain("create_high_contrast_ibeam");
    expect(rustCursor).toContain("WM_SETCURSOR");
  });

  it("routes object-browser import to relational table import with encoding, not GIS vector import", () => {
    const rustMain = read("crates/app-native/src/main.rs");
    const importArm = /TreeAction::ImportTable\(t\)\s*=>\s*\{([\s\S]*?)\n\s*\}/.exec(rustMain)?.[1] ?? "";
    expect(importArm).toContain("ActiveModal::ImportTableData");
    expect(importArm).not.toContain("GisExchangeMode::Import");
    expect(importArm).not.toContain("WorkspaceMode::GisExchange");
    const ipc = read("src-tauri/src/native_ipc.rs");
    expect(ipc).toContain('"database:import-table"');
    expect(ipc).toContain('"database:import-table-new"');
    expect(ipc).toContain('get("encoding")');
  });

  it("keeps dual-end tabular import encoding options in sync", () => {
    const rustImport = read("crates/app-native/src/table_file_import.rs");
    const rustCodes = [...rustImport.matchAll(/^\s*\("([A-Z0-9-]+)",\s*"/gm)].map((m) => m[1]);
    expect(rustCodes.length).toBeGreaterThanOrEqual(10);
    expect(TABLE_IMPORT_ENCODING_OPTIONS.map((o) => o.value)).toEqual(rustCodes);
    expect(normalizeTableImportEncoding("gbk")).toBe("CP936");
    expect(normalizeTableImportEncoding("utf-8-sig")).toBe("UTF-8");
  });

  it("supports custom delimiters and keeps the tree-selected schema fixed (UF-070)", () => {
    const rustMain = read("crates/app-native/src/main.rs");
    const rustImport = read("crates/app-native/src/table_file_import.rs");
    const importArm = /TreeAction::ImportTable\(t\)\s*=>\s*\{([\s\S]*?)\n\s*\}/.exec(rustMain)?.[1] ?? "";
    expect(importArm).toContain("self.tfi_fixed_schema = true");
    expect(importArm).toContain("self.tfi_schema = schema_label.clone()");
    expect(rustMain).toContain('("CUSTOM", "自定义…")');
    expect(rustMain).toContain('format!("目标 Schema（由表节点确定）：{tfi_schema}")');
    expect(rustImport).toContain("pub fn normalize_custom_delimiter");
    expect(rustImport).toContain("pub fn rewrite_delimited_text_to_comma_csv");
    const antdUi = read("crates/app-native/src/antd_ui.rs");
    expect(antdUi).toContain("pub fn antd_form_label");
    expect(rustMain).toContain('antd_form_label(ui, "文件编码", dark)');
    expect(rustMain).toContain('antd_form_label(ui, "分隔符", dark)');
  });
});

describe("full test suite wiring (P03/P04 + test resources)", () => {
  const runner = read("scripts/run-full-tests.ps1");

  it("loads local gitignored docker/.env and covers every gate family", () => {
    expect(existsSync(path.join(ROOT, "docker/.env.example"))).toBe(true);
    expect(existsSync(path.join(ROOT, "docs/parity-audit/test-resources.md"))).toBe(true);
    expect(runner).toContain("docker/.env");
    expect(runner).toContain("DBSTUDIO_LIVE_TESTS");
    for (const token of [
      "pnpm", "typecheck", "build", "tests/integration/run-all.mjs",
      "spatial-harness-eval/runner.test.ts", "generate-harness-protocol.mjs",
      "crates/Cargo.toml", "--ignored", "docker_e2e", "check-win2012-compat.mjs",
    ]) {
      expect(runner).toContain(token);
    }
  });
});
