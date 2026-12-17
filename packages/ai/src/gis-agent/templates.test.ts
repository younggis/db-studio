import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { GdalService } from "@db-studio/gis";
import {
  BuiltinTsAgentEngine,
  TemplateError,
  buildScopeSummary,
  compilePipelineTemplate,
  createSessionScope,
  datasetHandleFromInfo,
  defaultTemplateInputMapping,
  instantiateTemplateStepArgs,
  templateInputHandleIds,
  validatePipelineTemplate,
  validateTemplateMapping,
  type AgentModelClient,
  type AgentRunEvent,
  type DatasetHandle,
  type DatasetHandleId,
  type GisPipelineTemplate,
  type PlanStepSummary,
  type SessionScope,
} from "./index.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-ai-templates-test-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

function fakeHandle(handleId: DatasetHandleId, displayName: string, overrides: Partial<DatasetHandle> = {}): DatasetHandle {
  return {
    handleId,
    kind: "local_file",
    displayName,
    resolvedPath: path.join(root, displayName),
    layerName: "layer",
    metadata: {
      driver: "GeoJSON",
      geometryType: "Polygon",
      featureCount: 2,
      crsCode: "EPSG:4326",
      crsUnit: "degree",
      bbox: [116, 39, 118, 40],
      fields: [{ name: "name", type: "String" }],
    },
    ...overrides,
  };
}

function makeScope(handles: DatasetHandle[]): SessionScope {
  return createSessionScope({
    sessionId: "tpl-session",
    activeInputs: handles,
    allowedOutputDir: path.join(root, "exports"),
  });
}

const completedPlan: PlanStepSummary[] = [
  { stepId: "step-1", title: "读取", toolName: "gis_inspect", risk: "L1", status: "completed", args: { handle: "L1" } },
  {
    stepId: "step-2", title: "裁剪", toolName: "gis_clip", risk: "L2", status: "completed",
    args: { inputHandle: "L1", maskHandle: "L2" }, inputHandles: ["L1", "L2"], outputHandle: "T1",
  },
  {
    stepId: "step-3", title: "缓冲", toolName: "gis_buffer", risk: "L2", status: "completed",
    args: { sourceHandle: "T1", distanceMeters: 1500 }, inputHandles: ["T1"], outputHandle: "T2",
  },
  {
    stepId: "step-4", title: "导出", toolName: "gis_convert", risk: "L3", status: "completed",
    args: { sourceHandle: "T2", outputFilename: "roads.gpkg", targetFormat: "gpkg" }, inputHandles: ["T2"],
  },
];

