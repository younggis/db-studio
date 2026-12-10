# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

For the most current, high-signal constraints (overlay architecture, E2E selectors, IPC additions), read `AGENTS.md` first — it carries the non-obvious "don't break this" rules that only surface when reading several files together.

## Project Overview

DB Studio is a Windows desktop application and CLI tool for database management and GIS vector data ETL. It supports PostgreSQL, MySQL, MariaDB, SQLite, SQL Server, Oracle, and MongoDB with integrated AI-powered SQL assistance, GIS file conversion, and cross-database data transfer.

The desktop app ships with bundled GDAL/OGR and PROJ runtimes for GIS operations without requiring external dependencies. Recent work adds a Navicat-style object browser (Tables/Views/Functions groups), dialect-aware query builder, PostGIS processing and spatial DDL draft builders, cancellable SQL queries, a source-ized multi-window SQL workbench, an offline spatial-result canvas viewer, and a unified "product skin" over the shared workbench design tokens.

## Workspace Structure

This is a pnpm monorepo with TypeScript packages:

- **`packages/shared`**: Common types, utilities, and data structures shared across all packages. Public subpaths include `./format`, `./query-history`, `./schema-table-key`, `./ipc-contracts`, `./structured-log`. New types: `DatabaseFunctionInfo`, `TableIndexInfo`.
- **`packages/database`**: Database adapters using `pg`, `mysql2`, `mssql`, `oracledb`, `mongodb`, and Node's built-in `node:sqlite`. The adapter interface now accepts `{ signal?: AbortSignal }` on `query()` and exposes `listFunctions()` / `getTableIndexes()`.
- **`packages/gis`**: GDAL/OGR subprocess boundary for vector file inspection, conversion, validation, and PostGIS import/export. New subpath `@db-studio/gis/preview` (`src/preview.ts`) holds preview ceilings and simplification tolerance.
- **`packages/ai`**: AI SQL assistant with OpenAI-compatible chat, embedding, and DashScope rerank integration.
- **`packages/core`**: Shell-independent orchestration layer that coordinates database, GIS, and AI operations. `CoreService.query` forwards cancellation options; `OperationRegistry` now tracks `"database-query"` alongside GIS/AI/transfer operations.
- **`apps/desktop`**: React renderer (Vite) plus the Tauri CLI scripts. The compiled vendor shell is preserved and page replacements mount as body-level overlays.
- **`apps/tauri-sidecar`**: Node host process behind the Rust shell. It carries the desktop service layer (`src/host/`), the IPC framing, and the two sidecar variants (modern / Windows Server 2012 R2).
- **`src-tauri`**: Rust shell: window, menu, WebView2 runtime resolution, native dialogs, and the sidecar pipe.
- **`apps/cli`**: Commander-based independent CLI that uses Core services directly.

Business logic belongs in packages; neither Tauri nor Core is a dependency of the business packages. The CLI and the desktop sidecar call the same Core services.

## Commands

Toolchain: pnpm `10.33.0`, Node `>=22.13` (CI pins 22.13), TypeScript `7.0.2`, Vitest `5.0.5`. **There is no linter or formatter** — no ESLint, Prettier, or Biome config exists, and no `lint` script is wired in any package. `pnpm typecheck` is the only static gate.

### Development

```powershell
# Install dependencies
pnpm install

# Build all packages (builds in dependency order)
pnpm run build

# Type-check all packages
pnpm run typecheck

# Run all unit tests
pnpm run test

# Start the desktop shell in development mode (Tauri)
pnpm --filter @db-studio/desktop run dev

# Run desktop E2E (launches the Tauri executable over CDP; see AGENTS.md)
pnpm --filter @db-studio/desktop run test:e2e

# Package a channel: installers + portable archive in release-tauri/<channel>/
pnpm run package:modern
pnpm run package:legacy
```

CI (`.github/workflows/ci.yml`) runs `pnpm install --frozen-lockfile` → `pnpm typecheck` → `pnpm build` → `pnpm test` on `windows-latest`. Integration tests are a separate Docker job that `needs: verify`.

### Running a single test

Unit tests are Vitest files colocated as `*.test.ts` next to their source. Pass a path filter after `--dir src`:

