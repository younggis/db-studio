# 矢量数据导入编码守卫与可逆乱码自动修复设计

- 日期：2026-12-22
- 状态：待评审
- 影响范围：`[web+rust]`
  - Web：`packages/gis/src/encoding.ts`、`packages/gis/src/index.ts`，桌面端 / sidecar / TypeScript GIS Agent 通过 `@db-studio/gis` 复用
  - Rust：`crates/gis-core/src/encoding.rs`（共享纯逻辑）、`crates/app-native/src/main.rs`（原生版导入/预览/转换）、Rust GIS Agent 相关调用
- 相关文件：`packages/gis/src/encoding.test.ts`、`crates/gis-core/Cargo.toml`

## 1. 背景与目标

真实案例：`甘孜318国道.tab` 的属性原本是 GBK/CP936 字节，被某次导出/转换流程按 UTF-8 宽松解码，非法字节变成 `U+FFFD`，随后按 UTF-8 写回，同时 `.tab` 声明 `!charset Neutral`。这类问题在系统导入 Shapefile、MapInfo TAB、CSV、GeoJSON 等矢量数据时会反复出现。

用户希望的不是针对单个文件修复，而是一套覆盖全系统的通用机制：导入矢量数据时遇到乱码能自动检测、可逆的自动恢复；修复过程不改源文件，只记录告警。

### 目标

1. 建立一套 Web 与 Rust 行为一致的编码守卫与乱码修复核心逻辑。
2. 源文件编码判定以内容为准、元数据为提示：`.cpg`、DBF LDID、MapInfo charset、BOM 声明错误时能自动改选正确编码；严格解码，禁止用带替换字符的宽松解码静默产生 `U+FFFD`。
3. 对已经解码成文本的可逆乱码（如 UTF-8 字节被按 GBK/Latin-1 解读、GBK 字节被按 Latin-1 解读、重复编码）自动识别并还原。
4. 高置信度的可逆乱码直接静默修复（在临时副本中），只追加告警；不确定或不可逆（`U+FFFD` / `锟斤拷` / `ï¿½` 等）不得静默篡改，要明确告警并在预览阶段阻止用户误导入，除非用户显式指定源编码确认继续或提供干净源文件。
5. 修复行为在预览、导入、格式转换（PostgreSQL、SQLite、文件导出等）中一致：预览看到的文本就是最终导入的文本；源文件永远不修改。

### 非目标 / 反目标

- 不尝试从 `U+FFFD` 猜测/重建已丢失字节，不引入外部字典、OSM 查询或联网恢复；这类损坏只识别、告警。
- 不修改源文件；不在用户不知情时修改正常文本。
- 不改变几何、坐标系、字段类型与业务语义；不引入截断或丢数据。
- 不为非文本容器格式（如 GPKG、FileGDB、Parquet）重写内部数据；这些格式只做源编码校验与乱码检测告警（见 §4.3）。
- 不做通用翻译、繁简转换或与乱码无关的文本规范化。

## 2. 现状与差距

- `packages/gis/src/encoding.ts` 已有较完整的编码探测与输入准备：元数据读取、`detectMapInfoNeutralEncoding`、CSV/GeoJSON 转码临时副本、Shapefile `.cpg` / LDID 处理、MapInfo TAB 字段名修复等。
- 但探测只发生在读取之前：不会检查“按所选编码解码后的文本是否像乱码”；元数据声明有效但实际不符时不会自动按内容改选；没有可逆乱码修复，也没有 `U+FFFD` / `锟斤拷` 这类不可逆损坏识别。
- `crates/app-native/src/main.rs` 的 Rust 版只有简化版探测（`.cpg`、DBF 非 UTF-8 默认 CP936、TAB 非 UTF-8 默认 CP936），与 Web 版能力不一致，也没有乱码修复。
- `docs/optimization-roadmap.md` 已记录“编码未知/待确认图层”的体验问题；本设计把可自动判定的部分自动闭环，只把真正不可逆/低置信度的情况留给用户。

## 3. 方案选择

### 方案 A：只加固源文件编码判定

统一探测逻辑与内容校验，元数据不符时自动按内容选择候选编码并重试；不做文本层乱码修复。

