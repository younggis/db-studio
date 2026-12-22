# DB Studio Next 商业级能力对标开发计划（P0 / P1）

## 1. 定位与边界

本计划面向 `DB Studio Next`（纯 Rust 原生桌面客户端：`crates/storage-core`、`crates/db-core`、`crates/gis-core`、`crates/app-native`、`crates/ai-core`），对标 **pgAdmin、SSMS、Navicat、PL/SQL Developer、DataGrip** 中高频、高价值的工作台能力，补齐日常开发与运维短板，同时与现有 `docs/multi-engine-expansion-plan.md` 的 `EngineCapabilities` 能力门控体系保持一致。

### 明确不纳入范围（避免产品重型化）

- **服务端存储过程单步断点调试器**（PL/SQL、T-SQL Debugger）：强依赖数据库服务端调试插件与私有协议，维护成本极高。
- **单一厂商重型 DBA 集群管理向导**（SSMS AlwaysOn / SQL Agent / SSRS 等）：偏离多引擎轻量客户端定位。
- **重型 BI 商业智能仪表盘套件**（类似 Navicat BI / Tableau）：保持客户端聚焦于数据库管理、SQL 开发、空间数据预览与多引擎交换。

## 2. 全引擎能力支持总览矩阵

图例：`✅` 完整支持 | `⚠️` 受限或协议差异适配（详见各节） | `❌` 不支持（UI 自动隐藏或置灰提示）

| 优先级与功能 | PG / PostGIS | MySQL / MariaDB | SQL Server | Oracle | SQLite | MongoDB | 国产信创（金仓 / 高斯 / 达梦） | Doris / StarRocks | ClickHouse | Trino / Presto | Hive / Spark SQL | Elasticsearch |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **P0-1 可视化执行计划** | ✅ | ✅ | ✅ | ✅ | ⚠️ | ⚠️ | ✅ | ⚠️ | ⚠️ | ✅ | ⚠️ | ⚠️ |
| **P0-2 手动事务控制** | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| **P0-3 实时会话与终止** | ✅ | ✅ | ✅ | ✅ | ❌ | ⚠️ | ✅ | ✅ | ✅ | ⚠️ | ⚠️ | ⚠️ |
| **P0-4 结果集导出与代码片段** | ✅ | ✅ | ✅ | ✅ | ✅ | ⚠️ | ✅ | ✅ | ✅ | ✅ | ✅ | ⚠️ |
| **P0-5 连接分组与环境色标** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **P1-1 轻量 ER 关系图** | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| **P1-2 完整数据库对象管理** | ✅ | ⚠️ | ✅ | ✅ | ⚠️ | ❌ | ✅ | ⚠️ | ⚠️ | ❌ | ❌ | ❌ |
| **P1-3 外键数据跳转预览** | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| **P1-4 用户与权限矩阵** | ✅ | ✅ | ✅ | ✅ | ❌ | ⚠️ | ✅ | ⚠️ | ⚠️ | ❌ | ❌ | ⚠️ |

> 说明：**OceanBase / TDSQL（MySQL 兼容模式）** 与 MySQL 能力基本一致；若采用 OceanBase Oracle 模式，则对齐 Oracle / 达梦适配路径。

## 3. 前置基础架构：`EngineCapabilities` 能力门控扩展

