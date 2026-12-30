# DB Studio 功能点全量清单（权威基准 · 双端统一）

本清单是 DB Studio **web 版**（Rust + React / Tauri，含 Windows Server 2012 R2 `legacy` 通道）与 **rust 版**（`eframe` + `egui` + `wgpu` 原生版）统一的功能基准，基线 `main@71d74c2`（0.1.79）。A–K 为旧版 185 项权威基准（`docs/parity-audit/test-report.md` 逐项追踪，含后续补录 E15），L–P、R 为多引擎与商业化扩展，S–U 为 2026-12-26～28 新增能力（Phase 1–4 产品迭代、矢量预览/MapLibre、Spatial Harness V2/ReAct/WhiteboxTools），Q 为双端差异与待补齐项；全部条目已按当前双端源码与 git 记录核对。

- 基准源码：`apps/desktop`（含 `src/vendor` 编译外壳与 React 叠加层）、`packages/*`、`src-tauri`、`apps/cli`、`apps/gis-agent-standalone`；`crates/app-native`、`crates/db-core`、`crates/gis-core`、`crates/gis-agent`、`crates/map-export`、`crates/storage-core`、`crates/remote-core`、`crates/netdiag`；旧版基线 `.cache/main-worktree/apps/desktop/src` 与 `db-studio-desktop.exe`（0.1.54）。
- **双端列约定**：`归属` = `[shared]` / `[web+rust]` / `[web]` / `[rust]`；`web 版` / `rust 版` = `✅` 已实现、`⚠️` 部分实现或存在接入/能力限制、`➖` 隐藏或暂缓、`N/A` 不适用。行为语义与数据格式双端一致，性能/容量阈值按端配置（见 [双版本长期维护规范](../dual-edition-maintenance.md) §3）。
- 所有章节统一 6 列：`ID | 功能点 | 归属 | web 版 | rust 版 | 说明 / 来源`。

## A. 桌面外壳 / 全局导航 / 通用组件

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| A01 | 原生顶部菜单 / 更多菜单 | [web+rust] | ✅ | ✅ | `web` 版 Phase3 顶栏 + 「更多 ▾」（Spatial Harness、ER 图/RBAC/扩展对象/事务、模型设置/地图配置/高清出图、远程终端·FTP/网络诊断）；`rust` 版原生菜单栏含 File/Edit/View(5 工作区)/Window(Spatial Harness (65 工具)/AI 助手/BI/关闭抽屉) + 顶部 Command Palette(Ctrl+K)/Task Center 按钮、1px 分组分隔线与无边框标题条；`src-tauri/src/menu.rs` 保留标准 Tauri 编辑/视图/窗口菜单 |
| A02 | 品牌栏 | [web+rust] | ✅ | ✅ | Logo + DB STUDIO + 当前工作区面包屑 |
| A03 | Phase3 顶部工具栏 | [web+rust] | ✅ | ✅ | `web` 版 `Phase3Launcher` 13 按钮（主题/索引诊断/图层体检｜备份/结构同步/数据同步/表设计｜自动化/图表/模型设置/地图配置/高清出图/审计与诊断）+「更多 ▾」；`rust` 版 `render_top_bar` 已对齐顺序、1px 竖向分隔线、1px 边框锐度并提供 Command Palette(Ctrl+K) 与 Task Center 入口 |
| A04 | 主题切换 | [web+rust] | ✅ | ✅ | 浅色 / 深色护眼主题切换，全局色板、卡片、表格、语法高亮同步 |
| A05 | 工作区切换 | [web+rust] | ✅ | ✅ | `web` 版 3 顶栏 Tab（SQL 查询 / GIS 交换 / Mongo 文档）+「更多 ▾」全屏挂载 `RemoteNetDiagOverlay`（远程终端·FTP、网络诊断），46px 垂直居中；`rust` 版 5 工作区（SQL 编辑器 / GIS 交换 / Mongo 文档 / 远程终端·FTP / 网络诊断），切换工作区自动收起 Spatial Harness |
| A06 | 主侧栏 | [web+rust] | ✅ | ✅ | 连接区与对象浏览器同栏；宽度与分隔高度可拖拽并持久化（`ui-layout.json`，220–480 / 110–1200）；5 工作区共用全局侧栏状态；连接切换时清理旧元数据并显示加载态（含 `data-connection-id`） |
| A07 | 全局底部状态栏 | [web+rust] | ✅ | ✅ | 连接状态 / 当前工作区状态 |
| A08 | Toast 消息 | [web+rust] | ✅ | ✅ | 顶部悬浮；复制、导出、连接测试、只读拦截、空 SQL 等触发；自动消失 |
| A09 | 居中确认弹窗 | [web+rust] | ✅ | ✅ | 高危 SQL / 生产写入 / 删除连接 二次确认，遮罩阻挡背景操作 |
| A10 | 通用右键菜单 | [web+rust] | ✅ | ✅ | 紧凑 26px 行、分组分割线、危险项红色、快捷键右对齐 |
| A11 | 图标体系 | [web+rust] | ✅ | ✅ | Lucide 风格线性图标：Database/Moon/Sun/Clock/Archive/Map/Table/Sliders/Activity/Search 等 |
| A12 | 滚动与字体 | [web+rust] | ✅ | ✅ | Segoe UI + Microsoft YaHei；JetBrains/Cascadia/Consolas 等宽；统一细滚动条 |

## B. 数据库连接管理与表单

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| B01 | 连接列表展示 | [web+rust] | ✅ | ✅ | 左侧连接区显示全部已保存连接，超长滚动 |
| B02 | 连接卡片内容 | [web+rust] | ✅ | ✅ | 数据库图标、名称、endpoint/path 副标题 |
| B03 | 选中 / 悬停态 | [web+rust] | ✅ | ✅ | 选中浅绿背景；悬停显示快捷图标 |
| B04 | 快捷操作 | [web+rust] | ✅ | ✅ | 测试连接 / 编辑 / 删除 三个图标，带 tooltip，红色删除 hover |
| B05 | 新建连接入口 | [web+rust] | ✅ | ✅ | 侧栏 + 按钮 / File 菜单 / 空状态入口 |
| B06 | 新建默认值 | [web+rust] | ✅ | ✅ | 名称「本地 PostgreSQL」、类型 PostgreSQL、127.0.0.1:5432、postgres/postgres、TLS disable |
| B07 | 编辑回填 | [web+rust] | ✅ | ✅ | 回填连接字段；密码/隧道凭据留空表示保留；标题切为编辑 |
| B08 | 引擎与默认端口 | [web+rust] | ✅ | ✅ | PostgreSQL 5432、MySQL 3306、MariaDB **3306**、SQL Server 1433、Oracle 1521、MongoDB 27017、SQLite 文件；扩展引擎端口见 O06（其中 23307 仅为本地 Docker MariaDB 宿主映射端口） |
| B09 | PostgreSQL 字段 | [web+rust] | ✅ | ✅ | 主机/端口/默认数据库/用户名/密码/TLS/SSH |
| B10 | MySQL / MariaDB 字段 | [web+rust] | ✅ | ✅ | 同上；TLS 模式支持 |
| B11 | SQLite 字段 | [web+rust] | ✅ | ✅ | 数据库文件路径 |
| B12 | SQL Server 字段 | [web+rust] | ✅ | ✅ | 默认实例字段 +「加密连接」「信任服务器证书」复选 |
| B13 | Oracle 字段 | [web+rust] | ✅ | ✅ | 服务名 / 用户名 / 密码 / 端口 |
| B14 | MongoDB 字段 | [web+rust] | ✅ | ⚠️ | URI 密码框 + 默认数据库(可选) + 安全存储说明；双端配置目录统一为 `LocalStore::default_dir()`（`%APPDATA%/db-studio-next`），`web` 端由旧 DPAPI `connections.enc` 非破坏性迁移；`rust` 版仍为明文 `connections.json`（仅团队导出包脱敏，见 Q05） |
| B15 | 密码显隐 | [web+rust] | ✅ | ✅ | 眼睛图标切换 |
| B16 | TLS 模式 | [web+rust] | ✅ | ✅ | 4 档文案：不使用 TLS（明文）/ TLS（不校验服务器证书）/ TLS + 校验证书链 / TLS + 校验证书链与主机名；动态说明；require 警告；verify-ca/full 的 CA PEM 文本域 |
| B17 | SSH 隧道表单 | [web+rust] | ✅ | ✅ | 复选框 + SSH 主机/端口/用户名/已核验主机指纹/认证方式/密码或粘贴私钥/口令 + 安全说明 |
| B18 | 表单提示 | [web+rust] | ✅ | ✅ | 必填星号、label、placeholder、底部安全存储 info alert |
| B19 | 测试连接 | [web+rust] | ✅ | ✅ | 表单内测试按钮、loading、成功/失败 Alert；密码全角/TLS 版本/端口/认证失败智能诊断 |
| B20 | 保存 / 取消 | [web+rust] | ✅ | ✅ | 保存后刷新列表并激活；取消不改配置 |
| B21 | 删除连接确认 | [web+rust] | ✅ | ✅ | 居中二次确认，删除后选中回退、Toast 提示 |
| B22 | 持久化 | [web+rust] | ✅ | ⚠️ | 连接配置统一落盘 `%APPDATA%/db-studio-next`（非破坏性旧版迁移 + 损坏备份恢复/连接复制）；`web` 本地加密/DPAPI 迁移，`rust` 明文 JSON，团队导出包脱敏（见 Q05） |

