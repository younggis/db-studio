# Spatial Harness Architecture & SSOT Specification

**Document Role**: Single Source of Truth (SSOT) for upgrading `db-studio`, `db-studio-next`, and `apps/gis-agent-standalone` into a standalone-grade **Spatial Harness** GIS AI Agent.  
**Target Path**: `F:\knowledgebase\db-connect\docs\spatial-harness-architecture-and-spec.md`  
**Editions Covered**: `[shared]` (`crates/gis-core`, `crates/gis-agent`, `crates/map-export`), `[web]` (`packages/gis-agent`, `packages/gis-agent-ui`, `apps/gis-agent-standalone`), `[rust]` (`crates/app-native` / `db-studio-next`).

## 1. Executive Vision & Dual-Edition Topology

Spatial Harness upgrades the existing GIS AI Assistant from a single-shot tool runner into a **perception-first, guardrail-protected, resumable spatial execution engine** that maintains parity across both the Web/Tauri edition and the pure-Rust native edition (`db-studio-next`).

| Layer | Tag | Repository Paths | Primary Responsibilities |
| :--- | :--- | :--- | :--- |
| Core Spatial Engine | `[shared]` | `crates/gis-core`, `crates/map-export` | GDAL FFI inspection/streaming, vector & raster operators, high-res cartographic rendering (`execute_print_job`) |
| Native Agent Runtime | `[shared]` | `crates/gis-agent` | 63-tool registry, pre/post-flight guardrails, 3-tier execution (`gis_spatial_sql`, `gis_micro_op`), lineage & handle management |
| Web / Standalone Runtime | `[web]` | `packages/gis-agent`, `packages/gis-agent-ui`, `apps/gis-agent-standalone` | TypeScript Spatial Harness engine, `SpatialHarnessMemory` persistence (`harness-memory.json`), React 3-pane workbench widgets |
| Pure-Rust Native Desktop | `[rust]` | `crates/app-native` (`db-studio-next.exe`) | Native **Spatial Harness 工作台** UI, multi-layer overlay preview, persistent preview diagnostics, real-time log console |
| Verification & Eval | `[shared]` | `tests/spatial-harness-eval`, `crates/gis-agent/tests` | Deterministic spatial benchmark suite, unit/integration tests for 63 tools and guardrail interception |

## 2. Ten-Module Architecture (7 Core Pillars + 3 Engineering Foundations)

### Module 1: Spatial Perception (`SpatialManifest`)

Every mounted input dataset (`L*`) and materialized intermediate handle (`T*`) is inspected automatically before planning or execution to construct a structured `SpatialManifest`.

- **Auto-extracted metadata**: CRS / EPSG code and linear vs. angular unit, real bounding box (`bbox`), geometry type, feature count, geometry validity status, and schema fields (`fields`) with field quantiles where applicable.
- **Cross-layer conflict matrix**: Detects SRID mismatches and disjoint bounding boxes across all active layers in the working set before any binary overlay or spatial join is proposed.
- **Implemented anchors**:
  - `[shared]` `crates/gis-agent`: `fill_handle_metadata` populates real `bbox` and `fields` via `gdal_inspect`.
  - `[web]` `packages/gis-agent`: `descriptors-harness.ts` inspects materialized outputs via `ctx.gdal.inspect(outputPath)`.

### Module 2: Spatial Guardrails & Verification Loop

Spatial operations run inside a strict **Pre-Flight Guardrail → Execute → Post-Flight Verifier** loop so invalid geometric operations fail early or trigger targeted warnings instead of silently corrupting outputs.

- **Pre-Flight Guardrails (`evaluate_preflight_guardrails`)**:
  - `CRS_METRIC_ON_4326`: Flags or blocks metric distance operations (e.g., `gis_buffer` in meters) invoked directly on geographic EPSG:4326 layers (degrees).
  - `BBOX_DISJOINT`: Hard-blocks spatial overlay/clip/intersection steps when input layer bounding boxes do not intersect.
  - Edition-specific scale limits: Guards against memory or rendering overload based on `[web]` vs. `[rust]` thresholds.
- **Post-Flight Verifier (`VerifierReport`)**:
  - Validates non-zero feature count (`POSTFLIGHT_ZERO_OUTPUT` detection), `ST_IsValid` geometry health, null-geometry rates, and optional Visual-in-the-Loop QA via `crates/map-export`.
- **Implemented anchors**:
  - `[shared]` `crates/gis-agent`: Pre-flight guardrail hook with `BBOX_DISJOINT` block and `CRS_METRIC_ON_4326` telemetry (`[GUARD]`).
  - `[web]` `packages/gis-agent/src/engine.ts`: Pre-flight guardrail hook emitting `harness_event` updates to `packages/gis-agent-ui`.

