# DB Studio 打包与发布指南

仓库根目录提供**统一交互式入口**（`package.bat`）以及**每个常用构建通道的独立 `.bat` 快捷脚本**，同时也提供对应的 `pnpm` 命令，方便在双击、PowerShell 或 CI 中直接调用。

## 一、快捷脚本总览

| 场景 | 独立 `.bat` 快捷脚本 | 对应 `pnpm` 命令 | 输出位置 |
| :--- | :--- | :--- | :--- |
| **统一交互菜单** | `package.bat` | — | 按提示选择以下任意通道 |
| **1. 本地测试包（快速验证）** | `build_test_package.bat` | `pnpm run package:test` | `src-tauri/target/release/db-studio.exe` |
| **2. 现代版部署包（Win10/11 / Server 2016+）** | `build_modern_package.bat` | `pnpm run package:modern` | `release-tauri/modern/`（NSIS + MSI + Portable ZIP + `manifest.json`） |
| **3. Windows Server 2012 R2 兼容包** | `build_legacy_package.bat` | `pnpm run package:legacy` | `release-tauri/legacy/`（随包 WebView2 109 + Node 18） |
| **4. 独立 GIS AI 助手部署包（ZIP）** | `build_gis_agent_standalone.bat` | `pnpm run package:gis-agent` | `release-gis-agent/`（免安装目录 + ZIP + 一键启动脚本 + `manifest.json`） |
| **5. 独立 GIS AI 助手 Docker 镜像** | `build_gis_agent_docker.bat` | `pnpm run package:gis-agent:docker` | 本地镜像 `db-studio/gis-agent-standalone:latest` |

## 二、各通道说明

### 1. 本地测试包（`build_test_package.bat`）
- 仅构建桌面前端资源、Sidecar 与 Tauri 可执行程序，不打 NSIS/MSI 安装包，构建最快，适合日常联调与功能验收。

### 2. 现代版正式部署包（`build_modern_package.bat`）
- 适用于 Windows 10 / 11 与 Windows Server 2016 及以上版本。
- 产出 `setup.exe`、`.msi`、`portable.zip` 与 SHA-256 `manifest.json`。

### 3. Windows Server 2012 R2 兼容包（`build_legacy_package.bat`）
- 首次打包前需先下载随包运行时（仅需执行一次，后续复用缓存）：
  ```powershell
  pnpm --filter @db-studio/desktop run tauri:webview2
  pnpm --filter @db-studio/desktop run tauri:node
  ```
- 产出随包 WebView2 109 与 Node 18 的完整安装包及免安装 ZIP，目标机器无需预装运行时。

### 4. 独立 GIS AI 助手部署包（`build_gis_agent_standalone.bat`）
- 自动构建 `@db-studio/gis-agent-standalone` 依赖链（服务端 + Web 前端），打包输出到 `release-gis-agent/`：
  - `db-studio-gis-agent-standalone-<版本>-win64.zip`
  - 解压后包含 `start-gis-agent.bat`（Windows 一键启动）、`start-gis-agent.sh`（Linux/macOS 启动）以及可选附带的随包 GDAL 运行时（若本机存在 `apps/desktop/resources/gdal`）。
  - 启动后浏览器访问 `http://127.0.0.1:4173`。

### 5. 独立 GIS AI 助手 Docker 镜像（`build_gis_agent_docker.bat`）
- 使用 `apps/gis-agent-standalone/Dockerfile` 构建内置 `gdal-bin` 与 `libsqlite3-mod-spatialite` 的 Linux 容器镜像，适合政企/团队内网服务器部署。
- 启动示例：
  ```powershell
  docker compose -f apps/gis-agent-standalone/docker-compose.yml up -d
  ```
