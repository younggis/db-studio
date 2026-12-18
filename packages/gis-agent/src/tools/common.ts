import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import {
  GdalService,
  PostgisPushdownError,
  RasterAnalysisService,
  SpatialAnalysisService,
  crsUnitOf,
  detectGisEncoding,
  findInvalidDbfUtf8Field,
  type AnalysisResult,
  type GdalOperationOptions,
  type GdalPostgresConnection,
  type GdalStructuredLog,
  type GisFieldMapping,
  type PostgisAnalysisOperation,
  type PostgisExecutorFactory,
  type PostgisPushdownTableRef,
  type SpatialPredicateName,
} from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import type {
  DatasetHandle,
  DatasetHandleId,
  EditableFieldSpec,
  RiskLevel,
  SessionScope,
} from "../types.js";
import { sanitizePreviewForModel } from "../context.js";
import type { GisToolRuntime, ToolOutcome } from "./contracts.js";

export const schema = (properties: Record<string, unknown>, required: string[] = []): Record<string, unknown> => ({
  type: "object",
  properties,
  ...(required.length ? { required } : {}),
  additionalProperties: false,
});

export const handleSchema = { type: "string", pattern: "^[LT][0-9]+$", description: "Dataset handle ID (e.g. L1 or T1)." };
export const fieldMappingsSchema = {
  type: "array",
  items: {
    type: "object",
    properties: {
      source: { type: "string" },
      target: { type: "string" },
      targetType: { type: "string", enum: ["string", "integer", "integer64", "real", "date", "time", "datetime"] },
      include: { type: "boolean" },
    },
    required: ["source", "target"],
    additionalProperties: false,
  },
};

export function requireString(args: Record<string, unknown>, key: string): string {
  const value = args[key];
  if (typeof value !== "string" || !value.trim()) throw new Error(`Argument '${key}' must be a non-empty string.`);
  return value.trim();
}

export function optionalString(args: Record<string, unknown>, key: string): string | undefined {
  const value = args[key];
  if (value === undefined || value === null || value === "") return undefined;
  if (typeof value !== "string") throw new Error(`Argument '${key}' must be a string.`);
  return value.trim();
}

export function optionalNumber(args: Record<string, unknown>, key: string): number | undefined {
  const value = args[key];
  if (value === undefined || value === null || value === "") return undefined;
  const number = Number(value);
  if (!Number.isFinite(number)) throw new Error(`Argument '${key}' must be a finite number.`);
  return number;
}

export function optionalBoolean(args: Record<string, unknown>, key: string): boolean | undefined {
  const value = args[key];
  if (value === undefined || value === null || value === "") return undefined;
  if (typeof value !== "boolean") throw new Error(`Argument '${key}' must be a boolean.`);
  return value;
}

export function stringArray(args: Record<string, unknown>, key: string, required = false): string[] {
  const value = args[key];
  if (value === undefined || value === null) {
    if (required) throw new Error(`Argument '${key}' must be a non-empty string array.`);
    return [];
  }
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string" || !item.trim())) {
    throw new Error(`Argument '${key}' must be a string array.`);
  }
  if (required && value.length === 0) throw new Error(`Argument '${key}' must be a non-empty string array.`);
  return value.map((item) => (item as string).trim());
}

export function arrayNumbers(args: Record<string, unknown>, key: string, required = false): number[] {
  const value = args[key];
  if (value === undefined || value === null) {
    if (required) throw new Error(`Argument '${key}' must be a non-empty number array.`);
    return [];
  }
  if (!Array.isArray(value)) throw new Error(`Argument '${key}' must be a number array.`);
  const numbers = value.map((item) => Number(item));
  if (numbers.some((item) => !Number.isFinite(item))) throw new Error(`Argument '${key}' must contain only finite numbers.`);
  if (required && numbers.length === 0) throw new Error(`Argument '${key}' must be a non-empty number array.`);
  return numbers;
}

export function fieldMappings(args: Record<string, unknown>): GisFieldMapping[] | undefined {
  const value = args.fieldMappings;
  if (value === undefined) return undefined;
  if (!Array.isArray(value)) throw new Error("Argument 'fieldMappings' must be an array.");
  return value.map((entry) => {
    if (!entry || typeof entry !== "object") throw new Error("Each field mapping must be an object.");
    const record = entry as Record<string, unknown>;
    const source = requireString(record, "source");
    const target = requireString(record, "target");
    const targetType = optionalString(record, "targetType") as GisFieldMapping["targetType"];
    const include = optionalBoolean(record, "include");
    return {
      source,
      target,
      ...(targetType ? { targetType } : {}),
      ...(include !== undefined ? { include } : {}),
    };
  });
}