### Module 3: 3-Tier Execution Ladder (63 Registered Tools)

To balance deterministic performance, expressive querying, and edge-case flexibility without requiring users to install Python or external databases, Spatial Harness organizes execution into three tiers across **63 registered tools** (expanded from the legacy 58-tool catalog):

| Tier | Mechanism | Examples & Scope | Output Contract |
| :--- | :--- | :--- | :--- |
| **Tier 1: Native Operators** | Direct `gis-core`, `vector_tools`, `raster_tools` | `gis_split_lines`, `gis_buffer`, clip, overlay, topology, raster reclassify/extract, encoding repair | Deterministic temp file (`T*.gpkg` / `T*.geojson` / `.tif`) |
| **Tier 2: Spatial SQL** | `gis_spatial_sql` (embedded in-memory Spatial SQL or PostGIS pushdown) | Multi-condition attribute/spatial filtering, joins, aggregations | Materializes a verified `T*` handle with updated `SpatialManifest` |
| **Tier 3: Micro-Operators** | `gis_micro_op` (sandboxed QuickJS / Rhai / WASM micro-ops) | Custom geometry/attribute transforms not covered by Tier 1/2, zero external runtime install | Materializes a verified `T*` handle under strict resource bounds |

### Module 4: Multi-Turn 3-Layer Memory & Resumable State

Long-running spatial workflows maintain three distinct state layers so multi-turn conversations can pause, recover from errors, and resume without losing provenance:

1. **Turn Memory**: User instructions, plan revisions, and conversational constraints across turns.
2. **Spatial Handle Registry**: Tracks every `L*` source and `T*` derivative with file path, `SpatialManifest`, and parent-to-child lineage edges.
3. **Failure Frame (`FailureFrame`)**: Implements `Paused-on-Error` semantics. When a step fails pre-flight or post-flight checks, the active failure frame persists in prompt context until resolved via bounded auto-repair or Human-in-the-Loop (HITL) resume/branching.

- **Persistence**: `[web]` `packages/gis-agent` provides `SpatialHarnessMemory.serialize()` / `restore()` persisted to `harness-memory.json` in `session.ts`.

### Module 5: Compile-to-GP Workflow

Exploratory AI sessions can be distilled into deterministic, repeatable Geoprocessing (GP) workflows:

- **Lineage Backtracking & Branch Pruning**: Walks backward from target output handles (`T*`), pruning failed trials, abandoned branches, and redundant exploratory steps.
- **Template Compilation**: Exports the clean directed acyclic graph (DAG) into reusable local GP templates (`compileLineageToTemplate` in `[web]` `packages/gis-agent/src/session.ts` and `PipelineTemplate` / GP-compile quick action in `[rust]` `crates/app-native`).

### Module 6: Cartography & High-Res Map Export

Integrates `crates/map-export` directly into the agent toolset so analysis results can move from raw vector/raster outputs to print-ready thematic maps in the same session:

- **Core Cartography Tools**: `map_auto_style` (`buildAutoStyle`), `map_render_preview`, and `map_export_highres`.
- **Execution Bridge**: `[shared]` `crates/gis-agent` invokes `crates/map-export::execute_print_job` to produce styled previews and high-resolution print layouts supporting multi-turn visual refinement.

### Module 7: Standalone-Grade 3-Pane Workspace UI

Designed around a focused agentic workbench layout (inspired by Codex Desktop, ChatGPT Canvas, and DeepSeek Harness) adapted to GIS workflows:

- **Left Rail**: Session history, mounted asset list with `SpatialManifest` badges, and saved GP templates.
- **Center Column**: Execution trajectory cards, inline approval / `Paused-on-Error` resume cards, `@handle` reference input, and quick-action triggers (T2 Spatial SQL, T3 Micro-Op, Cartography, GP Compile).
- **Right / Primary Canvas**:
  - Interactive **图层叠加预览** (Multi-layer map overlay preview with layer toggles, Swipe Diff, and pick-to-chat target).
  - Pipeline DAG view, Attribute Table inspector, and Print Layout Preview.
- **Rust Native Implementation (`[rust]` `crates/app-native/src/main.rs`)**:
  - Header & menu upgraded to **Spatial Harness 工作台** with dynamic tool count (`63 工具`).
  - Spatial Harness control card pinned at the top of the panel.
  - Persistent red diagnostic panel inside **图层叠加预览** displaying exact per-layer load failures with **刷新**, **重试加载**, and **复制报错** buttons, plus `已载入 X/Y 层` progress when partial.
  - **实时日志控制台** with **复制日志** and semantic color coding (`[PREVIEW]` / `[ERROR]` in red, `[GUARD]` in amber).

