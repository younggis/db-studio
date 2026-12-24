# Spatial Harness 功能测试与验收报告

- 验收日期：2026-12-24 ~ 2026-12-25（Asia/Shanghai）
- 基线文档：`docs/spatial-harness-architecture-and-spec.md`
- 分支：`ai-spatial-harness`
- 结论：**通过（附版本边界与遗留说明）**。双端共 137 个自动化测试通过，其中包含真实 GDAL 执行级测试、真实大模型规划 + 真实 G318 数据端到端测试。

## 1. 验收范围与双端归属

| 范围 | 标注 | 路径 |
| :--- | :--- | :--- |
| Harness 协议 / 护栏 / 校验 / 血缘 / 空间 SQL / 微算子 / 制图 | `[shared]` | `crates/gis-agent/src/{harness,spatial_sql,micro_op,cartography,vector_tools,lib}.rs` |
| Web / TypeScript 运行时、UI 状态与控件 | `[web]` | `packages/gis-agent/src/**`, `packages/gis-agent-ui/src/**` |
| 原生 Spatial Harness 工作台 | `[rust]` | `crates/app-native/src/main.rs`（本轮只做 release 构建验收） |

本次修复同时落实在 `[shared]`（Rust core，Web/rust 两端共用语义）与 `[web]`（TS engine/工具栏）；`[rust]` 原生端 UI 本轮未发现新增回归，按设计矩阵仅承担渲染/工作台展示。

## 2. 最终门禁结果（全部通过）

| 检查项 | 命令 | 结果 |
| :--- | :--- | :--- |
| TS gis-agent 全量单测 | `pnpm vitest run --pool=threads packages/gis-agent/src` | 10 文件 / **84 tests passed** |
| #9 Spatial Eval Harness | `pnpm vitest run --pool=threads tests/spatial-harness-eval/runner.test.ts` | 1 文件 / **11 tests passed**（EVAL-01..10） |
| Web/UI 状态机单测 | `pnpm --filter @db-studio/gis-agent-ui test` | 1 文件 / **5 tests passed** |
| 全仓类型检查 | `pnpm run typecheck` | **通过**（全部 11 个 workspace 项目） |
| gis-agent 构建 | `pnpm --filter @db-studio/gis-agent build` | **通过**（dist 已同步） |
| standalone Web 壳构建 | `pnpm --filter @db-studio/gis-agent-standalone build` | **通过**（Vite 4979 modules） |
| Rust gis-agent 单元测试 | `cargo test -p gis-agent --manifest-path crates/Cargo.toml` | **26 passed**（含新增回归） |
| Rust gis-agent 集成/live | 同上 | `model_plan_live` 1 + `recent_features_live` 4 + **`spatial_harness_live` 5** + **`spatial_harness_model_live` 1** |
| 原生 RELEASE 构建 | `cargo build --release -p app-native --manifest-path crates/Cargo.toml` | **成功**，`crates/target/release/db-studio-next.exe`（91,080,704 bytes） |
| diff 自检 | `git diff --check` | **clean** |

> 说明：本机 Vitest 默认 `forks` 池在受限沙箱下会因 `spawn EPERM` 失败，这是环境限制，不是测试失败；最终以线程池 + 正常权限执行，所有用例通过。

## 3. 本轮发现并修复的缺陷

### F1 `gis_spatial_sql` 无法按句柄 ID 查询（TS + Rust，阻断级）
- 现象：规范与 EVAL-06/SQL 样例使用 `SELECT ... FROM L1`，但 `ogr2ogr -dialect SQLite` 只识别源数据集的真实图层名（如 `parcels`），实际报 `no such table: L1`。
- 修复：新增句柄→图层名改写器，改写裸标识符与 `"L1"`/`[L1]`/`` `L1` `` 引用，原样保留单引号字符串字面量；在 `LD`/`T*` 上均生效，支持对上一 Tier2 产出继续查询。
- 位置：`packages/gis-agent/src/spatial-sql.ts:105`、`packages/gis-agent/src/tools/descriptors-harness.ts`、`crates/gis-agent/src/spatial_sql.rs:62`、`crates/gis-agent/src/vector_tools.rs:1581`
- 测试：TS `harness-tools.test.ts`、Rust `spatial_harness_live.rs::spatial_sql_accepts_handle_ids_and_materializes_gpkg`

### F2 Rust 模型计划中 8 个输出型工具拿不到输出句柄（阻断级）
- 现象：`tool_produces_output()` 漏掉 `gis_spatial_sql`、`gis_micro_op`、`gis_calc_geometry`、`gis_nearest_neighbor`、`gis_delaunay_triangulation`、`gis_polygons_to_lines`、`gis_lines_to_polygons`、`gis_minimum_bounding_box`，模型规划后执行报“缺少输出句柄”。
- 修复：补齐 `tool_produces_output()` 与 `run_single_tool()` 预留清单。
- 位置：`crates/gis-agent/src/lib.rs:2309`