## C. 左侧对象浏览器

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| C01 | 头部操作 | [web+rust] | ✅ | ✅ | 折叠/展开控件、刷新按钮 |
| C02 | 过滤输入框 | [web+rust] | ✅ | ✅ | 过滤对象 / Schema；右侧快捷键提示 |
| C03 | Ctrl+P / Ctrl+K 搜索 | [web+rust] | ✅ | ✅ | Ctrl+P 聚焦侧栏对象过滤输入框；全局对象搜索弹窗由对象树头部、树右键与 Edit 菜单打开；Ctrl+K 为全局命令面板（A1/S01），与 Ctrl+P 不冲突 |
| C04 | 树层级 | [web+rust] | ✅ | ✅ | 连接 → 当前数据库 + 其它数据库 → Schema → Tables/Views/Functions |
| C05 | 默认展开策略 | [web+rust] | ✅ | ✅ | 只展开连接与当前数据库层，Schema/Tables 默认折叠，不自动展开全树 |
| C06 | 表懒加载分组 | [web+rust] | ✅ | ✅ | 字段 / 索引 / 外键 / 分区，按需加载，带失败提示 |
| C07 | 行样式 | [web+rust] | ✅ | ✅ | 24px 树节点、16px 图标槽、箭头、缩进、长名截断 |
| C08 | 连接节点菜单 | [web+rust] | ✅ | ✅ | 新建 SQL、搜索对象、测试/编辑连接、刷新、备份/恢复、结构同步、删除连接 |
| C09 | 数据库节点菜单 | [web+rust] | ✅ | ✅ | 新建 SQL、搜索对象、返回默认数据库、备份/恢复、结构同步、PG 扩展/VACUUM/REINDEX、MySQL PROCESSLIST/FLUSH、复制库名、刷新 |
| C10 | 同实例多数据库 | [web+rust] | ✅ | ✅ | 懒加载并切换其它数据库；当前库提示；切回默认库 |
| C11 | Schema 菜单 | [web+rust] | ✅ | ✅ | 新建 SQL、新建表、PostGIS 新空间表草稿、修改所有者、复制 Schema 名、刷新 |
| C12 | 表分组菜单 | [web+rust] | ✅ | ✅ | 新建表、PostGIS 空间表、导入数据、刷新表列表 |
| C13 | 表节点菜单 | [web+rust] | ✅ | ✅ | 查询前 100 条、查看字段、转储 SQL/结构 SQL、打开表编辑数据、设计表、空间结构(空间处理器/索引诊断/添加几何列/创建空间索引/添加约束)、新窗口 SELECT、导入、传输数据、权限、复制、重命名、复制表、维护、清空/删除、刷新 |
| C14 | 视图节点菜单 | [web+rust] | ✅ | ✅ | 查询前 100 条、查看定义、设计/重命名/删除、复制、刷新 |
| C15 | 函数节点菜单 | [web+rust] | ✅ | ✅ | 查看函数定义/SQL 草稿、复制名称、刷新 |
| C16 | 节点交互 | [web+rust] | ✅ | ✅ | 单击选择/加载列；双击预览前 100 条；键盘 Enter；右键选中态 |
| C17 | 过滤行为 | [web+rust] | ✅ | ✅ | 按表/视图名/字段名实时过滤，保留祖先链，无匹配空态 |
| C18 | 刷新行为 | [web+rust] | ✅ | ✅ | 清除字段/外键/索引/分区缓存后重新拉取 |

## D. SQL 工作台

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| D01 | 工作区头 | [web+rust] | ✅ | ✅ | 图标 + 「SQL 查询」+ 副标题 + 右侧工作区切换 |
| D02 | 连接工具栏 | [web+rust] | ✅ | ✅ | 查询连接（名称 · engine）、数据库、Schema、环境标签（默认/开发/测试/生产）、只读锁 |
| D03 | 工具栏动作顺序 | [web+rust] | ✅ | ✅ | 新建查询、执行/取消、打开 SQL、保存、格式化、查询构建器、导出（自定义分隔符/JSON/NDJSON/表头/BOM 对话框 [rust]）、执行并导出(NDJSON)、空间预览、AI 助手、历史、执行计划、会话、片段、图谱(Neo4j)、刷新 |
| D04 | 执行状态 | [web+rust] | ✅ | ✅ | 运行中禁用/加载、取消查询、只读锁红色/黄色图标与「只读锁」文本 |
| D05 | 窄屏自适应 | [web+rust] | ✅ | ✅ | 宽屏单行，窄屏自动换行不挤压/不竖排 CJK |
| D06 | SQL 标签页 | [web+rust] | ✅ | ✅ | 多标签、active 状态、连接名、脏标记、关闭 ×、新建 +、溢出滚动 |
| D07 | 标签右键菜单 | [web+rust] | ✅ | ✅ | 重命名、新建查询、复制标签页、关闭、关闭其他、关闭右侧、关闭所有 |
| D08 | 标签双击重命名 | [web+rust] | ✅ | ✅ | 弹窗修改标题 |
| D09 | SQL 编辑器 | [web+rust] | ✅ | ✅ | 行号栏、等宽字体、20px 行高、当前行高亮/选区、自动换行关闭、横向滚动 |
| D10 | 语法高亮 | [web+rust] | ✅ | ✅ | 关键字、函数、字符串、标识符、数字、注释、操作符；SQL/PostgreSQL 方言，并支持 Cypher(Neo4j) 与 Redis 命令行高亮 |
| D11 | 美化格式化 | [web+rust] | ✅ | ✅ | Ctrl+Shift+F；支持选区；保持字符串/注释 |
| D12 | 注释切换 | [web+rust] | ✅ | ✅ | Ctrl+/；空行保持；取消注释 |
| D13 | 查找替换 | [web+rust] | ✅ | ✅ | Ctrl+F / Ctrl+H；匹配计数、上一个/下一个、区分大小写、替换当前、全部替换、Esc 关闭 |
| D14 | 智能补全 | [web+rust] | ✅ | ✅ | Ctrl+Space 或输入 ST_ 触发；表名/字段/关键字/PostGIS 函数；`web` 源码编辑器另含 Cypher 补全 |
| D15 | 编辑器右键菜单 | [web+rust] | ✅ | ✅ | 运行 SQL、查找/替换、格式化、注释、大小写、复制/剪切全部、清空 |
| D16 | 选中部分执行 | [web+rust] | ✅ | ✅ | 有选区仅执行选区；无选区执行全文；头部显示选区字符数 |
| D17 | 多语句执行 | [web+rust] | ✅ | ✅ | 按分号/字符串安全拆分；逐条执行；错误中断；多结果集 Tab（结果 1/结果 2） |
| D18 | 风险与安全 | [web+rust] | ✅ | ✅ | 只读锁拦截写/DDL 并 Toast 警告；高危 SQL / 生产写入弹居中确认；取消不执行 |
| D19 | 查询预览上限 | [web+rust] | ✅ | ✅ | 按端配置：`web` 默认预览 1,000 行 / 16 MiB（HTTP 驱动与流式导出），`rust` `query_limit = 100_000`、`PREVIEW_MAX_ROWS = 100_000` / `PREVIEW_MAX_BYTES = 512 MiB`；两端均显示真实总行数、已预览行数与省略提示条 |
| D20 | 空 SQL / 无连接 | [web+rust] | ✅ | ✅ | 输入空 SQL 或未选连接时警告 Toast，不执行 |
| D21 | 取消执行 | [web+rust] | ✅ | ⚠️ | 运行中按钮变「取消查询/取消执行」；`web` 端中止任务并按需调用服务端取消，`rust` 端 `cancel_active_query` 仅调用 Tokio `AbortHandle::abort()`（`db_core::cancel_query` 支持 ClickHouse/Trino 服务端终止，但未由此入口调用） |
| D22 | 执行并导出 | [web+rust] | ✅ | ✅ | 流式导出完整查询结果：`web` 走 `exportQueryNdjson`（NDJSON），`rust` 走流式 CSV/NDJSON 与表头分隔导出，而非仅当前预览 |
| D23 | 打开/保存 SQL | [web+rust] | ✅ | ✅ | 文件选择器读取 .sql/.txt 到当前 tab；保存当前 tab 并提示 |
| D24 | 结果工具栏 | [web+rust] | ✅ | ✅ | 快速筛选与范围提示、匹配 X / Y 行、NDJSON / MD / INSERT 快捷复制（按能力门控）、自定义分隔符/JSON/NDJSON/表头/BOM 导出对话框（`rust`）、行/列/耗时统计（`QueryMetricsBar`） |
| D25 | 结果表格样式 | [web+rust] | ✅ | ✅ | 28px 表头、26px 行高、细边框、斑马纹、行号列、表头 sticky、hover 高亮 |
| D26 | 列宽拖拽 | [web+rust] | ✅ | ✅ | 表头右边缘 7px 热区拖动；60–4000px；按列名记忆；双击恢复默认；hover 蓝线 + col-resize 光标 |
| D27 | 单元格选择 | [web+rust] | ✅ | ✅ | 单格、Ctrl 多格、Shift 范围、拖拽范围、点行号选整行、点列头选整列、角落全选、Ctrl+A；`rust` 新增多列多行 Shift/Ctrl/拖拽选择，`drag_started` 不再清除 Shift/Ctrl 选区 |
| D28 | 复制快捷键 | [web+rust] | ✅ | ✅ | Ctrl+C 复制选中区域（TSV）；Ctrl+Shift+C 含表头；无选区复制全部 |
| D29 | 单元格右键菜单 | [web+rust] | ✅ | ✅ | 查看详情、空间预览、复制数据/表头+数据/CSV/JSON/INSERT、当前单元格/行/列、列名、全选、已选统计；`web` 增加复制为 `IN (...)`（含引号/NULL/空字符串语义） |
| D30 | 列头右键菜单 | [web+rust] | ✅ | ✅ | 复制列名、复制整列含/不含表头、仅复制全部表头、全选结果 |
| D31 | 行号右键菜单 | [web+rust] | ✅ | ✅ | 复制整行、复制当前行为 INSERT |
| D32 | 单元格详情弹窗 | [web+rust] | ✅ | ✅ | 行号 + 列名标题；JSON 自动美化；长文本/WKT/GeoJSON 预览；复制并 Toast；Esc/关闭 |
| D33 | 几何单元格显示 | [web+rust] | ✅ | ✅ | 原始 WKB Hex / WKT 文本显示，不替换为抽象标签；可点击打开空间预览 |
| D34 | 空结果态 | [web+rust] | ✅ | ✅ | No data 图标 + 文案，不贴底 |
| D35 | 底部状态行 | [web+rust] | ✅ | ✅ | 最近操作状态 + 库 · Schema · 总行数 |

## E. 空间结果预览抽屉

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| E01 | 抽屉形态 | [web+rust] | ✅ | ✅ | 右侧抽屉默认约 1120px；标题/副标题；Esc/关闭；全屏切换 |
| E02 | 空间列选择 | [web+rust] | ✅ | ✅ | 自动识别可渲染几何列；下拉切换 |
| E03 | 渲染模式 | [web+rust] | ✅ | ✅ | 单一符号 / 分类渲染 / 分级渲染 / 热力图 + 专题字段选择 + 图例；`web` 已迁移 MapLibre GL v4.7.1 WebGL 渲染（原生热力图、框选、滚轮锚点缩放），`rust` 原生 `wgpu` |
| E04 | 底图叠加 | [web+rust] | ✅ | ✅ | 无底图 + 所有启用 XYZ 底图；Web 墨卡托瓦片加载；CRS 不兼容警告 |
| E05 | 要素统计 / MVT | [web+rust] | ✅ | ✅ | 显示要素数 / 源行数；MVT 列识别、MVT 图层过滤、手动 Z/X/Y |
| E06 | 导出 GeoJSON | [web+rust] | ✅ | ✅ | 导出当前预览要素为 GeoJSON |
| E07 | 发送到 GIS AI | [web+rust] | ✅ | ✅ | 将空间结果/文件发送到 GIS AI 工作集 |
| E08 | 选择要素 | [web+rust] | ✅ | ✅ | 点击地图要素命中、高亮；268px 右侧属性面板显示源结果行号、几何类型、可用 SRID 与全部属性；属性名在 92px 列左对齐、行间距紧凑；未选择时显示提示；工具栏提供缩放到选中要素 |
| E09 | 测距 | [web+rust] | ✅ | ✅ | 点选测距折线；显示距离标签/总长；达到 2 点后可完成测量，未完成时显示虚线；清除操作在测量模式保持可见并可点 |
| E10 | 测面 | [web+rust] | ✅ | ✅ | 点选测量多边形；显示面积标签/总面积；达到 3 点后可完成测量，未完成时显示虚线与半透明填充；清除操作在测量模式保持可见并可点 |
| E11 | 缩放工具 | [web+rust] | ✅ | ✅ | 放大 +、缩小 −、缩放至全图 |
| E12 | 鼠标交互 | [web+rust] | ✅ | ✅ | 拖拽平移、滚轮以指针为中心缩放、hover 世界坐标 |
| E13 | 渲染正确性 | [web+rust] | ✅ | ✅ | 凹多边形耳切填充无射线/尖刺/连线错误；极小多边形可见 |
| E14 | 地图预览限制 | [web+rust] | ✅ | ✅ | 大数据/预览采样/几何截断提示 |
| E15 | 保存为空间命名图层 | [web+rust] | ✅ | ✅ | PostgreSQL 查询结果提供命名入口；确认后在新查询标签页生成 `CREATE VIEW` 草稿，不自动执行 |

