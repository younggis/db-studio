import { useEffect, useState } from "react";
import { Button, Input, InputNumber, Popconfirm, Select, Space, Tag } from "antd";

import LayerMap, { type MapLayer } from "./LayerMap";
import { paired, copyOperations, makeTemplate, projections, toolNames, type Operation } from "../operations";

type Step = Operation & { current: boolean; status: string; handle?: string; warnings?: string[] };
const label = (step: Operation) => toolNames[step.tool] + (step.targetCrs ? " · " + step.targetCrs : "") + (step.meters ? " · " + step.meters + " 米" : "");
const options = Object.entries(toolNames).map(([value, label]) => ({ value, label }));

interface Task {
  steps: Step[];
  runId: string;
  status: string;
  revision: number;
  checkpoint?: string;
  tool?: string;
  name?: string;
  auxiliaryName?: string;
  features?: number;
  meters?: number;
  count?: number;
  downloadable?: boolean;
}

interface Preview extends MapLayer {
  featureCount?: number;
  geometryType?: string;
  crs?: string;
  rows: Record<string, unknown>[];
  truncated: boolean;
}

function Sample({ data, index, select }: { data: Preview; index?: number; select: (idx: number) => void }) {
  const columns = [...new Set(data.rows.flatMap(row => Object.keys(row)))].slice(0, 20);
  const omitted = data.truncated || data.rows.some(row => Object.keys(row).length > 20);
  return <div>
    <p>{data.geometryType || "未知几何类型"} · {data.crs || "未知坐标系"}</p>
    <p>显示 {data.rows.length} / {data.featureCount ?? "未知"} 个要素{omitted && "，仅展示部分数据，请下载完整结果。"}</p>
    <div style={{ maxHeight: 220, overflow: "auto", width: "100%" }}>
      <table style={{ borderCollapse: "collapse", whiteSpace: "nowrap", minWidth: "100%" }}>
        <thead><tr><th>要素</th>{columns.map(field =>
          <th key={field} style={{ padding: "6px 12px", textAlign: "left", position: "sticky", top: 0, background: "#f4f6fa" }}>
            {field}
          </th>)}</tr></thead>
        <tbody>{data.rows.map((row, idx) => <tr key={idx} style={{ background: index === idx ? "#fce7f3" : undefined }}>
          <td><Button size="small" aria-pressed={index === idx} onClick={() => select(idx)}>{idx + 1}</Button></td>{columns.map(field => {
          const val = Object.prototype.hasOwnProperty.call(row, field) ? row[field] : undefined;
          const text = typeof val === "string" ? val : JSON.stringify(val) ?? "";
          return <td key={field} title={text} style={{ padding: "6px 12px", borderBottom: "1px solid #eee" }}>
            {text.length > 80 ? text.slice(0, 80) + "…" : text}
          </td>;
        })}</tr>)}</tbody>
      </table>
    </div>
  </div>;
}

const labels: Record<string, string> = {
  paused: "已暂停", running: "执行中", waiting_approval: "待审批", completed: "已完成",
  failed: "失败", aborted: "已取消", interrupted: "执行中断，请核对输出",
};

async function request(route: string, payload?: unknown) {
  const response = await fetch("/api/rust/tasks" + route, {
    method: payload === undefined ? "GET" : "POST",
    headers: { "X-Harness-Jobs": "local", "Content-Type": "application/json" },
    body: JSON.stringify(payload), cache: "no-store",
  });
  if (!response.ok) throw new Error((await response.json()).error ?? "请求失败");
  return response;
}

function exportTemplate(steps: Step[]) {
  const link = document.createElement("a");
  const template = makeTemplate(steps, crypto.randomUUID());
  link.href = URL.createObjectURL(new Blob([JSON.stringify(template, null, 2)], { type: "application/json" }));
  link.download = "spatial-plan.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
}

