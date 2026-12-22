# 矢量数据导入编码守卫与可逆乱码自动修复 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 Web 与 Rust 两版中统一实现矢量导入的源编码自动判定、可逆乱码自动静默修复（临时副本，仅记录告警）与不可逆损坏阻塞确认。

**Architecture:** 在共享层新增纯文本乱码分析/修复核心（TS `packages/gis/src/mojibake.ts`，Rust `crates/gis-core/src/encoding.rs`）并用同一份 JSON 语料测试；编码准备层依据内容校验改选源编码，并对文本格式/DBF/TAB 生成修复后的临时副本，通过 `acceptGarbledText` 控制阻塞确认。Web、CLI、桌面 UI、TS Agent 复用 `@db-studio/gis`；原生 Rust 版与 Rust Agent 复用 `gis-core::encoding`。

**Tech Stack:** TypeScript 7 / Node 22 / Vitest / pnpm workspace；Rust 1.82 / serde / encoding_rs（`crates/gis-core`）；GDAL/OGR CLI 与随包 native addon；egui `crates/app-native`。

**Spec:** `docs/superpowers/specs/2026-12-22-vector-encoding-auto-repair-design.md`

## Global Constraints

- 源文件永不修改；所有修复只写入临时目录副本，清理后不残留。
- 高置信度可逆乱码自动修复并记录告警；不确定不猜；不可逆（`U+FFFD`、`锟斤拷`、`ï¿½`）默认阻塞，只有 `acceptGarbledText=true` 显式确认后才按原样继续并保留告警。
- 显式 `sourceEncoding` 只覆盖原始字节解码，不关闭可逆修复，不绕过阻塞确认。
- 预览、导入、转换无会话状态，每次从原文件确定性重新准备；文本/DBF/TAB 全量扫描。
- 多图层按目标图层作用域判断；不可重写容器（GPKG/FileGDB/Parquet 等）可逆乱码仅告警通过，不可逆按未确认阻塞。
- 双端行为一致：TS 与 Rust 共享 `tests/fixtures/encoding/mojibake-cases.json`。
- 不改变几何、CRS、字段类型和业务语义；禁止截断修复文本；`crates/Cargo.toml` 不得设置 `lto = true`，保持 `strip = "none"`。

## Review Focus

- 正常文本（繁体中文、日文、韩文、emoji、人名地名、合法生僻字）不得被误判修复 → Task 1/2 负例语料测试。
- CSV/GeoJSON 中含引号、换行、转义或结构字段不得因文本修复损坏 → Task 4 结构保持测试。
- `U+FFFD`/`锟斤拷` 出现在抽样窗口之后仍必须被全量扫描发现并阻塞 → Task 4/6 全量扫描测试。
- 多图层数据集中选中干净图层时不得因同文件另一损坏图层阻塞；选中损坏图层必须阻塞 → Task 6 测试。
- 显式 `sourceEncoding` + 不可逆损坏、以及非交互 CLI/Agent 必须给出可操作的结构化阻塞错误，不能静默导入 → Task 6/7/9 测试。

---

### Task 1: 共享乱码语料与 TS 乱码分析核心

**Files:**
- Create: `tests/fixtures/encoding/mojibake-cases.json`
- Create: `packages/gis/src/mojibake.ts`
- Create: `packages/gis/src/mojibake.test.ts`
- Modify: `packages/gis/src/encoding.ts`（re-export 核心类型/函数）

**Interfaces:**
- Consumes: 无（纯文本算法）
- Produces:
  - `type MojibakeStatus = "clean" | "repaired" | "uncertain" | "irrecoverable"`
  - `interface MojibakeFinding { status: MojibakeStatus; kind?: string; repairedText?: string; confidence: number; reason?: string }`
  - `interface MojibakeRepairSample { field?: string; before: string; after: string }`
  - `interface EncodingRepairSummary { applied: boolean; kind?: string; layers?: string[]; fields: string[]; count: number; confidence?: number; samples: MojibakeRepairSample[] }`
  - `interface EncodingIssue { code: "garbled-text-blocked"; layer?: string; status: "uncertain" | "irrecoverable"; fields: string[]; samples: Array<{ field?: string; before: string }>; message: string }`
  - `class GisEncodingBlockedError extends Error { readonly code = "garbled-text-blocked"; constructor(readonly issue: EncodingIssue) }`
  - `analyzeTextMojibake(text: string): MojibakeFinding`
  - `planEncodingRepair(samples: Array<{ field?: string; value: string }>, layer?: string): { repair?: EncodingRepairSummary; issue?: EncodingIssue }`

- [ ] **Step 1: 写共享语料与失败测试**

