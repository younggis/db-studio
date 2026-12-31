# DB Studio 用户反馈回归测试用例集

本用例集汇总 Codex、Antigravity、OpenCode 三个智能体历史会话中人类用户报告的真实缺陷、失败、回归与错误结果，覆盖 2026-11-23 ~ 2026-12-30。对三份原始清单（Codex 17 条、Antigravity 44 条、OpenCode 34 条，共 95 条）按根因与症状跨智能体语义去重，合并为 **70 条**唯一回归用例，其中 **49 条**标记为「曾修复后再次反馈/再现」。去重时保留每一条的来源智能体、合并后反馈次数、日期范围、每端最多 3 个代表会话 ID 与复发证据；仅保留可定位的缺陷反馈，剔除功能新增需求、授权确认、泛化排查请求及外部工具问题（Clash/Tailscale/Antigravity 登录等）；OpenCode 第 34 条仅附截图且正文为「有报错」、无同轮上下文可定位，予以省略，Codex 第 15 条虽同为截图反馈但同轮上下文可定位根因而保留，具体截图类模糊反馈亦已并入相关用例。双端范围说明：影响范围 `[web]` 为 Electron/Tauri + React 桌面版（含 Win2012 `legacy` 通道），`[rust]` 为 `crates/app-native` 纯 Rust 原生版，`[web+rust]` 为双端共有或共享层问题，`[shared]` 为 `crates/gis-core` 等共享内核，`[unknown]` 为用户要求双端排查但尚未定位归属；业务语义与数据格式两端对齐，性能阈值按端配置（web 保守预览上限、rust 更高上限），预览截断/采样均须显式提示。

## 汇总表

| 用例ID | 分类 | 问题标题 | 影响范围 | 是否再现 | 来源智能体 | 自动化覆盖 |
| --- | --- | --- | --- | --- | --- | --- |
| UF-001 | SQL 执行与结果预览 | SQL 编辑器无法只执行选中语句，点击「执行查询」或右键后选中态消失 | [web+rust] | 是 | Codex、Antigravity | 部分覆盖，交互待补 |
| UF-002 | SQL 执行与结果预览 | SQL 编辑器鼠标光标不可见或异常放大模糊 | [web+rust] | 是 | Antigravity、OpenCode | `apps/desktop/src/parity-coverage.test.ts` |
| UF-003 | SQL 执行与结果预览 | SQL 编辑器文本选择与编辑缺陷：选中错行、双击选词带入尾空格、撤销/重做失效 | [web] | 是 | Antigravity | 待补自动化用例 |
| UF-004 | SQL 执行与结果预览 | SQL 编辑器切换表/窗口时顶部数据库连接不联动，且只能打开一个编辑器 | [web+rust] | 是 | OpenCode | 待补自动化用例 |
| UF-005 | SQL 执行与结果预览 | SQL 执行报前端 undefined 与 IPC 参数校验错误 | [web] | 否 | Antigravity | `packages/shared/src/ipc-contracts.test.ts` |
| UF-006 | SQL 执行与结果预览 | 同一 SQL 查询结果与 pgAdmin/Navicat 不一致（数据错误、sum 聚合错误、时间字段偏移 8 小时） | [web+rust] | 是 | Antigravity | 部分覆盖，待补多库对拍 |
| UF-007 | SQL 执行与结果预览 | 查询结果表格布局与复制/列宽/多列选择缺陷（含字段多时无横向滚动条） | [web+rust] | 是 | Antigravity、OpenCode | 待补自动化用例 |
| UF-008 | SQL 执行与结果预览 | 文本导出不支持自定义分隔符，提示与实际行为不符 | [web+rust] | 是 | Antigravity | `packages/shared/src/result-formatters.test.ts` |
| UF-009 | SQL 执行与结果预览 | 多数据库引擎驱动与查询缺陷（Oracle ORA-00900、Instant Client、DuckDB CLI、Trino、ES、达梦8） | [web+rust] | 是 | Antigravity、OpenCode | `test:integration:all` 相关脚本 |
| UF-010 | 对象浏览器与连接管理 | 对象浏览器只能展开第一个数据库，其余数据库无法展开 | [web] | 是 | Codex | 待补自动化用例 |
| UF-011 | 对象浏览器与连接管理 | 对象浏览器加载卡住/连接切换不刷新/大库表搜索不到且选不到目标表 | [web+rust] | 是 | Codex、Antigravity、OpenCode | `packages/database/src/table-listing-limits.test.ts` 等 |
| UF-012 | 对象浏览器与连接管理 | 对象浏览器节点缺失：看不到函数与视图（Web 端展开数据库仅剩 table） | [web+rust] | 是 | Codex、Antigravity | `apps/desktop/src/DatabaseObjectTree.partition.test.ts` |
| UF-013 | 对象浏览器与连接管理 | 对象浏览器刷新按钮失效、右键菜单偶发不出现/很慢或无二级菜单 | [web] | 是 | Antigravity、OpenCode | 待补自动化用例 |
| UF-014 | 对象浏览器与连接管理 | GIS 交换页状态下右键「查询前 100 行」错误刷新对象浏览器 | [web] | 否 | OpenCode | 待补自动化用例 |
| UF-015 | 对象浏览器与连接管理 | 双端数据库连接/模型配置读取路径不一致，新打包 Web 版丢失全部连接 | [web+rust] | 是 | Antigravity | `apps/cli/src/connections.test.ts` |
| UF-016 | 对象浏览器与连接管理 | Rust 版启动报错：连接配置读取失败被误判为旧加密文件损坏 | [rust] | 否 | Codex | 待补自动化用例 |
| UF-017 | 对象浏览器与连接管理 | 合法 MongoDB 副本集 URI 被误判无效，连接失败诊断信息不清 | [web+rust] | 否 | Antigravity | `packages/database/src/mongodb.test.ts` |
| UF-018 | 对象浏览器与连接管理 | 多数据库版本兼容支持存疑（Oracle、SQL Server 不同版本） | [rust] | 是 | Codex | `crates/db-core/tests/commercial_parity_live.rs` |
| UF-019 | 对象浏览器与连接管理 | 查询历史与收藏的最近查询列表无法滚动 | [web] | 否 | OpenCode | `packages/shared/src/query-history.test.ts` |
| UF-020 | GIS 数据交换与编码 | MapInfo TAB/GPKG 矢量数据中文属性乱码，缺少自动修复与手动切换编码 | [web+rust] | 是 | Antigravity、OpenCode | `test:integration:gis-encoding` 等 |
| UF-021 | GIS 数据交换与编码 | MapInfo TAB 四文件组合加载无数据，只能选文件夹不能选 .tab 主文件 / Rust 版 GIS 交换选择文件无反应 | [web+rust] | 是 | Codex、OpenCode | `test:integration:local-gis-roundtrip` |
| UF-022 | GIS 数据交换与编码 | GIS 交换页源 CRS 文本超长溢出屏幕、文字标签换行严重 | [web] | 是 | OpenCode | 待补自动化用例 |
| UF-023 | GIS 数据交换与编码 | 添加矢量文件后地图预览区持续变宽不会停止 | [web] | 否 | OpenCode | 待补自动化用例 |
| UF-024 | GIS 数据交换与编码 | GIS 交换大文件导入/空间预览缺少加载状态、失败原因不明、提示一闪而过 | [web+rust] | 是 | Antigravity | 待补自动化用例 |
| UF-025 | 空间预览与渲染 | 查询结果与空间预览采样/简化/行数上限导致原始数据展示不完整 | [web+rust] | 是 | Codex、Antigravity | `apps/desktop/src/spatial-preview-sampling.test.ts` |
| UF-026 | 空间预览与渲染 | 地图滚轮缩放失效，变成滚动整个页面 | [web+rust] | 是 | Antigravity、OpenCode | 待补自动化用例 |
| UF-027 | 空间预览与渲染 | SQL Server 空间字段（shape）查询直接报错并显示「查询已取消」 | [unknown] | 是 | Antigravity | `test:integration:sqlserver-gis-export` 等 |
| UF-028 | 空间预览与渲染 | SQL Server 4326 空间预览仅定位在坐标原点、只打一个点 | [unknown] | 是 | Antigravity | `test:integration:sqlserver` |
| UF-029 | 空间预览与渲染 | 大矢量/矢量切片（约 9 MB）查询结果不显示、无空间预览且坐标系报错 | [unknown] | 是 | Antigravity | `test:integration:postgis-mvt`、`packages/shared/src/mvt.test.ts` |
| UF-030 | 空间预览与渲染 | 复杂 CTE（ST_Segmentize/ST_DumpPoints/ST_Buffer）结果含 buffered_geom 却提示「没有可渲染的空间几何」 | [web] | 否 | Antigravity | `packages/shared/src/spatial-preview.test.ts` |
| UF-031 | 空间预览与渲染 | 空间预览面要素顶点顺序渲染错乱且首次展开缓慢 | [rust] | 是 | Antigravity | `crates/gis-core/tests/gdal_proj_live.rs` |
| UF-032 | 空间预览与渲染 | 空间预览面图层点击面内部看不到详情，只有点边框才行 | [web] | 否 | OpenCode | 待补自动化用例 |
| UF-033 | 空间预览与渲染 | 空间预览测量单位与面积绘制错误（经纬度未换算、非球面距离、面无法闭合） | [web] | 否 | Antigravity | `apps/desktop/src/geodesic-measure.test.ts` |
| UF-034 | 空间预览与渲染 | 空间预览中框选与地图要素显示为黑色 | [web] | 否 | Antigravity | 待补自动化用例 |
| UF-035 | 空间预览与渲染 | 高清出图/图层渲染类型与样式错误（面误判为点、分类着色与图例失效、射线、曲线无填充、标注不生效） | [web+rust] | 是 | Antigravity | `crates/map-export/tests/map_print_acceptance.rs` |
| UF-036 | 空间预览与渲染 | GIS 交换导入导出/加载大矢量导致白屏、崩溃与服务进程退出 | [web+rust] | 是 | Antigravity、OpenCode | 待补自动化用例 |
| UF-037 | 空间预览与渲染 | 关闭抽屉/弹窗后出现空白页且无法返回 | [web] | 是 | OpenCode | 待补自动化用例 |
| UF-038 | GIS AI 助手与 Spatial Harness | Spatial Harness 任务执行不可靠：无进度/思考过程、坐标系不自动转换、筛选不出结果、遇错中断、图层重复生成 | [web+rust] | 是 | Antigravity | `packages/gis-agent/src/harness.test.ts` |
| UF-039 | GIS AI 助手与 Spatial Harness | GIS AI 处理 TAB 时 ogr2ogr 报 fid 唯一约束冲突导致步骤失败、无结果文件或要素缺失 | [web] | 是 | OpenCode | `test:integration:gis-encoding`、`packages/gis/src/mojibake.test.ts` |
| UF-040 | GIS AI 助手与 Spatial Harness | GIS AI 助手图层状态串扰、临时/结果图层未进入图层叠加预览列表且无法预览导出 | [web+rust] | 是 | Antigravity、OpenCode | `packages/gis-agent-ui/src/gis-agent-state.test.ts` |
| UF-041 | GIS AI 助手与 Spatial Harness | GIS AI 助手默认误报 GDAL 不可用、流程时间线过长需滚到顶部确认、报错后看不到原始问题 | [web] | 否 | OpenCode | 待补自动化用例 |
| UF-042 | GIS AI 助手与 Spatial Harness | 独立 Spatial Harness 程序点击打不开 | [web+rust] | 是 | Antigravity | `crates/spatial-harness-standalone/tests/cli.rs` |
| UF-043 | AI SQL 助手与模型配置 | AI 模型配置与连接失败（内网 SDK 通但界面失败、已配置提示未配置、base URL 未覆盖） | [web+rust] | 是 | Antigravity | `test:integration:ai-provider`、`packages/ai/src/assistant.test.ts` |
| UF-044 | AI SQL 助手与模型配置 | AI 生成 SQL 报「未能从所选 Schema 范围找到相关表」、模型连续返回无效结构（warnings 格式无效） | [web] | 是 | OpenCode | `packages/ai/src/schema-tools.test.ts`、`test:integration:ai-sql-repair` |
| UF-045 | AI SQL 助手与模型配置 | AI 助手配置入口缺失、生成 SQL 按钮变灰不可用、历史记录清空、弹窗高度/遮挡异常 | [web+rust] | 是 | Antigravity、OpenCode | 待补自动化用例 |
| UF-046 | UI 布局与视觉对齐 | Web 版整体界面风格不统一、像 Demo，配色图标布局多轮验收不通过 | [web] | 是 | Codex | 待补自动化用例 |
| UF-047 | UI 布局与视觉对齐 | 图标与文字未对齐、垂直居中反复修不好（含表列表方块图标与边距过大） | [web+rust] | 是 | Codex、OpenCode | 待补自动化用例 |
| UF-048 | UI 布局与视觉对齐 | 左侧「连接管理 / 对象浏览器」布局反复错乱（并排、重复图标、上下关系错误） | [web] | 是 | OpenCode | 待补自动化用例 |
| UF-049 | UI 布局与视觉对齐 | 右侧抽屉/弹窗顶到最上方被最小化与关闭按钮遮挡 | [web] | 否 | Codex | 待补自动化用例 |
| UF-050 | UI 布局与视觉对齐 | 标题栏两行冗余，DB Studio 标题与图标重复 | [web] | 否 | Codex | 待补自动化用例 |
| UF-051 | UI 布局与视觉对齐 | 高清出图/图层编辑界面布局缺陷（滚动条遮挡按钮、进度条不可见、最大化仅长条、控件不对齐） | [web+rust] | 是 | Antigravity | 待补自动化用例 |
| UF-052 | UI 布局与视觉对齐 | 工具窗口层级/遮挡与启动时 CMD 黑屏（含 Rust 免安装版额外控制台窗口） | [web+rust] | 是 | Antigravity、Codex | 待补自动化用例 |
| UF-053 | UI 布局与视觉对齐 | 双端菜单、入口与功能项不一致（更多菜单、顶部菜单栏、GIS 交换 AI 助手多余出现、Tab header 高度不一致、按钮不可拖动/缺最大化） | [web+rust] | 是 | Antigravity、OpenCode | `packages/shared/src/parity.test.ts` |
| UF-054 | UI 布局与视觉对齐 | 本地文件选择对话框不记住上次打开目录 | [web] | 否 | OpenCode | 待补自动化用例 |
| UF-055 | Rust 原生版对齐与稳定性 | Rust 原生版与 Web 版 1:1 视觉/控件对齐失败（字体模糊、颜色边框、图标、下拉框、复选框、弹窗、窗口无法最大化、hover 按钮闪烁） | [web+rust] | 是 | Antigravity、OpenCode | `packages/shared/src/parity.test.ts` |
| UF-056 | Rust 原生版对齐与稳定性 | Rust 版空间预览属性框布局不合理、导入矢量标签页高度太矮 | [rust] | 是 | Codex | 待补自动化用例 |
| UF-057 | 构建打包与平台兼容 | Windows Server 2012 R2（legacy 通道）安装/启动失败、WebView2 与 Node 18 兼容报错 | [web] | 是 | Codex、Antigravity、OpenCode | `pnpm run check:win2012`、`apps/desktop/src/perf-optimizations.test.ts` |
| UF-058 | 构建打包与平台兼容 | Win2012 legacy 版空间字段显示「大字段」、下拉框错位/不展示、右键 Web 菜单、查询历史为空 | [web] | 否 | Antigravity | 待补自动化用例 |
| UF-059 | 构建打包与平台兼容 | 打包失败与打包耗时过长（os error 1224、bat 脚本报错、10~15 分钟） | [web+rust] | 是 | Antigravity | 待补自动化用例 |
| UF-060 | 构建打包与平台兼容 | build_legacy_package.bat 不再生成安装包到 release-tauri\legacy | [web] | 否 | Codex | 待补自动化用例 |
| UF-061 | 构建打包与平台兼容 | 桌面开发模式启动报错 ERR_PNPM_RECURSIVE_RUN_FIRST_FAIL | [web] | 否 | Codex | 待补自动化用例 |
| UF-062 | 构建打包与平台兼容 | 子会话导致 apps/desktop/src 与 apps/desktop/electron 源码目录被删除 | [web] | 否 | OpenCode | 待补自动化用例（仓库安全规范） |
| UF-063 | 性能与稳定性 | 界面卡死、点击与鼠标悬停均无任何响应（含模型设置→测试连接后） | [web+rust] | 是 | Antigravity | 待补自动化用例 |
| UF-064 | 性能与稳定性 | 前端交互性能卡顿（Citus 多表 SQL 补全输入卡顿、工具栏 hover 无响应、Win2012 tab 切换卡顿） | [web] | 是 | Antigravity | `apps/desktop/src/sql-completion.test.ts` |
| UF-065 | 性能与稳定性 | tab 切换状态重置、执行过程无计时、连接列表无滚动条与结果渲染慢 | [web] | 是 | Antigravity | `apps/desktop/src/perf-optimizations.test.ts` |
| UF-066 | 网络诊断与远程运维 | 远程 SSH/SFTP/FTP 连接失败、窗口切后台错位与文件列表 UI 异常 | [web+rust] | 是 | Antigravity | `apps/desktop/src/remote/remote-store.test.ts`、`crates/netdiag/tests/integration_netdiag.rs` |
| UF-067 | 网络诊断与远程运维 | 网络诊断功能迁移不全，接口调试等能力缺失 | [web+rust] | 否 | Antigravity | `crates/netdiag/tests/integration_netdiag.rs` |
| UF-068 | 网络诊断与远程运维 | MVT 大瓦片经 Nginx 转发后被截断 | [web] | 否 | Antigravity | `test:integration:postgis-mvt` |
| UF-069 | 其他 | 测试覆盖不足、缺少真实数据库验收、测试报告存在 pending/fail 与门禁未通过 | [web+rust] | 是 | OpenCode | `pnpm run test`、`pnpm run test:regression-catalog` |
| UF-070 | 对象浏览器与连接管理 | 对象浏览器「导入数据」误跳 GIS 导入矢量数据，应为 CSV/Excel/JSON 导入关系表并支持指定文件编码与自定义分隔符、继承右键节点 Schema | [web+rust] | 是 | 用户直接反馈（2026-12-31） | `apps/desktop/src/parity-coverage.test.ts`、`crates/app-native/src/table_file_import.rs`、`test:integration:*` 全量门禁 |

