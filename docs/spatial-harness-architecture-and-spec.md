# Spatial Harness 架构设计与产品规格说明书（SSOT）

> **文档定位**：本文件为 `db-studio` / `db-studio-next` 及独立形态 `gis-agent-standalone` 升级为 **独立产品级 GIS AI Agent（Spatial Harness）** 的唯一事实来源（Single Source of Truth）。  
> **适用对象**：多 Agent 并行研发团队（需求分析 Agent、产品 Agent、UI/UX 设计 Agent、Rust 共享内核开发 Agent、Web/Rust 双端前端开发 Agent、测试与评测 Agent、验收审查 Agent）。  
> **版本**：v1.0  
> **日期**：2026-12-24  

---

## 1. 产品愿景、核心理念与红线约束

### 1.1 从“辅助抽屉”到“独立空间智能工作台”
当前项目已具备扎实的底层 GIS 算子（矢量、栅格、PostGIS 下推、高清出图）与基础 Agent 护栏（句柄隔离、L1/L2/L3 审批），但整体仍停留在“数据库工具附带的辅助对话抽屉 + 单次问答（One-Shot Run）”形态。

本方案通过引入 **Spatial Harness**，将其升级为一个能够**端到端交付空间分析与制图成果**的独立产品级桌面 GIS AI Agent：

> **核心理念**：Coding Harness 用“编译器 + 单元测试”驯服大模型；**Spatial Harness 用“空间感知 + 坐标系物理法则 + 拓扑/视觉验证闭环 + 三层执行阶梯 + 三层多轮记忆”驯服大模型。**

用户全流程体验统一为：**拖入/挂载数据 → 自然语言提需求 → 实时看地图与轨迹演化 → 遇错自动自愈或一句追问断点续跑 → 输出高清专题图并一键固化为本地 GP 模板。**

### 1.2 不可突破的工程红线（所有 Agent 必须遵守）
1. **零外部强依赖**：普通用户无需安装 Python、ArcGIS、Docker 或外部空间数据库即可开箱完成全流程分析与出图。
2. **严格沙箱与作用域隔离**：禁止向模型开放裸 Shell 或任意文件系统读写；所有数据访问必须通过已授权的 `LayerHandle` / `ConnectionId`。
3. **双端架构与范围标注（遵循 `AGENTS.md`）**：
   - **`[shared]` 共享内核**：`crates/gis-core`、`crates/gis-agent`、`crates/map-export`（核心确定性逻辑优先下沉 Rust 共享层，严禁双端逻辑漂移）。
   - **`[web]` 版本（Rust + React / Tauri）**：`apps/desktop`、`apps/gis-agent-standalone`、`packages/gis-agent`、`packages/gis-agent-ui`、`src-tauri`、`crates/gis-node`。必须保留更保守的预览行数/顶点数上限（如默认 `1,000 行 / 16 MiB`），大结果集走抽稀或流式导出，并保持 Windows Server 2012 R2 `legacy` 通道兼容。
   - **`[rust]` 版本（纯 Rust GPU 原生版）**：`crates/app-native`（`eframe` + `egui` + `wgpu`）、`crates/db-core`、`crates/ai-core`。允许更高的预览密度与原生 GPU 绘制性能。
   - **构建红线**：禁止在 `crates/Cargo.toml` 将 `[profile.release]` 改为 `lto = true`；保持 `[profile.release.build-override]` 中 `strip = "none"`。

---

## 2. 总体架构全景（7 大核心模块 + 3 项工程补全底座）

为支撑多 Agent 并行研发与工业级可靠性，在原有 7 大产品核心能力基础上，补齐 **统一协议契约（#8）**、**离线空间评测台架（#9）** 与 **工程容错底座（#10）**，形成完整的 10 模块 Spatial Harness 体系：

