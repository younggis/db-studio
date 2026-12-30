# 测试资源与全量测试执行说明

本文件记录本机全量测试使用的数据库、矢量样本、模型配置与一键执行命令。**真实口令只保存在被 `.gitignore` 忽略的 `docker/.env`（与本机 `%APPDATA%\db-studio-next\connections.json` / `ai-settings.json`）**，不要提交到仓库。

## 1. 数据库真库（本地 Docker，均已启动）

所有连接均为 `127.0.0.1`，数据库名/用户/口令见 `docker/.env` 与本机用户目录 `%APPDATA%\db-studio-next\connections.json`。`docker/.env` 中的 `DBSTUDIO_PG_PASSWORD` 为用户提供的 PostGIS/PostgreSQL 口令，`OPENAI_*` 为 DashScope OpenAI 兼容配置。

| 引擎 | 容器 | 地址 | 库 / 用户 | 用途 |
|---|---|---|---|---|
| PostGIS | `db-studio-postgis-test` | `127.0.0.1:25432` | `dbstudio_test` / `dbstudio` | 推荐空间库，GIS 导入导出、MVT、空间索引、Spatial Harness 真库 |
| PostgreSQL（无 PostGIS） | `db-studio-postgres-test` | `127.0.0.1:25433` | `dbstudio_test` / `dbstudio` | 回退/无扩展验证 |
| pgvector | `db-studio-pgvector-test` | `127.0.0.1:25434` | `dbstudio_test` / `dbstudio` | 向量列检测、语义排序检索 |
| MySQL | `db-studio-mysql-test` | `127.0.0.1:23306` | `dbstudio_test` / `dbstudio` | 关系型/空间导入导出 |
| MariaDB | `db-studio-mariadb-test` | `127.0.0.1:23307` | `dbstudio_test` / `dbstudio` | MySQL 系兼容 |
| SQL Server | `db-studio-sqlserver-test` | `127.0.0.1:21433` | `master` / `sa` | TDS / geometry 读写 |
| Oracle | `db-studio-oracle-test` | `127.0.0.1:21521` | `FREEPDB1` / `system` | Oracle Thin / WKB / LOB |
| MongoDB | `db-studio-mongodb-test` | `127.0.0.1:27018` | `dbstudio_test` / `dbstudio` | 文档、Aggregate、GeoJSON、2dsphere |
| Redis | `db-studio-redis-test` | `127.0.0.1:26379` | `db0` / 密码见 `.env` | RESP2、键浏览、命令风险 |
| ClickHouse | `db-studio-clickhouse-test` | `127.0.0.1:28123` | `default` / `default` | HTTP 驱动 |
| Elasticsearch | `db-studio-elasticsearch-test` | `127.0.0.1:29200` | — | REST DSL / Geo |
| Trino | `db-studio-trino-test` | `127.0.0.1:28080` | `tiny` / `db-studio` | HTTP 联邦查询 |
| Neo4j | `db-studio-neo4j-test` | `127.0.0.1:27687`（HTTP）/ `27688`（Bolt） | `neo4j` | Cypher、图谱视图、空间连线 |
| Qdrant | `db-studio-qdrant-test` | `127.0.0.1:26333` | — | 向量集合、Geo Payload |
| Milvus | `db-studio-milvus-*` | `127.0.0.1:19530` / `19091` | — | 向量集合、维度解析 |
| TDengine | `db-studio-tdengine-test` | `127.0.0.1:26041`（REST）/ `26030` | — | 时序目录、时间范围 |
| 远程运维 | `dbstudio-test-openssh` / `dbstudio-test-ftp` | `127.0.0.1:2222` / `2121`（被动端口 `21000-21010`） | 见 `docker/remote-test-compose.yml` | `remote-core` SSH/SFTP/FTP E2E |
| 附加 PostGIS | `shanxi-postgis` | `127.0.0.1:55433` | 本机数据 | 额外空间回归 |

OceanBase CE（6 GiB）与 Oracle Free（6 GiB）内存互斥，单独用 `-IncludeOceanBase` 运行；Greenplum 无官方单节点镜像、InfluxDB 暂缓、自定义 Embedding 依赖用户配置。

## 2. 矢量 / 栅格 / JSON 样本

- `F:\temp\G318-雅江-理塘段\甘孜318国道.tab` — Spatial Harness G318 真实对话与分段/缓冲/投影基准
- `F:\temp\四川网格图层\四川网格图层.TAB` — MapInfo TAB 编码/几何提升/自动 CRS 回归
- `F:\tmp\log.20261216\query.json`、`query_city.json`、`responsiblefield_bak.geojson` — 真实业务 JSON/GeoJSON 样本
- `F:\temp\city_0125.shp`、`F:\temp\city_level.geojson`、`F:\temp\output.geojson`、`F:\temp\output.tiff`、`F:\temp\grid.tab`、`F:\temp\rail_way_*.shp`、`F:\temp\mingshan.shp` 等 — `F:\temp`、`F:\Geodata` 下可用样本（GDAL 大文件、GeoTIFF 配准、编码诊断）
- 仓库夹具：`tests/fixtures/`（含 `engine-contract.json`、`gis-edit/*`）

## 3. 大模型配置

本机 `docker/.env` 与 `%APPDATA%\db-studio-next\ai-settings.json` 已配置 DashScope OpenAI 兼容模式：

