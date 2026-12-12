// Desktop E2E over CDP. The Tauri application is launched with WebView2's
// remote debugging enabled; tests attach to the page it exposes.
import { test, expect, type Page } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import path from "node:path";
import fs from "node:fs";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const desktopRoot = path.join(root, "apps", "desktop");
// The packaged Tauri executable. Build it with
// `pnpm --filter @db-studio/desktop run tauri:build:modern` before the suite,
// or point DBSTUDIO_E2E_APP at another build.
const runtime = process.env.DBSTUDIO_E2E_APP
  || path.join(root, "src-tauri", "target", "release", "db-studio-desktop.exe");
// The CDP port is configurable so a second run does not collide with an
// instance that is already listening on the default port.
const cdpPort = Number(process.env.DBSTUDIO_E2E_CDP_PORT || 9222);
const cdpBase = `http://127.0.0.1:${cdpPort}`;
const gisInvalidFixture = path.join(root, ".cache", `db-studio-gis-invalid-${process.pid}.geojson`);
// Keep in sync with EXPORT_FORMATS in GisExchangePage.tsx.
const EXPORT_FORMAT_COUNT = 15;

let appProcess: ChildProcess | undefined;
let appLaunchFailure: string | undefined;

test.beforeAll(async () => {
  if (!fs.existsSync(runtime)) throw new Error(`Desktop application not found: ${runtime}`);
  try {
    await fetch(`${cdpBase}/json/list`);
    throw new Error(`CDP port ${cdpPort} already in use`);
  } catch (error) { if (error instanceof Error && error.message.includes("already in use")) throw error; /* free */ }
  // WebView2 takes its browser arguments from this variable; Tauri has no
  // command-line switch that forwards a CDP port.
  const existing = process.env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS ?? "";
  appProcess = spawn(runtime, [], {
    cwd: path.dirname(runtime),
    stdio: "inherit",
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `${existing} --remote-debugging-port=${cdpPort}`.trim(),
    },
  });
  appProcess.once("error", (error) => { appLaunchFailure = `Application spawn failed: ${error.message}`; });
  appProcess.once("exit", (code, signal) => {
    appLaunchFailure = `Application exited before CDP was ready (code=${code}, signal=${signal ?? "none"})`;
  });
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (appLaunchFailure) throw new Error(appLaunchFailure);
    try {
      const targets = await (await fetch(`${cdpBase}/json/list`)).json();
      if (Array.isArray(targets) && targets.some((target) => target.type === "page")) return;
    } catch { /* not ready */ }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error("The application did not expose CDP within 30s");
});

test.afterAll(async () => {
  if (appProcess) {
    try {
      await Promise.race([
        (async () => {
          const page = await attach();
          await page.evaluate(async () => {
            const favorites = (await window.dbStudio.queryHistory.list()).favorites
              .filter((entry) => entry.title.startsWith("DB Studio E2E query preset "));
            for (const favorite of favorites) await window.dbStudio.queryHistory.removeFavorite(favorite.id);
          });
        })(),
        new Promise<void>((resolve) => setTimeout(resolve, 5_000)),
      ]);
    } catch { /* cleanup is best effort if Windows secure storage is unavailable */ }
  }
  appProcess?.kill();
  fs.rmSync(gisInvalidFixture, { force: true });
});

async function attach(): Promise<Page> {
  const targets = await (await fetch(`${cdpBase}/json/list`)).json();
  if (!targets.some((item: { type: string }) => item.type === "page")) throw new Error("No page target in the application CDP");
  const browser = await (await import("@playwright/test")).chromium.connectOverCDP(cdpBase);
  const context = browser.contexts()[0];
  return context.pages()[0] ?? (await context.newPage());
}

test("connection cards render and all UI patches are intact", async () => {
  const page = await attach();
  // The saved connection store is machine-specific; the suite only needs the
  // cards to render, not a particular count.
  await expect(page.locator(".connection-card").first()).toBeVisible({ timeout: 20_000 });
  expect(await page.locator(".connection-card").count()).toBeGreaterThanOrEqual(7);
  await expect(page.locator(".connection-tools").first()).toBeHidden();
  // The SQL workbench publishes the connection-engine map used to gate
  // engine-specific card actions. Wait for its initial connection context so
  // the flush menu assertion does not depend on app startup timing.
  await expect(page.locator(".sql-workbench .panel-toolbar .ant-select").first().locator(".ant-select-content"))
    .toHaveText(/\S/, { timeout: 20_000 });
  const postgresCard = page.locator(".connection-card").filter({ hasText: /PostgreSQL/ }).first();
  const rect = await postgresCard.boundingBox();
  expect(rect).not.toBeNull();
  await page.mouse.click(rect!.x + 60, rect!.y + rect!.height / 2, { button: "right" });
  await expect(page.locator(".conn-ctx-item:not([hidden])")).toHaveText([
    "测试连接", "编辑连接…", "复制连接", "新建 SQL 查询", "新建数据库…",
    "打开 SQL 文件…", "刷新数据库 / 对象列表", "删除连接…",
  ], { timeout: 10_000 });
  await page.keyboard.press("Escape");
  const mysqlCard = page.locator(".connection-card").filter({ hasText: /MySQL/ }).first();
  await mysqlCard.click({ button: "right" });
  const flushMenuItem = page.locator('.conn-ctx-item[data-act="flush"]');
  await expect(flushMenuItem).toBeVisible({ timeout: 10_000 });
  await flushMenuItem.click();
  const flushDialog = page.getByRole("dialog", { name: /刷新服务状态/ });
  await expect(flushDialog).toContainText("刷新表缓存");
  await expect(flushDialog).toContainText("不会自动执行");
  await flushDialog.getByRole("button", { name: /取\s*消/ }).click();
});