describe("Pipeline template compilation and validation", () => {
  it("compiles only completed steps into a handle-based reusable template without local paths", () => {
    const scope = makeScope([fakeHandle("L1", "roads.geojson"), fakeHandle("L2", "districts.geojson")]);
    const template = compilePipelineTemplate({
      name: "裁剪后缓冲并导出",
      description: "标准 ETL 流程",
      sourceRunId: "run-1",
      plan: completedPlan,
      scope,
      id: "tpl-clip-buffer",
      createdAt: "2026-01-01T00:00:00.000Z",
    });
    expect(template).toMatchObject({
      version: 1,
      id: "tpl-clip-buffer",
      name: "裁剪后缓冲并导出",
      sourceRunId: "run-1",
      steps: expect.arrayContaining([
        expect.objectContaining({ toolName: "gis_clip", outputHandle: "T1", args: { inputHandle: "L1", maskHandle: "L2" } }),
        expect.objectContaining({ toolName: "gis_buffer", outputHandle: "T2", args: { sourceHandle: "T1", distanceMeters: 1500 } }),
      ]),
    });
    expect(template.inputs.map((input) => input.handleId)).toEqual(["L1", "L2"]);
    expect(template.inputs[0]).toMatchObject({ handleId: "L1", displayName: "roads.geojson", metadata: { geometryType: "Polygon", crsCode: "EPSG:4326" } });
    expect(template.inputs[0]).not.toHaveProperty("resolvedPath");
    expect(JSON.stringify(template)).not.toContain(root);
    expect(template.outputs).toEqual(["T2"]);
    expect(templateInputHandleIds(template)).toEqual(["L1", "L2"]);
    // Round-trip through persisted JSON validates identically.
    expect(validatePipelineTemplate(JSON.parse(JSON.stringify(template)))).toEqual(template);
  });

  it("rejects failed plans, non-gis tools, empty plans and secrets in args", () => {
    const scope = makeScope([fakeHandle("L1", "roads.geojson")]);
    expect(() => compilePipelineTemplate({
      name: "x", sourceRunId: "r", plan: [], scope,
    })).toThrow(expect.objectContaining({ code: "EMPTY_TEMPLATE" }));
    expect(() => compilePipelineTemplate({
      name: "x", sourceRunId: "r", scope,
      plan: [
        { stepId: "s1", title: "失败", toolName: "gis_clip", risk: "L2", status: "failed", args: { inputHandle: "L1" } },
        { stepId: "s2", title: "成功", toolName: "gis_inspect", risk: "L1", status: "completed", args: { handle: "L1" } },
      ],
    })).toThrow(expect.objectContaining({ code: "TEMPLATE_NOT_SUCCESSFUL" }));
    expect(() => compilePipelineTemplate({
      name: "x", sourceRunId: "r", scope,
      plan: [{ stepId: "s1", title: "越权", toolName: "shell", risk: "L3", status: "completed", args: { command: "whoami" } }],
    })).toThrow(expect.objectContaining({ code: "TEMPLATE_TOOL_REJECTED" }));
    expect(() => compilePipelineTemplate({
      name: "x", sourceRunId: "r", scope,
      plan: [{ stepId: "s1", title: "导出", toolName: "gis_convert", risk: "L3", status: "completed", args: { sourceHandle: "L1", password: "secret" } }],
    })).toThrow(expect.objectContaining({ code: "TEMPLATE_SECRET_REJECTED" }));
    expect(() => compilePipelineTemplate({
      name: "x", sourceRunId: "r", scope,
      plan: [{ stepId: "s1", title: "无输入", toolName: "gis_inspect", risk: "L1", status: "completed", args: { handle: "L9" } }],
    })).toThrow(expect.objectContaining({ code: "UNKNOWN_INPUT_HANDLE" }));
  });

  it("validates tampered template JSON on load", () => {
    const scope = makeScope([fakeHandle("L1", "roads.geojson"), fakeHandle("L2", "mask.geojson")]);
    const template = compilePipelineTemplate({ name: "裁剪", sourceRunId: "r", plan: completedPlan, scope });
    expect(() => validatePipelineTemplate({ ...template, version: 2 })).toThrow(TemplateError);
    expect(() => validatePipelineTemplate({
      ...template,
      steps: [{ ...template.steps[0]!, toolName: "shell" }],
    })).toThrow(expect.objectContaining({ code: "TEMPLATE_TOOL_REJECTED" }));
    expect(() => validatePipelineTemplate({
      ...template,
      steps: [{ ...template.steps[0]!, args: { inputHandle: "L9" } }],
    })).toThrow(/未声明的输入句柄/);
    expect(() => validatePipelineTemplate({
      ...template,
      inputs: [],
    })).toThrow(/1-100 个输入句柄/);
  });

  it("maps template inputs to a new session and instantiates step args with sequential temp outputs", () => {
    const scope = makeScope([fakeHandle("L1", "roads.geojson"), fakeHandle("L2", "mask.geojson")]);
    const template = compilePipelineTemplate({ name: "裁剪", sourceRunId: "r", plan: completedPlan, scope });
    const newScope = makeScope([fakeHandle("L4", "new-roads.geojson"), fakeHandle("L5", "new-mask.geojson")]);
    const mapping = defaultTemplateInputMapping(template, newScope);
    expect(mapping).toEqual({ L1: "L4", L2: "L5" });
    validateTemplateMapping(template, newScope, mapping);
    const clipArgs = instantiateTemplateStepArgs(template, 1, mapping);
    expect(clipArgs).toEqual({ inputHandle: "L4", maskHandle: "L5" });
    // Prior temp output T1 must be mapped before the buffer step can be instantiated.
    expect(() => instantiateTemplateStepArgs(template, 2, mapping)).toThrow(expect.objectContaining({ code: "TEMPLATE_INPUT_MISSING" }));
    const bufferArgs = instantiateTemplateStepArgs(template, 2, { ...mapping, T1: "T7" });
    expect(bufferArgs).toEqual({ sourceHandle: "T7", distanceMeters: 1500 });
    expect(() => validateTemplateMapping(template, newScope, { L1: "L9", L2: "L5" })).toThrow(expect.objectContaining({ code: "TEMPLATE_INPUT_NOT_IN_SCOPE" }));
    const smallScope = makeScope([fakeHandle("L1", "one.geojson")]);
    expect(() => defaultTemplateInputMapping(template, smallScope)).toThrow(expect.objectContaining({ code: "TEMPLATE_INPUT_MISSING" }));
  });
});