## SQL 执行与结果预览

### UF-001 SQL 编辑器无法只执行选中语句，点击「执行查询」或右键后选中态消失
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：Codex、Antigravity；反馈 3 次；2026-12-01 ~ 2026-12-23；会话 `01a21816-dee8-7491-81f6-b03e2f4d35d2`、`2a28782e-88e8-4277-9de2-4c54c513fb5b`；是否再现：是（Codex 同日修复后约 7 分钟再次反馈「点击执行查询，选中效果失效了」；Antigravity 12-23 在 Rust 版复现并要求排查 Web 版）
- **复现步骤**：1) 在同一 SQL 编辑器中编写多条 SQL 语句；2) 鼠标选中其中一条 SQL；3) 点击「执行查询」，或在 Rust 版选中后点击鼠标右键；4) 观察选中高亮与最终执行的语句。
- **预期结果**：仅执行被选中的那一条 SQL，执行前选中范围保持不变；右键菜单提供「执行选中 SQL」且不清除选区；Web 与 Rust 两端行为一致。
- **自动化覆盖**：`apps/desktop/src/sql-statements.test.ts`（"splits multiple simple statements separated by semicolons"）覆盖语句切分；待补自动化用例（选中态与右键/按钮交互需桌面 UI 测试，原因：当前单元测试未覆盖编辑器选区生命周期）。
- **用户原话**：「有一个明显的错误，就是在同一个SQL编辑器里面编写了多个 SQL 代码，但是我只想执行选中的这一个，目前是没法实现的，请完善。」

### UF-002 SQL 编辑器鼠标光标不可见或异常放大模糊
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 4 次；2026-12-02 ~ 2026-12-27；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`、`ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：是（12-08 曾修复，12-27 反馈「现在又出现了一个之前解决过的 bug」，且修复后光标变大模糊）
- **复现步骤**：1) 打开 SQL 编辑器并在编辑区移动鼠标；2) 观察 I-beam 光标是否可见与清晰；3) 聚焦编辑器观察光标图标样式。
- **预期结果**：鼠标移入 SQL 编辑器后光标始终可见、尺寸与清晰度与系统/旧版一致；聚焦图标无异常加粗或模糊。
- **自动化覆盖**：`apps/desktop/src/parity-coverage.test.ts`（断言 `.wb-sql-input` / `.wb-sql-editor` 使用带白描边的高对比 I-beam 自定义光标且无 `cursor: none`、移除 45ms 复位计时器；Rust 端 `text_cursor.rs` 通过 WndProc 子类在 SQL 编辑区安装带白描边的 I-beam，其余区域保持标准光标）。

### UF-003 SQL 编辑器文本选择与编辑缺陷：选中错行、双击选词带入尾空格、撤销/重做失效
- **分类**：SQL 执行与结果预览
- **影响范围**：[web]
- **来源**：Antigravity；反馈 3 次；2026-12-10 ~ 2026-12-17；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：是（选中高亮与显示行错位在后续反馈中重复出现）
- **复现步骤**：1) 在 SQL 编辑器底部编辑多行 SQL，用鼠标选中某行或某单词，观察高亮是否与显示行对齐；2) 双击某个单词，观察是否连带选中尾部空格，随后粘贴替换；3) 连续撤销多步后继续撤销，再按 Ctrl+Y 重做。
- **预期结果**：选区与显示行逐字符对齐，编辑位置准确；双击仅选中单词本身不含尾随空格；撤销可回退至编辑历史起点，Ctrl+Y 重做可逐步前进。
- **自动化覆盖**：待补自动化用例（原因：涉及编辑器鼠标选区、双击分词与撤销栈的浏览器交互行为）。

### UF-004 SQL 编辑器切换表/窗口时顶部数据库连接不联动，且只能打开一个编辑器
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：OpenCode；反馈 3 次；2026-11-27 ~ 2026-12-21；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`、`ses_d6e1f611dffe4kJ5P0BO1fkJ9M`；是否再现：是（11-27 同会话连续追问交互不合理，12-21 Rust 版再次以「大bug」报告）
- **复现步骤**：1) 在 Rust 原生版打开第一个 SQL 编辑器选 PostgreSQL、第二个选 MySQL；2) 在编辑器内切换表或切换编辑器；3) 观察顶部数据库连接下拉框；4) 在 Web 版尝试新增第二个 SQL 编辑器窗口并切换对象浏览器中的表。
- **预期结果**：切换表或编辑器时顶部数据库连接自动同步为当前编辑器/表所属连接；支持按需打开多个 SQL 编辑器且无需反复重选数据库与表，Web 与 Rust 行为一致。
- **自动化覆盖**：待补自动化用例（原因：需桌面多编辑器窗口与连接状态联动的 UI 测试）。

### UF-005 SQL 执行报前端 undefined 与 IPC 参数校验错误
- **分类**：SQL 执行与结果预览
- **影响范围**：[web]
- **来源**：Antigravity；反馈 2 次；2026-12-11 ~ 2026-12-11；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：否（同日两条不同错误，均属前后端契约不同步）
- **复现步骤**：1) 在 Web 版执行 SQL 查询；2) 观察前端是否出现 `Cannot read properties of undefined (reading 'length')`；3) 以含 `preview` / `deferLargeCells` 的参数执行 `database:query`，观察 IPC 校验错误。
- **预期结果**：查询执行不抛出前端 undefined 异常；前端发送的 `database:query` 参数严格符合 IPC schema，未知字段不被拒收或已从调用方移除，查询结果正常返回。
- **自动化覆盖**：`packages/shared/src/ipc-contracts.test.ts`（"defines a schema for every high-risk channel"、"rejects invalid identifiers, engines and unknown fields with structured issues"）；`test:integration:adapter-contract`。

### UF-006 同一 SQL 查询结果与 pgAdmin/Navicat 不一致（数据错误、sum 聚合错误、时间字段偏移 8 小时）
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 3 次；2026-12-11 ~ 2026-12-21；会话 `3f61c26d-36e7-444c-bb56-5e6b9a491b92`、`35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：是（12-11 Web 版与 12-21 Rust 迁移版均出现同类数据不一致）
- **复现步骤**：1) 在 pgAdmin/Navicat 与 DB Studio 中对同一 PostgreSQL 库执行同一条含 `sum` 聚合或时间条件的 SQL（如 `time='2026-11-07 00:00:00'`）；2) 对比两侧返回的聚合值与时间字段值/格式。
- **预期结果**：聚合值、行数与每行字段值与 pgAdmin/Navicat 一致；时间字段按数据库会话时区正确呈现，不得出现 8 小时偏移或擅自改为 `Z` 结尾的 UTC 字符串。
- **自动化覆盖**：部分覆盖：`test:integration:sqlite-data`、`test:integration:sql`；待补自动化用例（原因：需真实 PostgreSQL 与 pgAdmin/Navicat 结果对拍的时间/聚合专项用例）。

