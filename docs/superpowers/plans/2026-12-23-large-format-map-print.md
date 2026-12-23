# 超大幅面高清地图配图与后台出图 — 多 Agent 协作开发规划

> **范围标注**：`[shared]` + `[web+rust]`  
> **创建日期**：2026-12-23  
> **关联规范**：遵循仓库根目录 `AGENTS.md` 与 [dual-edition-maintenance.md](../../dual-edition-maintenance.md) 双版本协作红线。  
> **注意**：本文件为专题任务协作文档，**不得覆盖**仓库根目录的 `AGENTS.md`。

---

## 1. 业务目标与核心需求

为 DB Studio 的 **Rust 原生版 (`crates/app-native`)** 与 **Web 版 (`apps/desktop` + `src-tauri`)** 同步增加「**超大幅面高清地图配图与后台出图**」能力，满足行业墙图打印场景（如 `10,000 × 10,000 px`、物理尺寸 `1m × 1m @ 254 DPI` 及更大规格）。

### 1.1 功能需求清单

| 模块 | 需求要点 |
|---|---|
| **输出规格与范围** | 支持按**经纬度范围 (`bbox`)** 或**中心点 + 比例尺**定义出图区域；支持**物理尺寸 (`mm × mm`) + `DPI`** 与**目标像素 (`width × height`)** 双向联动；屏幕仅作交互式配图取景器，真实拼图与渲染在后台离线完成。 |
| **输出格式（全支持）** | **PNG**（无损，适合高清大图与透明背景）、**JPEG**（有损可调质量，体积小）、**GeoTIFF**（保留 CRS/GeoTransform 空间坐标信息，大图启用 BigTIFF/分块压缩）、**PDF**（按真实物理尺寸 `mm × mm` 封装，可直接交付打印店）。 |
| **底图瓦片拼接** | 支持**在线 XYZ**（OSM / 天地图 / 高德等）与**内网/离线 XYZ 瓦片服务**；支持 `{z}/{x}/{y}` 与 `{s}` 子域轮询、可选自定义 HTTP Header（如 Token/Referer）、透明度、自动按目标 DPI 与 bbox 反算最佳层级 `z`（支持手动锁定 `z`）；具备**并发限流、超时重试、本地磁盘缓存与缺失瓦片占位策略**。 |
| **多源多图层叠加** | 支持同时叠加**多个图层**（如物业点、道路网、风景区面等），数据来源同时支持：<br>1. **SQL 查询结果**（带几何列与属性字段）<br>2. **本地矢量文件**（SHP / GeoJSON / GPKG / TAB / KML 等，经 `gis-core` / GDAL 读取）<br>支持图层**排序 (z-order)、显隐、透明度、重命名、移除、缩放至图层**。 |
| **样式与符号系统** | - **点**：圆形/方形/菱形/星形等内置符号 + **自定义图标（PNG / SVG）**、大小、旋转角、描边<br>- **线**：颜色、线宽（物理 `mm`/`pt` 单位）、虚线样式、端点/拐角样式<br>- **面**：填充颜色、填充透明度、描边颜色/线宽/虚线<br>- **数据驱动样式**：单一符号 / 分类渲染（唯一值字段） / 分级渲染（数值字段区间） |
| **中文标注与防重叠** | 支持指定属性字段作为文本标注（如点位名称、道路名、景区名）；加载系统中文字体或内置开源中文字体（fallback 机制）；支持字号（`pt`/`mm`）、颜色、**文字描边光晕（Halo）**、偏移量与基础**碰撞避让（Decluttering）**。 |
| **制图整饰要素** | 支持可选开关与位置配置：**主标题 / 副标题**、**图例（自动汇总各图层符号与分类项）**、**比例尺（自动按真实距离计算）**、**指北针**、**图廓边框与可选经纬网/坐标注记**。 |
| **工程与任务体验** | 支持将当前配图方案保存/加载为本地 **JSON 配图模板**；出图前显示**预估瓦片数、预计像素、内存/磁盘估算与告警**；后台任务支持**实时进度百分比、当前阶段文案、中途取消、完成后一键打开输出文件/目录**。 |

---

## 2. 双版本架构与红线约束

### 2.1 核心架构：`[shared]` 共享出图内核 + 双端薄壳 UI

