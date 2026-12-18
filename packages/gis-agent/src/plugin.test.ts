import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import {
  GisAgentSessionManager,
  ScopeGuard,
  buildScopeSummary,
  createGisAgentPlugin,
  createGisToolRegistry,
  createSessionScope,
  type AgentModelClient,
  type AgentRunEvent,
  type GisToolDescriptor,
  type GisToolRuntime,
} from "./index.js";

const root = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-agent-plugin-test-"));
afterAll(async () => {
  await rm(root, { recursive: true, force: true });
});

function makeScope(handle?: { handleId: "L1" | "L2"; raster: boolean }) {
  const activeInputs = handle
    ? [{
      handleId: handle.handleId,
      kind: "local_file" as const,
      displayName: handle.raster ? "dem.tif" : "roads.geojson",
      resolvedPath: path.join(root, handle.raster ? "dem.tif" : "roads.geojson"),
      layerName: "layer",
      metadata: {
        driver: handle.raster ? "GeoTIFF" : "GeoJSON",
        geometryType: handle.raster ? "Raster" : "Polygon",
        featureCount: handle.raster ? 0 : 1,
        crsCode: "EPSG:4326",
        crsUnit: "degree" as const,
        bbox: [116, 39, 117, 40] as [number, number, number, number],
        fields: [],
        ...(handle.raster ? { raster: { width: 4, height: 4, bandCount: 1, bands: [] } } : {}),
      },
    }]
    : [];
  return createSessionScope({
    sessionId: `plugin-${Math.random().toString(36).slice(2)}`,
    activeInputs,
    allowedOutputDir: path.join(root, "exports"),
    sessionTempDir: path.join(root, "tmp"),
  });
}

const customTool: GisToolDescriptor = {
  name: "gis_custom_echo",
  description: "Echo a value for plugin extension tests.",
  risk: "L1",
  inputSchema: { type: "object", properties: { value: { type: "string" } }, required: ["value"] },
  async execute(args) {
    return { summary: `echo:${String(args.value)}`, data: { value: args.value }, warnings: [] };
  },
};