## F. GIS 数据交换页（5 模式）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| F01 | 页头与工作区 | [web+rust] | ✅ | ✅ | 图标 + 「GIS 数据交换」+ 副标题 + 右侧工作区切换；模式状态行紧跟内容卡片；侧栏宽度由全局布局状态统一记忆（与 L12 一致），高清出图入口位于页头与 Phase3 工具栏 |
| F02 | 模式分段 Tab | [web+rust] | ✅ | ✅ | **6 模式**（矢量预览默认首选项，见 T01）｜导入矢量数据 / 从数据库导出 / 矢量文件转换 / 数据库之间迁移 / 图层编辑；右对齐、带图标 |
| F03 | 导入 · 源文件 | [web+rust] | ✅ | ✅ | 拖拽/点击选择文件；支持 SHP/GeoJSON/GPKG/KML/GML/TAB/DXF 等；.gdb 目录按钮；加载中；已识别驱动/图层 |
| F04 | 导入 · 数据与空间预览 | [web+rust] | ✅ | ✅ | 默认展示区域；加载中 spinner；地图渲染/底图切换/缩放(+/-/全图)；空态说明 |
| F05 | 导入 · 预览样本 | [web+rust] | ✅ | ✅ | 属性表分页/行数/总要素；地图与属性行双向定位；识别面板 |
| F06 | 导入 · 目标数据库 | [web+rust] | ✅ | ✅ | 连接、数据库、目标表(schema.table)、导入模式 新建/追加/覆盖 |
| F07 | 导入 · 参数 | [web+rust] | ✅ | ✅ | 文件编码/自动识别；源 CRS/自动；目标 CRS；几何列；检查几何；导入前修复无效几何；自动建空间索引 |
| F08 | 导入 · 高级选项 | [web+rust] | ✅ | ✅ | 字段筛选/映射/重命名/类型；GDAL 创建选项；PROJ pipeline；ZIP 成员编码 |
| F09 | 导入 · 执行 | [web+rust] | ✅ | ✅ | 开始导入按钮/禁用条件、进度条、取消任务 |
| F10 | 导出 · 源 | [web+rust] | ✅ | ✅ | 源连接/库/Schema/源表/刷新；空间表列表 |
| F11 | 导出 · 参数 | [web+rust] | ✅ | ✅ | 输出格式、输出路径、图层名、源 CRS/目标 CRS、目标编码、字段映射、导出前检查 |
| F12 | 导出 · 执行 | [web+rust] | ✅ | ✅ | 开始导出、进度、取消、完成提示 |
| F13 | 转换 · 源 | [web+rust] | ✅ | ✅ | 源文件路径 + 选择文件 + .gdb 目录；源图层选择；源文件编码；源 CRS |
| F14 | 转换 · 目标 | [web+rust] | ✅ | ✅ | 输出格式列表、输出路径、输出图层名、目标 CRS、目标编码、修复几何、开始转换 |
| F15 | 迁移 · 源 | [web+rust] | ✅ | ✅ | 源连接、源数据库、源表、刷新源表清单 |
| F16 | 迁移 · 目标 | [web+rust] | ✅ | ✅ | 目标连接；PostgreSQL/MySQL/MariaDB/SQL Server 显示异步加载的目标数据库选项并让选择应用于迁移连接；其他引擎隐藏不可切换的数据库控件；目标表(schema.table)、每批写入行数 pageSize、开始迁移 |
| F17 | 错误与提示 | [web+rust] | ✅ | ✅ | GDAL/CRS/连接错误提示、操作成功/失败 Toast、任务状态；`gis:export` 经真实 GDAL 导出多格式/图层与数据集元数据，缺表诊断分类，保留 GDAL 原始错误 |
| F18 | 矢量文件兼容 | [web+rust] | ✅ | ✅ | SHP/GPKG/GeoJSON/TAB/KML 等真实文件加载元数据、CRS、要素数 |

## G. MongoDB 文档工作台

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| G01 | 未选 Mongo 引导 | [web+rust] | ✅ | ✅ | 未选择 MongoDB 连接时显示插图提示，不显示查询面板 |
| G02 | 左侧对象区提示 | [web+rust] | ✅ | ✅ | 切到 Mongo 后左树显示文档浏览器提示与跳转按钮 |
| G03 | 顶部查询卡 | [web+rust] | ✅ | ✅ | 数据库、集合选择、Find/Aggregate 切换、创建 2dsphere 索引、AI 助手、执行查询 |
| G04 | Find 查询 | [web+rust] | ✅ | ✅ | Filter JSON、Projection JSON、Sort JSON、Skip、Limit |
| G05 | Aggregate | [web+rust] | ✅ | ✅ | 多行 Pipeline JSON 编辑器 + 执行 |
| G06 | 结果视图 | [web+rust] | ✅ | ✅ | 树形 / 表格 / 地图 三种视图切换；`web` 地图复用 MapLibre `GisPreviewMap`（框选与滚轮锚点缩放） |
| G07 | 文档行操作 | [web+rust] | ✅ | ✅ | 复制文档、弹窗编辑、二次确认删除 |
| G08 | 导入导出 | [web+rust] | ✅ | ✅ | JSON/GeoJSON 导入与导出、集合导出 |
| G09 | Mongo AI | [web+rust] | ✅ | ✅ | `web` 面板 Find/Aggregate 模式、生成 JSON 并填入查询框（570px，无示例与 2dsphere 模式）；`rust` 面板含 Find/Aggregate/2dsphere 模式与示例（480px，见 H11） |
| G10 | 2dsphere 索引 | [web+rust] | ✅ | ✅ | 查看/检查空间索引状态 |

## H. 右侧抽屉 / 高级工具

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| H01 | 备份 / 恢复抽屉 | [web+rust] | ✅ | ✅ | 640px；Tab 备份/恢复；备份连接、Schema、包含数据、输出路径、开始备份、范围说明；恢复选择 SQL 文件、目标连接、顺序执行说明、缺少文件禁用 |
| H02 | 数据同步抽屉 | [web+rust] | ✅ | ✅ | 820px；源/目标连接、Schema、表三级选择；替换/追加模式；覆盖警告；差异预览；开始同步 |
| H03 | 结构同步抽屉 | [web+rust] | ✅ | ✅ | 860px；源/目标选择、对比、删除选项、差异表（表/变更/原因/风险/SQL）、逐项选择、应用 |
| H04 | 表设计器抽屉 | [web+rust] | ✅ | ✅ | `web` 900px / `rust` 920px；连接/Schema；新建/修改切换；列编辑表（名/类型/长度/精度/可空/主键/默认值/注释）；索引/外键分组；DDL 预览；执行 |
| H05 | 自动化调度抽屉 | [web+rust] | ✅ | ✅ | 840px；列表六列（名称/类型/间隔/状态/上次执行/操作）；空态；新建编辑；SQL/备份任务；立即执行/删除 |
| H06 | BI 图表/仪表盘 | [web+rust] | ✅ | ✅ | 1040px；图表设计/仪表盘两页签；数据源+SQL、图表类型、X/Y、聚合、预览、标题、保存；5 种图表；空态/刷新 |
| H07 | AI SQL Assistant | [web+rust] | ✅ | ✅ | 500px 右侧抽屉；连接/库、7 种任务、问题输入与字数计数、表结构勾选、Schema 索引管理、生成/消息流、Diff 对比、插入/复制 |
| H08 | 查询历史抽屉 | [web+rust] | ✅ | ✅ | 560px（查询历史与收藏）；搜索、收藏/取消、过滤、SQL 预览、耗时/行数/状态、载入编辑器（仅替换不执行）、删除/清空与保留期设置 |
| H09 | 空间索引诊断抽屉 | [web+rust] | ✅ | ✅ | `web` 640px / `rust` 680px；只读提示；连接、Schema、表选择；开始诊断；结果表/建议；不执行写操作 |
| H10 | 图层体检抽屉 | [web+rust] | ✅ | ✅ | `web` 680px / `rust` 720px；选择矢量文件；显示驱动/CRS/要素数/范围；无效几何数与样本；错误态 |
| H11 | Mongo AI 抽屉 | [web+rust] | ✅ | ✅ | `web` 570px（Find/Aggregate 生成 JSON）；`rust` 480px（Find/Aggregate/2dsphere 模式、示例、生成 JSON、错误提示） |
| H12 | GIS AI Helper | [web+rust] | ✅ | ✅ | 见 K、M、U 节细项；「更多 ▾」首项默认最大化铺满工作区，切换工作区自动收起 |

## I. 弹窗与辅助工作流

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| I01 | 空白对象/连接空态 | [web+rust] | ✅ | ✅ | 无连接空态、无表空态、无数据/无结果空态文案完整 |
| I02 | 查询构建器 | [web+rust] | ✅ | ✅ | 680px；提示不自动执行；表/视图下拉；字段勾选带类型滚动；WHERE；ORDER BY + 降序；LIMIT；生成并插入编辑器 |
| I03 | 全局对象搜索 | [web+rust] | ✅ | ✅ | `web` 720px / `rust` 560px；搜索输入；匹配表/视图；行数；点击定位/预览前 100 |
| I04 | 表结构弹窗 | [web+rust] | ✅ | ✅ | `web` 820px / `rust` 680px；字段表格（名/类型/可空/主键/默认值）；转储 DDL 草稿；打开设计器 |
| I05 | 单元格详情 | [web+rust] | ✅ | ✅ | 见 D32 |
| I06 | 重命名标签 | [web+rust] | ✅ | ✅ | 输入新标题、确定插入/取消 |
| I07 | 命名 SQL 草稿 | [web+rust] | ✅ | ✅ | 新表/添加几何列/空间索引/约束/权限/重命名表/复制表/重命名字段等提示与默认值；插入 SQL 标签不执行 |
| I08 | PostGIS 空间处理器 | [web+rust] | ✅ | ✅ | `web` 580px；从表菜单打开；10 类空间分析算子选择；参数/源图层/输出表；生成 SQL 草稿 |
| I09 | 表数据在线编辑器 | [web+rust] | ✅ | ✅ | 主键校验、分页加载、单元格内联编辑、修改高亮、按主键批量 UPDATE、只读锁阻止提交 |
| I10 | 跨表数据传输 | [web+rust] | ✅ | ✅ | 源/目标表、批大小、字段映射、追加/替换、执行进度 |
| I11 | GIS AI 关联数据库授权 | [web+rust] | ✅ | ✅ | 选择连接/数据库/Schema/表；L1 只读 / L2 读写审批 / L3 DDL 二次审批；授权后挂载工作集 |
| I12 | AI 模型设置 | [web+rust] | ✅ | ✅ | Chat/Embedding/Rerank 分组；模型列表/默认模型；API Key/Base URL/模型名；启用开关；隐私/安全存储说明；连通性测试；保存 |
| I13 | 地图底图设置 | [web+rust] | ✅ | ✅ | 底图卡片：名称、子域、URL 模板、CRS、最小/最大层级、不透明度、启用、删除；新增/示例/校验；保存 |
| I14 | 安全审计与团队配置 | [web+rust] | ✅ | ✅ | 3 页签：审计日志（状态/时间/耗时/连接/SQL）、团队配置脱敏预览/导出/导入、一键诊断信息预览/导出 |
| I15 | 高危 SQL 确认 | [web+rust] | ✅ | ✅ | 480px；原因 Alert、SQL 预览、确认继续执行/取消、遮罩 |
| I16 | 删除连接确认 | [web+rust] | ✅ | ✅ | 420px；危险 Alert；确认删除/取消 |

