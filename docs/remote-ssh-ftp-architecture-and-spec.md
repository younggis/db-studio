# 轻量级 SSH 终端与 SFTP / FTP 文件传输集成方案与开发规范

**文档定位**：DB Studio 双端（`web` 版与 `rust` 版）集成轻量级远程运维能力（参考 SecureCRT & WinSCP 核心高频功能）的唯一设计真相源（SSOT），直接用于指导开发、测试与验收。  
**目标路径**：`docs/remote-ssh-ftp-architecture-and-spec.md`  
**覆盖版本**：`[shared]`（`crates/remote-core`、`crates/storage-core`）、`[web]`（`src-tauri`、`apps/desktop`）、`[rust]`（`crates/app-native`）  
**双端原则**：**本文档内所有功能需求必须在 `web` 版与 `rust` 版双端 100% 具备**；业务语义、数据模型、错误码与安全策略保持一致，渲染引擎与性能阈值按端合理配置。

## 1. 需求定位与功能边界

### 1.1 核心目标
在保持 DB Studio 轻量化、单机免依赖定位的前提下，集成运维与开发人员最高频的 **SSH 终端** 与 **SFTP / FTP(S) 文件传输** 能力，避免日常排查数据库服务器日志、上传导入脚本/GIS 数据包时频繁在 SecureCRT、WinSCP 与 DB Studio 之间切换。

### 1.2 功能清单（双端对齐矩阵）

| 功能域 | 子功能 | 归属 | `web` 版实现 | `rust` 版实现 | 优先级 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **主机配置管理** | 新建 / 编辑 / 删除 / 分组 / 复制主机配置 | `[shared]` + `[web+rust]` | `RemoteHostModal` | `ActiveModal::RemoteHostForm` | P0 |
| **主机配置管理** | 支持协议：`SSH`、`SFTP`、`FTP`、`FTPS (Explicit/Implicit)` | `[shared]` | 表单协议切换 | 表单协议切换 | P0 |
| **主机配置管理** | 认证方式：密码、私钥文件 / 粘贴私钥（含 Passphrase）、匿名 FTP | `[shared]` | 凭据加密落盘 | 凭据加密落盘 | P0 |
| **主机配置管理** | 继承 `EnvironmentTag`（生产环境红色警示条防误操作） | `[shared]` + `[web+rust]` | 标签栏/顶栏色标 | 标签栏/顶栏色标 | P0 |
| **SSH 终端** | 多标签交互式 PTY（`xterm-256color`，支持 `vim` / `top` / 彩色输出 / resize） | `[shared]` + `[web+rust]` | `@xterm/xterm`（DOM/Canvas） | `vt100` + `egui::Painter` 自绘网格 | P0 |
| **SSH 终端** | 复制粘贴（选中复制 / `Ctrl+Shift+C/V` / 右键粘贴）、清屏、搜索 | `[web+rust]` | xterm 剪贴板 + 搜索条 | egui 选区 + 剪贴板 + 搜索条 | P0 |
| **SSH 终端** | 主机指纹 TOFU（首次确认、变更红框阻断） | `[shared]` + `[web+rust]` | 确认弹窗 | 确认弹窗 | P0 |
| **SSH 终端** | 心跳保活（Keepalive）与断线一键重连 | `[shared]` + `[web+rust]` | 状态指示 + 重连按钮 | 状态指示 + 重连按钮 | P0 |
| **SSH 终端** | 快捷命令片段（Snippets，一键发送至当前终端） | `[shared]` + `[web+rust]` | 右侧抽屉 / 下拉菜单 | 右侧抽屉 / 快捷栏 | P1 |
| **SFTP / FTP 文件管理** | 远程目录浏览（排序、路径栏跳转、返回上级、隐藏文件开关、刷新） | `[shared]` + `[web+rust]` | Ant Design Table + 面包屑 | `egui_extras::TableBuilder` + 路径栏 | P0 |
| **SFTP / FTP 文件管理** | 批量上传 / 下载（支持本地拖拽上传、进度条、速率、取消） | `[shared]` + `[web+rust]` | 文件选择 / 拖放 + 进度条 | `rfd` 选择 / 拖放 + 进度条 | P0 |
| **SFTP / FTP 文件管理** | 文件操作：新建目录、重命名、删除（含非空目录二次确认）、`chmod`（仅 SFTP） | `[shared]` + `[web+rust]` | 右键菜单 + 确认框 | 右键菜单 + 确认框 | P0 |
| **SFTP / FTP 文件管理** | 小文本文件在线查看与编辑保存（`.conf`/`.yml`/`.env`/`.log`/`.sql` 等） | `[shared]` + `[web+rust]` | 复用 `Monaco Editor` | 原生等宽文本编辑器弹窗 | P1 |
| **跨模块联动** | SSH 会话内一键打开同主机同通道 SFTP 文件面板（零二次握手） | `[shared]` + `[web+rust]` | 终端顶栏「打开 SFTP」按钮 | 终端顶栏「打开 SFTP」按钮 | P0 |
| **跨模块联动** | 从已配置 `SshTunnelConfig` 的数据库连接右键「打开 SSH / SFTP」 | `[shared]` + `[web+rust]` | 数据库树右键菜单 | 数据库树右键菜单 | P1 |
| **安全审计** | 记录 SSH 登录/断开、文件上传/下载/删除/覆盖/改权操作至本地审计日志 | `[shared]` | 复用现有审计诊断弹窗 | 复用现有审计诊断弹窗 | P1 |

