import type { DatabaseEngine } from "@db-studio/shared";

export type ConnectionEnvironment = "default" | "dev" | "staging" | "prod";

export interface ConnectionSafetyProfile {
  environment: ConnectionEnvironment;
  readOnly: boolean;
}

export interface DangerousSqlAnalysis {
  dangerous: boolean;
  isWriteOrDdl: boolean;
  reasons: string[];
  severity: "safe" | "warning" | "critical";
}

export interface AuditLogEntry {
  id: string;
  timestamp: string;
  connectionId?: string;
  connectionName?: string;
  environment?: ConnectionEnvironment;
  category: "sql" | "gis_import" | "gis_export" | "gis_agent" | "team_bundle";
  action: string;
  summary: string;
  status: "success" | "blocked" | "error";
}

const SAFETY_STORAGE_KEY = "dbstudio.connectionSafety.v1";
const AUDIT_STORAGE_KEY = "dbstudio.auditLog.v1";
const SAFETY_EVENT = "db-studio:connection-safety-changed";
const AUDIT_EVENT = "db-studio:audit-log-changed";
const MAX_AUDIT_ENTRIES = 500;

export const ENVIRONMENT_META: Record<ConnectionEnvironment, { label: string; color: string; badgeBg: string; badgeText: string }> = {
  default: { label: "默认", color: "default", badgeBg: "#f1f5f9", badgeText: "#475569" },
  dev: { label: "开发", color: "green", badgeBg: "#f0fdf4", badgeText: "#15803d" },
  staging: { label: "测试", color: "orange", badgeBg: "#fffbeb", badgeText: "#b45309" },
  prod: { label: "生产", color: "red", badgeBg: "#fef2f2", badgeText: "#b91c1c" },
};

export function loadAllConnectionSafety(): Record<string, ConnectionSafetyProfile> {
  try {
    const raw = window.localStorage.getItem(SAFETY_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object") return {};
    const result: Record<string, ConnectionSafetyProfile> = {};
    for (const [id, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== "object") continue;
      const v = value as Partial<ConnectionSafetyProfile>;
      const env = v.environment === "prod" || v.environment === "staging" || v.environment === "dev" ? v.environment : "default";
      result[id] = { environment: env, readOnly: Boolean(v.readOnly) };
    }
    return result;
  } catch {
    return {};
  }
}

export function getConnectionSafety(connectionId?: string | null): ConnectionSafetyProfile {
  if (!connectionId) return { environment: "default", readOnly: false };
  const baseId = connectionId.split("::")[0]!;
  const all = loadAllConnectionSafety();
  return all[connectionId] ?? all[baseId] ?? { environment: "default", readOnly: false };
}

export function setConnectionSafety(connectionId: string, profile: ConnectionSafetyProfile): void {
  if (!connectionId) return;
  const all = loadAllConnectionSafety();
  all[connectionId] = {
    environment: profile.environment,
    readOnly: Boolean(profile.readOnly),
  };
  try {
    window.localStorage.setItem(SAFETY_STORAGE_KEY, JSON.stringify(all));
  } catch {
    // localStorage unavailable
  }
  window.dispatchEvent(new CustomEvent(SAFETY_EVENT, { detail: { connectionId, profile: all[connectionId] } }));
}

export function subscribeConnectionSafety(listener: () => void): () => void {
  const onStorage = (event: StorageEvent) => {
    if (event.key === SAFETY_STORAGE_KEY) listener();
  };
  window.addEventListener(SAFETY_EVENT, listener);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(SAFETY_EVENT, listener);
    window.removeEventListener("storage", onStorage);
  };
}

/**
 * Strips SQL comments (-- ... and /* ... *\/) and single/double-quoted string literals
 * so keyword detection doesn't false-positive on comments or string values.
 */
function stripSqlLiteralsAndComments(sql: string): string {
  let out = "";
  let i = 0;
  const len = sql.length;
  while (i < len) {
    const ch = sql[i]!;
    const next = sql[i + 1];
    if (ch === "-" && next === "-") {
      i += 2;
      while (i < len && sql[i] !== "\n") i++;
      out += " ";
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < len && !(sql[i] === "*" && sql[i + 1] === "/")) i++;
      i += 2;
      out += " ";
      continue;
    }
    if (ch === "'" || ch === "\"") {
      const quote = ch;
      i++;
      while (i < len) {
        if (sql[i] === quote && sql[i + 1] === quote) {
          i += 2;
          continue;
        }
        if (sql[i] === quote) {
          i++;
          break;
        }
        i++;
      }
      out += " '' ";
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

function analyzeDangerousCypher(source: string): DangerousSqlAnalysis {
  // Cypher uses `//` line comments; keep `/* ... */` and quoted literals intact.
  const cleaned = source
    .replace(/\/\/[^\n]*/g, " ")
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .replace(/'(?:\\.|''|[^'])*'/g, " '' ")
    .replace(/"(?:\\.|""|[^"])*"/g, ' "" ');
  const reasons: string[] = [];
  let isWriteOrDdl = false;
  let critical = false;
  for (const raw of cleaned.split(";")) {
    const upper = raw.replace(/\s+/g, " ").trim().toUpperCase();
    if (!upper) continue;
    if (/\b(?:CREATE|MERGE|SET|REMOVE|DELETE|DETACH|DROP|LOAD\s+CSV)\b/.test(upper)
      || (/\bCALL\s+DBMS\./.test(upper)
        && !/\bCALL\s+DBMS\.(?:COMPONENTS|INFO|LISTCONFIG|CLIENTCONFIG|LISTTRANSACTIONS)\b/.test(upper))) {
      isWriteOrDdl = true;
    }
    const bounded = /\bWHERE\b/.test(upper) || /\{[^}]*\}/.test(upper);
    if (/\bDETACH\s+DELETE\b/.test(upper) && !bounded) {
      reasons.push("包含无条件 DETACH DELETE，将删除节点及其全部关系");
      critical = true;
    } else if (/\bDELETE\b/.test(upper) && !bounded) {
      reasons.push("包含无条件 DELETE，将删除所有匹配的节点或关系");
      critical = true;
    }
    if (/\bDROP\s+(?:DATABASE|INDEX|CONSTRAINT|NODE\s+KEY)\b/.test(upper)) {
      reasons.push("包含 DROP 数据库/索引/约束语句");
      critical = true;
    }
    if (/\bCALL\s+DBMS\./.test(upper)
      && !/\bCALL\s+DBMS\.(?:COMPONENTS|INFO|LISTCONFIG|CLIENTCONFIG|LISTTRANSACTIONS)\b/.test(upper)) {
      reasons.push("包含 DBMS 管理过程调用");
      critical = true;
    }
  }
  const uniqueReasons = [...new Set(reasons)];
  return {
    dangerous: uniqueReasons.length > 0,
    isWriteOrDdl,
    reasons: uniqueReasons,
    severity: critical ? "critical" : isWriteOrDdl ? "warning" : "safe",
  };
}

