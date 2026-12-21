# DB Studio 双版本（Web / Rust）长期维护规范

本文档定义 DB Studio 两个持续迭代版本——**`web` 版本（Rust + React / Tauri）**与**`rust` 版本（纯 Rust GPU 原生版）**——的架构边界、分支策略、差异化限制原则与协作流程。

---

## 1. 版本定义与目录映射

两个版本在同一个 Monorepo 中共存，共用 `crates/gis-core` 作为底层高性能空间内核。

| 版本标识 | 定位 | 技术栈 | 主要目录 |
| :--- | :--- | :--- | :--- |
| **`web`** | 跨系统兼容版（含 Win Server 2012 R2 `legacy` 通道），Web 生态丰富（Monaco / WebView） | Tauri + React + TypeScript Core（共享 Rust GIS 内核） | `apps/desktop`、`packages/*`、`src-tauri`、`apps/cli`、`apps/gis-agent-standalone`、`crates/gis-node` |
| **`rust`** | 高性能原生 GPU 桌面版，启动与大数据量渲染更快 | `eframe` + `egui` + `wgpu` + 纯 Rust 驱动/核心库 | `crates/app-native`、`crates/db-core`、`crates/ai-core`、`crates/storage-core`、`crates/gis-agent` |
| **`shared`** | 双端共享底层空间与 FFI 内核 | Rust（GDAL / GEOS / PROJ FFI + WKB / 栅格热路径） | `crates/gis-core` |

---

## 2. 分支策略：单主干 Monorepo

- **不再长期维护“Web 分支”和“Rust 分支”**，统一在 `main` 主干共存，通过目录、构建入口、Commit Scope 和文档标签区分两个版本。
- 新功能使用短生命周期分支 `feat/<topic>`，开发完毕合入 `main`。
- 若 `web` 版需要独立维护旧发行版（如 Windows Server 2012 R2 `legacy` 通道），使用 **Release Tag / `release/*` 维护分支**，而非永久分叉功能分支。
- **Commit Scope 约定**：
  - `feat(shared): ...` / `feat(gis-core): ...`：影响双端共享层或数据契约
  - `feat(web): ...`：仅影响 `web` 版
  - `feat(rust): ...`：仅影响 `rust` 版
  - 若同一需求分批提交，尽量拆分 commit，便于生成双端发版日志和排查回归。

---

## 3. 差异化原则：行为语义一致，阈值按端配置

新功能开发时，两个版本在**业务语义、交互路径和数据格式兼容**（如连接配置、团队配置包、GeoJSON/NDJSON 导出、AI 分级审批 L1/L2/L3）上应保持一致；但在**性能敏感阈值与渲染实现**上允许且应当显式区分：

| 维度 | `web` 版本（Tauri + React） | `rust` 版本（eframe + wgpu） | 维护约定 |
| :--- | :--- | :--- | :--- |
| **渲染引擎与性能** | WebView / DOM / Canvas，渲染相对较慢 | 原生 GPU（`wgpu`），吞吐与交互响应更快 | 不强求像素级 UI 一致，允许各自发挥渲染优势 |
| **查询结果预览上限** | 默认更保守（如 `1,000 行 / 16 MiB`），超大结果走流式导出 | 可按原生性能放宽默认预览上限与内存缓存 | 上限集中在各自常量/配置中定义，UI 需明确展示“已预览 / 总行数 / 省略提示” |
| **空间预览限制** | 严格控制要素数、顶点简化/采样与内存占用，防 WebView 卡顿 | 可承载更高要素密度与 GPU 直接绘制 | 两端都需提供截断/采样提示，但阈值各自独立 |
| **平台兼容性** | 需兼容 Windows Server 2012 R2（`legacy` 通道：WebView2 109 + Node 18） | 不受 WebView2 约束 | `check:win2012` 约束仅针对 `web` 版与共享 `crates/gis-core` |

