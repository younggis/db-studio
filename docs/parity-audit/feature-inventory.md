# 旧版 DB Studio 功能点全量清单（权威基准）

基准源码：`.cache/main-worktree/apps/desktop/src`、`packages/gis-agent-ui`、`packages/gis-agent`、`packages/ai`、`packages/core` 与已安装 `db-studio-desktop.exe`（0.1.54）。
编号用于 `test-report.md` 逐项追踪。

## A. 桌面外壳 / 全局导航 / 通用组件

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| A01 | 原生顶部菜单 | File(new connection/new query/exit)、Edit(format/refresh)、View(theme/SQL/GIS/Mongo)、Window(GIS AI/AI/BI/close drawer) |
| A02 | 品牌栏 | Logo + DB STUDIO + 当前工作区面包屑 |
| A03 | Phase3 顶部工具栏与「更多 ▾」菜单 | 内联顺序：主题、索引诊断、图层体检｜备份、结构同步、数据同步、表设计｜自动化、图表、审计与诊断、更多 ▾（＋ 帮助 tooltip）；`web` 展开「更多 ▾」依次为：`Spatial Harness`｜`ER 实体关系图`、`RBAC 权限矩阵`、`扩展对象`、`手动事务控制`｜`模型设置`、`地图配置`、`高清出图`｜`远程终端/FTP`、`网络诊断`（全部已通过覆盖层或弹窗在运行态生效）；`rust` 端治理 4 项已直出顶栏，「更多 ▾」收纳 `Spatial Harness`｜`模型设置`、`地图配置`、`高清出图`｜`远程终端/FTP`、`网络诊断` |
| A04 | 主题切换 | 浅色 / 深色护眼主题切换，全局色板、卡片、表格、语法高亮同步 |
| A05 | 工作区切换 | SQL 编辑器 / GIS 交换 / Mongo 文档 三 Tab 靠右对齐，头部高 46px 垂直居中（已移除重复的 `远程终端/FTP` 与 `网络诊断` 按钮，统一收进顶栏「更多 ▾」） |
| A06 | 主侧栏 | 连接区与对象浏览器同栏；宽度可拖拽、分隔高度可拖拽、位置记忆 |
| A07 | 全局底部状态栏 | 连接状态 / 当前工作区状态 |
| A08 | Toast 消息 | 顶部悬浮；复制、导出、连接测试、只读拦截、空 SQL 等触发；自动消失 |
| A09 | 居中确认弹窗 | 高危 SQL / 生产写入 / 删除连接 二次确认，遮罩阻挡背景操作 |
| A10 | 通用右键菜单 | 紧凑 26px 行、分组分割线、危险项红色、快捷键右对齐 |
| A11 | 图标体系 | Lucide 风格线性图标：Database/Moon/Sun/Clock/Archive/Map/Table/Sliders/Activity/Search 等 |
| A12 | 滚动与字体 / 渲染锐度 | Segoe UI + Microsoft YaHei；JetBrains/Cascadia/Consolas 等宽；统一细滚动条。`rust` 版额外开启 `round_text_to_pixels`、`round_rects_to_pixels`、`round_line_segments_to_pixels` 与 `feathering = false`（配合 4x MSAA）并提高边框/文字对比度 |

## B. 数据库连接管理与表单

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| B01 | 连接列表展示 | 左侧连接区显示全部已保存连接，超长滚动 |
| B02 | 连接卡片内容 | 数据库图标、名称、endpoint/path 副标题 |
| B03 | 选中 / 悬停态 | 选中浅绿背景；悬停显示快捷图标 |
| B04 | 快捷操作 | 测试连接 / 编辑 / 删除 三个图标，带 tooltip，红色删除 hover |
| B05 | 新建连接入口 | 侧栏 + 按钮 / File 菜单 / 空状态入口 |
| B06 | 新建默认值 | 名称「本地 PostgreSQL」、类型 PostgreSQL、127.0.0.1:5432、postgres/postgres、TLS disable |
| B07 | 编辑回填 | 回填连接字段；密码/隧道凭据留空表示保留；标题切为编辑 |
| B08 | 引擎与默认端口 | PostgreSQL 5432、MySQL 3306、MariaDB 3307、SQL Server 1433、Oracle 1521、MongoDB 27017、SQLite 文件 |
| B09 | PostgreSQL 字段 | 主机/端口/默认数据库/用户名/密码/TLS/SSH |
| B10 | MySQL / MariaDB 字段 | 同上；TLS 模式支持 |
| B11 | SQLite 字段 | 数据库文件路径 |
| B12 | SQL Server 字段 | 默认实例字段 +「加密连接」「信任服务器证书」复选 |
| B13 | Oracle 字段 | 服务名 / 用户名 / 密码 / 端口 |
| B14 | MongoDB 字段 | URI 密码框 + 默认数据库(可选) + 安全存储说明 |
| B15 | 密码显隐 | 眼睛图标切换 |
| B16 | TLS 模式 | 4 档文案：不使用 TLS（明文）/ TLS（不校验服务器证书）/ TLS + 校验证书链 / TLS + 校验证书链与主机名；动态说明；require 警告；verify-ca/full 的 CA PEM 文本域 |
| B17 | SSH 隧道表单 | 复选框 + SSH 主机/端口/用户名/已核验主机指纹/认证方式/密码或粘贴私钥/口令 + 安全说明 |
| B18 | 表单提示 | 必填星号、label、placeholder、底部安全存储 info alert |
| B19 | 测试连接 | 表单内测试按钮、loading、成功/失败 Alert；密码全角/TLS 版本/端口/认证失败智能诊断 |
| B20 | 保存 / 取消 | 保存后刷新列表并激活；取消不改配置 |
| B21 | 删除连接确认 | 居中二次确认，删除后选中回退、Toast 提示 |
| B22 | 持久化 | 连接配置写入本地加密/安全存储，重启恢复 |

## C. 左侧对象浏览器

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| C01 | 头部操作 | 折叠/展开控件、刷新按钮 |
| C02 | 过滤输入框 | 过滤对象 / Schema；右侧快捷键提示 |
| C03 | Ctrl+P 搜索 | Ctrl+P 聚焦侧栏对象过滤输入框（旧版 DatabaseObjectTree；全局对象搜索弹窗由工具栏按钮/菜单打开） |
| C04 | 树层级 | 连接 → 当前数据库 + 其它数据库 → Schema → Tables/Views/Functions |
| C05 | 默认展开策略 | 只展开连接与当前数据库层，Schema/Tables 默认折叠，不自动展开全树 |
| C06 | 表懒加载分组 | 字段 / 索引 / 外键 / 分区，按需加载，带失败提示 |
| C07 | 行样式 | 24px 树节点、16px 图标槽、箭头、缩进、长名截断 |
| C08 | 连接节点菜单 | 新建 SQL、搜索对象、测试/编辑连接、刷新、备份/恢复、结构同步、删除连接 |
| C09 | 数据库节点菜单 | 新建 SQL、搜索对象、返回默认数据库、备份/恢复、结构同步、PG 扩展/VACUUM/REINDEX、MySQL PROCESSLIST/FLUSH、复制库名、刷新 |
| C10 | 同实例多数据库 | 懒加载并切换其它数据库；当前库提示；切回默认库 |
| C11 | Schema 菜单 | 新建 SQL、新建表、PostGIS 新空间表草稿、修改所有者、复制 Schema 名、刷新 |
| C12 | 表分组菜单 | 新建表、PostGIS 空间表、导入数据、刷新表列表 |
| C13 | 表节点菜单 | 查询前 100 条、查看字段、转储 SQL/结构 SQL、打开表编辑数据、设计表、空间结构(空间处理器/索引诊断/添加几何列/创建空间索引/添加约束)、新窗口 SELECT、导入、传输数据、权限、复制、重命名、复制表、维护、清空/删除、刷新 |
| C14 | 视图节点菜单 | 查询前 100 条、查看定义、设计/重命名/删除、复制、刷新 |
| C15 | 函数节点菜单 | 查看函数定义/SQL 草稿、复制名称、刷新 |
| C16 | 节点交互 | 单击选择/加载列；双击预览前 100 条；键盘 Enter；右键选中态 |
| C17 | 过滤行为 | 按表/视图名/字段名实时过滤，保留祖先链，无匹配空态 |
| C18 | 刷新行为 | 清除字段/外键/索引/分区缓存后重新拉取 |

