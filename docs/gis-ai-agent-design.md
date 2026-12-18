# DB Studio GIS AI Agent 与空间分析扩展设计文档

> **适用仓库**：`younggis/db-studio`（Tauri 2 + TypeScript Monorepo）
> **文档状态**：已落地核心能力及一期可插拔 / 独立运行架构
> **涉及模块**：`packages/gis`、`packages/gis-agent`、`packages/gis-agent-ui`、`packages/ai`、`packages/database`、`apps/desktop`、`apps/gis-agent-standalone`、`apps/cli`

## 1. 背景、定位与设计目标

`db-studio` 当前已通过 `packages/gis`（`GdalService`）实现了面向 Shapefile、GeoJSON、KML、MapInfo TAB、GeoPackage 的数据集检查、属性预览、几何合法性校验、编码修复、格式互转及 PostgreSQL/PostGIS、SQLite/SpatiaLite 双向 ETL，且原生具备 `OgrProgress` 进度回调、`AbortSignal` 任务取消和 `GisOperationReport` 警告机制。同时，Windows 安装包随包分发 GDAL/OGR 与 PROJ，具备“零 Python、零 Docker 开箱即用”的轻量优势。

但在 GIS 数据交换场景下，当前仍存在两块核心缺口：
1. **缺少自然语言编排与自动化处理能力**：用户完成多步数据清洗、格式转换、库表入库时仍需手动逐项配置。
2. **缺少矢量空间分析（Geoprocessing）能力**：`GdalService` 目前聚焦于 ETL，尚未提供对标 QGIS / ArcGIS 的裁剪、相交、缓冲、空间连接、融合、几何统计等空间分析算子。

### 1.1 核心设计目标

- **先选文件，再对话（强作用域约束）**：用户必须先在 GIS 数据交换工作区显式选定 1 个或多个矢量文件（或数据库空间表），Agent 仅能在该会话工作集内读取与计算，彻底隔离无关磁盘路径与敏感凭据。
- **复用成熟 Harness，封闭底层权限**：将现有 Agent Harness（默认内置 TS Harness，同时兼容 Codex 等外部 Agent 通过 MCP 挂载）作为编排大脑，禁用其原生 Shell 与通用文件系统工具，仅暴露 `db-studio` 受控工具集。
- **补齐高频矢量空间分析能力**：在不引入 Python/GeoPandas/QGIS Core 等重型运行时的前提下，复用随包 GDAL/OGR（SQLite/SpatiaLite/GEOS）与 PostGIS 下推，覆盖约 85% 的日常矢量空间分析需求。
- **全流程实时介入（Human-in-the-Loop）**：执行前提供可编辑参数确认卡片，异常/歧义时自动挂起询问，执行中支持随时中断（`AbortSignal`）与步间暂停纠偏，执行后自动核验指标。
- **全链路可观测（双层日志体系）**：上层提供业务级流程时间线（状态、进度、要素数变化），下层提供技术级实时日志控制台（脱敏 `ogr2ogr` 参数、SQL、警告、原始 stderr），并支持导出复现命令。

### 1.2 非目标（MVP 阶段明确边界）

- 不引入 Python 解释器、GeoPandas 或 QGIS Core 依赖，保持单安装包体量与 `package:legacy`（Windows Server 2012 R2 / WebView2 109 / Node 18）兼容。
- 不向大模型开放任意本地 Shell 执行或全局文件系统读写权限。
- 不在首期覆盖专业制图排版、复杂三维网络拓扑分析或全套栅格水文分析。

## 2. 总体架构与仓库模块映射

### 2.1 系统架构与数据流

```mermaid
flowchart TB
    subgraph Desktop["apps/desktop (前端工作台)"]
        WS["工作集选择器<br/>选定矢量文件 / PostGIS 表"]
        Chat["AI 对话与可编辑确认卡片"]
        Obs["双层可观测面板<br/>流程时间线 + 实时日志控制台"]
    end

    subgraph Sidecar["apps/tauri-sidecar (本地调度与安全边界)"]
        SM["SessionManager<br/>SessionScope / 临时工作区管理"]
        Gate["ApprovalGate & AbortRegistry<br/>审批挂起 / 改参 / AbortSignal 控制"]
        Bus["AgentEventBus<br/>统一 AgentRunEvent 事件流"]
    end

    subgraph AI["packages/ai (Agent 编排层)"]
        Adapter["GisAgentEngine 统一适配接口"]
        TSHarness["内置 TS Harness<br/>DeepSeek / OpenAI 兼容模型"]
        MCP["本地 MCP Server<br/>供 Codex CLI/SDK 挂载"]
        Guard["ScopeGuard & 凭据注入层<br/>句柄校验 / 伴随文件组 / 脱敏"]
    end

    subgraph Core["核心执行引擎"]
        GIS["packages/gis<br/>GdalService (ETL) + AnalysisService (SpatiaLite/GEOS)"]
        DB["packages/database<br/>PostGIS / SpatiaLite 空间 SQL 下推"]
    end

    WS -->|"注册工作集"| SM
    Chat <-->|"IPC 指令 (run/approve/abort/steer)"| Gate
    Bus -->|"Tauri Event / NDJSON 流"| Obs
    SM --> Adapter
    Gate <--> Adapter
    Adapter --> TSHarness
    Adapter --> MCP
    TSHarness --> Guard
    MCP --> Guard
    Guard --> GIS
    Guard --> DB
    GIS -->|"OgrProgress / stderr / Report"| Bus
    DB -->|"SQL 耗时 / 影响行数"| Bus
```