```powershell
# One file in a package
pnpm --filter @db-studio/core exec vitest run --dir src src/table-update.test.ts

# One file in the desktop renderer
pnpm --filter @db-studio/desktop exec vitest run --dir src src/query-builder.test.ts

# One test name inside a file
pnpm --filter @db-studio/shared exec vitest run --dir src src/format.test.ts -t "some test name"
```

`pnpm --filter <pkg> run test` runs the whole package. The desktop `test` script runs the pure-function Vitest suite for the renderer.

Desktop unit tests are **pure-function tests only** — no React rendering, no jsdom, no testing-library. Any test that needs a DOM or a real window belongs in `apps/desktop/e2e/`.

### Running the CLI

```powershell
# Run CLI during development
pnpm --filter @db-studio/cli run cli -- --help

# Check runtime prerequisites (GDAL, drivers, etc.)
pnpm --filter @db-studio/cli run cli -- doctor

# CLI commands use environment variables for database credentials
pnpm --filter @db-studio/cli run cli -- connections add --name local-pg --engine postgres --host 127.0.0.1 --port 5432 --database demo --user app --password-env DBSTUDIO_LOCAL_PG_PASSWORD

# Test connection
pnpm --filter @db-studio/cli run cli -- connections test --connection local-pg

# Run query
pnpm --filter @db-studio/cli run cli -- query run --connection local-pg --sql "SELECT current_database()" --format json

# GIS operations require GDAL/OGR in PATH or DBSTUDIO_GDAL_BIN
$env:DBSTUDIO_GDAL_BIN = (Resolve-Path 'apps/desktop/resources/gdal/bin').Path
pnpm --filter @db-studio/cli run cli -- gis inspect --file .\roads.gpkg

# AI SQL assistant (requires explicit --include-schema consent)
pnpm --filter @db-studio/cli run cli -- ai sql generate --connection local-pg --request "find all active users" --include-schema
```

### Integration Tests

There are 83 integration test scripts in `tests/integration/` (plus `run-all.mjs`). Most require specific database services running (use Docker Compose profiles in `docker/` with credentials in `docker/.env`).

```powershell
# Run specific integration tests
pnpm run test:integration:sqlite-data
pnpm run test:integration:sql
pnpm run test:integration:postgis
pnpm run test:integration:ai-provider

# Run all integration tests (requires all database containers)
pnpm run test:integration:all
```

Most `test:integration:*` scripts rebuild their prerequisite packages first (`pnpm --filter @db-studio/shared build && …`) because the scripts import built `dist` output. Some (e.g. `test:integration:sqlite-data`, `test:integration:sql`, `test:integration:postgis`) do **not** — build the workspace yourself if you changed a package.

### Build Individual Packages

```powershell
# Build a specific package
pnpm --filter @db-studio/core run build
pnpm --filter @db-studio/gis run typecheck
pnpm --filter @db-studio/ai run test
```

### Cross-package type resolution (important gotcha)

Workspace packages resolve each other through `dist/`, not `src/`. TypeScript resolves `@db-studio/shared` to `packages/shared/dist/index.d.ts`, so **a new export added to `packages/shared/src` is invisible to `packages/core` until `packages/shared` is rebuilt.**

```powershell
pnpm --filter @db-studio/shared run build   # required after changing shared/
```

This produces a confusing `TS2305: Module '"@db-studio/shared"' has no exported member 'X'` error in the *consumer* package even though the export exists in the source. Run the upstream build first. `pnpm build` at the root does this correctly via `--recursive --sort`.

## Architecture Principles

### Separation of Concerns

