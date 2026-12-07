import type { DatabaseEngine } from "@db-studio/shared";
import { createToolChatCompletion, type ChatToolDefinition } from "./provider.js";
import type { ChatModelConfig, SchemaTable, SqlAssistantTask } from "./types.js";
export interface SchemaTableSummary {
    schema: string;
    name: string;
    type: "table" | "view";
    comment?: string | null;
}
export interface SchemaTableDetailResult {
    table: SchemaTable;
    totalColumns: number;
    truncatedColumns: boolean;
}
/**
 * Strictly read-only metadata explorer exposed to the LLM via Tool Calling.
 * Never executes arbitrary SQL or reads business rows.
 */
export interface SchemaExplorer {
    listSchemas(): Promise<string[]>;
    searchTables(args: {
        keyword?: string;
        schema?: string;
        limit?: number;
    }): Promise<{
        tables: SchemaTableSummary[];
        totalMatched: number;
    }>;
    getTableColumns(args: {
        schema: string;
        table: string;
        columnKeyword?: string;
        maxColumns?: number;
    }): Promise<SchemaTableDetailResult | null>;
}
export interface ExploreSchemaParams {
    engine: DatabaseEngine;
    database: string;
    schemas: string[];
    task: SqlAssistantTask;
    request: string;
    selectedSql?: string;
    pinnedTables?: SchemaTable[];
}
export interface ExploreSchemaResult {
    tables: SchemaTable[];
    toolTrace: string[];
    unsupportedTools?: boolean;
}
export declare const SCHEMA_EXPLORATION_TOOLS: ChatToolDefinition[];
/** Ranks and narrows columns of a wide table while always preserving PKs, FKs, and spatial columns. */
export declare function filterWideTableColumns(table: SchemaTable, columnKeyword?: string, maxColumns?: number): SchemaTableDetailResult;
export declare function exploreSchemaWithTools(config: ChatModelConfig, params: ExploreSchemaParams, explorer: SchemaExplorer, options?: {
    signal?: AbortSignal;
    maxRounds?: number;
    maxToolCalls?: number;
    maxTables?: number;
    onStatus?: (status: string) => void;
    completeFn?: typeof createToolChatCompletion;
}): Promise<ExploreSchemaResult>;
//# sourceMappingURL=schema-tools.d.ts.map