### 2.2 Monorepo 目录与模块变更清单

| 仓库路径 | 变更类型 | 职责说明 |
| :--- | :--- | :--- |
| `packages/gis/src/runtime.ts` | 增强 | 扩展 `runtimeStatus()`，探测随包 GDAL 的 `SQLite`、`SpatiaLite`、`GEOS` 版本与支持状态 |
| `packages/gis/src/index.ts` | 轻度扩展 | 在 `GdalService` 中增加结构化日志回调（透出脱敏后的 `ogr2ogr` 参数与 stderr 行），保持现有 API 向后兼容 |
| `packages/gis/src/analysis/` | 新增 | 矢量空间分析引擎：`SpatialAnalysisService`、SpatiaLite SQL 构建器、PostGIS 下推构建器、CRS 投影推荐器、临时 GPKG 工作库管理器 |
| `packages/ai/src/gis-agent/` | 新增 | `SessionScope`、`ScopeGuard`、`GisToolRegistry`、`GisAgentEngine` 接口、内置 TS Harness 实现、GIS 领域护栏规则、上下文裁剪器 |
| `packages/ai/src/mcp/` | 新增 | 将 `GisToolRegistry` + `ScopeGuard` + `ApprovalGate` 封装为标准本地 MCP Server，供 Codex 等外部 Agent 接入 |
| `apps/tauri-sidecar/` | 增强 | 管理会话生命周期、临时文件目录清理、`AbortController` 映射表、双向 IPC 事件流转发与加密凭据注入 |
| `apps/desktop/` | 增强 | GIS 数据交换页新增：顶部工作集标签栏、右侧/底部 AI 对话抽屉、可编辑确认卡片、双层流程/日志监控面板 |
| `apps/cli/` | 增强（可选） | 复用 `packages/ai/src/gis-agent`，提供 `db-studio ai gis` 交互式命令行入口（支持 `--files`、`--yes`、流式日志） |

## 3. “先选文件再对话”约束与作用域安全模型

### 3.1 强前置交互约束

1. **未选文件锁定状态**：在 GIS 数据交换 AI 面板中，输入框上方常驻**“当前工作集（Active Layers）”**栏。未选定任何矢量文件或空间表时，仅允许纯知识问答，禁止触发任何数据处理 Run，并引导用户勾选/拖入目标数据。
2. **自动元数据预检**：用户每选入一个文件，前端通过 Sidecar 自动静默调用 `GdalService.inspect()`、`detectGisEncoding()` 与 `companionFileWarnings()`，为其分配只读逻辑句柄（`L1`、`L2`…），在工作集栏展示摘要标签（例如 `L1: roads.shp · LineString · EPSG:4326 · 12,480 要素`）。
3. **句柄化指代**：System Prompt 中仅注入已选工作集的句柄清单、几何类型、CRS、bbox 与字段 Schema，不暴露无关目录；用户可通过自然语言或 `@L1`、`@L2` 精准指代多图层关系。
4. **中间产物纳管**：多步分析产生的中间文件统一写入本次会话的临时工作目录（`<session_tmp_dir>/T1_*.gpkg`），自动注册为 `T1`、`T2`… 句柄供后续步骤链式引用；会话结束或用户导出最终结果后，自动清理临时目录。

### 3.2 四重安全边界（`ScopeGuard`）

- **边界 1：输入路径白名单 + GIS 伴随文件组自动放行**
  模型传参只能使用句柄（如 `sourceHandle: "L1"`），由 `ScopeGuard` 映射为真实路径。针对多文件构成的 GIS 格式，自动展开只读白名单：
  - Shapefile（`.shp`）：同目录同前缀 `.dbf`、`.shx`、`.prj`、`.cpg`、`.qix`、`.sbn`、`.sbx`、`.shp.xml`
  - MapInfo TAB（`.tab`）：同目录同前缀 `.dat`、`.map`、`.id`、`.ind`
  - GeoPackage / SQLite（`.gpkg` / `.sqlite`）：同路径 `-wal`、`-shm`
- **边界 2：输出目录沙箱与防覆盖**
  所有导出文件路径必须通过 `path.resolve()` 校验并严格落在用户指定的 `allowedOutputDir` 或 `sessionTempDir` 内，拦截任何 `..` 路径穿越或符号链接逃逸；默认 `allowOverwrite = false`，若目标文件已存在则自动生成带后缀的新文件名或挂起请求用户确认。
- **边界 3：数据库最小权限与凭据隔离**
  数据库类工具只接受已授权的 `connectionId` 与 `schema` 名称，禁止传入原始连接串或密码。`tauri-sidecar` 在真正执行前从本机加密凭据库解析连接参数，且任何发往 LLM、前端事件流或导出日志的命令串均经过统一脱敏函数处理（替换密码、Token、主机凭据）。
