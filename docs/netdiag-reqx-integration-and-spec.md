# ReqX 网络测试工具箱（`netdiag`）双端集成方案与开发规范

**文档定位**：将本地已开发的 `F:\knowledgebase\Reqx` 中的网络测试与诊断能力（`crates/netdiag`）集成至 DB Studio 的唯一设计真相源（SSOT），包含源码调研结论、双端架构设计、测试方案、验收条件与分阶段开发路径。  
**目标路径**：`docs/netdiag-reqx-integration-and-spec.md`  
**参考源仓库**：`F:\knowledgebase\Reqx`（MIT 协议）  
**覆盖版本**：`[shared]`（`crates/netdiag`）、`[web]`（`src-tauri`、`apps/desktop`）、`[rust]`（`crates/app-native`）  
**双端原则**：**所有网络测试能力必须在 `web` 版与 `rust` 版双端 100% 具备**，底层共享同一套 `crates/netdiag` Rust 引擎，上层分别融入各自原生 UI 体系。

---

## 1. ReqX 源码调研结论与集成边界

### 1.1 源码关键发现（直接决定低成本集成可行性）
经对 `F:\knowledgebase\Reqx` 源码核验，得出以下核心结论：
1. **`crates/netdiag` 事实上已完全零耦合**：虽然 `Reqx/crates/netdiag/Cargo.toml` 声明了 `apiforge-core.workspace = true`，但 `netdiag/src/` 全部 16 个源码文件中对 `apiforge_core` 的引用数为 **0**。删除该冗余依赖后，`crates/netdiag` 可直接作为独立 crate 迁入 `db-connect/crates/netdiag`。
2. **Rust 底层依赖高度重合**：`netdiag` 使用的 `tokio 1`、`reqwest 0.12`（`rustls-tls`）、`rustls 0.23`、`tokio-rustls 0.26`、`tokio-util 0.7`、`chrono 0.4`、`serde 1`、`uuid 1` 与 `db-connect/crates/db-core` 主版本完全一致，不会引发严重的依赖树膨胀。
3. **现成 Tauri 命令逻辑可直接复用**：`Reqx/apps/desktop/src-tauri/src/lib.rs`（第 650–900+ 行）已经完整封装了 20 余个 `netdiag_*` / `webhook_*` / `tcp_*` 命令与流式事件推送，可直接迁移重构为 `src-tauri/src/netdiag_commands.rs`。
4. **发现两处集成时应顺手修复的细节**：
   - `Reqx` 中 `netdiag_cidr_scan` 创建了临时 `CancellationToken::new()` 但未注册进任务池，导致前端无法中途取消网段扫描；集成时需纳入 `NetDiagManager` 统一取消。
   - `Reqx/crates/netdiag/Cargo.toml` 使用 `webpki-roots = "0.26"`，而 `db-connect/crates/db-core` 使用 `webpki-roots = "1"`；集成时需核对 `tls.rs` 兼容性并尽量统一版本，减少重复编译。
5. **前端样式与图表库差异**：`Reqx` 前端使用 `Tailwind CSS 3` + `Recharts` + `React 18`；`db-connect` 使用 `Ant Design 6` + `lucide-react` + `React 19`（无 Tailwind、无 Recharts）。因此 Web 端**复用业务逻辑与类型定义，UI 层用现有 Ant Design + 轻量 SVG 折线图重写**，实现前端 **0 新增 npm 依赖**。

### 1.2 集成范围与 Non-Goals

