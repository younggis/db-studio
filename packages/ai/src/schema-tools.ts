import type { DatabaseEngine } from "@db-studio/shared";
import { schemaTableKey } from "@db-studio/shared/schema-table-key";
import {
  AiProviderError,
  createToolChatCompletion,
  type ChatToolDefinition,
  type ChatToolMessage,
} from "./provider.js";
import type { ChatModelConfig, SchemaColumn, SchemaTable, SqlAssistantTask } from "./types.js";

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
  searchTables(args: { keyword?: string; schema?: string; limit?: number }): Promise<{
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

export const SCHEMA_EXPLORATION_TOOLS: ChatToolDefinition[] = [
  {
    type: "function",
    function: {
      name: "list_schemas",
      description: "List available schemas in the current database.",
      parameters: {
        type: "object",
        properties: {},
        additionalProperties: false,
      },
    },
  },
  {
    type: "function",
    function: {
      name: "search_tables",
      description:
        "Search tables and views by keyword in table name or comment. Use short English or Chinese keywords; call multiple times with different keywords if needed.",
      parameters: {
        type: "object",
        properties: {
          keyword: {
            type: "string",
            description: "Optional keyword or substring to match table name or comment. Omit to list top tables.",
          },
          schema: {
            type: "string",
            description: "Optional schema name to narrow the search.",
          },
          limit: {
            type: "integer",
            description: "Maximum number of matching tables to return (1-40, default 20).",
          },
        },
        additionalProperties: false,
      },
    },
  },
  {
    type: "function",
    function: {
      name: "get_table_columns",
      description:
        "Fetch column names, data types, primary keys, foreign keys, and comments for a specific table. For wide tables (50+ columns), pass column_keyword to filter relevant columns while always keeping primary/foreign/spatial keys.",
      parameters: {
        type: "object",
        properties: {
          schema: {
            type: "string",
            description: "Exact schema name of the table.",
          },
          table: {
            type: "string",
            description: "Exact table or view name.",
          },
          column_keyword: {
            type: "string",
            description: "Optional keyword to filter columns on wide tables.",
          },
        },
        required: ["schema", "table"],
        additionalProperties: false,
      },
    },
  },
];

/** Ranks and narrows columns of a wide table while always preserving PKs, FKs, and spatial columns. */
export function filterWideTableColumns(
  table: SchemaTable,
  columnKeyword?: string,
  maxColumns = 60,
): SchemaTableDetailResult {
  const totalColumns = table.columns.length;
  if (totalColumns <= maxColumns && !columnKeyword?.trim()) {
    return { table, totalColumns, truncatedColumns: false };
  }
  const fkCols = new Set(
    (table.foreignKeys ?? []).flatMap((fk) => fk.columns.map((c) => c.toLowerCase())),
  );
  const tokens = (columnKeyword ?? "")
    .toLowerCase()
    .split(/[\s,，;；]+/)
    .filter(Boolean);

  const essential: SchemaColumn[] = [];
  const matched: SchemaColumn[] = [];
  const rest: SchemaColumn[] = [];

  for (const col of table.columns) {
    const lowerName = col.name.toLowerCase();
    const lowerComment = (col.comment ?? "").toLowerCase();
    const isEssential = col.primaryKey || fkCols.has(lowerName) || Boolean(col.spatial);
    const isMatch = tokens.length > 0 && tokens.some((tok) => lowerName.includes(tok) || lowerComment.includes(tok));
    if (isEssential) essential.push(col);
    else if (isMatch) matched.push(col);
    else rest.push(col);
  }

  const kept: SchemaColumn[] = [];
  const seen = new Set<string>();
  const push = (col: SchemaColumn) => {
    if (kept.length >= maxColumns || seen.has(col.name)) return;
    seen.add(col.name);
    kept.push(col);
  };
  for (const col of essential) push(col);
  for (const col of matched) push(col);
  for (const col of rest) push(col);

  return {
    table: { ...table, columns: kept },
    totalColumns,
    truncatedColumns: kept.length < totalColumns,
  };
}

function mergeSchemaTables(existing: SchemaTable | undefined, incoming: SchemaTable): SchemaTable {
  if (!existing) return incoming;
  const cols = new Map<string, SchemaColumn>();
  for (const col of existing.columns) cols.set(col.name, col);
  for (const col of incoming.columns) cols.set(col.name, col);
  return {
    ...incoming,
    columns: Array.from(cols.values()),
    foreignKeys: incoming.foreignKeys?.length ? incoming.foreignKeys : existing.foreignKeys,
  };
}

function parseArgs(raw: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}

export async function exploreSchemaWithTools(
  config: ChatModelConfig,
  params: ExploreSchemaParams,
  explorer: SchemaExplorer,
  options: {
    signal?: AbortSignal;
    maxRounds?: number;
    maxToolCalls?: number;
    maxTables?: number;
    onStatus?: (status: string) => void;
    completeFn?: typeof createToolChatCompletion;
  } = {},
): Promise<ExploreSchemaResult> {
  const maxRounds = options.maxRounds ?? 5;
  const maxToolCalls = options.maxToolCalls ?? 12;
  const maxTables = options.maxTables ?? 8;
  const complete = options.completeFn ?? createToolChatCompletion;

  const discovered = new Map<string, SchemaTable>();
  for (const pinned of params.pinnedTables ?? []) {
    discovered.set(schemaTableKey(pinned.schema, pinned.name), pinned);
  }

  const toolTrace: string[] = [];
  const systemPrompt = [
    "You are a read-only database schema discovery agent.",
    `Target engine: ${params.engine}, database: ${params.database}, default schemas: ${params.schemas.join(", ") || "(all)"}.`,
    "Your ONLY job in this phase is to find the exact tables and columns needed for the user's SQL task using the provided read-only metadata tools.",
    "1. Call search_tables with concise keywords (English and/or Chinese) to locate candidate tables.",
    "2. Call get_table_columns ONLY on the most relevant tables (at most 8 tables). On wide tables, pass column_keyword to find specific fields.",
    "3. Once you have inspected the required tables and columns, reply with a short plain summary (no tool calls) so the SQL generator can produce the final SQL.",
    "Never invent table or column names. Never attempt to execute SQL.",
  ].join("\n");

  const userPayload = JSON.stringify({
    task: params.task,
    request: params.request.slice(0, 4_000),
    selectedSql: params.selectedSql?.slice(0, 4_000) || undefined,
    schemas: params.schemas,
    alreadyLoadedTables: (params.pinnedTables ?? []).map((t) => `${t.schema}.${t.name}`),
  });

  const messages: ChatToolMessage[] = [
    { role: "system", content: systemPrompt },
    { role: "user", content: userPayload },
  ];

  let totalCalls = 0;

  for (let round = 0; round < maxRounds; round += 1) {
    if (options.signal?.aborted) throw new AiProviderError("模型请求已取消。", "cancelled");
    let reply;
    try {
      reply = await complete(config, messages, SCHEMA_EXPLORATION_TOOLS, {
        signal: options.signal,
        disableThinking: true,
      });
    } catch (error) {
      if (error instanceof AiProviderError && error.code === "unsupported_tools") {
        return {
          tables: Array.from(discovered.values()).slice(0, maxTables),
          toolTrace,
          unsupportedTools: true,
        };
      }
      throw error;
    }

    if (!reply.toolCalls.length) {
      break;
    }

    messages.push({
      role: "assistant",
      content: reply.content || null,
      tool_calls: reply.toolCalls,
    });

    for (const call of reply.toolCalls) {
      if (options.signal?.aborted) throw new AiProviderError("模型请求已取消。", "cancelled");
      if (totalCalls >= maxToolCalls) {
        messages.push({
          role: "tool",
          tool_call_id: call.id,
          content: JSON.stringify({ error: "已达到本次按需探查的工具调用上限，请基于已获取的表结构结束探查。" }),
        });
        continue;
      }
      totalCalls += 1;
      const args = parseArgs(call.function.arguments);
      let toolOutput: unknown;
      try {
        if (call.function.name === "list_schemas") {
          options.onStatus?.("正在获取可用 Schema 列表…");
          const schemas = await explorer.listSchemas();
          toolTrace.push(`list_schemas() -> ${schemas.length} 个 Schema`);
          toolOutput = { schemas: schemas.slice(0, 100) };
        } else if (call.function.name === "search_tables") {
          const keyword = typeof args.keyword === "string" ? args.keyword.trim().slice(0, 120) : undefined;
          const schema = typeof args.schema === "string" ? args.schema.trim().slice(0, 128) : undefined;
          const limit = typeof args.limit === "number" && Number.isFinite(args.limit)
            ? Math.min(40, Math.max(1, Math.floor(args.limit)))
            : 20;
          options.onStatus?.(`正在按需搜索表${keyword ? `（${keyword}）` : ""}…`);
          const found = await explorer.searchTables({ keyword, schema, limit });
          toolTrace.push(`search_tables(${keyword ?? "*"}${schema ? `, ${schema}` : ""}) -> 命中 ${found.totalMatched} 张，返回 ${found.tables.length} 张`);
          toolOutput = found;
        } else if (call.function.name === "get_table_columns") {
          const schema = typeof args.schema === "string" ? args.schema.trim().slice(0, 128) : (params.schemas[0] ?? "");
          const table = typeof args.table === "string" ? args.table.trim().slice(0, 256) : "";
          const columnKeyword = typeof args.column_keyword === "string" ? args.column_keyword.trim().slice(0, 120) : undefined;
          if (!table) {
            toolOutput = { error: "缺少 table 参数。" };
          } else {
            options.onStatus?.(`正在读取表结构：${schema}.${table}…`);
            const detail = await explorer.getTableColumns({
              schema,
              table,
              columnKeyword,
              maxColumns: 60,
            });
            if (!detail) {
              toolTrace.push(`get_table_columns(${schema}.${table}) -> 未找到`);
              toolOutput = { error: `未找到表 ${schema}.${table}` };
            } else {
              const key = schemaTableKey(detail.table.schema, detail.table.name);
              discovered.set(key, mergeSchemaTables(discovered.get(key), detail.table));
              toolTrace.push(
                `get_table_columns(${detail.table.schema}.${detail.table.name}${columnKeyword ? `, ${columnKeyword}` : ""}) -> ${detail.table.columns.length}/${detail.totalColumns} 列`,
              );
              toolOutput = {
                schema: detail.table.schema,
                name: detail.table.name,
                type: detail.table.type,
                comment: detail.table.comment,
                totalColumns: detail.totalColumns,
                truncatedColumns: detail.truncatedColumns,
                columns: detail.table.columns,
                foreignKeys: detail.table.foreignKeys ?? [],
              };
            }
          }
        } else {
          toolOutput = { error: `不支持的工具：${call.function.name}` };
        }
      } catch (error) {
        if (options.signal?.aborted) throw new AiProviderError("模型请求已取消。", "cancelled");
        toolOutput = { error: error instanceof Error ? error.message.slice(0, 240) : "工具执行失败" };
      }
      messages.push({
        role: "tool",
        tool_call_id: call.id,
        content: JSON.stringify(toolOutput).slice(0, 24_000),
      });
    }
    if (discovered.size >= maxTables && totalCalls >= maxToolCalls) break;
  }

  return {
    tables: Array.from(discovered.values()).slice(0, maxTables),
    toolTrace,
  };
}