### 1.3 明确排除的 Non-Goals（守住轻量化红线）
以下重型功能不在本需求范围内：
- ZMODEM / XMODEM / YMODEM 传输；
- 串口（Serial）、Telnet、Rlogin、RDP/VNC 协议；
- 宏录制、VBScript / Python 自动化终端脚本引擎；
- 图形化多跳端口转发拓扑编辑器；
- 本地与远程目录双向实时监听同步（WinSCP Keep remote directory up to date）；
- 多线程分片断点续传（V1 走单流顺序分块传输，保证内存稳定与代码简洁）。

### 1.4 双端差异化阈值（行为一致，阈值按端配置）

| 参数项 | `web` 版（Tauri + WebView2） | `rust` 版（eframe + egui） | 说明 |
| :--- | :--- | :--- | :--- |
| 终端回滚缓冲上限（Scrollback） | 默认 `5,000` 行（上限 `20,000`） | 默认 `20,000` 行（上限 `50,000`） | 防止 WebView DOM/Canvas 在大日志下卡顿 |
| PTY 输出帧合并窗口 | `16 ms`（单帧上限 `64 KiB`） | `16 ms`（单帧上限 `128 KiB`） | 防止 `cat` / `tail -f` 打爆 IPC 或重绘队列 |
| 远程目录单次渲染上限 | 超过 `2,000` 项提示过滤/分页 | 超过 `10,000` 项提示过滤 | 避免大目录卡死表格 |
| 在线文本编辑文件大小上限 | `2 MiB` | `5 MiB` | 超限时拦截并提示“请下载到本地编辑” |
| 并发文件传输任务数 | 默认 `2`（上限 `4`） | 默认 `3`（上限 `6`） | 共享同一个传输队列调度器 |

---

## 2. 技术选型、兼容性与包体评估

### 2.1 依赖选型清单

| 层级 | 库名称 | 用途 | 选型与兼容性说明 |
| :--- | :--- | :--- | :--- |
| `[shared]` Rust | `russh` | 纯 Rust 异步 SSH 客户端 | 基于 `tokio`，**零 C / OpenSSL / libssh2 依赖**，支持密码/私钥（Ed25519/RSA/ECDSA）/PTY/Subsystem |
| `[shared]` Rust | `russh-sftp` | SFTP v3 客户端 | 与 `russh` 原生配合，可直接在已建立的 SSH 连接上开启 `sftp` 子系统通道 |
| `[shared]` Rust | `suppaftp` | 纯 Rust 异步 FTP / FTPS 客户端 | 开启 `async-rustls` + `tokio` feature，复用 `db-core` 已有 `rustls 0.23` / `tokio-rustls 0.26` |
| `[shared]` Rust | `tokio-util` | `CancellationToken` 传输取消 | 已在 `crates/db-core` 中存在，直接复用 |
| `[shared]` Rust | `encoding_rs` | 老式 FTP 服务器 GBK/GB18030 文件名解码兜底 | 纯 Rust，极轻量，解决国内政企 Windows/IIS FTP 中文乱码 |
| `[web]` Frontend | `@xterm/xterm`、`@xterm/addon-fit`、`@xterm/addon-web-links` | Web 端终端仿真 | 默认使用 DOM/Canvas 渲染器（**不引入** `@xterm/addon-webgl`），确保兼容 Windows Server 2012 R2 的 WebView2 109 |
| `[rust]` Native | `vt100`、`unicode-width` | 原生端终端状态机与宽字符计算 | 纯 Rust、零 ConPTY 依赖、源码 <200 KB，完整支持 256 色/TrueColor/Alternate Screen/Scrollback/CJK 宽字符 |

> **MSRV 与工具链注意**：当前仓库 `Cargo.toml` 声明 `rust-version = "1.82"`。在 Phase 0 引入依赖时，必须核对所选 `russh` / `russh-sftp` / `suppaftp` / `vt100` 版本与本地构建机 `rustc --version` 完全兼容（若新版 `russh` 要求更高 MSRV，则锁定兼容当前工具链的次新版或按团队工具链基线统一升级）。

### 2.2 共享层兼容性红线
- 保持 `crates/Cargo.toml` 与 `src-tauri/Cargo.toml` 中 `lto = false`，以及 `crates/Cargo.toml` 中 `[profile.release.build-override] strip = "none"`。
- 严禁引入依赖动态 `libssl` / `libssh2` / `vcruntime` 新版符号的 C 绑定库。
- `web` 版命令直接注册在 `src-tauri/src/lib.rs`，**不经过 Node sidecar**，降低 PTY 延迟并减少 `apps/tauri-sidecar` 维护面。

### 2.3 打包体积与运行内存预算

| 产物 | 解压后体积增量预算 | 压缩安装包增量预算 | 单会话运行内存上限 |
| :--- | :--- | :--- | :--- |
| `web` 版（Tauri） | `≤ 4.5 MB`（预计 2.0–4.0 MB） | `≤ 2.0 MB`（预计 0.8–1.7 MB） | 后端 `≤ 3 MB` + xterm 标签 `≤ 25 MB` |
| `rust` 版（`db-studio-next.exe`） | `≤ 5.0 MB`（预计 1.8–4.5 MB） | `≤ 2.2 MB`（预计 0.8–1.9 MB） | 后端 `≤ 3 MB` + vt100 屏幕 `≤ 12 MB` |