## D. SQL 工作台

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| D01 | 工作区头 | 图标 + 「SQL 查询」+ 副标题 + 右侧工作区切换 |
| D02 | 连接工具栏 | 查询连接（名称 · engine）、数据库、Schema、环境标签（默认/开发/测试/生产）、只读锁 |
| D03 | 工具栏动作顺序 | 新建查询、执行查询、打开 SQL、保存、格式化、查询构建器、执行并导出、空间预览、AI 助手、历史、刷新 |
| D04 | 执行状态 | 运行中禁用/加载、取消查询、只读锁红色/黄色图标与「只读锁」文本 |
| D05 | 窄屏自适应 | 宽屏单行，窄屏自动换行不挤压/不竖排 CJK |
| D06 | SQL 标签页 | 多标签、active 状态、连接名、脏标记、关闭 ×、新建 +、溢出滚动 |
| D07 | 标签右键菜单 | 重命名、新建查询、复制标签页、关闭、关闭其他、关闭右侧、关闭所有 |
| D08 | 标签双击重命名 | 弹窗修改标题 |
| D09 | SQL 编辑器 | 行号栏、等宽字体、20px 行高、当前行高亮/选区、自动换行关闭、横向滚动 |
| D10 | 语法高亮 | 关键字、函数、字符串、标识符、数字、注释、操作符；SQL/PostgreSQL 方言 |
| D11 | 美化格式化 | Ctrl+Shift+F；支持选区；保持字符串/注释 |
| D12 | 注释切换 | Ctrl+/；空行保持；取消注释 |
| D13 | 查找替换 | Ctrl+F / Ctrl+H；匹配计数、上一个/下一个、区分大小写、替换当前、全部替换、Esc 关闭 |
| D14 | 智能补全 | Ctrl+Space 或输入 ST_ 触发；表名/字段/关键字/PostGIS 函数；选择插入 |
| D15 | 编辑器右键菜单 | 运行 SQL、查找/替换、格式化、注释、大小写、复制/剪切全部、清空 |
| D16 | 选中部分执行 | 有选区仅执行选区；无选区执行全文；头部显示选区字符数 |
| D17 | 多语句执行 | 按分号/字符串安全拆分；逐条执行；错误中断；多结果集 Tab（结果 1/结果 2） |
| D18 | 风险与安全 | 只读锁拦截写/DDL 并 Toast 警告；高危 SQL / 生产写入弹居中确认；取消不执行 |
| D19 | 查询预览上限 | 默认预览 1,000 行/16MiB；显示真实总行数、已预览行、省略提示条 |
| D20 | 空 SQL / 无连接 | 输入空 SQL 或未选连接时警告 Toast，不执行 |
| D21 | 取消执行 | 运行中按钮变「取消查询/取消执行」，AbortHandle 中止任务并恢复状态 |
| D22 | 执行并导出 | 导出完整查询结果 CSV/流式，而非仅当前预览 |
| D23 | 打开/保存 SQL | 文件选择器读取 .sql/.txt 到当前 tab；保存当前 tab 并提示 |
| D24 | 结果工具栏 | 「⊞ 查询结果」、快速筛选输入、匹配 X / Y 行、导出 CSV、行/列/耗时统计 |
| D25 | 结果表格样式 | 28px 表头、26px 行高、细边框、斑马纹、行号列、表头 sticky、hover 高亮 |
| D26 | 列宽拖拽 | 表头右边缘 7px 热区拖动；60–4000px；按列名记忆；双击恢复默认；hover 蓝线 + col-resize 光标 |
| D27 | 单元格选择 | 单格、Ctrl 多格、Shift 范围、拖拽范围、点行号选整行、点列头选整列、角落全选、Ctrl+A |
| D28 | 复制快捷键 | Ctrl+C 复制选中区域（TSV）；Ctrl+Shift+C 含表头；无选区复制全部 |
| D29 | 单元格右键菜单 | 查看详情、空间预览、复制数据/表头+数据/表头、CSV(含/不含表头)、JSON、INSERT、当前单元格、整行、整列(含/不含表头)、列名、全选、已选统计 |
| D30 | 列头右键菜单 | 复制列名、复制整列含/不含表头、仅复制全部表头、全选结果 |
| D31 | 行号右键菜单 | 复制整行、复制当前行为 INSERT |
| D32 | 单元格详情弹窗 | 行号 + 列名标题；JSON 自动美化；长文本/WKT/GeoJSON 预览；复制并 Toast；Esc/关闭 |
| D33 | 几何单元格显示 | 原始 WKB Hex / WKT 文本显示，不替换为抽象标签；可点击打开空间预览 |
| D34 | 空结果态 | No data 图标 + 文案，不贴底 |
| D35 | 底部状态行 | 最近操作状态 + 库 · Schema · 总行数 |

## E. 空间结果预览抽屉

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| E01 | 抽屉形态 | 右侧抽屉默认约 1120px；标题/副标题；Esc/关闭；全屏切换 |
| E02 | 空间列选择 | 自动识别可渲染几何列；下拉切换 |
| E03 | 渲染模式 | 单一符号 / 分类渲染 / 分级渲染 / 热力图 + 专题字段选择 + 图例 |
| E04 | 底图叠加 | 无底图 + 所有启用 XYZ 底图；Web 墨卡托瓦片加载；CRS 不兼容警告 |
| E05 | 要素统计 / MVT | 显示要素数 / 源行数；MVT 列识别、MVT 图层过滤、手动 Z/X/Y |
| E06 | 导出 GeoJSON | 导出当前预览要素为 GeoJSON |
| E07 | 发送到 GIS AI | 将空间结果/文件发送到 GIS AI 工作集 |
| E08 | 选择要素 | 点击地图要素命中、高亮；268px 右侧属性面板显示源结果行号、几何类型、可用 SRID 与全部属性；属性名在 92px 列左对齐、行间距紧凑；未选择时显示提示；工具栏提供缩放到选中要素 |
| E09 | 测距 | 点选测距折线；显示距离标签/总长；达到 2 点后可完成测量，未完成时显示虚线；清除操作在测量模式保持可见并可点 |
| E10 | 测面 | 点选测量多边形；显示面积标签/总面积；达到 3 点后可完成测量，未完成时显示虚线与半透明填充；清除操作在测量模式保持可见并可点 |
| E11 | 缩放工具 | 放大 +、缩小 −、缩放至全图 |
| E12 | 鼠标交互 | 拖拽平移、滚轮以指针为中心缩放、hover 世界坐标 |
| E13 | 渲染正确性 | 凹多边形耳切填充无射线/尖刺/连线错误；极小多边形可见 |
| E14 | 地图预览限制 | 大数据/预览采样/几何截断提示 |
| E15 | 保存为空间命名图层 | PostgreSQL 查询结果提供命名入口；确认后在新查询标签页生成 `CREATE VIEW` 草稿，不自动执行 |

## F. GIS 数据交换页（4 模式）

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| F01 | 页头与工作区 | 图标 + 「GIS 数据交换」+ 副标题 + 右侧工作区切换；GIS 页面左侧对象栏宽度与 Web 版对齐，不影响其他 Rust 工作区的侧栏状态；模式状态行紧跟内容卡片 |
| F02 | 模式分段 Tab | 导入矢量数据 / 从数据库导出 / 矢量文件转换 / 数据库之间迁移；右对齐；带图标 |
| F03 | 导入 · 源文件 | 拖拽/点击选择文件；支持 SHP/GeoJSON/GPKG/KML/GML/TAB/DXF 等；.gdb 目录按钮；加载中；已识别驱动/图层 |
| F04 | 导入 · 数据与空间预览 | 默认展示区域；加载中 spinner；地图渲染/底图切换/缩放(+/-/全图)；空态说明 |
| F05 | 导入 · 预览样本 | 属性表分页/行数/总要素；地图与属性行双向定位；识别面板 |
| F06 | 导入 · 目标数据库 | 连接、数据库、目标表(schema.table)、导入模式 新建/追加/覆盖 |
| F07 | 导入 · 参数 | 文件编码/自动识别；源 CRS/自动；目标 CRS；几何列；检查几何；导入前修复无效几何；自动建空间索引 |
| F08 | 导入 · 高级选项 | 字段筛选/映射/重命名/类型；GDAL 创建选项；PROJ pipeline；ZIP 成员编码 |
| F09 | 导入 · 执行 | 开始导入按钮/禁用条件、进度条、取消任务 |
| F10 | 导出 · 源 | 源连接/库/Schema/源表/刷新；空间表列表 |
| F11 | 导出 · 参数 | 输出格式、输出路径、图层名、源 CRS/目标 CRS、目标编码、字段映射、导出前检查 |
| F12 | 导出 · 执行 | 开始导出、进度、取消、完成提示 |
| F13 | 转换 · 源 | 源文件路径 + 选择文件 + .gdb 目录；源图层选择；源文件编码；源 CRS |
| F14 | 转换 · 目标 | 输出格式列表、输出路径、输出图层名、目标 CRS、目标编码、修复几何、开始转换 |
| F15 | 迁移 · 源 | 源连接、源数据库、源表、刷新源表清单 |
| F16 | 迁移 · 目标 | 目标连接；PostgreSQL/MySQL/MariaDB/SQL Server 显示异步加载的目标数据库选项并让选择应用于迁移连接；其他引擎隐藏不可切换的数据库控件；目标表(schema.table)、每批写入行数 pageSize、开始迁移 |
| F17 | 错误与提示 | GDAL/CRS/连接错误提示，操作成功/失败 Toast，任务状态 |
| F18 | 矢量文件兼容 | SHP/GPKG/GeoJSON/TAB/KML 等真实文件加载元数据、CRS、要素数 |

