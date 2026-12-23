# 超大幅面高清地图配图与后台出图 — 产品需求规格说明书（PRD）

> **范围标注**：`[shared]` + `[web+rust]`  
> **版本**：v1.0（Phase 0 需求冻结基线）  
> **关联规划**：[2026-12-23-large-format-map-print.md](../plans/2026-12-23-large-format-map-print.md)  
> **协作规范**：仓库根目录 `AGENTS.md`、[dual-edition-maintenance.md](../../dual-edition-maintenance.md)

---

## 1. 背景与目标

为 DB Studio 的 **Web 版（`apps/desktop` + `src-tauri`）** 与 **Rust 原生版（`crates/app-native`）** 同步提供「**超大幅面高清地图配图与后台出图**」能力，满足工程墙图、规划挂图、专题汇报图等高分辨率打印场景（典型规格：`1,000 mm × 1,000 mm @ 254 DPI`，对应 `10,000 × 10,000 px`，及更大规格输出）。

### 核心设计原则
1. **所见即配图，后台离线拼图渲染**：前端/原生视口仅作为轻量取景器与样式配置器；真实 XYZ 瓦片并发拉取、投影对齐、矢量符号化、中文标注避让、整饰排版及格式编码全部在共享 Rust 内核 `crates/map-export` 中按条带（Band）流式执行。
2. **双端语义一致，性能阈值按端区分**：两端共用同一份 `PrintJobSpec`（JSON v1）契约与出图渲染内核，但在预览采样阈值与像素安全告警阈值上按各自运行时特性独立设定。
3. **绝对兼容红线**：严禁在 Web 端使用浏览器 `<canvas>` 或 `<svg>` 拼接大图；保持 `crates/Cargo.toml` 中 `[profile.release] lto = false` 与 `[profile.release.build-override] strip = "none"`（保障 Windows Server 2012 R2 `legacy` 通道兼容）。

---

## 2. 双端范围标注与差异化策略

### 2.1 影响范围标注

| 模块 / 层级 | 标签 | 涉及路径 | 说明 |
|---|---|---|---|
| **共享出图引擎** | `[shared]` | `crates/map-export/**`、`crates/gis-core/**`（按需最小扩展） | 规格校验、XYZ 瓦片拼接与缓存、条带化光栅化、符号/图标/中文标注/整饰、PNG/JPEG/GeoTIFF/PDF 输出、进度与取消令牌 |
| **Web 端后台桥接** | `[web]` | `src-tauri/src/print_commands.rs`、`src-tauri/src/lib.rs` | 暴露 `map_print_estimate`、`map_print_start`、`map_print_cancel`、`map_print_open_output` 及 `map-print://progress` 事件；解析打包的 `gdal/bin` 与中文字体资源 |
| **Web 端轻量配图 UI** | `[web]` | `apps/desktop/src/MapPrintModal.tsx` 及配套 `map-print-*.ts` | 轻量取景与范围框、尺寸/DPI 联动、底图/多图层/样式/标注/整饰配置、预估确认与进度弹窗 |
| **Rust 原生版 UI** | `[rust]` | `crates/app-native/src/print_layout.rs` 及 `main.rs` / `map_view.rs` 挂载点 | 原生 GPU (`wgpu`/`egui`) 交互取景框、配图布局面板、模板管理、直接调用 `crates/map-export` |

### 2.2 双端差异化策略对照表

| 对比维度 | `web` 版（`apps/desktop` + `src-tauri`） | `rust` 版（`crates/app-native`） | 对齐/红线要求 |
|---|---|---|---|
| **大图渲染方式** | 严禁浏览器 Canvas/SVG 渲染大图；100% 由 `src-tauri` 调用 `crates/map-export` 后台完成 | 100% 由 `crates/map-export` 后台线程完成；主界面 GPU 画布仅作交互取景 | **红线**：WebView2（含 Win Server 2012 R2 WebView2 109）不得分配超大画布或大图纹理 |
| **SQL 预览 vs 后台出图数据源** | 前端表格/空间预览维持保守阈值（默认 `1,000 行 / 16 MiB`；空间预览按几何类型采样 `10k~100k` 要素 / `200k` 顶点）；**后台出图时支持绕过前端截断**，通过流式落盘临时 GeoJSON/GeoJSONL（`geojsonFile`）将完整 SQL 查询结果传给 Rust 出图 | 原生预览维持较高要素/顶点预算（点 `100k` / 多点 `50k` / 线 `40k` / 面 `10k` / `200k` 顶点，见 `spatial_preview.rs`）；后台出图同样直接读取完整本地文件或完整查询结果文件 | 前端/原生截断仅影响预览，不影响「基于完整数据源出图」的业务语义 |
| **内联 GeoJSON 安全阈值 (`inlineGeojson`)** | `≤ 2,000` 要素且序列化体积 `≤ 4 MiB`；超出则自动落盘为临时 `geojsonFile` | `≤ 20,000` 要素且序列化体积 `≤ 32 MiB`；超出则落盘为临时 `geojsonFile` | 避免超大 JSON 阻塞 IPC 或占满主线程内存 |
| **出图像素告警软上限** | 单边 `> 15,000 px` 或总像素 `> 225,000,000`（`15k × 15k`）触发黄色风险提示（用户确认后可继续） | 单边 `> 20,000 px` 或总像素 `> 400,000,000`（`20k × 20k`）触发黄色风险提示（用户确认后可继续） | 两端硬上限统一为单边 `30,000 px`、总像素 `900,000,000` |
| **底图配置复用** | 复用 `basemap-store.ts`（`db-studio:basemaps:v1`）已有配置 | 复用 `storage-core` 中的 `BasemapConfig` | 均支持在线/内网 XYZ 模板、`{s}` 子域、自定义 Header 与透明度 |
| **业务与产物一致性** | 与 `rust` 版共用同一 `PrintJobSpec` v1 Schema | 与 `web` 版共用同一 `PrintJobSpec` v1 Schema | 同一份 `PrintJobSpec` JSON 在双端生成的图像、GeoTIFF 空间坐标及 PDF 物理尺寸保持一致 |

---

## 3. 端到端用户流程（End-to-End User Flows）

### 3.1 入口路径（3 个入口）

1. **入口 A：SQL 空间结果预览抽屉**（`SpatialResultPanel.tsx` / `app-native` `SpatialPreview`）
   - 在空间结果预览工具栏提供「**高清出图**」按钮。
   - **默认带入上下文**：
     - 若当前 SQL 结果未发生截断且满足端内 `inlineGeojson` 阈值，可直接作为临时图层带入（或后台流式写入临时 `geojsonFile`）；
     - 若当前结果已触发前端 `1,000 行 / 16 MiB` 截断或空间采样截断，弹窗提供明确选择：**「导出完整 SQL 结果用于出图（推荐，后台生成临时 GeoJSONL）」** 或 **「仅使用当前预览样本」**；
     - 自动带入当前选中的几何列、当前底图配置、当前主题模式（单一/分类/分级及对应字段），以及当前地图视口外接矩形作为初始出图 `bbox`。