```text
┌───────────────────────────┐   ┌────────────────────────────────────┐
│ Rust 原生版               │   │ Web 版                             │
│ crates/app-native         │   │ apps/desktop (React + Ant Design)  │
│ 交互配图画布 + 样式面板   │   │ 轻量配图 UI + 范围框 + 进度弹窗    │
└─────────────┬─────────────┘   └──────────────────┬─────────────────┘
              │ 直接调用 (Rust API)                │ Tauri IPC (JSON + Event)
              │                                    ▼
              │                         ┌────────────────────────────┐
              │                         │ src-tauri                  │
              │                         │ 异步出图命令 + 进度事件     │
              │                         └──────────────┬─────────────┘
              ▼                                        ▼
┌────────────────────────────────────────────────────────────────────┐
│ [shared] crates/map-export（新增共享出图引擎 crate）               │
│ - spec.rs      打印规格/图层/样式/整饰 JSON Schema 与参数校验       │
│ - tile.rs      XYZ 墨卡托计算、并发下载、重试、磁盘缓存             │
│ - render.rs    分块/条带 (Band) 光栅化、矢量符号/图标/中文标注/避让 │
│ - layout.rs    标题、图例、比例尺、指北针、图廓边框绘制             │
│ - writer.rs    流式写出 PNG / JPEG / GeoTIFF / PDF                  │
│ - job.rs       任务调度、进度回调、AtomicBool 取消令牌              │
│ 依赖：crates/gis-core（CRS 转换 / GDAL 矢量读取 / StrTree 裁剪）    │
└────────────────────────────────────────────────────────────────────┘
```

### 2.2 必须遵守的红线（来自根 `AGENTS.md`）

1. **严禁在 Web 端用浏览器 Canvas / SVG 拼 10,000 × 10,000 大图**  
   WebView2（尤其是 Server 2012 R2 `legacy` 通道 WebView2 109）在超大画布下极易 OOM 或触发纹理上限崩溃。`web` 版只做**轻量配图与范围取景**，所有重型瓦片下载、渲染与编码必须下沉到 Rust 后端 `crates/map-export`。
2. **分块/条带渲染（Band / Tiled Rendering）控制峰值内存**  
   `10,000 × 10,000` RGBA 未压缩像素 ≈ `381 MiB`。引擎默认按水平条带（如 `512 px` 高）或瓦块（如 `1024 × 1024`）逐块合成并流式写入，目标峰值内存控制在 **≤ 256 MB**（10k × 10k 典型场景）。
3. **统一投影对齐与物理单位缩放**  
   底图 XYZ 瓦片为 Web Mercator（`EPSG:3857`），出图画布默认在 `EPSG:3857` 平面上统一对齐矢量要素（由 `gis-core` 完成坐标转换）。线宽、图标、文字字号按 **物理尺寸 (`mm`/`pt`) × DPI** 换算为像素，杜绝「屏幕正常、打印小到看不见」。
4. **双端阈值差异化（不盲目拉平）**  
   - `rust` 版 (`crates/app-native`)：允许更高的默认预览要素上限与出图像素上限（如默认上限 `20,000 × 20,000`，可提示后继续）。
   - `web` 版 (`apps/desktop`)：保持保守的**前端预览**要素上限（如默认 `1,000 行 / 16 MiB` 与采样提示），但**后台出图**时通过 Rust 端直接读取完整本地文件或完整 SQL 数据源（落盘临时 GeoJSON/GPKG 或流式导出），不受 WebView 行数截断限制。
5. **共享构建兼容性红线**  
   - 保持 `crates/Cargo.toml` 中 `[profile.release] lto = false`。
   - 保持 `[profile.release.build-override] strip = "none"`。
   - 新增依赖优先选择纯 Rust 且对 Windows Server 2012 R2 友好的 crate；涉及原生库时必须复核兼容策略。

---

## 3. 多 Agent 角色分工与文件边界

为避免并行修改冲突，严格按目录划分**所有权（Ownership）**；跨角色接口通过第 4 节的共享契约对齐。

