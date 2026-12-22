# DB Studio Next 多引擎扩展设计与开发规范

> 适用仓库：`F:\knowledgebase\db-connect`（纯 Rust 原生版 `feat/rust-native-next` 分支，`crates\storage-core`、`crates\db-core`、`crates\app-native`）  
> 目标：在不引入 JVM 的前提下，为大数据平台（ClickHouse、Hive、Spark、Doris/StarRocks、Trino）、搜索引擎（Elasticsearch）以及国产信创数据库（人大金仓、GaussDB/openGauss、达梦 DM8）提供清晰的架构设计、协议选型、能力矩阵与 UI 适配规范。

---

## 1. 现状盘点

当前 `crates\storage-core\src\lib.rs` 的 `DatabaseEngine` 枚举与 `crates\db-core\src\` 已实现以下 7 类引擎：

| 枚举变体 | 显示名称 | 默认端口 | 驱动文件 |
| :--- | :--- | :--- | :--- |
| `Postgres` | PostgreSQL / PostGIS | `5432` | `db-core/src/postgres.rs` |
| `Mysql` | MySQL | `3306` | `db-core/src/mysql.rs` |
| `Mariadb` | MariaDB | `3306` | `db-core/src/mysql.rs` |
| `Sqlserver` | SQL Server | `1433` | `db-core/src/sqlserver.rs` |
| `Oracle` | Oracle | `1521` | `db-core/src/oracle.rs` |
| `Sqlite` | SQLite / SpatiaLite | 无（本地文件） | `db-core/src/sqlite.rs` |
| `Mongodb` | MongoDB | `27017` | `db-core/src/mongodb.rs` |

此外，项目已内置 `reqwest`、`serde_json`、`tokio` 与 `ssh_tunnel.rs`，HTTP/JSON 类协议（如 ClickHouse、Trino/Presto、Elasticsearch）可直接复用现有依赖接入。

---

## 2. 数据库核心差异对比

| 对比维度 | 关系型（PG / MySQL / SQL Server） | Hive / Spark SQL | ClickHouse | Elasticsearch |
| :--- | :--- | :--- | :--- | :--- |
| **核心定位** | OLTP 事务业务库 | 离线/批处理数仓（算力在集群） | 实时 OLAP 列式分析库 | 倒排索引搜索与日志引擎 |
| **写入与更新** | 支持高频单行 `INSERT / UPDATE / DELETE`、完整 ACID | 批量追加/覆写分区，**极不适合单行增删改** | 批量追加写入，`ALTER UPDATE/DELETE` 为异步后台突变 | 按文档 `_id` 写入/覆盖（`Bulk API`），近实时刷新 |
| **查询延迟** | 毫秒级 | 秒级～分钟级（启动任务 + 扫分布式文件） | 毫秒～秒级 | 毫秒级 |
| **表结构与索引** | B-Tree / GiST 空间索引 / 外键 / 强约束 | 分区 + 分桶 + 存储格式（Parquet/ORC/Iceberg），无传统索引 | 排序键 `ORDER BY` + `MergeTree` 引擎，无外键/传统事务 | Index + Mapping（倒排索引、BKD 树 `geo_point` / `geo_shape`） |
| **空间能力** | PostGIS 等原生空间类型与完整算子 | 原生无（需 Apache Sedona 等扩展），常存 WKT / GeoJSON / H3 | 有 `Point` / `Polygon` 与基础地理函数/H3，无通用 GIS 空间索引 | 支持 `geo_point` / `geo_shape`（GeoJSON）及空间范围检索 |

---

## 3. 各类型数据库纯 Rust 接入方案与可行性

### 3.1 大数据与分析型引擎

| 引擎 | 接入难度 | 推荐协议（纯 Rust） | 关键说明与认证注意点 |
| :--- | :--- | :--- | :--- |
| **Doris / StarRocks / TiDB** | **极低**（几乎零成本） | **直接复用现有 `mysql.rs`** | 原生兼容 MySQL 协议；仅需在 `DatabaseEngine` 增加标识、默认端口（如 Doris/StarRocks `9030`、TiDB `4000`）与元数据 SQL 适配 |
| **ClickHouse** | **低** | **HTTP 接口（`8123`）+ `FORMAT JSON` / `JSONCompact`** | 直接复用 `reqwest` + `serde_json`；支持 `query_id` 取消、压缩传输与流式 NDJSON 导出。也可兼容其 MySQL 协议端口 `9004` |
| **Trino / Presto** | **低** | **HTTP REST API** | 无状态 JSON 接口，按 `nextUri` 分批拉取结果；天然适合异步进度展示、真实取消和提前截断。可作为 Hive / Iceberg / Spark 生态的统一查询入口 |
| **Hive / Spark SQL（HiveServer2）** | **中～高** | **Thrift HTTP / Binary 最小子集** | 实现 `TCLIService` 最小子集（`OpenSession` / `ExecuteStatement` / `FetchResults` / `CancelOperation` / `CloseOperation`）。无认证 / LDAP（SASL PLAIN）容易实现；**若集群强制 Kerberos，纯 Rust 成本显著升高** |
| **Spark 3.4+** | **中** | **Spark Connect（gRPC）** | 若集群开启 Spark Connect，使用 `tonic` gRPC 比传统 Thrift HS2 更现代，适合流式结果拉取 |

### 3.2 搜索引擎

| 引擎 | 接入难度 | 推荐协议（纯 Rust） | 关键说明 |
| :--- | :--- | :--- | :--- |
| **Elasticsearch** | **低** | **HTTP REST API（`9200`）** | 复用 `reqwest` + `serde_json`；核心接口包括 `_cat/indices`、`_mapping`、`_search`、`_bulk`、`_sql`（可选）、`_pit` + `search_after` 分页导出。需支持 Basic Auth、API Key 及自签 TLS 证书校验跳过选项 |

### 3.3 国产信创数据库（达梦、人大金仓、高斯DB）

> **总体结论：完全可行，但三条线的纯 Rust 接入成本差异很大**——人大金仓与高斯DB/openGauss 可优先用纯 Rust 方案落地；达梦 DM8 由于协议私有且无成熟纯 Rust 驱动，建议采用「可选 C/ODBC 桥接」方案。

| 国产数据库 | 底层协议兼容性 | 纯 Rust 可行性 | 推荐接入方案 | GIS 空间能力 |
| :--- | :--- | :--- | :--- | :--- |
| **人大金仓（KingbaseES）** | 高度兼容 **PostgreSQL 协议**（默认端口 `54321`） | **高（直接可行）** | 优先复用现有 `postgres.rs`；注意适配系统表/元数据查询（如 `sys_class` / `information_schema` 差异）、默认 Schema、密码认证方式（MD5/SCRAM-SHA-256）及 `server_version` 字符串解析 | 支持兼容 PostGIS 的 **KGIS** 扩展（EWKB/WKT 与 `ST_*` 函数基本可直接复用现有空间预览） |
| **高斯DB（GaussDB / openGauss）** | 兼容 **PostgreSQL 协议**（默认端口 `5432` / `8000`） | **中高（可行）** | 基于 PG 协议实现，但**认证是主要差异点**：openGauss / GaussDB 默认常用 `sha256`（非标准 SCRAM）或国密 **`SM3`** 认证；纯 Rust 需改用或扩展支持 `sha256` / `SM3` 握手的驱动分支（或在服务端允许兼容 `md5` / `scram-sha-256` 时直接复用 `postgres.rs`） | openGauss / GaussDB 支持 **PostGIS / Yukonn** 空间扩展，几何预览与导出逻辑可复用 |
| **达梦（DM8）** | **私有协议**（默认端口 `5236`，类似 Oracle 语义） | **低（纯 Rust 无成熟生态）** | 短期内**不建议从零逆向私有协议**；推荐二选一：<br>1. 像现有 `gdal_ffi.rs` 一样，按需动态加载达梦官方客户端 C 库（**DM DPI / ODBC**，即 `dmdci.dll` / `dodbc.dll`）——默认零依赖启动，连接达梦时按需加载；<br>2. 在需要隔离进程或兼容老系统时，通过独立轻量桥接进程转发 | DM8 自带 **`DMGEO` / `DMGEO2`** 空间包（支持 WKT/WKB/GeoJSON 与 `ST_*`），但语法与函数名接近 Oracle/OGC，需单独维护元数据与预览 SQL |
| **OceanBase / TDSQL（补充）** | OceanBase MySQL 模式 / TDSQL 兼容 **MySQL 协议**；OceanBase Oracle 模式为私有/兼容协议 | **MySQL 模式极高** | MySQL 模式直接复用 `mysql.rs` | 支持基础 `GEOMETRY` / WKT |

---

## 4. 统一能力矩阵设计（`EngineCapabilities`）

不要把新引擎直接混入现有的所有下拉框和按钮里等用户执行后报错。第一步是在 `crates\storage-core\src\lib.rs` 中为 `DatabaseEngine` 增加统一的能力结构体，所有 UI 过滤与禁用逻辑均以该结构体作为**唯一数据源**。

### 4.1 推荐接口草图

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowCountMode {
    /// 可继续遍历统计精确总数（仅适用于中小型 OLTP 预览）
    ExactDrain,
    /// 大表禁止扫完结果流，超过预览上限时仅标记 has_more = true
    HasMoreOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineCapabilities {
    /// 是否以 SQL 编辑器作为主入口
    pub supports_sql: bool,
    /// 是否使用 JSON / Query DSL 工作台（如 MongoDB、Elasticsearch）
    pub supports_dsl: bool,
    /// 是否支持表数据行级增删改（TableDataEditor）
    pub supports_row_edit: bool,
    /// 是否支持可视化建表/改表设计器（含完整约束/外键等）
    pub supports_ddl_designer: bool,
    /// 是否支持在 GIS 交换页作为「矢量导入目标库」
    pub supports_gis_import: bool,
    /// 是否支持在 GIS 交换页作为「空间导出源库」
    pub supports_gis_export: bool,
    /// 是否支持传统空间索引诊断（如 GiST / R-Tree）
    pub supports_spatial_index: bool,
    /// 是否支持逻辑 SQL 备份与恢复
    pub supports_backup_sql: bool,
    /// 是否支持结构同步（SchemaDiff）
    pub supports_schema_sync: bool,
    /// 是否支持跨库数据同步（DataSync）
    pub supports_data_sync: bool,
    /// 是否支持服务端真实取消查询（CancelOperation / KILL QUERY）
    pub supports_server_cancel: bool,
    /// 预览行数统计策略
    pub row_count_mode: RowCountMode,
}
```

