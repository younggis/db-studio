# DB Studio 总架构与契约设计说明

基线 7e841af。主干保留未提交工作。本分支按阶段扩展封闭枚举，未接通的引擎不进入选择器。

## [shared] 兼容契约

packages/shared 与 crates/storage-core 管理引擎标识、默认端口与能力矩阵。crates/db-core 复用后者。复用 host、port、database、user、password 和 TLS 配置。HTTP 密钥存入 password，禁止写入查询历史。HTTP 请求检查状态及业务错误，限制响应体。连接凭据不跨域转发。

|阶段|DatabaseEngine 线格式 / Rust|默认端口|协议和对象|
|---|---|---|---|
|1|oceanbase / Oceanbase|2881|MySQL 租户，原样传递用户名|
|1|greenplum / Greenplum|5432|PG，分布策略独立探测，失败不伪造随机分布|
|1|tdengine / Tdengine|6041|REST SQL，超级表和子表，时间范围生成器|
|2|postgres|5432|向量为列能力，按实际类型启用|
|3|qdrant / Qdrant，milvus / Milvus|6333，19530|JSON，集合字段与索引，按顺序接入|
|4|neo4j / Neo4j|7474|事务 HTTP，Cypher，标签与关系目录|

InfluxDB 暂缓，时序接口接受表、时间列、起止时间，按方言生成半开区间，预留 Flux 和 SQL。EngineCapabilities 增设 supportsVectorSearch、supportsGraphView，Rust 使用 snake_case，默认 false。仅 postgres、qdrant、milvus 支持向量，仅 neo4j 支持图谱。

QueryResult 保留 columns、rows、预览和导出语义。新增可选 graph，nodes 为 {id:string,labels:string[],properties:object}，edges 为 {id:string,source:string,target:string,type:string,properties:object}，truncated 表示超限。按字符串 ID 去重并过滤悬空边。向量保留原值，渲染层折叠，检索校验维度、有限数、标识符和 Top-K。

## [web+rust] 运行路径与验收

packages/database 和 crates/db-core 分发协议，packages/core、apps/tauri-sidecar、src-tauri 传递结果，apps/desktop 和 crates/app-native 提供连接、树、编辑器、结果和地图。packages/ai 与 crates/ai-core 复用用户配置。地理结果转点与方向线。Web 保持 1000 行 / 16 MiB，图 200 节点，Rust 图 500 节点，显示截断。原生后台 Barnes-Hut 迭代，网格拾取，按缩放显示标签。

各阶段依次验证 pnpm run typecheck、build、test 及 app-native check、db-core test。区分模拟协议与真库测试。逐阶段登记 feature-inventory.md，保留 legacy 编译参数。

## [shared] Phase 3 补齐与 Phase 4 图契约

Phase 3 在 Rust 端与 Web 端对齐 Qdrant（6333）和 Milvus（19530）：`EngineCapabilities` 两者 `supports_vector_search=true`、`supports_sql=false`、`supports_dsl=true`、`row_count_mode=has-more-only`，公共契约由 `tests/fixtures/engine-contract.json` 同时校验 `packages/shared` 与 `crates/storage-core`。Qdrant 使用 `/collections`、`/points/scroll`、`/points/query` 与 `api-key`；Milvus 使用 `/v2/vectordb/collections/list|describe`、`/entities/query|search`、`dbName` 与 Bearer token。响应检查状态与业务错误码，限制响应体并隐藏凭据。

Phase 4 新增 `neo4j / Neo4j`（7474），`supports_graph_view=true`、`supports_dsl=true`、`supports_vector_search=false`、`row_count_mode=has-more-only`。通过 HTTP Transactional Cypher API `POST /db/{database}/tx/commit` 执行 Cypher，Basic 认证，数据库名可选（默认 `neo4j`）；对象树目录使用 `db.labels()`、`db.relationshipTypes()`、`db.propertyKeys()`、`SHOW INDEXES`、`SHOW CONSTRAINTS`（兼容旧版 `db.indexes()` / `db.constraints()`），节点类型右键生成 `MATCH (n:Label) RETURN n LIMIT 25` 草稿。

`QueryResult` 新增可选 `graph?: { nodes, edges, truncated }`：`nodes` 为 `{id:string, labels:string[], properties:object}`，`edges` 为 `{id:string, source:string, target:string, type:string, properties:object}`。双端共享归一化函数：节点按字符串 ID 去重、过滤悬空边、按上限截断并置 `truncated=true`；保留 `columns + rows`，表格与 CSV/JSON 导出语义不变。`graphSpatialEdges` 从节点属性（`lat/lon`、`latitude/longitude`、GeoJSON Point、WKT POINT）生成地图点与带方向的边连线，供「地图预览」Tab 使用。

Web 图谱视图上限 200 节点；Rust 图谱视图上限 500 节点并提示截断。`rust` 版复用 GPU 画布与视口平移缩放，后台线程 Barnes-Hut 四叉树力导向布局（O(N log N)）分帧迭代，网格拾取、LOD 缩放标签、点击查看属性与双击一度邻居展开；`web` 版提供轻量图谱 Tab（缩放 LOD、属性查看、一度邻居展开）。两版均在结果区按 `supportsGraphView` 门控显示，无图数据时隐藏。
