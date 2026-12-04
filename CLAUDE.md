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
- **`packages/core`**: Electron-independent orchestration layer that coordinates database, GIS, and AI operations. `CoreService.query` forwards cancellation options; `OperationRegistry` now tracks `"database-query"` alongside GIS/AI/transfer operations.
- **`apps/desktop`**: Electron + React desktop application with IPC handlers in `electron/` and UI in `src/`. The compiled vendor shell is preserved and page replacements mount as body-level overlays.
- **`apps/cli`**: Commander-based independent CLI that uses Core services directly.

Business logic belongs in packages; Electron is not a dependency of Core. Both CLI and desktop call the same Core services.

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

# Start desktop app in development mode
pnpm --filter @db-studio/desktop run dev

# Run desktop E2E (attaches to Electron over CDP; see AGENTS.md)
pnpm --filter @db-studio/desktop run test:e2e

# Build Windows MSI installer with bundled GDAL runtime
pnpm --filter @db-studio/desktop run build
pnpm --filter @db-studio/desktop run dist:win:static-gdal-geos-msi-polygon-hitfix-20261127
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

`pnpm --filter <pkg> run test` runs the whole package. The desktop `test` script rebuilds the preload bundle first (`build:preload`) because `electron/preload.cjs` is esbuild-bundled, not compiled by `tsc`.

Desktop unit tests are **pure-function tests only** — no React rendering, no jsdom, no testing-library. Any test that needs a DOM or a real Electron window belongs in `apps/desktop/e2e/`.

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
- **Entry points**: CLI and Electron IPC handlers both call Core services; Electron is never imported by Core or business packages.
- **Cancellation registry**: `OperationRegistry` tracks cancellable operations by id, sender, and connection. `OperationType` includes `"gis-import"`, `"gis-export"`, `"ai-chat"`, `"ai-schema-index"`, `"ai-mongo"`, `"table-transfer"`, and now `"database-query"`. The desktop main process keeps a separate `activeDatabaseQueries` registry for SQL queries.
- **IPC validation**: `packages/shared/src/ipc-contracts.ts` defines `ipcArgSchemas` and `validateIpcArgs`; the preload `invoke()` wrapper validates before `ipcRenderer.invoke`. New validated channels include `database:query` (optional 4th `operationId`, 1–128 chars), `database:query:cancel`, `database:functions`, `database:foreign-keys`, `database:table-indexes`.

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

Native file dialogs remember the last chosen directory in `userData/file-dialogs.json` via `electron/file-dialog-store.ts`; all dialogs in `electron/main.ts` use `dialogDefaultPath()`/`rememberDialogSelection()`, and dropped files update the same directory through `files:remember-path`. `files:open-vector` is **file-only** (`openFile`); `files:open-vector-directory` is the separate folder picker used for `.gdb`.

### AI SQL Assistant

The AI assistant generates SQL drafts that are **never automatically executed**. Users review and explicitly run the SQL. The same rule applies to renderer-side `query-builder.ts`, `postgis-processing.ts`, and `spatial-ddl.ts` drafts.

- **Desktop**: Renderer requests AI operations from Main via IPC. Main reads encrypted settings and database schema (with user consent).
- **CLI**: Uses environment variables for model credentials (never persisted in config files)
- **Schema context**: User explicitly enables sending schema; limited to 8 tables, 160 columns, 40 foreign keys per request
- **Security**: Rejects multi-statement SQL, write operations, row-locking reads, and validates column references against schema using AST parsing. The AST dialect map (`packages/ai/src/sql-validator.ts`) covers PostgreSQL, MySQL, MariaDB, SQLite, and SQL Server via `node-sql-parser`; Oracle has no AST entry and falls back to conservative keyword checks.
- **PostGIS mode**: Loads PostGIS metadata (`geometry_columns`, function signatures) and enforces CRS/unit validation for measurement operations
- **MongoDB assistant**: Separate Find/Aggregate helper; rejects `$where`, `$function`, `$out`, `$merge`, and other write stages

