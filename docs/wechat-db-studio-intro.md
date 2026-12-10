# 开源！我把多库管理、GIS 数据交换和内网 AI SQL 助手装进了一款桌面工具：DB Studio

做数据库开发、数据分析或者 GIS 空间数据的朋友，大概率都经历过这样的日常：

- 查 PostgreSQL、MySQL、Oracle、SQL Server、MongoDB，要来回切换好几个客户端；
- 拿到一份 Shapefile、MapInfo TAB 或 FileGDB 想导入 PostGIS，要么打开厚重的桌面 GIS 软件，要么在命令行里和 `ogr2ogr` 参数、中文编码乱码死磕半天；
- 写完一条带 `ST_Buffer`、`ST_Intersects` 的空间 SQL，想看看结果长什么样，还得导出再拖进 QGIS；
- 想用大模型帮忙写条复杂 SQL 或写个存储函数，又怕把业务数据和库密码传出去，内网环境还连不上公网 API……

为了把这些高频工作流真正收拢到一个顺手的工具里，我开源了 **DB Studio** —— 一款面向**多数据库查询、GIS 矢量数据 ETL 与 AI SQL 辅助**的开源桌面工作台（同时提供独立 CLI）。

> 项目地址：https://github.com/younggis/db-studio

---

## 一、为什么做 DB Studio？

市面上优秀的数据库客户端很多，但当你同时面对**「多源异构数据库 + 空间矢量数据 + 内网安全合规」**这三个现实需求时，往往会发现没有一款工具刚好称手：

1. **传统数据库工具不懂 GIS**：只能看到一长串 `0103000020E6100000...` 十六进制 WKB，没法预览几何形状，更没法直接把 Shapefile / TAB / FileGDB / GPKG 导入导出。
2. **传统 GIS 桌面软件不是数据库 IDE**：写复杂 SQL、看表结构、查分区/索引/外键、多标签页管理、快速筛选导出结果并不顺手，且环境依赖重。
3. **企业与政企内网环境受限**：目标机器经常没有外网、没有 Docker、没有 Node.js，甚至还跑在老旧的 Windows Server 2012 R2 上。

**DB Studio 的设计初衷很直接**：

- **开箱即用**：基于 **Rust + Tauri + TypeScript** 构建，安装包内置 **GDAL/OGR 与 PROJ** 运行时，双击安装即可直接处理空间数据，无需手动配置 GIS 依赖。
- **兼顾新老环境**：同时提供 Windows 10/11 标准版与 **Windows Server 2012 R2 兼容版**（内嵌 WebView2 109 与 Node 18）。
- **桌面端与 CLI 同源**：图形界面和命令行共享同一套 TypeScript Core 引擎，既能点鼠标交互，也能写脚本接入自动化流水线。

---

## 二、四大典型使用场景

### 场景 1：多数据库一站式日常开发与运维

无需为每种数据库单独装一套软件，DB Studio 原生支持 **7 种主流数据库引擎**：

- **关系型数据库**：PostgreSQL / PostGIS、MySQL、MariaDB、SQL Server、Oracle（支持 Thin 模式及 11.2 Thick 模式）、SQLite
- **文档数据库**：MongoDB（支持 Filter / Aggregate、2dsphere 空间索引与 GeoJSON 区域查询）

左侧对象浏览器采用紧凑的 Navicat 风格层级树，支持**连接 → 数据库 → Schema → 表 / 视图 / 函数 → 字段 / 索引 / 外键 / 分区**快速展开与 `Ctrl+P` 全局搜索。

![DB Studio 主界面与 SQL 工作台](./images/wechat/01-sql-workbench.png)

---

### 场景 2：GIS 矢量数据入库、导出、格式互转与跨库迁移

这是 DB Studio 最具特色的一块能力，内置 **4 大数据交换模式**：

1. **导入矢量数据**：拖拽或选择本地矢量文件（含 `.gdb` 目录）直接入库，支持图层选择、几何列默认命名 `geom`、字段映射与类型调整、目标坐标系（CRS）转换、几何有效性检查。
2. **从数据库导出**：把空间表一键导出为 **15 种常用格式**（Shapefile、GeoPackage、GeoJSON、GeoJSONSeq、MapInfo TAB/MIF、FileGDB、FlatGeobuf、GeoParquet、SpatiaLite、KML、GML、GPX、CSV 等）。
3. **矢量文件转换**：无需经过数据库，直接完成本地矢量文件的格式互转与坐标系重投影。
4. **数据库之间迁移**：跨数据库连接批量迁移数据表与空间字段。

针对国内 GIS 工程最头疼的**中文乱码**问题，DB Studio 内置了 QGIS 风格的编码选择与自动探测机制——即便是声明了 `!charset Neutral` 的 MapInfo TAB 文件，也能自动从 `.dat` 中推断 CP936/GB18030 编码，切换编码即时刷新数据与地图预览，并且**地图预览保持原始几何，不做简化变形**。

![DB Studio GIS 数据交换界面](./images/wechat/02-gis-exchange.png)

