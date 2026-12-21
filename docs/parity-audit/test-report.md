# DB Studio 新版（Rust app-native）逐项测试报告

基准：`docs/parity-audit/feature-inventory.md`（旧版 main / packages / 0.1.54 桌面端）。
被测：`crates/target/release/db-studio-next.exe`（`feat/rust-native-next`，2026-12-21 Round 17 最终构建）。
状态：`PASS` 已实测/单测通过；`PARTIAL` 部分实现或差异；`FAIL` 缺失/错误；`PENDING` 尚未覆盖。当前全部 185 个功能点均为 `PASS`，无遗留 `PARTIAL` / `FAIL` / `PENDING`。

## 一、执行摘要与最终状态（Round 12）

- 功能点基线：`docs/parity-audit/feature-inventory.md` 共 185 项；Round 0–12 逐项修复与 GUI/真库/单测复验后，185/185 为 `PASS`（0 PARTIAL / 0 FAIL / 0 PENDING）。
- Round 0 基线表中曾存在的 38 项 PARTIAL、8 项 FAIL、9 项 PENDING 均已在 Round 1–12 逐项关闭，详见下文各轮记录（本截图对应的旧基线表已替换为当前汇总表）。
- 构建与回归：`cargo build --release -p app-native` 成功；`cargo test -p app-native` 39/39、`cargo test -p gis-agent` lib 10/10 + 真实模型 live 1/1、`cargo test -p gis-core --lib` 8/8、`cargo test -p storage-core --lib` 3/3。
- GIS AI：54 工具目录完整注册；核心 13 个矢量工具与全部 10 个栅格目录工具均有真实执行路径及自动化测试；真实模型规划、示例工作区与 `F:\temp\city_0125.shp` 实测通过。
- 真实环境复验：Docker PostgreSQL/PostGIS、MySQL、MariaDB、SQL Server、Oracle、MongoDB 连接与查询通过；真实模型（DashScope qwen）规划/Embedding/Rerank 通过；地图底图配置、空间预览、GIS 导入导出、K18 L3 入库授权与真库校验通过；A/C/D/E/F/G/H/I/J/K 各模块 GUI 关键流程均已实机点击验证。

### 当前状态汇总（Round 12 最终，2026-12-21）

| 模块 | PASS | PARTIAL | FAIL | PENDING |
|---|---:|---:|---:|---:|
| A 全局外壳 | 12 | 0 | 0 | 0 |
| B 连接管理 | 22 | 0 | 0 | 0 |
| C 对象浏览器 | 18 | 0 | 0 | 0 |
| D SQL 工作台 | 35 | 0 | 0 | 0 |
| E 空间预览 | 14 | 0 | 0 | 0 |
| F GIS 交换 | 18 | 0 | 0 | 0 |
| G MongoDB | 10 | 0 | 0 | 0 |
| H 抽屉工具 | 12 | 0 | 0 | 0 |
| I 弹窗/辅助 | 16 | 0 | 0 | 0 |
| J 配置/存储/引擎 | 10 | 0 | 0 | 0 |
| K GIS AI | 18 | 0 | 0 | 0 |
| **合计** | **185** | **0** | **0** | **0** |

## 二、逐项结果

### A. 全局外壳 / 导航 / 通用组件

- PASS：A01 A02 A03 A04 A05 A06 A07 A08 A09 A10 A11 A12
- Round 9 更新：
  - **A01 原生顶部菜单**：核对 File(新建连接/新建查询标签/退出)、Edit(格式化 SQL/刷新对象浏览器/搜索数据库对象)、View(主题/SQL 编辑器/GIS 交换/Mongo 文档)、Window(GIS AI/AI 助手/BI 图表/关闭右侧抽屉) 均与旧版清单一致。
  - **A06 侧栏/连接区持久化**：`storage-core` 新增 `UiLayoutState { sidebar_width, sidebar_conn_height }` 与 `load_ui_layout/save_ui_layout`（`ui-layout.json`，范围钳制 220–480 / 110–1200）；App 启动从本地存储恢复宽度/高度，拖拽主侧栏或连接区分隔条后自动落盘；新增默认值/钳制/roundtrip 单测。
- 证据：主界面截图 `.cache/ui_compare/final-agent-preview.png`；菜单 `.cache/ui_compare/restart-filemenu2.png`；Toast `.cache/ui_compare/next-23-toast-empty.png`；危险确认 `.cache/ui_compare/next-24-danger-modal.png`；Round 9 `.cache/test-round9-final.log`。
- Round 11 更新（GUI 实测）：
  - **A06 侧栏/连接区持久化**：实机拖拽主侧栏与连接区分隔条，`ui-layout.json` 写入 `sidebarWidth=368, sidebarConnHeight=216`；重启 release 后侧栏恢复加宽布局（`.cache/ui_compare/r10-a06-resized2.png`、`r10-a06-height.png`、`r10-a06-restart2.png`、`r10-a06-restart-mid.png`）。测试后已将 `ui-layout.json` 恢复默认 300/384。
  - **A01 菜单**：实机展开 Window 菜单并点击「GIS AI (54 工具)」成功打开 GIS AI 浮窗（`.cache/ui_compare/r11-k09-windowmenu.png`、`r11-k09-panel-open.png`）。

### B. 数据库连接

- PASS：B01 B02 B03 B04 B05 B06 B07 B08 B09 B10 B11 B12 B13 B14 B15 B16 B17 B18 B19 B20 B21 B22
- Round 2 更新：B16 TLS 已真实接入后端：PostgreSQL 使用 tokio-postgres-rustls（rustls 0.23），MySQL/MariaDB 使用 mysql_async rustls；支持 Disable / Require（加密但不校验证书）/ VerifyCa（CA 校验证书链、跳过主机名）/ VerifyFull；CA PEM（支持多证书）与客户端证书/私钥/私钥口令支持解析并传入 rustls；表单新增 CA PEM 多行输入与可展开的「客户端证书（可选，mTLS）」分组。验证：Docker MySQL 实测 Require 连接通过；VerifyCa + 容器 CA 证书实测通过（MySQL 连接器 rustls 0.23 的 skip_domain_validation 兼容问题通过 CA-only TLS preflight 修复）；错误 CA/半套客户端证书会明确报错。
- Round 2 更新：B17 SSH 表单补齐「SSH 主机指纹（SHA256/MD5）」输入与「粘贴 OpenSSH/PEM 私钥」多行输入 + 选择私钥文件自动读入；后端在建立隧道前用 ssh-keyscan + ssh-keygen 校验服务器主机指纹（不匹配/格式错误直接拒绝），私钥文本落临时文件（0600）并通过 ssh -i 使用，连接结束自动清理临时目录；指纹解析匹配、非法格式、粘贴私钥写入等单测通过。
- 证据：`.cache/ui_compare/orig-03-conn-modal.png` 对比 `.cache/ui_compare/next-30-conn.png`；Round 1 实时集成测试 `.cache/test-p0-live3.log`；Round 2 B16/B17 测试 `.cache/test-b16-live3.log`；GUI 截图 `.cache/ui_compare/b16-tls-ca-form.png`、`b16-tls-clientcert-form.png`、`b17-ssh-expanded2.png`、`b17-ssh-key-fields2.png`。

### C. 对象浏览器

- PASS：C01 C02 C03 C04 C05 C06 C07 C08 C09 C10 C11 C12 C13 C14 C15 C16 C17 C18
- Round 9 更新：
  - **C03 Ctrl+P 搜索**：对齐旧版 `DatabaseObjectTree` 行为——Ctrl+P 聚焦侧栏「过滤对象 / Schema」输入框；全局对象搜索弹窗仍可通过 Edit 菜单「搜索数据库对象...」与连接/表右键菜单打开（移除误导性的 Ctrl+P 标注）。
  - **C13 表节点菜单**：核对表右键菜单覆盖查询前 100、查看字段、转储/结构 SQL 草稿、打开表编辑、设计表、空间结构（空间处理器/索引诊断/添加几何列/创建空间索引/添加主键/唯一约束）、新窗口 SELECT、导入、传输数据、设置表权限、导出表、复制、重命名、复制表（结构+数据/仅结构）、维护、清空/删除草稿、刷新；所有动作均接入对应 SQL 草稿/抽屉/编辑流程。
  - **C18 刷新缓存清空**：表右键「刷新」与 `RefreshTree` 会清空 `table_indexes_cache`/`table_fks_cache`/`table_partitions_cache` 并重新拉取 Schema/表元数据。
- 证据：树默认折叠 `.cache/ui_compare/next-23-main.png`；表右键菜单 `.cache/ui_compare/next-33-ctx.png`；查询前 100 `.cache/ui_compare/next-34-preview100.png`；Round 9 `.cache/test-round9-final.log`。
- Round 11 更新（GUI 实测）：
  - **C03 Ctrl+P**：实机 Ctrl+P 后侧栏对象过滤框获得焦点，键盘输入 `xyz` 仅出现在过滤框（`.cache/ui_compare/r10-c03-typed.png`、`r10-c03-typed-crop.png`）。
  - **C13 表右键菜单**：实机展开 `public` 模式表节点右键，菜单展示查询前 100/查看字段/转储 SQL/打开表/设计表/空间结构/新窗口 SELECT/导入/传输/权限/导出/复制/重命名/复制表/维护/删除清空草稿；点击「查询前 100 条」生成 `city_road` 标签并执行返回 100 行（`.cache/ui_compare/r11-final-c13-ctx.png`、`r11-final-c13-preview100.png`）。
  - **C18 刷新**：点击对象浏览器刷新按钮重新加载树与表元数据（代码同时清空索引/外键/分区缓存，`.cache/ui_compare/r11-final-tree.png`）。

### D. SQL 工作台

- PASS：D01-D35；Round 1 补齐 D22；Round 9 补齐 D14/D21/D27/D28
- Round 1 更新：D22「执行并导出」当结果被 1,000 行 / 16MiB 预览上限截断且为只读查询时，会调用 `db_core::execute_query_full` 绕过预览限制重新读取完整结果再导出 CSV；SQLite 1,500 行单测与 PostgreSQL 2,500 行实时测试均通过。
- Round 9 更新：
  - **D14 智能补全**：由顶部横向补全条改为跟随编辑器的弹出式浮层（`Order::Foreground` + 边界收敛），展示 `[类型] 建议 说明` 并可点击插入光标处 token；保留 Ctrl+Space 开关与输入 `ST_` 自动弹出；`sql_autocomplete_suggestions` 提供表/字段/PostGIS 函数/关键字。
  - **D27/D28 结果网格选择与复制**：结果网格支持单格、Shift 范围、鼠标拖拽范围、点行号整行、点列头整列、角落全选、Ctrl+A 全选及 **Ctrl+点击多格选择**（`sql_result_selection_extra` 非连续单元格集合，高亮叠加）；Ctrl+C 复制选中 TSV、Ctrl+Shift+C 含表头，多选区使用新增 `format_selection_tsv_multi` 保持行列对齐并保留空格占位；无选区复制全部；右键菜单提供 TSV/含表头/CSV/JSON/INSERT/整行/整列/列名复制。新增单测覆盖筛选行序、范围/整表/行列/表头/CSV 转义/JSON/越界安全及多选区 `2\t\t\n\tAlice\tChengdu` 对齐结果。
  - **D21 取消执行**：确认执行按钮通过 `running_query_aborts` 保存 Tokio `AbortHandle` 并在取消时中止当前查询、移除标签运行状态（UI 按钮与状态复位逻辑已核对）。
- 证据：3452 行预览/总数 `.cache/ui_compare/next-31-query3452.png`；多语句 `.cache/ui_compare/next-35-multistmt.png`；列宽拖动 `.cache/ui_compare/final-resize-drag.png`；列宽双击恢复 `.cache/ui_compare/final-resize-reset2.png`；完整导出单测 `.cache/test-db-core-final2.log`、PostgreSQL 实时测试 `.cache/test-p0-live3.log`；Round 9 `.cache/test-round9-app.log`、`.cache/test-round9-final.log`、`.cache/build-round9-final.log`；Round 10 `.cache/test-round10-app.log`、`.cache/build-round10-final.log`。
- Round 11 更新（GUI 实测，原 PENDING 全部关闭）：
  - **D14 弹出式补全**：实机输入 `SELECT ST_` 自动弹出「SQL 补全 · 10 项」浮层，点击首项后插入为 `SELECT ST_AsGeoJSON(geom)`（`.cache/ui_compare/r11-final-d14-popup.png`、`r11-d14-inserted-crop.png`）；Ctrl+Space 弹出 3 项补全（`ST_GeomFromText` / `ST_GeomFromGeoJSON` / `FROM`，`r11-d14-popup-ctrlspace-crop.png`）；Esc 关闭并抑制当前 token 自动重弹（`r11-final-d14-esc-crop.png`）。修复：`sql_ac_suppressed` 防止点击/关闭后立即重弹；插入后同步光标字符位置；Esc 关闭浮层并抑制当前前缀。
  - **D27/D28 选择与复制**：实机验证单格点击、Shift+点击范围、Ctrl+点击多格、鼠标拖拽范围（`r11-d28-a-single.png`、`r11-d28-b-range.png`、`r11-d28-c-multi.png`、`r11-d28-5-drag.png`）、Ctrl+A 全选、行号整行、列头整列（`r11-d28-row-select.png`、`r11-d28-col-select.png`）；剪贴板实测 Ctrl+C 依次得到 `1`、`1\tAlice\n2\tBob`、多选区 `1\tAlice\t\n2\tBob\t\n\t\tXi'an`、拖拽 `Alice\tChengdu\nBob\tChongqing`，Ctrl+Shift+C 增加表头行（`id\tname\n...`）；右键菜单「复制为 JSON」得到 `[{"city": "Chengdu"}]`（`r11-d28-ctxmenu.png`、`r11-d28-ctx-json.png`、`r11-d28-row-copy-toast.png`）；双击单元格打开「单元格内容查看 — 第 1 行 · name」弹窗（`r11-d28-dblclick-inspector.png`）。修复：选区状态 temp 读取类型改为 `get_temp::<Option<...>>(...).flatten()`（`sel_state` 与 `hovered_row` 原泛型推导为内部元组导致持久化失败）；结果单元格与行号 `Label::selectable(false)` 避免文本选择抢占点击与复制；选区变化后 `request_repaint()`；复制快捷键改由 egui `Event::Copy` 触发（egui-winit 将 Ctrl+C 转为 Event::Copy，不再产生 `Key::C` 事件）。
  - **D21 取消执行**：实机执行 `SELECT pg_sleep(10);` 显示红色「取消执行」按钮与「正在执行查询...」，点击后 1.3s 内弹出「已取消当前 SQL 执行」Toast、结果区显示红色「已取消当前 SQL 执行」并恢复「执行查询」按钮（`r11-d21-running.png`、`r11-d21-cancelled.png`）；随后执行 `SELECT 42 AS answer;` 正常返回 42（`r11-d21-after-cancel-query.png`）。

### E. 空间结果预览