Encrypted settings use Windows DPAPI (desktop) or Electron `safeStorage` (other platforms). Schema embeddings and rerank are optional enhancements; fallback to keyword matching when unavailable.

### Tauri Migration

The desktop is being moved from Electron to Rust + Tauri. The migration is
incremental: the Electron code stays until every IPC channel has been ported,
and each channel is a separate unit verified against the recorded behaviour of
the original with rust-anything.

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
- The IPC command is **synchronous**. An async command holding the sidecar
  state across an await point crashed the webview.
- Tauri sets `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` on its own for a
  `fixedRuntime` bundle, unconditionally and without checking that the
  directory exists, which stops the loader from finding the installed
  runtime. The shell resolves the runtime directory itself instead.
- The Rust runtime supports Windows Server 2012 R2 (the produced binary
  declares subsystem version 6.0). The renderer does not, because WebView2
  has no release for it — see "Windows Server 2012 R2" below.

**Windows Server 2012 R2:** WebView2 supports Server 2016 and newer only, so
the Windows bundle carries a fixed WebView2 runtime from the 109 series, the
last one that runs on the R2 kernel. `scripts/fetch-webview2-runtime.mjs`
fetches it and checks its SHA-256. That runtime receives no further security
updates, the same exposure the Electron 22 legacy build already carries
through Chromium 108. The Electron 22 legacy build stays the supported path
for that operating system until a target machine has been verified.

### Desktop Composition and IPC Architecture

Main process (`apps/desktop/electron/main.ts`):
- Registers IPC handlers for database, GIS, and AI operations
- Manages encrypted connection store, query history, and AI settings
- Spawns Core service operations with cancellation support
- Uses `OperationRegistry` to track cancellable operations, including new SQL query cancellation (`database:query` with `operationId`, `database:query:cancel`)
- SSH tunnel management via `SshTunnelManager`
- Scopes alternate databases through `databaseScopes`; duplicates connections through `connections:duplicate`
- New metadata handlers: `database:functions`, `database:foreign-keys`, `database:table-indexes`

Renderer (`apps/desktop/src/`):
- React 19 + Zustand for state management, Ant Design 6, TanStack Query, Monaco Editor, and a lightweight SVG preview for GIS (no MapLibre dependency)
- `main.tsx` imports the preserved vendor entry as a side effect, then mounts four separate React roots under `body`: phase-3 launcher (`#phase3-launcher-root`), GIS page overlay (`#gis-page-overlay-root`), compiled-workbench bridge (`#compiled-wb-bridge-root`), SQL workbench overlay (`#sql-wb-overlay-root`). There is only one `QueryClientProvider` — the compiled one.
- Body classes `sql-wb-active`, `gis-page-active`, `mongo-page-active` hide compiled nodes while overlays render fixed roots; never inject into React-managed containers or add a second provider. `vite.config.ts` aliases React entry points to vendor-backed compat shims until every vendor chunk is source-ized.
- The SQL page supports multiple query windows (`wb-query-tabs`, `type="editable-card"`); each window owns SQL, result, error, busy/operationId, and database context. Editor and results are vertical panes with a persisted splitter share (`localStorage:db-studio:sql-editor-share`).
- `workbench-theme.css` owns the `wb-*` tokens; `design-system.css`/`product-skin.css` add `--ds-*`, `navicat-workbench.css` adds Navicat-style compact overrides. Drawers use `wb-app-drawer`, never `rootClassName="wb-app"`.
- Spatial results use an offline canvas viewer (`SpatialResultPanel`) with browser-side WKB parsing (`wkb-browser.ts`), geometry-class sampling (`SPATIAL_PREVIEW_VERTEX_BUDGET = 200_000` total / 16,000 per feature), and `PanelErrorBoundary`. No Node `Buffer` in the renderer.
- Object tree groups (`tree-navicat.ts`) present Tables/Views/Functions and Fields/Indexes/Foreign Keys; functions come from `database.functions`.