2. **入口 B：GIS 数据交换页**（`GisExchangePage.tsx` / `app-native` `gis_exchange.rs`）
   - 在「导入矢量数据 / 矢量文件转换」预览区工具栏提供「**高清出图**」按钮。
   - **默认带入上下文**：将当前选中的本地矢量文件（含 `path` 与 `layerName`）作为 `kind = "localFile"` 图层加入配图清单，并带入当前底图与预览视口 `bbox`。
3. **入口 C：主工具栏 / 地图全局入口**
   - Web 版：`Phase3Launcher` 顶部工具栏「地图配置」旁新增「**高清出图**」快捷入口；
   - Rust 版：`app-native` 顶部工作区工具栏新增「**高清出图**」按钮；
   - **默认状态**：打开配图工作区，默认加载 1m×1m 墙图预设（或上次使用配置），用户可点击「**加载模板 (.json)**」恢复已有方案，或直接「**添加本地矢量图层**」开始配图。

### 3.2 范围定义（Extent）

支持以下 4 种范围设定方式，任一方式修改后均在取景画布与数值表单间实时同步：

1. **经纬度 `bbox`（`EPSG:4326`）**：直接输入 `minX (西经)`、`minY (南纬)`、`maxX (东经)`、`maxY (北纬)`，保留 6 位小数显示。
2. **中心点 + 比例尺（`center + scale`）**：输入中心经度 `centerLon`、中心纬度 `centerLat` 与比例尺分母 `scaleDenominator`（如 `1:10,000`、`1:50,000`、`1:100,000`），结合当前画布物理尺寸 `(widthMm, heightMm)` 反算对应经纬度范围：
   - 物理画布地面覆盖米数：`groundWidthM = (widthMm / 1000) * scaleDenominator`，`groundHeightM = (heightMm / 1000) * scaleDenominator`；
   - 在 `EPSG:3857` 投影下按中心点纬度缩放因子 `1 / cos(centerLat)` 换算为墨卡托跨度后反算为 `EPSG:4326` `bbox`（供参考展示与导出）。
3. **交互式范围框取景**：在配图取景画布内，用户可通过拖拽平移/滚轮缩放背景地图，或直接拖动打印范围框（按当前纸张 `widthMm : heightMm` 锁定纵横比）确定精确区域。
4. **缩放至图层（Zoom to Layer / All）**：一键计算单个指定图层或全部可见图层的联合地理范围（外扩 `5%` 留白），更新 `bbox` 与取景画布。

> **纵横比适配规则**：后台渲染始终保持 `1:1` 等角比例（不拉伸地图）。当画布纵横比与用户输入 `bbox` 不一致时，引擎按 `contain` 模式扩展较短边方向上的墨卡托视野以填满画布，并在 UI 上实时虚线框提示「实际出图拓展覆盖区」。

### 3.3 物理尺寸、DPI 与像素双向联动规则

1. **常用纸张预设**：
   - `A4`（210 × 297 mm）
   - `A3`（297 × 420 mm）
   - `A2`（420 × 594 mm）
   - `A1`（594 × 841 mm）
   - `A0`（841 × 1189 mm）
   - `1m × 1m 墙图`（1000 × 1000 mm，**默认推荐预设**）
   - `自定义`
   - 提供「**横向 / 纵向互换**」按钮（交换 `widthMm` 与 `heightMm`）。
2. **DPI 预设**：`72`（草稿预览）、`150`（快速校样）、`254`（10 px/mm 工程墙图基准，**默认**）、`300`（标准印刷）、`600`（高清印刷），支持自定义整数 `72 ~ 1200`。
3. **双向联动防抖与主从规则**：
   - **修改物理尺寸（`widthMm` / `heightMm`）或 `dpi`** → 按 `round((mm / 25.4) * dpi)` 同步更新目标像素 `widthPx` / `heightPx`。
   - **直接修改目标像素（`widthPx` / `heightPx`）** → 默认保持当前 `dpi` 不变，反向计算物理尺寸 `widthMm = round(px * 25.4 / dpi, 1)`、`heightMm = round(px * 25.4 / dpi, 1)`（并将纸张预设自动切为「自定义」）；同时提供可选项「锁定物理尺寸（改像素反算 DPI）」，此时若选定锁定纸张则反算 `dpi = round(px * 25.4 / mm)`（超出 `72~1200` 时提示校验错误）。

### 3.4 底图配置（Basemap）

1. 支持总开关「启用底图」（关闭时可选择纯白背景或 PNG 透明背景）。
2. 支持「**从端内底图配置导入**」下拉快速填入，也支持面板内临时覆盖编辑：
   - **XYZ URL 模板**：必须包含 `{z}`、`{x}`、`{y}`（`http://` 或 `https://` 开头），可选 `{s}` 子域占位符；
   - **子域（`subdomains`）**：逗号分隔（如 `a,b,c` 或 `0,1,2,3`）；
   - **自定义 HTTP Headers**：键值对列表（如 `Referer`、`Authorization`、`User-Agent`、`X-Token`），解决内网或防盗链瓦片服务鉴权问题；
   - **不透明度（`opacity`）**：`0.0 ~ 1.0` 滑块；
   - **缩放层级（`zoomMode`）**：
     - `auto`（默认）：根据有效绘图区像素与目标地理范围自动反算最佳瓦片层级 `z`，受 `[minZoom, maxZoom]` 约束；
     - `fixed`：手动锁定 `fixedZoom`（`0 ~ 22`），用于控制清晰度或限制瓦片请求量；
   - **下载策略**：最大并发数 `maxConcurrency`（`1~16`）、超时 `timeoutSec`（`3~120s`）、重试次数 `retries`（`0~5`）、启用磁盘缓存及自定义 `cacheDir`。

### 3.5 多源多图层管理（Layers）

1. **图层来源**：
   - `localFile`：本地矢量文件（SHP / GeoJSON / GeoJSONL / GPKG / TAB / KML / GML / FGB / GDB），支持多图层容器选择 `layerName`；
   - `geojsonFile`：SQL 查询完整结果流式导出的临时 GeoJSON / GeoJSONL 文件；
   - `inlineGeojson`：小结果集直接内联 FeatureCollection（受第 2.2 节端阈值限制）。
2. **图层顺序（z-order）约定**：
   - **数据契约约定**：`PrintJobSpec.layers` 数组按**绘制顺序**排列——`layers[0]` 最先绘制（最底层，紧贴底图之上），`layers[n - 1]` 最后绘制（最顶层）。
   - **UI 列表约定**：UI 图层面板采用 GIS 行业惯例「**上方图层覆盖下方图层**」（即 UI 第一行对应 `layers[n - 1]` 顶层，最后一行对应 `layers[0]` 底层），UI 在序列化 `PrintJobSpec` 时负责顺序映射；支持上移、下移或拖拽排序。
