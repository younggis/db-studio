# DB Studio 共享 Rust 核心与 Spatial Harness 重构计划

基线为 main 的 7c05f8f。范围为 [shared]、[web+rust] 及各自宿主。下文风险清单描述基线行为，首批修复进展见本节说明。优先保证数据完整、审批准确和旧项目可用，再优化吞吐。下文行号均按基线。

## 第九阶段验收（独立版 Windows x64）

- [web+rust] 独立 Web 开放 11 个受控工具。裁剪、相交、差集、空间连接使用第二输入 L2 和 overlayVersion 1。Rust 通过 GDAL/OGR 执行，裁剪与差集合并面掩膜，相交按对输出，连接取首个相交对象。Web 创建前核对 Rust doctor 的临时工具清单和协议版本。两份输入都受文件指纹保护。
- [web-only] 地图支持单层调色、置顶、移除、属性联动和 Shift 外包框选择。样本按 10、100、500 三档重新读取前 N 个要素，保留 256 KiB 属性和 512 KiB 几何预算。没有全量瓦片浏览，框选仅用于样本检查。
- [rust-only] 双文件 CLI 直接调用（不传 --args）和 Web 导出模板复用相同实现。原生和 Tauri 不默认启用 standalone-overlay。旧模板、显式参数和既有嵌入式差集仍可能按整条相交要素过滤，不能作为部分相交几何差集使用。未迁移全部 TS 工具。文件与资源限制见独立应用 README。
- 验收通过 34 项 gis-agent 库测试、11 项 CLI 测试、114 项 Web 与集成测试、独立应用类型检查、生产构建、git diff --check。脚本 scripts/test-spatial-harness-portable.py 解压独立包，以内置 Node 和无头 Edge 验证逐步批准、地图交互、下载内容、模板审批、重载、清理和双文件裁剪。模型为模拟响应。本阶段未运行完整桌面端、真实外部模型、旧版 Windows 或再分发许可验收。
- 本地包 release-native/phase9/spatial-harness-0.1.0-win64-web.zip，SHA-256 C6F8D7EF888670829480D4B0EB702B7481801D3BD4FE25B3D1CCCE6A80726942。主入口压缩前约 841 KiB，Vite 体积告警保留。

## 第八阶段交付

- [web+rust] 独立 Web 接入现有 Rust 多部件拆分与重投影，七种单输入操作共用逐步审批。目标坐标系只接受 EPSG:4326 或 EPSG:3857。真实运行时测试检查了拆分数量及投影后坐标。
- [web-only] 按要素分别绘制面，避免不同要素重叠处被奇偶填充规则挖空。点击图形联动属性行，点击行号高亮可见图形。缩放时保持视图中心。
- [web+rust] 手动、模型计划及 CLI 导出共用模板生成器。复用步骤不转移审批和文件。便携包 Edge 自动化验证了地图点选、导出模板在 CLI 首步等待审批、两步下载和清理。主工作台其他 TS 工具、内嵌 Web 与原生端执行路径保持原状。后续统一执行仍需覆盖更多参数和多输入工具。

## 第七阶段交付

- [web+rust] 独立 Web 可以手动编排或由宿主模型规划单个 GeoJSON 图层的 1–5 步顺序任务。缓冲区、质心、几何指标、凸包和几何修复均由 Rust 执行。服务端只接受工具名与缓冲距离，自行生成句柄及模板。模型无法指定路径、模板或提升权限。每个 L2 步骤独立审批。Web 工作台的其余工具继续使用 TS，Tauri 和原生内嵌入口未改。
- [rust-only] preview ID Tn 可按已完成的输出句柄读取几何与属性，支持在下一个检查点等待时查看。原 preview ID 返回格式保留。最多 10 个要素，序列化属性和几何分别限制 256 KiB 和 512 KiB。
- [web-only] 独立任务面板支持多层样本开关、缩放、平移、分步预览与下载。仅叠加相同且已知的 CRS。WGS84 以本地中心纬度修正经度显示比例，仅供快速检查，不能用于量测。手动模式无需模型，模型模式发送用户指令和首要素类型。
- [打包说明](../apps/gis-agent-standalone/README.md) 介绍 Windows x64 整合包。启动器使用内置 Node、Rust 和 GDAL，绑定回环随机端口并限制同源访问。普通 CLI 打包仍然可用。仅限本地测试，未完成再分发审查。主入口 JS 仍有构建体积告警。
- 回归包括 9 项 CLI 测试和 113 项 Web、TS 引擎、UI 及 Eval 测试。模拟模型验证三步任务、越界操作拒绝、逐步审批与重放保护。真实供应商、数据库、旧版 Windows 和两个桌面入口未重新验收。
- [整合包验证脚本](../scripts/test-spatial-harness-portable.py) 使用 Python Playwright 和 Edge。执行 `python scripts/test-spatial-harness-portable.py <本地整合包.zip>`。脚本在隔离目录直接运行包内 Node 启动器（--no-browser），由 Edge 打开本地页面，完成审批、两层叠加、下载、重载和清理。未验证 Windows 双击后系统默认浏览器唤起。

