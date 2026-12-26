// D1: Database Monitoring (PostgreSQL first, extensible by engine capabilities)
// - Active sessions, slow queries, lock waits & blocking chains, static EXPLAIN vs actual EXPLAIN ANALYZE
// - Explicit collection timestamp, data source, and permission state (missing permission NEVER shown as 0)
// - Safe polling lifecycle that stops immediately when panel closes

export type MonitoringPermissionStatus = "ok" | "insufficient-privilege" | "unsupported";

export interface MonitoringSnapshot<T> {
  collectedAt: number;
  dataSource: string;
  permissionStatus: MonitoringPermissionStatus;
  permissionNotice?: string;
  items: T[] | null; // null when permissionStatus !== "ok" (never fake 0!)
}

export interface PgBlockingLink {
  blockedPid: number;
  blockingPid: number;
  blockedQuery: string;
  blockingQuery: string;
  waitEvent?: string;
  durationMs: number;
}

export type ExplainPlanMode = "static-estimate" | "actual-execution";

export interface ExplainSqlSpec {
  sql: string;
  mode: ExplainPlanMode;
  warning?: string;
}

export const PG_ACTIVE_SESSIONS_SQL = `
SELECT pid, usename, datname, state, wait_event_type, wait_event,
       EXTRACT(EPOCH FROM (now() - query_start)) * 1000 AS duration_ms,
       LEFT(query, 500) AS query
FROM pg_stat_activity
WHERE pid <> pg_backend_pid()
ORDER BY query_start ASC NULLS LAST
LIMIT 200;
`.trim();

export const PG_LOCK_BLOCKING_SQL = `
SELECT blocked.pid AS blocked_pid,
       blocker.pid AS blocking_pid,
       LEFT(blocked.query, 300) AS blocked_query,
       LEFT(blocker.query, 300) AS blocking_query,
       blocked.wait_event,
       EXTRACT(EPOCH FROM (now() - blocked.query_start)) * 1000 AS duration_ms
FROM pg_stat_activity blocked
JOIN LATERAL unnest(pg_blocking_pids(blocked.pid)) AS blocker_pid ON true
JOIN pg_stat_activity blocker ON blocker.pid = blocker_pid
ORDER BY duration_ms DESC
LIMIT 100;
`.trim();

export function buildPgExplainSql(sql: string, mode: ExplainPlanMode): ExplainSqlSpec {
  const cleaned = sql.trim().replace(/;+\s*$/, "");
  if (mode === "static-estimate") {
    return {
      sql: `EXPLAIN (FORMAT JSON) ${cleaned}`,
      mode,
    };
  }
  return {
    sql: `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) ${cleaned}`,
    mode,
    warning: "EXPLAIN ANALYZE 会实际执行语句；若包含写操作请先在事务中验证或仅使用静态计划。",
  };
}

export function classifyMonitoringPermissionError(errorMessage: string): MonitoringPermissionStatus {
  const lower = errorMessage.toLowerCase();
  if (
    lower.includes("permission denied") ||
    lower.includes("insufficient privilege") ||
    lower.includes("must be superuser") ||
    lower.includes("pg_read_all_stats") ||
    lower.includes("access denied")
  ) {
    return "insufficient-privilege";
  }
  if (lower.includes("does not exist") || lower.includes("unsupported")) {
    return "unsupported";
  }
  return "ok";
}

export function buildMonitoringSnapshot<T>(opts: {
  dataSource: string;
  items?: T[];
  errorMessage?: string;
}): MonitoringSnapshot<T> {
  if (opts.errorMessage) {
    const status = classifyMonitoringPermissionError(opts.errorMessage);
    if (status !== "ok") {
      return {
        collectedAt: Date.now(),
        dataSource: opts.dataSource,
        permissionStatus: status,
        permissionNotice:
          status === "insufficient-privilege"
            ? `缺少监控视图权限（${opts.dataSource}），无法采集数据（不显示为 0）：${opts.errorMessage}`
            : `当前引擎/版本不支持 ${opts.dataSource}：${opts.errorMessage}`,
        items: null,
      };
    }
  }
  return {
    collectedAt: Date.now(),
    dataSource: opts.dataSource,
    permissionStatus: "ok",
    items: opts.items ?? [],
  };
}

export function createPanelPoller(callback: () => void | Promise<void>, intervalMs: number): {
  start: () => void;
  stop: () => void;
  isRunning: () => boolean;
} {
  let timer: ReturnType<typeof setInterval> | null = null;
  return {
    start() {
      if (timer) return;
      timer = setInterval(() => {
        void callback();
      }, Math.max(1000, intervalMs));
    },
    stop() {
      if (timer) {
        clearInterval(timer);
        timer = null;
      }
    },
    isRunning() {
      return timer !== null;
    },
  };
}