### UF-007 查询结果表格布局与复制/列宽/多列选择缺陷（含字段多时无横向滚动条）
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 7 次；2026-12-07 ~ 2026-12-27；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`、`03e9dff6-1add-49ca-84eb-71d0b0010097`、`ses_d6e1f611dffe4kJ5P0BO1fkJ9M`；是否再现：是（Rust 版多列复制能力回归缺失，同日/跨端多次反馈）
- **复现步骤**：1) 执行返回多列、宽字段的查询，观察结果区滚动条、双滚动条与整页滚动；2) 鼠标拖动列宽分隔线（包括列超出一屏或左半在屏外时）；3) 单元格右键弹出菜单并尝试复制，按住 Shift/Ctrl 选择多列或表头复制；4) 在 Rust 原生版重复多列选择复制。
- **预期结果**：结果区仅有必要的横向/纵向滚动条，无双滚动条与整页滚动；列宽可拖动；右键菜单功能生效；Web 与 Rust 均支持 Shift/Ctrl 多列、整列与表头复制，展示样式不过度花哨。
- **自动化覆盖**：待补自动化用例（原因：列宽拖动、多列选择与右键菜单需桌面/浏览器 UI 交互测试）。

### UF-008 文本导出不支持自定义分隔符，提示与实际行为不符
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 2 次；2026-12-07 ~ 2026-12-27；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`；是否再现：是（12-27 Web 端提示可定义分隔符但点击后直接弹保存框，行为与提示不符）
- **复现步骤**：1) 执行含 WKT 字段（含英文逗号）的查询；2) 将结果/文本导出为文件，查看界面关于「可定义分隔符」的提示；3) 点击导出并观察是否出现分隔符设置入口；4) 检查导出文件是否因 WKT 逗号错列。
- **预期结果**：导出前提供分隔符设置入口（逗号、制表符、自定义字符），提示与实际流程一致；按所选分隔符正确转义/引用含逗号字段，导出列不错位。
- **自动化覆盖**：`packages/shared/src/result-formatters.test.ts`（"supports custom delimiter"、"formats with tab delimiter"、"escapes commas in values"）；待补自动化用例（原因：GUI 导出入口与提示文案一致性需 UI 测试）。

### UF-009 多数据库引擎驱动与查询缺陷（Oracle ORA-00900、Instant Client、DuckDB CLI、Trino、ES、达梦8）
- **分类**：SQL 执行与结果预览
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 7 次；2026-11-23 ~ 2026-12-24；会话 `c8514323-d639-4829-852d-5c96c4b69ff3`、`fc81738b-8299-4c91-b419-53ec0a435b56`、`57103149-093b-4e92-a5d8-613713fa12f5`、`ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：是（12-19 ~ 12-24 多引擎连续报错）
- **复现步骤**：1) 分别连接 Oracle、DuckDB、达梦 8、Trino、Elasticsearch 并列举表/执行查询；2) Oracle 执行生成的 SQL，观察是否报 `ORA-00900: invalid SQL statement`；3) Rust 版列举 Oracle 表，观察是否报 `Oracle table listing requires ODPI-C / Oracle Instant Client DLL`；4) DuckDB 连接观察是否报「未找到 DuckDB CLI ('duckdb')」；5) Trino 查询 `tpch` schema 与 Elasticsearch `_sql` 查询观察报错。
- **预期结果**：安装包自带所需驱动/运行库，不要求用户额外安装 DuckDB CLI 或 Oracle Instant Client；各引擎生成的 SQL 语法合法可执行；达梦 8 可连通；Trino/ES 正常返回查询结果或给出准确错误原因。
- **自动化覆盖**：`test:integration:oracle`、`test:integration:oracle-table-listing`、`test:integration:sql`；`packages/database/src/duckdb.test.ts`、`packages/database/src/live-new-engines.test.ts`；`crates/db-core/tests/commercial_parity_live.rs`；`crates/db-core/tests/live_new_engines.rs`。

## 对象浏览器与连接管理

### UF-010 对象浏览器只能展开第一个数据库，其余数据库无法展开
- **分类**：对象浏览器与连接管理
- **影响范围**：[web]
- **来源**：Codex；反馈 2 次；2026-12-02 ~ 2026-12-02；会话 `01a236be-f8f4-7691-b2dc-627a349cf91d`；是否再现：是（同日修复后再次发截图反馈「还是只能展开第一个。我的要求是每一个都可以展开。」）
- **复现步骤**：1) 建立本地 PostgreSQL 连接，该实例下存在多个数据库；2) 在对象浏览器中依次展开第一个与第二个数据库；3) 观察第一个以外的数据库节点能否独立展开。
- **预期结果**：每个数据库节点均可独立展开并显示各自的 schema、表、视图与函数，无需把目标数据库排到第一位。
- **自动化覆盖**：待补自动化用例（原因：对象浏览器多数据库树展开需桌面 UI 测试）。

### UF-011 对象浏览器加载卡住/连接切换不刷新/大库表搜索不到且选不到目标表
- **分类**：对象浏览器与连接管理
- **影响范围**：[web+rust]
- **来源**：Codex、Antigravity、OpenCode；反馈 22 次（Antigravity 16 + Codex 4 + OpenCode 2，含 Rust 连接与对象浏览器加载慢/卡死、分区表全量加载隐患、本地 PG 看不到表、本地连接不刷新）；2026-11-25 ~ 2026-12-30；会话 `01a24525-8897-7650-acae-40a79c6e11b6`、`01a24bff-2083-7ed2-ba46-16fa3f77aa33`、`c8514323-d639-4829-852d-5c96c4b69ff3`、`35632562-59a0-4386-b376-aee8b73c48ae`、`fc81738b-8299-4c91-b419-53ec0a435b56`、`ses_dcb912856ffeNxD9LkdIOEyUDy`、`ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：是（12-05/12-06 跨日重复「卡死了」，12-07 ~ 12-30 多会话持续复现加载卡住与检索不到）
- **复现步骤**：1) 在分区表很多的 PostgreSQL 集群（如 gp_27、pg_140）建立新连接，观察对象浏览器与数据库下拉列表是否更新；2) 切换连接（如新建后或切到另一实例），观察是否仍显示上一个库的 schema 与表；3) 在对象浏览器及 GIS 交换选表面板检索 `t_gis_building`，观察能否检索并选中；4) 等待对象浏览器「正在加载对象」及表 Fields 展开转圈；5) 在 Rust 版连接数据库并加载对象浏览器，观察加载耗时与是否卡死。
- **预期结果**：新建连接后对象浏览器与数据库下拉列表即时刷新，切换连接后元数据同步切换；大库分区表采用折叠/分页/延迟加载且允许按名称检索与选择任意表，不得仅限制显示数量而禁止检索；对象浏览器与 Fields 在合理时间内加载完成，不长期卡在「正在加载对象」或卡死；Rust 版连接与加载性能不低于 Web 版。
- **自动化覆盖**：`packages/database/src/table-listing-limits.test.ts`（"bounds an unspecified limit to the default ceiling"）；`test:integration:postgres-partition-listing`；`apps/desktop/src/DatabaseObjectTree.partition.test.ts`（"folds partition children under their parent table"）；`crates/db-core/tests/live_docker.rs`；待补自动化用例（原因：长耗时卡住与 UI 检索选择需桌面端到端测试）。

### UF-012 对象浏览器节点缺失：看不到函数与视图（Web 端展开数据库仅剩 table）
- **分类**：对象浏览器与连接管理
- **影响范围**：[web+rust]
- **来源**：Codex、Antigravity；反馈 2 次（Antigravity A13 中 view/function 回归分项）；2026-12-01 ~ 2026-12-27；会话 `01a21816-dee8-7491-81f6-b03e2f4d35d2`、`9819b23d-c7e6-42a5-95dd-d393cef82074`、`daa081e9-5af1-4624-9ee3-3b7bf71f7e0e`；是否再现：是（此前已实现，Web 端回归丢失，Rust 版仍完整）
- **复现步骤**：1) 在 Web 版连接 PostgreSQL 并展开某数据库/schema；2) 查看是否同时有 `table`、`view`、`function` 节点；3) 与 Rust 版同一连接展开结果对比。
- **预期结果**：Web 与 Rust 两端对象浏览器均展示表、视图与函数节点，且函数展示不回退；参照 Navicat 的元数据覆盖。
- **自动化覆盖**：`apps/desktop/src/DatabaseObjectTree.partition.test.ts`（"shows schema functions under a collapsible Functions group"）；`packages/database/src/adapter.test.ts`。

### UF-013 对象浏览器刷新按钮失效、右键菜单偶发不出现/很慢或无二级菜单
- **分类**：对象浏览器与连接管理
- **影响范围**：[web]
- **来源**：Antigravity、OpenCode；反馈 6 次；2026-11-27 ~ 2026-12-11；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`ses_dfa141988ffecRpt4Q4zluR7jx`、`ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：是（右键菜单在 12-06 ~ 12-11 反复偶发不出现）
- **复现步骤**：1) 点击对象浏览器刷新按钮，观察树是否重新读取元数据；2) 在数据库、表名及其他界面元素上反复右键，观察菜单出现速度与是否完全不出现；3) 右键「转储 SQL 文件」等带子菜单项，观察二级菜单能否显示与操作。
- **预期结果**：刷新按钮触发元数据重新加载；右键菜单稳定、快速出现且含完整二级菜单；不出现仅 Web 页面原生右键菜单。
- **自动化覆盖**：待补自动化用例（原因：右键菜单与刷新按钮为桌面 UI 交互，当前单元测试未覆盖）。

### UF-014 GIS 交换页状态下右键「查询前 100 行」错误刷新对象浏览器
- **分类**：对象浏览器与连接管理
- **影响范围**：[web]
- **来源**：OpenCode；反馈 1 次；2026-12-02 ~ 2026-12-02；会话 `ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：否
- **复现步骤**：1) 选中一个数据库连接；2) 切换到 GIS 交换页；3) 回到对象浏览器，右键某张表选择「查询前 100 行」。
- **预期结果**：切换到 SQL 编辑窗口并执行 `SELECT * FROM <table> LIMIT 100`，而不是刷新整个对象浏览器。
- **自动化覆盖**：待补自动化用例（原因：跨 Tab 的右键动作路由需桌面 UI 测试）。

### UF-015 双端数据库连接/模型配置读取路径不一致，新打包 Web 版丢失全部连接
- **分类**：对象浏览器与连接管理
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 3 次；2026-12-24 ~ 2026-12-28；会话 `de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`、`cd1f4bf4-9116-4f94-93ca-dd58b25e9403`、`c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（新打包 Web 版在服务器上加载不到已配置连接，显示一个都没有）
- **复现步骤**：1) 在 Rust 版配置多个数据库连接与模型/底图配置；2) 打开 Web 版（包括新打包部署到服务器的版本），对比已加载的连接与模型配置；3) 对比两端支持的数据库连接类型列表。
- **预期结果**：双端使用一致的配置持久化路径或提供明确的共用/导入机制，已配置连接、模型与底图不丢失；两端支持的数据库连接类型一致。
- **自动化覆盖**：`apps/cli/src/connections.test.ts`、`apps/cli/src/model-settings.test.ts`、`packages/shared/src/parity.test.ts`；待补自动化用例（原因：双端实际安装目录配置迁移需端到端验证）。

### UF-016 Rust 版启动报错：连接配置读取失败被误判为旧加密文件损坏
- **分类**：对象浏览器与连接管理
- **影响范围**：[rust]
- **来源**：Codex；反馈 1 次；2026-12-04 ~ 2026-12-04；会话 `01a23f24-1a71-7831-bf27-31dab2bcaf38`；是否再现：否（截图反馈，根因由同轮上下文定位为 Tauri 侧缺少 `connections:list` 链路）
- **复现步骤**：1) 启动 Rust/Tauri 版 `db-studio-next.exe`；2) 观察启动时连接配置读取与错误提示。
- **预期结果**：Tauri 侧提供 `connections:list` 链路正常读取连接配置；不得把读取失败误判为旧加密文件损坏，也不得在启动时弹出误导性报错。
- **自动化覆盖**：待补自动化用例（原因：需 Tauri 启动与 IPC 链路集成测试）。

### UF-017 合法 MongoDB 副本集 URI 被误判无效，连接失败诊断信息不清
- **分类**：对象浏览器与连接管理
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 3 次；2026-12-24 ~ 2026-12-24；会话 `27662721-ba08-4a52-b7a7-a8ee380324c4`；是否再现：否（同一会话连续反馈）
- **复现步骤**：1) 在 Web 版输入含 `authSource=admin&authMechanism=SCRAM-SHA-1&replicaSet=rs0` 的多主机 MongoDB 副本集 URI 并点击测试连接；2) 其中部分主机 `nc -zv` 可达、另两台 No route to host；3) 观察错误提示。
- **预期结果**：合法多主机副本集 URI 被正确解析并通过格式校验；连接失败时按 URI 格式/超时/网络不通给出明确原因与正确格式示例，Web 与 Rust 一致。
- **自动化覆盖**：`packages/database/src/mongodb.test.ts`（"parses multi-host replicaSet URIs with encoded credentials and query options"）；`test:integration:mongodb`；`packages/database/src/connection-diagnostics.test.ts`。

### UF-018 多数据库版本兼容支持存疑（Oracle、SQL Server 不同版本）
- **分类**：对象浏览器与连接管理
- **影响范围**：[rust]
- **来源**：Codex；反馈 2 次；2026-12-05 ~ 2026-12-06；会话 `01a24525-8897-7650-acae-40a79c6e11b6`、`01a24bff-2083-7ed2-ba46-16fa3f77aa33`；是否再现：是（与性能反馈同批跨两日重复提交）
- **复现步骤**：1) 在 Rust 版分别连接不同大版本的 Oracle（如 11g/12c/19c）与 SQL Server（如 2012/2016/2019+）；2) 执行连接、列举对象、空间字段查询与基础 SQL；3) 对比 Navicat 的版本适配行为。
- **预期结果**：所列主流 Oracle 与 SQL Server 版本均可完成连接、元数据读取与查询，并按版本差异选择兼容的驱动/语法，不出现版本相关失败。
- **自动化覆盖**：`crates/db-core/tests/commercial_parity_live.rs`、`crates/db-core/tests/h_live.rs`；待补自动化用例（原因：需多版本数据库容器矩阵）。

### UF-019 查询历史与收藏的最近查询列表无法滚动
- **分类**：对象浏览器与连接管理
- **影响范围**：[web]
- **来源**：OpenCode；反馈 1 次；2026-12-02 ~ 2026-12-02；会话 `ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：否
- **复现步骤**：1) 执行足够多条 SQL 以填满「查询历史与收藏」中的最近查询列表；2) 打开该页面尝试滚动最近查询列表。
- **预期结果**：最近查询列表可正常滚动查看全部已保存条目，并遵守既定的保存时长与条数上限说明。
- **自动化覆盖**：`packages/shared/src/query-history.test.ts`（"bounds saved history and rejects SQL too large to store"、"honours configurable retention: max entries and optional day-based pruning"）；待补自动化用例（原因：列表滚动需 UI 测试）。