3. **单图层控制**：显隐开关、图层不透明度（`0.0 ~ 1.0`）、图层重命名（同步反映在自动图例中）、移除图层、缩放至该图层。

### 3.6 符号与样式系统（Symbology）

所有几何尺寸均以**物理打印单位（`mm` / `pt`）**配置，后台按 `DPI` 换算为像素，确保「1m 墙图与 A4 样张线宽一致、打印不发虚」。

1. **点符号（Point / MultiPoint）**：
   - **内置矢量符号**：圆形 `circle`、方形 `square`、菱形 `diamond`、三角形 `triangle`、星形 `star`、十字 `cross`；
   - **自定义图标**：选择本地 `PNG` 或 `SVG` 文件（`iconPath`）。`SVG` 在渲染阶段按目标打印 DPI 直接矢量化光栅化，保证任意放大无锯齿；
   - 参数：大小 `sizeMm`（`0.5 ~ 50.0`）、旋转角 `rotationDeg`（`-360 ~ 360`）、填充色 `color`、描边色 `strokeColor`、描边线宽 `strokeWidthMm`。
2. **线符号（LineString / MultiLineString）**：
   - 参数：颜色 `color`、线宽 `widthMm`（`0.05 ~ 20.0`）、线型预设（实线 `[]`、虚线 `[3, 2]`、点线 `[1, 1.5]`、点划线 `[4, 1.5, 1, 1.5]`，单位 `mm`，支持自定义）、端点样式 `lineCap`（`butt | round | square`）、拐角样式 `lineJoin`（`miter | round | bevel`）。
3. **面符号（Polygon / MultiPolygon）**：
   - 参数：填充颜色 `fillColor`、填充透明度 `fillOpacity`（`0.0 ~ 1.0`）、描边颜色 `strokeColor`、描边线宽 `strokeWidthMm`、描边虚线。
4. **数据驱动样式（Data-Driven Styling）**：
   - `single`（单一符号）：全部要素使用 `defaultSymbol`；
   - `categorized`（分类渲染）：选择属性字段，支持「一键读取字段唯一值并自动生成色板」，可单独编辑每条规则的值、图例标签、符号样式及「其他值」默认样式；
   - `graduated`（分级渲染）：选择数值字段，支持**等间距（Equal Interval）**或**分位数（Quantile）**自动划分 `3~9` 级，生成 `[min, max)` 区间规则（最后一级为闭区间 `[min, max]`）、渐变色带（默认沿用/扩展蓝系/热力色带）与自动图例标签。

### 3.7 中文标注与防重叠（Labels）

1. **基础配置**：启用开关 `enabled`、标注字段 `field`、字号 `fontSizePt`（`4.0 ~ 144.0 pt`）、文字颜色 `color`、偏移量 `offsetXMm / offsetYMm`。
2. **文字描边光晕（Halo）**：`haloColor`（默认 `#ffffff`）与 `haloWidthMm`（默认 `0.5 mm`，设 `0` 为关闭），确保深色底图或复杂线网背景下的中文文字清晰可读。
3. **避让机制（Decluttering）**：
   - `allowOverlap = false`（默认）：基于文字边界框（含 Halo 扩展边距）建立碰撞矩形检查，优先放置要素序靠前或中心点在视口内的标注，与已放置标注发生矩形相交时自动跳过避让；
   - 点要素锚点位于符号正上方/偏移位置；线要素沿主线段中点位置水平（或沿线切向）放置并做最小间距去重；面要素取最大内切视觉中心（或质心裁剪落入面内）。
4. **中文字体加载与回退策略**：
   - 优先匹配用户指定字体或宿主系统已安装的中文字体（Windows：`Microsoft YaHei`、`SimHei`、`SimSun`；macOS：`PingFang SC`、`STHeiti`；Linux：`Noto Sans CJK SC`、`WenQuanYi Micro Hei`）；
   - 当系统无中文字体或特定汉字缺失字形时，**自动回退至随程序内置打包的开源中文字体**（如 `Noto Sans SC`），保证离线容器、精简 Server 系统均不会出现 `□□□` 乱码。

### 3.8 制图整饰要素（Layout Elements）

支持独立开关与预设位置配置：
1. **主标题 / 副标题（`showTitle`）**：显示在画布顶部页边距/标题栏区域，主标题居中加粗，副标题位于主标题下方小字号展示。
2. **自动图例（`showLegend`）**：位置可选 `bottom-right` / `bottom-left` / `top-right` / `top-left`；自动遍历全部 `visible = true` 的图层，按图层名称与分类/分级规则生成色块/点符号/线型图例项（带半透明白色卡片底板与细边框）。
3. **自动比例尺（`showScaleBar`）**：位置可选 `bottom-left` / `bottom-right`；依据画布中心纬度在 `EPSG:3857` 下的真实比例尺自动规整为美观刻度（`1, 2, 5 × 10^n` 米或公里），绘制黑白交替分段比例尺条与单位文字。
4. **指北针（`showNorthArrow`）**：位置可选 `top-right` / `top-left`；矢量绘制经典双色指北箭头与「N」字样。
5. **图廓边框（`showBorder`）**：沿页边距 `marginMm` 绘制规范单/双线制图内图廓与外图廓。
6. **可选经纬网与坐标注记（`showGraticule`）**：默认关闭；开启后依据出图经度/纬度跨度自动计算整分度网格步长（使画布横向/纵向大约呈现 `4~8` 条网格线），绘制半透明经纬线并在图廓外缘标注 `116.40°E` / `39.90°N` 等坐标注记。

### 3.9 工程模板、出图前预估与后台任务交互

1. **JSON 配图模板**：
   - 支持「保存配图模板」导出为 `.mapprint.json`（完整序列化 `PrintJobSpec`）；
   - 支持「加载配图模板」导入并回填全部面板字段；若模板中引用的本地矢量文件路径或自定义图标路径在当前机器不存在，高亮标红对应图层并允许点击「重新定位文件」，不阻断打开其余配置。
2. **出图前预估与确认**：
   - 参数变化时自动（防抖 `300ms`）或点击「**预估资源并开始出图**」触发 `estimate`；
   - 确认区展示：**输出像素**（如 `10,000 × 10,000 px`）、**自动层级 z**、**预计瓦片总数**、**峰值内存预估**（如 `~175 MiB`）、**预计文件体积区间**，以及所有的**校验错误（阻塞）**与**风险告警（可勾选确认后继续）**。