`tests/fixtures/encoding/mojibake-cases.json` 至少包含以下 cases（`input` 为 JSON 字符串，`status`/`expected`/可选 `kind`）：
- `鍚堝苟杈撳嚭` → `repaired` → `合并输出`
- `å¹¶è¾“å‡º`（"合并输出"的 UTF-8 字节按 CP1252 解读） → `repaired` → `合并输出`
- `ºÏ²¢Êä³ö`（"合并输出"的 GBK 字节按 Latin-1 解读） → `repaired` → `合并输出`
- `沪聂线`、`否`、`甘孜藏族自治州`、`合并输出`、`面积`、`臺北市`、`東京都`、`서울`、`Hello 世界`、`😀道路` → `clean`
- `������`、`锟斤拷`、`ï¿½` → `irrecoverable`
- 空串与纯 ASCII `G318` → `clean`

`packages/gis/src/mojibake.test.ts` 读取语料，断言 `analyzeTextMojibake(c.input)` 的 `status` 与 `repairedText`；另加测试断言 `planEncodingRepair` 对混合数组只汇总修复/问题样本且不修改输入。

- [ ] **Step 2: 运行测试确认失败**

Run: `pnpm --filter @db-studio/gis exec vitest run src/mojibake.test.ts`
Expected: FAIL（`mojibake.ts` 不存在 / `analyzeTextMojibake` 未定义）

- [ ] **Step 3: 实现 `packages/gis/src/mojibake.ts`**

实现候选编码对 `{UTF-8, CP936/GBK, GB18030, CP950, CP932, CP949, CP1252/ISO-8859-1}` 的严格重编码→严格重解码搜索（最多两轮），复用/扩展 `decodedTextScore` 风格的中文常用字打分；仅当当前文本有乱码信号且修复后分数显著提升且领先次优候选时返回 `repaired`，否则 `clean`/`uncertain`；检测 `U+FFFD` 连续、`锟斤拷`、`ï¿½` 返回 `irrecoverable`。`planEncodingRepair` 按值调用 `analyzeTextMojibake` 汇总 `EncodingRepairSummary`；存在 `uncertain`/`irrecoverable` 值超过阈值时返回 `EncodingIssue`。在 `encoding.ts` 中 `export * from "./mojibake.js"`。

- [ ] **Step 4: 运行测试验证通过**

Run: `pnpm --filter @db-studio/gis exec vitest run src/mojibake.test.ts`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add tests/fixtures/encoding/mojibake-cases.json packages/gis/src/mojibake.ts packages/gis/src/mojibake.test.ts packages/gis/src/encoding.ts
git commit -m "feat(web): add shared mojibake fixtures and TS text repair core"
```

---

### Task 2: Rust 乱码核心与共享语料对齐

**Files:**
- Modify: `crates/gis-core/Cargo.toml`（添加 `encoding_rs = "0.8"`）
- Modify: `crates/gis-core/src/encoding.rs`
- Test: `crates/gis-core/src/encoding.rs` `#[cfg(test)] mod tests`

**Interfaces:**
- Consumes: `tests/fixtures/encoding/mojibake-cases.json`
- Produces（serde `camelCase`，与 TS 字段同名）：
  - `pub enum MojibakeStatus { Clean, Repaired, Uncertain, Irrecoverable }`（serde rename lowercase）
  - `pub struct MojibakeFinding { pub status: MojibakeStatus, pub kind: Option<String>, pub repaired_text: Option<String>, pub confidence: f64, pub reason: Option<String> }`
  - `pub struct EncodingRepairSummary { pub applied: bool, pub kind: Option<String>, pub layers: Option<Vec<String>>, pub fields: Vec<String>, pub count: usize, pub confidence: Option<f64>, pub samples: Vec<MojibakeRepairSample> }`
  - `pub struct EncodingIssue { pub code: String, pub layer: Option<String>, pub status: String, pub fields: Vec<String>, pub samples: Vec<...>, pub message: String }`
  - `pub fn analyze_text_mojibake(text: &str) -> MojibakeFinding`
  - `pub fn plan_encoding_repair(samples: &[(String, String)], layer: Option<&str>) -> (Option<EncodingRepairSummary>, Option<EncodingIssue>)`

- [ ] **Step 1: 写 Rust 失败测试**

在 `encoding.rs` tests 中用 `include_str!("../../../tests/fixtures/encoding/mojibake-cases.json")` 读取共享语料，逐一断言 `analyze_text_mojibake` 结果与 TS 期望一致，并补充混合样本 `plan_encoding_repair` 用例。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test --manifest-path crates/Cargo.toml -p gis-core encoding::`
Expected: FAIL（未定义类型/函数或语料断言失败）

- [ ] **Step 3: 实现 Rust 核心**

用 `encoding_rs` 做严格编码/解码（`encode` 返回 `Cow` 需处理不可编码字符；`decode_without_bom_handling_and_without_replacement` 返回 `None` 表示非法字节），实现与 TS 等价的评分、候选搜索、不可逆标记检测与 `plan_encoding_repair`；添加 `#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]` 方便 JSON 序列化。