## GIS 数据交换与编码

### UF-020 MapInfo TAB/GPKG 矢量数据中文属性乱码，缺少自动修复与手动切换编码
- **分类**：GIS 数据交换与编码
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 15 次（OpenCode 9 + Antigravity 6）；2026-12-02 ~ 2026-12-22；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`c8514323-d639-4829-852d-5c96c4b69ff3`、`ses_dcb912856ffeNxD9LkdIOEyUDy`、`ses_d639ed726ffeR8cK536BbjRu5d`；是否再现：是（Web 端曾解决，12-22 Rust 版仍乱码并称「这个版本就这样了」，跨 20 天多轮返工）
- **复现步骤**：1) 通过 GIS 交换导入或预览 `G317&G318&S217-三州-1.tab`、`甘孜318国道.tab`、`阿坝S217.tab` 等 MapInfo TAB 或含中文属性的 GPKG；2) 查看 `road` 等中文属性字段；3) 导出 `阿坝S217.tab` 后核对 `road` 字段；4) 观察 `Charset "Neutral"` 推断 UTF-8 后的乱码修复与手动编码切换入口。
- **预期结果**：中文字段导入、预览与导出均不乱码；检测出乱码时提供通用自动纠正与手动切换编码（如 GBK/UTF-8）能力，而非针对单文件打补丁；Web 与 Rust 共享层编码决策一致。
- **自动化覆盖**：`packages/gis/src/mojibake.test.ts`、`packages/core/src/encoding-decision.test.ts`、`packages/shared/src/encoding-diag.test.ts`、`crates/gis-core/tests/container_encoding_live.rs`；`pnpm run test:integration:gis-encoding`、`pnpm run test:integration:gis-neutral-tab-encoding-matrix`、`pnpm run test:integration:gis-utf8-tail-repair`。
- **用户原话**：「通过GIS交换，导出矢量文件：F:\temp\阿坝S217\阿坝S217.tab ,road字段中文乱码了，请解决」

### UF-021 MapInfo TAB 四文件组合加载无数据，只能选文件夹不能选 .tab 主文件 / Rust 版 GIS 交换选择文件无反应
- **分类**：GIS 数据交换与编码
- **影响范围**：[web+rust]
- **来源**：Codex、OpenCode；反馈 3 次；2026-12-02 ~ 2026-12-04；会话 `ses_dcb912856ffeNxD9LkdIOEyUDy`、`01a23f24-1a71-7831-bf27-31dab2bcaf38`；是否再现：是（12-02 两次反馈修复后仍「加载出来没有数据」）
- **复现步骤**：1) 在 GIS 交换选择由 `.tab/.dat/.map/.id` 等 4 个配套文件组成的 MapInfo TAB；2) 尝试直接选中 `.tab` 主文件（Web 版）；3) 在 Rust 版 GIS 交换点击选择文件；4) 观察加载后的数据与字段预览。
- **预期结果**：文件选择器可直接选中 `.tab` 主文件并自动加载其余伴随文件（参照 QGIS）；Rust 版选择文件有响应并能正确加载四文件组合，双端均展示完整要素与字段。
- **自动化覆盖**：`test:integration:local-gis-roundtrip`、`test:integration:local-gis-archive-roundtrip`；待补自动化用例（原因：文件对话框选中行为需桌面 UI 测试）。

### UF-022 GIS 交换页源 CRS 文本超长溢出屏幕、文字标签换行严重
- **分类**：GIS 数据交换与编码
- **影响范围**：[web]
- **来源**：OpenCode；反馈 7 次（含 12-02 06:53–06:54 同文重发 5 次）；2026-11-23 ~ 2026-12-02；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`、`ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：是（同日密集重发，修复未生效）
- **复现步骤**：1) 打开 GIS 数据交换页面；2) 选择源 CRS 定义很长的矢量文件；3) 观察源 CRS 文本与界面文字标签的换行/溢出。
- **预期结果**：超长 CRS 文本在控件内截断并支持省略号/悬浮查看完整 WKT，不溢出屏幕；文字标签换行合理、字段显示不异常换行。
- **自动化覆盖**：待补自动化用例（原因：文本溢出与换行需前端视觉布局测试）。

### UF-023 添加矢量文件后地图预览区持续变宽不会停止
- **分类**：GIS 数据交换与编码
- **影响范围**：[web]
- **来源**：OpenCode；反馈 1 次；2026-11-25 ~ 2026-11-25；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：否
- **复现步骤**：1) 在 GIS 交换或数据预览中添加一个矢量文件；2) 观察地图预览区域宽度变化。
- **预期结果**：地图预览区域宽度收敛到稳定的容器尺寸，不会无限变宽或触发布局循环。
- **自动化覆盖**：待补自动化用例（原因：需实际地图容器尺寸循环检测的前端布局测试）。

### UF-024 GIS 交换大文件导入/空间预览缺少加载状态、失败原因不明、提示一闪而过
- **分类**：GIS 数据交换与编码
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 5 次；2026-12-10 ~ 2026-12-17；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：是（同一会话多轮反馈加载与错误反馈缺失）
- **复现步骤**：1) 点击查询结果的空间结果预览或导入大矢量文件，观察弹窗打开时机与「正在解析/加载」状态；2) 触发失败（如 `ogr2ogr exit 1`、重复 id、字段超长、再次读取已读图层报「读取预览图层失败」），观察失败原因；3) 成功导入后观察提示停留时长。
- **预期结果**：先打开弹窗再渲染并展示持续可见的加载状态；失败时明确区分文件、编码或数据问题并给出可读原因；成功提示有足够停留时间；不出现 `ogr2ogr exit 1` 类未解释失败。
- **自动化覆盖**：待补自动化用例（原因：弹窗时序与提示可见性需桌面 UI 测试）。

## 空间预览与渲染

### UF-025 查询结果与空间预览采样/简化/行数上限导致原始数据展示不完整
- **分类**：空间预览与渲染
- **影响范围**：[web+rust]
- **来源**：Codex、Antigravity；反馈 16 次（Antigravity 11 + A21 3 + Codex 2，合并 geom 抽样、SQL Server Shape 大字段省略、9000/130000 面渲染上限、矢量预览默认 8 条、SQL 查询预览 5000 条、查询结果默认 1000 行且不显示真实总条数）；2026-12-01 ~ 2026-12-30；会话 `01a21816-dee8-7491-81f6-b03e2f4d35d2`、`35632562-59a0-4386-b376-aee8b73c48ae`、`06b449dc-d486-4d55-99e3-eb8aaf5700ff`、`cb0447cf-7b85-420f-8de2-ae1765ad03b3`、`c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（12-07 ~ 12-30 持续反馈，重新打包后「现象没变」，GIS 交换与 GIS AI 助手预览限制未关闭）
- **复现步骤**：1) 执行大数据量查询，观察是否显示真实总条数与默认返回行数（如默认 1000 行/预览 5000 行）；2) 导入矢量文件预览，观察地图默认展示条数（如仅 8 条）；3) 查询含 geom/WKT、`shape`（SQL Server）的结果，观察「已抽样」「大字段已省略」；4) 在 9000+ 或 13 万面要素上打开空间预览并放大，观察只渲染 900 余个面与简化点。
- **预期结果**：按双端差异化阈值配置预览行数与几何渲染预算（web 保守、rust 更高），不因 GPU 渲染而做几何简化或静默抽样；超出预览阈值时明确提示省略/采样信息与真实总条数，完整数据走流式导出；查询结果与空间预览展示原始数据样式。
- **自动化覆盖**：`apps/desktop/src/spatial-preview-sampling.test.ts`（"uses larger row budgets for points and smaller budgets for polygon geometry"、"samples evenly across the full result set instead of taking only its first rows"）；`packages/database/src/query-preview.test.ts`、`packages/shared/src/spatial-preview.test.ts`、`packages/core/src/preview-query.test.ts`；`pnpm run test:integration:preview-regression`、`pnpm run test:integration:query-stream`。
- **用户原话**：「图层渲染不能进行采样，原始数据有多少条就展示多少条。这个需要从渲染或者解析上面去进行优化，而且不能简化。」

### UF-026 地图滚轮缩放失效，变成滚动整个页面
- **分类**：空间预览与渲染
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 9 次（Antigravity 4 + OpenCode 5）；2026-12-02 ~ 2026-12-26；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`daa081e9-5af1-4624-9ee3-3b7bf71f7e0e`、`3f61c26d-36e7-444c-bb56-5e6b9a491b92`、`ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：是（修复后 12-26 再次反馈「还是不行」，Web 迁移后复现且 Rust 导入矢量预览同样存在）
- **复现步骤**：1) 打开空间结果预览或 GIS 交换导入矢量数据的数据与字段预览地图；2) 将鼠标置于地图区域并滚动滚轮放大/缩小；3) 观察地图是否缩放以及外层页面是否跟着上下滚动。
- **预期结果**：鼠标在地图预览区域滚动时只缩放地图，阻止事件冒泡导致整页滚动；Web 与 Rust 两端一致。
- **自动化覆盖**：待补自动化用例（原因：滚轮事件冒泡与地图缩放需浏览器/桌面前端事件测试）。
- **用户原话**：「还是不行，在地图页面滚动的话，还是滚动的页面，没有放大缩小地图。」

### UF-027 SQL Server 空间字段（shape）查询直接报错并显示「查询已取消」
- **分类**：空间预览与渲染
- **影响范围**：[unknown]
- **来源**：Antigravity；反馈 3 次；2026-12-30 ~ 2026-12-30；会话 `c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（同日多次反馈，08:46 仍未解决，要求双端排查）
- **复现步骤**：1) 连接 SQL Server，对表 `T_MISCRO_REGION` 仅 `SELECT name` 验证正常；2) 在同一表 `SELECT name, shape`（含空间字段）执行查询；3) 观察报错与「查询已取消」提示，并与 SQL Server 客户端结果对比。
- **预期结果**：含 `shape` 空间字段的查询正常返回结果（不改写用户 SQL），按原始数据展示并可供空间预览；不得报错或显示「查询已取消」。
- **自动化覆盖**：`packages/database/src/sqlserver.test.ts`、`test:integration:sqlserver`、`test:integration:sqlserver-gis-export`、`test:integration:sqlserver-gis-import`；待补自动化用例（原因：需真实 SQL Server `shape` 字段对拍用例）。

### UF-028 SQL Server 4326 空间预览仅定位在坐标原点、只打一个点
- **分类**：空间预览与渲染
- **影响范围**：[unknown]
- **来源**：Antigravity；反馈 3 次；2026-12-30 ~ 2026-12-30；会话 `c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（同日 08:46 复验「SQL Server 这个还是没有解决」）
- **复现步骤**：1) 在 SQL Server 中查询四川省境内前 100 个自然村数据（原始坐标系 EPSG:4326）；2) 点击空间结果预览；3) 观察初始视野与要素渲染位置。
- **预期结果**：空间预览按结果要素范围自动定位到四川省并渲染全部可见要素，而不是在坐标原点 (0,0) 打一个点；坐标系识别与 Web 墨卡托底图叠加正确。
- **自动化覆盖**：`test:integration:sqlserver`、`packages/shared/src/spatial-preview.test.ts`、`crates/gis-core/tests/gdal_proj_live.rs`；待补自动化用例（原因：初始视野自动定位需地图渲染测试）。

