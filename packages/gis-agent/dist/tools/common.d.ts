import { type AnalysisResult, type GdalOperationOptions, type GdalPostgresConnection, type GisFieldMapping, type SpatialPredicateName } from "@db-studio/gis";
import type { DatasetHandle, DatasetHandleId } from "../types.js";
import type { GisToolRuntime, ToolOutcome } from "./contracts.js";
export declare const schema: (properties: Record<string, unknown>, required?: string[]) => Record<string, unknown>;
export declare const handleSchema: {
    type: string;
    pattern: string;
    description: string;
};
export declare const fieldMappingsSchema: {
    type: string;
    items: {
        type: string;
        properties: {
            source: {
                type: string;
            };
            target: {
                type: string;
            };
            targetType: {
                type: string;
                enum: string[];
            };
            include: {
                type: string;
            };
        };
        required: string[];
        additionalProperties: boolean;
    };
};
export declare function requireString(args: Record<string, unknown>, key: string): string;
export declare function optionalString(args: Record<string, unknown>, key: string): string | undefined;
export declare function optionalNumber(args: Record<string, unknown>, key: string): number | undefined;
export declare function optionalBoolean(args: Record<string, unknown>, key: string): boolean | undefined;
export declare function stringArray(args: Record<string, unknown>, key: string, required?: boolean): string[];
export declare function arrayNumbers(args: Record<string, unknown>, key: string, required?: boolean): number[];
export declare function fieldMappings(args: Record<string, unknown>): GisFieldMapping[] | undefined;
export declare function resolveLocalHandle(ctx: GisToolRuntime, handleId: string): {
    handle: DatasetHandle;
    filePath: string;
};
export declare function handleFromAnalysis(handleId: DatasetHandleId, outputPath: string, result: AnalysisResult): DatasetHandle;
export declare function createTempLayer(ctx: GisToolRuntime, toolName: string, run: (outputPath: string) => Promise<AnalysisResult>): Promise<{
    handle: DatasetHandle;
    result: AnalysisResult;
}>;
export declare function createTempRasterOutput(ctx: GisToolRuntime, toolName: string, run: (outputPath: string) => Promise<import("@db-studio/gis").GisRasterInfo>): Promise<{
    handle: DatasetHandle;
    info: import("@db-studio/gis").GisRasterInfo;
}>;
export declare function createTempVectorOutput(ctx: GisToolRuntime, toolName: string, suffix: string, run: (outputPath: string) => Promise<import("@db-studio/gis").GisDatasetInfo>, layerName?: string): Promise<{
    handle: DatasetHandle;
    info: import("@db-studio/gis").GisDatasetInfo;
}>;
export declare function outcomeFromRasterTemp(toolName: string, handle: DatasetHandle, info: import("@db-studio/gis").GisRasterInfo, extra?: Record<string, unknown>, warnings?: string[]): ToolOutcome;
export declare function outcomeFromVectorTemp(toolName: string, handle: DatasetHandle, info: import("@db-studio/gis").GisDatasetInfo, layerName: string | undefined, extra?: Record<string, unknown>, warnings?: string[]): ToolOutcome;
export declare function resolveRasterLocalHandle(ctx: GisToolRuntime, handleId: string): {
    handle: DatasetHandle;
    filePath: string;
};
export declare function resolveVectorLocalHandle(ctx: GisToolRuntime, handleId: string): {
    handle: DatasetHandle;
    filePath: string;
};
export declare function outcomeFromTemp(toolName: string, handle: DatasetHandle, result: AnalysisResult, extra?: Record<string, unknown>): ToolOutcome;
export declare function operationOptions(ctx: GisToolRuntime): GdalOperationOptions;
export declare function resolvePostgresConnection(ctx: GisToolRuntime, connectionId: string, schemaName?: string): Promise<GdalPostgresConnection>;
export declare function inspectHandle(handle: DatasetHandle, ctx: GisToolRuntime): Promise<Record<string, unknown>>;
export declare const PREDICATES: SpatialPredicateName[];
export declare function resolvePredicate(args: Record<string, unknown>): SpatialPredicateName;
export declare function aggregationsArg(args: Record<string, unknown>): Array<{
    op: "count" | "sum" | "avg" | "min" | "max";
    field?: string;
    alias?: string;
}> | undefined;
export declare function csvCell(value: unknown): string;
export declare const MUTATING_EXTENSIONS: Set<string>;
export declare function convertFormat(args: Record<string, unknown>, sourceHandle: string): {
    extension: string;
    outputFilename: string;
};
export declare function collectHandleRefsFromArgs(value: unknown, output: string[]): void;
//# sourceMappingURL=common.d.ts.map