```mermaid
flowchart TB
    subgraph UI["#7 独立产品级三栏工作台 UI (Web/Standalone & Rust App-Native)"]
        L["左栏: 多会话 / 挂载资产+Manifest / GP模板库"]
        C["中栏: 轨迹卡片流 / 行内审批 / 断点续跑 / @句柄输入"]
        R["右栏: 活地图(卷帘/点选) | 血缘DAG | 属性表 | 出图预览"]
    end

    subgraph MEMORY["#4 多轮三层记忆与断点续跑状态机"]
        M1["Turn Memory (精简意图与纠偏)"]
        M2["Spatial Handle Registry (图层句柄与血缘DAG)"]
        M3["Failure Frame (Paused-on-Error 现场快照)"]
    end

    subgraph HARNESS["Spatial Harness 核心运行时 (#8 统一契约 & #10 容错底座)"]
        P["#1 空间感知层 Spatial Manifest"]
        G["#2 空间物理护栏 Pre-flight Guardrails"]
        V["#2 空间验证与视觉闭环 Post-flight Verifier"]
        GP["#5 血缘剪枝 -> 编译为本地 GP 模板"]
    end

    subgraph EXEC["#3 三层执行阶梯 + #6 专题出图引擎"]
        T1["Tier 1: 原生确定性算子 (gis-core / vector / raster)"]
        T2["Tier 2: 嵌入式空间SQL (内存引擎 / PostGIS下推)"]
        T3["Tier 3: AI生成沙箱微算子 (QuickJS/Rhai/WASM)"]
        T4["#6 高清出图与智能配图 (crates/map-export)"]
    end

    EVAL["#9 离线空间评测与回归台架 Spatial Eval Harness"]

    UI <--> MEMORY
    MEMORY <--> HARNESS
    P --> G --> EXEC --> V
    V -- "不通过: 自愈重试或挂起Paused-on-Error" --> MEMORY
    V -- "通过: 注册新句柄并联动右栏画布" --> M2
    M2 --> GP
    EVAL -. "确定性空间断言回归验证" .-> HARNESS
```

---

## 3. 十大模块详细规格说明

### 模块 1：空间感知层（Spatial Perception & Spatial Manifest）`[shared]`
大模型无法直接理解海量坐标文本。每次用户挂载本地文件、授权 PostGIS 表，或流水线产出新的中间句柄时，Harness 自动在毫秒级生成紧凑的 **Spatial Manifest（空间指纹）** 注入模型上下文：
- **基础物理画像**：数据源类型（矢量/栅格/PostGIS 表）、CRS/EPSG 编号、坐标单位（`degree` / `meter` / `unknown`）、BBox 范围、几何类型分布、要素总数、空几何与非法几何计数、字符编码状态。
- **字段统计画像**：字段名、类型、空值率、离散字段 Top-K 枚举值、数值字段 min/max/分位数（用于自动过滤条件与专题分级设色）。
- **跨图层空间关系矩阵（关键）**：当会话内存在 `>= 2` 个活跃句柄时，自动计算两两之间的 **SRID 一致性** 与 **BBox 相交状态**；若完全不相交或坐标系不同，直接在 Manifest 顶部写入显式预警（如 `WARNING: @in_a(EPSG:4326) 与 @in_b(EPSG:3857) 坐标系不一致且 BBox 不相交`）。

### 模块 2：空间物理护栏与验证闭环（Spatial Guardrails & Verifier）`[shared]`
在现有权限审批（L1/L2/L3）和路径隔离基础上，增加 **空间物理法则** 的前后置双校验：

1. **Pre-flight 空间物理护栏（执行前拦截）**：
   - **单位/投影守卫**：对地理坐标系（如 `EPSG:4326`）直接调用米级几何算子（`buffer`、`area`、`distance`、`simplify`）时，自动拦截并返回结构化纠偏建议（先重投影至合适投影坐标系，或改用 PostGIS `geography`）。
   - **空叠加预警**：执行 `clip` / `intersect` / `spatial_join` 前先做 BBox 快速相交检测，不相交则阻断白算，直接反馈双方 BBox 与 SRID 差异。
   - **双端体量熔断**：根据顶点总数、栅格像元数或 PostGIS `EXPLAIN` 预估代价，按 `web` / `rust` 不同阈值决定直接预览、自动抽稀，或强制流式落盘。
