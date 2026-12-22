# DB Studio 2026-12-22 多引擎扩展与 GIS AI 增量测试报告

- 日期：2026-12-22
- 范围：`web` 版（Tauri + React + Node sidecar，modern / legacy 双通道）与 `rust` 版（纯 Rust `app-native`）双端对齐验证
- 基线：`docs/parity-audit/feature-inventory.md`（本次更新 K16/L14 为 58 工具双端对齐）
- 历史基线报告 `docs/parity-audit/test-report.md` 未覆盖
- 证据目录：`.cache/verify-20261222/`

## 1. 结论摘要

| 领域 | 影响标记 | 结果 | 关键证据 |
| :--- | :---: | :---: | :--- |
| 多引擎新增（ClickHouse / Trino / Elasticsearch / DM8 / Kingbase / openGauss / Doris / StarRocks / TiDB） | `[web+rust]` | **PASS** | Rust 实库 6/6 通过；Web 打包 sidecar 实时 PostgreSQL smoke 双通道通过 |
| 商业等价能力（EXPLAIN、会话/任务监控、手动事务、ER 逆向） | `[web+rust]` | **PASS** | Rust 实库 1/1；PG/MySQL/CH/DM8/Trino/ES 均通过 |
| GIS AI 58 工具双端对齐 | `[web+rust]` | **PASS** | Web registry 58 unique；Rust 58 unique；新增 4 工具双端均有执行路径与单测 |
| 几何指标自动补算 / 过滤自动 area、length | `[web+rust]` | **PASS** | `gis_attribute_filter` 自动补算并筛出 1/2 面；真实模型 22 要素面积 494588.20 km² |
| 全量几何指标流式统计（突破 50k 上限） | `[rust-only]`（Web 走完整 SQLite/GDAL 管线） | **PASS** | 60,000 点回归测试通过 |
| 临时/产出图层自动预览、增量加载、错误显示、64 MiB 缩略图上限 | `[rust-only]`（Web 行为对齐基线） | **PASS** | Rust 实机截图 T1 自动叠加预览；`app-native` 54/54 |
| 样例数据导入 PostGIS 25432 与 PostgreSQL 25433 | `[web+rust]` | **PASS** | 820 / 3752 / 3752，SRID 4326；PG 无 PostGIS 使用 `bytea` |
| Rust 原生包打包与运行 | `[rust-only]` | **PASS**（存在 Win2012 PE 门禁既有限制） | `release-native/db-studio-next-0.1.0-win64.zip` 启动、58 工具目录、手动运行 T1 成功 |
| Web modern / legacy 打包与运行 | `[web-only]` | **PASS** | 修复 modern 包混入 legacy sidecar 文件问题后重新构建；双通道启动、108 通道 / 47 检查实时 smoke 通过 |
| Win2012R2 PE 导入门禁（`ProcessPrng`） | `[shared]` | **已知限制** | `gis-native.node` 通过；Rust 1.100 std 使主 exe 导入 `bcryptprimitives.dll!ProcessPrng` |

实测范围内新增功能无未关闭失败项；保留 1 项工具链级既有兼容限制（见第 7 节）。

## 2. 提交范围

最近一日提交：

| 提交 | 内容 |
| :--- | :--- |
| `c17e6ec` | 多引擎扩展、商业化等价能力、双端对齐（118 files / ~12k lines） |
| `2704f70` | GIS AI 布局/异步大文件/数据库导入对齐，补齐 58 矢量工具 |
| `f97ec59` | `gis_attribute_filter` 引用 area/length 时自动计算几何指标 |
| `e4751ff` | 临时/产出图层自动预览，匹配 Web `previewHandleKey` |
| `67a3576` | 全量指标流式统计（取消 50k 上限）+ 临时预览图层增量加载 |
| `f252e35` | GIS AI 预览加载错误显式上报 + 缩略图上限提升至 64 MiB |

## 3. 测试环境