export function resolveLocalHandle(ctx: GisToolRuntime, handleId: string): { handle: DatasetHandle; filePath: string } {
  const handle = ctx.guard.resolveHandle(handleId);
  if (handle.kind !== "local_file" && handle.kind !== "temp_layer") {
    throw new Error(`Handle ${handleId} is not a local file; this tool supports local files and temporary layers only.`);
  }
  const filePath = ctx.guard.resolveLocalPath(handleId);
  return { handle, filePath };
}

export function handleFromAnalysis(
  handleId: DatasetHandleId,
  outputPath: string,
  result: AnalysisResult,
): DatasetHandle {
  return {
    handleId,
    kind: "temp_layer",
    displayName: path.basename(outputPath),
    resolvedPath: path.resolve(outputPath),
    layerName: result.layerName,
    metadata: {
      driver: path.extname(outputPath).toLowerCase() === ".gpkg" ? "GPKG" : "Unknown",
      geometryType: result.geometryType ?? "Unknown",
      featureCount: result.featureCount ?? 0,
      crsCode: result.crs,
      crsUnit: crsUnitOf(result.crs),
      bbox: result.extent ? [result.extent.minX, result.extent.minY, result.extent.maxX, result.extent.maxY] : null,
      fields: result.fields.map((field) => ({
        name: field.name,
        type: field.type,
        ...(field.width !== undefined ? { width: field.width } : {}),
      })),
    },
  };
}

export async function createTempLayer(
  ctx: GisToolRuntime,
  toolName: string,
  run: (outputPath: string) => Promise<AnalysisResult>,
): Promise<{ handle: DatasetHandle; result: AnalysisResult }> {
  const handleId = ctx.guard.nextTempHandleId();
  const short = toolName.replace(/^gis_/, "").replace(/[^a-z0-9_]/gi, "_");
  const outputPath = ctx.guard.resolveTempPath(`${handleId}_${short}.gpkg`);
  const result = await run(outputPath);
  const handle = handleFromAnalysis(handleId, outputPath, result);
  ctx.guard.registerTempLayer(handle);
  return { handle, result };
}

export async function createTempRasterOutput(
  ctx: GisToolRuntime,
  toolName: string,
  run: (outputPath: string) => Promise<import("@db-studio/gis").GisRasterInfo>,
): Promise<{ handle: DatasetHandle; info: import("@db-studio/gis").GisRasterInfo }> {
  const handleId = ctx.guard.nextTempHandleId();
  const short = toolName.replace(/^gis_/, "").replace(/[^a-z0-9_]/gi, "_");
  const outputPath = ctx.guard.resolveTempPath(`${handleId}_${short}.tif`);
  const info = await run(outputPath);
  const handle = datasetHandleFromRasterInfo(handleId, "temp_layer", outputPath, info);
  ctx.guard.registerTempLayer(handle);
  return { handle, info };
}

export async function createTempVectorOutput(
  ctx: GisToolRuntime,
  toolName: string,
  suffix: string,
  run: (outputPath: string) => Promise<import("@db-studio/gis").GisDatasetInfo>,
  layerName?: string,
): Promise<{ handle: DatasetHandle; info: import("@db-studio/gis").GisDatasetInfo }> {
  const handleId = ctx.guard.nextTempHandleId();
  const short = toolName.replace(/^gis_/, "").replace(/[^a-z0-9_]/gi, "_");
  const outputPath = ctx.guard.resolveTempPath(`${handleId}_${short}${suffix}`);
  const info = await run(outputPath);
  const handle = datasetHandleFromInfo(handleId, "temp_layer", outputPath, info, layerName);
  ctx.guard.registerTempLayer(handle);
  return { handle, info };
}

export function outcomeFromRasterTemp(
  toolName: string,
  handle: DatasetHandle,
  info: import("@db-studio/gis").GisRasterInfo,
  extra: Record<string, unknown> = {},
  warnings: string[] = [],
): ToolOutcome {
  return {
    summary: `${toolName} 完成：生成 ${handle.handleId}（${path.basename(handle.resolvedPath!)}，${info.width}×${info.height}，${info.bandCount} 波段，CRS ${info.crs ?? "unknown"}）`,
    data: {
      outputHandle: handle.handleId,
      width: info.width,
      height: info.height,
      bandCount: info.bandCount,
      bands: info.bands,
      crs: info.crs,
      bbox: info.extent ? [info.extent.minX, info.extent.minY, info.extent.maxX, info.extent.maxY] : null,
      warnings,
      ...extra,
    },
    warnings,
    outputHandle: handle.handleId,
  };
}

