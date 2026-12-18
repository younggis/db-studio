# @db-studio/gis-agent

独立的 GIS Agent 模块：受控 GIS 工具、作用域与审批护栏、会话持久化、模板编排、本地 MCP 服务与插件化宿主接入。

## 架构评审摘要

拆分前的 GIS Agent 与通用 SQL/Mongo AI 一起放在 `@db-studio/ai` 中，主要问题：

1. **依赖方向混乱**：`@db-studio/ai` 为了 GIS Agent 依赖 `@db-studio/gis` 与重型 GDAL 运行时，只想用 SQL 助手的宿主也被迫携带 GIS 依赖。
2. **模型传输与编排耦合**：`BuiltinTsAgentEngine` 直接引用 `@db-studio/ai` 的 `createToolChatCompletion` 与 `ChatModelConfig`，无法脱离特定 Provider 接入其他模型运行时。
3. **宿主逻辑混在模块里**：`GisAgentSessionManager` 原先位于 `apps/tauri-sidecar`，包含桌面端模型配置解析；其他宿主无法直接复用会话、持久化、模板、预览导出等能力。
4. **MCP 适配位置错误**：本地 MCP 服务是 GIS 专属，却放在通用 `@db-studio/ai/src/mcp`。
5. **扩展点不足**：工具注册表只加载内置工具，不能显式注册/替换 `gis_*` 插件工具；引擎也无法注入 GDAL/分析运行时。

拆分后的边界：

```text
@db-studio/gis                 GDAL / SpatiaLite / 矢量与栅格分析算法（无 AI 依赖）
        ▲
        │
@db-studio/gis-agent           独立 GIS Agent 模块（本包）
  ├─ types / scope / context / approval / guardrails  类型、会话沙箱、上下文与审批护栏
  ├─ engine + prompt + args                           编排循环、系统提示词与参数编辑校验
  ├─ tools/                                           工具契约、共享工具、注册表、PostGIS 下推
  │   ├─ descriptors-core / overlay / data            内置矢量与数据工具（按领域拆分）
  │   └─ descriptors-vector-advanced / raster         第一阶段质检工具与第二阶段本地栅格工具
  ├─ session / templates                              GisAgentSessionManager 与模板（可独立运行）
  ├─ mcp / mcp-cli                                    本地 stdio MCP 服务与启动器
  └─ plugin                                           createGisAgentPlugin 宿主接入门面
        ▲
        │
@db-studio/ai                  通用 SQL/Mongo AI 与 Provider（不再依赖 @db-studio/gis）
apps/desktop、apps/tauri-sidecar、apps/cli   仅作为宿主通过适配器接入
```

`src/tools.ts` 仅保留兼容导出入口，内置工具按领域拆分到 `src/tools/descriptors-*.ts`，避免单文件继续膨胀。`src/engine.ts` 的默认提示词与审批参数编辑逻辑分别位于 `src/prompt.ts`、`src/args.ts`。

本包的 `package.json` 只依赖 `@db-studio/gis`，**不依赖 `@db-studio/ai`、Electron、Tauri 或桌面路径**。

## 宿主接入（插件门面）

```ts
import { createGisAgentPlugin, createSessionScope } from "@db-studio/gis-agent";

const plugin = createGisAgentPlugin({
  id: "my-host.gis",
  dataDirectory: "/data/gis-agent",
  env: process.env,
  // 任意模型适配器；不要求 @db-studio/ai
  modelClient: async ({ messages, tools, signal }) => {
    return myLlmClient.completeWithTools({ messages, tools, signal });
  },
  // 可选：按 run 的 modelId 延迟解析模型客户端
  // resolveModelClient: async (modelId) => createMyClient(modelId),
});

const { sessionId, scope } = await plugin.sessions.createSession({
  files: ["/data/roads.geojson"],
});
const { runId } = await plugin.sessions.startRun({ sessionId, prompt: "检查几何并裁剪" });

// 或者直接创建引擎；MCP 服务需要 live SessionScope：
// import { createSessionScope } from "@db-studio/gis-agent";
const engine = plugin.createEngine();
const mcp = plugin.createMcpServer({ scope: createSessionScope({ sessionId: "mcp" }) });
plugin.registerTool({
  name: "gis_my_custom_tool",
  description: "宿主自定义受控工具",
  risk: "L2",
  inputSchema: { type: "object", properties: {}, additionalProperties: false },
  async execute(args, ctx) {
    return { summary: "done", data: {}, warnings: [] };
  },
});
```

### 模型适配契约

本模块只定义 `AgentModelClient` / `AgentModelRequest` / `AgentModelCompletion`（见 `src/types.ts`）：

```ts
type AgentModelClient = (request: {
  config?: unknown;
  messages: AgentToolMessage[];
  tools: AgentToolDefinition[];
  signal: AbortSignal;
}) => Promise<{ content: string; toolCalls: AgentToolCall[] }>;
```