test("object tree shows Navicat Tables grouping and aligned icon/title", async () => {
  const page = await attach();
  await page.locator(".connection-select").first().click();
  await expect(page.locator(".sql-workbench .object-tree")).toBeVisible({ timeout: 20_000 });
  await expect(page.locator(".tree-node-title").first()).toBeVisible();
  // Compare the actual glyph boxes, not just the fixed slots: antd gives the
  // title a 22px box with a 13.2px line-height, which previously pushed text
  // ~4px above the icon centre even though the slots looked centred.
  const glyphCenters = await page.evaluate(() => {
    const center = (element: Element | null | undefined) => {
      if (!element) return null;
      const box = element.getBoundingClientRect();
      return box.y + box.height / 2;
    };
    const nodes = Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
      .filter((node) => node.querySelector(".tree-node-title-text"));
    return nodes.slice(0, 8).map((node) => {
      const slot = node.querySelector(".ant-tree-iconEle");
      const iconHidden = slot != null && getComputedStyle(slot).display === "none";
      const visual = iconHidden
        ? node.querySelector(".ant-tree-switcher svg.wb-tree-chevron")
        : slot?.querySelector("svg") || slot?.querySelector(".tree-group-icon")
          || slot?.querySelector(".tree-sub-icon") || slot?.firstElementChild;
      const text = node.querySelector(".tree-node-title-text");
      const a = center(visual);
      const b = center(text);
      return a === null || b === null ? null : Math.abs(a - b);
    }).filter((value): value is number => value !== null);
  });
  expect(glyphCenters.length).toBeGreaterThan(0);
  expect(Math.max(...glyphCenters)).toBeLessThan(1);
  const treeFill = await page.evaluate(() => {
    const tree = document.querySelector(".sql-workbench .object-tree");
    const host = tree?.querySelector(".tree-virtual-host");
    if (!tree || !host) return null;
    const treeRect = tree.getBoundingClientRect();
    const hostRect = host.getBoundingClientRect();
    return {
      treeHeight: Math.round(treeRect.height),
      hostBottomGap: Math.abs(Math.round(treeRect.bottom - hostRect.bottom)),
    };
  });
  expect(treeFill).not.toBeNull();
  expect(treeFill!.treeHeight).toBeGreaterThan(240);
  expect(treeFill!.hostBottomGap).toBeLessThanOrEqual(1);
  // Alignment contract: compact 24px rows, fixed 16px arrow/icon slots and 6px gap.
  await expect(page.locator(".sql-workbench .tree-filter-kbd")).toHaveText("⌘P");
  const metrics = await page.evaluate(() => {
    const node = Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
      .find((element) => (element as HTMLElement).offsetParent !== null
        && element.querySelector(".ant-tree-switcher") && element.querySelector(".ant-tree-node-content-wrapper"));
    const sw = node?.querySelector(".ant-tree-switcher");
    const iconSlot = node?.querySelector(".ant-tree-iconEle");
    const wrapper = node?.querySelector(".ant-tree-node-content-wrapper");
    return {
      row: node ? getComputedStyle(node).height : "",
      arrow: sw ? getComputedStyle(sw).width : "",
      iconSlot: iconSlot ? getComputedStyle(iconSlot).width : "",
      gap: wrapper ? getComputedStyle(wrapper).gap : "",
    };
  });
  expect(metrics).toEqual({ row: "24px", arrow: "16px", iconSlot: "16px", gap: "6px" });
  // The same hierarchy offers connection, database, schema, and table actions.
  const connectionNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode")
    .filter({ hasText: /PostgreSQL/ }).first();
  await connectionNode.locator(".tree-node-title").click({ button: "right" });
  let contextLabels = await page.locator(".tree-context-menu .tree-context-item").allInnerTexts();
  expect(contextLabels).toContain("新建 SQL 查询");
  expect(contextLabels).toContain("测试连接");
  expect(contextLabels).toContain("新建数据库…");
  expect(contextLabels).toContain("打开 SQL 文件…");
  expect(contextLabels).toContain("刷新数据库列表");
  await page.keyboard.press("Escape");

  const databaseIndex = await page.evaluate(() => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((node) => node.querySelector(".tree-node-title-text")
      && node.querySelectorAll(".ant-tree-indent-unit").length === 1));
  expect(databaseIndex).toBeGreaterThanOrEqual(0);
  await page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(databaseIndex)
    .locator(".tree-node-title").click({ button: "right" });
  contextLabels = await page.locator(".tree-context-menu .tree-context-item").allInnerTexts();
  expect(contextLabels).toContain("新建 SQL 查询");
  expect(contextLabels).toContain("新建空间表…");
  expect(contextLabels.some((label) => label.includes("SQL 备份"))).toBe(true);
  expect(contextLabels).toContain("修改数据库所有者…");
  const databaseMaintenance = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^维护$/ });
  await expect(databaseMaintenance).toBeVisible();
  await databaseMaintenance.hover();
  await expect(page.getByRole("menuitem", { name: "生成 VACUUM (ANALYZE) 草稿" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "生成 REINDEX DATABASE 草稿" })).toBeVisible();
  await expect(page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: "管理扩展" })).toBeVisible();
  await page.keyboard.press("Escape");

  // Find a populated schema in the selected connection instead of assuming
  // every test profile has tables in `public`.
  const connectionId = await page.locator(".connection-card.selected").getAttribute("data-connection-id");
  expect(connectionId).toBeTruthy();
  const tableSchema = await page.evaluate(async (id) => {
    const schemas = await window.dbStudio.database.schemas(id!);
    for (const name of schemas) {
      const tables = await window.dbStudio.database.tables(id!, name);
      if (tables.some((table) => table.type === "table")) return name;
    }
    return null;
  }, connectionId);
  expect(tableSchema).not.toBeNull();
  const schemaIndex = await page.evaluate((name) => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((node) => node.querySelector(".tree-node-title-text")?.textContent?.trim() === name), tableSchema);
  expect(schemaIndex).toBeGreaterThanOrEqual(0);
  const schemaNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(schemaIndex);
  await schemaNode.locator(".tree-node-title").click({ button: "right" });
  contextLabels = await page.locator(".tree-context-menu .tree-context-item").allInnerTexts();
  expect(contextLabels).toContain("浏览 Schema");
  expect(contextLabels).toContain("新建空间表…");
  expect(contextLabels).toContain("新建 Schema…");
  expect(contextLabels).toContain("修改 Schema 所有者…");
  const newTableSubmenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^新建表$/ });
  await expect(newTableSubmenu).toBeVisible();
  await newTableSubmenu.hover();
  await expect(page.getByRole("menuitem", { name: "普通表…" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Foreign 表 SQL 草稿…" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "分区表 SQL 草稿…" })).toBeVisible();
  const schemaSearch = page.getByRole("menuitem", { name: "在此 Schema 搜索对象…" });
  await expect(schemaSearch).toBeVisible();
  await schemaSearch.click();
  const objectSearchDialog = page.getByRole("dialog", { name: "数据库对象搜索" });
  await expect(objectSearchDialog).toBeVisible();
  await expect(objectSearchDialog.locator(".ant-select-content")).toHaveAttribute("title", tableSchema!);
  const searchTableName = await page.evaluate(async ({ id, schema }) =>
    (await window.dbStudio.database.tables(id, schema)).find((table) => table.type === "table")?.name ?? null,
  { id: connectionId!, schema: tableSchema! });
  expect(searchTableName).toBeTruthy();
  await objectSearchDialog.getByRole("textbox", { name: "搜索数据库对象" }).fill(searchTableName!);
  await expect(objectSearchDialog).toContainText(`${tableSchema}.${searchTableName}`);
  await objectSearchDialog.getByRole("button", { name: "打开 SQL 草稿" }).click();
  const queryEditor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  await expect(queryEditor).toHaveValue(new RegExp(searchTableName!));
  await expect(page.locator(".wb-query-tabs .ant-tabs-tab")).toHaveCount(2);
  await page.locator(".wb-query-tabs .ant-tabs-tab").last().locator(".ant-tabs-tab-remove").click();
  await expect(page.locator(".wb-query-tabs .ant-tabs-tab")).toHaveCount(1);
  await page.keyboard.press("Escape");
  // Expanding an unopened schema selects it and loads its table metadata.
  const schemaIsOpen = await schemaNode.evaluate((node) => node.classList.contains("ant-tree-treenode-switcher-open"));
  if (!schemaIsOpen) await schemaNode.locator(".ant-tree-switcher").click();
  await expect(page.locator(".sql-workbench .object-tree")).toContainText("Tables", { timeout: 15_000 });

  // Navicat hierarchy: Fields, Indexes and Foreign Keys load actual metadata.
  const treeText = await page.locator(".sql-workbench .object-tree").innerText();
  expect(treeText).not.toContain("Triggers");
  // Ancestor tree nodes also match descendants by text; choose the last match
  // so the switcher belongs to the Tables group itself, not its schema/root.
  const tablesGroupIndex = await page.evaluate(() => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((node) => node.querySelector(".tree-node-title-text")?.textContent?.trim() === "Tables"));
  expect(tablesGroupIndex).toBeGreaterThanOrEqual(0);
  const tablesGroup = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(tablesGroupIndex);
  await expect(tablesGroup).toBeVisible();
  await expect(tablesGroup.locator(".ant-tree-switcher svg.wb-tree-chevron")).toBeVisible();
  await expect(tablesGroup.locator(".ant-tree-iconEle")).toBeHidden();
  const isTablesGroupOpen = await tablesGroup.evaluate((node) => node.classList.contains("ant-tree-treenode-switcher-open"));
  if (!isTablesGroupOpen) await tablesGroup.locator(".ant-tree-switcher").click();
  const hasTableRow = await page.evaluate(() => {
    const rows = Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
      .map((row) => ({
        title: row.querySelector(".tree-node-title-text")?.textContent?.trim() ?? "",
        depth: row.querySelectorAll(".ant-tree-indent-unit").length,
      }));
    const groupIndex = rows.findLastIndex((row) => row.title === "Tables");
    if (groupIndex < 0) return false;
    const groupDepth = rows[groupIndex]!.depth;
    return rows.slice(groupIndex + 1).some((row) => row.depth === groupDepth + 1
      && row.title.length > 0 && !["Tables", "Views", "Fields", "Indexes", "Foreign Keys", "分区"].includes(row.title));
  });
  // The selected connection may expose different table names; the tree must
  // show at least one real table row beneath the Navicat Tables group.
  expect(hasTableRow).toBe(true);
  const tableIndex = await page.evaluate(() => {
    const rows = Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"));
    const groupIndex = rows.findLastIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === "Tables");
    if (groupIndex < 0) return -1;
    const groupDepth = rows[groupIndex]!.querySelectorAll(".ant-tree-indent-unit").length;
    return rows.findIndex((row, index) => index > groupIndex
      && row.querySelectorAll(".ant-tree-indent-unit").length === groupDepth + 1
      && !!row.querySelector(".tree-node-title-text")
      && !["Tables", "Views", "Fields", "Indexes", "Foreign Keys", "分区"].includes(row.querySelector(".tree-node-title-text")?.textContent?.trim() ?? ""));
  });
  expect(tableIndex).toBeGreaterThanOrEqual(0);
  const tableNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(tableIndex);
  const tableIsOpen = await tableNode.evaluate((node) => node.classList.contains("ant-tree-treenode-switcher-open"));
  if (!tableIsOpen) await tableNode.locator(".ant-tree-switcher").click();
  await expect(page.locator(".sql-workbench .object-tree")).toContainText("Fields");
  await expect(page.locator(".sql-workbench .object-tree")).toContainText("Indexes");
  await expect(page.locator(".sql-workbench .object-tree")).toContainText("Foreign Keys");
  const fieldsGroupIndex = await page.evaluate(() => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === "Fields"));
  expect(fieldsGroupIndex).toBeGreaterThanOrEqual(0);
  const fieldsGroup = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(fieldsGroupIndex);
  if (await fieldsGroup.locator(".ant-tree-switcher:not(.ant-tree-switcher-noop)").count()) {
    await fieldsGroup.locator(".ant-tree-switcher").click();
  }
  const fieldLeaf = page.locator(".sql-workbench .object-tree .tree-field").first();
  await expect(fieldLeaf).toBeVisible({ timeout: 10_000 });
  await fieldLeaf.click({ button: "right" });
  contextLabels = await page.locator(".tree-context-menu .tree-context-item").allInnerTexts();
  expect(contextLabels).toContain("复制字段名");
  expect(contextLabels).toContain("重命名字段…");
  expect(contextLabels).toContain("在表设计器中打开");
  await page.keyboard.press("Escape");
  const indexesGroupIndex = await page.evaluate(() => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === "Indexes"));
  expect(indexesGroupIndex).toBeGreaterThanOrEqual(0);
  const indexesGroup = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(indexesGroupIndex);
  if (await indexesGroup.locator(".ant-tree-switcher:not(.ant-tree-switcher-noop)").count()) {
    await indexesGroup.locator(".ant-tree-switcher").click();
    const indexedTableName = await tableNode.locator(".tree-node-title-text").innerText();
    const indexNames = await page.evaluate(async ({ id, schema, tableName }) =>
      (await window.dbStudio.database.indexes(id, tableName, schema)).map((index) => index.name),
    { id: connectionId!, schema: tableSchema!, tableName: indexedTableName.trim() });
    if (indexNames.length > 0) {
      await expect(page.locator(".sql-workbench .tree-node-title-text").filter({ hasText: indexNames[0]! }))
        .toBeVisible({ timeout: 10_000 });
    }
  }
  const foreignKeyGroupIndex = await page.evaluate(() => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === "Foreign Keys"));
  expect(foreignKeyGroupIndex).toBeGreaterThanOrEqual(0);
  const foreignKeyGroup = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(foreignKeyGroupIndex);
  if (await foreignKeyGroup.locator(".ant-tree-switcher:not(.ant-tree-switcher-noop)").count()) {
    await foreignKeyGroup.locator(".ant-tree-switcher").click();
    const expandedTableName = await tableNode.locator(".tree-node-title-text").innerText();
    const foreignKeyCount = await page.evaluate(async ({ id, schema, tableName }) =>
      (await window.dbStudio.database.foreignKeys(id, tableName, schema)).length,
    { id: connectionId!, schema: tableSchema!, tableName: expandedTableName.trim() });
    if (foreignKeyCount > 0) {
      await expect(foreignKeyGroup).toContainText("→", { timeout: 10_000 });
    }
  }
  await page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(tableIndex)
    .locator(".tree-node-title").click({ button: "right" });
  contextLabels = await page.locator(".tree-context-menu .tree-context-item").allInnerTexts();
  expect(contextLabels).toContain("查询前 100 条");
  expect(contextLabels).toContain("查看字段");
  expect(contextLabels).toContain("打开表");
  expect(contextLabels).toContain("设计表…");
  const spatialStructureSubmenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^空间结构$/ });
  await expect(spatialStructureSubmenu).toBeVisible();
  await spatialStructureSubmenu.hover();
  await expect(page.getByRole("menuitem", { name: "添加几何列…" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "创建空间索引…" })).toBeVisible();
  const addConstraintSubmenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^添加约束$/ });
  await expect(addConstraintSubmenu).toBeVisible();
  await addConstraintSubmenu.hover();
  await expect(page.getByRole("menuitem", { name: "添加主键…" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "添加唯一约束…" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(tableIndex)
    .locator(".tree-node-title").click({ button: "right" });
  expect(contextLabels).toContain("设置表权限…");
  const dumpSubmenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^转储 SQL 文件$/ });
  await expect(dumpSubmenu).toBeVisible();
  await dumpSubmenu.hover();
  await expect(page.getByRole("menuitem", { name: "表结构 SQL…" })).toBeVisible();
  const copySubmenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^复制$/ });
  await expect(copySubmenu).toBeVisible();
  const duplicateSubmenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^复制表$/ });
  await expect(duplicateSubmenu).toBeVisible();
  await duplicateSubmenu.hover();
  await expect(page.getByRole("menuitem", { name: "结构与数据…" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "仅结构…" })).toBeVisible();
  await page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: "维护" }).hover();
  const vacuumDraft = page.getByRole("menuitem", { name: "生成 VACUUM 草稿" });
  await expect(page.getByRole("menuitem", { name: "生成 REINDEX TABLE 草稿" })).toBeVisible();
  await expect(vacuumDraft).toBeVisible();
  await vacuumDraft.click();
  await expect(page.locator("textarea[aria-label='SQL 编辑器']")).toHaveValue(/VACUUM/);
  await page.locator(".wb-query-tabs .ant-tabs-tab").last().locator(".ant-tabs-tab-remove").click();
  await expect(page.locator(".wb-query-tabs .ant-tabs-tab")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "折叠全部对象" }).click();
  await expect(page.locator(".sql-workbench .object-tree .ant-tree-treenode-switcher-open")).toHaveCount(0);
});

