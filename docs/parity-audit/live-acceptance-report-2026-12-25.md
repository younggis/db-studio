# 真库 Docker 验收报告（2026-12-25）

## 一、此前测试方式与本次补强

此前因本地缺少对应服务，新增引擎（OceanBase/Greenplum/TDengine/pgvector/Qdrant/Milvus/Neo4j）只做了**模拟 HTTP 与协议单元测试**；ClickHouse/Elasticsearch/Trino 与 GDAL 真库测试因容器未启动而失败。

本次在本地 Docker 中启动了真实数据库容器，并新增了双端真库验收测试：

- Web：`packages/database/src/live-new-engines.test.ts`（`DBSTUDIO_LIVE_TESTS=1` 启用），验证 Neo4j、Qdrant、Milvus、TDengine、pgvector 的连接、目录、查询、图/空间结果；同时 `multi-engine.test.ts` 的 ClickHouse/Elasticsearch/Trino 真库用例改为 30s 超时以适应容器冷启动。
- Rust：`crates/db-core/tests/live_new_engines.rs`（`#[ignore]`，`--ignored` 运行），验证 Neo4j Cypher 图与空间连线、Qdrant/Milvus 集合与 Geo 投影、TDengine 超级表/子表与时间区间、pgvector 向量列检测与排序检索；既有 `live_docker.rs` 覆盖 8 个基础引擎。
- 一键验收脚本：`docker/run-live-acceptance.ps1`；容器定义扩展于 `docker/compose.yaml` 与 `docker/.env.example`（说明见 `docker/README.md`）。

## 二、本地启动的容器（均绑定 127.0.0.1）

| Profile | 服务 | 端口 |
|---|---|---|
| postgres / postgis | PostgreSQL 16 / PostGIS 16-3.6 | 25433 / 25432 |
| mysql / mariadb | MySQL 8.4 / MariaDB 11.4 | 23306 / 23307 |
| mongodb / sqlserver / oracle | Mongo 7 / SQL Server 2022 / Oracle 26ai Free | 27018 / 21433 / 21521 |
| redis | Redis 7 | 26379 |
| oceanbase | OceanBase CE 4.3.5-lts（mini 模式，默认 6 GiB） | 2881 |
| pgvector | pgvector/pgvector:pg16 | 25434 |
| neo4j | Neo4j 5.26 Community（HTTP Transactional Cypher） | 27687 / 27688 |
| qdrant | Qdrant v1.12.1 | 26333 |
| milvus | Milvus v2.5.4 standalone + etcd + SeaweedFS S3 网关 | 19530 / 19091 |
| tdengine | TDengine 3.3.2.0（taosAdapter REST） | 26041 / 26030 |
| clickhouse / elasticsearch / trino | ClickHouse 24.8 / ES 8.15.3（关闭安全）/ Trino 435（tpch.tiny） | 28123 / 29200 / 28080 |

说明：`minio/minio` 镜像在公共仓库已不可用，Milvus 的对象存储改用 `chrislusf/seaweedfs` 的 S3 网关（`db-studio-milvus-minio`），行为已由 Milvus 真库建集合/插入/向量检索验证。OceanBase CE 默认 6 GiB 内存与 Oracle Free 的 6 GiB 上限在同一 Docker VM 中冲突，因此 OceanBase 与 Oracle 不能同时运行；OceanBase 已单独启动并完成 Web/Rust 双端真库验收（`DBSTUDIO_OB_LIVE_TESTS=1` 或 `run-live-acceptance.ps1 -IncludeOceanBase`），验收后已停止 OceanBase 并恢复其余容器。凭据保存在被忽略的 `docker/.env`。

## 三、真库测试发现并修复的问题