- **Database operations**: Adapters in `packages/database` handle vendor-specific SQL and driver quirks. All SQL uses parameterized queries (bind parameters) to prevent injection.
- **GIS operations**: `packages/gis` spawns GDAL/OGR as a subprocess. Feature data streams through the OGR process without accumulating in Node.js memory. PostGIS transfers use OGR's PostgreSQL driver separately from the SQL adapter.
- **Core orchestration**: `packages/core` constructs adapters at operation boundaries and closes them in `finally` blocks. It accepts `AbortSignal` for cancellation and progress callbacks.
- **Entry points**: CLI and the Tauri sidecar both call Core services; no shell code is imported by Core or business packages.
- **Cancellation registry**: `OperationRegistry` tracks cancellable operations by id, sender, and connection. `OperationType` includes `"gis-import"`, `"gis-export"`, `"ai-chat"`, `"ai-schema-index"`, `"ai-mongo"`, `"table-transfer"`, and now `"database-query"`. The desktop main process keeps a separate `activeDatabaseQueries` registry for SQL queries.
- **IPC validation**: `packages/shared/src/ipc-contracts.ts` defines `ipcArgSchemas` and `validateIpcArgs`; the sidecar side validates before dispatching to a handler. New validated channels include `database:query` (optional 4th `operationId`, 1–128 chars), `database:query:cancel`, `database:functions`, `database:foreign-keys`, `database:table-indexes`.

### Database Adapters

Each database adapter exposes:
- Connection testing with environment-based credentials
- Parameterized query execution, now optionally cancellable via `query(sql, parameters?, { signal })`
- Database/schema/table/column metadata, plus `listFunctions(schema?)` and `getTableIndexes(table, schema?)`
- Transactional CSV/JSON/XLSX import/export
- Cross-database table transfer (all 30 directions among 6 relational engines verified)

Adapter implementations live in `packages/database/src/<engine>.ts` — **not** `<engine>-adapter.ts`. The shared contract and helpers are in `packages/database/src/adapter.ts`.

Cancellation behavior is vendor-specific: PostgreSQL checks out a reserved `PoolClient` and calls `pg_cancel_backend(pid)`; MySQL/MariaDB destroy the connection; SQL Server calls `request.cancel()`; Oracle calls `connection.break()`; SQLite (synchronous driver) only checks the signal before preparing. `throwIfQueryAborted(signal)` and `groupTableIndexRows(rows)` are shared helpers exported from `adapter.ts` — note they are **not** re-exported from `packages/database/src/index.ts`; import them from the module path directly.

MongoDB uses a separate `MongoDocumentAdapter` and service with native Find/Aggregate, GeoJSON conversion, and `2dsphere` spatial index support.

SQLite uses Node's built-in `node:sqlite` (synchronous API, requires Node ≥22.13) to avoid native addon dependencies. `listFunctions()` returns `[]` for SQLite because functions are connection-registered, not persistent schema objects; `getTableIndexes()` reads `PRAGMA index_list`/`index_info`.

#### Bounded table listings

`listTables(schema, options?: { limit?: number })` is bounded so a schema with thousands of tables cannot stall the object browser. `normalizeTableListLimit()` (in `adapter.ts`) maps an unspecified limit to `MAX_TABLE_LIST_LIMIT` (5 000); `0` means "no limit"; anything else is clamped into `1..5000`.

**Two rules follow from this, and both matter:**

1. **Existence checks must use `findTable(table, schema)`, never a scan of `listTables`.** A truncated listing silently drops the table being checked, so the caller would wrongly report it as missing. `findTable` is an exact single-row lookup and is unaffected by the ceiling.
2. **Operations that must cover every table opt out with `{ limit: 0 }`.** `createBackup` and `readSchemaSnapshot` do this — a truncated list would silently omit tables from the archive or the snapshot.

PostgreSQL additionally hides partition children from `listTables` and reports the child count on the parent as `partitionCount`; the children are fetched on demand through `listTablePartitions(table, schema)` (IPC `database:table-partitions`). Both child shapes are covered: declarative partitions (`relispartition`) and inheritance children, which is how Citus creates one shard per node — a Citus shard has `relispartition = false`, so filtering on `relispartition` alone does not exclude it.

Oracle notes: `oracledb` binds by position, so a bind name repeated in the SQL consumes one array slot per occurrence. `listTables` uses `:1` twice and the `ROWNUM` guard adds `:3`, so the bind array must have three entries in the limited variant and two otherwise.

Database scopes: `database:open-scope` allows opening a named database on an existing postgres/mysql/mariadb/sqlserver connection, returns a `db-scope-*` key capped at 1024 scopes per session, and `database:schemas` reports only the scoped database for MySQL/MariaDB. `connections:duplicate` clones a saved connection with a new UUID and a `副本` name suffix.

