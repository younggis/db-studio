# DB Studio 新引擎与图谱视图收尾 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (native) or subagent-driven-development to implement this plan task-by-task.

**Goal:** 按 `docs/engine-contract.md` 完成 Phase 3 Rust 端 Qdrant/Milvus 对齐与 Phase 4 Neo4j + 双端图谱视图 + GIS 空间连线，并通过全量双端构建/测试验收。

**Architecture:** 先锁定 `packages/shared` 与 `crates/storage-core` 的封闭枚举、能力矩阵和 `QueryResult.graph` 契约与共享归一化/空间边函数；再并行完成 Web 端与 Rust 端的 HTTP 驱动、UI 与图谱渲染；最后更新功能清单并形成验收报告。

**Tech Stack:** TypeScript / React / Vitest / Vite (Web)；Rust / egui + wgpu / reqwest / ureq (native)；Node 18 `fetch` 与纯 Rust HTTP REST，零本地动态库依赖。

**Spec:** `docs/engine-contract.md`；原始目标见 `C:\Users\young\.codex\attachments\0e182dcf-655a-4488-8f20-d3e10f2cbad5\已粘贴的文本.txt`。

## Global Constraints

- 双端评估标注 `[shared]` / `[web+rust]` / `[web-only]` / `[rust-only]`，同步 `docs/parity-audit/feature-inventory.md`。
- `crates/Cargo.toml` `[profile.release]` 禁止 `lto = true`，保持 `strip = "none"`。
- Web 预览上限 1,000 行 / 16 MiB，图谱 200 节点；Rust 图谱 500 节点；超限必须提示截断。
- 禁止空页面/假按钮；HTTP 密钥存入 password，不写查询历史，不跨域转发；检查 HTTP 状态与业务错误并限制响应体。
- 每阶段验证：`pnpm run typecheck`、`pnpm run build`、`pnpm run test`、`cargo check --manifest-path crates/Cargo.toml -p app-native`、`cargo test --manifest-path crates/Cargo.toml -p db-core`。F: 盘空间不足时用 `CARGO_TARGET_DIR=D:\cargo-target-dbconnect`。

## Review Focus

- **Neo4j Cypher 响应缺 `graph` 段或返回整数 ID**：必须能从 `row` 回退提取节点/边并统一为字符串 ID，不丢边、不产生悬空边。
- **超大/异常图结果**：超上限时截断并置 `truncated=true`；重复节点 ID 与悬空边被过滤；UI 显示截断提示。
- **非 WGS84/缺失坐标的节点**：空间连线只接受可识别经纬度，非法坐标跳过，不崩溃、不画 (0,0)。
- **Qdrant/Milvus HTTP 认证与业务错误**：api-key/Bearer 不出现在历史或日志；非 2xx 与业务错误码返回可读错误。
- **双端契约漂移**：`tests/fixtures/engine-contract.json` 对 TS 与 Rust 同时校验，25 引擎枚举、端口、能力完全一致。

## Task 1: [shared] 锁定 25 引擎契约与 Graph 共享内核

**Files:**
- Modify: `packages/shared/src/database-engines.ts`, `engine-capabilities.ts`, `commercial-capabilities.ts`, `index.ts`, `src/index.ts`, `engine-capabilities.test.ts`
- Create: `packages/shared/src/graph.ts`, `graph.test.ts`
- Modify: `tests/fixtures/engine-contract.json`
- Modify: `crates/storage-core/src/lib.rs`, `crates/storage-core/tests/engine_contract.rs`
- Create: `crates/db-core/src/graph.rs`

**Interfaces:**
- Produces: TS `QueryResultGraph`, `GraphNode`, `GraphEdge`, `GRAPH_WEB_NODE_LIMIT=200`, `GRAPH_RUST_NODE_LIMIT=500`, `normalizeGraphResult(input, limit)`, `graphSpatialEdges(graph)`; Rust `db_core::graph::{GraphData, GraphNode, GraphEdge, normalize_graph, graph_spatial_lines, GRAPH_WEB_NODE_LIMIT, GRAPH_RUST_NODE_LIMIT}`.

- [ ] Step 1: 将 `neo4j` 加入 TS 引擎枚举/能力/商业能力/端口 7474/显示名，`supportsGraphView: neo4j`；更新 `engine-contract.json` 增加 neo4j 条目，TS 测试更新为 25 引擎且 `supportsGraphView` 仅 neo4j。
- [ ] Step 2: 将 `Milvus`、`Neo4j` 加入 `crates/storage-core::DatabaseEngine`（25 项），补齐端口/显示名/能力/商业能力/ALL 断言，运行 `cargo test -p storage-core`。
- [ ] Step 3: 在 TS `QueryResult` 与 Rust `QueryResult` 增加可选 `graph`；实现双端归一化（字符串 ID 去重、悬空边过滤、上限截断）与空间边提取（lat/lon、latitude/longitude、GeoJSON Point、WKT POINT），写单元测试覆盖 Review Focus 前 3 项与契约漂移。
- [ ] Step 4: 运行 `pnpm --filter @db-studio/shared test` 与 `cargo test --manifest-path crates/Cargo.toml -p storage-core -p db-core`，提交 `feat(shared): lock neo4j and milvus contracts with graph kernel`。

## Task 2: [web+rust] 完成 Phase 3 Rust 端 Qdrant 与 Milvus