- [ ] **Step 4: 运行 Rust 与 TS 测试验证通过**

Run: `cargo test --manifest-path crates/Cargo.toml -p gis-core encoding::`
Expected: PASS（全部共享语料用例通过）
Run: `pnpm --filter @db-studio/gis exec vitest run src/mojibake.test.ts`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add crates/gis-core/Cargo.toml crates/Cargo.lock crates/gis-core/src/encoding.rs
git commit -m "feat(rust): add shared mojibake analysis core in gis-core"
```

---

### Task 3: Web 源编码判定加固（元数据与内容冲突自动改选）

**Files:**
- Modify: `packages/gis/src/encoding.ts`
- Modify: `packages/gis/src/encoding.test.ts`

**Interfaces:**
- Consumes: `analyzeTextMojibake`（Task 1）
- Produces: `detectGisEncoding(filePath: string, userOverride?: string): Promise<EncodingDetectionResult>`（签名不变；结果新增可选 `repair?: EncodingRepairSummary`、`issue?: EncodingIssue`）

- [ ] **Step 1: 写失败测试**

在 `encoding.test.ts` 添加：
- Shapefile `.cpg=UTF-8` 但 DBF 实际为 GBK 字节（`B1B1BEA9CAD0C2B7`）：期望自动改选 `CP936`，`source !== "metadata"`，`warnings` 包含声明与内容冲突及自动改选说明；显式 `detectGisEncoding(shp, "UTF-8")` 保持用户覆盖并告警。
- DBF LDID=0x57(Latin-1) 但内容为 GBK 中文：自动改选 `CP936` + 告警。
- TAB 声明 `WindowsSimpChinese` 但 `.dat` 实际为合法 UTF-8 中文：自动改选 `UTF-8` + 告警。
- CSV 无 BOM 且小样本为明确 GBK 中文：高置信度自动选择并告警（同步更新既有 `tests/integration/gis-encoding-smoke.mjs` 中旧的“必须 unknown”断言，或保底阈值测试，按新规格：高置信度自动判定）。
- 正常 UTF-8 与正常 GBK 文件不误选；显式 `sourceEncoding` 始终优先。

- [ ] **Step 2: 运行测试确认失败**

Run: `pnpm --filter @db-studio/gis exec vitest run src/encoding.test.ts`
Expected: FAIL（仍返回 declared/unknown 冲突结果）

- [ ] **Step 3: 实现内容校验与候选改选**

在 `detectGisEncoding` / `detectDeclaredOrHeuristicEncoding` 中对 `.cpg`、LDID、TAB/MIF charset、BOM 声明做严格解码与 `analyzeTextMojibake` 验证；失败或呈乱码信号时用现有样本打分（`decodedTextScore`/`chardet`）在候选集合中找出显著更优编码并采用为 `heuristic`（或等价明确来源），写入包含原声明与实际编码的 warning；无法可靠判定则保留 `unknown` + manual 提示。避免任何 `fatal:false` 解码产生 `U+FFFD` 的静默路径。

- [ ] **Step 4: 运行测试验证通过**

Run: `pnpm --filter @db-studio/gis exec vitest run src/encoding.test.ts`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add packages/gis/src/encoding.ts packages/gis/src/encoding.test.ts tests/integration/gis-encoding-smoke.mjs
git commit -m "fix(web): validate declared GIS encodings against content"
```

---

### Task 4: Web 文本格式修复暂存（CSV/GeoJSON/JSON/KML/GML/DXF/MIF）

**Files:**
- Create: `packages/gis/src/encoding-staging.ts`
- Modify: `packages/gis/src/encoding.ts`
- Modify: `packages/gis/src/encoding.test.ts`

**Interfaces:**
- Consumes: `analyzeTextMojibake`、`planEncodingRepair`（Task 1）
- Produces:
  - `interface PrepareGisInputOptions { layers?: string[]; acceptGarbledText?: boolean; reportOnly?: boolean }`
  - `prepareGisInput(filePath, encoding, baseEnvironment, zipFilenameEncoding?, replaceIncompleteUtf8Tails?, options?: PrepareGisInputOptions): Promise<PreparedGisInput>`
  - `PreparedGisInput` 新增 `repair?: EncodingRepairSummary; encodingIssue?: EncodingIssue`
  - 阻塞语义：`encodingIssue && !options.acceptGarbledText && !options.reportOnly` 时抛出 `GisEncodingBlockedError`；`reportOnly: true` 返回 `encodingIssue` 不抛错；`acceptGarbledText: true` 跳过阻塞并保留原值/告警。

- [ ] **Step 1: 写失败测试**