> **禁止事项**：不要在未评估性能影响的情况下把 `web` 版的保守预览/采样限制直接放宽到与 `rust` 版一致，也不要为了“数字对齐”把 `rust` 版的高性能上限降级到与 `web` 版相同。

---

## 4. 共享层（`crates/gis-core`）红线

1. 修改 `crates/gis-core` 会同时影响 `web`（`src-tauri`、`crates/gis-node`）和 `rust`（`crates/app-native`），必须同时检查两端调用与构建。
2. 保持 `crates/Cargo.toml` 中 `[profile.release]` 的 **`lto = false`**，避免 LLVM 为 `gis-core` / `gis-node` 引入不兼容 Windows Server 2012 R2 的导入库依赖。
3. 保持 `[profile.release.build-override]` 的 **`strip = "none"`**，避免 Windows release 构建脚本出现 `os error 1450`。

---

## 5. 新功能双端检查清单

每次新增、修改或重构功能时，按以下顺序执行：

1. **标注影响标签**：`[shared]` / `[web+rust]` / `[web-only]` / `[rust-only]`（单端独有需注明原因）。
2. **明确双端差异**：提前列出该功能在 `web` 与 `rust` 下的查询行数限制、空间预览采样/要素上限、UI 承载形态差异。
3. **共享层优先**：若涉及空间算子、编解码或通用协议，优先落在 `crates/gis-core` 或明确契约，避免两套重复实现分叉。
4. **登记同步状态**：若本次只实现了一端，在 [feature-inventory.md](parity-audit/feature-inventory.md) 中记录另一端为**待补齐**或**有意差异/不适用**。
5. **分别验证**：
   - **`web` 版**：
     ```powershell
     pnpm run typecheck
     pnpm run build
     pnpm run test
     pnpm run check:win2012   # 涉及桌面兼容或构建脚本时
     ```
   - **`rust` 版**：
     ```powershell
     cargo check --manifest-path crates/Cargo.toml -p app-native
     cargo test --manifest-path crates/Cargo.toml -p db-core
     ```
   - **共享层 `crates/gis-core`**：同时运行 `cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native` 与 `cargo check --manifest-path src-tauri/Cargo.toml`。

---

## 6. 建议的 CI 演进（合入 `main` 后）

当前 [.github/workflows/ci.yml](../.github/workflows/ci.yml) 主要覆盖 `web` 端（`pnpm typecheck / build / test` 与 Docker 集成测试）。`feat/rust-native-next` 合入 `main` 后，建议按路径过滤拆分为独立 job：

- `web-verify`：当 `apps/`、`packages/`、`src-tauri/`、`crates/gis-core/`、`crates/gis-node/` 变更时触发。
- `rust-verify`：当 `crates/` 变更时触发（`cargo check -p app-native` 及相关 crate 单测）。

---

## 7. 双端基线检查记录

| 日期 | 分支 | 检查项 | 结果 | 备注 |
| :--- | :--- | :--- | :--- | :--- |
| 2026-12-21 | `feat/rust-native-next` | `git diff main..HEAD`（非 `crates/` 与 `crates/gis-core`） | 通过（低风险） | 仅改 `scripts/lib/process-env.mjs`（新增 MSVC BuildTools 路径）；`crates/gis-core` 与 `crates/gis-node` 在已提交历史中无差异 |
| 2026-12-21 | `feat/rust-native-next` | `cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native` | 通过（`1.86s`） | 含当前工作区未提交的 `gis-core` 改动；仅 `db-core` 有 6 条 `rustls` deprecation warning（`mysql.rs`、`postgres.rs`） |
| 2026-12-21 | `feat/rust-native-next` | `cargo check --offline --manifest-path src-tauri/Cargo.toml` | 环境缺 `link.exe` | 离线依赖解析通过，`gis-core v0.1.0` 进入检查且无报错；`tauri-runtime` / `tauri-runtime-wry` build script 需要 MSVC `link.exe`（需通过 VS Developer Prompt 或 `scripts/lib/process-env.mjs` 注入环境后重跑） |

