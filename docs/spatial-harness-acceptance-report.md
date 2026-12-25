# Spatial Harness 功能测试与验收报告

- 验收日期：2026-12-24 ~ 2026-12-25（Asia/Shanghai）；**2026-12-25 上午完成第二轮复验**（见第 7 节）
- 基线文档：`docs/spatial-harness-architecture-and-spec.md`
- 分支：`ai-spatial-harness`
- 结论：**通过**。复验后双端共 **144** 个自动化测试通过（TS 88 + eval 11 + UI 5 + Rust 40），其中包含真实 GDAL 执行级测试、真实大模型规划 + 真实 G318 数据端到端测试。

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
| TS gis-agent 全量单测 | `pnpm vitest run --pool=threads packages/gis-agent/src` | 10 文件 / **88 tests passed**（第二轮复验） |
| #9 Spatial Eval Harness | `pnpm vitest run --pool=threads tests/spatial-harness-eval/runner.test.ts` | 1 文件 / **11 tests passed**（EVAL-01..10） |
| Web/UI 状态机单测 | `pnpm --filter @db-studio/gis-agent-ui test` | 1 文件 / **5 tests passed** |
| 全仓类型检查 | `pnpm run typecheck` | **通过**（全部 11 个 workspace 项目） |
| gis-agent 构建 | `pnpm --filter @db-studio/gis-agent build` | **通过**（dist 已同步） |
| standalone Web 壳构建 | `pnpm --filter @db-studio/gis-agent-standalone build` | **通过**（Vite 4979 modules） |
| Rust gis-agent 单元测试 | `cargo test -p gis-agent --manifest-path crates/Cargo.toml` | **27 passed**（含新增回归） |
| Rust gis-agent 集成/live | 同上 | `model_plan_live` 1 + `recent_features_live` 4 + **`spatial_harness_live` 7** + **`spatial_harness_model_live` 1** = 13；Rust 合计 **40** |
| 原生 RELEASE 构建 | `cargo build --release -p app-native --manifest-path crates/Cargo.toml` | **成功**，`crates/target/release/db-studio-next.exe`（91,100,672 bytes，09:17 重建） |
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

## 5. 第二轮复验后的版本边界与遗留（2026-12-25 上午）

第一轮列出的前 4 项结构性遗留（Web 栅格化、PostGIS 下推、Post-flight 失败语义、Rust 地理缓冲）已在第二轮补齐并经过测试；第二轮复验又发现并修复了若干新问题（见第 7 节）。剩余边界：

1. **`[web]` PDF 仍未真正生成**：Web 端已内置纯 Node PNG/SVG 渲染；`format=pdf` 时只落盘 `<name>.pdf.png` 与 PrintJobSpec，并返回 warning（现在 `outputPath` 指向真实的 `.pdf.png`，不再指向不存在的 `.pdf`）。矢量 PDF 与底图瓦片由 `[rust]` 原生 map-export 负责。
2. **Web PNG 为简化主题图**：实心填色/线/点、图例色块、比例尺线、指北针、网格；不绘制标题文字（SVG 有标题）、图例数值标签/比例尺数值，不联网拉底图瓦片。用于预览/视觉质检，不是出版级排版。
3. **PostGIS 空间 SQL 下推**已实现（TS）：只读鉴权 → schema-qualified 句柄替换 → 列探测 → `ST_AsGeoJSON` 包装 → 物化 `T*` → 关闭 executor。已用 mock executor 验证两条 SQL；本机仍无真实 PostGIS 实例，上线前需在真实库复测一次。
4. **Post-flight 现在会真正暂停**：`feature_count` 为 0 的向量输出 → step Failed、`step_verified.passed=false`、lineage `succeeded=false`、`POSTFLIGHT_VERIFY_FAILED` FailureFrame 跨轮保留；栅格输出（`featureCount=0` 是占位值）已豁免，不会误报。
5. **Rust 地理坐标缓冲**已改为局部 UTM 精确米制并回投 EPSG:4326；仅 UTM 路径失败时回退旧的 111320 米/度近似并附 warning。
6. **UI 视觉/交互**：仍只有 typecheck + Vite 构建 + UI reducer 单测，未做真实桌面窗口的人眼走查与截图验收。

## 6. 验收产物与命令清单

- 测试文件：
  - `packages/gis-agent/src/harness-tools.test.ts`（新）
  - `packages/gis-agent/src/engine.test.ts`（+3）
  - `packages/gis-agent/src/session.test.ts`（+1）
  - `crates/gis-agent/tests/spatial_harness_live.rs`（新，第二轮 7）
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

## 7. 第二轮复验（2026-12-25 上午）

对“遗留问题修复”逐项复测，先发现 2 个编译错误，修完后全量回归又发现 3 个功能性回归/缺陷并修复：