## 第五、六阶段交付

- [web+rust] 独立 Web 顶栏的 Rust 任务面板可使用独立 CLI 创建 GeoJSON 缓冲区和几何指标任务，审批、取消、预览、下载和删除。服务端用独立数据目录、工具白名单、检查点和版本号限制操作，任务执行默认关闭。[启动方式与限制](../apps/gis-agent-standalone/README.md)。既有 TS 工作台、Tauri 内嵌及原生内嵌入口保持原有行为。未统一全部 TS 工具、模型会话、数据库执行或 SSE 事件。
- [rust-only] 新持久任务在规划前记录输入文件 SHA-256，恢复前校验，旧任务维持原有恢复行为并提示。大文件每次恢复需额外读盘，不覆盖执行期间外部文件修改。preview 最多读取十条临时矢量产物属性，forget 只删除终态任务记录和指纹，保留用户文件。
- [web-only] 最多两个创建或执行请求并行，八个任务接口请求并行。结束后回收 Web 上传副本和缓冲的 UTM 中间文件，下载前保留最终结果。仅在用户确认后移除该任务和托管结果，不递归清空目录。文件系统操作与 SQLite 删除不是同一事务，进程异常退出可能遗留文件。面板按需加载。CLI 的任务列表仍是只读的。
- 验证使用第六阶段 Windows x64 完整运行包。CLI 9 项、独立服务 6 项通过，包含跨进程审批竞争、等长输入变化、结果采样、删除保护、旧版本拒绝、真实 GeoJSON 和 GeoPackage 输出。独立 Web 类型检查及生产构建通过。无头 Edge 验证 500 米缓冲、审批、属性样本、下载、取消、确认删除、原有 CLI 任务隔离。没有连接外部模型、远程数据库或执行桌面端全量回归。主 Web 入口仍有构建体积警告。

## 第四阶段交付

- [rust-only] 独立 CLI 新增 [持久任务](../crates/spatial-harness-standalone/README.md)。prepare 规划后停下，resume 按版本执行，支持单步、检查点审批、拒绝、暂停和取消。原有 run 保持一次性运行。任务快照和产物位于私有数据目录，输入文件仍按路径引用。原生内嵌应用继续使用现有会话，不自动写入独立任务库。
- [shared] 复用 AgentSession 和 ExecutionHost 的单步逻辑，不复制工具实现。独立宿主在执行前通过 SQLite 条件更新占用版本，每个任务另有进程锁。工具执行时不占用全局写事务。进程在执行中退出后标记 interrupted，无法自动判断外部操作是否成功，需检查输出并取消。模型请求在 prepare 时完成，尚未持久化的规划无法恢复。
- [web-only] 独立 Web 可通过 GIS_AGENT_RUNTIME_BIN 开启本机只读任务列表。仅回环服务允许启用，固定命令读取状态，无 HTTP 执行或审批入口。Web 工作台原有任务仍使用 TS 引擎。内嵌 Tauri 未引入子进程依赖。
- 验证包括 CLI 7 项、独立 HTTP 服务 4 项、独立 Web 类型检查和构建、Windows x64 Release 构建。独立包在隔离目录处理 15 万点，运行中请求暂停，Web HTTP 读取到 paused，新进程继续后第二步完成，第一步产物修改时间未变。另用无头 Edge 检查任务列表及刷新后从暂停变为完成。未使用真实模型或数据库写入。
- 后续重点为输入文件变化检测、任务保留与清理策略、跨任务资源限制、独立 Web 的 Rust 执行适配。当前暂停和取消均在步骤边界生效。

## 第三阶段交付

