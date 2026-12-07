# Tauri 双通道构建（Windows 11 / Windows Server 2012 R2）

两个通道共用同一份渲染层：`src-tauri/frontend-dist` 由
`pnpm run build:tauri-assets` 从 `apps/desktop/src` 构建，图标取自
`apps/desktop/resources/dbstudio.ico`。因此界面、主题、图标只有一套，两个通道
的差异集中在运行库和安装包身份上。

| | 现代版（Windows 11） | 兼容版（Server 2012 R2） |
| --- | --- | --- |
| 产品名 | `DB Studio` | `DB Studio (Server 2012 R2)` |
| identifier | `com.dbstudio.desktop` | `com.dbstudio.desktop.legacy` |
| 配置文件 | `src-tauri/tauri.modern.conf.json` | `src-tauri/tauri.legacy.conf.json` |
| 前端/侧车构建 | `build:tauri-assets` | `build:tauri-assets:legacy` |
| WebView2 | 目标机已装则用已装版本，缺失时下载引导程序 | 随包固定 WebView2 109.0.1518.78 |
| Node 侧车 | Node 22+（`node:sqlite` 内置） | 随包 Node 18.20.8 + `better-sqlite3` |
| 可与另一通道并存 | 是（产品名、identifier、安装目录均不同） | 是 |

两个通道都叠加 `src-tauri/tauri.windows.conf.json`（只含共用的 GDAL 运行时），
侧车都从同一个资源映射 `apps/tauri-sidecar/dist/bundle` → `sidecar` 安装。

## 为什么兼容版要自带两套运行库

- **WebView2**：微软的 WebView2 支持列表从 Server 2016 开始，R2 内核最后能运行
  的是 109 系列，所以兼容版不能依赖目标机安装，必须固定运行时。
- **Node**：侧车（`apps/tauri-sidecar`）仍是 Node 程序，业务逻辑在
  `@db-studio/core`。Node 20 起不再支持 R2 内核，Node 18 是最后一条支持
  Windows 8.1 / Server 2012 R2 的版本。目标机不会预装 Node，因此兼容版的
  `dist/bundle` 里直接带 `node.exe`，`src-tauri/src/sidecar.rs` 优先使用它，
  PATH 上的 `node` 只作为开发环境回退。
- **SQLite**：业务代码用 Node 22 的内置 `node:sqlite`，Node 18 没有这个模块。
  兼容侧车在打包时把 `node:sqlite` 别名到 `apps/tauri-sidecar/sqlite-legacy.mjs`
  （`better-sqlite3` 实现的 `DatabaseSync`，与已移除的旧版兼容包所用替身
  同源）。`better-sqlite3` 的 `.node` 用 Node 18 ABI 108 的
  预编译包，按 SHA-256 固定，构建时再用随包 Node 18 实际加载并跑一次建表查询。

## 构建

```powershell
# 一次性准备
pnpm --filter @db-studio/desktop run tauri:webview2   # WebView2 109（详见下文）
pnpm --filter @db-studio/desktop run tauri:node       # Node 18.20.8

# 现代版（Windows 11）
pnpm --filter @db-studio/desktop run tauri:build:modern

# 兼容版（Server 2012 R2）
pnpm --filter @db-studio/desktop run tauri:build:legacy
```

## 打包

```powershell
pnpm run package:modern    # release-tauri/modern/
pnpm run package:legacy    # release-tauri/legacy/
```

每条命令都会构建该通道，并把 NSIS 安装包、MSI、免安装 zip 和记录大小与
SHA-256 的 `manifest.json` 写到 `release-tauri/<channel>/`。免安装目录包含
exe、`sidecar/`、`gdal/`，兼容通道还包括 `webview2-runtime/`。

只构建应用、不出安装包时用 `pnpm --filter @db-studio/desktop run tauri:build:app`
（E2E 用的就是它）。

### WebView2 109 的来源

微软下载页现在只列最新几个系列，`scripts/fetch-webview2-runtime.mjs` 会明确
报错。109.0.1518.78 的固定版运行时取自 NuGet 镜像包
`WebView2.Runtime.X64`（包内即微软的
`Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64.cab`，SHA-256
`7016C03ED2EC423FE68C187F4068CCDFAFD49A52E59E7C55792142E8D8334906`），
解压到 `src-tauri/webview2-runtime`（`msedgewebview2.exe` 的 FileVersion 为
109.0.1518.78，目录里的 `SOURCE.txt` 记录了来源与摘要）。这是构建输入，
不提交进仓库；重建时建议用 `DBSTUDIO_WEBVIEW2_SHA256` 固定自己的副本。

**必须由 shell 自己发布这个路径**：`tauri-runtime-wry` 在创建 runtime 时就用
`wry::webview_version()` 判断"WebView2 是否可用"，这一步早于 setup 钩子；而本仓库
用 `--config` 叠加的配置不会进入运行时配置（`app.config().bundle.windows.webview_install_mode`
在运行时是 `false`），所以 Tauri 自带的 fixedRuntime 分支不会执行。因此
`src-tauri/src/main.rs` 在 `run()` 之前调用 `configure_webview2_runtime()`，把
`<安装目录>\webview2-runtime` 写进 `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`；只写在
setup 里已经太晚——Win11 有系统运行时会把问题掩盖，R2 上就直接弹
"Could not find the WebView2 Runtime"。