test("object browser lists schema functions under a Navicat-style Functions group", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const target = await page.evaluate(async () => {
    const connection = (await window.dbStudio.connections.list()).find((item) => item.engine === "postgres");
    if (!connection) return null;
    for (const schema of await window.dbStudio.database.schemas(connection.id)) {
      const functions = await window.dbStudio.database.functions(connection.id, schema);
      if (functions.length) return { connectionId: connection.id, name: connection.name, schema, fn: functions[0] };
    }
    return null;
  });
  expect(target, "a PostgreSQL schema with at least one visible function is required for this E2E").not.toBeNull();

  const connectionSelect = page.getByLabel("当前查询连接");
  await connectionSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: `${target!.name} · postgres` }).click();
  const schemaSelect = page.getByLabel("当前查询 Schema");
  await schemaSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: target!.schema }).click();

  const tree = page.locator(".sql-workbench .object-tree");
  const rowByTitle = (title: string) => tree.locator(".ant-tree-treenode").filter({
    has: page.getByText(title, { exact: true }),
  });
  const schemaNode = rowByTitle(target!.schema).first();
  await expect(schemaNode).toBeVisible({ timeout: 15_000 });
  if (!(await schemaNode.evaluate((row) => row.classList.contains("ant-tree-treenode-switcher-open")))) {
    await schemaNode.locator(".ant-tree-switcher").click();
  }
  const functionsNode = rowByTitle("Functions");
  await expect(functionsNode).toBeVisible({ timeout: 20_000 });
  if (!(await functionsNode.evaluate((row) => row.classList.contains("ant-tree-treenode-switcher-open")))) {
    await functionsNode.locator(".ant-tree-switcher").click();
  }

  const functionTitle = `${target!.fn.packageName ? `${target!.fn.packageName}.` : ""}${target!.fn.name}(${target!.fn.signature})`;
  await rowByTitle(functionTitle).locator(".tree-node-title").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "复制函数名" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "插入函数名到 SQL" })).toBeVisible();
  await page.keyboard.press("Escape");
});