export function outcomeFromVectorTemp(
  toolName: string,
  handle: DatasetHandle,
  info: import("@db-studio/gis").GisDatasetInfo,
  layerName: string | undefined,
  extra: Record<string, unknown> = {},
  warnings: string[] = [],
): ToolOutcome {
  const layer = (layerName ? info.layers.find((candidate) => candidate.name === layerName) : undefined) ?? info.layers[0];
  return {
    summary: `${toolName} 完成：生成 ${handle.handleId}（${path.basename(handle.resolvedPath!)}，${layer?.featureCount ?? "?"} 要素，CRS ${layer?.crs ?? "unknown"}）`,
    data: {
      outputHandle: handle.handleId,
      layerName: layer?.name ?? layerName ?? null,
      featureCount: layer?.featureCount ?? null,
      geometryType: layer?.geometryType ?? null,
      crs: layer?.crs ?? null,
      bbox: layer?.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
      fields: layer?.fields.map((field) => ({ name: field.name, type: field.type })) ?? [],
      warnings,
      ...extra,
    },
    warnings,
    outputHandle: handle.handleId,
  };
}

export function resolveRasterLocalHandle(ctx: GisToolRuntime, handleId: string): { handle: DatasetHandle; filePath: string } {
  const resolved = resolveLocalHandle(ctx, handleId);
  if (!isRasterHandle(resolved.handle)) throw new Error(`句柄 ${handleId} 不是栅格图层。`);
  return resolved;
}

export function resolveVectorLocalHandle(ctx: GisToolRuntime, handleId: string): { handle: DatasetHandle; filePath: string } {
  const resolved = resolveLocalHandle(ctx, handleId);
  if (isRasterHandle(resolved.handle)) throw new Error(`句柄 ${handleId} 是栅格图层；此工具需要矢量或点图层。`);
  return resolved;
}

export function outcomeFromTemp(toolName: string, handle: DatasetHandle, result: AnalysisResult, extra: Record<string, unknown> = {}): ToolOutcome {
  return {
    summary: `${toolName} 完成：生成 ${handle.handleId}（${path.basename(handle.resolvedPath!)}，${result.featureCount ?? "?"} 要素，CRS ${result.crs ?? "unknown"}）`,
    data: {
      outputHandle: handle.handleId,
      layerName: result.layerName,
      featureCount: result.featureCount,
      geometryType: result.geometryType,
      crs: result.crs,
      bbox: result.extent ? [result.extent.minX, result.extent.minY, result.extent.maxX, result.extent.maxY] : null,
      fields: result.fields.map((field) => ({ name: field.name, type: field.type })),
      warnings: result.warnings,
      ...extra,
    },
    warnings: result.warnings,
    outputHandle: handle.handleId,
  };
}

export function operationOptions(ctx: GisToolRuntime): GdalOperationOptions {
  return {
    signal: ctx.signal,
    onProgress: (percent) => ctx.onProgress?.(percent),
  };
}

export async function resolvePostgresConnection(ctx: GisToolRuntime, connectionId: string, schemaName?: string): Promise<GdalPostgresConnection> {
  ctx.guard.authorizeConnection(connectionId, "read_write", schemaName);
  if (!ctx.resolveConnection) throw new Error("凭据注入器不可用：Sidecar 未配置加密凭据解析器。");
  const connection = await ctx.resolveConnection(connectionId);
  if (!connection) throw new Error(`无法解析已授权连接 '${connectionId}' 的凭据。`);
  return connection;
}

export async function inspectHandle(handle: DatasetHandle, ctx: GisToolRuntime): Promise<Record<string, unknown>> {
  if (handle.kind === "postgis_table") {
    const connectionId = handle.connectionId;
    if (!connectionId || !handle.tableName) throw new Error(`Handle ${handle.handleId} lacks connectionId/tableName.`);
    ctx.guard.authorizeConnection(connectionId, "read_only", handle.schema);
    const connection = await ctx.resolveConnection?.(connectionId);
    if (!connection) throw new Error("凭据注入器不可用：无法读取 PostGIS 表元数据。");
    const layer = await ctx.gdal.inspectPostgresTable(`${handle.schema ?? "public"}.${handle.tableName}`, connection);
    return {
      handle: handle.handleId,
      source: "postgis_table",
      table: `${handle.schema ?? "public"}.${handle.tableName}`,
      geometryType: layer.geometryType,
      crs: layer.crs,
      featureCount: layer.featureCount,
      bbox: layer.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
      fields: layer.fields.map((field) => ({ name: field.name, type: field.type, width: field.width })),
    };
  }
  const { filePath } = resolveLocalHandle(ctx, handle.handleId);
  if (isRasterHandle(handle)) {
    const raster = await ctx.gdal.inspectRaster(filePath);
    return {
      handle: handle.handleId,
      source: "raster_file",
      driver: raster.driver,
      format: raster.format,
      width: raster.width,
      height: raster.height,
      bandCount: raster.bandCount,
      bands: raster.bands,
      crs: raster.crs,
      extent: raster.extent,
      bbox: raster.extent ? [raster.extent.minX, raster.extent.minY, raster.extent.maxX, raster.extent.maxY] : null,
      pixelSize: raster.pixelSize,
      fields: [],
      warnings: raster.warnings ?? [],
    };
  }
  const info = await ctx.gdal.inspect(filePath, { sourceEncoding: handle.metadata.encoding });
  const layer = handle.layerName
    ? info.layers.find((candidate) => candidate.name === handle.layerName) ?? info.layers[0]
    : info.layers[0];
  return {
    handle: handle.handleId,
    driver: info.driver,
    format: info.format,
    layer: layer?.name,
    layers: info.layers.map((entry) => entry.name),
    geometryType: layer?.geometryType ?? null,
    crs: layer?.crs ?? null,
    featureCount: layer?.featureCount ?? null,
    bbox: layer?.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
    fields: (layer?.fields ?? []).map((field) => ({ name: field.name, type: field.type, width: field.width })),
    encoding: info.encoding?.detectedEncoding ?? null,
    warnings: info.warnings ?? [],
  };
}