## J. 配置 / 存储 / 网络与引擎

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| J01 | 连接存储 | [web+rust] | ✅ | ⚠️ | 双端统一 `%APPDATA%/db-studio-next` + 旧版 DPAPI `connections.enc` 非破坏性迁移、损坏备份恢复与连接复制；`web` 本地加密存储，`rust` 明文 JSON（团队包脱敏，见 Q05） |
| J02 | 查询历史持久化 | [web+rust] | ✅ | ✅ | 执行 SQL 后写入历史，重启恢复，受 retention 限制 |
| J03 | 模型配置持久化 | [web+rust] | ✅ | ✅ | ai-settings 保存 Chat/Embedding/Rerank 与默认模型 |
| J04 | 底图配置持久化 | [web+rust] | ✅ | ✅ | basemaps + active basemap 持久化 |
| J05 | 自动化/模板/历史/GIS AI 位置 | [web+rust] | ✅ | ✅ | 自动化任务、GIS 模板/历史、自动批准、窗口位置跨重启记忆 |
| J06 | 审计日志 | [web+rust] | ✅ | ✅ | 连接、执行、危险 SQL、授权等操作记录 |
| J07 | 队列/后台任务 | [web+rust] | ✅ | ✅ | 异步查询、GDAL 操作、停止/取消、进度事件，不阻塞 UI |
| J08 | 多数据库引擎 | [web+rust] | ✅ | ✅ | 共享 25 引擎封闭枚举（24 项可执行直连/HTTP 驱动，Hive/Spark 由 Trino 覆盖，InfluxDB 暂缓隐藏）；基础 7 引擎全链路 + 商业/时序/向量/图/缓存引擎见 L01、O 节 |
| J09 | GDAL/GEOS 运行时 | [web+rust] | ✅ | ✅ | `web` 自动定位 `apps/desktop/resources/gdal/bin`；`rust` 经 `libloading` 动态加载 `gdal312.dll`/`libgdal.so` 与 `geos_c.dll`，支持 `DBSTUDIO_GDAL_BIN`、随包目录与系统搜索；缺失/失败给出明确错误 |
| J10 | 离线/错误边界 | [web+rust] | ✅ | ✅ | 网络/API 失败、权限失败、解析失败均有可读错误，不崩溃 |

## K. GIS AI 助手（细项）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| K01 | 启动器 | [web+rust] | ✅ | ✅ | 「更多 ▾」首项打开即最大化嵌入工作区；旧版右下角可拖动胶囊仍保留位置记忆与防误触 |
| K02 | 浮窗窗口 | [web+rust] | ✅ | ✅ | 默认 460×620（可拖动脉冲边界钳制、位置记忆），最大化三栏工作台铺满右侧工作区；支持工作区切换自动收起 |
| K03 | 当前工作集 | [web+rust] | ✅ | ✅ | 选择文件（多选）、加载示例、关联数据库；文件清单与要素/CRS 元数据；数据库授权条目 |
| K04 | 工作集保护 | [web+rust] | ✅ | ✅ | 未选择文件仅知识问答（提问），禁止数据处理 Run；提示语明确 |
| K05 | 输入区 | [web+rust] | ✅ | ✅ | 多行提示、字数、发送指令/提问按钮、Ctrl+Enter |
| K06 | 计划执行 | [web+rust] | ✅ | ✅ | 自动规划步骤：stepId、标题、toolName、风险 L1/L2/L3、状态、参数、输入/输出句柄、依赖、耗时、摘要、警告 |
| K07 | 风险门控 | [web+rust] | ✅ | ✅ | L1 自动；L2 分析步骤确认卡；L3 写入/导出确认卡；无自动批准必须卡住 |
| K08 | 自动批准 | [web+rust] | ✅ | ✅ | 自动批准全部开关；开启后顺序执行；记录日志；状态持久化 |
| K09 | 人工操作 | [web+rust] | ✅ | ✅ | 运行中停止、本步结束后暂停、继续执行、纠偏指令、拒绝步骤 |
| K10 | 工具执行 | [web+rust] | ✅ | ✅ | inspect/preview/check/fix/simplify/centroid/convex_hull/buffer/clip/attribute_filter/spatial_filter/calc_geometry/convert 等真实执行并产出 T* 临时图层；63 工具全目录见 M03 |
| K11 | 产出区 | [web+rust] | ✅ | ✅ | 临时图层列表、要素/CRS 摘要、路径、复制路径/导出；新产出自动出现在预览 |
| K12 | 图层叠加预览 | [web+rust] | ✅ | ✅ | 地图画布 + 多图层叠加 + 颜色/显隐/要素数；跟随工作集/产出更新 |
| K13 | 流水线模板 | [web+rust] | ✅ | ✅ | 成功运行后输入名称保存；模板列表运行/删除；重跑句柄重映射 |
| K14 | 历史记录 | [web+rust] | ✅ | ✅ | 记录时间/文件/指令；面板展开/清空/回填文件与指令；持久化 |
| K15 | 实时日志控制台 | [web+rust] | ✅ | ✅ | 底部固定、可折叠、计数、时间/来源/级别文本、自动滚动最新 |
| K16 | V1 工具目录（Web / Rust 对齐） | [web+rust] | ✅ | ✅ | **65 个注册 V1 工具**（63 基础工具 + `gis_whitebox_search` L1 / `gis_whitebox_run` L2，风险标签、分类筛选、名称搜索、手动运行/审批）双端快照锁定（`tests/spatial-harness-eval/fixtures/v1/gis-tools.json`、`catalog_v1.rs`、`catalog-v1.test.ts`）；V2 扩展至 152 工具 + 440+ WhiteboxTools 算子见 U 节 |
| K17 | 模型接入 | [web+rust] | ⚠️ | ✅ | GIS AI 可使用已配置模型进行自由规划（原版 Tool Calling），模型缺失时明确提示；`rust` 与独立版支持模型选择器，`web` 桌面壳未暴露模型选择器（仅 `apps/gis-agent-standalone` 提供模型设置，桌面端回退确定性规划） |
| K18 | GIS 关联库 / 入库 | [web+rust] | ✅ | ✅ | 授权连接用于 PostGIS/任意空间库导入导出，L3 审批 |