### GIS Operations

- **Inspection**: Uses `ogrinfo -json -ro -so -al` to read layer metadata (fields, geometry type, CRS, extent, feature count)
- **Import/Export**: Uses `ogr2ogr` with dataset transactions; cancellation rolls back PostGIS imports
- **Field mapping**: Accepts per-field rename and type casting (String, Integer, Integer64, Real, Date, Time, DateTime)
- **CRS transformation**: Delegated to PROJ; missing source CRS must be supplied explicitly
- **Multi-layer files**: User selects one source layer for import
- **Staging**: File exports write to temporary location and move into place only on success
- **Validation**: `checkGeometry` uses unified `gdal` when available and falls back to `ogr2ogr -dialect SQLite` with `ST_IsValid`/`ST_IsValidReason`/`ST_PointOnSurface`
- **Preview budgets** (`packages/gis/src/preview.ts`): point layers 100,000 features, multipoint 50,000, lines 40,000, polygons/unknown 10,000; simplification tolerance `span / 2048` for line/polygon layers; `previewAttributes` accepts limits up to 100,000 and uses a 64 MB stdout buffer.

GIS operations report progress via callbacks and clean up on cancellation or failure. Self-describing/folder vector formats (`.gpkg`, `.sqlite`, `.gdb`, `.fgb`, `.parquet`, `.gml`, `.gpx`, `.dxf`, …) report UTF-8 as format metadata so preview is not blocked; MapInfo TAB with `!charset Neutral` infers GBK/CP936 from its `.dat` companion. The desktop import panel exposes a QGIS-style encoding picker with the detected encoding shown.

Native file dialogs remember the last chosen directory in the Tauri app config directory (`file-dialogs.json`, `apps/tauri-sidecar/src/host/file-dialog-store.ts`); the sidecar's dialog bridge uses the same remembered path, and dropped files update it through `files:remember-path`. `files:open-vector` is **file-only** (`openFile`); `files:open-vector-directory` is the separate folder picker used for `.gdb`.

### AI SQL Assistant

The AI assistant generates SQL drafts that are **never automatically executed**. Users review and explicitly run the SQL. The same rule applies to renderer-side `query-builder.ts`, `postgis-processing.ts`, and `spatial-ddl.ts` drafts.

- **Desktop**: Renderer requests AI operations from Main via IPC. Main reads encrypted settings and database schema (with user consent).
- **CLI**: Uses environment variables for model credentials (never persisted in config files)
- **Schema context**: User explicitly enables sending schema; limited to 8 tables, 160 columns, 40 foreign keys per request
- **Security**: Rejects multi-statement SQL, write operations, row-locking reads, and validates column references against schema using AST parsing. The AST dialect map (`packages/ai/src/sql-validator.ts`) covers PostgreSQL, MySQL, MariaDB, SQLite, and SQL Server via `node-sql-parser`; Oracle has no AST entry and falls back to conservative keyword checks.
- **PostGIS mode**: Loads PostGIS metadata (`geometry_columns`, function signatures) and enforces CRS/unit validation for measurement operations
- **MongoDB assistant**: Separate Find/Aggregate helper; rejects `$where`, `$function`, `$out`, `$merge`, and other write stages

Encrypted settings use Windows DPAPI. Schema embeddings and rerank are optional enhancements; fallback to keyword matching when unavailable.

### Desktop shell (Tauri)

The Rust shell owns the window and native integrations. The sidecar runs the
desktop service layer in `apps/tauri-sidecar/src/host/desktop-services.ts` and
receives its platform adapters (IPC registration, native dialogs, secure
storage) from `apps/tauri-sidecar/src/server.ts`. Core remains independent of
the shell.

**Layout:**
- `src-tauri/` — the Rust shell: window, IPC surface, and the seam the
  migration moves through.
- `apps/tauri-sidecar/` — the Node sidecar. It still runs the business logic
  from `@db-studio/core`; the shell forwards IPC channels to it over a pipe,
  one JSON object per line.
- `src-tauri/tauri-bridge.js` — the renderer's `window.dbStudio` bridge. It
  is an **initialization script**, not a bundled module: the renderer reads
  `window.dbStudio` in its first statement, so the bridge has to be in place
  before the document is parsed.

