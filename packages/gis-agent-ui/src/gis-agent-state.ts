import type {
  AgentRunEvent,
  CheckpointDecision,
  DatasetHandle,
  EditableFieldSpec,
  FailureFrame,
  GuardrailDecision,
  PlanStepSummary,
  SessionScopeSummary,
  SpatialManifest,
  VerifierReport,
} from "@db-studio/gis-agent";

/** Ring buffer limit for live logs (per run) to keep legacy WebView2 responsive. */
export const MAX_LOG_LINES = 5_000;
/** Only the tail is rendered in the DOM (virtual-scroll friendly). */
export const MAX_RENDERED_LOG_LINES = 500;

export interface GisAgentLogLine {
  id: number;
  timestamp: string;
  level: "info" | "warn" | "error" | "debug";
  source: "agent" | "gdal" | "sql" | "guard";
  text: string;
  stepId?: string;
}

export interface GisAgentUiPlanStep extends PlanStepSummary {
  percent?: number;
  warnings?: string[];
  verifierReport?: VerifierReport;
  guardrailDecisions?: GuardrailDecision[];
}

export interface PendingGisCheckpoint {
  runId: string;
  checkpointId: string;
  kind: "plan_approval" | "ambiguity" | "risk_confirmation";
  title: string;
  editableSchema?: EditableFieldSpec[];
  options?: Array<{ id: string; label: string; description?: string; recommended?: boolean }>;
  warnings?: string[];
}

export interface GisAgentUiState {
  sessionId?: string;
  scope?: SessionScopeSummary;
  runId?: string;
  running: boolean;
  prompt: string;
  plan: GisAgentUiPlanStep[];
  logs: GisAgentLogLine[];
  logSequence: number;
  pendingCheckpoints: PendingGisCheckpoint[];
  finalOutputs: DatasetHandle[];
  manifests: Record<string, SpatialManifest>;
  failureFrame?: FailureFrame;
  previewImagesByStep: Record<string, string>;
  turnHistory: Array<{ turnId: string; summary: string; activeHandles: string[] }>;
  error?: string;
  lastMessage?: string;
  finalAnswer?: string;
}

export function createInitialGisAgentState(): GisAgentUiState {
  return {
    running: false,
    prompt: "",
    plan: [],
    logs: [],
    logSequence: 0,
    pendingCheckpoints: [],
    finalOutputs: [],
    manifests: {},
    previewImagesByStep: {},
    turnHistory: [],
  };
}

function updateStep(plan: GisAgentUiPlanStep[], stepId: string, updater: (step: GisAgentUiPlanStep) => GisAgentUiPlanStep): GisAgentUiPlanStep[] {
  let found = false;
  const next = plan.map((step) => {
    if (step.stepId !== stepId) return step;
    found = true;
    return updater(step);
  });
  return found ? next : next;
}