2. **Post-flight 空间验证器（执行后验收）**：
   - **确定性空间断言**：检查输出要素数是否异常（骤降为 0、或笛卡尔积导致暴涨超过阈值）、几何合法率（`ST_IsValid` / 自相交 / 碎面比例）、CRS 是否意外丢失、新增目标字段是否全空或含 `NaN`。
   - **Visual-in-the-Loop（视觉闭环质检）**：对关键叠加结果或出图初稿，调用 `crates/map-export` 无头渲染低分缩略图，可交由多模态模型做视觉合理性检查（是否偏出画幅、注记压盖、裁剪异常），或直接呈现给用户验收。

### 模块 3：三层执行阶梯（3-Tier Execution Ladder）`[shared]` + `[web+rust]`
彻底解决“固定算子不够用”与“不能开放裸 Python/Shell”的矛盾，对用户完全透明（用户只说自然语言），由 Harness 路由 AI 优先选用最稳、最快的执行层：

| 层级 | 定位 | 底层实现 | 适用场景 | 占比 |
| :--- | :--- | :--- | :--- | :--- |
| **Tier 1 原生算子** | 确定性重计算 | 现有 `crates/gis-core`、`vector_tools`、`raster_tools` | 重投影、叠加、缓冲、融合、地形、等高线、分区统计、格式转换 | ~70% |
| **Tier 2 嵌入式空间 SQL** | 声明式胶水层 | 本地无库走内嵌内存引擎（DuckDB Spatial / SpatiaLite / GDAL SQLite 方言）；有库自动下推 PostGIS | 复杂条件过滤、多表关联、窗口函数排名、分组统计、常规加权打分 CTE | ~20% |
| **Tier 3 沙箱微算子** | 受控自定义算法 | AI 按用户大白话生成受限微函数，在内置无 IO/无网络沙箱（QuickJS / Rhai / WASM）中执行 | 定制几何形态指标、行业专有打分公式、条件迭代规则；可选 MCP 外挂外部 Python/GP 服务 | ~10% |

**Tier 3 安全约束**：仅暴露只读属性访问、有限几何原语（`area`, `perimeter`, `length`, `centroid`, `bbox`, `distanceTo`）与新字段写入；强制单要素/批处理超时与内存上限；执行完毕必须通过 Post-flight Verifier 验收，报错自动回传 AI 修复。

### 模块 4：多轮三层记忆与断点续跑状态机（3-Layer Memory & Resumable State）`[shared]`
将现有“单次 Run 独立消息”升级为 **Session 级持久化状态机**：

1. **三层记忆结构**：
   - **Turn Memory（意图与纠偏记忆）**：跨轮次保留压缩后的用户约束、偏好与纠偏记录（升级现有 `trimToolHistory` 为跨 Run 摘要）。
   - **Spatial Handle Registry（活的工作台状态）**：维护会话内所有原始输入与中间产物句柄（`@in_*`, `@t1_*`, `@t2_*`）及其血缘父子关系（`parent_handles`、`step_id`、`status`），每轮自动注入 System Context。
   - **Failure Frame（失败现场快照）**：单步失败不再终止会话，而是进入 **`Paused-on-Error`** 挂起态，完整保留前序所有已成功产出的中间图层句柄、当前失败步骤参数、精确错误栈与剩余待执行步骤。
2. **双恢复路径**：
   - **受控自愈（Bounded Self-Repair）**：对明确可修复的确定性错误（编码乱码、拓扑非法、SRID 不匹配、字段名拼写），在重试预算内（默认 `<= 2` 次）由 AI 自动插入修复步骤并续跑。
   - **人工接管续跑/分叉（HITL Resume & Branch）**：超出预算或涉及业务歧义时，停留在挂起态等待用户指令；用户一句话即可从断点续跑，或指定任意历史 `@handle` 分叉重跑，绝不浪费前序计算。