describe("GIS Agent plugin facade and extension points", () => {
  it("registers and validates custom gis_* tools", async () => {
    const registry = createGisToolRegistry([customTool]);
    expect(registry.has("gis_custom_echo")).toBe(true);
    expect(registry.has("gis_clip")).toBe(true);
    expect(() => registry.register(customTool)).toThrow(/already registered/);
    expect(() => registry.register({ ...customTool, name: "shell" })).toThrow(/must match/);
    expect(() => registry.register({ ...customTool, name: "gis_bad", risk: "L9" as never })).toThrow(/risk/);
    expect(registry.register(customTool, { replace: true })).toBeUndefined();
    expect(registry.unregister("gis_custom_echo")).toBe(true);
    expect(registry.has("gis_custom_echo")).toBe(false);

    const scope = makeScope();
    const ctx: GisToolRuntime = {
      scope,
      guard: new ScopeGuard(scope),
      gdal: {} as never,
      analysis: {} as never,
    };
    const withTool = createGisToolRegistry([customTool]);
    const outcome = await withTool.execute("gis_custom_echo", { value: "hello" }, ctx);
    expect(outcome.summary).toBe("echo:hello");
  });

  it("exposes plugin descriptor, engine/MCP factories and runtime tool registration", async () => {
    const plugin = createGisAgentPlugin({
      id: "host.gis",
      version: "1.2.3",
      dataDirectory: path.join(root, "plugin-data"),
      tools: [customTool],
    });
    const descriptor = plugin.describe();
    expect(descriptor).toMatchObject({
      id: "host.gis",
      version: "1.2.3",
      capabilities: { sessions: true, mcp: true, postgisPushdown: true, tools: true },
    });
    expect(descriptor.toolNames).toEqual(expect.arrayContaining(["gis_clip", "gis_raster_terrain", "gis_custom_echo"]));

    const mcp = plugin.createMcpServer({ scope: makeScope() });
    expect(mcp.toolsList().some((tool) => tool.name === "gis_custom_echo")).toBe(true);
    expect(mcp.toolsList().length).toBe(descriptor.toolCount);

    const scope = makeScope();
    const events: AgentRunEvent[] = [];
    const seenTools: string[] = [];
    const engine = plugin.createEngine({
      modelClient: async ({ tools }) => {
        seenTools.push(...tools.map((tool) => tool.function.name));
        return { content: "知识回答完成", toolCalls: [] };
      },
    });
    engine.onEvent((event) => events.push(event));
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "什么是 GeoPackage?",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    expect(engine.getRunSnapshot(runId).status).toBe("completed");
    expect(events.some((event) => event.type === "run_completed")).toBe(true);
    expect(seenTools).toEqual([]);
    await plugin.dispose();
  });

  it("injects a custom runtime factory and per-run model client override", async () => {
    const plugin = createGisAgentPlugin({ dataDirectory: path.join(root, "runtime") });
    const scope = makeScope();
    let runtimeCalls = 0;
    let perRunCalls = 0;
    let systemPromptSeen = "";
    const engine = plugin.createEngine({
      createRuntime: ({ scope: runScope }) => {
        runtimeCalls += 1;
        expect(runScope.sessionId).toBe(scope.sessionId);
        return { gdal: {} as never, analysis: {} as never };
      },
      systemPrompt: ({ defaultPrompt, toolNames }) => {
        expect(toolNames).toContain("gis_clip");
        return `CUSTOM_PROMPT\n${defaultPrompt}`;
      },
    });
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "per-run model",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      modelClient: async ({ messages }) => {
        perRunCalls += 1;
        systemPromptSeen = String(messages[0]?.content ?? "");
        return { content: "ok", toolCalls: [] };
      },
    });
    await engine.waitForRun(runId);
    expect(engine.getRunSnapshot(runId).status).toBe("completed");
    expect(runtimeCalls).toBe(1);
    expect(perRunCalls).toBe(1);
    expect(systemPromptSeen.startsWith("CUSTOM_PROMPT")).toBe(true);
    await plugin.dispose();
  });

  it("requires an injected model client instead of importing a provider", async () => {
    const plugin = createGisAgentPlugin({ dataDirectory: path.join(root, "no-model") });
    const scope = makeScope();
    const events: AgentRunEvent[] = [];
    const engine = plugin.createEngine();
    engine.onEvent((event) => events.push(event));
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "知识问答",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    expect(engine.getRunSnapshot(runId).status).toBe("failed");
    const failure = events.find((event) => event.type === "run_failed");
    expect(failure && failure.type === "run_failed" ? failure.error : "").toContain("AgentModelClient");
    await plugin.dispose();
  });

  it("runs a session standalone through the generic resolveModelClient adapter", async () => {
    const dataDirectory = path.join(root, "standalone-session");
    let resolved = 0;
    const manager = new GisAgentSessionManager({
      dataDirectory,
      resolveModelClient: async (modelId) => {
        resolved += 1;
        expect(modelId).toBe("model-a");
        const client: AgentModelClient = async ({ tools, config }) => {
          expect(config).toBeUndefined();
          expect(tools).toEqual([]);
          return { content: `独立运行完成 (${modelId})`, toolCalls: [] };
        };
        return client;
      },
    });
    await manager.createSession({ sessionId: "standalone" });
    const { runId } = await manager.startRun({ sessionId: "standalone", prompt: "介绍 GeoPackage", modelId: "model-a" });
    await manager.waitForRun(runId);
    expect(resolved).toBe(1);
    expect(manager.getRunSnapshot(runId).status).toBe("completed");
    expect(manager.getRunEvents(runId).some((event) => event.type === "run_completed")).toBe(true);
    await manager.dispose();
  });

  it("declares no dependency on the generic AI package", async () => {
    const packageDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
    const manifest = JSON.parse(await readFile(path.join(packageDir, "package.json"), "utf8")) as {
      name: string;
      dependencies?: Record<string, string>;
    };
    expect(manifest.name).toBe("@db-studio/gis-agent");
    expect(manifest.dependencies?.["@db-studio/ai"]).toBeUndefined();
    expect(existsSync(path.join(packageDir, "package.json"))).toBe(true);
  });
});
