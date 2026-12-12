# DB Studio 三阶段回归记录

测试日期为 2026-12-12。使用 Windows、Node 26.13、项目 Docker 测试库及 SQLite，桌面测试使用现代版 Tauri Release。未验证 Windows Server 2012 R2 的旧版安装包。

## 检查结果

- `pnpm test` 通过 606 项，CLI 跳过 6 项。`pnpm typecheck` 通过。
- 六库普通查询、预览、流式查询均保留重复列名的两个值。SQLite 另测了与已有后缀冲突、取消前写入检查、DDL 和 WITH 统计、事务回滚。
- 表导入 6/6。基础迁移 15 对数据库、30 个方向、另加 2 个自定义映射。覆盖毫秒时间、日期、38 位整数、高精度小数等。时间测试只验证到毫秒，不保证所有驱动能无损保留微秒。
- PostgreSQL、MySQL、MariaDB、SQL Server、Oracle、SQLite 和 MongoDB 基础脚本通过。Oracle SYS.DUAL 快照返回 1。PostgreSQL 结构快照验证了主从表、外键及索引。
- Oracle LOB 流式查询和迁移、MySQL 和 MariaDB JSON null、18 个空间迁移方向及 PostGIS 多格式往返通过。空间测试首次发现 Oracle 带引号小写表名查找失败，修复后独立复跑通过。
- Sidecar IPC 测试通过。实际桌面双标签测试在独立 WebView2 数据目录中通过。首次仅隔离连接配置的测试受到原有标签状态影响，后续测试同时隔离两处目录。

## 性能与边界

用每个引擎各自的合成 SQL 生成 100 万行，普通预览只保留 1000 行并报告还有更多。三轮独立测量如下，单位为毫秒，包含连接时间。SQLite 使用 JSON 数组交叉连接，和前次递归 CTE 的耗时不能直接比较。

| 引擎 | 第一次 | 第二次 | 第三次 |
|---|---:|---:|---:|
| PostgreSQL | 70 | 78 | 96 |
| Oracle | 68 | 86 | 76 |
| SQLite | 4 | 5 | 4 |

只有符合预览规则的简单查询才添加行数限制。显式分页、复杂 SQL、多语句、写入及完整导出保留原执行语义。受限查询的 rowCount 为实际预览行数，preview.hasMore 表示仍有更多。工作台的执行并导出会重新执行 SQL，使用前应确认语句可重复执行。

五分钟六库并发定频测试每轮间隔 500 ms，完成至少 500 轮。第 400 到 500 轮 GC 后堆内存约 43 MB，进程 RSS 约 141 至 143 MB，采样的活动 TCP 资源维持 1 个。该测试不能证明长期无泄漏。无间隔反复创建连接时曾触发 SQL Server 端口 21433 的 EADDRINUSE；后续修复及复测结果见下文。

MySQL 和 MariaDB 会话时区设为 UTC，TIMESTAMP 文本按 UTC 解释。DATETIME 不自动附加时区。PostgreSQL 结构快照批量读取元数据，其他数据库仍使用各自的逐表接口。SQLite 的独立 Worker 用于桌面 SELECT 预览，复杂同步原生操作仍可能延迟响应取消。

## 复测

在项目根目录使用专用测试库。数据库脚本会创建并清理测试对象。迁移和导入脚本需要 DBSTUDIO_TRANSFER_* 变量，使用 docker/.env 中相应的测试库配置，不要写入仓库。

```powershell
pnpm.cmd test
pnpm.cmd typecheck
pnpm.cmd run test:integration:query-stream
pnpm.cmd run test:integration:table-transfer
pnpm.cmd run test:integration:table-import
pnpm.cmd run test:integration:table-transfer-spatial
pnpm.cmd run test:integration:postgis
$env:SOAK_MS = '300000'
pnpm.cmd run test:integration:preview-regression
pnpm.cmd --filter @db-studio/desktop run pretest:e2e
node tests/integration/tauri-sidecar-ipc-smoke.mjs
$env:DBSTUDIO_TAURI_CONFIG_DIR = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$env:DBSTUDIO_TAURI_LEGACY_CONNECTIONS = Join-Path $env:DBSTUDIO_TAURI_CONFIG_DIR 'none'
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $env:DBSTUDIO_TAURI_CONFIG_DIR 'webview'
$env:DBSTUDIO_ISOLATED_TABS = '1'
$env:DBSTUDIO_E2E_CDP_PORT = '19573'
pnpm.cmd --filter @db-studio/desktop exec playwright test --config playwright.config.ts -g 'isolated SQLite tabs'
```

## SQL Server 高频连接修复复测

同一进程内相同配置共享连接池，每池最多 4 个物理连接，空闲 1 秒释放。最多保留 32 组配置，优先淘汰空闲池。借出前执行 TDS 会话重置。连接池不跨进程共享。

- 两轮 32 路并发各 20,000 次查询，分别用时 14.65 秒和 24.23 秒，均使用 4 个会话。会话标记隔离、报错后继续使用、空闲 TCP 资源归零检查通过。
- 六库连续 300 秒无间隔运行 5,907 轮，共 35,442 次查询，未复现 EADDRINUSE。最后一次采样为第 5,500 轮，GC 后堆内存约 43.7 MB，活动 TCP 资源 2 个。其他数据库的连接生命周期未调整。
- 复测流式查询取消、跨库迁移、表导入及桌面 Release 构建通过。

```powershell
$env:POOL_ROUNDS = '625'
pnpm.cmd run test:integration:sqlserver-pool
$env:SOAK_INTERVAL_MS = '0'
$env:SOAK_MS = '300000'
pnpm.cmd run test:integration:preview-regression
```
