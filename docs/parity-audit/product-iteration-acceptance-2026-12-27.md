# DB Studio 产品迭代验收记录

2026-12-27 · feat/product-iteration-roadmap · 07ae087 → eaa80ed · [web+rust]

**结论：暂不通过。** 依据[方案](../product-iteration-roadmap.md)逐项核查，19 项均缺少至少一项双端交付条件。建议保留开发分支，先补生产调用和端到端测试，再更新[功能清单](feature-inventory.md)中的“已交付”状态。

本报告只评价本轮新增路径。表中“未接入”指在该提交没有找到从桌面操作到新增逻辑的完整调用，不能据此推断旧功能不可用。代码位置以该提交为准。

## 优先阻断项

1. **恢复与取消。** Web 的 workspace-session.ts:196、234 定义保存和加载，生产代码未调用。SqlWorkbenchPage.tsx:84 导入任务仓库，未注册导出任务。原生 workbench_p1.rs:126–175 返回取消 ID，main.rs:21046 用 `let _` 丢弃。复验时并行启动导出与导入，取消一项、重启并核对另一项的真实产物和草稿。
2. **查询结果和地图数据未进入抽屉。** Phase3Launcher.tsx:120–158 将快照与要素初始化为空数组，仅监听 pin-result-snapshot 和 open-spatial-governance。全仓桌面源码未找到发送相应数据的事件。585–593 也未给空间抽屉传 onLocateFeature。复验必须从真实查询固定两份快照、导入地图并点击问题行反向定位，禁止以直接注入抽屉数据替代。
3. **Rust 原生端接入范围。** 分支在 app-native 只修改 main.rs、新增 workbench_p1.rs。新增的 analytics、spatial_governance、ops_intel 位于 storage-core，未找到原生端对这些模块的业务调用。需逐项提供原生入口和真实操作证据。
4. **跨连接状态。** OpsIntelDrawer.tsx:41–48 只用初次绑定初始化目标地址等表单值。Phase3Launcher.tsx:594 常驻挂载且未按连接重新挂载。存在切换连接后将旧值保存到新连接的风险。需用两个不同地址轮换验证。

## 逐项验收缺口

Web 路径相对 apps/desktop/src。Rust 端 B1–D5 均需补原生集成证据，以下列出可独立复验的 Web 缺口和首阶段双端情况。

| 编号 | 当前证据与需补齐的操作 |
| --- | --- |
| A1 | Web 有命令弹窗。原生 main.rs 中仅注册 7 个静态命令，缺连接、表、历史收藏的全键盘检索与打开 |
| A2 | 双端缺工作区存储与实际标签生命周期的衔接，需验证两个项目同名草稿和连接失效 |
| A3 | 双端有任务窗口，未见真实任务流入，原生取消返回值被丢弃 |
| A4 | Web 已接复制 IN，错误定位函数仅导入。需补真实报错跳转、收藏及原生操作证据 |
| B1 | 有结果对比函数和抽屉，缺查询结果固定操作到快照状态的事件 |
| B2 | 画像依赖 B1 同一快照源，需验证实际筛选后统计分母和图表联动 |
| B3 | ResultAnalysisDrawer.tsx:105 传递 previewSql 到编辑器，未将 boundSql、boundValues 一并送到驱动 |
| B4 | 抽屉提供 CSV 文本解析，未见 Parquet 拖入、执行查询与导出完整路径，关联也依赖 B1 |
| B5 | exchange-profiles.ts:64 定义保存函数，未见交换页调用，需覆盖换源和覆盖前重检 |
| C1 | 未见选择集合与表格、地图接通，定位回调缺失 |
| C2 | SpatialGovernanceDrawer.tsx:51 起读取手填 BBox，缺地图绘制到 SQL 的路径 |
| C3 | 质检直接读取 features，缺真实要素输入及问题定位。零输入须与检查无异常区分 |
| C4 | 有修复预览，缺真实来源变更校验、提交、失败状态和同批次复检 |
| C5 | spatial-templates.ts 未见生产调用，需通过内嵌 Harness 换源重跑 |
| D1 | OpsIntelDrawer.tsx:131–155 插入监控 SQL 草稿。需证明真实采集、权限错误、轮询停止与锁链展示 |
| D2 | 有手动网络诊断，缺连接失败联动及目标切换验证，见阻断项 4 |
| D3 | 抽屉用下拉框指定上下文类型，未见四处业务入口自动带入选区、错误或地图问题并发送 |
| D4 | reusable-workflow.ts 未见生产调用，需验证在真实执行器修改上游、重审批和中断重跑 |
| D5 | OpsIntelDrawer.tsx:98–109 导出时质检规则固定为空，未传布局。缺导入冲突预览与合并界面 |

## 工程验证

- 全仓 pnpm run test 首次在沙箱内访问 ClickHouse、Elasticsearch、Trino 超时。核对三个本地 Docker 测试容器均健康后，在沙箱外重跑通过，合计 1,029 项通过、15 项跳过。
- Chrome + Playwright 在 Vite 页面使用模拟 window.dbStudio 接口（空连接、空结果），按 Ctrl+K 搜索空间治理、快照、监控，均能打开对应抽屉。空输入点击“运行质检”显示“质检完成：检查 0 条要素，发现 0 项问题”。快照页面提示去查询工具栏固定两个快照。监控页面提供插入 SQL 草稿，D4 页签为“工作流说明”。该验证仅覆盖渲染与交互，未验证 Tauri IPC 或 Rust 原生窗口。未注入接口时普通浏览器缺少桌面宿主，无法独立启动。

- pnpm run typecheck 通过。桌面 Vite 构建到临时目录通过，有大文件提示。保留已有 dist/renderer/index.html 改动。
- 桌面 Vitest 32 文件、164 项通过，其中 phase1–4 共 4 文件、23 项通过。新增测试主要覆盖函数和存储状态，不能证明界面绑定。
- cargo test -p storage-core 通过，cargo check -p app-native 通过，有 3 条警告。均使用 crates/Cargo.toml。
- check:win2012 检查已有 db-studio-desktop.exe 通过。未确认该二进制对应本提交，未在 Server 2012 R2 运行。
