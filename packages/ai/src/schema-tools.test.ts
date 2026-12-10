import { describe, expect, it } from "vitest";
import { AiProviderError, type ChatToolMessage } from "./provider.js";
import { exploreSchemaWithTools, filterWideTableColumns, type SchemaExplorer } from "./schema-tools.js";
import type { ChatModelConfig, SchemaTable } from "./types.js";

const mockModel: ChatModelConfig = {
  id: "m1",
  name: "Test Model",
  provider: "openai-compatible",
  baseURL: "https://api.example.com/v1",
  model: "gpt-test",
  apiKey: "sk-test",
  enabled: true,
};

function makeWideTable(columnCount: number): SchemaTable {
  const columns = [
    { name: "id", dataType: "bigint", nullable: false, primaryKey: true },
    { name: "geom", dataType: "geometry", nullable: true, primaryKey: false, spatial: { kind: "geometry" as const, geometryType: "Polygon", srid: 4326 } },
    ...Array.from({ length: columnCount }, (_, i) => ({
      name: i === 75 ? "total_revenue_cny" : `attr_${i}`,
      dataType: "text",
      nullable: true,
      primaryKey: false,
      comment: i === 75 ? "年度营收金额" : undefined,
    })),
  ];
  return {
    schema: "public",
    name: "wide_orders",
    type: "table",
    comment: "订单宽表",
    columns,
    foreignKeys: [{ columns: ["attr_0"], referencedSchema: "public", referencedTable: "customers", referencedColumns: ["id"] }],
  };
}

describe("schema-tools (Tool Calling on-demand exploration)", () => {
  it("filters wide tables while preserving PKs, FKs, spatial columns, and keyword matches", () => {
    const wide = makeWideTable(120);
    const result = filterWideTableColumns(wide, "营收 revenue", 30);
    expect(result.totalColumns).toBe(122);
    expect(result.truncatedColumns).toBe(true);
    expect(result.table.columns).toHaveLength(30);
    const names = result.table.columns.map((c) => c.name);
    expect(names).toContain("id");
    expect(names).toContain("geom");
    expect(names).toContain("attr_0");
    expect(names).toContain("total_revenue_cny");
  });

  it("discovers only relevant tables and columns via multi-turn tool calls", async () => {
    const wide = makeWideTable(100);
    let searchedCount = 0;
    let inspectedCount = 0;
    const explorer: SchemaExplorer = {
      async listSchemas() { return ["public", "archive"]; },
      async searchTables({ keyword }) {
        searchedCount += 1;
        if (keyword?.includes("order") || keyword?.includes("订单")) {
          return { tables: [{ schema: "public", name: "wide_orders", type: "table", comment: "订单宽表" }], totalMatched: 1 };
        }
        return { tables: [], totalMatched: 0 };
      },
      async getTableColumns({ schema, table, columnKeyword, maxColumns }) {
        inspectedCount += 1;
        if (schema === "public" && table === "wide_orders") {
          return filterWideTableColumns(wide, columnKeyword, maxColumns);
        }
        return null;
      },
    };

    let round = 0;
    const statuses: string[] = [];
    const explored = await exploreSchemaWithTools(
      mockModel,
      { engine: "postgres", database: "prod", schemas: ["public"], task: "generate", request: "统计各订单营收" },
      explorer,
      {
        onStatus: (s) => statuses.push(s),
        completeFn: async (_cfg, _messages: ChatToolMessage[]) => {
          round += 1;
          if (round === 1) {
            return {
              content: "",
              toolCalls: [{ id: "tc1", type: "function", function: { name: "search_tables", arguments: JSON.stringify({ keyword: "订单", schema: "public" }) } }],
            };
          }
          if (round === 2) {
            return {
              content: "",
              toolCalls: [{ id: "tc2", type: "function", function: { name: "get_table_columns", arguments: JSON.stringify({ schema: "public", table: "wide_orders", column_keyword: "营收" }) } }],
            };
          }
          return { content: "Found public.wide_orders with total_revenue_cny.", toolCalls: [] };
        },
      },
    );

    expect(searchedCount).toBe(1);
    expect(inspectedCount).toBe(1);
    expect(explored.unsupportedTools).toBeUndefined();
    expect(explored.tables).toHaveLength(1);
    expect(explored.tables[0]!.name).toBe("wide_orders");
    expect(explored.tables[0]!.columns.some((c) => c.name === "total_revenue_cny")).toBe(true);
    expect(explored.toolTrace).toHaveLength(2);
    expect(statuses.length).toBeGreaterThanOrEqual(2);
  });

  it("gracefully reports unsupportedTools when provider rejects tools parameter", async () => {
    const explorer: SchemaExplorer = {
      async listSchemas() { return ["public"]; },
      async searchTables() { return { tables: [], totalMatched: 0 }; },
      async getTableColumns() { return null; },
    };
    const explored = await exploreSchemaWithTools(
      mockModel,
      { engine: "postgres", database: "prod", schemas: ["public"], task: "generate", request: "查订单" },
      explorer,
      {
        completeFn: async () => {
          throw new AiProviderError("unsupported", "unsupported_tools");
        },
      },
    );
    expect(explored.unsupportedTools).toBe(true);
    expect(explored.tables).toHaveLength(0);
  });
});