| 类别 | 模块 | 归属 | 本次是否集成 | 说明 |
| :--- | :--- | :--- | :--- | :--- |
| **连通性与监测** | TCPing、ICMP Ping（含系统 ping 自动降级）、批量端口扫描、CIDR 网段扫描、持续连通性监测、一键快速诊断 | `[shared]` + `[web+rust]` | **是（P0）** | 对应 `tcping.rs`、`ping.rs`、`quick.rs`；扩展默认数据库常用端口（`3306/5432/1433/1521/5236/6379/27017/8123/9030`） |
| **HTTP 链路耗时** | 五阶段瀑布图（DNS / TCP / TLS / TTFB / Download） | `[shared]` + `[web+rust]` | **是（P0）** | 对应 `http_trace.rs` |
| **DNS / TLS / CORS** | DNS 单查与多服务器对比（系统/阿里/CF/Google）、TLS 证书链与过期天数检查、CORS 预检诊断 | `[shared]` + `[web+rust]` | **是（P0）** | 对应 `dns.rs`、`tls.rs`、`cors.rs` |
| **IP / 子网 / 端口** | 本机网卡与公网 IP 查询、CIDR 子网计算、本机监听端口与进程过滤 | `[shared]` + `[web+rust]` | **是（P0）** | 对应 `ip_info.rs`、`cidr.rs`、`local_ports.rs` |
| **Socket 与路由** | UDP 文本/Hex 探测、Traceroute 逐跳追踪、原始 TCP 交互收发客户端 | `[shared]` + `[web+rust]` | **是（P1）** | 对应 `udp.rs`、`trace.rs`、`tcp_client.rs` |
| **本地调试服务** | Webhook Echo Server（自定义端口/状态码/响应体，实时查看回调报文） | `[shared]` + `[web+rust]` | **是（P1）** | 对应 `webhook.rs`（通过 Cargo feature `webhook` 可选开关，默认开启） |
| **与 DB Studio 联动** | 数据库连接右键 / 连接报错弹窗「一键网络诊断」、SSH 主机右键「TCPing / 持续监测」 | `[web+rust]` | **是（P0）** | 自动带入 `host:port`，打通“连不上库 → 诊断网络 → SSH 排查”闭环 |
| **非本次范围** | ReqX 完整 API 调试器、批量测试 Runner、压测 Bench、MITM 系统代理抓包、`tree-sitter` 代码互转、虚拟 Hosts | — | **否（Non-Goal）** | 避免引入 `tree-sitter` C 编译链与系统代理接管风险，保持 DB Studio 轻量化定位 |

---

## 2. 集成方式选型与包体评估

### 2.1 代码引入方式：仓内迁入 `[shared]` `crates/netdiag`
对比三种引入方式：
- **方案 A（推荐采用）：直接将 `Reqx/crates/netdiag` 迁入 `db-connect/crates/netdiag`**，加入 `crates/Cargo.toml` workspace `members`。
  - 优点：双端直接 Rust 原生调用、零进程启动开销、无跨仓库路径断链、CI 与打包脚本自包含、流式进度通过内存 channel 毫秒级回传。
- **方案 B（否决）：相对路径引用 `../../Reqx/crates/netdiag`** — 在其他开发机或 CI 环境极易构建失败。
- **方案 C（否决）：捆绑 `apiforge.exe` CLI 子进程调用** — 额外增加 15+ MB 体积、杀软误报风险高、流式监测/TCP 长连接难以通过 stdout 稳定交互。

### 2.2 兼容性与体积影响评估

| 评估维度 | 结论与控制措施 |
| :--- | :--- |
| **`web` 版增量体积** | 解压后约 **2.0–4.0 MB**，压缩安装包约 **0.9–1.8 MB**；前端不引入 Tailwind / Recharts，**JS/CSS 净增量 < 50 KB** |
| **`rust` 版增量体积** | 单文件解压后约 **2.0–4.0 MB**，压缩后约 **0.9–1.8 MB**；监控折线图直接复用已有的 `egui_plot 0.31`，**零新增 UI crate** |
| **Server 2012 R2 兼容红线** | 保持 `lto = false` 与 `build-override.strip = "none"`；重点核查 `sysinfo 0.35`（关闭不必要的 default features，仅保留 `system` 进程名查询）与 `netstat2 0.11` 在 Win2012 R2 下的导入表，并确保 `ping.rs` 保留系统 `ping.exe` 降级路径 |
| **安全与网络权限** | `local_ports` 仅读取本机监听表；`webhook` 默认仅绑定 `127.0.0.1`（提供切换 `0.0.0.0` 时的风险提示）；`cidr_scan` 强制限制最大扫描主机数（如 `4,096`）与并发上限（如 `128`），防止误扫触发内网防火墙封禁 |

---

## 3. 详细技术设计

### 3.1 `[shared]` 共享内核改造（`crates/netdiag`）

迁入 `db-connect/crates/netdiag` 后，进行以下 5 项标准化整理（保持原有核心算法不变）：

1. **清理 `Cargo.toml`**：
   - 移除 `apiforge-core` 依赖；
   - 将 `axum` 放入可选 feature `webhook = ["dep:axum"]`（放入 `default = ["webhook"]`）；
   - 将 `sysinfo` 精简为 `default-features = false, features = ["system"]` 以降低体积和 OS API 依赖面；
   - 核对 `webpki-roots` 版本与 `db-core` 对齐（`1.x` 或确认无冲突）。