**Non-obvious constraints:**
- The bridge uses Tauri's injected `window.__TAURI_INTERNALS__.invoke`. The
  `window.__TAURI__` object has no `invoke` in Tauri 2 — it moved under
  `__TAURI__.core` — and the properties on `__TAURI_INTERNALS__` are defined
  with `defineProperty`, so `Object.keys` does not list them.
- The pipe correlates replies by request ID. Tauri waits on a blocking
  worker without holding the pipe lock so cancellation, GIS progress and
  native dialog responses can travel while a request is pending.
- `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` has to be published **before Tauri
  creates its runtime**: `tauri-runtime-wry` decides whether a WebView2
  runtime exists with `wry::webview_version()` while constructing the
  runtime, which is before the setup hook. The `--config` overlay used by
  this repo is applied by the bundler but does not reach the embedded
  runtime config (`app.config().bundle.windows.webview_install_mode` reports
  `false`), so Tauri's own fixed-runtime path never fires. `main()` therefore
  calls `app_lib::configure_webview2_runtime()` before `run()`. The legacy
  bundle therefore uses `webviewInstallMode: skip` and ships the runtime as a
  plain resource; declaring `fixedRuntime` would make Tauri overwrite the
  variable with a `\\?\`-prefixed path after `main()` set it. The shell then
  self-checks with `wry::webview_version()` and, if that fails, registers the
  bundled runtime for the current user under
  `HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-…}` before retrying.
  Server 2012 R2 answers `ERROR_NOT_SUPPORTED` (0x80070032) from that query
  even for a runtime that loads fine, so `src-tauri/vendor/wry` is a patched
  wry (applied through `[patch.crates-io]`) whose version lookup falls back to
  the runtime's own `.version` / `WEBVIEW2-VERSION.txt`. Do not bump wry
  without carrying that patch forward.
  It writes `%LOCALAPPDATA%\db-studio-webview2.log` with the resolved path and
  the self-check result so a machine that only shows the runtime dialog can
  still be diagnosed. Setting
  the variable in the setup hook alone is too late — on Windows 11 the system
  runtime hides the mistake, on Server 2012 R2 it produces "Could not find
  the WebView2 Runtime".
- On Windows, the sidecar falls back to the DPAPI stores the previous shell
  wrote (connections, history, AI settings) when its own store is absent, so
  an existing installation keeps its data. Writes go to the Tauri app config
  directory. Other platforms still need a Tauri credential store.

**Build and package:** `pnpm run package:modern` and `pnpm run package:legacy`
build one channel each and write the NSIS installer, the MSI and a portable
zip to `release-tauri/<channel>/`, with a `manifest.json` recording sizes and
SHA-256. `pnpm --filter @db-studio/desktop run tauri:build:app` is the faster
app-only build used by E2E. The build embeds `src-tauri/frontend-dist`,
including Monaco at `/monaco/vs`, and ships a separate Node sidecar. A
development checkout needs Node 22.13+ on PATH; a packaged modern build does
too unless a runtime is staged. Use
`node tests/integration/tauri-portable-layout-smoke.mjs` on Windows with
`DBSTUDIO_TAURI_TARGET` pointing at the Cargo target directory.

**Two Windows channels.** `tauri.legacy.conf.json` and `tauri.modern.conf.json`
overlay the base config; `tauri.windows.conf.json` carries only what both
need (the GDAL runtime). The legacy channel has its own product name and
identifier so both can be installed side by side, pins the WebView2 109
runtime fetched with `scripts/fetch-webview2-runtime.mjs` (or staged from the
`WebView2.Runtime.X64` NuGet mirror when Microsoft stops listing 109), and
runs `pnpm run build:tauri-assets:legacy` to produce its own sidecar. That
sidecar targets Node 18, aliases `node:sqlite` to
`apps/tauri-sidecar/sqlite-legacy.mjs` (a `better-sqlite3` shim) and carries
`node.exe` inside `dist/bundle`; stage the runtime with
`pnpm --filter @db-studio/desktop run tauri:node`. Node 20+ does not start on
the R2 kernel, so that runtime is mandatory for the legacy bundle, and
`sidecar.rs` prefers the bundled `sidecar/node.exe` over the `node` on PATH.

Both channels map the **same** `apps/tauri-sidecar/dist/bundle` directory to
`sidecar`. Never add a second resource mapping into that target: the MSI
generator then installs every sidecar file twice and WiX fails with ICE30.
The variant is selected by the `build:tauri-assets[:legacy]` script, not by
the directory.

**Windows Server 2012 R2:** Both channels share the renderer and icons, so
UI changes reach both. The legacy channel must be verified on R2 as a whole:
the pinned WebView2 109 runtime, the bundled Node 18 runtime, the Rust
executable and the GDAL/UCRT DLLs together. The PE subsystem version alone
cannot establish that the packaged app starts.

### Desktop Composition and IPC Architecture

Shell (`src-tauri/src/`):
- `lib.rs` creates the frameless window, publishes the WebView2 runtime before Tauri's runtime check, spawns the sidecar in `setup`, and forwards menu events.
- `menu.rs` builds the File/Edit/View/Window menus and pops them where the renderer asks.
- `sidecar.rs` owns the JSON-lines pipe: request ids, replies, progress events, native dialog requests, and cancellation.
- `commands.rs` holds the channels that already run in Rust (`app_info`, TLS mode resolution).
- `tauri-bridge.js` is injected before the page loads and rebuilds `window.dbStudio` from the same channel names the renderer already calls.

Sidecar (`apps/tauri-sidecar/src/`):
- `server.ts` reads one JSON request per line, validates it with `ipcArgSchemas`, dispatches to the handler registered by `host/desktop-services.ts`, and writes replies and events back.
- `host/` is the desktop service layer: connection store, query history, AI settings, GIS/transfer/backup handlers, SSH tunnels, file dialogs. It receives its platform adapters (IPC registration, native dialogs, secure storage) from `server.ts`.
- Two build variants: modern (Node 22+, built-in `node:sqlite`) and legacy (Node 18, `better-sqlite3` shim). `build.mjs` selects one with `--legacy`.


Renderer (`apps/desktop/src/`):
- React 19 + Zustand for state management, Ant Design 6, TanStack Query, Monaco Editor, and a lightweight SVG preview for GIS (no MapLibre dependency)
- `main.tsx` imports the preserved vendor entry as a side effect, then mounts four separate React roots under `body`: phase-3 launcher (`#phase3-launcher-root`), GIS page overlay (`#gis-page-overlay-root`), compiled-workbench bridge (`#compiled-wb-bridge-root`), SQL workbench overlay (`#sql-wb-overlay-root`). There is only one `QueryClientProvider` — the compiled one.
- Body classes `sql-wb-active`, `gis-page-active`, `mongo-page-active` hide compiled nodes while overlays render fixed roots; never inject into React-managed containers or add a second provider. `vite.config.ts` aliases React entry points to vendor-backed compat shims until every vendor chunk is source-ized.
- The SQL page supports multiple query windows (`wb-query-tabs`, `type="editable-card"`); each window owns SQL, result, error, busy/operationId, and database context. Editor and results are vertical panes with a persisted splitter share (`localStorage:db-studio:sql-editor-share`).
- `workbench-theme.css` owns the `wb-*` tokens; `design-system.css`/`product-skin.css` add `--ds-*`, `navicat-workbench.css` adds Navicat-style compact overrides. Drawers use `wb-app-drawer`, never `rootClassName="wb-app"`.
- Spatial results use an offline canvas viewer (`SpatialResultPanel`) with browser-side WKB parsing (`wkb-browser.ts`), geometry-class sampling (`SPATIAL_PREVIEW_VERTEX_BUDGET = 200_000` total / 16,000 per feature), and `PanelErrorBoundary`. No Node `Buffer` in the renderer.
- Object tree groups (`tree-navicat.ts`) present Tables/Views/Functions and Fields/Indexes/Foreign Keys; functions come from `database.functions`.