export function reduceGisAgentEvent(state: GisAgentUiState, event: AgentRunEvent): GisAgentUiState {
  switch (event.type) {
    case "run_started":
      return {
        ...state,
        runId: event.runId,
        running: true,
        error: undefined,
        lastMessage: undefined,
        finalAnswer: undefined,
        plan: [],
        logs: [],
        logSequence: 0,
        pendingCheckpoints: [],
        finalOutputs: [],
      };
    case "plan_updated":
      return {
        ...state,
        plan: event.steps.map((step) => {
          const existing = state.plan.find((candidate) => candidate.stepId === step.stepId);
          return {
            ...step,
            ...(existing?.percent !== undefined ? { percent: existing.percent } : {}),
            ...(existing?.warnings ? { warnings: existing.warnings } : {}),
            ...(existing?.verifierReport ? { verifierReport: existing.verifierReport } : {}),
            ...(existing?.guardrailDecisions ? { guardrailDecisions: existing.guardrailDecisions } : {}),
          };
        }),
      };
    case "step_started":
      return {
        ...state,
        plan: updateStep(state.plan, event.stepId, (step) => ({
          ...step,
          status: "running",
          title: step.title || event.title,
          toolName: step.toolName || event.toolName,
        })),
      };
    case "step_progress":
      return {
        ...state,
        plan: updateStep(state.plan, event.stepId, (step) => ({ ...step, percent: event.percent })),
      };
    case "tool_called":
      return {
        ...state,
        plan: updateStep(state.plan, event.stepId, (step) => ({ ...step, args: event.sanitizedArgs })),
      };
    case "tool_result":
      return {
        ...state,
        plan: updateStep(state.plan, event.stepId, (step) => ({
          ...step,
          status: step.status === "failed" || step.status === "aborted" ? step.status : "completed",
          summary: event.summary,
          durationMs: event.durationMs,
          ...(event.outputHandle ? { outputHandle: event.outputHandle } : {}),
          warnings: event.warnings,
          percent: event.warnings.length === 0 ? 100 : step.percent,
        })),
      };
    case "checkpoint_requested":
      return {
        ...state,
        pendingCheckpoints: [
          ...state.pendingCheckpoints.filter((checkpoint) => checkpoint.checkpointId !== event.checkpointId),
          {
            runId: event.runId,
            checkpointId: event.checkpointId,
            kind: event.kind,
            title: event.title,
            editableSchema: event.editableSchema,
            options: event.options,
            warnings: event.warnings,
          },
        ],
      };
    case "checkpoint_resolved":
      return {
        ...state,
        pendingCheckpoints: state.pendingCheckpoints.filter((checkpoint) => checkpoint.checkpointId !== event.checkpointId),
      };
    case "log_chunk": {
      const sequence = state.logSequence + 1;
      const logs = [
        ...state.logs,
        {
          id: sequence,
          timestamp: event.timestamp,
          level: event.level,
          source: event.source,
          text: event.text,
          ...(event.stepId ? { stepId: event.stepId } : {}),
        },
      ];
      const trimmed = logs.length > MAX_LOG_LINES ? logs.slice(logs.length - MAX_LOG_LINES) : logs;
      return { ...state, logs: trimmed, logSequence: sequence };
    }
    case "run_completed":
      return {
        ...state,
        running: false,
        finalOutputs: event.finalOutputs,
        pendingCheckpoints: [],
        lastMessage: `运行完成（${event.finalOutputs.length} 个临时产出）`,
        ...(event.finalAnswer ? { finalAnswer: event.finalAnswer } : {}),
      };
    case "run_aborted":
      return {
        ...state,
        running: false,
        pendingCheckpoints: [],
        error: `已中止：${event.reason}`,
      };
    case "run_failed":
      return {
        ...state,
        running: false,
        pendingCheckpoints: [],
        error: event.error,
      };
    case "harness_event": {
      const harnessEvent = event.event;
      switch (harnessEvent.type) {
        case "manifest_ready":
          return {
            ...state,
            manifests: {
              ...state.manifests,
              [harnessEvent.manifest.handleId]: harnessEvent.manifest,
            },
          };
        case "guardrail_triggered":
          return {
            ...state,
            plan: updateStep(state.plan, harnessEvent.stepId, (step) => ({
              ...step,
              guardrailDecisions: [...(step.guardrailDecisions ?? []), harnessEvent.decision],
            })),
          };
        case "step_verified":
          return {
            ...state,
            plan: updateStep(state.plan, harnessEvent.stepId, (step) => ({
              ...step,
              verifierReport: harnessEvent.report,
            })),
          };
        case "paused_on_error":
          return {
            ...state,
            failureFrame: harnessEvent.frame,
          };
        case "map_preview_ready":
          return {
            ...state,
            previewImagesByStep: {
              ...state.previewImagesByStep,
              [harnessEvent.stepId]: harnessEvent.imagePath,
            },
          };
        case "turn_completed":
          return {
            ...state,
            failureFrame: undefined,
            turnHistory: [
              ...state.turnHistory,
              {
                turnId: harnessEvent.turnId,
                summary: harnessEvent.summary,
                activeHandles: harnessEvent.activeHandles,
              },
            ].slice(-12),
          };
        default:
          return state;
      }
    }
    default:
      return state;
  }
}

export function applyGisAgentEvents(state: GisAgentUiState, events: AgentRunEvent[]): GisAgentUiState {
  return events.reduce((current, event) => reduceGisAgentEvent(current, event), state);
}

export function setScope(state: GisAgentUiState, sessionId: string | undefined, scope: SessionScopeSummary | undefined): GisAgentUiState {
  return { ...state, sessionId, scope };
}

export interface CheckpointEditValues {
  [key: string]: unknown;
}

export function parseEditableValue(field: EditableFieldSpec, value: unknown): unknown {
  if (field.type === "number") {
    const numeric = typeof value === "number" ? value : Number(String(value ?? "").trim());
    return Number.isFinite(numeric) ? numeric : field.value;
  }
  if (field.type === "boolean") {
    if (typeof value === "boolean") return value;
    return value === "true" || value === "1" || value === true;
  }
  if (field.type === "select" && field.options?.length) {
    const match = field.options.find((option) => String(option.value) === String(value));
    return match ? match.value : field.value;
  }
  if (field.type === "field-mapping") {
    if (typeof value !== "string") return value;
    try { return JSON.parse(value); } catch { return field.value; }
  }
  return value;
}

/**
 * Converts an editable checkpoint form into a CheckpointDecision, emitting
 * modifiedArgs only for fields whose value actually changed.
 */
