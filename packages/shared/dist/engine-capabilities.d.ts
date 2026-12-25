import type { DatabaseEngine } from "./index.js";
/**
 * Preview row-count strategy aligned with `crates/storage-core::RowCountMode`.
 * - `exact-drain`: safe to drain the stream for an exact total row count (small/medium OLTP tables).
 * - `has-more-only`: stop immediately at preview cap and report `hasMore = true` (large OLAP / lake / search engines).
 */
export type RowCountMode = "exact-drain" | "has-more-only";
/**
 * Unified engine capability matrix aligned with `crates/storage-core::EngineCapabilities`.
 * Single source of truth for UI gating across the Web workbench.
 */
export interface EngineCapabilities {
    supportsVectorSearch: boolean;
    supportsGraphView: boolean;
    supportsSql: boolean;
    supportsDsl: boolean;
    supportsRowEdit: boolean;
    supportsDdlDesigner: boolean;
    supportsGisImport: boolean;
    supportsGisExport: boolean;
    supportsSpatialIndex: boolean;
    supportsBackupSql: boolean;
    supportsSchemaSync: boolean;
    supportsDataSync: boolean;
    supportsServerCancel: boolean;
    rowCountMode: RowCountMode;
}
export declare function getEngineCapabilities(engine: DatabaseEngine): EngineCapabilities;
export declare function getEngineDisplayName(engine: DatabaseEngine): string;
export declare function getEngineDefaultPort(engine: DatabaseEngine): number | null;
//# sourceMappingURL=engine-capabilities.d.ts.map