test("isolated SQLite tabs execute concurrently without mixing results", async () => {
  test.skip(!process.env.DBSTUDIO_ISOLATED_TABS || !process.env.DBSTUDIO_TAURI_CONFIG_DIR || !process.env.WEBVIEW2_USER_DATA_FOLDER, "requires an isolated test configuration");
  const page = await attach();
  await page.waitForFunction(() => !!window.dbStudio?.connections);
  await page.evaluate(() => window.dbStudio.connections.save({
    id: "sqlite-tabs", name: "SQLite Tabs", engine: "sqlite", path: ":memory:",
  }));
  await page.reload();
  await expect(page.locator(".sql-workbench .panel-toolbar .ant-select").first()).toContainText("SQLite Tabs");
  const tabs = page.locator(".sql-workbench .wb-query-tabs .ant-tabs-tab");
  const editor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  const tools = page.locator(".sql-workbench .panel-toolbar");
  const run = tools.getByRole("button", { name: "执行查询", exact: true });
  const result = page.locator(".sql-workbench .wb-results .ant-table-row").first();
  const values = JSON.stringify(Array.from({ length: 300 }, (_, i) => i));
  await editor.fill(`SELECT 123456 AS first_result, sum(a.value*b.value+c.value)
    FROM json_each('${values}') a, json_each('${values}') b, json_each('${values}') c`);
  await run.click();
  await tools.getByRole("button", { name: "新建查询" }).click();
  await editor.fill("SELECT 654321 AS second_result");
  await run.click();
  await expect(result).toContainText("654321");
  await tabs.first().click();
  await expect(result).toContainText("123456");
  await expect(result).not.toContainText("654321");
});

test("SQL editor supports multiple independent query windows", async () => {
  const page = await attach();
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const tabs = page.locator(".sql-workbench .wb-query-tabs .ant-tabs-tab");
  const editor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  await expect(tabs).toHaveCount(1);

  await editor.fill("SELECT 1 -- first");
  await page.locator(".sql-workbench .panel-toolbar").getByRole("button", { name: "新建查询" }).click();
  await expect(tabs).toHaveCount(2);
  await editor.fill("SELECT 2 -- second");

  await tabs.first().click();
  await expect(editor).toHaveValue("SELECT 1 -- first");
  await tabs.nth(1).click();
  await expect(editor).toHaveValue("SELECT 2 -- second");

  // Database context is per window: switching tabs moves the connection
  // selector with it, so the object browser never needs re-selection.
  const connSelect = page.locator(".sql-workbench .panel-toolbar .ant-select").first();
  const selectedConnection = async () => (await connSelect.locator(".ant-select-content").innerText()).trim();
  await tabs.first().click();
  await expect(connSelect.locator(".ant-select-content")).toHaveText(/\S/);
  const firstConnection = await selectedConnection();
  await tabs.nth(1).click();
  await expect(connSelect.locator(".ant-select-content")).toHaveText(/\S/);
  await connSelect.click();
  const triggerBox = await connSelect.locator("button.safe-select-trigger").boundingBox();
  const dropdownBox = await page.locator(".safe-select-dropdown").first().boundingBox();
  expect(triggerBox).not.toBeNull();
  expect(dropdownBox).not.toBeNull();
  expect(Math.abs(dropdownBox!.x - triggerBox!.x)).toBeLessThanOrEqual(8);
  expect(Math.abs(dropdownBox!.y - (triggerBox!.y + triggerBox!.height))).toBeLessThanOrEqual(10);
  await page.locator(".ant-select-item-option").nth(1).click();
  const secondConnection = await selectedConnection();
  expect(secondConnection).not.toBe(firstConnection);
  await tabs.first().click();
  await expect(connSelect.locator(".ant-select-content")).toHaveText(firstConnection);
  await tabs.nth(1).click();
  await expect(connSelect.locator(".ant-select-content")).toHaveText(secondConnection);

  // Closing a window keeps the other window's SQL intact.
  await tabs.nth(1).locator(".ant-tabs-tab-remove").click();
  await expect(tabs).toHaveCount(1);
  await expect(editor).toHaveValue("SELECT 1 -- first");
});

test("SQL editor runs only the selected SQL text", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });

  const postgres = await page.evaluate(async () => (await window.dbStudio.connections.list())
    .find((item) => item.engine === "postgres") ?? null);
  expect(postgres).not.toBeNull();
  const connectionSelect = page.getByLabel("当前查询连接");
  await connectionSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: `${postgres!.name} · postgres` }).click();

  const editor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  const sql = "SELECT * FROM dbstudio_e2e_missing_selected_execution_table_20261201;\nSELECT 42 AS selected_value;";
  await editor.fill(sql);
  const selectedSql = "SELECT 42 AS selected_value;";
  await editor.evaluate((element, selection) => {
    const textarea = element as HTMLTextAreaElement;
    const start = textarea.value.indexOf(selection);
    textarea.focus();
    textarea.setSelectionRange(start, start + selection.length);
  }, selectedSql);
  await expect.poll(() => editor.evaluate((element) => {
    const textarea = element as HTMLTextAreaElement;
    return textarea.value.slice(textarea.selectionStart, textarea.selectionEnd);
  })).toBe(selectedSql);

  const [exported] = await Promise.all([
    page.evaluate(() => new Promise<{ sql: string; connectionId: string }>((resolve, reject) => {
      const database = window.dbStudio.database;
      const original = database.exportQuery;
      if (typeof original !== "function") {
        reject(new Error("The desktop bridge did not register SQL export"));
        return;
      }
      database.exportQuery = async (connectionId, sql) => {
        database.exportQuery = original;
        resolve({ sql, connectionId });
        return null;
      };
    })),
    page.locator(".sql-workbench .panel-toolbar").getByRole("button", { name: "执行并导出" }).click(),
  ]);
  expect(exported).toEqual({ sql: selectedSql, connectionId: postgres!.id });

  await page.locator(".sql-workbench .panel-toolbar").getByRole("button", { name: "执行查询" }).click();
  const results = page.locator(".sql-workbench .wb-results");
  await expect(results.locator(".ant-table-row")).toHaveCount(1, { timeout: 20_000 });
  await expect(results).toContainText("selected_value");
  await expect(results).toContainText("42");
  await expect(results.locator(".wb-error")).toHaveCount(0);
  await expect(editor).toHaveValue(sql);
  await expect.poll(() => editor.evaluate((element) => {
    const textarea = element as HTMLTextAreaElement;
    return textarea.value.slice(textarea.selectionStart, textarea.selectionEnd);
  })).toBe(selectedSql);

  await editor.fill("SELECT n, repeat('x', 20000) AS payload FROM generate_series(1, 110) AS n");
  await page.locator(".sql-workbench .panel-toolbar").getByRole("button", { name: "执行查询" }).click();
  await expect(results.locator(".ant-table-row")).toHaveCount(100, { timeout: 20_000 });
  await expect(results.locator(".ant-table-row").first()).toContainText("xxxxxxxx");
  await expect(results.locator(".ant-table-row").first()).not.toContainText("〔大字段已省略〕");
  await results.locator(".ant-pagination-next button").click();
  await expect(results.locator(".ant-table-row")).toHaveCount(10);
  await expect(results.locator(".ant-table-row").first()).toContainText("101");
});

