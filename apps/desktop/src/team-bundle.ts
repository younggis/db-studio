import {
  loadAllConnectionSafety,
  loadAuditLogs,
  setConnectionSafety,
  type AuditLogEntry,
  type ConnectionSafetyProfile,
} from "./production-safety";
import { isGisAgentPluginEnabled } from "./gis-agent-plugin";

export interface SanitizedConnectionShare {
  id: string;
  name: string;
  engine: string;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  endpoint?: string;
  safety?: ConnectionSafetyProfile;
}

export interface SanitizedTeamBundle {
  schemaVersion: 1;
  exportedAt: string;
  note: "已自动脱敏：不包含任何数据库密码、SSH 私钥、连接 URI 或大模型 API Key。";
  connections: SanitizedConnectionShare[];
  connectionSafety: Record<string, ConnectionSafetyProfile>;
  basemaps?: unknown;
  gisTemplates?: unknown[];
}

export interface SanitizedDiagnosticsReport {
  generatedAt: string;
  userAgent: string;
  platform: string;
  gisAgentPluginEnabled: boolean;
  gdalRuntime: unknown;
  connectionSummary: {
    total: number;
    byEngine: Record<string, number>;
  };
  recentAuditLogs: AuditLogEntry[];
}

const BASEMAP_STORAGE_KEY = "db-studio.basemaps.v1";

export function sanitizeConnectionsForShare(
  connections: Array<Record<string, unknown>>,
  safetyMap: Record<string, ConnectionSafetyProfile>,
): SanitizedConnectionShare[] {
  return connections.map((conn) => {
    const id = String(conn.id ?? "");
    return {
      id,
      name: String(conn.name ?? id),
      engine: String(conn.engine ?? "unknown"),
      ...(typeof conn.host === "string" ? { host: conn.host } : {}),
      ...(typeof conn.port === "number" ? { port: conn.port } : {}),
      ...(typeof conn.database === "string" ? { database: conn.database } : {}),
      ...(typeof conn.user === "string" ? { user: conn.user } : {}),
      ...(typeof conn.endpoint === "string" ? { endpoint: conn.endpoint } : {}),
      ...(safetyMap[id] ? { safety: safetyMap[id] } : {}),
    };
  });
}

export async function buildSanitizedTeamBundle(): Promise<SanitizedTeamBundle> {
  const safetyMap = loadAllConnectionSafety();
  const rawConnections = await window.dbStudio.connections.list().catch(() => []);
  const gisTemplates = await window.dbStudio.gisAgent.listTemplates().catch(() => []);
  let basemaps: unknown;
  try {
    const raw = window.localStorage.getItem(BASEMAP_STORAGE_KEY);
    if (raw) basemaps = JSON.parse(raw);
  } catch {
    basemaps = undefined;
  }
  return {
    schemaVersion: 1,
    exportedAt: new Date().toISOString(),
    note: "已自动脱敏：不包含任何数据库密码、SSH 私钥、连接 URI 或大模型 API Key。",
    connections: sanitizeConnectionsForShare(rawConnections as unknown as Array<Record<string, unknown>>, safetyMap),
    connectionSafety: safetyMap,
    ...(basemaps !== undefined ? { basemaps } : {}),
    gisTemplates,
  };
}

export function applySanitizedTeamBundle(rawJson: string): { importedSafetyCount: number; importedBasemaps: boolean; connectionCount: number } {
  const parsed = JSON.parse(rawJson) as Partial<SanitizedTeamBundle>;
  if (!parsed || parsed.schemaVersion !== 1) {
    throw new Error("无效的 DB Studio 团队配置包（schemaVersion 不匹配）。");
  }
  let importedSafetyCount = 0;
  if (parsed.connectionSafety && typeof parsed.connectionSafety === "object") {
    for (const [id, profile] of Object.entries(parsed.connectionSafety)) {
      if (!profile || typeof profile !== "object") continue;
      setConnectionSafety(id, {
        environment: profile.environment === "prod" || profile.environment === "staging" || profile.environment === "dev"
          ? profile.environment
          : "default",
        readOnly: Boolean(profile.readOnly),
      });
      importedSafetyCount++;
    }
  }
  let importedBasemaps = false;
  if (parsed.basemaps !== undefined) {
    try {
      window.localStorage.setItem(BASEMAP_STORAGE_KEY, JSON.stringify(parsed.basemaps));
      importedBasemaps = true;
    } catch {
      // ignore
    }
  }
  return {
    importedSafetyCount,
    importedBasemaps,
    connectionCount: Array.isArray(parsed.connections) ? parsed.connections.length : 0,
  };
}

export async function buildSanitizedDiagnosticsReport(): Promise<SanitizedDiagnosticsReport> {
  const [gdalRuntime, connections] = await Promise.all([
    window.dbStudio.gisAgent.runtime().catch((error) => ({ error: error instanceof Error ? error.message : String(error) })),
    window.dbStudio.connections.list().catch(() => []),
  ]);
  const byEngine: Record<string, number> = {};
  for (const conn of connections) {
    byEngine[conn.engine] = (byEngine[conn.engine] ?? 0) + 1;
  }
  return {
    generatedAt: new Date().toISOString(),
    userAgent: typeof navigator !== "undefined" ? navigator.userAgent : "unknown",
    platform: typeof navigator !== "undefined" ? navigator.platform : "unknown",
    gisAgentPluginEnabled: isGisAgentPluginEnabled(),
    gdalRuntime,
    connectionSummary: {
      total: connections.length,
      byEngine,
    },
    recentAuditLogs: loadAuditLogs().slice(0, 100),
  };
}