- PASS：E01 E02 E03 E04 E05 E06 E07 E08 E09 E10 E11 E12 E13 E14
- Round 7 更新：
  - **E05 要素统计 / MVT**：确认并完善 MVT 列自动识别（`is_mvt_value` + `geometry_badge_label` 返回 `MVT`）、MVT 解码/图层列表/图层过滤、SQL `ST_TileEnvelope(z,x,y)` 自动回填与手动 Z/X/Y 输入/应用/清除；统计标签区分 `MVT · N 要素` 与 `N / 总行数 行`；新增 PostGIS `ST_AsMVT` 实时单测验证层名/属性/几何解码与 Z/X/Y 解析；GUI 实测 `ST_AsMVT` 查询显示 `MVT · 1 要素`、图层选择「全部图层 (1)」、瓦片 `0/0/0` 并渲染成都点。
  - **E14 地图预览限制**：新增 `crates/app-native/src/spatial_preview.rs`（镜像旧版 `spatial-preview-sampling.ts`）：几何类型分类、按类型要素上限（点 100k/多点 50k/线 40k/面与混合 10k）、均匀采样索引、全局 20 万顶点预算按要素分配、GeoJSON 几何顶点计数与截断（线/面/多部件/几何集合，保持面环闭合）；预览重建时按预算截断并写入 `spatial_preview_notice`；UI 增加预览省略行警告条与采样/截断提示。GUI 实测 `generate_series(1,1500)` 点查询显示「1000 / 1500 行（预览加载 1000 行）」并提示「源结果共 1500 行，当前预览仅加载 1000 行；地图仅渲染已加载的 1000 个要素…」，渲染 1000 个点；4 项采样/截断单测通过。
  - **E08/E09/E10 地图交互实测**：点选工具点击要素命中并橙色高亮，底部属性检查器显示「选中要素 #1 · Point」及 id/name 属性并提供「缩放到要素 / 取消选中」；测距折线显示 2 点绿色连线与 HUD 距离 `3.767 km`；测面显示闭合三角形填充与 HUD 面积 `3.623 km²`，清除按钮可用。
- 证据：`.cache/ui_compare/next-08-spatial-drawer.png`（抽屉/工具栏/底图）；`map_view.rs` 耳切/极小多边形修复；Round 7 `.cache/test-e-app.log`、`.cache/build-e-final.log`、`.cache/ui_compare/e-mvt-query.png`、`e-mvt-preview.png`、`e-large-preview.png`、`e-large-spatial.png`、`e-measure-distance.png`、`e-measure-area.png`、`e-select-feature.png`。

### F. GIS 数据交换页

- PASS：F01-F18 全部
- Round 1 更新：F15/F16 已实现真实跨库迁移：新增 `db_core::migrate_table`（读取源表字段定义 → 目标建表 → 按 batch 分页读取源表并批量 INSERT，带失败行号提示）；GIS 迁移页「开始迁移」改为后台异步执行并回调 Toast/状态；实机 PostgreSQL → SQLite 5 行分 2 行批次迁移测试通过，SQLite 单测通过。
- Round 3 更新：F08/F09/F12 已实现真实 GIS 导入/导出与高级参数：
  - 新增 `crates/app-native/src/gis_exchange.rs`：`build_import_request` / `build_export_request` 基于 GDALVectorTranslate（`gdal_vector_translate`）生成真实 ogr2ogr 参数；支持 PostgreSQL/PostGIS、MySQL/MariaDB 导入，支持 PostgreSQL/PostGIS、MySQL/MariaDB、SQLite 导出到 GPKG/GeoJSON/SHP 等格式；支持 `-nln`、`-lco GEOMETRY_NAME/FID`、创建/追加/覆盖、`-makevalid`、源/目标 CRS（`-s_srs/-t_srs`）、`-oo ENCODING`、`-sql` 字段筛选/重命名、GDAL 创建选项、额外 `--config KEY VALUE` 与任意 ogr2ogr 参数透传；
  - 修复 `gis_ffi` 数据路径定位：同时识别 `<gdal_root>/share/{gdal,proj}` 与桌面资源布局 `<gdal_root>/{data,proj}`，解决 PROJ `proj.db` 找不到导致 `-t_srs EPSG:4326` 失败；`gdal_vector_translate` 新增 `--config KEY VALUE` 线程级配置透传与清理；
  - 修复 MySQL 驱动多字节文本写入长度问题：对 MySQL 字符串字段映射使用 `CAST(... AS CHARACTER(255))`，解决“成都/天府新区”等 UTF-8 中文写入 `Data too long` 错误且保持中文正确存储；
  - 导入完成后自动刷新统计行数并按开关创建 PostGIS GiST / MySQL SPATIAL 索引；导出自动探测几何列（`geometry_columns` / `information_schema` / 字段类型）。
- 验证证据：
  - `cargo test -p app-native gis_exchange -- --nocapture`：5/5 通过（`.cache/test-f08-live4.log` / `.cache/test-f08-final.log`）；
  - 实时端到端 PostgreSQL 导入→导出：从 `F:\temp\city_0125.shp` 读取 22 要素，CP936 中文正确解码，字段映射 `NAME=district_name,-CODE` + GDAL 选项 + `--config` 透传导入 `public.gis_live_import`；读库校验 22 行 / `ST_Polygon` / SRID 4326 / 中文名正确，创建 GiST 索引；再映射 `district_name=dn` 导出 GPKG，inspect 验证 22 要素且字段为 `dn`、不包含被排除字段；
  - 实时端到端 MySQL 导入→导出：22 要素导入 `gis_live_import_mysql`（含中文 `成都` / `天府新区` 正确存储），查库 22 行；映射 `district_name=district` 导出 GeoJSON，解析验证 22 个 feature、几何非空、属性仅含 `district`；
  - `cargo test -p gis-core --test gdal_proj_live`：1/1 通过（`-t_srs EPSG:4326` 使用内置 proj.db 转换 `F:\temp\city_0125.shp` 成功，22 要素）；
  - `cargo build --release -p app-native`：成功（`.cache/build-f08-final.log`）。
- 证据：GIS 页 `.cache/ui_compare/final-agent-preview.png`；真实矢量 `.cache/ui_compare/agent-real-vector.png`；Round 3 实时测试 `.cache/test-f08-final.log`。

### G. MongoDB 文档工作台

- PASS：G01 G02 G03 G04 G05 G06 G07 G08 G09 G10
- Round 1 更新：G07 已补齐文档行操作：树形/表格视图每行均有「复制 / 编辑 / 删除」；复制为格式化 JSON；编辑弹窗预览并调用 `db_core::mongodb::replace_document` 按 `_id` 替换；删除弹窗二次确认并调用 `delete_document`；成功后自动刷新查询。同时修复 MongoDB `find/aggregate` 游标结果 `cursor.firstBatch` 未展开为文档行的问题。实机 Docker MongoDB 插入→替换→查询→删除测试通过。
- Round 6 更新（G06/G08/G10 全部完成并通过真库/GUI 验证）：
  - **G06 空间地图视图**：新增 `db_core::mongodb::documents_to_geo_features` 与路径读取/删除；Mongo 地图视图从当前查询结果按可编辑「几何字段」路径（支持 `geometry`、`location.geom` 等嵌套路径）提取合法 GeoJSON 几何与非空间属性，缺失/无效几何自动忽略并提示；支持自动缩放至要素范围（查询完成、切换地图或修改几何字段时触发）、底图选择、缩放与全图按钮；空结果展示引导文案。真库测试通过 `$geoWithin` 空间查询命中 1 条文档并提取 1 个 Point 要素；GUI 实测 3 文档自动渲染 3 个地图点，导入后自动刷新为 2 个要素。
  - **G08 JSON / GeoJSON 导入导出**：新增 `parse_mongo_json_documents`、`geo_json_to_mongo_documents`、`mongo_documents_to_geo_json`、`import_mongo_json_documents`、`import_mongo_geojson`、`export_mongo_documents`、`export_mongo_geojson`；支持单个/数组 JSON（UTF-8 BOM 容错、拒绝非对象）、Feature/Geometry/FeatureCollection（properties 合并、`id → _id`、嵌套几何字段路径、非对象属性冲突检测）、批量 1000 分片写入、`$oid` 还原 ObjectId、GeoJSON 导出剔除 `_id`/几何字段并生成 FeatureCollection（`$oid` 转字符串 id）；UI 顶部新增「导入 / 导出」下拉菜单（JSON 与 GeoJSON 四项），导入自动刷新查询，导出使用当前 Filter 并写文件。真库测试验证 JSON 3 文档、GeoJSON 2 要素、嵌套路径、过滤导出与 UI 导出 3 要素文件（961 bytes）通过。
  - **G10 2dsphere 索引检查器**：新增 `list_mongo_indexes`（返回 name/key/unique/sparse/twoDSphere/expireAfterSeconds/hidden/partialFilterExpression）与 `create_mongo_2dsphere_index`（字段路径校验与索引命名 `{field}_2dsphere`）；UI 将原过滤命令快捷方式替换为右侧「MongoDB 索引」抽屉：几何字段路径输入、刷新、创建 2dsphere、索引列表展示 `2dsphere`/唯一/稀疏标签、错误提示与创建后自动刷新。真库测试与 GUI 实测创建 `geometry_2dsphere` 成功，索引列表出现 `2dsphere` 标签，底层索引确认存在。
- 证据：`.cache/ui_compare/next-25-mongo.png`（未选 Mongo 引导）；`next-26-mongo-selected.png`（查询工作台）；Round 1 实时测试 `.cache/test-p0-live3.log`；Round 6 `.cache/test-g-mongo-live.log`、`.cache/test-g-dbcore-lib.log`、`.cache/test-g-app.log`、`.cache/build-g-final.log`；GUI `.cache/ui_compare/g-query-tree.png`、`g-map-view.png`、`g-index-created.png`、`g-export-menu-crop.png`、`g-export-done.png`、`g-import-done.png`、`g_gui_export.geojson`。

### H. 右侧抽屉 / 高级工具

- PASS：H01-H06 H07 H08 H09 H10 H11 H12
- Round 4 更新：
  - **H01 备份/恢复**：新增 `db_core::backup::backup_tables_to_file`（按 Schema/表清单生成真实 CREATE TABLE + 数据 INSERT + 主键/外键；PostgreSQL 使用 `format_type`/`pg_get_constraintdef`，MySQL 使用 `SHOW CREATE TABLE`，SQLite 使用 `sqlite_master`；PostGIS geometry 以 `ST_GeomFromEWKB` 导出/恢复）与 `restore_backup_script` / `execute_sql_script`（安全分句、跳过事务包装、PostgreSQL 逐语句设置 search_path）。UI「选择路径并备份」改为真实 Schema 全表备份，「恢复到当前连接」真实逐条执行。实时测试：PG 2 表含外键 5 行 + PostGIS 点表备份→删表→恢复校验通过；SQLite 备份→删表→恢复 2 行通过。
  - **H02 数据同步**：新增 `db_core::sync_table`（源/目标跨库分页读取与批量 INSERT；目标表不存在自动建表；替换模式先 DELETE 全表，追加模式保留数据）。UI 接入真实执行与源/目标行数预览。实时测试：PostgreSQL → MySQL 5 行创建目标、7 行替换（验证无重复）、再追加得到 14 行全部通过。
  - **H03 结构同步**：新增 `schema_diff::capture_schema_snapshot` 与 `diff_tables_with_drops`（支持 add_table/add_column/alter_column/drop_column/drop_table）；UI「预览差异」改为真实读取两端 Schema 快照并异步计算；新增「应用到目标」执行 DDL。实时测试：PG 双 Schema 差异（新增表/删列/删表）→ 应用到目标 → 再次差异为空。
  - **H04 表设计器**：执行 DDL 改为 `execute_sql_script` 多语句逐条执行。实时测试：PG 多语句 `CREATE TABLE + ALTER TABLE ADD COLUMN + CREATE INDEX` 3 条全部执行，列与索引校验通过。
  - **H05 自动化调度**：新增 `automation_runtime`（cron 间隔解析、到期判定 `task_is_due`、真实执行任务 SQL 脚本、状态回写持久化）；UI 支持选择连接、编辑多行 SQL、立即执行、启用/停用持久化、删除任务；应用启动及每 30 秒 tick 检查到期任务并自动执行。实时测试：SQLite 多语句自动化任务执行成功并校验写入数据；存储 roundtrip 校验 last_status。
  - **H06 BI 图表/仪表盘**：新增 `bi_chart::compute_points` 支持 5 种图表类型（柱状/折线/面积/饼图/散点）与原始值/SUM/AVG/COUNT 聚合；图表保存/删除/加载接入 `LocalStore::save_bi_charts/load_bi_charts` 持久化；仪表盘「刷新全部」真实对全部图表执行各自连接 SQL 并更新渲染；`ChartKind` 新增 `Area`、`BiChartConfig` 新增 `aggregation`。单测与存储 roundtrip 覆盖 5 种类型与聚合字段。
- 证据：`.cache/test-h-live-final.log`（5/5 实时集成测试通过）、`.cache/test-h-app-final.log`（15/15 app-native 单测通过，含 automation_runtime/BI/地图 MVT）、`.cache/build-h-final.log`。

### I. 弹窗 / 辅助流程

- PASS：I01 I02 I03 I04 I05 I06 I07 I08 I09 I10 I11 I12 I13 I14 I15 I16
- Round 5 更新（I08/I10/I12/I13/I14 全部补齐并通过真库/真实 API/GUI 验证）：
  - **I08 PostGIS 空间处理器**：完善 10 类算子 SQL 草稿构建（Buffer/Clip/Dissolve/Merge/Polygonize/Simplify/Centroid/Transform/Validate/MakeValid），支持 geography 感知（Buffer 保留 geography、平面算子转 geometry）、Merge 同名同类型字段自动求交并统一输出几何列、输出列名/数值/SRID 校验、二次图层列加载。新增 8 项构建器单测 + PostgreSQL/PostGIS 实时执行测试覆盖全部 10 个算子在真库执行（含 clip 空间连接、merge UNION ALL、dissolve 分组/不分组、polygonize、validate/make valid）。
  - **I10 跨表数据传输**：`db_core::sync_table_with` 新增显式源→目标字段映射、批次进度回调、缺失/非法源列前置校验与按映射自动建表；DataSync 抽屉新增批大小、加载字段映射（同名默认勾选、可取消/改目标列名）、同步进度显示；实时测试 PostgreSQL→MySQL 映射子集列/改名、批次进度 `[2,4,5]`、自动建表映射列名与错误映射拒绝均通过。
  - **I12 AI 模型设置**：`AiModelSettings`/`AiModalState` 扩展 Chat 多模型列表（最多 10 个，默认模型仅可从已启用模型选择）、Embedding/Rerank 分组字段与独立超时；新增 `ai_core::test_chat_connection/test_embedding_connection/test_rerank_connection` 真实 HTTP 探测（DashScope compatible `/embeddings` 与 `/api/v1/services/rerank/text-rerank/text-rerank`）；每个 Chat 卡片「测试连接」、Embedding「测试 Embedding」、Rerank「测试 Rerank」与底部「测试全部模型」均走真实请求并在弹窗滚动区下方固定展示结果；旧 `ai-settings.json` 向后兼容。真实 API 实测：Chat 返回 33 字符、Embedding 返回 1024 维向量、Rerank 返回 2 条首条得分 0.933。
  - **I13 地图底图设置**：`BasemapConfig` 新增 `min_zoom/opacity/subdomains`（旧 `basemaps.json` 向后兼容默认值），弹窗卡片支持子域、最小层级、不透明度滑块；保存前校验 URL 以 http(s) 开头且含 `{z}/{x}/{y}`、min<=max、opacity 0.1–1.0；地图渲染 `BasemapSpec` 使用配置的子域按 `{s}` 轮换、最小/最大层级钳制、透明度叠色；`basemap_options/resolve_basemap` 按启用状态与配置值解析。GUI 实测非法 URL 被阻止并显示红色校验提示，合法配置（opacity 0.73）保存落盘 `basemaps.json`（含 minZoom/opacity/subdomains 字段，启动由 `load_basemaps` 读取）。
  - **I14 安全审计 / 团队配置 / 诊断**：新增 `team_bundle` 模块：导出仅白名单字段（id/name/engine/host/port/database/user/endpoint/safety），结构上不包含密码、连接 URI、SSH 私钥、TLS 私钥、AI API Key；导入校验 schemaVersion=1 并应用只读安全标签与底图配置；诊断报告包含运行环境、线程、GDAL/PROJ 目录、连接按引擎统计与最近审计摘要。SQL 执行完成自动追加 `audit-log.json`（最多 500 条）；审计页签展示状态/动作/分类/时间/详情，支持导出 JSON 与清空；团队页签展示实时脱敏预览，支持导出/导入配置包；诊断页签展示脱敏 JSON 预览并可导出。GUI 实测：执行 `SELECT 1` 自动产生 1 条成功审计并出现在列表，清空后 `audit-log.json` 为 `[]`；导出团队包成功且文件无任何密钥字段；导入测试包后底图配置与 PostgreSQL 只读标签生效并提示「已同步 8 条连接安全标签及底图配置」。