Preload script (`apps/desktop/electron/preload.cjs`):
- Bundled with esbuild (not tsc) as CommonJS
- Exposes typed IPC bridge via `contextBridge`; validates most channels with `validateIpcArgs`
- New methods: `connections.duplicate`, `database.openScope`, `database.functions`, `database.foreignKeys`, `database.indexes`, `database.cancelQuery`, 4-arg `database.query`, `files.pathForFile` (`webUtils.getPathForFile`)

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
- Preload script is the only CommonJS file (`.cjs`) due to Electron requirements

### Error Handling

- Database and GIS operations throw typed errors (e.g., `GisOperationError`)
- Core operations construct adapters in try blocks and close in `finally`
- Cancellation is signaled via `AbortSignal`; operations check signal and clean up on abort
- Integration tests use temporary tables/collections and clean up in `finally` blocks

### Testing

- Unit tests: Vitest, colocated with source as `*.test.ts`. Coverage includes `gis-preview-map.test.ts`, `wkb-browser.test.ts`, `postgis-processing.test.ts`, `query-builder.test.ts`, `spatial-ddl.test.ts`, `spatial-preview-sampling.test.ts`, `DatabaseObjectTree.partition.test.ts`, and `table-data-edit.test.ts`.
- Integration tests: Standalone `.mjs` scripts in `tests/integration/`; runner is `tests/integration/run-all.mjs`
- Integration tests require real database containers (see `docker/README.md`)
- Desktop E2E: Playwright over CDP; see `AGENTS.md` and `apps/desktop/e2e/core-journeys.spec.ts` for exact selectors and token values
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

Desktop app stores encrypted credentials and AI settings in app user data directory; does not read environment variables for credentials. Desktop E2E can override the Electron runtime with `DBSTUDIO_E2E_ELECTRON` (defaults to `.cache/electron-rea-dev-runtime-20261117/electron.exe`, which is gitignored — it must exist locally or the E2E suite aborts in `beforeAll`).

## Common Patterns

### Adding a Database Feature

1. Add capability declaration to adapter interface in `packages/shared` if needed
2. Implement in database adapter (`packages/database/src/<engine>.ts`)
3. Add Core service method (`packages/core/src/index.ts`)
4. Add IPC channel + preload method, and extend `ipcArgSchemas` in `packages/shared/src/ipc-contracts.ts`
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

- Desktop builds target Windows with MSI installer (electron-builder)
- GDAL runtime in `apps/desktop/resources/gdal/` is Windows-only
- Encrypted storage uses Windows DPAPI (current user scope)
- Build scripts assume PowerShell environment
- File paths use forward slashes in code; Node.js normalizes automatically
- `apps/desktop/build/msi-windows-version.cjs` rewrites the generated WiX project to gate on the real Windows build number (MSI reports 8.1-compatibility values on newer systems); `apps/desktop/build/installer.nsh` grants the AppContainer SID read access to the install dir for the Electron sandbox
- Many dated `electron-builder.*.cjs` MSI configs exist; most are thin output-directory wrappers that are not wired into `package.json` scripts (116 configs on disk, ~35 wired). They form an inheritance chain ending at `msi-sandbox-access-hook.cjs`. Do not assume a config is "wired in" just because it exists.

## Git Branch Strategy

Current branch: `main` (default branch for PRs)

Recent commits show iterative MSI installer builds and UI refinements. When making changes:
- Commit related changes together with descriptive messages
- Reference issue numbers if applicable
- Run `pnpm typecheck` and `pnpm build` before committing
- Integration tests require database containers; run relevant tests for affected adapters

Note that `packages/*/dist` and `apps/desktop/dist` are **tracked in git** in this repo (the compiled shell is preserved deliberately), so `pnpm build` usually produces a large diff. Review it before committing.
