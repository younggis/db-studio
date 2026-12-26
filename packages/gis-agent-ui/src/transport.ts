import type {
  AgentRunEvent,
  CheckpointDecision,
  DatasetHandle,
  GisPipelineTemplate,
  SessionScopeSummary,
} from "@db-studio/gis-agent";

export interface GisAgentRuntimeInfo {
  available: boolean;
  version: string | null;
  spatialAnalysisMode: "full" | "limited";
  sqliteVersion: string | null;
  spatialiteVersion: string | null;
  geosVersion: string | null;
}

export type GisAgentLayerPreview = {
  handle: DatasetHandle;
  path: string;
  directory: string;
} & (
  | {
    kind: "vector";
    vectorPreview: {
      layer: string;
      fields: Array<{ name: string; type: string; nullable?: boolean }>;
      features: Array<{ geometry?: unknown }>;
      featureCount: number | null;
      encoding?: unknown;
      requiresUserChoice?: boolean;
      warnings: string[];
      geometrySimplified?: boolean;
    };
  }
  | {
    kind: "raster";
    rasterPreview: {
      dataUrl: string;
      format: "png";
      source: unknown;
    };
    bbox: [number, number, number, number] | null;
  }
);

export interface GisTemplateSummary {
  id: string;
  name: string;
  description?: string;
  createdAt: string;
  sourceRunId: string;
  stepCount: number;
  inputHandles: string[];
  outputs: string[];
}

export interface GisAgentEventEnvelope {
  sessionId: string;
  event: AgentRunEvent;
}

export interface GisAgentDatabaseConnectionSummary {
  id: string;
  name: string;
  engine: string;
  database?: string;
  endpoint?: string;
}

/**
 * Host-neutral transport boundary between the GIS AI Agent UI and any backend
 * runtime (Tauri/Electron IPC, local HTTP+SSE server, or embedded host).
 */
export interface GisAgentTransport {
  runtime(): Promise<GisAgentRuntimeInfo>;
  createSession(input: {
    sessionId?: string;
    files?: Array<string | { path: string; layerName?: string }>;
    allowedOutputDir?: string;
    allowOverwrite?: boolean;
    autoApproveTempSteps?: boolean;
  }): Promise<{ sessionId: string; scope: SessionScopeSummary; engineId: "builtin-ts" | "rust" }>;
  getSession(sessionId: string): Promise<{ sessionId: string; scope: SessionScopeSummary }>;
  addFiles(
    sessionId: string,
    files: Array<string | { path: string; layerName?: string }>,
  ): Promise<{ added: DatasetHandle[]; scope: SessionScopeSummary }>;
  addGeoJson?: (
    sessionId: string,
    input: { filename: string; content: string },
  ) => Promise<{ added: DatasetHandle; scope: SessionScopeSummary }>;
  closeSession(sessionId: string): Promise<{ closed: true; sessionId: string }>;
  startRun(input: {
    sessionId: string;
    prompt: string;
    modelId?: string;
    autoApproveTempSteps?: boolean;
    autoApproveAllSteps?: boolean;
  }): Promise<{ runId: string; sessionId: string }>;
  resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<boolean>;
  pauseRun(runId: string): Promise<boolean>;
  steerRun(runId: string, guidance: string): Promise<boolean>;
  abortRun(runId: string, reason?: string): Promise<boolean>;
  exportRunLog(runId: string, format?: "json" | "log"): Promise<{
    runId: string;
    format: "json" | "log";
    filename: string;
    content: string;
  }>;
  previewLayer(
    sessionId: string,
    handleId: string,
    options?: { limit?: number; sourceEncoding?: string },
  ): Promise<GisAgentLayerPreview>;
  exportLayer(sessionId: string, handleId: string): Promise<{ path: string; handleId: string } | null>;
  listTemplates(): Promise<GisTemplateSummary[]>;
  saveTemplate(runId: string, input: { name: string; description?: string; id?: string }): Promise<GisPipelineTemplate>;
  runTemplate(input: {
    sessionId: string;
    templateId: string;
    inputHandles?: Record<string, string>;
    autoApproveTempSteps?: boolean;
    autoApproveAllSteps?: boolean;
  }): Promise<{ runId: string; sessionId: string; template: GisPipelineTemplate }>;
  deleteTemplate(templateId: string): Promise<{ deleted: true; templateId: string }>;
  onEvent(listener: (payload: GisAgentEventEnvelope) => void): () => void;

  /** Optional native file picker (available in desktop shells like Tauri/Electron). */
  openGisFiles?: () => Promise<string[] | null>;
  /** Optional browser/desktop File[] resolver (maps dropped or selected File objects to server paths). */
  resolveFiles?: (files: File[]) => Promise<string[]>;