## L. 商业化能力、多引擎与 GIS 编辑双端对齐

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
| :--- | :--- | :--- | :---: | :---: | :--- |
| L01 | **25 引擎**封闭枚举与 `EngineCapabilities` / `CommercialCapabilities` | [shared] | ✅ | ✅ | `packages/shared` 与 `crates/storage-core::DatabaseEngine::ALL` 对齐（基础 7 + Doris/StarRocks/TiDB/ClickHouse/Trino/Hive/ES/KingbaseES/openGauss/DM8/Redis/DuckDB/OceanBase/Greenplum/TDengine/Qdrant/Milvus/Neo4j）；`engine_contract_matches_desktop` 校验枚举/端口/能力完全一致 |
| L02 | ClickHouse / Trino / Elasticsearch HTTP 驱动 | [web+rust] | ⚠️ | ✅ | `packages/database`（Node 18+ `fetch`，HTTP 驱动默认 `1,000 行` 预览上限）与 `crates/db-core` 双端驱动就绪；`web` 桌面壳与 CLI 专属交互入口待补齐（见 Q02） |
| L03 | 达梦 DM8 原生直连（`dmdpi.dll`） | [web+rust] | ⚠️ | ✅ | `rust` 版 `db-core/src/dm8.rs` 通过 `libloading` 原生直连；`web` 版通过 `dm8-bridge.ts` + `src-tauri/src/dm8_commands.rs` + sidecar `dmdpi.dll` 桥接（连接表单已纳入引擎列表，CLI 仍不支持） |
| L04 | Hive / Spark 原生直连 | [web+rust] | ➖ | ➖ | 原生直连隐藏/跳过；已确认由 Trino 455 联邦查询覆盖 |
| L05 | 对象浏览器右键菜单按引擎能力门控 | [web+rust] | ✅ | ✅ | `[web+rust]` 统一走 `getEngineCapabilities` / `capabilities()` |
| L06 | SQL / DSL 内置代码片段库 | [web+rust] | ✅ | ✅ | `SqlWorkbenchPage` 工具栏「片段」与 `app-native` 片段弹窗对齐，按引擎能力过滤，含 `${1:table_name}` 占位符与 PostGIS/KGIS/DMGEO/ClickHouse/ES/Mongo 模板 |
| L07 | 自动化任务 5 字段本地时间 Cron 调度 | [web+rust] | ✅ | ✅ | `[web+rust]` 预设按钮、表达式输入与中文描述预览对齐 |
| L08 | 可视化执行计划（结构化树 / 文本回退 + 扫描警告） | [web+rust] | ✅ | ✅ | `web` 端经 `workbench-parity.ts` 覆盖支持通用 SQL IPC 的引擎，其余自动隐藏；`rust` 端 `db-core/src/explain.rs` 结构化树 + 原文回退 |
| L09 | 活动会话监控与终止查询 | [web+rust] | ✅ | ✅ | `web` 端支持 PG/金仓/高斯、MySQL 系/Doris/StarRocks、ClickHouse、SQL Server、Oracle；`rust` 端 `monitor.rs` 覆盖 PG/MySQL/ClickHouse/Trino/SQLServer/Oracle/DM8/ES/Mongo/Redis；终止按 `supportsKillQuery` 门控 |
| L10 | 结果集快捷复制与多格式导出（NDJSON / Markdown / SQL INSERT / CSV / JSON / XLSX） | [web+rust] | ✅ | ⚠️ | `INSERT` 按 `supportsSqlInsertExport` 门控并按方言转义；`web` + CLI 支持 CSV/TSV/TXT/XLSX/JSON 与自定分隔符、`rust` 支持 CSV/NDJSON/Markdown/JSON（`.xlsx` 后台导出尚未交付，见 Q08） |
| L11 | 手动事务控制 / ER 图 / 扩展对象 / RBAC 权限矩阵独立弹窗 | [web+rust] | ✅ | ⚠️ | `Web` 已补齐 `ErDiagramModal`/`RbacModal`/`ExtendedObjectsModal`/`TransactionModal` 并接入「更多 ▾」；`rust` 手动事务 `AsyncPinnedSessionManager` 仅 PostgreSQL/MySQL 系实际可用（其余标志与实际不符） |
| L12 | 工作区侧栏与 Header 高度对齐 | [web+rust] | ✅ | ✅ | `web` 46px `.workspace-head` 垂直居中、`rust` `render_workspace_header` 46px 中线居中；顶栏顺序与 1px 分隔线对齐，5/3 工作区共用全局侧栏状态 |
| L13 | GIS AI 助手产出「复制路径 / 导出 / 导入数据库」与当前指令常驻 | [shared] + [web+rust] | ✅ | ✅ | `[web+rust]` `web` 补齐「导入数据库」并打通 `GisExchangePage`；`rust` 补齐「导出」「导入数据库」与大文件后台异步 |
| L14 | GIS AI 助手 GPU 画布隔离 / 拖动边界 / 最大化左右双栏 / **63 工具**全量实现 | [shared] + [web+rust] | ✅ | ✅ | `63 工具 [web+rust]`：含 Delaunay 三角剖分、面转线、线转面、最小外接矩形及 M06 制图工具；`GPU 画布隔离/拖动边界/分类目录抽屉 [rust-only]`：`gpu_map.rs` 按 `(canvas_id, slot)` 隔离及精确几何相交判定 |
| L15 | RecodeX 风格三层编码诊断与 `U+FFFD` 物理损坏护栏 | [shared] + [web+rust] | ✅ | ✅ | `[shared]` `crates/gis-core/src/encoding_diag.rs` 与 `packages/shared/src/encoding-diag.ts` 对齐；已接入 `gis_detect_encoding` 与 `app-native` 导入提示条 |
| L16 | 超大幅面高清地图配图与后台出图（PNG / JPEG / GeoTIFF / PDF） | [shared] + [web+rust] | ✅ | ✅ | 共享内核 `crates/map-export`（512px 条带流式渲染、256 瓦片 LRU 缓存 ≤64 MiB、XYZ 瓦片缓存、PNG/SVG 图标、分类/分级、中文 Halo 与内置 `NotoSansSC-Fallback` 字体兜底、6 项整饰、`.mapprint.json` 模板、13 错误码 + 4 告警码、硬上限 30,000×30,000 px / 900M 像素）；`web` 通过 `src-tauri/src/print_commands.rs` + `MapPrintModal.tsx`（1100px 轻量 SVG 取景，`inlineGeojson ≤ 2,000 / 4 MiB`，软告警 `>15k`、采样 `≤200`）；`rust` 通过 `print_layout.rs`（`inlineGeojson ≤ 20,000 / 32 MiB`，软告警 `>20k`、矢量 PDF 原生输出） |
| L17 | Redis 数据库接入（RESP2 驱动与公共能力适配） | [shared] + [web+rust] | ⚠️ | ✅ | 25 引擎契约、纯 Node RESP2 驱动、`web` 纯 Rust `native_ipc.rs` 全量连接/对象/查询通道已就绪；`rust` 原生全栈（`db0..db15`、`SCAN`、TTL/类型元数据、命令风险拦截）；`web` 仍缺 Redis 专属键浏览 GUI 与 CLI 入口（见 Q02） |
| L18 | DuckDB 数据库接入（文件 / `:memory:` 与双端适配） | [shared] + [web+rust] | ⚠️ | ✅ | `web` CLI `-json` 桥接 + 纯 Rust IPC 文件连接表单就绪；`rust` 为进程内嵌入式 `duckdb` crate（`bundled`）；`web` 仍缺 DuckDB 专属外壳与 CLI 入口（见 Q02） |
| L19 | GIS 图层编辑（R1）：新建 `Point` / `LineString` / `Polygon` 图层、自定义属性与架构编辑、15 种矢量导出及数据库写回/另存为新表 | [shared] + [web+rust] | ✅ | ✅ | 共享内核 `crates/gis-core/src/layer_edit.rs`、`crates/gis-node` 与 `packages/gis/src/edit-kernel.ts`（含 `DBSTUDIO_GIS_ENGINE=cli` 回退）；15 种矢量格式导出（`.gpkg`/`.geojson`/`.shp`/`.kml`/`.tab`/`.mif`/`.sqlite`/`.gml`/`.gpx`/`.fgb`/`.parquet`/`.arrow`/`.geojsonl`/`.jsonfg`/`.gdb`）及 10 个空间引擎变体（SQLite/SpatiaLite、PostgreSQL/Kingbase/openGauss、MySQL/MariaDB、SQL Server、Oracle）事务级「写回原表」与「另存为新表」；`web` 为 `GisEditWorkspace.tsx` + `packages/core/src/gis-edit-service.ts`；`rust` 为 `gis_editor.rs` + `db-core/src/spatial_edit.rs` |
| L20 | GIS 图层编辑（R2）：参考影像叠加与交互式 GCP 地理配准（`Affine` / `Polynomial2`） | [shared] + [web+rust] | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：共享层 `crates/gis-core/src/georef.rs` 与 `packages/gis/src/edit-kernel.ts` 统一求解仿射（`>=3` GCP）与二次多项式（`>=6` GCP）正反变换、共线校验、单点残差及 RMS 误差，空图层首次配准自动适配视口；`web` 端（`GisGeorefPanel.tsx` + `GisEditMap.tsx`）采用兼容 WebView2 109 的 SVG `matrix(...)` 与 2D `<canvas>` 栅格变换（PNG/JPEG/WebP/BMP `<=16 MiB / 4096px`，GeoTIFF 经 `GdalService.renderRasterPreview` 转 `<=2048px` 预览）；`rust` 端（`map_editor.rs` + `map_view.rs`）通过原生 GPU 纹理与 `1×1`（`Affine`）/ `8×8`（`Polynomial2`）网格渲染，图层层级均位于底图之上、矢量编辑层之下 |
| L21 | GIS 图层编辑（R3）：矢量文件与数据库表/只读 SQL 加载、几何与属性编辑、有效性修复及双端分级容量阈值 | [shared] + [web+rust] | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：支持矢量文件（自动过滤 `geom`/`geometry` 保留字段、多图层选择及 `EncodingBlocked` 编码恢复/手动编码/`acceptGarbledText` 重试）与空间库表/只读 SQL 加载；支持绘制、平移、删除、顶点增删移、边调整、属性编辑、200 步撤销/重做与结构/GEOS 几何校验修复；差异化阈值按端配置：`web` 端 `defaultWebEditLimit` 限制为点类 `100,000` 行、线面及多部件 `10,000` 行（硬上限 `100,000`），`rust` 端 `RUST_EDIT_ROW_CAP = 100_000`（全几何类型默认 `100,000` 行 + `512 MiB` GDAL 预览缓冲 + `wgpu` 原生 GPU 绘制），超限均显式展示截断与省略行数提示 |
| L22 | GIS 图层编辑（R4）：ArcMap 风格空间捕捉（`Endpoint > Vertex > Edge`）与可视化指示器 | [shared] + [web+rust] | ✅ | ✅ | 双端已同步实现：共享 `StrTree` + 包围盒裁剪与屏幕容差换算（`1.0..=100.0 px`，默认 `12.0 px`），严格按端点 `Endpoint`（方块）> 顶点 `Vertex`（圆圈）> 边 `Edge`（菱形）优先级捕捉，并排除当前拖拽顶点及其关联边自捕捉；`web` 端通过 `crates/gis-node` `snapPointJson`（CLI 回退纯 TS `SnapIndex`）+ `GisEditMap.tsx` SVG 指示器；`rust` 端通过 `crates/gis-core/src/snapping.rs` + `map_view.rs` GPU 指示器同步呈现 |
| L23 | 连接与运行环境智能诊断（凭证脱敏中文诊断、MongoDB URI 多主机 `replicaSet` TCP 探测、TLS/认证/端口/全角密码诊断、GDAL 编码恢复提示） | [web+rust] | ✅ | ✅ | `packages/database/src/connection-diagnostics.ts`、`crates/db-core/src/diagnostics.rs`、`sql_drafts::diagnose_connection_error`；连接测试失败与右键诊断入口联动 N 节 |
| L24 | 首次启动 Docker 测试连接预设与 `OPENAI_*` 环境变量引导 | [rust] | ➖ | ✅ | `crates/app-native/src/main.rs` 种子化 15 条本地连接预设并引导 AI 模型环境变量；AI `baseURL`/`baseUrl` 双键归一化双端对齐 |