- OS：Windows（当前会话）；Node `v26.13.0`、pnpm `10.33.0`、Rust/Cargo `1.100.0`
- WebView2：modern 实测 `Chrome/159.0.0.0 Edg/159.0.0.0`；legacy 固定运行时实测 `Chrome/109.0.0.0 Edg/109.1518.78`，Node `18.20.8`
- 容器：PostGIS `127.0.0.1:25432`、PostgreSQL `127.0.0.1:25433`、openGauss `25434`、ClickHouse `28123`、Elasticsearch `29200`、Trino `28080`、MySQL `23306`、MariaDB `23307`、MongoDB `27018`，Docker Desktop 全部运行中
- 大模型：DashScope OpenAI 兼容模式 `qwen3.8-flash`
- GDAL fixture：`apps/desktop/resources/gdal/bin`（含 SpatiaLite / GEOS；Web 新工具基于 SpatiaLite SQL 实现）

## 4. 样例数据导入验证

源文件转为 WGS84 GeoJSON 后，经 Web CLI `gis import` 导入；输出目录 `.cache/verify-20261222/sample-data/{points,lines,polygons}.geojson`。

查询验证日志：`.cache/verify-20261222/db-sample-verify.log`

### PostGIS（127.0.0.1:25432）

- `sample_points / sample_lines / sample_polygons`：`820 / 3752 / 3752`
- `verify20261222_postgis_points / lines / polygons`：`820 / 3752 / 3752`
- `geometry_columns`：三表均为 `GEOMETRY`、`SRID=4326`
- 断言查询：points `820/820`、`ST_SRID=4326`、`ST_Point`；lines `3752/3752`、`4326`、`ST_LineString`；polygons `3752/3752`、`4326`、`ST_Polygon`，空几何为 0

### PostgreSQL 无 PostGIS（127.0.0.1:25433）

- `sample_points / sample_lines / sample_polygons`：`820 / 3752 / 3752`
- `verify20261222_postgres_points / lines / polygons`：`820 / 3752 / 3752`
- 列结构：`ogc_fid:integer, wkb_geometry:bytea, ...`；`pg_extension` 中无 `postgis`，验证回退路径正常
- 导入 CLI 日志：`.cache/verify-20261222/import-log.txt`（每表 `successfulFeatures` 与要素数一致、`failedFeatures=0`）

## 5. 多引擎与商业等价能力

### 5.1 Rust 实库多引擎测试

命令：`cargo test --manifest-path crates/Cargo.toml -p db-core --test multi_engine_live -- --nocapture`
日志：`.cache/verify-20261222/db-multi-engine-live.log`，结果 **6 passed / 0 failed**：

- ClickHouse：`ClickHouse 24.8.14.39`，round-trip + bulk insert 通过
- Trino：`Trino 455`，round-trip + has_more / cancel 通过
- Elasticsearch：`Elasticsearch 8.15.3 (docker-cluster)`，round-trip + bulk index 通过
- DM8：`DM Database Server 64 V8`，加载 `dmdpi.dll` DPI 全链路 round-trip，含 UTF-8 中文
- openGauss：`openGauss 5.0.0`，schema / CRUD 通过
- 协议兼容：KingbaseES (`人大金仓`)、openGauss/GaussDB 经 PostgreSQL 协议通过；Doris、StarRocks、TiDB 经 MySQL 协议通过

### 5.2 商业等价能力实库测试

命令：`cargo test --manifest-path crates/Cargo.toml -p db-core --test commercial_parity_live -- --nocapture`
日志：`.cache/verify-20261222/db-commercial-parity-live.log`，结果 **1 passed / 0 failed**：

- EXPLAIN：PostgreSQL、MySQL、ClickHouse、DM8、Trino、Elasticsearch 均返回有效执行计划/翻译结果
- 会话/任务监控：PG `sessions=5`、MySQL `1`、CH `1`、DM8 `sessions=2`、Trino `15`、ES `tasks=4`
- 手动事务：PG `isolation / rollback / commit` 通过
- ER 逆向：PG `42 tables, 1 relations`

### 5.3 Web 打包 sidecar 实库 smoke

对实际打进包的 bundle 执行 `DBSTUDIO_TEST_POSTGRES_SCOPE=1 node tests/integration/tauri-sidecar-ipc-smoke.mjs`：