- [shared] 三个 Rust 入口统一使用 ExecutionHost。审批策略区分逐项确认、仅放行临时处理、全部放行，数据库回调独立注入。单步执行与连续执行共用状态机。兼容旧调用入口。模型省略 inputHandles 时优先采用已解析的 sourceHandle，避免把上一步产物替换成工作集首个图层。
- [rust-only] 原生端只给包含数据库工具的任务复制当前授权连接。CLI 的 doctor 列出缺少宿主执行器的五个工具，执行混合模板前检查完整计划。注册 63 个工具不代表本机都可运行。CLI 仍以本地文件为主。
- [web-only] Tauri 沿用宿主模型配置与会话权限，未接入数据库写入回调。独立 Web 仍用 TS 引擎。后续接入 Rust 应保留现有 HTTP、事件和审批协议，不能直接用一次性的 CLI 进程代替有状态会话。
- [shared] 几何指标流式写出时按批移动属性与几何，检查两者数量一致。单层 GeoJSON 由读取器直接选择首层，省去一次查询图层名的扫描。
- 离线回归包括 gis-agent 48 项、CLI 3 项及 Tauri 19 项。两个工作区 cargo check 通过。两项使用个人模型配置的测试改为显式启用，避免常规测试自动调用模型和执行模型选择的工具。Cargo 的 --offline 只限制包管理器联网。

### 百万点基准

在 Windows x64 上用 [测试脚本](../scripts/benchmark-spatial-harness.py) 生成一百万个带整数 ID 的点，对两个本地 Release 包交替执行 gis_calc_geometry。用 Python 3.10+ 和 psutil 运行 `python scripts/benchmark-spatial-harness.py <本地压缩包路径>`。解压和生成输入不计时，进程启动、GDAL 加载、读取、计算、写出和产物检查计时。每 20 毫秒采样一次进程工作集，进程退出后校验要素数和输出文件 SHA-256。只有本机点数据场景，不能推断面叠加、并发任务或远程库的性能。

| 版本 | 三轮耗时（秒） | 中位数（秒） | 三轮采样峰值（MiB） |
| --- | --- | ---: | --- |
| 第二阶段 | 16.791、14.568、16.996 | 16.791 | 99.2、98.9、99.9 |
| 第三阶段 | 16.434、13.999、13.785 | 13.999 | 99.0、98.8、99.3 |

六轮输出均为 1,000,000 个要素，文件 SHA-256 均为 `a69da29892849a4743b8747ed97696a1a95998c7d16aec8acb60027fbce6dd9e`。本机本轮耗时中位数降低 16.6%，工作集无明显变化。测试先运行新版再运行旧版，首轮有并行编译，未控制磁盘缓存，样本量小。

## 第二阶段交付

| 范围 | 已完成 | 仍需验证或补齐 |
| --- | --- | --- |
| [shared] gis-agent | 分离 registry、planning、execution、session、templates、approval 与 host。共享工具目录和运行状态，规划只传上下文，回写校验 runId。模板重放按注册风险下限执行，模型输出别名只解析一次，成功后才发布临时图层 | 数据库执行仍由宿主注入。尚未统一全部宿主能力及各工具的地理护栏 |
| [web+rust] 内嵌规划 | Tauri 和原生使用同一 PlanningHost / ModelHost，显式 ID 优先，其次选择宿主默认模型或首个启用项。未配置时支持本地规则，选定模型请求失败则停止。宿主凭证不放进会话 | 真实供应商、桌面交互和长任务取消仍需验收 |
| [web-only] Tauri | 按会话隔离运行锁，向 React 面板发送计划、审批、完成事件，纠偏后撤下旧审批。保存实际已完成步骤并重放。GeoJSON 预览复制前检查行数与序列化体积 | 独立 Web 继续使用 TS 引擎，尚未切换到 Rust。GIS 预览适配主要覆盖矢量 |
| [rust-only] 独立命令行 | [使用说明](../crates/spatial-harness-standalone/README.md) 和 [本地打包脚本](../scripts/package-spatial-harness.ps1)。支持直接工具、规则、模板和模型规划，可离线处理文件。独立配置与独立 Web 共用，DB Studio 不需要重复配置 | 无独立原生 GUI、跨进程审批恢复或数据库执行器。GDAL 运行时需先完成许可审查才能对外分发 |
| [shared] 数据预览 | Tauri database:query 限制 1,000 行及 16 MiB 行数组，原生保留 100,000 行及 512 MiB 默认预算。SQLite、PG 系和 MySQL 系读取时限制保留量，PG 与 MySQL 按行消费。Tauri 缓存共享查询结果。GDAL 预览在几何与属性对齐后才追加，超大几何提前截断 | 仍会消费剩余结果，预算不等于进程内存上限。部分驱动只在返回前截断，真实远程库及峰值内存基准待补 |

