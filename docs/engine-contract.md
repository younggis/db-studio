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