在 `encoding.test.ts` 中添加：
- UTF-8 CSV（含带引号字段、多行字段）中 `name` 为 `鍚堝苟杈撳嚭` → `prepareGisInput` 返回临时副本读到 `合并输出`；原文件字节不变；`warnings` 含修复说明；`repair` 含字段名/计数/样例。
- UTF-8 GeoJSON 属性值/属性名含 mojibake → 修复后属性名与值正确，`geometry`/`type`/`coordinates` 结构未被改变；非法 JSON 结构保持报错。
- CSV 含不可逆 `锟斤拷` / `ï¿½`：默认抛 `GisEncodingBlockedError`（`issue.code === "garbled-text-blocked"`，含字段与样例）；`reportOnly: true` 返回 `encodingIssue` 不抛；`acceptGarbledText: true` 不抛且临时副本保留原值 + 告警。
- 损坏值位于大文件抽样窗口之后（构造超过样本上限的文件）仍抛出/报告阻塞（全量扫描）。
- 正常文本修复 family 仅应用于乱码值，同一字段中的正常中文与 ASCII 值保持不变。

- [ ] **Step 2: 运行测试确认失败**

Run: `pnpm --filter @db-studio/gis exec vitest run src/encoding.test.ts`
Expected: FAIL（`PrepareGisInputOptions`/`GisEncodingBlockedError` 未定义，无修复）

- [ ] **Step 3: 实现文本暂存与选项**

在 `encoding-staging.ts` 实现：
- 文本格式按选定编码严格解码为文本（失败则按 Task 3 候选/报错规则处理），CSV 用 RFC4180 状态机逐单元格修复，JSON/GeoJSON 递归修复字符串值与对象键但跳过 GeoJSON 结构键与坐标；写 UTF-8 临时文件并保留 `PreparedGisInput.cleanup`。
- 全量遍历所有文本值调用 `analyzeTextMojibake`（逐值门槛），汇总 `repair` 与 `encodingIssue`（多图层无 layer 时汇总）。
- 扩展 `prepareGisInput` 签名与返回值，接入文本格式分支并统一阻塞判断；所有告警写入 `warnings`。
- 原有 `prepareGisInput` 调用向后兼容（第 6 个参数可选）。

- [ ] **Step 4: 运行测试验证通过**

Run: `pnpm --filter @db-studio/gis exec vitest run src/encoding.test.ts`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add packages/gis/src/encoding-staging.ts packages/gis/src/encoding.ts packages/gis/src/encoding.test.ts
git commit -m "feat(web): stage repaired UTF-8 copies for text vector formats"
```

---

### Task 5: Web DBF/Shapefile 与 MapInfo TAB 修复暂存及 charset 正确性

**Files:**
- Create: `packages/gis/src/encoding-dbf.ts`
- Create: `packages/gis/src/encoding-tab.ts`
- Modify: `packages/gis/src/encoding.ts`
- Modify: `packages/gis/src/encoding.test.ts`

**Interfaces:**
- Consumes: `analyzeTextMojibake`、`PrepareGisInputOptions`（Task 1/4）
- Produces:
  - DBF 暂存：`stageRepairedShapefile(filePath, outputDirectory, encoding): Promise<{ path, warnings, repair?, issue? }>`（内部模块，由 `prepareGisInput` 调用；dbf 重写字符字段为修复值，必要时扩展字段长度并更新 DBF 头/记录长度，``.cpg` 写实际编码；`.shp/.shx/.prj` 复制；不能无损重写时返回 `encodingIssue`/告警回退）
  - TAB 暂存：`stageRepairedMapInfoTab(filePath, outputDirectory, encoding): Promise<{ path, warnings, repair?, issue? }>`（重写 `.dat` 字符字段与 `.tab` 字段名；`.tab` charset 必须与字节一致：GBK → `WindowsSimpChinese`，UTF-8 → `UTF-8`/`!version 1520`；`.map/.id` 复制；无法无损重写时返回 issue/告警回退）

- [ ] **Step 1: 写失败测试**

在 `encoding.test.ts` 添加：
- DBF `.cpg=UTF-8` 且一行值为 UTF-8 编码的 `鍚堝苟杈撳嚭` → `prepareGisInput` 暂存副本字段值修复为 `合并输出`；源文件字节未变；修复后文本超原宽度时字段被扩展且记录可被重新解析；`repair` 计数正确。
- DBF 含不可逆 `锟斤拷` → 默认 `GisEncodingBlockedError`；`reportOnly`/`acceptGarbledText` 按契约。
- 使用 MapInfo TAB 样例（GBK bytes、`Neutral` 声明）：暂存副本 `.tab` 写出 `WindowsSimpChinese` 且 GDAL 可读字段中文；含 mojibake 字符字段的 TAB 暂存副本修复后可读；`.map/.id` 字节一致。
- TAB 修复文本不可 GBK 编码时按无损规则处理（UTF-8 或回退 issue），不截断。
- 导出/准备出的 `.tab` 不再出现 `Neutral` 搭配 UTF-8/GBK 字节的错配。