本阶段 Rust 测试覆盖 db-core 70 项、gis-core 61 项、gis-agent 47 项、Tauri 19 项、CLI 2 项，共 199 项。另有独立 Web、TS 引擎、UI 和 Eval 的 109 项测试通过。legacy Tauri 调试构建通过 check:win2012 导入表检查，未在旧系统实机启动。分包执行以复用已有 DuckDB 编译缓存。两个工作区 cargo check 和全仓 typecheck 通过。独立 Release 包解压到仓库外，使用隔离配置和系统 PATH 验证 doctor、图层检查、本地规则、审批阻断及 500 米缓冲。产物为单要素 GeoPackage，坐标系 EPSG:4326。CLI 和 Tauri 模型规划用本机模拟 HTTP 服务验证，CLI 非法计划停止执行。无真实模型调用或生产数据库写入。

## 第一阶段记录

### 首批实施进展

- 已抽出 db-core/src/sync.rs，Tauri 和原生共用同步实现。SQLite、PostgreSQL 系及 MySQL 系源按行消费，其他驱动暂走完整查询，仍有大结果内存风险。事务替换提交前核对行数。拒绝不支持事务的替换，非事务追加失败可能留下一部分写入。自动建表在传输前进行，失败可能留下新空表。
- 已抽出 gis-agent/src/approval.rs，双端按运行和检查点匹配审批。Tauri 会话复用内核的清单和运行 ID，关闭时释放 GeoJSON 缓存和自建输入。运行时参数修改暂不允许直接批准。
- 独立 Web 使用 model-config.ts 隔离持久化配置和环境凭证。用户显式录入的凭证仍按原配置格式存储。Rust CLI、Tauri 模型规划和预览预算的最新状态见第二阶段交付。
- 隔离测试覆盖 SQLite 1501 行、跨页失败、同表、空源、BLOB 及 SQLite 到 DuckDB 中途失败。网络数据库未执行写入测试。详见 [双端功能清单](parity-audit/feature-inventory.md)。

### 首批验证结果

| 验证范围 | 通过数量 |
| --- | ---: |
| db-core 单元测试（含 SQLite、DuckDB 回滚） | 69 |
| gis-agent 单元测试 | 31 |
| gis-agent 的 recent_features_live 与 spatial_harness_live | 13 |
| Tauri 宿主单元测试（含两个线程竞争同一检查点） | 17 |
| 桌面 Web 单元测试 | 141 |
| 独立 HTTP 服务、TS 引擎、UI 和 Eval | 109 |
| 合计 | 380 |

全仓 typecheck、桌面与独立 Web 构建、app-native 和 spatial-harness-standalone 的 cargo check 均通过。普通测试 exe 不带 legacy 参数，导入了 ProcessPrng。按 scripts/package-tauri.mjs 的 legacy RUSTFLAGS 单独构建当前 Tauri 调试程序后，check:win2012 导入表检查通过。未验证正式安装包及老系统实际启动。以下章节保留重构前的基线与后续计划。

## 1. 重构前的运行边界（历史基线）

对照 src-tauri/Cargo.toml 和 crates/app-native/Cargo.toml，两端直接共享 gis-core、db-core、ai-core、storage-core、gis-agent、map-export、remote-core、netdiag 八个本地 crate。Tauri 关闭 db-core 默认特性，原生端默认带 duckdb-bundled。gis-node 另接 gis-core。两个 Cargo 工作区仍要分开验收，不能用一次全特性编译代替。

| 入口 | 实际执行链 | 需要保留或补齐 |
| --- | --- | --- |
| Web 内嵌 | apps/desktop/src/gis-agent-plugin.ts → src-tauri/tauri-bridge.js:202,385 → sidecar.rs:467 的 invoke_ipc → native_ipc.rs:1684 → native_gis_agent.rs:457 | 该链路走 Rust。modelId 写入运行记录，实际选首个句柄调用 start_plan，未调用模型规划。另有 apps/tauri-sidecar/src/host/desktop-services.ts:1379 的 TS 实现，不能据此推断当前 Tauri 已接模型 |
| Rust 内嵌 | crates/app-native/src/main.rs:16480,18254 → AgentSession → ai-core、逐步执行与 DB 回调 | 已能复用宿主 AI 设置和规则规划。保留原生绘制、后台执行、用户授权和现有状态 |
| Web 独立 | apps/gis-agent-standalone/src/server.ts → packages/gis-agent 的 TS 引擎 → 共享 React 工作台 | 已有 HTTP、模型设置、会话及打包入口。继续提供可用独立产品，保留 Node/Docker 部署 |
| Rust 独立 | crates/spatial-harness-standalone/src/main.rs:7–83 → 工具描述符 | 目前仅查询状态和工具，没有创建会话、规划和执行。ready 只代表工具注册可读 |