**Files:**
- Modify: `crates/db-core/src/lib.rs`, `collections.rs`, `rest.rs`; `crates/app-native/src/main.rs`, `sql_drafts.rs`, `vector_search.rs`
- Create: `crates/db-core/src/milvus.rs`（如与 Qdrant 分文件更清晰）

**Interfaces:**
- Consumes: Task 1 `DatabaseEngine::Qdrant`, `DatabaseEngine::Milvus`, `db_core::graph::*`.
- Produces: 两端 `test_connection`、对象树、`execute_query_full`、`database:vector-search` 等价路径；Qdrant/Milvus 均支持集合字段/索引浏览与 Geo Payload 点投影。

- [ ] Step 1: 接收/整理工作区现有 Qdrant Rust WIP（collections.rs/rest.rs/app-native 修改），补齐双端编译与模拟 HTTP 测试。
- [ ] Step 2: 按同一 `Collection` 抽象补齐 Milvus REST（`/v2/vectordb/collections/list|describe`、`/entities/query|search`、`dbName`、Bearer token），写模拟 HTTP 测试覆盖认证、业务错误、字段/索引、Geo 投影。
- [ ] Step 3: app-native 连接表单、集合树与语义检索入口同时支持 Qdrant/Milvus；运行 `cargo check -p app-native` 与 `cargo test -p db-core`，提交 `feat(rust): complete Qdrant and Milvus REST catalogs`。

## Task 3: [web-only] Phase 4 Neo4j Web 驱动、对象树、Cypher 与图谱/地图视图

**Files:**
- Create: `packages/database/src/neo4j.ts`, `neo4j.test.ts`; `apps/desktop/src/graph-view.ts`, `GraphView.tsx`, `graph-view.test.ts`
- Modify: `packages/database/src/index.ts`, `packages/core/src/index.ts`, `packages/ai/src/assistant.ts`, `apps/tauri-sidecar/src/host/desktop-services.ts`, `apps/desktop/src/ConnectionFormModal.tsx`, `DatabaseObjectTree.tsx`, `SqlWorkbenchPage.tsx`, `SpatialResultPanel.tsx`, `apps/cli/src/connections.ts`, `src-tauri/tauri-bridge.js`

**Interfaces:**
- Consumes: Task 1 `normalizeGraphResult`, `graphSpatialEdges`, `getEngineCapabilities`.
- Produces: `Neo4jAdapter` (test_connection, listSchemas/listTables/listColumns, executeQueryFull → `QueryResult.graph`), Cypher 草案生成，结果区「图谱」Tab 与 GIS 空间连线。

- [ ] Step 1: 实现 Neo4j HTTP Transactional Cypher 适配器与模拟 HTTP 测试（labels/relationshipTypes/propertyKeys/indexes/constraints、graph 与 row 回退、错误与响应体限制、只读/危险语句门控沿用现有链路）。
- [ ] Step 2: 接入 desktop-services、core、连接表单、对象树（右键生成 `MATCH (n:Label) RETURN n LIMIT 25`）、Cypher 语法高亮与关键字补全、CLI profile。
- [ ] Step 3: 实现 Web 图谱视图（200 节点上限/截断提示、LOD 标签、属性查看、双击一度邻居展开）与地图空间连线；运行 `pnpm run typecheck`、`pnpm run build`、`pnpm run test`，提交 `feat(web): integrate Neo4j Cypher, graph view and spatial edges`。

## Task 4: [rust-only] Phase 4 Neo4j Rust 驱动与 GPU 图谱视图

**Files:**
- Create: `crates/db-core/src/neo4j.rs`, `crates/app-native/src/graph_view.rs`
- Modify: `crates/db-core/src/lib.rs`, `crates/app-native/src/main.rs`, `sql_drafts.rs`

**Interfaces:**
- Consumes: Task 1 `db_core::graph::*`.
- Produces: `db_core::neo4j` 驱动与 `app_native::graph_view` GPU 视图，复用现有 GPU 画布与空间预览。

- [ ] Step 1: 实现 Neo4j HTTP 事务 Cypher 驱动（Basic auth、数据库选择、目录、图结果解析与 row 回退、空间边），补模拟 HTTP 单元测试。
- [ ] Step 2: 接入 app-native 连接表单、标签/关系/属性/索引树、Cypher 草稿与查询链路。
- [ ] Step 3: 实现 GPU 图谱视图：后台线程 Barnes-Hut 四叉树力导向分帧布局、500 节点截断、网格拾取、LOD 标签、点击属性、双击一度邻居展开、地图空间连线；运行 `cargo check -p app-native` 与 `cargo test -p db-core`，提交 `feat(rust): add Neo4j Cypher driver and GPU graph view`。

## Task 5: 双端验收与文档收口

**Files:**
- Modify: `docs/parity-audit/feature-inventory.md`, `docs/engine-contract.md`
- Create: `docs/parity-audit/acceptance-report-2026-12-25.md`

**Interfaces:**
- Consumes: Tasks 1–4 全部产物。

- [ ] Step 1: 更新功能清单逐阶段状态与限制（InfluxDB 暂缓、真库验证缺口、双端差异）。
- [ ] Step 2: 执行全量验证命令并记录输出（typecheck/build/test、cargo check/test、storage-core 契约测试、Win2012 兼容检查如涉及构建脚本）。
- [ ] Step 3: 形成验收报告（改动清单、双端标注、测试日志摘要、已知限制与后续真库验证清单），提交 `docs(shared): record phase 3-4 delivery and acceptance`。