### 模块 5：血缘剪枝与本地 GP 模板编译（Compile-to-GP Workflow）`[shared]`
打通探索态（Agentic）与生产态（Deterministic GP Service）：
- 用户在多轮试错后验收满意，点击“固化为 GP 模板”。
- Harness 沿着最终交付句柄的 `parent_handles` **反向回溯血缘 DAG**，自动剪枝丢弃中间失败或作废的试错步骤。
- 将干净步骤（兼容 Tier 1 原生算子 + Tier 2 空间 SQL + Tier 3 微算子 + 模块 6 出图规范）参数化并编译为标准工作流定义（对齐并扩展现有 `packages/gis-agent/src/templates.ts` 与 Rust `PipelineTemplate`）。
- 下次换新数据运行时，走确定性本地引擎批处理，**零大模型 Token 消耗、零幻觉、秒级复现**。

### 模块 6：专题制图与高清出图能力（Cartography & High-Res Map Export）`[shared]`
将现有 `crates/map-export`（`spec.rs`、`layout.rs`、`tile.rs`、`vector.rs`、`font.rs`、`job.rs`、`writer/`）与底图能力正式封装为 Spatial Harness 的一等工具集：
- **核心工具接口**：
  - `map_auto_style`：基于目标句柄的 Spatial Manifest（字段类型与分位数/自然断点），由 AI 生成合理的符号化配置（分级设色、唯一值、热力、标注字段与配色方案）。
  - `map_render_preview`：快速生成低分辨率无头快照（PNG），用于对话流缩略图与 Visual-in-the-Loop 视觉质检。
  - `map_export_highres`：根据完整 `MapExportSpec`（图层叠加顺序、底图 XYZ、标题、图例、比例尺、指北针、DPI、纸张尺寸），异步渲染并导出高清 PNG / PDF / SVG。
- **多轮视觉微调**：支持用户针对当前 `MapExportSpec` 连续自然语言修改（“换深色底图”、“标题字号加大”、“高亮得分 > 80 的区域”），仅做增量 Diff 更新并重新出图。

### 模块 7：独立产品级三栏工作台界面（Spatial Agent Workspace UI）`[web+rust]`
对标 **Codex 桌面版 / ChatGPT Canvas / DeepSeek Harness**，将 GIS AI 从窄抽屉升级为独立三栏空间工作台，同时支持作为 `db-studio` / `db-studio-next` 的顶层一级模式与 `apps/gis-agent-standalone` 独立桌面产品发布：

1. **左栏（Session & Asset Rail）**：
   - 多会话任务历史列表（切回即完整恢复图层、视角、轨迹与断点）。
   - 当前会话已挂载数据源 + Spatial Manifest 快捷状态胶囊（一键展开体检详情）。
   - 本地 GP 模板库入口。
2. **中栏（Structured Trajectory Stream）**：
   - **结构化执行步骤卡**（可折叠）：标明执行层级（T1/T2/T3/出图）、输入输出句柄、耗时、Guardrail/Verifier 徽章。
   - **行内审批卡 & `Paused-on-Error` 续跑卡**：展示清晰诊断 + 一键快捷动作（自动修复 / 改参重跑 / 分叉）。
   - **行内地图缩略图卡**：点击联动右栏画布定位。
   - **增强输入框**：支持 `@handle` 自动补全引用、拖拽挂文件、探索模式/GP 模板模式切换、实时停止/取消按钮。
3. **右栏（Live Spatial Workbench Canvas，4 大实时联动 Tab）**：
   - **地图视图（Map Canvas）**：底图 + 实时图层渲染、图层显隐、**前后卷帘对比（Swipe Diff）**、**地图点选/框选要素直接回填为中栏对话上下文**。
   - **流水线血缘图（Pipeline DAG）**：可视化展示多步处理节点与分支，点击任意历史节点可预览该步快照，一键触发“编译为 GP 模板”。
   - **属性与统计表（Table & Stats）**：分页查看任意句柄属性表与字段分布统计。
   - **出图排版预览（Print Layout）**：实时预览 `map-export` 成品版面并触发高清导出。

### 模块 8：统一协议契约与可观测性（Frozen Protocol & Telemetry）`[shared]`
为保证多 Agent 并行开发不发生接口漂移，所有端与模块必须严格遵循统一的 JSON/Serde 契约（由 Rust 共享 crate 导出权威 Schema，TS 端对齐生成类型）：