**建议决策**：先让 Rust 内嵌、Tauri 和 Rust CLI 复用同一套执行服务。保留现有 Web 独立版作为图形入口。等同一批任务的输出、审批、事件和取消行为都对齐，再决定是否让 Node 转发给 Rust。首期不再开发另一套 GUI，也不要求桌面启动本地 HTTP 服务。

## 2. 风险清单与验证用例

以下是静态代码证据。涉及并发、耗时、峰值内存或真实数据后果的判断需要实验确认。P0 表示优先阻止错误写入或错误授权，P1 表示功能正确性和资源边界，P2 表示按测量结果优化。

### P0，先隔离可能的错误写入

1. **[web-only] 同步取一页就结束，替换可能丢数据。** DataSyncPanel.tsx:94–108 传 pageSize=500，contracts.d.ts:313 约定返回 sourceRows、insertedRows、columns。native_ipc.rs:1261–1326 预览只回计数，面板却读取 preview.source.columns。执行将页大小当成总量，仅一次 LIMIT，返回 rowsTransferred 等不同字段。replace 先 DELETE 再读源、另行恢复脚本，未见跨这几步的统一事务。预览本身也可能先报错，不能断言线上已发生丢数。
   - 先补真实 IPC 请求和响应契约测试，包括预览列、计数开关、空值和失败。对不能安全完成替换的驱动，在删除前明确拒绝，不能静默转追加。检查同源同表、字段映射、目标约束和权限。
   - 把同步从预览查询分离。源端一致性快照或单游标分批读，目标端同一连接事务内批写、核对、提交。无法长事务时用暂存表和该驱动支持的原子切换，先证明不破坏索引、外键和权限。不得直接拼通用 LIMIT/OFFSET 跨驱动。只报告已提交数量。
   - 隔离库覆盖 0/499/500/501/1501 行、重复值、宽行、源读取失败、第二批失败、取消。失败时旧目标内容逐行不变，追加不重不漏。空源替换明确显示将清空，按产品确认流程处理。Rust 原生不直接走此 IPC，今后仅复用已验收的同步服务。
2. **[web-only → shared] 审批可能作用到错误步骤。** gis-agent/src/lib.rs:1480 创建 cp-UUID，native_gis_agent.rs:560–597 却按整数下标解析，失败默认索引 0，预先记录 resolved，modified 也只传 bool。packages/shared/src/ipc-contracts.ts:394 允许 modifiedArgs。旧 run 还能通过 session 找到当前计划。
   - 在内核新增按 session、run、checkpoint ID 和当前等待状态校验的入口，保留下标包装供旧调用者过渡。修改参数需重新验证工具参数、授权、输出路径和风险，风险变化重新审批。未支持的修改返回明确错误。原子消费后再记事件，重复请求不得重复执行。
   - 测试未知 ID、过期 run、跨会话、并发双击、拒绝、修改、连续两个检查点。检查工具调用次数和最终输出，并校验快照、事件与 UI 一致。

### P1，先修复可观察的行为