为避免前端散落大量 `match engine` 硬编码判断，在 `docs/multi-engine-expansion-plan.md` 规划的 `EngineCapabilities` 结构体基础上，统一补充商业级功能门控字段（位于 `crates/db-core/src/capabilities.rs` 或 `crates/storage-core/src/lib.rs` 共享模型中）。

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommercialCapabilities {
    /// 执行计划展示模式：None / TreeJson / TextOnly / ProfileJson
    pub explain_mode: ExplainMode,
    /// 是否支持 SQL Tab 级手动事务（BEGIN / COMMIT / ROLLBACK）
    pub supports_manual_tx: bool,
    /// 是否支持实时会话监控与终止查询
    pub supports_session_monitor: bool,
    /// 是否支持终止正在执行的查询（Kill Query）
    pub supports_kill_query: bool,
    /// 结果集是否支持导出为 SQL INSERT 语句
    pub supports_sql_insert_export: bool,
    /// 是否支持基于外键约束逆向生成 ER 图与外键跳转
    pub supports_foreign_keys: bool,
    /// 是否支持用户/角色权限矩阵管理
    pub supports_rbac_matrix: RbacSupportLevel,
    /// 左侧对象树支持的扩展对象类型
    pub supported_objects: SupportedObjectFlags,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExplainMode {
    None,
    /// 结构化 JSON/XML 树，支持节点耗时/行数可视化卡片
    StructuredTree,
    /// 仅支持文本执行计划（格式化高亮展示）
    TextOnly,
    /// 非 SQL 引擎性能剖析（MongoDB executionStats / ES profile）
    DocumentProfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RbacSupportLevel {
    None,
    /// 支持完整用户/角色与库表级 GRANT/REVOKE 矩阵
    FullSqlRbac,
    /// 仅只读查看或受限角色查看（如 ClickHouse / Doris / MongoDB / ES）
    ReadOnlyOrLimited,
}
```

### UI 门控统一规范（`crates/app-native`）

- **完全不支持的功能**（如 SQLite 的会话监控、ClickHouse/Hive/MongoDB/ES 的手动事务与 ER 图）：工具栏按钮与右键菜单项**直接隐藏**，不在页面留无效入口；若用户通过命令面板或快捷键触发，通过顶部居中 Toast 提示原因（例如：`ClickHouse 不支持传统交互式手动事务`）。
- **受限或差异适配的功能**（如 SQLite/ClickHouse/Hive 的文本执行计划、MongoDB/ES 禁用 `SQL INSERT` 导出）：正常显示入口，但切换为对应的精简视图或禁用不适用子选项并附悬停说明。

## 4. P0 开发计划（高频刚需，优先落地）

### P0-1 可视化执行计划（Visual Explain Plan）

对标来源：pgAdmin Explain Viewer、SSMS Execution Plan。

#### 数据库支持与协议差异

- **✅ 完整支持（`StructuredTree`，可视化树 + 耗时/扫描行高亮）**：
  - **PostgreSQL / KingbaseES / GaussDB(openGauss)**：`EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)`（勾选“仅预估”时去掉 `ANALYZE`，避免执行写语句）。
  - **MySQL 8.0+ / MariaDB / OceanBase(MySQL)**：`EXPLAIN FORMAT=JSON`（MySQL 8.0.18+ 可选 `EXPLAIN ANALYZE`）。
  - **SQL Server**：会话级 `SET SHOWPLAN_XML ON`（预估）或 `SET STATISTICS XML ON`（实际），解析 XML 节点 `PhysicalOp`、`EstimateRows`、`ActualRows`。
  - **Oracle / DM8（达梦）**：`EXPLAIN PLAN FOR <sql>` 配合 `SELECT * FROM TABLE(DBMS_XPLAN.DISPLAY(FORMAT => 'ALL'))` 或查询 `PLAN_TABLE` 构建树结构。
  - **Trino / Presto**：`EXPLAIN (FORMAT JSON)`，解析 Fragment / Operator 树。
- **⚠️ 受限/差异适配（`TextOnly` 或 `DocumentProfile`）**：
  - **SQLite**：仅支持 `EXPLAIN QUERY PLAN <sql>`，输出扁平缩进步骤，展示为轻量步骤列表。
  - **ClickHouse**：`EXPLAIN PLAN actions=1` / `EXPLAIN PIPELINE`，以格式化文本视图展示。
  - **Doris / StarRocks**：`EXPLAIN` / `EXPLAIN VERBOSE`，以分段文本视图展示。
  - **Hive / Spark SQL**：`EXPLAIN FORMATTED` / `EXPLAIN EXTENDED`，以文本视图展示（解析 Stage 依赖作为后续增强）。
  - **MongoDB**：在集合查询后附加 `.explain("executionStats")`，展示 JSON 剖析摘要（扫描文档数、索引命中状态）。
  - **Elasticsearch**：在 Query DSL 中注入 `"profile": true`，展示分片级耗时树。

#### 代码改造点

- `crates/db-core/src/explain.rs`（新增）：定义统一结构 `ExplainPlan { mode, summary, root_nodes: Vec<ExplainNode>, raw_text: String }`，实现 PG JSON、MySQL JSON、SQL Server XML、Oracle/DM8 `PLAN_TABLE`、Trino JSON 解析器；其余引擎回退 `raw_text`。
- `crates/db-core/src/{postgres,mysql,sqlserver,oracle,sqlite,mongodb}.rs`：为各引擎实现 `explain_query(conn, sql, analyze: bool) -> Result<ExplainPlan>`。
- `crates/app-native/src/main.rs`：SQL 编辑器工具栏新增 **「执行计划」** 按钮（支持下拉切换“预估计划 / 实际执行分析”）；结果区新增「执行计划」Tab，支持树状卡片视图与原始 JSON/文本切换，对全表扫描（`Seq Scan` / `ALL` / `Table Scan`）和高耗时节点自动标红预警。

#### 验收标准

- PG、MySQL、SQL Server、Oracle 能将常见 `JOIN` / 聚合查询解析为可视节点树并标出全表扫描警告。
- 当执行 `UPDATE` / `DELETE` 时默认仅运行预估计划，勾选 `ANALYZE` 时触发二次确认弹窗（复用已有 `ConfirmDangerousSql` 机制）。
- SQLite 与大数据引擎稳定回退至格式化文本视图，不报错崩溃。

---

### P0-2 手动事务控制（Auto-Commit Toggle + Commit / Rollback）

对标来源：Navicat、PL/SQL Developer。

#### 数据库支持与差异

- **✅ 完整支持（OLTP ACID 引擎）**：
  - PostgreSQL、MySQL、MariaDB、SQL Server、Oracle、SQLite、KingbaseES、GaussDB(openGauss)、DM8（达梦）、OceanBase / TDSQL。
- **❌ 不支持（UI 隐藏事务切换控件）**：
  - **ClickHouse**：MergeTree 族无传统行级交互事务，生产环境不建议开放手动事务开关。
  - **Doris / StarRocks**：仅面向批量导入事务，不支持常规 SQL Tab 交互式读写回滚。
  - **Hive / Spark SQL**：批处理数仓引擎，无交互式会话事务。
  - **Trino / Presto**：跨源查询联邦，事务语义高度依赖底层 Connector 且默认只读分析。
  - **Elasticsearch**：无关系型多语句事务。
  - **MongoDB**：虽在副本集支持多文档 Session 事务，但与 SQL Tab 语义不兼容，首期明确标记 `supports_manual_tx = false`。

#### 核心架构改造点（关键难点）

当前 `crates/db-core` 按次从连接池或短连接执行 SQL，无法跨语句维持未提交事务。必须引入 **Tab 级绑定会话管理器（Pinned Session Manager）**：

- `crates/db-core/src/session.rs`（新增）：维护 `HashMap<TabId, PinnedSession>`。
  - 默认 `auto_commit = true` 时沿用原连接池无状态执行，不占用长连接。
  - 用户在 SQL Tab 点击切换为 **「手动事务」** 后，从对应驱动申请一条独占长连接并执行 `BEGIN` / `SET autocommit = 0`（Oracle 默认非自动提交）。
  - 该 Tab 后续所有 SQL 均路由至该 `PinnedSession`，并记录 `uncommitted_dml_count`（未提交变更计数）。
  - 点击 **Commit** 或 **Rollback** 后执行提交/回滚，视模式决定继续新事务或释放连接回池。
- **断线与关闭保护**：
  - 关闭存在未提交变更的 SQL Tab 或关闭应用时，弹出阻塞确认框（复用现有 Modal）：`提交并关闭` / `回滚并关闭` / `取消`。
  - 增加空闲事务超时提醒（默认 15 分钟未操作在 Tab 栏显示黄色脉冲提醒，防止长事务锁表）。
- `crates/app-native/src/main.rs`：仅当 `capabilities.supports_manual_tx == true` 时，在 SQL 编辑器顶部工具栏显示 `自动提交 / 手动事务` 切换开关、高亮状态徽章以及 `Commit` / `Rollback` 按钮。

#### 验收标准

- 在 PG、MySQL、SQLite、SQL Server、Oracle 中关闭自动提交后执行 `UPDATE`，同 Tab 内可查到变更，另开 Tab 查不到；点击 `Rollback` 后数据恢复，`Commit` 后全连接可见。
- 切换至 ClickHouse / Hive / MongoDB / ES 连接时，工具栏不显示事务按钮。

---

### P0-3 实时会话监控与一键终止（Live Session Monitor & Kill Query）

对标来源：pgAdmin Dashboard / Activity、SSMS Activity Monitor。

#### 数据库支持与协议差异

- **✅ 完整支持（可查看活跃会话、等待状态与一键终止）**：
  - **PostgreSQL / KingbaseES / GaussDB**：查询 `pg_stat_activity` + `pg_locks`；温和取消 `SELECT pg_cancel_backend(pid)`，强制断开 `SELECT pg_terminate_backend(pid)`。
  - **MySQL / MariaDB / OceanBase / Doris / StarRocks**：`SHOW FULL PROCESSLIST`（或 `information_schema.PROCESSLIST`）；`KILL QUERY <id>` / `KILL <id>`。
  - **SQL Server**：`sys.dm_exec_requests` 关联 `sys.dm_exec_sessions` 与 `sys.dm_exec_sql_text`；终止使用 `KILL <session_id>`。
  - **Oracle / DM8**：查询 `V$SESSION` 关联 `V$SQL`（无 DBA 权限时降级提示权限不足）；终止使用 `ALTER SYSTEM KILL SESSION '<sid>,<serial#>' IMMEDIATE`（DM8 为 `SP_CLOSE_SESSION(<sess_id>)`）。
  - **ClickHouse**：查询 `system.processes`；终止使用 `KILL QUERY WHERE query_id = '...'`。
- **⚠️ 受限/差异适配**：
  - **Trino / Presto**：通过 HTTP REST `/v1/query` 获取运行中查询，`DELETE /v1/query/{queryId}` 取消（依赖集群认证与权限）。
  - **Hive / Spark SQL**：非标准 SQL 杀进程，需对接 HiveServer2 Operation Handle 或 YARN / Spark UI REST API；首期仅支持取消当前客户端自身发起的异步查询句柄，不做全局集群会话列表。
  - **MongoDB**：`db.currentOp()` 与 `db.killOp(opid)`（需管理员权限），展示集合操作而非 SQL 文本。
  - **Elasticsearch**：`GET /_tasks?detailed=true` 与 `POST /_tasks/{task_id}/_cancel`。
- **❌ 不支持**：
  - **SQLite**：本地单文件嵌入式引擎，无服务端多会话模型，直接隐藏入口。

#### 代码改造点

- `crates/db-core/src/monitor.rs`（新增）：统一结构 `ActiveSession { id, user, host, database, state, duration_ms, wait_event, query_text, can_cancel, can_terminate }`。
- `crates/app-native/src/main.rs`：连接右键菜单及主工具栏新增「会话监控」视图（独立 Tab），支持手动刷新与 3s/5s/10s 自动轮询、按运行耗时倒序排列、关键字过滤、点击行展开完整 SQL；点击「取消查询 / 强制断开」必须经二次确认 Modal。

#### 验收标准

- 在 PG、MySQL、SQL Server、ClickHouse 中执行慢查询（如 `pg_sleep(30)` / `SLEEP(30)`），会话监控面板能实时捕获并在点击终止后成功中断查询。
- 当连接账号缺少 `PROCESS` / `VIEW SERVER STATE` / `V$SESSION` 权限时，面板给出清晰权限提示而非白屏报错。

---

### P0-4 结果集多格式导出（Excel / SQL INSERT / JSON）+ SQL 代码片段库（Snippets）

对标来源：Navicat Export Wizard、SSMS / DataGrip Snippets。

#### 数据库支持与差异

- **结果集导出（客户端内存/流式层实现）**：
  - **Excel (`.xlsx`) / CSV / JSON**：**✅ 全引擎支持**（含关系型、国产信创、大数据、MongoDB、Elasticsearch）。
  - **SQL `INSERT` 脚本导出**：**✅ 所有 SQL 引擎支持**（按目标方言自动转义标识符与字符串，如 PG/Oracle/DM8 双引号、MySQL/ClickHouse 反引号、SQL Server 方括号）；**❌ MongoDB / Elasticsearch 不支持**（导出下拉中禁用 `SQL INSERT`，替换为 `JSON Lines (NDJSON)` / `Bulk API JSON`）。
- **SQL 代码片段库（Snippets）**：
  - **✅ 全引擎支持**，按引擎方言分组过滤（通用 SQL、PostGIS/KGIS/DMGEO 空间函数片段、ClickHouse MergeTree/物化视图片段、Elasticsearch Query DSL 常用模板、MongoDB Aggregate 模板）。

#### 代码改造点

- `crates/storage-core/src/snippets.rs`（新增）：本地持久化用户自定义 Snippet（标题、触发简写、适用引擎标签、正文、变量占位符 `${1:table_name}`），内置首批高价值空间与大数据片段。
- `crates/db-core/src/export.rs`（新增）：集成纯 Rust `rust_xlsxwriter` 导出 `.xlsx`（自动列宽、冻结首行、处理大数值与 NULL），实现方言感知的 `SQL INSERT` 生成器（支持批量 `VALUES (...), (...)` 或单行模式，针对 Oracle/DM8 自动采用单行 `INSERT INTO`）。
- `crates/app-native/src/main.rs`：
  - 结果集表格工具栏新增「导出」下拉菜单（Excel `.xlsx` / CSV / JSON / SQL INSERT / 复制为 Markdown），支持导出当前结果集或“选中行”。
  - SQL 编辑器侧边抽屉或快捷键面板新增「代码片段」管理与一键插入。

#### 验收标准

- 导出 5 万行结果集为 `.xlsx` 不阻塞 UI 线程（后台线程执行 + Toast 进度反馈），中文与特殊字符不乱码。
- 切换到 MongoDB / ES 时，导出菜单自动隐藏 `SQL INSERT` 并提供 `NDJSON`。

---

### P0-5 连接分组与环境色标（Connection Folders & Environment Color Tags）

对标来源：Navicat 连接分组、DataGrip Color Settings。

#### 数据库支持

- **✅ 全引擎 100% 支持**（纯客户端元数据管理，与底层数据库协议无关）。

#### 代码改造点

- `crates/storage-core/src/lib.rs`：扩展 `ConnectionProfile`（向后兼容旧 JSON 配置，使用 `#[serde(default)]`）：
  ```rust
  pub group_name: Option<String>,      // 例如 "生产-核心业务" / "GIS数据中台"
  pub env_tag: Option<EnvironmentTag>, // Prod / Staging / Test / Dev / Local
  pub color_hex: Option<String>,       // 自定义色标，默认随 env_tag 联动
  ```
- `crates/app-native/src/main.rs`：
  - 左侧连接树支持按 `group_name` 折叠分组与拖拽/右键移动分组。
  - 新建/编辑连接弹窗增加「所属分组」下拉输入与「环境标识（生产红 / 预发橙 / 测试蓝 / 开发绿）」选择器。
  - **生产环境强提醒**：当 `env_tag == Prod` 时，SQL 编辑器顶部渲染 3px 红色警示边条、Tab 标签带红色圆点，并强制开启危险 SQL（无 `WHERE` 的 `UPDATE`/`DELETE`、`DROP`、`TRUNCATE`）阻塞确认。

#### 验收标准

- 旧版连接配置文件无缝迁移不丢数据。
- 生产环境连接在 Tab 栏、连接树、编辑器顶部均有一致视觉警示，且支持一键筛选环境。

## 5. P1 开发计划（中期专业深度）

### P1-1 轻量 ER 关系图逆向生成（Reverse-Engineered ER Diagram）

对标来源：Navicat Data Modeler / ER View、pgAdmin ERD Tool。

#### 数据库支持与差异

- **✅ 完整支持（基于数据库原生外键元数据自动连线）**：
  - PostgreSQL / KingbaseES / GaussDB（`pg_constraint` + `pg_attribute`）
  - MySQL / MariaDB / OceanBase（`information_schema.KEY_COLUMN_USAGE`）
  - SQL Server（`sys.foreign_keys` + `sys.foreign_key_columns`）
  - Oracle / DM8（`ALL_CONSTRAINTS` + `ALL_CONS_COLUMNS`）
  - SQLite（逐表 `PRAGMA foreign_key_list(table)`）
- **❌ 不支持（隐藏 ER 逆向入口）**：
  - **ClickHouse / Doris / StarRocks / Hive / Spark SQL / Trino**：分析型/数仓引擎无强制外键约束元数据，逆向查询无连线价值。
  - **MongoDB / Elasticsearch**：文档/搜索引擎无关系型表外键模型。
  - > 后续扩展预留：P2 可考虑允许用户在本地画布手动添加“逻辑关联线”（仅存客户端），但 P1 阶段严格按 `supports_foreign_keys` 门控。

#### 代码改造点

- `crates/db-core/src/er_model.rs`（新增）：统一 `ErGraph { tables: Vec<ErTableNode>, relations: Vec<ErForeignKeyEdge> }`，各支持引擎实现一次性批量拉取当前 Schema 下全部表字段、主键、外键（避免 N+1 查询，SQLite 除外）。
- `crates/app-native/src/er_canvas.rs`（新增）：基于 `egui::Painter` 自研轻量矢量画布（支持缩放、平移、力导向/层级初始自动布局、手动拖拽表卡片、点击连线高亮主外键字段、导出 PNG / SVG）。

#### 验收标准

- 50 张表规模的 Schema 在 2 秒内完成元数据拉取与初始布局，交互缩放拖动保持 60 FPS。
- 不支持外键的引擎在 Schema 右键菜单中不显示「生成 ER 图」。

---

### P1-2 完整数据库对象管理（物化视图、序列、触发器、存储过程/函数）

对标来源：pgAdmin Object Tree、PL/SQL Developer Browser。

#### 数据库支持细粒度矩阵

该能力引擎差异最大，必须通过位标志 `SupportedObjectFlags` 精细控制左侧对象树节点：

| 引擎类型 | 物化视图（Materialized Views） | 序列（Sequences） | 触发器（Triggers） | 存储过程 / 函数（Procedures / Functions） |
| :--- | :---: | :---: | :---: | :---: |
| **PG / KingbaseES / GaussDB** | ✅（含一键 `REFRESH`） | ✅ | ✅ | ✅ |
| **Oracle / DM8** | ✅ | ✅ | ✅ | ✅（含 Package 浏览） |
| **SQL Server** | ⚠️（Indexed View 归入视图） | ✅ | ✅ | ✅ |
| **MySQL / OceanBase(MySQL)** | ❌ | ❌ | ✅ | ✅ |
| **MariaDB (10.3+)** | ❌ | ✅ | ✅ | ✅ |
| **SQLite** | ❌ | ❌ | ✅ | ❌ |
| **ClickHouse** | ⚠️（推送型物化视图，仅查看 DDL） | ❌ | ❌ | ⚠️（UDF 仅查看） |
| **Doris / StarRocks** | ⚠️（异步/同步物化视图，仅查看 DDL） | ❌ | ❌ | ❌ |
| **Hive / Spark / Trino / MongoDB / ES** | ❌ | ❌ | ❌ | ❌ |

#### 代码改造点

- `crates/db-core/src/objects.rs`（新增）：统一枚举 `DbObjectKind { MaterializedView, Sequence, Trigger, Procedure, Function, Package }` 及 `list_objects`、`get_object_ddl`、`refresh_materialized_view` 接口。
- `crates/app-native/src/main.rs`：左侧连接对象树按 `capabilities.supported_objects` 动态挂载节点；点击对象在编辑器中以只读/可编辑 DDL Tab 打开；PG/金仓/高斯物化视图右键支持「刷新物化视图（含 CONCURRENTLY 选项）」。

#### 验收标准

- 左侧对象树严格按引擎能力展示节点，MySQL 不出现“序列/物化视图”，SQLite 仅出现“触发器”，大数据与 NoSQL 保持简洁树结构。
- 双击任意支持的对象可准确提取完整创建 DDL。

---

### P1-3 外键数据跳转与关联预览（FK Navigation & Quick Lookup）

对标来源：Navicat / DataGrip Foreign Key Navigation。

#### 数据库支持与差异

- **✅ 完整支持**：与 P1-1 完全一致（PG、MySQL、MariaDB、SQL Server、Oracle、SQLite、KingbaseES、GaussDB、DM8、OceanBase）。
- **❌ 不支持**：ClickHouse、Doris/StarRocks、Hive/Spark SQL、Trino、MongoDB、Elasticsearch（`supports_foreign_keys = false` 时表格单元格不渲染外键跳转图标）。

#### 代码改造点

- `crates/db-core`：在打开数据表网格时，并行缓存当前表的出向/入向 `ForeignKeyRef` 映射（按列名索引）。
- `crates/app-native/src/main.rs`：
  - 数据表格中命中外键的列，单元格右侧显示轻量链接图标；支持 `Ctrl+点击` 或点击图标弹出轻量浮层预览目标表对应记录（单条或多条），并可一键「在新标签页中打开关联表（带过滤条件）」。

#### 验收标准

- 浏览带外键的业务表或空间属性表时，能一键预览关联字典表/父表记录，无需手写 `JOIN` SQL。
- 外键缓存加载不阻塞主表首屏数据渲染。

---

### P1-4 用户与角色权限可视化矩阵（User / Role & GRANT/REVOKE Matrix）

对标来源：pgAdmin Role/Privileges、SSMS Security。

#### 数据库支持与差异

- **✅ 完整支持（`FullSqlRbac`，可视化勾选并预览/执行 `GRANT`/`REVOKE` DDL）**：
  - **PostgreSQL / KingbaseES / GaussDB**：`pg_roles`、`information_schema.role_table_grants`、`has_table_privilege`。
  - **MySQL / MariaDB / OceanBase**：`mysql.user`、`SHOW GRANTS FOR 'user'@'host'`。
  - **SQL Server**：`sys.database_principals`、`sys.database_permissions`。
  - **Oracle / DM8**：`DBA_USERS` / `ALL_USERS`、`DBA_TAB_PRIVS` / `USER_TAB_PRIVS`（普通账号自动降级为只读查看自身权限）。
- **⚠️ 受限/只读查看（`ReadOnlyOrLimited`）**：
  - **ClickHouse**：20.5+ SQL RBAC（`system.users`、`system.roles`、`system.grants`），首期提供只读权限审阅，避免误操作集群 XML 配置用户。
  - **Doris / StarRocks**：`SHOW GRANTS`，首期只读展示。
  - **MongoDB**：`usersInfo` / `rolesInfo` 只读展示文档级角色。
  - **Elasticsearch**：`/_security/user` 与 `/_security/role`（仅开启 Security 时可用），首期只读展示。
- **❌ 不支持**：
  - **SQLite**：无用户与权限体系。
  - **Hive / Spark SQL / Trino**：生产环境权限通常由外部组件（Apache Ranger / Sentry / Kerberos / LDAP）统一托管，客户端不做直连改权，直接隐藏入口。

#### 代码改造点

- `crates/db-core/src/rbac.rs`（新增）：统一模型 `PrincipalSummary`、`ObjectPrivilegeMatrix`、`PrivilegeDiff`，先生成可审阅的 `GRANT / REVOKE` SQL 预览脚本，用户确认后再执行。
- `crates/app-native/src/rbac_view.rs`（新增）：左侧账号/角色列表 + 右侧表级权限勾选矩阵（`SELECT` / `INSERT` / `UPDATE` / `DELETE` / `ALL`）+ 底部「SQL 变更预览」区；`ReadOnlyOrLimited` 引擎自动切换为只读表格模式。

#### 验收标准

- 勾选或取消权限时，底部实时生成对应方言的 `GRANT`/`REVOKE` 语句，必须显式点击「应用变更」并二次确认后才会下发数据库。
- 无管理员权限连接时自动降级为只读审阅或给出明确权限提示。

## 6. 分阶段迭代排期与落地顺序

建议按 **“零协议依赖的客户端底座 → 主力 OLTP 引擎闭环 → 扩展引擎差异适配 → 进阶可视化能力”** 分 4 个 Sprint 推进，确保每个迭代都能独立发版验证：

| 阶段 | 建议周期 | 核心交付内容 | 优先覆盖引擎 | 关键前置依赖 |
| :--- | :--- | :--- | :--- | :--- |
| **Sprint 1** | 1.5 周 | `CommercialCapabilities` 能力门控落地；**P0-5 连接分组与环境色标**；**P0-4 多格式导出（`.xlsx`/JSON/SQL INSERT）与代码片段库** | 全引擎（导出与门控按引擎自动适配） | 扩展 `storage-core` 配置模型（向后兼容） |
| **Sprint 2** | 2 周 | **P0-2 手动事务控制**（Tab 级 `PinnedSession`）；**P0-3 实时会话监控与一键终止** | PG / MySQL / MariaDB / SQL Server / Oracle / SQLite（事务） / ClickHouse（会话） | `db-core/src/session.rs` 会话绑定与关闭回滚保护 |
| **Sprint 3** | 2 周 | **P0-1 可视化执行计划**（结构化树 + 文本回退）；补齐国产信创（金仓/高斯/达梦）与大数据引擎的 P0 适配 | PG / MySQL / SQL Server / Oracle / Trino（树视图）；SQLite / ClickHouse / Doris / Hive / Mongo / ES（文本/剖析） | 复用 `ConfirmDangerousSql` 保护 `EXPLAIN ANALYZE` |
| **Sprint 4** | 2.5 周 | **P1-2 完整数据库对象管理**；**P1-3 外键数据跳转**；**P1-1 轻量 ER 关系图**；**P1-4 用户权限矩阵** | 关系型 OLTP + 国产信创为主；ClickHouse / Doris / Mongo / ES 按矩阵提供受限只读支持 | `er_canvas.rs` 矢量画布组件与批量外键元数据拉取 |

## 7. 关键工程风险与防护建议

1. **手动事务导致连接池耗尽或锁表**：限制单个客户端同时开启手动事务的 Tab 上限（默认 8 个），Tab 关闭、切换连接或应用退出前强制触发提交/回滚确认，并对超长空闲事务弹出高亮提醒。
2. **达梦 / Oracle 权限降级**：企业环境中研发账号常无 `DBA_*` 或 `V$SESSION` 权限，所有系统表查询必须实现 `DBA_* -> ALL_* -> USER_*` 的容错降级，并向用户清晰说明缺失的权限名。
3. **大数据引擎查询超时与只读保护**：对 Hive / Spark / ClickHouse / Trino 的 `EXPLAIN` 与元数据拉取统一设置独立超时（默认 15s）并支持手动取消，防止元数据扫描拖死桌面主线程。
4. **文档与能力矩阵一致性**：每新增一个引擎或能力，必须同步更新 `EngineCapabilities` 单元测试，确保不支持的引擎在 UI 门控断言中全部通过（例如断言 `ClickHouse.supports_manual_tx == false`、`Sqlite.supports_session_monitor == false`）。

---

## 8. 实施与双端对齐状态（2026-12-22）

| 能力项 | `rust` 版（`crates/*`） | `web` 版（`packages/*` + `apps/desktop`） | 验证 |
| :--- | :---: | :---: | :--- |
| `CommercialCapabilities` 能力门控 | ✅ | ✅ | 单测全通过 |
| **P0-1 可视化执行计划** | ✅ 工具栏 + 弹窗 | ✅ 工具栏 + 弹窗（`workbench-parity.ts`） | `app-native` check + `desktop` build 通过 |
| **P0-2 手动事务控制** | ✅ `session.rs` + 工具栏 | 暂未暴露 UI | PG 隔离/提交/回滚实测通过 |
| **P0-3 实时会话与终止** | ✅ `monitor.rs` + 工具栏 | ✅ 工具栏 + 弹窗（含二次确认终止） | live Docker / DM8 实测通过 |
| **P0-4 多格式导出与代码片段** | ✅ NDJSON / MD / INSERT / 片段 | ✅ NDJSON / MD / INSERT / 片段 | 单测 + 构建通过 |
| **P0-5 环境色标与自动化 Cron** | ✅ 5 字段本地时间 Cron | ✅ 5 字段本地时间 Cron | 单测 + 构建通过 |
| **P1-1 ER 图 / P1-2 扩展对象 / P1-4 RBAC 权限** | ✅ `er_model.rs` / `objects.rs` / `rbac.rs` + UI | `rbac.ts` 共享层已就绪，UI 未暴露空按钮 | `db-core` + `shared` 测试通过 |