```ts
// 1. 空间指纹契约 (SpatialManifest)
export interface SpatialManifest {
  handleId: string;                     // 如 "@in_parcels", "@t1_reproj"
  sourceKind: "vector_file" | "raster_file" | "postgis_table" | "temp_layer";
  crs: { epsg?: number; wkt?: string; unit: "degree" | "meter" | "unknown" };
  bbox: [number, number, number, number]; // [minX, minY, maxX, maxY]
  geometryType?: string;
  featureCount?: number;
  invalidGeometryCount?: number;
  nullGeometryCount?: number;
  encoding?: { detected: string; suspicious: boolean };
  fields: Array<{
    name: string;
    dataType: string;
    nullRate: number;
    sampleValues?: unknown[];
    stats?: { min?: number; max?: number; quantiles?: number[] };
  }>;
  crossLayerWarnings?: string[];        // 与会话内其他图层的 SRID/BBox 冲突预警
}

// 2. 空间护栏与验证报告契约
export interface GuardrailDecision {
  action: "allow" | "warn" | "require_approval" | "block_with_hint";
  approvalLevel?: "L1" | "L2" | "L3";
  ruleCode: string;                     // 如 "CRS_METRIC_ON_4326", "BBOX_DISJOINT"
  message: string;
  suggestedFix?: string;
}

export interface VerifierReport {
  passed: boolean;
  checks: Array<{
    name: string;                       // "feature_count" | "geometry_valid" | "crs_preserved" | "visual_qa"
    status: "pass" | "warn" | "fail";
    detail: string;
  }>;
  previewImagePath?: string;            // 轻量无头快照路径
}

// 3. 失败现场快照与断点续跑契约
export interface FailureFrame {
  failedStepId: string;
  stepTitle: string;
  tier: "T1_NATIVE" | "T2_SPATIAL_SQL" | "T3_MICRO_OP" | "MAP_EXPORT";
  inputHandles: string[];
  params: Record<string, unknown>;
  errorCode: string;
  errorMessage: string;
  preservedHandles: string[];           // 前序已成功保留的中间句柄
  remainingStepIds: string[];
  autoRepairAttempts: number;
}

// 4. 统一流式事件契约 (HarnessEvent)
export type HarnessEvent =
  | { type: "manifest_ready"; manifest: SpatialManifest }
  | { type: "step_started"; stepId: string; tier: string; title: string; inputHandles: string[] }
  | { type: "guardrail_triggered"; stepId: string; decision: GuardrailDecision }
  | { type: "step_verified"; stepId: string; outputHandle?: string; report: VerifierReport }
  | { type: "paused_on_error"; frame: FailureFrame }
  | { type: "map_preview_ready"; stepId: string; imagePath: string; specSummary?: string }
  | { type: "turn_completed"; turnId: string; summary: string; activeHandles: string[] };
```

**可观测性与审计（Telemetry）**：每次会话自动落盘结构化 NDJSON 轨迹（包含模型耗时、Token 消耗、每步算子耗时、护栏拦截次数、自愈成功率），支持离线回放排查。

### 模块 9：离线空间评测与回归台架（Spatial Eval Harness）`[shared]`
测试与验收 Agent 必须基于确定性空间断言对模型、Prompt 和算子变更进行量化回归，禁止仅凭主观对话观感验收：
- **标准评测题库（首批建议 20–30 个场景）**：
  1. 坐标系陷阱题（4326 直接做米级缓冲 / 跨 SRID 叠加）。
  2. 数据脏乱差题（GBK 编码乱码、自相交非法多边形修复、重复要素清洗）。
  3. 多步 GP 复合题（选址分析：重投影 → 缓冲 → 擦除 → 叠加 → 分区统计 → 排序）。
  4. Tier 2 空间 SQL 题（无外部数据库下的多表空间关联与窗口函数统计）。
  5. Tier 3 自定义算法题（自然语言描述分段衰减打分与几何细长度惩罚）。
  6. 多轮纠偏与断点续跑题（模拟第 3 步失败后人工追问续跑，校验前 2 步未被重算且最终结果正确）。
  7. 专题制图与高清出图题（校验 `MapExportSpec` 合法性、导出文件非空、关键要素落在画幅内）。