### UF-029 大矢量/矢量切片（约 9 MB）查询结果不显示、无空间预览且坐标系报错
- **分类**：空间预览与渲染
- **影响范围**：[unknown]
- **来源**：Antigravity；反馈 2 次；2026-12-30 ~ 2026-12-30；会话 `c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（同日连续反馈，随后改为「坐标系不对，无法叠加底图」）
- **复现步骤**：1) 查询约 9.X MB 的矢量切片数据（如 `F:\temp\t_gis_grid_city.geojson`），与 Navicat 等其他工具结果对比；2) 查看结果表格与空间结果预览；3) 观察是否提示「坐标系不对，无法叠加底图」。
- **预期结果**：大矢量切片结果正常显示并生成空间预览；先将坐标系正确解析/转换到 3857 再渲染并支持叠加底图，不因体积或坐标系识别失败而丢弃结果。
- **自动化覆盖**：`packages/shared/src/mvt.test.ts`、`test:integration:postgis-mvt`、`test:integration:ai-postgis-mvt`；待补自动化用例（原因：需约 9 MB 真实切片结果端到端回归）。

### UF-030 复杂 CTE（ST_Segmentize/ST_DumpPoints/ST_Buffer）结果含 buffered_geom 却提示「没有可渲染的空间几何」
- **分类**：空间预览与渲染
- **影响范围**：[web]
- **来源**：Antigravity；反馈 1 次；2026-12-09 ~ 2026-12-09；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：否
- **复现步骤**：1) 执行包含 `ST_Segmentize`、`ST_DumpPoints`、`ST_Buffer` 的 CTE 查询；2) 确认返回结果中存在空间列 `buffered_geom`；3) 点击「空间结果预览」。
- **预期结果**：正确识别 CTE 返回的空间几何列并渲染，而不是提示「当前结果没有可渲染的空间几何」。
- **自动化覆盖**：`packages/shared/src/spatial-preview.test.ts`、`packages/shared/src/wkb-geojson.test.ts`、`apps/desktop/src/postgis-processing.test.ts`；待补自动化用例（原因：需该 CTE 结果的真实空间预览用例）。

### UF-031 空间预览面要素顶点顺序渲染错乱且首次展开缓慢
- **分类**：空间预览与渲染
- **影响范围**：[rust]
- **来源**：Antigravity；反馈 2 次；2026-12-21 ~ 2026-12-21；会话 `06b449dc-d486-4d55-99e3-eb8aaf5700ff`；是否再现：是（重新打包测试后「现象没变」，GIS 交换与 GIS AI 助手预览渲染限制也未关闭）
- **复现步骤**：1) 在 Rust 版查询一万多条面要素并展开空间预览（其中只加载九千多条）；2) 观察面要素是否按面的点顺序闭合渲染；3) 用 9000 多个面首次展开预览并计时，观察约 5 秒延迟；4) 在 GIS 交换与 GIS AI 助手预览中重复观察渲染限制。
- **预期结果**：面要素按正确顶点顺序闭合渲染，无错乱三角/乱序连线；首次展开在可接受时间内完成，GIS 交换与 GIS AI 助手预览同样不施加残留渲染限制。
- **自动化覆盖**：`crates/gis-core/tests/gdal_proj_live.rs`、`crates/gis-core/tests/edit_challenger_regression_test.rs`；待补自动化用例（原因：Rust GPU 顶点顺序渲染需原生渲染快照测试）。

### UF-032 空间预览面图层点击面内部看不到详情，只有点边框才行
- **分类**：空间预览与渲染
- **影响范围**：[web]
- **来源**：OpenCode；反馈 1 次；2026-11-27 ~ 2026-11-27；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：否
- **复现步骤**：1) 执行 `SELECT * FROM public.t_gis_microgrid_1125 LIMIT 5000` 并打开空间结果预览；2) 点击某个面要素的内部，再点击其边框；3) 对比详情弹窗是否出现。
- **预期结果**：点击面内部任意位置即可弹出该要素详情，无需精准点击边框。
- **自动化覆盖**：待补自动化用例（原因：面命中检测需地图交互测试）。

### UF-033 空间预览测量单位与面积绘制错误（经纬度未换算、非球面距离、面无法闭合）
- **分类**：空间预览与渲染
- **影响范围**：[web]
- **来源**：Antigravity；反馈 1 次；2026-12-10 ~ 2026-12-10；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：否
- **复现步骤**：1) 在空间结果预览中启用测量工具，测量两点距离与绘制面的面积；2) 观察返回值单位与计算方式；3) 尝试闭合所绘多边形。
- **预期结果**：距离以米/千米呈现并采用精确球面（WGS-84 椭球）距离而非投影距离或经纬度差值；面积以平方米/平方千米呈现；绘制面可正常闭合。
- **自动化覆盖**：`apps/desktop/src/geodesic-measure.test.ts`（"computes WGS-84 ellipsoidal distance along the equator accurately"、"computes Beijing to Shanghai geodesic distance (~1068 km)"、"formats distances and areas in m/km and m2/km2"）；待补自动化用例（原因：面闭合绘制交互需 UI 测试）。

### UF-034 空间预览中框选与地图要素显示为黑色
- **分类**：空间预览与渲染
- **影响范围**：[web]
- **来源**：Antigravity；反馈 1 次；2026-12-08 ~ 2026-12-08；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：否
- **复现步骤**：1) 在地图预览中加载空间要素；2) 使用框选工具拖拽框选；3) 观察框选图形与地图要素颜色。
- **预期结果**：框选矩形与地图要素使用清晰可辨的对比色，不全部渲染为黑色。
- **自动化覆盖**：待补自动化用例（原因：渲染配色需视觉快照测试）。

### UF-035 高清出图/图层渲染类型与样式错误（面误判为点、分类着色与图例失效、射线、曲线无填充、标注不生效）
- **分类**：空间预览与渲染
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 7 次；2026-12-23 ~ 2026-12-27；会话 `cb0447cf-7b85-420f-8de2-ae1765ad03b3`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`；是否再现：是（同批多次返工，修复后仍有分类着色单色、图例单色问题）
- **复现步骤**：1) 打开面图层，观察是否默认按点图层渲染；2) 选中两个矢量图层观察是否渲染到地图；3) 使用分类着色并自动生成渲染规则，观察图层颜色与图例；4) 加载陕西省曲线地图、图层与覆盖区域叠加、文字标注与底图，观察填充、射线、标注与底图闪烁；5) 加载大 GeoJSON 观察是否闪退。
- **预期结果**：几何类型识别准确（面按面渲染）；多图层正常叠加；分类着色按规则生成多色并同步图例；曲线正确填充、无中心发散射线；文字标注生效、底图稳定不闪烁；大 GeoJSON 不导致闪退。
- **自动化覆盖**：`crates/map-export/tests/map_print_acceptance.rs`、`apps/desktop/src/map-print.test.ts`、`packages/gis/src/index.test.ts`；待补自动化用例（原因：分类着色与射线等视觉缺陷需渲染快照回归）。

### UF-036 GIS 交换导入导出/加载大矢量导致白屏、崩溃与服务进程退出
- **分类**：空间预览与渲染
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 8 次（Antigravity A8 7 + OpenCode O13 Rust 测试版运行后闪退 1）；2026-12-07 ~ 2026-12-28；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`c8514323-d639-4829-852d-5c96c4b69ff3`、`cb0447cf-7b85-420f-8de2-ae1765ad03b3`、`ses_d540e3d88ffeywYeLRUq26jvHG`；是否再现：是（导入刚被要求解决的崩溃问题随即复现，12-28 Spatial Harness 执行中报 V8 服务进程退出）
- **复现步骤**：1) 在 GIS 交换导出 `F:\tmp\building\building.gpkg` 或导入 `黄龙国家级风景名胜区.tab`；2) 切换到 GIS 交换 tab、打开 `microgrid.gpkg`、加载大 GeoJSON；3) 在 Spatial Harness 执行期间观察 Web 版服务进程；4) 打包并运行 Rust 测试版。
- **预期结果**：导入导出与切 tab 不白屏/页面崩溃/闪退，服务进程不因 V8 internal Factory/HashTable 堆栈异常退出；Rust 测试版启动后稳定运行。
- **自动化覆盖**：待补自动化用例（原因：跨 WebView/V8 服务进程与原生进程崩溃需端到端崩溃监控测试）。

### UF-037 关闭抽屉/弹窗后出现空白页且无法返回
- **分类**：空间预览与渲染
- **影响范围**：[web]
- **来源**：OpenCode；反馈 2 次；2026-11-27 ~ 2026-11-27；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：是（同一会话两个不同入口触发同类白屏）
- **复现步骤**：1) 点击顶部栏图表打开抽屉再关闭；2) 在空间预览结果中点击地图要素弹出信息框并关闭；3) 观察主工作区是否变为空白页且无法返回原页面。
- **预期结果**：关闭任何抽屉或信息框后原页面完整保留，可继续操作，不出现空白页或导航丢失。
- **自动化覆盖**：待补自动化用例（原因：抽屉/弹窗生命周期与路由状态需前端 UI 测试）。

## GIS AI 助手与 Spatial Harness

