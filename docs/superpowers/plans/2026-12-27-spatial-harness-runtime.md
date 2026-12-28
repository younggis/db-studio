# Spatial Harness 通用任务与空间工具扩展实施方案

> **执行者指引**　建议按第 9 节的依赖顺序逐项实施，有相应技能的 Agent 可用 `executing-plans` 跟踪复选框。全部任务均为待开发项。
>
> **目标**　让用户在不加载图层时也能处理表格、文件和报告，并能把这些成果交给 GIS 算子继续分析。首个验收任务是“读取站点台账，核对完整性，生成可下载的质检报告”。
>
> **架构**　保留现有 GIS V1 入口。新增共享 Rust V2 内核，统一工具发现、资源引用、计划验证、审批、执行和成果登记。Web、原生端和独立 CLI 通过宿主适配器接入，按能力逐项开放。
>
> **技术栈**　Rust 2021、serde、SQLite、现有 GIS / DB 内核、React / TypeScript / Tauri、egui、独立 Node HTTP 服务与 Rust CLI。
>
> **依据**　[空间引擎规范](../../spatial-harness-architecture-and-spec.md) · [独立与嵌入重构记录](../../rust-core-spatial-harness-refactor-plan.md) · [双端维护规范](../../dual-edition-maintenance.md) · [差异清单 K 节](../../parity-audit/feature-inventory.md)
>
> **状态**　设计提案 v1.0，2026-12-27。源码基线 `main@8c189bc7822f7202250392e96a98e25e20ae4c8b`。本文依据静态核查编写，未执行产品验收。V1 指现有多条执行路径，V2 指本方案新协议，与现有 `overlayVersion: 1` 分开编号。

## 全局约束

- **[shared]** 工具语义、资源类型、审批、错误码、工作流和验收数据共用一份契约。本文新增 crate 是规划项，仓库现有空间共享层仍为 `crates/gis-core`。
- **[web+rust]** Tauri 与原生桌面同步交付主流程。分段合入时按真实状态更新 [feature-inventory.md](../../parity-audit/feature-inventory.md)，说明缺口、责任模块和验收用例。独立 Web、CLI 各自验收。
- **[web-only]** 保留 Windows Server 2012 R2、WebView2 109、Node 18 兼容通道。Web 查询预览默认上限 1,000 行 / 16 MiB。独立 Web Rust 地图保持其更小的采样预算。所有预览标记采样、截断和总量是否已知。
- **[rust-only]** 原生预览、缓存和绘制密度独立配置。两端全量计算不得读取 UI 样本。禁止把数据库预览结果作为全量导出源。
- **[shared]** 新 crate 对齐 `gis-agent` 的 Rust 1.82 声明，依赖选型在两个 Cargo 入口验证。保持 `crates/Cargo.toml` 的 `lto = false` 和 `[profile.release.build-override]` 的 `strip = "none"`。
- 独立版保持本地文件流程离线可用。宿主凭据、授权连接、物理路径、审批结果不进入模型参数、公共事件或可移植模板。任何新能力均需显式提供执行器。

## 评审重点

| 编号 | 最容易漏掉的输入或故障 | 必须观察到的行为 | 对应任务 |
|---|---|---|---|
| R1 | 没有图层，只有 CSV，或连文件都没有 | 前者能运行表格工具。后者允许工具发现，调用数据工具时准确提示缺失端口 | T02、T06 |
| R2 | 重命名后的同名文件、目录联接、另一会话的资源 ID | 执行前复核所有权、对象与内容，拒绝越界，不消耗旧审批 | T03、T04 |
| R3 | 不支持的工具在计划末尾，或缺少第二图层 | 整个计划在第一步前拒绝，零执行、零产物、零审批 | T02、T09 |
| R4 | 第 50,001 行有问题，或统计值只存在于末批 | 全量结果包含末行，结果规模超预算时明确失败，预览截断不影响验收 | T05、T09 |
| R5 | 重复点击批准、进程退出、取消和提交同时发生 | 只执行一次有效审批对应的尝试。未确定结果的写入进入待核查状态 | T04、T07、T08 |

---

## 1. 交付范围与阅读路径