| 位置与证据 | 最小变更与回归要求 |
| --- | --- |
| [web-only] native_gis_agent.rs:254–310,384–455 和 gis-agent/src/lib.rs:426–461。空会话首个 GeoJSON 外部和内部均为 L1，第二次 insert 把完整要素集覆盖为 registeredHandle。临时文件写错被忽略，关闭只移除 sessions | 内核分配唯一句柄，别名映射与数据独立存储。写成功后才注册，失败撤销临时产物。先检查活跃会话再查缓存。关闭时取消并等待任务，释放缓存、授权和本会话拥有的临时文件，保留原文件与用户导出。运行日志按明确保留策略处理。测试首层预览/导出、混合文件和 PostGIS、写失败、关闭后读取 |
| [web+rust] native_gis_agent.rs:475–554,560–639 以计划错误和检查点数量推断结果，空输入可报 completed，审批后未同步 RunState.status/checkpoints。app-native/src/main.rs:2243–2260 后台整份会话回写 | 由内核产生运行状态及递增事件序号，宿主只投影。无输入按工具要求判断，区分模型失败、工具失败、等待审批、取消和完成。迟到结果校验 run 和版本，不能覆盖新任务。断线重放、拒绝后继续、暂停再恢复、取消后迟到都要测 |
| [shared] gis-agent/src/lib.rs:1446–1465 依赖失败时，仅所有依赖都失败且无输出句柄才进入跳过分支。声明了输出但失败的上游可能放行下游 | 明确必需数据依赖和可选检查依赖，以成功物化的句柄为准。先用现有模板确认语义。覆盖单失败、混合成功失败、跳过、同名旧句柄和可选检查，证明失败链不触发写入 |
| [shared] gis-agent/src/harness.rs:637–677 三类 BlockWithHint，lib.rs:1500–1522 通用执行只按 BBOX_DISJOINT 阻断，:1873 另有缓冲近似降级。TS engine.ts:826,1195 有自动重投影 | 为每个工具列出允许自动修复、必须拦截和已有近似降级。修复后重新检查，记录投影与精度。保留已验证的 UTM 路径，禁止把所有提示直接改成失败。用同 CRS、混合 SRID、经纬度米制缓冲、范围不相交验证几何和提示 |
| [web-only] server.ts:87–94,123–150,457–474 合并环境与文件后整份写回。仅修改模型也可能把环境密钥落盘，改地址还可能沿用旧密钥；温度 0 被默认值替换 | 分开持久化配置和运行时有效值，密钥绑定提供方及服务地址。修改地址需重新授权。写失败保持旧内存配置，显式清除和留空保留分开。测试落盘内容、脱敏、地址变化、温度 0 |
| [shared] storage-core/src/lib.rs:1243–1251 相同配置使用固定 name.tmp，并发写可能冲突 | 先验证同文件并发路径。唯一同目录临时文件、串行化读改写、平台安全替换。故障注入覆盖磁盘满、文件被占用、写入中断和旧 JSON 兼容，不能丢上一个有效版本 |

## 3. 性能优化按可测量的瓶颈安排

| 优先级 | 代码证据 | 方案与观测 |
| --- | --- | --- |
| P1 [shared] | db-core/src/postgres.rs:375–426 先 simple_query 收集所有消息再限行。sqlite.rs:110–115 也默认采用内核字节上限。native_ipc.rs:845 只传行数，db-core/src/lib.rs:57–58 默认 512 MiB | 新增 PreviewBudget，保留旧 API。Web 普通查询默认 1000 行、16 MiB，原生保留 10 万行、512 MiB 默认及独立配置。逐驱动接入，PG 使用流式消息消费，超限后仅按需要计数或排空，保留多语句最后结果、命令副作用、空值与错误。未知省略数不能报 0。完整导出独立流式写，严禁直接放大预览限制 |
| P1 [web-only] | native_ipc.rs:67–82,858–865 锁内深拷贝结果，再转 Value 和字符串。native_gis_agent.rs:255,390 复制完整 features 后截断，:475–501 在全会话锁内执行工具 | 查询缓存用共享只读结果、字节与条目双限制，序列化保持字段兼容。预览只复制请求范围，保留完整导出。注册表仅查找会话，单会话串行，阻塞 GDAL 进有界工作队列，取消走独立信号。测小任务被长任务阻塞的时间、峰值内存和关闭后留存 |
| P1 [shared] | gis-core/src/gdal_ffi.rs:1265–1308 在扩大 WKB 缓冲、解析并追加后检查字节预算。WKB 大小也不等于 JSON 体积 | 分开解码预算与传输预算，扩容前检查单个超大几何，保留属性和几何行对齐。单条过大给出提示和导出路径。测试精确边界、首条超限、无几何、流式批次取消。Web 和原生都显示采样或截断 |
| P2 [rust-only] | app-native/src/main.rs:16491–16510,18264–18270 每步克隆连接、会话，规划也复制会话 | 先测长历史下的分配，再改为后台持有会话，UI 接收变更和只读视图，模型仅接收必需上下文。DB 调用时重查授权。对比帧时间和取消延迟 |
| P2 [shared] | ai-core/src/lib.rs:115,176,219 多处创建 HTTP 客户端 | 仅在测得重复建连明显时，按代理、TLS 与提供方隔离复用连接池，每请求独立认证和超时。用本地模拟服务测连接数、首次响应和切换配置 |

基准固定机器、release 构建、数据种子和驱动版本。各跑冷热基线，预热后重复至少 20 次记录中位数、P95、进程峰值工作集、首批耗时及输出校验。使用百万窄行、少量超宽行、单个复杂多边形、十万要素、两个并发会话和长历史。先记录基线波动再设门槛；没有实测收益不合入纯性能改写。

## 4. Spatial Harness 的独立与嵌入设计

### 一个执行服务，配置由宿主负责

先在 crates/gis-agent 内增量拆模块，保持 AgentSession 的公共方法、序列化格式和上层调用可用。等 CLI 与桌面都验证接口后再决定是否拆 crate，避免一开始就迁移所有依赖。