test("SQL editor and results are stacked with an object-browser context menu", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });

  const editorBox = await page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']").boundingBox();
  const resultsBox = await page.locator(".sql-workbench .wb-results").boundingBox();
  expect(editorBox).not.toBeNull();
  expect(resultsBox).not.toBeNull();
  expect(resultsBox!.y).toBeGreaterThan(editorBox!.y + editorBox!.height);
  await expect(page.locator(".wb-sql-splitter")).toBeVisible();

  const rootNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode")
    .filter({ hasText: "PostgreSQL" }).first();
  await rootNode.locator(".tree-node-title").click({ button: "right" });
  await expect(page.locator(".tree-context-menu .tree-context-item").first()).toBeVisible({ timeout: 10_000 });
  const labels = await page.locator(".tree-context-menu .tree-context-item").allInnerTexts();
  expect(labels.some((label) => label.includes("新建 SQL 查询"))).toBe(true);
  await page.keyboard.press("Escape");
});

test("QGIS-style query builder creates a reviewable SELECT draft", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const target = await page.evaluate(async () => {
    const connection = (await window.dbStudio.connections.list()).find((item) => item.engine === "postgres");
    if (!connection) return null;
    for (const schema of await window.dbStudio.database.schemas(connection.id)) {
      const table = (await window.dbStudio.database.tables(connection.id, schema)).find((item) => item.type === "table");
      if (table) return { connectionName: connection.name, schema, table: table.name };
    }
    return null;
  });
  expect(target).not.toBeNull();

  const connectionSelect = page.getByLabel("当前查询连接");
  await connectionSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: `${target!.connectionName} · postgres` }).click();
  const schemaSelect = page.getByLabel("当前查询 Schema");
  await schemaSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: target!.schema }).click();
  const builderButton = page.getByRole("button", { name: "查询构建器" });
  await expect(builderButton).toBeEnabled({ timeout: 20_000 });
  await builderButton.click();

  const dialog = page.getByRole("dialog", { name: "查询构建器" });
  await expect(dialog).toBeVisible();
  await expect(dialog.locator(".query-builder-columns .ant-checkbox-wrapper").first()).toBeVisible({ timeout: 20_000 });
  await dialog.getByRole("textbox", { name: "过滤条件" }).fill("1 = 1");
  await dialog.getByRole("spinbutton", { name: "最大行数" }).fill("25");
  await dialog.getByRole("button", { name: "生成到 SQL 编辑器" }).click();

  const sql = await page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']").inputValue();
  expect(sql).toContain(`FROM "${target!.schema}"."${target!.table}"`);
  expect(sql).toContain("WHERE 1 = 1");
  expect(sql).toContain("LIMIT 25");
  await expect(dialog).not.toBeVisible();
});

test("SQL favorites restore their saved text and connection as query presets", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const postgres = await page.evaluate(async () => (await window.dbStudio.connections.list())
    .find((item) => item.engine === "postgres") ?? null);
  expect(postgres).not.toBeNull();
  const favoriteTitle = `DB Studio E2E query preset ${Date.now()}`;

  const connectionSelect = page.locator(".sql-workbench .panel-toolbar .ant-select").first();
  await connectionSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: `${postgres!.name} · postgres` }).click();
  const editor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  const savedSql = "SELECT 4242 AS db_studio_e2e_preset";
  await editor.fill(savedSql);

  const toolbar = page.locator(".sql-workbench .panel-toolbar");
  await toolbar.getByRole("button", { name: "历史" }).click();
  const drawer = page.getByRole("dialog", { name: /查询历史与收藏/ });
  await expect(drawer).toBeVisible();
  await drawer.getByRole("button", { name: "收藏当前 SQL" }).click();
  const favoriteDialog = page.getByRole("dialog", { name: "收藏查询" });
  await favoriteDialog.getByPlaceholder("收藏名称").fill(favoriteTitle);
  await favoriteDialog.getByRole("button", { name: "保存收藏" }).click();
  await drawer.getByRole("tab", { name: "收藏夹" }).click();

  await page.keyboard.press("Escape");
  await editor.fill("SELECT 0 AS changed_draft");
  await toolbar.getByRole("button", { name: "历史" }).click();
  const favorites = page.getByRole("dialog", { name: /查询历史与收藏/ });
  await favorites.getByRole("tab", { name: "收藏夹" }).click();
  const favoriteRow = favorites.locator(".ant-list-item").filter({ hasText: favoriteTitle });
  await expect(favoriteRow).toBeVisible();
  await favoriteRow.getByRole("button", { name: "载入" }).click();
  await expect(editor).toHaveValue(savedSql);
  await expect(connectionSelect.locator(".ant-select-content")).toContainText(postgres!.name);
  await page.evaluate(async (title) => {
    const favorite = (await window.dbStudio.queryHistory.list()).favorites
      .find((entry) => entry.title === title);
    if (favorite) await window.dbStudio.queryHistory.removeFavorite(favorite.id);
  }, favoriteTitle);
});

test("a running PostgreSQL query can be cancelled from its query window", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const postgres = await page.evaluate(async () => (await window.dbStudio.connections.list())
    .find((item) => item.engine === "postgres") ?? null);
  expect(postgres).not.toBeNull();
  const connectionSelect = page.getByLabel("当前查询连接");
  await connectionSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: `${postgres!.name} · postgres` }).click();

  const editor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  await editor.fill("SELECT pg_sleep(30)");
  const toolbar = page.locator(".sql-workbench .panel-toolbar");
  await toolbar.getByRole("button", { name: "执行查询" }).click();
  const cancelButton = toolbar.getByRole("button", { name: "取消查询" });
  await expect(cancelButton).toBeVisible({ timeout: 10_000 });
  await expect.poll(() => page.evaluate(async () => {
    const connection = (await window.dbStudio.connections.list()).find((item) => item.engine === "postgres");
    if (!connection) return false;
    const active = await window.dbStudio.database.query(connection.id,
      "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid <> pg_backend_pid() AND state = 'active' AND query LIKE '%pg_sleep(30)%') AS running");
    return active.rows[0]?.running === true;
  }), { timeout: 15_000, intervals: [250, 500, 1_000] }).toBe(true);
  await cancelButton.click();
  await expect(page.locator(".sql-workbench .wb-results")).toContainText("查询已取消。", { timeout: 10_000 });
});