### R1 编译错误（阻断）
- `VerifierCheck` 没有 `passed` 字段（只有 `status/name/detail`）：TS `engine.ts` 与 Rust `lib.rs` 的 `!c.passed` 过滤 → 改为 `c.status === "fail"` / `matches!(c.status, VerifierStatus::Fail)`。
- `PostgisQueryExecutor.close` 是可选方法，TS 直接 `await executor.close()` 报 TS2722 → 改 `await executor.close?.()`。

### R2 Post-flight 失败帧会在回合收尾被清掉（新修逻辑的缺陷）
- 新代码只 `recordFailure` 并把 lineage 标 `succeeded:false`，但步骤状态仍 `completed`。回合结束时 `hadFailedStep` 只看 `plan.status === "failed"` → 以 `completed` 调 `recordTurn` → FailureFrame 立即被清，跨轮续跑失效；Rust 端也不停止运行，后续 completion 分支同样清帧。
- 修复：TS 把 step 置 `failed` + summary/warnings 追加校验失败信息；Rust 置 Failed、`running=false` 并 `return false`。
- 回归测试：TS `engine.test.ts::marks a post-flight verification failure as failed and keeps its FailureFrame`；Rust `spatial_harness_live::postflight_zero_output_marks_failed_and_keeps_failure_frame`。

### R3 栅格输出被误判为零要素失败（全量回归发现）
- 现象：`datasetHandleFromRasterInfo` 的 `featureCount` 固定为 0 作为占位值；新 post-flight 逻辑把它判 zero-output fail，`runs local raster terrain analysis...` 的 `gis_raster_terrain` 从 Completed 变 Failed。
- 修复：`verifyPostflightHandle` / `verify_postflight_step` 识别栅格输出（`geometryType === "Raster"` 或 `sourceKind === "raster_file"`）时跳过 feature_count 校验。
- 回归测试：TS `harness.test.ts::does not treat a raster featureCount placeholder of 0 as zero-output failure`；Rust `harness::tests::postflight_ignores_feature_count_placeholder_for_raster_output`。

### R4 PostGIS 空间 SQL 下推两个真实 bug（审阅 + mock 测试发现）
- 句柄→schema.table 的替换值已经自带双引号，又被 `rewriteSpatialSqlHandleReferences` 整体 quote → `"""gis"".""roads"""` 非法 SQL。修复：改写器加 `quoteReplacement:false` 选项，PostGIS 用 `quoteSqlIdentifier` 分别 quote 每段，产出 `"gis"."roads"`。
- 直接把用户 SQL 交给 executor，Postgres 的 geometry 列是 WKB → 物化结果 `geometry=null`。修复：先用 `SELECT * FROM (<sql>) AS q LIMIT 0` 探测列，有几何列则包 `ST_AsGeoJSON(q."geom") AS "__dbstudio_geojson"` + `ST_SRID(...) AS "__dbstudio_srid"`，并跳过 properties 里的原始 geom 列。
- 回归测试：TS `harness-tools.test.ts::quotes schema-qualified handles and wraps geometry columns with ST_AsGeoJSON`（mock executor，两条 SQL、关闭 executor、输出 GeoJSON 有真实 Polygon）。

### R5 既有 k10 测试夹具与严格校验冲突
- `k10_core_vector_tools_execute_and_produce_temp_layers` 的 `gis_attribute_filter` 用 `road_class = '主干路'`，但样例数据实际值是 `主干道`，输出 0 要素；在“零产出即失败”的严格 post-flight 语义下该步骤 Failed。按规范零产出应判失败，把夹具改为 `主干道`（匹配真实数据），不放宽校验。

### R6 Web 制图收尾
- `format=pdf` 原返回不存在的 `.pdf` 路径但实际写 `.pdf.png` → 现在 `outputPath` 指向真实 `.pdf.png`，summary/warning 明确说明 PDF 需 Rust 原生版。
- `gis_map_render_preview` / `gis_map_export_highres` 的 tool description 仍写着“Web 版仅出规格”，已更新为实际能力（Web PNG/SVG；PDF/底图由 Rust）。

### R7 真实数据复测（Web 新渲染器）
- 用 `g318_10.tab`（375 个缓冲面）直接调用 TS `gis_map_render_preview` / `gis_map_export_highres`：预览 96DPI **209ms / 14,542 bytes**；高清 300DPI **332ms / 31,675 bytes**，均实际落盘且 PNG 头部正确。渲染图目视可见 318 线形缓冲区、网格、指北针、比例尺线、图例色块。

### 第二轮最终门禁

| 门禁 | 结果 |
| :--- | :--- |
| TS gis-agent src | **10 文件 / 88 passed** |
| Spatial Eval Harness | **11 passed** |
| UI state | **5 passed** |
| Rust gis-agent | **27 unit + 1 model_plan_live + 4 recent_features_live + 7 spatial_harness_live + 1 spatial_harness_model_live = 40 passed** |
| 全仓 `pnpm run typecheck` | 通过（11 workspace） |
| standalone Vite build | 通过 |
| `cargo check -p gis-core -p gis-node -p app-native` | 通过 |
| `cargo build --release -p app-native` | 通过（91,100,672 bytes，09:17:47） |
| `git diff --check` | clean |