---

## 3. 详细架构与模块设计

### 3.1 总体分层图

```text
┌─────────────────────────────────────────────────────────────────────────┐
│                             双端 UI 表现层                               │
├───────────────────────────────────┬─────────────────────────────────────┤
│ [web] apps/desktop (React + AntD) │ [rust] crates/app-native (egui)     │
│ - RemoteWorkspacePage             │ - remote_workspace.rs               │
│ - SshTerminalPane (@xterm/xterm)  │ - remote_terminal.rs (vt100+Painter)│
│ - RemoteFileBrowser + Monaco      │ - 原生文件表 + rfd + 文本编辑弹窗    │
└─────────────────┬─────────────────┴──────────────────┬──────────────────┘
                  │ Tauri invoke + ipc::Channel        │ 直接 Rust async 调用
┌─────────────────▼─────────────────┐                  │
│ [web] src-tauri/src/              │                  │
│ - remote_commands.rs              │                  │
└─────────────────┬─────────────────┘                  │
                  └──────────────────┬─────────────────┘
                                     ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                    [shared] Rust 共享核心层                              │
├───────────────────────────────────┬─────────────────────────────────────┤
│ crates/remote-core                │ crates/storage-core                 │
│ - SshSessionManager (russh)       │ - RemoteHostProfile / RemoteSnippet │
│ - RemoteFsClient trait            │ - remote-hosts.enc (加密存储)        │
│   ├─ SftpClient (russh-sftp)      │ - known_hosts 指纹表                 │
│   └─ FtpClient (suppaftp)         │ - AuditLogEntry 远程操作审计         │
│ - TransferQueue & Cancellation    │ - SshTunnelConfig -> RemoteHost 转换 │
└───────────────────────────────────┴─────────────────────────────────────┘
```

### 3.2 `[shared]` 数据模型与持久化设计（`crates/storage-core`）

在 `crates/storage-core/src/` 下新增 `remote.rs`（并在 `lib.rs` 中导出 `pub mod remote;`），避免把主机配置塞进数据库 `ConnectionProfile` 污染 `DatabaseEngine` 矩阵。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteProtocol {
    Ssh,          // SSH 终端（支持一键派生同通道 SFTP）
    Sftp,         // 独立 SFTP 文件连接
    Ftp,          // 明文 FTP
    FtpsExplicit, // FTPS (AUTH TLS, 默认 21 端口)
    FtpsImplicit, // FTPS (隐式 TLS, 默认 990 端口)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuthMode {
    Password,
    PrivateKey,
    Anonymous, // 仅 FTP/FTPS 可用
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostProfile {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    pub protocol: RemoteProtocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: RemoteAuthMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_remote_dir: Option<String>,
    #[serde(default = "default_true")]
    pub ftp_passive: bool,
    #[serde(default)]
    pub ftp_encoding: Option<String>, // None=UTF-8, Some("gbk") 等
    #[serde(default = "default_keepalive_secs")]
    pub keepalive_secs: u16,          // 默认 30 秒，0 表示关闭
    #[serde(default)]
    pub environment: Option<EnvironmentTag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_host_fingerprint: Option<String>, // SHA256:...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_db_connection_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSnippet {
    pub id: String,
    pub name: String,
    pub command: String,
    pub group: Option<String>,
    pub append_newline: bool,
}
```

**存储与安全规则**：
1. 独立存储文件：`remote_hosts.json` / 加密凭据沿用 `storage-core` 现有保护方案（Windows 下由 DPAPI 保护密文，导出团队配置包时默认剥离 `password` / `private_key_pem` / `passphrase`）。
2. 提供辅助构造 `RemoteHostProfile::from_db_ssh_tunnel(conn: &ConnectionProfile) -> Option<Self>`，用于从已有数据库连接的 `SshTunnelConfig` 一键派生临时或持久化远程主机。
3. 审计日志复用 `AuditLogEntry`，新增操作类型标识：`remote_ssh_connect`、`remote_ssh_disconnect`、`remote_fs_upload`、`remote_fs_download`、`remote_fs_delete`、`remote_fs_rename`、`remote_fs_mkdir`、`remote_fs_write_text`、`remote_fs_chmod`。

### 3.3 `[shared]` 协议引擎设计（`crates/remote-core`）

在 `crates/Cargo.toml` 的 `members` 中新增 `"remote-core"`，目录结构如下：

```text
crates/remote-core/
├── Cargo.toml
└── src/
    ├── lib.rs           # 公共类型导出与 Runtime 入口
    ├── error.rs         # 统一 RemoteError（附稳定 error_code 字符串）
    ├── known_hosts.rs   # TOFU 指纹计算 (SHA256) 与比对逻辑
    ├── ssh.rs           # russh 客户端 Handler、PTY 生命周期、Keepalive
    ├── sftp.rs          # russh-sftp 封装（支持独立连接 & 复用已有 SSH Handle）
    ├── ftp.rs           # suppaftp 封装（FTP / FTPS Explicit & Implicit、编码兜底）
    ├── fs.rs            # RemoteFsClient 统一 trait、RemoteEntry、TransferProgress
    └── manager.rs       # RemoteSessionManager（统一管理 SSH 会话池、FS 会话池、传输取消令牌）
```

#### 3.3.1 统一错误模型（`error.rs`）
```rust
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("认证失败: {0}")]
    AuthFailed(String),
    #[error("主机指纹校验未通过: expected={expected:?}, actual={actual}")]
    HostKeyMismatch {
        host: String,
        port: u16,
        key_type: String,
        expected: Option<String>, // None 表示首次连接（TOFU 待确认）
        actual: String,
    },
    #[error("连接超时: {0}")]
    Timeout(String),
    #[error("权限不足: {0}")]
    PermissionDenied(String),
    #[error("路径不存在: {0}")]
    NotFound(String),
    #[error("文件超过在线编辑上限 ({size} > {limit} 字节)")]
    FileTooLarge { size: u64, limit: u64 },
    #[error("操作已取消")]
    Cancelled,
    #[error("协议或网络错误: {0}")]
    Protocol(String),
    #[error("本地 I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}