- [ ] **Step 2: 运行测试确认失败**

Run: `pnpm --filter @db-studio/gis exec vitest run src/encoding.test.ts`
Expected: FAIL（DBF/TAB 暂存未实现或仍为旧行为）

- [ ] **Step 3: 实现 DBF 与 TAB 暂存**

按上述接口实现 DBF/TAB 解析与无损重写，接入 `prepareGisInput` 的 `.shp/.tab` 分支（保留现有 `replaceIncompleteUtf8Tails` 与字段名修复逻辑）；所有临时副本通过 `cleanup` 删除；告警/repair/issue 与文本格式一致；确保文本修复逐值门槛、混合字段不整字段盲改。

- [ ] **Step 4: 运行单元测试与真实 GDAL 冒烟验证**

Run: `pnpm --filter @db-studio/gis exec vitest run src/encoding.test.ts`
Expected: PASS
Run: `pnpm --filter @db-studio/gis build && node tests/integration/gis-encoding-smoke.mjs`（需 PATH 含 QGIS/GDAL 的 ogr2ogr/ogrinfo；设置 `DBSTUDIO_GDAL_BIN` 或 `PATH="C:\Program Files\QGIS 3.44.8\bin;$env:PATH"`）
Expected: smoke test PASS，源文件未修改，输出中文正确。

- [ ] **Step 5: 提交**

```bash
git add packages/gis/src/encoding-dbf.ts packages/gis/src/encoding-tab.ts packages/gis/src/encoding.ts packages/gis/src/encoding.test.ts
git commit -m "feat(web): repair staged DBF and MapInfo TAB copies with valid charsets"
```

---

### Task 6: GdalService 接入阻塞语义、图层作用域与不可重写容器

**Files:**
- Modify: `packages/gis/src/index.ts`
- Modify: `packages/gis/src/index.test.ts`
- Modify: `tests/integration/gis-encoding-smoke.mjs`

**Interfaces:**
- Consumes: Task 1/4/5 的 `EncodingIssue`、`GisEncodingBlockedError`、`prepareGisInput(..., options)`
- Produces:
  - `GisInputOptions` 新增 `acceptGarbledText?: boolean`
  - `GisAttributePreview` 新增 `encodingIssue?: EncodingIssue`
  - `GisConversionOptions` / `importToPostgres` / `importToSqlite` 选项透传 `acceptGarbledText`
  - `GdalService` 导出 `GisEncodingBlockedError` / `EncodingIssue` 类型（从 `encoding.ts` 导出）

- [ ] **Step 1: 写失败测试（含 Review Focus 场景）**

在 `index.test.ts` 与集成 smoke 中：
- `previewAttributes` 对可逆 mojibake CSV 返回修复后的 rows，`requiresUserChoice === false`，`warnings` 含修复说明，`encoding.repair.applied === true`。
- 对不可逆文件（CSV/TAB/DBF）：`previewAttributes` 返回 `requiresUserChoice === true` + `encodingIssue`；`convert`/`importToPostgres`/`importToSqlite` 默认抛 `GisEncodingBlockedError`；传 `acceptGarbledText: true` 后成功继续且报告 `warnings` 保留。
- 显式 `sourceEncoding` + 不可逆损坏仍被阻塞；传 `acceptGarbledText` 才继续；显式 `sourceEncoding` 下可逆值仍被修复。
- 多图层数据集：`previewAttributes(..., { sourceLayer: "clean" })` 不阻塞；`sourceLayer: "damaged"` 阻塞并带 layer 标识。
- 不可重写容器（GPKG 含可逆 mojibake 样本）：仅 warning 通过不阻塞；含不可逆样本：阻塞。
- `inspect` 只返回告警与编码信息，不因值级问题阻塞整份数据。
- 源文件字节在 preview/convert/import 后保持不变。

- [ ] **Step 2: 运行测试确认失败**

Run: `pnpm --filter @db-studio/gis exec vitest run src/index.test.ts`
Expected: FAIL（类型/行为未实现）

- [ ] **Step 3: 实现接线与作用域**

在 `packages/gis/src/index.ts`：
- `inspect` 调用 `prepareGisInput(..., { reportOnly: true })`（不阻塞；字段名修复与必要暂存告警进入 `GisDatasetInfo`）。
- `previewAttributes` 调 `prepareGisInput(..., { layers: [layer.name], reportOnly: true })`，将 `prepared.encodingIssue` 映射到 `preview.encodingIssue` 并令 `requiresUserChoice = true`（与未知编码共用 UI 阻塞提示）；把 `repair/warnings` 合入 `encoding` 与 `warnings`。
- `convert`/`importToPostgres`/`importToSqlite` 等所有 `prepareGisInput` 调用透传 `layers`（单层 `[sourceLayer.name]`，转换多选层列表）与 `acceptGarbledText`；未传则默认严格阻塞。
- 不可重写容器：在读取属性样本后做 `planEncodingRepair` 汇总（`preview` 阶段）；按契约决定 warning-only（可逆）或 issue（不可逆）。转换/导入时对不可重写容器复用同样样本判定，阻塞条件与预览一致。确保 `GisOperationReport.warnings` 携带修复/告警。
- 更新 `tests/integration/gis-encoding-smoke.mjs` 旧期望（Task 3 中已提及的高置信度自动判定）并新增不可逆/`acceptGarbledText` 场景。