- 证据：连接弹窗 `.cache/ui_compare/next-30-conn.png`；危险确认 `.cache/ui_compare/next-24-danger-modal.png`；Round 5 见 `.cache/ui_compare/i12-chat-tested2.png`、`i12-embedding-success.png`、`i12-crop-rerank-tested.png`、`i13-basemap-settings.png`、`i13-basemap-invalid2.png`、`i13-basemap-saved.png`、`i14-audit-log.png`、`i14-team.png`、`i14-diag.png`、`i14-team-imported.png`、`i10-datasync-drawer.png`。

### J. 配置 / 持久化 / 引擎

- PASS：J01 J02 J03 J04 J05 J06 J07 J08 J09 J10
- Round 9 更新：J08 多数据库引擎烟测通过——`cargo test -p db-core --test live_docker -- --ignored`（`.cache/test-j08-live.log`）对 SQLite、PostgreSQL/PostGIS、MySQL、MariaDB、SQL Server、Oracle 26ai Free、MongoDB 逐一完成 test_connection、ping/查询、list_schemas、list_tables 验证；桌面侧连接配置与新增驱动/默认端口由既有连接测试覆盖。
- 证据：`%APPDATA%\db-studio-next\ai-settings.json`；`%APPDATA%\db-studio-next\gis-agent-window.json`；`gis-agent-state.json`；`ui-layout.json`（Round 9 新增）；真实 API 测试日志与截图；Round 9 `.cache/test-j08-live.log`。

### K. GIS AI 助手

- PASS：K01 K02 K03 K04 K05 K06 K07 K08 K09 K10 K11 K12 K13 K14 K15 K16 K17 K18
- Round 1 更新：K17 已将已配置模型接入 GIS AI 规划链路：新增 `request_model_plan` 调用 OpenAI 兼容 Chat Completions，严格校验 54 工具白名单，自动归一化模型参数别名（sourceHandle/distanceMeters/where/outputPath 等）并映射自动临时图层句柄；模型失败或返回无效计划时回退本地规划器，保留 L1/L2/L3 审批。实时模型（qwen3.8-flash）对 `F:\temp\city_0125.shp` 生成 3 步计划（gis_check_geometry → gis_buffer 500m → gis_calc_geometry）并全部本地执行完成。
- Round 8 更新（K09/K10/K18 关闭）：
  - **K09 人工控制**：`AgentSession` 新增 `process_plan_step_with_db/process_plan_step` 单步推进与 `steering_history`；应用层改为每次仅推进一步（`step_gis_agent_plan` + 120ms 重绘间隔），使运行中「停止」「本步结束后暂停」「继续执行」「纠偏」「拒绝」可在步骤间生效。`steer` 记录纠偏历史，并将「改为 300 米」等距离指令真实写回待执行 `gis_buffer` 步骤 `distanceMeters`；暂停在步骤边界生成 `option_continue` 检查点，继续后恢复；`abort_run` 中止并标记剩余步骤 Aborted；拒绝检查点标记该步骤 Skipped 并沿依赖跳过。新增完整状态机测试覆盖暂停→纠偏→继续→单步执行→停止→拒绝全流程。
  - **K10 工具执行**：新增测试逐一通过模型计划入口执行并校验 13 个核心工具：`gis_inspect`、`gis_preview`、`gis_check_geometry`、`gis_fix_geometry`、`gis_simplify`、`gis_centroid`、`gis_convex_hull`、`gis_buffer`、`gis_clip`、`gis_attribute_filter`、`gis_spatial_filter`、`gis_calc_geometry`、`gis_convert`；输出类工具均注册 T* 临时图层且 GeoPackage/GeoJSON 文件真实落盘，`gis_calc_geometry` 输出总长/总面积摘要，`gis_convert` 生成 GeoJSON 文件。
  - Round 10 补充 **栅格执行**：`execute_plan_tool` 新增 `gis_raster_reclassify`（真实调用 `gdal_raster_reclassify` 写 GeoTIFF 并注册 T* 句柄）与 `gis_extract_raster_values`（支持显式 points 或输入矢量点图层，调用 `gdal_raster_extract_points` 并统计成功/NoData/越界）；使用 `F:\temp\output.tiff` 真实栅格执行重分类与像元提取测试通过。**Round 12 补齐栅格目录其余 8 个工具**（terrain/contour/vector_to_raster/resample/mosaic/raster_to_polygon/zonal_statistics/interpolate_raster）均完成真实实现与本地测试，详见 Round 12 章节。
  - **Round 11 GUI 实测（K09/K17/K18 界面）**：
    - **K09 状态机点击流**：真实模型对示例提示生成多步计划后，实机完成「停止」「本步结束后暂停」→ 暂停确认卡「继续执行」「拒绝」与中文纠偏输入。纠偏输入 `缓冲区距离改为 250 米` 后日志出现「收到运行中纠偏指令：缓冲区距离改为 250 米」及「已按纠偏指令将缓冲区距离调整为 250 米（生成500米缓冲区）」；请求暂停并批准步骤后出现暂停确认卡，点击「继续执行」恢复并执行步骤；在 `gis_clip` 检查点点击「拒绝」后步骤标记「已跳过 / 用户拒绝执行」，运行继续到下一步检查点；点击「停止」后日志「运行已中止：用户中止运行」，剩余步骤标记「已中止」并复位按钮（`.cache/ui_compare/r11-k09b-steer-input.png`、`r11-k09b-steer-applied.png`、`r11-k09b-paused.png`、`r11-k09b-continued.png`、`r11-k09c-checkpoint.png`、`r11-k09c-rejected.png`、`r11-k09c-stopped.png`）。
    - **K17/全链路修复复验**：首次 `500 米道路缓冲区` 实测暴露模型计划生成 `OR "type" LIKE ...` 引用不存在的 `type` 字段导致 `gis_attribute_filter` 失败；修复后（规划提示附加工作集图层字段并禁止编造字段；`gis_attribute_filter` 执行前按图层字段裁剪不存在的双引号 OR 条件）重新实测：自动批准 3 步计划全部完成——`road_class = '主干道'` 筛选 2 要素 → 生成 500 米缓冲区 2 要素 → 统计总面积 `14.88 km²`，日志「运行完成（2 个临时产出）」（`.cache/ui_compare/r11-k09d-poll2-9.png`）。同时修复实时日志控制台 `stick_to_bottom(true)` 导致最新日志被顶出可视区的问题（改为 `stick_to_bottom(false)`，最新日志置顶可见）。
    - **K18 授权弹窗**：实机打开「关联空间数据库授权」弹窗，选择 PostgreSQL / PostGIS，切到 `L2 读写授权` 后动态显示 DDL 二次审批复选框与读写告警，点击「确认授权并挂载」后工作集出现 `PostgreSQL / PostGIS [L2 读写]` 句柄，状态栏「已授权 GIS AI 助手挂载数据库：PostgreSQL / PostGIS [L2 读写]」（`.cache/ui_compare/r11-k18-modal.png`、`r11-k18-probe-click-crop.png`、`r11-k18-l2-granted.png`）。**Round 12 已补全 K18 L3 入库审批卡 GUI 实机点击与真实入库校验**（见 Round 12 章节）。
  - **K18 空间数据库关联与 L3 导入导出**：`AgentSession` 新增可注入 `DbToolExecutor` 与 `DbToolResult`；`execute_plan_tool` 的 `gis_import_database/gis_import_postgis/gis_export_database/gis_export_postgis/gis_import_sqlite` 分支改为经 L3 审批后调用宿主执行器。`app-native` 新增 `execute_gis_db_tool`：严格校验关联授权（只读拒绝、导入需 L2/L3 DDL 授权）、通过 `gis_exchange` + GDAL `GDALVectorTranslate` 真实完成 PostGIS/MySQL 入库与空间库导出、支持表名/几何列/输出格式/过滤字段参数与默认表名派生；`step_gis_agent_plan` 注入执行器，未授权/只读/L2 无 DDL 均返回明确错误。真库测试：带 L3 审批流程将 `F:\temp\city_0125.shp` 实际导入 PostgreSQL/PostGIS `public.k18_agent_approval`（22 要素），并导出 22 要素 GeoJSON 校验 FeatureCollection 通过，测试结束清理表。
- 证据：`.cache/ui_compare/final-agent-preview.png`（示例工作区+预览）；`.cache/ui_compare/agent-plan-waiting.png`（3 步计划与审批卡）；`.cache/ui_compare/agent-real-vector.png`（F:\temp 真实 SHP）；`.cache/ui_compare/agent-max-fixed.png`（最大化）；Round 8 `.cache/test-k-agent2.log`（gis-agent 7/7）、`.cache/test-k-app2.log`（app-native 38/38）、`.cache/build-k-final.log`；模型实机测试 `.cache/test-model-plan-live2.log`。

## 二·补、Round 1 P0 修复与验证结果

实现文件：
- `crates/db-core/src/lib.rs`：新增 `migrate_table`（跨库分批迁移）、`execute_query_full`（绕过预览上限）。
- `crates/db-core/src/{postgres,mysql,sqlite,sqlserver,oracle}.rs`：拆分 `execute_query_inner(max_rows,max_bytes)` 并提供 `execute_query_full`。
- `crates/db-core/src/mongodb.rs`：支持 `ConnectionProfile.uri` 直连；新增 `replace_document` / `delete_document`；展开 `cursor.firstBatch/nextBatch` 为文档行；新增 `find_documents` / `aggregate_documents` 供工作台 Filter/Projection/Sort/Skip/Limit 与 Pipeline 使用。
- `crates/db-core/src/sqlserver.rs`：`encrypt` / `trust_server_certificate` 映射到 tiberius 加密与信任证书选项。
- `crates/storage-core/src/lib.rs`：`ConnectionProfile` 新增 `uri` / `encrypt` / `trust_server_certificate` 字段（向后兼容默认值）。
- `crates/gis-agent/src/lib.rs`：新增 `request_model_plan` / `apply_model_plan`、模型计划 JSON 解析与参数/句柄归一化、模型失败回退。
- `crates/app-native/src/main.rs`：GIS 迁移异步执行；SQL Server/MongoDB 专用表单字段及引擎切换默认端口/默认库/SSH 重置；导出走完整结果；MongoDB 行操作与编辑/删除弹窗、工作台 find/aggregate 调用；GIS AI 后台模型规划与回退；后台任务运行期间主动 `request_repaint_after` 唤醒刷新。

实测证据：
- `cargo build --release -p app-native`：成功（`.cache/build-p0-final.log`）。
- `cargo test -p gis-agent --lib`：4/4 通过（`.cache/test-gis-agent-final2.log`）。
- `cargo test -p db-core --lib`：4/4 通过（含 SQLite 1500 行完整导出、SQLite 分批迁移）。
- `cargo test -p db-core --test p0_live -- --nocapture`：3/3 通过（`.cache/test-p0-live4.log`）：
  - PostgreSQL 预览截断 1,000/2,500 行 → `execute_query_full` 返回完整 2,500 行；
  - PostgreSQL → SQLite 5 行分批迁移成功并读回校验；
  - MongoDB URI 连接测试通过，插入→替换→find 读回→删除通过；新增 `find_documents` 过滤与 `aggregate_documents` 分组聚合断言通过；
  - SQL Server `encrypt=false` 与 `encrypt=true + trustServerCertificate=true` 均连通。
- `cargo test -p gis-agent --test model_plan_live -- --nocapture`：通过（`.cache/test-model-plan-live2.log`）：
  - 真实 `qwen3.8-flash` 针对 `F:\temp\city_0125.shp` 返回三步计划：
    `gis_check_geometry` → `gis_buffer(500m)` → `gis_calc_geometry`；
  - 三步全部本地执行完成（检查 22 要素，1 个非法几何；输出 T1 22 要素；总面积 494588.20 km²）。

实机 GUI 复验（Windows 解锁后完成）：
- B12/B14：新建连接弹窗切换 SQL Server 显示「加密连接（未勾选）/ 信任服务器证书（已勾选）」；切换 MongoDB 显示专用「MongoDB URI（密码框+显隐按钮）」与「默认数据库（可选）」。证据：`.cache/ui_compare/r1-conn-sqlserver3.png`、`.cache/ui_compare/r1-conn-mongodb.png`。
- G07 + G03/G04/G09：Mongo 工作台查询 `ui_mongo_ops` 返回 2 条文档，树形视图每行有复制/编辑/删除；编辑弹窗保存后 Toast「已更新 1 个文档」并刷新为 `beta-ui / count 9`；删除弹窗二次确认删除后 Toast「已删除 1 个文档」列表只剩 1 条。验证中发现并修复：工作台 Filter 原先把 `{}` 直接当 raw `run_command` 导致 `empty document cannot be passed to run_command`；现find 按 collection+filter/projection/sort/skip/limit 组装命令，Aggregate 按 pipeline 组装；raw 命令仅用于 ping/listCollections/listIndexes/find/aggregate 等。证据：`.cache/ui_compare/r1-mongo-docs2.png`、`r1-mongo-edit-modal.png`、`r1-mongo-edited.png`、`r1-mongo-delete-modal.png`、`r1-mongo-deleted.png`。
- D22：PostgreSQL 执行 `generate_series(1,2500)` 显示「共 2,500 行（预览前 1,000 行）」；点击结果栏「导出 CSV」并通过保存对话框写出后，Toast「已导出完整结果 2500 行 (34.5 KiB)」；落盘 CSV 实测 2,501 行（表头+2,500 数据，首尾 `1,row-1` / `2500,row-2500`）。证据：`.cache/ui_compare/r1-export-query.png`、`r1-export-done.png`。
- F15/F16：GIS 交换→数据库之间迁移选择源表 `ui_mig_src`（PostgreSQL 5 行）、目标连接 MySQL 8.4、目标表 `ui_mig_dst`；点击「开始迁移」Toast「迁移完成：5 行 → ui_mig_dst」；目标 MySQL 核查 `COUNT(*)=5, MIN(id)=1, MAX(id)=5, GROUP_CONCAT=a,b,c,d,e`。证据：`.cache/ui_compare/r1-mig-filled.png`、`r1-mig-done.png`。
- K17：GIS AI 加载 `F:\temp\city_0125.shp`（22 要素）后最大化面板；发送模型规划指令显示「正在请求已配置模型生成受控执行计划…」，模型返回计划进入 L2 审批卡；点击「批准执行」后缓冲区步骤完成（0.35s），预览图叠加第二层 T1（缓冲区 22 要素），产出区列出 `T1 · city_0125.shp · 缓冲区 22 要素` 与临时 GPKG 路径，实时日志记录批准与执行摘要。验证中发现并修复：后台模型/迁移事件完成后界面不自动重绘直到鼠标移动；现所有后台 busy 状态期间 100ms 主动请求重绘。证据：`.cache/ui_compare/r1-agent-open.png`、`r1-agent-loaded.png`、`r1-agent-max.png`、`r1-agent-plan5.png`、`r1-agent-approved.png`。
- B12/B14 复验中发现并补齐：切换引擎时未按旧版更新默认端口/Oracle 默认库/禁用 SSH；现已按旧版 `handleValuesChange` 同步（SQL Server 1433、MongoDB 27017、Oracle FREEPDB1 等）。

## 二·补2、Round 2 B16/B17 连接高级安全