### 4.2 各引擎能力映射表

| 引擎 | SQL | DSL | 行级编辑 | 表设计器 | GIS 导入 | GIS 导出 | 空间索引诊断 | SQL 备份 | 结构/数据同步 | 行数统计策略 |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| PostgreSQL / PostGIS | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | `ExactDrain`（建议后续按需改） |
| MySQL / MariaDB | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | `ExactDrain` |
| SQLite / SpatiaLite | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ⚠️ | ✅ | ✅ | `ExactDrain` |
| SQL Server / Oracle | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ⚠️ | ⚠️ | ✅ | `ExactDrain` |
| KingbaseES | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | `ExactDrain` |
| GaussDB / openGauss | ✅ | ❌ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | `ExactDrain` |
| DM8（达梦） | ✅ | ❌ | ✅ | ✅ | ⚠️ 视 DPI 适配器 | ✅ | ⚠️ | ⚠️ | ⚠️ | `ExactDrain` |
| Doris / StarRocks | ✅ | ❌ | ❌ | ⚠️ 基础建表 | ⚠️ 批量导入 | ✅ | ❌ | ❌ | ⚠️ 只读源 | `HasMoreOnly` |
| ClickHouse | ✅ | ❌ | ❌ | ⚠️ 基础建表 | ⚠️ 专用 HTTP 批量 | ✅ | ❌ | ❌ | ⚠️ 只读源 | `HasMoreOnly` |
| Trino / Presto | ✅ | ❌ | ❌ | ❌ | ❌ | ✅（WKT/GeoJSON） | ❌ | ❌ | ❌ | `HasMoreOnly` |
| Hive / Spark SQL | ✅ | ❌ | ❌ | ❌ | ❌ | ✅（WKT/GeoJSON） | ❌ | ❌ | ❌ | `HasMoreOnly` |
| MongoDB | ❌ | ✅ | ⚠️ 文档级 | ❌ | ⚠️ 独立链路 | ⚠️ 独立链路 | ❌ | ❌ | ❌ | `HasMoreOnly` |
| Elasticsearch | ⚠️ 可选 `_sql` | ✅ | ⚠️ 文档级 | ❌ | ⚠️ Bulk API | ✅（Scroll/PIT） | ❌ | ❌ | ❌ | `HasMoreOnly` |