兼容通道**不再**在配置里声明 `webviewInstallMode: fixedRuntime`（那里改为 `skip`，
运行时作为普通资源随包安装）。声明 fixedRuntime 会让 Tauri 在启动时再用带
`\\?\` 前缀的可执行文件路径覆盖 shell 发布的值；`skip` 之后环境变量只由 shell
设置。

shell 在 `main()` 里发布路径后，会先用 `wry::webview_version()` 做一次与 Tauri
相同的自检，把结果写进日志；若自检失败，再把随包运行时按“当前用户安装”登记到
`HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}`
（`location` + `pv`，与 Evergreen 每用户安装相同的键）并再查一次。

R2 上 `GetAvailableCoreWebView2BrowserVersionString` 对固定版运行时会返回
`ERROR_NOT_SUPPORTED`（0x80070032），而同一目录用
`CreateCoreWebView2EnvironmentWithOptions` 能正常初始化，是 WebView2 的已知缺陷。
Tauri 只用这个调用判断“运行时是否安装”，因此 `src-tauri/vendor/wry` 是打过补丁的
wry（`[patch.crates-io]`）：查询失败时改读该目录下 `.version` /
`WEBVIEW2-VERSION.txt` 的版本号。升级 wry 时必须把这个补丁一起带过去。

排查时看 `%LOCALAPPDATA%\db-studio-webview2.log`：它记录可执行文件路径、解析到的
运行时目录、发布到环境变量的值、`webview_version` 自检结果（失败时含错误），以及
运行时配置里的 fixedRuntime 标志和是否写入了注册表回退。

## 已在本机验证（Windows 11，2026-12-04）

- `cargo check`、全仓 `pnpm typecheck`、desktop 单测、sidecar 的现代/兼容两种
  打包均通过。
- 兼容包（`target/release` 布局）启动后使用的是随包 Node 18：
  侧车进程路径为 `...\release\sidecar\node.exe`。
- 页面 UA 为 `Chrome/109.0.0.0 ... Edg/109.0.1518.78`，即加载了随包固定
  WebView2，而不是本机安装的 158。
- 在兼容包里新建 SQLite 连接并点「测试连接」返回
  `连接成功 · SQLite · 3.49.2`，这条路径经过 Node 18 + `better-sqlite3` 的
  `node:sqlite` 替身。
- MSI 与 NSIS 均生成成功；侧车目录不能出现第二个资源映射，否则 WiX 的
  ICE30 会因同一文件装进两个组件而失败。

## 兼容性验证（必须在 R2 上做）

仅凭 PE 子系统版本（当前为 6.0）或现代 Windows 上的启动结果，不能证明兼容版
在 R2 可用。还需在 R2 干净镜像上验证：安装/升级/卸载、窗口创建、随包
WebView2 109 被加载、随包 `node.exe` 启动侧车、数据库连接与查询、GIS 预览、
连接配置加密存储，并记录 `winver`、安装包 SHA-256 与每项证据。

验证通过前，兼容通道的产物只能按未验收候选对待；产物清单与 SHA-256 见
`release-tauri/legacy/manifest.json`。

## 与旧版界面的外观一致性

已对齐：

- 渲染层、主题 token、字体、图标（`src-tauri/icons/icon.ico` 与
  `apps/desktop/resources/dbstudio.ico` 逐字节相同）。
- 窗口尺寸 1500×960、最小 1120×720，标题取安装包产品名（`productName`）。
- 连接对话框等所有页面控件来自同一份源码，修复会同时进入两个通道。
- **标题栏与菜单栏**：窗口改为无边框（`decorations(false)` + 阴影，保留缩放边框、
  贴边和 Win11 圆角），渲染层画 32px 菜单条（File/Edit/View/Window），右侧自绘
  最小化/最大化/关闭按钮；菜单条带 `data-tauri-drag-region` 可拖动、双击最大化。
  菜单本身由 Rust 构建（`src-tauri/src/menu.rs`），弹出的子菜单与旧版默认菜单项
  一致，Edit/窗口/退出用系统预定义项（与旧版 role 同机制）。
  自绘按钮需要 `src-tauri/capabilities/default.json` 里的
  `core:window:allow-minimize` / `allow-toggle-maximize` / `allow-close` /
  `allow-is-maximized` / `allow-start-dragging` 权限，缺任何一条点击都会
  静默无效（ACL 拒绝）。
- 数据目录：兼容通道首次启动读取旧版兼容包的用户目录
  （`%APPDATA%/DB Studio Legacy/connections.enc`），现代通道读取
  `%APPDATA%/@db-studio/desktop/connections.enc`；两者都只是回退来源，
  之后写入 Tauri 自己的配置目录。因此同机迁移不需要重新录入连接。

尚未对齐（下一步）：

- 菜单弹出用的是 Win32 菜单，主题跟随系统而不是应用的深色主题；旧版原生菜单
  同样跟随系统，但两边的深色表现不完全相同。
- 兼容版仍保留 Store/MSIX 占位图；NSIS/MSI 不使用它们。
