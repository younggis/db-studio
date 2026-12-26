import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  filterAndRankCommands,
  recordCommandUse,
  toPinyinInitials,
  type CommandItem,
} from "./command-palette";
import {
  loadWorkspaceSession,
  popClosedTab,
  pushClosedTab,
  saveRecoverySettings,
  saveWorkspaceSession,
} from "./workspace-session";
import { taskCenterStore } from "./task-center";
import {
  formatFilterScopeBadge,
  formatValuesAsInClause,
  parseSqlErrorLocation,
  sanitizeErrorForCopy,
  toggleFavoriteObject,
  loadFavoriteObjectKeys,
} from "./high-freq-actions";

const memoryStorage = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", {
  value: {
    getItem: (k: string) => memoryStorage.get(k) ?? null,
    setItem: (k: string, v: string) => { memoryStorage.set(k, v); },
    removeItem: (k: string) => { memoryStorage.delete(k); },
    clear: () => { memoryStorage.clear(); },
  },
  configurable: true,
});

describe("Phase 1 — A1 Global Command Palette", () => {
  beforeEach(() => memoryStorage.clear());

  it("matches Chinese Pinyin initials, fuzzy substrings, and boosts MRU commands", () => {
    expect(toPinyinInitials("空间索引诊断")).toBe("kjsyzd");
    const commands: CommandItem[] = [
      { id: "open-gis", title: "打开 GIS 数据交换", category: "gis", execute: () => undefined },
      { id: "open-backup", title: "逻辑备份与恢复", category: "tool", execute: () => undefined },
      { id: "query-roads", title: "查询表 public.roads", category: "object", execute: () => undefined },
    ];

    const byPinyin = filterAndRankCommands(commands, "ljbf", []);
    expect(byPinyin[0]?.item.id).toBe("open-backup");

    const byFuzzy = filterAndRankCommands(commands, "rds", []);
    expect(byFuzzy[0]?.item.id).toBe("query-roads");

    recordCommandUse("open-gis");
    const emptyQueryRanked = filterAndRankCommands(commands, "");
    expect(emptyQueryRanked[0]?.item.id).toBe("open-gis");
    expect(emptyQueryRanked[0]?.recentRank).toBe(0);
  });
});

describe("Phase 1 — A2 Workspace Session Recovery", () => {
  beforeEach(() => {
    memoryStorage.clear();
    saveRecoverySettings({ autoRecover: true });
  });

  it("isolates projects with identically named tabs and detects missing connections without auto-executing", () => {
    saveWorkspaceSession({
      projectId: "proj-alpha",
      activeTabId: "q1",
      tabs: [{
        id: "q1",
        title: "日报查询",
        pinned: true,
        dirty: true,
        sql: "SELECT * FROM alpha_roads",
        cursorLine: 2,
        cursorColumn: 8,
        connectionId: "conn-deleted",
        schema: "public",
      }],
      closedTabs: [],
    });

    saveWorkspaceSession({
      projectId: "proj-beta",
      activeTabId: "q1",
      tabs: [{
        id: "q1",
        title: "日报查询",
        sql: "SELECT * FROM beta_roads",
        connectionId: "conn-beta",
        schema: "public",
      }],
      closedTabs: [],
    });

    const alpha = loadWorkspaceSession("proj-alpha", ["conn-beta"]);
    const beta = loadWorkspaceSession("proj-beta", ["conn-beta"]);
    expect(alpha.snapshot?.tabs[0]?.sql).toBe("SELECT * FROM alpha_roads");
    expect(alpha.snapshot?.tabs[0]?.pinned).toBe(true);
    expect(alpha.missingConnectionTabIds).toEqual(["q1"]);
    expect(beta.snapshot?.tabs[0]?.sql).toBe("SELECT * FROM beta_roads");
    expect(beta.missingConnectionTabIds).toEqual([]);
  });

  it("recovers from backup copy when primary session JSON is corrupted", () => {
    saveWorkspaceSession({
      projectId: "proj-1",
      activeTabId: "q1",
      tabs: [{ id: "q1", title: "草稿1", sql: "SELECT 1", connectionId: "c1", schema: "public" }],
      closedTabs: [],
    });
    // Second save creates :bak of the first valid snapshot
    saveWorkspaceSession({
      projectId: "proj-1",
      activeTabId: "q1",
      tabs: [{ id: "q1", title: "草稿2", sql: "SELECT 2", connectionId: "c1", schema: "public" }],
      closedTabs: [],
    });
    // Corrupt primary entry
    memoryStorage.set("db-studio:workspace-session:v2:proj-1", "{corrupted-json");

    const recovered = loadWorkspaceSession("proj-1");
    expect(recovered.recoveredFromBackup).toBe(true);
    expect(recovered.snapshot?.tabs[0]?.sql).toBe("SELECT 1");
  });

  it("supports reopen closed tabs and disabling auto-recovery", () => {
    const stack = pushClosedTab([], { id: "q9", title: "已关闭", sql: "SELECT 9", connectionId: "c1", schema: "public" });
    const popped = popClosedTab(stack);
    expect(popped.tab?.sql).toBe("SELECT 9");
    expect(popped.remaining).toHaveLength(0);

    saveRecoverySettings({ autoRecover: false });
    const disabled = loadWorkspaceSession("proj-1");
    expect(disabled.autoRecoverDisabled).toBe(true);
    expect(disabled.snapshot).toBeNull();
  });
});

