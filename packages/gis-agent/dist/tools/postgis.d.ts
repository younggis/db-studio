import { type PostgisAnalysisOperation, type PostgisPushdownTableRef } from "@db-studio/gis";
import type { DatasetHandle } from "../types.js";
import type { GisToolRuntime, ToolOutcome } from "./contracts.js";
export declare const POSTGIS_PUSHDOWN_TOOL_MAP: Record<string, {
    operation: PostgisAnalysisOperation;
    handleIds: (args: Record<string, unknown>) => string[];
    compileArgs: (args: Record<string, unknown>) => Record<string, unknown>;
}>;
export declare const POSTGIS_OUTPUT_SCHEMA_PROPERTIES: {
    outputMode: {
        type: string;
        enum: string[];
        description: string;
    };
    outputTable: {
        type: string;
        description: string;
    };
    outputSchema: {
        type: string;
        description: string;
    };
};
export declare function postgisTableRef(handle: DatasetHandle): PostgisPushdownTableRef;
export declare function maybeExecutePostgisTool(toolName: string, args: Record<string, unknown>, ctx: GisToolRuntime): Promise<ToolOutcome | undefined>;
export declare function executePostgisTool(toolName: string, args: Record<string, unknown>, ctx: GisToolRuntime, mapping: (typeof POSTGIS_PUSHDOWN_TOOL_MAP)[string]): Promise<ToolOutcome>;
//# sourceMappingURL=postgis.d.ts.map