2. **新增统一管理器 `crates/netdiag/src/manager.rs`**：
   将原本散落在 `Reqx` Tauri `AppState` 中的状态收拢到 `crates/netdiag`，供 `src-tauri` 与 `crates/app-native` 共用：
   ```rust
   pub struct NetDiagManager {
       pub monitors: MonitorRegistry,
       pub scans: Mutex<HashMap<String, CancellationToken>>, // 修复 ReqX 中 CIDR 扫描无法取消的问题
       pub traces: Mutex<HashMap<String, TraceHandle>>,
       pub tcp_clients: TcpClientRegistry,
       pub webhook: Mutex<Option<WebhookHandle>>,
   }

   impl NetDiagManager {
       pub fn new() -> Self { ... }
       pub async fn stop_task(&self, id: &str) -> bool { ... }
       pub async fn stop_all(&self) { ... } // 应用退出时统一清理所有后台任务与监听端口
   }
   ```
3. **扩展数据库友好默认端口**：
   在 `parse_targets` 默认端口常量中补充 DB Studio 常见端口：`[80, 443, 8080, 8443, 3306, 5432, 1433, 1521, 5236, 6379, 27017, 8123, 9030, 22, 21]`。
4. **补充结构化一键诊断接口**：
   `quick_diagnose_host_port(host: &str, port: u16, timeout_ms: u64)`：面向数据库/SSH 连接场景（非 HTTP URL），一次性并行执行 **DNS 解析 + TCPing（3 次） + TLS 探测（可选） + 本机出口网卡检查**，直接输出中文诊断结论（如“DNS 解析成功，但 5432 端口连接超时，请检查安全组/防火墙”）。
5. **补齐导出接口**：
   确保 `run_ping` 与 `dns_compare` 在 Tauri 与原生端均有对应入口（`Reqx` 中已实现但桌面端未全部暴露）。

---

### 3.2 `[web]` 版集成设计（`src-tauri` + `apps/desktop`）

#### 3.2.1 Tauri 后端命令（`src-tauri/src/netdiag_commands.rs`）
在 `src-tauri/Cargo.toml` 引入 `netdiag = { path = "../crates/netdiag" }`，在 `src-tauri/src/lib.rs` 中 `app.manage(netdiag::NetDiagManager::new())`，并在 `RunEvent::Exit` 中调用 `stop_all()`。

注册以下 Tauri 命令（高频流式任务优先使用 Tauri 2 `ipc::Channel` 替代全局 Event，避免多标签串流）：

| 分组 | 命令名 | 流式通道 / 返回 |
| :--- | :--- | :--- |
| 连通性与扫描 | `netdiag_tcping`、`netdiag_ping`、`netdiag_parse_targets`、`netdiag_batch_port_scan`、`netdiag_quick_diagnose`、`netdiag_quick_diagnose_host` | 直接返回 JSON 结果 |
| 流式监测与扫描 | `netdiag_cidr_scan`、`netdiag_start_monitor`、`netdiag_traceroute`、`netdiag_stop_task` | 通过 `Channel<T>` 推送进度/心跳/跳点，返回 `task_id` |
| 协议诊断 | `netdiag_dns_lookup`、`netdiag_dns_compare`、`netdiag_tls_inspect`、`netdiag_http_waterfall`、`netdiag_cors_check` | 直接返回 JSON 报告 |
| IP 与端口 | `netdiag_ip_info`、`netdiag_subnet_calc`、`netdiag_local_ports` | 直接返回列表/对象 |
| Socket 与 Webhook | `netdiag_udp_probe`、`netdiag_tcp_connect`、`netdiag_tcp_send`、`netdiag_tcp_close`、`netdiag_webhook_start`、`netdiag_webhook_stop`、`netdiag_webhook_status` | TCP 接收与 Webhook 回调走 `Channel<T>` |