- modern bundle（Node 26）：`.cache/verify-20261222/sidecar-smoke-modern-pg.log` → `ok=true, channelCount=108, checks=47`，退出码 0
- legacy bundle + 包内 Node 18.20.8：`.cache/verify-20261222/sidecar-smoke-legacy-pg.log` → `ok=true, channelCount=108, checks=47`，退出码 0
- 实时断言包含：PostgreSQL 数据库切换 scope、`generate_series(1,1200)` 流式有界预览（1000 行，omittedCells/omittedRows 正确）、NDJSON 导出 1200 行且 20,000 字符字段不被截断、BI 图表在库内聚合 1200 行不返回冗余列

## 6. GIS AI 增量能力

### 6.1 58 工具双端对齐

- 原状：`2704f70` 仅在 Rust 侧补齐 `gis_delaunay_triangulation`、`gis_polygons_to_lines`、`gis_lines_to_polygons`、`gis_minimum_bounding_box`；Web registry 为 54。
- 本次补齐（`[web+rust]`）：
  - Web：`packages/gis/src/analysis/sql.ts` 新增 4 个 SpatiaLite SQL 构造器；`packages/gis/src/analysis/service.ts` 新增 `delaunayTriangulation / polygonsToLines / linesToPolygons / minimumBoundingBox`；`packages/gis-agent/src/tools/descriptors-vector-advanced.ts` 注册 4 个 L2 工具；`analysis.test.ts`、`tools.test.ts`、`engine.test.ts` 补充断言与端到端执行。
  - Rust：`crates/app-native/src/main.rs` 将 Window 菜单、GIS AI 面板副标题、工具目录按钮、搜索提示中的 `54 工具` 全部更新为 `58 工具`；`crates/gis-agent/src/lib.rs` 的 `run_single_tool` 为 4 个新工具及其他输出型工具正确预留临时输出句柄（修复工具目录手动运行返回“缺少输出句柄”）。
  - 文档：`docs/parity-audit/feature-inventory.md` K16/L14 更新为 58 工具 `[web+rust]`。
- 回归测试：`crates/gis-agent/tests/recent_features_live.rs` 新增 `manual_catalog_run_reserves_outputs_for_new_vector_tools`，4 个新工具经 `run_single_tool` 均可预留输出并执行完成。
- 测试结果：
  - `packages/gis`：10 files / **163 passed**（`.cache/verify-20261222/gis-tests-58.log`）
  - `packages/gis-agent`：8 files / **67 passed**（`.cache/verify-20261222/gis-agent-tests-58.log`）
  - Rust `gis-agent`：单元 13 + 真实模型 1 + 回归 4 = **18 passed**（`.cache/verify-20261222/gis-agent-all-tests.log`）
  - Web 工具注册实测：`createGisToolRegistry().tools` 返回 **58 unique**，包含 4 个新工具

### 6.2 几何指标自动补算与流式统计

- 过滤自动补算：`attribute_filter_auto_computes_area_metrics` 使用 `where="area" > 5000000`，自动生成全量指标后筛出 1/2 面（小面被过滤），summary 带“自动补算”。（`crates/gis-agent/tests/recent_features_live.rs`）
- 全量 60k 点：`full_dataset_metrics_stream_beyond_50k_features` 生成 60,000 点 GeoJSON，`gis_calc_geometry` 统计返回 `60000`，不再受 50k 上限限制。（同上）
- 真实模型 live：`cargo test -p gis-agent --test model_plan_live -- --nocapture`（`.cache/verify-20261222/model-plan-live.log`）通过；`qwen3.8-flash` 对 `F:\temp\city_0125.shp`（22 要素）生成 3 步计划：`gis_check_geometry` → `gis_buffer` → `gis_calc_geometry`，全部执行完成，输出 T1，统计 `总面积 494588.20 km²（全量 22 个要素）`。
- 测试后 `ai-settings.json` 已从 `.cache/verify-20261222/ai-settings.backup.json` 恢复（保留 BOM）。

### 6.3 临时图层自动预览、增量加载与错误上报