- **边界 4：禁止通用执行能力**
  Agent Harness 中不注册任何 `shell`、`exec`、`fs_read`、`fs_write` 或网络请求工具；所有空间 SQL 均通过白名单算子模板 + 参数化标识符转义生成，禁止模型直接拼接任意 DDL（如 `DROP DATABASE`、`TRUNCATE` 非授权表）。

### 3.3 核心 TypeScript 接口定义

```ts
export type DatasetHandleId = `L${number}` | `T${number}`;

export interface DatasetHandle {
  handleId: DatasetHandleId;
  kind: 'local_file' | 'postgis_table' | 'spatialite_table' | 'temp_layer';
  displayName: string;
  /** 仅在 Sidecar 内部使用，不暴露给 LLM 自由篡改 */
  resolvedPath?: string;
  companionPaths?: string[];
  connectionId?: string;
  schema?: string;
  tableName?: string;
  layerName?: string;
  metadata: {
    driver: string;
    geometryType: string;
    featureCount: number;
    crsCode: string | null;
    crsUnit: 'degree' | 'meter' | 'unknown';
    bbox: [number, number, number, number] | null;
    encoding?: string;
    fields: Array<{ name: string; type: string; width?: number }>;
  };
}

export interface SessionScope {
  sessionId: string;
  createdAt: string;
  /** 用户显式选中的源工作集 */
  activeInputs: Map<DatasetHandleId, DatasetHandle>;
  /** 多步分析产生的中间图层 */
  tempLayers: Map<DatasetHandleId, DatasetHandle>;
  /** 允许写入的最终导出目录（需用户指定或默认指向首文件同级导出子目录） */
  allowedOutputDir: string;
  /** 本次会话专用的临时 GPKG / 中间文件目录 */
  sessionTempDir: string;
  /** 允许访问的数据库连接及读写模式 */
  authorizedConnections: Record<string, { mode: 'read_only' | 'read_write'; allowedSchemas?: string[] }>;
  allowOverwrite: boolean;
}
```

## 4. Agent Harness 融合设计（TS Harness + Codex MCP）

### 4.1 统一引擎适配层（`GisAgentEngine`）

为避免前端与业务逻辑和特定大模型框架强耦合，在 `packages/ai/src/gis-agent` 中定义统一的 `GisAgentEngine` 接口：

```ts
export interface GisAgentEngine {
  readonly engineId: 'builtin-ts' | 'codex-mcp';
  startRun(input: {
    sessionId: string;
    userPrompt: string;
    scopeSnapshot: SessionScopeSummary;
    modelConfig?: ModelConfig;
  }): Promise<{ runId: string }>;

  /** 实时介入控制接口 */
  resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<void>;
  pauseAfterCurrentStep(runId: string): Promise<void>;
  steerRun(runId: string, userGuidance: string): Promise<void>;
  abortRun(runId: string, reason?: string): Promise<void>;

  /** 统一事件流订阅 */
  onEvent(listener: (event: AgentRunEvent) => void): () => void;
}
```

### 4.2 双引擎融合模式

1. **默认主引擎：内置 TS Agent Harness（`builtin-ts`）**
   - 直接基于 TypeScript 生态（如 LangGraph.js / DeepAgents TS 或轻量状态机 + OpenAI 兼容客户端，支持 DeepSeek、Qwen、OpenAI、本地 Ollama 等）运行在 `apps/tauri-sidecar` 进程内。
   - 零额外二进制依赖，完整兼容 `package:modern` 与 `package:legacy`（Node 18）。
   - 原生支持 Checkpoint 持久化与 `interrupt()` 挂起，工具执行前自动暂停并将参数推给前端审批。

2. **可选高级引擎：本地 MCP Server + Codex（`codex-mcp`）**
   - 在 `packages/ai/src/mcp` 将同一套 `GisToolRegistry` 暴露为标准 MCP Server（Stdio 或本地回环 SSE/Streamable HTTP）。
   - 启动 Codex 时通过配置禁用其默认文件系统写入与 Shell 工具，仅挂载 `db-studio` 的本地 MCP Server，并注入当前 `SessionScope` 的句柄摘要。
   - MCP Server 的 `tools/call` 处理器内部直接复用 Sidecar 的 `ScopeGuard` 与 `ApprovalGate`（调用 L3 工具时异步挂起 Promise 等待前端审批），保证两种引擎拥有**完全一致的权限边界、确认卡片和实时日志体验**。

### 4.3 上下文与 Token 防爆策略

- **绝不发送全量业务数据**：仅发送 Schema、元数据统计与最多 5～10 行属性采样（`previewAttributes`）。
- **几何字段强制剥离**：向模型返回属性采样或空间查询预览时，自动移除原始 `geometry` WKT/GeoJSON 坐标串，替换为轻量摘要（如 `Polygon(1,240 vertices, area≈12.4km²)`）。
- **长流水线历史折叠**：超过 6 轮工具调用后，将早期已完成的只读探测结果压缩为结构化摘要（保留句柄 ID、CRS、关键警告），避免多步空间分析触发上下文溢出。