- `BuiltinTsAgentEngine({ modelClient })` 可注入默认客户端；
- `engine.startRun({ modelClient, modelConfig })` 可按 run 覆盖；
- `GisAgentSessionManager` 支持 `modelClient` 或 `resolveModelClient(modelId)`；
- 宿主适配器示例：`apps/tauri-sidecar/src/host/gis-agent-session.ts` 将 `@db-studio/ai` 的 `ChatModelConfig` 转换为 `AgentModelClient`；`apps/cli/src/gis-agent-cli.ts` 在 CLI 入口注入同一适配。

### 运行时注入

`BuiltinTsAgentEngine` 接受 `createRuntime`，默认使用随包 GDAL/Spatialite：

```ts
createRuntime: ({ env, scope, onLog }) => ({
  gdal: new GdalService(env, { onLog }),
  analysis: new SpatialAnalysisService({ gdal, onLog, tempRoot: scope.sessionTempDir }),
})
```

宿主可以替换为自定义 GDAL 路径、共享服务或 mock。还可通过 `systemPrompt` 构建器覆盖默认提示词的品牌/领域描述，同时保留完整的默认护栏说明：

```ts
const plugin = createGisAgentPlugin({
  dataDirectory,
  systemPrompt: ({ defaultPrompt, toolNames }) =>
    `${defaultPrompt}\n\n当前宿主：MyApp；可用工具：${toolNames.length} 个`,
});
```

## 工具扩展

`GisToolRegistry` / `createGisToolRegistry(extraTools)` 支持注册自定义 `gis_*` 工具：

- 名称必须匹配 `/^gis_[a-z][a-z0-9_]*$/`，风险等级只能是 `L1`/`L2`/`L3`；
- 默认不允许覆盖内置工具，显式 `{ replace: true }` 才可替换；
- 新工具自动参与引擎的 L1/L2/L3 审批流程；
- 接收栅格句柄的插件工具需声明 `rasterAware: true`（默认与内置行为一致，拒绝栅格句柄）；
- `register(tool, { replace })`、`unregister(name)`、`list()`、`get(name)` 可用于动态扩展。

## 独立运行

### 1. 本地 MCP stdio 服务（可直接执行）

```bash
pnpm --filter @db-studio/gis-agent build
node packages/gis-agent/bin/dbstudio-gis-mcp.mjs --file ./roads.geojson --output-dir ./exports --auto-approve-temp
# 或
pnpm --filter @db-studio/gis-agent mcp -- --file ./roads.geojson --yes
```

仅暴露 `gis_*` 工具；`--yes` 自动批准 L3 导出/写入，`--auto-approve-temp` 仅自动批准 L2 临时步骤；其余审批会拒绝。退出时清理临时工作区。

> 独立运行时需要本机可用的 GDAL/OGR 工具链：设置 `DBSTUDIO_GDAL_BIN` 指向 GDAL `bin` 目录，或将 `ogrinfo`/`ogr2ogr`/GDAL 栅格工具加入 `PATH`、设置对应 `GDAL_DATA`/`PROJ_DATA`。桌面宿主通常由打包资源注入这些环境变量。

程序化使用：

```ts
import { runGisMcpCli } from "@db-studio/gis-agent";
await runGisMcpCli({ files: ["./roads.geojson"], outputDir: "./exports", stdin: process.stdin, stdout: process.stdout });
```

### 2. 独立运行会话管理器

```ts
import { GisAgentSessionManager } from "@db-studio/gis-agent";

const sessions = new GisAgentSessionManager({
  dataDirectory: "/data/gis-agent",
  resolveModelClient: async (modelId) => myClientFor(modelId),
});
await sessions.createSession({ sessionId: "s1", files: ["/data/roads.geojson"] });
await sessions.startRun({ sessionId: "s1", prompt: "生成 1km 格网" });
```

会话事件、模板、运行日志均持久化在 `dataDirectory/gis-agent-sessions/`，没有桌面 sidecar 依赖。

### 3. 直接使用无宿主引擎

```ts
import { BuiltinTsAgentEngine, createSessionScope, GisAgentSessionManager } from "@db-studio/gis-agent";
```

## 迁移说明

- `@db-studio/ai` 不再导出 GIS Agent/MCP 类型与实现；请改为从 `@db-studio/gis-agent` 导入。
- `@db-studio/ai` 仅保留通用 Provider/SQL/Mongo AI 能力，不再依赖 `@db-studio/gis`。
- GIS 运行时服务仍从 `@db-studio/gis` 导入；本包负责 Agent 编排与受控执行边界。
- 桌面端 `apps/tauri-sidecar` 保留薄适配器 `GisAgentSessionManager`，仅负责把桌面模型配置转换为 `AgentModelClient`。
- CLI 保留交互式 `runGisAgentCli`（通过 `createToolChatCompletion` 适配模型），MCP 启动逻辑已下沉到本包。
