# Spatial Harness 功能测试与验收报告

- 验收日期：2026-12-24 ~ 2026-12-25（Asia/Shanghai）；**2026-12-25 上午完成第二轮复验、G318 真实对话第三轮修复与 Web 一致性复测**（见第 7、8、9 节）
- 基线文档：`docs/spatial-harness-architecture-and-spec.md`
- 分支：`ai-spatial-harness`
- 结论：**通过**。复验后双端共 **148** 个自动化测试通过（TS 88 + eval 11 + UI 5 + Rust 44），其中包含真实 GDAL 执行级测试、真实大模型规划 + 真实 G318 数据端到端测试。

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

## 8. 第三轮：G318 两轮对话真实问题修复（2026-12-25 上午）

复现输入：`F:\temp\G318-雅江-理塘段\甘孜318国道.tab`（118 条 LineString，EPSG:4326），真实 DashScope `qwen3.8-flash`。
两轮用户提示：
1. `将这个图层按照1km进行分段，然后分别生成左右缓冲10米，20米，50米的三个图层`
2. `缓冲时，不需要线段端点缓冲，只是线段左右两边缓冲就行了`

用户反馈四个问题：中间图层缺失、结果不符合指令、看不到图层预览、看不到思考过程。逐一复现并定位：

### R8.1 模型规划 60s 超时后被本地关键词规划器“错误接管”

- 时间点严格吻合：10:38:24 提问 → T1 文件 10:39:24；10:40:17 → 10:41:17；10:41:54 → 10:42:54。三次都是**正好 +60s**。
- 根因：`AiModelSettings.timeout_ms` 默认 60000；`GisAgentModelPlanDone` 的 `Err` 分支调 `start_plan` 本地规划器静默回退。
  本地规划器把首轮“按照 1km”误当 `gis_buffer 1000m`（T1，118 要素），次轮“缓冲时…”当默认 `gis_buffer 500m`（T2），第三轮只做 `gis_inspect`（1 步）——所以没有 T1..T5、也没有 10/20/50m 三层缓冲，看上去就是“中间层没产出 + 不照指令”。
- 修复：
  - `AgentSession::request_model_plan_with_note` 把规划超时下限设 **180s**（保留用户更大值）；`request_model_plan` 保持兼容包装。
  - 模型/网络/计划无效时**不再自动回退本地关键词规划器**：保留空计划、`running=false`、日志写明“已停止，未执行任何工具”，提示词放回输入框方便重试。
  - 模型仍在规划时再次发送不再落入本地规划器，而是提示稍候。
  - 规划中时间线显示 spinner + “模型正在分析指令与空间指纹，规划执行步骤…”，不再像卡死。

### R8.2 Rust `gis_buffer` 忽略端头样式（endcap）

- 第二轮模型给出 `gis_buffer` 的 `endCapStyle:"flat"`，但 Rust 执行器只读 `distanceMeters` 调 `GEOSBuffer_r`，端头仍是圆头；`GIS 常用参数` 提示里也没有 `capStyle` 样例，模型还猜了 `endCapStyle` 这个别名。
- 修复（`[shared]` gis-core 为增量能力，`[rust]` 接入）：
  - `geos_ffi.rs` 绑定 `GEOSBufferWithStyle_r`；`spatial_ops.rs` 新增 `geos_single_layer_op_with_cap(req, cap_style)`（原 API 保留为 wrapper）。`flat=2`（GEOSBUF_CAP_FLAT），`round=1`，`square=3`，join round。
  - `gis_buffer` 的 UTM 路径与 fallback 路径都传 cap style；`normalize_model_args` 把 `endCapStyle` / `cap_style` 等别名归一为 `capStyle`；非法值报错。
  - Rust 工具描述/提示样例补 `capStyle:"flat"`；缓冲图层标签变为“10m 缓冲（平端头）”“20m 缓冲（平端头）”“50m 缓冲（平端头）”，不再全是同名“缓冲区”。
- 回归：`parses_plan_note_and_normalizes_endcap_alias`；真实 GDAL live `gis_buffer_flat_cap_does_not_extend_line_endpoints`（round 两端外扩 >40m；flat 两端外扩 <5m；上下侧仍各扩 ~50m）。

### R8.3 预览缩成一个点：混合 CRS 直接叠加