  /** Optional host database hooks (e.g. DB Studio PostGIS authorization & table selection). */
  authorizeConnection?: (
    sessionId: string,
    input: { connectionId: string; mode: "read_only" | "read_write"; allowedSchemas?: string[] },
  ) => Promise<{ scope: SessionScopeSummary }>;
  revokeConnection?: (sessionId: string, connectionId: string) => Promise<{ scope: SessionScopeSummary }>;
  addPostgisTable?: (
    sessionId: string,
    input: { connectionId: string; schema?: string; tableName: string },
  ) => Promise<{ added: DatasetHandle; scope: SessionScopeSummary }>;
  listDatabaseConnections?: () => Promise<GisAgentDatabaseConnectionSummary[]>;
  listDatabaseDatabases?: (connectionId: string) => Promise<string[]>;
  openDatabaseScope?: (connectionId: string, database: string) => Promise<string>;
  listDatabaseSchemas?: (connectionId: string) => Promise<string[]>;
  listDatabaseTables?: (connectionId: string, schema: string) => Promise<string[]>;
}

async function readJsonResponse<T>(response: Response): Promise<T> {
  const text = await response.text();
  let payload: unknown;
  try {
    payload = text ? JSON.parse(text) : null;
  } catch {
    throw new Error(text || `HTTP ${response.status}`);
  }
  if (!response.ok) {
    const message = payload && typeof payload === "object" && "error" in payload && typeof (payload as { error?: unknown }).error === "string"
      ? (payload as { error: string }).error
      : `HTTP ${response.status}`;
    throw new Error(message);
  }
  return payload as T;
}

function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(`读取文件失败：${file.name}`));
    reader.onload = () => {
      const raw = typeof reader.result === "string" ? reader.result : "";
      const comma = raw.indexOf(",");
      resolve(comma >= 0 ? raw.slice(comma + 1) : raw);
    };
    reader.readAsDataURL(file);
  });
}

// Browser selection includes sidecar files (.dat/.map/.id/.dbf/.shx/.prj/...)
// alongside the primary dataset. Upload all of them, but only register primary
// datasets as session inputs; GDAL reads the sidecars from the shared directory.
const PRIMARY_BROWSER_UPLOAD_EXTENSIONS = new Set([
  ".geojson", ".json", ".gpkg", ".shp", ".kml", ".gml", ".gpx", ".tab",
  ".mif", ".fgb", ".tif", ".tiff", ".img", ".dem", ".asc", ".vrt", ".zip",
]);

export function isPrimaryBrowserUpload(fileName: string): boolean {
  const lower = fileName.toLowerCase();
  const dot = lower.lastIndexOf(".");
  return dot >= 0 && PRIMARY_BROWSER_UPLOAD_EXTENSIONS.has(lower.slice(dot));
}

/**
 * HTTP + SSE implementation of `GisAgentTransport` for the standalone web server
 * (`apps/gis-agent-standalone`) or any remote/local GIS Agent HTTP service.
 */
