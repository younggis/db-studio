/**
 * Model-transport contract owned by the GIS Agent module. Hosts adapt their
 * OpenAI-compatible provider (or any other model runtime) to this interface;
 * the core never imports a provider implementation.
 */
export interface AgentToolDefinition {
  type: "function";
  function: {
    name: string;
    description: string;
    parameters: Record<string, unknown>;
  };
}

export interface AgentToolCall {
  id: string;
  type: "function";
  function: {
    name: string;
    arguments: string;
  };
}

export type AgentToolMessage =
  | { role: "system" | "user"; content: string }
  | { role: "assistant"; content: string | null; tool_calls?: AgentToolCall[] }
  | { role: "tool"; tool_call_id: string; content: string };

export interface AgentModelCompletion {
  content: string;
  toolCalls: AgentToolCall[];
}

export interface AgentModelRequest {
  config?: unknown;
  messages: AgentToolMessage[];
  tools: AgentToolDefinition[];
  signal: AbortSignal;
}

export type AgentModelClient = (request: AgentModelRequest) => Promise<AgentModelCompletion>;

export type DatasetHandleId = `L${number}` | `T${number}`;

export type DatasetKind = "local_file" | "postgis_table" | "spatialite_table" | "temp_layer";

export interface DatasetFieldSchema {
  name: string;
  type: string;
  width?: number;
}

export interface DatasetRasterMetadata {
  width: number;
  height: number;
  bandCount: number;
  bands: Array<{
    band: number;
    type?: string | null;
    colorInterpretation?: string | null;
    noDataValue?: number | null;
  }>;
  pixelSize?: [number, number] | null;
}

export interface DatasetHandleMetadata {
  driver: string;
  geometryType: string;
  featureCount: number;
  crsCode: string | null;
  crsUnit: "degree" | "meter" | "unknown";
  bbox: [number, number, number, number] | null;
  encoding?: string;
  /** Geometry column name for PostGIS/spatial tables when known (defaults to "geom"). */
  geometryColumn?: string;
  /** Present when the handle represents a raster dataset (DEM/GeoTIFF/IMG...). */
  raster?: DatasetRasterMetadata;
  fields: DatasetFieldSchema[];
}

export interface DatasetHandle {
  handleId: DatasetHandleId;
  kind: DatasetKind;
  displayName: string;
  /** Internal only: never exposed to the language model verbatim. */
  resolvedPath?: string;
  /** Internal only: GIS sidecar/companion files whitelisted alongside resolvedPath. */
  companionPaths?: string[];
  connectionId?: string;
  schema?: string;
  tableName?: string;
  layerName?: string;
  metadata: DatasetHandleMetadata;
}

export interface PublicDatasetHandle {
  handleId: DatasetHandleId;
  kind: DatasetKind;
  displayName: string;
  layerName?: string;
  connectionId?: string;
  schema?: string;
  tableName?: string;
  metadata: DatasetHandleMetadata;
}

export interface SessionScope {
  sessionId: string;
  createdAt: string;
  activeInputs: Map<DatasetHandleId, DatasetHandle>;
  tempLayers: Map<DatasetHandleId, DatasetHandle>;
  allowedOutputDir: string;
  sessionTempDir: string;
  authorizedConnections: Record<string, { mode: "read_only" | "read_write"; allowedSchemas?: string[] }>;
  allowOverwrite: boolean;
}

export interface SessionScopeSummary {
  sessionId: string;
  createdAt: string;
  activeInputs: PublicDatasetHandle[];
  tempLayers: PublicDatasetHandle[];
  allowedOutputDir: string;
  sessionTempDir: string;
  authorizedConnections: Record<string, { mode: "read_only" | "read_write"; allowedSchemas?: string[] }>;
  allowOverwrite: boolean;
  /** True when the user explicitly chose to run temporary L2 steps without per-step approval. */
  autoApproveTempSteps?: boolean;
}

export type RiskLevel = "L1" | "L2" | "L3";

export type PlanStepStatus = "pending" | "running" | "waiting_approval" | "completed" | "aborted" | "failed" | "skipped";

export interface PlanStepSummary {
  stepId: string;
  title: string;
  toolName: string;
  risk: RiskLevel;
  status: PlanStepStatus;
  args?: Record<string, unknown>;
  inputHandles?: DatasetHandleId[];
  outputHandle?: DatasetHandleId;
  dependsOn?: string[];
  durationMs?: number;
  summary?: string;
  recovered?: boolean;
  thought?: string;
}

export interface EditableFieldSpec {
  key: string;
  label: string;
  type: "text" | "number" | "boolean" | "select" | "field-mapping";
  value: unknown;
  options?: Array<{ label: string; value: string | number | boolean }>;
  required?: boolean;
  help?: string;
}

