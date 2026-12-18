import type { GisAgentTransport } from "@db-studio/gis-agent-ui";

export const GIS_AGENT_PLUGIN_STORAGE_KEY = "db-studio:plugin:gis-agent:enabled";
export const GIS_AGENT_PLUGIN_EVENT = "db-studio:gis-agent-plugin-changed";

export function isGisAgentPluginEnabled(): boolean {
  try {
    const raw = window.localStorage.getItem(GIS_AGENT_PLUGIN_STORAGE_KEY);
    if (raw === null) return true;
    return raw !== "0" && raw !== "false";
  } catch {
    return true;
  }
}

export function setGisAgentPluginEnabled(enabled: boolean): void {
  try {
    window.localStorage.setItem(GIS_AGENT_PLUGIN_STORAGE_KEY, enabled ? "1" : "0");
  } catch {
    // localStorage may be disabled in restricted contexts.
  }
  window.dispatchEvent(new CustomEvent(GIS_AGENT_PLUGIN_EVENT, { detail: { enabled } }));
}

export function subscribeGisAgentPluginEnabled(listener: (enabled: boolean) => void): () => void {
  const onCustom = (event: Event) => {
    const detail = (event as CustomEvent<{ enabled?: boolean }>).detail;
    listener(typeof detail?.enabled === "boolean" ? detail.enabled : isGisAgentPluginEnabled());
  };
  const onStorage = (event: StorageEvent) => {
    if (event.key === GIS_AGENT_PLUGIN_STORAGE_KEY) {
      listener(isGisAgentPluginEnabled());
    }
  };
  window.addEventListener(GIS_AGENT_PLUGIN_EVENT, onCustom);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(GIS_AGENT_PLUGIN_EVENT, onCustom);
    window.removeEventListener("storage", onStorage);
  };
}

/**
 * Desktop host adapter binding DB Studio's Tauri/IPC bridge (`window.dbStudio`)
 * to the host-agnostic `GisAgentTransport` contract.
 */
export function createDesktopGisAgentTransport(): GisAgentTransport {
  return {
    runtime: () => window.dbStudio.gisAgent.runtime(),
    createSession: (input) => window.dbStudio.gisAgent.createSession(input),
    getSession: (sessionId) => window.dbStudio.gisAgent.getSession(sessionId),
    addFiles: (sessionId, files) => window.dbStudio.gisAgent.addFiles(sessionId, files),
    addGeoJson: (sessionId, input) => window.dbStudio.gisAgent.addGeoJson(sessionId, input),
    closeSession: (sessionId) => window.dbStudio.gisAgent.closeSession(sessionId),
    startRun: (input) => window.dbStudio.gisAgent.startRun(input),
    resolveCheckpoint: (runId, checkpointId, decision) =>
      window.dbStudio.gisAgent.resolveCheckpoint(runId, checkpointId, decision),
    pauseRun: (runId) => window.dbStudio.gisAgent.pauseRun(runId),
    steerRun: (runId, guidance) => window.dbStudio.gisAgent.steerRun(runId, guidance),
    abortRun: (runId, reason) => window.dbStudio.gisAgent.abortRun(runId, reason),
    exportRunLog: (runId, format) => window.dbStudio.gisAgent.exportRunLog(runId, format),
    previewLayer: (sessionId, handleId, options) =>
      window.dbStudio.gisAgent.previewLayer(sessionId, handleId, options),
    exportLayer: (sessionId, handleId) => window.dbStudio.gisAgent.exportLayer(sessionId, handleId),
    listTemplates: () => window.dbStudio.gisAgent.listTemplates(),
    saveTemplate: (runId, input) => window.dbStudio.gisAgent.saveTemplate(runId, input),
    runTemplate: (input) => window.dbStudio.gisAgent.runTemplate(input),
    deleteTemplate: (templateId) => window.dbStudio.gisAgent.deleteTemplate(templateId),
    onEvent: (listener) => window.dbStudio.gisAgent.onEvent(listener),
    openGisFiles: () => window.dbStudio.files.openGisFiles(),
    resolveFiles: async (files) => files
      .map((file) => window.dbStudio.files.pathForFile(file))
      .filter((filePath): filePath is string => Boolean(filePath)),
    authorizeConnection: (sessionId, input) => window.dbStudio.gisAgent.authorizeConnection(sessionId, input),
    revokeConnection: (sessionId, connectionId) => window.dbStudio.gisAgent.revokeConnection(sessionId, connectionId),
    addPostgisTable: (sessionId, input) => window.dbStudio.gisAgent.addPostgisTable(sessionId, input),
    listDatabaseConnections: async () => {
      const connections = await window.dbStudio.connections.list();
      const supportedEngines = new Set(["postgres", "mysql", "mariadb", "sqlserver", "oracle", "sqlite"]);
      return connections
        .filter((conn) => supportedEngines.has(conn.engine))
        .map((conn) => ({
          id: conn.id,
          name: conn.name,
          engine: conn.engine,
          database: conn.database,
          endpoint: conn.endpoint,
        }));
    },
    listDatabaseDatabases: (connectionId) => window.dbStudio.database.databases(connectionId),
    openDatabaseScope: (connectionId, database) => window.dbStudio.database.openScope(connectionId, database),
    listDatabaseSchemas: (connectionId) => window.dbStudio.database.schemas(connectionId),
    listDatabaseTables: async (connectionId, schema) => {
      const tables = await window.dbStudio.database.tables(connectionId, schema);
      return tables.map((item) => item.name);
    },
  };
}