- **核心量化指标**：任务端到端通过率、空间几何 IoU / 要素数精确匹配率、非法几何拦截率（目标 100%）、平均步数与 Token 成本、自愈成功率。

### 模块 10：工程容错、数据治理与双端性能规范 `[shared]` + `[web+rust]`
- **编码与脏数据容错**：挂载本地矢量时自动检测字符编码异常，并在 Manifest 中提示一键转码修复。
- **可取消与资源回收**：任意长耗时算子、SQL 查询、沙箱微函数与高清出图均必须响应 `CancellationToken`，取消或关闭会话时安全回收子进程与过期临时目录。
- **会话持久化**：支持将 Session（含三层记忆、句柄元数据、DAG 血缘、`MapExportSpec`）序列化至本地 SQLite/JSON，重启应用后可无损继续。

---

## 4. 多 Agent 并行开发协作矩阵

为避免多 Agent 并行工作时出现需求理解偏差、接口冲突或重复造轮子，按角色划分清晰的 **职责边界、输入输出与交接门禁**：

| Agent 角色 | 核心职责 | 主要产出与操作目录 | 依赖与交接门禁 |
| :--- | :--- | :--- | :--- |
| **1. 需求分析 Agent (BA)** | 将本 SSOT 拆解为按里程碑（P0/P1/P2）排列的 User Stories、边界条件清单与异常场景表 | `docs/spatial-harness/requirements-p0-p2.md` | 冻结业务场景与异常边界，交付给 PM 与 QA |
| **2. 产品规划 Agent (PM)** | 定义三栏工作台交互流程、审批/续跑文案规范、GP 模板生命周期与双端差异化策略 | `docs/spatial-harness/prd-workspace-ui.md` | 基于 BA 需求输出 PRD，交付给 Design 与前端开发 |
| **3. UI/UX 设计 Agent (Design)** | 输出三栏工作台布局规范、步骤卡/断点卡/Manifest 胶囊组件设计、卷帘对比与 DAG 视觉稿/交互原型 | `docs/spatial-harness/ui-spec/`（含可交互原型） | 与 PM 对齐交互状态机，冻结组件 Props 与事件契约 |
| **4. 共享内核开发 Agent (Rust Core)** | 实现 `#1 空间感知`、`#2 物理护栏与验证器`、`#3 三层执行引擎`、`#4 状态机与记忆`、`#5 GP 编译`、`#6 map-export 工具化`、`#8 Schema 契约` | `crates/gis-core`、`crates/gis-agent`、`crates/map-export`、`crates/gis-node` | **最先冻结 `#8` 契约结构体与事件枚举**；所有改动需同时跑通 `gis-core`、`gis-node`、`app-native`、`src-tauri` 检查 |
| **5. Web/Standalone 开发 Agent** | 升级 `packages/gis-agent` 适配层与 `packages/gis-agent-ui` 三栏工作台，打通 `apps/desktop` 与 `apps/gis-agent-standalone` | `packages/gis-agent`、`packages/gis-agent-ui`、`apps/desktop`、`apps/gis-agent-standalone` | 严格消费冻结的 `#8` 契约；守住 WebView 预览阈值与 Server 2012 R2 兼容检查 |
| **6. Rust 原生端开发 Agent** | 在 `crates/app-native`（`egui` + `wgpu`）落地三栏 Spatial Agent 模式、活地图卷帘/点选回填与出图预览 | `crates/app-native` | 与 Web 端共享同一套 `crates/gis-agent` 核心状态机与语义 |
| **7. 测试与评测 Agent (QA & Eval)** | 搭建 `#9 Spatial Eval Harness`，编写单元测试、双端集成测试与 20+ 真实 GIS 回归用例 | `tests/spatial-harness-eval/`、`crates/gis-agent` tests、`packages/gis-agent` tests | 在功能合入前并行准备测试数据集与空间断言脚本 |
| **8. 验收审查 Agent (Reviewer)** | 对照本 SSOT 与 `AGENTS.md` 执行双端一致性审计、安全红线检查、Eval 指标验收与构建验证 | `docs/parity-audit/` 验收报告 | 所有构建命令 + Eval 门禁全绿方可放行里程碑 |