- `OPENAI_BASE_URL=https://dashscope.aliyuncs.com/compatible-mode/v1`
- `OPENAI_MODEL=qwen3.8-flash`（`ai-settings.json` 中另有 `qwen3.6-flash` 的 Chat 模型配置）
- `OPENAI_API_KEY` 仅存于本地 `.env` / `ai-settings.json`，读取时注入进程环境，用于 `spatial_harness_model_live`、`model_plan_live`、`ai-core probes_live` 与 `ai-*` 集成脚本。

## 4. 全量测试（每次运行覆盖全部门禁）

```powershell
# 一键加载 docker/.env + 启动真库 + 运行 web/rust/集成/Spatial Harness/Win2012 全部门禁
powershell -ExecutionPolicy Bypass -File scripts\run-full-tests.ps1

# 单独运行 OceanBase 真库（会暂停 Oracle 释放内存）
powershell -ExecutionPolicy Bypass -File scripts\run-full-tests.ps1 -IncludeOceanBase

# 只重跑某一类（跳过构建以加速）
powershell -ExecutionPolicy Bypass -File scripts\run-full-tests.ps1 -Quick
```

全量门禁清单：

1. `pnpm run typecheck`、`pnpm run build`
2. `DBSTUDIO_LIVE_TESTS=1 pnpm --recursive --sort --if-present --no-bail run test`（11 个 workspace 单元与 live 测试）
3. `node tests/integration/run-all.mjs`（`package.json` 中全部 `test:integration:*` 脚本，86 项）
4. `pnpm vitest run --pool=threads tests/spatial-harness-eval/runner.test.ts` 与 `catalog-v1.test.ts`
5. `pnpm --filter @db-studio/gis-agent-ui test`、`node scripts/generate-harness-protocol.mjs --check`
6. `cargo check --manifest-path crates/Cargo.toml --workspace`（含 `app-native`、`harness-core`、`harness-runtime`、`spatial-harness-standalone`）
7. Rust 全量单测（`--workspace`）+ 全部 `#[ignore]` 真库/真模型/远程 E2E 门禁（`db-core` 的 `live_docker`、`live_new_engines`、`multi_engine_live`、`commercial_parity_live`、`h_live`、`b16_live`、`mongo_live`、`p0_live`、`redis_live`、`harness_read`；`gis-core`、`map-export`、`gis-agent`、`netdiag`、`ai-core`、`remote-core::docker_e2e`）
8. Win2012 R2 PE 兼容门禁 `node scripts/check-win2012-compat.mjs packages/gis/native/gis-native.win32-x64.node`（构建产物存在时）

每次运行结果写入 `.cache/full-test-report-<时间戳>.json`（被 gitignore），含每个门禁的退出码、耗时与输出摘要。

## 4.1 已知环境限制（非产品缺陷）

- **DashScope 模型集成脚本**：当本机 DNS 将 `dashscope.aliyuncs.com` 解析到 `198.18.0.79`（RFC 2544 保留段）时，`packages/ai/src/provider.ts` 的 SSRF 护栏会拒绝请求；DNS 恢复到公网地址后，绝大多数 `ai-*` 集成脚本可通过（偶发「模型请求超时」为网络抖动，单独重跑即通过）。不要为了刷绿而放宽 SSRF 护栏。
- **Docker Desktop**：真库门禁依赖 Docker 守护进程运行；若守护进程停止，需先启动 Docker Desktop 再执行全量脚本（脚本会自动 `docker compose up -d`）。
- **DM8 / openGauss / OceanBase**：`dm8_live_dpi_round_trip`、`commercial_parity_explain_and_monitor_live` 中的 DM8 段需要 `dmdpi.dll` 与 DM8 服务（`DM8_CLIENT_PATH`）；`opengauss_live_test` 需要真实 openGauss 容器（当前 `:25434` 是 pgvector）；OceanBase 与 Oracle 内存互斥，用 `-IncludeOceanBase` 单独执行。
- **GDAL/PROJ**：`DBSTUDIO_GDAL_BIN` / `DBSTUDIO_GDAL_RUNTIME_ROOT` 指向 `apps/desktop/resources/gdal{,/bin}`，`PROJ_DATA` / `PROJ_LIB` 指向 `apps/desktop/resources/gdal/proj`（含 `proj.db`），由全量脚本自动设置；`packages/gis/native/gis-native.win32-x64.node` 由 `build:gis-native` 自动生成（Win2012 PE 门禁同时通过）。
- **本机矢量语料中的损坏源**：`F:\temp` 下 3 个 `.dat` 坐标块损坏的 TAB、1 个不可逆乱码 TAB 与 1 个 DBF 编码声明与内容冲突的 SHP 由 `local-gis-roundtrip-batch.mjs` 显式记为 `skipped.corruptSource`；`gis-utf8-tail-repair` 缺失的可选 `bonc_small_grid_outline.shp` 记为 `skipped`，可通过 `DBSTUDIO_GIS_UTF8_CITY_SOURCE` / `DBSTUDIO_GIS_UTF8_BONC_SOURCE` 指定替代样本。

## 5. 与功能清单的对应关系

`docs/parity-audit/feature-inventory.md` 是双端统一的功能基准（A–U 共 288 条）。每轮全量测试应以该清单为准核对覆盖情况，新增功能必须同步登记并补充对应用例；清单 Q 节记录已知双端差异与待补齐项，避免“看似全绿、实际未测”。