1. **Milvus 向量维度识别失败**：Milvus v2 REST `collections/describe` 返回 `params: [{key:"dim", value:"3"}]` 数组，而 Web `vector-rest.ts` 与 Rust `collections.rs` 仅读取对象形式的 `params.dim` / `typeParams.dim`，导致列类型显示为 `vector` 而非 `vector(3)`。双端已修复并用真库测试锁定。
2. **Neo4j 健康检查导致认证限流**：healthcheck 用 `cypher-shell` 空密码反复探测，触发 Neo4j 认证限流（HTTP 429）；已改为无认证的 HTTP 端口探测。
3. **Neo4j 删除守卫按设计生效**：无条件 `DETACH DELETE` 被适配器拒绝，验收用例改为带 `WHERE` 的范围删除。
4. **TDengine REST 需要数据库上下文**：`SELECT SERVER_VERSION()` 必须指定数据库路径，验收调整为数据库级适配器。
5. **旧测试卷密码漂移**：既有 `db-studio-*-test-data` 卷保留了历史密码，导致 PG/PostGIS/MySQL/MariaDB/MongoDB/SQLServer/Oracle 认证失败；已就地重置密码或重建独立测试卷，与 `docker/.env` 对齐。

## 四、验收结果（全部通过）

| 命令 | 结果 |
|---|---|
| `pnpm run typecheck` | 通过（11/11 项目） |
| `pnpm run build` | 通过（11/11 项目） |
| `$env:DBSTUDIO_LIVE_TESTS='1'; pnpm --recursive --sort --if-present --no-bail run test` | **946 passed、7 skipped（CLI 既有 6 跳过 + 内存互斥的 OceanBase 门控 1）、0 failed** |
| `$env:DBSTUDIO_OB_LIVE_TESTS='1'` + OceanBase 容器 | Web OceanBase 真库用例 1 passed；Rust `live_oceanbase_tenant_and_sql` 1 passed |
| `cargo check --manifest-path crates/Cargo.toml -p app-native` | 通过 |
| `cargo test --manifest-path crates/Cargo.toml -p db-core --lib` | **57 passed、0 failed** |
| `cargo test --manifest-path crates/Cargo.toml -p storage-core` | **6 + 1（契约）passed** |
| `cargo test --manifest-path crates/Cargo.toml -p db-core --test live_docker -- --ignored --nocapture` | **1 passed**（SQLite/PG/PostGIS/MySQL/MariaDB/SQLServer/MongoDB/Oracle 全链路） |
| `cargo test --manifest-path crates/Cargo.toml -p db-core --test live_new_engines -- --ignored --nocapture` | **4 passed**（OceanBase 按门控跳过或单独运行；Neo4j 图与空间边；Qdrant+Milvus 集合与 Geo；TDengine+pgvector） |
| `cargo test --manifest-path crates/Cargo.toml -p app-native --bin db-studio-next` | **75 passed、0 failed**（含 5 项 GDAL 真库 PG/MySQL 导入导出） |

注：F: 盘剩余空间不足，Rust 验证使用 `CARGO_TARGET_DIR=D:\cargo-target-dbconnect`。

## 五、自行验收方式

```powershell
# 一键启动全部测试容器并执行双端构建与真库验收（含 OceanBase 独立检查）
powershell -ExecutionPolicy Bypass -File docker\run-live-acceptance.ps1 -IncludeOceanBase

# 或单独运行新增真库测试
$env:DBSTUDIO_LIVE_TESTS = "1"
pnpm --filter @db-studio/database exec vitest run --dir src live-new-engines.test.ts
cargo test --manifest-path crates/Cargo.toml -p db-core --test live_new_engines -- --ignored --nocapture
```

若 `.env` 不存在，脚本会从 `.env.example` 复制；若复用了旧测试卷且出现密码错误，请按需重置容器内账号密码或重建对应 `db-studio-*-test-data` 卷（脚本不会自动删除卷）。

## 六、剩余未覆盖

- **OceanBase**：已在真实 CE 4.3.5 容器完成双端验收，但与 Oracle Free 内存互斥，需通过 `-IncludeOceanBase` 单独运行。
- **Greenplum**：Docker Hub 无官方单节点镜像，需提供镜像或集群环境后补充真库验证；当前为模拟协议与契约验证。
- **InfluxDB**：按原始需求暂缓，未进入引擎选择器，仅预留半开时间区间接口。
- **pgvector + Embedding 联调**：真库 SQL 排序已验证；自然语言到向量的 Embedding 服务联调仍依赖用户配置的模型服务。