test("PostGIS processing menu generates a buffer analysis draft", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const source = await page.evaluate(async () => {
    const connection = (await window.dbStudio.connections.list()).find((item) => item.engine === "postgres");
    if (!connection) return null;
    for (const schema of await window.dbStudio.database.schemas(connection.id)) {
      for (const table of await window.dbStudio.database.tables(connection.id, schema)) {
        if (table.type !== "table") continue;
        const column = (await window.dbStudio.database.columns(connection.id, table.name, schema))
          .find((item) => /^(geometry|geography)$/i.test(item.dataType.trim()));
        if (column) return { connectionName: connection.name, connectionId: connection.id, database: connection.database ?? "", schema, table: table.name, column: column.name };
      }
    }
    return null;
  });
  expect(source, "a PostGIS table with a geometry/geography column is required for this E2E").not.toBeNull();

  const connectionSelect = page.locator(".sql-workbench .panel-toolbar .ant-select").first();
  await connectionSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: `${source!.connectionName} · postgres` }).click();
  const rootIndex = await page.evaluate((name) => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === name), source!.connectionName);
  expect(rootIndex).toBeGreaterThanOrEqual(0);
  const rootNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(rootIndex);
  if (!(await rootNode.evaluate((row) => row.classList.contains("ant-tree-treenode-switcher-open")))) {
    await rootNode.locator(".ant-tree-switcher").click();
  }
  await expect(page.locator(".sql-workbench .object-tree")).toContainText(source!.database, { timeout: 20_000 });
  const databaseIndex = await page.evaluate((name) => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === name), source!.database);
  expect(databaseIndex).toBeGreaterThanOrEqual(0);
  const databaseNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(databaseIndex);
  if (!(await databaseNode.evaluate((row) => row.classList.contains("ant-tree-treenode-switcher-open")))) {
    await databaseNode.locator(".ant-tree-switcher").click();
  }
  await expect(page.locator(".sql-workbench .object-tree")).toContainText(source!.schema, { timeout: 20_000 });
  const schemaSelect = page.locator(".sql-workbench .panel-toolbar .ant-select").nth(2);
  await schemaSelect.click();
  await page.locator(".ant-select-item-option").filter({ hasText: source!.schema }).click();

  const schemaIndex = await page.evaluate((name) => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === name), source!.schema);
  expect(schemaIndex).toBeGreaterThanOrEqual(0);
  const schemaNode = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(schemaIndex);
  if (!(await schemaNode.evaluate((row) => row.classList.contains("ant-tree-treenode-switcher-open")))) {
    await schemaNode.locator(".ant-tree-switcher").click();
  }
  await expect(page.locator(".sql-workbench .object-tree")).toContainText("Tables", { timeout: 20_000 });
  const tablesGroupIndex = await page.evaluate(() => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === "Tables"));
  expect(tablesGroupIndex).toBeGreaterThanOrEqual(0);
  const tablesGroup = page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(tablesGroupIndex);
  if (!(await tablesGroup.evaluate((row) => row.classList.contains("ant-tree-treenode-switcher-open")))) {
    await tablesGroup.locator(".ant-tree-switcher").click();
  }
  const tableIndex = await page.evaluate((name) => Array.from(document.querySelectorAll(".sql-workbench .object-tree .ant-tree-treenode"))
    .findIndex((row) => row.querySelector(".tree-node-title-text")?.textContent?.trim() === name), source!.table);
  expect(tableIndex).toBeGreaterThanOrEqual(0);
  await page.locator(".sql-workbench .object-tree .ant-tree-treenode").nth(tableIndex)
    .locator(".tree-node-title").click({ button: "right" });
  const spatialStructureMenu = page.locator(".tree-context-menu .tree-context-item[aria-haspopup]").filter({ hasText: /^空间结构$/ });
  await expect(spatialStructureMenu).toBeVisible();
  await spatialStructureMenu.hover();
  await page.getByRole("menuitem", { name: "空间处理器…" }).click();

  const dialog = page.locator(".ant-modal.postgis-processing-modal");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("button", { name: "生成 SQL 草稿" })).toBeEnabled({ timeout: 20_000 });
  await expect(dialog.locator(".ant-select").first().locator(".ant-select-content")).toContainText(source!.column);
  await dialog.getByRole("spinbutton", { name: "缓冲距离" }).fill("250");
  await dialog.getByRole("button", { name: "生成 SQL 草稿" }).click();

  const queryEditor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  await expect(queryEditor).toHaveValue(/ST_Buffer/);
  const generatedSql = await queryEditor.inputValue();
  expect(generatedSql).toContain(`ST_Buffer(src."${source!.column.replaceAll('"', '""')}", 250)`);
  expect(generatedSql).toContain(`FROM "${source!.schema.replaceAll('"', '""')}"."${source!.table.replaceAll('"', '""')}" AS src`);
  const queryTabs = page.locator(".wb-query-tabs .ant-tabs-tab");
  await expect(queryTabs).toHaveCount(2);
  await queryTabs.last().locator(".ant-tabs-tab-remove").click();
  await expect(queryTabs).toHaveCount(1);
});

test("spatial result viewer renders geometry columns", async () => {
  const page = await attach();
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const connSelect = page.locator(".sql-workbench .panel-toolbar .ant-select").first();
  await connSelect.click();
  const postgresOption = page.locator(".ant-select-item-option").filter({ hasText: "PostgreSQL" }).first();
  await expect(postgresOption).toBeVisible();
  await postgresOption.click();
  await page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']")
    .fill("SELECT ST_GeomFromText('POLYGON((116 39,117 39,117 40,116 40,116 39))', 4326) AS geom, 9223372036854775807::bigint AS big, '{\"a\":1}'::json AS doc");
  await page.locator(".sql-workbench .panel-toolbar").getByRole("button", { name: "执行查询" }).click();
  await expect(page.locator(".sql-workbench .wb-results .ant-table-row")).toHaveCount(1, { timeout: 20_000 });

  await page.getByRole("button", { name: "空间结果预览" }).click();
  await expect(page.locator(".spatial-drawer .spatial-canvas")).toBeVisible({ timeout: 10_000 });
  await expect(page.locator(".spatial-drawer .spatial-toolbar")).toContainText("geom");
  await expect(page.locator(".spatial-drawer .spatial-toolbar")).toContainText("1 / 1 行");

  // Clicking the interior of a polygon (not just its border) must select it,
  // and must never unmount the workbench (a Buffer reference used to blank it).
  const canvas = page.locator(".spatial-canvas");
  const box = await canvas.boundingBox();
  await canvas.click({ position: { x: box!.width / 2, y: box!.height / 2 } });
  await expect(page.locator(".spatial-drawer .spatial-inspector")).toContainText("行号");
  await expect(page.locator(".spatial-drawer .spatial-inspector")).toContainText("big");
  const zoomToSelected = page.getByRole("button", { name: "缩放到选中要素" });
  await expect(zoomToSelected).toBeEnabled();
  await zoomToSelected.click();

  const renderer = page.locator(".spatial-toolbar .ant-select").nth(1);
  await renderer.click();
  await page.locator(".ant-select-item-option").filter({ hasText: "分类渲染" }).click();
  await expect(page.locator(".spatial-legend")).toContainText("9223372036854775807");
  await renderer.click();
  await page.locator(".ant-select-item-option").filter({ hasText: "热力图" }).click();
  await expect(page.locator(".spatial-toolbar")).toContainText("热力图需要点几何");

  const measureTool = page.locator(".spatial-toolbar .ant-select").nth(2);
  await measureTool.click();
  await page.locator(".ant-select-item-option").filter({ hasText: "测量距离" }).click();
  const canvasBox = await canvas.boundingBox();
  await canvas.click({ position: { x: canvasBox!.width * 0.32, y: canvasBox!.height * 0.35 } });
  await canvas.click({ position: { x: canvasBox!.width * 0.68, y: canvasBox!.height * 0.62 } });
  await expect(page.locator(".spatial-toolbar")).toContainText(/\b(m|km)\b/);
  await measureTool.click();
  await page.locator(".ant-select-item-option").filter({ hasText: "测量面积" }).click();
  await canvas.click({ position: { x: canvasBox!.width * 0.32, y: canvasBox!.height * 0.35 } });
  await canvas.click({ position: { x: canvasBox!.width * 0.68, y: canvasBox!.height * 0.35 } });
  await canvas.click({ position: { x: canvasBox!.width * 0.5, y: canvasBox!.height * 0.68 } });
  await page.getByRole("button", { name: "完成测量" }).click();
  await expect(page.locator(".spatial-toolbar")).toContainText(/(m²|km²)/);
  await page.getByRole("button", { name: "保存为命名图层…" }).click();
  const namedLayerDialog = page.getByRole("dialog", { name: "保存为命名图层" });
  await namedLayerDialog.getByRole("textbox", { name: "命名图层名称" }).fill("codex_spatial_view");
  await namedLayerDialog.getByRole("button", { name: "生成视图草稿" }).click();
  const queryEditor = page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']");
  const activeSchema = await page.locator(".sql-workbench .panel-toolbar .ant-select").nth(2)
    .locator(".ant-select-content").innerText();
  const viewDraft = await queryEditor.inputValue();
  expect(viewDraft).toContain(`CREATE VIEW "${activeSchema || "public"}"."codex_spatial_view" AS`);
  expect(viewDraft).toContain("ST_GeomFromText");
  const queryTabs = page.locator(".wb-query-tabs .ant-tabs-tab");
  await expect(queryTabs).toHaveCount(2);
  await queryTabs.last().locator(".ant-tabs-tab-remove").click();
  await expect(queryTabs).toHaveCount(1);
  await expect(page.locator(".sql-workbench")).toBeVisible();
  await expect(page.locator(".spatial-drawer")).toHaveCount(0);
});

