# 新引擎与图谱视图双端验收报告（2026-12-25）

基线 `7e841af`，工作分支 `codex/next-feature`。目标依据：`docs/engine-contract.md`、`tests/fixtures/engine-contract.json`、原始任务说明（Phase 1–4 顺序推进、双端对齐、禁止占位实现、逐阶段验证）。

## 一、交付范围与双端标注

| 阶段 | 范围 | 标注 | 实现摘要 |
|---|---|---|---|
| Phase 1 | OceanBase / Greenplum / TDengine | `[web+rust]` | MySQL 租户、PG 分布策略、TDengine REST 时序目录与时间范围（已在 `dbddffb` 前序交付，本次保持契约一致） |
| Phase 1 | InfluxDB | `[web+rust]` 暂缓 | 选择器隐藏；通用半开时间区间接口已预留，登记于 `feature-inventory.md` |
| Phase 2 | PostgreSQL pgvector | `[web+rust]` | 向量列识别、折叠/复制、配置模型 Embedding 的语义检索（前序交付，本次补齐共享图/向量 dist 发布） |
| Phase 3 | Qdrant / Milvus | `[web+rust]` | Web：REST 集合目录、字段/维度/距离/索引、JSON DSL 查询、语义直搜与 Geo Payload 地图投影；Rust：统一 `collections.rs` + `rest.rs` 双引擎实现、集合树、向量检索与 Geo 投影 |
| Phase 4 | Neo4j | `[web+rust]` | HTTP Transactional Cypher、Basic 认证与数据库选择、Labels/Relationship Types/Property Keys/Indexes/Constraints 目录、Cypher 高亮/补全/格式化、危险语句门控 |
| Phase 4 | 结果图谱视图 | `[web+rust]` | `QueryResult.graph?`（保留 columns+rows 与导出语义）；双端共享字符串 ID 去重、悬空边过滤、上限截断；Web 200 节点、Rust 500 节点；LOD 标签、属性查看、双击一度邻居展开；Rust 后台线程 Barnes-Hut 四叉树布局、网格拾取、复用 `gpu_map` 渲染 |
| Phase 4 | GIS 空间连线 | `[web+rust]` | 从节点 `lat/lon`、`latitude/longitude`、GeoJSON Point、WKT POINT 提取 WGS84 点与有向边，在地图/空间连线视图渲染 |

## 二、提交序列

| Commit | 内容 |
|---|---|
| `1e5981f` | `feat(shared): register neo4j and milvus contracts with graph kernel` — 25 引擎枚举/能力/端口、`QueryResult.graph`、双端归一化与空间边函数、共享契约夹具 |
| `1eb0b37` | `feat(rust): complete Qdrant and Milvus REST catalogs` — Rust 双向量引擎 REST 驱动与 app-native 接入 |
| `b9dc1aa` | `feat(web): integrate Neo4j Cypher, graph view and spatial edges` — Web Neo4j 驱动、对象树、Cypher 编辑器、图谱视图与空间连线 |
| `98add5c` | `feat(rust): add Neo4j Cypher driver and GPU graph view` — Rust Neo4j 驱动、GPU 图谱视图与连接表单 |
| `a210333` | `build(web): refresh tracked distributions for phase 3-4` — 同步仓库跟踪的构建产物 |
| `1fd68c2` | `test: add live Docker acceptance for new engines and fix Milvus dimension parsing` — 真库容器、Web/Rust 真库测试与 Milvus 维度解析修复 |
| `545983c` | `docs(shared): record live Docker acceptance results` |
| `6172294` | `test: add OceanBase live acceptance and stabilize Milvus load wait` — OceanBase 真库覆盖与 Milvus 加载等待 |

## 三、验证命令与结果

### 最终验收结论（本地 Docker 真库全部启动）

以 `docs/parity-audit/live-acceptance-report-2026-12-25.md` 为准；一键复验：`powershell -ExecutionPolicy Bypass -File docker\run-live-acceptance.ps1 -IncludeOceanBase`。