describe("Phase 1 — A3 Unified Background Task Center", () => {
  beforeEach(() => {
    memoryStorage.clear();
    taskCenterStore.setState({ tasks: [], drawerOpen: false, selectedTaskId: null });
  });

  it("cancels one parallel task without affecting another and prevents auto-retry of interrupted write tasks after restart", async () => {
    const cancelA = vi.fn();
    const cancelB = vi.fn();

    const idA = taskCenterStore.getState().startTask({
      kind: "query-export",
      title: "导出道路表",
      isWriteTask: false,
      onCancel: cancelA,
    });
    const idB = taskCenterStore.getState().startTask({
      kind: "gis-import",
      title: "导入 Shapefile",
      isWriteTask: true,
      onCancel: cancelB,
    });

    await taskCenterStore.getState().cancelTask(idA);
    expect(cancelA).toHaveBeenCalledTimes(1);
    expect(cancelB).not.toHaveBeenCalled();

    const stateAfterCancel = taskCenterStore.getState();
    expect(stateAfterCancel.tasks.find((t) => t.id === idA)?.status).toBe("cancelled");
    expect(stateAfterCancel.tasks.find((t) => t.id === idB)?.status).toBe("running");

    // Simulate app restart
    taskCenterStore.getState().reloadFromStorage();
    const afterRestart = taskCenterStore.getState();
    const taskB = afterRestart.tasks.find((t) => t.id === idB);
    expect(taskB?.status).toBe("interrupted");
    expect(taskB?.canRetry).toBe(false);
    expect(await taskCenterStore.getState().retryTask(idB)).toBe(false);
  });
});

describe("Phase 1 — A4 High-Frequency Actions", () => {
  beforeEach(() => memoryStorage.clear());

  it("formats IN clause accurately with quotes, NULL, and empty string", () => {
    const res = formatValuesAsInClause(["O'Brien", "", null, "O'Brien", 42], {
      columnName: "road_name",
      engine: "postgres",
    });
    expect(res.sql).toBe(`("road_name" IN ('O''Brien', '', 42) OR "road_name" IS NULL)`);
    expect(res.hasNull).toBe(true);
    expect(res.hasEmptyString).toBe(true);
    expect(res.valueCount).toBe(3);

    const onlyNull = formatValuesAsInClause([null], { columnName: "code", engine: "mysql" });
    expect(onlyNull.sql).toBe("`code` IS NULL");
  });

  it("parses SQL error line/column and sanitizes credentials from error details", () => {
    const loc = parseSqlErrorLocation("ERROR: syntax error at or near \"FORM\" at character 21", "SELECT id\nFROM roads\nFORM x");
    expect(loc?.line).toBe(2);

    const sanitized = sanitizeErrorForCopy("connect postgres://admin:s3cr3t@10.0.0.1:5432/db failed password=hunter2 sk-1234567890abcdef");
    expect(sanitized).not.toContain("s3cr3t");
    expect(sanitized).not.toContain("hunter2");
    expect(sanitized).not.toContain("sk-1234567890abcdef");
    expect(sanitized).toContain("postgres://admin:***@10.0.0.1:5432/db");
  });

  it("tracks favorite objects and reports explicit filter scope", () => {
    const toggled = toggleFavoriteObject({ connectionId: "c1", schema: "public", name: "roads", objectType: "table" });
    expect(toggled.favorited).toBe(true);
    expect(loadFavoriteObjectKeys()).toContain("c1:public:roads:table");

    expect(formatFilterScopeBadge({ matchedRows: 12, loadedRows: 1000, totalRows: 50000, truncated: true }))
      .toContain("已截断");
  });
});