- [ ] **Step 4: 运行测试验证通过**

Run: `pnpm --filter @db-studio/gis test`
Expected: PASS
Run: `pnpm --filter @db-studio/gis build && node tests/integration/gis-encoding-smoke.mjs`
Expected: PASS（需 GDAL PATH）

- [ ] **Step 5: 提交**

```bash
git add packages/gis/src/index.ts packages/gis/src/index.test.ts tests/integration/gis-encoding-smoke.mjs
git commit -m "feat(web): enforce encoding repair blocking and layer scope in GdalService"
```

---

### Task 7: 桌面/CLI/Agent 选项透传、UI 确认与导出 TAB charset 守卫

**Files:**
- Modify: `apps/desktop/src/contracts.d.ts`
- Modify: `apps/desktop/src/AppSource.tsx`
- Modify: `apps/desktop/src/GisExchangePage.tsx`
- Modify: `apps/tauri-sidecar/src/host/desktop-services.ts`
- Modify: `apps/cli/src/index.ts`
- Modify: `packages/gis-agent/src/tools/contracts.ts`
- Modify: `packages/gis-agent/src/tools/descriptors-*.ts`（含 `sourceEncoding`/导入选项的工具）
- Modify: `packages/gis/src/index.ts`（MapInfo 导出 charset 校验/修正，如有必要）
- Modify: `packages/gis/src/index.test.ts` 或 `encoding.test.ts`

**Interfaces:**
- Consumes: Task 6 的 `GisInputOptions.acceptGarbledText` 与 `GisAttributePreview.encodingIssue`
- Produces:
  - 桌面 IPC/contracts 与 sidecar 透传 `acceptGarbledText?: boolean`（preview/inspect/import/convert/validate/transfer 相关方法）
  - UI 状态 `acceptGarbledText`（切换文件/图层时重置为 false）；当 `gisPreview.encodingIssue` 存在时显示阻塞 Alert（消息/描述/样例）与显式“按原样继续导入（不可自动恢复）”确认控件；未确认时禁用导入/转换；确认后请求带 `acceptGarbledText: true`
  - CLI 相关命令新增 `--accept-garbled-text` 选项并透传
  - Agent 工具 schema 新增 `acceptGarbledText` 布尔参数，错误结果保留结构化 `encodingIssue` 供模型确认后重试
  - 导出 MapInfo TAB（`targetEncoding` GBK/UTF-8）后 `.tab` 的 `!charset`/`Charset` 与实际字节一致且 GDAL 可读中文

- [ ] **Step 1: 写失败测试（可单测部分）**

- 在 `packages/gis/src/index.test.ts` 或 `encoding.test.ts` 增加：`gdal.convert(geojson, tab, { targetEncoding: "GBK" })`（GDAL mock/真实 smoke）后 `.tab` 声明 `WindowsSimpChinese`，用 GDAL 读取中文正确。
- 对 `packages/gis-agent` 工具描述测试（若有现成测试）断言 `acceptGarbledText` 被接受并透传；CLI/桌面通过类型检查与现有 e2e/集成脚本验证。

- [ ] **Step 2: 运行测试确认失败**

Run: `pnpm --filter @db-studio/gis test`
Expected: FAIL（导出 charset 断言或新增参数测试未通过）

- [ ] **Step 3: 实现透传、UI 确认与导出守卫**

按上述接口修改各文件；UI 复用现有 warning Alert/Checkbox 风格；桌面 `importGis` 中 `requiresUserChoice` 判断允许 `encodingIssue && acceptGarbledText` 继续；sidecar 把新增字段传给 `GdalService` 各方法与 `desktop` handlers；CLI/Agent 透传并返回结构化错误。导出 MapInfo 时校验/修正 charset 头，增加回归测试。不得改动既有无关逻辑。

- [ ] **Step 4: 运行类型检查与相关测试**

Run: `pnpm run typecheck`
Expected: PASS
Run: `pnpm --filter @db-studio/gis test`
Expected: PASS
Run: `pnpm --filter @db-studio/gis build && node tests/integration/gis-encoding-smoke.mjs`
Expected: PASS（需 GDAL PATH）

- [ ] **Step 5: 提交**