export const PREDICATES: SpatialPredicateName[] = ["intersects", "within", "contains", "crosses", "overlaps", "touches", "dwithin"];

export function resolvePredicate(args: Record<string, unknown>): SpatialPredicateName {
  const value = requireString(args, "predicate") as SpatialPredicateName;
  if (!PREDICATES.includes(value)) throw new Error(`predicate must be one of: ${PREDICATES.join(", ")}.`);
  return value;
}

export function aggregationsArg(args: Record<string, unknown>): Array<{ op: "count" | "sum" | "avg" | "min" | "max"; field?: string; alias?: string }> | undefined {
  const value = args.aggregations ?? args.metrics;
  if (value === undefined) return undefined;
  if (!Array.isArray(value)) throw new Error("aggregations/metrics must be an array.");
  return value.map((entry) => {
    if (!entry || typeof entry !== "object") throw new Error("Each aggregation must be an object with op/field/alias.");
    const record = entry as Record<string, unknown>;
    const op = requireString(record, "op") as "count" | "sum" | "avg" | "min" | "max";
    if (!["count", "sum", "avg", "min", "max"].includes(op)) throw new Error(`Unsupported aggregation op '${op}'.`);
    const field = optionalString(record, "field");
    const alias = optionalString(record, "alias");
    return { op, ...(field ? { field } : {}), ...(alias ? { alias } : {}) };
  });
}

export function csvCell(value: unknown): string {
  if (value === null || value === undefined) return "";
  const text = typeof value === "object" ? JSON.stringify(value) : String(value);
  return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}

export const MUTATING_EXTENSIONS = new Set([".shp", ".tab", ".kml"]);

export function convertFormat(args: Record<string, unknown>, sourceHandle: string): { extension: string; outputFilename: string } {
  const outputFilename = requireString(args, "outputFilename");
  const targetFormatRaw = optionalString(args, "targetFormat");
  let extension = path.extname(outputFilename).toLowerCase();
  if (targetFormatRaw) {
    const requested = targetFormatRaw.startsWith(".") ? targetFormatRaw.toLowerCase() : `.${targetFormatRaw.toLowerCase()}`;
    if (extension && extension !== requested) {
      throw new Error(`outputFilename extension '${extension}' does not match targetFormat '${requested}'.`);
    }
    extension = requested;
  }
  if (!extension) throw new Error(`targetFormat or an outputFilename extension is required for ${sourceHandle}.`);
  if (![".gpkg", ".geojson", ".shp", ".sqlite", ".kml", ".tab", ".csv", ".fgb", ".parquet", ".gml", ".gpx", ".mif", ".json"].includes(extension)) {
    throw new Error(`Unsupported output format '${extension}'.`);
  }
  const finalName = path.extname(outputFilename) ? outputFilename : `${outputFilename}${extension}`;
  return { extension, outputFilename: finalName };
}

export function collectHandleRefsFromArgs(value: unknown, output: string[]): void {
  if (Array.isArray(value)) {
    for (const item of value) collectHandleRefsFromArgs(item, output);
    return;
  }
  if (!value || typeof value !== "object") return;
  for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
    if (/handle/i.test(key) && key.toLowerCase() !== "outputhandle") {
      const items = Array.isArray(entry) ? entry : [entry];
      for (const item of items) {
        if (typeof item === "string" && /^[LT]\d+$/.test(item)) output.push(item);
      }
    } else if (entry && typeof entry === "object" && !Array.isArray(entry)) {
      collectHandleRefsFromArgs(entry, output);
    }
  }
}