> ✅ 支持；⚠️ 受限支持（需专用适配器或隐藏部分专属字段）；❌ 不支持（前端应直接隐藏或置灰）。

---

## 5. 各工作台模块适配规范

### 5.1 SQL 编辑器与查询结果区

- **Hive / Spark SQL / ClickHouse**：SQL 编辑器保持为主入口。
  1. **方言切换**：在 `sql_highlight.rs` 与 `sql_drafts.rs` 中按引擎补充方言关键词（如 `SHOW PARTITIONS`、`DESCRIBE`、`ENGINE = MergeTree`、`FORMAT JSON`）、元数据查询 SQL 与 `LIMIT` 预览语法。
  2. **异步取消**：执行长查询时，点击「取消」必须同时调用驱动层的 `cancel_query(query_id)`（如 ClickHouse `KILL QUERY WHERE query_id = ...`、Trino `DELETE /v1/statement/...`、HS2 `CancelOperation`），不能只在客户端 `abort()` Future，否则集群任务会继续空跑。
  3. **禁止行级编辑**：当 `supports_row_edit == false` 时，屏蔽「打开表数据编辑」和单元格直改按钮，只允许只读浏览与复制/导出。
- **Elasticsearch**：**不把 SQL 编辑器作为主入口**。
  - 复用现有「Mongo 文档」工作台的三视图架构，新增 **ES 索引检索工作台**（左侧索引列表，中间 Query DSL JSON 编辑器，下方 `JSON 树 / 表格 / 地图` 三视图切换）。
  - 可在工具栏提供只读的 `ES SQL` 切换模式，满足简单统计需求。