### UF-038 Spatial Harness 任务执行不可靠：无进度/思考过程、坐标系不自动转换、筛选不出结果、遇错中断、图层重复生成
- **分类**：GIS AI 助手与 Spatial Harness
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 14 次；2026-12-22 ~ 2026-12-28；会话 `cd1f4bf4-9116-4f94-93ca-dd58b25e9403`、`c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（跨多日多轮任务持续失败）
- **复现步骤**：1) 打开 Spatial Harness，提交 `F:\tmp\都江堰\t_gis_building_dujiangyan.tab` 的楼宇数量统计与「筛选面积 > 500 平米的楼宇另存图层」任务；2) 观察思考过程、进度、完成状态与日志；3) 对地理/平面坐标系混合图层下达缓冲 500 米等空间分析指令；4) 检查输出图层数量与中间图层内容、输出文本格式。
- **预期结果**：实时展示思考过程、进度与完成/失败状态；自动识别并转换地理/平面坐标系后再执行度量；正确筛选并产出结果图层，遵循用户约束（不臆造 `area_m2` 字段），遇错按 ReAct 重试而非直接中断，不生成重复图层，不输出原始 Markdown 格式。
- **自动化覆盖**：`packages/gis-agent/src/harness.test.ts`、`packages/gis-agent/src/harness-tools.test.ts`、`apps/gis-agent-standalone/src/harness-v2.test.ts`、`crates/gis-agent/tests/spatial_harness_live.rs`、`crates/harness-runtime/tests/recovery.rs`；`pnpm run test:integration:gis-edit`。

### UF-039 GIS AI 处理 TAB 时 ogr2ogr 报 fid 唯一约束冲突导致步骤失败、无结果文件或要素缺失
- **分类**：GIS AI 助手与 Spatial Harness
- **影响范围**：[web]
- **来源**：OpenCode；反馈 2 次；2026-12-17 ~ 2026-12-17；会话 `ses_d81d01677ffe178R5tEXdzFcil`；是否再现：是（同一文件同一指令重复出现，第二轮「结果生成了，但是数据有缺失」）
- **复现步骤**：1) 对 `F:\temp\G317&G318&S217-三州-更新\G317&G318&S217-三州-更新.tab` 下达「按 1km 分段并向两边缓冲 20 米」指令；2) 查看 `gis_reproject`、`gis_fix_geometry`、`gis_simplify` 日志；3) 检查是否输出完整结果文件及原始问题是否仍可见。
- **预期结果**：GDAL 转换各步骤无 `UNIQUE constraint failed: ...fid` / `Unable to write feature` / `Simplify tolerance must be a positive finite number` 报错；输出完整无要素缺失的结果文件；过程报错时保留并展示用户原始问题。
- **自动化覆盖**：`packages/gis/src/mojibake.test.ts`、`packages/gis/src/analysis/analysis.test.ts`；`pnpm run test:integration:gis-encoding`、`pnpm run test:integration:local-gis-roundtrip`。

### UF-040 GIS AI 助手图层状态串扰、临时/结果图层未进入图层叠加预览列表且无法预览导出
- **分类**：GIS AI 助手与 Spatial Harness
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 5 次（Antigravity A28 4 + OpenCode O27 临时图层无法预览导出 1）；2026-12-17 ~ 2026-12-22；会话 `c8514323-d639-4829-852d-5c96c4b69ff3`、`ses_d81d01677ffe178R5tEXdzFcil`；是否再现：是（同日多次反馈，Rust 版「修复后还是没有进入到图层叠加预览列表里面」）
- **复现步骤**：1) 在 Rust 版 GIS AI 助手中选择一个图层；2) 查看「图层叠加预览」与「导入矢量数据」面板的数据与字段预览是否互相串扰；3) 执行 GIS AI 处理生成临时图层/结果图层，检查是否自动加入图层列表并勾选；4) 尝试预览与导出生成的结果文件。
- **预期结果**：GIS AI 助手选中图层不影响「导入矢量数据」面板原选中文件；临时与结果图层在 Web/Rust 两端均自动加入图层叠加预览列表并勾选，且可预览、可导出，不得出现「已自动补算几何指标：50000 个要素」式静默数量限制。
- **自动化覆盖**：`packages/gis-agent-ui/src/gis-agent-state.test.ts`、`packages/gis-agent-ui/src/harness/state.test.ts`、`apps/desktop/src/gis-agent-state.test.ts`；待补自动化用例（原因：双端图层面板状态联动需 UI 测试）。

### UF-041 GIS AI 助手默认误报 GDAL 不可用、流程时间线过长需滚到顶部确认、报错后看不到原始问题
- **分类**：GIS AI 助手与 Spatial Harness
- **影响范围**：[web]
- **来源**：OpenCode；反馈 2 次；2026-12-17 ~ 2026-12-17；会话 `ses_d81d01677ffe178R5tEXdzFcil`；是否再现：否
- **复现步骤**：1) 打开 GIS 助手，观察 GDAL 状态初始显示；2) 在无刷新情况下再次查看状态；3) 执行较长流程，在需要确认时查看确认按钮位置；4) 步骤报错后查看日志中的原始问题。
- **预期结果**：GDAL 可用时打开即显示正常绿色状态，无需手动刷新；审批/确认控件固定在可视区域，无需滚动到时间线顶部；步骤报错后仍可在日志中看到用户原始问题。
- **自动化覆盖**：待补自动化用例（原因：初始化时序与流程时间线 UI 需前端测试）。

### UF-042 独立 Spatial Harness 程序点击打不开
- **分类**：GIS AI 助手与 Spatial Harness
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 2 次；2026-12-26 ~ 2026-12-29；会话 `9819b23d-c7e6-42a5-95dd-d393cef82074`、`cd1f4bf4-9116-4f94-93ca-dd58b25e9403`；是否再现：是（12-29 再次反馈「运行了一下单独的 spatial harness，打不开」）
- **复现步骤**：1) 使用独立打包的 Spatial Harness 程序，双击点击启动；2) 观察是否出现窗口/服务以及是否留下错误日志。
- **预期结果**：独立 Spatial Harness 可正常启动并提供服务/界面，点击后有明确响应，不静默无反应。
- **自动化覆盖**：`crates/spatial-harness-standalone/tests/cli.rs`、`crates/spatial-harness-standalone/tests/v2.rs`、`apps/gis-agent-standalone/src/server.test.ts`；待补自动化用例（原因：需真实独立可执行包启动验收）。

## AI SQL 助手与模型配置

### UF-043 AI 模型配置与连接失败（内网 SDK 通但界面失败、已配置提示未配置、base URL 未覆盖）
- **分类**：AI SQL 助手与模型配置
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 4 次；2026-12-09 ~ 2026-12-30；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`cd1f4bf4-9116-4f94-93ca-dd58b25e9403`、`c8514323-d639-4829-852d-5c96c4b69ff3`；是否再现：是（跨多日多会话重复，含双端均需检查 base URL 覆盖）
- **复现步骤**：1) 在模型配置中填入内网地址 `http://10.110.39.239:9090/v1/chat/completions` 并点击「测试连接」（该地址用 OpenAI SDK/requests 可直接调通）；2) 在 Spatial Harness 中已配置大模型后执行任务；3) 填写内网 base URL 后观察实际请求地址是否为阿里云；4) 在 Web 与 Rust 两端重复检查。
- **预期结果**：自定义 base URL 完整覆盖默认阿里云地址，模型连接测试成功；已配置的模型在 Spatial Harness 中可被识别，不提示「未配置/所选 GIS 模型不存在或停用」；双端配置语义一致。
- **自动化覆盖**：`test:integration:ai-provider`、`test:integration:ai-provider-endpoint-error`、`packages/ai/src/assistant.test.ts`（"uses the configured OpenAI-compatible model without exposing credentials in response data"）；`apps/cli/src/model-settings.test.ts`。

### UF-044 AI 生成 SQL 报「未能从所选 Schema 范围找到相关表」、模型连续返回无效结构（warnings 格式无效）
- **分类**：AI SQL 助手与模型配置
- **影响范围**：[web]
- **来源**：OpenCode；反馈 6 次（O4 5 + O24 1）；2026-11-23 ~ 2026-11-25；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：是（同会话连续报错并追问「为什么会有这个报错」）
- **复现步骤**：1) 选择数据库与 Schema 后输入自然语言需求，点击生成 SQL；2) 观察 `ai:assistant:run` 报 `未能从所选 Schema 范围找到相关表`；3) 使用返回 `warnings` 字段的模型执行 AI 助手请求，观察首轮与重试是否均报 `warnings 格式无效`；4) 观察「生成 SQL」按钮状态。
- **预期结果**：Schema 范围内存在相关表或需求中给出准确表名/字段名时正常生成 SQL；模型输出结构校验对 `warnings` 容错或重试后成功恢复，不连续两次因格式无效直接失败；按钮可正常点击。
- **自动化覆盖**：`packages/ai/src/schema-tools.test.ts`（"discovers only relevant tables and columns via multi-turn tool calls"）、`packages/ai/src/schema-index.test.ts`、`test:integration:ai-sql-repair`、`test:integration:ai-provider-repair-quality`。

### UF-045 AI 助手配置入口缺失、生成 SQL 按钮变灰不可用、历史记录清空、弹窗高度/遮挡异常
- **分类**：AI SQL 助手与模型配置
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 5 次（Antigravity A35，含 OpenCode O4「生成SQL按钮点不了」与 O16「AI助手看不到了」同类现象交叉证据）；2026-12-08 ~ 2026-12-18；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`ses_dfa141988ffecRpt4Q4zluR7jx`、`ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：是（同一会话多轮反馈，修复后仍有遮挡与历史清空）
- **复现步骤**：1) 在工具栏查找 AI 模型默认配置入口；2) 选择任务类型后观察「生成 SQL」按钮是否变灰；3) 选择数据库连接后点击下一步，观察能否选择数据库而非仅 schema；4) 关闭并重新打开生成的 SQL 窗口；5) 打开 GIS AI 助手弹窗，观察初始高度、底部遮挡、最大化后双端布局与发送指令后原始问题是否仍可见。
- **预期结果**：配置入口可见；重新选择任务类型后生成按钮保持可用；可正常选择数据库与 schema；生成的 SQL 历史在重开窗口后保留；弹窗底部不被遮挡、初始高度与最大化布局双端一致、发送后仍可查看原始问题。
- **自动化覆盖**：待补自动化用例（原因：AI 助手入口、按钮状态与弹窗布局需桌面 UI 测试）。

## UI 布局与视觉对齐

### UF-046 Web 版整体界面风格不统一、像 Demo，配色图标布局多轮验收不通过
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web]
- **来源**：Codex；反馈 24 次（R02 20 + R15 1 + 目标/风格反馈 3）；2026-11-26 ~ 2026-12-02；会话 `01a21816-dee8-7491-81f6-b03e2f4d35d2`、`01a236be-f8f4-7691-b2dc-627a349cf91d`；是否再现：是（同一编译包 `release-static-gdal-geos-msi-stacked-20261126\win-unpacked\DB Studio.exe` 多轮修复后跨 11-26/11-30/12-01 仍反馈「看到的还是不行」）
- **复现步骤**：1) 打开最新编译的 Web 版安装包；2) 参照 Navicat/Codex 简约风格，逐一检查主界面、子页面、配置页与下级页面的配色、图标与布局；3) 检查系统状态栏图标与配色。
- **预期结果**：所有层级页面颜色、图标、间距与布局统一，无 Demo 拼装感，状态栏图标与整体配色协调，验收页面间风格一致。
- **自动化覆盖**：待补自动化用例（原因：整体视觉风格需设计走查与截图比对，无自动化断言）。
- **用户原话**：「很好，现在功能比较齐全，但是有一个问题，整个界面风格给人一种 Demo 的感觉，不像是一个真正落地的产品。」

### UF-047 图标与文字未对齐、垂直居中反复修不好（含表列表方块图标与边距过大）
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web+rust]
- **来源**：Codex、OpenCode；反馈 8 次（OpenCode 7 + Codex C8 1）；2026-11-24 ~ 2026-12-21；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`、`ses_d6e1f611dffe4kJ5P0BO1fkJ9M`、`01a21816-dee8-7491-81f6-b03e2f4d35d2`；是否再现：是（11-25 已给出 flex 居中与固定槽位规范后仍「为什么总是对不齐」，12-21 Rust 版再次出现且「第4点还是不对」）
- **复现步骤**：1) 在对象浏览器中查看树节点图标与文字对齐、缩进与留白；2) 查看表列表图标是否为方块、上下边距是否过大；3) 在 Rust 版查看 SQL 编辑器选中高亮文字、「查询结果」标题与快速筛选输入框的垂直居中。
- **预期结果**：树节点图标与文字水平对齐、缩进与留白一致，表列表使用折叠展开按钮图标且边距紧凑；Web 与 Rust 两端选中高亮与标题/输入框均垂直居中。
- **自动化覆盖**：待补自动化用例（原因：像素级对齐需视觉回归截图比对）。
- **用户原话**：「图标和文字水平对齐很难吗？为什么总是对不齐」

### UF-048 左侧「连接管理 / 对象浏览器」布局反复错乱（并排、重复图标、上下关系错误）
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web]
- **来源**：OpenCode；反馈 7 次；2026-11-24 ~ 2026-11-27；会话 `ses_dfa141988ffecRpt4Q4zluR7jx`；是否再现：是（连续多轮修复仍「还是不对啊」「问题挺多的」）
- **复现步骤**：1) 打开 Web 版主界面；2) 观察左侧连接管理与对象浏览器的相对位置、图标是否重复、功能按钮是否外露；3) 观察 SQL 编辑器与查询结果的上下排列与右键菜单。
- **预期结果**：连接管理与对象浏览器同在左侧且为上下关系，无重复图标；功能按钮收进右键菜单；SQL 编辑器与查询结果上下排列。
- **自动化覆盖**：待补自动化用例（原因：主界面布局结构需前端布局/截图回归）。

### UF-049 右侧抽屉/弹窗顶到最上方被最小化与关闭按钮遮挡
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web]
- **来源**：Codex；反馈 1 次；2026-12-02 ~ 2026-12-02；会话 `01a236be-f8f4-7691-b2dc-627a349cf91d`；是否再现：否
- **复现步骤**：1) 从右侧打开任意抽屉或弹窗；2) 观察其顶部是否紧贴窗口最上方并被最小化/关闭按钮遮挡。
- **预期结果**：所有右侧抽屉/弹窗参照查询历史页面保留顶部留白，不被窗口控制按钮遮挡。
- **自动化覆盖**：待补自动化用例（原因：抽屉定位与窗口按钮遮挡需 UI 测试）。

### UF-050 标题栏两行冗余，DB Studio 标题与图标重复
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web]
- **来源**：Codex；反馈 1 次；2026-12-02 ~ 2026-12-02；会话 `01a236be-f8f4-7691-b2dc-627a349cf91d`；是否再现：否
- **复现步骤**：1) 打开 Web 版主窗口，观察顶部两行标题栏；2) 检查「DB Studio」标题与图标是否上下重复。
- **预期结果**：标题栏合并为一行，去除重复的 DB Studio 标题与图标，第二排内容并入第一排。
- **自动化覆盖**：待补自动化用例（原因：标题栏结构需 UI 走查）。