3. **后台执行与完成后操作**：
   - 启动后切换至进度视图（Web 端可最小化/关闭确认抽屉转入后台提示，或保持进度条可见）：显示 `0%~100%` 进度条、当前阶段文案、瓦片完成计数 `tilesDone / tilesTotal`、已耗时与「**取消出图**」按钮；
   - 取消后立即触发 `AtomicBool` 中止并返回「任务已取消，临时文件已清理」；
   - 成功后显示实际耗时、输出文件实际大小、失败瓦片提示（如有），并提供「**打开文件**」与「**打开所在目录**」一键按钮。

---

## 4. 默认值与边界条件

### 4.1 精确字段默认值（`PrintJobSpec` v1）

| 分组 | 字段路径 | 默认值 | 允许范围 / 枚举 | 说明 |
|---|---|---|---|---|
| **顶层** | `version` | `1` | `1` | 契约版本号 |
| | `title` | `""`（未填且 `showTitle=true` 时可提示或使用「专题地图」） | 字符串，建议 `≤ 120` 字符 | 主标题 |
| | `subtitle` | `""` | 字符串 | 副标题 |
| **范围 `extent`** | `mode` | `"bbox"` | `"bbox" \| "centerScale"` | 范围定义模式 |
| | `crs` | `"EPSG:4326"` | `"EPSG:4326" \| "EPSG:3857"` | 范围输入坐标系 |
| **页面 `page`** | `widthMm` | `1000.0` | `10.0 ~ 5000.0` | 物理宽（默认 1m×1m 墙图） |
| | `heightMm` | `1000.0` | `10.0 ~ 5000.0` | 物理高 |
| | `dpi` | `254` | `72 ~ 1200`（整数） | 分辨率（254 DPI 对应 10px/mm） |
| | `marginMm` | `12.0` | `0.0 ~ 100.0` | 四周页边距，须 `< min(widthMm, heightMm) / 2` |
| **输出 `output`** | `format` | `"png"` | `"png" \| "jpeg" \| "geotiff" \| "pdf"` | 输出格式 |
| | `jpegQuality` | `90` | `1 ~ 100` | 仅 JPEG / PDF 内嵌 JPEG 生效 |
| | `geotiffCompression` | `"lzw"` | `"lzw" \| "deflate" \| "none"` | 仅 GeoTIFF 生效，默认启用 `TILED=YES` 与 `BIGTIFF=IF_SAFER` |
| | `transparentBackground` | `false` | `boolean` | 仅 `png` 且无底图时生效 |
| | `backgroundColor` | `"#ffffff"` | `#RRGGBB` | 画布底色 |
| **底图 `basemap`** | `enabled` | `true`（无配置 URL 时 `false`） | `boolean` | 是否渲染 XYZ 底图 |
| | `urlTemplate` | `""` | `http(s)://...{z}...{x}...{y}...` | XYZ 模板 |
| | `subdomains` | `[]` | 字符串数组 | 用于 `{s}` 轮询 |
| | `zoomMode` | `"auto"` | `"auto" \| "fixed"` | 自动反算或固定层级 |
| | `fixedZoom` | `null` | `null \| 0..=22` | `zoomMode="fixed"` 时必填 |
| | `minZoom` / `maxZoom` | `0` / `19` | `0 <= minZoom <= maxZoom <= 22` | 自动/手动缩放夹逼区间 |
| | `opacity` | `1.0` | `0.0 ~ 1.0` | 底图透明度 |
| | `headers` | `{}` | `Record<string, string>` | 自定义 HTTP 请求头 |
| | `maxConcurrency` | `6` | `1 ~ 16` | 并发下载协程上限 |
| | `timeoutSec` | `15` | `3 ~ 120` | 单瓦片请求超时秒数 |
| | `retries` | `2` | `0 ~ 5` | 失败重试次数（指数退避） |
| | `cacheDir` | `null` | `null \| string` | `null` 时使用应用默认本地缓存目录 |
| **图层 `layers[]`** | `visible` | `true` | `boolean` | 是否参与渲染与图例 |
| | `opacity` | `1.0` | `0.0 ~ 1.0` | 图层整体透明度 |
| | `style.kind` | `"single"` | `"single" \| "categorized" \| "graduated"` | 样式模式 |
| | 点默认符号 | `shape="circle"`, `sizeMm=4.0`, `color="#1677ff"`, `strokeColor="#ffffff"`, `strokeWidthMm=0.4`, `rotationDeg=0` | — | 内置 6 形态或 PNG/SVG |
| | 线默认符号 | `color="#1677ff"`, `widthMm=0.6`, `dashArrayMm=[]`, `lineCap="round"`, `lineJoin="round"` | — | — |
| | 面默认符号 | `fillColor="#1677ff"`, `fillOpacity=0.35`, `strokeColor="#0958d9"`, `strokeWidthMm=0.5`, `dashArrayMm=[]` | — | — |
| | `label` | `enabled=false`, `fontSizePt=10.0`, `color="#1f2937"`, `haloColor="#ffffff"`, `haloWidthMm=0.5`, `offsetMm=[0, 0]`, `allowOverlap=false` | `fontSizePt: 4.0 ~ 144.0` | 默认关闭，开启后默认防重叠 |
| **整饰 `layout`** | `showTitle` | `true` | `boolean` | 有标题文本时绘制 |
| | `showLegend` | `true` | `boolean` | 位置默认 `"bottom-right"` |
| | `showScaleBar` | `true` | `boolean` | 位置默认 `"bottom-left"` |
| | `showNorthArrow` | `true` | `boolean` | 位置默认 `"top-right"` |
| | `showBorder` | `true` | `boolean` | 内外图廓线 |
| | `showGraticule` | `false` | `boolean` | 经纬网与坐标注记 |
| **引擎内部常量** | `bandHeightPx` | `512` | `256 ~ 1024`（仅内部调控） | 条带光栅化高度，保障峰值内存 `≤ 256 MB` |

### 4.2 边界条件与精确处理规则

1. **DPI 与像素上下界**：
   - `dpi` 允许 `[72, 1200]`；
   - 计算所得 `widthPx` 与 `heightPx` 必须满足 `100 <= widthPx <= 30,000` 且 `100 <= heightPx <= 30,000`，且总像素 `widthPx * heightPx <= 900,000,000`；
   - 有效地图绘图区（扣除 `marginPx` 后）宽高均须 `>= 32 px`，且 `2 * marginMm < min(widthMm, heightMm)`。
2. **坐标范围与 Web Mercator 极区夹逼**：
   - `EPSG:4326` 合法输入：`-180 <= minX < maxX <= 180`、`-90 <= minY < maxY <= 90`，不得含 `NaN` / `Infinity`；
   - 投影至 `EPSG:3857` 时，纬度统一夹逼到 `[-85.05112878, 85.05112878]`（`WEB_MERCATOR_MAX_LAT = 85.0511287798066`）。若用户输入范围越过 `±85.05112878°`，自动夹逼并在预估阶段返回风险告警；
   - **源矢量 CRS 缺失处理**：当本地矢量图层未携带任何投影/SRID 信息时，默认按 `EPSG:4326` 解析；若发现其实际坐标外接矩形超出 `[-180, 180] × [-90, 90]`，预估阶段发出告警提示「未定义坐标系且数值超出经纬度范围，可能导致位置偏移或不可见」。