- 优点：改动集中、风险低。
- 缺点：无法修复已经烘焙进 UTF-8 文本的乱码（如 CSV/GeoJSON 中的 `鍚堝苟杈撳嚭`、`Ã©`），不能覆盖用户提到的所有场景。

### 方案 B：统一编码守卫 + 可逆乱码自动修复（已选定）

在 A 的基础上增加共享文本层乱码检测/修复引擎，并接入预览、导入、转换全链路。可逆乱码自动在临时副本修复并记录告警；不可逆损坏拦截告警。两端共享同一套测试用例保证行为一致。

- 优点：真正覆盖“导入时遇到乱码自动纠正”，且能复用到 Agent 工具、格式转换。
- 代价：需要维护乱码评分与测试语料，并实现 DBF/TAB 等格式的临时副本重写。

### 方案 C：方案 B + 全链路静默强制修复

在 B 基础上对所有图层（含查询结果、AI 输出、导出）强制改写，不再询问用户。

- 不采用：可能误改正常外文/少数民族文字/符号数据，风险过高。

用户已确认：按方案 B 实施，并且“能修的直接静默修复、只记录告警”。

## 4. 详细设计

### 4.1 共享核心（TS 与 Rust 对齐）

新增/扩展共享纯逻辑，TS 放 `packages/gis/src/encoding.ts`（可拆出内部模块但由该文件导出），Rust 放 `crates/gis-core/src/encoding.rs`（必要时给 `gis-core` 增加 `encoding_rs` 依赖）。对外核心能力：

1. **文本乱码分析** `analyzeTextMojibake(text) -> MojibakeFinding`
   - 返回：`status: clean | repaired | uncertain | irrecoverable`、`kind`、`repairedText?`、`confidence`、`reason`。
   - 不可逆识别（不尝试修复）：连续的 `U+FFFD`、GBK 视角下的 `锟斤拷`、Latin-1 视角下的 `ï¿½` 等典型替换字符产物；判定为 `irrecoverable`。对单个孤立 `U+FFFD` 允许仅告警不阻断（除非占比达到损坏阈值，测试语料中定义）。
   - 可逆候选：对当前字符串，在候选编码集合 `{UTF-8, CP936/GBK, GB18030, CP950, CP932, CP949, CP1252/ISO-8859-1}` 内做“严格按 E1 重编码 → 严格按 E2 解码”的尝试，典型覆盖：
     - UTF-8 字节被按 GBK 解读：`鍚堝苟杈撳嚭` → `合并输出`
     - UTF-8 字节被按 Latin-1/CP1252 解读：`åå¹¶è¾åº` / `Ã©` → 原中文/`é`
     - GBK 字节被按 Latin-1 解读：`ºÏ²¢Êä³ö` → `合并输出`
     - Big5 / Shift-JIS / EUC-KR 与 UTF-8 的交叉误解码
     - 双重编码（最多两轮重解码，最终结果需通过校验）
   - 判定约束（防误修）：
     - 当前文本必须先呈现乱码信号（如拉丁扩展字符连串、生僻/非词频汉字、典型 mojibake 片段、`U+FFFD` 等），正常中文/英文/Traditional Chinese/日韩文/emoji 保持 `clean`。
     - 修复候选必须严格解码成功、不含 `U+FFFD`，且按现有 `decodedTextScore` 扩展后的中文常用字打分方案显著优于当前文本；最优候选与次优候选/当前文本分差不足时返回 `uncertain`，不静默改。
     - 只对非 ASCII 值生效；纯 ASCII/数字/代码值快速跳过。
2. **全文字/样本修复计划** `planEncodingRepair(fieldSamples) -> RepairPlan`
   - 对字段名和抽样文本值逐值分析，汇总出可应用的重解码家族、受影响字段、预计修复数量、置信度、修复前后样例（截断）。
   - 同一次准备中高置信度的修复计划会传给格式重写阶段；低置信度/混杂情况标记 `uncertain`。
3. **源编码候选判定**（加固现有 `detectGisEncoding` / Rust 版）
   - 元数据声明先做严格解码验证；不通过或解码结果呈乱码信号时，用内容样本在候选编码中打分选择；高置信度自动采用并告警（`.cpg`/LDID/TAB charset 与实际不符、TAB `Neutral` 等）。
   - 文本格式沿用整文件严格校验；DBF 继续扫描字符字段；TAB 用 `.dat` 文本样本/字段名。
   - 明确用户传入的 `sourceEncoding` 优先级最高，并跳过自动改选，但仍在预览/导入时做乱码分析与告警。