### F3 Rust 端 Harness 多轮记忆未接线（规范 Module 4 阻断级）
- 现象：`SpatialHarnessState::build_prompt_context()` 从未被调用；`record_turn`/`clear_failure_frame` 从未调用 → 提示词无 Manifest/历史/失败现场，失败帧永不清理。
- 修复：`request_model_plan` 注入三层的 prompt 上下文；运行成功/失败/BBOX 拦截分支记录 turn memory；`completed` 清理失败帧，`paused_on_error` 保留失败帧。
- 位置：`crates/gis-agent/src/lib.rs:995`（注入）、`crates/gis-agent/src/lib.rs:1338`（`record_harness_turn`）

### F4 TS 失败帧 tier 恒为 T1、BBOX_DISJOINT 预检拦截不落库
- 修复：新增 `executionTierForTool()`（TS/Rust 对齐）；预检阻断抛出带 `ruleCode` 的 `SpatialGuardrailBlockError`，外层 catch 记录 `errorCode: BBOX_DISJOINT` 的 FailureFrame 并发出 `paused_on_error`；线性血缘按工具记录 T2/T3/MAP_EXPORT。
- 位置：`packages/gis-agent/src/harness.ts`、`packages/gis-agent/src/engine.ts:167,541,912,972,1047`

### F5 失败轮次被标记为 `completed`，FailureFrame 被立即清空
- 修复：存在 failed 步骤的轮次写 `paused_on_error` 并保留失败帧、不发 `turn_completed`；下一次干净完成的轮次才清理失败帧并写 `completed`。
- 位置：`packages/gis-agent/src/engine.ts:541`
- 测试：`engine.test.ts` 三个新增用例；Rust `harness_turn_memory_failure_frame_and_prompt_context_roundtrip`

### F6 Rust `gis_split_lines` 忽略 `segmentLengthMeters`（用户示例 #1 阻断级）
- 现象：TS 端按长度切分（`splitLinesByLength`），Rust 端只按节点打断，无论传入多少米都不会产生 1km 分段。
- 修复：Rust 端接入 GDAL SQLite/SpatiaLite 的 `ST_Line_Substring` + 递归 CTE，按米定长切分（支持多段线、末段保留余长、字段继承）；地理坐标系要求先重投影并给出明确错误。
- 位置：`crates/gis-agent/src/vector_tools.rs:1034`（SQL builder）、`:1092`（执行）
- 测试：`spatial_harness_live.rs::split_lines_by_length_requires_projection_and_splits_one_km_segments`（投影后 ~2226m 线 → 3 段且每段 ≤1km、总长守恒）

### F7 真实大模型参数别名导致 `gis_reproject` 静默退回 4326（live 发现）
- 现象：模型输出 `targetCRS`（大写 CRS），Rust 归一化只认 `targetCrs`，`gis_reproject` 静默使用默认 `EPSG:4326`，后续 1km 分段失败。
- 修复：新增 `targetCRS` 等别名；补齐 `sql` / `segmentLengthMeters` / `fieldName` / `outputFilename` / `ramp` 等别名与数值转换；在模型系统提示中追加 5 个新 Harness 工具的参数样例。
- 位置：`crates/gis-agent/src/lib.rs:1001`、`:2331`

### F8 Tier3 微算子几何指标不完整（TS + Rust）
- 修复：`MultiPolygon` 每个多边形扣除内环面积；新增 `MultiLineString` / `MultiPoint` / `GeometryCollection` 指标；TS 导出 `computeGeoJsonMetrics` 做单测。
- 位置：`packages/gis-agent/src/tools/descriptors-harness.ts:34`、`crates/gis-agent/src/vector_tools.rs`（`polygon_metrics` 等）

### F9 Web 端制图工具宣称完成渲染但文件不存在
- 现象：TS 版 `gis_map_render_preview` / `gis_map_export_highres` 只返回 PrintJobSpec，却给出不存在的 PNG 路径，且 engine 会发出伪造的 `map_preview_ready`。
- 修复：按状态矩阵（Web 仅 `buildAutoStyle` + harness hooks）如实处理：把 PrintJobSpec 写成 `<output>.printjob.json` 实际产物，results 带 `rendered:false` 与明确警告；engine 仅在图片真实存在时才发 `map_preview_ready`。原生 Rust 端继续走 `map-export::execute_print_job` 生成真 PNG（本轮 live 验证）。
- 位置：`packages/gis-agent/src/tools/descriptors-harness.ts:265,313`、`packages/gis-agent/src/engine.ts:993`

### F10 测试缺口补齐
- 新增 TS 执行级 `packages/gis-agent/src/harness-tools.test.ts`（6 用例：SQL 句柄映射/链式临时句柄/注入拦截、micro-op 物化字段与过滤、制图 spec）。
- 新增 TS engine 集成 3 用例（Manifest/血缘事件、Paused-on-Error 跨轮续跑、BBOX 预检帧），session 持久化 1 用例（`harness-memory.json` 落盘、恢复、`compileLineageToTemplate`）。
- 新增 Rust `crates/gis-agent/tests/spatial_harness_live.rs`（5 用例）与 `spatial_harness_model_live.rs`（1 用例，凭证/样本缺失自动 skip）。