test("global workbench tokens are consistent across all pages", async () => {
  const page = await attach();
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });

  // Read the authoritative tokens once; every page must compute the same values.
  const tokens = await page.evaluate(() => {
    const style = getComputedStyle(document.documentElement);
    return {
      brand: style.getPropertyValue("--wb-brand").trim(),
      brandHover: style.getPropertyValue("--wb-brand-hover").trim(),
      toolbar: style.getPropertyValue("--wb-bg-toolbar").trim(),
      hover: style.getPropertyValue("--wb-bg-hover").trim(),
      selected: style.getPropertyValue("--wb-bg-selected").trim(),
      border: style.getPropertyValue("--wb-border").trim(),
      text: style.getPropertyValue("--wb-text").trim(),
      fontSize: style.getPropertyValue("--wb-font-size").trim(),
      controlH: style.getPropertyValue("--wb-control-h").trim(),
    };
  });
  expect(tokens).toEqual({
    brand: "#315e87",
    brandHover: "#264d72",
    toolbar: "#f7f8f6",
    hover: "#edf1ed",
    selected: "#e6ede7",
    border: "#e2e7e1",
    text: "#232925",
    fontSize: "12px",
    controlH: "26px",
  });

  const sample = async () => page.evaluate(() => {
    const shell = document.querySelector(".shell");
    const status = document.querySelector(".compiled-wb-statusbar .wb-statusbar, .wb-app .wb-statusbar");
    return {
      font: shell ? getComputedStyle(shell).fontSize : "",
      toolbarBg: document.querySelector(".topbar, .wb-toolbar")
        ? getComputedStyle(document.querySelector(".topbar, .wb-toolbar")!).backgroundColor : "",
      statusH: status ? getComputedStyle(status).height : "",
    };
  });

  // SQL page (compiled shell, bridged to shared components).
  await page.locator(".connection-select").first().click();
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const sql = await sample();
  expect(sql.font).toBe("12px");
  expect(sql.statusH).toBe("24px");
  await expect(page.locator(".sql-workbench.wb-app")).toBeVisible();
  await expect(page.locator(".panel-toolbar.wb-toolbar")).toBeVisible();
  // Every compiled-shell action button adopts the shared WbToolButton class.
  const compiledButtons = await page.evaluate(() => {
    const buttons = Array.from(document.querySelectorAll(".sql-workbench .panel-toolbar .wb-tool-btn"));
    return { total: buttons.length, shared: buttons.filter((b) => b.classList.contains("wb-tool-btn")).length };
  });
  expect(compiledButtons.total).toBeGreaterThan(0);
  expect(compiledButtons.shared).toBe(compiledButtons.total);
  await expect(page.locator(".sql-workbench .wb-statusbar")).toBeVisible();

  // MongoDB page (real WbWorkbench tree).
  const mongoCard = page.locator(".connection-card").filter({ hasText: "MongoDB" }).first();
  if (await mongoCard.count()) await mongoCard.locator("button").first().click();
  await page.getByRole("button", { name: "Mongo 文档" }).first().click();
  await expect(page.locator(".wb-app.mongo-page")).toBeVisible({ timeout: 10_000 });
  const mongo = await sample();
  expect(mongo.font).toBe("12px");
  expect(mongo.statusH).toBe("24px");

  // GIS page (real WbWorkbench tree).
  await page.getByRole("button", { name: "GIS 交换" }).first().click();
  await expect(page.locator(".wb-app.gis-exchange")).toBeVisible({ timeout: 10_000 });
  const gis = await sample();
  expect(gis.font).toBe("12px");
  expect(gis.statusH).toBe("24px");

  // Restore a SQL connection so tool-launcher buttons are enabled again.
  const pgCard = page.locator(".connection-card").filter({ hasText: "PostgreSQL" }).first();
  if (await pgCard.count()) await pgCard.locator("button").first().click();
});

test("phase 3 launcher opens spatial index and layer health panels", async () => {
  const page = await attach();
  await expect(page.locator(".phase3-launcher")).toBeVisible({ timeout: 20_000 });
  await expect(page.getByRole("button", { name: "索引诊断" })).toBeVisible();
  await page.getByRole("button", { name: "索引诊断" }).click();
  await expect(page.locator(".ant-drawer-title")).toContainText("空间索引诊断", { timeout: 10_000 });
  await page.locator(".ant-drawer-close").first().click();
  await expect(page.getByRole("button", { name: "图层体检" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "备份恢复" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "结构同步" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "数据同步" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "表设计器" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "自动化调度" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "BI 图表" })).toBeEnabled();
});

test("GIS exchange page has import/export segmented flow", async () => {
  const page = await attach();
  const gisButton = page.getByRole("button", { name: "GIS 交换" }).first();
  await expect(gisButton).toBeVisible({ timeout: 20_000 });
  await gisButton.click();
  await expect(page.locator(".gis-exchange")).toBeVisible({ timeout: 10_000 });
  await expect(page.locator(".gx-dropzone")).toBeVisible();
  await expect(page.getByRole("button", { name: /选择文件夹/ })).toBeVisible();
  fs.mkdirSync(path.dirname(gisInvalidFixture), { recursive: true });
  fs.writeFileSync(gisInvalidFixture, JSON.stringify({
    type: "FeatureCollection",
    name: "invalid_polygons",
    features: [{
      type: "Feature",
      properties: { id: 1 },
      geometry: { type: "Polygon", coordinates: [[[0, 0], [2, 2], [0, 2], [2, 0], [0, 0]]] },
    }],
  }));
  const geometryReport = await page.evaluate((input) => window.dbStudio.gis.validate(input, { sourceLayer: "invalid_polygons" }), gisInvalidFixture);
  expect(geometryReport.issueCount).toBe(1);
  expect(geometryReport.issues).toHaveLength(1);
  const geometryCheck = page.getByRole("button", { name: "检查几何" });
  const repairGeometry = page.getByRole("checkbox", { name: "导入前修复无效几何" });
  await expect(geometryCheck).toBeDisabled();
  await expect(repairGeometry).not.toBeChecked();
  await repairGeometry.check();
  await expect(repairGeometry).toBeChecked();
  await expect(geometryCheck).toBeDisabled();
  // The encoding field is disabled until a file is selected, and selecting one
  // requires the native dialog; the encoding override is covered by the
  // integration tests that run against real files.
  // switch to export mode
  await page.locator(".gis-exchange .ant-segmented-item").nth(1).click();
  await expect(page.locator(".gx-format-pill")).toHaveCount(EXPORT_FORMAT_COUNT, { timeout: 10_000 });
  await expect(page.getByPlaceholder("留空使用文件名")).toBeVisible();
  await expect(page.getByPlaceholder("默认；SHP / TAB 可指定 UTF-8、CP936")).toBeVisible();
});