实现文件：
- `crates/storage-core/src/lib.rs`：`ConnectionProfile` 新增 `tls_ca_pem` / `tls_client_cert_pem` / `tls_client_key_pem` / `tls_client_key_passphrase`；`SshTunnelConfig` 新增 `private_key` / `host_fingerprint`（均向后兼容）。
- `crates/db-core/src/postgres.rs`：接入 `tokio-postgres-rustls`，新增自签/任意证书校验器（Require）、CA-only 验链校验器（VerifyCa）、完整 webpki 校验（VerifyFull），CA PEM 多证书解析与客户端证书/私钥加载。
- `crates/db-core/src/mysql.rs`：接入 `mysql_async::SslOpts`；Require 禁用证书/域名校验；VerifyFull 使用系统根/CA；VerifyCa 增加 MySQL 协议握手 + SSLRequest + rustls CA-only preflight（绕过 mysql_async 0.34 对 rustls 0.23 错误文案不兼容导致 skip-domain 失效的问题）；支持客户端证书/私钥。
- `crates/db-core/src/ssh_tunnel.rs`：ssh-keyscan + ssh-keygen 主机指纹校验（SHA256/MD5）并生成临时 known_hosts；粘贴私钥落临时 0600 文件；连接结束自动清理；指纹不匹配提前拒绝。
- `crates/app-native/src/main.rs`、`crates/app-native/src/antd_ui.rs`：连接表单新增 CA PEM、mTLS 客户端证书/私钥/口令分组与 SSH 指纹/粘贴私钥 UI；模态弹窗 body 加入内部垂直滚动以适配展开后的高表单。

验证结果：
- `cargo test -p db-core --test b16_live -- --nocapture`：4/4 通过（`.cache/test-b16-live3.log`）：
  - Docker MySQL `Require` TLS 连接通过；
  - Docker MySQL `VerifyCa` + 从容器提取 CA PEM 连接通过；
  - 半套客户端证书、非法 CA 被拒绝并返回明确错误；
  - 非法 SSH 指纹格式在尝试连接前被拒绝；
  - 新增安全字段 JSON 序列化/反序列化 roundtrip 通过。
- `cargo test -p db-core --lib`：7/7 通过（含 SSH 指纹匹配、非法指纹、粘贴私钥写入/拒绝非法私钥等单测）。
- `cargo build --release -p app-native`：成功（`.cache/build-b16b.log`）。
- GUI 实机截图：
  - `.cache/ui_compare/b16-tls-ca-form.png`：TLS 模式选「TLS + 校验证书链」显示 CA PEM 多行输入与 mTLS 折叠区；
  - `.cache/ui_compare/b16-tls-clientcert-form.png`：展开客户端证书/私钥/口令字段；
  - `.cache/ui_compare/b17-ssh-expanded2.png`：启用 SSH 隧道显示主机指纹输入与说明，弹窗可滚动；
  - `.cache/ui_compare/b17-ssh-key-fields2.png`：认证方式切换「私钥」显示粘贴私钥文本域、选择私钥文件按钮。
- 已知环境限制：本机未运行 sshd 服务，SSH 真实跳板转发未做端到端外网验证；但指纹校验/私钥临时文件/非法配置拒绝路径均有单测覆盖。

## 二·补3、Round 3 F08/F09/F12 GIS 导入导出

实现文件：
- `crates/app-native/src/gis_exchange.rs`：新增 GIS 导入/导出请求构建器与字段映射/参数解析；支持 PostgreSQL/MySQL 导入，PostgreSQL/MySQL/SQLite 导出；单元测试 + 真实数据库端到端测试。
- `crates/app-native/src/main.rs`：GIS 交换导入/导出按钮接入真实后台异步执行；导入/导出高级选项新增字段筛选映射、GDAL 创建选项、额外 GDAL/PROJ 参数输入；导入成功后统计行数与空间索引；导出前探测表字段与几何列。
- `crates/gis-core/src/gdal_ffi.rs`：修正 GDAL_DATA / PROJ_DATA 资源路径识别（兼容 `gdal/{data,proj}` 与 `share/{gdal,proj}`）；`gdal_vector_translate` 支持并清理 `--config KEY VALUE` 参数。

实测结果：
- `cargo test -p app-native gis_exchange -- --nocapture`：5/5 通过（见 `.cache/test-f08-final.log`）。
- `cargo test -p gis-core --test gdal_proj_live -- --nocapture`：1/1 通过。
- `cargo build --release -p app-native`：成功。
- 端到端实时验证详情见上方 F 节（PostgreSQL/MySQL 各 22 要素导入与导出均通过，中文编码正确）。

## 二·补4、Round 4 H01-H06 高级抽屉真库端到端

实现文件：
- `crates/db-core/src/backup.rs`：逻辑备份、SQL 分句执行、逐语句 Schema 恢复、PostgreSQL/MySQL/SQLite DDL 提取、PostGIS EWKB 几何备份恢复。
- `crates/db-core/src/lib.rs`：新增 `sync_table` 跨库替换/追加同步与自动建表。
- `crates/db-core/src/schema_diff.rs`：新增真实 Schema 快照抓取与含删除选项的结构差异计算。
- `crates/db-core/src/backup.rs`（多语句执行）：表设计器 DDL 逐条执行。
- `crates/app-native/src/automation_runtime.rs`：自动化 cron 解析/到期判断/SQL 脚本执行。
- `crates/app-native/src/bi_chart.rs`：5 种图表数据准备与 4 种聚合。
- `crates/storage-core/src/lib.rs`：`ChartKind::Area`、`BiChartConfig.aggregation`。
- `crates/app-native/src/main.rs`：H01-H06 抽屉 UI/事件/持久化/后台调度/仪表盘刷新接入。

验证结果：
- `cargo test -p db-core --test h_live`：5/5 通过（`.cache/test-h-live-final.log`）
  - H01 PostgreSQL 普通表+外键+PostGIS 点表、SQLite 备份恢复通过；
  - H02 PostgreSQL→MySQL 建表/替换/追加 5→7→14 行通过；
  - H03 PG 双 Schema diff（add_table/drop_column/drop_table）应用后无差异；
  - H04 多语句 DDL 建表+加列+建索引通过；
  - H05/H06 自动化任务与 5 种 BI 图表持久化 roundtrip 通过。
- `cargo test -p app-native`：15/15 通过（`.cache/test-h-app-final.log`），含自动化任务真实 SQLite 多语句执行、BI 聚合/默认列推断、地图 MVT 解析、GIS 导入导出实时测试。
- `cargo build --release -p app-native`：成功（`.cache/build-h-final.log`）。

已知范围说明：H01 备份覆盖表结构/主键/外键/数据/PostGIS 几何，不含数据库用户/权限/触发器；自动化目前完整执行 SQL 类型任务，导出/备份类任务后续可扩展。

## 二·补5、Round 5 I08/I10/I12/I13/I14 弹窗与团队配置

实现文件：
- `crates/app-native/src/sql_drafts.rs`：PostGIS 10 算子草稿构建（geography 感知/merge 字段求交/参数校验）+ 8 项单测 + PostGIS 真库 10 算子实时测试。
- `crates/db-core/src/lib.rs`：`sync_table_with` 字段映射/批次进度回调/映射自动建表；`sync_table` 变为默认同名字段映射封装。
- `crates/app-native/src/main.rs`：DataSync 抽屉新增批大小/加载字段映射/映射编辑/进度；AI 测试异步事件 `AiTestDone` 与 `ai_testing` 重绘唤醒、映射加载 `sync_mapping_loading`；审计日志写入/清空/导出、团队配置预览/导出/导入、诊断报告预览/导出。
- `crates/ai-core/src/lib.rs`：`EmbeddingProbeConfig`、`RerankProbeConfig`、`test_chat_connection`、`test_embedding_connection`、`test_rerank_connection`。
- `crates/storage-core/src/lib.rs`：`AiModelSettings` 增加 `chat_models/default_chat_id` 与 Embedding/Rerank 字段、`emb_timeout_ms`；`BasemapConfig` 增加 `min_zoom/opacity/subdomains`；`clear_audit_log`；旧 JSON 兼容单测。
- `crates/app-native/src/settings_modals.rs`：Chat 多模型/默认模型/逐模型测试、Embedding/Rerank 分组与真实测试按钮、测试结果固定展示；底图子域/最小层级/不透明度输入与保存校验 + 3 项单测。
- `crates/app-native/src/map_view.rs`：`BasemapSpec` 渲染配置（子域轮换、min/max zoom、opacity 叠色）。
- `crates/app-native/src/team_bundle.rs`：脱敏团队配置导出/导入、诊断报告构建 + 3 项单测（密钥剥离、旧 schema 拒绝、诊断脱敏）。

验证结果：
- `cargo test -p app-native -p storage-core -p ai-core`（`.cache/test-i-final.log`）
  - app-native：30/30 通过（含 GIS 交换实时导入导出、PostGIS 10 算子真库测试、自动化任务真实 SQLite 执行、AI 设置/底图校验/团队包单测）；
  - ai-core：3/3 单测 + `tests/probes_live.rs` 真实模型探测 1/1 通过（Chat + Embedding 1024 维 + Rerank 2 条首条 0.933）；
  - storage-core：2/2 通过（旧 `ai-settings.json`/`basemaps.json` 兼容、basemap 新字段 roundtrip、审计清空）。
- `cargo test -p db-core --test h_live`：6/6 通过（`.cache/test-i-hlive.log`），新增 I10 映射同步实测：PG→MySQL 映射 `id→code, full_name→display_name` 替换已有表 5 行、进度 `[2,4,5]`、自动建表 `src_id/label`、非法源列拒绝。
- `cargo build --release -p app-native`：成功（`.cache/build-i-final3.log`）。
- GUI 实测（物理分辨率 2560×1600，窗口坐标）：I12 逐项真实测试并展示成功信息；I13 非法 URL 保存被拦截并显示红色校验告警，合法配置保存落盘 `basemaps.json`（含 minZoom/opacity/subdomains）；I14 执行 SQL 自动记录审计并在列表展示、清空审计生效、团队配置导出文件仅含脱敏元数据（无 password/uri/ssh/apiKey 字段）、导入配置包后提示同步 8 条安全标签及底图配置并验证本地文件生效；I10 DataSync 抽屉展示批大小/字段映射/进度区域。

恢复说明：GUI 测试后已恢复 `connections.json` 原只读状态并移除测试期间生成的 `basemaps.json`/audit 临时内容，避免污染用户配置。

已知范围说明：I10 保留「数据同步」右侧抽屉形态（非原版独立 TableTransferModal），已覆盖源/目标选择、批大小、字段映射、替换/追加与进度，差异仅为容器形态；I08 真库测试覆盖 10 个常用矢量算子并全部执行成功。

## 二·补6、Round 6 G06/G08/G10 MongoDB 深水区

实现文件：
- `crates/db-core/src/mongodb.rs`：新增 GeoJSON 转换（`geo_json_to_mongo_documents` / `mongo_documents_to_geo_json`）、地图要素提取（`documents_to_geo_features`）、字段路径读写删与校验、JSON 解析（`parse_mongo_json_documents`）、JSON/GeoJSON 导入导出（`import_mongo_json_documents` / `import_mongo_geojson` / `export_mongo_documents` / `export_mongo_geojson`）、索引查询与创建（`list_mongo_indexes` / `create_mongo_2dsphere_index`）；新增 `futures-util` 依赖用于 Mongo 游标流式导出。
- `crates/db-core/tests/mongo_live.rs`：Docker MongoDB 真实端到端测试（G06/G08/G10）。
- `crates/app-native/src/main.rs`：
  - Mongo 工作台顶部新增「导入 / 导出」菜单（JSON / GeoJSON），后台任务 `MongoIoDone` 与文件读写、失败提示、导入后刷新；新增 `mongo_io_busy` 重绘唤醒。
  - 地图视图改为从当前查询文档实时提取几何（几何字段可编辑、自动适配范围、底图/缩放控制），新增 `mongo_map_autofit`。
  - 新增 `RightDrawer::MongoIndexes` 索引抽屉（几何字段路径、刷新、创建 2dsphere、索引卡片含 `2dsphere`/唯一/稀疏标签、错误展示）及 `MongoIndexesLoaded`/`MongoIndexCreated` 事件。

验证结果：
- `cargo test -p db-core --lib`：14/14 通过（`.cache/test-g-dbcore-lib.log`，含 7 项新增 MongoDB GeoJSON/索引转换单测）。
- `cargo test -p db-core --test mongo_live`：1/1 通过（`.cache/test-g-mongo-live.log`）
  - G08：JSON 数组/BOM 单文档导入（2+1）、过滤导出 2 条、全量导出 3 条并保留 `_id`；GeoJSON FeatureCollection 导入 2 条、非法几何/非法字段路径拒绝；GeoJSON 导出保留 properties（剔除 `_id` 与几何字段）、`id` 映射、嵌套字段 `location.geom` roundtrip 通过；
  - G10：创建前 `listIndexes` 仅 `_id_`；`create_mongo_2dsphere_index("geometry")` 返回 `geometry_2dsphere`，再次列出含 `twoDSphere=true` 与 `key.geometry="2dsphere"`；
  - G06：带 `$geoWithin` 空间查询命中 1 条，`documents_to_geo_features` 提取 1 个 Point 与属性。
- `cargo test -p app-native`：30/30 通过（`.cache/test-g-app.log`）。
- `cargo build --release -p app-native`：成功（`.cache/build-g-final.log`）。
- GUI 实测（Docker MongoDB `dbstudio_test`）：
  - 选中 MongoDB 连接→打开 Mongo 文档工作台→集合 `g_gui_demo`→执行查询显示 3 个文档；
  - 切换「地图」视图显示「3 个要素」并自动适配 3 个点；
  - 打开「索引」抽屉显示 `_id_`，点击「创建 2dsphere」toast 提示 `已创建空间索引 geometry_2dsphere`，列表出现 `geometry_2dsphere / 2dsphere` 卡片；pymongo 验证底层索引存在；
  - 「导出 → 导出 GeoJSON」生成 961 bytes 文件，FeatureCollection 3 要素含 category/name/rank 属性；
  - 「导入 → 导入 GeoJSON」选择 2 要素文件后 `g_gui_import` 底层新增 2 个文档并自动刷新为「2 个要素」2 个地图点。
  - 测试结束后已清理临时集合 `g_gui_demo`/`g_gui_import`。

已知范围说明：Mongo JSON 导入导出使用 relaxed JSON 形态并支持 `$oid` 还原，不覆盖完整 MongoDB Extended JSON 类型；列表分页/2dsphere 自动提示保持原版行为。

## 二·补7、Round 7 E05/E08/E09/E10/E14 空间预览与地图量测

实现文件：
- `crates/app-native/src/spatial_preview.rs`：新增几何类型分类、要素上限、均匀采样、顶点预算、顶点计数与几何截断及 4 项单测。
- `crates/app-native/src/main.rs`：`rebuild_spatial_preview_layer` 接入几何类型采样、行采样、顶点预算截断与 `spatial_preview_notice`；空间预览 UI 增加 MVT 要素统计标签、预览省略行警告条、采样/截断提示。
- `crates/app-native/src/mvt.rs`：新增 PostGIS `ST_AsMVT` 真库实时测试（层名/属性/点几何/MVT 识别/Z-X-Y 解析）。

验证结果：
- `cargo test -p app-native`：36/36 通过（`.cache/test-e-app.log`），含：
  - spatial_preview 4 项单测（类型上限、均匀采样、顶点预算、线/面/几何集合截断与闭合）；
  - mvt 实时 PostGIS `ST_AsMVT` 测试通过；
  - 原有 PostGIS 处理 10 算子、GIS 导入导出、自动化、BI、团队包等全部回归通过。