export function createHttpSseGisAgentTransport(baseUrl = ""): GisAgentTransport {
  const prefix = baseUrl.replace(/\/+$/, "");
  const request = async <T>(path: string, init?: RequestInit): Promise<T> => {
    const response = await fetch(`${prefix}${path}`, {
      ...init,
      headers: {
        "Content-Type": "application/json",
        ...(init?.headers ?? {}),
      },
    });
    return readJsonResponse<T>(response);
  };

  return {
    runtime: () => request("/api/runtime"),
    createSession: (input) => request("/api/sessions", { method: "POST", body: JSON.stringify(input ?? {}) }),
    getSession: (sessionId) => request(`/api/sessions/${encodeURIComponent(sessionId)}`),
    addFiles: (sessionId, files) =>
      request(`/api/sessions/${encodeURIComponent(sessionId)}/files`, {
        method: "POST",
        body: JSON.stringify({ files }),
      }),
    addGeoJson: async (sessionId, input) => {
      const contentBase64 = btoa(unescape(encodeURIComponent(input.content)));
      const uploaded = await request<{ path: string }>("/api/uploads", {
        method: "POST",
        body: JSON.stringify({ filename: input.filename, contentBase64 }),
      });
      const res = await request<{ added: DatasetHandle[]; scope: SessionScopeSummary }>(
        `/api/sessions/${encodeURIComponent(sessionId)}/files`,
        { method: "POST", body: JSON.stringify({ files: [uploaded.path] }) },
      );
      return { added: res.added[0]!, scope: res.scope };
    },
    closeSession: (sessionId) =>
      request(`/api/sessions/${encodeURIComponent(sessionId)}`, { method: "DELETE" }),
    startRun: (input) => request("/api/runs", { method: "POST", body: JSON.stringify(input) }),
    resolveCheckpoint: (runId, checkpointId, decision) =>
      request(`/api/runs/${encodeURIComponent(runId)}/checkpoints/${encodeURIComponent(checkpointId)}`, {
        method: "POST",
        body: JSON.stringify(decision),
      }).then((res) => Boolean((res as { resolved?: boolean }).resolved ?? res)),
    pauseRun: (runId) =>
      request(`/api/runs/${encodeURIComponent(runId)}/pause`, { method: "POST" })
        .then((res) => Boolean((res as { paused?: boolean }).paused ?? res)),
    steerRun: (runId, guidance) =>
      request(`/api/runs/${encodeURIComponent(runId)}/steer`, {
        method: "POST",
        body: JSON.stringify({ guidance }),
      }).then((res) => Boolean((res as { steered?: boolean }).steered ?? res)),
    abortRun: (runId, reason) =>
      request(`/api/runs/${encodeURIComponent(runId)}/abort`, {
        method: "POST",
        body: JSON.stringify({ reason }),
      }).then((res) => Boolean((res as { aborted?: boolean }).aborted ?? res)),
    exportRunLog: (runId, format = "log") =>
      request(`/api/runs/${encodeURIComponent(runId)}/log?format=${encodeURIComponent(format)}`),
    previewLayer: (sessionId, handleId, options) => {
      const qs = new URLSearchParams();
      if (options?.limit !== undefined) qs.set("limit", String(options.limit));
      if (options?.sourceEncoding) qs.set("sourceEncoding", options.sourceEncoding);
      const query = qs.toString() ? `?${qs.toString()}` : "";
      return request(`/api/sessions/${encodeURIComponent(sessionId)}/layers/${encodeURIComponent(handleId)}/preview${query}`);
    },
    exportLayer: (sessionId, handleId) =>
      request(`/api/sessions/${encodeURIComponent(sessionId)}/layers/${encodeURIComponent(handleId)}/export`, {
        method: "POST",
        body: JSON.stringify({}),
      }),
    listTemplates: () => request("/api/templates"),
    saveTemplate: (runId, input) =>
      request(`/api/runs/${encodeURIComponent(runId)}/templates`, {
        method: "POST",
        body: JSON.stringify(input),
      }),
    runTemplate: (input) =>
      request("/api/templates/run", { method: "POST", body: JSON.stringify(input) }),
    deleteTemplate: (templateId) =>
      request(`/api/templates/${encodeURIComponent(templateId)}`, { method: "DELETE" }),
    onEvent: (listener) => {
      const source = new EventSource(`${prefix}/api/events`);
      const handleMessage = (event: MessageEvent) => {
        try {
          const parsed = JSON.parse(event.data) as GisAgentEventEnvelope;
          if (parsed && typeof parsed.sessionId === "string" && parsed.event) {
            listener(parsed);
          }
        } catch {
          // Ignore malformed keepalive frames.
        }
      };
      source.addEventListener("message", handleMessage);
      return () => {
        source.removeEventListener("message", handleMessage);
        source.close();
      };
    },
    resolveFiles: async (files) => {
      const uploaded: string[] = [];
      // Keep files chosen in one browser dialog together so MapInfo/SHP sidecars
      // (.dat/.map/.id/.dbf/.shx/.prj) can find each other after upload.
      const uploadGroup = `up-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
      for (const file of files) {
        const contentBase64 = await fileToBase64(file);
        const result = await request<{ path: string }>("/api/uploads", {
          method: "POST",
          body: JSON.stringify({ filename: file.name, contentBase64, uploadGroup }),
        });
        if (result.path && isPrimaryBrowserUpload(file.name)) uploaded.push(result.path);
      }
      return uploaded;
    },
    authorizeConnection: (sessionId, input) =>
      request(`/api/sessions/${encodeURIComponent(sessionId)}/connections`, {
        method: "POST",
        body: JSON.stringify(input),
      }),
    revokeConnection: (sessionId, connectionId) =>
      request(`/api/sessions/${encodeURIComponent(sessionId)}/connections/${encodeURIComponent(connectionId)}`, {
        method: "DELETE",
      }),
    addPostgisTable: (sessionId, input) =>
      request(`/api/sessions/${encodeURIComponent(sessionId)}/postgis-tables`, {
        method: "POST",
        body: JSON.stringify(input),
      }),
    listDatabaseConnections: () => request("/api/connections"),
    listDatabaseDatabases: (connectionId) =>
      request(`/api/connections/${encodeURIComponent(connectionId)}/databases`),
    openDatabaseScope: async (connectionId, database) => `${connectionId.split("::")[0]}::${database}`,
    listDatabaseSchemas: (connectionId) =>
      request(`/api/connections/${encodeURIComponent(connectionId)}/schemas`),
    listDatabaseTables: (connectionId, schema) =>
      request(`/api/connections/${encodeURIComponent(connectionId)}/tables?schema=${encodeURIComponent(schema)}`),
  };
}
