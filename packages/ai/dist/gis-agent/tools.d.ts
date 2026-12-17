import { GdalService, SpatialAnalysisService, type AnalysisResult, type GdalPostgresConnection, type PostgisExecutorFactory } from "@db-studio/gis";
import type { ChatToolDefinition } from "../provider.js";
import { ScopeGuard } from "./scope.js";
import type { DatasetHandle, DatasetHandleId, EditableFieldSpec, RiskLevel, SessionScope } from "./types.js";
export interface AgentToolLog {
    timestamp: string;
    level: "debug" | "info" | "warn" | "error";
    source: "agent" | "gdal" | "sql" | "guard";
    text: string;
    sql?: string;
}
export interface GisToolRuntime {
    scope: SessionScope;
    guard: ScopeGuard;
    gdal: GdalService;
    analysis: SpatialAnalysisService;
    signal?: AbortSignal;
    onProgress?: (percent: number, info?: {
        processedFeatures?: number;
        message?: string;
    }) => void;
    emitLog?: (entry: AgentToolLog) => void;
    resolveConnection?: (connectionId: string) => Promise<GdalPostgresConnection | undefined>;
    /** Host-injected factory creating a credential-bound PostGIS query executor. */
    createPostgisExecutor?: PostgisExecutorFactory;
}
export interface ToolOutcome {
    summary: string;
    data: Record<string, unknown>;
    warnings: string[];
    outputHandle?: DatasetHandleId;
    /** Absolute path for L3 persisted artifacts; UI uses it for result links. */
    outputPath?: string;
    artifact?: DatasetHandle;
}
export interface GisToolDescriptor {
    name: string;
    description: string;
    risk: RiskLevel;
    riskForArgs?: (args: Record<string, unknown>) => RiskLevel;
    inputSchema: Record<string, unknown>;
    editableFields?: (args: Record<string, unknown>, scope: SessionScope) => EditableFieldSpec[];
    execute: (args: Record<string, unknown>, ctx: GisToolRuntime) => Promise<ToolOutcome>;
}
declare function handleFromAnalysis(handleId: DatasetHandleId, outputPath: string, result: AnalysisResult): DatasetHandle;
export declare function createGisToolRegistry(): GisToolRegistry;
export declare class GisToolRegistry {
    private readonly tools;
    constructor();
    list(): GisToolDescriptor[];
    get(name: string): GisToolDescriptor | undefined;
    has(name: string): boolean;
    toOpenAiTools(): ChatToolDefinition[];
    execute(name: string, args: Record<string, unknown>, ctx: GisToolRuntime): Promise<ToolOutcome>;
}
export { handleFromAnalysis as datasetHandleFromAnalysisResult };
//# sourceMappingURL=tools.d.ts.map