## G. MongoDB 文档工作台

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| G01 | 未选 Mongo 引导 | 未选择 MongoDB 连接时显示插图提示，不显示查询面板 |
| G02 | 左侧对象区提示 | 切到 Mongo 后左树显示文档浏览器提示与跳转按钮 |
| G03 | 顶部查询卡 | 数据库、集合选择、Find/Aggregate 切换、Ping、2dsphere 索引、Mongo AI、执行查询 |
| G04 | Find 查询 | Filter JSON、Projection JSON、Sort JSON、Skip、Limit |
| G05 | Aggregate | 多行 Pipeline JSON 编辑器 + 执行 |
| G06 | 结果视图 | 树形 / 表格 / 地图 三种视图切换 |
| G07 | 文档行操作 | 复制文档、弹窗编辑、二次确认删除 |
| G08 | 导入导出 | JSON/GeoJSON 导入与导出、集合导出 |
| G09 | Mongo AI | 模式切换、示例、生成 JSON、填入查询框 |
| G10 | 2dsphere 索引 | 查看/检查空间索引状态 |

## H. 右侧抽屉 / 高级工具

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| H01 | 备份 / 恢复抽屉 | 640px；Tab 备份/恢复；备份连接、Schema、包含数据、输出路径、开始备份、范围说明；恢复选择 SQL 文件、目标连接、顺序执行说明、缺少文件禁用 |
| H02 | 数据同步抽屉 | 820px；源/目标连接、Schema、表三级选择；替换/追加模式；覆盖警告；差异预览；开始同步 |
| H03 | 结构同步抽屉 | 860px；源/目标选择、对比、删除选项、差异表（表/变更/原因/风险/SQL）、逐项选择、应用 |
| H04 | 表设计器抽屉 | 900px；连接/Schema；新建/修改切换；列编辑表（名/类型/长度/精度/可空/主键/默认值/注释）；索引/外键分组；DDL 预览；执行 |
| H05 | 自动化调度抽屉 | 840px；列表六列（名称/类型/间隔/状态/上次执行/操作）；空态；新建编辑；SQL/备份任务；立即执行/删除 |
| H06 | BI 图表/仪表盘 | 1040px；图表设计/仪表盘两页签；数据源+SQL、图表类型、X/Y、聚合、预览、标题、保存；5 种图表；空态/刷新 |
| H07 | AI SQL Assistant | 500px 右侧抽屉；连接/库、7 种任务、问题输入与字数计数、表结构勾选、Schema 索引管理、生成/消息流、Diff 对比、插入/复制 |
| H08 | 查询历史抽屉 |  середине；搜索、收藏/取消、过滤、SQL 预览、耗时/行数/状态、载入编辑器、删除/清空 |
| H09 | 空间索引诊断抽屉 | 640px；只读提示；连接、Schema、表选择；开始诊断；结果表/建议；不执行写操作 |
| H10 | 图层体检抽屉 | 选择矢量文件；显示驱动/CRS/要素数/范围；无效几何数与样本；错误态 |
| H11 | Mongo AI 抽屉 | Find/Aggregate/2dsphere 模式、示例、生成 JSON、错误提示 |
| H12 | Spatial Harness（原 GIS AI 助手） | 见 K 节细项；已收进顶栏「更多 ▾」首项并默认最大化嵌入工作区 |

## I. 弹窗与辅助工作流

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| I01 | 空白对象/连接空态 | 无连接空态、无表空态、无数据/无结果空态文案完整 |
| I02 | 查询构建器 | 680px；提示不自动执行；表/视图下拉；字段勾选带类型滚动；WHERE；ORDER BY + 降序；LIMIT；生成并插入编辑器 |
| I03 | 全局对象搜索 | 560px；搜索输入；匹配表/视图；行数；点击定位/预览前 100 |
| I04 | 表结构弹窗 | 680px；字段表格（名/类型/可空/主键/默认值）；转储 DDL 草稿；打开设计器 |
| I05 | 单元格详情 | 见 D32 |
| I06 | 重命名标签 | 输入新标题、确定插入/取消 |
| I07 | 命名 SQL 草稿 | 新表/添加几何列/空间索引/约束/权限/重命名表/复制表/重命名字段等提示与默认值；插入 SQL 标签不执行 |
| I08 | PostGIS 空间处理器 | 从表菜单打开；10 类空间分析算子选择；参数/源图层/输出表；生成 SQL 草稿 |
| I09 | 表数据在线编辑器 | 主键校验、分页加载、单元格内联编辑、修改高亮、按主键批量 UPDATE、只读锁阻止提交 |
| I10 | 跨表数据传输 | 源/目标表、批大小、字段映射、追加/替换、执行进度 |
| I11 | GIS AI 关联数据库授权 | 选择连接/数据库/Schema/表；L1 只读 / L2 读写审批 / L3 DDL 二次审批；授权后挂载工作集 |
| I12 | AI 模型设置 | Chat/Embedding/Rerank 分组；模型列表/默认模型；API Key/Base URL/模型名；启用开关；隐私/安全存储说明；连通性测试；保存 |
| I13 | 地图底图设置 | 底图卡片：名称、子域、URL 模板、CRS、最小/最大层级、不透明度、启用、删除；新增/示例/校验；保存 |
| I14 | 安全审计与团队配置 | 3 页签：审计日志（状态/时间/耗时/连接/SQL）、团队配置脱敏预览/导出/导入、一键诊断信息预览/导出 |
| I15 | 高危 SQL 确认 | 480px；原因 Alert、SQL 预览、确认继续执行/取消、遮罩 |
| I16 | 删除连接确认 | 420px；危险 Alert；确认删除/取消 |

## J. 配置 / 存储 / 网络与引擎

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| J01 | 连接存储 | 连接配置持久化；重启恢复；本地加密/安全存储提示 |
| J02 | 查询历史持久化 | 执行 SQL 后写入历史，重启恢复，受 retention 限制 |
| J03 | 模型配置持久化 | ai-settings 保存 Chat/Embedding/Rerank 与默认模型 |
| J04 | 底图配置持久化 | basemaps + active basemap 持久化 |
| J05 | 自动化/模板/历史/GIS AI 位置 | 自动化任务、GIS 模板/历史、自动批准、窗口位置跨重启记忆 |
| J06 | 审计日志 | 连接、执行、危险 SQL、授权等操作记录 |
| J07 | 队列/后台任务 | 异步查询、GDAL 操作、停止/取消、进度事件，不阻塞 UI |
| J08 | 多数据库引擎 | PostgreSQL/PostGIS、MySQL、MariaDB、SQLite、SQL Server、Oracle、MongoDB 均有连接/列表/查询/测试链路 |
| J09 | GDAL/GEOS 运行时 | 自动定位 `apps/desktop/resources/gdal/bin`；缺失/失败给出明确错误 |
| J10 | 离线/错误边界 | 网络/API 失败、权限失败、解析失败均有可读错误，不崩溃 |

## K. Spatial Harness（原 GIS AI 助手，细项）

| ID | 功能点 | 期望行为 / 来源 |
|---|---|---|
| K01 | 入口与启动器 | 顶栏「更多 ▾」首项 `Spatial Harness`（点击直接最大化嵌入当前工作区，支持从 SQL 编辑器等任意页面拉起）；GIS 页仍保留右下角可拖动胶囊，拖动不误触打开、位置记忆 |
| K02 | 工作台窗口 | 默认最大化无缝铺满工作区（无外边距、直角、无阴影）；支持还原为浮窗、标题栏拖动、位置记忆、关闭 |
| K03 | 当前工作集 | 选择文件（多选）、加载示例、关联数据库；文件清单与要素/CRS 元数据；数据库授权条目 |
| K04 | 工作集保护 | 未选择文件仅知识问答（提问），禁止数据处理 Run；提示语明确 |
| K05 | 输入区 | 多行提示、字数、发送指令/提问按钮、Ctrl+Enter |
| K06 | 计划执行 | 自动规划步骤：stepId、标题、toolName、风险 L1/L2/L3、状态、参数、输入/输出句柄、依赖、耗时、摘要、警告 |
| K07 | 风险门控 | L1 自动；L2 分析步骤确认卡；L3 写入/导出确认卡；无自动批准必须卡住 |
| K08 | 自动批准 | 自动批准全部开关；开启后顺序执行；记录日志；状态持久化 |
| K09 | 人工操作 | 运行中停止、本步结束后暂停、继续执行、纠偏指令、拒绝步骤 |
| K10 | 工具执行 | inspect/preview/check/fix/simplify/centroid/convex_hull/buffer/clip/attribute_filter/spatial_filter/calc_geometry/convert 等真实执行并产出 T* 临时图层 |
| K11 | 产出区 | 临时图层列表、要素/CRS 摘要、路径、复制路径/导出；新产出自动出现在预览 |
| K12 | 图层叠加预览 | 地图画布 + 多图层叠加 + 颜色/显隐/要素数；跟随工作集/产出更新 |
| K13 | 流水线模板 | 成功运行后输入名称保存；模板列表运行/删除；重跑句柄重映射 |
| K14 | 历史记录 | 记录时间/文件/指令；面板展开/清空/回填文件与指令；持久化 |
| K15 | 实时日志控制台 | 底部固定、可折叠、计数、时间/来源/级别文本、自动滚动最新 |
| K16 | 58 工具目录（Web / Rust 对齐） | 全部 58 个工具、风险标签、分类筛选、名称搜索、手动运行/审批 |
| K17 | 模型接入 | GIS AI 可使用已配置模型进行更自由的规划（原版 Tool Calling），模型缺失时明确提示 |
| K18 | GIS 关联库 / 入库 | 授权连接用于 PostGIS/任意空间库导入导出，L3 审批 |