## 5. 实时介入机制与全流程双层日志

### 5.1 工具风险分级策略

| 风险级别 | 包含工具 | 执行策略 |
| :--- | :--- | :--- |
| **L1 只读探测** | `gis_inspect`、`gis_preview`、`gis_check_geometry`、`gis_detect_encoding`、`gis_group_stats`（只读统计） | **自动放行**，实时在流程面板展示探测结果 |
| **L2 临时计算与预演** | 写入 `sessionTempDir` 的中间分析步骤（如临时 `reproject`、`clip`、`buffer`）、干跑校验 | **默认纳入计划卡片统一审批**；用户勾选“自动执行临时中间步骤”后可免重复确认 |
| **L3 持久化写入与覆盖** | 导出到 `allowedOutputDir`（`gis_convert` / `gis_export_result`）、写入数据库（`gis_import_postgis`、`gis_import_sqlite`）、覆盖已有文件/表 | **强制挂起确认**，必须经用户审查参数卡片后方可放行 |

### 5.2 四类人工介入点（Checkpoints）

1. **执行前计划与可编辑参数卡片（Plan & Editable Form Gate）**
   - Agent 完成 L1 探测后，不直接写入，而是生成一个结构化 `ExecutionPlan` 与当前步骤的可编辑表单（源句柄、目标格式/表名、目标 CRS、`GisFieldMapping` 字段映射、几何修复开关、预判警告列表）。
   - 用户可直接在卡片中修改参数（例如把 CRS 从 `EPSG:3857` 改为 `EPSG:4547`，或取消勾选某个字段）再点“批准执行”，Sidecar 将修改后的参数直接注入执行层并同步回写给 Agent 状态。
2. **歧义与异常自动挂起（Interrupt on Ambiguity）**
   - 遇到缺失 `.prj` 坐标系、DBF 乱码（`findInvalidDbfUtf8Field`）、大量非法几何（`checkGeometry`）、地理坐标系下请求米级缓冲/面积计算、或目标表已存在时，自动触发 `checkpoint_requested`，给出 2～3 个可点击选项供用户决策。
3. **运行中即时控制（Abort / Pause / Steer）**
   - **立即中止**：点击“停止”后，`AbortRegistry` 立即触发对应任务的 `AbortSignal`，终止 `GdalService` 内部的 `ogr2ogr` 子进程或取消数据库查询，并回滚未提交事务。
   - **步间暂停与纠偏**：多步流水线运行期间，用户可点击“本步结束后暂停”，随后在输入框补充指令（如“先只抽样 1000 条测试入库”或“导出格式改成 GeoPackage”），Agent 基于已完成中间句柄 `T1` 重新规划后续步骤。
4. **执行后自动核验与参数重试（Verify & Retry）**
   - 每次写入或空间分析完成后，自动对产出物执行一次轻量 `inspect`，在卡片中对比执行前后的**要素数量、几何类型、CRS、bbox 变化及 `GisOperationReport` 警告**；若结果不符合预期，可一键“修改参数重跑上一步”。

### 5.3 统一事件流协议（`AgentRunEvent`）

Sidecar 通过单一结构化事件流向前端推送所有状态与日志，前端无需关心底层是 TS Harness 还是 Codex：

```ts
export type AgentRunEvent =
  | { type: 'run_started'; runId: string; sessionId: string; timestamp: string }
  | { type: 'plan_updated'; runId: string; steps: PlanStepSummary[]; timestamp: string }
  | { type: 'step_started'; runId: string; stepId: string; title: string; toolName: string; timestamp: string }
  | { type: 'step_progress'; runId: string; stepId: string; percent: number; processedFeatures?: number; message?: string; timestamp: string }
  | { type: 'tool_called'; runId: string; stepId: string; toolName: string; sanitizedArgs: Record<string, unknown>; timestamp: string }
  | { type: 'tool_result'; runId: string; stepId: string; outputHandle?: DatasetHandleId; durationMs: number; summary: string; warnings: string[]; timestamp: string }
  | { type: 'checkpoint_requested'; runId: string; checkpointId: string; kind: 'plan_approval' | 'ambiguity' | 'risk_confirmation'; title: string; editableSchema?: EditableFieldSpec[]; options?: CheckpointOption[]; warnings?: string[]; timestamp: string }
  | { type: 'checkpoint_resolved'; runId: string; checkpointId: string; decision: 'approved' | 'modified' | 'rejected'; timestamp: string }
  | { type: 'log_chunk'; runId: string; stepId?: string; level: 'info' | 'warn' | 'error' | 'debug'; source: 'agent' | 'gdal' | 'sql' | 'guard'; text: string; timestamp: string }
  | { type: 'run_completed'; runId: string; finalOutputs: DatasetHandle[]; durationMs: number; timestamp: string }
  | { type: 'run_aborted'; runId: string; reason: string; timestamp: string }
  | { type: 'run_failed'; runId: string; error: string; recoverable: boolean; timestamp: string };
```

### 5.4 前端双层可观测界面设计