- Rust `app-native` 54/54 通过（`.cache/verify-20261222/cargo-app-native.log`），覆盖预览采样/限额/自动预览等逻辑。
- 实机验证（Rust release 包）：Window → `GIS AI (58 工具)` → `加载示例` 载入 L1 示例行政区（3 面）/ L2 示例路网（4 线）→ 展开 `58 工具` → 搜索 `gis_minimum` → 运行 `gis_minimum_bounding_box`：
  - 时间线显示 `gis_minimum_bounding_box` 成功，生成 `T1（3 个矩形）`
  - 产出区出现 T1 临时图层，工作集由 2 变 3，地图叠加预览自动增加绿色第三个矩形，日志控制台记录成功
  - 截图：`.cache/verify-20261222/screenshot-rust-native-tool-run.png`（修复前同操作失败为“缺少输出句柄”，修复后通过）
- 预览加载错误显式上报与 64 MiB 缩略图上限：代码位于 `crates/app-native` 与 `packages/gis/src/index.ts`（`executeFile` maxBytes 64 MiB），由 `cargo test -p app-native` 54/54 与 Web 测试套件覆盖。

### 6.4 双端预览阈值保持差异化

- `web` 预览上限（`packages/gis/src/preview.ts`）与 `rust` 对齐分类：`Point 100,000 / MultiPoint 50,000 / LineString 40,000 / Polygon 10,000 / 混合或未知 10,000`；`crates/app-native/src/spatial_preview.rs` 已按同一分类型阈值实现并在测试中验证。
- 其他 Web 限制保持保守默认：普通预览 `1,000 行 / 16 MiB`，大结果集走导出；Rust 侧继续允许更高预览/缓存额度，语义一致、阈值按端配置。

## 7. 打包与可执行文件运行验证

### 7.1 构建前修复的问题

1. **Web modern 包混入 legacy sidecar 文件（严重，已修复）**
   - 现象：modern portable 解压启动后立即退出并打印 `服务进程响应通道已断开。`
   - 根因：`tauri build` 将资源复制到 `src-tauri/target/release/sidecar` 时不会删除上一通道遗留文件；legacy 的 `node.exe`（Node 18）与 `better-sqlite3` 残留进 modern 包。modern 启动时优先选用包内 `node.exe`（Node 18）运行面向 Node 22 的 modern bundle，因 `node:sqlite` 不存在而 sidecar 崩溃。
   - 修复：`scripts/package-tauri.mjs` 在 `tauri build` 前清理 `src-tauri/target/release/sidecar`，并在构建后校验通道标记（modern 不得含 `node.exe`/`better-sqlite3`，legacy 必须含两者）。
   - 结果：modern portable 从 `85.5 MiB` 降至 `55.6 MiB`，启动成功。
2. **Rust GIS AI 手动目录运行新工具失败（已修复）**
   - 现象：从 `58 工具` 目录运行 `gis_minimum_bounding_box` 报 `缺少输出句柄`。
   - 根因：`AgentSession::run_single_tool` 的临时输出预留白名单未包含 4 个新工具及部分旧输出型工具。
   - 修复：补齐白名单并新增回归测试；实机重跑成功生成 T1。
3. **Rust GIS AI 文案仍为 54 工具（已修复）**
   - 修复 4 处 UI 文案为 `58`，实机菜单/面板/搜索提示均已显示 58。

### 7.2 Rust 原生版

- 构建：`cargo build --manifest-path crates/Cargo.toml --release -p app-native` 通过（46–53s 增量，日志 `.cache/verify-20261222/rust-release-rebuild.log`）
- 发布配置保持：`crates/Cargo.toml` 中 `[profile.release] lto = false`、`[profile.release.build-override] strip = "none"` 未改
- 产物：
  - `crates/target/release/db-studio-next.exe` = `40,128,512 bytes`，SHA-256 `03A196EDF2155DDA6A94561C227F2CCD35E4F5B76CC0A2F706377DFA2A42CFFD`
  - `release-native/db-studio-next-0.1.0-win64/db-studio-next.exe` 同 SHA-256
  - `release-native/db-studio-next-0.1.0-win64.zip` = `63,678,380 bytes`，SHA-256 `2E5DC2AB2C723DB424C25B90054F11410CB55EB758068EFF830CF38A5809909E`