Bridge and packaging:
- `src-tauri/tauri-bridge.js` exposes `window.dbStudio` before the first renderer statement runs; the channel names must stay in sync with the sidecar's registered handlers.
- `scripts/build-tauri-assets.mjs` builds the renderer plus the sidecar variant; `scripts/package-tauri.mjs` adds the installers and the portable archive. Outputs land in `release-tauri/<channel>/` with a `manifest.json` (file names, sizes, SHA-256).


## Code Conventions

### TypeScript Configuration

- Target: ES2022, Module: NodeNext
- Strict mode enabled
- `verbatimModuleSyntax: true` (requires explicit `type` imports)
- Each package has its own `tsconfig.json` extending `tsconfig.base.json`
- Package `tsconfig.json` files exclude `*.test.ts` from the build output

### Module Patterns

- Use ES modules (`.ts`/`.js`, not `.cts`/`.mts`)
- Import with explicit `.js` extensions in TypeScript source
- No CommonJS sources remain: the renderer talks to the Rust shell through the injected `tauri-bridge.js`.

### Error Handling

- Database and GIS operations throw typed errors (e.g., `GisOperationError`)
- Core operations construct adapters in try blocks and close in `finally`
- Cancellation is signaled via `AbortSignal`; operations check signal and clean up on abort
- Integration tests use temporary tables/collections and clean up in `finally` blocks