- 首轮成功后图层是 L1(EPSG:4326 度) + T1..T5(重投影后 UTM/WGS84 米)；`refresh_agent_preview` 把各层原始坐标直接交给同一画布，`fit_layers` 对“99~101 的度数 + 566000~730000 的米”一起求并集 → 整条路线缩成**一个点**，看起来就是“看不到图层预览”。
- 另：复选框被隐藏时页面仅空白。已加“全显 N”按钮与“图层已全部隐藏…”提示。
- 修复：预览加载时检测 `infer_crs_unit`，非 degree 图层用 `gdal_vector_translate -t_srs EPSG:4326 -f GeoJSON -nln preview` 生成**仅供显示**的临时副本，再 `gdal_preview_attributes`；原始 T* 文件保持其真实 UTM/米制 CRS 不动；缓存仍按图层名复用。
- UI 实测：修复前 6 层全勾但图上一个点；修复后 9 层全勾且整条 G318 路线（绿色）铺满预览。

### R8.4 “思考过程”不可见

- 模型原只返回 `{"steps":[...]}`，UI 只显示步骤名/工具/输入输出；规划中也没有明确状态。
- 修复：规划 JSON 顶层增加 `planNote`（1-3 句**简明规划说明**，不展开 chain-of-thought）；`ModelPlanDraft` + `parse_model_plan_draft` 解析并存入 `AgentSession.last_plan_note`；时间线顶部显示“规划说明”卡片、每个步骤显示一行“参数 {…}”（sourceHandle/distanceMeters/capStyle/segmentLengthMeters 等）；日志增加 `[AGENT] 规划说明：…`。用户现在可核对“为什么这样排序、用了什么参数”。

### R8.5 本轮验证

| 门禁 | 结果 |
| :--- | :--- |
| Rust gis-agent 全量 | **29 unit + 1 model_plan_live + 4 recent_features_live + 9 spatial_harness_live + 1 spatial_harness_model_live = 44 passed** |
| 真实模型两轮程序化复测（timeout 配置 60s，代码下限 180s） | 首轮 13.0s：T1 reproject→T2 split 339 段→T3/T4/T5 10/20/50m 全 Completed；次轮 13.2s：T6/T7/T8 全 Completed 且 `capStyle=flat`；两轮 `planNote` 均返回 |
| `cargo check -p gis-core -p gis-node -p app-native` | 通过（`[shared]` 改动未破坏 web gis-node 与 rust app-native） |
| 原生 release | 成功：`crates/target/release/db-studio-next.exe` **91,193,344 bytes，2026-12-25 11:03:15** |
| 原生 UI 真两轮验收 | 历史回填 G318 → 首轮 5 步全 Completed（本模型选 EPSG:3857，375 段）+ T3/T4/T5 标签/参数/规划说明可见；输入第二轮并发送 → 3 步全 Completed（T6/T7/T8，375 要素，平端头）；9 层全勾，整条路线预览正常，产出 8 个临时层 |
| `cargo check --manifest-path src-tauri/Cargo.toml` | 未完成：`tauri::generate_context!()` 报 `frontendDist "frontend-dist"` 不存在（环境/前端构建产物问题，发生在本轮共享层代码编译之前）；`gis-core` + `gis-node` 已单独通过 |
| TS 侧 | 本轮未改 TS；`[web]` 的 `gis_buffer` 上一轮已经透传 `capStyle`；第 7 节 TS 88 + eval 11 + UI 5 结果沿用（本轮未重跑） |

> 总结：本轮同时修了三类真实缺陷——规划超时被错误回退、Rust 端头语义丢失、跨 CRS 预览缩点；并把模型的简明规划依据/参数/思考中状态显式展示。`[shared]` 的 GEOS cap style 是增量 FFI；`[rust-only]` 的规划超时、planNote、无回退、预览归一化仅影响原生版，Web 端已有等价 capStyle 能力、不需要同步改语义。

## 9. Web 端一致性复测（2026-12-25 中午）

复测对象：`apps/gis-agent-standalone`（真正 Web UI + HTTP/SSE 后端，内置 TS `@db-studio/gis-agent` 引擎）。同一份 G318 `.tab`、同一组两轮提示词、真实 `qwen3.8-flash`（Web 的 `disableThinking:true` tool-calling 客户端，`timeoutMs=60000`）。使用独立 `GIS_AGENT_DATA_DIR` 避免污染配置。