| 模块 | 职责与改造入口 |
| --- | --- |
| registry | 汇总工具名、风险、输入、输出、所需能力、执行层级。合并 lib.rs:62–73、1237、2485 的重复判断。先生成新旧对照表并验证每个已实现工具有执行分支，再移除旧清单。分别报告已注册、已实现、当前可用和不可用原因 |
| planning | 拆出上下文构造、模型请求、计划解析和校验。lib.rs:970 现直接收 storage_core::AiModelSettings，改成宿主适配器调用 ai-core，内核只收规划请求与结构化结果。保留规则、模板、模型三类来源并记录实际使用来源 |
| runtime | 以 lib.rs:1399 的逐步执行为基础，一个会话单写者负责句柄、步骤、审批、血缘、历史和事件。Tauri 不再平行维护可变的 SessionState.harness 和 agent.harness。快照来自同一状态，事件提供 runId、seq、stepId 和可重试错误码 |
| host | 模型服务、DB 执行器、工作区、事件接收器按需传入。优先复用 DbToolExecutor，DB 凭证留在宿主。目录、文件选择器、HTTP、egui、Tauri 类型只在适配层。后续可将 ai-core 与 storage-core 的直接调用移入默认适配器 |
| tools | 继续复用 vector_tools、spatial_sql、micro_op、cartography、gis-core、map-export。工具只返回结果、告警与产物，由 runtime 统一登记。先迁一个只读工具和一个临时产物工具验证，不批量重写算法 |

建议统一调用顺序为 capabilities → create_session → add_inputs → start_run → events/snapshot → resolve_checkpoint 或 pause/resume/abort → close_session。业务层以类型化命令执行，边界转换为现有 IPC、HTTP、CLI DTO。新字段可选，旧字段做兼容映射，客户端迁移完成再移除。运行开始立即返回 runId，重任务在后台进行。必须先验证各宿主现有订阅、轮询与同步返回约定，切换时保留兼容入口。

### 配置和能力矩阵

| 场景 | DB Studio 内嵌，Web 和 Rust | 独立 Web / Rust CLI |
| --- | --- | --- |
| 已有模型 | 当前会话明确选择的宿主 modelId 优先，否则宿主默认；只展示模型选择和“打开系统模型设置”。宿主解析密钥并执行请求，禁止额外写一份配置 | 使用独立配置目录和当前配置档，提供配置、测试连接、清除凭证。CLI 支持环境变量与交互式录入，避免 key 出现在命令参数里 |
| 无模型 | 允许规则、手动工具和已有模板；模型任务提供设置入口 | 首次启动可跳过设置，展示无模型可用功能。自然语言模型任务返回 MODEL_NOT_CONFIGURED，不伪报成功，不静默改用另一模型 |
| 模型请求失败 | 保留当前上下文并给出重试或明确选择规则模式，标出实际规划来源 | 一致。显式指定的模型不存在时不自动换提供方。保留现有自动回退的兼容模式并明确提示，默认策略变更单独验收 |
| DB 和 PostGIS | 通过连接 ID 按会话授权，读写分开，执行前重新检查撤销和连接状态 | 默认文件工作区，可选独立连接与授权，不扫描或继承 DB Studio 连接。没有 DB 适配器时仅禁用相应工具 |
| GDAL、投影、制图 | 由安装包定位资源并探测可用驱动 | 检查随包资源或用户指定环境，分别报告缺失项。无模型、无 GDAL、无 DB 是三种独立状态 |
| 工作区与历史 | 由宿主提供项目目录和已有历史；保留旧模板、句柄和审批语义 | 独立目录，按工作区、会话划分临时产物。模板可显式导入导出，导入后重新绑定文件与连接，禁止携带凭证和历史授权 |
| 审批 | 对齐 L1/L2/L3 和既有 autoApproveTempSteps、autoApproveAllSteps 的实际语义，先对照测试再迁移 | 交互式展示风险和目标。无人值守遇未授权步骤明确返回等待或拒绝，不能模拟批准。首期不承诺进程退出后可恢复审批 |

**独立配置兼容方案**：server.ts:123–145 现有文件非空字段优先，环境变量补缺。旧版保持此顺序，诊断界面显示生效来源。新版采用命名配置档，可显式选择环境托管模式，此时 GIS_AGENT_* 优先于兼容 OPENAI_*，受托管字段只读。共用非敏感字段的版本化 schema，凭证只保存引用；桌面可用系统凭据库，容器可用注入密钥。旧明文配置只读兼容，用户确认迁移且验证新凭据可用后再清除旧值。配置损坏提示修复，不能静默改连其他服务。嵌入模式完全不读取独立配置。运行中切换模型对下一次规划生效；授权撤销立即生效。