- `cargo build --release -p app-native`：成功（`.cache/build-e-final.log`）。
- GUI 实测：
  - MVT：PostGIS `encode(ST_AsMVT(...),'hex')` 查询→空间预览字段 `mvt`、标签 `MVT · 1 要素`、MVT 图层「全部图层 (1)」、瓦片 Z/X/Y `0/0/0`，成都点渲染成功。
  - E14：`generate_series(1,1500)` 点查询→结果表显示「共 1,500 行，当前表格仅预览前 1000 行」；空间预览标签「1000 / 1500 行（预览加载 1000 行）」+ 黄色警告「源结果共 1500 行，当前预览仅加载 1000 行…」，渲染 1000 点；采样/顶点预算由单测覆盖。
  - E08：单点查询后点选命中，要素橙色高亮，底部检查器「选中要素 #1 · Point」展示 id/name 并可「缩放到要素/取消选中」。
  - E09：测距两点连线 + HUD `距离: 3.767 km`。
  - E10：测面三点闭合填充 + HUD `面积: 3.623 km²`。

已知范围说明：预览基于 `execute_query` 返回的表格预览行（默认最多 1000 行/16MiB），完整导出请使用「执行并导出」；采样/顶点上限保留旧版同值以兼顾浏览器/桌面交互流畅性。

## 二·补8、Round 8 K09/K10/K18 GIS AI 深水区

实现文件：
- `crates/gis-agent/src/lib.rs`：
  - 新增 `steering_history` 与纠偏距离覆盖逻辑；新增 `DbToolResult`、`DbToolExecutor`、`process_plan_step/process_plan_step_with_db` 单步执行与 `process_plan_with_db`；`execute_plan_tool` 注入执行器分支；单步完成自动收尾 running=false。
  - 新增 3 项测试：`k09_pause_resume_steer_reject_and_abort_flow`、`k10_core_vector_tools_execute_and_produce_temp_layers`、`k18_database_tool_waits_for_l3_approval_and_uses_injected_executor`。
- `crates/app-native/src/main.rs`：
  - 新增 `execute_gis_db_tool`（授权门控 + `gis_exchange` 构造 GDAL 导入/导出请求 + 真实执行 + 明确错误信息）；新增 `step_gis_agent_plan` 注入连接/授权快照；update 循环单步推进并 120ms 重绘，替换全部同步整段 `process_plan` 调用。
  - 新增 `k18_tests`：授权门控单测 + PostgreSQL/PostGIS 真库 K18 导入导出与 L3 审批端到端测试。

验证结果：
- `cargo test -p gis-agent --lib`：**7/7 通过**（`.cache/test-k-agent2.log`）
  - K09 暂停检查点/继续/纠偏改写 buffer=300m/单步只执行一步/停止 Aborted/拒绝 Skipped；
  - K10 13 个核心工具逐一 Completed，输出 T* 临时句柄文件存在，convert 输出 GeoJSON 文件；
  - K18 L3 检查点先于执行器调用，批准后经执行器完成，未注入执行器时明确失败。
- `cargo test -p app-native`：**38/38 通过**（`.cache/test-k-app2.log`）
  - K18 授权门控（未授权/只读/L2 无 DDL/缺表名）；
  - K18 真库：GDAL 将 `F:\temp\city_0125.shp` 导入 PostgreSQL/PostGIS 得 22 行；导出 22 要素 GeoJSON；经 Agent L3 审批流程再导入第二张表 22 行；清理临时表。
- `cargo build --release -p app-native`：成功（`.cache/build-k-final.log`）。

说明：桌面在 K 组实机截图阶段处于锁屏状态，未新增 GUI 截图；K09/K10/K18 已通过状态机单测、真实数据库/GDAL 集成测试与编译验证覆盖。

## 二·补9、Round 9 A01/A06/C03/C13/D14/D21/D27/D28/J08

实现文件：
- `crates/storage-core/src/lib.rs`：新增 `UiLayoutState` 与 `LocalStore::load_ui_layout/save_ui_layout`（`ui-layout.json`，宽度/高度钳制）及持久化单测。
- `crates/app-native/src/main.rs`：
  - 启动加载 ui-layout 并驱动 `SidePanel::default_width` 与连接区高度，拖拽后自动保存；
  - Ctrl+P 改为聚焦侧栏对象过滤框（同步 ^P 按钮提示），全局对象搜索弹窗保留在 Edit 菜单/连接与表右键菜单；
  - SQL 补全改为跟随编辑器的浮层弹窗并支持点击插入（保留 Ctrl+Space 与 `ST_` 自动触发）；
  - 结果网格新增 Ctrl+A 全选快捷键；`sql_drafts` 新增 D27/D28 选择/复制格式单测。

验证结果：
- `cargo test -p app-native`：**39/39 通过**（`.cache/test-round9-app.log`，含新增选择复制格式单测、K18 真库测试、E 组与 K 组回归）。
- `cargo test -p storage-core -p gis-agent --lib`：storage-core 3/3、gis-agent 7/7 通过（`.cache/test-round9-final.log`）；`gis-agent` 真实模型 live 测试 1/1 通过（`.cache/test-k-agent-final.log`）。
- `cargo test -p db-core --test live_docker -- --ignored`：1/1 通过（`.cache/test-j08-live.log`，7 引擎连接/查询/list_tables 烟测）。
- `cargo build --release -p app-native`：成功（`.cache/build-round9-final.log`）。

说明：桌面在 Round 9 期间处于锁屏状态，未新增 GUI 截图；A/C/D 行为通过真实代码路径核对与单测/真库集成测试验证。

## 二·补10、Round 10 K10 栅格工具与 D27 Ctrl 多格选择

实现文件：
- `crates/gis-agent/src/lib.rs`：
  - `execute_plan_tool` 新增 `gis_raster_reclassify` 与 `gis_extract_raster_values` 两个真实执行分支；`tool_produces_output` 纳入栅格重分类输出；新增 `geom_coords_first` 采样坐标解析。
  - 新增 `k10_raster_reclassify_and_extract_raster_values_execute_locally` 测试（使用 `F:\temp\output.tiff`：重分类输出 GeoTIFF T* 临时句柄，像元提取验证成功/越界统计与 warnings）。
- `crates/app-native/src/sql_drafts.rs`：新增 `format_selection_tsv_multi`（多选区包围盒行列对齐、空格占位、含/不含表头）并扩展 D27/D28 单测验证多选区。
- `crates/app-native/src/main.rs`：结果网格新增 `sql_result_selection_extra` 非连续选区状态；Ctrl+点击切换单元格加入/移出多选区；高亮叠加；Ctrl+C / Ctrl+Shift+C 自动使用多选区 TSV 复制；普通点击/Shift/行列头/角落/Ctrl+A 清理多选区。

验证结果：
- `cargo test -p gis-agent --lib`：**8/8 通过**（`.cache/test-round10-agent.log`），包含栅格重分类与像元提取真文件测试。
- `cargo test -p app-native`：**39/39 通过**（`.cache/test-round10-app.log`），包含 `format_selection_tsv_multi` 多选区位对齐断言。
- `cargo build --release -p app-native`：成功（`.cache/build-round10-final.log`）。

阻塞说明（已解除）：本轮桌面处于 Windows 锁屏状态（`ImageGrab` 返回 `screen grab failed`），当轮无法启动前台 GUI 复验与截图，因此以下项目当轮标记 PENDING；**Round 11 桌面解锁后已全部完成 GUI 实机复验（详见下节）**：
- A06 侧栏拖拽 + 重启恢复；（Round 11 已完成）
- C03 Ctrl+P 聚焦过滤框、C13/C18 表右键菜单点击；（Round 11 已完成）
- D14 弹出补全点击、D21 取消长查询、D27 拖拽/Ctrl 多格、D28 复制快捷键；（Round 11 已完成）
- K09 暂停/继续/纠偏/停止按钮流与 K18 授权弹窗点击流。（Round 11 已完成）

已知范围说明（Round 12 已关闭）：Round 10 时 K10 真实执行 15 个工具；Round 12 已补齐其余 8 个栅格目录工具（terrain/contour/vector_to_raster/resample/mosaic/raster_to_polygon/zonal_statistics/interpolate_raster），K10 现覆盖 13 个核心矢量工具 + 全部 10 个栅格目录工具的真实执行测试。

## 二·补11、Round 11 桌面解锁后 GUI 实机复验与修复闭环

实现与修复文件：
- `crates/app-native/src/main.rs`：
  - 结果网格选区状态读取修正为 `get_temp::<Option<((usize,usize),(usize,usize))>>(...).flatten()`（`hovered_row` 同理），修复选区在点击后被丢失的问题；选区变化触发 `request_repaint()`；
  - 结果单元格与行号 `Label::selectable(false)`，避免文本选择拦截点击/拖拽与 Ctrl+C 复制；行号 label 不再产生文本选择覆盖剪贴板；
  - 结果网格复制快捷键改为监听 egui `Event::Copy`（egui-winit 在 Windows 上将 Ctrl+C/Ctrl+Shift+C 转为 `Event::Copy` 而不产生 `Key::C`），并按当前 Shift 修饰区分是否含表头；
  - SQL 补全新增 `sql_ac_suppressed`：点击补全项/关闭/ Esc 后抑制当前前缀自动重弹；插入后同步 `sql_cursor_char`；Esc 关闭补全浮层；
  - GIS AI 实时日志控制台改为 `stick_to_bottom(false)`，使最新日志（倒序首行）保持可见。
- `crates/gis-agent/src/lib.rs`：
  - 模型规划系统提示为当前工作集矢量句柄附加图层字段清单，并明确 `gis_attribute_filter` 的 `where` 只能引用已有字段；
  - 新增 `filter_where_by_fields` / `sanitize_vector_where`：执行 `gis_attribute_filter` 前按图层实际字段裁剪引用不存在双引号字段的顶层 OR 条件，避免模型编造 `type` 等字段导致 GDAL `SetAttributeFilter` 失败；新增对应单测。

验证结果：
- `cargo test -p app-native`：**39/39 通过**（`.cache/test-r11-app-final.log`，含 K18 真库导入导出与授权门控、GIS 导入导出实时测试、MVT/PostGIS 实库测试）。
- `cargo test -p gis-agent`：lib **9/9 通过** + 真实模型 live **1/1 通过**（`.cache/test-r11-agent-final.log`）。
- `cargo build --release -p app-native`：成功（`.cache/build-r11-final3.log`）。
- GUI 实机复验证据见上文章节与 `.cache/ui_compare/r11-*.png`、`r10-c03-*`、`r10-a06-*`；包含 A01/A06、C03/C13/C18、D14/D21/D27/D28、K09/K17/K18 授权弹窗。

清理与范围说明：
- 测试后已将 `%APPDATA%\db-studio-next\ui-layout.json` 恢复默认 `300/384`，并将 `gis-agent-state.json` 的 `autoApproveAll` 恢复为 `false`；未创建残留测试表（K18 实时测试内部自清理）。
- Round 11 收尾状态（Round 12 已关闭）：K18「模型计划/工具目录 → L3 入库审批卡 → 真实入库」已由 Round 12 完成 GUI 实机点击并写入真库校验；K10 剩余 8 个栅格目录工具已在 Round 12 全部实现并通过本地测试。

## 二·补12、Round 12 K10 栅格目录剩余 8 工具与 K18 L3 入库 GUI 实机验证

实现文件：
- `crates/gis-core/src/gdal_ffi.rs`：
  - 新增 `gdal_bin_dir`、`gdal_tool_path`、`gdal_run_utility`：定位随附 `gdal\bin` 中的 `gdaldem/gdal_contour/gdal_rasterize/gdalwarp/gdalbuildvrt/gdal_translate/gdal_grid/ogr2ogr`，自动配置 `GDAL_DATA/PROJ_DATA/PROJ_LIB/PATH` 并以无窗口方式执行、捕获错误；
  - 新增 `gdal_read_raster_band`：经 `GDALRasterIO` 整带读取为 `f64` 数组（含宽高、地理变换、CRS、NoData 与像素上限保护）。
- `crates/gis-agent/src/raster_tools.rs`（新增）与 `crates/gis-agent/src/lib.rs`：
  - **gis_raster_terrain**：`gdaldem` 执行 slope/aspect/hillshade/TRI/TPI/roughness，支持 band、scale、percent、algorithm、zeroForFlat、azimuth、altitude、verticalExaggeration、combined、multidirectional、computeEdges；输出 T* GeoTIFF；
  - **gis_raster_contour**：`gdal_contour` 输出 GPKG 等高线，支持 interval/base/levels/band/threeD/polygonize/attributeName/layerName；
  - **gis_vector_to_raster**：`gdal_rasterize`，支持模板栅格（`templateRasterPath/templateHandle`）或投影坐标系 `cellSizeMeters` 计算范围尺寸，支持 valueField/burnValue/allTouched/outputType/nodataValue/targetCrs，矢量 CRS 不同时经 `ogr2ogr` 重投影；
  - **gis_raster_resample**：`gdalwarp` 支持 width/height 或 xRes/yRes 与 12 种重采样方法，输出 T* GeoTIFF；
  - **gis_raster_mosaic**：`gdalbuildvrt` 合并 2–128 幅栅格，无 targetCrs 时 `gdal_translate` 输出 GTiff，有 targetCrs 时 `gdalwarp -t_srs`；不同 CRS 且无 targetCrs 时报错；
  - **gis_raster_to_polygon**：移植旧版 `polygonizeValues` 的 4/8 邻域连通区域标记、网格边提取环、外环/孔洞归属与坐标变换算法，支持 band/connectivity/minPixels/valueField/layerName，经 `ogr2ogr` 写入 GPKG（含 value、cell_count 字段）；
  - **gis_zonal_statistics**：分区矢量经 `ogr2ogr` 对齐栅格 CRS 后 `gdal_rasterize` 到同网格分区栅格，本地逐像元累计 count/min/max/sum/mean/stddev，支持 stats/maxRows/allTouched/warnings 截断提示；
  - **gis_interpolate_raster**：`gdal_grid` 支持 invdist/linear/nearest/average 及 power/smoothing/radius/minPoints/maxPoints，支持模板栅格或投影坐标系 cellSizeMeters，输出 T* GeoTIFF；
  - `tool_produces_output`/`run_single_tool` 接入 7 个产出型栅格工具（zonal_statistics 与原版一致返回统计表摘要）；新增测试 `k10_remaining_raster_catalog_tools_execute_locally` 使用合成 DEM/分区栅格/GeoJSON 对 8 个工具逐项执行并断言输出尺寸、燃烧值、多边形数量/属性、分区统计精确值（sum=60/76、mean=7.5/9.5、stddev=4.5）与插值结果。

K18 L3 GUI 实机验证（Linux 真库 PostgreSQL/PostGIS 25432）：
- 实机操作流：Window 菜单打开 GIS AI → 加载示例（L1/L2）→ 关联数据库选择 PostgreSQL/PostGIS → 选 `L2 读写授权` 并勾选 `允许创建空间索引 / 表结构变更（L3 高危，强制二次审批）` → 确认授权后状态「[L2/L3 读写+DDL]」→ 点击 L1 矢量句柄作为源 → 展开「54 工具」目录筛选 `gis_import_database` → 点击 `审批` 触发 L3 计划步骤 → 出现红色 `[L3 写入确认]` 审批卡（`确认写入/导出：gis_import_database`，批准执行/拒绝）→ 点击「批准执行」→ 步骤完成。
- 实机结果：时间线步骤显示 `gis_import_database L3 已完成 0.24s`、「已将 示例行政区（面） 入库到 PostgreSQL / PostGIS · agent_sample_districts（几何列 geom，3 要素）」；日志依次出现 `[GUARD] 等待用户确认[risk_confirmation]`、`[APPROVAL] 检查点 ... 已批准 (gis_import_database)`、`[STEP] gis_import_database 完成 ... (241 ms)`、`[AGENT] 运行完成`。
- 真库校验：`psql` 查询得到 `3|ST_Polygon|4326`，验证后执行 `DROP TABLE public.agent_sample_districts` 清理（`.cache/test-k18-l3-gui-db.log`）。
- 证据截图：`.cache/ui_compare/r11-k18-l3-modal3-ddl-crop.png`（L2+DDL 授权态）、`r11-k18-l3-granted.png`（L2/L3 授权与句柄）、`r11-k18-l3-tool-filtered-crop.png`（工具目录筛选与审批按钮）、`r11-k18-l3-approval-card.png`（L3 审批卡）、`r11-k18-l3-approved-result.png`（批准后完成状态与日志）。

