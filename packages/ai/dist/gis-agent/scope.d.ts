import { type GisDatasetInfo, type GisRasterInfo } from "@db-studio/gis";
import { type DatasetHandle, type DatasetHandleId, type SessionScope, type SessionScopeSummary } from "./types.js";
export declare class ScopeViolationError extends Error {
    readonly code: string;
    constructor(message: string, code: string);
}
/** Lists existing companion files that must stay whitelisted with the selected source. */
export declare function companionPathsFor(filePath: string): string[];
export declare function defaultAllowedOutputDir(inputFiles: readonly string[]): string;
/** Builds a DatasetHandle from GdalService.inspect output (resolvedPath is internal). */
export declare function datasetHandleFromInfo(handleId: DatasetHandleId, kind: DatasetHandle["kind"], filePath: string, info: GisDatasetInfo, layerName?: string): DatasetHandle;
export declare function datasetHandleFromRasterInfo(handleId: DatasetHandleId, kind: DatasetHandle["kind"], filePath: string, info: GisRasterInfo, layerName?: string): DatasetHandle;
export declare function isRasterHandle(handle: Pick<DatasetHandle, "metadata">): boolean;
export interface CreateScopeOptions {
    sessionId?: string;
    activeInputs?: DatasetHandle[];
    allowedOutputDir?: string;
    sessionTempDir?: string;
    authorizedConnections?: SessionScope["authorizedConnections"];
    allowOverwrite?: boolean;
}
export declare function createSessionScope(options?: CreateScopeOptions): SessionScope;
export declare function buildScopeSummary(scope: SessionScope, options?: {
    autoApproveTempSteps?: boolean;
}): SessionScopeSummary;
/**
 * Enforces the four ScopeGuard boundaries: input handle whitelist + GIS
 * companions, output sandbox + no-overwrite, authorized connection IDs, and
 * template-only SQL/command capability (no shell/fs tools registered).
 */
export declare class ScopeGuard {
    readonly scope: SessionScope;
    constructor(scope: SessionScope);
    resolveHandle(handleId: string): DatasetHandle;
    resolveLocalPath(handleId: string): string;
    assertReadableInputPath(candidatePath: string): string;
    assertPathWithin(root: string, candidate: string, label: string): string;
    assertOutputPathAllowed(candidatePath: string): string;
    /** Resolves an export filename/path inside allowedOutputDir with no-overwrite protection. */
    resolveExportPath(requested: string, options?: {
        allowOverwrite?: boolean;
        uniqueIfExists?: boolean;
    }): string;
    resolveTempPath(filename: string): string;
    nextTempHandleId(): DatasetHandleId;
    registerTempLayer(handle: DatasetHandle): void;
    authorizeConnection(connectionId: string, mode: "read_only" | "read_write", schema?: string): {
        mode: "read_only" | "read_write";
        allowedSchemas?: string[];
    };
    sanitizeLogText(text: string): string;
    redactArgs(value: unknown, depth?: number): unknown;
}
export declare function statSignature(filePath: string): string;
//# sourceMappingURL=scope.d.ts.map