3. **空内容、空几何与无效几何**：
   - 允许「仅底图无矢量」或「无底图仅矢量」；但若**底图未启用且没有任何 `visible=true` 的图层**，校验直接阻塞；
   - 图层无要素或与 `bbox` 无相交要素时，任务正常完成并在完成摘要中给出提示（跳过空图层的图例子项或保留图层标题标注「无落图要素」）；
   - 要素几何为 `NULL`、空 `GeometryCollection`、含 `NaN` 坐标、点数不足的线（`< 2` 点）或面环（`< 3` 点）时，安全跳过该几何并累加 `skippedGeometries` 计数，绝不 panic；自相交多边形按 `EvenOdd` 填充规则安全光栅化。
4. **自定义图标异常**：
   - `iconPath` 文件不存在或无法解码为 PNG/SVG 时，在启动校验阶段阻塞（若在运行时损坏则降级为 `defaultSymbol` 内置圆形点并记录警告）。
5. **高并发瓦片失败 / 404 / 超时占位策略**：
   - 遵循 `maxConcurrency` 信号量限流，对 HTTP 5xx / 429 / 网络超时按指数退避（`300ms`、`600ms`、`1200ms`...）最多重试 `retries` 次；对 HTTP 404/403/401 等明确客户端响应不无意义重试（429/5xx 才重试）；
   - 重试耗尽或解码失败的瓦片使用**透明空白占位**（不阻塞、不中断整体任务），同时记录 `failedTiles` 计数；若全部瓦片均失败，任务完成后明确提示用户排查网络、Token 或 URL 模板。
6. **输出路径、权限与磁盘空间**：
   - 输出路径不可为空、不可指向已有目录、文件名不可含系统非法字符（如 Windows `<>:"|?*`）；
   - 出图前校验父目录存在性（不存在则尝试创建或提示路径非法）及写权限；
   - 检查输出目录所在磁盘可用空间：若可用空间 `< max(estimatedDiskMaxBytes * 1.5, 100 MiB)`，发出明确警告（当可用空间 `< estimatedDiskMinBytes` 时直接阻塞启动）。
   - 若用户填写的扩展名与 `format` 不匹配（例如选 `geotiff` 但路径为 `.png`），前端自动修正扩展名或由校验报错提醒。
7. **取消与临时文件清理**：
   - 编码统一先写入临时文件 `<outputPath>.tmp.<jobId>`，全部条带与元数据结构写完刷盘后再原子替换至 `<outputPath>`；
   - 触发取消（`AtomicBool`）或运行异常退出时：立即终止未开始的瓦片请求和渲染循环，**100% 删除 `.tmp.<jobId>` 半成品文件及本次任务专属的临时 `geojsonFile`**（不删除持久化底图瓦片缓存 `cacheDir`）。

---

## 5. 错误提示规范（Error Messages & Warnings）

### 5.1 校验错误（阻塞出图，禁止点击「开始出图」）

| 错误码 | 触发场景 | 用户可读提示文案（中文） |
|---|---|---|
| `ERR_EMPTY_CONTENT` | 未启用底图且没有任何可见矢量图层 | 「请至少启用一个底图或勾选至少一个可见矢量图层后再出图。」 |
| `ERR_INVALID_EXTENT` | `minX >= maxX`、`minY >= maxY` 或存在非有限数值 / `centerScale` 参数无效 | 「出图范围无效：请确保西经小于东经、南纬小于北纬，且坐标/比例尺为有效数值。」 |
| `ERR_EXTENT_OUT_OF_RANGE` | `EPSG:4326` 经度超出 `[-180, 180]` 或纬度超出 `[-90, 90]` | 「经纬度范围超出有效值域（经度 [-180, 180]，纬度 [-90, 90]）。」 |
| `ERR_INVALID_PAGE_SIZE` | `widthMm` / `heightMm` / `marginMm` 非法或 `2 * marginMm >= min(widthMm, heightMm)` | 「物理尺寸或页边距无效：页边距的两倍必须小于纸张宽度与高度。」 |
| `ERR_INVALID_DPI` | `dpi < 72` 或 `dpi > 1200` | 「DPI 须在 72 ~ 1200 之间，请调整分辨率后重试。」 |
| `ERR_PIXEL_OUT_OF_BOUNDS` | 像素 `< 100`、`> 30,000`、总像素 `> 900,000,000`，或扣除页边距后有效区 `< 32 px` | 「输出画布尺寸超出允许范围（单边需在 100 ~ 30,000 px，有效绘图区不少于 32 px）。」 |
| `ERR_INVALID_BASEMAP_URL` | 启用底图但 URL 不以 `http(s)://` 开头或缺少 `{z}/{x}/{y}` | 「底图 URL 模板无效：必须以 http:// 或 https:// 开头，并包含 {z}、{x} 和 {y}。」 |
| `ERR_INVALID_FIXED_ZOOM` | `zoomMode = "fixed"` 但 `fixedZoom` 为空或超出 `0..=22` | 「已选择锁定瓦片层级，请填写 0 ~ 22 之间的有效层级 z。」 |
| `ERR_TILES_HARD_LIMIT` | 预计瓦片总数 `> 10,000` | 「预计需拉取 {tilesTotal} 张瓦片，已超出单次安全上限（10,000 张）。请缩小出图范围、降低 DPI 或手动锁定更低的缩放层级 z。」 |
| `ERR_OUTPUT_PATH_INVALID` | 输出路径为空、指向目录、含非法字符、无写入权限或扩展名与格式不匹配 | 「输出路径无效或无写入权限（{reason}），请重新选择可写目录与文件名。」 |
| `ERR_DISK_SPACE_CRITICAL` | 磁盘剩余空间低于最小估算体积 | 「目标磁盘剩余空间不足（可用 {availMb} MiB，预计至少需要 {needMb} MiB），无法启动出图。」 |
| `ERR_SOURCE_FILE_MISSING` | `localFile` / `geojsonFile` / 自定义 `iconPath` 文件不存在 | 「图层「{layerName}」引用的文件不存在：{path}，请重新选择或移除该图层。」 |
| `ERR_INLINE_THRESHOLD` | `inlineGeojson` 超出端内要素数或字节上限（正常应由前端自动转临时文件） | 「内联矢量数据超出安全限制，请转为临时 GeoJSON 文件后提交后台出图。」 |

### 5.2 风险告警（不阻塞，预估卡片展示，允许确认继续）