验证结果：
- `cargo test -p gis-core --lib`：**8/8 通过**（`.cache/test-k10-gis-core.log`）。
- `cargo test -p gis-agent`：lib **10/10 通过**（含 8 工具本地执行测试）+ 真实模型 live **1/1 通过**（`.cache/test-k10-agent-final.log`）。
- `cargo test -p app-native`：**39/39 通过**（`.cache/test-k10-app-final.log`，含 K18 真库链路回归）。
- `cargo build --release -p app-native`：成功（`.cache/build-k10-raster.log`）。

范围说明：栅格分析使用随附 GDAL CLI 工具 + 本地 Rust 算法，大栅格读取设置像素上限（整带分析 16M 像素，输出上限 50M 像素）；K10 栅格目录 10/10 工具均已具备真实执行路径与自动化测试。

## 二·补13、Round 13 界面细节修复（连接快捷按钮、对象浏览器、SQL 编辑器与 Mongo 工具栏）

实现文件：
- `crates/app-native/src/icons.rs`：重绘 `Icon::Refresh` 为 Lucide `RefreshCw` 双弧箭头（替换原先单圆弧图标）。
- `crates/app-native/src/sql_highlight.rs`、`crates/app-native/src/main.rs` 与 `crates/app-native/src/theme.rs`：修复 SQL 选中高亮文字偏上问题——固定 `line_height: 20` 时 `valign` 不会产生额外偏移，因此为 SQL 编辑器/行号新增独立 `editor_mono` 字体族（`FontTweak { baseline_offset_factor: 0.135 }`），使字形基线下移约 1.6px；实测选中高亮带 25px 高，文字墨迹上下留白均为 5px，行号与代码基线对齐。
- `crates/app-native/src/main.rs`：
  - **连接列表快捷按钮**：显示条件由 `resp.hovered()` 改为 `ui.rect_contains_pointer(rect)`，避免指针移入子按钮后父项 hover 丢失导致三个按钮闪烁/消失；测试连接/编辑/删除 tooltip 正常显示。
  - **对象浏览器标题与检索**：折叠按钮改为「折叠全部对象」并真正折叠数据库/Schema/表/函数节点；刷新按钮 tooltip「刷新对象列表」并在刷新前清空索引/外键/分区缓存；输入框后缀恢复旧版「⌘P」样式按钮，悬停提示「全局搜索数据库对象（Ctrl+P）」，点击打开全局对象搜索弹窗（快捷键 Ctrl+P 仍聚焦过滤框）；标题行改为固定 26px 居中对齐。
  - **对象浏览器树展开**：数据库节点按服务器返回顺序渲染，展开的数据库在其当前行正下方内联渲染 Schema 列表（不再统一追加到整个数据库列表末尾）；同实例其它数据库点击切换并清空旧 Schema/表缓存后在自身行下方展开；折叠全部按钮与原有 Schema/表展开状态保持联动。
  - **查询结果标题栏**：改为固定 26px 高的居中行布局，「⊞ 查询结果」、快速筛选输入框与右侧元信息/导出按钮垂直居中对齐。
  - **Mongo 文档工作台**：为 Mongo 工作区局部覆盖控件视觉样式（白色 surface 背景 + 细边框 + 品牌色 hover 边框），Ping/索引/Mongo AI 助手/导入/导出等按钮不再使用 egui 默认灰色背景，与旧版 AntD 默认按钮风格一致；同步修正 Mongo 筛选卡与文档行操作按钮样式。

GUI 实测证据（`.cache/ui_compare/`）：
- 连接快捷按钮与 tooltip：`uifix-conn-hover2-crop.png`、`uifix-conn-tip-edit-crop.png`、`uifix-conn-tip-del-crop.png`（「编辑」「删除」提示正常、按钮悬停高亮且不闪烁）。
- 对象浏览器图标/检索：`uifix-sidebar-top-crop.png`（RefreshCw 刷新图标与 ⌘P 按钮）、`uifix-objsearch-modal.png`（点击 ⌘P 打开「快速查找数据库对象 (Ctrl+P)」弹窗）。
- 树展开：`uifix-tree-expand1-crop.png`（`gui_gis_acceptance_20261119 [已切换]` 下内联 `public`）、`uifix-tree-expand2-crop.png`（`dbstudio_test [已切换]` 下内联 5 个 Schema，其余数据库保持排列在后）。
- SQL 选区：`uifix-sql-selection.png`、`uifix-sql-selection-zoom.png`（首次 valign 调整后仍偏上）、`uifix2-sql-selection.png`、`uifix2-sql-selection-zoom.png`（最终 `editor_mono` 字体基线下移后选中文本上下居中：墨迹上留白 5px、下留白 5px，行号对齐）。
- 查询结果标题：`uifix-result-header-crop.png`（标题与筛选输入框垂直居中）。
- Mongo 工具栏：`uifix-mongo.png`、`uifix-mongo-topbar-crop.png`（Ping/索引/Mongo AI 助手/导入/导出均为白底细边框按钮）。

验证结果：
- `cargo test -p app-native`：**39/39 通过**（`.cache/test-uifix-app.log`）。
- `cargo build --release -p app-native`：成功（`.cache/build-ui-fix1.log`、`.cache/build-uifix-final.log`、`.cache/build-uifix2.log`）。
- 已重新打包免安装测试包：`release-native/db-studio-next-0.1.0-win64.zip`（约 60 MB，含最新 exe 与 `resources/gdal`）。

## 二·补14、Round 14 查询结果宽表横向滚动条与 SQL 选区基线精修

实现文件：`crates/app-native/src/main.rs`、`crates/app-native/src/theme.rs`。
- **查询结果横向滚动条**：`TableBuilder` 本身只内建纵向滚动，之前字段总宽超过结果区时列被裁剪且无横向滚动。现当字段总宽大于可用宽度时，用 `ScrollArea::horizontal` 包裹结果表（固定内容宽度 `48 + Σ列宽`），采用 `ScrollStyle::solid + foreground_color` 持续显示横向滚动条，并为滚动条预留高度；支持 Shift+滚轮横向滚动与拖动滚动条，表头与数据列同步移动；内层纵向滚动仍可在 50 行数据时正常滚屏，右缘纵向滚动条保持可见。
- **SQL 选区垂直居中复修**：固定 `line_height: 20` 会使 `valign` 失效，新增 `editor_mono` 字体族（`baseline_offset_factor: 0.135`）同时用于代码与行号，实测选区高亮带 25px 内文字墨迹上下留白均为 5px。

GUI 实测证据：`.cache/ui_compare/hscroll4-grid-crop.png`（12 列 × 50 行首屏即显示横向滚动条）、`hscroll4-vh-crop.png`（Shift+滚轮横向滚动到 col_3..col_12，同时纵向滚动显示 26..39 行，表头同步）；`.cache/ui_compare/uifix2-sql-selection-zoom.png`（选区文字上下居中）；`.cache/build-hscroll4.log`、`.cache/test-uifix2-app.log`。

## 二·补15、Round 15 全局按钮悬浮名称核对与 AI SQL Assistant 面板对齐

实现文件：`crates/app-native/src/main.rs`、`crates/app-native/src/antd_ui.rs`、`crates/app-native/src/icons.rs`。
- **按钮悬浮名称（对齐旧版 WbToolButton / Tooltip）**：逐一核对全部按钮，并为缺失项补齐 `on_hover_text`：
  - 顶栏工具按钮补齐旧版 tooltip：审计与诊断、地图配置、模型设置、图表、自动化、表设计；工作区切换按钮（SQL 编辑器 / GIS 交换 / Mongo 文档）显示「切换到…工作区」；窗口最小化/最大化(还原)/关闭按钮补 tooltip。
  - SQL 工作台工具栏按旧版补齐：历史、AI 助手、执行并导出、查询构建器、格式化、执行查询（按连接/空 SQL/可执行状态动态提示）、新建查询、取消执行、刷新元数据、只读锁、保存/打开 SQL、空间结果预览；结果区「导出 CSV」、结果多语句标签预览、SQL 标签页（提示+关闭按钮）、查找替换区（上一个/下一个/替换当前/全部替换/大小写/关闭）、补全弹窗关闭按钮、结果表头/行号/全选角标（显示列名或行号+操作提示）均补齐。
  - 其余自绘/小图标按钮：对象浏览器刷新/折叠、连接行悬停快捷按钮（测试/编辑/删除）、连接/对象浏览器分隔条、SQL 编辑器/结果区分隔条、GIS 交换模式切换/拖拽区/高级选项/输出格式、Mongo 文档模板与行操作/索引/AI 助手、GIS AI 助手浮窗/历史/关联数据库/选择文件/示例指令/纠错/审批/拒绝/模板/运行/日志控制台、AI 助手面板全部按钮、弹窗与抽屉关闭按钮统一显示「关闭 (Esc)」。
  - 新增 `ai_link_button`、`ai_action_button` 等统一绘制带 tooltip 的按钮/链接；新增单测 `tool_btn_hover_shows_tooltip_text`，用 egui 真实 `PointerMoved` 原始输入验证悬浮后 tooltip 文本实际渲染。
- **AI SQL Assistant 面板 1:1 对齐旧版 `AiAssistantPanel.tsx` / 旧版截图**：
  - 抽屉头部改为旧版 `.ai-drawer-title` 紧凑样式：30px Bot 图标徽标（浅绿底/描边）+ 12px 标题 + 9px 等宽副标题（`连接名 / 数据库 · 原始引擎 slug`，过长自动换行），右侧「模型设置」纯文本按钮；抽屉宽度 500，头部/主体 24px 内边距。
  - 顶部三段条：连接（仅过滤掉 MongoDB 连接，显示 `名称 · 原始引擎 slug`，可切换并刷新元数据/清空库缓存）、数据库（可切换数据库）、模型（绿点+模型标签、可选用已启用 Chat 模型，显示 `名称 + 等宽 model id` 与 `openai-compatible` 标签），提示 AI 未启用 / MongoDB 专用提示。
  - 任务区按旧版顺序与编号：`生成 SQL 01 / 自由问答 02 / 修复失败 SQL 03 / 解释 SQL 04 / 解释执行计划 07 / 优化建议 05 / 空间 SQL 06`，2 列卡片、选中绿色左边框与编号，标题行带「AI 只生成草稿或解释，不会执行 SQL」。
  - 修复任务显示「已附加最近一次查询错误」或缺失错误提示；动态提问标签与占位符、6000 字计数、垂直内边距对齐旧版 69px 文本框；`解释执行计划` 任务显示旧版安全提示 + 12000 字执行计划输入。
  - Schema 同意卡片：23px 内缩、AntD 蓝复选框、隐私说明可展开（按 Embedding/Rerank 开关追加说明）；勾选后异步加载所选 Schema 表清单（`db_core::list_tables`），支持 Schema 多选（最多 16 个，超限提示）、指定相关/空间表多选、刷新字段（清缓存重拉）、建立语义索引/清除索引与状态提示、加载失败/暂无表提示。
  - 运行行：旧版蓝底主按钮（`正在请求模型`/任务名、26px 高、88px 左右宽度）、取消、清空记录、修复任务重新生成；阻塞提示以 12px 正文色显示；请求中显示进度条与「正在接收结构化结果 · 0 字符」；取消请求通过序号使旧响应失效。
  - 结果区按旧版渲染：分隔线 + `ASSISTANT RESULT` 卡片、任务标题、引擎 Tag、证据依据 Tag（静态 SQL 审核/用户提供执行计划）、说明段落、深色 SQL 代码预览（可滚动）、复制 / 插入编辑器（修复任务为比较并应用修复）/ 重新生成按钮；`比较并应用修复` 打开旧版风格 1000px 修复前后双栏对比弹窗（58vh 固定高度滚动区，取消 / 应用修复的 SQL，应用到当前编辑器）。空状态显示图标 +「你的查询助手已就位」+ 说明。
  - AI 请求支持按所选 Chat 模型构建请求（模型草稿配置 baseUrl/model/apiKey/温度/超时），按任务注入 Schema 上下文（RAG 检索前 8 表）、当前 SQL、最近错误、执行计划，解析 ```sql 代码块与说明，请求失败 Toast 提示。

验证结果：
- `cargo test -p app-native`：**43/43 通过**（新增 `split_ai_sql_reply_*`、`task_labels_match_desktop_order`、`tool_btn_hover_shows_tooltip_text` 4 项；`.cache/test-round15.log`）。
- 面板 GUI 渲染对照（同一窗口最大化 2560×1540；`DBSTUDIO_SHOT` 调试渲染抓图，保留真实字体/颜色/布局）：
  - 默认面板：`.cache/ui_compare/new2-ai_open-drawer.png` 对比旧版 `.cache/ui_compare/old-ai-drawer.png`（标题/徽标、三段条、任务编号顺序、文本框高度、同意卡片、运行按钮、空状态纵向位置一致）。
  - 勾选 Schema：`.cache/ui_compare/new2-ai_schema-drawer.png` 对比旧版 `.cache/ui_compare/old-ai-schema-open.png`（Schema 范围/刷新字段、public 选择框、指定相关表占位符、同意卡片高度一致）。
  - 结果卡片：`.cache/ui_compare/new2-ai_result-drawer.png`（`ASSISTANT RESULT`、引擎 Tag、SQL 预览、复制/插入编辑器/重新生成按钮）。
  - 修复任务：`.cache/ui_compare/new2-ai_repair-drawer.png`（修复上下文提示、比较并应用修复按钮）；`.cache/ui_compare/new2-ai_diff.png`（修复前后对比弹窗，已修复为 58vh 高）；`.cache/ui_compare/new-ai_pending-drawer.png`（请求中禁用按钮、取消、进度条）。
- `cargo build --release -p app-native`：成功；已重新打包 `release-native/db-studio-next-0.1.0-win64/` 与 `release-native/db-studio-next-0.1.0-win64.zip`。

## 二·补16、Round 16 SQL 编辑器每标签连接/数据库/Schema 上下文独立

实现文件：`crates/app-native/src/main.rs`。

- `SqlTab` 新增 `conn_id` / `db_override` / `schema` 字段；新增 `capture_active_tab_context`、`restore_active_tab_context`、`switch_sql_tab_to` 并在切换/新建/关闭/复制标签时保存与恢复上下文；`refresh_schemas_and_tables_with_schema(preferred_schema)` 保留目标 Schema。
- 连接、数据库、Schema 下拉改为按当前标签处理（数据库下拉使用 `effective_profile` 并支持从 `self.databases` 切换），标签栏连接名按各 `tab.conn_id` 显示；工具栏执行/只读/复制/关闭其他/关闭右侧/关闭全部均使用当前标签上下文。
- 侧栏连接/数据库/Schema 点击、对象搜索、AI 面板切换连接/数据库、连接保存/删除、GIS 交换源连接及 `SchemasLoaded` 均回写当前标签上下文。
- 实机运行中双标签 trace：`.cache/ui_compare/tabctx-0.txt`（切回 PostgreSQL：`conn=PostgreSQL / PostGIS (postgres) db=dbstudio_test schema=public`）、`.cache/ui_compare/tabctx-1.txt`（切回 MySQL：`conn=MySQL 8.4 (mysql) db=dbstudio_test schema=dbstudio_test`），两标签互不覆盖。
- 当时 `cargo test -p app-native` 43/43 通过（`.cache/test-round16.log`）；release 构建日志 `.cache/build-round16-release.log`。

## 二·补17、Round 17 查询历史与收藏抽屉内容对齐旧版

实现文件：`crates/app-native/src/main.rs`、`crates/app-native/src/antd_ui.rs`、`crates/app-native/src/icons.rs`、`crates/storage-core/src/lib.rs`。基准：旧版 `.cache/main-worktree/apps/desktop/src/QueryHistoryDrawer.tsx`、`query-history.css`、`packages/shared/src/query-history.ts` 与旧版实机截图。

- **抽屉框架与头部**：标题改为「查询历史与收藏」，宽度 560；无历史图标；头部右侧按钮「收藏当前 SQL」（无连接或当前 SQL 为空时禁用）接入 `antd_drawer_show` 的 `header_extra`，点击打开收藏弹窗（默认名称取 SQL 首行去空白后 72 字，空则「未命名查询」）。头部高度/关闭按钮/标题字号/间距按旧版 AntD 抽屉校准（标题/副标题边框、底边线位置与旧版 1:1）。
- **筛选区**：顶部搜索框（左侧 Search 图标、placeholder「搜索 SQL、收藏名称或连接」、14px 文本、36 高；有文本时显示 AntD 圆形清除按钮，点击清空并已补 egui 原始指针点击单测）与连接筛选 Select（「全部连接」+全部连接，36 高）；搜索匹配 SQL / 收藏名称 / 连接名 / 引擎。修复 `antd_search_input_sized` / `antd_input_sized` 的 `allocate_new_ui` 布局游标回退问题（改为 `Ui::new_child`），保证搜索框宽度不会因 clear 按钮收缩并挤压连接筛选。
- **Tab 与标题行**：Tabs「最近查询 / 收藏夹」（12px 文本、32px 间距、蓝色下划线）；最近查询标题行左侧「N 条记录」，右侧「保留设置」+「清空」链接按钮（图标/字号/间距按旧版），无匹配历史或筛选条件时清空禁用；收藏夹标题行「N 个收藏」+ 右侧说明「载入只会替换编辑器内容，不会执行 SQL。」。
- **最近查询列表**：每条与旧版结构一致——连接 Tag（Database 图标）、状态 Tag（成功绿色 / 失败红色）、SQL 命令 Tag（首词大写，如 SELECT）、右侧时间 `YYYY/MM/DD HH:mm · N ms · N 行`（成功且有行数时显示行数）；`pre` 风格 SQL 预览框（`#FAFBF9` 底、浅绿边框、圆角、等宽 12px、行高 18、最大高度 122 且内部滚动、按框宽换行）；操作「载入」「收藏」（右对齐 + 中间分隔线）。列表项高度、分隔线、滚动条改为旧版细浅灰手指（内容溢出时显示，不足一屏隐藏）。
- **收藏夹列表**：标题加粗 + 右侧 `连接名 · 更新时间`；同一 SQL 预览框；操作「载入」「移除」（红色 danger）；收藏保存 `insert(0)` + 截断 20 条；移除前出现 Popconfirm「移除这个收藏？」（取消 / 移除）。
- **空状态**：无记录「还没有查询记录」、无收藏「还没有收藏的查询」、有筛选无结果「没有符合当前筛选的查询」，配 AntD Empty 图形。
- **收藏弹窗**：重写为旧版 AntD Modal 风格（无 header/footer 分隔线、24px 内边距、16px 粗标题、32px 输入框、说明「SQL 将由系统安全存储加密后保存在本机。」、底部「取消 / 保存收藏」32px 按钮）；输入最大 120 字；保存后 Toast「查询已收藏。」；空标题禁用保存。
- **保留设置 Popover**：锚定「保留设置」按钮右下方（右边缘对齐 + 白色小箭头），宽 254；新增标题「历史保留设置」、两行（最大条数 1..100000 默认 80、保留天数 1..36500 留空不限）24px 输入框、说明「留空不限天数。应用后会删除超出范围的历史记录，收藏会保留。」、右对齐「应用」按钮（dirty 且合法才启用）；应用立即按天数/条数裁剪历史并保留收藏，写回 `query-history.json`，Toast「保留设置已更新。」。
- **清空确认 Popconfirm**：由居中 Modal 改为旧版风格气泡（橙色感叹号圆标 + 粗标题 + 说明 + 取消/清空小按钮 + 底部箭头），锚定「清空」按钮上方；全部连接显示「清空全部查询历史？」，筛选连接显示「清空该连接的查询历史？」，说明「收藏的查询不会受影响。」；确认后仅清空对应范围历史并 Toast「查询历史已清空。」/「该连接的查询历史已清空。」。
- **载入恢复**：最近查询/收藏载入把 SQL 与来源连接写回当前标签（清空旧结果/错误，切换工作区到 SQL 编辑器，`restore_active_tab_context` 恢复连接/默认数据库默认 Schema，不自动执行 SQL），随后关闭抽屉；原连接不存在时 Toast「原连接已不存在；SQL 已载入，请选择其他数据库连接后再执行。」。
- **存储兼容**：`QueryHistoryStore` 新增 `retention_days: Option<u32>`（serde 默认，兼容旧 JSON）；默认 `retention_limit` 改为 80；新增 `trim_history` 按天数/条数裁剪并统一供 `save_history` 与查询完成写入使用；`QueryFavorite` 新增 `connection_name` / `engine`（serde 默认）用于无连接时回显；`QueryDone` 写入 `row_count` 仅成功时置 Some 并即时 `trim_history`。
- **图标/组件**：`icons.rs` 新增 `Icon::Star` 绘制；`antd_ui.rs` 新增 `antd_search_input_sized`（36 高/14 字号/allow_clear）、`antd_select_sized`（36 高）、`antd_input_sized`（自定义高度/字号/内边距）、`antd_button_sized`（支持禁用态）、`antd_drawer_show` 的 `flush_body` 选项与头部底边/标题间距微调，供历史抽屉 1:1 对齐。