## M. Spatial Harness 空间智能体工作台（2026-12-25 双端统一）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| M01 | 感知优先执行范式与 `SpatialManifest`（CRS/线性与角度单位、真实 bbox、几何类型、要素/无效/空几何数、字段与分位数、跨图层 SRID/bbox 冲突矩阵） | [shared] + [web+rust] | ✅ | ✅ | `crates/gis-agent/src/harness.rs`、`packages/gis-agent/src/harness.ts`、`tools/descriptors-harness.ts`；将 GIS AI 从单次工具执行升级为可恢复空间执行引擎 |
| M02 | 预检护栏 → 执行 → 后置校验闭环（`CRS_METRIC_ON_4326`、`BBOX_DISJOINT`、`POSTFLIGHT_ZERO_OUTPUT`、`ST_IsValid`、空几何率、`VerifierReport`，可选 Visual-in-the-Loop） | [shared] + [web+rust] | ✅ | ⚠️ | `packages/gis-agent/src/guardrails.ts` / `crates/gis-agent/src/harness.rs`；`rust` 以 `[GUARD]`/`[PREVIEW]`/`[ERROR]` 语义色日志呈现，未渲染 `HarnessEvent` 流式校验卡片与视觉质检图片；`web` canvas/SVG 预览无 `rust` 持久红色栅格诊断框 |
| M03 | 三层执行阶梯与 **63 工具**目录（T1 原生算子 / T2 `gis_spatial_sql` / T3 沙箱 `gis_micro_op` / `MAP_EXPORT`，含 10 项栅格工具与 5 项 Harness 新工具） | [shared] + [web+rust] | ✅ | ✅ | `crates/gis-agent/src/lib.rs`、`packages/gis-agent/src/tools/descriptors*.ts` 双端均断言 63 工具；`rust` 提供分类目录抽屉与手动运行（仅固定默认参数，无逐工具参数表单），`web` 提供 `63 工具` 徽标与 `/` 工具调用 |
| M04 | 多轮三层记忆（Turn Memory、`L*`/`T*` 句柄血缘注册表、`FailureFrame` / `Paused-on-Error` 自动修复与人工续跑） | [shared] + [web+rust] | ✅ | ✅ | `SpatialHarnessMemory` + `harness-memory.json`（`web`）、`SpatialHarnessState::build_prompt_context` / `record_harness_turn`（`rust`）；「自动修复并续跑」「换参重试该步」 |
| M05 | 血缘回溯 → 分支剪枝 → 固化为流水线模板（`compileLineageToTemplate` / `PipelineTemplate`） | [shared] + [web+rust] | ✅ | ✅ | `packages/gis-agent/src/templates.ts`、`crates/gis-agent/src/harness.rs`；`rust` 工作台提供「固化为流水线模板」快捷入口 |
| M06 | 自动制图与高清出图工具链（`gis_map_auto_style` / `gis_map_render_preview` / `gis_map_export_highres` → `map-export::execute_print_job`） | [shared] + [web+rust] | ⚠️ | ✅ | `web` 纯 Node 真实生成 PNG/SVG（96 DPI ~209 ms / 300 DPI ~332 ms），`format=pdf` 仅输出 `.pdf.png` + `.printjob.json` 与明确警告；`rust` 原生生成真 PNG 与矢量 PDF |
| M07 | 三栏 Spatial Harness 工作台（左栏会话/资产/模板、中栏轨迹 + 内联审批/续跑卡片 + `@handle` 输入、右栏多图层叠加预览 / Swipe Diff / 流水线 DAG / 属性表 / 出图预览）与持久预览诊断、实时日志控制台 | [web+rust] | ⚠️ | ✅ | `rust` `crates/app-native/src/main.rs` 三栏最大化工作台 + 红色持久诊断框（刷新/重试加载/复制报错、`已载入 X/Y 层`）+ 复制日志；`web` `packages/gis-agent-ui/src/GisAgentPanel.tsx` 提供左栏、日志控制台、当前指令常驻、批量模板与报告导出，但无 `rust` 持久栅格诊断框 |
| M08 | 冻结协议与遥测（`SpatialManifest`、`GuardrailDecision`、`VerifierReport`、`FailureFrame`、`HarnessEvent` NDJSON 事件回放） | [shared] | ✅ | ⚠️ | TS/Rust 共享契约；`rust` 未渲染 `HarnessEvent` 流式卡片（仅语义色日志） |
| M09 | Spatial Eval Harness（IoU / 精确要素数 / 100% 非法操作护栏拦截 / 血缘剪枝 / 自动设色；Rust 24+ 单测） | [shared] | ✅ | ✅ | `tests/spatial-harness-eval/benchmark-suite.ts`、`crates/gis-agent/tests/spatial_harness_live.rs`；G318 真数据端到端与双端自动化测试通过，详见 `docs/spatial-harness-acceptance-report.md` |
| M10 | 运行时韧性（编码检测修复、GDAL 0 图层回退、80 ms Windows 锁重试、取消、`%TEMP%\db-studio-gis-agent\<session>` 临时 GC、模型计划 180 s 超时与参数别名归一化、混合 CRS 预览统一 EPSG:4326、`uploadGroup` 与主文件过滤） | [shared] + [web+rust] | ✅ | ✅ | `gis_split_lines` 按米定长切分双端一致；`rust` 模型计划不静默回退本地关键词规划器；非致命 UTF-8 显示解码 |

## N. 网络诊断工具箱（ReqX `netdiag` 集成）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| N01 | 连通性探测：一键快速诊断（URL / `host:port`）、TCPing、ICMP Ping（系统 ping 降级）、主机存活探测（并发 TCP Open/RST/Timeout + 本机 ARP 邻表 MAC）、批量端口扫描（含 DB 默认端口 `[80,443,8080,8443,3306,5432,1433,1521,5236,6379,27017,8123,9030,22,21]` 与端口段）、CIDR 扫描（上限 `4,096` 主机 / `128` 并发，支持取消） | [shared] + [web+rust] | ✅ | ✅ | `NetDiagPage.tsx` / `netdiag_workspace.rs` + `crates/netdiag/src/{quick,alive,tcping,ping,cidr}.rs` |
| N02 | 持续 TCPing 监测与实时延迟折线图（退出/切换自动停止；`NetDiagManager::stop_all()` 2 s 内释放后台任务与监听端口） | [shared] + [web+rust] | ✅ | ✅ | 轻量 SVG 折线图（最近 `300` 点） / `egui_plot` 原生绘制（最近 `1,000` 点） |
| N03 | HTTP 五阶段链路耗时瀑布图（DNS / TCP / TLS / TTFB / Transfer） | [shared] + [web+rust] | ✅ | ✅ | CSS 水平瀑布条 / `egui::Painter` 瀑布条；`crates/netdiag/src/http_trace.rs` |
| N04 | DNS 多服务器并行对比、TLS 证书链与剩余天数告警、CORS 预检诊断 | [shared] + [web+rust] | ✅ | ✅ | `NetDiagPage.tsx` / `netdiag_workspace.rs`；`crates/netdiag/src/{dns,tls,cors}.rs` |
| N05 | 本机网卡/公网 IP、CIDR 子网计算、本机监听端口与进程过滤 | [shared] + [web+rust] | ✅ | ✅ | `crates/netdiag/src/{ip_info,local_ports}.rs` |
| N06 | UDP 文本/Hex 探测、Traceroute 逐跳流式追踪、原始 TCP 双向会话控制台 | [shared] + [web+rust] | ✅ | ✅ | `NetDiagPage.tsx` + Tauri `Channel` / `netdiag_workspace.rs`；`crates/netdiag/src/{udp,trace,tcp_client}.rs` |
| N07 | 本地 Webhook Echo Server（默认 `127.0.0.1`，可选 `0.0.0.0` 风险提示） | [shared] + [web+rust] | ✅ | ✅ | `crates/netdiag/src/webhook.rs` + Tauri `Channel` |
| N08 | 数据库连接右键 / 失败提示一键拉起网络诊断并预填 `host:port` | [web+rust] | ✅ | ✅ | `AppSource.tsx` + `workspaceStore.openNetDiag` / `main.rs` + `prefill_and_diagnose` |
| N09 | HTTP 接口调试器（完整版）：Method/URL、`Params/Headers/Body/Auth/Settings`、`{{变量}}` 与内置变量、集合持久化、最近响应历史、二进制/MVT 安全 Hex 预览与畸形编码告警、SSE 流式引擎 | [shared] + [web+rust] | ✅ | ✅ | `HttpDebuggerPane.tsx` + `http-url-utils.ts` / `crates/app-native/src/http_debugger.rs` + `crates/netdiag/src/http_{client,model,store,vars}.rs` |

> 结构对齐（2026-12-25 起 Web 经 `RemoteNetDiagOverlay.tsx` 在运行态桌面壳「更多 ▾」全屏挂载，双端对等）：6 页签（连通性与监测 / HTTP 链路耗时 / DNS·TLS·CORS / IP·子网·端口 / UDP·Trace·TCP / Webhook Echo）、35 个 Tauri 命令（含 N09 HTTP 接口调试器 8 个）、15 个 TS 诊断类型、14 种 `BgEvent` 后台事件；`web` 端新增 0 个 npm 依赖，包体增量 2.0–4.0 MB（压缩 0.9–1.8 MB）。`web` 源码与 Tauri IPC 已就绪，但当前编译外壳未挂载网络诊断工作区入口（见 Q01）。

## O. 新数据库引擎与图谱（基线 `7e841af`）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| O01 | Phase 1：OceanBase / Greenplum / TDengine | [web+rust] | ✅ | ✅ | OceanBase MySQL 租户、Greenplum PG 分布策略、TDengine REST 时序目录与时间范围；OceanBase（CE 4.3.5-lts）与 TDengine（3.3.2.0）已本地 Docker 双端真库验收；Greenplum 无官方单节点镜像，为模拟协议验证 |
| O02 | Phase 1：InfluxDB（暂缓） | [web+rust] | ➖ | ➖ | 选择器隐藏；通用半开时间区间接口已预留（`packages/shared/src/time-range.ts`），v2 Flux 与 v3 SQL 认证/目录/时间区间/协议测试待补齐 |
| O03 | Phase 2：PostgreSQL pgvector | [web+rust] | ✅ | ✅ | 向量列识别、折叠/复制、配置模型 Embedding 的文本相似检索与 SQL 排序检索；已通过本地 Docker 真库双端验收，自定义 Embedding 服务联调依赖用户配置 |
| O04 | Phase 3：Qdrant / Milvus | [web+rust] | ✅ | ✅ | 双端统一集合对象树、字段/维度/距离/索引目录、JSON DSL 查询、Text-to-Vector 直搜与 Geo Payload 地图投影；已通过本地 Docker 真库验收（Qdrant v1.12.1、Milvus v2.5.4），并修复 Milvus `params` 数组维度解析 |
| O05 | Phase 4：Neo4j / 图谱视图 / 空间连线 | [web+rust] | ✅ | ✅ | HTTP Transactional Cypher、标签/关系/属性/索引/约束目录、Cypher 高亮补全、结果图谱 Tab（`web` 200 / `rust` 500 节点上限与截断提示、LOD 标签、点击属性、双击一度邻居展开）与经纬度节点有向空间连线；`rust` 后台线程 Barnes-Hut 四叉树布局（最多 400 轮）与网格拾取，复用 GPU 画布；已通过 Neo4j 5.26 真库双端验收 |
| O06 | 25 引擎封闭契约、能力矩阵与双端真库 Docker 验收 | [shared] + [web+rust] | ✅ | ✅ | `tests/fixtures/engine-contract.json` + `engine_contract_matches_desktop`；真库容器、验收命令与结果详见 `docs/parity-audit/live-acceptance-report-2026-12-25.md` 与 `docker/run-live-acceptance.ps1` |

## P. CLI、独立 GIS AI 助手与打包交付

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| P01 | 独立 CLI（约 40 子命令） | [web] | ✅ | N/A | `apps/cli/src/index.ts`：`doctor`、`connections`、`databases`/`schemas`/`tables`、`query run`、`data import/export`（CSV/XLSX）、`mongo find/geo-import/create-2dsphere-index/geo-find`、`gis inspect/import/export`、`ai models/sql explain-plan --plan-file`、`mcp gis`；命名连接仅记录密码环境变量名，凭据不写入配置文件；`DBSTUDIO_GDAL_BIN` / `DBSTUDIO_ORACLE_CLIENT_DIR`（Oracle 11.2 Thick 模式）；ClickHouse/Trino/ES/Redis/DuckDB/DM8 尚未接入 CLI |
| P02 | 独立 GIS AI 助手（Web + HTTP/SSE 服务）与 MCP 服务 | [web] | ✅ | N/A | `apps/gis-agent-standalone`（`pnpm run gis-agent:dev/build/start`，后端 :4173 + React :5178，`/api/uploads`/`/api/sessions`，`GIS_AGENT_DATA_DIR`，PostGIS 连接管理与模型设置）、`packages/gis-agent/src/mcp/server.ts` + `bin/dbstudio-gis-mcp.mjs`；不依赖桌面壳与数据库即可执行本地空间分析 |
| P03 | 多通道打包与 Windows Server 2012 R2 兼容 | [web+rust] | ✅ | ✅ | `test` / `modern` / `legacy`（随包 WebView2 109 固定运行时 + Node 18、`win2012_rng.rs` `ProcessPrng → RtlGenRandom`）/ `gis-agent` 四通道；每条产出 NSIS + MSI + 免安装 zip + `manifest.json` SHA-256；`check:win2012`；当前安装包未代码签名，51 个 GDAL DLL 许可清单待完成 |
| P04 | 双端研发红线与自动验收 | [shared] | ✅ | ✅ | `crates/Cargo.toml` `lto = false`、`strip = "none"`；`pnpm run typecheck/build/test`、`cargo check -p app-native`、`storage-core` 引擎契约测试、`docs/parity-audit/test-report.md` 185/185 `PASS` 与 `docker/run-live-acceptance.ps1` 一键真库复验 |

