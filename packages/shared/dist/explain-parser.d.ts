import type { ExplainMode } from "./commercial-capabilities.js";
export interface ExplainNode {
    operation: string;
    relation?: string;
    estimatedRows?: number;
    actualRows?: number;
    totalCost?: number;
    actualTimeMs?: number;
    warning?: string;
    children: ExplainNode[];
}
export interface ExplainPlan {
    mode: ExplainMode;
    summary: string;
    rootNodes: ExplainNode[];
    warnings: string[];
    rawText: string;
}
export declare function parsePostgresExplainJson(jsonStr: string): ExplainPlan;
export declare function parseMysqlExplainJson(jsonStr: string): ExplainPlan;
//# sourceMappingURL=explain-parser.d.ts.map