## L. 多引擎扩展与商业化能力双端对齐状态（2026-12-22）

| 编号 | 功能点 | `web` 版 | `rust` 版 | 备注 / 差异化说明 |
| :--- | :--- | :---: | :---: | :--- |
| L01 | 17 引擎定义与 `EngineCapabilities` / `CommercialCapabilities` | ✅ | ✅ | `[web+rust]` `packages/shared` 与 `crates/storage-core` 对齐 |
| L02 | ClickHouse / Trino / Elasticsearch HTTP 驱动 | ✅ | ✅ | `[web+rust]` `packages/database`（Node 18+ `fetch`，默认 `1,000 行` 预览上限）与 `crates/db-core` |
| L03 | 达梦 DM8 原生直连（`dmdpi.dll`） | 隐藏 | ✅ | `[rust-only]` 依赖原生 DLL；`web` 版连接表单已隐藏 `dm8` |
| L04 | Hive / Spark 原生直连 | 隐藏 | 跳过 | 已确认由 Trino 455 联邦查询覆盖 |
| L05 | 对象浏览器右键菜单按引擎能力门控 | ✅ | ✅ | `[web+rust]` 统一走 `getEngineCapabilities` / `capabilities()` |
| L06 | SQL / DSL 内置代码片段库 | ✅ | ✅ | `[web+rust]` `SqlWorkbenchPage` 工具栏「片段」与 `app-native` 已接入 |
| L07 | 自动化任务 5 字段本地时间 Cron 调度 | ✅ | ✅ | `[web+rust]` 预设按钮、表达式输入与中文描述预览对齐 |
| L08 | 可视化执行计划（结构化树 / 文本回退 + 扫描警告） | ✅ | ✅ | `[web+rust]` `web` 端经 `workbench-parity.ts` 覆盖支持通用 SQL IPC 的引擎，其余自动隐藏 |
| L09 | 活动会话监控与终止查询 | ✅ | ✅ | `[web+rust]` `web` 端支持 PG/金仓/高斯、MySQL 系/Doris/StarRocks、ClickHouse、SQL Server、Oracle（终止按 `supportsKillQuery` 门控） |
| L10 | 结果集快捷复制（NDJSON / Markdown / SQL INSERT） | ✅ | ✅ | `[web+rust]` `INSERT` 按 `supportsSqlInsertExport` 门控 |
| L11 | 手动事务控制 / ER 图 / 扩展对象 / RBAC 权限矩阵独立弹窗 | 共享层已就绪 | ✅ | `[rust-only]` UI 弹窗暂仅 `rust` 版接入；`web` 端共享解析/校验层已就绪，未暴露空按钮 |
| L12 | 三个工作区侧栏宽度与 Header 高度统一 | ✅ | ✅ | `[web+rust]` `app-native` 移除 `gis_sidebar_width` 覆盖与多余留白 |
| L13 | GIS AI 助手产出「复制路径 / 导出 / 导入数据库」与当前指令常驻 | ✅ | ✅ | `[web+rust]` `web` 补齐「导入数据库」并打通 `GisExchangePage`；`rust` 补齐「导出」「导入数据库」与大文件后台异步 |
| L14 | GIS AI 助手 GPU 画布隔离 / 拖动边界 / 最大化左右双栏 / 58 工具全量实现 | ✅ | ✅ | `58 工具 [web+rust]` `web` 与 `rust` 均补齐 Delaunay 三角剖分、面转线、线转面、最小外接矩形；`GPU 画布隔离/拖动边界等 [rust-only]` `gpu_map.rs` 按 `(canvas_id, slot)` 隔离及精确几何相交判定 |
| L15 | RecodeX 风格三层编码诊断与 `U+FFFD` 物理损坏护栏 | ✅ | ✅ | `[shared]` `crates/gis-core/src/encoding_diag.rs` 与 `packages/shared/src/encoding-diag.ts` 对齐；已接入 `gis_detect_encoding` 与 `app-native` 导入提示条 |
| L16 | 超大幅面高清地图配图与后台出图（PNG / JPEG / GeoTIFF / PDF） | ✅ | ✅ | `[shared]` + `[web+rust]` 共享内核 `crates/map-export`（512px 条带流式渲染、XYZ 瓦片缓存、PNG/SVG 图标、分类/分级、中文 Halo 与内置开源字体兜底、6 项整饰）；`web` 版通过 `src-tauri/src/print_commands.rs` + `MapPrintModal.tsx`（固定轻量 SVG 取景，严禁浏览器大图渲染；`inlineGeojson ≤ 2,000 / 4 MiB`，大 SQL 走临时 `.geojsonl`；软告警 `>15k`）；`rust` 版通过 `print_layout.rs`（`inlineGeojson ≤ 20,000 / 32 MiB`，软告警 `>20k`） |
| L17 | Redis 数据库接入（第 18 引擎、RESP2 驱动与公共能力适配） | 驱动已就绪 / 外壳待补齐 | ✅ | `[web+rust]` 分层双端同步：`shared`（`packages/shared` + `crates/storage-core` 第 18 引擎 `"redis"` / `6379`、`EngineCapabilities`/`CommercialCapabilities`、内置片段 `rdinfo`/`rdscan`/`rdclients`/`rdbsize` 与导出门控）与 `web` 驱动/核心层（`packages/database` 纯 Node RESP2 驱动、`packages/core`、`packages/ai`）已同步；`rust` 版全栈原生实现（`crates/db-core` RESP2/TLS/SSH/会话监控 + `crates/app-native` 连接表单、`db0..db15` 切换、`SCAN` 键浏览、类型/TTL 元数据、有界预览与只读/高危命令行拦截）；`web` 版 legacy Phase-0 vendor 桌面外壳（`apps/desktop/src/vendor/App-D3avBeWb.js`）、`apps/tauri-sidecar` 与 `apps/cli` 交互式入口随 ClickHouse/Trino/ES 统一待补齐 |
| L18 | DuckDB 数据库接入（第 19 引擎、CLI `-json` 桥接与双端适配） | 驱动已就绪 / 外壳待补齐 | ✅ | `[web+rust]` 分层双端同步：`shared`（`packages/shared` + `crates/storage-core` 第 19 引擎 `"duckdb"` / 文件或 `:memory:`、OLAP `has-more-only` 能力矩阵、内置片段 `ddtables`/`ddsum`/`ddpq`）与 `web` 驱动/核心层（`packages/database/src/duckdb.ts` 零外部依赖 CLI 桥接、`packages/core`、`packages/ai`）已同步；`rust` 版完成 `crates/db-core/src/duckdb.rs`（CLI `-json` 驱动、`EXPLAIN` 文本计划、SSH 跳过）与 `crates/app-native` 文件连接表单；`web` 版 legacy Phase-0 vendor 桌面外壳与 `apps/cli` 交互式入口随 ClickHouse/Trino/ES/Redis 统一待补齐 |
| L19 | GIS 图层编辑（R1）：新建 `Point` / `LineString` / `Polygon` 图层、自定义属性与架构编辑、15 种矢量导出及数据库写回/另存为新表 | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现并对齐语义：共享内核 `crates/gis-core/src/layer_edit.rs`、`crates/gis-node` 与 `packages/gis/src/edit-kernel.ts`（含 `DBSTUDIO_GIS_ENGINE=cli` 回退）；支持 15 种矢量格式导出（`.gpkg`/`.geojson`/`.shp`/`.kml`/`.tab`/`.mif`/`.sqlite`/`.gml`/`.gpx`/`.fgb`/`.parquet`/`.arrow`/`.geojsonl`/`.jsonfg`/`.gdb`，含 0 要素空图层保留字段架构与 CRS 导出）及 8 类空间数据库（PostgreSQL/Kingbase/openGauss、SQLite/GeoPackage/SpatiaLite、MySQL/MariaDB、SQL Server、Oracle）事务级「写回原表」（校验原连接绑定与主键并在成功后清空撤销/重做栈）与「另存为新表」；`web` 端为 `GisEditWorkspace.tsx` + `packages/core/src/gis-edit-service.ts` + `executeTransactionStatements`；`rust` 端为 `crates/app-native/src/gis_editor.rs` + `crates/db-core/src/spatial_edit.rs` |
| L20 | GIS 图层编辑（R2）：参考影像叠加与交互式 GCP 地理配准（`Affine` / `Polynomial2`） | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：共享层 `crates/gis-core/src/georef.rs` 与 `packages/gis/src/edit-kernel.ts` 统一求解仿射（`>=3` GCP）与二次多项式（`>=6` GCP）正反变换、共线校验、单点残差及 RMS 误差，空图层首次配准自动适配视口；`web` 端（`GisGeorefPanel.tsx` + `GisEditMap.tsx`）采用兼容 WebView2 109 的 SVG `matrix(...)` 与 2D `<canvas>` 栅格变换（PNG/JPEG/WebP/BMP `<=16 MiB / 4096px`，GeoTIFF 经 `GdalService.renderRasterPreview` 转 `<=2048px` 预览）；`rust` 端（`map_editor.rs` + `map_view.rs`）通过原生 GPU 纹理与 `1×1`（`Affine`）/ `8×8`（`Polynomial2`）网格渲染，图层层级均位于底图之上、矢量编辑层之下 |
| L21 | GIS 图层编辑（R3）：矢量文件与数据库表/只读 SQL 加载、几何与属性编辑、有效性修复及双端分级容量阈值 | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：支持矢量文件（自动过滤 `geom`/`geometry` 保留字段、多图层选择及 `EncodingBlocked` 编码恢复/手动编码/`acceptGarbledText` 重试）与空间库表/只读 SQL 加载；支持绘制、平移、删除、顶点增删移、边调整、属性编辑、200 步撤销/重做与结构/GEOS 几何校验修复；差异化阈值按端配置：`web` 端 `defaultWebEditLimit` 限制为点类 `100,000` 行、线面及多部件 `10,000` 行（硬上限 `100,000`），`rust` 端 `RUST_EDIT_ROW_CAP = 100_000`（全几何类型默认 `100,000` 行 + `512 MiB` GDAL 预览缓冲 + `wgpu` 原生 GPU 绘制），超限均显式展示截断与省略行数提示 |
| L22 | GIS 图层编辑（R4）：ArcMap 风格空间捕捉（`Endpoint > Vertex > Edge`）与可视化指示器 | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：共享 `StrTree` + 包围盒裁剪与屏幕容差换算（`1.0..=100.0 px`，默认 `12.0 px`），严格按端点 `Endpoint`（方块）> 顶点 `Vertex`（圆圈）> 边 `Edge`（菱形）优先级捕捉，并排除当前拖拽顶点及其关联边自捕捉；`web` 端通过 `crates/gis-node` `snapPointJson`（CLI 回退纯 TS `SnapIndex`）+ `GisEditMap.tsx` SVG 指示器；`rust` 端通过 `crates/gis-core/src/snapping.rs` + `map_view.rs` GPU 指示器同步呈现 |
| L23 | Spatial Harness 闭环 ReAct 自主试错与自愈运行时（Tool-Calling + 结构化 Observation + 熔断 + 血缘裁剪） | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：共享层 `crates/ai-core`（原生 OpenAI `tools`/`tool_calls` + `reasoning_content` + `UnsupportedTools` 自动识别）与 `crates/gis-agent/src/react_loop.rs`（`ReactBudget` 12 轮/4 次连续错误熔断、重复失败调用指纹拦截、0 要素 Post-flight 观测回灌、JSON ReAct 降级、实时纠偏与模板血缘裁剪）；`rust` 版（`crates/app-native`）与 `web` Tauri 版（`src-tauri/src/native_gis_agent.rs`）均直接驱动共享 `react_loop`，独立 Node 版（`packages/gis-agent/src/engine.ts`）对齐重复失败熔断与 Post-flight 观测回灌，双端 UI 同步展示自愈进度、「已自动换方案」徽章与最终结论 |
| L24 | WhiteboxTools（MIT）440+ 专业算子可选后端与 ReAct 按需发现接入（`gis_whitebox_search` / `gis_whitebox_run`） | ✅ | ✅ | `[shared]` + `[web+rust]` 双端已同步实现：共享层 `crates/gis-agent/src/whitebox.rs`（自动发现 `whitebox/whitebox_tools.exe` 或 `DBSTUDIO_WHITEBOX_BIN`、`--listtools`/`--toolparameters` 按需检索、句柄 `L*`/`T*` 自动解析、严格工具名/参数防注入白名单与 L2 临时目录沙箱隔离），同时驱动 `rust` 原生版与 `web` Tauri 版；独立 Node 版经 `packages/gis-agent/src/tools/descriptors-whitebox.ts` 同步对齐；作为可选组件离线运行，未放置 `whitebox_tools.exe` 时给出清晰安装引导而不影响基础包体积 |