| 告警码 | 触发场景 | 用户可读提示文案（中文） |
|---|---|---|
| `WARN_LARGE_PIXELS_WEB` | Web 端单边 `> 15,000 px` 或总像素 `> 225,000,000` | 「当前输出规格为 {widthPx} × {heightPx} px，耗时与磁盘占用较高；建议确认磁盘空间充足后继续，或适当降低 DPI。」 |
| `WARN_LARGE_PIXELS_RUST` | Rust 端单边 `> 20,000 px` 或总像素 `> 400,000,000` | 「当前超大幅面规格为 {widthPx} × {heightPx} px，渲染耗时与磁盘占用较大，请确认磁盘空间充足后继续。」 |
| `WARN_TOO_MANY_TILES` | 预计瓦片总数 `2,501 ~ 10,000` | 「预计需下载 {tilesTotal} 张底图瓦片（层级 z={z}），耗时可能较长且存在被瓦片服务限流的风险，建议锁定更低层级或缩小范围。」 |
| `WARN_DISK_SPACE_TIGHT` | 磁盘可用空间介于 `[needMin, needMax * 1.5]` | 「目标磁盘可用空间较紧张（剩余 {availMb} MiB，预计输出约 {estMb} MiB），建议清理空间后再执行。」 |
| `WARN_LATITUDE_CLAMPED` | 范围纬度越过 `±85.05112878°` | 「Web Mercator 投影有效纬度范围为 [-85.0511°, 85.0511°]，超出极区部分将自动截断。」 |
| `WARN_ZOOM_CLAMPED` | 自动反算层级超出底图配置的 `[minZoom, maxZoom]` | 「理想印刷层级为 z={idealZ}，已按底图最大/最小层级限制调整为 z={actualZ}，放大后底图可能略显模糊。」 |
| `WARN_MISSING_SOURCE_CRS` | 图层未声明坐标系且坐标超出 `[-180, 180] × [-90, 90]` | 「图层「{layerName}」缺少坐标系定义且坐标数值较大，当前按 EPSG:4326 解析可能出现位置偏移。」 |
| `WARN_SQL_PREVIEW_TRUNCATED` | 从 SQL 空间预览进入且原查询已截断 | 「当前 SQL 结果仅预览了部分行；建议选择「导出完整 SQL 结果用于出图」以避免大图缺失要素。」 |
| `WARN_TIFF_BIGTIFF` | GeoTIFF 未压缩估算体积 `> 3.5 GiB` | 「GeoTIFF 输出体积较大，后台将自动启用 BigTIFF 与 LZW 分块压缩以确保文件可读。」 |

### 5.3 运行时提示与部分失败摘要

| 状态码 | 场景 | 用户可读提示文案（中文） |
|---|---|---|
| `RUNTIME_PARTIAL_TILES_FAILED` | 任务完成但 `failedTiles > 0`（`< tilesTotal`） | 「出图已完成，但有 {failedTiles}/{tilesTotal} 张底图瓦片加载失败（已自动使用空白占位）。」 |
| `RUNTIME_ALL_TILES_FAILED` | 任务完成且 `failedTiles == tilesTotal > 0` | 「出图已完成，但全部 {tilesTotal} 张底图瓦片均下载失败，请检查网络连接、瓦片 URL 模板或自定义 Header（Token/Referer）。」 |
| `RUNTIME_GEOMS_SKIPPED` | 存在无效/空几何被跳过 | 「图层「{layerName}」中共有 {count} 个空几何或无效几何已在渲染时安全跳过。」 |
| `RUNTIME_CANCELLED` | 用户主动取消 | 「出图任务已取消，未完成的临时文件已清理。」 |

---

## 6. 瓦片数 / 像素 / 内存 / 磁盘估算公式

所有预估均由后端 `map_print_estimate(spec)`（及 Rust 端同名函数）统一计算，确保双端估算数字完全一致。

### 6.1 像素与有效绘图区尺寸

1. **画布总像素**：
   $$\text{widthPx} = \text{round}\left(\frac{\text{widthMm}}{25.4} \times \text{dpi}\right), \quad \text{heightPx} = \text{round}\left(\frac{\text{heightMm}}{25.4} \times \text{dpi}\right)$$
2. **页边距与图框内有效地图像素**：
   $$\text{marginPx} = \text{round}\left(\frac{\text{marginMm}}{25.4} \times \text{dpi}\right)$$
   $$\text{titleReservePx} = \text{showTitle 且有标题} ? \text{round}\left(\frac{14.0}{25.4} \times \text{dpi}\right) : 0$$
   $$\text{mapWidthPx} = \max(1,\; \text{widthPx} - 2 \times \text{marginPx})$$
   $$\text{mapHeightPx} = \max(1,\; \text{heightPx} - 2 \times \text{marginPx} - \text{titleReservePx})$$
   （注：图廓紧贴有效地图区外缘；若开启顶部主/副标题栏，则在顶部页边距内侧预留 `titleReservePx`，使标题永不遮挡图面核心区。）

### 6.2 `EPSG:3857` 范围对齐与自动层级 `z` 反算

设 Web Mercator 半世界宽 $H = 20037508.342789244\text{ m}$，世界全宽 $W = 2H = 40075016.68557849\text{ m}$，标准瓦片尺寸 $T = 256\text{ px}$。

1. **范围投影与等比拟合（`fittedExtent`）**：
   - 将输入 `bbox` 夹逼纬度至 $[-85.05112878^\circ, 85.05112878^\circ]$ 后投影为 $[\text{minMx}, \text{minMy}, \text{maxMx}, \text{maxMy}]$；
   - 原始跨度 $\Delta X = \max(\text{maxMx} - \text{minMx}, 1.0)$，$\Delta Y = \max(\text{maxMy} - \text{minMy}, 1.0)$；
   - 取等比例分辨率（保证完整包含原始 `bbox` 且不变形）：
     $$\text{metersPerPx} = \max\left(\frac{\Delta X}{\text{mapWidthPx}},\; \frac{\Delta Y}{\text{mapHeightPx}}\right)$$
   - 以原始中心点 $(c_x, c_y)$ 为基准展开匹配画布纵横比的实际渲染范围：
     $$\text{fitHalfX} = \frac{\text{mapWidthPx} \times \text{metersPerPx}}{2}, \quad \text{fitHalfY} = \frac{\text{mapHeightPx} \times \text{metersPerPx}}{2}$$
     $$\text{fittedExtent} = [c_x - \text{fitHalfX},\; c_y - \text{fitHalfY},\; c_x + \text{fitHalfX},\; c_y + \text{fitHalfY}]$$
     （随后再对 `fittedExtent` 做 $[-H, H]$ 世界边界夹逼用于瓦片索引计算。）