- Web：`pnpm run typecheck`、`pnpm run build` 通过；`DBSTUDIO_LIVE_TESTS=1` 全量 **946 passed、7 skipped、0 failed**。
- Rust：`app-native` check 通过；`db-core --lib` 57 passed、`storage-core` 6 + 契约 1 passed、`live_docker --ignored` 1 passed（8 个基础引擎）、`live_new_engines --ignored` 4 passed、`app-native --bin` 75 passed、0 failed。
- OceanBase 真库（与 Oracle 内存互斥）单独运行：Web 1 passed、Rust 1 passed。
- 剩余未真库覆盖：Greenplum（无官方单节点镜像）、InfluxDB（按需求暂缓）、用户自定义 Embedding 服务。

### 首轮记录（尚未启动真库容器时，仅作过程留存）

#### Web（PowerShell / pnpm）

- `pnpm run typecheck`：通过（11 / 11 项目）。
- `pnpm run build`：通过（11 / 11 项目，含 Vite 桌面端与 sidecar 打包）。
- `pnpm --recursive --sort --if-present --no-bail run test`：**938 passed、6 skipped、3 failed**。
  - 新增测试全部通过：`packages/shared` 图内核与契约（112 项）、`packages/database` Neo4j 适配器（9 项）、`apps/desktop` 图谱视图（6 项）与 Cypher 安全门控（1 项）、`apps/cli` Neo4j profile（1 项）。
  - 3 项失败均为既有 `packages/database/src/multi-engine.test.ts` 真库测试（ClickHouse / Elasticsearch / Trino），`ECONNREFUSED 127.0.0.1:28123`，本地 Docker 测试服务未启动，与本次改动无关。

#### Rust（CARGO_TARGET_DIR=D:\cargo-target-dbconnect，F: 盘剩余空间不足）

- `cargo check --manifest-path crates/Cargo.toml -p app-native`：通过。
- `cargo test --manifest-path crates/Cargo.toml -p db-core --lib`：**57 passed、0 failed**（含图归一化、Neo4j 模拟 HTTP 与 row 回退、Qdrant/Milvus 模拟 HTTP、TDengine 与向量测试）。
- `cargo test --manifest-path crates/Cargo.toml -p storage-core`：**6 passed + 契约集成测试 1 passed**（`engine_contract_matches_desktop` 校验 25 引擎枚举/端口/能力完全一致）。
- `cargo test --manifest-path crates/Cargo.toml -p app-native --bin db-studio-next`：**73 passed、2 failed**（新增 `graph_view::tests` 2 项全部通过；2 项失败为既有 `gis_exchange::tests::live_*` 真库测试，依赖 127.0.0.1:25432 PostgreSQL / 127.0.0.1:23306 MySQL，服务不可用）。

#### 兼容红线核对

- `git diff 7e841af HEAD -- crates/Cargo.toml` 无改动：`[profile.release]` 未引入 `lto = true`，保持 `strip = "none"`。
- 所有新驱动为纯 HTTP REST（Node 18 `fetch` / Rust `reqwest`），无本地 C 动态库依赖；HTTP 凭据存 `password`、不写入查询历史或日志，响应体有界并校验状态与业务错误。
- `docs/parity-audit/feature-inventory.md` 已同步逐阶段状态与暂缓说明。

## 四、已知限制与后续真库验收清单

1. **真库联调**：后续已在本地 Docker 中启动真实容器并完成双端真库验收，详见 `docs/parity-audit/live-acceptance-report-2026-12-25.md` 与 `docker/run-live-acceptance.ps1`（Neo4j/Qdrant/Milvus/TDengine/pgvector/ClickHouse/Elasticsearch/Trino 及 8 个基础引擎、GDAL 真库导入导出全部通过）。剩余未覆盖：Greenplum（无官方单节点镜像）、InfluxDB（按需求暂缓）、用户自定义 Embedding 服务联调。
2. **InfluxDB 暂缓**：仅保留通用半开时间区间契约，未进入引擎选择器；v2 Flux 与 v3 SQL 的认证、目录、时间区间与协议测试待补齐。
3. **能力边界**：`qdrant`/`milvus` 为 DSL 只读集合浏览与检索；`tdengine`、`neo4j` 不支持行编辑/DDL 设计器/GIS 导入导出/服务端取消；`neo4j` 写语句沿用现有只读锁与高危确认链，适配器另拦截无界 `DELETE`/`DETACH DELETE`、`DROP`、`DBMS.*`。
4. **图谱规模阈值**：Web 200 节点、Rust 500 节点，超限显示截断提示；Rust 力导向布局在后台线程最多迭代 400 轮后停止以控制 CPU 占用，更换图结果时重新启动。
