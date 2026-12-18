# GIS AI 助手（独立运行版 · `gis-agent-standalone`）

`@db-studio/gis-agent-standalone` 是 DB Studio **GIS AI 助手**的独立运行壳，基于可插拔的分层架构构建，无需启动 Tauri 桌面壳或连接数据库即可独立运行本地矢量/栅格空间分析与自然语言编排。

## 架构分层

```text
packages/gis             ── GDAL / OGR / SpatiaLite / GEOS / 栅格与矢量分析引擎
packages/gis-agent       ── 宿主无关核心（GisAgentPlugin、SessionManager、ScopeGuard、MCP Server）
packages/gis-agent-ui    ── 宿主无关 React UI（GisAgentPanel + GisAgentTransport + HTTP/SSE Adapter）
apps/gis-agent-standalone── 独立 HTTP+SSE 后端 + 全屏 Web 前端壳（本应用）
apps/desktop             ── DB Studio 桌面壳通过 Tauri IPC Adapter 挂载同一份 UI 与内核，并支持插件热开关
```

## 快速启动

### 1. 开发模式（热重载后端 + Vite 前端）

```powershell
pnpm install
pnpm run gis-agent:dev
```

- 后端服务默认监听：`http://127.0.0.1:4173`
- Web 前端默认访问：`http://localhost:5178`（`/api` 自动代理到后端）

### 2. 生产构建与单端口运行

```powershell
pnpm run gis-agent:build
pnpm run gis-agent:start
```

构建后后端会自动托管 `dist/web` 静态资源，直接浏览器访问 `http://127.0.0.1:4173` 即可使用。

### 3. Docker 一键容器化部署（含 GDAL / SpatiaLite）

适合团队内网服务器部署，多人通过浏览器直接使用：

```bash
# 在仓库根目录构建并启动
docker compose -f apps/gis-agent-standalone/docker-compose.yml up -d --build
```

容器内置 `gdal-bin` + `libsqlite3-mod-spatialite`，会话、上传文件、导出产物与配置持久化到 Docker 命名卷 `gis_agent_data`（挂载 `/data`）。可通过环境变量传入 `GIS_AGENT_API_KEY`、`GIS_AGENT_BASE_URL`、`GIS_AGENT_MODEL`，或在网页右上角「模型设置」「数据库管理」中配置。

## 模型与 GDAL 配置

支持两种方式配置 OpenAI-compatible 大模型（网页设置优先于环境变量，并持久化至 `~/.gis-agent/config.json`）：

1. **网页界面配置**：点击顶部栏「模型设置」填入 `Base URL`、`Model ID`、`API Key`。
2. **环境变量配置**：

| 环境变量 | 说明 | 默认值 |
| :--- | :--- | :--- |
| `GIS_AGENT_API_KEY` / `OPENAI_API_KEY` | 大模型 API Key | 空（需配置后方可运行 Agent） |
| `GIS_AGENT_BASE_URL` / `OPENAI_BASE_URL` | OpenAI-compatible 接口地址 | `https://dashscope.aliyuncs.com/compatible-mode/v1` |
| `GIS_AGENT_MODEL` / `OPENAI_MODEL` | 模型 ID | `qwen3.6-flash` |
| `GIS_AGENT_HOST` | 监听地址 | `127.0.0.1` |
| `GIS_AGENT_PORT` | 监听端口 | `4173` |
| `GIS_AGENT_DATA_DIR` | 会话、上传文件、导出文件与配置目录 | `~/.gis-agent` |
| `DBSTUDIO_GDAL_BIN` | GDAL `bin` 目录路径 | 自动探测 `apps/desktop/resources/gdal/bin` 或系统 `PATH` |

## HTTP + SSE API 概览

| 方法与路径 | 用途 |
| :--- | :--- |
| `GET /api/health` | 健康检查与插件能力描述 |
| `GET /api/runtime` | 探测 GDAL / SQLite / SpatiaLite / GEOS 状态 |
| `GET / PUT /api/config` | 读取 / 保存独立模式模型配置（不回传明文 `apiKey`） |
| `GET / POST /api/connections`、`DELETE /api/connections/:id`、`POST /api/connections/:id/test` | 管理本地 PostGIS 连接配置（持久化至 `~/.gis-agent/connections.json`，不回传明文密码） |
| `GET /api/connections/:id/{databases,schemas,tables}` | 查询已保存 PostGIS 连接的数据库、Schema 与表清单 |
| `GET /api/events` | SSE 实时事件流（`AgentRunEvent`） |
| `POST /api/uploads` | 浏览器拖拽/选择的本地 GIS 文件上传到沙箱目录 |
| `POST /api/sessions` | 创建受控会话（`SessionScope`） |
| `GET / DELETE /api/sessions/:id` | 查询会话作用域 / 关闭并清理临时目录 |
| `POST /api/sessions/:id/files` | 向会话工作集追加图层 |
| `POST /api/sessions/:id/connections`、`DELETE /api/sessions/:id/connections/:connId` | 对当前会话动态授予/撤销 PostGIS 连接读写权限 |
| `POST /api/sessions/:id/postgis-tables` | 将已授权 PostGIS 空间表注册为工作集 `L*` 句柄 |
| `GET /api/sessions/:id/layers/:handleId/preview` | 获取矢量或栅格图层预览 |
| `POST /api/sessions/:id/layers/:handleId/export` | 导出临时图层至 `~/.gis-agent/exports` |
| `POST /api/runs` | 启动自然语言 Agent Run |
| `POST /api/runs/:id/checkpoints/:checkpointId` | 审批/修改参数/拒绝 Checkpoint |
| `POST /api/runs/:id/{pause,steer,abort}` | 暂停、步间纠偏、立即中止 |
| `GET /api/runs/:id/log?format=log\|json` | 导出运行日志 |
| `GET /api/templates`、`POST /api/runs/:id/templates`、`POST /api/templates/run`、`DELETE /api/templates/:id` | 可复用 ETL 流水线模板管理 |

## 嵌入到其他 Web / 桌面应用

任意 React 宿主均可通过 `@db-studio/gis-agent-ui` 直接嵌入同一套交互面板：

```tsx
import "@db-studio/gis-agent-ui/styles.css";
import { GisAgentPanel, createHttpSseGisAgentTransport } from "@db-studio/gis-agent-ui";

const transport = createHttpSseGisAgentTransport("http://127.0.0.1:4173");

export function MyGisWorkspace() {
  return <GisAgentPanel transport={transport} mode="standalone" active />;
}
```