### 并行开发“防撞车”协作铁律
1. **Contract First（契约先行）**：在任何并行开发启动前，由 Rust Core Agent 率先提交冻结版 `#8 协议契约`（Rust types + 生成的 TS types），Web/Rust 前端和 QA Agent 全部基于契约 Mock 并行开工。
2. **目录所有权隔离**：Rust Core 不直接改 React UI；Web Agent 不修改 `crates/app-native`；共享协议变更必须走 PR/评审并同步更新双端。
3. **单步小闭环合入**：每个子任务按 `feat(shared):` / `feat(web):` / `feat(rust):` 提交，禁止攒巨型分支最后联调。

---

## 5. 分期落地路线图与验收标准（DoD）

### Phase 0（P0）：空间闭环与可续跑底座（最先出体感）
- **范围**：
  - 冻结 `#8 协议契约`（Rust + TS 对齐）。
  - 落地 `#1 空间感知层（Spatial Manifest + 跨图层预警）`。
  - 落地 `#2 物理护栏（4326 米级拦截 + BBox 不相交预警）` 与 `Post-flight 基础空间校验`。
  - 落地 `#4 多轮三层记忆 + Paused-on-Error 断点续跑`。
  - 落地 `#7 三栏工作台骨架`（左栏会话+资产 Manifest、中栏结构化步骤卡+续跑卡、右栏活地图与属性表）。
- **P0 验收标准（DoD）**：
  - 故意输入 `EPSG:4326` 图层要求做 500 米缓冲，Harness 100% 拦截并引导重投影成功。
  - 模拟 4 步任务在第 3 步失败后，前 2 步句柄完整保留，用户追问一句即可从第 3 步续跑完成。
  - 切换历史会话可恢复图层与上下文。

### Phase 1（P1）：能力上限突破与端到端出图交付
- **范围**：
  - 落地 `#3 Tier 2 嵌入式空间 SQL 引擎`（无库内存执行 + PostGIS 自动下推）。
  - 落地 `#3 Tier 3 AI 生成沙箱微算子`（自然语言生成受控函数 + 超时/内存隔离 + 报错自愈）。
  - 落地 `#6 map-export 专题制图与高清出图工具` + 右栏出图排版预览 Tab + 多轮样式微调。
  - 落地 `#5 血缘 DAG 视图与一键编译为本地 GP 模板`（对接 `templates.ts` / `PipelineTemplate`）。
- **P1 验收标准（DoD）**：
  - 无外部数据库、无 Python 环境下，能通过自然语言完成“多图层叠加 + 自定义规则打分 + 自动分级设色 + 导出 300 DPI 带图例/比例尺/指北针高清图”全流程。
  - 该流程可一键固化为本地 GP 模板，换新数据后零 LLM 调用确定性复现。

### Phase 2（P2）：视觉闭环、评测台架与独立产品发布
- **范围**：
  - 落地 `#2 Visual-in-the-Loop`（低分快照自动送多模态模型做空间/版面质检）。
  - 落地 `#7 右栏地图卷帘对比（Swipe Diff）与图上点选/框选反哺对话`。
  - 落地 `#9 Spatial Eval Harness`（20+ 场景自动化回归套件与 CI 指标看板）。
  - 完成 `apps/gis-agent-standalone` 与 `db-studio-next` 原生版双端功能齐平与打包验收。
- **P2 验收标准（DoD）**：
  - Eval 套件端到端通过率达标，非法空间操作拦截率 100%。
  - 双端验证命令全部通过：
    - Web 端：`pnpm run typecheck`、`pnpm run build`、`pnpm run test`、`pnpm run check:win2012`
    - Rust 端：`cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p gis-agent -p map-export -p app-native`
    - Tauri 共享验证：`cargo check --manifest-path src-tauri/Cargo.toml`