export default function RustTasks() {
  const [maskFile, setMaskFile] = useState<File>();
  const [file, setFile] = useState<File>();
  const [operations, setOperations] = useState<Operation[]>([{ tool: "gis_buffer", meters: 500 }]);
  const [mode, setMode] = useState("manual");
  const [prompt, setPrompt] = useState("");
  const [level, setLevel] = useState(10);
  const [samples, setSamples] = useState<Preview[]>([]);
  function change(index: number, step: Operation) {
    setOperations(old => old.map((item, i) => i === index ? step : item));
  }
  const [list, setList] = useState<Task[]>([]);
  const [selected, setSelected] = useState<Task>();
  const [feature, setFeature] = useState<number>();
  const [preview, setPreview] = useState<Preview>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function action(fn: () => Promise<void>) {
    setBusy(true);
    setError("");
    try { await fn(); }
    catch (e) { setError(e instanceof Error ? e.message : "任务处理失败"); }
    finally { setBusy(false); }
  }

  async function reload(id?: string) {
    setSamples([]);
    setPreview(undefined);
    const data = await (await request("")).json();
    setList(data.jobs);
    const target = id ?? data.jobs[0]?.runId;
    setSelected(target ? await (await request("/" + target)).json() : undefined);
  }
  useEffect(() => { void action(() => reload()); }, []);

  function submit() {
    void action(async () => {
      if (!file || file.size > 8 * 1024 * 1024) throw new Error("请选择 8 MiB 以内的 GeoJSON 文件");
      let geojson;
      try { geojson = JSON.parse(await file.text()); } catch { throw new Error("无法解析 GeoJSON"); }
      let mask;
      if (maskFile && (mode === "model" || operations.some(op => paired(op.tool)))) {
        if (maskFile.size + file.size > 8 * 1024 * 1024) throw new Error("两个文件合计不能超过 8 MiB");
        try { mask = JSON.parse(await maskFile.text()); } catch { throw new Error("无法解析辅助 GeoJSON"); }
      }
      const plan = mode === "manual" ? { steps: operations } : { prompt };
      const task = await (await request("", { geojson, mask, maskName: maskFile?.name, ...plan, filename: file.name })).json();
      await reload(task.runId);
    });
  }

  function update(task: Task, command: string) {
    void action(async () => {
      const response = await request("/" + task.runId + "/" + command, {
        revision: task.revision, checkpoint: task.checkpoint,
      });
      if (command === "remove") {
        setSelected(undefined);
        await reload();
      } else {
        setSelected(await response.json());
        await reload(task.runId);
      }
    });
  }

  function show(task: Task, step: Step) {
    void action(async () => {
      const report = await (await request("/" + task.runId + "/preview/" + step.handle + "/" + level)).json();
      const item = { ...report, label: step.handle + " " + toolNames[step.tool] };
      setFeature(undefined);
      setPreview(item);
      const compatible = samples.filter(s => s.label !== item.label && s.crs && s.crs === item.crs);
      if (samples.some(s => s.label !== item.label && !compatible.includes(s))) {
        setError("坐标系不同或未知，已切换为单层预览。");
      }
      setSamples([...compatible, item]);
    });
  }

  function download(task: Task, step: Step) {
    void action(async () => {
      const response = await request("/" + task.runId + "/download/" + step.handle);
      const link = document.createElement("a");
      link.href = URL.createObjectURL(await response.blob());
      link.download = task.runId + "-" + step.handle + (paired(step.tool) || step.tool === "gis_calc_geometry" ? ".geojson" : ".gpkg");
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    });
  }

  return <section className="rust-workspace">
    <div className="rust-panel rust-plan">
      <strong>新建空间任务</strong>
      <small>上传 GeoJSON · 最多 8 MiB · 每一步使用上一步的结果</small>
      <Space wrap>
        <input type="file" aria-label="上传 GeoJSON" accept=".geojson,.json" disabled={busy}
          onChange={e => setFile(e.target.files?.[0])} />
        <Select disabled={busy} value={mode} style={{ width: 130 }} onChange={setMode}
          options={[{ value: "manual", label: "手动编排" }, { value: "model", label: "模型规划" }]} />
      </Space>
      {(mode === "model" || operations.some(op => paired(op.tool))) &&
        <label>辅助图层 · 使用 WGS84 GeoJSON，裁剪和差集需要面掩膜
          <input type="file" aria-label="辅助 GeoJSON" accept=".geojson,.json" disabled={busy}
            onChange={e => setMaskFile(e.target.files?.[0])} />
        </label>}
      {mode === "model" ? <>
        <Input.TextArea rows={2} value={prompt} maxLength={2000} onChange={e => setPrompt(e.target.value)}
          placeholder="例如，为每个点生成 500 米缓冲区，再计算面积" />
        <small>将向模型发送指令、主图层首要素类型和是否提供辅助文件。每步均需批准。</small>
      </> : operations.map((step, i) => <Space wrap key={i}>
        <strong>{i + 1}.</strong>
        <Select value={step.tool} disabled={busy} style={{ width: 140 }} options={options}
          onChange={tool => change(i, tool === "gis_buffer" ? { tool, meters: 500 } : tool === "gis_reproject" ? { tool, targetCrs: projections[0] } : { tool })} />
        {step.tool === "gis_reproject" && <Select aria-label="目标坐标系" value={step.targetCrs}
          options={projections.map(value => ({ value, label: value }))} disabled={busy}
          onChange={targetCrs => change(i, { ...step, targetCrs })} />}
        {step.tool === "gis_buffer" && <InputNumber min={0.01} max={100000} value={step.meters}
          aria-label="缓冲距离" addonAfter="米" disabled={busy} onChange={v => change(i, { ...step, meters: v ?? undefined })} />}
        {operations.length > 1 && <Button type="text" disabled={busy} onClick={() => setOperations(operations.filter((_, n) => n !== i))}>移除</Button>}
      </Space>)}
      <Space wrap>
        {mode === "manual" && <Button disabled={busy || operations.length >= 5}
          onClick={() => setOperations([...operations, { tool: "gis_calc_geometry" }])}>添加步骤</Button>}
        <Button type="primary" disabled={!file || busy || (mode === "model" && !prompt.trim())} onClick={submit}>创建任务</Button>
        <Button loading={busy} onClick={() => void action(() => reload(selected?.runId))}>刷新状态</Button>
      </Space>
      {error && <span role="alert" style={{ color: "#c63737" }}>{error}</span>}
    </div>
    <div className="rust-panel">
      <strong>执行与结果</strong>
      {!list.length && !busy && <div className="rust-empty">暂无任务。创建后可在这里核对参数，逐步批准执行并叠加预览图层。</div>}
      {list.length > 0 && <Select style={{ width: "100%" }} disabled={busy} value={selected?.runId}
        options={list.map(job => ({ value: job.runId, label: (labels[job.status] ?? job.status) + " · " + job.runId }))}
        onChange={id => void action(() => reload(id))} />}
      {selected && <Space wrap>
        {selected.name && <span style={{ overflowWrap: "anywhere" }}>{selected.name} · 输入 {selected.features} 个要素</span>}
        {selected.auxiliaryName && <span>辅助图层 · {selected.auxiliaryName}</span>}
        <Tag>{labels[selected.status] ?? selected.status}</Tag>
        {selected.steps.filter(s => s.current).map(step => <strong key={step.tool}>{label(step)}</strong>)}

        <Button disabled={busy} onClick={() => {
          setOperations(copyOperations(selected.steps));
          setMode("manual");
        }}>复用步骤</Button>
        <Button disabled={busy} onClick={() => exportTemplate(selected.steps)}>导出 CLI 模板</Button>
        {selected.count != null && <span>{selected.count} 个要素</span>}
        {selected.status === "waiting_approval" && <Button disabled={busy} type="primary"
          onClick={() => update(selected, "approve")}>批准执行</Button>}
        {selected.status === "paused" && <Button disabled={busy} onClick={() => update(selected, "resume")}>继续</Button>}
        {["paused", "waiting_approval", "interrupted"].includes(selected.status) &&
          <Button danger disabled={busy} onClick={() => update(selected, "cancel")}>取消任务</Button>}
        {["completed", "aborted", "failed"].includes(selected.status) &&
          <Popconfirm title="删除本任务及其服务器上的结果文件？" okText="删除" cancelText="保留"
            onConfirm={() => update(selected, "remove")}>
            <Button disabled={busy} danger>删除任务</Button>
          </Popconfirm>}
      </Space>}
      {selected?.steps.some(s => s.handle) && <Space wrap>
        <span>下次预览上限</span>
        <Select aria-label="预览上限" value={level} onChange={setLevel}
          options={[10,100,500].map(value => ({ value, label: value + " 个要素" }))} />
        <small>受字节预算限制，完整结果请下载</small>
      </Space>}
      {selected?.steps.map((step, i) => <div key={i} style={{ background: step.current ? "#eff6ff" : "#f6f8fa", padding: 8, borderRadius: 6 }}>
        <Space wrap>
          <Tag color={step.current ? "blue" : step.status === "completed" ? "green" : undefined}>
            {labels[step.status] ?? (step.status === "skipped" ? "跳过" : "等待")}
          </Tag>
          <b>{i + 1}. {label(step)}</b>
          <span>{i === 0 ? "输入图层" : "T" + i} → T{i + 1}</span>
          {step.handle && (selected.downloadable || selected.status === "waiting_approval") &&
            <Button size="small" disabled={busy} onClick={() => show(selected, step)}>预览图层</Button>}
          {step.handle && selected.downloadable &&
            <Button size="small" disabled={busy} onClick={() => download(selected, step)}>下载结果</Button>}
        </Space>
        {step.warnings?.map((warning, n) => <div key={n}>{warning}</div>)}
      </div>)}
      {samples.length > 0 && <>
        <LayerMap layers={samples}
          onTop={item => setSamples(old => [...old.filter(l => l !== item), item as Preview])}
          onRemove={item => {
            setSamples(old => old.filter(l => l !== item));
            if (preview === item) setPreview(undefined);
          }} selected={preview && feature != null ? { label: preview.label, index: feature } : undefined}
          onSelect={(label, index) => {
            setPreview(samples.find(layer => layer.label === label));
            setFeature(index);
          }} />
        <Button size="small" onClick={() => { setSamples([]); setPreview(undefined); }}>清空预览</Button>
      </>}
      {preview && <><strong>{preview.label} · 属性样本</strong><Sample data={preview} index={feature} select={setFeature} /></>}
      {selected?.status === "failed" && <span role="alert">空间处理失败，请核对输入几何、坐标系及 GDAL 环境。</span>}
    </div>
  </section>;
}