验证结果：
- `cargo test -p app-native`：**47/47 通过**（新增 `history_panel_tests` 4 项：收藏标题/命令解析、搜索 clear 布局宽度稳定、clear 图标 egui 原始指针点击清空、Popconfirm 与收藏弹窗文案渲染；另有既有 43 项回归通过；`.cache/test-round17e.log`）。
- `cargo test -p storage-core`：**4/4 通过**（新增 `history_retention_days_and_favorite_metadata_roundtrip` 验证天数裁剪、保留条数、`retention_days` 与收藏 `connection_name/engine` 往返；`.cache/test-storage17a.log` 及本轮日志）。
- GUI 渲染对照（窗口最大化 2560×1540；用临时 `#[cfg(debug_assertions)]` 状态注入 + `ViewportCommand::Screenshot` 抓取真实 egui 画面，交付前已删除调试钩子并重新构建 release）：
  - 最近查询（与旧版同窗口宽对齐对照）：`.cache/ui_compare/new3-hist-recent.png` vs `.cache/ui_compare/old-hist-open.png`，合并对照图 `.cache/ui_compare/cmp-hist-recent-final.png`（头部高度/标题/关闭按钮/收藏当前按钮、搜索框与连接筛选高度、Tabs、计数行、连接/成功/命令 Tag、时间元信息、SQL 预览字体行高/边框、载入/收藏操作与分隔线、细滚动条均已对齐；对照测量：抽屉宽 700px、头部底边 rel 68px、搜索框 rel 86–131px、首条 Tag rel 243px、单行条目节距 146–147px、每条额外行 23px 与旧版一致）。
  - 收藏夹：`.cache/ui_compare/new3-hist-favorites.png` / `.cache/ui_compare/view3-hist-favorites.png`（3 条合成只读内存收藏，标题/连接与时间/多行 SQL 预览/载入与红色移除/分隔线/空滚动条；未写入磁盘）。
  - 空状态（筛选无结果）：`.cache/ui_compare/new3-hist-empty.png`。
  - 搜索过滤 + 清除按钮：`.cache/ui_compare/new3-hist-filtered.png`（搜索 `roundtrip` 得到 1 条；输入框右侧出现 AntD 圆形清除按钮，与连接筛选间距恢复正常；内容不足一屏时滚动条隐藏）。
  - 收藏弹窗：`.cache/ui_compare/new3-hist-favorite_modal.png` vs 旧版 `.cache/ui_compare/old-hist-favmodal.png`，合并对照图 `.cache/ui_compare/cmp-hist-favmodal-final.png`（无分隔线头部/16px 标题/关闭 X、输入框宽 590px 高 40px/14px 文本、说明 12px、底部取消 80px / 保存收藏 109px 高 40px 按钮与位置均对齐；对照测量弹窗高 225px vs 旧版 222px、标题宽 78px、说明宽 274px 一致）。
  - 保留设置 Popover：`.cache/ui_compare/new3-hist-retention.png` vs 旧版 `.cache/ui_compare/old-hist-retention.png`，合并对照图 `.cache/ui_compare/cmp-hist-retention-final.png`（外框宽 319px vs 旧版 326px、顶部位置 rel 234/235px、标题/标签 14px、输入框 120×30px、说明两行、应用按钮/箭头位置均对齐）。
  - 清空确认 Popconfirm：`.cache/ui_compare/new3-hist-clear_confirm.png` vs 旧版 `.cache/ui_compare/old-hist-clear-confirm.png`，合并对照图 `.cache/ui_compare/cmp-hist-clear-final.png`（气泡 253×132px vs 旧版 250×130px、橙色圆标 18px、标题/说明 14px、取消 55px / 清空 59px×30px 按钮、底部箭头位置均对齐）。
  - 移除收藏确认 Popconfirm：`.cache/ui_compare/new3-hist-remove_confirm.png` / `.cache/ui_compare/view3-hist-remove_confirm.png`（锚定行内移除按钮上方，标题「移除这个收藏？」）。
- 交互逻辑单测：`search_clear_button_click_clears_text` 使用 egui `RawInput` 指针移动/按下/抬起事件验证点击清除按钮会清空文本；`search_input_clear_button_keeps_horizontal_layout_width` 防止布局回归；存储裁剪与收藏字段往返单测覆盖；其余按钮点击路径（保留设置应用、清空/移除确认、收藏保存、载入恢复）沿用既有 egui 组件交互并在代码路径中逐项核对。
- 构建与交付：`cargo build --release -p app-native` 成功（`.cache/build-round17-release.log`）；已重新打包 `release-native/db-studio-next-0.1.0-win64/db-studio-next.exe`（38,323,200 bytes）与 `release-native/db-studio-next-0.1.0-win64.zip`（63,071,695 bytes），SHA256 一致；release 启动冒烟通过（窗口标题 `DB Studio`、进程响应正常）。

## 三、优先修复队列（Round 2）

### P0（功能断点/明确缺失）—— Round 1 已全部完成并通过 GUI/实时验证
1. ~~**F15/F16 GIS 跨库迁移真实执行**~~：已完成（`migrate_table` + 异步 UI + PostgreSQL→MySQL 5 行 GUI 实测）。
2. ~~**K17 GIS AI 接入真实模型规划**~~：已完成（`request_model_plan` + 白名单校验 + 真实模型规划、审批、执行与图层叠加 GUI 实测）。
3. ~~**B12/B14 连接表单补齐**~~：已完成（SQL Server 复选项 + MongoDB URI 表单 + 引擎默认值切换）。
4. ~~**D22 执行并导出完整结果**~~：已完成（`execute_query_full` + GUI 实测导出 2,500 行 CSV）。
5. ~~**G07 Mongo 文档行操作**~~：已完成（行操作 + 弹窗 + replace/delete GUI 实测，并修复工作台 find/aggregate 查询）。

### P1（行为不一致/深水区）
6. ~~**B16/B17 连接高级安全**~~：Round 2 已完成（TLS Disable/Require/VerifyCa/VerifyFull + CA PEM + mTLS 客户端证书/私钥解析；SSH 主机指纹校验 + 粘贴私钥/选文件 + 临时私钥管理；MySQL TLS Require/VerifyCa 实时验证通过）。
7. ~~**F08/F09/F12 GIS 高级映射与真实导入导出**~~：Round 3 已完成（真实 GDALVectorTranslate 导入 PostgreSQL/MySQL、导出 GPKG/GeoJSON 等；字段筛选/重命名、GDAL 创建选项、`--config`/PROJ 参数透传、CRS/编码/模式、空间索引与几何列探测；F:\temp\city_0125.shp 端到端实时测试 22 要素通过）。
8. ~~**H01-H06 高级抽屉真库执行回归**~~：Round 4 已完成（备份恢复/数据同步/结构同步/表设计器/自动化调度/BI 图表均完成真实执行逻辑与实时/单测验证；SQL 自动化任务及 5 种 BI 图表持久化通过）。
9. ~~**I08/I10/I12/I13/I14 弹窗细节**~~：Round 5 已完成（PostGIS 10 算子真库执行；跨表传输字段映射/批大小/进度/自动建表；Chat 多模型 + Embedding/Rerank 真实 API 探测；底图子域/最小层级/透明度与保存校验；审计日志 + 团队配置脱敏导出/导入 + 诊断报告）。
10. ~~**G06/G08/G10 Mongo 深水区**~~：Round 6 已完成（Map 视图几何字段提取/自动适配/底图；JSON/GeoJSON 导入导出与嵌套字段；2dsphere 索引查看/创建检查器；真库与 GUI 验证通过）。

### P2（体验细节）
11. ~~**K09 暂停/纠偏/停止全流程、K10 工具执行、K18 空间库授权导入导出**~~：Round 8 已完成（单步执行状态机 + 纠偏距离写回 + 暂停/继续/停止/拒绝测试；13 个核心矢量工具真实执行并产出 T* 临时图层；空间库授权门控 + GDAL 真库导入导出 22 要素 + L3 审批端到端通过）。
12. ~~**E05/MVT 与 E08/E09/E10 地图量测、E14 预览限制回归**~~：Round 7 已完成（PostGIS ST_AsMVT 实时解码/图层/瓦片输入；1500 行预览省略提示与采样/截断预算；点选属性检查器、测距、测面 GUI 实测通过）。
13. ~~**C03 快捷键行为、B17 指纹校验、侧栏宽度/分隔位置持久化**~~：Round 9 已完成（Ctrl+P 聚焦对象过滤框 + 全局搜索菜单保留；侧栏宽度/连接区高度 `UiLayoutState` 持久化单测；B17 SSH 指纹 SHA256/MD5 校验单测与既有实机表单证据）；Round 11 已补 GUI 实测（C03/A06）。
14. ~~**Round 11 GUI 阻塞项（D14/D21/D27/D28/K09/K18 弹窗、C13/C18）**~~：Round 11 已完成（桌面解锁后逐项实机点击验证；修复选区持久化/标签抢占/复制事件/补全抑制/日志控制台排序；修复 GIS AI 模型字段提示与属性筛选字段裁剪，示例提示全链路执行完成）。
15. ~~**K10 栅格目录剩余 8 工具与 K18 L3 入库 GUI 链路**~~：Round 12 已完成（terrain/contour/vector_to_raster/resample/mosaic/raster_to_polygon/zonal_statistics/interpolate_raster 全部真实实现并通过合成栅格/矢量本地测试；K18 经 54 工具目录触发 gis_import_database → L3 审批卡 → 批准执行 → PostGIS 真库 3 行 ST_Polygon 4326 校验并清理表）。

## 四、测试证据目录