#### 3.2.2 React 前端页面（`apps/desktop/src/netdiag/`）
采用 **Ant Design 6** 组件重构 `Reqx/apps/desktop/src/components/NetDiag.tsx`，保持 6 大子页签与 DB Studio 视觉体系完全一致：
- `netdiag/netdiag-types.ts`：直接移植 `Reqx/apps/desktop/src/types.ts` 中的 15 个网络诊断类型定义。
- `netdiag/netdiag-bridge.ts`：封装 `invoke` 与 `Channel` 订阅，提供自动清理 hook。
- `netdiag/NetDiagPage.tsx`：主页面容器，包含 6 个 Ant Design `Tabs`：
  1. **连通性与监测**：TCPing / Ping / 批量端口扫描 / CIDR 扫描进度条 / 持续监测（使用轻量原生 SVG 折线图，保留最近 `300` 个采样点，**不引入 Recharts**）。
  2. **HTTP 链路耗时**：URL 输入 + 五阶段水平瀑布条（DNS / TCP / TLS / TTFB / Download）+ 响应头折叠面板。
  3. **DNS / TLS / CORS**：DNS 多服务器并行对比表格、TLS 证书链与剩余有效天数 Tag（<30 天橙色、已过期红色）、CORS 预检结论卡片。
  4. **IP / 子网 / 端口**：网卡与公网 IP 卡片、CIDR 实时计算器、本机监听端口可搜索表格。
  5. **UDP / Trace / TCP**：UDP 探测（UTF-8/Hex）、Traceroute 逐跳实时表、原始 TCP 双向会话控制台。
  6. **Webhook Echo**：启停开关、默认 `127.0.0.1` 绑定提示、实时回调请求列表 + Body 预览。
- **入口与联动挂载**：
  - 在 `AppSource.tsx` 主导航区新增「网络诊断」入口（可与 SSH/FTP 共同归入「远程与网络」工具组，或作为独立工作区 Tab）；
  - 在 `TreeContextMenu.tsx`（数据库连接树）及数据库连接失败提示条中增加「网络诊断」按钮，点击后自动跳转 `NetDiagPage` 并带入 `host:port` 触发 `netdiag_quick_diagnose_host`。

---

### 3.3 `[rust]` 原生版集成设计（`crates/app-native`）

在 `crates/app-native/Cargo.toml` 引入 `netdiag = { path = "../netdiag" }`，在 `crates/app-native/src/main.rs` 中扩展：
1. `WorkspaceMode` 新增 `NetDiag` 变体（顶部工作区栏显示「网络诊断」）；
2. `AppState` 持有 `Arc<netdiag::NetDiagManager>`（退出时触发 `stop_all()`）；
3. `BgEvent` 新增网络诊断结果与流式事件（`NetDiagTcpPing`、`NetDiagPing`、`NetDiagMonitorTick`、`NetDiagScanProgress`、`NetDiagTraceHop`、`NetDiagWaterfall`、`NetDiagDns`、`NetDiagTls`、`NetDiagCors`、`NetDiagIpInfo`、`NetDiagLocalPorts`、`NetDiagUdp`、`NetDiagTcpMsg`、`NetDiagWebhookEvent`）。

新增 `crates/app-native/src/netdiag_workspace.rs`，完整实现与 Web 版 100% 对等的 6 大页签：
- **连通性与监测**：
  - 顶部一键快速诊断输入栏（支持 URL 或 `host:port`，输出分步红绿状态卡片）；
  - 持续监测折线图直接复用已有的 **`egui_plot::Plot` + `egui_plot::Line`**，原生 GPU 60 FPS 流畅绘制（保留最近 `1,000` 个采样点）；
  - 批量端口扫描与 CIDR 扫描使用 `egui_extras::TableBuilder` 展示，带「停止」按钮调用 `manager.stop_task()`。
- **HTTP 链路耗时**：用 `egui::Painter::rect_filled` 绘制五阶段彩色甘特瀑布条，鼠标悬停显示精确毫秒数与占比。
- **DNS / TLS / CORS**：三段式卡片或子切换栏，证书剩余天数用 `BRAND_EMERALD` / `BRAND_WARN` / `BRAND_DANGER` 徽章高亮。
- **IP / 子网 / 端口**：`cidr::subnet_calc` 本地同步即时计算（输入变化即刷新）；本机监听端口表支持按端口/进程名实时过滤。
- **UDP / Trace / TCP**：Traceroute 实时追加跳点行；TCP 客户端支持 Hex/Text 切换与收发日志滚动区。
- **Webhook Echo**：本地启停控制 + 左侧回调请求列表 + 右侧 Headers/Body 等宽文本展示区。
- **联动入口**：在 `app-native` 数据库连接树右键菜单及 SSH 主机树右键菜单中增加「一键网络诊断」，点击后切至 `WorkspaceMode::NetDiag` 并自动预填目标主机端口启动诊断。