| 使用者 | 从这里开始 |
|---|---|
| 开发负责人 | [实施任务](#9-实施任务)、[验收与发布](#10-验收与发布) |
| 内核开发 | [源码基线](#2-源码基线)、[架构决策](#3-架构决策)、[协议与抽象](#4-协议与抽象)、[运行与恢复](#5-运行与恢复) |
| 客户端和独立版开发 | [宿主接入](#6-宿主接入)、[贯穿示例](#7-贯穿示例) |
| 工具作者 | [首批工具契约](#8-首批工具契约)、[后续能力目录](#11-后续能力目录) |

### 1.1 以用户任务划分交付批次

| 批次 | 用户可完成的工作 | 交付边界 |
|---|---|---|
| P0 · 运行基础 | 查看本机有哪些可用工具，发现缺少的授权或输入，预检计划 | T01–T04，先用内存测试执行器跑通生命周期，V1 正常使用 |
| P1a · 第一条完整链路 | 零图层读取 CSV，检查行数和缺失值，生成 HTML 和 ZIP，取消或恢复任务 | T05–T08，双桌面与独立 Rust 路径，固定工作流无需模型，有模型可生成同一计划 |
| P1b · 数据处理与混合任务 | 多表比对，坐标转点，数据库只读提取，输出 Excel 和报告 | T09–T11，驱动、格式和宿主逐项声明支持 |
| P2 · 空间治理 | 生成变化图层、修复副本与问题清单，按目录批处理 | T12–T13，首批 30 项全部有归属，依赖能力另列 |
| P3 · 外部能力 | 文档检索、浏览器、网络及隔离代码执行 | 第 11 节，独立可选包，默认关闭 |
| P4 · 专项与自动化 | 网络分析、空间统计、定时工作流、多 Agent | 第 11 节，按真实任务逐组立项 |

首版目标是 P1a。**保留 63 个现有工具和历史会话，运行基础包无需 Python、通用 Shell 或外部数据库。** P1a 只开放第 8 节的 01–03、10（CSV）、11、25、27、29、30，共 9 项。P1b 再接入空间与表格混合任务。P2 的批量修复仅写入新副本。

### 1.2 三种任务模式

- `spatial` 只呈现本宿主支持的空间工具和必要的成果操作。旧入口默认保留 V1。
- `general` 可在工作集无图层时启动。只展示已授权的非空间工具和发现接口。
- `hybrid` 允许表格、空间图层、报告等通过类型化端口连接，禁止隐式把任意文件当作图层。

模式用于筛选可见能力。用户选择的上限优先，模型只能在其内提出计划。切换到更宽的模式需要用户操作，已有计划重新验证。一次运行只选一个协议和执行宿主，禁止中途切换引擎重试写入。

## 2. 源码基线

### 2.1 实际入口

以下路径均相对于仓库根目录。核查发现 Rust 注册表和 TS 内置描述符各有 **63 个唯一名称，集合相同**。Rust 分类为 Core 13、Data 10、Overlay 12、VectorAdvanced 18、Raster 10。注册数量无法说明当前宿主是否能执行某个参数组合。

| 路径 | 当前调用链与限制 | V2 接入决策 |
|---|---|---|
| [web-only] Tauri | [桌面 Transport](../../../apps/desktop/src/gis-agent-plugin.ts) → [tauri-bridge.js](../../../src-tauri/tauri-bridge.js) → [native_ipc.rs](../../../src-tauri/src/native_ipc.rs) → [NativeGisAgentManager](../../../src-tauri/src/native_gis_agent.rs) → `AgentSession::advance(ExecutionHost::files(...))`。有连接授权界面，当前推进步骤的宿主没有数据库回调 | 增加独立 V2 IPC 与运行服务，保留 V1 事件映射。新 DB 工具显式接只读端口 |
| [rust-only] 原生 | [main.rs](../../../crates/app-native/src/main.rs) 的 `step_gis_agent_plan` 在后台调用 `advance_step`，按需注入获授权的 GIS 数据库回调，结果经 `BgEvent::AgentStepDone` 返回 | 新模块持有 V2 客户端，后台服务拥有运行状态，UI 按版本合并事件 |
| [web-only] 独立 Web 主工作台 | [server.ts](../../../apps/gis-agent-standalone/src/server.ts) 的 `/api/runs` → TS 插件、会话、[BuiltinTsAgentEngine](../../../packages/gis-agent/src/engine.ts) 与 HTTP/SSE。插件和 MCP 受 GIS 命名空间限制 | V1 保持，V2 复用 React 视图，仅在本机 Rust 服务就绪时展示。纯 TS 部署明确提示缺少运行时 |
| [web+rust] 独立 Web 的 Rust 面板 | [RustTasks.tsx](../../../apps/gis-agent-standalone/src/web/RustTasks.tsx) → `/api/rust/tasks` → [rust-tasks.ts](../../../apps/gis-agent-standalone/src/rust-tasks.ts) → CLI。`doctor` 校验临时工具和叠加版本。[白名单](../../../apps/gis-agent-standalone/src/operations.ts) 为 7 个单输入和 4 个双输入工具，1–5 步，第二输入固定 L2 | V2 新路由、独立白名单、独立数据目录。保留旧接口及其限制，不允许浏览器传任意路径或 CLI 参数 |
| [rust-only] 独立 CLI | [main.rs](../../../crates/spatial-harness-standalone/src/main.rs) 要求输入文件，`validate_plan` 拒绝无执行器的数据库工具。[runtime.rs](../../../crates/spatial-harness-standalone/src/runtime.rs) 用 SQLite、修订号、进程锁和输入指纹恢复 | 独立的 `v2` 子命令共用运行服务。V1 的 `jobs_v1`、`job_inputs_v1`、退出码与模板继续按原协议读取 |

### 2.2 影响设计的具体差异

| 现有事实 | 实施约束 |
|---|---|
| [Rust 注册表](../../../crates/gis-agent/src/registry.rs) 的 `is_tool_implemented` 只检查存在性，`tool_produces_output` 单独列名。[host.rs](../../../crates/gis-agent/src/host.rs) 另行判断 5 个 GIS 数据库工具 | 新增命名端口和宿主能力清单。V1 注册项进入基线清单，不自动变成 V2 可执行工具 |
| [planning.rs](../../../crates/gis-agent/src/planning.rs) 的 `apply_model_plan` 会补 `gis_`、跳过未知项、截取前 12 步、回填主输入。提示词建议最多 8 步 | V2 使用独立解析器，未知项、越限、缺输入均返回结构化错误，禁止静默改写 |
| [TS 注册表](../../../packages/gis-agent/src/tools/registry.ts) 只接受 `gis_*`，[prompt.ts](../../../packages/gis-agent/src/prompt.ts) 与 [MCP 服务](../../../packages/gis-agent/src/mcp/server.ts) 也限定 GIS，TS 调用前拦截无 activeInputs 的情况 | 不放宽 V1 正则或取消原 ScopeGuard。V2 改为按每个工具的端口和权限判断 |
| [AgentSession、PlanStep、LayerHandle](../../../crates/gis-agent/src/lib.rs) 将输入、路径和单输出绑定到图层。`gis_micro_op` 的 [实现](../../../crates/gis-agent/src/micro_op.rs) 为受限规则 | 分离公共资源描述和私有文件绑定。避免把报表塞入 LayerHandle，也不把表达式接口升级成任意脚本执行 |
| [Rust execution.rs](../../../crates/gis-agent/src/execution.rs) 的拓扑检查与几何检查走同一操作。[TS 描述符](../../../packages/gis-agent/src/tools/descriptors-vector-advanced.ts) 还接受重复、重叠、悬挂规则 | 按规则分别声明支持，V2 修复工具依赖可定位的问题集及复检能力 |
| [vector_tools.rs](../../../crates/gis-agent/src/vector_tools.rs) 的 `run_xy_to_points`、`run_group_stats` 使用 50,000 行 / 64 MiB 预览。旧 `run_difference` 按要素剔除，`run_spatial_join` 取首匹配 | V2 不允许把这些路径直接标为全量。先实现完整扫描及语义测试，再按工具开启 |
| [独立叠加实现](../../../crates/gis-agent/src/overlay.rs) 依赖 `standalone-overlay` 和 `overlayVersion=1`。TS [空间连接](../../../packages/gis-agent/src/tools/descriptors-overlay.ts) 有一对多参数 | 工具版本之外描述谓词、基数、CRS、输出完整性。要求一对多时不得改成首匹配。旧差集模板保持旧解释并提示迁移 |

**历史记录的使用方式**　[原验收报告](../../spatial-harness-acceptance-report.md) 可用来找回归用例。该报告的分支、工具数和测试结果不作为本方案的发布证据。开发前将实际提交、测试环境、驱动和能力快照写入新验收记录。

## 3. 架构决策

### 3.1 依赖方向

```mermaid
flowchart TB
  Web["React · HarnessTransport"] --> Tauri["Tauri IPC 适配器"]
  Web --> Http["本机 HTTP 适配器"]
  Http --> Cli["Rust CLI v2"]
  Native["egui · 后台命令适配器"] --> Runtime
  Tauri --> Runtime
  Cli --> Runtime
  Runtime["harness-runtime · 执行与持久化"] --> Core["harness-core · 契约与规则"]
  Runtime --> Local["本地工具模块 · 文件 / 表格 / 报告"]
  Runtime --> Gis["gis-agent 的类型化算子入口"]
  Gis --> Spatial["gis-core / map-export"]
  Runtime --> Ports["运行期宿主接口 · 模型 / DB / 授权"]
  Local --> Core
  Ports -.由宿主注入.-> DB["现有 ai-core / db-core 或本地配置"]
```

实线表示调用方向。宿主在启动时组装服务，运行时通过接口借用能力。V1 保留自己的调度路径，不从 V2 执行器再次启动一个完整的 V1 会话。

**为什么保留两套入口**　直接向 `AgentSession` 增加通用执行分支，会同时改变图层快照、审批、模板和默认输入选择。直接放宽 TS 注册表又无法覆盖 Tauri 的实际 Rust 执行路径。增量接入的成本是过渡期需要维护两套入口，因此新增通用工具只写一次 V2 实现，V1 只做必要修复。两条路径共用底层算法和行为样本，避免重复开发两套算子。

### 3.2 首期只新增两个 Rust crate

| 拟建位置 | 责任与公开入口 | 边界 |
|---|---|---|
| `crates/harness-core/src/catalog.rs` | `ToolSpec`、`Catalog`、能力过滤、版本匹配 | 纯数据和规则，不依赖 GDAL、数据库、UI、文件系统 |
| `crates/harness-core/src/{resource,plan,policy}.rs` | 资源类型、端口、计划编译、风险与授权判定 | 不接收 OS 路径、客户端自报的权限或凭据 |
| `crates/harness-core/src/{run,event,error}.rs` | 状态转换、公共事件、稳定错误码 | 转换只产出下一状态和待执行动作，外部 I/O 由运行时负责 |
| `crates/harness-runtime/src/{service,runner,registry}.rs` | `HarnessService`、单步推进、执行器装配 | 每个宿主进程一个服务实例。每个运行同一时刻只有一个执行者 |
| `crates/harness-runtime/src/{store,workspace,artifacts}.rs` | SQLite 实现、受控打开与暂存、成果提交及回收 | 持有私有绑定，负责重新授权、版本冲突处理和崩溃恢复 |
| `crates/harness-runtime/src/tools/` | `fs.rs`、`table/`、`report.rs`、`gis.rs`、`db.rs`、`verify.rs` | 同一工具的参数、执行、验证和测试放在一起，按交付批次创建 |
| `crates/harness-runtime/src/ports.rs` | 宿主提供的 `PlannerPort`、`DatabasePort`、`GrantResolver` | 端口是进程内对象，不可序列化。独立运行可缺省提供者 |
| `packages/gis-agent-ui/src/harness/` | V2 协议类型、transport、事件归并、任务视图 | UI 不计算最终风险、不拼 SQL、不拼本地路径、不写执行快照 |

**依赖约束**

1. 在 `crates/Cargo.toml` 添加两个成员。依赖为 `harness-runtime → harness-core`。宿主依赖 runtime，复用其公开 DTO。禁止 `gis-core`、`db-core`、`storage-core` 反向依赖 runtime。
2. runtime 默认提供本地工具和持久化，按 feature 接入 GIS。GIS 依赖方向为 `harness-runtime → gis-agent → gis-core`。共享空间运算抽到 `gis-core`，`gis-agent` 保留参数适配及 V1 兼容。无 GIS 的测试构建不能要求加载 GDAL。
3. Tauri 通过 `src-tauri/Cargo.toml` 的 path 依赖接入，保留 `db-core` 的 `default-features = false`。原生版可保留已有 DuckDB 能力。CLI 不因新增表格工具强制链接全部数据库驱动。
4. 首期表格用 Rust CSV 流式读取，复用工作区已有 `rusqlite 0.32` 体系进行受限本地聚合和连接。独立查询连接与任务元数据库完全分离。Excel 读写适配器单独设 feature，选型验证包含 Rust 版本、打包大小、公式与日期样例。TS [spreadsheet.ts](../../../packages/shared/src/spreadsheet.ts) 可提供格式对照样例。
5. 单个能力包只有在依赖过重、需要独立分发或有第二个独立消费方时再拆 crate。P0 不引入动态库插件、远程队列或通用脚本宿主。

### 3.3 哪些能力由谁控制

| 类型 | 代表能力 | 谁能调用 |
|---|---|---|
| 查询接口 | `tool_search`、`tool_describe`、`tool_capabilities`、`artifact_list` | 模型与 UI 均可查询当前作用域，只返回脱敏结果 |
| 数据工具 | `table_read`、`gis_compare_layers`、`doc_create_html` | 模型可以提出，运行时完成校验和授权后执行 |
| 编排原语 | `verify_assert`、`batch_run`、工作流分支 | 编译器展开或生成确定性步骤，预算统一计算。模型不能通过嵌套调用绕过检查 |
| 控制命令 | 授权、批准、拒绝、取消、恢复、删除、发布、启用连接 | 用户或已授权的宿主控制器。不得列入模型工具列表 |
| 自动检查 | 文件指纹、CRS、输出可读性、写入计数、审计记录 | 运行时固定执行，模型不能关闭。额外业务验收来自用户目标或受信模板 |

这种划分保留“首批 30 项”的产品范围。注册数据工具、查询和控制接口分开统计，避免把 63 与 30 直接相加成可执行数量。

## 4. 协议与抽象

### 4.1 协议来源和版本

- `harness-core` 的 serde 类型定义公共协议，JSON 字段使用 camelCase，枚举值使用 lowerCamelCase，工具使用 `namespace_verb`。新增 `contracts/harness/v2/` 收录从 Rust 导出的 JSON Schema、正反例与能力快照。代码生成依赖仅供开发期使用。
- 从快照生成 `packages/gis-agent-ui/src/harness/protocol.generated.ts`。独立 Web 服务通过包的类型导出消费。CI 重新生成并比较差异。参数结构由工具参数类型派生，禁止手写第二套前端参数白名单替代服务端校验。
- `protocolVersion: 2` 标识信封，`toolVersion` 是正整数语义版本，`catalogRevision` 标识本次宿主能力快照，`revision` 标识运行状态，`seq` 标识事件顺序。五者用途独立。工具语义或必填参数变化提升工具版本。未知主协议拒绝，不能自动降级执行。
- 先握手，返回支持的协议、模式、可执行工具及参数子集、限制、控制命令、运行时版本与能力缺失原因。查询时区分 `registered`、`available`、`eligible`。执行时再次验证实际绑定和授权。缺少输入可以提示用户补齐，未授权资源名称不可泄露。

### 4.2 核心接口草案

以下 Rust 签名是新增接口的设计约束，省略派生宏和模块导入。实现可按仓库风格分文件。公共 API 不返回任意路径或内部异常文本。

```rust
// harness-core
pub struct ToolSpec {
    pub name: ToolName,
    pub tool_version: u32,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    pub params_schema: SchemaRef,
    pub min_risk: Risk,
    pub permissions: BTreeSet<Permission>,
    pub effect: Effect,            // Read, StagedWrite, ExternalWrite
    pub features: BTreeSet<Feature>,
    pub retry: RetryPolicy,
}

pub struct PortSpec {
    pub name: String,
    pub kinds: BTreeSet<ResourceKind>,
    pub min: usize,
    pub max: usize,
    pub requires_complete: bool,
}

pub fn compile_plan(
    draft: PlanDraft, catalog: &Catalog, scope: &ScopeView, limits: &Limits,
) -> Result<ValidatedPlan, HarnessError>;

pub fn transition(
    state: &RunState, command: Command,
) -> Result<Transition, HarnessError>;

// harness-runtime
pub trait ToolExecutor: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn prepare(&self, call: &BoundCall, ctx: &PreflightContext)
        -> Result<PreparedCall, HarnessError>;
    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>)
        -> Result<StagedOutcome, HarnessError>;
}

pub trait RunStore: Send + Sync {
    fn load(&self, id: &RunId) -> Result<RunSnapshot, HarnessError>;
    fn commit(&self, id: &RunId, expected: u64, change: ChangeSet)
        -> Result<RunSnapshot, HarnessError>;
}
```

- `ToolName` 由受控命名空间和工具名组成，注册键为 `(name, toolVersion)`。同键冲突启动失败，不可由插件覆盖内置工具。只保留一个描述来源，输入输出、工具发现、UI 参数和审核摘要都从它投影。
- `ScopeView` 是无凭据的当前资源元数据与授权摘要。`BoundCall` 只包含已绑定的输入 ID、规范化参数、版本和预算。`PreparedCall` 只能由运行时建立，绑定审批摘要。进程重启后从计划和实时授权重建。
- `StepContext` 只给本步输入读取器、受限暂存写入器、取消令牌、进度通知和必要端口。执行器不得获取完整会话、直接改任务状态、替换输出目录或递归调度。阻塞实现放在有界 worker 内，异步 DB 端口由宿主异步调度并通过有界批次通道传递结果，禁止阻塞 UI 线程。
- `StagedOutcome` 为命名输出、计数、诊断与证据。先检查结果，再由运行时提交。单元测试能替换 Store、时钟、授权和执行器，用来模拟断电、并发、预算耗尽和超时。
- `HarnessService` 为唯一应用入口，提供 `capabilities(scope)`、`bind(scope, source)`、`prepare(scope, draft, bindings)`、`dispatch(runId, expectedRevision, commandId, command)`、`snapshot(runId)`、`events(runId, afterSeq)` 和 `openArtifact(runId, resourceId)`。每次请求都带宿主鉴权上下文，不能仅凭 runId 读取。

### 4.3 资源与命名端口

| 资源种类 | 示例别名 | 关键元数据 |
|---|---|---|
| file、directory | F1、D1 | 显示名、大小、媒体类型、组合文件成员、版本 |
| table、queryResult | TB1、Q1 | 字段、类型、行数、是否全量、来源与快照标识 |
| vector、raster | L1、T1 | CRS、单位、范围、几何类型、空间清单或波段信息 |
| connection | DB1 | 引擎、授权范围摘要、可用能力，禁止序列化密码和连接串 |
| document、image、map、report、archive | DOC1、IMG1、MAP1、R1、A1 | 格式、尺寸、内容摘要、可预览性、关联输入 |
| issueSet、verification | I1、V1 | 规则版本、问题数、严重级别、断言与证据 |

别名只用于交互。宿主分配不可猜测的 `resourceId`，并检查工作区、所有者和会话。公共 `ResourceView` 含 `id/kind/label/version/completeness/metadata`。私有 `ResourceBinding` 含可信定位、授权引用、内容指纹与生命周期，按宿主存放。连接授权在重启后重新取得，不能从快照还原权限。

- 输入写成 `端口名 → 引用数组`。引用只能是运行绑定的 `slot` 或前一步 `stepId + port`。引用明确基数，多输出按端口独立登记。参数中普通字符串不做句柄查找与替换。
- `completeness` 为 `full | sample | partial | unknown`。预览生成独立视图，禁止将样本作为全量资源绑定。下游声明 `requiresComplete` 时只接受 full。空结果与未读取完成必须区分。
- 从 V1 导入输入时，宿主逐个核对 LayerHandle 所有权，映射成 vector 或 raster。绝不从文本 `L1` 或路径猜测授权。输出回显旧地图时仅投影空间资源，其他成果进入表格、报告或下载视图。
- 血缘边记录 `runId/stepId/attempt/toolVersion/参数摘要/输入版本/输出端口/输出指纹`。用目标成果反查祖先步骤编译模板。模板仅保留输入槽、工具版本、参数、连线和验收规则，不保存路径、真实目标连接、审批和会话 ID。

### 4.4 动态发现、规划与编译

1. **发现**　按宿主执行器、运行模式、授权和资源类型过滤。首版用名称、中文关键词、输入输出兼容性稳定排序，默认返回前 8 项摘要，按名称打破并列，支持分页。模型按需读取完整参数。不必先建立向量库。
2. **规划**　固定工作流、手工步骤和模型输出都生成同一 `PlanDraft`。模型只获得已授权的工具说明与必要元数据。旧 `PlanningHost` 返回的是 GIS 的 `ModelPlanDraft`，新 `PlannerPort` 返回 V2 草案，复用宿主模型选择和调用服务，不沿用旧补前缀逻辑。
3. **编译**　整份解析，拒绝未知字段、名称、版本、额外端口、非法参数、重复 ID、循环、悬空引用和越限。按依赖生成稳定拓扑序。校验所有静态可判定的能力与风险，再创建运行。P1a 限顺序执行，允许多个下游读取同一输出，禁止隐式依赖上一步。
4. **运行前复核**　上一阶段才能确定的字段、实际 CRS、行数和磁盘空间，在本步 `prepare` 校验。缺失信息暂停并提示，不能伪造默认字段。参数或输入有变化，建立新计划版本并作废受影响步骤及其后继的批准。
5. **输出校验**　按工具契约核对命名输出、资源类型、计数和完整性。执行成功且必需业务断言通过，运行才允许标为成功。失败保留诊断，禁止自动发布。

初始建议预算为 V2 单计划最多 8 步、单运行最多 1 个活动步骤、本机同时最多 2 个运行。批处理另限展开后的总步数。预算由宿主设置并在握手中公布，不能由模型放大。独立 Web V1 的 5 步限制保持不变。

## 5. 运行与恢复

### 5.1 授权、审批及副作用

权限回答“允许接触哪些资源”，风险等级回答“本次动作需要哪种确认”。两者都要满足。审批不能扩大宿主权限。V2 保留 L1/L2/L3 语义，单独定义新协议的自动化上限。

| 级别 | 示例 | V2 默认行为 |
|---|---|---|
| L1 | 查看已授权文件、元数据、工具说明、只读统计 | 有权限即可执行。没有权限时拒绝或引导宿主授权 |
| L2 | 写入任务私有目录、生成报告副本、临时图层、临时查询结果 | 逐步审批。用户可以仅对本次运行的已审计划批准临时处理 |
| L3 | 导出到用户指定位置、覆盖或删除、数据库变更、发布、对外发送数据 | 展示目标、影响范围和冲突策略并显式确认。P1a 仅允许用户主动另存成果，其他外部写操作不注册 |

- 权限最少分为 `workspace.read`、`workspace.stage`、`export.write`、`db.read`、`db.write`、`network.egress`、`process.execute`、`browser.control`。最终风险取描述符下限、实际参数及宿主政策三者中最高级。V1 的 `ApprovalPolicy::All` 不能自动带入 V2。
- 模型无法批准自己。确认绑定 `owner + runId + stepId + checkpointId + expectedRevision + planVersion + toolVersion + 参数摘要 + 输入指纹集 + 目标 + 授权版本`。摘要在服务端对规范序列化数据计算。先复核再原子消费，拒绝跨任务、过期、编辑后复用。审批前输入变化返回 `INPUT_CHANGED` 并作废旧检查点，不执行该步。
- 桌面由可信文件选择器绑定文件或目录，浏览器通过上传或绑定已授权对象获取资源 ID。目录读写校验实际打开的对象、根目录和父目录，拒绝路径穿越、越界符号链接、Windows 联接点、设备路径和未授权网络路径。暂存文件由运行时命名。组合数据集需对所有成员授权和计算指纹。
- 压缩包预检条目数、解压总量、嵌套深度、重名和目标范围。P1a 仅打包内部成果。Excel 将非受信文本写成文字单元格，CSV 导出明确选择原值或表格安全模式，HTML 报告转义数据且禁用外部脚本。网页、文档、字段和文件名中的指令都按数据处理。
- 默认不上传样本行、坐标、原文或本地路径。需要外部模型读取内容时另给数据范围和目标提示。日志、错误、事件、模板和诊断导出用同一脱敏出口。独立模型设置与嵌入宿主独立，复用服务端配置解析，不复制密钥。

### 5.2 状态与控制协议

| 当前状态 | 允许动作与目标 |
|---|---|
| `prepared` | 启动后进入 `running`。编译失败不创建可运行任务 |
| `running` | 预检后进入 `awaitingApproval` 或执行一步。可转 `paused`、`failed`、`interrupted`、`cancelled`、`succeeded` |
| `awaitingApproval` | 有效确认后继续，拒绝则以 `cancelled` 结束。修改按新计划重编译，不在检查点内直接替换参数 |
| `paused` | 复核输入和授权后继续，或取消。已完成的前缀不会重复执行 |
| `interrupted` | 执行者失联或外部效果不确定。先核查记录，只允许确认无副作用且可重算的步骤重新尝试 |
| `failed / cancelled / succeeded` | 终态只读。修订或重试建立带 `parentRunId` 的新运行，按血缘复用经验证的本地成果，重新授权 |

`commandId` 在同一运行中唯一。重复相同命令返回已存回执，不重复推进。相同 ID 携带不同内容拒绝。不同命令对同一 revision 的竞争只允许一个提交。状态变更与待处理控制请求分开保存，取消优先于暂停。慢操作在事务外执行，提交时再检查租约、版本和控制请求。

- V2 支持在批次边界检查控制请求。底层无法中断时，界面显示“已请求取消，等待当前操作结束”。若取消先于内部成果提交，清理暂存，不再启动后续步骤。若成功已提交，迟到的取消返回当前终态。
- 外部写入必须先登记意图和幂等标识，再执行，再记录目标回执。结果未知时不得声称已取消或回滚，禁止自动重放。不同驱动没有统一跨库原子性保证。
- 事件最小字段为 `protocolVersion, runId, revision, seq, type, stepId?, payload`。类型包括 `runPrepared`、`stepStarted`、`progress`、`approvalRequested`、`artifactCommitted`、`verificationCompleted`、`runStateChanged`。同一运行 seq 单调递增。重复丢弃，断档补拉，超出保留窗口时重取快照和游标。
- 稳定错误结构为 `{code, message, stepId?, port?, retryable, details?}`。例如 `TOOL_UNAVAILABLE`、`PORT_MISSING`、`TYPE_MISMATCH`、`PLAN_LIMIT`、`SCOPE_DENIED`、`INPUT_CHANGED`、`STALE_REVISION`、`CHECKPOINT_STALE`、`BUDGET_EXCEEDED`、`INCOMPLETE_INPUT`、`VERIFY_FAILED`、`EFFECT_UNKNOWN`。UI 根据 code 提供操作，不解析中文错误文本。

### 5.3 存储、发布和回收

推荐 V2 在每个宿主私有数据根下单独创建 `harness-v2/state.sqlite` 和 `runs/<runId>/`。独立 CLI、独立 Web、Tauri、原生端不共享同一个任务库。复用 V1 已验证的条件更新、独占锁、检查点和指纹思路，把公共实现下沉到 runtime，保持 V1 表结构、状态含义与命令兼容。

| 拟建表 | 键与必要字段 | 不变量 |
|---|---|---|
| `bindings` | `id PK, owner, scope_id, source_ref, fingerprint, expires_at` | 保存运行前已挂载输入的本地引用，供 CLI 跨进程使用。创建运行时复核并写入 resources，失效后要求重新绑定 |
| `runs` | `id PK, owner, revision, state, plan_version, snapshot, last_seq, request, updated_at` | 按 owner 与 revision 条件更新，受影响行数必须为 1 |
| `attempts` | `(run_id,step_id,attempt) PK, state, effect, input_digest, intent, receipt` | 先记录尝试，再做 I/O。结果不明保留全部核查信息 |
| `resources` | `(run_id,resource_id) PK, kind, version, completeness, metadata, private_binding, digest` | 物理定位仅私有保存，连接记录只存重新授权所需的无密钥引用 |
| `edges` | `(run_id,step_id,attempt,port,resource_id,direction) PK` | 按已提交尝试反查输入输出。跨运行复用另记来源引用 |
| `checkpoints` | `(run_id,id) PK, revision, step_id, digest, decision` | 同一授权只允许消费一次 |
| `events`、`commands` | 分别以 `(run_id,seq)`、`(run_id,command_id)` 为主键 | 回执包含请求摘要，关键事件与状态同一事务写入 |

提交算法按以下顺序实现。

1. 获得运行独占权，短事务登记尝试，提交后解除数据库写锁。执行期间维持独占权，仍接受控制请求。
2. 逐批读取已绑定输入，写入 `staging/<attemptId>/`。输入使用已核验对象或不可变副本。捕获读取中被修改的情况。
3. 校验所有命名输出，关闭句柄，写入大小、行数、摘要和 manifest。同卷将整个暂存目录重命名到不可变成果目录。
4. 在事务内同时提交 resources、edges、状态、关键事件和命令回执。只有事务成功后才能预览或下载。事务冲突留下的孤立目录由对账清理，不能通过枚举文件对外暴露。
5. 启动时对账缺失文件、未提交目录、失联写入和失效授权。保留活动任务、引用中的成果和待核查尝试。用户删除仅清理该任务拥有且无引用的私有副本，保留外部源文件。空间不足时先拒绝新写入并提示可清理范围。

文件系统重命名与 SQLite 提交分属两个操作，需注入两者之间的崩溃测试。外部另存先在目标目录创建临时文件，再检查目标版本及覆盖批准。不能原子替换时返回错误，禁止先删除目标。

## 6. 宿主接入

### 6.1 V2 对外操作映射

下表为新增接口建议，保留现有 `gis-agent:*`、`/api/runs`、`/api/rust/tasks` 和 V1 CLI 行为。HTTP 前缀统一为 `/api/harness/v2`。Rust 原生端直接调用同一服务 API。

| 操作 | Tauri channel | 本机 HTTP | CLI 子命令 |
|---|---|---|---|
| 握手 | `harness:v2:capabilities` | GET /capabilities | `v2 doctor` |
| 绑定输入 | `harness:v2:bind` | POST /resources，上传文件 | `v2 bind --file <path>`，仅终端本地使用 |
| 计划与预检 | `harness:v2:prepare` | POST /runs | `v2 prepare` |
| 控制 | `harness:v2:command` | POST /runs/{id}/commands | `v2 command` |
| 状态与事件 | `harness:v2:snapshot`、`harness:v2:events` | GET /runs/{id}、GET /runs/{id}/events?afterSeq=N | `v2 status`、`v2 events` |
| 成果 | `harness:v2:artifact` | GET /runs/{id}/artifacts/{resourceId} | `v2 artifact` |

**调用时序**　`bind` 返回当前会话的 `resourceId`。创建请求包含 `{draft, bindings, catalogRevision}`，例如将 `bindings.stations` 设为该资源 ID。服务端从可信上下文确定 owner 和 scope，预检后返回 `{runId, revision, state, lastSeq}`。下例为一个批准命令，所有 ID 均取自同一运行最近一次快照，值仅作示意。

```json
{
  "protocolVersion": 2,
  "runId": "run-21",
  "expectedRevision": 4,
  "commandId": "cmd-9",
  "command": { "type": "approve", "checkpointId": "cp-3" }
}
```

控制命令为 `start | pause | resume | approve | reject | cancel`，HTTP 路径与正文 ID 必须相同。提交回执表示命令已接收，终态依据后续事件或快照判断。进程内宿主通过后台队列推进。独立 Web 使用短期 CLI 时由服务端按当前 revision 驱动，每次调用最多推进一个有界步骤，等待审批即停。后台调用不占用 HTTP 控制请求通道，另一个 CLI 进程可登记暂停或取消。服务重启后只对账，不自动继续未知结果的步骤。

- V2 CLI 机器调用使用固定子命令和 `--json`，请求 JSON 经 stdin 输入，stdout 仅输出协议信封，诊断写 stderr。独立 Web 使用宿主创建的私有上传区绑定 ID，禁止客户端传 CLI 命令、原始模板、可执行文件位置和服务器路径。下载按资源 ID 回传受控流。
- HTTP 适配器沿用现有本地启用条件、来源和体积限制，并按会话核验资源归属。关闭执行时禁止绑定、创建与控制。版本不匹配返回 409，能力未启用返回 503，越权返回 403，参数错误返回 422。授权前不泄露其他用户的运行详情。
- 初版事件通过游标轮询及快照恢复，Tauri 可附加 `db-studio:harness-v2-event` 推送。独立 HTTP 可升级 SSE，断连后按相同游标补齐。先保留现有工作台 SSE 协议原样。
- 自然语言入口在宿主创建短期规划上下文，调用 `PlannerPort` 得到草案后走同一 `prepare`。无模型时可用手工工作流。无运行时的纯 TS、第三方宿主、原有 MCP、`apps/cli` 暂仅提供 V1，V2 禁用原因需可见并登记。不能把模型配置或密钥作为 CLI 命令行参数传递。

### 6.2 双端交互与任务中心

| 部位 | [web-only] | [rust-only] | 一致行为 |
|---|---|---|---|
| 入口 | `packages/gis-agent-ui/src/harness/HarnessPanel.tsx`，在现有面板按能力展示 | `crates/app-native/src/harness_panel.rs`，从既有工作台调用 | 模式、输入、可用能力、不可用原因；没有图层时允许表格工作流 |
| 工作区 | React 资源列表与按需预览，复用现有地图 | egui 列表、表格与现有地图 | 只显示已登记资源。表格、问题集和报告可切换，标示预览和全量差异 |
| 执行 | `HarnessTransport` 与纯 reducer | 后台命令队列与带 runId/revision/seq 的新事件 | 待审批、暂停、取消中、待核查、验证失败清晰可见。审批显示输入、目标、影响和可恢复性 |
| 任务中心 | [task-center.ts](../../../apps/desktop/src/phase1/task-center.ts)、`TaskCenterDrawer.tsx` | [workbench_p1.rs](../../../crates/app-native/src/workbench_p1.rs)、[storage-core/workbench.rs](../../../crates/storage-core/src/workbench.rs) | 持有投影和跳转引用，取消必须发到真实 runner。禁止直接改列表状态伪造取消 |

任务中心新增 `harness-run` 类型及 `runRef`，旧记录使用缺省值反序列化。现有状态无法表达等待审批和暂停，增加 `waiting`、`paused` 并保留原状态映射。给成果增加可选 `resourceRef`，保留旧 path 类型的兼容读取，V2 通过资源接口打开。启动后以运行服务快照校正投影，任务中心不独立重试 Harness 工作。

## 7. 贯穿示例

### 7.1 零图层台账质检

在 `tests/spatial-harness-eval/fixtures/v2/stations.csv` 建立以下合成数据。编码 UTF-8，第一行是字段名。站号按字符串保留前导零，空 city 计为缺失，不改原值。

```csv
station_id,city,lon,lat
001,成都,104.06,30.67
002,成都,104.07,30.68
003,,104.08,30.69
```

模板只描述输入槽。调用 `prepare` 时另附 `bindings`，将 stations 绑定到当前作用域真实文件资源。以下为一份完整草案，字段与工具名称可直接用于契约样例。

```json
{
  "protocolVersion": 2,
  "mode": "general",
  "slots": { "stations": { "kind": "file" } },
  "steps": [
    {
      "id": "read", "tool": "table_read", "toolVersion": 1,
      "inputs": { "source": [{ "slot": "stations" }] },
      "params": { "format": "csv", "encoding": "utf-8", "textColumns": ["station_id"] }
    },
    {
      "id": "profile", "tool": "table_profile", "toolVersion": 1,
      "inputs": { "table": [{ "stepId": "read", "port": "table" }] },
      "params": { "fields": ["station_id", "city"] }
    },
    {
      "id": "check", "tool": "verify_assert", "toolVersion": 1,
      "inputs": { "profile": [{ "stepId": "profile", "port": "profile" }] },
      "params": { "checks": [
        { "metric": "rowCount", "op": "eq", "value": 3, "severity": "error" },
        { "metric": "missing", "field": "city", "op": "eq", "value": 0, "severity": "warning" }
      ] }
    },
    {
      "id": "report", "tool": "doc_create_html", "toolVersion": 1,
      "inputs": {
        "profile": [{ "stepId": "profile", "port": "profile" }],
        "checks": [{ "stepId": "check", "port": "verification" }]
      },
      "params": { "title": "站点台账质检" }
    },
    {
      "id": "deliver", "tool": "artifact_package", "toolVersion": 1,
      "inputs": { "items": [
        { "stepId": "report", "port": "report" },
        { "stepId": "check", "port": "verification" }
      ] },
      "params": { "format": "zip" }
    }
  ]
}
```

**预期结果**　表格 3 行，站号为 001、002、003，city 缺失 1 条。运行成功并显示 1 个警告。ZIP 包含 `report.html`、`verification.json` 和 `manifest.json`。清单列出前两者的摘要、来源、处理版本及规则，排除自身摘要。把行数期望改为 4 后运行应为 `failed / VERIFY_FAILED`，保留只读验收诊断，不执行报告与打包步骤。模板复用后不能凭原任务审批自动运行。

### 7.2 混合任务

P1b 在相同 CSV 上选择 `hybrid`，另挂载一份 WGS84 区县面。先用 `table_read` 输出 TB1，再将 TB1 绑定到 `gis_xy_to_points.table`，显式指定 xField=lon、yField=lat、crs=EPSG:4326。产物为 points 和 rejected 两个端口。后续只将 points 与区县面交给明确支持指定基数的 `gis_spatial_join`。

验收数据设置为两个点各落入一个区县，第三个点落在区县外。选择 `left + oneToMany + intersects`。预期保留 3 个站点，2 个匹配，1 个未匹配。加入一个与首个区县重叠且只覆盖第一个点的面后应输出 4 行、3 个不同站号。没有该基数能力时整份计划拒绝。另造越界坐标行，验证 `输入行数 = 有效点数 + 拒绝行数`，问题行带源行号和原因。

## 8. 首批工具契约

以下 30 项沿用讨论中的候选名。每个输出都受第 5 节的暂存和发布策略约束。表中风险是默认下限，L2 只在任务私有空间写入。接口输入中的类型名代表资源端口，普通字段代表参数。

| ID | 能力 | 输入与输出 | 行为约束 | 任务 |
|---|---|---|---|---|
| 01 | `tool_search` | 关键词、模式、类型 → 描述符摘要 | L1，稳定排序和分页 | T02 |
| 02 | `tool_describe` | 名称、版本 → 参数、端口、示例 | L1，包含能力子集与限制 | T02 |
| 03 | `tool_capabilities` | 当前作用域 → 可用和缺失能力 | L1，不返回其他会话资源 | T02 |
| 04 | `fs_list` | directory → 文件清单 table | L1，分页，递归深度有上限 | T10 |
| 05 | `fs_glob` | directory、相对模式 → 文件清单 table | L1，组合数据集按组返回 | T10 |
| 06 | `fs_search` | file 或 directory、关键词 → 命中 table | L1，只读允许的文本，标明截断和行号 | T10 |
| 07 | `fs_read` | file、范围、编码 → document | L1，分块读取，标注范围与完整性 | T10 |
| 08 | `fs_write` | document、逻辑文件名 → file | L2，仅新建草稿，不接收绝对路径 | T10 |
| 09 | `fs_archive` | files 或 archive、动作 → archive 或文件集合 | L2，通用压缩和受控解压；业务成果清单由 27 负责 | T10 |
| 10 | `table_read` | source:file → table:table | L2，先支持 CSV，再扩展 XLSX，保留源行号和显式文本列 | T05、T10 |
| 11 | `table_profile` | table、fields → profile:table | L2，全量缺失数、行数、类型，近似指标另标算法和误差 | T05 |
| 12 | `table_query` | tables、查询规范 → table | L2，首版字段投影、筛选、分组和排序由结构化参数编译 | T10 |
| 13 | `table_join` | left、right、键、基数 → table、issues | L2，显式 null、冲突、重复键和膨胀策略 | T10 |
| 14 | `table_compare` | before、after、主键、容差 → changes、issues | L2，重复键列为歧义，禁止按首条匹配 | T10 |
| 15 | `table_write_excel` | tables、工作表配置 → file | L2，保留前导零，超限明确分表或拒绝，回读验证 | T10 |
| 16 | `db_describe_table` | connection、授权表 → 字段元数据 | L1，限制到授权库、schema、表 | T11 |
| 17 | `db_query` | connection、受限只读查询 → queryResult | L1 预览或 L2 全量落盘。区分模式，不接收原始连接串 | T11 |
| 18 | `db_export` | 全量 queryResult 或可重开的一致性快照 → file | L2，必须具备可验证全量路径，外部另存另审 | T11 |
| 19 | `gis_snap_geometry` | source、reference、容差与单位 → layer、issues | L2，明确坐标单位、冲突策略和位移上限 | T12 |
| 20 | `gis_fix_dangles` | 线、悬挂问题集、修复规则 → layer、issues | L2，多个合理目标只报告，不自动连线 | T12 |
| 21 | `gis_compare_layers` | before、after、匹配键 → 配对表、issues | L2，主键优先，歧义单列 | T12 |
| 22 | `gis_detect_changes` | 前后图层、配对表、阈值 → 变化图层、明细 | L2，区分新增、删除、位置和属性变化 | T12 |
| 23 | `gis_repair_encoding` | 数据集、编码策略 → 新副本、issues | L2，只写可确定的值，保留原始字节来源 | T12 |
| 24 | `doc_create_word` | 模板、tables、图片 → report | L2，缺失占位符阻止发布，生成后回读 | T13 |
| 25 | `doc_create_html` | profile、checks、标题 → report | L2，首版离线自包含，字段与统计值来自绑定产物 | T05 |
| 26 | `viz_chart` | table、图型与字段 → image | L2，固定排序、单位和聚合规则，提供原始表引用 | T13 |
| 27 | `artifact_package` | items、格式 → archive | L2，包含成果、校验结果、来源和摘要清单 | T05 |
| 28 | `batch_run` | 清单、受信工作流、失败策略 → 批次汇总 | 编排，逐项继承最高风险，先展开计费与授权 | T13 |
| 29 | `verify_assert` | profile、checks → verification | 编排，仅允许指定指标与比较符，失败按严重度处理 | T05 |
| 30 | `artifact_list` | runId、过滤条件 → 已提交产物列表 | L1，按所有者、运行和保留状态过滤 | T04 |

其中 L1 查询返回有界视图。如需把清单、搜索结果或文本物化为后续可复用的文件型资源，升级为 L2 并走暂存提交。V2 对现有 `gis_xy_to_points`、`gis_spatial_join`、`gis_topology_check` 等的适配属于既有工具补齐，单独评测。

### 8.1 新增一个工具的标准流程

以 `table_compare` 为例，后续开发者可照此复用。

1. 在 `crates/harness-runtime/src/tools/table/compare.rs` 新建 `CompareParams` 和 `CompareExecutor`，参数拒绝未知字段。注册两张 full table、至少一个匹配键、显式字段映射、数值容差和重复键策略。输出 changes 和 issues。
2. 在 `prepare` 中验证键存在、字段类型兼容、两端都已完整读取，估算临时空间。列名通过已校验的字段 ID 引用。业务逻辑函数只依赖行读取器、比较规则和结果写入器。
3. 在 `execute` 中使用有界分批和磁盘索引处理。键为 null 或重复时进入 issues。按键稳定排序，变更项保存原值和新值。每批检查取消。返回命名输出和两侧计数。
4. 在 `registry.rs` 注册执行器，导出契约与能力。两个客户端优先使用通用表格预览。没有全新资源类型时，无需新增一条 IPC、React 页面或 egui 面板。
5. 写入相同输入、空表、重复键、null、前导零、容差边界、超预算、取消中断和跨宿主一致性用例。断言两侧各自的已配对、未配对和歧义行数之和等于该侧输入行数。对外发布前补齐工具清单、示例与双端验收记录。

## 9. 实施任务

**执行顺序**　T01 → T02 → T03 → T04 → T05 → T06 → T07 / T08。T07 和 T08 均通过才签收 P1a。T09、T10、T11 依赖 P1a，可分别交付。T12 依赖 T09，T13 依赖 T10 和 T12。各任务内先写测试并确认因预期缺口失败，再实现，复跑同一命令并记录结果。提交范围使用 `feat(shared)`、`feat(web)`、`feat(rust)` 等仓库约定。

路径简写如下，后文新建的文件与测试均为拟定位置。目录未存在时随首个任务创建。

| 简写 | 根目录 |
|---|---|
| C | `crates/harness-core/` |
| R | `crates/harness-runtime/` |
| U | `packages/gis-agent-ui/src/harness/` |
| E | `tests/spatial-harness-eval/` |
| W | `apps/gis-agent-standalone/src/` |
| S | `crates/spatial-harness-standalone/` |

### T01 · 固定 V1 行为与差异 [web+rust]

- [ ] 新增 `E/fixtures/v1/gis-tools.json`、`E/catalog-v1.test.ts` 和 `crates/gis-agent/tests/catalog_v1.rs`。先提供空快照，断言 Rust 与 TS 内置名称各 63、唯一且与快照吻合，输出差集。插件单独统计。
- [ ] 由 `all_tool_descriptors()` 生成排序快照，用 `createGisToolRegistry` 的实际列表交叉验证。记录两个实现各自风险、输出、基数和环境限制，已知行为差异以具名用例保留。不要把已有精确数量断言改成大于等于 63。
- [ ] 执行 `cargo test --manifest-path crates/Cargo.toml -p gis-agent --test catalog_v1` 和 `pnpm exec vitest run tests/spatial-harness-eval/catalog-v1.test.ts`。复跑现有 CLI `unsupported_database_step_stops_before_first_approval` 和 Tauri `gis_agent_runtime_reports_all_63_tools`。新工具接入后这些 V1 断言仍须通过。

### T02 · 目录、协议和计划编译 [shared]

- [ ] 新建 `C/Cargo.toml`、`C/src/lib.rs`、第 3 节的核心模块和 `C/tests/compile.rs`。R1/R3 断言为 `compile(general + file) → Ok`、`compile(no slots + tool_search) → query only`、`compile(缺 mask) → PORT_MISSING`、`compile(末步未知) → TOOL_UNAVAILABLE`，后两者执行器调用次数为 0。查询接口通过发现路径验证，不编入数据步骤。
- [ ] 实现第 4 节 `compile_plan` 和 `Catalog::resolve(name, version, scope)`。补重复步骤、伪造权限、端口错型、空数组、循环、步骤超限与无法满足一对多请求的反例。
- [ ] 新增 `C/examples/export_schema.rs`、`scripts/generate-harness-protocol.mjs`、`contracts/harness/v2/` 和 `U/protocol.generated.ts`。核心只导出协议和端口类型。T05 起另由 `R/examples/export_catalog.rs` 从执行器导出工具参数，生成脚本合并两份快照，禁止核心依赖具体工具。生成器的 `--check` 模式只比对，不覆盖。正反例同时经过 serde 和 TS 侧验证。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p harness-core --test compile` 与 `node scripts/generate-harness-protocol.mjs --check`。验收为协议快照无漂移、未知版本整单拒绝、V1 名称解析不变。

### T03 · 工作区和资源绑定 [shared]

- [ ] 新建 `R/Cargo.toml`、`R/src/{lib,workspace,ports}.rs`、`R/tests/scope.rs`。验证 R2、同名不同文件、路径穿越、目录联接、SHP 缺 dbf、TAB 成员变更、会话关闭后访问、可移植模板不携带私有绑定。
- [ ] 实现 `Workspace::bind(Grant, Source) -> Result<ResourceView, HarnessError>`、`Workspace::open(&BoundInput) -> Result<VerifiedReader, HarnessError>`。文件指纹覆盖内容、组合成员和所选子图层。撤销授权后即使缓存存在也要重新判定。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p harness-runtime --test scope`。越界失败时临时输出数为 0，公共输出不含绝对路径或凭据。Windows 联接点用例需在 Windows 实测。

### T04 · 单步执行、持久化、审批和成果 [shared]

- [ ] 新增 `C/tests/transitions.rs`、`R/tests/recovery.rs`。以固定时钟、记录调用次数的假执行器验证 R2/R5。并发批准应满足 `accepted == 1 && executions == 1`。未知外部结果应满足 `state == interrupted && replayCount == 0`。
- [ ] 新建 `R/src/{registry,service,runner,store,artifacts}.rs` 和 `R/migrations/0001_init.sql`。实现第 4 节的 `transition`、`ToolExecutor`、`RunStore`、`HarnessService`，落地第 5 节时序。登记 `artifact_list`。复用 [CLI 回归场景](../../../crates/spatial-harness-standalone/tests/cli.rs)，禁止调用 V1 的索引审批兜底。
- [ ] 在“取得锁之后、执行过程中、重命名后、事务提交前后”分别模拟退出。验证旧快照不受影响、完成步骤未重放、未提交成果不可见、暂停与取消只作用于目标任务。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p harness-core -p harness-runtime`。两进程争用时只能有一个写入者。重复命令回执相同，过期 revision 明确冲突。

### T05 · 第一条离线工作流 [shared]

- [ ] 新增第 7 节 CSV、`E/fixtures/v2/stations.plan.json`、`R/tests/stations.rs`。先断言 `rowCount == 3`、`missing.city == 1`、`warnings == 1`、`zipEntries == 3`。再用期望 4 行的断言验证失败分支。
- [ ] 在 `R/src/tools/table/{read,profile}.rs`、`tools/verify.rs`、`tools/report.rs`、`artifacts.rs` 实现 10、11、29、25、27。工具按声明端口推进，配置空字符串、空值、无效编码、重复表头与数值解析策略。默认重名表头和无效编码显式失败。
- [ ] 加入 BOM、引号内换行、001、零数据行、单行过大、磁盘不足和 R4。流式生成 50,001 行，仅末行缺 city，验证全量统计和 ZIP 清单。断言失败诊断应在本次运行可读。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p harness-runtime --test stations`。禁用模型、GDAL 和外部数据库时结果相同，原始 CSV 摘要不变。

### T06 · CLI 与通用规划入口 [shared] [rust-only]

- [ ] 在 `S/tests/v2.rs` 测试 `v2 doctor/bind/prepare/command/status/events/artifact`。独立临时根目录、无配置和无图层也能完成 T05。拒绝旧程序未知协议、模型注入的绝对路径、未授权数据和未知工具。
- [ ] 修改 `S/Cargo.toml`、`S/src/main.rs`，新增 `S/src/v2.rs`。在 V1 的 `--input` 校验之前分流。新增 `R/src/planner.rs`，定义 `PlannerPort::propose(PlanningContext) -> PlanDraft` 的可失败异步接口及固定模板实现，宿主模型只提供草案。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p spatial-harness-standalone --test cli --test v2`。两套命令共存，V2 不读取 V1 审批。用本地模拟模型验证 R1、工具筛选和数据脱敏；标明这不是外部模型验收。

### T07 · 两个桌面入口与任务中心 [web+rust]

- [ ] 新增 `U/state.test.ts`、`src-tauri/src/native_harness.rs` 内的 dispatch 测试、`crates/app-native/src/harness_panel.rs` 内的事件归并测试。注入重复、跳号和旧任务事件，要求最终视图与快照一致。R5 取消之后不可继续生成 ZIP。
- [ ] Web 修改 `packages/gis-agent-ui/src/{index.ts,GisAgentPanel.tsx}`，新增 `U/{transport.ts,state.ts,HarnessPanel.tsx}`。在 `apps/desktop/src/{GisAgentPanel.tsx,gis-agent-plugin.ts,contracts.d.ts}` 接线。在 `src-tauri/src/lib.rs` 声明 native_harness 模块，经 `src-tauri/tauri-bridge.js`、`src-tauri/src/native_ipc.rs` 的通道清单和 dispatch 接到服务。耗时步骤在后台执行，不能等待整个任务结束才返回 runId。
- [ ] Rust 修改 `crates/app-native/src/main.rs` 只增加模块、后台消息和视图路由。新 `harness_panel.rs` 提交命令并显示快照。同步更新两个宿主的 Cargo.toml、各自锁文件和第 6 节任务中心。任务中心的取消按钮须产生真实 command 回执。
- [ ] 运行第 10 节双端门禁。分别在 Tauri 和原生程序完成“选择 CSV → 审批 → 取消 → 新建 → 下载 → 重启打开成果”，记录 runId、事件、产物复读结果。注入模型不可用时手工流程仍正常。

### T08 · 独立 Web 与便携包 [web+rust]

- [ ] 扩展 `W/server.test.ts`，测试未开启执行、非回环、跨会话、版本不匹配、上传超限、伪造模板、删除后下载和重复批准。全部拒绝场景核查 CLI 未执行未授权步骤。
- [ ] 新建 `W/harness-v2.ts` 与 `W/web/HarnessV2.tsx`，修改 `W/server.ts`、`W/web/App.tsx`。复用已有本地进程封装、模型提供者和 React 组件。仅传预定义参数和服务器已绑定资源。版本协商失败不回退 V1。
- [ ] 修改 `scripts/test-spatial-harness-portable.py`，保留 V1 地图、双图层和模板用例，新增无图层工作流、审批后重启、下载并读包、断连恢复、跨会话隔离。运行第 10 节便携包命令。用与包匹配的二进制实测后才标记 P1a 通过。

### T09 · 既有 GIS 工具的全量适配 [shared] [web+rust]

- [ ] 新建 `R/tests/hybrid.rs`、`crates/gis-agent/tests/operation_parity.rs`。覆盖第 7.2 节、50,001 行末批、读取超 64 MiB、面中孔洞、部分重叠、空结果、缺 CRS、缺 L2、相交对超预算。对面积为 100 的方形裁去面积 40 的条带，真实差集面积应为 60，不能丢失整个要素。
- [ ] 新增 `crates/gis-agent/src/operations.rs` 暴露类型化的单算子接口，`R/src/tools/gis.rs` 做资源绑定。将 `vector_tools.rs` 与 `execution.rs` 中可共享的计算下沉，V1 只在行为等价时复用。表格转点直接消费完整表格读取器。矢量全量读取参考 `write_enriched_metrics_streaming` 的批处理及尾批，使用 [gdal_ffi.rs](../../../crates/gis-core/src/gdal_ffi.rs) 的 `gdal_preview_attributes_streaming` 时显式消除预览上限，检查读写错误、取消和行列配对。
- [ ] 将 [overlay.rs](../../../crates/gis-agent/src/overlay.rs) 的几何算法与独立版输入限制分离。公共 OGR/GEOS 计算可落入 `crates/gis-core/src/spatial_ops.rs`。保留 V1 开关与约束，V2 明确声明 left/inner、oneToMany/first、空匹配、字段前缀、单位和边界谓词。大图层先用空间索引筛候选，禁止无预算笛卡尔积。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p gis-agent --test operation_parity`、`cargo test --manifest-path crates/Cargo.toml -p harness-runtime --features gis --test hybrid` 和共享层门禁。V1 默认构建和 `--features standalone-overlay` 分开验证，避免 Cargo feature 合并掩盖旧路径。

### T10 · 文件与本地表格 [shared] [web+rust]

- [ ] 新建 `R/tests/files.rs`、`R/tests/tables.rs`，测试目录作用域、组合文件、编码、解压超限、CSV 多行字段、Excel 前导零和日期、重复键、null、类型冲突、超预算与取消。首轮先通过 04–09，再做 10 的 Excel 扩展与 12–15。
- [ ] 在 `R/src/tools/fs.rs` 实现受控文件操作，目录枚举返回资源引用。新增 `R/src/tools/table/{query,join,compare,xlsx}.rs`。编译结构化查询并绑定值，限制来源为已登记表，不允许任意 SQL、ATTACH、扩展加载、任意文件函数。连接基数可能膨胀时先估算并设置硬上限。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p harness-runtime --features xlsx --test files --test tables`。回读导出的 XLSX 检查 Sheet、中文、字段类型、公式文本和行数。缺少 xlsx feature 时必须能处理 CSV，并给出 Excel 不可用原因。

### T11 · 数据库只读能力 [web+rust]

- [ ] 新建 `R/tests/db_port.rs`、`crates/db-core/tests/harness_read.rs`。先以隔离 SQLite 样本验证只读、取消、超出预览上限、未授权表、连接撤销和同名跨库。真实 PostGIS 另列验证，独立 CLI 未注入端口时应整单拒绝。
- [ ] 在 `R/src/tools/db.rs` 实现 16–18。定义 `DatabasePort` 的 `describe`、`preview`、`stream`、`cancel` 四项能力。宿主从授权引用解析连接。首版仅接受限定表、列、谓词和排序的结构化请求。只读连接、对象授权、参数绑定、资源限制同时生效。
- [ ] 复用 [db-core](../../../crates/db-core/src/lib.rs) 的 `list_columns`、`execute_preview`。现有 `execute_query_full` 返回 `QueryResult`，不作为具备有界流式能力的证明。新建 `crates/db-core/src/harness_read.rs` 提供分批读和取消。实现该能力的驱动才能开放全量导出。重新查询必须标明快照是否相同，无法保证时不得冒充原快照。
- [ ] 在 `src-tauri/src/native_harness.rs` 和 `crates/app-native/src/harness_panel.rs` 分别接入授权提供者。运行 `cargo test --manifest-path crates/Cargo.toml -p db-core --test harness_read` 和 `cargo test --manifest-path crates/Cargo.toml -p harness-runtime --test db_port`。验证预览截断、全量导出计数、取消后停止读取、日志和模板无凭据。

### T12 · 空间治理 [shared] [web+rust]

- [ ] 新建 `crates/gis-agent/tests/governance.rs` 和 `R/tests/governance.rs`。先补齐可定位的重复、重叠和线悬挂问题集，再依次实现 21/22、23、19/20。问题集至少包含稳定源 ID、问题类型、位置、证据和规则版本。
- [ ] 新建 `crates/gis-agent/src/governance/{compare,encoding,repair}.rs`。对比按稳定键匹配，键歧义不得自动更新。几何比较前校验 CRS 与容差单位。新增、删除、几何和属性变化分别计数，允许同一要素同时发生两类修改。
- [ ] 编码修复优先复用 [encoding.rs](../../../crates/gis-core/src/encoding.rs) 的 `plan_encoding_repair`、`prepare_gis_encoding_copy`。识别返回原路径的透传情况，不能把源数据当作可清理副本。对有损字节和不确定文本保留原值、输出诊断，禁止将猜测、错误标签或候选列表写入业务字段。
- [ ] 吸附参考 [snapping.rs](../../../crates/gis-core/src/snapping.rs) 已有索引和几何表示。现有编辑吸附含像素容差，批处理必须在明确的地面距离单位下计算。先输出建议、变更前后几何和最大位移，再创建新副本并复检。歧义、位移越界、新增非法几何均阻止自动应用。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p gis-agent --test governance` 与 `cargo test --manifest-path crates/Cargo.toml -p harness-runtime --features gis --test governance`。用原文件摘要、复检问题数、几何容差和未确定字段原值作为验收证据。

### T13 · 批处理与业务交付 [shared] [web+rust]

- [ ] 新建 `R/tests/delivery.rs`，用三个合成区县模拟“正常、缺字段、重复执行”。验证 failFast 和 continueOnError 两种策略、只重试失败项、取消后不派发新项、相同文件名不互相覆盖。
- [ ] 新增 `R/src/{batch,workflow}.rs` 与 `R/src/tools/{word,chart}.rs`。将 28 编译为受限子计划，每个输入独立绑定和记账。首版禁止 batch 嵌套，按父任务共享总预算。汇总中列出每项状态和失败原因，部分失败不可显示为全部通过。
- [ ] 24、26 使用已提交的数据和图像引用生成图表、Word 模板报告，再由 27 打包。实现目标成果反向裁剪和输入参数化，复用模板不继承连接授权和批准。
- [ ] 运行 `cargo test --manifest-path crates/Cargo.toml -p harness-runtime --test delivery`。解包回读图表源数据、Word 表格、图片引用、摘要和计数。两端选择相同工作流，比较可复现内容，排除时间戳和运行 ID。

## 10. 验收与发布

### 10.1 必须留存的证据

以下全部为**待验收**。每一行按宿主分别登记通过、失败、阻塞或有意不适用，并写明实际运行入口、提交、构建 feature、环境、数据摘要、输出值、截图或事件日志、未覆盖范围。建议保存在 `docs/parity-audit/spatial-harness-v2-acceptance.md`，敏感数据留在本地脱敏处理。

| 编号 | 任务 | 通过标准 |
|---|---|---|
| A01 | V1 回归 | TS/Rust 内置 63 项集合保持，Tauri 统计、CLI 数据库预拒绝、旧审批、旧快照、旧地图及模板用例通过 |
| A02 | General 工作流 | Tauri、egui、独立 CLI、独立 Web Rust 面板均在零图层情况下完成第 7.1 节。实际打开 ZIP 和 HTML 核实数字 |
| A03 | 混合工作流 | 同一输入在支持指定谓词与基数的宿主得到第 7.2 节结果。能力不足时显示缺口，执行次数为 0 |
| A04 | 资源与审批 | 越界、撤权、过期授权、并发批准、修改参数、替换输入、重启后复用旧令牌全部按规则处理，原件摘要不变 |
| A05 | 恢复与取消 | UI 点击能定位真实 runId，控制到达执行者，取消读写后不提前报成功。重启不重跑已完成步骤，未知副作用等待核查 |
| A06 | 规模与完整性 | 50,001 行、超过 64 MiB 和百万行分别测量，记录总行数、末行、耗时、峰值内存和临时磁盘。超过预算应明确失败，无残缺成果 |
| A07 | 真实数据库 | 每种宣称支持的驱动分别记录只读授权、参数绑定、流式能力、取消与数据回读。模拟执行器通过不能替代 |
| A08 | 模型与部署 | 固定草案、本地模拟模型、实际配置模型分开记录。验证无模型离线、无 GDAL 的表格链路、纯 TS 禁用提示、Windows legacy 构建与便携包解压启动 |
| A09 | 扩展工具 | 30 个 ID 逐项记录可见性、正例、拒绝例和输出证据。P1a 只签收已纳入的子集，不用总注册数推断完成度 |

对齐比较应基于规范化数据、端口、错误码、审批等级和血缘。浮点几何按声明容差比较，表格按稳定键比较。ZIP、PDF、DOCX 等容器中的时间戳不同可以忽略，内容与条目不能省略。预览预算允许不同，但必须可看出截断。

### 10.2 验证命令

在仓库根目录执行。先记录 V1 现有失败与缺失依赖。新增 crate、feature、脚本和测试必须等对应任务落地后再运行。

```powershell
# 现有基线
git status --short
git rev-parse HEAD
pnpm --filter @db-studio/gis-agent test
pnpm --filter @db-studio/gis-agent-ui test
pnpm --filter @db-studio/gis-agent-standalone test
pnpm exec vitest run --pool=threads tests/spatial-harness-eval/runner.test.ts
cargo test --manifest-path crates/Cargo.toml -p gis-agent
cargo test --manifest-path crates/Cargo.toml -p gis-agent --features standalone-overlay
cargo test --manifest-path crates/Cargo.toml -p spatial-harness-standalone
cargo test --manifest-path src-tauri/Cargo.toml --lib gis_agent

# V2 实现后
node scripts/generate-harness-protocol.mjs --check
pnpm exec vitest run tests/spatial-harness-eval/catalog-v1.test.ts
cargo test --manifest-path crates/Cargo.toml -p harness-core -p harness-runtime
cargo test --manifest-path crates/Cargo.toml -p harness-runtime --features gis,xlsx
cargo test --manifest-path src-tauri/Cargo.toml --lib harness
cargo test --manifest-path crates/Cargo.toml -p app-native harness

# 双端发布门禁，两个 Cargo 入口均须执行
pnpm run typecheck
pnpm run build
pnpm run test
pnpm run check:win2012
cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path crates/Cargo.toml -p gis-core
cargo test --manifest-path crates/Cargo.toml -p db-core
git diff --check
```

Windows 便携包验收依赖本地 GDAL、已缓存构建依赖、Python Playwright 与 Edge。使用独立输出目录，避免误测历史二进制。

```powershell
$out = Join-Path $env:TEMP ("spatial-harness-" + [guid]::NewGuid().ToString("N"))
& ./scripts/package-spatial-harness.ps1 -Offline -IncludeWeb -OutputDirectory $out
$zip = @(Get-ChildItem -LiteralPath $out -File -Filter '*-web.zip')
if ($zip.Count -ne 1) { throw "需要唯一的新构建便携包" }
python scripts/test-spatial-harness-portable.py $zip[0].FullName
```

便携包检查不覆盖 Tauri 和原生桌面。真实模型测试使用单独的受控样本与显式配置，普通回归不得依赖用户密钥或生产数据。每条命令分别核对退出码。

### 10.3 灰度和回退

1. **暗发布**　V2 通过宿主配置 `harnessV2.enabled` 控制，默认关闭。内部先开放发现与模拟执行，再开放本地 CSV、临时成果、GIS、DB。独立 Web 继续要求原有本机执行许可。未通过工具级测试不得出现在该宿主的可执行清单。
2. **兼容读写**　V1 快照只由 V1 读取。导入旧模板时展示转换清单，按已验证的工具版本、参数与连线逐项转换成副本。未知工具、歧义输出、旧差集或首匹配语义不明时保留原运行入口，禁止静默替换。V2 模板发给 V1 要明确拒绝。
3. **回退**　先禁止新建 V2 任务，暂停派发并等待正在运行的操作到安全边界。对账未决写入，保存快照和成果。关闭 V2 入口，V1 继续运行。保留 V2 数据库及版本匹配的只读导出工具，不执行降级覆盖，不自动回放任务。
4. **替换条件**　某个 V1 工具只有在双端真实链路、模板兼容、故障语义、结果与资源预算均验证后，才允许迁移默认入口。TS 插件和 MCP 保留独立兼容测试，另行决定是否扩展到 V2。

## 11. 后续能力目录

本节记录完整方向，供后续迭代拆分。它们不计入首期验收。优先复用现有工具和受控工作流。引入外部运行时、厂商服务或跨任务自动执行时，应另写清权限、部署、失败恢复和测试数据。

### 11.1 GIS 候选池

共 60 项，**包含**首批 19–23，计数与工具适配、既有能力补齐分开。以下按 `gis_` 命名，表内省略统一前缀。

| 专业方向 | 候选工具 | 前置条件与代表性验收 |
|---|---|---|
| 质量与修复 8 | `snap_geometry`、`fix_dangles`、`fix_overlap`、`fix_gaps`、`remove_slivers`、`remove_holes`、`check_connectivity`、`check_coverage` | 问题集、容差、规则优先级。带真实孔洞的面不得误填 |
| 清洗与编码 8 | `repair_encoding`、`profile_attributes`、`standardize_fields`、`map_schema`、`validate_attributes`、`normalize_address`、`fuzzy_match`、`fill_missing_values` | 复用 table 规则。字段映射可逆，未确定值仅记问题 |
| 变化检测 6 | `compare_layers`、`match_features`、`detect_changes`、`geometry_diff`、`generate_patch`、`apply_patch` | 先生成差异与审查包。目标版本变化必须阻止应用 |
| 网络 7 | `build_network`、`shortest_path`、`service_area`、`od_matrix`、`route_optimization`、`network_trace`、`network_impact` | 权重、方向、跨层连接规则。断网、单行线和不可达终点单测 |
| 空间统计 7 | `dbscan`、`kmeans`、`kernel_density`、`hotspot_analysis`、`spatial_autocorrelation`、`location_allocation`、`weighted_overlay` | 坐标单位、邻域、标准化和固定随机种子。小样本与参考计算比对 |
| 定位 6 | `detect_crs`、`validate_crs`、`coordinate_transform`、`geocode`、`reverse_geocode`、`linear_reference` | 复用重投影，区分推断和已确认 CRS。地址外发需目标授权 |
| 栅格 6 | `raster_calculator`、`raster_align`、`raster_indices`、`raster_change_detection`、`raster_classification`、`viewshed` | 先对齐像元、范围与 NoData，再分块计算并校验接缝 |
| 空间服务 6 | `discover_service`、`fetch_features`、`generate_mvt`、`build_tile_package`、`publish_layer`、`validate_service` | 只使用配置服务。核验分页完整性、离线包回读和发布回执 |
| 大数据 3 | `catalog_directory`、`partition_layer`、`build_spatial_index` | 复用文件目录与批处理。验证分块计数、边界重复及索引失效 |
| 制图 3 | `map_layout`、`map_atlas`、`map_label` | 复用 `map-export`。多页导出逐页验证范围、字体、标注及比例尺 |

### 11.2 通用工具与 Harness 扩展

| 能力组 | 后续接口示例 | 应用边界 |
|---|---|---|
| 文件与数据 | `fs_diff/hash/copy/move/delete`、`table_clean/transform/pivot/validate`、`db_compare_schema/import/execute` | 斜杠表示同前缀的独立操作。先复用查询或工作流，外部写入需差异预览和回退方案 |
| 文档、图像与知识 | `doc_read/extract_pdf/ocr/template/create_pdf/create_pptx`、`image_inspect/analyze/extract_location`、`knowledge_index/search/read` | 保存页码、单元格或来源位置，扫描件与模型提取标记证据和不确定性 |
| 网络与浏览器 | `web_search/fetch/download/request`、`browser_open/snapshot/fill/click/screenshot` | 可选宿主，区分离线、内网、外网。隔离浏览器会话，目标与下载受控，对外提交单独确认 |
| 代码执行 | `exec_environment/python/javascript/script/shell/status/logs/cancel` | 仅在具备进程、文件、网络、资源隔离的专用 worker 中开放。无法提供隔离的宿主不注册，便携基础包不依赖它 |
| 记忆与知识 | `memory_recall/save/forget`、`skill_load` | 工作区隔离、来源、时效、删除和用户确认。检索结果不能赋予执行权限 |
| 成果与诊断 | `artifact_compare/lineage/restore`、`verify_visual`、`diagnose_error`、`repair_plan` | 诊断生成建议，重编译后再执行。恢复产生新版本，保留原成果 |
| 编排与交互 | `workflow_save/run/schedule`、`parallel_run`、`ask_user`、`request_review` | 授权与调度由宿主管理。确定性模板复跑默认不调用模型，失效时暂停 |
| 多 Agent 与 MCP | `agent_delegate/status/collect/review`、受控 MCP 适配器 | 子任务只能缩小权限、共享总预算、独立写入目录。冲突由父运行处理。MCP 新工具通过同一准入流程 |

**下一次开发的起点**　先完成 T01 的 V1 名称与行为基线，再提交 T02 的协议正反例。第一场产品演示使用第 7.1 节原样数据，从空工作台开始，到下载 ZIP 并核对内容结束。该流程通过后再把空间输入、真实数据库和批处理逐项接入。
