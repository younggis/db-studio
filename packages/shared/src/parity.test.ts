import { describe, expect, it } from "vitest";
import {
  buildGrantRevokeSql,
  cronMatchesLocal,
  describeSchedule,
  exportMarkdown,
  exportNdjson,
  exportSqlInserts,
  getCommercialCapabilities,
  getSnippetsForEngine,
  isCronTaskDue,
  parseMysqlExplainJson,
  parsePostgresExplainJson,
} from "./index.js";

describe("dual-edition commercial parity utilities", () => {
  it("matches rust CommercialCapabilities matrix", () => {
    expect(getCommercialCapabilities("postgres").supportsManualTx).toBe(true);
    expect(getCommercialCapabilities("clickhouse").supportsManualTx).toBe(false);
    expect(getCommercialCapabilities("sqlite").supportsSessionMonitor).toBe(false);
    expect(getCommercialCapabilities("elasticsearch").supportsSqlInsertExport).toBe(false);
    expect(getCommercialCapabilities("dm8").rbacLevel).toBe("full-sql-rbac");
    expect(getCommercialCapabilities("clickhouse").rbacLevel).toBe("read-only-or-limited");
    expect(getCommercialCapabilities("redis")).toEqual({
      explainMode: "none",
      supportsManualTx: false,
      supportsSessionMonitor: true,
      supportsKillQuery: true,
      supportsSqlInsertExport: false,
      supportsForeignKeys: false,
      rbacLevel: "read-only-or-limited",
      supportedObjects: {
        materializedViews: false,
        sequences: false,
        triggers: false,
        procedures: false,
        functions: false,
        packages: false,
      },
    });
    expect(getCommercialCapabilities("duckdb")).toEqual({
      explainMode: "text-only",
      supportsManualTx: false,
      supportsSessionMonitor: false,
      supportsKillQuery: false,
      supportsSqlInsertExport: true,
      supportsForeignKeys: false,
      rbacLevel: "none",
      supportedObjects: {
        materializedViews: false,
        sequences: false,
        triggers: false,
        procedures: false,
        functions: false,
        packages: false,
      },
    });
  });

  it("filters built-in snippets by engine", () => {
    expect(getSnippetsForEngine("postgres").some((s) => s.trigger === "pgbuf")).toBe(true);
    expect(getSnippetsForEngine("clickhouse").some((s) => s.trigger === "chparts")).toBe(true);
    expect(getSnippetsForEngine("elasticsearch").some((s) => s.trigger === "esbbox")).toBe(true);
    expect(getSnippetsForEngine("sqlite").some((s) => s.trigger === "chparts")).toBe(false);
    const redisTriggers = getSnippetsForEngine("redis").map((s) => s.trigger);
    expect(redisTriggers).toEqual(expect.arrayContaining(["rdinfo", "rdscan", "rdclients", "rdbsize"]));
    expect(getSnippetsForEngine("sqlite").some((s) => s.trigger === "rdinfo")).toBe(false);
    const duckdbTriggers = getSnippetsForEngine("duckdb").map((s) => s.trigger);
    expect(duckdbTriggers).toEqual(expect.arrayContaining(["ddtables", "ddsum", "ddpq"]));
    expect(getSnippetsForEngine("sqlite").some((s) => s.trigger === "ddtables")).toBe(false);
  });

  it("evaluates 5-field local cron expressions and duplicate-minute suppression", () => {
    const sat0100 = new Date(2026, 11, 26, 1, 0, 10); // Saturday 01:00
    const fri0100 = new Date(2026, 11, 25, 1, 0, 10); // Friday 01:00
    expect(cronMatchesLocal("0 1 * * *", sat0100)).toBe(true);
    expect(cronMatchesLocal("0 1 * * 6", sat0100)).toBe(true);
    expect(cronMatchesLocal("0 1 * * 6", fri0100)).toBe(false);
    expect(cronMatchesLocal("0 1 * * 1-5", fri0100)).toBe(true);
    expect(isCronTaskDue("0 1 * * 6", sat0100, null)).toBe(true);
    expect(isCronTaskDue("0 1 * * 6", sat0100, new Date(2026, 11, 26, 1, 0, 2))).toBe(false);
    expect(describeSchedule("0 1 * * *")).toBe("每天 01:00");
    expect(describeSchedule("0 2 * * 6")).toBe("每周六 02:00");
    expect(describeSchedule("30 9 * * 1-5")).toBe("工作日 09:30");
    expect(describeSchedule("*/15 * * * *")).toBe("每 15 分钟");
  });

  it("exports dialect-aware SQL INSERT, NDJSON, and Markdown", () => {
    const qr = {
      columns: ["id", "name", "active"],
      rows: [
        { id: 1, name: "O'Brien", active: true },
        { id: 2, name: null, active: false },
      ],
      rowCount: 2,
    };
    const pg = exportSqlInserts("postgres", "public", "users", qr);
    expect(pg).toContain('INSERT INTO "public"."users"');
    expect(pg).toContain("'O''Brien'");
    expect(pg).toContain("TRUE");

    const ora = exportSqlInserts("oracle", "HR", "USERS", qr);
    expect(ora.trim().split("\n")).toHaveLength(2);

    expect(() => exportSqlInserts("mongodb", "", "c", qr)).toThrow();
    expect(() => exportSqlInserts("elasticsearch", "", "i", qr)).toThrow();
    expect(() => exportSqlInserts("redis", "db0", "k", qr)).toThrow();
    expect(exportNdjson(qr).trim().split("\n")).toHaveLength(2);
    expect(exportMarkdown(qr)).toContain("| 2 | NULL | false |");
  });

  it("builds GRANT/REVOKE preview SQL and enforces RBAC gating", () => {
    const diff = {
      principal: "analyst",
      schema: "public",
      table: "roads",
      grants: ["SELECT"],
      revokes: ["DELETE"],
    };
    expect(buildGrantRevokeSql("postgres", diff)).toBe(
      'GRANT SELECT ON "public"."roads" TO "analyst";\nREVOKE DELETE ON "public"."roads" FROM "analyst";',
    );
    expect(buildGrantRevokeSql("mysql", diff)).toContain("`public`.`roads`");
    expect(() => buildGrantRevokeSql("sqlite", diff)).toThrow();
    expect(() => buildGrantRevokeSql("clickhouse", diff)).toThrow();
    expect(() => buildGrantRevokeSql("redis", diff)).toThrow();
  });

  it("parses PG and MySQL explain JSON with full-scan warnings", () => {
    const pg = parsePostgresExplainJson(
      '[{"Plan":{"Node Type":"Seq Scan","Relation Name":"roads","Plan Rows":1000,"Total Cost":42.5}}]',
    );
    expect(pg.mode).toBe("structured-tree");
    expect(pg.warnings).toHaveLength(1);

    const my = parseMysqlExplainJson(
      '{"query_block":{"table":{"table_name":"orders","access_type":"ALL","rows_examined_per_scan":500}}}',
    );
    expect(my.rootNodes).toHaveLength(1);
    expect(my.warnings).toHaveLength(1);
  });
});