```bash
git add apps/desktop/src/contracts.d.ts apps/desktop/src/AppSource.tsx apps/desktop/src/GisExchangePage.tsx apps/tauri-sidecar/src/host/desktop-services.ts apps/cli/src/index.ts packages/gis-agent/src/tools packages/gis/src
git commit -m "feat(web): wire encoding repair confirmation through desktop, CLI, agent and exports"
```

---

### Task 8: Rust 源编码判定与暂存准备（gis-core）

**Files:**
- Modify: `crates/gis-core/src/encoding.rs`
- Modify: `crates/gis-core/src/lib.rs`（如需要导出错误变体）
- Test: `crates/gis-core/src/encoding.rs` tests

**Interfaces:**
- Consumes: Task 2 的 `MojibakeFinding`/`EncodingRepairSummary`/`EncodingIssue`
- Produces:
  - `pub struct TextEncodingDetection { pub declared_encoding: Option<String>, pub detected_encoding: Option<String>, pub source: String, pub confidence: Option<f64>, pub warnings: Vec<String>, pub repair: Option<EncodingRepairSummary>, pub issue: Option<EncodingIssue> }`
  - `pub fn detect_gis_encoding(path: &Path, user_override: Option<&str>) -> Result<TextEncodingDetection>`
  - `pub struct EncodingPrepareOptions { pub layers: Vec<String>, pub accept_garbled_text: bool, pub report_only: bool }`
  - `pub struct PreparedEncodingCopy { pub path: PathBuf, pub env: BTreeMap<String, String>, pub open_options: Vec<String>, pub warnings: Vec<String>, pub repair: Option<EncodingRepairSummary>, pub issue: Option<EncodingIssue> }`
  - `impl PreparedEncodingCopy { pub fn cleanup(&self) }`
  - `pub fn prepare_gis_encoding_copy(path: &Path, encoding: Option<&str>, options: &EncodingPrepareOptions) -> Result<PreparedEncodingCopy>`
  - `GisCoreError::EncodingBlocked(EncodingIssue)` 变体（`Display` 含 issue.message）；当 `issue.is_some() && !accept_garbled_text && !report_only` 返回该错误。

- [ ] **Step 1: 写失败测试**

在 `encoding.rs` tests 增加：
- 读取 Task 1 共享语料（已在 Task 2）之外的路径级用例：生成临时 GBK 编码 `.dbf/.cpg=UTF-8`、TAB `Neutral`、UTF-8 mojibake CSV、含 `锟斤拷` 文件；断言 `detect_gis_encoding` 自动改选/告警；`analyze_text_mojibake` 被用于文本样本；显式 override 优先。
- `prepare_gis_encoding_copy`：文本 CSV 修复临时副本且源文件字节不变；DBF/TAB 暂存修复与合法 charset；不可逆默认 `EncodingBlocked`，`report_only`/`accept_garbled_text` 行为符合契约；cleanup 删除临时目录。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test --manifest-path crates/Cargo.toml -p gis-core encoding::`
Expected: FAIL（类型/函数未定义）

- [ ] **Step 3: 实现 Rust 检测与暂存**

`encoding.rs` 实现与 TS Task 3–5 等价的元数据/内容判定、文本格式暂存（CSV JSON-aware、GeoJSON/JSON、KML/GML/DXF/MIF 文本）、DBF/TAB 暂存与生命周期 `TempDir` 清理（可用 `std::env::temp_dir()` + 唯一目录，无需新增临时目录 crate）；`.tab` 输出合法 `WindowsSimpChinese`/`UTF-8` charset；无法无损重写返回 issue；逐值修复、全量扫描、混合字段不盲改。`GisCoreError` 增加 `EncodingBlocked`。

- [ ] **Step 4: 运行 Rust 测试验证通过**

Run: `cargo test --manifest-path crates/Cargo.toml -p gis-core`
Expected: PASS
Run: `cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add crates/gis-core/src/encoding.rs crates/gis-core/src/lib.rs crates/Cargo.lock
git commit -m "feat(rust): add source encoding guard and repair staging in gis-core"
```

---

### Task 9: Rust 原生版 app-native 与 Rust Agent 接入

**Files:**
- Modify: `crates/app-native/src/main.rs`
- Modify: `crates/app-native/src/gis_exchange.rs`
- Modify: `crates/gis-agent/src/vector_tools.rs`（检测/导入相关工具）
- Test: `crates/app-native/src/main.rs` 现有测试 + `crates/gis-agent` 测试（如可构造）

**Interfaces:**
- Consumes: Task 8 的 `detect_gis_encoding`、`prepare_gis_encoding_copy`、`EncodingPrepareOptions`、`PreparedEncodingCopy`
- Produces:
  - app-native 状态新增 `gis_encoding_warnings: Vec<String>`、`gis_encoding_issue: Option<gis_core::encoding::EncodingIssue>`、`gis_accept_garbled_text: bool`
  - `start_gis_inspect` / `start_gis_preview` 使用 `detect_gis_encoding` + `prepare_gis_encoding_copy`（preview 用 `report_only: true`，图层作用域）；`BgEvent::GisInspectDone` / `GisPreviewBatch` / `GisPreviewDone` 携带 `warnings`/`issue`（或写入状态并在绘制时显示）
  - 导入路径（导入按钮 → `ImportSpec`/`build_import_request`）使用暂存修复副本并在完成后 cleanup；新增 `accept_garbled_text: bool` 字段/UI 勾选；阻塞时显示告警和“按原样继续”控件
  - `crates/gis-agent/src/vector_tools.rs` 的编码检测/工具结果使用 `gis_core::encoding` 返回 warnings/repair/issue

- [ ] **Step 1: 写失败测试**

在 `crates/app-native/src/main.rs` 添加/更新单元测试：
- `import_spec`/编码选项准备对 GBK CSV 自动选择并修复、不可逆文件在 `acceptGarbledText=false` 时失败并包含结构化信息，`acceptGarbledText=true` 时成功且有 warnings。
- 多图层/单层作用域参数传递测试（可对 helper 纯函数测试）。
- `crates/gis-agent` 检测工具测试断言返回乱码修复/告警说明。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test --manifest-path crates/Cargo.toml -p app-native`
Expected: FAIL（未接入新 API）