### UF-051 高清出图/图层编辑界面布局缺陷（滚动条遮挡按钮、进度条不可见、最大化仅长条、控件不对齐）
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 5 次；2026-12-23 ~ 2026-12-27；会话 `cb0447cf-7b85-420f-8de2-ae1765ad03b3`、`9c237167-abb2-4a24-9b69-fae9d71218c2`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`；是否再现：是（修复后仍反馈「下面有一些按钮直接看不到了，页面出现了滚动条」）
- **复现步骤**：1) 打开图层编辑界面，观察底部按钮、地图区域大小、下方空白、底图与属性表入口；2) 打开高保真出图并最大化，观察是否仅显示长条、进度条与不透明度滑块是否因无背景色而不可见；3) 检查按钮垂直对齐与 Web 端默认矢量预览地图网格背景。
- **预期结果**：单一平面内可完成全部操作，底部按钮不被滚动条遮挡；进度条与不透明度滑块具备可见背景色；最大化后正常铺满而非长条；按钮纵向对齐、底图与属性表易于找到、Web 端默认矢量预览带网格背景。
- **自动化覆盖**：待补自动化用例（原因：高清出图与图层编辑面板需前端/原生布局回归）。

### UF-052 工具窗口层级/遮挡与启动时 CMD 黑屏（含 Rust 免安装版额外控制台窗口）
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web+rust]
- **来源**：Antigravity、Codex；反馈 5 次（Antigravity A12 4 + Codex C16 1）；2026-12-04 ~ 2026-12-27；会话 `9819b23d-c7e6-42a5-95dd-d393cef82074`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`、`01a23f24-1a71-7831-bf27-31dab2bcaf38`；是否再现：是（12-25 ~ 12-27 跨会话持续反馈层级与黑屏）
- **复现步骤**：1) 在 Web 版打开 Spatial Harness 后再打开 SQL 编辑器或网络诊断/远程终端，观察遮挡与不显示；2) 打开网络诊断或远程终端，观察是否向上遮挡工具栏且宽度占满全屏；3) 在 Rust 版打开上述窗口观察高度；4) 启动免安装版观察是否额外弹出 CMD/控制台窗口及黑屏过程。
- **预期结果**：各工具窗口层级合理、可正常置顶与切换，不互相遮挡；网络诊断/远程终端不遮挡工具栏且宽度与 SQL 编辑器宽度一致；启动时无额外 CMD 黑窗/控制台窗口，后台运行 Node 后端。
- **自动化覆盖**：待补自动化用例（原因：Z-order 与控制台窗口行为需桌面窗口管理测试）。

### UF-053 双端菜单、入口与功能项不一致（更多菜单、顶部菜单栏、GIS 交换 AI 助手多余出现、Tab header 高度不一致、按钮不可拖动/缺最大化）
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 10 次（Antigravity A13 除 view/function 分项 6 + OpenCode O16 3 + O32 1）；2026-11-23 ~ 2026-12-27；会话 `9819b23d-c7e6-42a5-95dd-d393cef82074`、`daa081e9-5af1-4624-9ee3-3b7bf71f7e0e`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`、`ses_dfa141988ffecRpt4Q4zluR7jx`、`ses_dcb912856ffeNxD9LkdIOEyUDy`、`ses_d6e1f611dffe4kJ5P0BO1fkJ9M`；是否再现：是（12-24 ~ 12-27 连续核对仍有菜单与入口差异）
- **复现步骤**：1) 对比 Web 与 Rust 版「更多」菜单与顶部菜单栏（片段、绘画）位置与条目；2) 在 Web 版切换到 GIS 交换页，观察右侧是否多出已移除的 AI 助手，并对比 SQL 编辑器/Mongo 文档与 GIS 交换的 Tab header 高度；3) 对比 Web/Rust 的 Spatial Harness 按钮拖动、最大化按钮以及远程终端、FTP 上传与数据库连接类型。
- **预期结果**：双端菜单、工具栏、入口、Tab header 高度与数据库连接类型一致；AI 助手仅存在于 SQL 编辑器内，GIS 交换页不出现；Spatial Harness/GIS AI 助手支持拖动与最大化，远程终端/FTP 行为对齐。
- **自动化覆盖**：`packages/shared/src/parity.test.ts`（"matches rust CommercialCapabilities matrix"、"filters built-in snippets by engine"）、`packages/shared/src/engine-capabilities.test.ts`；待补自动化用例（原因：菜单与 Tab 布局需双端 UI 对齐验收）。

### UF-054 本地文件选择对话框不记住上次打开目录
- **分类**：UI 布局与视觉对齐
- **影响范围**：[web]
- **来源**：OpenCode；反馈 1 次；2026-12-02 ~ 2026-12-02；会话 `ses_dcb912856ffeNxD9LkdIOEyUDy`；是否再现：否
- **复现步骤**：1) 在 GIS 交换等位置通过文件对话框选择某个本地目录中的文件；2) 再次打开任意本地文件/文件夹选择对话框；3) 观察初始目录。
- **预期结果**：所有文件选择入口记住上次打开的目录并直接定位到该目录，而不是每次回到「文档」目录。
- **自动化覆盖**：待补自动化用例（原因：原生文件对话框目录记忆需桌面 UI 测试）。

## Rust 原生版对齐与稳定性

### UF-055 Rust 原生版与 Web 版 1:1 视觉/控件对齐失败（字体模糊、颜色边框、图标、下拉框、复选框、弹窗、窗口无法最大化、hover 按钮闪烁）
- **分类**：Rust 原生版对齐与稳定性
- **影响范围**：[web+rust]
- **来源**：Antigravity、OpenCode；反馈 27 次（Antigravity A1 22 + OpenCode O8 5）；2026-12-19 ~ 2026-12-27；会话 `fc81738b-8299-4c91-b419-53ec0a435b56`、`9819b23d-c7e6-42a5-95dd-d393cef82074`、`03e9dff6-1add-49ca-84eb-71d0b0010097`、`ses_d6e1f611dffe4kJ5P0BO1fkJ9M`；是否再现：是（跨 12-19 ~ 12-27 多会话、多轮返工，用户要求「重写 UI 框架」后仍未对齐，含同日两次修复后返工）
- **复现步骤**：1) 并排打开 Rust 原生版 `crates/app-native` 与桌面 Web 版；2) 对比字体清晰度、字体颜色、背景/边框颜色与粗细、按钮/图标、下拉框/输入框/复选框与弹窗样式、对齐方式与窗口最大化；3) 将鼠标移到数据库连接，观察三个快捷按钮是否闪烁/看不到且无名称 tooltip；4) 观察对象浏览器刷新/检索按钮图标与弹窗、展开任意数据库时 schema 是否落到列表底部、Mongo 文档按钮是否带灰色背景、AI SQL 助手面板与历史弹窗内容差异。
- **预期结果**：Rust 原生版与 Web 版实现像素级、控件级 1:1 对齐，字体清晰无模糊，控件样式、图标、tooltip、hover、弹窗、最大化与对齐方式一致；对象浏览器快捷按钮稳定可见并显示名称，schema 归属当前数据库，Mongo 按钮背景一致，AI SQL 助手面板和历史弹窗内容与旧版一致。
- **自动化覆盖**：`packages/shared/src/parity.test.ts`、`packages/gis/src/native-parity.test.ts`、`packages/gis/src/edit-kernel-parity.regression.test.ts`；待补自动化用例（原因：双端 1:1 视觉与控件对齐需双端截图/UI 回归）。
- **用户原话**：「全局视觉还是不一致，比如字体、字体颜色、背景颜色、边框颜色、边框粗细、图标、按钮图标、窗口等等，都还不一致，需要保持一致」

### UF-056 Rust 版空间预览属性框布局不合理、导入矢量标签页高度太矮
- **分类**：Rust 原生版对齐与稳定性
- **影响范围**：[rust]
- **来源**：Codex；反馈 4 次；2026-12-19 ~ 2026-12-21；会话 `01a28e9f-8abe-7503-a75a-19043675cad1`、`01a297ee-2d13-7b70-b1ee-eaeed3c6cb3d`；是否再现：是（12-19 ~ 12-21 连续核对 `/docs/parity-audit` 迁移报告后仍有遗留布局差异）
- **复现步骤**：1) 在 Rust 版打开空间预览，观察属性框布局；2) 打开导入矢量数据标签页，查看「字段选择、类型与长度映射」和「属性表」区域高度；3) 与 Web 版对应区域高度和布局对比。
- **预期结果**：空间预览属性框布局合理，导入矢量标签页中字段映射与属性表高度参考 Web 版设置，内容不被挤压、无需频繁滚动。
- **自动化覆盖**：待补自动化用例（原因：Rust 原生面板尺寸与布局需原生 UI 截图回归）。

## 构建打包与平台兼容

### UF-057 Windows Server 2012 R2（legacy 通道）安装/启动失败、WebView2 与 Node 18 兼容报错
- **分类**：构建打包与平台兼容
- **影响范围**：[web]
- **来源**：Codex、Antigravity、OpenCode；反馈 9 次（Codex 3 + Antigravity 5 + OpenCode 1，含缺少 WebView2 运行时文件、缺少 bundled Node 18 runtime、WebView2 0x80070032 不支持该请求）；2026-12-03 ~ 2026-12-28；会话 `01a236be-f8f4-7691-b2dc-627a349cf91d`、`01a23f24-1a71-7831-bf27-31dab2bcaf38`、`cd1f4bf4-9116-4f94-93ca-dd58b25e9403`、`35632562-59a0-4386-b376-aee8b73c48ae`、`ses_d540e3d88ffeywYeLRUq26jvHG`；是否再现：是（12-03/12-04 兼容目标未达成，12-28 报「这个错误之前遇到过，怎么又出现了」，改造打包后运行仍报错）
- **复现步骤**：1) 在 Windows Server 2012 R2 上运行/安装 legacy 通道安装包；2) 执行 `node scripts/package-tauri.mjs --channel legacy`，观察是否报 `msedgewebview2.exe is missing` 或 `Legacy sidecar staging is missing the bundled Node 18 runtime`；3) 运行 0.1.66 版观察 `WebView2Error(WindowsError(Error { code: HRESULT(0x80070032), message: "不支持该请求。" }))`；4) 对比不同 Win2012 R2 机器的安装结果。
- **预期结果**：legacy 打包自动包含 WebView2 109 运行时与 bundled Node 18 sidecar；在 Windows Server 2012 R2 各机器上均可安装并启动，无 0x80070032 等不兼容错误，行为跨机器一致。
- **自动化覆盖**：`pnpm run check:win2012`、`apps/desktop/src/perf-optimizations.test.ts`（"detects Windows Server 2012 R2 (NT 6.3) and WebView2 109"）；待补自动化用例（原因：需真实 Win2012 R2 环境安装验收，本机无法覆盖）。

### UF-058 Win2012 legacy 版空间字段显示「大字段」、下拉框错位/不展示、右键 Web 菜单、查询历史为空
- **分类**：构建打包与平台兼容
- **影响范围**：[web]
- **来源**：Antigravity；反馈 3 次；2026-12-06 ~ 2026-12-07；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：否（同一会话连续反馈）
- **复现步骤**：1) 在 Windows Server 2012 R2 legacy 版查看含 WKT 与 geom 字段的查询结果；2) 检查空间字段是否在地图上渲染；3) 打开新建数据库连接等界面检查下拉框展示与位置；4) 鼠标右键检查是否弹出 Web 页面默认菜单；5) 查看「最近查询」、查询历史与收藏页。
- **预期结果**：WKT/geom 字段正常显示并渲染到地图，不显示「大字段」；下拉框正常展示且与选择框对齐；屏蔽 Web 页面原生右键菜单；执行过的查询写入最近查询，历史与收藏页不为空。
- **自动化覆盖**：待补自动化用例（原因：Win2012 legacy WebView2 109 功能回归需真实旧系统环境）。

### UF-059 打包失败与打包耗时过长（os error 1224、bat 脚本报错、10~15 分钟）
- **分类**：构建打包与平台兼容
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 7 次；2026-12-07 ~ 2026-12-29；会话 `c8514323-d639-4829-852d-5c96c4b69ff3`、`35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：是（按提速方案依次优化后打包仍耗时 10~15 分钟，且 bat 脚本多次报错）
- **复现步骤**：1) 执行 Tauri 打包，观察 `Failed to write binary file changes: ... (os error 1224)` 及 Updater 插件是否失效；2) 执行新增的打包 bat 脚本；3) 分别打包 Rust 版与 Web 版并计时。
- **预期结果**：打包不出现 os error 1224 与 bat 脚本失败，Updater 插件正常；Rust/Web 双端打包耗时恢复到原有水平，不退化到 10~15 分钟。
- **自动化覆盖**：待补自动化用例（原因：打包时长与 Windows 文件映射锁需真实构建环境基准测试）。

