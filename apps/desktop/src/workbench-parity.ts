import type { DatabaseEngine, QueryResult } from "@db-studio/shared";
import {
  getCommercialCapabilities,
  parseMysqlExplainJson,
  parsePostgresExplainJson,
  type ExplainNode,
  type ExplainPlan,
} from "@db-studio/shared";

/**
 * Build a dialect-appropriate EXPLAIN statement for the web workbench.
 * Returns null for engines where plain SQL EXPLAIN over the generic query IPC
 * is not supported (the UI hides or disables the button instead of failing).
 */
export function buildExplainSql(engine: DatabaseEngine, rawSql: string): string | null {
  const sql = rawSql.trim().replace(/;+\s*$/, "");
  if (!sql) return null;
  if (getCommercialCapabilities(engine).explainMode === "none") return null;

  switch (engine) {
    case "postgres":
    case "greenplum":
    case "kingbase":
    case "opengauss":
      return `EXPLAIN (FORMAT JSON) ${sql}`;
    case "mysql":
    case "oceanbase":
    case "mariadb":
    case "tidb":
      return `EXPLAIN FORMAT=JSON ${sql}`;
    case "sqlite":
      return `EXPLAIN QUERY PLAN ${sql}`;
    case "clickhouse":
    case "doris":
    case "starrocks":
    case "trino":
      return `EXPLAIN ${sql}`;
    default:
      return null;
  }
}

export function parseExplainResult(engine: DatabaseEngine, result: QueryResult): ExplainPlan {
  const rawLines = result.rows.map((row) =>
    result.columns.map((c) => {
      const v = row[c];
      return v === null || v === undefined ? "" : typeof v === "string" ? v : JSON.stringify(v);
    }).join(" | "),
  );
  const rawText = rawLines.join("\n");

  if (engine === "postgres" || engine === "greenplum" || engine === "kingbase" || engine === "opengauss") {
    const firstCol = result.columns[0];
    const firstVal = firstCol ? result.rows[0]?.[firstCol] : undefined;
    const jsonStr = typeof firstVal === "string" ? firstVal : firstVal ? JSON.stringify(firstVal) : "";
    if (jsonStr) {
      try {
        return parsePostgresExplainJson(jsonStr);
      } catch {
        // Fall through to text plan view.
      }
    }
  }

  if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tidb") {
    const firstCol = result.columns[0];
    const firstVal = firstCol ? result.rows[0]?.[firstCol] : undefined;
    const jsonStr = typeof firstVal === "string" ? firstVal : firstVal ? JSON.stringify(firstVal) : "";
    if (jsonStr) {
      try {
        return parseMysqlExplainJson(jsonStr);
      } catch {
        // Fall through to text plan view.
      }
    }
  }

  const warnings: string[] = [];
  const rootNodes: ExplainNode[] = rawLines.map((line) => {
    const upper = line.toUpperCase();
    let warning: string | undefined;
    if (upper.includes("SCAN ") && !upper.includes("INDEX")) {
      warning = "可能存在全表扫描";
      warnings.push(warning);
    }
    return { operation: line, warning, children: [] };
  });

  return {
    mode: "text-only",
    summary: `文本执行计划（${rootNodes.length} 行）${warnings.length ? ` · ${warnings.length} 项提示` : ""}`,
    rootNodes,
    warnings,
    rawText,
  };
}

/**
 * Build a dialect-appropriate active session listing query.
 * Returns null when the web workbench cannot query sessions via plain SQL IPC.
 */
export function buildListSessionsSql(engine: DatabaseEngine): string | null {
  if (!getCommercialCapabilities(engine).supportsSessionMonitor) return null;

  switch (engine) {
    case "postgres":
    case "greenplum":
    case "kingbase":
    case "opengauss":
      return [
        "SELECT pid, usename AS \"user\", client_addr::text AS host, datname AS db,",
        "       state, query_start::text AS started_at, LEFT(query, 200) AS query",
        "FROM pg_stat_activity",
        "WHERE pid <> pg_backend_pid()",
        "ORDER BY query_start DESC NULLS LAST",
        "LIMIT 100",
      ].join("\n");
    case "mysql":
    case "oceanbase":
    case "mariadb":
    case "tidb":
    case "doris":
    case "starrocks":
      return "SHOW FULL PROCESSLIST";
    case "clickhouse":
      return [
        "SELECT query_id AS pid, user, address AS host, current_database AS db,",
        "       'active' AS state, elapsed, substring(query, 1, 200) AS query",
        "FROM system.processes",
        "LIMIT 100",
      ].join("\n");
    case "sqlserver":
      return [
        "SELECT TOP 100 r.session_id AS pid, s.login_name AS [user], c.client_net_address AS host,",
        "       DB_NAME(r.database_id) AS db, r.status AS state, r.start_time AS started_at,",
        "       LEFT(t.text, 200) AS query",
        "FROM sys.dm_exec_requests r",
        "JOIN sys.dm_exec_sessions s ON s.session_id = r.session_id",
        "LEFT JOIN sys.dm_exec_connections c ON c.session_id = r.session_id",
        "OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t",
        "WHERE r.session_id <> @@SPID",
        "ORDER BY r.start_time DESC",
      ].join("\n");
    case "oracle":
      return [
        "SELECT sid || ',' || serial# AS pid, username AS \"user\", machine AS host,",
        "       status AS state, sql_id AS query",
        "FROM v$session",
        "WHERE username IS NOT NULL",
        "FETCH FIRST 100 ROWS ONLY",
      ].join("\n");
    default:
      return null;
  }
}

export function buildKillSessionSql(engine: DatabaseEngine, sessionId: string): string | null {
  const id = sessionId.trim();
  if (!id || !getCommercialCapabilities(engine).supportsKillQuery) return null;

  switch (engine) {
    case "postgres":
    case "greenplum":
    case "kingbase":
    case "opengauss":
      if (!/^\d+$/.test(id)) return null;
      return `SELECT pg_terminate_backend(${id})`;
    case "mysql":
    case "oceanbase":
    case "mariadb":
    case "tidb":
    case "doris":
    case "starrocks":
      if (!/^\d+$/.test(id)) return null;
      return `KILL ${id}`;
    case "clickhouse":
      return `KILL QUERY WHERE query_id = '${id.replaceAll("'", "''")}'`;
    case "sqlserver":
      if (!/^\d+$/.test(id)) return null;
      return `KILL ${id}`;
    default:
      return null;
  }
}

export function extractSessionId(row: Record<string, unknown>): string | null {
  const candidate = row.pid ?? row.Id ?? row.id ?? row.PID ?? row.session_id ?? row.query_id;
  if (candidate === null || candidate === undefined) return null;
  const text = String(candidate).trim();
  return text || null;
}
