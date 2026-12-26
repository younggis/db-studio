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

文件配置的非空字段优先。使用环境变量提供密钥时，只修改模型或温度不会将密钥写入配置文件。通过页面主动输入的密钥仍存入独立目录的 config.json，请限制该目录的访问权限。旧版已经保存的密钥不会自动删除。

切换 Base URL 后需为新地址提供凭证。仅提供 OPENAI_API_KEY 且未指定地址时使用 https://api.openai.com/v1，请同时设置 OPENAI_MODEL。使用第三方兼容接口时，请成对设置 GIS_AGENT_BASE_URL 和 GIS_AGENT_API_KEY，或成对设置 OPENAI_BASE_URL 和 OPENAI_API_KEY。嵌入 DB Studio 时不读取此独立配置。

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

## 可选的 Rust 任务列表

只在本机回环监听时启用。将环境变量 GIS_AGENT_RUNTIME_BIN 设为支持 jobs 命令的 spatial-harness.exe 绝对路径，GIS_AGENT_DATA_DIR 指向 CLI 使用的同一个私有数据目录。启动独立 Web 后，顶栏「Rust 任务」可查看任务 ID、版本、状态及待处理请求，点击刷新重新读取。不要把可执行文件放到上传目录。未启用时保持原有工作台。

只读列表仅运行固定的 jobs --json 命令。该列表不暴露任务文本、文件路径或审批按钮。原有工作台执行仍使用 TS 引擎，Rust 任务通过独立 CLI 创建与控制。

## 在本机 Web 中执行 Rust 空间任务

从仓库根目录打开 PowerShell，以已经安装工作区依赖为前提。先解压包含 GDAL 目录的最新独立程序，然后按实际位置设置路径。只在可信本机环境使用，不要通过代理公开服务。

~~~powershell
$env:GIS_AGENT_HOST = "127.0.0.1"
$env:GIS_AGENT_RUNTIME_BIN = "C:\Tools\spatial-harness-0.1.0-win64\spatial-harness.exe"
$env:GIS_AGENT_WEB_EXECUTION = "1"
pnpm --filter @db-studio/gis-agent-standalone run build
pnpm --filter @db-studio/gis-agent-standalone start
~~~

1. 打开服务输出的本地地址，点击顶栏「Rust 任务」。选择 GeoJSON FeatureCollection，编排 1 到 5 步缓冲区、质心、修复几何、凸包、几何指标、多部件拆分、重投影（EPSG:4326 或 EPSG:3857）操作，或选择「模型规划」后输入指令，点击「创建任务」。请求体上限 8 MiB，缓冲距离至少 0.01 米且最多 100,000 米。
2. 核对文件名、要素数和参数后批准，或在审批前取消。可通过任务下拉框切换任务。每一步使用前一步的结果。双图层操作和几何指标输出 GeoJSON，其余工具输出 GeoPackage。预览时可叠加相同坐标系的图层样本，支持开关图层、缩放和平移。点击图形可高亮对应属性行，点击行号可高亮图形。属性样本默认 10 行，可选 100 或 500 行、20 列及 256 KiB，单元格超过 80 字符可悬停查看。下载保留完整结果。
3. 结束后可确认删除该 Web 任务和托管结果，先下载需要保留的文件。Web 运行时位于数据目录的 web-runtime 子目录，普通 CLI 的 jobs 目录独立。请勿在 web-runtime 内混入其他工作文件。

默认仅开放只读列表。开启执行后仍不接受任意路径、外部模板、数据库或导出工具。模型规划复用独立 Web 的模型设置，发送任务描述、首个要素的几何类型和是否有辅助输入，不发送文件或字段内容。模型只能提出步骤、缓冲距离和目标坐标系，服务端验证后重新构造流水线。单服务进程最多同时处理两个创建或执行请求、八个任务接口请求，子进程超时为 5 分钟。超时请刷新核对状态，中断任务不自动重放。Web 单步计算开始后不能强制停止。关闭 GIS_AGENT_WEB_EXECUTION 后重启服务即可恢复只读模式。

真实执行回归测试需将 HARNESS_TEST_BIN 指向解压后的程序，再运行 `pnpm exec vitest run --pool=threads apps/gis-agent-standalone/src/server.test.ts`。该测试使用临时数据目录。

## Windows 本地整合包

在仓库根目录执行 `./scripts/package-spatial-harness.ps1 -IncludeWeb -OutputDirectory <新目录>`。需已构建工作区依赖、Node 22+、pnpm、Rust 和仓库内 GDAL。解压后双击 Start Spatial Harness.cmd。启动器使用内置 Node、随机本机端口与同源限制。服务使用当前用户的独立 Web 配置和数据目录。可在启动前通过 GIS_AGENT_DATA_DIR 指定其他私有目录。保留启动窗口，结束前确认任务已停止。此包只供本地测试，未完成第三方许可审查，不能对外分发。

### 在 Web 和 CLI 间复用方案

「复用步骤」将任务步骤复制到手动编排区。请核对当前选择的输入文件，再点创建任务。旧审批不会继承。「导出 CLI 模板」下载仅含处理方案的 spatial-plan.json。把模板放到独立包目录，使用自己的输入文件启动新任务。

```powershell
.\spatial-harness.exe prepare --input examples/point.geojson --template spatial-plan.json --json
```

通过 resume 逐步审批，详见 CLI 说明。仅使用可信模板。Web 端不接收外部模板。

### 双图层与地图

可在五步以内任意组合单图层和双图层工具。裁剪和差集使用合并后的面掩膜。相交按相交对输出，空间连接保留主图层并取首个相交对象。辅助属性以 join_ 开头，同名冲突时停止。两份输入使用无自定义 crs 的标准 WGS84 GeoJSON，合计请求上限 8 MiB。第二输入固定为辅助图层。双图层运行预算为每层 10 万要素、32 MiB 读取预算、两层要素数乘积不超过 200 万、输出要素 JSON 合计 64 MiB。超限请拆分输入。导出的双图层模板在 CLI 需要按主、辅顺序指定两个 --input。

地图按所选级别重新预览前 N 个要素，几何预算 512 KiB。颜色控件调整图层颜色，↑ 置顶，× 移除预览。Shift 拖动按屏幕外包框选择可见样本，结果只用于快速查看。完整精确运算请使用双图层工具。