### 4.2 修复粒度、确认机制与一致性规则

- **逐值修复，不整字段盲改**：每个非 ASCII 文本值独立经过 `analyzeTextMojibake` 的乱码信号/置信度门槛；字段汇总计划只用于说明和选择暂存策略。正常值、纯 ASCII 值、合法中文/外文保持原样；通过高置信度门槛的值按对应重解码家族修复；`uncertain` 或 `irrecoverable` 的值计入问题统计并触发阻塞判断（阈值由语料调参）。混合字段不会因部分值乱码而改写干净值。
- **显式 `sourceEncoding` 的语义**：它只强制“原始字节用哪个编码解码”，跳过自动编码改选；**不关闭可逆文本乱码修复**（仍按“能修就修 + 告警”执行），也**不等于接受不可逆损坏**。不可逆/不确定需单独的 `acceptGarbledText?: boolean`（默认 `false`）显式确认。
- **统一阻塞层与结构化错误**：阻塞判断在共享准备层执行，不只靠前端。`previewAttributes` 返回 `requiresUserChoice = true` 并附带结构化 `encodingIssue`（状态、字段、样例、原因、修复建议）；`prepareGisInput`、`convert`、`importToPostgres`、`importToSqlite`、导出源准备在问题未确认时抛出结构化错误（如 `GisEncodingBlockedError`，带 `code`、`layer`、`issue`），调用方传入 `acceptGarbledText: true` 时继续（仍记录告警）。CLI 暴露对应开关，Agent 工具可把该结构化问题返回给模型/用户并透传确认参数；原生 Rust 版保持同样接口语义。
- **无会话状态的确定性共享**：预览、导入、转换是独立调用，每次都从原文件确定性重新执行 `prepareGisInput`；不保存/复用上次临时副本或预览状态。文本/DBF/TAB 的检测与重写在本次调用内**全量流式扫描**（抽样只用于候选编码/修复家族打分与摘要），因此预览与最终导入使用同一确定性规则和同一暂存实现；预览行取自修复后的临时副本，保证“预览即导入”。不可逆问题在样本以外的行上也会被全量扫描捕获（若格式需全量扫描成本过高，仅非重写容器采用有界抽样，并在告警中注明抽样范围）。
- **多层数据集按目标图层作用域处理**：`inspect` 只做文件级编码判定与元数据告警，不因值级乱码阻塞整份数据；`previewAttributes`、`import*`、`convert` 只针对实际选中/导入/转换的图层做修复与阻塞判断。多图层同时转换时逐个目标图层判断，任一未确认的阻塞图层都会使操作被拒绝并列出图层；修复摘要与告警带图层标识（单图层可省略）。

### 4.3 接入点与执行时序（Web / TS）

1. `packages/gis/src/encoding.ts`
   - 扩展 `EncodingDetectionResult`（向后兼容、可选项）以携带修复摘要，例如 `repair?: { applied: boolean; kind?: string; fields: string[]; count: number; confidence?: number; samples: Array<{ before: string; after: string }> }`；新增结构化 `encodingIssue` 与 `acceptGarbledText?: boolean` 选项（加到 `GisInputOptions` 及操作选项）。
   - `detectGisEncoding` 增加内容校验/自动改选；返回人类可读的 `warnings`。
   - `prepareGisInput` 在需要时生成临时副本：
     - 文本格式（CSV/TSV、GeoJSON/JSON/GeoJSONSeq、KML/GML、DXF、MIF 等）：转码/重写 UTF-8 临时副本时，对文本值执行可逆乱码修复；保留结构、属性名、几何与类型。
     - Shapefile/DBF：在临时副本中重写 DBF 字符字段为修复后的编码（优先保证字段宽度可容纳；需要时扩展字段长度并重建 DBF 头记录长度；`.shp/.shx/.prj/.cpg` 配套复制，`.cpg` 声明为实际写出的编码，如 UTF-8/CP936）；无法无损重写的特殊情况降级为告警 + 人工确认，绝不截断。
     - MapInfo TAB：在临时副本中重写 `.dat` 字符字段与 `.tab` 字段名，修复乱码；`.tab` 必须写出与字节一致的合法 charset（UTF-8 或 `WindowsSimpChinese`，不再写 `Neutral` 表头配 UTF-8/GBK 字节的错配）；`.map/.id` 原样复制。若记录宽度不足/不支持的无损重写场景，降级为告警 + 人工确认。
     - 所有修复只发生在临时目录副本；`PreparedGisInput.warnings` 汇总修复告警并继续沿用到调用方。
   - 文本格式修复后返回的临时路径与 `openOptions` 保持与 GDAL 读取兼容。