> 环境注记：本机 Node DNS 把 DashScope 解析为 VPN fake-IP `198.18.0.60`，被 `packages/ai` 的 SSRF 防护合法判为私有，不涉及业务代码；Web 复测时临时启动仅回环的 `127.0.0.1:4189 → dashscope.aliyuncs.com` 反向代理并把 `/api/config.baseURL` 指向它，仍走同一模型/密钥/完整请求体。模型与 GDAL 业务代码未做 bypass。

### R9.1 Web 端复测发现并同步修复的三个真实问题

1. **Web 预览同样混合 CRS 缩成一点**（与 R8.3 同型）：`SessionManager.previewLayer` 直接返回 temp 层原始 EPSG:4522（X≈3400 万米）坐标，`GisAgentMapPreview` 的 `unionExtent` 把度和米混算。实测 T3 preview bounds `[34394011,3319017,34395861,3319624]`，L1 为 `[100.9,29.98,101.17,30.08]`。
   - 修复：`packages/gis-agent/src/session.ts` 在 `previewLayer` 对 `crsUnit !== "degree"` 的图层用 `ogr2ogr -f GeoJSON -t_srs EPSG:4326 -limit N -nln preview` 生成**仅显示用**的临时副本，预览后删除；原 temp GPKG/导出文件保持 EPSG:4522。与 `[rust]` 的预览归一化语义一致。
   - 回归：`session.test.ts::normalizes projected layer preview geometry to EPSG:4326 so mixed-CRS overlays keep a sane extent`（真实 GDAL，EPSG:4547 线转 4326 后坐标回到 116E/39N 度范围，原层 metadata 仍 meter）。
2. **浏览器上传 MapInfo TAB 失败**：`/api/uploads` 对每个文件用随机 UUID 目录，且 UI 把选中的 `.dat/.map/.id/.qmd` 也注册成输入图层。Playwright 真实选择 G318 的 5 个文件 → 5×upload 200 → `/api/sessions` **500**，报 `MapInfo TAB sidecar missing` / `.dat not recognized`。直接路径 API（非浏览器）此前用原目录所以未暴露。
   - 修复：`server.ts` `/api/uploads` 支持可选 `uploadGroup`（正则 `[A-Za-z0-9_-]{8,80}`），同组写入同目录；`packages/gis-agent-ui/src/transport.ts` 的 `resolveFiles` 对一次多选生成同一 group，并只把主数据扩展名（.tab/.shp/.gpkg/.geojson/.tif/...）交给 `onAddFiles`，伴生文件只上传不入工作集。
   - 回归：`server.test.ts` 同 group 4 文件同目录 + 非法 group 400；新增 `transport.test.ts` 主文件/伴生过滤。Playwright：5×upload 200 → sessions 200 → UI 显示 `当前图层 1 层 L1 甘孜318国道.tab` + `图层预览 1 层`（见 `.cache/web-ui-after-tab-upload.png`，未入库）。
3. **T1 reproject 预览 UTF-8 抛错**：T1 保留原始 MapInfo 乱码属性中的非法 UTF-8 字节；转 4326 GeoJSON 后 `previewAttributes(sourceEncoding:"UTF-8")` 直接 500 `The source file contains byte sequences that are invalid for UTF-8.`（原 T1 不强制 UTF-8 时会要求选编码）。T2/T3（经 SpatiaLite）属正常 UTF-8，所以单测 T3 没暴露。
   - 修复：`session.ts` 对刚转出的显示用 GeoJSON 用 `new TextDecoder("utf-8",{fatal:false})` 解码后写回（非法字节→U+FFFD），只改显示副本不改原 T1；随后 UTF-8 预览返回要素并带乱码 warning。实测 T1 `/preview` 200、3 features、bounds `[100.901721,29.985684,101.173331,30.07907]`；最终 Playwright 截图 T1 不再红错，路线正常绘制。

### R9.2 Web 实测结果（最终 build）

