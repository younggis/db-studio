# Sidecar 瘦身与 `node.exe` 移除路线图（`feat/phase3-slimming`）

## 已完成里程碑（2026-12-25）

1. **彻底移除 Phase-0 预编译壳子（`apps/desktop/src/vendor/*`）**
   - 删除 40 个预编译 vendor 文件（`1.47 MB` 源码）及 `jsx-runtime-compat.ts` / `react-compat.ts` / `react-dom-compat.ts` / `vendor-compat.ts`。
   - `GisControls.tsx`、`LazyDataTable.tsx`、`Phase3Launcher.tsx` 改用原生 `antd` 与 `@monaco-editor/react`。
   - `main.tsx` 直接挂载源码 `AppSource.tsx`（单一 React 19 实例 + `QueryClientProvider` + `ConfigProvider`），保留 `SafeSelect`/`SafeAutoComplete` 用于 Windows Server 2012 R2。
   - **实测效果**：
     - `apps/desktop/dist/renderer`：**`3.69 MB` → `2.67 MB`**（**-1.02 MB / -27.7%**）
     - Vite 构建耗时：**`17.88s` → `9.79s`**（**-45%**）
     - `AppSource.tsx` 成为运行态唯一入口，原生打通 `remote`、`netdiag` 与全部 19 引擎工作区。

2. **Sidecar Bundle 全量压缩**
   - `apps/tauri-sidecar/build.mjs` 开启 `minifyIdentifiers: true`。
   - **实测效果**：`sidecar/index.js`：**`10.19 MB` → `8.08 MB`**（**-2.11 MB / -20.7%**）。

3. **建立 Rust 原生拦截路由（`src-tauri/src/native_ipc.rs`）**
   - `sidecar::invoke_ipc` 在转发 `node.exe` 前优先查询 `native_ipc::try_handle`。
   - 已接入 `sidecar:ping` 作为零依赖探针示例。
   - 已有 **77 个**原生 Rust `#[tauri::command]`（DM8、GIS 原生检查/预览、高清出图、SSH/FTP 远程运维、网络诊断、菜单、DPAPI）。

## 剩余 82 个 IPC 通道迁出清单（目标：最终移除 `66.63 MB` `node.exe`）

| 通道分组 | 目标 Rust crate | 优先级 | 说明 |
| :--- | :--- | :---: | :--- |
| `connections:*`（7） | `storage-core` + `dpapi.rs` + `db-core` | P1 | 连接配置加密存储与连接测试已存在 Rust 实现 |
| `database:*`（~18） | `db-core` | P1 | 含 PG/MySQL/MariaDB/SQLite/MSSQL/Oracle/CH/Trino/ES/Redis/Neo4j；需补齐流式导出与缓存结果集句柄 |
| `mongo:*`（~10） | `db-core::mongodb` | P2 | MongoDB CRUD 与 GeoJSON 导入导出 |
| `gis-agent:*`（23） | `gis-agent` | P2 | `crates/gis-agent` 已完整实现 63 工具与审批流 |
| `ai:*`（7） | `ai-core` | P2 | 模型设置、连通性测试、SQL/Mongo 助手流式输出 |
| `gis:*`（~10） | `gis-core` | P3 | 矢量交换、编码检测、图层体检与图层编辑 |
| `backup:*` / `schema-sync:*` / `automation:*` / `bi:*` | `db-core` + `storage-core` | P3 | 依赖文件对话框与本地 JSON 持久化 |

当以上分组全部接入 `native_ipc::try_handle` 并通过端到端回归测试后，即可移除 `src-tauri/tauri.conf.json` 中的 `sidecar` 资源映射与 `66.63 MB` `node.exe`。