2. `packages/gis/src/index.ts`
   - `inspect` / `previewAttributes`：把修复摘要与告警加入 `GisDatasetInfo.warnings`、`GisAttributePreview.warnings`、`encoding`。
   - 不可逆/不确定乱码导致的阻塞：`previewAttributes` 设置 `requiresUserChoice = true` 并返回 `encodingIssue`；前端显示阻塞告警和“按原样继续导入”确认控件（设置 `acceptGarbledText=true`），仍保留手动“源编码”输入用于字节解码覆盖。可逆高置信度修复不阻塞。
   - `convert` / `importToPostgres` / `importToSqlite` / 导出前源准备统一走 `prepareGisInput`；未确认阻塞抛出 `GisEncodingBlockedError`，告警进入 `GisOperationReport.warnings`。
   - 输出端（导出 TAB 等）校验并写出正确 charset 声明，防止再产生新的编码错配；相关格式导出测试覆盖。
3. 前端：优先复用已有 warnings 展示区域与“识别结果/源编码”控件，不新增大弹窗；在告警文本中说明“检测到可逆乱码，已自动修复 N 个字段/M 个样例（源文件未修改）”或“源数据含不可逆替换字符，无法自动恢复，请提供干净源文件或手动确认”；阻塞时提供显式“按原样继续”确认（`acceptGarbledText`）。

### 4.4 各格式覆盖范围

- **所有 GDAL 可读格式**：源编码判定/元数据冲突自动改选、严格解码、`.tab` charset 改写、乱码检测告警均生效。
- **文本类格式**（CSV/TSV、GeoJSON/JSON/GeoJSONSeq、KML/GML、DXF、MIF 等）：支持文本层可逆乱码自动修复（临时副本）。
- **Shapefile/DBF、MapInfo TAB**：支持文本层可逆乱码自动修复（临时副本重写），重点覆盖历史遗留格式。
- **其他二进制容器**（GPKG/FileGDB/Parquet 等）：源编码校验 + 从 GDAL 读出的属性样本做乱码检测，不重写容器：
  - 可逆乱码：仅记录告警，按原样通过，不阻塞（当前管道不修改容器内部数据）；
  - 不可逆损坏：告警并阻塞，需 `acceptGarbledText=true` 显式确认或提供干净数据源；
  - 不因转换到其他格式而在飞行中改写容器文本。
- 虚拟路径（`/vsizip/...`）与目录型数据源：沿用现有约束；不会修改源包内容，不支持重写的场景明确告警（可逆乱码仅告警通过，不可逆按未确认阻塞处理）。

### 4.5 Rust 原生版对齐

- `crates/gis-core/src/encoding.rs` 实现与 TS 等价的乱码分析/评分/修复计划/编码候选判定纯函数，并补充单元测试。
- `crates/app-native/src/main.rs`：
  - 用 `gis_core` 共享实现替换 `gis_encoding_options_and_env`、`detect_gis_encoding_summary` 的简化逻辑；预览与导入路径复用同样的准备/修复结果。
  - 修复告警接入原生版已有 warnings/操作报告/日志展示。
  - 不可逆/不确定场景同样阻止误导入，并支持 `acceptGarbledText` 显式确认；显式 `sourceEncoding` 语义与 Web 版一致。
- `crates/gis-agent`（Rust 版对应工具）与 TypeScript GIS Agent 工具（`gis_detect_encoding` 等）复用同一核心并返回修复摘要/告警；阻塞问题以结构化结果返回，确认参数由调用方透传。

### 4.6 测试与验收