---

## 4. 测试方案

所有自动化测试必须支持**离线/内网环境独立运行**（通过本地 loopback 起临时 TCP/UDP/HTTP/Webhook 测试端口），不依赖外部公网可用性。

### 4.1 分层测试清单

| 测试层级 | 位置与命令 | 核心覆盖用例 |
| :--- | :--- | :--- |
| **L1 单元测试** | `cargo test --manifest-path crates/Cargo.toml -p netdiag` | 1. `cidr::subnet_calc` / `expand_hosts`（`/32`、`/30`、`/24`、非法 CIDR 边界）；<br>2. `tcping::parse_targets`（多行、空格、端口范围 `80-82`、数据库默认端口展开）；<br>3. `cors::judge_headers`（通配符、Credentials 冲突、缺失 Origin 判定）；<br>4. `NetDiagManager::stop_task` 与 `stop_all` 取消令牌释放。 |
| **L2 本地回环集成测试** | `crates/netdiag/tests/integration_netdiag.rs` | 1. 起本地 `tokio::net::TcpListener` 验证 `tcping`、`batch_tcping`、`start_monitor` 连续采样与停止；<br>2. 起本地 `axum` 服务验证 `http_waterfall` 五阶段耗时合法性与 `cors_check` 预检通过/拒绝场景；<br>3. 起本地 `UdpSocket` 回显服务验证 `udp_probe` 文本与 Hex 双向收发；<br>4. 验证 `TcpConnection` 长连接收发与主动关闭；<br>5. 启动 `start_webhook` 并用 `reqwest` 发送 POST 请求，验证回调记录捕获与 `stop()` 后端口立即释放；<br>6. 验证 `list_local_ports` 能检索到刚启动的测试监听端口、`ip_info` 返回至少一个本机网卡。 |
| **L3 双端 UI 与联动测试** | `web`（Vitest + Playwright / 手工）& `rust`（手工回归） | 1. 6 大页签在双端逐一执行真实探针，确认表格、图表、瀑布条、证书徽章、Hex 收发渲染正常；<br>2. 持续监测运行 60 秒后点击停止、关闭窗口，用系统 `netstat` / 任务管理器确认无后台残留连接与泄漏；<br>3. CIDR 扫描进行中点击「停止」，1 秒内停止新增进度；<br>4. 数据库连接配置错误端口（如 `127.0.0.1:59999`）→ 右键「网络诊断」，确认自动带入目标并准确报出“端口不可达”；<br>5. Webhook 启停切换两次，确认端口不报 `Address already in use`。 |
| **L4 双端构建与兼容验证** | 按 `AGENTS.md` 规范执行 | 1. `cargo check --manifest-path crates/Cargo.toml -p netdiag -p app-native`<br>2. `cargo test --manifest-path crates/Cargo.toml -p netdiag`<br>3. `cargo check --manifest-path src-tauri/Cargo.toml`<br>4. `pnpm run typecheck && pnpm run build && pnpm run test && pnpm run check:win2012` |

---

## 5. 验收条件（Definition of Done）

以下条目在 **`web` 版** 与 **`rust` 版** 均验证通过后，方可验收结项：

### 5.1 功能与双端对等验收
- [ ] **6 大子模块双端齐全**：连通性与监测（含 TCPing / Ping / 批量扫 / CIDR 扫 / 持续监测 / 一键诊断）、HTTP 链路瀑布图、DNS/TLS/CORS、IP/子网/本机端口、UDP/Traceroute/TCP 客户端、Webhook Echo 在 `web` 与 `rust` 双端全部可用。
- [ ] **实时流式任务可控**：持续监测、CIDR 扫描、Traceroute、TCP 长连接、Webhook 服务均可随时手动停止，且关闭主窗口时全部后台任务与监听端口在 2 秒内彻底释放。
- [ ] **跨模块联动闭环**：双端均支持从数据库连接右键（及 SSH 主机右键）一键拉起网络诊断并自动预填 `host:port`。