- 启动与实机验证：解压 zip 到 `.cache/verify-20261222/run/rust/` 启动，窗口标题 `DB Studio`，进程响应正常（PID 28428）；完成前述 58 工具面板、示例加载、T1 手动运行与自动预览验证。
- 截图：
  - `.cache/verify-20261222/screenshot-rust-native-home.png`
  - `.cache/verify-20261222/screenshot-rust-native-window-menu.png`（可见 `GIS AI (58 工具)`）
  - `.cache/verify-20261222/screenshot-rust-native-gis-ai.png`（58 个可控空间工具 / 58 工具按钮）
  - `.cache/verify-20261222/screenshot-rust-native-gis-example.png`（加载 L1/L2 示例 + 地图叠加预览）
  - `.cache/verify-20261222/screenshot-rust-native-tool-run.png`（运行新工具 T1 + 自动预览 + 日志）

### 7.3 Web 版 modern / legacy

- 打包命令：`pnpm run package:modern -- --no-bump --with-portable`、`pnpm run package:legacy -- --no-bump --with-portable`（版本保持 `0.1.57`）
- `release-tauri/modern/`（修复后重建，日志 `.cache/verify-20261222/web-modern-package.log`）：
  - `DB-Studio-0.1.57-modern-x64-setup.exe` 58,208,444 bytes，SHA-256 `744ee9465bdab967217c9eeb07fe2b8ed52d71e62bfa8e0e6febf55be4639d3a`
  - `DB-Studio-0.1.57-modern-x64-portable.zip` 58,327,518 bytes，SHA-256 `12639377bcf4bba429d053b1605988f8ae36d872e5d15f09c54502d38fd8fc2d`
- `release-tauri/legacy/`（日志 `.cache/verify-20261222/web-legacy-package.log`；内容验证包含 Node 18.20.8 + better-sqlite3 + WebView2 109）：
  - `DB-Studio-0.1.57-legacy-x64-setup.exe` 184,725,027 bytes，SHA-256 `d103143e0c89259302257b548613132d616943a0dc79faff94447eac361db69a`
  - `DB-Studio-0.1.57-legacy-x64-portable.zip` 293,097,168 bytes，SHA-256 `68628b80c10371b7ac8bcd9f9736c6f59dadec68f28f3ded261b228af13a5812`
- 运行验证（解压 portable zip 后直接运行 exe，进程状态见 `.cache/verify-20261222/packaged-run-status.log`）：
  - modern PID 39940，窗口 `DB Studio`，响应正常；CDP 截图 `.cache/verify-20261222/screenshot-web-modern-home.png`；点击 PostGIS 连接后状态变为 `dbstudio_test`，执行查询出现 `SELECT · 1 行` 成功 Toast（`.cache/verify-20261222/screenshot-web-modern-query.png`）
  - legacy PID 21192，窗口 `DB Studio`，响应正常；WebView UA 为 `Chrome/109.0.0.0 Edg/109.1518.78`；截图 `.cache/verify-20261222/screenshot-web-legacy-home.png`
  - 双通道打包 sidecar 实时 PG smoke 均通过：`ok=true / 108 channels / 47 checks`（见 5.3）
  - 桌面多窗口实机截图：`.cache/verify-20261222/screenshot-web-legacy-desktop.png`

## 8. 全量自动化回归

| 套件 | 结果 | 日志 |
| :--- | :--- | :--- |
| Web typecheck | 通过（exit 0） | `.cache/verify-20261222/web-typecheck.log` |
| Web build | 通过（exit 0） | `.cache/verify-20261222/web-build.log` |
| Web 全量 `pnpm run test` | shared 91、gis 163、ai 119、database 118、gis-agent 67、gis-agent-ui 5、core 93、desktop 102、cli 32 passed / 6 skipped、standalone 1、tauri-sidecar smoke 108 channels / 47 checks 全部通过 | `.cache/verify-20261222/web-test.log` |
| Rust `cargo test -p gis-agent` | 13 unit + 1 model live + 4 recent = 18 passed | `.cache/verify-20261222/gis-agent-all-tests.log` |
| Rust `cargo test -p app-native` | 54 passed | `.cache/verify-20261222/cargo-app-native.log` |
| Rust 核心 crate lib | ai-core 3、db-core 28、gis-agent 13、gis-core 8、storage-core 6 = 58 passed | `.cache/verify-20261222/cargo-unit-all.log` |
| Rust db-core 实库 | multi_engine_live 6 passed；commercial_parity_live 1 passed | 见 5.1 / 5.2 |
| gis-native 构建与 smoke | Node 26 与 Node 18 双运行时 smoke 通过；PE 门禁 OK | `.cache/verify-20261222/build-gis-native.log` |
| `git diff --check` | 通过（仅 LF/CRLF 提示，exit 0） | 本次执行 |

