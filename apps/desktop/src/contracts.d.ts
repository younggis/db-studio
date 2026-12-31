import type { EncodingIssue, GisAttributePreview, GisDatasetInfo, GisFieldMapping, GisGeometryValidationReport, GisInputOptions, GisLayerInfo, GisOperationReport, GisRasterInfo, GisSpatialExtent } from "@db-studio/gis";
import type {
  AgentRunEvent,
  CheckpointDecision,
  DatasetHandle,
  GisPipelineTemplate,
  PlanStepSummary,
  SessionScopeSummary,
} from "@db-studio/gis-agent";
import type { ColumnInfo, DatabaseEngine, DatabaseFunctionInfo, QueryResult, TableForeignKeyInfo, TableIndexInfo, TableInfo, TableRowChange, TlsCaCertificate, TlsMode } from "@db-studio/shared";
import type {
  EditFieldDef,
  GisEditExportLayerInput,
  GisEditFeatureInput,
  GisEditLayerPayload,
  GisEditReferenceImagePayload,
  GisEditSaveDbNewResult,
  GisEditWriteBackResult,
} from "@db-studio/shared/ipc-contracts";
import type { QueryExecutionRecord, QueryFavorite, QueryHistoryRetention, QueryHistorySnapshot } from "@db-studio/shared";
import type { MongoAssistantContext, MongoAssistantResult, MongoAssistantTask, MongoQueryMode, PublicAiModelSettings, SqlAssistantRequest, SqlAssistantResponse } from "@db-studio/ai";
import type {
  GraduatedMethod,
  LayerFieldSummary,
  OutputFormat,
  PrintEstimateResult,
  PrintJobProgressEvent,
  PrintJobSpec,
  PrintLayerSource,
  PrintStyleRule,
  PrintSymbolSpec,
  StyleKind,
} from "./map-print-types";

export interface ConnectionProfile {
  id: string;
  name: string;
  engine: DatabaseEngine;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  password: string;
  uri?: string;
  encrypt?: boolean;
  trustServerCertificate?: boolean;
  ssl?: boolean;
  tlsMode?: TlsMode;
  tlsCaCertificates?: TlsCaCertificate[];
  tlsClientCertificate?: { cert: string; key: string; passphrase?: string };
  path?: string;
  ssh?: SshConnectionDraft;
}

export interface SshConnectionDraft {
  enabled: boolean;
  host?: string;
  port?: number;
  username?: string;
  authentication?: "password" | "privateKey";
  hostFingerprint?: string;
  password?: string;
  privateKey?: string;
  passphrase?: string;
}

export interface SshConnectionMetadata {
  host: string;
  port: number;
  username: string;
  authentication: "password" | "privateKey";
  hostFingerprint: string;
  hasCredentials: boolean;
  hasPassphrase: boolean;
}

export interface GisAgentRuntimeInfo {
  available: boolean;
  version: string | null;
  spatialAnalysisMode: "full" | "limited";
  sqliteVersion: string | null;
  spatialiteVersion: string | null;
  geosVersion: string | null;
}

export interface GisAgentSessionState {
  sessionId: string;
  scope: SessionScopeSummary;
  runs: Array<{ runId: string; status: string; startedAt: number }>;
}

export interface GisAgentEventPayload {
  sessionId: string;
  event: AgentRunEvent;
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
      fields: GisAttributePreview["fields"];
      features: GisAttributePreview["features"];
      featureCount: number | null;
      encoding: GisAttributePreview["encoding"];
      requiresUserChoice: boolean;
      encodingIssue?: GisAttributePreview["encodingIssue"];
      warnings: string[];
      geometrySimplified: boolean;
    };
  }
  | {
    kind: "raster";
    rasterPreview: {
      dataUrl: string;
      format: "png";
      source: GisRasterInfo;
    };
    bbox: [number, number, number, number] | null;
  }
);