## 4. 真实数据端到端验收（大模型规划 + GDAL 实际执行）

输入：`F:\temp\G318-雅江-理塘段\甘孜318国道.tab`（118 条 LineString，WGS84/地理坐标）。
模型：DashScope OpenAI 兼容 `qwen3.8-flash`。

用自然语言提问“先重投影，再按 1000 米分段，生成 10/20/50 米三个缓冲图层”，模型自主规划 5 步并全部执行成功：

| 步骤 | 工具 | 结果 |
| :--- | :--- | :--- |
| 1 | `gis_reproject` → `EPSG:3857` | 完成，118 要素 |
| 2 | `gis_split_lines`，`segmentLengthMeters=1000` | 完成，**375 条线段** |
| 3 | `gis_buffer`，`distanceMeters=10` | 完成，375 要素 |
| 4 | `gis_buffer`，`distanceMeters=20` | 完成，375 要素 |
| 5 | `gis_buffer`，`distanceMeters=50` | 完成，375 要素 |

验证点：3 个缓冲输出文件均存在且非空、每个缓冲的要素数均 > 0；分段数 375 与仓库已有样例 `g318_10/20/50.tab` 的 375 一致。

次轮复核（修复 `targetCRS` 别名后）：上述完整流程自动化断言通过（`spatial_harness_model_live.rs`），耗时约 35s（含模型调用）。

其他用户示例能力：
- 缓冲区分析 / 拓扑/几何检查 / 叠加相交：由既有 `crates/gis-agent` QA 测试与 TS `tools.test.ts` / `engine.test.ts` 覆盖并通过。
- 自动分级设色 + 300DPI 出图：Rust `cartography` live 用例实际生成 PNG（首个字节 `89 50 4E 47`，>1KB），`gis_map_auto_style`、`gis_map_render_preview`、`gis_map_export_highres` 全链路通过。
- Spatial SQL：本地文件 T2 查询、CTE、DDL/注入拦截、`T*` 链式查询通过；未连接 PostGIS 环境的“有库自动下推”路径本机无实例，未做运行验证。

## 5. 版本边界与遗留说明（不阻断本轮验收）

1. **`[web]` 地图栅格化未实现**：按 SSOT 状态矩阵 Web 仅负责 `buildAutoStyle`/PrintJobSpec（现已实际落盘并给出明确 warning）；PNG/PDF 高清成图只在 `[rust]` 原生版验证通过。若要求 Web 端直接出 PNG，需另立任务接入原生 map-export 或 JS 渲染器。
2. **PostGIS 空间 SQL 下推**：本机无授权 PostGIS 实例，仅验证了安全校验/引擎选择逻辑；执行路径需在具备库的集成环境复测。
3. **Post-flight verifier 目前是“校验报告”语义**：会产生 `step_verified` 事件并携带 passed/checks，但不会自动中断/推进失败帧（需由模型或人处理）；这是规范允许的“校验/告警”级别，非本轮新增回归。
4. **Rust 端地理坐标系下的米制缓冲**沿用既有“按 111320 米/度近似”为度数再缓冲的实现，精度在东西方向随纬度变化；建议对精度敏感的任务显式先 `gis_reproject` 到投影坐标系（本轮已把此提示加入分段护栏）。未改动该既有行为以避免破坏既有测试与工作流。
5. **UI 视觉/交互**：本轮用类型检查、Vite 构建、UI reducer 单测验证；未做真实桌面窗口的人眼走查与截图验收。

## 6. 验收产物与命令清单

- 测试文件：
  - `packages/gis-agent/src/harness-tools.test.ts`（新）
  - `packages/gis-agent/src/engine.test.ts`（+3）
  - `packages/gis-agent/src/session.test.ts`（+1）
  - `crates/gis-agent/tests/spatial_harness_live.rs`（新，5）
  - `crates/gis-agent/tests/spatial_harness_model_live.rs`（新，1）
- 复现命令：

```powershell
pnpm vitest run --pool=threads packages/gis-agent/src tests/spatial-harness-eval/runner.test.ts
pnpm --filter @db-studio/gis-agent-ui test
pnpm run typecheck
pnpm --filter @db-studio/gis-agent build
pnpm --filter @db-studio/gis-agent-standalone build
node -e "import('./scripts/lib/process-env.mjs').then(async ({withRustToolchain}) => { const {execFileSync} = await import('node:child_process'); execFileSync('cargo', ['test','-p','gis-agent','--manifest-path','crates/Cargo.toml'], {stdio:'inherit', env: withRustToolchain()}); })"
node -e "import('./scripts/lib/process-env.mjs').then(async ({withRustToolchain}) => { const {execFileSync} = await import('node:child_process'); execFileSync('cargo', ['build','--release','-p','app-native','--manifest-path','crates/Cargo.toml'], {stdio:'inherit', env: withRustToolchain()}); })"
```

> live 模型测试自动读取 `%APPDATA%\db-studio-next\ai-settings.json`，也可用 `OPENAI_API_KEY` / `OPENAI_BASE_URL` / `OPENAI_MODEL` 覆盖；缺少凭证或样本数据时自动 skip。