- **上层：业务流程时间线（Pipeline Timeline）**
  - 按步骤展示垂直卡片流，显示状态徽标（`排队` / `运行中` / `等待确认` / `已完成` / `已中止` / `失败`）、实时进度条（直接绑定 `OgrProgress`）、耗时以及输入输出指标摘要（例如 `L1 (12,480) ──clip(L2)──▶ T2 (3,412) · 耗时 1.8s`）。
- **下层：可折叠实时日志控制台（Live Console Drawer）**
  - 流式展示带时间戳和来源标签（`[GDAL]`、`[SQL]`、`[AGENT]`、`[GUARD]`）的日志行，包含脱敏后的完整 `ogr2ogr` 参数、SpatiaLite/PostGIS SQL 语句及 `GisOperationReport` 警告明细。
  - 支持按步骤过滤、级别过滤、关键字搜索，并提供**“导出本次运行日志（.log/.json）”**与**“复制等价 CLI 命令”**功能。

## 6. 矢量空间分析工具箱详细设计（`packages/gis/src/analysis`）

### 6.1 底层双执行引擎架构

为在不引入 Python/GeoPandas 的前提下实现高质量矢量空间分析，新增 `SpatialAnalysisService`，采用**双引擎路由**：

1. **本地文件主引擎：GDAL/OGR + SpatiaLite / GEOS（零新增重依赖）**
   - **启动能力探测**：扩展 `GdalService.runtimeStatus()`，在检测 `ogr2ogr` 时同步探测 `SQLite`、`SpatiaLite` 与 `GEOS` 支持状态（通过执行轻量 `ogrinfo -dialect sqlite -sql "SELECT sqlite_version(), spatialite_version(), geos_version()"`）。
   - **会话临时工作库模式**：执行多图层空间分析（如 `clip`、`intersect`、`spatial_join`）时，将参与计算的句柄按需导入会话级临时 GeoPackage（`workspace.gpkg`，自动建立 R-Tree 空间索引），随后通过 `ogr2ogr -dialect sqlite -sql "<SpatiaLite SQL>"` 流式写出新图层 `T_n.gpkg`。
   - **优势**：天然支持百万级要素流式读写、不占用 Node 堆内存、完整复用 `OgrProgress` 与 `AbortSignal`，且 100% 兼容 Windows Server 2012 R2。
2. **PostGIS 原生下推引擎**
   - 当参与分析的源句柄全部位于同一个 PostGIS 连接下（或用户显式指定在库内分析）时，将同一套逻辑算子编译为 PostGIS 空间 SQL 下推执行（结果可写入临时表/目标表或再导出为本地文件），避免大表拉回本地的网络和磁盘瓶颈。
3. **异常降级兜底**
   - 若用户自定义外部 GDAL 未编入 SpatiaLite，启动探测将标记 `spatialAnalysisMode: 'limited'`，仅开放基础重投影/筛选/转换工具，并在界面明确提示切换随包 GDAL。

### 6.2 完整原子工具清单（对标 QGIS / ArcGIS）

#### A. 探测与体检类（复用现有 `GdalService`，L1 自动放行）

| 工具名 | 作用 | 底层映射 | 优先级 |
| :--- | :--- | :--- | :--- |
| `gis_inspect` | 读取图层、字段、CRS、要素数、bbox | `GdalService.inspect()` / `inspectPostgresTable()` | 已有 |
| `gis_preview` | 属性表前 N 行采样（自动剥离长几何） | `GdalService.previewAttributes()` | 已有 |
| `gis_check_geometry` | 几何拓扑合法性检查与错误分类报告 | `GdalService.checkGeometry()` | 已有 |
| `gis_detect_encoding` | 探测字符编码及 DBF UTF-8 异常字段 | `detectGisEncoding()` / `findInvalidDbfUtf8Field()` | 已有 |

#### B. 预处理与清洗类（L2）

| 工具名 | 核心入参 | 底层 SpatiaLite / OGR / PostGIS 实现 | 优先级 |
| :--- | :--- | :--- | :--- |
| `gis_reproject` | `sourceHandle`, `targetCrs` | `ogr2ogr -t_srs <targetCrs>` / `ST_Transform(geom, srid)` | **P0** |
| `gis_fix_geometry` | `sourceHandle`, `dropEmpty?` | `ogr2ogr -makevalid` / `ST_MakeValid(geom)` | **P0** |
| `gis_simplify` | `sourceHandle`, `tolerance`, `preserveTopology` | `ST_SimplifyPreserveTopology(geom, tol)` / `ogr2ogr -simplify` | **P0** |
| `gis_multipart_to_singlepart` | `sourceHandle` | `ogr2ogr -explodecollections` / `ST_Dump(geom)` | **P0** |
| `gis_merge_layers` | `sourceHandles[]`, `fieldUnionMode` | 多源 `ogr2ogr -append`（先校验 CRS 与几何类型兼容性） | **P0** |

#### C. 叠置分析类（Overlay，L2）

