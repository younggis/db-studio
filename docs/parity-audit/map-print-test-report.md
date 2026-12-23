# 「超大幅面高清地图配图与后台出图」QA 验收测试报告（复验通过版）

> **范围标注**：`[shared]` + `[web+rust]`  
> **复验日期**：2026-12-23  
> **测试基线**：`ORIGINAL_REQUEST.md`、`SPEC.md`、`large-format-map-print-requirements.md`（PRD v1.0 第 7 节 **TC-MP-01 ~ TC-MP-15**）、`large-format-map-print-design.md`  
> **总体结论**：**PASS（TC-MP-01 ~ TC-MP-14 全部通过；TC-MP-15 核心构建/单测/红线/Win2012 `gis-native` 门禁通过；先前阻塞缺陷 BUG-MP-01 / BUG-MP-02 / DOC-MP-04 均已修复并复验通过；另附 2 项基线/环境外部依赖说明）**

---

## 1. 验收用例汇总（TC-MP-01 ~ TC-MP-15）

| 用例 ID | 测试场景 | 所属范围 | 复验结论 | 关键证据与实测指标 |
|---|---|---|---|---|
| **TC-MP-01** | `10,000 × 10,000` 超大图四格式压测（PNG / JPEG / GeoTIFF / PDF） | `[shared]` | **PASS** | 四格式均成功生成精确 `10,000 × 10,000 px` 有效文件且峰值内存增量均远低于 `<= 256 MiB` 红线：<br>• **PNG**: `2,252,383 B`，耗时 `37.44s`，`ws_delta = 87 MiB`（IHDR `10000×10000`）<br>• **JPEG**: `3,993,534 B`，耗时 `40.62s`，`ws_delta = 47 MiB`（SOF `10000×10000`）<br>• **GeoTIFF**: `6,980,951 B`，耗时 `19.22s`，`ws_delta = 102 MiB`（GDAL `GTiff` `TILED=YES` + `LZW`）<br>• **PDF**: `4,011,298 B`，耗时 `40.40s`，`ws_delta = 46 MiB`（20 个条带 `/Im1..Im20`） |
| **TC-MP-02** | GeoTIFF 空间坐标精度校验（`EPSG:3857` CRS & `GeoTransform`） | `[shared]` | **PASS** | `BUG-MP-02` 修复后，**GDAL 主路径**与 **Rust 兜底路径**双通：`tiff::decoder::Decoder` 与 `gis_core::gdal_ffi::gdal_inspect_raster`（绑定 `apps/desktop/resources/gdal/bin`）均校验 `driver_short_name = "GTiff"`、`10,000 × 10,000`、`EPSG:3857`，`pixel_size` 与 `GeoTransform` 原点对齐 `fitted_extent_3857` 误差 `< 1 px`。 |
| **TC-MP-03** | PDF 1:1 物理尺寸打印校验 | `[shared]` | **PASS** | `1000mm × 1000mm @ 254 DPI` PDF `/MediaBox [0 0 2834.6457 2834.6457]`（精确 `1000 × 72 / 25.4`，误差 `< 0.001 pt`）且含 `/Im1`..`/Im20` + `/DCTDecode`；`A3 (420mm × 297mm) @ 300 DPI` PDF `/MediaBox [0 0 1190.5512 841.8898]` 精确匹配。 |
| **TC-MP-04** | 物理尺寸 / DPI / 像素双向联动 | `[web+rust]` | **PASS** | `app-native::print_layout::tests::bidirectional_mm_px_dpi_linkage_matches_prd_formula` 与 `apps/desktop/src/map-print.test.ts` 验证 `1000mm @ 254 DPI = 10,000 px`、`300 DPI -> 11,811 px`、默认固定 DPI 反算 mm、锁定物理尺寸反算 DPI 全部精确一致。 |
| **TC-MP-05** | 中文标注、Halo 光晕与防重叠避让 | `[shared]` | **PASS** | `tc_mp_05_06_embedded_cjk_font_halo_and_decluttering` 与单元测试通过：重叠中文地名（「北京朝阳公园南门」「朝阳公园西门」）在 `allowOverlap=false` 时安全避让（`placed=1`），开启 `allowOverlap=true` 时全部绘制（`placed=2` 且深色文字像素显著增加）。 |
| **TC-MP-06** | 无系统中文字体环境兜底 | `[shared]` | **PASS** | `PrintFontPolicy::EmbeddedOnly` 下不访问系统字体目录，惰性解压内置 `NotoSansSC-Fallback.ttf.zlib` 成功渲染「长安街」「北京朝阳公园南门」等汉字，输出非空白。 |
| **TC-MP-07** | 数据驱动样式（分类 & 分级） | `[shared]` | **PASS** | `inspect_layer_fields` 正确识别字符串/数值字段；`classify_layer_rules` 正确生成 `categorized`（3 类别）与 `graduated`（`equalInterval` / `quantile`，末段 `inclusiveMax=true`）；`app-native` 规则生成校验同步通过。 |
| **TC-MP-08** | 自定义 PNG / SVG 点图标与旋转 | `[shared]` | **PASS** | 构造 32×32 PNG 与 64×64 SVG 夹具，`sizeMm=6.0`、`rotationDeg=45.0` @ 254 DPI 渲染成功且无降级警告（`res.warnings.is_empty()`）。 |
| **TC-MP-09** | 制图整饰要素全量校验（6 项） | `[shared]` | **PASS** | 全开 `showTitle`（主+副标题）、`showLegend`、`showScaleBar`、`showNorthArrow`、`showBorder`、`showGraticule`，输出 `1600 × 1200` 图像，标题区、图例卡片区与图廓均有效渲染。 |
| **TC-MP-10** | 模板保存与加载往返一致性 | `[web+rust]` | **PASS** | Rust `serde_json` 往返与 `estimate_print_job` 一致；Web `parseLoadedTemplateJson` 与 `findMissingAssetsFromEstimate` 精确恢复配置并高亮缺失文件/图标；`app-native` 空标题不自动填充「专题地图」且缺失路径不崩溃。 |
| **TC-MP-11** | 缺失瓦片 / 404 / 超时容错 | `[shared]` | **PASS** | 本地 Mock XYZ 按 20% 返回 `404`、10% 延迟 `3.5s`（超过 `timeoutSec=3`）且 `retries=1`：任务未中断正常导出图像，`tiles_total >= 12` 且 `failed_tiles > 0`。 |
| **TC-MP-12** | 边界校验阻塞与风险告警 | `[shared]` | **PASS** | 覆盖全部阻塞码（`ERR_EMPTY_CONTENT`、`ERR_INVALID_DPI`、`ERR_PIXEL_OUT_OF_BOUNDS`、`ERR_INVALID_EXTENT`、`ERR_EXTENT_OUT_OF_RANGE`、`ERR_INVALID_PAGE_SIZE`、`ERR_INVALID_BASEMAP_URL`、`ERR_INVALID_FIXED_ZOOM`、`ERR_INVALID_COLOR`、`ERR_OUTPUT_PATH_INVALID`、`ERR_SOURCE_FILE_MISSING`、`ERR_INLINE_THRESHOLD`、`ERR_TILES_HARD_LIMIT`）及软告警（`WARN_LARGE_PIXELS_WEB`、`WARN_TOO_MANY_TILES`、`WARN_LATITUDE_CLAMPED`、`±85.0511°` 夹逼）。 |
| **TC-MP-13** | 中途取消与临时文件清理 | `[shared]` | **PASS** | 8k×8k + 慢速 Mock XYZ（>200 瓦片）中途置位 `AtomicBool`：在 `< 1s` 内返回 `Err(MapExportError::Cancelled)`，目标文件、`.tmp.<jobId>` 及 `cleanup_temp_geojson_files` 均 100% 清理。 |
| **TC-MP-14** | Web 端禁 Canvas 大图渲染与大 SQL 绕过截断 | `[web]` | **PASS** | `apps/desktop/src/map-print.test.ts`（6/6）验证 `MapPrintModal.tsx` 不含 `<canvas>`/`createElement("canvas")`，固定使用 `520 × 360` 轻量 SVG 取景器且样本上限 `<= 200`；`WEB_INLINE_MAX_FEATURES=2000`、`WEB_INLINE_MAX_BYTES=4 MiB`；3 大入口与 Sidecar `database:query:export-geojson-temp` 已完整接入。 |
| **TC-MP-15** | 双端一致性、对抗探测与构建红线回归 | `[web+rust]` | **PASS**（附基线/环境备注） | 1. `map-export` 21/21 全过（12 单测 + 5 `adversarial_probes` + 4 `map_print_acceptance`）；`gis-core` 43/43 全过（含 `gdal_proj_live`）；`app-native print_layout::tests` 6/6 全过；双端 `cargo check` 全过；`pnpm typecheck` / `build`（11/11）全过；`apps/desktop`（108/108）全过。<br>2. `crates/Cargo.toml`（`lto = false`、`strip = "none"`）与 `src-tauri/Cargo.toml`（`lto = false`）红线完好；`docs/parity-audit/feature-inventory.md` 已登记 `L16`；`packages/gis/native/gis-native.win32-x64.node` 通过 `check:win2012`（OK）。<br>3. 外部环境/基线备注见第 3 节。 |

