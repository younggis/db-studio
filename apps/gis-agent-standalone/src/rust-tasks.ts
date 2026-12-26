import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { createReadStream } from "node:fs";
import { mkdir, readFile, realpath, rmdir, unlink, writeFile } from "node:fs/promises";
import type { IncomingMessage, ServerResponse } from "node:http";
import path from "node:path";
import { pipeline } from "node:stream/promises";

import type { AgentModelClient } from "@db-studio/gis-agent";
import { paired, makeTemplate, projections, toolNames, type Operation } from "./operations.js";

const maxInput = 8 * 1024 * 1024;
const tools = new Set(Object.keys(toolNames));
const runId = /^run-[a-f0-9]{32}$/;
type Report = {
  runId: string; revision: number; status: string; gdalAvailable?: boolean; temporaryTools?: string[]; overlayVersion?: number; sessionId?: string;
  jobs?: Array<{ runId: string; revision: number; status: string }>;
  steps: Array<{ toolName: string; stepId: string; status: string; risk: string; warnings: string[]; args: { distanceMeters?: number; targetCrs?: string } }>;
  checkpoints: Array<{ id: string; stepId: string; risk: string }>;
  outputs: Array<{ id: string; path: string; featureCount: number }>;
};

class TaskError extends Error {
  constructor(readonly code: number, message: string) { super(message); }
}

async function body(req: IncomingMessage) {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > maxInput) throw new TaskError(413, "请求不能超过 8 MiB");
    chunks.push(chunk);
  }
  try {
    const data = JSON.parse(Buffer.concat(chunks).toString("utf8"));
    if (data && typeof data === "object") return data;
  } catch { /* invalid payload */ }
  throw new TaskError(400, "请求格式错误");
}

function checkedSteps(raw: unknown): Operation[] {
  if (!Array.isArray(raw) || !raw.length || raw.length > 5) throw new TaskError(400, "请选择 1 至 5 个处理步骤");
  return raw.map(item => {
    if (!item || !tools.has(item.tool) || Object.keys(item).some(k => !["tool", "meters", "targetCrs"].includes(k))) {
      throw new TaskError(400, "计划包含不支持的工具或参数");
    }
    if (item.tool === "gis_reproject") {
      if (!projections.some(crs => crs === item.targetCrs) || item.meters != null)
        throw new TaskError(400, "请选择支持的重投影坐标系，不能指定距离");
      return { tool: item.tool, targetCrs: item.targetCrs };
    }
    if (item.targetCrs != null) throw new TaskError(400, "仅重投影支持目标坐标系");
    if (item.tool === "gis_buffer") {
      if (!Number.isFinite(item.meters) || item.meters < 0.01 || item.meters > 100000) throw new TaskError(400, "缓冲距离必须为 0.01 至 100000 米");
      return { tool: item.tool, meters: item.meters };
    }
    if (item.meters != null) throw new TaskError(400, "仅缓冲区支持距离参数");
    return { tool: item.tool };
  });
}

async function plan(resolve: () => Promise<AgentModelClient>, prompt: unknown, geometry: string) {
  if (typeof prompt !== "string" || !prompt.trim() || prompt.length > 2000) throw new TaskError(400, "请输入不超过 2000 字的任务描述");
  let model: AgentModelClient;
  try { model = await resolve(); } catch { throw new TaskError(400, "请先在模型设置中配置服务和密钥"); }
  try {
    const result = await model({
      messages: [
        { role: "system", content: "调用 plan_spatial_steps 规划空间处理。只可使用列出的工具，每步输入为上一步产物，裁剪、相交、差集、空间连接始终以辅助文件为第二输入。缓冲区必须按用户给定的距离换算为米，其他工具不填 meters。仅重投影必须按用户指定填写 targetCrs，不得猜测。无法完整满足要求时返回空 steps，不得替代或部分执行。输入类型 " + geometry + "。工具 " + JSON.stringify(toolNames) },
        { role: "user", content: prompt.trim() },
      ],
      tools: [{ type: "function", function: {
        name: "plan_spatial_steps", description: "规划顺序执行的空间步骤",
        parameters: { type: "object", required: ["steps"], properties: { steps: { type: "array", maxItems: 5,
          items: { type: "object", required: ["tool"], additionalProperties: false,
            properties: { tool: { type: "string", enum: [...tools] }, meters: { type: "number" }, targetCrs: { type: "string", enum: [...projections] } } } } } },
      } }],
      signal: AbortSignal.timeout(180000),
    });
    const calls = result.toolCalls;
    if (calls.length > 1 || (calls.length === 1 && calls[0]?.function.name !== "plan_spatial_steps")) throw new Error();
    const parsed = JSON.parse(calls[0]?.function.arguments ?? result.content);
    if (Object.keys(parsed).some(k => k !== "steps")) throw new Error();
    return checkedSteps(parsed.steps);
  } catch { throw new TaskError(422, "模型请求失败或无法生成受支持的完整计划，未执行工具"); }
}