| 工具名 | 核心入参 | 底层 SpatiaLite / OGR / PostGIS 实现 | 优先级 |
| :--- | :--- | :--- | :--- |
| `gis_clip` | `inputHandle`, `maskHandle` | `ogr2ogr -clipsrc <mask>` 或 `ST_Intersection` + 空间索引过滤 | **P0** |
| `gis_intersect` | `leftHandle`, `rightHandle`, `keepFields` | `ST_Intersection(a.geom, b.geom)` 配合 R-Tree `SpatialIndex`（保留两侧属性） | **P0** |
| `gis_difference` | `inputHandle`, `eraseHandle` | `ST_Difference(a.geom, ST_Union(b.geom))`（擦除） | **P0** |
| `gis_union` | `leftHandle`, `rightHandle` | 交集 + 左差集 + 右差集联合（SpatiaLite / PostGIS 组合查询） | **P1** |
| `gis_dissolve` | `sourceHandle`, `groupByFields[]`, `aggregations?` | `SELECT groupBy, ST_UnaryUnion(ST_Collect(geom)) ... GROUP BY` | **P0** |

#### D. 邻域与几何生成类（L2）

| 工具名 | 核心入参 | 底层 SpatiaLite / OGR / PostGIS 实现 | 优先级 |
| :--- | :--- | :--- | :--- |
| `gis_buffer` | `sourceHandle`, `distanceMeters` / `distanceField`, `dissolve?`, `quadSegs?` | `ST_Buffer(geom, dist, quadSegs)`（可选外层 `ST_UnaryUnion`） | **P0** |
| `gis_centroid` | `sourceHandle`, `pointOnSurface?` | `ST_Centroid(geom)` 或 `ST_PointOnSurface(geom)` | **P1** |
| `gis_convex_hull` | `sourceHandle`, `groupByField?` | `ST_ConvexHull(geom)` / 分组 `ST_ConvexHull(ST_Collect(geom))` | **P1** |
| `gis_voronoi` | `sourceHandle`, `clipExtentHandle?` | `ST_VoronoiPolygons`（PostGIS / GEOS 3.12+，探测不支持时显式提示） | **P2** |

#### E. 空间查询与连接类（L1 / L2）

| 工具名 | 核心入参 | 底层 SpatiaLite / OGR / PostGIS 实现 | 优先级 |
| :--- | :--- | :--- | :--- |
| `gis_spatial_filter` | `targetHandle`, `predicateHandle`, `predicate` (`intersects`/`within`/`contains`/`dwithin`), `distanceMeters?` | R-Tree 预筛 + `ST_Intersects` / `ST_Within` / `ST_DWithin` | **P0** |
| `gis_spatial_join` | `targetHandle`, `joinHandle`, `predicate`, `joinType` (`one_to_one`/`one_to_many`), `joinFields[]` | 空间索引 JOIN + 属性前缀冲突处理 | **P0** |
| `gis_nearest_neighbor` | `targetHandle`, `nearHandle`, `maxDistanceMeters?`, `k?` | PostGIS `LATERAL ... ORDER BY geom <-> ... LIMIT k` / SpatiaLite `KNN2` 虚拟表 | **P1** |

#### F. 几何计算、属性统计与输出类（L1 / L2 / L3）

| 工具名 | 核心入参 | 底层 SpatiaLite / OGR / PostGIS 实现 | 优先级 |
| :--- | :--- | :--- | :--- |
| `gis_calc_geometry` | `sourceHandle`, `metrics` (`area_m2`/`area_km2`/`length_m`/`perimeter_m`), `outputFields` | 投影坐标系下 `ST_Area(geom)` / `ST_Length(geom)` 写入新属性列 | **P0** |
| `gis_attribute_filter` | `sourceHandle`, `whereClause`（受控白名单表达式） | `ogr2ogr -where` / 参数化 SQL `WHERE` | **P0** |
| `gis_group_stats` | `sourceHandle`, `groupByFields[]`, `metrics[]` (`count`/`sum`/`avg`/`min`/`max`) | SQLite / PostGIS `GROUP BY` 聚合（返回结构化表格，可导出 CSV/XLSX） | **P0** |
| `gis_convert` | `sourceHandle`, `targetFormat`, `outputFilename`, `targetCrs?`, `fieldMappings?` | 复用 `GdalService.convert()`（L3 需审批） | 已有 |
| `gis_import_postgis` / `gis_export_postgis` | `sourceHandle`, `connectionId`, `schema`, `tableName`, `ifExists` | 复用 `GdalService.importToPostgres()` / `exportFromPostgres()`（L3 需审批） | 已有 |

### 6.3 内置 GIS 领域护栏（Domain Guardrails）

在 `packages/ai/src/gis-agent/guardrails.ts` 中固化以下确定性校验规则（不依赖大模型自觉遵守）：

1. **坐标系一致性与单位守卫**：
   - 触发条件：执行 `gis_buffer`、`gis_calc_geometry`、`gis_nearest_neighbor` 等涉及米/面积单位的算子时源图层为地理坐标系（`crsUnit === 'degree'`）；或执行多图层算子（`gis_clip`、`gis_intersect`、`gis_spatial_join`、`gis_merge_layers`）时输入图层 CRS 不一致。
   - 处理逻辑：自动阻断直接执行，根据输入图层 bbox 中心经度自动计算推荐投影坐标系（国内区域优先推荐 CGCS2000 3度分带 `EPSG:4513–4554`，全球区域推荐对应 UTM 分带），在执行计划中自动前置插入 `gis_reproject` 步骤并在确认卡片中高亮提示。
