import type { GdalService, GdalPostgresConnection, PostgisExecutorFactory, SpatialAnalysisService } from "@db-studio/gis";
import type { ScopeGuard } from "../scope.js";
import type { DatasetHandle, DatasetHandleId, EditableFieldSpec, RiskLevel, SessionScope } from "../types.js";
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
    /** Set true when a plugin tool intentionally accepts raster handles. */
    rasterAware?: boolean;
    editableFields?: (args: Record<string, unknown>, scope: SessionScope) => EditableFieldSpec[];
    execute: (args: Record<string, unknown>, ctx: GisToolRuntime) => Promise<ToolOutcome>;
}
//# sourceMappingURL=contracts.d.ts.map