2. **自动缩放层级 `z` 反算**：
   - 第 $z$ 级墨卡托分辨率为 $\text{res}(z) = \frac{W}{T \cdot 2^z}$。
   - 令 $\text{res}(z) \approx \text{metersPerPx}$，得到连续理想层级：
     $$z_{\text{ideal}} = \log_2\left(\frac{W}{T \cdot \text{metersPerPx}}\right)$$
   - 为避免高清打印因低层级放大导致文字/道路发虚，采用偏高清取整规则并夹逼到 `[minZoom, maxZoom]`：
     $$z_{\text{auto}} = \text{clamp}\left(\lceil z_{\text{ideal}} - 0.25 \rceil,\; \text{basemap.minZoom},\; \text{basemap.maxZoom}\right)$$
   - 示例验证：`1000mm × 1000mm @ 254 DPI`（`mapWidthPx ≈ 9,764 px`）覆盖约 `10 km` 城市区域时：$\text{metersPerPx} \approx 1.024\text{ m/px}$，$z_{\text{ideal}} \approx \log_2(40075016 / (256 \times 1.024)) \approx 17.22$，$z_{\text{auto}} = \lceil 16.97 \rceil = 17$（高清且瓦片数适中）。

### 6.3 瓦片总数估算

若启用底图且选定层级 $z$，令 $n = 2^z$，$\text{tileSpan} = W / n$，$\epsilon = 10^{-9} \cdot \text{tileSpan}$：

$$x_{\min} = \text{clamp}\left(\left\lfloor \frac{\text{fitMinMx} + H}{\text{tileSpan}} \right\rfloor,\; 0,\; n - 1\right), \quad x_{\max} = \text{clamp}\left(\left\lfloor \frac{\text{fitMaxMx} - \epsilon + H}{\text{tileSpan}} \right\rfloor,\; 0,\; n - 1\right)$$
$$y_{\min} = \text{clamp}\left(\left\lfloor \frac{H - \text{fitMaxMy}}{\text{tileSpan}} \right\rfloor,\; 0,\; n - 1\right), \quad y_{\max} = \text{clamp}\left(\left\lfloor \frac{H - \text{fitMinMy} - \epsilon}{\text{tileSpan}} \right\rfloor,\; 0,\; n - 1\right)$$
$$\text{tilesTotal} = (x_{\max} - x_{\min} + 1) \times (y_{\max} - y_{\min} + 1)$$

- **告警阈值**：$\text{tilesTotal} > 2,500$ 触发 `WARN_TOO_MANY_TILES`；
- **硬阻塞阈值**：$\text{tilesTotal} > 10,000$ 触发 `ERR_TILES_HARD_LIMIT`。

### 6.4 峰值内存估算公式（条带渲染 `≤ 256 MiB` 保障）

采用水平条带渲染（默认 $\text{bandHeightPx} = 512$），内存由 4 部分组成：

1. **条带像素缓冲**（主画布条带 RGBA8 + 单条带合成/缩放临时缓冲）：
   $$M_{\text{band}} = 2 \times \text{widthPx} \times \min(\text{bandHeightPx},\; \text{heightPx}) \times 4 \text{ Bytes}$$
   > 在 `10,000 × 10,000` 下：$2 \times 10000 \times 512 \times 4 = 40,960,000\text{ B} \approx 39.1\text{ MiB}$。
2. **瓦片解码滑动缓存**（仅保留当前条带与相邻 1 行所需的已解码 `256×256` RGBA 瓦片，上限封顶 `256` 张瓦片即 `64 MiB`）：
   $$M_{\text{tile}} = \min\left(256,\; \text{tilesX} \times 2 + \text{maxConcurrency}\right) \times (256 \times 256 \times 4) \text{ Bytes}$$
   > 当 $\text{tilesX} = 40$、并发 $6$ 时：$\min(256, 86) \times 262,144 \approx 21.5\text{ MiB}$（上限不超过 `64 MiB`）。
3. **矢量索引、字体与标注避让状态**：
   $$M_{\text{vec}} \approx \text{clamp}\left(24\text{ MiB} + \text{totalSourceBytes} \times 0.25,\; 24\text{ MiB},\; 80\text{ MiB}\right)$$
   （包含 `StrTree` 索引、当前渲染所需坐标、字体文件 mmap 与字形缓存、碰撞箱列表。）
4. **流式编码器缓冲**（PNG 行过滤缓冲 / JPEG 扫描线 / GDAL $512 \times 512$ 块缓冲）：
   $$M_{\text{enc}} \approx 24\text{ MiB}$$

**总峰值内存估算公式**：
$$\text{estimatedPeakMemoryMiB} = \left\lceil \frac{M_{\text{band}} + M_{\text{tile}} + M_{\text{vec}} + M_{\text{enc}}}{1024^2} \right\rceil$$

> **10k × 10k 典型场景校验**：$39.1 + 21.5 + 48.0 + 24.0 \approx 132.6\text{ MiB}$（即使在最坏 `tilesX` 触发 `64 MiB` 瓦片缓存上限时也为 $39.1 + 64 + 64 + 24 \approx 191\text{ MiB}$），稳定控制在 **`≤ 256 MiB`** 目标红线内。

### 6.5 预计输出文件体积估算公式

令 $\text{totalPx} = \text{widthPx} \times \text{heightPx}$：

| 输出格式 | 中心估算公式（Bytes） | 预估区间 `[min, max]` | `10,000 × 10,000` 参考区间 |
|---|---|---|---|
| **PNG** | $\text{totalPx} \times 4 \times 0.35$ | $[0.15,\; 0.60] \times (\text{totalPx} \times 4)$ | `60 MB ~ 240 MB` |
| **JPEG** | $\text{totalPx} \times 3 \times \left(0.04 + 0.16 \times \left(\frac{\text{jpegQuality}}{100}\right)^2\right)$ | $[0.5 \times \text{est},\; 1.6 \times \text{est}]$ | `25 MB ~ 80 MB`（Q90） |
| **GeoTIFF (LZW)** | $\text{totalPx} \times 4 \times 0.50$（`none` 为 `1.0`，`deflate` 为 `0.42`） | LZW/Deflate：$[0.30,\; 0.75] \times (\text{totalPx} \times 4)$ | `120 MB ~ 300 MB` |
| **PDF (1:1 物理尺寸)** | 同 JPEG 中心估算 $\times 1.1$（含页面对象与矢量整饰开销） | $[0.5 \times \text{est},\; 1.6 \times \text{est}]$ | `28 MB ~ 88 MB` |

---

## 7. 验收用例（Acceptance Test Cases）

### 7.1 核心功能与格式验收（`[shared]` + `[web+rust]`）

