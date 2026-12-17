import { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert, Button, Checkbox, Input, InputNumber, Progress, Select, Space, Tag, Tooltip, Typography, message,
} from "antd";
import {
  Bot, ChevronDown, ChevronUp, CircleStop, Copy, Download, FilePlus2, Layers3, Maximize2, Minimize2, Pause, Play,
  Search, Send, Sparkles, SquareTerminal, X,
} from "lucide-react";
import type { AgentRunEvent, SessionScopeSummary } from "@db-studio/ai";
import type { CheckpointDecision, EditableFieldSpec } from "@db-studio/ai";
import type { GisAgentLayerPreview } from "./contracts";
import GisAgentMapPreview, { type GisAgentMapLayer } from "./GisAgentMapPreview";

interface GisAgentRuntimeInfo {
  available: boolean;
  version: string | null;
  spatialAnalysisMode: "full" | "limited";
  sqliteVersion: string | null;
  spatialiteVersion: string | null;
  geosVersion: string | null;
}

interface GisTemplateSummary {
  id: string;
  name: string;
  description?: string;
  createdAt: string;
  sourceRunId: string;
  stepCount: number;
  inputHandles: string[];
  outputs: string[];
}
import {
  MAX_LOG_LINES,
  activeHandleSummary,
  buildCheckpointDecision,
  createInitialGisAgentState,
  filterGisAgentLogs,
  findCopyableOgrCommand,
  parseEditableValue,
  reduceGisAgentEvent,
  renderableLogTail,
  shortCrsLabel,
  type GisAgentUiState,
  type PendingGisCheckpoint,
} from "./gis-agent-state";

const { Text } = Typography;

const stepStatusLabels: Record<string, { label: string; color: string }> = {
  pending: { label: "排队", color: "default" },
  running: { label: "运行中", color: "processing" },
  waiting_approval: { label: "等待确认", color: "gold" },
  completed: { label: "已完成", color: "success" },
  aborted: { label: "已中止", color: "default" },
  failed: { label: "失败", color: "error" },
  skipped: { label: "已跳过", color: "default" },
};

const riskColors: Record<string, string> = { L1: "green", L2: "blue", L3: "red" };
const layerPalette = ["#1677ff", "#fa8c16", "#52c41a", "#eb2f96", "#722ed1", "#13c2c2"];

function formatLogTimestamp(timestamp: string): string {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return timestamp.slice(11, 19) || timestamp;
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}
type LayerPreviewState = { status: "loading" | "ready" | "error"; data?: GisAgentLayerPreview; error?: string };

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : typeof error === "string" ? error : "操作失败";
}

function downloadText(filename: string, content: string, mime: string): void {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2_000);
}

function rasterAwareSummary(handle: {
  metadata: {
    geometryType: string;
    featureCount: number;
    crsCode: string | null;
    raster?: { width: number; height: number; bandCount: number };
  };
}): string {
  const metadata = handle.metadata;
  const crs = shortCrsLabel(metadata.crsCode);
  if (metadata.raster) {
    return `栅格 ${metadata.raster.width}×${metadata.raster.height} · ${metadata.raster.bandCount} 波段 · ${crs}`;
  }
  return `${metadata.featureCount} 要素 · ${crs}`;
}

function ActiveLayersBar({
  scope,
  disabled,
  onAddFiles,
  onClose,
}: {
  scope?: SessionScopeSummary;
  disabled: boolean;
  onAddFiles: (paths: string[]) => void;
  onClose: () => void;
}) {
  const inputs = scope?.activeInputs ?? [];
  const temps = scope?.tempLayers ?? [];
  return (
    <section className="gis-agent-layers" aria-label="当前工作集">
      <div className="gis-agent-layers-head">
        <span className="gis-agent-layers-title">
          <Layers3 size={14} />
          <span>当前工作集</span>
          {inputs.length + temps.length > 0 ? (
            <em className="gis-agent-count-badge">{inputs.length + temps.length}</em>
          ) : null}
        </span>
        <Space size={6}>
          <Button size="small" className="gis-agent-file-btn" icon={<FilePlus2 size={12} />} disabled={disabled} onClick={async () => {
            const paths = await window.dbStudio.files.openGisFiles();
            if (paths?.length) onAddFiles(paths);
          }}>选择文件（可多选）</Button>
          {scope && (
            <Tooltip title="关闭会话并清理临时目录">
              <Button size="small" icon={<X size={12} />} disabled={disabled} onClick={onClose} aria-label="关闭工作集" />
            </Tooltip>
          )}
        </Space>
      </div>
      {inputs.length === 0 && temps.length === 0 ? (
        <div
          className="gis-agent-layers-empty"
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => {
            event.preventDefault();
            if (disabled) return;
            const paths = Array.from(event.dataTransfer.files)
              .map((file) => window.dbStudio.files.pathForFile(file))
              .filter(Boolean);
            if (paths.length) onAddFiles(paths);
          }}
        >
          <span className="gis-agent-layers-empty-icon"><FilePlus2 size={18} /></span>
          <div>
            <b>选择或拖入矢量 / 栅格文件</b>
            <span>支持 SHP、GeoJSON、GPKG、DEM、GeoTIFF 等，可多选叠加预览</span>
          </div>
        </div>
      ) : (
        <div className="gis-agent-layer-tags">
          {inputs.map((handle) => (
            <span key={handle.handleId} className="gis-agent-layer-chip" title={activeHandleSummary(handle)}>
              <span className="gis-agent-layer-chip-id">{handle.handleId}</span>
              <span className="gis-agent-layer-chip-name">{handle.displayName}</span>
            </span>
          ))}
          {temps.map((handle) => (
            <span key={handle.handleId} className="gis-agent-layer-chip is-temp" title={activeHandleSummary(handle)}>
              <span className="gis-agent-layer-chip-id">{handle.handleId}</span>
              <span className="gis-agent-layer-chip-name">{handle.displayName}</span>
            </span>
          ))}
        </div>
      )}
    </section>
  );
}