### UF-060 build_legacy_package.bat 不再生成安装包到 release-tauri\legacy
- **分类**：构建打包与平台兼容
- **影响范围**：[web]
- **来源**：Codex；反馈 1 次；2026-12-12 ~ 2026-12-12；会话 `01a269bd-6795-72d3-b150-16474ca7d7e0`；是否再现：否（明确为「之前都可以」的回归）
- **复现步骤**：1) 执行 `build_legacy_package.bat`；2) 检查 `release-tauri\legacy` 目录是否生成安装包。
- **预期结果**：脚本成功执行并在 `release-tauri\legacy` 下输出 legacy 安装包，与历史行为一致。
- **自动化覆盖**：待补自动化用例（原因：需 Windows 打包脚本端到端验收）。

### UF-061 桌面开发模式启动报错 ERR_PNPM_RECURSIVE_RUN_FIRST_FAIL
- **分类**：构建打包与平台兼容
- **影响范围**：[web]
- **来源**：Codex；反馈 1 次；2026-12-02 ~ 2026-12-02；会话 `01a236be-f8f4-7691-b2dc-627a349cf91d`；是否再现：否
- **复现步骤**：1) 在 `apps/desktop` 运行 `@db-studio/desktop@0.1.0 dev`（含 `build:preload`、vite/tsc/watch 与 `wait-on ... electron .`）；2) 观察是否以 Exit status 1 / `ERR_PNPM_RECURSIVE_RUN_FIRST_FAIL` 退出。
- **预期结果**：开发模式正常启动 Electron 桌面应用，不出现递归运行首个失败与 Exit status 1。
- **自动化覆盖**：待补自动化用例（原因：需真实桌面 dev 启动链路冒烟）。

### UF-062 子会话导致 apps/desktop/src 与 apps/desktop/electron 源码目录被删除
- **分类**：构建打包与平台兼容
- **影响范围**：[web]
- **来源**：OpenCode；反馈 1 次；2026-11-24 ~ 2026-11-24；会话 `ses_df4af5faaffeQ9uIr9WQZJQCZv`；是否再现：否（单次严重事故）
- **复现步骤**：1) 启动研究 Navicat 右键菜单的子会话；2) 子会话结束后检查 `F:\knowledgebase\db-connect\apps\desktop\src` 与 `apps\desktop\electron` 是否存在；3) 运行 `pnpm run typecheck` 与 `pnpm run build` 检查源码完整性。
- **预期结果**：任何子会话均不得删除或清空仓库源码目录；上述目录与 React/TypeScript 源码保持完整，构建与类型检查通过。
- **自动化覆盖**：待补自动化用例（原因：属仓库安全与工具权限规范，需禁止破坏性删除命令的门禁而非功能单测）。

## 性能与稳定性

### UF-063 界面卡死、点击与鼠标悬停均无任何响应（含模型设置→测试连接后）
- **分类**：性能与稳定性
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 5 次；2026-12-16 ~ 2026-12-27；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`de94e7ff-ddf6-43bb-8fef-d323c8bfbc4e`；是否再现：是（12-16 起多次卡死，12-27 Rust 版同样卡顿）
- **复现步骤**：1) 打开 DB Studio 后长时间闲置再返回，尝试点击界面；2) 进入「模型设置→测试连接」后再次操作；3) 观察鼠标悬停是否变色、点击是否有反应、文本能否选中；4) 在 Rust 版重复观察界面响应。
- **预期结果**：前端事件循环保持响应，闲置返回或测试连接后按钮悬停/点击/选中均正常，不出现界面存活但完全冻结。
- **自动化覆盖**：待补自动化用例（原因：前端事件冻结与长时闲置需桌面/WebView 端到端稳定性测试）。

### UF-064 前端交互性能卡顿（Citus 多表 SQL 补全输入卡顿、工具栏 hover 无响应、Win2012 tab 切换卡顿）
- **分类**：性能与稳定性
- **影响范围**：[web]
- **来源**：Antigravity；反馈 3 次；2026-12-07 ~ 2026-12-15；会话 `35632562-59a0-4386-b376-aee8b73c48ae`、`a538dc62-f794-403b-ad56-857e33b55e6f`；是否再现：是（多次反馈卡顿）
- **复现步骤**：1) 连接表非常多的 Citus 集群，在 SQL 编辑器逐字母输入并观察实时补全；2) 将鼠标移到 SQL 编辑器工具栏观察 hover 效果；3) 在 Windows Server 2012 R2 上切换多 tab 及在 SQL 编辑器与 GIS 交换之间切换。
- **预期结果**：大目录补全不阻塞输入（每键响应流畅），工具栏 hover 正常，Win2012 上 tab 与页面切换无明显卡顿。
- **自动化覆盖**：`apps/desktop/src/sql-completion.test.ts`（"filters Citus shard tables on large catalogs (>2000 tables) and queries fast"）、`apps/desktop/src/perf-optimizations.test.ts`；待补自动化用例（原因：hover 与 Win2012 实际响应时延需 UI 性能测试）。

### UF-065 tab 切换状态重置、执行过程无计时、连接列表无滚动条与结果渲染慢
- **分类**：性能与稳定性
- **影响范围**：[web]
- **来源**：Antigravity；反馈 7 次（A43 含 4 处同层次反馈及 A27 中 SQL 编辑器与 GIS 交换互切状态重置）；2026-12-07 ~ 2026-12-11；会话 `35632562-59a0-4386-b376-aee8b73c48ae`；是否再现：是（同会话多轮重复）
- **复现步骤**：1) 在 SQL 编辑器编写 SQL 后切换到 Mongo 文档或 GIS 交换，再切回；2) 在 GIS 交换执行导入导出后切走再切回；3) 执行 1 万条查询，观察执行中是否显示已耗时与结束后总耗时；4) 配置大量数据库连接后查看连接列表滚动条。
- **预期结果**：切换 tab 不丢失 SQL 草稿与导入导出状态；执行过程中实时显示已耗时；1 万条结果渲染不出现 6 秒级额外前端开销（数据库 3 秒、前端总计 9 秒）；连接列表有滚动条，连接信息不被遮挡。
- **自动化覆盖**：`apps/desktop/src/perf-optimizations.test.ts`（"keeps the active tab and recent inactive tabs untouched while trimming older tabs over budget"、"accumulates omittedRows when trimming an already-previewed result"）；待补自动化用例（原因：tab 状态保持与计时展示需 UI 测试）。

## 网络诊断与远程运维

### UF-066 远程 SSH/SFTP/FTP 连接失败、窗口切后台错位与文件列表 UI 异常
- **分类**：网络诊断与远程运维
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 4 次；2026-12-25 ~ 2026-12-26；会话 `160e0425-5d53-478f-9314-4534e6d98497`、`daa081e9-5af1-4624-9ee3-3b7bf71f7e0e`；是否再现：是（跨两日多会话持续反馈）
- **复现步骤**：1) 在 Rust 版将主窗口切到后台再切回，观察「编辑远程主机」窗口位置与宽度；2) 使用给定用户名、密码、主机与端口连接 SSH 与 FTP；3) 查看文件列表上传进度列、文件名与大小重叠及鼠标悬停光标；4) 在 Web 端查看本地目录列表。
- **预期结果**：窗口切后台再返回时「编辑远程主机」窗口位置与宽度不变；SSH/SFTP/FTP 按凭据正常连接；上传进度、大小与权限分列显示不重叠，鼠标光标正确；Web 端本地目录正常加载完成，不长期显示「正在加载中」。
- **自动化覆盖**：`apps/desktop/src/remote/remote-store.test.ts`、`packages/database/src/ssh-tunnel.test.ts`、`crates/netdiag/tests/integration_netdiag.rs`、`crates/remote-core/tests/docker_e2e.rs`；待补自动化用例（原因：窗口切后台位置与文件列表视觉需桌面 UI 测试）。

### UF-067 网络诊断功能迁移不全，接口调试等能力缺失
- **分类**：网络诊断与远程运维
- **影响范围**：[web+rust]
- **来源**：Antigravity；反馈 1 次；2026-12-30 ~ 2026-12-30；会话 `3046fd65-6f59-41de-a795-b56abf120fe8`；是否再现：否
- **复现步骤**：1) 打开迁移后的网络诊断模块；2) 对照完整调试版及 Reqx 可执行软件，检查「接口调试」等功能项；3) 在 Web 与 Rust 两端分别核对。
- **预期结果**：完整调试版的接口调试等能力已迁移并在双端可用，与 Reqx 对照无关键功能缺失。
- **自动化覆盖**：`crates/netdiag/tests/integration_netdiag.rs`、`apps/desktop/src/netdiag/http-url-utils.test.ts`；待补自动化用例（原因：功能清单对齐需双端功能验收）。

### UF-068 MVT 大瓦片经 Nginx 转发后被截断
- **分类**：网络诊断与远程运维
- **影响范围**：[web]
- **来源**：Antigravity；反馈 1 次；2026-12-30 ~ 2026-12-30；会话 `3046fd65-6f59-41de-a795-b56abf120fe8`；是否再现：否
- **复现步骤**：1) 在接口调试中请求体积较大的 MVT 瓦片，内网直连验证返回完整；2) 经 Nginx 转发同一请求；3) 对比响应字节数与解析结果。
- **预期结果**：Nginx 转发场景下大 MVT 瓦片不被截断，返回完整可用的 PBF 瓦片；若受代理缓冲/大小限制影响，界面给出明确诊断（含 Nginx 配置建议）。
- **自动化覆盖**：`test:integration:postgis-mvt`、`packages/shared/src/mvt.test.ts`；`crates/netdiag/tests/integration_netdiag.rs`；待补自动化用例（原因：需真实 Nginx 代理环境转发大瓦片验收）。

## 其他

### UF-069 测试覆盖不足、缺少真实数据库验收、测试报告存在 pending/fail 与门禁未通过
- **分类**：其他
- **影响范围**：[web+rust]
- **来源**：OpenCode；反馈 4 次；2026-12-21 ~ 2026-12-30；会话 `ses_d6e1f611dffe4kJ5P0BO1fkJ9M`、`ses_d540e3d88ffeywYeLRUq26jvHG`、`ses_d52609509ffeLjC0sck7Dv602F`；是否再现：是（贯穿 12-21 ~ 12-30 多会话）
- **复现步骤**：1) 运行全量单元与集成测试及未通过门禁的三项检查，查看测试报告中 pending/fail 条目；2) 检查是否基于本地 Docker 各类型测试数据库、矢量样例与大模型配置完成验收；3) 对「本地没有的数据库」核对测试执行方式。
- **预期结果**：全量测试与门禁无 pending/fail；覆盖本地 Docker 各引擎真实数据库、矢量样例与模型配置的验收结果可追溯；本用户反馈回归用例集每次改动后通过 `pnpm run test:regression-catalog` 校验。
- **自动化覆盖**：`pnpm run test`、`pnpm run typecheck`、`pnpm run test:integration:all`、`pnpm run test:regression-catalog`、`cargo test --manifest-path crates/Cargo.toml`。

### UF-070 对象浏览器「导入数据」误跳 GIS 导入矢量数据，应导入 CSV/Excel/JSON 并支持指定文件编码与自定义分隔符、继承右键节点 Schema
- **分类**：对象浏览器与连接管理
- **影响范围**：[web+rust]
- **来源**：用户直接反馈；反馈 2 次；2026-12-31；是否再现：是（Rust 原生版 `TreeAction::ImportTable` 直接切到 `GisExchangeMode::Import`，Web 版 `database:import-table` IPC 未实现；首轮修复后反馈分隔符不可自定义、从具体 Schema 的 Tables 节点右键仍要求手填目标 Schema）
- **复现步骤**：1) 在对象浏览器表节点或具体 Schema 的 Tables 节点右键选择「导入数据…」；2) 观察是否跳转到 GIS 交换页的「导入矢量数据」；3) 检查是否支持指定源文件编码（如 GBK/CP936、GB18030）与自定义分隔符；4) 检查目标 Schema 是否已按右键所在 Schema 自动固定。
- **预期结果**：「导入数据」应打开 CSV / TSV / TXT / XLSX / XLSM / ODS / JSON 文件并追加或新建关系表，提供源文件编码与分隔符（含自定义分隔符）选择，按所选编码与分隔符正确解析后写入目标表；目标 Schema 由右键树节点自动固定（表节点时目标表亦固定），表单标签与输入/选择框同一水平线垂直居中对齐，不应跳转到 GIS 矢量导入面板。
- **自动化覆盖**：`apps/desktop/src/parity-coverage.test.ts`（路由、双端编码选项、自定义分隔符、固定 Schema 与 `antd_form_label` 对齐）、`crates/app-native/src/table_file_import.rs` 单元测试 + `live_import_gbk_csv_into_postgis_table` / `live_import_custom_delimiter_csv_into_postgis_table` 真库用例、`scripts/run-full-tests.ps1`。
