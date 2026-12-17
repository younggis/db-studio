import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { PassThrough } from "node:stream";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { GdalService } from "@db-studio/gis";
import { datasetHandleFromInfo, createSessionScope, buildScopeSummary, ApprovalGate } from "../gis-agent/index.js";
import type { AgentRunEvent, CheckpointDecision, CheckpointRequest, SessionScope } from "../gis-agent/index.js";
import { LocalGisMcpServer, MCP_PROTOCOL_VERSION, serveLocalGisMcpStdio } from "./server.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-mcp-test-"));
const fixturePath = path.join(root, "polys.geojson");
writeFileSync(fixturePath, JSON.stringify({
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

async function makeScope(caseName: string): Promise<SessionScope> {
  const gdal = new GdalService(env);
  const handle = datasetHandleFromInfo("L1", "local_file", fixturePath, await gdal.inspect(fixturePath));
  return createSessionScope({
    sessionId: `mcp-${caseName}`,
    activeInputs: [handle],
    allowedOutputDir: path.join(root, caseName, "exports"),
    sessionTempDir: path.join(root, caseName, "temp"),
  });
}

describe.skipIf(!gdalAvailable)("Local MCP server for Codex integration", () => {
  it("implements initialize/list/call over JSON-RPC and rejects unknown tools", async () => {
    const scope = await makeScope("protocol");
    const server = new LocalGisMcpServer({ scope, env });
    const init = await server.handleRequest({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: MCP_PROTOCOL_VERSION } });
    expect(init?.result).toMatchObject({
      protocolVersion: MCP_PROTOCOL_VERSION,
      capabilities: { tools: {} },
      serverInfo: { name: "db-studio-gis" },
    });
    const list = await server.handleRequest({ jsonrpc: "2.0", id: 2, method: "tools/list" });
    const tools = (list?.result as { tools: Array<{ name: string }> }).tools;
    expect(tools.every((tool) => tool.name.startsWith("gis_"))).toBe(true);
    expect(tools.map((tool) => tool.name)).toContain("gis_clip");
    expect(tools.map((tool) => tool.name)).not.toContain("shell");
    const unknown = await server.handleRequest({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "shell", arguments: {} } });
    expect(unknown?.error?.code).toBe(-32602);
    const inspect = await server.handleRequest({
      jsonrpc: "2.0", id: 4, method: "tools/call",
      params: { name: "gis_inspect", arguments: { handle: "L1" } },
    });
    const inspectResult = inspect?.result as { isError?: boolean; content: Array<{ text: string }> };
    expect(inspectResult.isError).toBeUndefined();
    expect(inspectResult.content[0]!.text).toContain("EPSG:4326");
    expect(inspectResult.content[0]!.text).not.toContain(root);

    const badHandle = await server.handleRequest({
      jsonrpc: "2.0", id: 5, method: "tools/call",
      params: { name: "gis_inspect", arguments: { handle: "L9" } },
    });
    const badResult = badHandle?.result as { isError?: boolean; content: Array<{ text: string }> };
    expect(badResult.isError).toBe(true);
    expect(badResult.content[0]!.text).toContain("Unknown dataset handle");
  }, 60_000);

  it("requires approval for L3 writes and applies modified arguments through the same card contract", async () => {
    const scope = await makeScope("approval");
    const requests: CheckpointRequest[] = [];
    const decisions: CheckpointDecision[] = [];
    const server = new LocalGisMcpServer({
      scope,
      env,
      approve: async (request) => {
        requests.push(request);
        const decision: CheckpointDecision = request.kind === "risk_confirmation"
          ? {
            checkpointId: request.checkpointId,
            decision: "modified",
            modifiedArgs: { outputFilename: "via-mcp.gpkg", targetFormat: "gpkg" },
          }
          : { checkpointId: request.checkpointId, decision: "approved" };
        decisions.push(decision);
        return decision;
      },
    });
    const result = await server.callTool("gis_convert", {
      sourceHandle: "L1",
      outputFilename: "via-mcp.shp",
      targetFormat: "shp",
    });
    expect(result.isError).toBeUndefined();
    expect(requests).toHaveLength(1);
    expect(requests[0]!.kind).toBe("risk_confirmation");
    expect(requests[0]!.editableSchema?.map((field) => field.key)).toEqual(expect.arrayContaining(["outputFilename", "targetFormat"]));
    expect(existsSync(path.join(scope.allowedOutputDir, "via-mcp.gpkg"))).toBe(true);
    expect(existsSync(path.join(scope.allowedOutputDir, "via-mcp.shp"))).toBe(false);
    expect(result.content[0]!.text).toContain("via-mcp.gpkg");

    // Without an approval callback, L3 is denied and writes nothing.
    const deniedScope = await makeScope("denied");
    const deniedServer = new LocalGisMcpServer({ scope: deniedScope, env });
    const denied = await deniedServer.callTool("gis_convert", {
      sourceHandle: "L1", outputFilename: "denied.gpkg", targetFormat: "gpkg",
    });
    expect(denied.isError).toBe(true);
    expect(denied.content[0]!.text).toContain("需要用户确认");
    expect(existsSync(path.join(deniedScope.allowedOutputDir, "denied.gpkg"))).toBe(false);
  }, 90_000);

  it("reuses domain guardrails and approval for auto-reprojection and blocks path traversal", async () => {
    const scope = await makeScope("guardrails");
    const requests: CheckpointRequest[] = [];
    const server = new LocalGisMcpServer({
      scope,
      env,
      approve: async (request) => {
        requests.push(request);
        return { checkpointId: request.checkpointId, decision: "approved" };
      },
    });
    const buffer = await server.callTool("gis_buffer", { sourceHandle: "L1", distanceMeters: 500 });
    expect(buffer.isError).toBeUndefined();
    const payload = JSON.parse(buffer.content[0]!.text) as Record<string, unknown>;
    expect(payload.outputHandle).toBe("T2");
    expect(scope.tempLayers.get("T1")?.metadata.crsCode).toBe("EPSG:4527");
    expect((requests[0]?.warnings ?? []).join(" ")).toContain("EPSG:4527");
    expect(requests[0]?.editableSchema?.some((field) => field.key === "__projectionTargetCrs")).toBe(true);

    const escape = await server.callTool("gis_convert", {
      sourceHandle: "L1", outputFilename: "../escape.gpkg", targetFormat: "gpkg",
    });
    expect(escape.isError).toBe(true);
    expect(escape.content[0]!.text).toContain("sandbox");
    expect(existsSync(path.join(root, "guardrails", "escape.gpkg"))).toBe(false);
  }, 120_000);

  it("reuses ApprovalGate and emits standard AgentRunEvent checkpoints for L3 calls", async () => {
    const scope = await makeScope("gate");
    const gate = new ApprovalGate();
    const events: AgentRunEvent[] = [];
    const server = new LocalGisMcpServer({
      scope,
      env,
      approvalGate: gate,
      runId: "mcp-gate-run",
      onEvent: (event) => {
        events.push(event);
        if (event.type === "checkpoint_requested") {
          void gate.resolve("mcp-gate-run", event.checkpointId, {
            checkpointId: event.checkpointId,
            decision: "modified",
            modifiedArgs: { outputFilename: "gated.gpkg", targetFormat: "gpkg" },
          });
        }
      },
    });
    const result = await server.callTool("gis_convert", {
      sourceHandle: "L1", outputFilename: "gated.shp", targetFormat: "shp",
    });
    expect(result.isError).toBeUndefined();
    expect(events.some((event) => event.type === "checkpoint_requested" && event.kind === "risk_confirmation" && event.runId === "mcp-gate-run")).toBe(true);
    expect(events.some((event) => event.type === "checkpoint_resolved" && event.decision === "modified")).toBe(true);
    expect(events.some((event) => event.type === "tool_result" && event.summary.includes("gated.gpkg"))).toBe(true);
    expect(existsSync(path.join(scope.allowedOutputDir, "gated.gpkg"))).toBe(true);
    expect(existsSync(path.join(scope.allowedOutputDir, "gated.shp"))).toBe(false);
  }, 90_000);

  it("serves newline-delimited JSON-RPC over stdio framing", async () => {
    const scope = await makeScope("stdio");
    const input = new PassThrough();
    const output = new PassThrough();
    let text = "";
    output.on("data", (chunk) => { text += chunk.toString(); });
    const { close } = serveLocalGisMcpStdio({ scope, env }, input, output);
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }) + "\n");
    input.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    input.write(JSON.stringify({ jsonrpc: "2.0", id: 2, method: "ping" }) + "\n");
    input.end();
    await new Promise((resolve) => setTimeout(resolve, 100));
    close();
    const lines = text.trim().split(/\r?\n/).map((line) => JSON.parse(line));
    expect(lines).toHaveLength(2);
    expect(lines[0]).toMatchObject({ jsonrpc: "2.0", id: 1 });
    expect(lines[1]).toEqual({ jsonrpc: "2.0", id: 2, result: {} });
  });
});