| 角色代号 | 职责 | 负责产出与独占文件范围 | 不可越界修改 |
|---|---|---|---|
| **Coordinator（主控/集成）** | 任务编排、契约冻结、依赖裁决、进度汇总、最终合入与验收 | `docs/superpowers/plans/2026-12-23-large-format-map-print.md`、`crates/Cargo.toml`（成员注册）、`docs/parity-audit/feature-inventory.md`（登记新功能点） | 具体业务模块实现（交由对应子代理） |
| **PM / 需求分析师** | 细化用户故事、边界条件、默认值、错误提示、估算公式与验收用例（Acceptance Criteria） | `docs/superpowers/specs/large-format-map-print-requirements.md` | 不修改源码 |
| **Architect / 架构与 UI 设计师** | 设计 `PrintJobSpec` JSON Schema、Tauri IPC 协议、分块渲染管线、中文字体策略、双端线框/交互状态与 crate 依赖选型 | `docs/superpowers/specs/large-format-map-print-design.md` | 不直接修改前后端业务代码 |
| **Engine Dev（Rust 共享内核）** | 实现 `crates/map-export`：spec 校验、XYZ 瓦片并发下载与缓存、条带光栅化、矢量符号/图标/数据驱动样式、中文标注+避让、整饰要素、PNG/JPEG/GeoTIFF/PDF 输出、进度/取消 | `crates/map-export/**`、必要时最小扩充 `crates/gis-core`（须同步验证双端） | 不修改 `apps/desktop`、`crates/app-native` UI |
| **Rust UI Dev（原生版开发）** | 在 `crates/app-native` 接入「高清出图/打印布局」面板：可视化打印范围框、物理尺寸/DPI/像素联动、多图层管理、样式与标注编辑器、整饰开关、模板保存/加载、后台进度与取消 | `crates/app-native/src/print_layout.rs`（新增）及 `main.rs` / `map_view.rs` 的最小挂载点 | 不修改 `apps/desktop` 与 `src-tauri` |
| **Web UI Dev（Web 版开发）** | 在 `src-tauri` 新增出图/进度/取消/模板 IPC 命令；在 `apps/desktop` 新增轻量配图弹窗/抽屉，复用现有底图配置与 GIS 数据源，避免前端直接渲染大图 | `src-tauri/src/print_commands.rs`（新增）、`src-tauri/src/lib.rs`（注册命令）、`apps/desktop/src/MapPrintModal.tsx`（及配套 `map-print-*.ts`） | 不修改 `crates/app-native` |
| **QA / 测试与审查** | 编写单元测试与集成测试（10k×10k 压力测试、4 格式验证、中文标注与空瓦片容错、取消与资源释放、双端构建验证），输出测试报告 | `crates/map-export/tests/**`、`apps/desktop/src/map-print.test.ts`、`docs/parity-audit/map-print-test-report.md` | 不擅自重构功能代码，仅提缺陷与补测试 |

---

## 4. 关键契约草案（由 Architect 细化并冻结）

### 4.1 统一打印规格 `PrintJobSpec`（核心 JSON 契约）

```json
{
  "version": 1,
  "title": "区域资产分布图",
  "subtitle": "2026 年度专题",
  "extent": {
    "mode": "bbox",
    "crs": "EPSG:4326",
    "minX": 116.2,
    "minY": 39.7,
    "maxX": 116.6,
    "maxY": 40.1
  },
  "page": {
    "widthMm": 1000,
    "heightMm": 1000,
    "dpi": 254,
    "marginMm": 12
  },
  "output": {
    "path": "D:/maps/wall_map_10k.png",
    "format": "png",
    "jpegQuality": 90,
    "geotiffCompression": "lzw"
  },
  "basemap": {
    "urlTemplate": "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
    "subdomains": ["a", "b", "c"],
    "zoomMode": "auto",
    "fixedZoom": null,
    "opacity": 1.0,
    "headers": {},
    "maxConcurrency": 6,
    "timeoutSec": 15,
    "retries": 2,
    "cacheDir": null
  },
  "layers": [
    {
      "id": "layer-property",
      "name": "物业点位",
      "visible": true,
      "opacity": 1.0,
      "source": {
        "kind": "localFile",
        "path": "D:/data/property.gpkg",
        "layerName": "property"
      },
      "style": {
        "kind": "categorized",
        "field": "category",
        "defaultSymbol": {
          "type": "point",
          "shape": "circle",
          "iconPath": null,
          "sizeMm": 4.0,
          "color": "#1677ff",
          "strokeColor": "#ffffff",
          "strokeWidthMm": 0.4
        },
        "rules": []
      },
      "label": {
        "enabled": true,
        "field": "name",
        "fontSizePt": 10.0,
        "color": "#1f2937",
        "haloColor": "#ffffff",
        "haloWidthMm": 0.5,
        "allowOverlap": false
      }
    }
  ],
  "layout": {
    "showTitle": true,
    "showLegend": true,
    "showScaleBar": true,
    "showNorthArrow": true,
    "showBorder": true,
    "showGraticule": false
  }
}
```

> **数据源扩展**：`source.kind` 同时支持：
> - `"localFile"`：本地矢量文件（SHP/GeoJSON/GPKG/TAB/KML 等，Rust 端通过 `gis-core` 读取）
> - `"geojsonFile"`：SQL 查询结果提前流式写入的临时 GeoJSON/GeoJSONL 文件（避免大查询结果塞满 IPC 内存）
> - `"inlineGeojson"`：仅适用于小结果集快速出图（前端/原生版设安全阈值）

### 4.2 Tauri IPC 命令（`[web]` 版）