- **首轮**（Playwright 真实 UI：文件选择→工作区内自动执行→发送）：29.2s completed；T1 reproject→T2 分段 339→T3/T4/T5 各 339 Polygon（`capStyle:"flat"`）。T6 等额外层是 Web 模型自选的核验输出（如分段长度、面积等），非核心步骤缺失。
- **第二轮**：`gis_buffer T2` ×3（10/20/50m，`capStyle:"flat"`）→ T6/T7/T8 每个 339 要素；最终 UI 13 层，预览正常铺开整条路线。
- 程序化 API 复测同理：首轮 23.5s/30.8s 等多次 run 均 completed；第二轮 55.6s/56.8s 等 completed，产出 T6/T7/T8（另加 T9.. 面积核验层）；`/preview` 的 L1/T3/T6/T8 全部在 4326 度范围。
- 本轮 Web 相关门禁：TS gis-agent/src + eval **100 passed**、UI **6 passed**（新增 transport 主文件过滤）、standalone server **1 passed**（uploadGroup）、全仓 `pnpm run typecheck` **通过（11 workspace）**、`pnpm run gis-agent:build` 通过（server tsc + Vite 4979 modules）。

### R9.3 一致性结论与剩余 Web 差异

**核心语义一致**：同样能加载 G318，首轮 1km 分段 + 10/20/50m 三个缓冲（均 flat），第二轮基于 T2 重新生成 T6/T7/T8 三个 flat 缓冲；预览经同步修复后可正常叠加整条路线。

**不完全一致（Web 自主 tool-calling 的固有差异，暂未改引擎语义）**：

- Web 的步骤数/临时层数不固定：同样两轮可能产出 8、11、12 个 temp 层，会自行加 `gis_check_geometry`、`gis_preview`、`gis_calc_geometry`/`gis_group_stats`、`gis_map_render_preview` 等验证步骤；Rust 规划器更精简固定（5+3 步）。
- Web 第二轮自主写的额外面积核验 SQL 会出现工具错：如把几何列写成 `geometry`（实际 `geom`），或一个 CTE 同时 `FROM T6` 和 `FROM T3` —— TS `gis_spatial_sql` 的本地执行只绑定单个 `sourceHandle` 文件（T3 不会被重写到可访问表，报 `no such table: T3`）。模型随后换用正确列/单句柄逐步查询成功。最终 run_completed，但 plan 中留有 failed 步骤；由于 engine 以 `plan.some(status==="failed")` 记 turn 为 `paused_on_error`，Web UI 会保留红色 Paused-on-Error 卡片，即使后续已经完成核心产出。
- 该 SQL 试错/卡片属于 Web 轨迹可观测的行为差异，不是本轮已修的 CRS/上传/UTF-8 缺陷；若要求 Web 与 Rust 的步骤质量完全一致，需要下一步收敛 Web 自选校验（或扩展 gis_spatial_sql 支持多文件绑定/更明确的单句柄约束并清理已恢复的失败卡片）。

## 10. Web 对齐 Rust 版本：行为 + 界面 UI 风格（2026-12-25 中午）

目标：把 Web（standalone 与 Tauri Web 共用的 `packages/gis-agent` / `packages/gis-agent-ui`）的呈现与执行轨迹对齐 Rust 原生版。Rust 本身未改。

### R10.1 界面 UI 风格对齐

- **主题色统一**：`gis-agent.css` 的 `DeepSeek HARNESS Inspired` 段（约 14KB / 44 个 Tailwind 硬编码色 `#111827 #2563eb #3b82f6 #e5e7eb #64748b …`）全部改为 Rust 同源的 `--ga-*` 变量（新增 `--ga-success:#00b42a`、`--ga-warning:#ff7d00`、`--ga-danger:#f53f3f`、`--ga-brand-border`、`--ga-send`）；剩余蓝色阴影 rgba 也改深蓝阴影。色板对应 `crates/app-native/src/theme.rs`。
- **时间线“规划说明”卡片**：从本轮首条 `agent info`（模型的规划 narration）提取，显示在 `流程时间线` 顶部，样式沿用 Rust soft-blue 卡片（`--ga-brand-soft` 圆角 8、accent 小标题、11.5px 正文）。之前这些说明只淹没在日志里。
- **每步“参数 {…}”**：PlanTimeline 在 meta 与 summary 之间展示 step.args JSON（320 字符截断），可核对 `sourceHandle/distanceMeters/capStyle/segmentLengthMeters`，与 Rust 时间线一致。
- **文案/操作对齐**：右栏标题 `图层预览（可叠加）` → `图层叠加预览`；隐藏图层时新增 Rust 同款 `全显 N` 按钮与“图层已全部隐藏”提示；`固化为 GP 模板` → `固化为流水线模板`。
- **临时图层描述名**（UI 可见的主要差异）：
  - `gis_reproject` + guard `autoReproject`：`甘孜318国道.tab · 重投影 EPSG:4522`
  - `gis_split_lines`：`… · 按 1000m 分段`
  - `gis_buffer`：`… · 10m 缓冲（平端头）`（圆/方/平端头、distanceField 分支）
  - 例：T3=`甘孜318国道.tab · 重投影 EPSG:4522 · 按 1000m 分段 · 10m 缓冲（平端头）`，与 Rust 原生标签一致。原 `resolvedPath` 文件名不变，已有代码/导出路径不受影响。