export function buildCheckpointDecision(
  checkpoint: PendingGisCheckpoint,
  action: "approve" | "reject" | "option",
  edits: CheckpointEditValues = {},
  optionId?: string,
): CheckpointDecision {
  if (action === "reject") {
    return { checkpointId: checkpoint.checkpointId, decision: "rejected", ...(optionId ? { optionId } : {}) };
  }
  const modifiedArgs: Record<string, unknown> = {};
  for (const field of checkpoint.editableSchema ?? []) {
    if (!(field.key in edits)) continue;
    const parsed = parseEditableValue(field, edits[field.key]);
    if (JSON.stringify(parsed) !== JSON.stringify(field.value)) modifiedArgs[field.key] = parsed;
  }
  const hasChanges = Object.keys(modifiedArgs).length > 0;
  return {
    checkpointId: checkpoint.checkpointId,
    decision: hasChanges ? "modified" : "approved",
    ...(hasChanges ? { modifiedArgs } : {}),
    ...(optionId ? { optionId } : {}),
  };
}

export interface LogFilter {
  stepId?: string;
  level?: "info" | "warn" | "error" | "debug" | "all";
  source?: "agent" | "gdal" | "sql" | "guard" | "all";
  search?: string;
}

export function filterGisAgentLogs(logs: GisAgentLogLine[], filter: LogFilter): GisAgentLogLine[] {
  const search = filter.search?.trim().toLowerCase();
  return logs.filter((line) => {
    if (filter.stepId && line.stepId !== filter.stepId) return false;
    if (filter.level && filter.level !== "all" && line.level !== filter.level) return false;
    if (filter.source && filter.source !== "all" && line.source !== filter.source) return false;
    if (search && !line.text.toLowerCase().includes(search)) return false;
    return true;
  });
}

export function renderableLogTail(logs: GisAgentLogLine[]): GisAgentLogLine[] {
  return logs.length > MAX_RENDERED_LOG_LINES ? logs.slice(logs.length - MAX_RENDERED_LOG_LINES) : logs;
}

export function formatGisAgentLogLine(line: GisAgentLogLine): string {
  const level = line.level === "debug" ? " DEBUG" : line.level === "warn" ? " WARN" : line.level === "error" ? " ERROR" : "";
  return `${line.timestamp} [${line.source.toUpperCase()}]${level} ${line.text}`;
}

export function findCopyableOgrCommand(logs: GisAgentLogLine[]): string | undefined {
  for (let index = logs.length - 1; index >= 0; index -= 1) {
    const line = logs[index]!;
    if (line.source === "gdal" && /^\s*ogr2ogr\b/i.test(line.text)) return line.text.trim();
  }
  return undefined;
}

/** Compact CRS label for dense UI; WKT definitions are reduced to their root EPSG/name. */
export function shortCrsLabel(crsCode: string | null | undefined): string {
  const value = crsCode?.trim();
  if (!value) return "CRS 未知";
  if (/^EPSG:\d+$/i.test(value)) return value.toUpperCase();
  const rootAuthority = /,\s*(?:ID\s*\[\s*"EPSG"\s*,\s*"?(\d+)"?\s*\]|AUTHORITY\s*\[\s*"EPSG"\s*,\s*"(\d+)"\s*\])\s*\]\s*$/i.exec(value);
  const rootCode = rootAuthority?.[1] ?? rootAuthority?.[2];
  if (rootCode) return `EPSG:${rootCode}`;
  if (/WGS[ _]?84|World Geodetic System 1984/i.test(value)
    && /CS\s*\[\s*ellipsoidal\s*,\s*2\s*\]|GEOGCS\s*\[\s*"GCS_WGS_1984"/i.test(value)
    && /GEOG(?:CRS|CS)\s*\[/i.test(value)) {
    return "EPSG:4326";
  }
  const name = /^(?:GEOGCRS|PROJCRS|COMPOUNDCRS|BOUNDCRS|GEOGCS|PROJCS)\[\s*"([^"]+)"/i.exec(value);
  if (name?.[1] && name[1].toLowerCase() !== "unnamed") return name[1];
  return value.length > 24 ? `${value.slice(0, 22)}…` : value;
}

export function activeHandleSummary(handle: {
  handleId: string;
  displayName: string;
  metadata: {
    geometryType: string;
    crsCode: string | null;
    featureCount: number;
    raster?: { width: number; height: number; bandCount: number };
  };
}): string {
  const crs = shortCrsLabel(handle.metadata.crsCode);
  if (handle.metadata.raster) {
    const { width, height, bandCount } = handle.metadata.raster;
    return `${handle.handleId}: ${handle.displayName} · 栅格 ${width}×${height} · ${bandCount} 波段 · ${crs}`;
  }
  const count = Number.isFinite(handle.metadata.featureCount)
    ? handle.metadata.featureCount.toLocaleString("en-US")
    : "?";
  return `${handle.handleId}: ${handle.displayName} · ${handle.metadata.geometryType} · ${crs} · ${count} 要素`;
}

export function mergeStreamingEvents(state: GisAgentUiState, events: AgentRunEvent[]): GisAgentUiState {
  return applyGisAgentEvents(state, events);
}