- `map_print_estimate(spec)` → 返回像素尺寸、自动选定的瓦片 `z`、预计瓦片总数、估算内存与输出体积、风险提示列表
- `map_print_start(spec)` → 返回 `{ jobId }`，后台线程异步执行，通过事件 `map-print://progress` 推送 `{ jobId, stage, progress, tilesDone, tilesTotal, message }`
- `map_print_cancel(jobId)` → 触发 `AtomicBool` 取消令牌并安全清理临时文件
- `map_print_open_output(path)` → 在系统资源管理器中定位输出文件

---

## 5. 建议技术选型（供 Architect 最终确认）

| 能力 | 推荐 crate / 方案 | 说明 |
|---|---|---|
| 2D 高质量矢量光栅化 | `tiny-skia` | 纯 Rust、抗锯齿、支持线帽/虚线/半透明面填充与路径裁剪 |
| SVG 自定义图标渲染 | `resvg` / `usvg`（可选配合 `tiny-skia`） | 直接将 SVG 图标按打印 DPI 矢量放大不模糊 |
| 中文文本与字体回退 | `fontdb` + `ab_glyph` 或 `cosmic-text` | 优先加载系统字体（如 `Microsoft YaHei` / `SimHei` / `Noto Sans CJK`），可支持自定义 TTF/OTF |
| 瓦片下载与编解码 | 复用 `reqwest` + `tokio` + `image` | 与 `app-native` 保持一致，避免引入重复 HTTP/图像栈 |
| PNG / JPEG 输出 | `png`（支持流式行写入）+ `image`/JPEG 编码 | 流式写 PNG 对 10k×10k 内存最友好 |
| GeoTIFF 输出 | 通过 `gis-core` 现有 GDAL（`GTiff` 驱动，启用 `TILED=YES` / `COMPRESS=LZW` / `BIGTIFF=IF_SAFER`）或纯 Rust `tiff` | 用 GDAL 可直接写入标准 CRS 与 GeoTransform，且生态兼容性最好 |
| PDF 输出 | 纯 Rust `printpdf` 或按物理尺寸 `mm` 嵌入分块 JPEG/PNG 的轻量 PDF 封装 | 确保打印店可直接按 `1000mm × 1000mm` 1:1 打印 |

---

## 6. 执行阶段与并行策略

```text
Phase 0（串行）：PM 需求文档 + Architect 技术/接口设计  ──▶ Coordinator 审核并冻结 PrintJobSpec 契约
Phase 1（并行）：
  ├─ Engine Dev：搭建 crates/map-export MVP（瓦片拼图 + 点线面符号 + PNG/JPEG）
  ├─ Rust UI Dev：搭建原生版配图面板 UI 框架与参数联动（先接 mock/estimate）
  └─ Web UI Dev：搭建 Tauri IPC 骨架与 Web 版配图弹窗 UI（先接 mock/estimate）
Phase 2（集成 + 增强）：
  ├─ Engine Dev：补齐自定义图标、数据驱动样式、中文标注避让、整饰要素、GeoTIFF/PDF
  ├─ Rust UI Dev + Web UI Dev：对接真实 estimate / start / progress / cancel
Phase 3（验收）：
  └─ QA：功能测试 + 10,000×10,000 压测 + 4 格式校验 + 双端构建与兼容性回归
```

---

## 7. 验证命令与完成标准（Definition of Done）

### 7.1 必须通过的构建与测试命令

- **共享层与 `map-export`**：
  - `cargo test --manifest-path crates/Cargo.toml -p map-export`
  - `cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native`
- **`rust` 版**：
  - `cargo check --manifest-path crates/Cargo.toml -p app-native`
- **`web` 版**：
  - `cargo check --manifest-path src-tauri/Cargo.toml`
  - `pnpm run typecheck`
  - `pnpm run build`
  - `pnpm run test`
  - `pnpm run check:win2012`（涉及桌面兼容或构建脚本变更时）

### 7.2 核心验收指标

1. **大图能力**：使用内网或本地 Mock XYZ 瓦片服务 + 多图层矢量（点+线+面+中文名称），成功生成 **`10,000 × 10,000`** 的 **PNG、JPEG、GeoTIFF、PDF** 四种文件，无崩溃、无 OOM。
2. **坐标精度**：导出的 GeoTIFF 在 QGIS 或本系统叠加同一份矢量数据时无明显偏移。
3. **打印可读性**：在 `1000mm × 1000mm @ 254 DPI` 下，中文标注、线宽、图标、标题、图例、比例尺、指北针清晰可读，无乱码、无严重重叠。
4. **双端一致**：同一份 `PrintJobSpec` JSON 在 `rust` 版与 `web` 版导出结果一致；`web` 版配图期间主界面流畅不卡顿，取消任务可立即中止且无残留临时文件。