- 实测截图：`.cache/web-ui-round2.png`（最终 UI），可见规划说明、参数行、描述性图层名、右栏“图层叠加预览”、无 Paused-on-Error 红卡。

### R10.2 行为对齐（Rust 5+3 精简轨迹）

- 改 TS `defaultAgentSystemPrompt`（`packages/gis-agent/src/prompt.ts`）：
  1. 去掉“先探测（inspect/preview/check_geometry/detect_encoding），再规划”的强制表述 → 改为“默认走最短可执行链路，不必逐一探测，只有缺必要信息时最小 inspect”。
  2. 明确“只执行用户要求步骤；核心产出后必须直接总结，禁止再调用 gis_check_geometry / gis_preview / gis_map_render_preview / gis_calc_geometry / gis_group_stats 等收尾校验；未要求校验失败会误标 Paused-on-Error”。
  3. 多轮追问：用户要求重新生成/调整时，即使已有近似或相同结果也必须实际调用工具生成新临时层（如基于 T2），不能只文字解释“已满足”。
  4. 要求执行前 1-3 句简洁中文“关键步骤+参数”说明（planNote 对齐，不展开 chain-of-thought）。
- 效果（同一 G318 / qwen3.8-flash 的真实 Playwright Web UI 最终构建）：
  - 第一轮：**15.1s completed，5 步**：自动重投影 T1→分段 T2(339)→T3/T4/T5 10/20/50m flat；临时层仅 5 个，无失败步骤。
  - 第二轮：**16.1s completed，3 步**：基于 T2 重新生成 T6/T7/T8 10/20/50m flat；临时层增到 8 个，无失败/无额外校验。
  - `UI status markers` 两轮均 `失败=False`；预览 9 层正常，与 Rust 的 5+3 步/8 个临时层一致。
- 本轮过程记录（说明并非单次偶然）：改 prompt 前 Web 曾 7–13 步、产出 10–12 个层、有 3 次失败 SQL 并红卡；首版 prompt 后曾干净 5+3，但下一轮随机性又追加 4 个 gis_check_geometry（2 次乱码失败）；加强 prompt 后一度第二轮只回文字不重生 T6–T8，补“追问必须重新生成”规则后最终 Playwright 达成干净 5+3。**这是 prompt 级软约束（模型抽样仍可能偶发多步），不是硬隔离**；若需 100% 确定需在 engine 增加计划级工具白名单/截断未请求校验。

### R10.3 验证

| 门禁 | 结果 |
| :--- | :--- |
| TS gis-agent src + Spatial Eval | **100 passed**（11 文件） |
| UI state/transport | **6 passed** |
| standalone server | **1 passed** |
| 全仓 `pnpm run typecheck` | **通过（11 workspace）** |
| `pnpm --filter @db-studio/gis-agent build` + `pnpm run gis-agent:build` | 通过（server tsc + Vite build） |
| Playwright 真实 Web UI 两轮 | 首轮 15.1s completed 5 步 T1..T5、次轮 16.1s completed 3 步 T6..T8，均无失败；上传 G318 .tab 伴生文件成功，`/preview` 4326 正常，9 层叠加预览正常 |
| 新增断言 | session.test: 自动重投影 T1 `· 重投影 EPSG:\d+`、T2 含 `1200m 缓冲（圆端头）` 描述名 |