---

### 场景 3：写完空间 SQL，立刻看图验证与导出 GeoJSON

写完一条空间分析 SQL（如缓冲区、相交裁剪、抽稀、坐标系转换），不必再折腾导出到第三方软件：

- 点击结果区工具栏的 **「空间结果预览」**，直接弹出离线地图画布，自动识别 WKB / EWKB / WKT / GeoJSON 字段；
- **原始几何不简化**：按点 / 线 / 面分档控制预览条数（点 10 万 / 线 4 万 / 面 1 万），每个要素保留全部原始顶点；
- 支持**单一符号 / 分类渲染 / 分级渲染 / 热力图**、**距离与面积量测**、点击要素查看完整属性；
- 支持将当前分析结果**一键导出为标准 GeoJSON**，或生成 PostGIS 视图草稿。

![DB Studio SQL 空间结果预览地图](./images/wechat/03-spatial-preview.jpg)

---

### 场景 4：面向内网与安全合规的 AI SQL 助手

DB Studio 内置的 **AI SQL Assistant** 从第一天起就围绕「可控、不泄密、支持内网」设计：

- **支持公网与企业内网大模型**：兼容所有 OpenAI-Compatible 接口，支持公网 HTTPS 模型（如通义千问、DeepSeek 等），也**直接支持企业内网 IP（如 `http://10.x.x.x:9090/v1`）私有化部署模型**。
- **7 种实用任务模式**：
  - `生成 SQL`：按需通过只读 Tool Calling 检索相关表结构，精准生成查询草稿；
  - `自由问答`：不依赖当前表结构，直接咨询数据库语法、编写自定义函数或存储过程；
  - `空间 SQL`：结合 PostGIS 空间元数据、SRID 与坐标单位，避免经纬度误当米计算；
  - `修复失败 SQL`、`解释 SQL`、`优化建议`、`解释执行计划`。
- **隐私与安全底线**：**绝不上传业务数据行、密码和连接串**；所有 AI 生成的 SQL 仅作为草稿预览，**永远不会自动执行**，必须由你确认后才插入编辑器。

![DB Studio AI SQL 助手面板](./images/wechat/04-ai-assistant.png)

---

## 三、贴近日常习惯的打磨细节

除了核心大功能，我们在日常高频操作上也做了大量贴近 Navicat 习惯的细节打磨：

| 模块 | 实用细节 |
| --- | --- |
| **SQL 编辑器** | 关键字语法高亮、行号槽、SQL 一键美化（支持仅格式化选中文本）、Tab 缩进与自动缩进、`Ctrl+/` 注释、`Ctrl+F/H` 页内查找替换、关键字/表名/字段名/PostGIS 函数自动补全 |
| **多标签页管理** | 每个标签页独立维护连接、数据库与 Schema 上下文；右键支持重命名、复制、关闭其他/右侧/全部；自动记忆未保存修改（`•`）并在重启后恢复会话 |
| **查询与结果网格** | 支持**仅执行选中 SQL**、**随时取消慢查询**、显示**纯数据库执行耗时**；最左侧带序号列（复制时自动排除）；支持列宽拖动、多列选择复制（TSV/CSV/JSON/INSERT）、自定义分隔符导出、结果行实时搜索过滤、双击单元格查看格式化 JSON / 完整长文本 |
| **可视化工具箱** | 内置表设计器、表数据主键编辑、逻辑备份与恢复、结构同步、数据同步、简易 BI 图表、定时自动化任务 |

---

## 四、桌面端 + CLI 双形态，兼顾交互与自动化

除了桌面端，DB Studio 还提供同源 CLI，方便在脚本或 CI/CD 中直接复用连接配置与 GIS/数据导入导出能力（凭据通过环境变量注入，不落盘明文密码）：

```powershell
# 检查矢量文件元数据并导入 PostGIS
pnpm --filter @db-studio/cli run cli -- gis inspect --file .\roads.gpkg
pnpm --filter @db-studio/cli run cli -- gis import --connection local-pg `
  --file .\roads.gpkg --layer roads --target public.roads

# 导出 PostGIS 空间表为 GeoJSON（指定目标坐标系）
pnpm --filter @db-studio/cli run cli -- gis export --connection local-pg `
  --table public.roads --output .\roads.geojson --target-crs EPSG:4326
```

---

## 五、开源地址与未来规划

**DB Studio** 目前已在 GitHub 开源，如果你也在寻找一款既能高效写 SQL、又能轻松搞定 GIS 矢量数据交换、还能安全接入内网大模型的开源工具，欢迎下载体验、点个 Star，或者在 Issue 里聊聊你的使用场景和建议！

- **GitHub 仓库**：https://github.com/younggis/db-studio
- **技术栈**：Rust + Tauri + React + TypeScript + Ant Design + GDAL/OGR + PROJ

如果你觉得这个项目对你的日常工作有帮助，欢迎**点赞、在看、转发**给身边做数据库和 GIS 开发的同事朋友，也欢迎在评论区留言你最希望补充的功能！