### Module 8: Frozen Protocol & Telemetry

Both `[shared]` Rust crates and `[web]` TypeScript packages share frozen contract definitions to prevent schema drift across editions:

| Schema Type | Purpose | Key Consumers |
| :--- | :--- | :--- |
| `SpatialManifest` | Dataset CRS, unit, BBox, validity, fields, and cross-layer conflict flags | `gis-agent` (Rust & TS), `gis-agent-ui`, `app-native` |
| `GuardrailDecision` | Pre-flight allow/warn/block verdict with rule code (e.g., `CRS_METRIC_ON_4326`, `BBOX_DISJOINT`) | `engine.ts`, `crates/gis-agent`, `SpatialHarnessWidgets.tsx` |
| `VerifierReport` | Post-flight feature count, geometry validity, and QA check outcomes | `gis-agent` (Rust & TS), `SpatialHarnessWidgets.tsx` |
| `FailureFrame` | Structured error state for `Paused-on-Error` auto-repair and HITL recovery | `SpatialHarnessMemory`, `engine.ts`, `crates/gis-agent` |
| `HarnessEvent` | Streaming telemetry envelope (`harness_event`) supporting NDJSON trace replay | `gis-agent-state.ts`, `app-native` log console |

### Module 9: Spatial Eval Harness

Deterministic evaluation infrastructure ensures prompt changes, tool additions, or engine refactors do not regress spatial correctness:

- **Benchmark Suite**: `tests/spatial-harness-eval/benchmark-suite.ts` and `tests/spatial-harness-eval/runner.test.ts` covering deterministic spatial assertions (IoU, exact feature count, 100% invalid-operation guardrail interception, lineage pruning, and auto-style generation).
- **Rust Live & Unit Suites**: `crates/gis-agent/src/lib.rs` (24+ unit tests including 63-tool registry verification, `blocks_metric_buffer_on_epsg_4326`, `postflight_verifier_flags_zero_output`, `prunes_failed_branch_when_extracting_clean_lineage`) and `crates/gis-agent/tests/recent_features_live.rs` / `model_plan_live.rs`.

### Module 10: Runtime Resilience & Data Hygiene

Hardens real-world desktop GIS workflows on Windows (including Windows Server 2012 R2 compatibility targets):

- **Encoding Detection & Repair**: Automatic detection and repair of mojibake in legacy vector formats such as MapInfo TAB and Shapefile DBF.
- **GDAL Layer Lookup & Windows Lock Resilience**:
  - `[shared]` `crates/gis-core/src/gdal_ffi.rs`: `gdal_preview_attributes_streaming` falls back to `GDALDatasetGetLayer(ds, 0)` whenever `GDALDatasetGetLayerByName` returns null (preventing GPKG/GeoJSON auto-named layer lookup failures).
  - `[rust]` `crates/app-native/src/main.rs`: `refresh_agent_preview` performs an `80ms` single retry on transient `gdal_inspect` / `gdal_preview_attributes` failures to absorb Windows SQLite/GPKG handle-release lag after `GDALClose`.
  - `BgEvent::AgentStepDone` preserves UI-thread `[PREVIEW]` diagnostic log lines when syncing updated session state from background workers.
- **Cancellation, Temp GC & Persistence**: Explicit cancellation tokens, managed temp workspace cleanup (`%TEMP%\db-studio-gis-agent\<session>`), and durable session persistence.

## 3. Current Implementation Status Matrix

| Capability | `[shared]` Rust Core | `[web]` TS / React | `[rust]` `app-native` |
| :--- | :--- | :--- | :--- |
| 63-tool registry & test assertions | Implemented (`crates/gis-agent`) | Implemented (`packages/gis-agent`) | Dynamic `63 工具` badge |
| Real `bbox`/`fields` via `gdal_inspect` | Implemented (`fill_handle_metadata`) | Implemented (`descriptors-harness.ts`) | Displayed in asset pills & preview |
| Pre-flight guardrails (`CRS_METRIC_ON_4326`, `BBOX_DISJOINT`) | Implemented (`evaluate_preflight_guardrails`) | Implemented (`engine.ts`) | Color-coded `[GUARD]` logs |
| Tier 2 `gis_spatial_sql` & Tier 3 `gis_micro_op` | Implemented (materializes `T*`) | Implemented (materializes `T*`) | Quick-trigger buttons in Harness card |
| Cartography (`map-export::execute_print_job`) | Integrated in `gis-agent` | `buildAutoStyle` & harness hooks | Quick-trigger button in Harness card |
| Memory serialization & GP compilation | Lineage pruning verified in tests | `SpatialHarnessMemory` + `harness-memory.json` + `compileLineageToTemplate` | GP-compile quick action |
| Overlay preview resilience & diagnostics | GDAL layer-0 fallback (`gdal_ffi.rs`) | N/A (Web map canvas) | `80ms` GPKG retry, persistent error box, **刷新** / **复制报错** / **复制日志** |