### 5.2 GIS 数据交换页（导入 / 导出限制）

- **目标库与源库下拉过滤**：
  - 「导入矢量数据」目标库下拉框**仅列出** `supports_gis_import == true` 的连接；若用户当前激活的是不支持直导的连接（如 Hive / Spark），顶部给出明确提示并引导使用「矢量文件转换」转为 GeoParquet / CSV 后再通过对象存储建表接入。
  - 「从数据库导出」源库下拉框仅列出 `supports_gis_export == true` 的连接。
- **分引擎表单自适应**：
  - **ClickHouse**：隐藏「创建 GiST 空间索引」等关系库选项；导入走 CSV / JSONEachRow / Parquet 批量 HTTP `INSERT`，几何字段默认以 WKT / GeoJSON 字符串或经纬度双列存储。
  - **Hive / Spark SQL**：默认禁止直插；支持将查询结果中的 WKT / GeoJSON / 经纬度列流式导出为本地矢量文件。
  - **Elasticsearch**：不走 GDAL SQL 驱动，改为独立 Bulk API 链路；隐藏 Schema、空间索引等字段，改为「目标索引名 / geo 字段类型（`geo_point` 或 `geo_shape`）」，并在写入前强化 GeoJSON 拓扑与环方向校验。

### 5.3 其他工具与右侧抽屉

统一通过 `DatabaseEngine::capabilities()` 自动置灰或过滤下拉选项：

- **表设计器（`TableDesigner`）**：`supports_ddl_designer == false` 时禁用；Hive / Spark / ClickHouse 不显示外键、自增主键等无效选项。
- **空间索引诊断（`SpatialIndexPanel`）**：仅对 `supports_spatial_index == true` 的连接开放。
- **备份恢复 / 结构同步 / 数据同步**：按 `supports_backup_sql`、`supports_schema_sync`、`supports_data_sync` 过滤可选连接。

---

## 6. 性能与大数据量查询防坑清单

1. **大表严禁为了统计总数而扫完全部结果流**
   - 此前关系库驱动中将 `row_count` 改为 `out_rows.len() + omitted_rows`（继续耗尽剩余行），这在 OLTP 小表可行，但面对 Hive / Spark / ClickHouse 动辄千万～亿级大表会直接拖死客户端和集群。
   - **规范**：根据 `RowCountMode` 分流——当为 `HasMoreOnly` 时，读满 `max_rows`（或字节预算）立即停止拉取并设置 `preview.has_more = true`，前端显示 `预览前 1,000 行（还有更多记录）`；若需精确总数，由用户主动点击「统计总行数」单独发 `SELECT COUNT(*)` 或读取分区元数据。