## R. 远程运维（SSH 终端与 SFTP / FTP(S) 文件传输）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| R01 | 主机配置 CRUD、分组、复制、`EnvironmentTag` 警示色标；由数据库连接 SSH 隧道派生主机配置（`RemoteHostProfile::from_db_ssh_tunnel`） | [shared] + [web+rust] | ✅ | ✅ | `RemoteHostModal` / `RemoteWorkspaceState`；共享 `remote_hosts.json` |
| R02 | 5 协议：`SSH`、`SFTP`、`FTP`、`FTPS (Explicit/Implicit)` | [shared] | ✅ | ✅ | `crates/remote-core` + Tauri `remote_commands.rs` / `crates/remote-core`；零 C/OpenSSL/libssh2 依赖 |
| R03 | 认证方式：密码、私钥文件/PEM 正文（含口令）、匿名 FTP；连接超时 15 s、保活默认 30 s | [shared] | ✅ | ✅ | 共享 `remote_hosts.json` + `crates/remote-core/src/known_hosts.rs` |
| R04 | 多标签交互式 SSH 终端（`xterm-256color`、resize、16 ms 帧合并、保活、重连、搜索、清屏）；回滚缓冲 `web` 5,000 默认/20,000 上限、`rust` 20,000 默认/50,000 上限；帧 `64 KiB` / `128 KiB` | [shared] + [web+rust] | ✅ | ✅ | `@xterm/xterm` / `vt100` + `egui::Painter`；`remote_terminal.rs` |
| R05 | 主机指纹 TOFU（首次确认 / 变更红框告警阻断；`HOST_KEY_UNKNOWN` / `HOST_KEY_MISMATCH` / `AUTH_FAILED` / `FILE_TOO_LARGE` / `CANCELLED`） | [shared] + [web+rust] | ✅ | ✅ | 确认弹窗 / 确认弹窗 |
| R06 | 快捷命令片段（Snippets）一键发送 | [shared] + [web+rust] | ✅ | ✅ | 下拉菜单 / 菜单栏 |
| R07 | SFTP / FTP 文件浏览、拖拽上传、下载、进度条（64 KiB 流式分块、100 ms 进度节流、并发 `web` 2 默认/4 上限、`rust` 3 默认/6 上限、目录渲染 `web >2,000` / `rust >10,000` 提示过滤）、取消 | [shared] + [web+rust] | ✅ | ✅ | `RemoteFileBrowser` / `TableBuilder` + `rfd`；100 MB 传输内存增量 <30 MB |
| R08 | 新建目录、重命名、递归删除确认、`chmod`（SFTP）、小文本在线编辑（`web` 2 MiB / `rust` 5 MiB；FTP GBK 文件名 `encoding_rs` 回退） | [shared] + [web+rust] | ✅ | ✅ | `Monaco Editor` / 原生等宽编辑器 |
| R09 | SSH 会话内一键打开同通道 SFTP（零二次握手） | [shared] + [web+rust] | ✅ | ✅ | 「打开 SFTP」按钮 |
| R10 | 远程操作审计日志（`remote_ssh_connect/disconnect`、`remote_fs_upload/download/delete/rename/mkdir/write_text/chmod` 共 9 类动作码） | [shared] | ✅ | ✅ | `storage-core` 审计日志（脱敏） |

> 2026-12-26 起 `web` 端 `RemoteNetDiagOverlay.tsx` 已在运行态桌面壳全屏挂载 `RemoteWorkspacePage`，并支持 FTP/SFTP 双栏多选批量传输（T02）；`rust` 端为完整原生工作台。

## Q. 双端待补齐 / 有意差异与规划未交付项

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| Q01 | ~~编译外壳未挂载新增工作区~~ **已关闭**（`72dd2db`/`09a9880`/`7c05f8f`） | [web] | ✅ | ✅ | Phase-0 vendor 壳已移除，纯源码 `AppSource.tsx` + `RemoteNetDiagOverlay.tsx` 挂载远程运维与网络诊断；保留历史编号供回归追踪 |
| Q02 | 新引擎专属 GUI 与 CLI 入口 | [web+rust] | ⚠️ | ✅ | 纯 Rust IPC 覆盖全引擎连接/对象/查询；Redis `db0..db15`/`SCAN`/TTL 专属 GUI、DuckDB 专属外壳及 `apps/cli` 对 ClickHouse/Trino/ES/Redis/DuckDB/DM8 仍不支持 |
| Q03 | ~~L11 四项商业化弹窗 UI~~ **Web 已补齐**（`09a9880`） | [rust] | ✅ | ⚠️ | `web` 已接入 ER 图/RBAC/扩展对象/事务弹窗；`rust` 手动事务仅 PostgreSQL/MySQL 系实际可用（其余引擎标志与实际不符） |
| Q04 | GIS AI 模型选择与目录/诊断交互 | [web+rust] | ⚠️ | ⚠️ | 双端已具备闭环 ReAct、实时思考/Markdown UI、V2 152 工具目录（见 U 节）；`web` 桌面壳仍无显式模型选择器/逐工具参数表单/持久栅格诊断框，`rust` 未渲染 `HarnessEvent` 流式卡片与视觉质检图片 |
| Q05 | 凭据本地加密与查询取消 | [web+rust] | ✅ | ⚠️ | 配置目录已统一且旧 DPAPI 迁移；`rust` `connections.json` 仍明文存储，`cancel_active_query` 仅本地 abort（未调用 `db_core::cancel_query` 服务端终止），`execute_core_tool` 参数绑定仍为兼容桩 |
| Q06 | 结果导出与制图格式差异 | [web+rust] | ✅ | ⚠️ | `rust` 已补齐多列多行选择与自定义分隔符/JSON/NDJSON/表头/BOM 导出对话框，但仍无 SQL 结果 `.xlsx` 导出（Harness V2 `table_write_excel` 仅覆盖任务）；`web` GIS AI 高清 PDF 仅 `.pdf.png`，矢量 PDF 仅 `rust` |
| Q07 | 引擎与联调覆盖缺口 | [web+rust] | ⚠️ | ⚠️ | InfluxDB 暂缓隐藏（O02）；Greenplum 无官方单节点镜像未完成真库验收（O01）；自定义 Embedding 服务联调依赖用户配置（O03） |
| Q08 | 商业化规划中尚未交付项 | [shared] | ➖ | ➖ | Task Center（A3/S03）已交付统一后台任务注册表；P1-3 外键数据跳转、P0-5 连接分组与环境色标、P0-4 Rust 50,000 行 `.xlsx` 后台导出、SSH 主机右键 TCPing 仍未交付 |

## 统计与验收依据

| 章节 | 功能域 | 条目数 | 双端状态 |
|---|---|---:|---|
| A–K | 旧版权威基准（桌面外壳、连接、对象树、SQL 工作台、空间预览、GIS 交换、Mongo、抽屉、弹窗、存储、GIS AI；含补录 E15） | 186 | `[web+rust]` 已对齐；个别差异见 Q 节 |
| L | 商业化能力、多引擎与 GIS 编辑 | 24 | 双端主体对齐；Web 新引擎专属 GUI/CLI 与 Rust 事务/导出差异见 Q02/Q05/Q06 |
| M | Spatial Harness 空间智能体工作台 | 10 | 双端主体对齐；V2/ReAct 见 U 节，遥测差异见 Q04 |
| N | 网络诊断工具箱（含 HTTP 接口调试器 N09） | 9 | `[web+rust]` 已挂载对齐（`RemoteNetDiagOverlay.tsx`） |
| O | 新数据库引擎与图谱 | 6 | `[web+rust]` 已交付；InfluxDB 暂缓、Greenplum 未真库覆盖 |
| P | CLI / 独立 GIS AI 助手 / 打包交付 | 4 | `web` 专属 CLI/独立版；打包与红线双端统一（含 WhiteboxTools 自动随包） |
| Q | 双端差异与待补齐项 | 8 | 差异追踪（Q01/Q03 已关闭），不计入已交付功能数 |
| R | 远程运维 | 10 | `[web+rust]` 已挂载对齐；双栏批量传输见 T02 |
| S | 产品迭代路线 Phase 1–4 | 19 | `[web+rust]` 全量交付（A1–D5） |
| T | 矢量预览 / MapLibre / 纯 Rust IPC | 6 | `web` 移除 Node sidecar，双端矢量预览与批量传输对齐 |
| U | Spatial Harness V2 / ReAct / WhiteboxTools | 7 | `[shared]` + `[web+rust]`（V1 63 保持，V2 152 + 440+ 算子） |