### 5.2 质量、体积与兼容性验收
- [ ] **零多余依赖**：`crates/netdiag` 不依赖任何 `apiforge-*` crate；`apps/desktop` 不新增 Tailwind CSS 或 Recharts 依赖。
- [ ] **离线测试全绿**：`crates/netdiag` 单元测试与本地回环集成测试在断网环境下 100% 通过。
- [ ] **体积与性能达标**：双端压缩安装包净增量均 `≤ 2.0 MB`；持续监测运行 5 分钟以上 UI 帧率稳定、内存无持续增长。
- [ ] **兼容性与文档登记**：`pnpm run check:win2012` 通过，Windows Server 2012 R2 `legacy` 通道启动无缺失 DLL/API 报错；更新 `docs/parity-audit/feature-inventory.md` 登记为双端已完成。

---

## 6. 开发路径与文件改动清单

### 6.1 分阶段实施计划（预计总计 5–7 人日）

1. **Phase 0：源码迁移与依赖整理（0.5 天）**
   - 将 `F:\knowledgebase\Reqx\crates\netdiag` 复制到 `F:\knowledgebase\db-connect\crates\netdiag`，移除 `apiforge-core` 依赖，精简 `sysinfo` features，接入 `crates/Cargo.toml`。
   - 运行 `cargo check` 与 `cargo test -p netdiag` 确认零警告编译通过。
2. **Phase 1：`crates/netdiag` 增强与回环测试（1 天）**
   - 新增 `manager.rs`（统一托管 `monitors`/`scans`/`traces`/`tcp_clients`/`webhook` 与 `stop_all()`）。
   - 补齐 `quick_diagnose_host_port`、扩展数据库默认端口列表、修复 CIDR 扫描取消令牌。
   - 编写 `crates/netdiag/tests/integration_netdiag.rs` 离线回环集成测试并全绿通过。
3. **Phase 2：`web` 版完整接入（1.5–2 天）**
   - 实现 `src-tauri/src/netdiag_commands.rs` 并接入 `src-tauri/src/lib.rs`（含 `RunEvent::Exit` 清理）。
   - 使用 Ant Design 6 + 轻量 SVG 折线图实现 `apps/desktop/src/netdiag/*` 全部 6 个子页签。
   - 挂载主导航入口与数据库连接树右键「网络诊断」联动。
4. **Phase 3：`rust` 版完整接入（1.5–2 天）**
   - 在 `crates/app-native/src/main.rs` 接入 `WorkspaceMode::NetDiag`、`NetDiagManager` 与 `BgEvent`。
   - 实现 `crates/app-native/src/netdiag_workspace.rs`（6 大页签 + `egui_plot` 监测折线 + `egui::Painter` HTTP 瀑布条 + 数据库/SSH 右键联动）。
5. **Phase 4：双端联调、兼容性与体积验收（0.5–1 天）**
   - 执行 L1–L4 全量测试与 `pnpm run check:win2012`，核对包体增量，更新 `docs/parity-audit/feature-inventory.md`。

### 6.2 预计新增 / 修改文件清单

| 范围 | 操作 | 文件路径 |
| :--- | :--- | :--- |
| `[shared]` | 修改 | `crates/Cargo.toml`（注册 `netdiag` member） |
| `[shared]` | 新增 | `crates/netdiag/Cargo.toml`、`crates/netdiag/src/*`（迁自 `Reqx` + 新增 `manager.rs`） |
| `[shared]` | 新增 | `crates/netdiag/tests/integration_netdiag.rs` |
| `[web]` | 修改 | `src-tauri/Cargo.toml`、`src-tauri/src/lib.rs` |
| `[web]` | 新增 | `src-tauri/src/netdiag_commands.rs` |
| `[web]` | 修改 | `apps/desktop/src/AppSource.tsx`、`apps/desktop/src/TreeContextMenu.tsx` |
| `[web]` | 新增 | `apps/desktop/src/netdiag/{netdiag-types.ts,netdiag-bridge.ts,NetDiagPage.tsx,netdiag.css}` |
| `[rust]` | 修改 | `crates/app-native/Cargo.toml`、`crates/app-native/src/main.rs` |
| `[rust]` | 新增 | `crates/app-native/src/netdiag_workspace.rs` |
| `[shared]` | 修改 | `docs/parity-audit/feature-inventory.md`（登记双端完成状态） |

### 6.3 提交规范参考（遵循 `AGENTS.md`）
- `feat(shared): vendor decoupled netdiag crate from Reqx with unified NetDiagManager`
- `feat(web): integrate NetDiag toolbox in Tauri backend and Ant Design workbench`
- `feat(rust): add native NetDiag workspace with egui_plot and waterfall view in app-native`
- `test(shared): add offline loopback integration tests for netdiag`