```
> 序列化给前端时附带稳定 `code` 字段（如 `HOST_KEY_UNKNOWN`、`HOST_KEY_MISMATCH`、`AUTH_FAILED`、`FILE_TOO_LARGE`、`CANCELLED`），双端 UI 据此弹出对应交互框（例如收到 `HOST_KEY_UNKNOWN` 弹 TOFU 信任确认框；收到 `HOST_KEY_MISMATCH` 弹红色中间人警告）。

#### 3.3.2 SSH 会话与 PTY 流控（`ssh.rs` + `manager.rs`）
- **连接建立**：
  1. `tokio::time::timeout(Duration::from_secs(15), russh::client::connect(...))` 防止无响应挂死。
  2. `Handler::check_server_key` 计算服务器公钥 SHA256 指纹：
     - 与 `profile.known_host_fingerprint` 一致 → 放行；
     - 未记录且请求未携带 `accept_fingerprint` → 返回 `HostKeyMismatch { expected: None, actual }`；
     - 已记录但不一致且未显式强制覆盖 → 返回 `HostKeyMismatch { expected: Some(...), actual }`。
  3. 认证：密码认证走 `authenticate_password`；私钥认证支持读取 `private_key_path` 或内存 `private_key_pem`，用 `ssh-key` / `russh_keys` 解密（含 `passphrase`）后走 `authenticate_publickey`。
  4. 开启 `channel_open_session()` → `request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])` → `request_shell(false)`。
- **16ms 输出合并（Coalescing）**：
  - 后台读循环将 `ChannelMsg::Data` 写入局部 `Vec<u8>` 缓冲，每 `16ms` 或缓冲满 `64 KiB` 时刷新一次事件到 `mpsc::Sender<SshOutputEvent>`，彻底杜绝高频逐字节推送拖垮前端/渲染线程。
- **SSH → SFTP 零二次握手复用**：
  - `SshSession` 保留 `Arc<russh::client::Handle<ClientHandler>>`；当用户在 SSH 终端点击「打开 SFTP」时，`manager.open_sftp_from_ssh(ssh_session_id)` 直接在已有 SSH Handle 上 `channel_open_session()` + `request_subsystem(true, "sftp")` 构造 `SftpClient`，无需再次输入密码或重新握手。
- **Keepalive 与资源回收**：
  - 按 `profile.keepalive_secs` 定时发送 SSH keepalive；会话关闭或窗口退出时调用 `manager.close_all()` 主动断开所有 TCP 连接并触发所有 `CancellationToken`。

#### 3.3.3 统一文件传输接口（`fs.rs` / `sftp.rs` / `ftp.rs`）
```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_at: Option<i64>, // Unix timestamp (seconds)
    pub permissions: Option<u32>, // POSIX mode, e.g. 0o755 (SFTP 可用)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub transfer_id: String,
    pub direction: String, // "upload" | "download"
    pub local_path: String,
    pub remote_path: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed_bps: u64,
    pub status: String, // "running" | "done" | "cancelled" | "error"
    pub error: Option<String>,
}