function summary(r: Report) {
  if (!r.steps.length || r.steps.length > 5 || r.steps.some(s => !tools.has(s.toolName) || s.risk !== "L2")) {
    throw new TaskError(409, "任务超出 Web 执行范围");
  }
  const steps = r.steps.map((s, i) => ({ tool: s.toolName, meters: s.args.distanceMeters, targetCrs: s.args.targetCrs, status: s.status,
    current: s.stepId === r.checkpoints[0]?.stepId, warnings: s.warnings,
    handle: r.outputs.find(o => o.id === "T" + (i + 1))?.id }));
  const step = steps.find(s => s.current) ?? steps[steps.length - 1]!;
  return { runId: r.runId, revision: r.revision, status: r.status, steps, tool: step.tool,
    meters: step.meters, checkpoint: r.checkpoints[0]?.id,
    count: r.outputs.at(-1)?.featureCount, downloadable: r.status === "completed" && !!r.outputs.length };
}

export function rustTasks(binary: string, base: string, resolve: () => Promise<AgentModelClient>) {
  const dir = path.resolve(base, "web-runtime");
  let workers = 0;
  let requests = 0;
  async function invoke(...args: string[]): Promise<Report> {
    await mkdir(dir, { recursive: true });
    return new Promise((resolve, reject) => {
      execFile(binary, [...args, "--json"], { cwd: dir, windowsHide: true, timeout: 300000,
        maxBuffer: 2 * 1024 * 1024, encoding: "utf8", env: {
          SystemRoot: process.env.SystemRoot, TEMP: process.env.TEMP, TMP: process.env.TMP,
          GIS_AGENT_DATA_DIR: dir,
        } }, (error, stdout) => {
        try {
          const result = JSON.parse(stdout);
          if (!error || (error.code === 3 && result.status === "waiting_approval") ||
              (error.code === 1 && result.status === "failed")) return resolve(result);
          if (result.message?.includes("输入文件已变化")) return reject(new TaskError(409, "输入文件已变化，请重新创建任务"));
          if (error.code === 2) return reject(new TaskError(409, "任务状态已变化或输入无效，请刷新"));
        } catch { /* never forward raw process output */ }
        reject(new TaskError(503, "Rust 运行时不可用或超时，请检查任务状态"));
      });
    });
  }

  async function managedDirectory(job: Report) {
    if (!job.sessionId || !/^[a-f0-9-]{36}$/.test(job.sessionId)) return undefined;
    const folder = path.join(dir, "jobs", job.sessionId);
    return await realpath(folder).catch(() => "") === folder ? folder : undefined;
  }

  async function describe(job: Report) {
    const view = summary(job);
    if (view.steps.some(s => s.tool === "gis_buffer") && ["completed", "failed", "aborted"].includes(job.status)) {
      const owned = await managedDirectory(job);
      if (owned) {
        for (const scratch of view.steps.flatMap((_, i) => ["T" + (i+1) + "_utm_in.gpkg", "T" + (i+1) + "_utm_buf.gpkg"])) {
          await unlink(path.join(owned, scratch)).catch(() => undefined);
        }
      }
    }
    const meta = await readFile(path.join(dir, job.runId + ".json"), "utf8").catch(() => "");
    if (!meta) return view;
    const { name, input, features, auxiliary, auxiliaryName } = JSON.parse(meta);
    if (["completed", "aborted", "failed"].includes(job.status) &&
        /^[a-f0-9-]{36}\.geojson$/.test(input)) {
      if (/^[a-f0-9-]{36}\.geojson$/.test(auxiliary)) await unlink(path.join(dir, auxiliary)).catch(() => undefined);
      await unlink(path.join(dir, input)).catch(() => undefined);
    }
    return { ...view, name, features, auxiliaryName };
  }

  async function execute(req: IncomingMessage, res: ServerResponse, route: string) {
    if (!route && req.method === "GET") {
      const result = await invoke("jobs");
      return { jobs: result.jobs!.map(({ runId, status, revision }) => ({ runId, status, revision })) };
    }
    if (!route && req.method === "POST") {
      const { tool, meters, targetCrs, geojson, mask, maskName, filename, steps, prompt } = await body(req);
      const manual = prompt == null ? checkedSteps(steps ?? [{ tool, meters, targetCrs }]) : undefined;
      if (geojson?.type !== "FeatureCollection" || !Array.isArray(geojson.features) || !geojson.features.length ||
          geojson.features.some((f: any) => f?.type !== "Feature" || !f.geometry || typeof f.geometry !== "object")) {
        throw new TaskError(400, "请选择包含几何要素的 GeoJSON FeatureCollection");
      }
      const runtime = await invoke("doctor");
      if (!runtime.gdalAvailable) throw new TaskError(503, "请检查 Rust 独立程序旁的 GDAL 运行库");
      await mkdir(dir, { recursive: true });
      const geometry = geojson.features[0]?.geometry?.type;
      const kind = ["Point","LineString","Polygon","MultiPoint","MultiPolygon","MultiLineString"].includes(geometry) ? geometry : "unknown";
      const operations = manual ?? await plan(resolve, prompt, kind + (mask ? "，已提供辅助图层" : "，无辅助图层"));
      const needsMask = operations.some(op => paired(op.tool));
      if (operations.some(op => !runtime.temporaryTools?.includes(op.tool)) ||
          (needsMask && runtime.overlayVersion !== 1)) throw new TaskError(409, "Rust 工具协议不匹配，请使用配套版本");
      if (needsMask && (mask?.type !== "FeatureCollection" || !Array.isArray(mask.features) ||
          !mask.features.length || mask.features.some((f: any) => f?.type !== "Feature" || !f.geometry))) {
        throw new TaskError(400, "双图层工具需要有效的辅助 GeoJSON");
      }
      if (needsMask && (geojson.crs || mask.crs)) throw new TaskError(400, "双图层请使用标准 WGS84 GeoJSON，移除自定义 CRS 前请先转换坐标");
      let crs = "EPSG:4326";
      for (const op of operations) {
        if (paired(op.tool) && crs !== "EPSG:4326") throw new TaskError(400, "双图层运算前请将主图层转回 WGS84");
        if (op.targetCrs) crs = op.targetCrs;
      }
      const auxiliary = needsMask ? path.join(dir, randomUUID() + ".geojson") : undefined;
      const input = path.join(dir, randomUUID() + ".geojson");
      await writeFile(input, JSON.stringify(geojson), { flag: "wx" });
      let job: Report;
      const template = path.join(dir, randomUUID() + ".json");
      try {
        if (auxiliary) await writeFile(auxiliary, JSON.stringify(mask), { flag: "wx" });
        // Generate fresh handles and arguments locally. Model text is never executed.
        await writeFile(template, JSON.stringify(makeTemplate(operations, randomUUID())), { flag: "wx" });
        job = await invoke("prepare", "--input", input, ...(auxiliary ? ["--input", auxiliary] : []), "--template", template);
      } catch (error) {
        if (auxiliary) await unlink(auxiliary).catch(() => undefined);
        await unlink(input).catch(() => undefined);
        throw error;
      } finally {
        await unlink(template).catch(() => undefined);
      }
      summary(job);
      if (!runId.test(job.runId)) throw new TaskError(503, "运行时返回了无效任务");
      const name = typeof filename === "string" ? path.basename(filename).slice(0, 140) : "GeoJSON";
      await writeFile(path.join(dir, job.runId + ".json"),
        JSON.stringify({ name, features: geojson.features.length, input: path.basename(input),
          auxiliary: auxiliary && path.basename(auxiliary),
          auxiliaryName: auxiliary && path.basename(typeof maskName === "string" ? maskName : "GeoJSON").slice(0, 140) }), { flag: "wx" });
      return describe(await invoke("resume", job.runId, String(job.revision)));
    }
    const [, id, action, handle, level, ...tail] = route.split("/");
    if (tail.length || (level !== undefined && (action !== "preview" || !handle || !["10","100","500"].includes(level))))
      throw new TaskError(404, "无效预览级别");
    if ((handle != null && !["preview","download"].includes(action ?? "")) || !id || !runId.test(id)) throw new TaskError(404, "无效任务");
    const current = await invoke("status", id);
    const view = await describe(current);
    if (req.method === "GET" && !action) return view;
    const output = handle ? current.outputs.find(o => o.id === handle) : current.outputs.at(-1);
    if (req.method === "GET" && action === "preview" && output && ["completed","waiting_approval"].includes(view.status)) {
      const report = await invoke("preview", id, output.id, level ?? "10") as unknown as {
        geometries: unknown[]; rows: unknown[]; geometryType?: string; featureCount: number; crs?: string; truncated: boolean;
      };
      return { geometries: report.geometries, rows: report.rows, geometryType: report.geometryType, featureCount: report.featureCount,
        crs: report.crs, truncated: report.truncated };
    }
    async function outputFile(item: Report["outputs"][number]) {
      const file = await realpath(item.path);
      const relative = path.relative(await realpath(path.join(dir, "jobs")), file).split(path.sep);
      if (relative.length !== 2 || relative[0] !== current.sessionId || !/^[a-f0-9-]{36}$/.test(relative[0]!) ||
          !/^T\d+\.(gpkg|geojson)$/i.test(relative[1]!)) throw new TaskError(403, "输出路径不在任务目录");
      return file;
    }
    if (req.method === "GET" && action === "download" && view.downloadable && output) {
      const file = await outputFile(output);
      res.writeHead(200, { "Content-Type": "application/octet-stream", "Cache-Control": "no-store",
        "Content-Disposition": 'attachment; filename="' + id + path.extname(file) + '"' });
      await pipeline(createReadStream(file), res);
      return;
    }
    if (req.method !== "POST" || !["approve", "cancel", "resume", "remove"].includes(action ?? "")) throw new TaskError(404, "未知操作");
    const { revision, checkpoint } = await body(req);
    if (revision !== current.revision) throw new TaskError(409, "版本过期，请刷新");
    if (action === "remove") {
      if (!["aborted", "completed", "failed"].includes(view.status)) throw new TaskError(409, "任务尚未结束");
      const files = await Promise.all(current.outputs.map(outputFile));
      const forgotten = await invoke("forget", id, String(revision));
      // Only remove this upload's managed files, never a whole job tree.
      await unlink(path.join(dir, id + ".json")).catch(() => undefined);
      for (const file of files) await unlink(file);
      const owned = await managedDirectory(forgotten);
      if (owned) {
        await unlink(path.join(owned, "worker.sqlite3")).catch(() => undefined);
        await rmdir(owned).catch(() => undefined);
      }
      return { removed: true };
    }
    if (action === "cancel") return describe(await invoke("cancel", id, String(revision)));
    if (action === "resume" && current.status === "paused") return describe(await invoke("resume", id, String(revision)));
    if (action !== "approve" || current.status !== "waiting_approval" || current.checkpoints[0]?.risk !== "L2" ||
        !view.checkpoint || checkpoint !== view.checkpoint) throw new TaskError(409, "审批已失效，请刷新");
    return describe(await invoke("resume", id, String(revision), "--approve", view.checkpoint));
  }

  return async (req: IncomingMessage, res: ServerResponse, route: string) => {
    const work = req.method === "POST" && !route.endsWith("/cancel");
    const send = (code: number, payload: unknown) => {
      if (res.headersSent) return;
      res.writeHead(code, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify(payload));
    };
    if (requests >= 8 || (work && workers >= 2)) return send(429, { error: "任务繁忙，请稍后重试" });
    requests++;
    if (work) workers++;
    try {
      const value = await execute(req, res, route);
      if (value) send(200, value);
    } catch (error) {
      if (error instanceof TaskError) send(error.code, { error: error.message });
      else send(500, { error: "任务处理失败，请检查数据及运行环境" });
    } finally {
      requests--;
      if (work) workers--;
    }
  };
}