## R. 远程运维（SSH 终端与 SFTP / FTP(S) 文件传输）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 状态 |
|---|---|---|---|---|---|
| R01 | 主机配置 CRUD、分组、复制、`EnvironmentTag` 警示色标 | `[shared]` + `[web+rust]` | `RemoteHostModal`（经 `RemoteNetDiagOverlay.tsx` 在运行态桌面壳子全屏挂载） | `RemoteWorkspaceState` | 已实现 |
| R02 | 支持协议：`SSH`、`SFTP`、`FTP`、`FTPS (Explicit/Implicit)` | `[shared]` | `remote-core` + Tauri | `remote-core` | 已实现 |
| R03 | 认证方式：密码、私钥文件/正文（含口令）、匿名 FTP | `[shared]` | 共享 `remote_hosts.json` | 共享 `remote_hosts.json` | 已实现 |
| R04 | 多标签交互式 SSH 终端（`xterm-256color`、resize、保活、重连、搜索、清屏） | `[shared]` + `[web+rust]` | `@xterm/xterm` (5,000 行)（经 `RemoteNetDiagOverlay.tsx` 挂载） | `vt100` + `egui::Painter` (20,000 行) | 已实现 |
| R05 | 主机指纹 TOFU（首次确认 / 变更红框告警阻断） | `[shared]` + `[web+rust]` | 确认弹窗 | 确认弹窗 | 已实现 |
| R06 | 快捷命令片段（Snippets）一键发送 | `[shared]` + `[web+rust]` | 下拉菜单 | 菜单栏 | 已实现 |
| R07 | SFTP / FTP 文件浏览、拖拽上传、下载、进度条、取消 | `[shared]` + `[web+rust]` | `RemoteFileBrowser` | `TableBuilder` + `rfd` | 已实现 |
| R08 | 新建目录、重命名、递归删除确认、`chmod`（SFTP）、小文本在线编辑 | `[shared]` + `[web+rust]` | `Monaco Editor` (2 MiB) | 原生等宽编辑器 (5 MiB) | 已实现 |
| R09 | SSH 会话内一键打开同通道 SFTP（零二次握手） | `[shared]` + `[web+rust]` | 「打开 SFTP」按钮 | 「打开 SFTP」按钮 | 已实现 |
| R10 | 远程操作审计日志（登录/断开/上传/下载/删除/改名/改权/编辑） | `[shared]` | `storage-core` 审计日志 | `storage-core` 审计日志 | 已实现 |


## N. 网络诊断工具箱（ReqX `netdiag` 集成）

| ID | 功能点 | 归属 | `web` 版 | `rust` 版 | 状态 |
|---|---|---|---|---|---|
| N01 | 连通性探测：一键快速诊断（URL / `host:port`）、TCPing、ICMP Ping（系统 ping 降级）、批量端口扫描（含 DB 默认端口与端口段）、CIDR 扫描（上限 `4,096` / `128`，支持取消） | `[shared]` + `[web+rust]` | `NetDiagPage.tsx`（经 `RemoteNetDiagOverlay.tsx` 在运行态桌面壳子全屏挂载） | `netdiag_workspace.rs`（已优化 30px 按钮/输入框齐平、CIDR 标签、探测与监测分组分隔线） | 已实现 |
| N02 | 持续 TCPing 监测与实时延迟折线图（退出/切换自动停止） | `[shared]` + `[web+rust]` | 轻量 SVG 折线图（最近 `300` 点） | `egui_plot` 原生绘制（最近 `1,000` 点） | 已实现 |
| N03 | HTTP 五阶段链路耗时瀑布图（DNS / TCP / TLS / TTFB / Transfer） | `[shared]` + `[web+rust]` | CSS 水平瀑布条 | `egui::Painter` 瀑布条 | 已实现 |
| N04 | DNS 多服务器并行对比、TLS 证书链与剩余天数告警、CORS 预检诊断 | `[shared]` + `[web+rust]` | `NetDiagPage.tsx` | `netdiag_workspace.rs` | 已实现 |
| N05 | 本机网卡/公网 IP、CIDR 子网计算、本机监听端口与进程过滤 | `[shared]` + `[web+rust]` | `NetDiagPage.tsx` | `netdiag_workspace.rs` | 已实现 |
| N06 | UDP 文本/Hex 探测、Traceroute 逐跳流式追踪、原始 TCP 双向会话控制台 | `[shared]` + `[web+rust]` | `NetDiagPage.tsx` + Tauri `Channel` | `netdiag_workspace.rs` | 已实现 |
| N07 | 本地 Webhook Echo Server（默认 `127.0.0.1`，可选 `0.0.0.0` 风险提示） | `[shared]` + `[web+rust]` | `NetDiagPage.tsx` + Tauri `Channel` | `netdiag_workspace.rs` | 已实现 |
| N08 | 数据库连接右键 / 失败提示一键拉起网络诊断并预填 `host:port` | `[web+rust]` | `AppSource.tsx` + `workspaceStore.openNetDiag` | `main.rs` + `prefill_and_diagnose` | 已实现 |
| N09 | HTTP 接口调试器（完整版）：Method/URL、`Params/Headers/Body/Auth/Settings`、`{{变量}}` 与内置变量、集合持久化、最近响应历史、二进制/MVT 安全 Hex 预览与畸形编码告警、SSE 流式引擎 | `[shared]` + `[web+rust]` | `HttpDebuggerPane.tsx` | `http_debugger.rs` | 已实现 |