2. **叠置前拓扑合法性守卫**：
   - 触发条件：执行 `gis_clip`、`gis_intersect`、`gis_difference`、`gis_union`、`gis_dissolve` 前，若 `checkGeometry` 检出非法几何（自相交、未闭合环等）。
   - 处理逻辑：挂起 Checkpoint，默认勾选“先执行 `gis_fix_geometry`（`MakeValid`）再叠置”，同时提供“导出错误要素单独核查”选项。
3. **目标格式限制预判**：
   - 触发条件：导出为 Shapefile / MapInfo TAB / KML 时。
   - 处理逻辑：在 L3 确认卡片前调用 `GdalService` 现有的 `formatConversionWarnings` 预判 10 字符字段名截断、2GB 体积限制或 CRS 丢失风险，并默认建议改用 GeoPackage（`.gpkg`）。

## 7. 端到端场景执行示例

**场景**：用户在 GIS 数据交换面板选中了 2 个本地文件：`L1: roads.shp`（`EPSG:4326`，LineString，12,480 条）和 `L2: districts.gpkg`（`EPSG:4490`，Polygon，8 条），输入指令：
> “用行政区裁剪道路，算出每个区县的道路总长度（公里），把裁剪后的道路导入 PostGIS 的 `public.roads_clipped` 表，统计结果导出成 CSV。”

```mermaid
sequenceDiagram
    actor User as 用户
    participant UI as apps/desktop
    participant Sidecar as tauri-sidecar (ScopeGuard + Gate)
    participant Agent as packages/ai (GisAgentEngine)
    participant GIS as packages/gis (Gdal + Analysis)

    User->>UI: 选中 L1(roads.shp), L2(districts.gpkg) 并发送指令
    UI->>Sidecar: startRun(sessionId, prompt)
    Sidecar->>Agent: 注入 L1/L2 元数据句柄
    Agent->>GIS: [L1 自动] gis_check_geometry(L1, L2)
    GIS-->>UI: 实时日志: L2 发现 2 处自相交; L1/L2 均为地理坐标系(度)
    Note over Agent: 领域护栏触发:<br/>1. 需先 MakeValid 修复 L2<br/>2. 计算长度需先重投影至投影坐标系(推荐 EPSG:4547)
    Agent->>Sidecar: checkpoint_requested (执行计划 + 可编辑参数卡片)
    Sidecar-->>UI: 渲染 5 步流水线确认卡片 (允许修改 EPSG/目标表/字段映射)
    User->>UI: 将目标表改为 gis_work.roads_clipped，点击“批准执行”
    UI->>Sidecar: resolveCheckpoint(modifiedArgs)
    Sidecar->>Agent: resume(modifiedArgs)
    loop 逐步执行 T1 -> T2 -> T3 -> PostGIS & CSV
        Agent->>GIS: 执行工具 (携带 AbortSignal + 加密凭据注入)
        GIS-->>UI: step_progress(OgrProgress %) + log_chunk(脱敏参数/SQL)
    end
    Agent->>GIS: [自动核验] inspectPostgresTable(gis_work.roads_clipped)
    GIS-->>UI: run_completed (前后要素对比 + 导出文件链接 + 完整日志)
```

## 8. 分阶段实施路线图与验收策略

### 8.1 分阶段里程碑

| 阶段 | 核心交付范围 | 验收标准 |
| :--- | :--- | :--- |
| **Phase 1：受控 Agent 闭环（MVP）** | `SessionScope` + `ScopeGuard`；`packages/ai/src/gis-agent`（内置 TS Harness）；接入现有 `GdalService` 探测/转换/入库工具；前端工作集选择 + 可编辑确认卡片 + 双层日志面板 + `AbortSignal` 实时取消 | 选定文件后可用自然语言完成检查、改投影、改字段、转格式、入 PostGIS；越权路径 100% 拦截；运行中点击停止 2 秒内终止 `ogr2ogr` 子进程 |
| **Phase 2：P0 空间分析工具箱** | `packages/gis/src/analysis` 双引擎（SpatiaLite 临时工作库 + PostGIS 下推）；补齐全部 P0 算子（预处理、叠置、缓冲、空间连接、几何计算与分组统计）；上线 CRS 与拓扑护栏；支持步间暂停纠偏 | 单/多文件裁剪、缓冲、空间连接、面积/长度统计结果与 QGIS 误差在浮点容差内；地理坐标系测距/算面积 100% 触发投影护栏 |
| **Phase 3：生态扩展与体验深化** | `packages/ai/src/mcp` 本地 MCP Server（兼容 Codex CLI/SDK 挂载）；补齐 P1/P2 算子（最近邻、联合、质心、泰森多边形）；将成功流水线一键保存为可复用 ETL 模板；CLI 交互模式 | Codex 可通过 MCP 安全操作当前会话文件且复用桌面端审批卡片与日志面板；复杂多步流水线可一键导出为模板批处理复用 |

