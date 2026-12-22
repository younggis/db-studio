import type { DatabaseEngine } from "./index.js";
export type ExplainMode = "none" | "structured-tree" | "text-only" | "document-profile";
export type RbacSupportLevel = "none" | "full-sql-rbac" | "read-only-or-limited";
export type EnvironmentTag = "prod" | "staging" | "test" | "dev" | "local";
export interface SupportedObjectFlags {
    materializedViews: boolean;
    sequences: boolean;
    triggers: boolean;
    procedures: boolean;
    functions: boolean;
    packages: boolean;
}
export interface CommercialCapabilities {
    explainMode: ExplainMode;
    supportsManualTx: boolean;
    supportsSessionMonitor: boolean;
    supportsKillQuery: boolean;
    supportsSqlInsertExport: boolean;
    supportsForeignKeys: boolean;
    rbacLevel: RbacSupportLevel;
    supportedObjects: SupportedObjectFlags;
}
export declare function getCommercialCapabilities(engine: DatabaseEngine): CommercialCapabilities;
//# sourceMappingURL=commercial-capabilities.d.ts.map