## 4. Multi-Agent Parallel Development Ownership

| Agent Role | Scope & Owned Paths | Exit Gate |
| :--- | :--- | :--- |
| **BA / PM** | User workflows, acceptance criteria, dual-edition parity scope | All 10 modules mapped to verifiable acceptance criteria |
| **Design** | 3-pane workspace IA, inline approval/failure cards, preview diagnostics | Zero hidden errors; clear layer load state (`X/Y`) and actionable recovery buttons |
| **Rust Core (`[shared]`)** | `crates/gis-core`, `crates/gis-agent`, `crates/map-export` | `cargo test -p gis-agent` green (all 63 tools + live tests) |
| **Web / Standalone (`[web]`)** | `packages/gis-agent`, `packages/gis-agent-ui`, `apps/gis-agent-standalone` | `pnpm --filter @db-studio/gis-agent build` + `pnpm run typecheck` + Vitest green |
| **Rust Native (`[rust]`)** | `crates/app-native` (`db-studio-next`) | Release binary builds cleanly; multi-step GPKG/GeoJSON overlay preview verified |
| **QA / Eval & Reviewer** | `tests/spatial-harness-eval`, cross-edition parity audit | Eval suite passes; dual-edition tags and spec stay synced |

## 5. Build & Verification Commands (Windows PowerShell 5.1)

Because `cargo` and MSVC `link.exe` are injected via `scripts/lib/process-env.mjs` and PowerShell 5.1 does not support `&&`, run commands sequentially as shown below from `F:\knowledgebase\db-connect`.

### Rust Core Tests & Native Release Build

```powershell
# Run Rust gis-agent unit and live tests
node -e "import('./scripts/lib/process-env.mjs').then(async ({withRustToolchain}) => { const {execSync} = await import('node:child_process'); execSync('cargo test -p gis-agent --manifest-path crates/Cargo.toml', {stdio:'inherit', env: withRustToolchain()}); })"

# Build Rust native release binary (close any running db-studio-next.exe first)
node -e "import('./scripts/lib/process-env.mjs').then(async ({withRustToolchain}) => { const {execSync} = await import('node:child_process'); execSync('cargo build --release -p app-native --manifest-path crates/Cargo.toml', {stdio:'inherit', env: withRustToolchain()}); })"
```

Release binary output: `F:\knowledgebase\db-connect\crates\target\release\db-studio-next.exe`  
Debug binary output: `F:\knowledgebase\db-connect\crates\target\debug\db-studio-next.exe`

### Web / TypeScript Build, Typecheck & Eval Suite

```powershell
pnpm --filter @db-studio/gis-agent build
pnpm run typecheck
pnpm vitest run tests/spatial-harness-eval/runner.test.ts
```

## 6. 验收记录（2026-12-25）

完整验收过程、缺陷修复与复现命令见 [spatial-harness-acceptance-report.md](./spatial-harness-acceptance-report.md)。

- 双端自动化测试（第二轮复验，2026-12-25 上午）：TS `gis-agent` 88 + eval 11 + UI 5 = 104，Rust `gis-agent` 40，共 **144** 通过；全仓 typecheck、standalone 构建与 `app-native` release 构建通过。
- 真实数据 E2E：`甘孜318国道.tab` → 重投影 EPSG:3857 → 1km 分段（118 → 375 段）→ 10/20/50m 三个缓冲图层（各 375 要素），由真实大模型自主规划并全部执行成功。
- 第二轮补齐：`[web]` 已内置纯 Node PNG/SVG 主题图渲染（真实 G318 375 要素缓冲层：预览 209ms、300DPI 332ms）；PostGIS 空间 SQL 下推（TS，mock executor 已验证，真实库仍需复测）；Post-flight 零产出 → step Failed + `POSTFLIGHT_VERIFY_FAILED` 失败帧且跨轮保留（栅格占位 0 已豁免）；Rust 地理坐标缓冲改为局部 UTM 精确米制后回投 EPSG:4326。
- 剩余边界：`[web]` `format=pdf` 仅输出 `.pdf.png` + PrintJobSpec 并 warning，矢量 PDF 由 `[rust]` map-export 生成；Web PNG 为简化主题图（无标题文字/图例数值/比例尺数值/在线底图瓦片）；UI 未做人眼桌面走查。
