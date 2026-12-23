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
export interface GisDatabaseTransferBridge {
    importToDatabase(input: {
        connectionId: string;
        sourceFile: string;
        schema?: string;
        tableName: string;
        mode?: "create" | "append" | "overwrite";
        sourceLayer?: string;
        sourceEncoding?: string;
        acceptGarbledText?: boolean;
        targetCrs?: string;
        replaceIncompleteUtf8Tails?: boolean;
        fieldMappings?: Array<{
            source: string;
            target: string;
            targetType?: string;
            targetWidth?: number;
        }>;
        makeValid?: boolean;
        createSpatialIndex?: boolean;
        signal?: AbortSignal;
        onProgress?: (percent: number) => void;
    }): Promise<{
        engine: string;
        table: string;
        status?: string;
        featureCount?: number | null;
        successfulFeatures?: number | null;
        failedFeatures?: number | null;
        warnings?: string[];
    }>;
    exportFromDatabase(input: {
        connectionId: string;
        schema?: string;
        table: string;
        outputPath: string;
        targetCrs?: string;
        targetLayerName?: string;
        fieldMappings?: Array<{
            source: string;
            target: string;
            targetType?: string;
            targetWidth?: number;
        }>;
        signal?: AbortSignal;
        onProgress?: (percent: number) => void;
    }): Promise<{
        engine: string;
        outputPath: string;
        featureCount?: number | null;
        crs?: string | null;
        warnings?: string[];
    }>;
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
    /** Host-injected multi-engine spatial DB import/export bridge (PostgreSQL, MySQL, MariaDB, SQL Server, Oracle, SQLite). */
    databaseTransfer?: GisDatabaseTransferBridge;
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