2. **元数据懒加载与搜索过滤**
   - Hive Metastore / ClickHouse 大集群常有上万张表和海量分区，对象浏览器不能一次性拉全量字段；应按库/表按需加载并支持服务端前缀过滤。
3. **前端表格渲染与内存优化**
   - `egui_extras::TableBuilder` 已是视口虚拟化 GPU 渲染，纯滚动 10 万行级无压力；真正瓶颈在于内存结构与超长单元格排版。
   - 后续放开 `query_limit`（如 `10,000`～`50,000` 行）时，建议将结果存储从 `Vec<Map<String, Value>>` 逐步演进为紧凑二维行数组（列名只存一份），并在渲染前对超长 WKT/Hex 做显示截断（复制时仍取完整原始值）。

---

## 7. 推荐开发排期（分阶段落地）

1. **Phase 1：能力矩阵 + 零/低成本协议接入**
   - 在 `storage-core` 落地 `EngineCapabilities` 与 `RowCountMode`，完成全部 UI 下拉框与按钮的统一门控。
   - 新增 **Doris / StarRocks**（复用 `mysql.rs`）与 **ClickHouse**（HTTP JSON 驱动 `db-core/src/clickhouse.rs`）。
   - 新增 **人大金仓 KingbaseES**（复用 `postgres.rs` 并适配系统表/版本解析）。
2. **Phase 2：联邦查询与搜索引擎**
   - 新增 **Trino / Presto** HTTP REST 驱动（`db-core/src/trino.rs`），提供服务端真实取消与进度轮询，间接打通 Hive / Iceberg / Spark 查询。
   - 新增 **Elasticsearch** HTTP REST 驱动（`db-core/src/elasticsearch.rs`）及独立三视图检索工作台。
3. **Phase 3：高斯DB 与 Spark/Hive 原生直连**
   - 为 **GaussDB / openGauss** 补齐 `sha256` / `SM3` 认证适配并接入 PostGIS / Yukonn 空间预览。
   - 按集群实际情况选择接入 **Spark Connect（gRPC）** 或 **HiveServer2（Thrift HTTP/Binary，优先支持无认证/LDAP）**。
4. **Phase 4：达梦 DM8 动态桥接与 ES/CH 专用 GIS 导入器**
   - 新增 **达梦 DM8** 动态加载 C/ODBC 适配器（`dmdci.dll` / `dodbc.dll`）与 `DMGEO2` 空间预览适配。
   - 补齐 ClickHouse 批量 HTTP 导入与 Elasticsearch `Bulk API` 矢量入库适配器。

---

## 8. 实施与实测进度（2026-12-22）

| 阶段 | 状态 | 说明 |
| :--- | :---: | :--- |
| **Phase 1**：能力矩阵 + Doris/StarRocks/TiDB/ClickHouse/KingbaseES | ✅ 已完成 | `crates/storage-core` 与 `packages/shared` 已对齐 17 引擎与 `EngineCapabilities`；ClickHouse `24.8.14.39` 实测通过 |
| **Phase 2**：Trino + Elasticsearch HTTP 驱动 | ✅ 已完成 | `crates/db-core` 与 `packages/database` 均已接入并通过 Docker 实测（Trino `455`、Elasticsearch `8.15.3`）；修复 ES `_sql` `indices.` 前缀与 Trino `tpch.tiny` 默认 Schema |
| **Phase 3**：openGauss / GaussDB 认证适配（Hive/Spark 跳过） | ✅ 已完成 | `opengauss_auth.rs` + real `openGauss 5.0.0` 实测通过并修复默认 Schema；Hive/Spark 原生直连按确认跳过（由 Trino 覆盖联邦查询） |
| **Phase 4**：达梦 DM8 动态 DPI 桥接 + CH/ES 批量 GIS 导入 | ✅ 已完成 | `crates/db-core/src/dm8.rs` 通过 `libloading` 动态加载 `C:\dmdbms\bin\dmdpi.dll`（含 `external_crypto_libs` 加密模块预加载与 `PG_UTF8`），实测通过；`web` 版连接表单隐藏 `dm8`/`hive` |