test("MongoDB documents page has compact query bar and view switcher", async () => {
  const page = await attach();
  // select the MongoDB connection before opening the documents page
  const mongoCard = page.locator(".connection-card").filter({ hasText: "MongoDB" }).first();
  await expect(mongoCard).toBeVisible({ timeout: 20_000 });
  await mongoCard.locator("button").first().click();
  await page.getByRole("button", { name: "Mongo 文档" }).first().click();
  await expect(page.locator(".mongo-page")).toBeVisible({ timeout: 10_000 });
  await expect(page.locator(".mongo-labeled-prefix")).toHaveCount(2);
  await expect(page.locator(".json-mini")).toHaveCount(3);
  await expect(page.locator(".mongo-view-switch .ant-segmented-item")).toHaveCount(3);
  await expect(page.locator(".mongo-template")).toHaveCount(3);
  // switching to Aggregate replaces the three editors with a pipeline editor
  await page.locator(".mongo-mode-switch .ant-segmented-item").nth(1).click();
  await expect(page.locator(".mongo-page .json-mini-label")).toHaveText("Aggregate Pipeline");
});

test("topbar tool drawers close back to the workbench", async () => {
  const page = await attach();
  // The previous test leaves the MongoDB page open; return to SQL first.
  const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
  if (await sqlButton.count()) await sqlButton.click();
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  for (const name of ["BI 图表", "自动化调度"]) {
    await page.getByRole("button", { name }).first().click();
    await expect(page.locator(".ant-drawer-open .ant-drawer-title")).toBeVisible({ timeout: 10_000 });
    if (name === "BI 图表") await expect(page.locator(".bi-panel")).toBeVisible();
    await page.locator(".ant-drawer-open .ant-drawer-close").first().click();
    await expect(page.locator(".ant-drawer-mask")).toHaveCount(0, { timeout: 10_000 });
    await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 10_000 });
    // antd keeps drawer roots mounted after close. Their background must stay
    // transparent, otherwise a full-screen white layer hides the workbench.
    const backgrounds = await page.locator(".ant-drawer").evaluateAll(
      (els) => els.map((el) => getComputedStyle(el).backgroundColor));
    expect(backgrounds.length).toBeGreaterThan(0);
    expect(backgrounds.every((bg) => bg === "rgba(0, 0, 0, 0)")).toBe(true);
  }
});

test("SQL page opens AI assistant and history drawers", async () => {
  const page = await attach();
  // Ensure we are on the SQL page without clicking a button the SQL overlay
  // itself may be covering (the overlay is already active in some run orders).
  if (!(await page.locator(".sql-workbench").count())) {
    const sqlButton = page.getByRole("button", { name: "SQL 编辑器" }).first();
    if (await sqlButton.count()) await sqlButton.click();
  }
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const aiButton = page.locator(".panel-toolbar").getByRole("button", { name: "AI 助手" }).first();
  await expect(aiButton).toBeVisible({ timeout: 20_000 });
  await aiButton.click();
  await expect(page.locator(".ai-drawer-title")).toContainText("AI SQL Assistant", { timeout: 10_000 });
  await page.locator(".ant-drawer-open .ant-drawer-close").first().click();
  const history = page.locator(".toolbar-actions").getByRole("button", { name: "历史" });
  await expect(history).toBeVisible({ timeout: 10_000 });
  await history.click();
  const historyDrawer = page.locator(".query-history-drawer");
  await expect(historyDrawer).toBeVisible({ timeout: 10_000 });
  await historyDrawer.locator(".ant-drawer-close").click();
  await expect(historyDrawer).toBeHidden();
});

test("table editing preserves large fields and uses only complete keys", async () => {
  const page = await attach();
  page.setDefaultTimeout(10_000);
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const id = `e2e-bounded-editor-${process.pid}`;
  const fixture = path.join(root, ".cache", `${id}.sqlite`);
  try {
    await page.evaluate(async ({ id, fixture }) => {
      await window.dbStudio.connections.save({ id, name: id, engine: "sqlite", path: fixture });
      await window.dbStudio.database.query(id, "CREATE TABLE edit_preview (id TEXT PRIMARY KEY, label TEXT, payload TEXT)");
      await window.dbStudio.database.query(id,
        "INSERT INTO edit_preview VALUES ('complete', 'before', printf('%020000d',0)), (printf('%020000d',1), 'locked', 'visible')");
      window.dispatchEvent(new Event("db-studio:profiles-changed"));
    }, { id, fixture });
    await page.getByLabel("当前查询连接").click();
    await page.locator(".ant-select-item-option").filter({ hasText: id }).click();
    const tree = page.locator(".sql-workbench .object-tree");
    const row = (title: string) => tree.locator(".ant-tree-treenode").filter({
      has: page.getByText(title, { exact: true }),
    }).last();
    const expand = async (title: string) => {
      const node = row(title);
      await expect(node).toBeVisible();
      if (!(await node.evaluate((element) => element.classList.contains("ant-tree-treenode-switcher-open")))) {
        await node.locator(".ant-tree-switcher").click();
      }
    };
    await expand(id);
    await expand(path.basename(fixture));
    await expand("main");
    await expand("Tables");
    await row("edit_preview").locator(".tree-node-title").click({ button: "right" });
    await page.getByRole("menuitem", { name: "打开表" }).click();
    const dialog = page.getByRole("dialog", { name: /表格数据/ });
    await expect(dialog).toContainText("2 个大字段");
    const complete = dialog.getByRole("row").filter({ has: page.getByText("complete", { exact: true }) });
    const locked = dialog.getByRole("row").filter({ has: page.getByText("locked", { exact: true }) });
    await expect(locked.getByRole("textbox")).toHaveCount(0);
    await expect(complete.getByRole("textbox")).toHaveCount(1);
    await complete.getByRole("textbox").fill("after");
    await dialog.getByRole("button", { name: "保存修改", exact: true }).click();
    await page.getByRole("dialog", { name: "保存 1 行修改？" }).getByRole("button", { name: "保存修改" }).click();
    await expect.poll(async () => page.evaluate(async (connectionId) => (await window.dbStudio.database.query(connectionId,
      "SELECT label, length(payload) AS size FROM edit_preview WHERE id = 'complete'")).rows, id))
      .toEqual([{ label: "after", size: 20_000 }]);
    await expect(dialog.getByRole("button", { name: "保存修改", exact: true })).toBeDisabled();
    await dialog.locator(".ant-modal-close").click();
  } finally {
    await page.evaluate(async (id) => {
      await window.dbStudio.connections.remove(id);
      window.dispatchEvent(new Event("db-studio:profiles-changed"));
    }, id);
    fs.rmSync(fixture, { force: true });
  }
});

test("BI dashboard shows totals from the full query", async () => {
  const page = await attach();
  await expect(page.locator(".sql-workbench")).toBeVisible({ timeout: 20_000 });
  const title = `DB Studio E2E chart ${process.pid}`;
  const widget = await page.evaluate(async (title) => {
    const connection = (await window.dbStudio.connections.list()).find((item) => item.engine === "postgres");
    if (!connection) throw new Error("PostgreSQL test profile required");
    const widgets = await window.dbStudio.bi.save({
      title, type: "bar", connectionId: connection.id, xField: "category", yFields: ["amount"], aggregation: "sum",
      sql: "SELECT 1 AS category, n AS amount, repeat('x', 20000) AS payload FROM generate_series(1, 1200) AS n",
    });
    return widgets.find((item) => item.title === title);
  }, title);
  expect(widget).toBeDefined();
  try {
    await page.getByRole("button", { name: "BI 图表", exact: true }).click();
    await page.getByRole("tab", { name: "仪表盘", exact: true }).click();
    await expect(page.locator(".bi-widget").filter({ hasText: title }).locator("svg title")).toHaveText("1 · amount: 720600");
  } finally {
    await page.evaluate((id) => window.dbStudio.bi.remove(id), widget!.id);
  }
});