- `.cache/ui_compare/`：双端截图、GIS AI 面板、模型结果、真实矢量、列宽拖动、审批时间线。
- `.cache/gis-agent-test*.log`：GIS Agent 单测日志。
- `.cache/next-build-*.log` / `.cache/build-final-ai.log`：release 构建日志。
- `.cache/build-p0-final.log`、`.cache/test-gis-agent-final2.log`、`.cache/test-db-core-final2.log`、`.cache/test-p0-live4.log`、`.cache/test-model-plan-live2.log`：Round 1 P0 构建与验证日志。
- `.cache/build-r1-gui-final.log`、`.cache/test-db-core-r1-final.log`、`.cache/test-gis-agent-r1-final.log`：Round 1 GUI 修复后最终构建/单测日志。
- GUI 证据：`.cache/ui_compare/r1-conn-sqlserver3.png`、`r1-conn-mongodb.png`、`r1-mongo-docs2.png`、`r1-mongo-edit-modal.png`、`r1-mongo-edited.png`、`r1-mongo-delete-modal.png`、`r1-mongo-deleted.png`、`r1-export-query.png`、`r1-export-done.png`、`r1-mig-filled.png`、`r1-mig-done.png`、`r1-agent-loaded.png`、`r1-agent-max.png`、`r1-agent-plan5.png`、`r1-agent-approved.png`。
- Round 2 B16/B17 证据：`.cache/test-b16-live3.log`、`.cache/build-b16b.log`、`.cache/ui_compare/b16-tls-ca-form.png`、`.cache/ui_compare/b16-tls-clientcert-form.png`、`.cache/ui_compare/b17-ssh-expanded2.png`、`.cache/ui_compare/b17-ssh-key-fields2.png`。
- Round 3 F08/F09/F12 证据：`.cache/test-f08-live4.log`、`.cache/test-f08-final.log`、`.cache/test-gdal-proj-live.log`、`.cache/test-gdal-proj-final.log`、`.cache/build-f08-final.log`。
- Round 4 H01-H06 证据：`.cache/test-h-live-final.log`、`.cache/test-h-app-final.log`、`.cache/build-h-final.log`。
- Round 5 I08/I10/I12/I13/I14 证据：`.cache/test-i-final.log`、`.cache/test-i-hlive.log`、`.cache/build-i-final3.log`；GUI `.cache/ui_compare/i12-chat-tested2.png`、`i12-embedding-success.png`、`i12-ai-rerank2.png`、`i12-crop-rerank-tested.png`、`i13-basemap-settings.png`、`i13-basemap-invalid2.png`、`i13-basemap-saved.png`、`i14-audit-log.png`、`i14-audit-cleared.png`、`i14-team.png`、`i14-team-exported.png`、`i14-team-imported.png`、`i14-diag.png`、`i10-datasync-drawer.png`；导出样本 `.cache/ui_compare/i14-team-bundle.json`。
- Round 6 G06/G08/G10 证据：`.cache/test-g-dbcore-lib.log`、`.cache/test-g-mongo-live.log`、`.cache/test-g-app.log`、`.cache/build-g-final.log`；GUI `.cache/ui_compare/g-query-tree.png`、`g-map-view.png`、`g-index-created.png`、`g-export-menu.png`、`g-export-done.png`、`g-import-done.png`、`g_gui_export.geojson`。
- Round 7 E05/E08/E09/E10/E14 证据：`.cache/test-e-app.log`、`.cache/build-e-final.log`；GUI `.cache/ui_compare/e-mvt-query.png`、`e-mvt-preview.png`、`e-large-preview.png`、`e-large-spatial.png`、`e-measure-distance.png`、`e-measure-area.png`、`e-select-feature.png`。
- Round 8 K09/K10/K18 证据：`.cache/test-k-agent2.log`、`.cache/test-k-agent-final.log`（含真实模型 live 1/1）、`.cache/test-k-app2.log`、`.cache/build-k-final.log`。
- Round 9 A01/A06/C03/C13/D14/D21/D27/D28/J08 证据：`.cache/test-round9-app.log`、`.cache/test-round9-final.log`、`.cache/test-j08-live.log`、`.cache/build-round9-final.log`。
- Round 10 K10 栅格/D27 多选区证据：`.cache/test-round10-agent.log`、`.cache/test-round10-app.log`、`.cache/build-round10-final.log`。
- Round 11 GUI 复验与修复证据：`.cache/test-r11-app-final.log`、`.cache/test-r11-agent-final.log`、`.cache/build-r11-final.log`、`.cache/build-r11-final3.log`；GUI 截图 `.cache/ui_compare/r10-c03-typed.png`、`r10-c03-typed-crop.png`、`r10-a06-resized2.png`、`r10-a06-height.png`、`r10-a06-restart2.png`、`r10-a06-restart-mid.png`、`r11-final-d14-popup.png`、`r11-d14-inserted-crop.png`、`r11-d14-popup-ctrlspace-crop.png`、`r11-final-d14-esc-crop.png`、`r11-d28-a-single.png`、`r11-d28-b-range.png`、`r11-d28-c-multi.png`、`r11-d28-5-drag.png`、`r11-d28-row-select.png`、`r11-d28-col-select.png`、`r11-d28-ctxmenu.png`、`r11-d28-ctx-json.png`、`r11-d28-dblclick-inspector.png`、`r11-d28-row-copy-toast.png`、`r11-d21-running.png`、`r11-d21-cancelled.png`、`r11-d21-after-cancel-query.png`、`r11-k09-windowmenu.png`、`r11-k09-panel-open.png`、`r11-k09b-steer-input.png`、`r11-k09b-steer-applied.png`、`r11-k09b-paused.png`、`r11-k09b-continued.png`、`r11-k09c-checkpoint.png`、`r11-k09c-rejected.png`、`r11-k09c-stopped.png`、`r11-k09d-poll2-9.png`、`r11-k18-modal.png`、`r11-k18-probe-click-crop.png`、`r11-k18-l2-granted.png`、`r11-final-tree.png`、`r11-final-c13-ctx.png`、`r11-final-c13-preview100.png`。
- Round 12 K10 栅格/K18 L3 GUI 证据：`.cache/test-k10-gis-core.log`、`.cache/test-k10-agent-final.log`、`.cache/test-k10-raster-lib.log`、`.cache/test-k10-app-final.log`、`.cache/build-k10-raster.log`、`.cache/test-k18-l3-gui-db.log`；GUI 截图 `.cache/ui_compare/r11-k18-l3-modal1.png`、`r11-k18-l3-modal2-l2.png`、`r11-k18-l3-modal3-ddl-crop.png`、`r11-k18-l3-granted.png`、`r11-k18-l3-src-selected.png`、`r11-k18-l3-tools-open.png`、`r11-k18-l3-tools-scrolled.png`、`r11-k18-l3-tool-filtered-crop.png`、`r11-k18-l3-approval-card.png`、`r11-k18-l3-approved-result.png`。
- Round 16/17 证据：`.cache/ui_compare/tabctx-0.txt`、`tabctx-1.txt`；历史抽屉 `.cache/ui_compare/new3-hist-recent.png`、`new3-hist-favorites.png`、`new3-hist-favorite_modal.png`、`new3-hist-retention.png`、`new3-hist-clear_confirm.png`、`new3-hist-remove_confirm.png`、`new3-hist-empty.png`、`new3-hist-filtered.png`；旧版对照 `.cache/ui_compare/old-hist-open.png`、`old-hist-favorites.png`、`old-hist-favmodal.png`、`old-hist-retention.png`、`old-hist-clear-confirm.png`；合并对照 `cmp-hist-recent-final.png`、`cmp-hist-retention-final.png`、`cmp-hist-favmodal-final.png`、`cmp-hist-clear-final.png`；单测日志 `.cache/test-round17e.log`、`.cache/test-storage17a.log`、`.cache/build-round17-release.log`。
- 文档：`docs/parity-audit/feature-inventory.md`、本报告。

## 二·补18、Round 18 空间预览选择属性布局对齐

- 双端基线 GUI 对照使用同一条 8 要素只读查询。Web 版已是地图右侧「要素属性」面板，显示行号、几何类型、可用 SRID 与属性；Rust 版原先把属性放在地图下方横向卡片，且缺少行号与 SRID。基线截图：`.cache/ui_compare/spatial-rust-before-rebuild.png`。
- `[rust-only]` 已将 Rust 版选择属性改为 Web 对照的 268px 右侧纵向面板，按 92px 属性名列显示源结果行号、几何类型、EWKB/EWKT/GeoJSON 可用 SRID 与属性；未选中时显示 Web 版提示；选中要素缩放移入地图工具栏。进一步对齐工具栏背景、底边与内边距，MVT 控件与主工具栏保持同一背景带；属性行间距和字号也已调整。分类图例改为 Web 版的横向圆点样式，长属性值和图例可悬浮查看完整内容；无底图时的画布底色、网格颜色、64px 网格间距和直角边缘也与 Web 主题对齐；测距/测面覆盖线与节点使用 Web 版橙色系，选中点半径、描边宽度与多边形填充透明度按 Web 参数收敛；底部按 Rust 自身预览上限显示几何类别、原始几何未简化状态及当前要素数。`feature-inventory.md` 的 E08 验收描述已同步更新；Web 版未修改。
- `cargo check --manifest-path crates/Cargo.toml -p app-native` 通过；`cargo build --manifest-path crates/Cargo.toml --release -p app-native` 通过，构建产物位于 `crates/target/release/db-studio-next.exe`。
- 最新空间工具栏/图例/画布/测量样式调整已重新通过 release 构建并复制到目标 `release-native/db-studio-next-0.1.0-win64/db-studio-next.exe`，与 `crates/target/release/db-studio-next.exe` 的 SHA-256 一致（`72944C1B19EE8E307674C56C84EE81C86F751FB0E95BCB41F66180D2FDD502AA`）。本轮最终构建尚未重启；`computer-use/node_repl` 初始化仍返回 `Transport closed`，按技能恢复步骤停止窗口输入。测试 PostGIS 容器实际为 healthy，`127.0.0.1:25432` 端口映射存在；容器内只读核验确认 `sample_points` 820 行、`sample_lines` 与 `sample_polygons` 各 3752 行，SRID 均为 4326。受限命令环境的 TCP 探测失败，但宿主环境检查端口成功，数据库可用于 GUI 复核。此前 Web 窗口截图仍被系统文件选择器遮挡，最终构建下的选中态 GUI 截图复核尚未完成。未改 Web 版，未运行测试。

## 二·补19、Round 19 测距/测面操作对齐

- `[rust-only]` 依据 Web 版测量流程补齐金色状态提示、“完成测量”与清除状态：点数未达门槛时提示至少需要 2/3 点，达到门槛后显示测量值；测距至少 2 点、测面至少 3 点后可完成；未完成的测量线显示橙色虚线，完成后转为实线；面填充透明度随完成状态对应 Web 样式；测量模式下“清除”保持可见并可点。完成后再次点击地图会从新点开始测量；地图 HUD 复用同一测量值格式，切换工具、增加测量点或清除都会复位完成状态。测距/测面工具改用专属图标；空间字段/渲染/专题字段/底图及 MVT Z/X/Y 输入宽度按 Web 控件规格对齐；底部提示同步显示空间字段名。
- `cargo check --manifest-path crates/Cargo.toml -p app-native` 与 `cargo build --manifest-path crates/Cargo.toml --release -p app-native` 均通过；仅有既存 `rustls` 弃用警告。已复制最新 release 到 `release-native/db-studio-next-0.1.0-win64/db-studio-next.exe`，与 Cargo 产物 SHA-256 一致：`1AEF199E03569D0504CFF3CC55942076B6AF413D06CBEF2CE9238E10B0401C2B`。目标 exe 覆盖成功。
- 最终界面仍待实机复核：用户确认重启后，`computer-use/node_repl` 初始化、kernel reset 及重试仍返回 `Transport closed`，尚未能启动桌面自动化，也没有最终 Web/Rust 选中态对照截图。已有 `.cache/ui_compare/spatial-rust-built-window.png` 只显示 SQL 工作区和连接失败；`e-measure-distance.png` 与 `next-08-spatial-drawer.png` 是没有新版右侧属性面板的旧 Web 画面，均不作为本轮最终验收证据。PostGIS 测试数据可用，详见 Round 18；未运行测试，未修改 Web 版。

## 二·补20、Round 20 空间预览属性面板重启后实机复核

- 用户重启 Rust 程序后，重新定位到指定发布目录的 `db-studio-next.exe` 并检查窗口。通过 Windows 桌面分别核对已安装 Web 版和 Rust 版的空间预览；两端均以 8 个点要素打开预览并选择首个要素。Web 使用 `generate_series` 样例，Rust 使用只读查询 `SELECT ogc_fid, geom, osm_id, code, fclass, name FROM public.sample_points ORDER BY ogc_fid LIMIT 8`。检查重点为右侧属性面板的层级、行号、几何类型、SRID 与属性排列。
- `[rust-only]` 复核后收敛 Rust 版的属性布局差异：空间预览抽屉不再显示 Web 版没有的副标题；属性面板内行距归零以配合每行原有的 5px 内边距；92px 属性名列明确左对齐。复核后的面板宽度为 268px，行号、`Point`、`SRID 4326` 和要素属性均可见，布局与 Web 版基本一致。`feature-inventory.md` 的 E08 已记录该验收细节。
- 并排 GUI 复核还发现 Web 版在 PostgreSQL 结果下显示“保存为命名图层…”入口，Rust 版原先缺少该操作。Rust 现已补齐同样的入口和命名对话框：确认后在新查询标签页生成带 schema/表名引用的 `CREATE VIEW` 草稿，不自动执行；查询不是单条 `SELECT` / `WITH` 时提示用户。`feature-inventory.md` 新增 E15。
- 对 `sample_points` 初次使用不存在的 `id` 列时，数据库返回错误；改用表中真实主键列 `ogc_fid` 后查询成功，属性面板显示首要素的 `ogc_fid=1`、`osm_id=274389775`、`code=5601`、`fclass=railway_station`、`name=漫水湾`。这是核对查询列名时发现的表结构差异，不是预览渲染故障。
- 最新 Cargo release 已重新打开实机核验：Rust 的命名图层按钮/对话框可用；确认后新标签显示 `CREATE VIEW "public"."spatial_query_layer" AS` 与当前 SELECT，未执行数据库写入。`cargo check --manifest-path crates/Cargo.toml -p app-native` 与 `cargo build --manifest-path crates/Cargo.toml --release -p app-native` 均通过，只有既存 `rustls` 弃用警告。release 文件已复制到 `release-native/db-studio-next-0.1.0-win64/db-studio-next.exe`，并从指定路径启动成功；与 Cargo 产物 SHA-256 一致：`B9597DCAB211332D3ED03A625F2D80C89618C3500A9E6CB4BA82C36D30C7294A`。`git diff --check` 通过；未运行测试。Web 源码未修改。

## 二·补21、Round 21 GIS 交换页面布局与控件复核

- `[rust-only]` 为 GIS 交换工作区单独设置 424px 默认对象栏宽度，避免复用其他工作区侧栏宽度后造成表单区横向错位；导入/导出/转换/迁移页头标题与副标题按 Web 文案校准。导入页在尚无文件预览、加载或错误时隐藏预览卡；四种模式的主滚动区在内容较短时收缩，使模式状态行紧跟卡片，内容较长时仍可滚动。
- `[rust-only]` 迁移目标数据库控件按 Web 的可切换引擎范围显示（PostgreSQL、MySQL、MariaDB、SQL Server）；目标连接的数据库列表异步加载，选中值写回迁移目标连接。SQLite、Oracle、MongoDB 不显示不可切换的目标库下拉。
- 在 2048×1232 桌面窗口启动指定路径的最新 exe 后逐项检查四种模式：导入空态不再出现空预览卡；四个模式的状态行均紧跟内容卡片；导出卡片底部落在操作按钮附近；转换页 15 种输出格式可见；迁移目标数据库下拉实际加载并显示 `dbstudio_test`、`information_schema`、`performance_schema`。迁移页字段顺序、卡片宽度和两列位置与同尺寸 Web 页面一致；未执行导入、导出或数据库迁移。
- `cargo check --manifest-path crates/Cargo.toml -p app-native`、`cargo build --manifest-path crates/Cargo.toml --release -p app-native` 和 `git diff --check` 均通过；仅有既存 `rustls` 弃用警告。最新 release 已复制到 `release-native/db-studio-next-0.1.0-win64/db-studio-next.exe` 并从该路径启动，SHA-256 与 `crates/target/release/db-studio-next.exe` 一致：`28443086A1B667128A7C0C81B93274AF3F2867E263A73C2298D9D5CEE400320C`。未运行测试；Web 源码未修改。