describe.skipIf(!gdalAvailable)("Pipeline template replay through the controlled engine", () => {
  const polygons = path.join(root, "polys.geojson");
  const mask = path.join(root, "mask.geojson");
  const polygons2 = path.join(root, "polys2.geojson");
  const mask2 = path.join(root, "mask2.geojson");
  writeFileSync(polygons, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature", properties: { name: "A", zone: "north" },
      geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
    }],
  }));
  writeFileSync(mask, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature", properties: { id: 1 },
      geometry: { type: "Polygon", coordinates: [[[116.2, 39.2], [116.8, 39.2], [116.8, 39.8], [116.2, 39.8], [116.2, 39.2]]] },
    }],
  }));
  writeFileSync(polygons2, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature", properties: { name: "B", zone: "south" },
      geometry: { type: "Polygon", coordinates: [[[117, 39], [118, 39], [118, 40], [117, 40], [117, 39]]] },
    }],
  }));
  writeFileSync(mask2, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature", properties: { id: 2 },
      geometry: { type: "Polygon", coordinates: [[[117.2, 39.2], [117.9, 39.2], [117.9, 39.8], [117.2, 39.8], [117.2, 39.2]]] },
    }],
  }));

  async function liveScope(caseName: string, files: string[]): Promise<SessionScope> {
    const gdal = new GdalService(env);
    const handles: DatasetHandle[] = [];
    for (let index = 0; index < files.length; index += 1) {
      const file = path.resolve(files[index]!);
      handles.push(datasetHandleFromInfo(`L${index + 1}` as DatasetHandleId, "local_file", file, await gdal.inspect(file)));
    }
    return createSessionScope({
      sessionId: `tpl-${caseName}`,
      activeInputs: handles,
      allowedOutputDir: path.join(root, "exports", caseName),
    });
  }

  function collect(engine: BuiltinTsAgentEngine): { events: AgentRunEvent[]; dispose: () => void } {
    const events: AgentRunEvent[] = [];
    const dispose = engine.onEvent((event) => events.push(event));
    return { events, dispose };
  }

  it("saves a successful clip run as a template and replays it deterministically on new inputs", async () => {
    const scope = await liveScope("source", [polygons, mask]);
    let firstCall = true;
    const model: AgentModelClient = async () => {
      if (firstCall) {
        firstCall = false;
        return {
          content: "裁剪",
          toolCalls: [{
            id: "c1", type: "function",
            function: { name: "gis_clip", arguments: JSON.stringify({ inputHandle: "L1", maskHandle: "L2" }) },
          }],
        };
      }
      return { content: "完成", toolCalls: [] };
    };
    const engine = new BuiltinTsAgentEngine({ env, modelClient: model });
    const recorder = collect(engine);
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "裁剪",
      scopeSnapshot: buildScopeSummary(scope, { autoApproveTempSteps: true }),
      scope,
      autoApproveTempSteps: true,
    });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(engine.getRunSnapshot(runId).status).toBe("completed");
    const template = compilePipelineTemplate({
      name: "标准裁剪模板",
      description: "复用裁剪步骤",
      sourceRunId: runId,
      plan: engine.getRunSnapshot(runId).plan,
      scope,
      id: "tpl-clip-reuse",
    });
    expect(template.steps.map((step) => step.toolName)).toEqual(["gis_clip"]);
    expect(template.inputs.map((input) => input.handleId)).toEqual(["L1", "L2"]);
    expect(template.outputs).toContain("T1");

    const replayScope = await liveScope("replay", [polygons2, mask2]);
    let modelCalled = false;
    const replayEngine = new BuiltinTsAgentEngine({
      env,
      modelClient: async () => {
        modelCalled = true;
        throw new Error("Template replay must not call the language model");
      },
    });
    const replayEvents = collect(replayEngine);
    const { runId: replayRunId } = await replayEngine.startTemplateRun({
      sessionId: replayScope.sessionId,
      template,
      scope: replayScope,
      autoApproveTempSteps: true,
    });
    await replayEngine.waitForRun(replayRunId);
    replayEvents.dispose();
    expect(modelCalled).toBe(false);
    expect(replayEngine.getRunSnapshot(replayRunId).status).toBe("completed");
    const replayPlan = replayEngine.getRunSnapshot(replayRunId).plan;
    expect(replayPlan).toHaveLength(1);
    expect(replayPlan[0]).toMatchObject({ toolName: "gis_clip", status: "completed", outputHandle: "T1" });
    const output = replayScope.tempLayers.get("T1");
    expect(output?.resolvedPath && existsSync(output.resolvedPath)).toBe(true);
    expect(output?.metadata.featureCount).toBe(1);
    expect(replayEvents.events.some((event) => event.type === "run_completed")).toBe(true);
  }, 120_000);

  it("requires L3 confirmation during template replay and rejects writes when denied", async () => {
    const scope = await liveScope("l3-source", [polygons, mask]);
    const template: GisPipelineTemplate = {
      version: 1,
      id: "tpl-convert",
      name: "导出模板",
      createdAt: "2026-01-01T00:00:00.000Z",
      sourceRunId: "run-source",
      inputs: [{
        handleId: "L1",
        displayName: "polys.geojson",
        metadata: scope.activeInputs.get("L1")!.metadata,
      }],
      steps: [{
        index: 0,
        title: "导出 GeoPackage",
        toolName: "gis_convert",
        risk: "L3",
        args: { sourceHandle: "L1", outputFilename: "template-out.shp", targetFormat: "shp", sourceEncoding: "UTF-8" },
        inputHandles: ["L1"],
      }],
      outputs: [],
    };
    const targetScope = await liveScope("l3-run", [polygons2]);
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: async () => { throw new Error("model not used"); },
    });
    const recorder = collect(engine);
    const requested: Array<Extract<AgentRunEvent, { type: "checkpoint_requested" }>> = [];
    engine.onEvent((event) => {
      if (event.type !== "checkpoint_requested") return;
      requested.push(event);
      void engine.resolveCheckpoint(event.runId, event.checkpointId, {
        checkpointId: event.checkpointId,
        decision: "modified",
        modifiedArgs: { outputFilename: "template-out.gpkg", targetFormat: "gpkg" },
      });
    });
    const { runId } = await engine.startTemplateRun({ sessionId: targetScope.sessionId, template, scope: targetScope });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(requested).toHaveLength(1);
    expect(requested[0]).toMatchObject({ kind: "risk_confirmation" });
    expect((requested[0]!.warnings ?? []).join(" ")).toContain("Shapefile");
    expect((requested[0]!.warnings ?? []).join(" ")).toContain("GeoPackage");
    const exported = path.join(targetScope.allowedOutputDir, "template-out.gpkg");
    expect(existsSync(exported)).toBe(true);
    expect(existsSync(path.join(targetScope.allowedOutputDir, "template-out.shp"))).toBe(false);

    const deniedScope = await liveScope("l3-denied", [polygons2]);
    const deniedEngine = new BuiltinTsAgentEngine({
      env,
      modelClient: async () => { throw new Error("model not used"); },
    });
    const deniedRecorder = collect(deniedEngine);
    deniedEngine.onEvent((event) => {
      if (event.type === "checkpoint_requested") {
        void deniedEngine.resolveCheckpoint(event.runId, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "rejected",
        });
      }
    });
    const deniedRun = await deniedEngine.startTemplateRun({
      sessionId: deniedScope.sessionId,
      template: {
        ...template,
        id: "tpl-convert-denied",
        steps: [{ ...template.steps[0]!, args: { ...template.steps[0]!.args, outputFilename: "denied-out.gpkg", targetFormat: "gpkg" } }],
      },
      scope: deniedScope,
    });
    await deniedEngine.waitForRun(deniedRun.runId);
    deniedRecorder.dispose();
    expect(existsSync(path.join(deniedScope.allowedOutputDir, "denied-out.gpkg"))).toBe(false);
    expect(deniedEngine.getRunSnapshot(deniedRun.runId).status).toBe("failed");
    expect(deniedRecorder.events.some((event) => event.type === "run_failed" && /未完成/.test(event.error))).toBe(true);
  }, 120_000);
});