## 9. 本次未提交修复与文件清单

- Web 58 工具补齐：`packages/gis/src/analysis/{sql.ts,service.ts,analysis.test.ts}`、`packages/gis-agent/src/tools/descriptors-vector-advanced.ts`、`packages/gis-agent/src/{engine.test.ts,tools.test.ts}`（含构建产物 `packages/gis/dist`、`packages/gis-agent/dist` 更新）
- Rust 58 工具与手动运行修复：`crates/app-native/src/main.rs`、`crates/gis-agent/src/lib.rs`、`crates/gis-agent/tests/recent_features_live.rs`
- 打包守卫：`scripts/package-tauri.mjs`
- 其他本轮/前序未提交修复：`crates/gis-core/src/{gdal_ffi.rs,spatial_ops.rs}`、`crates/app-native/src/spatial_preview.rs`、`tests/integration/tauri-sidecar-ipc-smoke.mjs`
- 文档：`docs/parity-audit/feature-inventory.md`、本报告

## 10. 已知限制与待确认事项

1. **Win2012R2 PE 门禁（既有工具链限制，未在本次修改）**
   - `.cache/verify-20261222/win2012-pe-gate.log`：`gis-native.win32-x64.node` 通过（subsystem 6.0，DLL 导入满足 Win2012R2）；`db-studio-next.exe` 与 `db-studio-desktop.exe` 均因导入 `bcryptprimitives.dll!ProcessPrng` 失败。
   - 归因：Rust 1.100.0 标准库 `HashMap` 随机源引入 Win10+ API；最小 `HashMap` 程序同样复现，非本次新功能代码引入；`lto = false` 与 `strip = "none"` 按规范保持未改。
   - 影响评估：`docs/dual-edition-maintenance.md` 中 Win2012R2 通道主要面向 Web legacy（WebView2 109 + Node 18）；Web legacy 运行与 sidecar smoke 在本机已通过。若要求主 exe 本体也通过 Win2012R2 内核，需升级/回退 Rust 工具链或由团队评估替换随机源，不在本次业务修复范围。
2. **Web legacy 包与打包守卫**：现代通道包在修复 staging 泄漏后重新构建；legacy 包构建于守卫补丁前，但已通过包内容检查（Node 18.20.8 + better-sqlite3）、启动验证与实时 PG smoke。后续按当前 `package-tauri.mjs` 重新打包 legacy 会自动执行清理与通道断言。
3. **旧基线报告**：`docs/parity-audit/test-report.md` 为 2026-12-21 历史基线，未覆盖；本报告单独记录 2026-12-22 增量验证。

## 11. 证据索引

- 自动化日志：`.cache/verify-20261222/{web-typecheck,web-build,web-test,gis-tests-58,gis-agent-tests-58,gis-agent-all-tests,cargo-app-native,cargo-unit-all,db-multi-engine-live,db-commercial-parity-live,model-plan-live,sidecar-smoke-modern-pg,sidecar-smoke-legacy-pg,win2012-pe-gate,db-sample-verify,import-log}.log|txt`
- 打包日志：`.cache/verify-20261222/{web-modern-package,web-legacy-package,rust-release-rebuild,build-gis-native}.log`
- 运行状态：`.cache/verify-20261222/packaged-run-status.log`
- 截图：
  - Rust：`screenshot-rust-native-home.png`、`screenshot-rust-native-window-menu.png`、`screenshot-rust-native-gis-ai.png`、`screenshot-rust-native-gis-example.png`、`screenshot-rust-native-tool-run.png`（均在 `.cache/verify-20261222/`）
  - Web：`screenshot-web-modern-home.png`、`screenshot-web-modern-connected.png`、`screenshot-web-modern-query.png`、`screenshot-web-legacy-home.png`、`screenshot-web-legacy-desktop.png`（均在 `.cache/verify-20261222/`）