### Testing

- Unit tests: Vitest, colocated with source as `*.test.ts`. Coverage includes `gis-preview-map.test.ts`, `wkb-browser.test.ts`, `postgis-processing.test.ts`, `query-builder.test.ts`, `spatial-ddl.test.ts`, `spatial-preview-sampling.test.ts`, `DatabaseObjectTree.partition.test.ts`, and `table-data-edit.test.ts`.
- Integration tests: Standalone `.mjs` scripts in `tests/integration/`; runner is `tests/integration/run-all.mjs`
- Integration tests require real database containers (see `docker/README.md`)
- Desktop E2E: Playwright over CDP against the Tauri executable; see `AGENTS.md` and `apps/desktop/e2e/core-journeys.spec.ts` for exact selectors and token values
- Use temporary/prefixed resources and always clean up in `finally`

## Key Files

- `docs/architecture.md`: High-level architecture overview
- `docs/database-adapters.md`: Database adapter status and capabilities
- `docs/gis-design.md`: GIS operation design and OGR integration
- `docs/ai-sql-assistant.md`: AI assistant architecture and security (Chinese)
- `docs/database-capability-matrix.md`: Feature support by database engine
- `docs/gis-format-matrix.md`: Vector format capabilities and limitations
- `docs/workbench-design-system-20261125.md`: Workbench tokens and compiled-shell migration notes
- `AGENTS.md`: Repo-specific agent instructions, overlay architecture, E2E contract, known gaps
- `docker/README.md`: Database container setup for development

## Environment Variables

The CLI reads database credentials from environment variables:

```powershell
# General
DBSTUDIO_DATABASE_TYPE=postgres|mysql|mariadb|sqlite|sqlserver|oracle|mongodb
DBSTUDIO_GDAL_BIN=path/to/gdal/bin  # Optional GDAL runtime path

# PostgreSQL
DBSTUDIO_POSTGRES_URL=postgresql://...
# or: PG_HOST, PG_PORT, PG_USER, PG_PASSWORD, PG_DATABASE

# MySQL/MariaDB
DBSTUDIO_MYSQL_URL=mysql://...
# or: MYSQL_HOST, MYSQL_PORT, MYSQL_USER, MYSQL_PASSWORD, MYSQL_DATABASE

# SQLite
DBSTUDIO_SQLITE_PATH=path/to/database.db

# SQL Server
DBSTUDIO_SQLSERVER_URL=mssql://...
# or: SQLSERVER_HOST, SQLSERVER_PORT, SQLSERVER_USER, SQLSERVER_PASSWORD, SQLSERVER_DATABASE

# Oracle
ORACLE_CONNECT_STRING=//host:port/service
# or: ORACLE_HOST, ORACLE_PORT, ORACLE_SERVICE_NAME
ORACLE_USER=username
ORACLE_PASSWORD=password

# MongoDB
DBSTUDIO_MONGODB_URL=mongodb://...
# or: MONGODB_URI
MONGODB_DATABASE=default_database

# AI Models (CLI only)
MODEL_OPENAI_BASE_URL=https://...
MODEL_OPENAI_MODEL=model-name
MODEL_OPENAI_API_KEY=key
MODEL_EMBEDDING_BASE_URL=https://...
MODEL_EMBEDDING_MODEL=embedding-model
MODEL_RERANK_MODEL=rerank-model
```

