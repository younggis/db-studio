# AGENTS.md — DB Studio

Repo-specific instructions for coding agents. Verify against the files cited below before acting; the working tree currently contains a large set of uncommitted changes (new SQL-draft builders, Navicat-style object tree, cancellable queries, spatial preview), so older design docs may lag behind the code.

## Toolchain (verified: `package.json`, `.github/workflows/ci.yml`, `apps/desktop/package.json`)

- pnpm monorepo: `pnpm@10.33.0`, Node `>=22.13` (CI pins 22.13). Workspaces = `apps/*`, `packages/*` (`pnpm-workspace.yaml`).
- CI `verify` job runs, in order: `pnpm install --frozen-lockfile` → `pnpm typecheck` → `pnpm build` → `pnpm test`. Integration is a separate Docker job (`needs: verify`).
- Full local gate used in this repo also includes desktop E2E:
  ```powershell
  pnpm test; pnpm typecheck; pnpm build; pnpm --filter @db-studio/desktop run test:e2e
  ```
- Package scripts are recursive/sorted (`pnpm --recursive --sort --if-present run <script>`); to run one package use `pnpm --filter @db-studio/<pkg> run <script>`.
- SQL shared config: `tsconfig.base.json` → ES2022, NodeNext, `strict`, `verbatimModuleSyntax` (explicit `type` imports, `.js` extensions in source). Preload `electron/preload.cjs` is the only CJS file, built by esbuild (`build:preload`) — not tsc.

## Architecture boundaries (`CLAUDE.md`, `docs/architecture.md`)

- Business logic lives in `packages/*`; `apps/cli` and `apps/desktop/electron/main.ts` both call the same Core services. Electron is never imported by Core or other business packages. Adapters construct in `try`, close in `finally`, accept `AbortSignal`; all SQL parameterized.
- GIS = OGR/GDAL subprocess boundary; renderer data always crosses `window.dbStudio.*` IPC. AI drafts and all generated SQL drafts are never auto-executed.
- Adapter contract now includes `query(sql, parameters?, { signal?: AbortSignal })`, `listFunctions(schema?)`, `getTableIndexes(table, schema?)`, plus shared helpers `groupTableIndexRows`, `throwIfQueryAborted` (exported from `adapter.ts`, not re-exported by `packages/database/src/index.ts`).
- `CoreService.query` forwards `{ signal }`; `CoreService.listFunctions` and `CoreService.getTableIndexes` wrap `withDatabase`. `OperationType` gained `"database-query"`; `main.ts` has a dedicated `activeDatabaseQueries = new OperationRegistry()` for it.
- Per-vendor cancellation: Postgres `pg_cancel_backend(pid)` on a reserved `PoolClient` (pool `max = max(config.max ?? 4, 2)`), MySQL/MariaDB `connection.destroy()`, SQL Server `request.cancel()`, Oracle `connection.break()`, SQLite only checks the signal before `prepare` (synchronous driver).

## Desktop UI: non-obvious overlay architecture (read before touching renderer)

The shipped Vite entry imports a preserved compiled chunk that boots its own React/QueryClient provider:

- `apps/desktop/src/main.tsx` imports `./vendor/index-CLh2VPBN.js` **as a side effect** (one dispatcher that boots the compiled App with its own `QueryClientProvider`, `ConfigProvider`, and Monaco loader paths), then mounts phase-3 pages in **separate** React roots under `document.body`: `#phase3-launcher-root`, `#gis-page-overlay-root`, `#compiled-wb-bridge-root`, `#sql-wb-overlay-root`. Do not add a second `QueryClientProvider` around the compiled app and do not remove the side-effect import.
- `apps/desktop/vite.config.ts` aliases `react`, `react-dom`, `react-dom/client`, `react/jsx-runtime`, `react/jsx-dev-runtime` to `src/*-compat.ts` shims backed by vendor-exported React hooks/DOM. Keep these aliases until every vendor chunk is source-ized.
- Whole-page replacement is done with body-level fixed overlays, not mutation of React-owned DOM: mount overlay roots under `body`, hide compiled nodes with a body class. Never inject nodes into React-managed containers.
  - `body.sql-wb-active`: toggled by `SqlWorkbenchOverlay` via `MutationObserver` + capture-phase click guard; hides compiled `.query-workspace`, `.sidebar .object-tree`, `.sidebar-bottom`.
  - `body.gis-page-active`: toggled by `GisPageOverlay`; hides compiled `.gis-workspace` and `.workspace-head .page-title`.
  - `body.mongo-page-active` is toggled elsewhere but observed by the SQL overlay.