---

## 2. 此前发现缺陷的修复复验记录

| 缺陷编号 | 问题简述 | 修复措施与复验结果 | 状态 |
|---|---|---|---|
| **BUG-MP-01** | `font.rs` `get_or_init_system_db()` 全量读取 `C:\Windows\Fonts\`（592 MiB），且 `icon.rs` 加载任意 SVG 无条件触发导致 `10k` 首轮 PNG 内存增量 `687 MiB` | `font.rs` 改用 `load_font_file` 惰性索引，`icon.rs` 纯图形 SVG 跳过系统字体库；复验 `10k` 四格式 `ws_delta` 降至 `87 / 47 / 102 / 46 MiB`（全部 `<= 256 MiB`） | **已修复并验证** |
| **BUG-MP-02** | `crates/gis-core/src/gdal_ffi.rs` 绑定错误符号 `OSRImportFromUserInput`，导致 `gdal312.dll` 整体不可用 | 修正为 `OSRSetFromUserInput`；复验 `cargo test -p gis-core`（含 `gdal_proj_live`）43/43 通过，且 `10k GeoTIFF` 走通 GDAL `GTiff` 主路径与 `gdal_inspect_raster` 校验 | **已修复并验证** |
| **DOC-MP-04** | `docs/parity-audit/feature-inventory.md` 尚缺少新功能登记 | 已由 Coordinator 补齐 `L16` 双端功能条目（`[shared]` + `[web+rust]`） | **已修复并验证** |
| **警告清理** | `crates/map-export/Cargo.toml` 存在 `unused dependency uuid` 编译警告 | 已移除/清理，当前 `cargo test -p map-export` 零警告 | **已修复并验证** |

---

## 3. 外部环境与仓库基线说明（非本次功能引入）

1. **`@db-studio/database` Docker 外部依赖**：全仓 `pnpm run test` 在 `packages/database/src/multi-engine.test.ts` 因本机未启动本地 ClickHouse / Elasticsearch / Trino Docker 容器（`connect ECONNREFUSED 127.0.0.1:28123`）失败 3/118 用例；非 Docker 依赖单测均全过（`packages/shared` 94/94、`packages/gis` 218/218、`packages/ai` 46/46、`packages/gis-agent` 26/26、`apps/desktop` 108/108）。
2. **`src-tauri` 基线 `ProcessPrng` 说明**：`crates/gis-core` 与 `crates/gis-node`（`packages/gis/native/gis-native.win32-x64.node`）已通过 `pnpm run check:win2012`（subsystem `6.0`，无 Win10+ 导入）；而 `src-tauri` 桌面外壳二进制 `db-studio-desktop.exe`（含原仓库 10:44 基线 release 产物）因基线依赖 `tauri 2.13.0` (`getrandom 0.3.4`) 与 `uuid 1.29.3`/`rand 0.10.5`/`quinn-proto` (`getrandom 0.4.3`) 引入 `bcryptprimitives.dll!ProcessPrng`，属于上游 Tauri 依赖基线现状，并非本次 `map-export` 引入（`map-export` 编译进 `gis-node` / `crates` 均兼容）。

---

## 4. 新增自动化测试资产

1. `crates/map-export/tests/map_print_acceptance.rs`：4 组端到端 QA 验收测试（`10k×10k` 四格式压测与内存测量、GDAL + Rust 兜底 GeoTIFF 校验、PDF 1:1 MediaBox、EmbeddedOnly 中文字体与避让、PNG/SVG 旋转图标、分类/分级规则、6 项整饰、模板往返、404/超时容错、边界校验、`<1s` 取消清理；测试完成后自动清理临时输出目录，仓库无大文件残留）。
2. `crates/map-export/tests/adversarial_probes.rs`：5 组对抗探针测试（512px 条带接缝连续性、多 CRS 差分精度、畸形几何/非 16 倍数尺寸/Alpha 反预乘/损坏图标降级、异常路径安全清理、并发多任务隔离与选择性取消）。
3. `apps/desktop/src/map-print.test.ts`：6 个 Web 端单测与 `MapPrintModal.tsx` 禁大图 `<canvas>`/`<svg>` 静态红线断言。