Desktop app stores encrypted credentials and AI settings in its app config directory; it does not read environment variables for credentials. Desktop E2E builds and launches `src-tauri/target/release/db-studio-desktop.exe` (`DBSTUDIO_E2E_APP` overrides it, `DBSTUDIO_E2E_CDP_PORT` picks the CDP port) and aborts in `beforeAll` when the executable is missing.

## Common Patterns

### Adding a Database Feature

1. Add capability declaration to adapter interface in `packages/shared` if needed
2. Implement in database adapter (`packages/database/src/<engine>.ts`)
3. Add Core service method (`packages/core/src/index.ts`)
4. Add the IPC channel: a handler in `apps/tauri-sidecar/src/host/desktop-services.ts`, a method in `src-tauri/tauri-bridge.js`, and the schema in `packages/shared/src/ipc-contracts.ts`
5. Add CLI command (`apps/cli/src/index.ts`)
6. Add renderer UI (`apps/desktop/src/`)
7. Write unit tests in adapter and Core
8. Add integration test script in `tests/integration/`

### Adding a GIS Operation

1. Implement OGR command construction in `packages/gis/src/`
2. Add Core orchestration with progress and cancellation
3. Expose via CLI and desktop IPC
4. Test with real vector files in integration tests

### Working with AI Features

- Schema consent must be explicit (checkbox in UI, `--include-schema` flag in CLI)
- Model credentials are encrypted (desktop) or from environment (CLI)
- All generated SQL is reviewed before execution
- AST parsing validates column references for supported dialects
- MongoDB queries use separate validation (no `$where`, `$function`, write stages)

## Known Constraints

- GDAL optional datum-shift grids not included; configure PROJ data directory if needed
- Shapefile/TAB/KML/GeoJSON have field/type/precision/CRS limitations (documented in operation reports)
- GDAL runtime license audit incomplete for 51 bundled DLLs (see `docs/gdal-runtime.md`)
- SQLite uses synchronous API; long-running queries block the process; cancellation only checks the signal before `prepare`
- Oracle AST parsing not available; SQL validation is conservative keyword-based only
- Excel import/export have size limits: 50 MiB compressed, 128 MiB expanded, 100K rows, 2K columns
- The compiled vendor shell cannot be replaced wholesale; SQL is source-ized through an overlay instead
- Renderer spatial preview is budget-bounded by geometry class and vertex counts, not a fixed row cap (no `MAX_ROWS` constant)
- No lint/format tooling exists in this repo — formatting is whatever is already in the file

## Windows-Specific Notes

- Desktop builds target Windows through Tauri: `pnpm run package:modern` and `pnpm run package:legacy` produce NSIS, MSI and a portable zip per channel
- GDAL runtime in `apps/desktop/resources/gdal/` is Windows-only
- Encrypted storage uses Windows DPAPI (current user scope)
- Build scripts assume PowerShell environment
- File paths use forward slashes in code; Node.js normalizes automatically
- The legacy channel pins WebView2 109 under `src-tauri/webview2-runtime` and Node 18 under `src-tauri/node-runtime`; both are staged by the `tauri:webview2` / `tauri:node` scripts and ignored by git
- `scripts/package-tauri.mjs` collects the installers and the portable layout from `src-tauri/target/release`; `release-tauri/` is generated output

## Git Branch Strategy

Current branch: `main` (default branch for PRs)

Recent commits show iterative MSI installer builds and UI refinements. When making changes:
- Commit related changes together with descriptive messages
- Reference issue numbers if applicable
- Run `pnpm typecheck` and `pnpm build` before committing
- Integration tests require database containers; run relevant tests for affected adapters

Note that `packages/*/dist` are **tracked in git** in this repo (the compiled vendor shell under `apps/desktop/src/vendor` is preserved deliberately), so `pnpm build` usually produces a large diff. Review it before committing.