- Overlay geometry comes from measured compiled DOM: `--sql-workbench-top` = compiled header bottom (px, via `ResizeObserver`); `--sql-tree-top` = compiled connection-list bottom + 8px (computed in `CompiledWorkbenchBridge`). Overlay roots must not eat clicks elsewhere: `#sql-wb-overlay-root { pointer-events: none }` plus `:has(.sql-workbench) { pointer-events: auto }`.
- `CompiledWorkbenchBridge` only **adds** shared classes to compiled nodes (`wb-statusbar`, `wb-table`, `wb-app`, `wb-tab-container`, `wb-tool-btn`) and copies `data-engine` onto connection cards; it renders a real `WbStatusBar`. Never replace `App-D3avBeWb.js` wholesale — other vendor chunks consume its exports (entry shim → React error #130). SQL is source-ized via `SqlWorkbenchPage.tsx` / `SqlWorkbenchOverlay` instead; connection cards stay compiled for E2E compatibility.
- Shared primitives live in `apps/desktop/src/workbench/Workbench.tsx`: `WbWorkbench`, `WbToolbar`, `WbToolbarGroup`, `WbToolButton`, `WbDataTable`, `WbTreeSidebar`, `WbInspector`, `WbTabContainer`, `WbStatusBar`. `WbToolButton` renders its icon once — do not re-add it.
- Tool drawers must never use `rootClassName="wb-app"` (the fullscreen fixed drawer root keeps a white background after close → blank page). Use `wb-app-drawer`; BI adds `bi-drawer`. `SpatialResultPanel` is wrapped in `PanelErrorBoundary` so a panel error cannot blank the app.
- CSS authority order: `workbench-theme.css` defines the authoritative `wb-*` tokens; `design-system.css`, `product-skin.css`, `navicat-workbench.css`, `compiled-shell.css` alias/override them. `product-skin.css` adds the `--ds-*` layer and per-engine `--db-engine-color`; it is imported last in `main.tsx`.

## SQL workbench specifics

- SQL sidebar is one vertical column (connections above object browser). Editor and results are **vertical panes** (`.wb-sql-split`, `.wb-sql-splitter`, `.wb-results`), not tabs; splitter share persists in `localStorage:db-studio:sql-editor-share` (default `0.45`, clamp `0.2…0.8`, ArrowUp/Down `0.02`/Shift `0.1`).
- Query windows are antd `Tabs className="wb-query-tabs" type="editable-card"`; `onEdit(keyOrEvent, action)` arg order matters. Each window owns SQL text, result, error, busy/operationId/canCancel, and database context (connection/schema/inspected table + columns), so switching windows never requires re-selecting a database. Toolbar button `新建查询` adds a window.
- A one-way `MutationObserver` maps compiled left connection-card selection into the active window only for initial/real click selection; keep it one-way to avoid loops. Custom DOM events (`db-studio:connection-new-query`, `-open-sql-file`, `-new-database`, `-refresh`, `-flush`, `db-studio:profiles-changed`) are the bridge to compiled UI — do not turn them into IPC.
- The compiled object browser is visible on GIS/Mongo pages (the source tree is unmounted). Its `查询前 100 条` handler in `src/vendor/App-D3avBeWb.js` now routes to the source workbench via `db-studio:table-preview` (with `window.__dbStudioPendingTablePreview` for the mount race) instead of running a query in the hidden compiled editor. `SqlWorkbenchPage` opens a new query window with that SQL and executes it once; never restore the old compiled-only execution path.
- The object tree's right-click menu only appears when `DatabaseObjectTree` receives `getContextMenuItems` (`SqlWorkbenchPage` supplies it). `tree-navicat.ts` produces `Tables`/`Views`/`Functions` and `Fields`/`Indexes`/`Foreign Keys`/`分区 (n)` groups; `Functions` comes from `window.dbStudio.database.functions`. Rows are compact 24px with 16px arrow/icon slots and 6px gap.
- AI 助手只出现在 SQL 编辑器内：移除了编译外壳 `t!=="query"` 时渲染的“AI 助手”按钮，GIS/Mongo 页不再显示右侧 AI 入口。
- Tab 头部高度固定：`--wb-tab-header-h: 32px`，应用到 `.wb-tab-container`、`.wb-query-tabs`、`.wb-app`/`.wb-surface`/`.wb-app-drawer`/`.gis-exchange` 下的 `.ant-tabs-nav`。
- New modals mounted only from `SqlWorkbenchPage`: `QueryBuilderModal` (`query-builder.ts`, dialect-aware `SELECT`, `TOP`/`FETCH FIRST`/`LIMIT`) and `PostgisProcessingModal` (`postgis-processing.ts`, 10 PostGIS operations incl. `ST_Buffer`, `ST_MakeValid`). Both emit reviewable drafts via `onApply`/`onGenerate` and never execute. `spatial-ddl.ts` builds spatial table / `AddGeometryColumn` / GiST index / constraint drafts (SRID ≥ 0, dimension 2/3/4, geometry column ≠ `id`, index `sidx_<table>_<column>`).
- Query cancellation: `database.query(id, sql, parameters?, operationId?)`, `database.cancelQuery(operationId)`; only postgres/mysql/mariadb/sqlserver/oracle expose `取消查询`. `database.openScope(id, database)` creates `db-scope-*` keys (postgres/mysql/mariadb/sqlserver only) and is capped at 1024 scopes.

## Spatial preview / GIS exchange

- Renderer has **no Node `Buffer`** — use `wkb-browser.ts` (`DataView`; hex/EWKB, Z/M/SRID flags, max recursion 24, optional `maxVertices`) for WKB/EWKB, never the shared `parseWkbToGeojson`, and never call `Buffer.isBuffer` when formatting arbitrary result values (that render error unmounted the whole app when clicking a feature).
- `SpatialResultPanel` (offline canvas, drawer width 1120) uses geometry-class budgets from `spatial-preview-sampling.ts`: 200,000 total vertices / 16,000 per feature; feature limits point 100k, multipoint 50k, line 40k, polygon/mixed 10k. There is **no `MAX_ROWS` constant** in the renderer (the toolbar tooltip states the vertex budget). Feature picking uses `geometryHits` (polygon interiors + holes, line segments, vertices) — never vertex-only checks. Canvas size comes from a callback ref + `ResizeObserver` because the Drawer portal mounts after effects.
- GIS file preview budgets live in `packages/gis/src/preview.ts` (exported as `@db-studio/gis/preview`): same feature limits, simplify tolerance `span / 2048`; `GdalService.previewAttributes` accepts limits up to 100,000 and uses a 64 MB stdout buffer. `checkGeometry` falls back to `ogr2ogr -dialect SQLite` when the unified `gdal` CLI is missing.
- Export matches the expanded import set: `OUTPUT_DRIVERS` accepts `.mif/.mid`, `.sqlite` (forced `-dsco SPATIALITE=YES`), `.gml`, `.gpx`, `.fgb`, `.parquet`, `.arrow`, `.geojsonl`, `.jsonfg`, and `.gdb` (OpenFileGDB directory output). `.geojsonl`/`.gpx` join the WGS-84-only CRS guard; `commitTemporaryOutput` renames directory entries (needed for `.gdb`); companion collision sets live in `OUTPUT_EXTENSION_COMPANIONS`. The UI exposes 15 format pills — keep `EXPORT_FORMAT_COUNT` in the E2E spec in sync.
- MapInfo TAB files declaring `!charset Neutral` get their encoding inferred from the companion `.dat` attribute strings (chardet + decoded-text scoring); `prepareGisInput` stages `.tab/.dat/.map/.id(/.ind)` together and splices correct `.dat` field names back into damaged TAB headers before rewriting `!charset`. Without a detected encoding `previewAttributes` returns `requiresUserChoice: true` with zero rows — that is the "no data loaded" symptom, not a missing companion file.
- GIS import exposes a QGIS-style encoding picker (auto / UTF-8 / CP936 / GB18030 / CP950 / CP1252 / CP932 / CP949 / UTF-16LE) with the detected encoding shown; overrides are only offered for formats that support them (`.shp`, `.tab/.mif`, CSV/JSON). Self-describing/folder formats (`.gpkg`, `.sqlite`, `.gdb`, `.fgb`, `.parquet`, `.gml`, `.gpx`, `.dxf`, …) report UTF-8 as format metadata so previews are not blocked; `assertInputFile` accepts directories for `.gdb`.
- Native file dialogs in `electron/main.ts` all use `dialogDefaultPath()` / `rememberDialogSelection()` from `electron/file-dialog-store.ts`; the last chosen directory is persisted in `userData/file-dialogs.json` (plain JSON, atomic rename). Dropped files update it through `files:remember-path`. `files:open-vector` is **file-only** (Windows cannot combine `openFile` + `openDirectory` — that shows only a folder picker); `files:open-vector-directory` is the separate folder picker for `.gdb` and the GIS page exposes both. Selecting a `.tab` file loads its `.dat/.map/.id` companions automatically via `prepareGisInput`.
- GIS map canvas shapes/zoom/hit-testing live in `gis-preview-geometry.ts` (640×320 SVG, 6% padding, hit tolerance 11). Keep renderer-side and package-side preview budgets separate; do not conflate them. Wheel zoom attaches a **native non-passive** `wheel` listener on the SVG (React's `onWheel` is passive, so `preventDefault` there cannot stop page scrolling); never replace it with `onWheel={...}`.
- GIS form rows use `grid-template-columns: minmax(0, 1fr) minmax(0, 1fr)` with `min-width: 0` on fields/controls — long CRS/WKT strings must ellipsize, never stretch a column past the viewport. Map/inspector headings keep their bold labels on one line (`flex-shrink: 0; white-space: nowrap` on `b`, `flex: 1 1 auto; min-width: 0` on the detail span), otherwise CJK titles wrap vertically.

## E2E contract (`apps/desktop/e2e/core-journeys.spec.ts`, `playwright.config.ts`)

- `pnpm --filter @db-studio/desktop run test:e2e` → Playwright attaches over CDP at `http://127.0.0.1:9222`; it launches `.cache/electron-rea-dev-runtime-20261117/electron.exe` (override with `DBSTUDIO_E2E_ELECTRON`) with `--remote-debugging-port=9222` and `--window-size=1600,1000`. Port 9222 must be free; tests are serial (`workers: 1`, timeout 60s). There are 17 test blocks.
- Selectors/values asserted by E2E — preserve or update the spec together with any change: `.connection-card` (count 7), `.connection-select`, `.conn-ctx-item:not([hidden])` (8 labels incl. `复制连接` and `[data-act="flush"]` refresh dialog), `.sql-workbench`, `.object-tree`, `.tree-filter-kbd` (`⌘P`), tree metrics (`row 24px`, arrow `16px`, icon slot `16px`, gap `6px`), `.tree-virtual-host` fill, `.wb-query-tabs`, `.panel-toolbar.wb-toolbar`, `.wb-statusbar` (`24px`), `.wb-app.mongo-page`, `.wb-app.gis-exchange`, `.gx-dropzone` (five `.gx-format-pill`), `.phase3-launcher`, `.mongo-*`, `.spatial-drawer .spatial-canvas`, `.query-builder-columns`, `.ant-modal.postgis-processing-modal`.
- Token values asserted on `:root`: brand `#1677ff`, brandHover `#0958d9`, toolbar `#f3f4f6`, hover `#f0f4f8`, selected `#e9f1ff`, border `#d8dee6`, text `#202b38`, fontSize `12px`, controlH `26px`; shell font `12px` on SQL/Mongo/GIS; statusbar `24px`. Keep these in sync with `workbench-theme.css` on either side.
- Newer journeys also assert: selected-text-only execution, QGIS-style query builder (`WHERE 1 = 1`, `LIMIT 25`), favorites-as-presets with cleanup via `queryHistory.list()`/`removeFavorite`, `pg_sleep(30)` query cancellation (`查询已取消。`), Functions-group context menu, PostGIS buffer draft (`ST_Buffer(src."<col>", 250)`), spatial viewer renderer/measure/save-layer flows, and `gis.validate` invalid-polygon reports.

## IPC surface added in the current change set

- Main/preload/shared-contracts must stay in sync: `connections.duplicate`, `database.openScope`, `database.functions`, `database.foreignKeys`, `database.table-indexes` (`database.indexes` in renderer), `database.query` 4th `operationId` arg, `database:query:cancel`, and `files.pathForFile` (`webUtils.getPathForFile`). `database:schemas` returns `[connection.database]` for MySQL/MariaDB scopes.
- `packages/shared/src/ipc-contracts.ts` validates `database:query`, `database:query:cancel`, `database:functions`, `database:foreign-keys`, `database:table-indexes`; the three scope/duplicate channels use raw `invoke` and are intentionally absent from `ipcArgSchemas`. Preserve the validated `invoke()` wrapper behavior for the rest.

## Windows installer configs

- Many untracked `apps/desktop/electron-builder.*20261130.cjs` / `*20261201.cjs` files are thin wrappers that only change `directories.output` along the `msi-stacked-20261126` → `navicat-*` → `product-20261201` chain; none has a `dist:*` script in `apps/desktop/package.json` yet. Do not assume a config is "wired in" just because it exists.

## Read first (highest signal per task)

- Commands/gates: root `package.json`, `.github/workflows/ci.yml`, `apps/desktop/package.json`.
- Renderer changes: `apps/desktop/src/main.tsx`, `vite.config.ts`, `workbench/Workbench.tsx`, `workbench-theme.css`, `product-skin.css`, `SqlWorkbenchPage.tsx`, `SqlWorkbenchOverlay.tsx`, `CompiledWorkbenchBridge.tsx`, `DatabaseObjectTree.tsx`, `SpatialResultPanel.tsx`, `wkb-browser.ts`, and the E2E spec above.
- Architecture detail: `docs/architecture.md`, `docs/gis-design.md`, `docs/ai-sql-assistant.md`, `docs/workbench-design-system-20261125.md`, `CLAUDE.md`.
- Integration tests: standalone `tests/integration/*.mjs`, usually needing Docker profiles in `docker/`; run via root `test:integration:*` scripts (they build prerequisite packages first).