**独立 CLI 第一版建议**：兼容现有 --info、--list-tools、--json；新增 doctor、config test、run --tool、run --template 和 run --prompt。先交付无需模型的“加载文件 → 检查 → 生成临时结果 → 明确批准导出”闭环，再接入模型。JSON 模式标准输出只写协议，日志到标准错误，非交互不等待回车，区分配置缺失、等待审批、工具失败和取消。真实独立验收在没有 DB Studio 用户目录、没有 Node 的干净机器上跑 Rust CLI；Web 独立版另验 Node 和 Docker，不混淆发行依赖。

### 迁移取舍

- 只差一层 UI 时复用独立 Web 工作台。只有明确需要纯原生独立窗口时，再从 app-native 提取可复用面板。避免在 CLI 中引入整个桌面应用。
- TS 引擎目前有自动投影、模型和会话路径。先用相同输入、固定模型回复及授权脚本对照 Rust，规范化 UUID、时间和临时路径后比较工具顺序、风险、句柄、CRS、行数、几何容差、血缘和产物。不能用工具数量相等证明行为等价。
- 若最终收敛到 Rust，优先试验由 Node 管理本地 Rust 子进程，保留原 HTTP 和 React 接口。先评估启动耗时、进程退出、离线打包与 legacy 支持。仅对纯规划或隔离只读任务做双跑，写入、外部模型请求及审批只执行一次。若额外部署成本过高，保留 TS 适配路径和同一契约测试。

## 5. 建议实施顺序与回退

| 批次 | 交付及放行条件 | 回退边界 |
| --- | --- | --- |
| 0 [web+rust] | 先补针对当前问题会失败的测试，留存旧 DTO、配置与模板样本，记录性能基线。每个缺陷独立复现 | 仅测试和基准，无用户数据变动 |
| 1 [web-only] | 同步修复、审批匹配、GeoJSON 生命周期分别提交。先验证错误路径，再放开写入 | 不回退到已知会误写的路径，无法安全执行时禁用对应危险操作并返回原因 |
| 2 [shared] | 依赖与护栏矩阵、注册表对照、统一状态及按 ID 审批。Rust 原生和 Tauri 先后接入，宿主返回格式保持兼容 | 新会话按宿主开关选实现，运行中不切换，不重放写操作 |
| 3 [web+rust] | 模型适配器、独立配置、CLI 无模型闭环、模型规划逐项验收。Tauri 用模拟服务验证 modelId 真正生效 | 保留旧配置读取和原独立 Web 入口，回退不删除工作区 |
| 4 [shared] | 按驱动上线查询预算与流式读取，再按基准推进 GDAL 和缓存。性能改动独立提交 | 单驱动回退，保留端侧预算与截断提示 |
| 5 [web+rust] | 独立 Web 是否改用 Rust 按契约覆盖、发行体积、兼容性和实际性能单独决策 | 保留 TS 运行时直到差异清零或已明确接受 |

### 验收与本次已验证范围

本轮在基线源码运行以下两项，Rust 单测 29 通过，Vitest 12 文件 101 通过。它们只提供已有行为基线，不覆盖上述所有问题。

~~~powershell
cargo test --offline --manifest-path crates/Cargo.toml -p gis-agent --lib --quiet
pnpm exec vitest run --pool=threads packages/gis-agent/src tests/spatial-harness-eval/runner.test.ts apps/gis-agent-standalone/src/server.test.ts
~~~

后续每批按影响范围执行以下门禁，并附差异、性能数据、失败语义与回退记录。

~~~powershell
cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native -p spatial-harness-standalone
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path crates/Cargo.toml -p db-core -p gis-core -p gis-agent --lib
cargo test --manifest-path src-tauri/Cargo.toml --lib
pnpm run typecheck
pnpm run build
pnpm run test
pnpm run check:win2012
~~~

另补实际变更 crate 的测试、独立包启动检查、双端 UI 冒烟、隔离数据库故障注入和真实 GDAL 样例。真实模型测试使用单独授权的配置，常规回归使用录制的脱敏响应或本地模拟服务。保留 WebView2 109、Node 18、release.lto=false 和 build-override.strip=none。对未同步的功能登记 docs/parity-audit/feature-inventory.md。此次未执行完整构建、真实数据库写入、真实模型调用、GUI 端到端或性能基准，不能据此宣称零回归或具体提速。