### 8.2 兼容性与工程风险控制

1. **随包 GDAL 的 SpatiaLite / GEOS 核验**：在 Phase 2 开工前，需在 `package:modern` 与 `package:legacy` 两套构建产物中实测 `ogrinfo -dialect sqlite` 对 `spatialite_version()`、`ST_MakeValid`、`ST_Intersection`、`SpatialIndex` 的支持情况；若当前构建缺少 SpatiaLite，需在打包脚本中同步补齐对应 DLL。
2. **Legacy 通道（Windows Server 2012 R2 / WebView2 109 / Node 18）优化**：
   - 前端实时日志控制台必须采用**虚拟滚动 + 环形缓冲区上限**（例如单 Run 页面最多保留最近 5,000 行，全量落盘至会话日志文件供导出），避免海量 GDAL 几何警告导致旧版 WebView2 卡顿。
   - Sidecar 与前端通信采用批量节流（如每 100ms 聚合一次 `log_chunk` 和 `step_progress`），避免高频 IPC 阻塞主线程。
3. **测试矩阵**：
   - **安全与权限回归测试**：构造 `../` 路径穿越、未授权盘符路径、缺失伴随文件、未授权 `connectionId`、恶意 SQL 注入片段等用例，验证 `ScopeGuard` 100% 拦截。
   - **空间分析精度与性能测试**：选取 10 万级要素 Shapefile / GeoPackage，与 QGIS 3.x / PostGIS 基准结果比对要素数、总面积/长度误差，并测试中途触发 `AbortSignal` 后的进程清理与临时文件回收（无孤儿 `ogr2ogr` 进程残留）。

## 9. 可插拔模块与独立运行架构（已实现 · 第一期）

为支持 GIS AI 助手既能作为 DB Studio 的可插拔模块按需启停，又能完全脱离 DB Studio 独立运行，当前仓库已将 GIS AI 助手解耦为四层：

| 包 / 应用 | 路径 | 职责说明 |
| :--- | :--- | :--- |
| `@db-studio/gis` | `packages/gis` | 底层 GDAL/OGR、SpatiaLite/GEOS 矢量与栅格分析引擎（零宿主依赖） |
| `@db-studio/gis-agent` | `packages/gis-agent` | 宿主无关编排核心：`GisAgentPlugin`、`GisAgentSessionManager`、`ScopeGuard`、`BuiltinTsAgentEngine`、`LocalGisMcpServer` 与 `gis-mcp` CLI |
| `@db-studio/gis-agent-ui` | `packages/gis-agent-ui` | 宿主无关 React 交互面板（`GisAgentPanel`、`GisAgentMapPreview`、状态机与样式），通过 `GisAgentTransport` 接口与任意后端解耦，并内置 `createHttpSseGisAgentTransport` |
| `@db-studio/gis-agent-standalone` | `apps/gis-agent-standalone` | 独立运行壳：原生 `node:http` REST + SSE 服务端（复用 `createGisAgentPlugin` 与 `@db-studio/ai`）+ 全屏 Web UI（`mode="standalone"`）与独立模型配置弹窗（持久化到 `~/.gis-agent/config.json`） |

### 9.1 DB Studio 宿主插拔与多空间数据库读写

- `apps/desktop/src/gis-agent-plugin.ts` 提供 `createDesktopGisAgentTransport()`（将 `window.dbStudio.gisAgent`、文件选择及空间数据库授权/表查询 IPC 适配为 `GisAgentTransport`）以及插件开关状态管理（`db-studio:plugin:gis-agent:enabled`）。
- `apps/desktop/src/GisAgentPanel.tsx` 退化为薄适配层：根据插件开关决定是否挂载 `@db-studio/gis-agent-ui` 的 `GisAgentPanel`（`mode="drawer"`）。
- 工作集栏内置「关联数据库」入口：用户可按会话授权已保存的空间数据库连接（支持 **PostgreSQL/PostGIS、MySQL、MariaDB、SQL Server、Oracle、SQLite/SpatiaLite** 的只读/读写权限与 Schema 白名单），可将 PostGIS 空间表直接注册为 `L*` 句柄，也可通过通用 L3 工具 `gis_import_database` / `gis_export_database` 将选中文件或分析中间产物（`T*`）直接导入/导出上述任意空间数据库。
- 独立运行版（`apps/gis-agent-standalone`）内置轻量 PostGIS 连接管理器（持久化至 `~/.gis-agent/connections.json`）与 `/api/connections`、`/api/sessions/:id/connections`、`/api/sessions/:id/postgis-tables` 接口，同样支持直连 PostGIS 读表、分析与导入。
- 用户可在 DB Studio「AI 模型设置」弹窗中实时开启或关闭「启用 GIS AI 助手插件」，关闭后不影响数据库查询、SQL 编辑器或传统 GIS 数据交换功能。

### 9.2 独立运行方式

详细启动命令、环境变量、HTTP/SSE 接口与第三方宿主嵌入示例见 [apps/gis-agent-standalone/README.md](apps/gis-agent-standalone/README.md)。