## M. 双端未对齐 / 待补齐与有意差异化清单（2026-12-25 审计）

> 规则：凡是一端已上线而另一端未补齐、仅源码壳子已接线或有意差异化的能力，均在此显式登记。

| 编号 | 功能点 | 归属 | `web` 版现状 | `rust` 版现状 | 状态 / 说明 |
| :--- | :--- | :---: | :--- | :--- | :--- |
| M01 | 桌面主外壳接入 `远程终端/FTP` 与 `网络诊断`（原 `vendor/index-CLh2VPBN.js` 未含路由） | `[web-only]` | **已补齐**：新增 `RemoteNetDiagOverlay.tsx` 并挂载至 `apps/desktop/src/main.tsx`，从顶栏「更多 ▾」点击即可在运行态桌面壳子打开全屏 `RemoteWorkspacePage` / `NetDiagPage`（支持 Esc/返回按钮关闭；不破坏 Server 2012 R2 兼容壳子） | 已原生实现 | **已对齐**（2026-12-25 验收通过） |
| M02 | Spatial Harness 独立打包运行 | `[web+rust]` | **已实现**：`apps/gis-agent-standalone` 可独立 `build:server` / `build:web` 并脱离桌面主程序运行 | **已补齐**：新增 `crates/spatial-harness-standalone`（可执行文件 `spatial-harness.exe`），脱离 `app-native` 独立运行并实测 `--info` 输出 63/63 工具就绪（L1: 10, L2: 46, L3: 7） | **已对齐**（2026-12-25 验收通过） |
| M03 | 达梦 DM8 原生直连（`dmdpi.dll`） | `[rust-only]` | 连接表单隐藏 `dm8` | 原生直连已接入 | 有意差异化（依赖原生 DLL） |
| M04 | 手动事务控制 / ER 图 / 扩展对象 / RBAC 权限矩阵独立弹窗 | `[web+rust]` | **已补齐**：新增 `ErDiagramModal.tsx`、`RbacModal.tsx`、`ExtendedObjectsModal.tsx`、`TransactionModal.tsx` 并接入 `Phase3Launcher.tsx`「更多 ▾」菜单 | 独立弹窗已全部接入 | **已对齐**（2026-12-25 验收通过） |
| M05 | SQL / 工作区 Header 垂直居中与网络诊断按钮规范 | `[web+rust]` | `.workspace-head` 已改为 `46px` flex 垂直居中；网络诊断沿用 AntD `Button` 组件 | `render_workspace_header` 已改为 `46px` 精确中线居中；网络诊断已统一 `30px / pad_x=14` 按钮与齐平输入框、补充 CIDR 标签 | 已对齐（组件实现方式按端区分） |
| M06 | 字体与 1px 边框渲染锐度 | `[rust-only]` | 依赖 WebView2 原生 ClearType / 灰度字体与 CSS 渲染 | 已启用 `round_text_to_pixels` + `round_rects_to_pixels` + `round_line_segments_to_pixels` + `feathering = false`（配合 4x MSAA）与增强边框/文字对比度 | 有意差异化（渲染管线不同） |
| M07 | Windows Server 2012 R2 `legacy` 通道 | `[web-only]` | 维持 WebView2 109 + Node 18 兼容及 `chrome108` 构建目标 | 不受 WebView2 约束 | 有意差异化（平台定位不同） |
| M08 | 双端性能 / 容量分级阈值 | `[web+rust]` | SQL 默认预览 `1,000 行 / 16 MiB`；图谱 `200` 节点；SSH 终端 `5,000` 行；监控折线 `300` 点；高清出图 `inlineGeojson ≤ 2,000 / 4 MiB`；GIS 线面编辑 `10,000` 行 | SQL / GIS 允许更高默认上限；图谱 `500` 节点；SSH 终端 `20,000` 行；监控折线 `1,000` 点；高清出图 `inlineGeojson ≤ 20,000 / 32 MiB`；GIS 全几何编辑 `100,000` 行 | 有意差异化（行为一致、阈值按端配置，超限均显式提示） |
| M09 | `rust` 端 `Spatial Harness` 最大化与 SQL 编辑器嵌套 | `[web+rust]` | 「更多 ▾」首项打开即最大化铺满工作区（`top: var(--wb-topbar-h)` / `left: var(--wb-sidebar-w)` / `bottom: var(--wb-statusbar-h)`） | 「更多 ▾」首项打开即最大化无缝铺满右侧工作区（`margin = 0` / `corner_radius = 0`） | 已对齐 |

## 新数据库引擎与图谱（基线 7e841af）

|范围|阶段|状态|
|---|---|---|
|[web+rust]|1 OceanBase / Greenplum / TDengine|已接入 MySQL 租户、分布策略、REST 时序目录和时间范围。OceanBase（CE 4.3.5-lts）与 TDengine（3.3.2.0）已通过本地 Docker 双端真库验收；Greenplum 因无官方单节点镜像仍为模拟协议验证|
|[web+rust]|1 InfluxDB|暂缓，选择器隐藏。v2 Flux 与 v3 SQL 需分别实现认证、目录、时间区间及协议测试；通用半开时间区间接口已预留|
|[web+rust]|2 PostgreSQL pgvector|已接入类型识别、向量折叠/复制和配置模型的文本相似检索。真实 pgvector 向量列检测与排序检索已通过本地 Docker 双端验收；自定义 Embedding 服务联调依赖用户配置|
|[web+rust]|3 Qdrant / Milvus|已交付。Web 与 Rust 统一集合对象树、字段/维度/距离/索引目录、JSON DSL 查询、Text-to-Vector 直搜与 Geo Payload 地图投影；已通过本地 Docker 真库验收（Qdrant v1.12.1、Milvus v2.5.4），并修复 Milvus `params` 数组维度解析|
|[web+rust]|4 Neo4j / 图谱视图 / 空间连线|已交付。HTTP Transactional Cypher、标签/关系/属性/索引/约束目录、Cypher 高亮补全、结果图谱 Tab（Web 200 / Rust 500 节点上限与截断提示、LOD 标签、点击属性、双击一度邻居展开）与经纬度节点有向空间连线；Rust 后台线程 Barnes-Hut 四叉树力导向布局与网格拾取，复用 GPU 画布；已通过 Neo4j 5.26 真库双端验收|

真库容器、验收命令与结果详见 `docs/parity-audit/live-acceptance-report-2026-12-25.md` 与 `docker/run-live-acceptance.ps1`。

## 矢量预览、FTP 批量传输与 Web MapLibre GPU 升级（2026-12-26）

