import type { AgentToolMessage } from "./types.js";
/** Replaces a geometry value with a lightweight, coordinate-free summary. */
export declare function summarizeGeometry(value: unknown): string;
export interface ModelSanitizeOptions {
    maxStringLength?: number;
    maxArrayLength?: number;
    maxDepth?: number;
}
/** Recursively redacts secrets, strips geometry coordinates and truncates long values for LLM context. */
export declare function sanitizeValueForModel(value: unknown, options?: ModelSanitizeOptions, depth?: number): unknown;
/** Keeps only a small attribute sample and strips geometry payloads for model context. */
export declare function sanitizePreviewForModel(preview: Record<string, unknown>, maxRows?: number): Record<string, unknown>;
/** Preserves the structured garbled-text issue for model-driven confirmation retries. */
export declare function serializeToolError(error: unknown, message: string): string;
/**
 * After `maxRounds` tool rounds, older tool outputs are folded into compact
 * summaries that retain handle IDs, CRS and warnings while preserving the
 * assistant/tool call structure required by OpenAI-compatible APIs.
 */
export declare function trimToolHistory(messages: AgentToolMessage[], maxRounds?: number): AgentToolMessage[];
/** Produces a short system prompt describing the active session scope without local paths. */
export declare function buildScopeContext(scope: {
    activeInputs: Array<{
        handleId: string;
        displayName: string;
        metadata: {
            driver: string;
            geometryType: string;
            featureCount: number;
            crsCode: string | null;
            crsUnit: string;
            bbox: [number, number, number, number] | null;
            fields: Array<{
                name: string;
                type: string;
            }>;
        };
    }>;
    tempLayers: Array<{
        handleId: string;
        displayName: string;
        metadata: {
            driver: string;
            geometryType: string;
            featureCount: number;
            crsCode: string | null;
            crsUnit: string;
            bbox: [number, number, number, number] | null;
            fields: Array<{
                name: string;
                type: string;
            }>;
        };
    }>;
    authorizedConnections: Record<string, {
        mode: string;
        allowedSchemas?: string[];
    }>;
    allowOverwrite: boolean;
    allowedOutputDir: string;
    sessionTempDir: string;
}): string;
//# sourceMappingURL=context.d.ts.map