| 用例 ID | 测试场景 | 输入 / 前置条件 | 预期结果 |
|---|---|---|---|
| **TC-MP-01** | **10,000 × 10,000 超大图四格式压测** | 本地 Mock XYZ 瓦片服务（`z=15~17`）+ 3 个矢量图层（点+线+面，含中文名称），规格 `1000mm × 1000mm @ 254 DPI`，依次导出 `png`、`jpeg`、`geotiff`、`pdf` | 1. 4 个文件均成功生成，像素尺寸精确为 `10,000 × 10,000`；<br>2. 导出过程无崩溃、无 OOM，峰值 RSS 增量/渲染峰值控制在 `≤ 256 MiB`；<br>3. 文件可正常被系统看图/浏览器/QGIS/PDF 阅读器打开 |
| **TC-MP-02** | **GeoTIFF 空间坐标精度校验** | 同 TC-MP-01 导出的 `GeoTIFF`，与原始矢量图层在 QGIS 或 DB Studio 内叠加比对 | GeoTIFF 包含有效 `EPSG:3857` CRS 与 `GeoTransform`（且采用 `TILED=YES`、`LZW` 压缩），叠加原始点/线/面要素无可见像素偏移（误差 `< 1 px`） |
| **TC-MP-03** | **PDF 1:1 物理尺寸打印校验** | 规格 `1000mm × 1000mm @ 254 DPI` 与 `A3 (420mm × 297mm) @ 300 DPI` 分别导出 PDF | PDF 页面 MediaBox 精确等于目标物理尺寸（`1000mm × 1000mm` 即 `2834.65 × 2834.65 pt`；A3 横向 `1190.55 × 841.89 pt`），误差 `< 0.5 pt` |
| **TC-MP-04** | **物理尺寸 / DPI / 像素双向联动** | UI 切换预设 A4 → 1m×1m 墙图 → 修改 DPI `254 → 300` → 手动修改 `widthPx = 6000` | 改 mm/DPI 时像素按 `round(mm / 25.4 * dpi)` 同步更新；改像素时按默认固定 DPI 反算 mm（或锁定 mm 时反算 DPI），无循环抖动 |
| **TC-MP-05** | **中文标注、Halo 光晕与防重叠避让** | 点图层含密集相邻中文名称（如「北京朝阳公园南门」「朝阳公园西门」）与道路名，开启 `haloWidthMm = 0.5`、`allowOverlap = false` | 中文清晰锐利无乱码，白色 Halo 光晕与底图分离良好；严重重叠的相邻文字自动避让隐藏，开启 `allowOverlap = true` 后全部绘制 |
| **TC-MP-06** | **无系统中文字体环境兜底** | 在禁用/屏蔽系统字体目录（或无 CJK 字体的容器/测试开关）下运行中文标注导出 | 自动命中内置开源中文字体，所有汉字正常渲染，无 `□` 豆腐块且不报错 |
| **TC-MP-07** | **数据驱动样式（分类 & 分级）** | 图层 A 按 `category`（住宅/商业/公园）分类渲染；图层 B 按数值字段 `area_sqm` 分 5 级渐变渲染；开启 `showLegend = true` | 画布中不同类别/区间的要素颜色准确匹配规则；自动生成的图例完整列出各图层名称与分类/分级子项 |
| **TC-MP-08** | **自定义 PNG / SVG 点图标与旋转** | 点图层分别配置本地 `.png` 图标与 `.svg` 矢量图标，`sizeMm = 6.0`、`rotationDeg = 45`，`254 DPI` 出图 | 图标按 `6.0 / 25.4 * 254 = 60 px` 清晰绘制并正确旋转 45°，SVG 图标边缘光滑无放大锯齿 |
| **TC-MP-09** | **制图整饰要素全量校验** | 开启 `showTitle`（主+副标题）、`showLegend`、`showScaleBar`、`showNorthArrow`、`showBorder`、`showGraticule` | 全部 6 项整饰要素布局合理、不越界；比例尺数字与当前纬度实际地面距离吻合；经纬网标注与图廓坐标一致 |
| **TC-MP-10** | **模板保存与加载往返一致性** | 在配图面板配置完整多图层、样式、整饰并导出 `template.mapprint.json`；清空后重新加载该模板 | 所有参数（范围、尺寸/DPI、底图、图层顺序、样式规则、标注、整饰开关）100% 精确恢复；若模板内某本地文件不存在，提示重新定位而不崩溃 |

### 7.2 边界容错、取消清理与双端红线验收

| 用例 ID | 测试场景 | 输入 / 前置条件 | 预期结果 |
|---|---|---|---|
| **TC-MP-11** | **缺失瓦片 / 404 / 超时容错** | Mock XYZ 服务对 20% 瓦片返回 `404`、10% 瓦片延迟超过 `timeoutSec`、`retries = 1` | 超时瓦片按退避策略重试 1 次；最终失败瓦片使用透明空白占位，不阻塞其他瓦片；任务正常输出图像并返回 `failedTiles` 告警计数 |
| **TC-MP-12** | **边界校验阻塞与风险告警** | 分别输入：(1) 无底图且无可见图层；(2) DPI=50 或 2000；(3) 单边 35,000 px；(4) 无效输出路径；(5) `tilesTotal = 3,000`；(6) 纬度 `-89 ~ +89` | (1)~(4) 被校验阻塞并展示表 5.1 对应中文提示，无法启动出图；(5)~(6) 触发对应黄色告警，确认后可正常出图且极区被安全夹逼到 `±85.0511°` |
| **TC-MP-13** | **中途取消与临时文件清理** | 启动一个包含 `> 200` 张瓦片的 8k×8k 出图任务，在进度 20%~50% 时点击「取消出图」 | 任务在 `1 秒` 内响应取消并进入 `Cancelled` 状态；输出目录中无 `.tmp.<jobId>` 或残缺目标文件残留，本次任务生成的临时 `geojsonFile` 同步清理 |
| **TC-MP-14** | **Web 端禁 Canvas 大图渲染与大 SQL 绕过截断** | `[web]` 在 Web 版加载超过 `1,000` 行的 SQL 空间查询结果（如 `15,000` 个点），从空间结果预览点击「高清出图」并导出 `10,000 × 10,000` PNG | 1. 配图与出图期间 WebView 内存无飙升、主界面响应流畅，前端不创建超大 `<canvas>`/`<svg>`；<br>2. 选择「导出完整 SQL 结果用于出图」后，后端通过临时 `geojsonFile` 完整渲染全部 `15,000` 个点（不被前端 `1,000 行` 限制截断） |
| **TC-MP-15** | **双端一致性与构建红线回归** | 使用同一份 `PrintJobSpec` JSON 分别在 `web` 版与 `rust` 版导出 PNG；执行规划第 7.1 节全部构建/单测/兼容命令 | 1. 两端输出的图像分辨率、视口范围、图层叠放、符号大小与标注内容一致；<br>2. `cargo test -p map-export`、`cargo check`（`gis-core`/`gis-node`/`app-native`/`src-tauri`）、`pnpm typecheck/build/test/check:win2012` 全部通过；<br>3. `crates/Cargo.toml` 保持 `lto = false` 与 `strip = "none"` |