#[async_trait::async_trait]
pub trait RemoteFsClient: Send + Sync {
    async fn pwd(&self) -> Result<String, RemoteError>;
    async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>, RemoteError>;
    async fn mkdir(&self, path: &str) -> Result<(), RemoteError>;
    async fn rename(&self, from: &str, to: &str) -> Result<(), RemoteError>;
    async fn remove_file(&self, path: &str) -> Result<(), RemoteError>;
    async fn remove_dir_recursive(&self, path: &str) -> Result<(), RemoteError>;
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), RemoteError>;
    async fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, RemoteError>;
    async fn write_text(&self, path: &str, content: &str) -> Result<(), RemoteError>;
    async fn upload_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
        on_progress: Box<dyn Fn(u64, u64) + Send + Sync>,
    ) -> Result<(), RemoteError>;
    async fn download_file(
        &self,
        remote_path: &str,
        local_path: &Path,
        cancel: CancellationToken,
        on_progress: Box<dyn Fn(u64, u64) + Send + Sync>,
    ) -> Result<(), RemoteError>;
}
```
- **流式分块读写**：上传/下载固定使用 `64 KiB` 缓冲区逐块读写，每次循环检查 `cancel.is_cancelled()`，每 `100ms` 节流上报一次 `TransferProgress`。
- **FTP 特殊处理**：
  - `list_dir` 优先尝试 `MLSD`（机器可读标准格式），不支持时自动回退 `LIST` 解析；
  - 若 `ftp_encoding` 配置为 `gbk`，使用 `encoding_rs::GBK` 解码目录名；
  - `chmod` 在 FTP 协议下尝试 `SITE CHMOD`，不支持时返回友好提示而非崩溃；
  - `remove_dir_recursive` 通过广度/深度遍历先删子文件再 `RMD` 目录。

---

### 3.4 `[web]` 版实现细节（`src-tauri` + `apps/desktop`）

#### 3.4.1 Tauri 后端命令（`src-tauri/src/remote_commands.rs`）
在 `src-tauri/Cargo.toml` 添加 `remote-core = { path = "../crates/remote-core" }`，在 `src-tauri/src/lib.rs` 中 `app.manage(RemoteSessionManager::new())` 并注册以下命令：

| 命令名 | 参数与通道 | 说明 |
| :--- | :--- | :--- |
| `remote_hosts_list` / `save` / `delete` | `RemoteHostProfile` / `id` | 主机配置 CRUD（读写 `storage-core`） |
| `remote_snippets_list` / `save` / `delete` | `RemoteSnippet` / `id` | 快捷命令 CRUD |
| `remote_host_test` | `profile`, `accept_fingerprint?` | 连通性与认证测试（返回延迟与主机指纹） |
| `remote_ssh_open` | `profile_id`, `cols`, `rows`, `accept_fingerprint?`, `on_output: Channel<SshOutputChunk>` | 打开 SSH 会话并返回 `session_id` |
| `remote_ssh_write` | `session_id`, `data: Vec<u8>` | 发送键盘输入/粘贴数据 |
| `remote_ssh_resize` | `session_id`, `cols`, `rows` | 通知远端 PTY 尺寸变化 |
| `remote_ssh_close` | `session_id` | 关闭 SSH 会话 |
| `remote_fs_open` | `profile_id`, `from_ssh_session_id?`, `accept_fingerprint?` | 打开独立 SFTP/FTP 或复用 SSH 通道打开 SFTP |
| `remote_fs_close` | `fs_session_id` | 关闭文件会话 |
| `remote_fs_list` | `fs_session_id`, `path` | 列出远程目录 |
| `remote_fs_mkdir` / `rename` / `remove` / `chmod` | 对应路径参数 | 目录与权限操作 |
| `remote_fs_read_text` / `write_text` | `fs_session_id`, `path`, `content?` | 小文本在线读写（Web 端默认上限 2 MiB） |
| `remote_fs_upload` / `download` | `fs_session_id`, `local_path`, `remote_path`, `on_progress: Channel<TransferProgress>` | 流式上传/下载，返回 `transfer_id` |
| `remote_fs_cancel_transfer` | `transfer_id` | 取消指定传输任务 |

> 在 `src-tauri/src/lib.rs` 的 `RunEvent::Exit` 钩子中同步调用 `app.state::<RemoteSessionManager>().close_all()`，确保应用退出无孤儿连接。

#### 3.4.2 React 前端模块（`apps/desktop/src/`）
- **新增文件**：
  - `remote/remote-bridge.ts`：封装 `invoke` 与 Tauri `Channel` 类型定义。
  - `remote/remote-store.ts`（Zustand）：管理主机列表、已打开的终端/文件标签页、传输队列状态。
  - `remote/RemoteWorkspacePage.tsx`：主工作区（左侧主机分组树 + 右侧多标签区 + 底部可折叠传输队列条）。
  - `remote/RemoteHostModal.tsx`：主机新建/编辑弹窗（含测试连接、密钥文件选择、环境标签、FTP 被动模式与编码选项）。
  - `remote/SshTerminalPane.tsx`：封装 `@xterm/xterm` + `FitAddon` + `WebLinksAddon`；
    - 监听容器 `ResizeObserver` 防抖 `100ms` 触发 `fit()` 与 `remote_ssh_resize`；
    - 选中文本自动复制开关 + 右键粘贴；
    - 顶部精简工具栏：环境色标、连接状态灯、断线重连、清屏、搜索框、快捷命令下拉、「打开 SFTP」联动按钮。
  - `remote/RemoteFileBrowser.tsx`：远程文件列表（支持双栏切换或单栏+本地拖拽上传）、右键操作菜单、点击小文本文件在工作区新开 `Monaco Editor` 标签并支持 `Ctrl+S` 回写远程。
- **入口挂载**：
  - 在 `AppSource.tsx` 顶栏/左侧主模式切换区增加「远程运维（SSH / FTP）」视图入口；
  - 在 `TreeContextMenu.tsx` 中，对配置了 `ssh.enabled === true` 的数据库连接增加「打开 SSH 终端」「打开 SFTP 文件」快捷菜单项。

---

### 3.5 `[rust]` 原生版实现细节（`crates/app-native`）

在 `crates/app-native/Cargo.toml` 中添加 `remote-core = { path = "../remote-core" }`、`vt100`、`unicode-width`。

#### 3.5.1 主框架集成（`crates/app-native/src/main.rs`）
1. `WorkspaceMode` 新增 `RemoteOps` 变体（在顶部工作区切换栏与 `SqlEditor`、`GisExchange`、`MongoDocuments` 并列显示为「远程终端/FTP」）。
2. `ActiveModal` 新增 `RemoteHostForm`、`RemoteHostKeyConfirm`、`RemoteFileEditor`、`RemoteChmod`、`ConfirmRemoteDelete`。
3. `BgEvent` 新增远程异步回包变体：`RemoteSshOpened`、`RemoteSshOutput`、`RemoteSshClosed`、`RemoteFsOpened`、`RemoteFsListed`、`RemoteTransferProgress`、`RemoteFileTextLoaded`、`RemoteError`。

#### 3.5.2 原生 SSH 终端控件设计（`crates/app-native/src/remote_terminal.rs`）
基于 `vt100::Parser` + `egui::Painter` 实现完整轻量原生终端，确保与 Web 版能力 100% 对等：

- **状态结构**：
  ```rust
  pub struct NativeTerminalTab {
      pub session_id: String,
      pub profile_id: String,
      pub title: String,
      pub env: Option<EnvironmentTag>,
      pub parser: vt100::Parser,      // 默认 scrollback = 20_000
      pub cols: u16,
      pub rows: u16,
      pub scroll_offset: usize,       // 0 表示位于最底端实时输出
      pub selection: Option<((usize, u16), (usize, u16))>, // 鼠标拖选范围
      pub connected: bool,
      pub search_query: String,
  }
  ```
- **网格渲染流程**：
  1. 使用现有 `editor_mono_font`（已通过 `install_cjk_fonts` 加载中文字体）按等宽字符度量 `cell_w` / `cell_h`；
  2. 当可用渲染区域尺寸变化时，重新计算 `(new_cols, new_rows)`，调用 `parser.set_size(new_rows, new_cols)` 并异步下发 `manager.ssh_resize(session_id, new_cols, new_rows)`；
  3. 遍历 `screen.rows()` 与 `screen.cell(row, col)`：
     - 跳过宽字符（CJK）的占位续格（`cell.is_wide_continuation()`）；
     - 映射 `vt100::Color`（Default / Idx 16 & 256 / Rgb）到 `egui::Color32`，处理 `inverse()` / `bold()` / `underline()` 属性；
     - 绘制背景块、选中高亮块、前景文字，并在 `!screen.hide_cursor()` 时绘制光标块。
- **输入与交互映射**：
  - 文本输入：`egui::Event::Text(s)` 和 `egui::Event::Ime(ImeEvent::Commit(s))` 直接转 UTF-8 字节写入 `ssh_write`；
  - 控制组合键：`Ctrl+A`..`Ctrl+Z` 映射为 `0x01`..`0x1A`（其中 `Ctrl+Shift+C` 复制选区、`Ctrl+Shift+V` 读取剪贴板粘贴，支持 Bracketed Paste 模式 `\x1b[200~...\x1b[201~`）；
  - 特殊功能键：Enter (`\r`)、Backspace (`\x7f`)、Tab (`\t`)、Esc (`\x1b`)、方向键（区分 Normal `\x1b[A` 与 Application Cursor `\x1bOA` 模式，保障 `vim` / `less` / `htop` 正常）、Home/End/PgUp/PgDn/Delete/F1–F12；
  - 鼠标滚轮：普通屏幕下滚动 `scroll_offset`（查看历史回滚）；Alternate Screen（如 `top`/`vim`）下发送方向键或 SGR 滚轮序列。

#### 3.5.3 原生 SFTP / FTP 文件管理（`crates/app-native/src/remote_workspace.rs`）
- 左侧主机分组树（支持搜索过滤、环境色点、右键新建/编辑/删除/复制/连接）；
- 右侧支持多标签页（SSH 标签与 SFTP/FTP 标签混排，SSH 标签顶栏带「打开 SFTP」按钮，一键复用通道新开 SFTP 标签）；
- 文件列表使用 `egui_extras::TableBuilder`（名称、大小、修改时间、权限），支持列排序、双击进目录、双击小文本文件打开 `ActiveModal::RemoteFileEditor` 编辑保存；
- 本地上传支持点击按钮调用 `rfd::FileDialog` 选择多文件/目录，以及直接把 Windows 资源管理器文件拖入窗口（读取 `ctx.input(|i| i.raw.dropped_files)`）；
- 底部紧凑传输队列条展示进度百分比、速率与「取消」按钮；
- 数据库连接树中，对启用了 `ssh` 隧道的连接右键同样提供「打开 SSH 终端」「打开 SFTP 文件」。

---

## 4. 测试方案

### 4.1 本地/CI 测试环境准备
新增 `docker/remote-test-compose.yml` 提供本地一键拉起的真实协议测试靶场（无外部网络依赖）：
- **OpenSSH + SFTP 服务**（如 `lscr.io/linuxserver/openssh-server`）：配置密码登录 + Ed25519 私钥登录（含 passphrase）+ 预设中文目录/文件 + 100 MB 大文件。
- **FTP / FTPS 服务**（如 `fauria/vsftpd` 或 `delfer/alpine-ftp-server`）：开启 Passive 模式端口段 + TLS 证书（用于测试 Explicit FTPS）。
- **无 Docker 环境兜底**：在 `crates/remote-core/tests/` 中使用 `russh::server` 编写纯内存 Mock SSH/SFTP Server，确保 `cargo test` 在无 Docker 的 Windows 开发机上也能直接跑通核心单元测试与协议测试。

### 4.2 分层测试清单

| 测试层级 | 目标与位置 | 核心覆盖场景 |
| :--- | :--- | :--- |
| **L1 单元测试** | `crates/storage-core`、`crates/remote-core`、`apps/desktop` (Vitest) | 1. `RemoteHostProfile` 序列化/脱敏/从 `SshTunnelConfig` 派生；<br>2. TOFU 指纹首次未知/匹配/篡改三种状态判断；<br>3. FTP `LIST` / `MLSD` 解析与 GBK 中文文件名解码；<br>4. 路径规范化（防 `..` 异常拼接、根目录 `/` 边界）；<br>5. 16ms 输出帧合并逻辑与 `CancellationToken` 立即中断；<br>6. 前端 `remote-store` 标签管理与传输状态机测试。 |
| **L2 协议集成测试** | `crates/remote-core/tests/`（对照 Mock Server 与 Docker 靶场） | 1. SSH 密码 & 私钥（带 passphrase）登录、执行 `uname -a`、PTY resize、断开重连；<br>2. SSH 连接直接复用开启 SFTP 子系统；<br>3. SFTP / FTP / FTPS 全套 CRUD（列目录、中文名目录、建目录、重命名、递归删目录、读写小文本、`chmod`）；<br>4. 100 MB 大文件上传与下载 MD5 一致性验证 + 传输中途取消后文件句柄正确释放；<br>5. 超限文件（> 2 MiB / 5 MiB）调用 `read_text` 返回 `FileTooLarge`。 |
| **L3 双端功能与交互测试** | `web` 版（Playwright + 手工） & `rust` 版（手工 + 回归脚本） | 1. 终端运行 `ls --color=auto`、`top` / `htop`、`vim` 编辑保存、中文输入与输出、窗口缩放无错位；<br>2. `cat` 输出 50,000 行日志时 UI 帧率稳定不卡死、内存可控；<br>3. 拖拽多个文件上传、取消传输、双击编辑 `.conf` 后 `Ctrl+S` 回写生效；<br>4. 模拟更换测试容器 SSH Host Key，验证双端均弹出红色指纹变更告警并阻断静默连接；<br>5. 生产环境（`Prod`）标签栏红条清晰可见，审计日志中可查到登录与文件删除记录。 |
| **L4 兼容性与构建验证** | 双端构建脚本 | 1. `web`：`pnpm run typecheck`、`pnpm run build`、`pnpm run test`、`pnpm run check:win2012`；<br>2. `rust`：`cargo check --manifest-path crates/Cargo.toml -p remote-core -p storage-core -p app-native`、`cargo test --manifest-path crates/Cargo.toml -p remote-core -p storage-core`；<br>3. `src-tauri`：`cargo check --manifest-path src-tauri/Cargo.toml`；<br>4. 对比新增前后 `release-tauri` 与 `release-native` 产物体积，确认落在预算内。 |

---

## 5. 验收条件（Definition of Done）

以下全部条件在 **`web` 版** 与 **`rust` 版** 均通过，方可标记需求验收完成：

### 5.1 功能与双端对等验收
- [ ] **主机管理**：双端均可新增、编辑、复制、删除、分组展示 SSH / SFTP / FTP / FTPS 主机，且共享同一份本地配置（在一端新增后另一端可见）。
- [ ] **SSH 终端完整可用**：双端均支持密码与私钥认证、多标签并发会话、ANSI 彩色输出、`vim` 与 `top` 交互操作、窗口拖拽自适应列宽、中文输入输出、复制粘贴、断线重连与快捷命令发送。
- [ ] **SFTP / FTP 文件管理完整可用**：双端均支持 SFTP、FTP、FTPS 目录浏览、批量上传/下载（含拖拽上传、进度与速率显示、取消）、新建目录、重命名、删除、`chmod`（SFTP）、小文本在线编辑保存。
- [ ] **跨模块联动**：双端均支持在 SSH 标签内一键打开同通道 SFTP（无需二次认证），且支持从已配置 SSH 隧道的数据库连接右键直接打开 SSH / SFTP。

### 5.2 安全与审计验收
- [ ] **零明文泄漏**：本地磁盘配置文件与导出配置包中不出现明文密码、私钥正文或 Passphrase；日志中不打印任何凭据。
- [ ] **TOFU 校验生效**：首次连接陌生主机必须经用户确认指纹；主机指纹变更时双端均拦截连接并弹出明确的风险告警。
- [ ] **审计完整**：SSH 连接/断开与远程文件上传、删除、改名、覆盖、改权均写入本地审计日志且可在审计弹窗中检索。

### 5.3 性能、体积与兼容性验收
- [ ] **大输出不卡顿**：终端连续输出 `50,000` 行日志时，双端界面仍可正常切换标签、滚动和关闭会话，无崩溃或假死。
- [ ] **大文件流式传输**：上传/下载 `100 MB` 文件时，应用内存峰值增量 `< 30 MB`，文件校验哈希 100% 一致，中途取消后 2 秒内释放资源。
- [ ] **包体增量达标**：`web` 版安装包净增量 `≤ 2.0 MB`；`rust` 版单文件净增量 `≤ 5.0 MB`（压缩后 `≤ 2.2 MB`），无任何外部 DLL 或第三方 `.exe` 依赖。
- [ ] **构建与兼容全绿**：`pnpm run check:win2012`、双端 `cargo check` / `cargo test`、`pnpm run build` 全部通过；`docs/parity-audit/feature-inventory.md` 更新登记为双端已完成。

---

## 6. 开发路径与文件改动清单

### 6.1 分阶段实施计划（预计总计 9–12 人日）

1. **Phase 0：依赖与环境核验（0.5 天）**
   - 核对本地 `rustc --version`，在 `crates/remote-core` 骨架中锁定兼容的 `russh`、`russh-sftp`、`suppaftp`、`vt100` 版本并跑通 `cargo check`。
   - 搭建 `docker/remote-test-compose.yml` 与 `crates/remote-core/tests/` 内存 Mock SSH Server。
2. **Phase 1：共享底座 `storage-core` + `remote-core`（2.5–3 天）**
   - 完成 `crates/storage-core/src/remote.rs`（配置模型、加密存储、Snippets、审计集成、`SshTunnelConfig` 转换）。
   - 完成 `crates/remote-core` 全量协议实现（SSH PTY + 16ms 帧合并 + Keepalive + TOFU、SFTP 独立与复用通道、FTP/FTPS 编码与被动模式、统一 `RemoteFsClient`、流式传输与取消）。
   - 通过 L1 单元测试与 L2 协议集成测试。
3. **Phase 2：`web` 版完整接入（2.5–3 天）**
   - 实现 `src-tauri/src/remote_commands.rs` 并接入 `src-tauri/src/lib.rs`（含 `RunEvent::Exit` 清理）。
   - 安装 `@xterm/xterm`、`@xterm/addon-fit`、`@xterm/addon-web-links`。
   - 实现 `apps/desktop/src/remote/*` 全部组件并挂载至 `AppSource.tsx` 与 `TreeContextMenu.tsx`。
   - 跑通 Web 端 L3 功能测试与 `pnpm run check:win2012`。
4. **Phase 3：`rust` 版完整接入（3–4 天）**
   - 在 `crates/app-native/src/main.rs` 接入 `WorkspaceMode::RemoteOps`、`ActiveModal` 与 `BgEvent`。
   - 实现 `crates/app-native/src/remote_workspace.rs`（主机树、SFTP/FTP 文件浏览器、拖拽上传、传输队列、文本编辑弹窗）。
   - 实现 `crates/app-native/src/remote_terminal.rs`（`vt100` 状态机、`egui::Painter` 等宽/CJK 网格渲染、键盘/IME/选区/剪贴板映射）。
   - 跑通 Rust 端 L3 功能测试（重点验证 `vim`/`top`/中文 IME/缩放）。
5. **Phase 4：双端联动收口、体积核验与文档登记（1 天）**
   - 联调 SSH↔SFTP 复用通道、数据库连接右键直连、快捷命令与审计日志。
   - 执行 L4 全量构建与包体对比测试，更新 `docs/parity-audit/feature-inventory.md`。

### 6.2 预计新增 / 修改文件清单

| 范围 | 操作 | 文件路径 |
| :--- | :--- | :--- |
| `[shared]` | 修改 | `crates/Cargo.toml`（注册 `remote-core` member） |
| `[shared]` | 新增 | `crates/remote-core/Cargo.toml`、`crates/remote-core/src/{lib,error,known_hosts,ssh,sftp,ftp,fs,manager}.rs` |
| `[shared]` | 新增 | `crates/remote-core/tests/integration_remote.rs`、`docker/remote-test-compose.yml` |
| `[shared]` | 新增/修改 | `crates/storage-core/src/remote.rs`、`crates/storage-core/src/lib.rs` |
| `[web]` | 修改 | `src-tauri/Cargo.toml`、`src-tauri/src/lib.rs` |
| `[web]` | 新增 | `src-tauri/src/remote_commands.rs` |
| `[web]` | 修改 | `apps/desktop/package.json`、`apps/desktop/src/AppSource.tsx`、`apps/desktop/src/TreeContextMenu.tsx` |
| `[web]` | 新增 | `apps/desktop/src/remote/{remote-bridge.ts,remote-store.ts,RemoteWorkspacePage.tsx,RemoteHostModal.tsx,SshTerminalPane.tsx,RemoteFileBrowser.tsx,remote.css}` |
| `[rust]` | 修改 | `crates/app-native/Cargo.toml`、`crates/app-native/src/main.rs` |
| `[rust]` | 新增 | `crates/app-native/src/remote_workspace.rs`、`crates/app-native/src/remote_terminal.rs` |
| `[shared]` | 修改 | `docs/parity-audit/feature-inventory.md`（登记双端完成状态） |

### 6.3 提交规范参考（遵循 `AGENTS.md`）
- `feat(shared): add remote-core crate and remote host storage for SSH/SFTP/FTP`
- `feat(web): integrate xterm SSH terminal and SFTP/FTP file browser via Tauri`
- `feat(rust): add native vt100 SSH terminal and SFTP/FTP workspace in app-native`
- `test(shared): add mock SSH/SFTP/FTP integration tests and docker test harness`