function EditableField({
  field,
  value,
  onChange,
  disabled,
}: {
  field: EditableFieldSpec;
  value: unknown;
  onChange: (value: unknown) => void;
  disabled: boolean;
}) {
  if (field.type === "boolean") {
    return (
      <label className="gis-agent-field-row">
        <span>{field.label}</span>
        <Checkbox checked={Boolean(value)} disabled={disabled} onChange={(event) => onChange(event.target.checked)} />
      </label>
    );
  }
  if (field.type === "select" && field.options?.length) {
    return (
      <label className="gis-agent-field-row">
        <span>{field.label}</span>
        <Select
          size="small"
          value={String(value ?? "")}
          disabled={disabled}
          style={{ minWidth: 160 }}
          onChange={(next) => {
            const match = field.options?.find((option) => String(option.value) === String(next));
            onChange(match ? match.value : next);
          }}
          options={field.options.map((option) => ({ value: String(option.value), label: option.label }))}
        />
      </label>
    );
  }
  if (field.type === "number") {
    return (
      <label className="gis-agent-field-row">
        <span>{field.label}</span>
        <InputNumber
          size="small"
          value={typeof value === "number" ? value : Number(value)}
          disabled={disabled}
          onChange={(next) => onChange(next ?? field.value)}
        />
      </label>
    );
  }
  if (field.key === "whereClause" || field.type === "field-mapping") {
    return (
      <label className="gis-agent-field-block">
        <span>{field.label}{field.required ? " *" : ""}</span>
        <Input.TextArea
          size="small"
          autoSize={{ minRows: 2, maxRows: 5 }}
          value={String(value ?? "")}
          disabled={disabled}
          placeholder={field.type === "field-mapping" ? '[{"source":"old","target":"new"}]' : "-- 受控 WHERE 条件"}
          onChange={(event) => onChange(event.target.value)}
        />
        {field.help && <small>{field.help}</small>}
      </label>
    );
  }
  return (
    <label className="gis-agent-field-row">
      <span>{field.label}{field.required ? " *" : ""}</span>
      <Input
        size="small"
        value={String(value ?? "")}
        disabled={disabled}
        title={field.help}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

function CheckpointCard({
  checkpoint,
  busy,
  onResolve,
}: {
  checkpoint: PendingGisCheckpoint;
  busy: boolean;
  onResolve: (decision: CheckpointDecision) => Promise<void>;
}) {
  const [edits, setEdits] = useState<Record<string, unknown>>({});
  const [optionId, setOptionId] = useState<string | undefined>(
    checkpoint.options?.find((option) => option.recommended)?.id ?? checkpoint.options?.[0]?.id,
  );
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    setEdits({});
    setOptionId(checkpoint.options?.find((option) => option.recommended)?.id ?? checkpoint.options?.[0]?.id);
  }, [checkpoint.checkpointId]);

  const currentValue = (field: EditableFieldSpec): unknown =>
    Object.prototype.hasOwnProperty.call(edits, field.key) ? edits[field.key] : field.value;
  const allValues = (): Record<string, unknown> => {
    const values: Record<string, unknown> = {};
    for (const field of checkpoint.editableSchema ?? []) values[field.key] = currentValue(field);
    return values;
  };

  const submit = async (action: "approve" | "reject") => {
    if (submitting) return;
    setSubmitting(true);
    try {
      const decision = action === "reject"
        ? buildCheckpointDecision(checkpoint, "reject", {}, optionId === "cancel" ? "cancel" : undefined)
        : checkpoint.options?.length
          ? (() => {
            const parsedValues = allValues();
            const parsedEdits = Object.fromEntries(
              Object.entries(parsedValues).map(([key, value]) => {
                const field = checkpoint.editableSchema?.find((candidate) => candidate.key === key);
                return [key, field ? parseEditableValue(field, value) : value];
              }),
            );
            const nextOption = optionId ?? checkpoint.options?.[0]?.id;
            if (nextOption === "cancel") return buildCheckpointDecision(checkpoint, "reject", {}, "cancel");
            return buildCheckpointDecision(checkpoint, "option", parsedEdits, nextOption);
          })()
          : (() => {
            const parsedEdits = Object.fromEntries(
              Object.entries(allValues()).map(([key, value]) => {
                const field = checkpoint.editableSchema?.find((candidate) => candidate.key === key);
                return [key, field ? parseEditableValue(field, value) : value];
              }),
            );
            return buildCheckpointDecision(checkpoint, "approve", parsedEdits);
          })();
      await onResolve(decision);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <section className={`gis-agent-checkpoint is-${checkpoint.kind}`} aria-label="确认卡片">
      <div className="gis-agent-checkpoint-head">
        <strong>{checkpoint.title}</strong>
        <Tag color={checkpoint.kind === "risk_confirmation" ? "red" : checkpoint.kind === "ambiguity" ? "gold" : "blue"}>
          {checkpoint.kind === "risk_confirmation" ? "L3 写入确认" : checkpoint.kind === "ambiguity" ? "需人工决策" : "执行计划确认"}
        </Tag>
      </div>
      {checkpoint.warnings?.length ? (
        <ul className="gis-agent-warnings">
          {checkpoint.warnings.map((warning, index) => <li key={index}>{warning}</li>)}
        </ul>
      ) : null}
      {checkpoint.options?.length ? (
        <div className="gis-agent-options">
          {checkpoint.options.map((option) => (
            <label key={option.id} className={`gis-agent-option${optionId === option.id ? " is-selected" : ""}`}>
              <input
                type="radio"
                name={`checkpoint-${checkpoint.checkpointId}`}
                checked={optionId === option.id}
                disabled={busy || submitting}
                onChange={() => setOptionId(option.id)}
              />
              <span>
                <b>{option.label}</b>
                {option.recommended ? <Tag color="green" style={{ marginInlineStart: 6 }}>推荐</Tag> : null}
                {option.description ? <small>{option.description}</small> : null}
              </span>
            </label>
          ))}
        </div>
      ) : null}
      {checkpoint.editableSchema?.length ? (
        <div className="gis-agent-editable-fields">
          {checkpoint.editableSchema.map((field) => (
            <EditableField
              key={field.key}
              field={field}
              value={currentValue(field)}
              disabled={busy || submitting}
              onChange={(value) => setEdits((previous) => ({ ...previous, [field.key]: value }))}
            />
          ))}
        </div>
      ) : null}
      <div className="gis-agent-checkpoint-actions">
        <Button
          type="primary"
          size="small"
          loading={submitting}
          disabled={busy}
          onClick={() => void submit("approve")}
        >
          批准执行
        </Button>
        <Button size="small" danger loading={submitting} disabled={busy} onClick={() => void submit("reject")}>
          拒绝
        </Button>
        {checkpoint.editableSchema?.length ? <Text type="secondary" style={{ fontSize: 11 }}>修改字段后批准将按修改值执行</Text> : null}
      </div>
    </section>
  );
}

function PlanTimeline({ plan }: { plan: GisAgentUiState["plan"] }) {
  if (plan.length === 0) {
    return <div className="gis-agent-placeholder">执行计划将在 Agent 探测与规划后显示。</div>;
  }
  return (
    <div className="gis-agent-plan" aria-label="业务流程时间线">
      {plan.map((step, index) => {
        const status = stepStatusLabels[step.status] ?? stepStatusLabels.pending!;
        const inputs = (step.inputHandles ?? []).filter(Boolean).join(" + ");
        const arrow = step.outputHandle ? `${inputs ? `${inputs} ` : ""}──${step.toolName.replace(/^gis_/, "")}──▶ ${step.outputHandle}` : inputs ? `${inputs} ──${step.toolName.replace(/^gis_/, "")}` : step.toolName;
        return (
          <div key={`${step.stepId}-${index}`} className={`gis-agent-step is-${step.status}`}>
            <div className="gis-agent-step-head">
              <span className="gis-agent-step-index">{index + 1}</span>
              <span className="gis-agent-step-title">{step.title}</span>
              <Tag color={riskColors[step.risk] ?? "default"}>{step.risk}</Tag>
              <Tag color={status.color}>{status.label}</Tag>
            </div>
            <div className="gis-agent-step-meta">
              <code>{step.toolName}</code>
              <span>{arrow}</span>
              {step.durationMs !== undefined ? <span>{(step.durationMs / 1000).toFixed(2)}s</span> : null}
            </div>
            {step.status === "running" && step.percent !== undefined ? (
              <Progress percent={Math.round(step.percent)} size="small" showInfo />
            ) : null}
            {step.summary ? <div className="gis-agent-step-summary">{step.summary}</div> : null}
            {step.warnings?.length ? (
              <div className="gis-agent-step-warnings">{step.warnings.join("；")}</div>
            ) : null}
          </div>
        );
      })}
    </div>
  );
}

export default function GisAgentPanel({ active }: { active: boolean }) {
  const [open, setOpen] = useState(false);
  const [maximized, setMaximized] = useState(false);
  const [autoApproveAll, setAutoApproveAll] = useState(() => {
    try {
      return window.localStorage.getItem("dbstudio.gisAgent.autoApproveAll") === "1";
    } catch {
      return false;
    }
  });
  const [state, setState] = useState<GisAgentUiState>(createInitialGisAgentState);
  const [runtime, setRuntime] = useState<GisAgentRuntimeInfo>();
  const [runtimeLoading, setRuntimeLoading] = useState(true);
  const runtimeRequestRef = useRef(0);
  const checkpointsRef = useRef<HTMLDivElement | null>(null);
  const [layerPreviews, setLayerPreviews] = useState<Record<string, LayerPreviewState>>({});
  const [layerVisibility, setLayerVisibility] = useState<Record<string, boolean>>({});
  const previewRequestsRef = useRef<Set<string>>(new Set());
  const [consoleOpen, setConsoleOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [lastPrompt, setLastPrompt] = useState("");
  const [steerText, setSteerText] = useState("");
  const [filters, setFilters] = useState<{ stepId?: string; level: "all" | "info" | "warn" | "error" | "debug"; source: "all" | "agent" | "gdal" | "sql" | "guard"; search: string }>({
    level: "all", source: "all", search: "",
  });
  const [templates, setTemplates] = useState<GisTemplateSummary[]>([]);
  const [templateName, setTemplateName] = useState("");
  const sessionRef = useRef<string | undefined>(undefined);
  const runRef = useRef<string | undefined>(undefined);

  const refreshTemplates = () => {
    void window.dbStudio.gisAgent.listTemplates().then(setTemplates).catch(() => undefined);
  };

  async function refreshRuntime(attempt = 0) {
    const request = ++runtimeRequestRef.current;
    if (attempt === 0) setRuntimeLoading(true);
    try {
      const info = await window.dbStudio.gisAgent.runtime();
      if (request !== runtimeRequestRef.current) return;
      if (info.available || attempt >= 4) {
        setRuntime(info);
        setRuntimeLoading(false);
        return;
      }
      window.setTimeout(() => {
        if (request === runtimeRequestRef.current) void refreshRuntime(attempt + 1);
      }, 900 * (attempt + 1));
    } catch {
      if (request !== runtimeRequestRef.current) return;
      if (attempt < 4) {
        window.setTimeout(() => {
          if (request === runtimeRequestRef.current) void refreshRuntime(attempt + 1);
        }, 900 * (attempt + 1));
        return;
      }
      setRuntime({
        available: false, version: null, spatialAnalysisMode: "limited",
        sqliteVersion: null, spatialiteVersion: null, geosVersion: null,
      });
      setRuntimeLoading(false);
    }
  }

  useEffect(() => {
    if (open) refreshTemplates();
  }, [open]);

  useEffect(() => {
    if (!open && !active) return;
    void refreshRuntime(0);
  }, [open, active]);

  useEffect(() => {
    const unsubscribe = window.dbStudio.gisAgent.onEvent(({ sessionId, event }) => {
      if (sessionRef.current && sessionId !== sessionRef.current) return;
      if (event.type === "run_started") runRef.current = event.runId;
      setState((previous) => reduceGisAgentEvent(previous, event));
      if (event.type === "tool_result" || event.type === "run_completed") {
        const activeSession = sessionRef.current;
        if (activeSession) {
          void window.dbStudio.gisAgent.getSession(activeSession)
            .then((session) => setState((previous) => ({ ...previous, scope: session.scope })))
            .catch(() => undefined);
        }
      }
    });
    return unsubscribe;
  }, []);

  const pushLocalError = (error: unknown) => {
    setState((previous) => ({ ...previous, error: errorText(error) }));
  };

  async function loadLayerPreview(handleId: string) {
    const sessionId = sessionRef.current ?? state.sessionId;
    if (!sessionId || previewRequestsRef.current.has(handleId)) return;
    previewRequestsRef.current.add(handleId);
    setLayerPreviews((previous) => ({
      ...previous,
      [handleId]: { status: "loading", data: previous[handleId]?.data },
    }));
    try {
      const preview = await window.dbStudio.gisAgent.previewLayer(sessionId, handleId, { limit: 500 });
      setLayerPreviews((previous) => ({ ...previous, [handleId]: { status: "ready", data: preview } }));
    } catch (error) {
      setLayerPreviews((previous) => ({
        ...previous,
        [handleId]: { status: "error", error: errorText(error) },
      }));
    } finally {
      previewRequestsRef.current.delete(handleId);
    }
  }

  async function copyLayerPath(pathText: string) {
    try {
      await navigator.clipboard.writeText(pathText);
      message.success("已复制路径");
    } catch {
      message.warning("剪贴板不可用，请手动复制路径。");
    }
  }

  async function exportTempLayer(handleId: string) {
    const sessionId = sessionRef.current ?? state.sessionId;
    if (!sessionId) return;
    try {
      const exported = await window.dbStudio.gisAgent.exportLayer(sessionId, handleId);
      if (exported?.path) message.success({ content: `已导出临时图层：${exported.path}`, duration: 8 });
    } catch (error) {
      pushLocalError(error);
    }
  }

  const previewHandleKey = useMemo(() => [
    ...(state.scope?.activeInputs ?? []),
    ...(state.scope?.tempLayers ?? []),
  ].map((handle) => handle.handleId).join(","), [state.scope]);

  useEffect(() => {
    const sessionId = sessionRef.current ?? state.sessionId;
    if (!sessionId || !previewHandleKey) return;
    for (const handleId of previewHandleKey.split(",")) {
      if (!handleId) continue;
      if (previewRequestsRef.current.has(handleId)) continue;
      const existing = layerPreviews[handleId];
      if (existing?.status === "ready" || existing?.status === "loading") continue;
      void loadLayerPreview(handleId);
    }
  }, [previewHandleKey, state.sessionId]);

  const pendingCheckpointKey = state.pendingCheckpoints.map((checkpoint) => checkpoint.checkpointId).join(",");
  useEffect(() => {
    if (!pendingCheckpointKey) return;
    checkpointsRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [pendingCheckpointKey]);

  const toggleAutoApproveAll = (checked: boolean) => {
    setAutoApproveAll(checked);
    try {
      window.localStorage.setItem("dbstudio.gisAgent.autoApproveAll", checked ? "1" : "0");
    } catch { /* localStorage may be disabled */ }
  };

  const ensureSession = async (paths: string[]): Promise<string | undefined> => {
    try {
      if (!paths.length) return sessionRef.current;
      if (sessionRef.current) {
        const result = await window.dbStudio.gisAgent.addFiles(sessionRef.current, paths);
        setState((previous) => ({ ...previous, scope: result.scope, error: undefined }));
        return sessionRef.current;
      }
      const created = await window.dbStudio.gisAgent.createSession({ files: paths });
      sessionRef.current = created.sessionId;
      setState((previous) => ({ ...previous, sessionId: created.sessionId, scope: created.scope, error: undefined }));
      return created.sessionId;
    } catch (error) {
      pushLocalError(error);
      return undefined;
    }
  };

  const closeSession = async () => {
    const sessionId = sessionRef.current;
    if (!sessionId) return;
    try {
      await window.dbStudio.gisAgent.closeSession(sessionId);
    } catch (error) {
      pushLocalError(error);
    } finally {
      sessionRef.current = undefined;
      runRef.current = undefined;
      previewRequestsRef.current.clear();
      setLayerPreviews({});
      setLayerVisibility({});
      setState(createInitialGisAgentState());
    }
  };

  const startRun = async () => {
    const prompt = state.prompt.trim();
    if (!prompt) {
      message.warning("请输入 GIS 处理指令或知识问题。");
      return;
    }
    if (state.running || busy) return;
    setBusy(true);
    try {
      let sessionId = sessionRef.current;
      if (!sessionId) {
        // An empty session allows pure knowledge Q&A; data tools stay locked until files are added.
        const created = await window.dbStudio.gisAgent.createSession({});
        sessionRef.current = created.sessionId;
        sessionId = created.sessionId;
        setState((previous) => ({ ...previous, sessionId: created.sessionId, scope: created.scope, error: undefined }));
      }
      const started = await window.dbStudio.gisAgent.startRun({
        sessionId,
        prompt,
        ...(autoApproveAll ? { autoApproveAllSteps: true, autoApproveTempSteps: true } : {}),
      });
      runRef.current = started.runId;
      setLastPrompt(prompt);
      setState((previous) => ({ ...previous, prompt: "", error: undefined }));
    } catch (error) {
      pushLocalError(error);
    } finally {
      setBusy(false);
    }
  };

  const saveTemplate = async () => {
    const runId = runRef.current ?? state.runId;
    if (!runId) {
      message.warning("暂无可保存的运行。");
      return;
    }
    try {
      const name = templateName.trim() || `模板-${new Date().toLocaleString()}`;
      await window.dbStudio.gisAgent.saveTemplate(runId, { name });
      message.success("已保存为可复用 ETL 模板");
      setTemplateName("");
      refreshTemplates();
    } catch (error) {
      pushLocalError(error);
    }
  };

  const runTemplate = async (templateId: string) => {
    const sessionId = sessionRef.current;
    if (!sessionId) {
      message.warning("请先选择输入矢量文件并创建会话后再复用模板。");
      return;
    }
    if (running || busy) return;
    setBusy(true);
    try {
      const started = await window.dbStudio.gisAgent.runTemplate({
        sessionId,
        templateId,
        ...(autoApproveAll ? { autoApproveAllSteps: true, autoApproveTempSteps: true } : {}),
      });
      runRef.current = started.runId;
      setState((previous) => ({ ...previous, error: undefined }));
    } catch (error) {
      pushLocalError(error);
    } finally {
      setBusy(false);
    }
  };

  const deleteTemplate = async (templateId: string) => {
    try {
      await window.dbStudio.gisAgent.deleteTemplate(templateId);
      refreshTemplates();
    } catch (error) {
      pushLocalError(error);
    }
  };

  const resolveCheckpoint = async (decision: CheckpointDecision) => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      await window.dbStudio.gisAgent.resolveCheckpoint(runId, decision.checkpointId, decision);
    } catch (error) {
      pushLocalError(error);
    }
  };

  const abortRun = async () => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      await window.dbStudio.gisAgent.abortRun(runId, "用户在 GIS 面板点击停止");
    } catch (error) {
      pushLocalError(error);
    }
  };

  const pauseRun = async () => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      await window.dbStudio.gisAgent.pauseRun(runId);
    } catch (error) {
      pushLocalError(error);
    }
  };

  const steerRun = async () => {
    const runId = runRef.current ?? state.runId;
    const guidance = steerText.trim();
    if (!runId || !guidance) return;
    try {
      await window.dbStudio.gisAgent.steerRun(runId, guidance);
      setSteerText("");
    } catch (error) {
      pushLocalError(error);
    }
  };

  const exportLog = async (format: "log" | "json") => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      const exported = await window.dbStudio.gisAgent.exportRunLog(runId, format);
      downloadText(exported.filename, exported.content, format === "json" ? "application/json" : "text/plain");
    } catch (error) {
      pushLocalError(error);
    }
  };

  const copyCommand = async () => {
    const command = findCopyableOgrCommand(state.logs);
    if (!command) {
      message.info("暂无可复制的 ogr2ogr 命令日志。");
      return;
    }
    try {
      await navigator.clipboard.writeText(command);
      message.success("已复制等价 CLI 命令（已脱敏）");
    } catch {
      message.warning("剪贴板不可用，请在日志控制台中手动复制。");
    }
  };

  const filteredLogs = useMemo(
    () => renderableLogTail(filterGisAgentLogs(state.logs, filters)),
    [state.logs, filters],
  );

  const activeInputs = state.scope?.activeInputs ?? [];
  const temps = state.scope?.tempLayers ?? [];
  const allHandles = useMemo(
    () => [...(state.scope?.activeInputs ?? []), ...(state.scope?.tempLayers ?? [])],
    [state.scope],
  );
  const previewLayers = useMemo<GisAgentMapLayer[]>(() => allHandles.map((handle, index) => {
    const color = layerPalette[index % layerPalette.length]!;
    const statePreview = layerPreviews[handle.handleId];
    const previewData = statePreview?.status === "ready" ? statePreview.data : undefined;
    const visible = layerVisibility[handle.handleId] !== false;
    if (previewData?.kind === "raster") {
      return {
        id: handle.handleId,
        label: `${handle.handleId} · ${handle.displayName}`,
        color,
        visible,
        kind: "raster",
        status: statePreview?.status ?? "idle",
        rasterDataUrl: previewData.rasterPreview.dataUrl,
        bbox: previewData.bbox ?? handle.metadata.bbox,
        featureCount: null,
      };
    }
    return {
      id: handle.handleId,
      label: `${handle.handleId} · ${handle.displayName}`,
      color,
      visible,
      kind: "vector",
      status: statePreview?.status ?? "idle",
      features: previewData?.kind === "vector" ? previewData.vectorPreview.features : [],
      featureCount: previewData?.kind === "vector" ? previewData.vectorPreview.featureCount : handle.metadata.featureCount,
    };
  }), [allHandles, layerPreviews, layerVisibility]);
  const outputHandles = temps.length > 0 ? temps : state.finalOutputs;
  const locked = activeInputs.length === 0 && temps.length === 0;
  const running = state.running;
  const totalLogCount = state.logs.length;

  return (
    <div className={`gis-agent-root${active ? "" : " is-inactive"}${open ? " is-open" : ""}${maximized ? " is-maximized" : ""}`}>
      {!open ? (
        <button type="button" className="gis-agent-launcher" onClick={() => { setMaximized(false); setOpen(true); }} aria-label="打开 GIS AI 助手">
          <Sparkles size={16} />
          <span>GIS AI 助手</span>
        </button>
      ) : (
        <aside className="gis-agent-panel" aria-label="GIS AI 助手面板">
          <header className="gis-agent-head">
            <div className="gis-agent-head-title">
              <span className="gis-agent-head-icon"><Bot size={16} /></span>
              <b>GIS AI 助手</b>
            </div>
            <Space size={6} className="gis-agent-head-actions">
              <Tooltip title="开启后自动批准全部 L2/L3 操作（含临时步骤与导出/写入），无需逐步确认；设置会记住">
                <Checkbox
                  className="gis-agent-auto-approve"
                  checked={autoApproveAll}
                  onChange={(event) => toggleAutoApproveAll(event.target.checked)}
                  aria-label="自动批准全部操作"
                >
                  自动批准全部
                </Checkbox>
              </Tooltip>
              <Tooltip title={maximized ? "还原面板" : "最大化"}>
                <Button
                  size="small"
                  icon={maximized ? <Minimize2 size={12} /> : <Maximize2 size={12} />}
                  onClick={() => setMaximized((value) => !value)}
                  aria-label={maximized ? "还原 GIS AI 助手" : "最大化 GIS AI 助手"}
                />
              </Tooltip>
              <Button
                size="small"
                icon={<X size={12} />}
                onClick={() => { setOpen(false); setMaximized(false); }}
                aria-label="收起 GIS AI 助手"
              />
            </Space>
          </header>

          <ActiveLayersBar
            scope={state.scope}
            disabled={running || busy}
            onAddFiles={(paths) => void ensureSession(paths)}
            onClose={() => void closeSession()}
          />

          {!runtimeLoading && runtime && runtime.available && runtime.spatialAnalysisMode === "limited" ? (
            <Alert
              type="warning"
              showIcon
              style={{ margin: "6px 10px 0" }}
              message="当前 GDAL 缺少 SpatiaLite/GEOS，空间分析仅开放基础重投影/筛选/转换；请切换随包 GDAL。"
            />
          ) : null}

          {state.error ? (
            <Alert
              type="error"
              showIcon
              closable
              onClose={() => setState((previous) => ({ ...previous, error: undefined }))}
              style={{ margin: "6px 10px 0" }}
              message={state.error}
            />
          ) : null}

          <div className={`gis-agent-body${allHandles.length > 0 ? " has-preview" : ""}`}>
            {allHandles.length > 0 ? (
              <div className="gis-agent-preview-column">
                <section className="gis-agent-preview-section" aria-label="图层叠加预览">
                  <div className="gis-agent-section-title">
                    <span>图层预览（可叠加）</span>
                    <Text type="secondary" style={{ fontSize: 11 }}>{allHandles.length} 层</Text>
                  </div>
                  <GisAgentMapPreview layers={previewLayers} />
                  <div className="gis-agent-preview-layer-list">
                    {allHandles.map((handle, index) => {
                      const color = layerPalette[index % layerPalette.length]!;
                      const statePreview = layerPreviews[handle.handleId];
                      const isTemp = handle.kind === "temp_layer";
                      const pathText = statePreview?.data?.path;
                      return (
                        <div key={handle.handleId} className={`gis-agent-preview-layer${statePreview?.status === "error" ? " is-error" : ""}`}>
                          <Checkbox
                            checked={layerVisibility[handle.handleId] !== false}
                            onChange={(event) => setLayerVisibility((previous) => ({
                              ...previous,
                              [handle.handleId]: event.target.checked,
                            }))}
                          />
                          <span className="gis-agent-preview-swatch" style={{ background: color, borderColor: color }} />
                          <div className="gis-agent-preview-layer-main">
                            <div className="gis-agent-preview-layer-title">
                              <span className={`gis-agent-layer-id${isTemp ? " is-temp" : ""}`}>{handle.handleId}</span>
                              <b title={handle.displayName}>{handle.displayName}</b>
                            </div>
                            {statePreview?.status === "loading" ? (
                              <div className="gis-agent-preview-layer-meta">正在加载预览…</div>
                            ) : null}
                            {statePreview?.status === "error" ? (
                              <div className="gis-agent-preview-layer-meta">预览失败：{statePreview.error}</div>
                            ) : null}
                            {pathText ? <div className="gis-agent-preview-layer-path" title={pathText}>{pathText}</div> : null}
                            {statePreview?.status === "error" ? (
                              <Button type="link" size="small" onClick={() => void loadLayerPreview(handle.handleId)}>重试预览</Button>
                            ) : null}
                          </div>
                          {isTemp ? (
                            <Button size="small" className="gis-agent-export-btn" icon={<Download size={12} />} onClick={() => void exportTempLayer(handle.handleId)}>导出</Button>
                          ) : null}
                        </div>
                      );
                    })}
                  </div>
                </section>
              </div>
            ) : null}
            <div className="gis-agent-main-column">
            <section className="gis-agent-chat" aria-label="AI 对话">
              {lastPrompt ? (
                <div className="gis-agent-last-prompt" title={lastPrompt}>
                  <span>最近指令</span>
                  <b>{lastPrompt}</b>
                </div>
              ) : null}
              <div className="gis-agent-chat-hint">
                {locked
                  ? "未选择文件：当前仅允许纯知识问答，禁止数据处理 Run；请先选择工作集文件。"
                  : autoApproveAll
                    ? "已开启自动批准全部操作：L2/L3 步骤将自动执行并记录日志，可在右上角随时关闭。"
                    : "仅可操作当前工作集句柄（L1/T1…）；L2 临时步骤默认展示确认卡片，L3 导出/入库必须确认。"}
              </div>
              <Input.TextArea
                value={state.prompt}
                disabled={running || busy}
                onChange={(event) => setState((previous) => ({ ...previous, prompt: event.target.value }))}
                autoSize={{ minRows: 2, maxRows: 4 }}
                placeholder={locked ? "未选择文件时仅可提问 GIS 知识问题；选择文件后可执行裁剪、缓冲、入库等操作…" : "例如：用行政区裁剪道路，统计长度并导出 CSV"}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                    event.preventDefault();
                    void startRun();
                  }
                }}
              />
              <div className="gis-agent-compose-actions">
                <Space size={6}>
                  <Button
                    type="primary"
                    size="small"
                    icon={<Send size={13} />}
                    disabled={running || busy || !state.prompt.trim()}
                    loading={busy}
                    onClick={() => void startRun()}
                  >
                    {locked ? "提问" : "发送指令"}
                  </Button>
                  {running ? (
                    <>
                      <Button size="small" danger icon={<CircleStop size={13} />} onClick={() => void abortRun()}>
                        停止
                      </Button>
                      <Button size="small" icon={<Pause size={13} />} onClick={() => void pauseRun()}>
                        本步结束后暂停
                      </Button>
                    </>
                  ) : null}
                </Space>
                {running ? (
                  <Space.Compact size="small" style={{ width: "100%", marginTop: 6 }}>
                    <Input
                      value={steerText}
                      onChange={(event) => setSteerText(event.target.value)}
                      placeholder="运行中纠偏指令（如：先只抽样 1000 条测试入库）"
                      onPressEnter={() => void steerRun()}
                    />
                    <Button size="small" icon={<Play size={12} />} disabled={!steerText.trim()} onClick={() => void steerRun()}>
                      纠偏
                    </Button>
                  </Space.Compact>
                ) : null}
              </div>
            </section>

            {state.pendingCheckpoints.length > 0 ? (
              <div className="gis-agent-checkpoints" ref={checkpointsRef}>
                {state.pendingCheckpoints.map((checkpoint) => (
                  <CheckpointCard
                    key={checkpoint.checkpointId}
                    checkpoint={checkpoint}
                    busy={!running && busy}
                    onResolve={resolveCheckpoint}
                  />
                ))}
              </div>
            ) : null}

            <section className="gis-agent-plan-wrap" aria-label="流程时间线">
              <div className="gis-agent-section-title">
                <span>流程时间线</span>
                <Text type="secondary" style={{ fontSize: 11 }}>{state.plan.length} 步</Text>
              </div>
              <PlanTimeline plan={state.plan} />
            </section>

            {outputHandles.length > 0 ? (
              <section className="gis-agent-outputs">
                <div className="gis-agent-section-title">
                  <span>产出（临时图层）</span>
                  <Text type="secondary" style={{ fontSize: 11 }}>{outputHandles.length} 个</Text>
                </div>
                {state.scope?.sessionTempDir ? (
                  <div className="gis-agent-temp-dir">
                    <span>临时图层目录：</span>
                    <code title={state.scope.sessionTempDir}>{state.scope.sessionTempDir}</code>
                    <Button size="small" type="link" icon={<Copy size={11} />} onClick={() => void copyLayerPath(state.scope!.sessionTempDir)}>
                      复制路径
                    </Button>
                  </div>
                ) : null}
                {outputHandles.map((handle) => {
                  const previewPath = layerPreviews[handle.handleId]?.data?.path;
                  return (
                    <div key={handle.handleId} className="gis-agent-output-row">
                      <span className="gis-agent-layer-id is-temp">{handle.handleId}</span>
                      <b className="gis-agent-output-name" title={handle.displayName}>{handle.displayName}</b>
                      <Text type="secondary" style={{ fontSize: 11 }}>
                        {rasterAwareSummary(handle)}
                      </Text>
                      {handle.kind === "temp_layer" ? (
                        <Space size={2}>
                          <Button size="small" className="gis-agent-export-btn" icon={<Download size={12} />} onClick={() => void exportTempLayer(handle.handleId)}>导出</Button>
                        </Space>
                      ) : null}
                      {previewPath ? (
                        <code className="gis-agent-output-path" title={previewPath}>{previewPath}</code>
                      ) : null}
                    </div>
                  );
                })}
              </section>
            ) : null}

            <section className="gis-agent-templates" aria-label="可复用流水线模板">
              <div className="gis-agent-section-title">
                <span>流水线模板</span>
                <Text type="secondary" style={{ fontSize: 11 }}>{templates.length} 个</Text>
              </div>
              {!running && state.runId && state.plan.length > 0 && state.plan.every((step) => step.status === "completed") ? (
                <div className="gis-agent-template-save">
                  <Input
                    size="small"
                    value={templateName}
                    onChange={(event) => setTemplateName(event.target.value)}
                    placeholder="模板名称（保存后可在任意匹配输入的会话复用）"
                    onPressEnter={() => void saveTemplate()}
                  />
                  <Button size="small" type="primary" onClick={() => void saveTemplate()}>保存为模板</Button>
                </div>
              ) : null}
              {templates.length === 0 ? (
                <div className="gis-agent-placeholder">暂无已保存模板；成功运行后可一键保存。</div>
              ) : templates.map((template) => (
                <div key={template.id} className="gis-agent-template-row">
                  <div className="gis-agent-template-info">
                    <b>{template.name}</b>
                    <Tag color="blue" style={{ marginInlineStart: 4 }}>{template.stepCount} 步</Tag>
                    <div>
                      <Text type="secondary" style={{ fontSize: 11 }}>
                        输入：{template.inputHandles.join(" / ")} · 产出：{template.outputs.join(" / ") || "导出文件"}
                      </Text>
                    </div>
                  </div>
                  <Space size={4}>
                    <Tooltip title="使用当前会话工作集按模板批量执行（L3 步骤仍需确认）">
                      <Button size="small" disabled={running || busy || !sessionRef.current} onClick={() => void runTemplate(template.id)}>复用</Button>
                    </Tooltip>
                    <Button size="small" danger onClick={() => void deleteTemplate(template.id)}>删除</Button>
                  </Space>
                </div>
              ))}
            </section>

            <section className={`gis-agent-console${consoleOpen ? " is-open" : ""}`} aria-label="实时日志控制台">
              <button
                type="button"
                className="gis-agent-console-toggle"
                onClick={() => setConsoleOpen((value) => !value)}
                aria-expanded={consoleOpen}
              >
                <span className="gis-agent-console-toggle-title">
                  <span className="gis-agent-console-icon"><SquareTerminal size={13} /></span>
                  <span className="gis-agent-console-label">实时日志控制台</span>
                  <em className="gis-agent-console-count">{totalLogCount}</em>
                </span>
                <span className="gis-agent-console-chevron">
                  {consoleOpen ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
                </span>
              </button>
              {consoleOpen ? (
                <div className="gis-agent-console-body">
                  <div className="gis-agent-console-toolbar">
                    <Select
                      size="small"
                      value={filters.level}
                      style={{ width: 92 }}
                      onChange={(level) => setFilters((previous) => ({ ...previous, level }))}
                      options={["all", "debug", "info", "warn", "error"].map((value) => ({ value, label: value === "all" ? "全部级别" : value.toUpperCase() }))}
                    />
                    <Select
                      size="small"
                      value={filters.source}
                      style={{ width: 96 }}
                      onChange={(source) => setFilters((previous) => ({ ...previous, source }))}
                      options={["all", "gdal", "sql", "guard", "agent"].map((value) => ({ value, label: value === "all" ? "全部来源" : value.toUpperCase() }))}
                    />
                    <Select
                      size="small"
                      allowClear
                      placeholder="按步骤过滤"
                      style={{ width: 116 }}
                      value={filters.stepId}
                      onChange={(stepId) => setFilters((previous) => ({ ...previous, stepId }))}
                      options={state.plan.map((step) => ({ value: step.stepId, label: `${step.stepId} · ${step.toolName}` }))}
                    />
                    <Input
                      size="small"
                      allowClear
                      prefix={<Search size={11} />}
                      placeholder="搜索日志"
                      style={{ flex: 1, minWidth: 100 }}
                      value={filters.search}
                      onChange={(event) => setFilters((previous) => ({ ...previous, search: event.target.value }))}
                    />
                  </div>
                  <div className="gis-agent-console-actions">
                    <Button size="small" icon={<Download size={12} />} disabled={!state.runId} onClick={() => void exportLog("log")}>导出 .log</Button>
                    <Button size="small" icon={<Download size={12} />} disabled={!state.runId} onClick={() => void exportLog("json")}>导出 .json</Button>
                    <Button size="small" icon={<Copy size={12} />} disabled={!findCopyableOgrCommand(state.logs)} onClick={() => void copyCommand()}>复制等价 CLI 命令</Button>
                    <Text type="secondary" className="gis-agent-console-note">
                      环形缓冲 {MAX_LOG_LINES.toLocaleString("en-US")} 条 · 渲染最近 500 条
                    </Text>
                  </div>
                  <div className="gis-agent-log-view" role="log" aria-live="polite">
                    {filteredLogs.length === 0 ? (
                      <div className="gis-agent-console-empty">
                        <SquareTerminal size={15} />
                        <span>暂无日志，运行指令后将在这里实时显示执行轨迹</span>
                      </div>
                    ) : (
                      filteredLogs.map((line) => (
                        <div key={line.id} className={`gis-agent-log-line is-${line.level} source-${line.source}`}>
                          <span className="gis-agent-log-time">{formatLogTimestamp(line.timestamp)}</span>
                          <span className={`gis-agent-log-source is-${line.source}`}>{line.source.toUpperCase()}</span>
                          {line.level !== "info" ? (
                            <span className={`gis-agent-log-level is-${line.level}`}>
                              {line.level === "error" ? "ERR" : line.level === "warn" ? "WARN" : "DBG"}
                            </span>
                          ) : null}
                          <span className="gis-agent-log-text">{line.text}</span>
                        </div>
                      ))
                    )}
                  </div>
                </div>
              ) : null}
            </section>
            </div>
          </div>
        </aside>
      )}
    </div>
  );
}
