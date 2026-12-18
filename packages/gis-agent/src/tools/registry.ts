import { isRasterHandle } from "../scope.js";
import type { AgentToolDefinition, DatasetHandle } from "../types.js";
import type { GisToolDescriptor, GisToolRuntime, ToolOutcome } from "./contracts.js";
import { collectHandleRefsFromArgs } from "./common.js";
import { buildToolDescriptors } from "./descriptors.js";
import { POSTGIS_PUSHDOWN_TOOL_MAP, maybeExecutePostgisTool } from "./postgis.js";

export function createGisToolRegistry(extraTools: readonly GisToolDescriptor[] = []): GisToolRegistry {
  return new GisToolRegistry(extraTools);
}

export class GisToolRegistry {
  private readonly tools = new Map<string, GisToolDescriptor>();

  constructor(extraTools: readonly GisToolDescriptor[] = []) {
    for (const descriptor of buildToolDescriptors()) this.register(descriptor);
    for (const descriptor of extraTools) this.register(descriptor);
  }

  /**
   * Registers a custom/plugin tool. Names must stay inside the gis_* namespace
   * and may only override an existing tool when `replace` is explicit.
   */
  register(tool: GisToolDescriptor, options: { replace?: boolean } = {}): void {
    if (!tool || typeof tool !== "object") throw new Error("GIS tool descriptor must be an object.");
    if (typeof tool.name !== "string" || !/^gis_[a-z][a-z0-9_]*$/.test(tool.name)) {
      throw new Error(`GIS tool name '${String(tool.name)}' must match /^gis_[a-z][a-z0-9_]*$/.`);
    }
    if (!["L1", "L2", "L3"].includes(tool.risk)) {
      throw new Error(`GIS tool '${tool.name}' has an invalid risk level.`);
    }
    if (typeof tool.description !== "string" || !tool.description.trim()) {
      throw new Error(`GIS tool '${tool.name}' requires a description.`);
    }
    if (typeof tool.execute !== "function") {
      throw new Error(`GIS tool '${tool.name}' requires an execute function.`);
    }
    if (this.tools.has(tool.name) && !options.replace) {
      throw new Error(`GIS tool '${tool.name}' is already registered; pass { replace: true } to override it.`);
    }
    const inputSchema = tool.inputSchema && typeof tool.inputSchema === "object" && !Array.isArray(tool.inputSchema)
      ? tool.inputSchema
      : { type: "object", properties: {}, additionalProperties: false };
    this.tools.set(tool.name, { ...tool, inputSchema });
  }

  unregister(name: string): boolean {
    return this.tools.delete(name);
  }

  list(): GisToolDescriptor[] {
    return [...this.tools.values()];
  }

  get(name: string): GisToolDescriptor | undefined {
    return this.tools.get(name);
  }

  has(name: string): boolean {
    return this.tools.has(name);
  }

  toOpenAiTools(): AgentToolDefinition[] {
    return this.list().map((tool) => ({
      type: "function",
      function: {
        name: tool.name,
        description: `${tool.description} [risk ${tool.risk}]`,
        parameters: tool.inputSchema,
      },
    }));
  }

  async execute(name: string, args: Record<string, unknown>, ctx: GisToolRuntime): Promise<ToolOutcome> {
    const tool = this.tools.get(name);
    if (!tool) throw new Error(`Tool '${name}' is not registered in the controlled GIS toolset.`);
    if (!RASTER_AWARE_TOOLS.has(name) && tool.rasterAware !== true) {
      const refs: string[] = [];
      collectHandleRefsFromArgs(args, refs);
      for (const ref of refs) {
        let handle: DatasetHandle;
        try { handle = ctx.guard.resolveHandle(ref); } catch { continue; }
        if (isRasterHandle(handle)) {
          throw new Error(`工具 '${name}' 仅支持矢量图层；栅格图层请使用 gis_inspect / gis_preview 查看元数据或使用 gis_clip 进行裁剪。`);
        }
      }
    }
    if (POSTGIS_PUSHDOWN_TOOL_MAP[name]) {
      const pushdown = await maybeExecutePostgisTool(name, args, ctx);
      if (pushdown) return pushdown;
    }
    return tool.execute(args, ctx);
  }
}

const RASTER_AWARE_TOOLS = new Set([
  "gis_inspect", "gis_preview", "gis_clip",
  "gis_raster_terrain", "gis_raster_contour", "gis_vector_to_raster",
  "gis_raster_resample", "gis_raster_mosaic", "gis_raster_reclassify",
  "gis_raster_to_polygon", "gis_zonal_statistics",
  "gis_extract_raster_values", "gis_interpolate_raster",
]);