| 编号 | 功能点 | 归属 | `web` 版现状 | `rust` 版现状 | 状态 / 说明 |
| :--- | :--- | :---: | :--- | :--- | :--- |
| V01 | 独立 QGIS 式「矢量预览」页（置于「导入矢量数据」前，默认选中） | `[web+rust]` | `GisVectorPreviewPage.tsx`（MapLibre GL WebGL GPU 渲染、多文件/目录加载、拖拽添加、显隐勾选、底图叠加、多图层命中切换与翻页属性弹窗；上限 `200,000` 要素并显式提示） | `vector_preview.rs`（`wgpu` 原生 GPU 全量流式解析、**无条数/字节上限、不采样、不简化**；`antd_select` 统一底图控件） | **已对齐**（已打包实机验证） |
| V02 | FTP / SFTP 双栏本地目录与多选快捷键批量上传/下载 | `[web+rust]` | `RemoteFileBrowser.tsx`（移除重复头部、左侧本地目录双栏、复选框 + `Ctrl/Shift/Ctrl+A/Esc` 快捷键、原生文件/目录弹窗、批量上传与批量下载；修复 `invoke_ipc` 命令名） | `remote_workspace.rs`（本地目录 + 远程目录双侧复选框、快捷键多选、批量上传与批量下载） | **已对齐**（已打包实机验证） |
| V03 | Web 版地图组件全面接入 MapLibre GL v4（WebGL GPU 渲染） | `[web-only]` | 新增 `src/map/MapLibreCanvas.tsx` + `maplibre-helpers.ts`（单测 5/5 通过），已迁移 `GisVectorPreviewPage`、`GisPreviewMap`（含框选范围 + 滚轮锚点缩放）、`MongoDocumentsPage`（复用 `GisPreviewMap`）、`SpatialResultPanel`（单一/分类/分级/原生热力图 + 测距测面）及 `GisEditMap`（混合 WebGL 底图 + 透明捕捉/配准编辑层） | 原生 `wgpu` GPU 管线，无需 MapLibre | **已对齐**（锁定 `maplibre-gl` v4.7.1 兼容 `WebView2 109`） |
| V04 | 地图预览滚轮缩放防穿透 | `[web+rust]` | `MapLibreCanvas` 拦截 `wheel` `stopPropagation()`；`MapLibrePreviewMap` 框选遮罩挂载非 passive `wheel` 监听缩放 | `map_view.rs` 兼容离散 `raw_scroll_delta.y` 并清空 `Event::MouseWheel`；`main.rs` 外层 `gx_main_scroll` 悬停地图时 `enable_scrolling(false)` | **已对齐** |
| V05 | Tauri 原生 Rust `native_ipc.rs` 通道补齐 | `[web-only]` | 补齐 `files:*` 全量弹窗/目录通道、`gis:inspect` / `gis:inspect-table` / `gis:preview` / `gis:convert` / `gis:validate` / `gis:cancel`、`mongo:*` 全量 8 个通道，以及 `database:open-scope`、`ai:cancel`、`query-history:set-retention`、`connections:backup-and-reset-unreadable` | Rust 直连原生层，无 IPC 桥接 | **已对齐** |
| V06 | `Spatial Harness` 收起态拖动与布局修复 | `[web-only]` | 修复 `GisAgentPanel.tsx` 在历史 `maximized=true` 且面板收起时拉伸遮挡顶部标签栏与无法拖动的 bug | 已原生正常 | **已对齐** |

### 共享核心修复跟踪（基线 7c05f8f）

| 功能 | 范围 | 实现与待验证项 |
| --- | --- | --- |
| H02 同步 | [web+rust] | Tauri 和原生复用 db-core 的 sync_table_with。SQLite 与 DuckDB 已验证失败回滚。远程驱动待隔离库验证。非事务替换明确拒绝，非事务追加可能部分成功。Web 增加替换确认，原生保留现有操作入口。 |
| K07 / K09 审批 | [shared] | 两个桌面入口使用运行与检查点 ID。Tauri 暂不接受 modifiedArgs 直接执行，待参数重校验后补齐。TS 独立引擎保留自身审批实现。 |
| K06 / K17 规划与独立运行 | [web+rust] | 内嵌 Tauri 与原生共用 PlanningHost，使用宿主模型。Rust CLI 可直接执行工具、模板、规则和模型任务，与独立 Web 共用配置格式。独立 Web 暂保留 TS 引擎。模型验证使用本机模拟服务。 |
| K09 / K13 模板和事件 | [web+rust] | Tauri 按已完成步骤重放模板，审批纠偏后替换旧检查点。原生和 CLI 共用核心模板与风险校验，CLI 无跨进程恢复及数据库执行器。桌面交互待实测。 |
| 查询与 GIS 预览 | [shared] | Web 主查询 1,000 行及 16 MiB，原生保留现有高预算。Tauri GIS 矢量面板限制 1,000 要素及 8 MiB，截断提供警告。其余驱动的读取侧内存界限和远端性能待验收。 |
| K07 / K18 执行宿主 | [web+rust] | Tauri、原生和 CLI 共用 ExecutionHost。原生端仅向后台任务提供已授权的连接，Tauri、CLI 不注入数据库回调。CLI 在执行计划前拒绝不支持的数据库步骤。独立 Web 继续用 TS。 |
| K10 几何指标 | [shared] | 按批移动属性和几何，避免逐行深拷贝。单图层 GeoJSON 使用流式读取器的默认图层，减少一次元数据扫描。 |
| K09 / K14 持久任务 | [web+rust] | Rust 独立 CLI 支持 prepare、resume、status、jobs、pause、cancel 和版本化审批。独立 Web 按配置显示本机只读任务列表，仍以 TS 执行现有工作台任务。两个内嵌端沿用原有会话机制，未共享 CLI 的任务库。 |
| K07 / K10 / K11 受限 Rust 执行 | [web+rust] | 独立 Web 可按配置启动本机 Rust 文件任务。支持七种单图层及四种双图层 GeoJSON 操作，审批、结果属性样本、下载、取消和清理已接入。独立 CLI 与 Web 任务库隔离，内嵌端保持现有执行路径。其余独立 Web 工具和模型仍走 TS。 |
| K04 持久任务输入保护 | [rust-only] | 新建 CLI 持久任务在恢复时核验输入内容，独立 Web Rust 任务复用。旧任务缺少指纹时兼容恢复，内嵌会话不适用。 |
| K06 / K10 / K12 / K17 独立整合包 | [web+rust] | 独立 Web 宿主模型或手动编排 1–5 步，Web 开放十一种 Rust 工具、逐步审批、分步产物和几何样本。独立工作台支持同 CRS 图层叠加、属性行联动、下载、复用步骤与导出 CLI 模板。其他工具及内嵌入口保留原实现。 |
| K10 / K17 双图层协议 v1 | [web+rust] | 独立 Web 与独立 CLI 共享裁剪、相交、差集和首匹配空间连接。独立地图支持样本分级、调色、排序和外包框选择。待补齐内嵌双端与旧模板差集语义，当前旧路径按整条要素剔除。 |

## 产品迭代路线全阶段交付（基线 07ae087 · 分支 `feat/product-iteration-roadmap` · 2026-12-27）

