# Spatial Harness 独立命令行

Windows x64 本地验证包。带 Web 的版本解压后双击 Start Spatial Harness.cmd，浏览器会自动打开本地工作台并进入 Rust 任务。关闭命令窗口会停止服务，请先等待运行中的步骤结束。CLI 版本可按下文操作。

本地工具直接读取文件。Web 面板上传 GeoJSON，支持手动编排或用模型规划 1 到 5 步。模型规划只发送任务描述和首个要素的几何类型，请在模型设置中配置可信服务。手动模式不需要模型。点击各步的预览图层可叠加坐标系相同的样本，下载前先完成计划。详见 Web.md。

解压后保留程序旁的 gdal 目录，不需要 DB Studio、Node 或数据库连接。GDAL 许可和缺少的可选坐标转换格网见 gdal/README.txt，完成许可审查前请勿对外分发。

## 离线试运行

在解压后的程序目录打开 PowerShell，依次运行

```powershell
.\spatial-harness.exe doctor --json
.\spatial-harness.exe --list-tools
.\spatial-harness.exe run --input examples/point.geojson --tool gis_inspect --json
.\spatial-harness.exe run --input examples/point.geojson --rules "inspect" --json
.\spatial-harness.exe run --input examples/point.geojson --template examples/buffer.json --approve-temp --json
```

最后一条生成 500 米缓冲区。结果路径在 outputs[].path，临时目录可能随系统清理而删除，请自行保存需要长期使用的结果。输入按 --input 出现顺序编号 L1、L2 等。--tool 可配合 --args 传入 JSON 对象，主输入固定为 L1。--rules 只解析有限的本地规则。模板使用 PipelineTemplate，示例见 examples/buffer.json。工具列表表示共享核心注册的能力，独立版未注入数据库执行器。doctor 的 unavailableTools 列出无法执行的数据库工具。若计划中包含这些工具，CLI 会在执行第一步之前返回退出码 2，即使指定 --approve-temp 也不会执行前面的步骤。

## 模型规划

仅 --prompt 和 config test 需要模型。使用独立 Web 版同一份配置，默认在用户目录 .gis-agent/config.json，可用 GIS_AGENT_DATA_DIR 指向其他配置目录。文件支持 baseURL、model、apiKey、temperature、maxOutputTokens、timeoutMs。文件字段优先。请使用可信的模型服务与配置目录，不要将密钥写入脚本或打包目录。模型规划会发送任务描述和图层上下文。

也可以在当前进程设置 GIS_AGENT_BASE_URL、GIS_AGENT_MODEL、GIS_AGENT_API_KEY，支持 OPENAI_BASE_URL、OPENAI_MODEL、OPENAI_API_KEY 作为备选。请同组设置地址、模型和凭证。端点不匹配时不会把环境凭证填入文件指定的其他地址。内嵌版使用宿主模型设置，独立命令行不会读取 DB Studio 的配置。

```powershell
.\spatial-harness.exe config test --json
.\spatial-harness.exe run --input examples/point.geojson --prompt "检查图层并汇总字段"
```

模型请求或计划解析失败会停止执行。doctor 只检查本地配置和 GDAL 是否可加载，config test 才会请求模型服务。

## 审批与自动化

只运行可信模板。L1 可直接执行。--approve-temp 允许本次运行中的 L2 临时处理。L3 操作仍需交互输入 yes。--json 或标准输入非终端时，遇到待审批步骤就退出。退出码 0 表示成功，1 表示执行失败或取消，2 表示输入、配置或规划错误，3 表示等待审批。一次性 run 不保存运行状态。需要跨进程继续时使用 prepare。

## 持久任务

在 PowerShell 中执行以下命令，先查看计划，再按实际返回的版本和检查点批准示例缓冲任务。不要在脚本中自动批准不可信的任务。

~~~powershell
$job = .\spatial-harness.exe prepare --input examples/point.geojson --template examples/buffer.json --json | ConvertFrom-Json
$job.steps
$wait = .\spatial-harness.exe resume $job.runId $job.revision --json | ConvertFrom-Json
$wait.checkpoints
.\spatial-harness.exe resume $job.runId $wait.revision --approve $wait.checkpoints[0].id --json
.\spatial-harness.exe jobs --json
.\spatial-harness.exe status $job.runId --json
~~~

- prepare 支持 run 的四种规划方式，生成计划并暂停。持久任务不支持 --approve-temp。每次 resume 必须携带最新 revision。加 --step 可在下一步结束后暂停。遇到待审批步骤时返回退出码 3，携带 --approve 或 --reject 及检查点 ID 继续。L3 批准仍需终端输入 yes，不能用 --json 批准。
- 在另一终端执行 pause ID 或 cancel ID。运行中的请求在步骤边界生效，最后一步若已完成则保留完成状态。取消不回滚已经生成的文件。status 返回 requested 时说明请求仍在等待处理。进程在步骤中退出时会显示 interrupted，请核实实际文件再 cancel，禁止重放结果不确定的步骤。
- 输入以绝对路径引用，恢复时须在原工作目录运行并保持源文件不变。任务数据库和输出保存在 GIS_AGENT_DATA_DIR 下的 jobs 目录，默认位于用户目录 .gis-agent/jobs。它包含任务文本、参数、图层路径和日志，请使用可信私有目录并自行管理占用。模型配置对象不写入任务数据库。

## 从仓库构建

在仓库根目录执行 `& .\scripts\package-spatial-harness.ps1`。需要 Rust 工具链及 apps/desktop/resources/gdal。默认输出到 release-native，已有同名压缩包时可用 -OutputDirectory 指定新目录。

## 持久任务的输入校验

新任务在 prepare 时记录源文件 SHA-256，resume 前重新读取。输入发生变化时保留原任务版本与检查点，恢复原文件或重新创建任务后再继续。Shapefile 同时检查常用的 dbf、shx、prj、cpg、qix、sbn、sbx 配套文件。校验期间及运行中不要修改源文件。未记录指纹的旧任务仍可恢复，会在标准错误输出提示。每次恢复需额外顺序读取源文件，超大文件请预留时间。

内置 Web 对接使用独立 Web 项目的服务与页面。将 GIS_AGENT_RUNTIME_BIN 设为此程序的绝对路径并将 GIS_AGENT_WEB_EXECUTION 设为 1，重启本地独立 Web 后在「Rust 任务」中处理 GeoJSON。使用 -IncludeWeb 打包时额外包含 Web 页面、Node 运行时和启动脚本。

## 结果预览与记录管理

preview ID 读取最后一个可用临时矢量产物的属性样本，preview ID T1 可指定已完成的步骤产物并返回对应几何样本，最多 10 行，属性数组最多 256 KiB。forget ID REVISION 仅移除已结束且版本一致的 CLI 任务记录及输入指纹，保留文件。取消或暂停也可以附加版本号。独立 Web 的删除操作仅针对单独的 Web 任务库，确认后会同时移除该任务托管的输出文件，请先下载所需结果。

### 双图层模板协议 v1

配套 Web 导出的裁剪、相交、差集、空间连接模板需按顺序传入两个 WGS84 文件。也可直接运行以下命令，替换文件路径后按提示审批。

```powershell
.\spatial-harness.exe run --input main.geojson --input mask.geojson --tool gis_difference
```

仅两个输入且未传 --args 时上面四个工具自动使用 v1。已有自定义参数和无版本模板仍保留旧路径，旧差集按整条要素过滤。使用 v1 执行部分重叠面的差集。preview ID T1 100 可选择 10、100、500 三档。详见 Web 版文档。