- [ ] **Step 3: 实现 app-native 与 Rust Agent 接入**

替换 `gis_encoding_options_and_env` 与 `detect_gis_encoding_summary` 的简化逻辑；在 UI 增加告警展示与 `acceptGarbledText` 确认控件（egui，沿用现有 GIS 面板风格）；确保异步块内 `PreparedEncodingCopy` 在 `gdal_inspect`/`gdal_preview_attributes_streaming`/`gdal_vector_translate` 结束后 cleanup；所有告警进入现有状态/toast/操作信息。注意保留既有 `gis_encoding` 手动输入作为 `sourceEncoding` 覆盖，不改变其它业务行为。

- [ ] **Step 4: 运行 Rust 验证**

Run: `cargo test --manifest-path crates/Cargo.toml -p app-native`
Expected: PASS
Run: `cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add crates/app-native/src/main.rs crates/app-native/src/gis_exchange.rs crates/gis-agent/src/vector_tools.rs
git commit -m "feat(rust): integrate encoding repair and blocking confirmation in native app"
```

---

### Task 10: 全量验证与真实样例回归

**Files:**
- Modify: `tests/integration/gis-encoding-smoke.mjs`（补充端到端场景，若未在 Task 6 完整覆盖）
- Test: 双端命令

**Interfaces:**
- Consumes: Tasks 1–9 全部实现
- Produces: 验证记录（无需新代码接口）

- [ ] **Step 1: 运行 Web 全量验证**

Run: `pnpm run typecheck`
Expected: PASS
Run: `pnpm --filter @db-studio/gis test`
Expected: PASS（共享语料 + TS 单元测试全过）
Run: `pnpm --filter @db-studio/gis build`
Expected: PASS
Run: `$env:PATH="C:\Program Files\QGIS 3.44.8\bin;$env:PATH"; node tests/integration/gis-encoding-smoke.mjs`
Expected: PASS，覆盖 GBK 自动判定/修复、不可逆阻塞与 `acceptGarbledText`、TAB 导出 charset；源文件不变。

- [ ] **Step 2: 运行 Rust 全量验证**

Run: `cargo check --manifest-path crates/Cargo.toml -p gis-core -p gis-node -p app-native`
Expected: PASS
Run: `cargo test --manifest-path crates/Cargo.toml -p gis-core`
Expected: PASS
Run: `cargo test --manifest-path crates/Cargo.toml -p app-native`
Expected: PASS

- [ ] **Step 3: 真实样例对照验收**

使用现有真实数据（只读，副本验证）：
- `F:\temp\G318-雅江-理塘段\恢复后\甘孜318国道.tab`：预览/转换中文正常（沪聂线/否/甘孜藏族自治州/合并输出/面积）。
- 构造/使用 `Neutral` 声明 GBK TAB、GBK Shapefile、UTF-8 含 `鍚堝苟杈撳嚭` CSV/GeoJSON：自动修复并仅告警。
- 原始损坏 `F:\temp\G318-雅江-理塘段\甘孜318国道.tab`（含 `U+FFFD`）：预览显示 `encodingIssue` 阻塞；`acceptGarbledText=true` 才可原样继续并保留告警。
- 确认所有操作后源文件哈希未变化。

- [ ] **Step 4: 提交最终测试补充**

```bash
git add tests/integration/gis-encoding-smoke.mjs
git commit -m "test(shared): verify encoding repair and blocking across web and rust"
```