- 共享测试语料：`tests/fixtures/encoding/mojibake-cases.json`（或等价位置），包含输入文本/原始字节十六进制、期望状态/修复结果/是否告警；TS vitest 与 Rust `cargo test` 读取同一份语料，保证双端一致。
  - 可逆正例：UTF-8↔GBK、UTF-8↔Latin-1、GBK↔Latin-1、Big5/Shift-JIS/EUC-KR、双重编码、真实字段名/属性样例（含本案例的 `沪聂线`、`否`、`甘孜藏族自治州`、`合并输出`、`面积`）。
  - 不可逆样例：`EF BF BD` 序列、`锟斤拷`、`ï¿½`、本案例损坏 `.dat` 的字段值。
  - 负例（不得误修）：正常简体/繁体中文、英文、人名/地名、日韩文、emoji、数字/代码/URL、混排文本、单个 `U+FFFD`。
- Web 单元测试（`packages/gis/src/encoding.test.ts` 及新增用例）：
  - `.cpg`/LDID/MapInfo charset 与内容冲突自动改选并告警；显式 `sourceEncoding` 优先。
  - CSV/GeoJSON/DBF/TAB 临时副本修复：源文件字节不变、临时文件中文正确、告警包含修复说明、预览与导入一致。
  - 不可逆损坏触发 `requiresUserChoice` 告警与 `encodingIssue`；未传 `acceptGarbledText` 时导入/转换抛出结构化阻塞错误，传 `acceptGarbledText=true` 后按原样继续并保留告警；仅显式 `sourceEncoding` 不会绕过阻塞但可逆文本修复照常执行。
  - 混合字段逐值修复：干净值与 ASCII 值不变，高置信度乱码值修复，不确定/不可逆值触发阻塞统计；多层数据集只按选中图层判断，干净图层不被损坏图层阻塞。
  - 非重写容器（GPKG 等）：可逆乱码仅告警通过，不可逆按未确认阻塞。
  - 导出 TAB 的 charset 声明正确（`WindowsSimpChinese`/`UTF-8`），GDAL/QGIS 可正确读取中文。
- Rust 单元测试：与共享语料一致；`gis_encoding_options_and_env`/预览/导入行为覆盖；`cargo check/test` 验证 `gis-core`、`app-native`。
- 手工/端到端验收：使用真实 GBK Shapefile、`Neutral` 的 GBK TAB、UTF-8 含 mojibake 的 CSV/GeoJSON、本案例恢复后的 TAB、损坏不可逆 TAB 各走一遍预览 + 导入/转换；确认修复结果正确、源文件未变、告警可见、QGIS/GDAL 读取正常。

## 5. 已做决定与留给构建者的事项

### 已决定

- 采用方案 B；修复策略：可逆高置信度乱码自动静默修复并在临时副本生效，仅记录/展示告警；不确定不猜、不可逆明确告警并阻止误导入。
- 显式 `sourceEncoding` 只覆盖原始字节解码，不关闭可逆文本修复，也不等于接受损坏数据；损坏确认使用独立 `acceptGarbledText?: boolean`（默认 false），阻塞在共享准备层抛出结构化错误，预览以 `requiresUserChoice + encodingIssue` 呈现。
- 修复按值独立判定与执行，字段计划只做汇总/暂存策略；混合字段不整字段盲改。
- 预览与导入无会话状态、每次从原文件确定性重新准备；文本/DBF/TAB 全量流式扫描，保证预览与导入一致。
- 多层数据集按实际选中/转换/导入的目标图层作用域修复和阻塞，摘要/告警带图层标识。
- 双层阻碍规则：重写能力外的二进制容器可逆乱码仅告警通过，不可逆损坏按未确认阻塞；转换不在飞行中改写容器文本。
- 双端共享核心逻辑与测试语料，`[web+rust]` 同步实现。
- 源文件永不修改；文本格式与 DBF/TAB 做临时副本重写。

### 留给构建者

- 乱码评分函数、置信度阈值、候选编码集合与不可逆判定阈值的具体参数，需由共享测试语料与负例调参确定并写入测试。
- CSV/GeoJSON 流式修复的解析细节（保持引号、多行、转义与结构不变）；DBF 字段宽度扩展与 TAB `.dat`/`.tab` 重写细节；无法无损重写时的降级告警路径。
- Rust 侧 `encoding_rs` 依赖可用性与具体实现方式；原生版 warnings 的 UI 接入细节。
- 具体告警文案（中英文）与修复摘要结构在现有 API 中的精确字段命名。