export interface CheckpointOption {
  id: string;
  label: string;
  description?: string;
  recommended?: boolean;
  value?: Record<string, unknown>;
}

export interface CheckpointRequest {
  checkpointId: string;
  kind: "plan_approval" | "ambiguity" | "risk_confirmation";
  title: string;
  editableSchema?: EditableFieldSpec[];
  options?: CheckpointOption[];
  warnings?: string[];
  toolName?: string;
  args?: Record<string, unknown>;
}

export interface CheckpointDecision {
  checkpointId: string;
  decision: "approved" | "modified" | "rejected";
  modifiedArgs?: Record<string, unknown>;
  optionId?: string;
  reason?: string;
}

export type AgentRunEvent =
  | { type: "run_started"; runId: string; sessionId: string; timestamp: string }
  | { type: "plan_updated"; runId: string; steps: PlanStepSummary[]; timestamp: string }
  | { type: "step_started"; runId: string; stepId: string; title: string; toolName: string; timestamp: string }
  | { type: "step_progress"; runId: string; stepId: string; percent: number; processedFeatures?: number; message?: string; timestamp: string }
  | { type: "tool_called"; runId: string; stepId: string; toolName: string; sanitizedArgs: Record<string, unknown>; timestamp: string }
  | {
    type: "tool_result";
    runId: string;
    stepId: string;
    outputHandle?: DatasetHandleId;
    durationMs: number;
    summary: string;
    warnings: string[];
    timestamp: string;
  }
  | {
    type: "checkpoint_requested";
    runId: string;
    checkpointId: string;
    kind: CheckpointRequest["kind"];
    title: string;
    editableSchema?: EditableFieldSpec[];
    options?: CheckpointOption[];
    warnings?: string[];
    timestamp: string;
  }
  | {
    type: "checkpoint_resolved";
    runId: string;
    checkpointId: string;
    decision: "approved" | "modified" | "rejected";
    timestamp: string;
  }
  | {
    type: "log_chunk";
    runId: string;
    stepId?: string;
    level: "info" | "warn" | "error" | "debug";
    source: "agent" | "gdal" | "sql" | "guard";
    text: string;
    timestamp: string;
  }
  | { type: "run_completed"; runId: string; finalOutputs: DatasetHandle[]; durationMs: number; finalAnswer?: string; timestamp: string }
  | { type: "run_aborted"; runId: string; reason: string; timestamp: string }
  | { type: "run_failed"; runId: string; error: string; recoverable: boolean; timestamp: string }
  | { type: "harness_event"; runId: string; event: import("./harness.js").HarnessEvent; timestamp: string };

export interface StartRunInput {
  sessionId: string;
  userPrompt: string;
  scopeSnapshot: SessionScopeSummary;
  modelConfig?: unknown;
  /** Optional per-run model client override; falls back to the engine default. */
  modelClient?: AgentModelClient;
  autoApproveTempSteps?: boolean;
  /** Automatically approve every L2/L3 step confirmation for this run. */
  autoApproveAllSteps?: boolean;
  /** Optional pre-validated live SessionScope used internally by the sidecar. */
  scope?: SessionScope;
  /** Optional session-scoped 3-layer Spatial Harness memory for multi-turn continuity. */
  harnessMemory?: import("./harness.js").SpatialHarnessMemory;
}

export interface GisAgentEngine {
  readonly engineId: "builtin-ts" | "codex-mcp";
  startRun(input: StartRunInput): Promise<{ runId: string }>;
  resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<void>;
  pauseAfterCurrentStep(runId: string): Promise<void>;
  steerRun(runId: string, userGuidance: string): Promise<void>;
  abortRun(runId: string, reason?: string): Promise<void>;
  onEvent(listener: (event: AgentRunEvent) => void): () => void;
}

export function publicHandle(handle: DatasetHandle): PublicDatasetHandle {
  return {
    handleId: handle.handleId,
    kind: handle.kind,
    displayName: handle.displayName,
    ...(handle.layerName ? { layerName: handle.layerName } : {}),
    ...(handle.connectionId ? { connectionId: handle.connectionId } : {}),
    ...(handle.schema ? { schema: handle.schema } : {}),
    ...(handle.tableName ? { tableName: handle.tableName } : {}),
    metadata: {
      ...handle.metadata,
      ...(handle.metadata.raster ? {
        raster: {
          ...handle.metadata.raster,
          bands: handle.metadata.raster.bands.map((band) => ({ ...band })),
          ...(handle.metadata.raster.pixelSize ? { pixelSize: [...handle.metadata.raster.pixelSize] as [number, number] } : {}),
        },
      } : {}),
      fields: handle.metadata.fields.map((field) => ({ ...field })),
    },
  };
}