- 逐项追踪（A–K 185 项）：`docs/parity-audit/test-report.md`、`test-report-2026-12-22.md`。
- 新引擎与图谱验收：`docs/parity-audit/acceptance-report-2026-12-25.md`、`live-acceptance-report-2026-12-25.md`。
- GIS 图层编辑与配图：`docs/spatial-harness-architecture-and-spec.md`、`docs/parity-audit/map-print-test-report.md`。
- Spatial Harness：`docs/spatial-harness-architecture-and-spec.md`、`docs/spatial-harness-acceptance-report.md`。
- 远程运维与网络诊断：`docs/remote-ssh-ftp-architecture-and-spec.md`、`docs/netdiag-reqx-integration-and-spec.md`。
## S. 产品迭代路线 Phase 1–4（基线 `07ae087`，2026-12-27 全量交付）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| S01 | A1 全局命令面板（Ctrl+K，拼音首字母/模糊/MRU、不可用原因提示；Ctrl+P 保留对象搜索） | [web+rust] | ✅ | ✅ | `phase1/command-palette.ts` + `CommandPaletteModal.tsx` / `crates/storage-core/src/workbench.rs` + `workbench_p1.rs` |
| S02 | A2 工作现场恢复（按项目隔离标签顺序/固定/草稿/光标/连接与库 Schema、`.bak` 损坏回退、恢复关闭标签、自动恢复开关） | [web+rust] | ✅ | ✅ | `phase1/workspace-session.ts` / `WorkspaceSessionStore`；缺失连接保留草稿且不自动执行 |
| S03 | A3 统一后台任务中心（并行独立取消、状态栏运行/异常计数、脱敏日志与产物、重启标记中断且禁止自动重试） | [web+rust] | ✅ | ✅ | `phase1/task-center.ts` + `TaskCenterDrawer.tsx` / `TaskCenterStore` + `workbench_p1.rs`；含 `harness-run` 任务类型 |
| S04 | A4 高频操作增强（最近/收藏对象、复制为 `IN (...)` 含引号/NULL/空字符串语义、SQL 错误行定位、脱敏错误复制、筛选范围提示） | [web+rust] | ✅ | ✅ | `phase1/high-freq-actions.ts` / `storage-core/src/workbench.rs` |
| S05 | B1 结果固定与快照对比（乱序无关主键/联合键、忽略字段与浮点容差、严格区分 `NULL` 与 `""`、截断保护） | [web+rust] | ✅ | ✅ | `phase2/result-diff.ts` + `ResultAnalysisDrawer.tsx` / `analytics.rs::diff_snapshots` |
| S06 | B2 数据画像与快速图表（缺失率、高频值、分位数、直方图、时间分布、显式统计口径） | [web+rust] | ✅ | ✅ | `phase2/column-profile.ts` / `analytics.rs` |
| S07 | B3 参数化 SQL 模板（`:param`/`{{param}}`，忽略 `::cast`、方言安全绑定、缺参阻止执行、敏感参数不持久化） | [web+rust] | ✅ | ✅ | `phase2/parameterized-sql.ts` / `analytics.rs::extract_sql_params` |
| S08 | B4 本地文件查询与多源关联（CSV/TSV、类型推断、编码/跳过行统计、行数预算、内存 JOIN） | [web+rust] | ✅ | ✅ | `phase2/local-file-query.ts` / `analytics.rs`（Rust 原生可复用 DuckDB） |
| S09 | B5 GIS 交换方案（字段映射/编码/CRS/写入策略/执行历史、复制方案、源/目标/覆盖预检差异确认） | [web+rust] | ✅ | ✅ | `phase2/exchange-profiles.ts` / `analytics.rs::preflight_exchange_profile` |
| S10 | C1 SQL、表格与地图联动（`resultId::sourceRowIndex` 稳定行标识、多图层叠加、框选多选、仅看选中、跨排序不串选） | [web+rust] | ✅ | ✅ | `phase3/spatial-sync.ts` / `spatial_governance.rs::feature_uid` |
| S11 | C2 地图绘制 BBox 生成 PostGIS SQL 草稿（`ST_Contains`/`ST_Intersects`/`ST_DWithin`、显式 SRID/单位、永不自动执行） | [web+rust] | ✅ | ✅ | `phase3/map-to-sql.ts` + `SpatialGovernanceDrawer.tsx` / `generate_postgis_bbox_draft` |
| S12 | C3 空间质检（空/无效几何、重复要素、异常 SRID、必填字段 5 规则、规则版本/容差/范围、GeoJSON 导出） | [web+rust] | ✅ | ✅ | `phase3/spatial-qa.ts` / `spatial_governance.rs::run_spatial_qa` |
| S13 | C4 不可变修复预览与版本对比（乐观并发校验、按批次区分已提交/已回滚/部分完成/未执行） | [web+rust] | ✅ | ✅ | `phase3/repair-diff.ts` / `classify_repair_commit` |
| S14 | C5 空间处理模板（Spatial Harness 步骤模板化、更换数据源重验字段/CRS/双端支持度） | [web+rust] | ✅ | ✅ | `phase3/spatial-templates.ts` / `revalidate_template_datasource` |
| S15 | D1 数据库监控（PG 活动会话/慢查询/锁阻塞链、静态与 ANALYZE EXPLAIN 区分、权限不足不显示为 0、关闭停止轮询） | [web+rust] | ✅ | ✅ | `phase4/db-monitoring.ts` + `OpsIntelDrawer.tsx` / `ops_intel.rs` |
| S16 | D2 远程运维关联（按项目绑定 SSH/远程目录/NetDiag 目标、失败带脱敏上下文跳转、打开终端前确认目标） | [web+rust] | ✅ | ✅ | `phase4/remote-ops-binding.ts` / `ops_intel.rs::lookup_remote_binding` |
| S17 | D3 上下文 AI（4 入口、脱敏预览、默认剥离完整业务数据、离线本地诊断降级、SQL 仅进草稿） | [web+rust] | ✅ | ✅ | `phase4/contextual-ai.ts` / `ops_intel.rs::local_sql_diagnostics` |
| S18 | D4 可复用工作流（上游变更自动失效下游并清除审批、重跑前复核风险与目标、失败保留已完成步骤） | [web+rust] | ✅ | ✅ | `phase4/reusable-workflow.ts` / `invalidate_downstream_steps` |
| S19 | D5 团队配置包 v2（选择性共享布局/参数模板/交换方案/质检规则、严格剥离凭据/草稿/结果/本机路径、导入冲突预览） | [web+rust] | ✅ | ✅ | `phase4/team-config-v2.ts` / `sanitize_team_export_text` |

## T. 矢量预览、MapLibre WebGL 与远程批量传输（2026-12-26）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| T01 | 独立 QGIS 式「矢量预览」（GIS 默认首选项）：多文件/目录、拖拽添加、显隐勾选、底图叠加、多图层命中与翻页属性弹窗、无底图坐标网格 | [web+rust] | ✅ | ✅ | `GisVectorPreviewPage.tsx`（上限 `200,000` 要素并明示） / `vector_preview.rs`（`wgpu` 全量流式、无行数/字节上限、不采样不简化） |
| T02 | FTP/SFTP 双栏本地+远程目录浏览、复选框 + `Ctrl/Shift/Ctrl+A/Esc` 多选、批量上传/下载 | [web+rust] | ✅ | ✅ | `RemoteFileBrowser.tsx` + `remote_workspace.rs` |
| T03 | Web 地图栈迁移 MapLibre GL v4.7.1（WebGL GPU）：矢量预览、空间结果、Mongo 地图、GIS 编辑混合底图（透明捕捉/配准层） | [web] | ✅ | N/A | `src/map/MapLibreCanvas.tsx` + `maplibre-helpers.ts`；锁定 v4.7.1 兼容 WebView2 109；`rust` 使用原生 `wgpu` |
| T04 | 地图滚轮缩放防穿透（`stopPropagation`、非 passive wheel、`raw_scroll_delta.y`、悬停关闭外层滚动） | [web+rust] | ✅ | ✅ | `src/map/*.tsx` / `map_view.rs` + `main.rs` |
| T05 | Tauri 纯 Rust 原生 IPC 通道补齐与 Node sidecar 移除（82/82 契约覆盖并扩展 `files:*`/`gis:*`/`mongo:*`/`database:*`/`ai:*`；渲染包 3.69→2.67 MB，构建 17.88→9.79 s） | [web] | ✅ | N/A | `src-tauri/src/native_ipc.rs`、`native_gis_agent.rs`、`native_harness.rs`；真实 `database:databases`/`open-scope`/`tables` 与 `tableType → type` 映射 |
| T06 | 统一远程表搜索（服务端防抖 `ILIKE` 目录搜索、`RemoteTableSelect` 接入 8 个工作区、`pg_catalog` 万级分区快速列表）、SQL 光标/焦点锐度与 UI 防卡死 | [web+rust] | ✅ | ✅ | `RemoteTableSelect.tsx`、`db-core/src/lib.rs::search_tables`；`rust` 每帧分配门控与事件排空上限修复主线程卡顿、`egui::Context` 锁死锁修复 |

## U. Spatial Harness V2、闭环 ReAct 与 WhiteboxTools（2026-12-27～28）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 说明 / 来源 |
|---|---|---|---|---|---|
| U01 | V1 工具基线锁定（63 基础 + 2 WhiteboxTools = 65 注册工具）与 V2 协议内核（JSON Schema / TS 协议代码生成、`--check` 零漂移） | [shared] | ✅ | ✅ | `contracts/harness/v2/`、`protocol.generated.ts`、`catalog-v1.test.ts` / `crates/harness-core`、`catalog_v1.rs`；V1 快照于 2026-12-30 同步 WhiteboxTools 两工具 |
| U02 | 受控工作区、SQLite 持久化、并发安全审批、崩溃恢复、离线台账质检链路（CSV → HTML + ZIP）、双端 Markdown 最终回答 UI | [shared] + [web+rust] | ✅ | ✅ | `packages/gis-agent-ui/src/harness/{HarnessPanel,state,transport}`、`src-tauri/src/native_harness.rs`、`MarkdownView.tsx` / `crates/harness-runtime`、`app-native/src/harness_panel.rs`、`markdown_ui.rs`；含 Windows 联接点拦截与 4 线程并发审批 |
| U03 | 全量 GIS 适配、受控文件系统、本地表读 Excel、只读数据库流式端口与 `harness-run` 任务接入 | [shared] + [web+rust] | ✅ | ✅ | `harness-runtime/src/tools/{gis,fs,table,db}`、`db-core/src/harness_read.rs`；`oneToMany`、真实差集、XLSX 回读、SQLite 只读流式取消 |
| U04 | 空间治理（捕捉/悬挂/对比/变化检测/编码修复）、批处理与 Word/SVG 图表交付 | [shared] + [web+rust] | ✅ | ✅ | `harness-runtime/src/{batch.rs,tools/{gis_governance,word,chart}.rs}`；原始 SHA-256 不变、`.docx` 占位符门控 |
| U05 | **152 项 V2 工具全集**（30 核心含 4 查询接口 + 60 GIS 候选含 55 新增与 5 全扫描 V1 适配 + 62 通用扩展，零重复注册；`web_*`/`browser_*`/`exec_*` 默认门控关闭）与独立 CLI/Web V2 运行台 | [shared] + [web+rust] | ✅ | ✅ | `crates/spatial-harness-standalone`、`apps/gis-agent-standalone/src/harness-v2.ts`、`harness-runtime/src/tools/{general_ext,gis_pool,gis_pool_advanced}.rs`；Dijkstra/DBSCAN/Moran's I/NDVI/Viewshed/Atlas/PDF/PPTX 实测 |
| U06 | 闭环 ReAct 自主试错与自愈（原生 OpenAI `tools`/`tool_calls`/`reasoning_content` + `UnsupportedTools` 检测、12 轮/4 连续错误熔断、重复调用指纹拦截、0 要素 Post-flight 观测回灌、JSON ReAct 降级、血缘裁剪、实时思考/计时/进度卡片与「已自动换方案」徽章） | [shared] + [web+rust] | ✅ | ✅ | `crates/ai-core/src/lib.rs`、`crates/gis-agent/src/{react_loop,tool_schemas}.rs`、`native_gis_agent.rs`；独立 Node 引擎对齐重复失败熔断与 Post-flight 回灌 |
| U07 | WhiteboxTools v2.4.0（MIT，440+ 专业算子）按需发现与安全执行（`gis_whitebox_search` L1 / `gis_whitebox_run` L2；`L*`/`T*` 句柄解析、工具名/参数防注入白名单、L2 临时目录沙箱、随包自动部署） | [shared] + [web+rust] | ✅ | ✅ | `crates/gis-agent/src/whitebox.rs`、`packages/gis-agent/src/tools/descriptors-whitebox.ts`、`scripts/ensure-whitebox.mjs`；未放置 `whitebox_tools.exe` 时给出清晰引导不影响基础包体 |
