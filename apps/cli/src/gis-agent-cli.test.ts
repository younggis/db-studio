import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { PassThrough } from "node:stream";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { createProgram } from "./index.js";
import { runGisAgentCli, runGisMcpCli } from "./gis-agent-cli.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-cli-gis-agent-"));
const fixture = path.join(root, "roads.geojson");
writeFileSync(fixture, JSON.stringify({
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { name: "A", zone: "north", value: 10 },
    geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
  }],
}));

afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

function toolCall(id: string, name: string, args: Record<string, unknown>) {
  return { id, type: "function", function: { name, arguments: JSON.stringify(args) } };
}

async function startFakeModel(handler: (body: Record<string, unknown>, requestIndex: number) => Record<string, unknown>): Promise<{
  baseURL: string;
  requests: Array<Record<string, unknown>>;
  close: () => Promise<void>;
}> {
  const requests: Array<Record<string, unknown>> = [];
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => {
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8")) as Record<string, unknown>;
      requests.push(body);
      const content = handler(body, requests.length - 1);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({
        id: "fake-chat",
        object: "chat.completion",
        choices: [{ index: 0, message: { role: "assistant", content: content.content ?? null, ...(content.tool_calls ? { tool_calls: content.tool_calls } : {}) }, finish_reason: content.tool_calls ? "tool_calls" : "stop" }],
      }));
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const address = server.address() as { port: number };
  return {
    baseURL: `http://127.0.0.1:${address.port}/v1`,
    requests,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

function modelConfig(baseURL: string) {
  return {
    id: "fake",
    name: "Fake",
    provider: "openai-compatible" as const,
    baseURL,
    model: "fake-model",
    apiKey: "sk-test-secret-value",
    temperature: 0,
    maxOutputTokens: 2048,
    timeoutMs: 30_000,
    streaming: false,
    enabled: true,
  };
}

describe("GIS Agent CLI command registration", () => {
  it("exposes ai gis with --files, --yes and --stream flags", () => {
    const program = createProgram();
    const ai = program.commands.find((command) => command.name() === "ai");
    const gis = ai?.commands.find((command) => command.name() === "gis");
    expect(gis).toBeDefined();
    const longOptions = gis!.options.map((option) => option.long);
    expect(longOptions).toEqual(expect.arrayContaining(["--files", "--yes", "--auto-approve-temp", "--stream", "--output-dir", "--model"]));
    const mcp = program.commands.find((command) => command.name() === "mcp");
    const mcpGis = mcp?.commands.find((command) => command.name() === "gis");
    expect(mcpGis).toBeDefined();
    expect(mcpGis!.options.map((option) => option.long)).toEqual(expect.arrayContaining(["--files", "--yes", "--output-dir", "--auto-approve-temp"]));
  });

  it("requires at least one explicitly selected file before starting", async () => {
    await expect(runGisAgentCli({
      files: [],
      prompt: "裁剪",
      modelConfig: modelConfig("http://127.0.0.1:1/v1"),
    })).rejects.toThrow(/请先通过 --files 或 --file 选择至少一个矢量文件/);
  });
});

describe.skipIf(!gdalAvailable)("GIS Agent CLI end-to-end with OpenAI-compatible tool calling", () => {
  it("streams AgentRunEvents as NDJSON, auto-approves with --yes, guards CRS and exports temp handles", async () => {
    const model = await startFakeModel((_body, requestIndex) => {
      if (requestIndex === 0) {
        return {
          content: "先检查再缓冲",
          tool_calls: [
            toolCall("call-1", "gis_inspect", { handle: "L1" }),
            toolCall("call-2", "gis_buffer", { sourceHandle: "L1", distanceMeters: 1000 }),
          ],
        };
      }
      return { content: "已完成缓冲并计算。" };
    });
    try {
      const stdout = new PassThrough();
      const stderr = new PassThrough();
      let out = "";
      let err = "";
      stdout.on("data", (chunk) => { out += chunk.toString(); });
      stderr.on("data", (chunk) => { err += chunk.toString(); });
      const result = await runGisAgentCli({
        files: [fixture],
        prompt: "检查道路并做 1000 米缓冲",
        yes: true,
        modelConfig: modelConfig(model.baseURL),
        streamJson: true,
        stdout,
        stderr,
        env,
      });
      expect(result.status).toBe("completed");
      expect(result.finalOutputs.map((handle) => handle.handleId)).toEqual(expect.arrayContaining(["T1", "T2"]));
      const events = out.trim().split(/\r?\n/).map((line) => JSON.parse(line) as { type: string; [key: string]: unknown });
      expect(events[0]?.type).toBe("run_started");
      expect(events.some((event) => event.type === "checkpoint_requested" && event.kind === "plan_approval")).toBe(true);
      const checkpoint = events.find((event) => event.type === "checkpoint_requested") as {
        editableSchema?: Array<{ key: string; value: unknown }>;
        warnings?: string[];
      };
      expect(checkpoint.editableSchema?.some((field) => field.key === "__projectionTargetCrs" && field.value === "EPSG:4527")).toBe(true);
      expect((checkpoint.warnings ?? []).join(" ")).toContain("EPSG:4527");
      expect(events.some((event) => event.type === "checkpoint_resolved" && event.decision === "approved")).toBe(true);
      expect(events.some((event) => event.type === "log_chunk" && event.source === "gdal")).toBe(true);
      expect(events.some((event) => event.type === "log_chunk" && event.source === "guard")).toBe(true);
      const completed = events.at(-1) as { type: string; finalOutputs?: Array<{ handleId: string }> };
      expect(completed.type).toBe("run_completed");
      expect(completed.finalOutputs?.map((handle) => handle.handleId)).toEqual(expect.arrayContaining(["T1", "T2"]));
      expect(err).toBe("");

      // The second model call received sanitized tool results without geometry coordinates or credentials.
      expect(model.requests).toHaveLength(2);
      const secondBody = JSON.stringify(model.requests[1]);
      expect(secondBody).toContain("EPSG:4326");
      expect(secondBody).not.toContain('"coordinates"');
      expect(secondBody).not.toContain("sk-test-secret-value");
      for (const handle of result.finalOutputs) {
        expect(handle.resolvedPath && existsSync(handle.resolvedPath)).toBe(true);
      }
    } finally {
      await model.close();
    }
  }, 120_000);

  it("serves controlled GIS tools over stdio MCP from the CLI helper", async () => {
    const input = new PassThrough();
    const output = new PassThrough();
    let text = "";
    output.on("data", (chunk) => { text += chunk.toString(); });
    const outputDir = path.join(root, "mcp-exports");
    const closing = runGisMcpCli({
      files: [fixture],
      outputDir,
      yes: true,
      env,
      stdin: input,
      stdout: output,
    });
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }) + "\n");
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list" }) + "\n");
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "gis_inspect", arguments: { handle: "L1" } } }) + "\n");
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "gis_convert", arguments: { sourceHandle: "L1", outputFilename: "mcp-roads.gpkg", targetFormat: "gpkg" } } }) + "\n");
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 5, method: "tools/call", params: { name: "shell", arguments: { command: "dir" } } }) + "\n");
    input.end();
    await closing;
    const responses = text.trim().split(/\r?\n/).map((line) => JSON.parse(line));
    expect(responses.find((entry) => entry.id === 1)?.result?.serverInfo?.name).toBe("db-studio-gis");
    expect(responses.find((entry) => entry.id === 2)?.result?.tools.some((tool: { name: string }) => tool.name === "gis_clip")).toBe(true);
    expect(responses.find((entry) => entry.id === 3)?.result?.content[0]?.text).toContain("EPSG:4326");
    expect(responses.find((entry) => entry.id === 3)?.result?.content[0]?.text).not.toContain(root);
    expect(responses.find((entry) => entry.id === 4)?.result?.isError).toBeUndefined();
    expect(existsSync(path.join(outputDir, "mcp-roads.gpkg"))).toBe(true);
    expect(responses.find((entry) => entry.id === 5)?.error?.code).toBe(-32602);
  }, 90_000);

  it("prints human logs to stderr and final JSON summary to stdout without --stream", async () => {
    const model = await startFakeModel((_body, requestIndex) => {
      if (requestIndex === 0) {
        return { content: "检查", tool_calls: [toolCall("call-1", "gis_inspect", { handle: "L1" })] };
      }
      return { content: "检查完成。" };
    });
    try {
      const stdout = new PassThrough();
      const stderr = new PassThrough();
      let out = "";
      let err = "";
      stdout.on("data", (chunk) => { out += chunk.toString(); });
      stderr.on("data", (chunk) => { err += chunk.toString(); });
      const result = await runGisAgentCli({
        files: [fixture],
        prompt: "检查图层",
        yes: true,
        modelConfig: modelConfig(model.baseURL),
        stdout,
        stderr,
        env,
      });
      expect(result.status).toBe("completed");
      expect(err).toContain("运行开始");
      expect(err).toContain("检查 L1");
      const summary = JSON.parse(out);
      expect(summary).toMatchObject({ status: "completed" });
      expect(summary.plan.some((step: { toolName: string }) => step.toolName === "gis_inspect")).toBe(true);
    } finally {
      await model.close();
    }
  }, 90_000);
});