| 编号 | 阶段 | 功能点 | 归属 | `web` 版实现 | `rust` 版实现 | 状态 / 验收说明 |
| :--- | :---: | :--- | :---: | :--- | :--- | :--- |
| A1 | 一 | 全局命令面板 | `[web+rust]` | `apps/desktop/src/phase1/command-palette.ts` + `CommandPaletteModal.tsx`（接入 `Phase3Launcher.tsx`，保留 `Ctrl+P` 给对象搜索，可配置快捷键默认 `Ctrl+K`，支持拼音首字母/模糊匹配/MRU/不可用原因提示） | `crates/storage-core/src/workbench.rs` + `crates/app-native/src/workbench_p1.rs` | **已交付**（双端单测通过） |
| A2 | 一 | 工作现场恢复 | `[web+rust]` | `apps/desktop/src/phase1/workspace-session.ts`（按项目隔离、标签顺序/固定/草稿/光标/连接与库 Schema、`.bak` 损坏回退、恢复关闭标签、自动恢复开关、缺失连接保留草稿不自动执行） | `crates/storage-core/src/workbench.rs` (`WorkspaceSessionStore`) | **已交付**（双端单测通过） |
| A3 | 一 | 统一后台任务中心 | `[web+rust]` | `apps/desktop/src/phase1/task-center.ts` + `TaskCenterDrawer.tsx` + `TaskCenterStatusBadge`（并行独立取消、状态栏运行/异常计数、脱敏日志与产物路径、重启后运行中任务标记中断且写入任务禁止自动重试） | `crates/storage-core/src/workbench.rs` (`TaskCenterStore`) + `crates/app-native/src/workbench_p1.rs` | **已交付**（双端单测通过） |
| A4 | 一 | 高频操作增强 | `[web+rust]` | `apps/desktop/src/phase1/high-freq-actions.ts` + `CopyContextMenu.tsx` + `SqlWorkbenchPage.tsx`（最近/收藏对象、复制为 `IN (...)` 含引号/`NULL`/空字符串语义、SQL 错误行定位、脱敏错误详情复制、显式筛选范围提示） | `crates/storage-core/src/workbench.rs` (`format_in_clause` / `parse_sql_error_location` / `sanitize_secret_text`) | **已交付**（双端单测通过） |
| B1 | 二 | 结果固定与快照对比 | `[web+rust]` | `apps/desktop/src/phase2/result-diff.ts` + `ResultAnalysisDrawer.tsx`（乱序无关主键/联合键对比、忽略字段与浮点容差、空键/重复键异常提示、严格区分 `NULL` 与 `""`、截断预览禁止误报全表删除） | `crates/storage-core/src/analytics.rs` (`diff_snapshots`) | **已交付**（双端单测通过） |
| B2 | 二 | 数据画像与快速图表 | `[web+rust]` | `apps/desktop/src/phase2/column-profile.ts` + `ResultAnalysisDrawer.tsx`（缺失率、高频值、分位数、直方图、时间分布、显式统计口径标记） | `crates/storage-core/src/analytics.rs`（共享语义） | **已交付**（Web 单测通过） |
| B3 | 二 | 参数化 SQL 模板 | `[web+rust]` | `apps/desktop/src/phase2/parameterized-sql.ts` + `ResultAnalysisDrawer.tsx`（`:param`/`{{param}}` 提取忽略 `::cast`、按方言安全绑定与标识符引用、缺参阻止执行、敏感参数禁止持久化） | `crates/storage-core/src/analytics.rs` (`extract_sql_params`) | **已交付**（双端单测通过） |
| B4 | 二 | 文件查询与多源关联 | `[web+rust]` | `apps/desktop/src/phase2/local-file-query.ts` + `ResultAnalysisDrawer.tsx`（本地 CSV/TSV 解析、类型推断、编码警告与跳过行统计、行数预算中止、与查询结果内存关联） | `crates/storage-core/src/analytics.rs`（共享模型，Rust 原生可进一步复用 DuckDB） | **已交付**（Web 单测通过） |
| B5 | 二 | GIS 交换方案 | `[web+rust]` | `apps/desktop/src/phase2/exchange-profiles.ts`（字段映射/编码/CRS/写入策略/执行历史、复制方案、源字段/目标库/覆盖写入预检差异确认） | `crates/storage-core/src/analytics.rs` (`preflight_exchange_profile`) | **已交付**（双端单测通过） |
| C1 | 三 | SQL、表格与地图联动 | `[web+rust]` | `apps/desktop/src/phase3/spatial-sync.ts`（`resultId::sourceRowIndex` 稳定行标识、多图层叠加、框选多选、仅看选中、跨排序/筛选不串选、采样与空几何提示） | `crates/storage-core/src/spatial_governance.rs` (`feature_uid`) | **已交付**（双端单测通过） |
| C2 | 三 | 地图生成 SQL | `[web+rust]` | `apps/desktop/src/phase3/map-to-sql.ts` + `SpatialGovernanceDrawer.tsx`（PostGIS `ST_Contains`/`ST_Intersects`/`ST_DWithin` 草稿、显式 SRID 与距离单位、SRID 未知阻止生成、永不自动执行） | `crates/storage-core/src/spatial_governance.rs` (`generate_postgis_bbox_draft`) | **已交付**（双端单测通过） |
| C3 | 三 | 空间质检 | `[web+rust]` | `apps/desktop/src/phase3/spatial-qa.ts` + `SpatialGovernanceDrawer.tsx`（空几何/无效几何/重复要素/异常 SRID/必填字段 5 项规则、规则版本/容差/范围、反向定位与 GeoJSON 导出） | `crates/storage-core/src/spatial_governance.rs` (`run_spatial_qa`) | **已交付**（双端单测通过） |
| C4 | 三 | 修复与版本对比 | `[web+rust]` | `apps/desktop/src/phase3/repair-diff.ts` + `SpatialGovernanceDrawer.tsx`（不可变修复预览不改源数据、同规则复检、提交前乐观并发校验、按批次区分已提交/已回滚/部分完成/未执行） | `crates/storage-core/src/spatial_governance.rs` (`classify_repair_commit`) | **已交付**（双端单测通过） |
| C5 | 三 | 空间处理模板 | `[web+rust]` | `apps/desktop/src/phase3/spatial-templates.ts`（Spatial Harness 步骤模板化、更换数据源重验字段/CRS/双端支持度） | `crates/storage-core/src/spatial_governance.rs` (`revalidate_template_datasource`) | **已交付**（双端单测通过） |
| D1 | 四 | 数据库监控 | `[web+rust]` | `apps/desktop/src/phase4/db-monitoring.ts` + `OpsIntelDrawer.tsx`（PG 活动会话/慢查询/锁阻塞链、静态 `EXPLAIN` 与实际 `EXPLAIN ANALYZE` 区分、缺权限不显示为 0、关闭面板停止轮询） | `crates/storage-core/src/ops_intel.rs` (`classify_monitoring_error` / `build_pg_explain`) | **已交付**（双端单测通过） |
| D2 | 四 | 远程运维关联 | `[web+rust]` | `apps/desktop/src/phase4/remote-ops-binding.ts` + `OpsIntelDrawer.tsx`（按项目隔离绑定 SSH/远程目录/网络诊断目标、连接失败带脱敏上下文进入诊断、打开终端前确认目标） | `crates/storage-core/src/ops_intel.rs` (`lookup_remote_binding`) | **已交付**（双端单测通过） |
| D3 | 四 | 上下文 AI | `[web+rust]` | `apps/desktop/src/phase4/contextual-ai.ts` + `OpsIntelDrawer.tsx`（4 处入口、发送前脱敏预览、默认剥离完整业务数据、本地离线诊断降级、生成 SQL 仅进草稿） | `crates/storage-core/src/ops_intel.rs` (`local_sql_diagnostics`) | **已交付**（双端单测通过） |
| D4 | 四 | 可复用工作流 | `[web+rust]` | `apps/desktop/src/phase4/reusable-workflow.ts`（上游变更自动失效下游并清除审批、重跑前复核风险与目标、失败保留已完成步骤且禁止重复写入） | `crates/storage-core/src/ops_intel.rs` (`invalidate_downstream_steps` / `check_step_runnable`) | **已交付**（双端单测通过） |
| D5 | 四 | 团队配置包 v2 | `[web+rust]` | `apps/desktop/src/phase4/team-config-v2.ts` + `OpsIntelDrawer.tsx`（选择性共享布局/参数化模板/交换方案/质检规则、严格剥离凭据/草稿/原始结果/本机路径、导入前冲突预览与策略合并） | `crates/storage-core/src/ops_intel.rs` (`sanitize_team_export_text`) | **已交付**（双端单测通过） |


## Spatial Harness V2 通用任务与空间工具扩展交付（2026-12-28）

| 编号 | 阶段 | 功能点 | 归属 | `web` 版实现 | `rust` 版实现 | 状态 / 验收说明 |
| :--- | :---: | :--- | :---: | :--- | :--- | :--- |
| SH-V2-01 | P0 | V1 63 工具基线锁定与 V2 协议内核（`harness-core` + 协议代码生成） | `[shared]` | `contracts/harness/v2/` + `packages/gis-agent-ui/src/harness/protocol.generated.ts` + `catalog-v1.test.ts` | `crates/harness-core` + `crates/gis-agent/tests/catalog_v1.rs` | **已验收**（`--check` 零漂移，V1 63 工具全部保持） |
| SH-V2-02 | P0/P1a | 受控工作区、SQLite 持久化、并发审批、离线台账质检链路（CSV -> HTML + ZIP） | `[shared]` + `[web+rust]` | `packages/gis-agent-ui/src/harness/{HarnessPanel,state,transport}` + `src-tauri/src/native_harness.rs` + `apps/gis-agent-standalone/src/harness-v2.ts` | `crates/harness-runtime` + `crates/app-native/src/harness_panel.rs` + `crates/spatial-harness-standalone/src/v2.rs` | **已验收**（含 Windows 联接点拦截、4 线程并发审批、50,001 行末行全量质检、独立 Web E2E） |
| SH-V2-03 | P1b | 全量 GIS 适配、受控文件系统、本地表格/Excel、只读数据库流式端口 | `[shared]` + `[web+rust]` | 共享 `harness-runtime` + 任务中心 `harness-run` / `waiting` / `paused` | `crates/db-core/src/harness_read.rs` + `crates/harness-runtime/src/tools/{gis,fs,table,db}` | **已验收**（Plan §7.2 `oneToMany`、真实差集、XLSX 回读、SQLite 只读流式取消；远端真库另记外部边界） |
| SH-V2-04 | P2 | 空间治理（捕捉/悬挂/对比/变化检测/编码修复）、批处理、Word/SVG 图表交付 | `[shared]` + `[web+rust]` | 共享 `harness-runtime` 产物与下载接口 | `crates/harness-runtime/src/{batch.rs,tools/{gis_governance,word,chart}.rs}` | **已验收**（原件 SHA-256 不变，`.docx` 占位符门控与回读验证） |
| SH-V2-05 | P3/P4 | 62 项通用 Harness 扩展与 60 项 GIS 候选工具全集（含路网/空间统计/栅格/瓦片/图集） | `[shared]` + `[web+rust]` | 共享协议与能力协商（`web_*`/`browser_*`/`exec_*` 默认门控关闭） | `crates/harness-runtime/src/tools/{general_ext,gis_pool,gis_pool_advanced}.rs` | **已验收**（152 项 V2 工具零重复注册；Dijkstra/DBSCAN/Moran's I/NDVI/Viewshed/Atlas/PDF/PPTX 实测通过） |
