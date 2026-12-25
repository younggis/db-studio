import { describe, expect, it } from "vitest";
import { ipcArgSchemas, validateIpcArgs, assertIpcArgs, type IpcChannel } from "./ipc-contracts.js";

const validConnection = {
  name: "Local PG",
  engine: "postgres",
  host: "127.0.0.1",
  port: 5432,
  database: "dbstudio_test",
  user: "dbstudio",
};

describe("IPC argument contracts", () => {
  it("validates semantic searches before sending text to the embedding provider", () => {
    const input = { schema: "public", table: "notes", column: "embedding", text: "sample", metric: "cosine", topK: 5 };
    expect(validateIpcArgs("database:vector-search", ["id", input, "op"])).toBeUndefined();
    for (const invalid of [{ topK: 0 }, { metric: "raw" }, { text: " " }, { sql: "extra" }]) {
      expect(validateIpcArgs("database:vector-search", ["id", { ...input, ...invalid }, "op"])).toBeDefined();
    }
  });

  it("defines a schema for every high-risk channel", () => {
    const channels = Object.keys(ipcArgSchemas);
    expect(channels.length).toBeGreaterThanOrEqual(18);
    expect(channels).toContain("database:query");
    expect(channels).toContain("connections:save");
    expect(channels).toContain("ai:assistant:run");
    expect(channels).toContain("gis:import");
    expect(channels).toContain("gis-agent:runtime");
    expect(channels).toContain("gis-agent:session:create");
    expect(channels).toContain("gis-agent:run:start");
    expect(channels).toContain("gis-agent:run:resolve-checkpoint");
    expect(channels).toContain("gis-agent:run:export-log");
    expect(channels).toContain("gis-agent:template:save");
    expect(channels).toContain("gis-agent:template:run");
  });

  it("accepts valid arguments for representative channels", () => {
    expect(validateIpcArgs("connections:save", [validConnection])).toBeUndefined();
    expect(validateIpcArgs("database:query", ["conn-1", "SELECT 1", [1, "two"]])).toBeUndefined();
    expect(validateIpcArgs("database:query", ["conn-1", "SELECT 1", [], "query-1"])).toBeUndefined();
    expect(validateIpcArgs("database:query:cancel", ["query-1"])).toBeUndefined();
    expect(validateIpcArgs("database:tables", ["conn-1", "public", { limit: 2000 }])).toBeUndefined();
    expect(validateIpcArgs("database:tables", ["conn-1", "public"])).toBeUndefined();
    expect(validateIpcArgs("database:update-rows", ["conn-1", {
      schema: "public", table: "orders",
      changes: [{ primaryKeyValues: { id: 1 }, values: { name: "x" } }],
    }])).toBeUndefined();
    expect(validateIpcArgs("mongo:aggregate", ["conn-1", "db", "c", [{ $limit: 10 }], 100])).toBeUndefined();
    expect(validateIpcArgs("mongo:delete-document", ["conn-1", "db", "c", '{"_id":1}'])).toBeUndefined();
    expect(validateIpcArgs("mongo:replace-document", ["conn-1", "db", "c", '{"_id":1}', '{"name":"x"}'])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:session:create", [{ files: ["C:/data/roads.geojson"], autoApproveTempSteps: true }])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:session:add-postgis-table", ["gs-1", { connectionId: "pg-1", schema: "public", tableName: "roads" }])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:session:authorize-connection", ["gs-1", { connectionId: "pg-1", mode: "read_write", allowedSchemas: ["public"] }])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:session:revoke-connection", ["gs-1", "pg-1"])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:run:start", [{ sessionId: "gs-1", prompt: "裁剪道路", modelId: "deepseek" }])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:run:resolve-checkpoint", [
      "run-1", "cp-1", { checkpointId: "cp-1", decision: "modified", modifiedArgs: { outputFilename: "out.gpkg" } },
    ])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:run:export-log", ["run-1", "log"])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:template:save", ["run-1", { name: "裁剪模板", description: "复用" }])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:template:run", [{ sessionId: "gs-1", templateId: "tpl-1", inputHandles: { L1: "L2" } }])).toBeUndefined();
    expect(validateIpcArgs("gis-agent:template:list", [])).toBeUndefined();
  });

  it("rejects invalid GIS agent IPC payloads", () => {
    expect(validateIpcArgs("gis-agent:run:start", [{ sessionId: "gs-1", prompt: "" }])).toBeDefined();
    expect(validateIpcArgs("gis-agent:run:resolve-checkpoint", ["run-1", "cp-1", { checkpointId: "cp-1", decision: "maybe" }])).toBeDefined();
    expect(validateIpcArgs("gis-agent:run:start", [{ sessionId: "gs-1", prompt: "检查", connectionString: "postgres://u:p@h/db" }])).toBeDefined();
  });

  it("rejects invalid identifiers, engines and unknown fields with structured issues", () => {
    const empty = validateIpcArgs("connections:remove", [""]);
    expect(empty?.channel).toBe("connections:remove");
    expect(empty?.issues[0]?.path).toBe("0");

    const badEngine = validateIpcArgs("connections:save", [{ ...validConnection, engine: "db2" }]);
    expect(badEngine?.issues.some((issue) => issue.message.includes("postgres"))).toBe(true);

    const unknownField = validateIpcArgs("connections:save", [{ ...validConnection, bogus: true }]);
    expect(unknownField).toBeDefined();
    expect(unknownField?.issues.some((issue) => /bogus|unrecognized/i.test(issue.message))).toBe(true);
  });

  it("rejects oversized batches and out-of-range ports", () => {
    expect(validateIpcArgs("database:query", ["conn-1", "SELECT 1", new Array(2001).fill(1)]))?.toBeDefined();
    expect(validateIpcArgs("database:query", ["conn-1", "SELECT 1", [], "x".repeat(129)]))?.toBeDefined();
    const badPort = validateIpcArgs("connections:save", [{ ...validConnection, port: 99999 }]);
    expect(badPort).toBeDefined();
    const tooManyChanges = validateIpcArgs("database:update-rows", ["conn-1", {
      schema: "public", table: "orders", changes: new Array(101).fill({ primaryKeyValues: { id: 1 }, values: {} }),
    }]);
    expect(tooManyChanges).toBeDefined();
  });

  it("assertIpcArgs throws a structured, readable error", () => {
    expect(() => assertIpcArgs("connections:remove", [""])).toThrow(/Invalid IPC arguments.*connections:remove/);
  });

  it("keeps channel names in sync with the schema map type", () => {
    const channel: IpcChannel = "database:query";
    expect(Object.keys(ipcArgSchemas)).toContain(channel);
  });
});