export function analyzeDangerousSql(sql: string, engine?: DatabaseEngine): DangerousSqlAnalysis {
  if (engine === "neo4j") return analyzeDangerousCypher(sql);
  const cleaned = stripSqlLiteralsAndComments(sql);
  const statements = cleaned
    .split(";")
    .map((s) => s.trim())
    .filter(Boolean);

  const reasons: string[] = [];
  let isWriteOrDdl = false;
  let critical = false;

  for (const stmt of statements) {
    const upper = stmt.replace(/\s+/g, " ").toUpperCase();
    if (/^(INSERT|UPDATE|DELETE|MERGE|REPLACE|CREATE|ALTER|DROP|TRUNCATE|GRANT|REVOKE|VACUUM|REINDEX|COPY)\b/.test(upper)) {
      isWriteOrDdl = true;
    }
    if (/^WITH\b[\s\S]*\b(INSERT|UPDATE|DELETE)\b/.test(upper)) {
      isWriteOrDdl = true;
    }
    if (/\bDROP\s+(DATABASE|SCHEMA|TABLE|VIEW|MATERIALIZED\s+VIEW|INDEX|FUNCTION|TRIGGER)\b/.test(upper)) {
      reasons.push("包含 DROP 删除对象语句，执行后数据不可恢复");
      critical = true;
    }
    if (/\bTRUNCATE\s+(TABLE\s+)?\S+/.test(upper)) {
      reasons.push("包含 TRUNCATE 清空表语句，将立即删除整表数据");
      critical = true;
    }
    if (/\bDELETE\s+FROM\b/.test(upper) && !/\bWHERE\b/.test(upper)) {
      reasons.push("包含不带 WHERE 条件的 DELETE 语句，将删除整表所有行");
      critical = true;
    }
    if (/\bUPDATE\s+\S+\s+SET\b/.test(upper) && !/\bWHERE\b/.test(upper)) {
      reasons.push("包含不带 WHERE 条件的 UPDATE 语句，将修改整表所有行");
      critical = true;
    }
    if (/\bALTER\s+TABLE\b[\s\S]*\bDROP\s+(COLUMN|CONSTRAINT)\b/.test(upper)) {
      reasons.push("包含 ALTER TABLE DROP 删除列/约束语句");
      critical = true;
    }
  }

  const uniqueReasons = [...new Set(reasons)];
  return {
    dangerous: uniqueReasons.length > 0,
    isWriteOrDdl,
    reasons: uniqueReasons,
    severity: critical ? "critical" : isWriteOrDdl ? "warning" : "safe",
  };
}

export function loadAuditLogs(): AuditLogEntry[] {
  try {
    const raw = window.localStorage.getItem(AUDIT_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed) ? (parsed as AuditLogEntry[]) : [];
  } catch {
    return [];
  }
}

export function appendAuditLog(entry: Omit<AuditLogEntry, "id" | "timestamp">): AuditLogEntry {
  const full: AuditLogEntry = {
    ...entry,
    id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
    timestamp: new Date().toISOString(),
  };
  const next = [full, ...loadAuditLogs()].slice(0, MAX_AUDIT_ENTRIES);
  try {
    window.localStorage.setItem(AUDIT_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
  window.dispatchEvent(new CustomEvent(AUDIT_EVENT, { detail: full }));
  return full;
}

export function clearAuditLogs(): void {
  try {
    window.localStorage.removeItem(AUDIT_STORAGE_KEY);
  } catch {
    // ignore
  }
  window.dispatchEvent(new CustomEvent(AUDIT_EVENT));
}

export function subscribeAuditLogs(listener: () => void): () => void {
  const onStorage = (event: StorageEvent) => {
    if (event.key === AUDIT_STORAGE_KEY) listener();
  };
  window.addEventListener(AUDIT_EVENT, listener);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(AUDIT_EVENT, listener);
    window.removeEventListener("storage", onStorage);
  };
}