export interface DbStudioApi {
  windowMenu?: {
    popup(label: string, x: number, y: number): Promise<void>;
    setDark(dark: boolean): Promise<void>;
  };
  queryHistory: {
    list(): Promise<QueryHistorySnapshot>;
    record(entry: QueryExecutionRecord): Promise<QueryHistorySnapshot>;
    clear(connectionId?: string): Promise<QueryHistorySnapshot>;
    saveFavorite(favorite: QueryFavorite): Promise<QueryHistorySnapshot>;
    removeFavorite(id: string): Promise<QueryHistorySnapshot>;
    setRetention(retention: QueryHistoryRetention): Promise<QueryHistorySnapshot>;
  };
  ai: {
    settings(): Promise<PublicAiModelSettings>;
    saveSettings(settings: unknown): Promise<PublicAiModelSettings>;
    testModel(kind: "chat" | "embedding" | "rerank", profile: Record<string, unknown>): Promise<{ ok: true; message: string; dimensions?: number }>;
    buildSchemaIndex(connectionId: string, schema: string, selectedTables: string[], requestId: string): Promise<{ tableCount: number; dimensions: number; schema: string }>;
    clearSchemaIndex(connectionId: string, schema: string): Promise<{ removedCount: number }>;
    run(request: {
      requestId: string;
      connectionId: string;
      modelId?: string;
      task: SqlAssistantRequest["task"];
      request: string;
      schema?: string;
      schemas?: string[];
      selectedTables?: string[];
      includeSchema: boolean;
      refreshSchema?: boolean;
      selectedSql?: string;
      executionPlan?: string;
      error?: { code?: string; message: string; position?: number };
    }): Promise<SqlAssistantResponse>;
    runMongo(request: {
      requestId: string;
      connectionId: string;
      database: string;
      collection: string;
      modelId?: string;
      task: MongoAssistantTask;
      mode: MongoQueryMode;
      request: string;
      includeContext: boolean;
      schemaHint?: string;
      query?: MongoAssistantContext["query"];
      error?: MongoAssistantContext["error"];
    }): Promise<MongoAssistantResult>;
    cancel(requestId: string): void;
    onDelta(listener: (event: { requestId: string; delta: string }) => void): () => void;
  };
  connections: {
    list(): Promise<Array<Omit<ConnectionProfile, "password" | "uri" | "ssh"> & { hasPassword: boolean; hasUri: boolean; endpoint?: string; ssh?: SshConnectionMetadata }>>;
    backupAndResetUnreadable(): Promise<{ backupPath: string }>;
    save(connection: ConnectionProfile): Promise<void>;
    duplicate(id: string): Promise<{ id: string; name: string; engine: DatabaseEngine }>;
    remove(id: string): Promise<void>;
    test(id: string): Promise<{ database: string; serverVersion: string }>;
    testDraft(draft: Partial<ConnectionProfile> & { engine: DatabaseEngine }): Promise<{ database: string; serverVersion: string }>;
  };
  database: {
    databases(id: string): Promise<string[]>;
    openScope(id: string, database: string): Promise<string>;
    schemas(id: string): Promise<string[]>;
    tables(id: string, schema?: string, options?: { limit?: number; search?: string }): Promise<TableInfo[]>;
    functions(id: string, schema?: string): Promise<DatabaseFunctionInfo[]>;
    columns(id: string, table: string, schema?: string): Promise<ColumnInfo[]>;
    foreignKeys(id: string, table: string, schema?: string): Promise<TableForeignKeyInfo[]>;
    indexes(id: string, table: string, schema?: string): Promise<TableIndexInfo[]>;
    partitions(id: string, table: string, schema?: string): Promise<TableInfo[]>;
    query(id: string, sql: string, parameters?: unknown[], operationId?: string, options?: { preview?: boolean; deferLargeCells?: boolean }): Promise<QueryResult>;
    vectorSearch(id: string, input: import("./VectorSearch").VectorSearchInput, operationId: string): Promise<QueryResult>;
    getCachedResult(resultId: string): Promise<QueryResult | null>;
    getCachedCell(resultId: string, rowIndex: number, column: string): Promise<unknown>;
    exportQuery(id: string, sql: string, parameters: unknown[], operationId: string): Promise<{ path: string; rowCount: number } | null>;
    exportQueryGeoJsonTemp(
      id: string,
      sql: string,
      parameters: unknown[],
      geometryColumn?: string,
      operationId?: string,
    ): Promise<{ path: string; rowCount: number; skippedRows: number }>;
    cancelQuery(operationId: string): Promise<boolean>;
    updateRows(id: string, input: { schema: string; table: string; changes: TableRowChange[] }): Promise<QueryResult[]>;
    exportTable(
      id: string,
      table: string,
      schema?: string,
      options?: { delimiter?: string; includeHeader?: boolean },
    ): Promise<{ path: string; format: "csv" | "tsv" | "txt" | "json" | "xlsx"; rowCount: number; columnCount: number } | null>;
    importTable(
      id: string,
      table: string,
      schema?: string,
      options?: { delimiter?: string; encoding?: string; filePath?: string },
    ): Promise<{ path: string; insertedRows: number; columns: string[] } | null>;
    importTableToNewTable(
      id: string,
      table: string,
      schema?: string,
      options?: { delimiter?: string; encoding?: string; filePath?: string },
    ): Promise<{ path: string; table: string; insertedRows: number; columns: string[]; inferredTypes: Record<string, string> } | null>;
    transferTable(id: string, input: {
      targetConnectionId: string;
      sourceTable: string;
      sourceSchema?: string;
      targetTable: string;
      targetSchema?: string;
      pageSize?: number;
      columnMappings?: Array<{ sourceColumn: string; targetColumn: string }>;
    }): Promise<{ sourceRows: number; insertedRows: number; columns: string[] }>;
  };
  mongo: {
    databases(id: string): Promise<string[]>;
    collections(id: string, database: string): Promise<string[]>;
    indexes(id: string, database: string, collection: string): Promise<Array<{
      name: string;
      key: Record<string, unknown>;
      unique: boolean;
      sparse: boolean;
      twoDSphere: boolean;
      expireAfterSeconds?: number;
      hidden?: boolean;
      partialFilterExpression?: Record<string, unknown>;
    }>>;
    createTwoDSphereIndex(id: string, database: string, collection: string, field: string): Promise<string>;
    deleteDocument(id: string, database: string, collection: string, filterJson: string): Promise<number>;
    replaceDocument(id: string, database: string, collection: string, filterJson: string, replacementJson: string): Promise<number>;
    find(id: string, database: string, collection: string, options: {
      filter?: Record<string, unknown>;
      projection?: Record<string, unknown>;
      sort?: Record<string, unknown>;
      skip?: number;
      limit?: number;
    }): Promise<string>;
    aggregate(id: string, database: string, collection: string, pipeline: Array<Record<string, unknown>>, limit: number): Promise<string>;
    import(id: string, database: string, collection: string): Promise<{ path: string; insertedCount: number } | null>;
    export(id: string, database: string, collection: string, filter?: Record<string, unknown>): Promise<{ path: string; documentCount: number } | null>;
    importGeoJson(id: string, database: string, collection: string, geometryField: string): Promise<{ path: string; insertedCount: number } | null>;
    exportGeoJson(id: string, database: string, collection: string, geometryField: string, filter?: Record<string, unknown>): Promise<{ path: string; featureCount: number } | null>;
  };
  bi: {
    list(): Promise<Array<{ id: string; title: string; type: string; connectionId: string; sql: string; xField: string; yFields: string[]; aggregation: string; createdAt: string }>>;
    chart(id: string): Promise<import("@db-studio/shared").ChartData>;
    save(input: Record<string, unknown>): Promise<Array<{ id: string; title: string; type: string; connectionId: string; sql: string; xField: string; yFields: string[]; aggregation: string; createdAt: string }>>;
    remove(id: string): Promise<Array<{ id: string; title: string; type: string; connectionId: string; sql: string; xField: string; yFields: string[]; aggregation: string; createdAt: string }>>;
  };
  automation: {
    list(): Promise<Array<{
      id: string; name: string; type: "backup" | "query"; connectionId: string;
      schema?: string; sql?: string; outputPath?: string; includeData?: boolean;
      intervalMinutes: number; enabled: boolean; createdAt: string;
      lastRunAt?: string; lastStatus?: "success" | "failed"; lastError?: string;
    }>>;
    save(input: Record<string, unknown>): Promise<Array<{ id: string; name: string; type: "backup" | "query"; connectionId: string; schema?: string; sql?: string; outputPath?: string; includeData?: boolean; intervalMinutes: number; enabled: boolean; createdAt: string; lastRunAt?: string; lastStatus?: "success" | "failed"; lastError?: string }>>;
    remove(id: string): Promise<Array<{ id: string; name: string; type: "backup" | "query"; connectionId: string; schema?: string; sql?: string; outputPath?: string; includeData?: boolean; intervalMinutes: number; enabled: boolean; createdAt: string; lastRunAt?: string; lastStatus?: "success" | "failed"; lastError?: string }>>;
    run(id: string): Promise<Record<string, unknown>>;
  };
  designer: {
    preview(connectionId: string, schema: string, mode: "create" | "alter", table: {
      name: string;
      columns: Array<{ name: string; dataType: string; nullable: boolean; defaultValue: string | null; primaryKey: boolean }>;
      indexes: Array<{ name: string; columns: string[]; unique: boolean }>;
      foreignKeys: Array<{ name: string; columns: string[]; referencedSchema?: string; referencedTable: string; referencedColumns: string[] }>;
    }): Promise<string[]>;
    apply(connectionId: string, statements: Array<{ sql: string }>): Promise<{ applied: number; failed: Array<{ sql: string; error: string }> }>;
  };
  backup: {
    create(connectionId: string, schema: string, options?: { includeData?: boolean }): Promise<{ path: string; tableCount: number; rowCount: number } | null>;
    restore(connectionId: string, sql: string): Promise<{ applied: number; failed: Array<{ sql: string; error: string }> }>;
  };
  sync: {
    preview(sourceId: string, sourceSchema: string, targetId: string, targetSchema: string, options?: { includeDrops?: boolean }): Promise<Array<{
      id: string;
      kind: string;
      table: string;
      reason: string;
      sql: string;
      risk: "low" | "medium" | "high";
      selected: boolean;
    }>>;
    apply(targetId: string, statements: Array<{ sql: string }>): Promise<{ applied: number; failed: Array<{ sql: string; error: string }> }>;
    dataPreview(sourceId: string, sourceSchema: string, sourceTable: string, targetId: string, targetSchema: string, targetTable: string, count?: boolean): Promise<{
      source: { rowCount: number | null; columns: Array<{ name: string; dataType: string; primaryKey: boolean }> };
      target: { rowCount: number | null; columns: Array<{ name: string; dataType: string; primaryKey: boolean }> };
    }>;
    dataRun(sourceId: string, sourceSchema: string, sourceTable: string, targetId: string, targetSchema: string, targetTable: string, mode?: "append" | "replace", pageSize?: number): Promise<{ sourceRows: number; insertedRows: number; columns: string[] }>;
  };
  gis: {
    inspect(file: string, options?: GisInputOptions): Promise<GisDatasetInfo>;
    preview(file: string, options?: GisInputOptions & { sourceLayer?: string; limit?: number }): Promise<GisAttributePreview>;
    validate(file: string, options?: GisInputOptions & { sourceLayer?: string; sampleLimit?: number }): Promise<GisGeometryValidationReport>;
    inspectTable(id: string, table: string): Promise<GisLayerInfo>;
    import(id: string, file: string, table: string, options: GisInputOptions & { mode?: "create" | "append" | "overwrite"; sourceLayer?: string; sourceCrs?: string; targetCrs?: string; coordinateOperation?: string; fieldMappings?: GisFieldMapping[]; spatialFilter?: GisSpatialExtent; makeValid?: boolean; replaceIncompleteUtf8Tails?: boolean; geometryColumn?: string; createSpatialIndex?: boolean; initializeSpatialite?: boolean; spatialColumnType?: "geometry" | "geography" }, operationId: string): Promise<{ ok: true; report: GisOperationReport } | { ok: false; error: string; report: GisOperationReport }>;
    export(id: string, table: string, output: string, options: { targetLayerName?: string; sourceCrs?: string; targetCrs?: string; coordinateOperation?: string; targetEncoding?: string; fieldMappings?: GisFieldMapping[]; spatialFilter?: GisSpatialExtent; datasetCreationOptions?: string[]; layerCreationOptions?: string[] }, operationId: string): Promise<{ ok: true; dataset: GisDatasetInfo } | { ok: false; error: string; report: GisOperationReport }>;
    convert(input: string, output: string, options: GisInputOptions & { sourceLayer?: string; targetLayerName?: string; sourceCrs?: string; targetCrs?: string; coordinateOperation?: string; targetEncoding?: string; fieldMappings?: GisFieldMapping[]; spatialFilter?: GisSpatialExtent; makeValid?: boolean; datasetCreationOptions?: string[]; layerCreationOptions?: string[] }, operationId: string): Promise<{ ok: true; dataset: GisDatasetInfo } | { ok: false; error: string; report?: GisOperationReport; encodingIssue?: EncodingIssue }>;
    cancel(operationId: string): void;
    onProgress(listener: (event: { operationId: string; percent: number }) => void): () => void;
    editLoadFile(file: string, options?: { sourceLayer?: string; sourceEncoding?: string; acceptGarbledText?: boolean; limit?: number }): Promise<GisEditLayerPayload>;
    editLoadDbTable(id: string, input: { schema?: string; table: string; geometryColumn?: string; limit?: number }): Promise<GisEditLayerPayload>;
    editLoadDbQuery(id: string, input: { sql: string; parameters?: unknown[]; geometryColumn?: string; limit?: number }): Promise<GisEditLayerPayload>;
    editExportFile(input: { layer: GisEditExportLayerInput; outputPath: string; targetLayerName?: string; sourceCrs?: string; targetCrs?: string; targetEncoding?: string }): Promise<{ ok: true; dataset: GisDatasetInfo }>;
    editSaveDbNew(id: string, input: { schema?: string; table: string; geometryColumn?: string; srid?: number; createSpatialIndex?: boolean; overwrite?: boolean; layer: GisEditExportLayerInput }): Promise<GisEditSaveDbNewResult>;
    editWriteDbBack(id: string, input: { schema: string; table: string; geometryColumn: string; srid: number; spatialType?: "geometry" | "geography"; primaryKeys: string[]; fields: EditFieldDef[]; inserts: GisEditFeatureInput[]; updates: GisEditFeatureInput[]; deletes: Array<{ primaryKeyValues: Record<string, unknown> }> }): Promise<GisEditWriteBackResult>;
    editLoadReferenceImage(filePath: string, options?: { maxDimension?: number }): Promise<GisEditReferenceImagePayload>;
  };
  gisAgent: {
    runtime(): Promise<GisAgentRuntimeInfo>;
    createSession(input: {
      sessionId?: string;
      files?: Array<string | { path: string; layerName?: string }>;
      allowedOutputDir?: string;
      allowOverwrite?: boolean;
      autoApproveTempSteps?: boolean;
      authorizedConnections?: Record<string, { mode: "read_only" | "read_write"; allowedSchemas?: string[] }>;
    }): Promise<{ sessionId: string; scope: SessionScopeSummary; engineId: "builtin-ts" | "rust" }>;
    addFiles(sessionId: string, files: Array<string | { path: string; layerName?: string }>): Promise<{ added: DatasetHandle[]; scope: SessionScopeSummary }>;
    addGeoJson(sessionId: string, input: { filename: string; content: string }): Promise<{ added: DatasetHandle; scope: SessionScopeSummary }>;
    addPostgisTable(sessionId: string, input: { connectionId: string; schema?: string; tableName: string }): Promise<{ added: DatasetHandle; scope: SessionScopeSummary }>;
    authorizeConnection(sessionId: string, input: { connectionId: string; mode: "read_only" | "read_write"; allowedSchemas?: string[] }): Promise<{ scope: SessionScopeSummary }>;
    revokeConnection(sessionId: string, connectionId: string): Promise<{ scope: SessionScopeSummary }>;
    previewLayer(sessionId: string, handleId: string, options?: { limit?: number; sourceEncoding?: string; acceptGarbledText?: boolean }): Promise<GisAgentLayerPreview>;
    exportLayer(sessionId: string, handleId: string): Promise<{ path: string; handleId: string } | null>;
    getSession(sessionId: string): Promise<GisAgentSessionState>;
    closeSession(sessionId: string): Promise<{ closed: true; sessionId: string }>;
    startRun(input: { sessionId: string; prompt: string; modelId?: string; autoApproveTempSteps?: boolean; autoApproveAllSteps?: boolean }): Promise<{ runId: string; sessionId: string }>;
    resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<boolean>;
    pauseRun(runId: string): Promise<boolean>;
    steerRun(runId: string, guidance: string): Promise<boolean>;
    abortRun(runId: string, reason?: string): Promise<boolean>;
    getRunEvents(runId: string): Promise<AgentRunEvent[]>;
    getRunSnapshot(runId: string): Promise<{ status: string; plan: PlanStepSummary[]; logs: Array<{ timestamp: string; level: string; source: string; text: string }>; finalOutputs: DatasetHandle[] }>;
    exportRunLog(runId: string, format?: "json" | "log"): Promise<{ runId: string; format: "json" | "log"; filename: string; content: string }>;
    saveTemplate(runId: string, input: { name: string; description?: string; id?: string }): Promise<GisPipelineTemplate>;
    listTemplates(): Promise<Array<{ id: string; name: string; description?: string; createdAt: string; sourceRunId: string; stepCount: number; inputHandles: string[]; outputs: string[] }>>;
    getTemplate(templateId: string): Promise<GisPipelineTemplate>;
    deleteTemplate(templateId: string): Promise<{ deleted: true; templateId: string }>;
    runTemplate(input: { sessionId: string; templateId: string; inputHandles?: Record<string, string>; autoApproveTempSteps?: boolean; autoApproveAllSteps?: boolean }): Promise<{ runId: string; sessionId: string; template: GisPipelineTemplate }>;
    onEvent(listener: (payload: GisAgentEventPayload) => void): () => void;
  };
  files: {
    onDrop?(listener: (event: { paths: string[]; position: { x: number; y: number } }) => void): () => void;
    pathForFile(file: File): string;
    rememberPath(filePath: string): Promise<void>;
    openSql(): Promise<{ path: string; content: string } | null>;
    saveSql(initial: string | null, content: string): Promise<string | null>;
    saveResult(format: "csv" | "tsv" | "txt" | "json", content: string): Promise<string | null>;
    openVector(): Promise<string | null>;
    openImage(): Promise<string | null>;
    openGisFiles(): Promise<string[] | null>;
    openVectorDirectory(): Promise<string | null>;
    saveVector(): Promise<string | null>;
  };
  mapPrint: {
    estimate(spec: PrintJobSpec): Promise<PrintEstimateResult>;
    start(spec: PrintJobSpec): Promise<{ jobId: string }>;
    cancel(jobId: string): Promise<boolean>;
    openOutput(path: string, revealInFolder?: boolean): Promise<void>;
    pickOutputPath(format: OutputFormat, defaultName?: string): Promise<string | null>;
    pickIcon(): Promise<string | null>;
    loadTemplate(): Promise<string | null>;
    saveTemplate(content: string, defaultName?: string): Promise<string | null>;
    inspectFields(source: PrintLayerSource): Promise<LayerFieldSummary[]>;
    classifyLayer(
      source: PrintLayerSource,
      field: string,
      kind: StyleKind,
      method: GraduatedMethod,
      classCount: number,
      baseSymbol: PrintSymbolSpec,
    ): Promise<PrintStyleRule[]>;
    stageTempGeojson(content: string): Promise<string>;
    cleanupTemp(paths: string[]): Promise<number>;
    onProgress(listener: (event: PrintJobProgressEvent) => void): () => void;
  };
}

declare global {
  interface Window { dbStudio: DbStudioApi }
}

export {};
