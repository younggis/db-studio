import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import {
  Alert, Button, Checkbox, Input, InputNumber, Modal, Progress, Select, Space, Tag, Tooltip, Typography, message,
} from "antd";
import {
  ArrowUp, ChevronDown, ChevronUp, CircleStop, Copy, Database, Download, FilePlus2, FolderOpen, History, Layers3, Maximize2, Minimize2, PanelRight, Pause, Play,
  Plus, Search, Sparkles, SquareTerminal, X,
} from "lucide-react";
import type { AgentRunEvent, SessionScopeSummary } from "@db-studio/gis-agent";
import type { CheckpointDecision, EditableFieldSpec } from "@db-studio/gis-agent";
import type {
  GisAgentDatabaseConnectionSummary,
  GisAgentLayerPreview,
  GisAgentRuntimeInfo,
  GisAgentTransport,
  GisTemplateSummary,
} from "./transport";
import GisAgentMapPreview, { type GisAgentMapLayer } from "./GisAgentMapPreview";
import MarkdownView from "./MarkdownView";
import {
  PausedOnErrorCard,
  PipelineLineageBar,
  PrintLayoutPreviewCard,
  SpatialManifestStrip,
  StepHarnessBadges,
} from "./SpatialHarnessWidgets";
import { SAMPLE_GIS_LAYERS, SAMPLE_GIS_PROMPTS } from "./sample-workspace";
import {
  deleteSavedAgentSession,
  loadSavedAgentSessions,
  upsertSavedAgentSession,
  type SavedGisAgentSessionSnapshot,
} from "./gis-agent-sessions";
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

interface GisAgentHistoryEntry {
  id: string;
  timestamp: string;
  prompt: string;
  files: string[];
}

const HISTORY_STORAGE_KEY = "dbstudio.gisAgent.history";
const MAX_HISTORY_ENTRIES = 40;

function loadGisAgentHistory(): GisAgentHistoryEntry[] {
  try {
    const parsed = JSON.parse(window.localStorage.getItem(HISTORY_STORAGE_KEY) ?? "[]") as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((entry): entry is GisAgentHistoryEntry =>
        Boolean(entry)
        && typeof entry === "object"
        && typeof (entry as GisAgentHistoryEntry).id === "string"
        && typeof (entry as GisAgentHistoryEntry).timestamp === "string"
        && typeof (entry as GisAgentHistoryEntry).prompt === "string"
        && Array.isArray((entry as GisAgentHistoryEntry).files))
      .map((entry) => ({
        id: entry.id,
        timestamp: entry.timestamp,
        prompt: entry.prompt,
        files: entry.files.filter((file): file is string => typeof file === "string" && file.length > 0),
      }))
      .slice(0, MAX_HISTORY_ENTRIES);
  } catch {
    return [];
  }
}

function fileBaseName(filePath: string): string {
  return filePath.split(/[\\/]/).pop() || filePath;
}

function formatHistoryTime(timestamp: string): string {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return timestamp;
  return date.toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

function getGisPageBounds(): { left: number; top: number; right: number; bottom: number } {
  const host = document.getElementById("gis-page-overlay-root");
  const rect = host?.getBoundingClientRect();
  const safeViewportBottom = window.innerHeight - 44;
  if (rect && rect.width > 0 && rect.height > 0) {
    return {
      left: rect.left,
      top: rect.top,
      right: Math.min(rect.right, window.innerWidth),
      bottom: Math.min(rect.bottom - 12, safeViewportBottom),
    };
  }
  return { left: 0, top: 0, right: window.innerWidth, bottom: safeViewportBottom };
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
  transport,
  connectionLabels,
  onAddFiles,
  onLoadSample,
  onOpenDatabaseModal,
  onRevokeConnection,
  onClose,
}: {
  scope?: SessionScopeSummary;
  disabled: boolean;
  transport: GisAgentTransport;
  connectionLabels: Record<string, string>;
  onAddFiles: (paths: string[]) => void;
  onLoadSample?: () => void;
  onOpenDatabaseModal?: () => void;
  onRevokeConnection?: (connectionId: string) => void;
  onClose: () => void;
}) {
  const inputs = scope?.activeInputs ?? [];
  const temps = scope?.tempLayers ?? [];
  const authorizedEntries = Object.entries(scope?.authorizedConnections ?? {});
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const handleSelectFiles = async () => {
    if (transport.openGisFiles) {
      const paths = await transport.openGisFiles();
      if (paths?.length) onAddFiles(paths);
      return;
    }
    fileInputRef.current?.click();
  };
  const handleBrowserFiles = async (fileList: FileList | null) => {
    if (!fileList || fileList.length === 0 || !transport.resolveFiles) return;
    try {
      const paths = await transport.resolveFiles(Array.from(fileList));
      if (paths.length) onAddFiles(paths);
    } catch (error) {
      message.error(errorText(error));
    }
  };
  return (
    <section className="gis-agent-layers" aria-label="当前工作集">
      <input
        ref={fileInputRef}
        type="file"
        multiple
        style={{ display: "none" }}
        accept=".geojson,.json,.gpkg,.shp,.kml,.gml,.gpx,.tab,.mif,.fgb,.tif,.tiff,.img,.dem,.asc,.vrt,.zip"
        onChange={(event) => {
          void handleBrowserFiles(event.target.files);
          event.target.value = "";
        }}
      />
      <div className="gis-agent-layers-head">
        <span className="gis-agent-layers-title">
          <Layers3 size={14} />
          <span>当前工作集</span>
          {inputs.length + temps.length > 0 ? (
            <em className="gis-agent-count-badge">{inputs.length + temps.length}</em>
          ) : null}
        </span>
        <Space size={6}>
          <Button size="small" className="gis-agent-file-btn" icon={<FilePlus2 size={12} />} disabled={disabled} onClick={() => void handleSelectFiles()}>选择文件</Button>
          {onLoadSample && inputs.length === 0 && temps.length === 0 ? (
            <Tooltip title="加载内置示范行政区与路网 GeoJSON，零配置立即体验 GIS AI 助手">
              <Button size="small" icon={<Sparkles size={12} />} disabled={disabled} onClick={onLoadSample}>加载示例</Button>
            </Tooltip>
          ) : null}
          {onOpenDatabaseModal ? (
            <Button size="small" icon={<Database size={12} />} disabled={disabled} onClick={onOpenDatabaseModal}>关联数据库</Button>
          ) : null}
          {scope && (
            <Tooltip title="关闭会话并清理临时目录">
              <Button size="small" icon={<X size={12} />} disabled={disabled} onClick={onClose} aria-label="关闭工作集" />
            </Tooltip>
          )}
        </Space>
      </div>
      {inputs.length === 0 && temps.length === 0 && authorizedEntries.length === 0 ? (
        <div
          className="gis-agent-layers-empty"
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => {
            event.preventDefault();
            if (disabled) return;
            void handleBrowserFiles(event.dataTransfer.files);
          }}
        >
          <span className="gis-agent-layers-empty-icon"><FilePlus2 size={18} /></span>
          <div>
            <b>选择或拖入矢量 / 栅格文件{onOpenDatabaseModal ? "，或关联 PostGIS 数据库" : ""}</b>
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
          {authorizedEntries.map(([connectionId, access]) => {
            const label = connectionLabels[connectionId] || connectionId;
            const modeText = access.mode === "read_write" ? "读写" : "只读";
            const schemaText = access.allowedSchemas?.length ? ` · ${access.allowedSchemas.join(",")}` : " · 全部 Schema";
            return (
              <span
                key={`db-${connectionId}`}
                className={`gis-agent-db-chip${access.mode === "read_write" ? " is-rw" : ""}`}
                title={`已授权 PostGIS 连接：${label} (${modeText}${schemaText})`}
              >
                <Database size={11} />
                <span>{label} · {modeText}{schemaText}</span>
                {onRevokeConnection ? (
                  <button
                    type="button"
                    className="gis-agent-db-chip-close"
                    disabled={disabled}
                    onClick={() => onRevokeConnection(connectionId)}
                    aria-label={`取消授权 ${label}`}
                    title="取消数据库授权"
                  >
                    ×
                  </button>
                ) : null}
              </span>
            );
          })}
        </div>
      )}
    </section>
  );
}

function DatabaseConnectModal({
  open,
  transport,
  onClose,
  onAuthorize,
  onAddTable,
}: {
  open: boolean;
  transport: GisAgentTransport;
  onClose: () => void;
  onAuthorize: (input: {
    connectionId: string;
    label: string;
    mode: "read_only" | "read_write";
    allowedSchemas?: string[];
  }) => Promise<boolean>;
  onAddTable: (input: {
    connectionId: string;
    label: string;
    mode: "read_only" | "read_write";
    allowedSchemas?: string[];
    schema: string;
    tableName: string;
  }) => Promise<boolean>;
}) {
  const [connections, setConnections] = useState<GisAgentDatabaseConnectionSummary[]>([]);
  const [loadingConnections, setLoadingConnections] = useState(false);
  const [selectedConnectionId, setSelectedConnectionId] = useState<string>();
  const [databases, setDatabases] = useState<string[]>([]);
  const [selectedDatabase, setSelectedDatabase] = useState<string>();
  const [effectiveConnectionId, setEffectiveConnectionId] = useState<string>();
  const [schemas, setSchemas] = useState<string[]>([]);
  const [loadingSchemas, setLoadingSchemas] = useState(false);
  const [mode, setMode] = useState<"read_only" | "read_write">("read_write");
  const [allowedSchemas, setAllowedSchemas] = useState<string[]>([]);
  const [tableSchema, setTableSchema] = useState<string>("public");
  const [tables, setTables] = useState<string[]>([]);
  const [loadingTables, setLoadingTables] = useState(false);
  const [selectedTable, setSelectedTable] = useState<string>();
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!open || !transport.listDatabaseConnections) return;
    setLoadingConnections(true);
    void transport.listDatabaseConnections()
      .then((list) => {
        setConnections(list);
        if (list.length > 0 && !selectedConnectionId) {
          setSelectedConnectionId(list[0]!.id);
        }
      })
      .catch((error) => message.error(errorText(error)))
      .finally(() => setLoadingConnections(false));
  }, [open, transport]);

  useEffect(() => {
    if (!open || !selectedConnectionId) {
      setDatabases([]);
      setSelectedDatabase(undefined);
      setEffectiveConnectionId(undefined);
      return;
    }
    const conn = connections.find((item) => item.id === selectedConnectionId);
    setEffectiveConnectionId(selectedConnectionId);
    setSelectedDatabase(conn?.database);
    if (!transport.listDatabaseDatabases) {
      setDatabases(conn?.database ? [conn.database] : []);
      return;
    }
    void transport.listDatabaseDatabases(selectedConnectionId)
      .then((list) => {
        setDatabases(list);
        if (conn?.database && list.includes(conn.database)) {
          setSelectedDatabase(conn.database);
        } else if (list.length > 0) {
          setSelectedDatabase(list[0]);
        }
      })
      .catch(() => setDatabases(conn?.database ? [conn.database] : []));
  }, [open, selectedConnectionId, connections, transport]);

  useEffect(() => {
    if (!open || !selectedConnectionId) return;
    let cancelled = false;
    const resolveAndLoadSchemas = async () => {
      setLoadingSchemas(true);
      try {
        let scopedId = selectedConnectionId;
        const conn = connections.find((item) => item.id === selectedConnectionId);
        if (selectedDatabase && conn?.database && selectedDatabase !== conn.database && transport.openDatabaseScope) {
          scopedId = await transport.openDatabaseScope(selectedConnectionId, selectedDatabase);
        }
        if (cancelled) return;
        setEffectiveConnectionId(scopedId);
        if (transport.listDatabaseSchemas) {
          const schemaList = await transport.listDatabaseSchemas(scopedId);
          if (cancelled) return;
          setSchemas(schemaList);
          const defaultSchema = schemaList.includes("public") ? "public" : (schemaList[0] ?? "public");
          setTableSchema(defaultSchema);
        }
      } catch (error) {
        if (!cancelled) message.error(errorText(error));
      } finally {
        if (!cancelled) setLoadingSchemas(false);
      }
    };
    void resolveAndLoadSchemas();
    return () => { cancelled = true; };
  }, [open, selectedConnectionId, selectedDatabase, connections, transport]);

  useEffect(() => {
    if (!open || !effectiveConnectionId || !tableSchema || !transport.listDatabaseTables) {
      setTables([]);
      setSelectedTable(undefined);
      return;
    }
    let cancelled = false;
    setLoadingTables(true);
    void transport.listDatabaseTables(effectiveConnectionId, tableSchema)
      .then((list) => {
        if (cancelled) return;
        setTables(list);
        setSelectedTable(list[0]);
      })
      .catch(() => {
        if (!cancelled) {
          setTables([]);
          setSelectedTable(undefined);
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingTables(false);
      });
    return () => { cancelled = true; };
  }, [open, effectiveConnectionId, tableSchema, transport]);

  const activeConnection = connections.find((item) => item.id === selectedConnectionId);
  const connectionLabel = activeConnection
    ? `${activeConnection.name}${selectedDatabase ? ` / ${selectedDatabase}` : ""}`
    : (effectiveConnectionId ?? "");

  const handleAuthorizeOnly = async () => {
    if (!effectiveConnectionId) {
      message.warning("请先选择一个 PostgreSQL/PostGIS 连接。");
      return;
    }
    setSubmitting(true);
    try {
      const ok = await onAuthorize({
        connectionId: effectiveConnectionId,
        label: connectionLabel,
        mode,
        ...(allowedSchemas.length > 0 ? { allowedSchemas } : {}),
      });
      if (ok) onClose();
    } finally {
      setSubmitting(false);
    }
  };

  const handleAddTable = async () => {
    if (!effectiveConnectionId || !tableSchema || !selectedTable) {
      message.warning("请选择要加入工作集的 Schema 与空间表。");
      return;
    }
    setSubmitting(true);
    try {
      const mergedSchemas = allowedSchemas.length > 0
        ? [...new Set([...allowedSchemas, tableSchema])]
        : undefined;
      const ok = await onAddTable({
        connectionId: effectiveConnectionId,
        label: connectionLabel,
        mode,
        ...(mergedSchemas ? { allowedSchemas: mergedSchemas } : {}),
        schema: tableSchema,
        tableName: selectedTable,
      });
      if (ok) onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Modal
      title="关联空间数据库（受控读写授权）"
      open={open}
      onCancel={onClose}
      footer={null}
      width={580}
      centered
      destroyOnHidden
    >
      <div className="gis-agent-db-modal-form">
        <Alert
          type="info"
          showIcon
          message="支持 PostgreSQL/PostGIS、MySQL、MariaDB、SQL Server、Oracle 与 SQLite/SpatiaLite；密码仅在服务端执行前注入，写入前需 L3 审批。"
        />
        <div className="gis-agent-db-modal-row">
          <div className="gis-agent-db-modal-field">
            <label>数据库连接</label>
            <Select
              loading={loadingConnections}
              value={selectedConnectionId}
              onChange={(val) => {
                setSelectedConnectionId(val);
                setAllowedSchemas([]);
              }}
              placeholder={connections.length ? "选择已保存的空间数据库连接" : "暂无可用的空间数据库连接"}
              options={connections.map((conn) => ({
                value: conn.id,
                label: `[${conn.engine.toUpperCase()}] ${conn.name}${conn.endpoint ? ` (${conn.endpoint})` : ""}`,
              }))}
            />
          </div>
          <div className="gis-agent-db-modal-field">
            <label>数据库</label>
            <Select
              value={selectedDatabase}
              onChange={(val) => {
                setSelectedDatabase(val);
                setAllowedSchemas([]);
              }}
              disabled={!selectedConnectionId || databases.length === 0}
              placeholder="默认数据库"
              options={databases.map((db) => ({ value: db, label: db }))}
            />
          </div>
        </div>

        <div className="gis-agent-db-modal-row">
          <div className="gis-agent-db-modal-field">
            <label>授权模式</label>
            <Select
              value={mode}
              onChange={(val) => setMode(val)}
              options={[
                { value: "read_write", label: "读写（可读取表 & 导入文件/中间产物）" },
                { value: "read_only", label: "只读（仅允许读取表与导出，禁止写入）" },
              ]}
            />
          </div>
          <div className="gis-agent-db-modal-field">
            <label>允许访问的 Schema（留空表示全部）</label>
            <Select
              mode="multiple"
              allowClear
              loading={loadingSchemas}
              value={allowedSchemas}
              onChange={setAllowedSchemas}
              placeholder="全部 Schema"
              options={schemas.map((s) => ({ value: s, label: s }))}
            />
          </div>
        </div>

        <div>
          <Button
            type="primary"
            icon={<Database size={13} />}
            loading={submitting}
            disabled={!effectiveConnectionId}
            onClick={() => void handleAuthorizeOnly()}
          >
            仅授权此连接（支持直接导入文件 / 中间产物）
          </Button>
        </div>

        {transport.addPostgisTable && activeConnection?.engine === "postgres" ? (
          <div className="gis-agent-db-modal-section">
            <b>将 PostGIS 空间表加入当前工作集（可选）</b>
            <div className="gis-agent-db-modal-row">
              <div className="gis-agent-db-modal-field">
                <label>Schema</label>
                <Select
                  loading={loadingSchemas}
                  value={tableSchema}
                  onChange={setTableSchema}
                  options={schemas.map((s) => ({ value: s, label: s }))}
                />
              </div>
              <div className="gis-agent-db-modal-field">
                <label>表名</label>
                <Select
                  showSearch
                  loading={loadingTables}
                  value={selectedTable}
                  onChange={setSelectedTable}
                  placeholder="选择空间表"
                  options={tables.map((t) => ({ value: t, label: t }))}
                />
              </div>
            </div>
            <div>
              <Button
                icon={<FilePlus2 size={13} />}
                loading={submitting}
                disabled={!effectiveConnectionId || !selectedTable}
                onClick={() => void handleAddTable()}
              >
                授权并加入工作集（注册为 L* 图层）
              </Button>
            </div>
          </div>
        ) : null}
      </div>
    </Modal>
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
              {step.recovered ? <Tag color="warning">已自动换方案</Tag> : null}
            </div>
            {step.thought ? (
              <div className="gis-agent-step-args">思考：{step.thought.slice(0, 240)}</div>
            ) : null}
            <div className="gis-agent-step-meta">
              <code>{step.toolName}</code>
              <span>{arrow}</span>
              {step.durationMs !== undefined ? <span>{(step.durationMs / 1000).toFixed(2)}s</span> : null}
            </div>
            {step.status === "running" && step.percent !== undefined ? (
              <Progress percent={Math.round(step.percent)} size="small" showInfo />
            ) : null}
            {step.args && Object.keys(step.args).length > 0 ? (
              <div className="gis-agent-step-args">
                参数 {JSON.stringify(step.args).slice(0, 320)}
              </div>
            ) : null}
            {step.summary ? <div className="gis-agent-step-summary">{step.summary}</div> : null}
            {step.warnings?.length ? (
              <div className="gis-agent-step-warnings">{step.warnings.join("；")}</div>
            ) : null}
            <StepHarnessBadges
              verifierReport={step.verifierReport}
              guardrailDecisions={step.guardrailDecisions}
            />
          </div>
        );
      })}
    </div>
  );
}

export interface GisAgentPanelProps {
  active?: boolean;
  transport: GisAgentTransport;
  mode?: "drawer" | "standalone";
  initialOpen?: boolean;
  onImportToDatabase?: (filePath: string, displayName: string) => void;
}

export default function GisAgentPanel({ active = true, initialOpen = false, transport, mode = "drawer", onImportToDatabase }: GisAgentPanelProps) {
  const isStandalone = mode === "standalone";
  const [open, setOpen] = useState(isStandalone || initialOpen);
  const [maximized, setMaximized] = useState(true);
  const [lastSubmittedPrompt, setLastSubmittedPrompt] = useState("");
  const isPanelOpen = isStandalone || open;
  const isMaximized = !isStandalone && maximized;

  useEffect(() => {
    if (isStandalone) return;
    window.dispatchEvent(new CustomEvent("db-studio:spatial-harness-open-changed", { detail: { open: isPanelOpen } }));
  }, [isStandalone, isPanelOpen]);

  useEffect(() => {
    if (isStandalone) return;
    const onOpenSpatialHarness = () => {
      setDragPosition(null);
      setMaximized(true);
      setOpen(true);
    };
    const onCloseSpatialHarness = () => {
      setOpen(false);
    };
    window.addEventListener("db-studio:open-spatial-harness", onOpenSpatialHarness);
    window.addEventListener("db-studio:close-spatial-harness", onCloseSpatialHarness);
    return () => {
      window.removeEventListener("db-studio:open-spatial-harness", onOpenSpatialHarness);
      window.removeEventListener("db-studio:close-spatial-harness", onCloseSpatialHarness);
    };
  }, [isStandalone]);
  const [dragPosition, setDragPosition] = useState<{ left: number; top: number } | null>(() => {
    try {
      const saved = JSON.parse(window.localStorage.getItem("dbstudio.gisAgent.position") ?? "null") as { left?: unknown; top?: unknown } | null;
      if (saved && typeof saved.left === "number" && Number.isFinite(saved.left) && typeof saved.top === "number" && Number.isFinite(saved.top)) {
        return { left: saved.left, top: saved.top };
      }
    } catch { /* ignore malformed saved position */ }
    return null;
  });
  const [dragging, setDragging] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const dragStateRef = useRef<{ pointerId: number; startX: number; startY: number; originLeft: number; originTop: number; moved: boolean; source: "launcher" | "panel" } | null>(null);
  const suppressLauncherClickRef = useRef(false);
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
  const historySectionRef = useRef<HTMLElement | null>(null);
  const sessionFilePathsRef = useRef<Record<string, string>>({});
  const [history, setHistory] = useState<GisAgentHistoryEntry[]>(loadGisAgentHistory);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [rightCanvasOpen, setRightCanvasOpen] = useState(true);
  const [layerPreviews, setLayerPreviews] = useState<Record<string, LayerPreviewState>>({});
  const [layerVisibility, setLayerVisibility] = useState<Record<string, boolean>>({});
  const previewRequestsRef = useRef<Set<string>>(new Set());
  const [consoleOpen, setConsoleOpen] = useState(false);
  const [collapsedSections, setCollapsedSections] = useState({ preview: false, timeline: false, outputs: false });
  const toggleSection = (key: keyof typeof collapsedSections) => {
    setCollapsedSections((previous) => ({ ...previous, [key]: !previous[key] }));
  };
  const [busy, setBusy] = useState(false);
  const [lastPrompt, setLastPrompt] = useState("");
  const [steerText, setSteerText] = useState("");
  const [filters, setFilters] = useState<{ stepId?: string; level: "all" | "info" | "warn" | "error" | "debug"; source: "all" | "agent" | "gdal" | "sql" | "guard"; search: string }>({
    level: "all", source: "all", search: "",
  });
  const [templates, setTemplates] = useState<GisTemplateSummary[]>([]);
  const [templateName, setTemplateName] = useState("");
  const [dbModalOpen, setDbModalOpen] = useState(false);
  const [connectionLabels, setConnectionLabels] = useState<Record<string, string>>({});
  const [savedSessions, setSavedSessions] = useState<SavedGisAgentSessionSnapshot[]>(loadSavedAgentSessions);
  const [sampleLoaded, setSampleLoaded] = useState(false);
  const [batchStatus, setBatchStatus] = useState<{
    running: boolean;
    templateName: string;
    total: number;
    completed: number;
    results: Array<{ file: string; status: "success" | "failed"; detail: string }>;
  } | null>(null);
  const batchWaiterRef = useRef<{ runId: string; resolve: (outcome: { ok: boolean; detail: string }) => void } | null>(null);
  const sessionRef = useRef<string | undefined>(undefined);
  const runRef = useRef<string | undefined>(undefined);
  const runStartedAtRef = useRef<number | null>(null);
  const runLogStartRef = useRef<number>(0);
  const [runElapsedMs, setRunElapsedMs] = useState<number>(0);
  const [thinkingOpen, setThinkingOpen] = useState<boolean>(true);
  const canConnectDatabase = Boolean(transport.listDatabaseConnections && transport.authorizeConnection);

  const refreshTemplates = () => {
    void transport.listTemplates().then(setTemplates).catch(() => undefined);
  };

  async function refreshRuntime(attempt = 0) {
    const request = ++runtimeRequestRef.current;
    if (attempt === 0) setRuntimeLoading(true);
    try {
      const info = await transport.runtime();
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
    if (isPanelOpen) refreshTemplates();
  }, [isPanelOpen, transport]);

  useEffect(() => {
    if (!isPanelOpen && !active) return;
    void refreshRuntime(0);
  }, [isPanelOpen, active, transport]);

  useEffect(() => {
    const unsubscribe = transport.onEvent(({ sessionId, event }) => {
      const waiter = batchWaiterRef.current;
      if (waiter && "runId" in event && event.runId === waiter.runId) {
        if (event.type === "run_completed") {
          batchWaiterRef.current = null;
          waiter.resolve({ ok: true, detail: `产出 ${event.finalOutputs?.length ?? 0} 个图层` });
        } else if (event.type === "run_failed") {
          batchWaiterRef.current = null;
          waiter.resolve({ ok: false, detail: event.error || "执行失败" });
        } else if (event.type === "run_aborted") {
          batchWaiterRef.current = null;
          waiter.resolve({ ok: false, detail: event.reason || "已中止" });
        }
      }
      if (sessionRef.current && sessionId !== sessionRef.current) return;
      if (event.type === "run_started") runRef.current = event.runId;
      setState((previous) => reduceGisAgentEvent(previous, event));
      if (event.type === "tool_result" || event.type === "run_completed") {
        const activeSession = sessionRef.current;
        if (activeSession) {
          void transport.getSession(activeSession)
            .then((session) => setState((previous) => ({ ...previous, scope: session.scope })))
            .catch(() => undefined);
        }
      }
    });
    return unsubscribe;
  }, [transport]);

  // Persist completed/updated session snapshot so users can restore past runs across restarts.
  useEffect(() => {
    if (state.running || !state.runId) return;
    if (!state.lastMessage && state.plan.length === 0) return;
    const files = [...new Set(Object.values(sessionFilePathsRef.current).filter(Boolean))];
    const title = (lastPrompt || state.lastMessage || "GIS 分析会话").slice(0, 48);
    const updated = upsertSavedAgentSession({
      id: state.runId,
      updatedAt: new Date().toISOString(),
      title,
      files,
      state: {
        plan: state.plan,
        lastMessage: state.lastMessage,
        finalOutputs: state.finalOutputs,
        runId: state.runId,
      },
    });
    setSavedSessions(updated);
  }, [state.running, state.runId, state.lastMessage, state.plan.length]);

  // Listen for SQL Spatial Result -> GIS AI Agent one-click handoff.
  useEffect(() => {
    const handler = (event: Event) => {
      const detail = (event as CustomEvent<{ filename?: string; content?: string }>).detail;
      if (!detail?.content || !transport.addGeoJson) return;
      if (!isStandalone) setOpen(true);
      void (async () => {
        setBusy(true);
        try {
          const sessionId = await ensureActiveSession();
          if (!sessionId) return;
          const added = await transport.addGeoJson!(sessionId, {
            filename: detail.filename || "sql_spatial_result.geojson",
            content: detail.content!,
          });
          setState((previous) => ({ ...previous, scope: added.scope, error: undefined }));
          message.success(`已接收 SQL 空间结果：${added.added.handleId} · ${added.added.displayName}`);
        } catch (error) {
          pushLocalError(error);
        } finally {
          setBusy(false);
        }
      })();
    };
    window.addEventListener("db-studio:gis-agent-ingest-geojson", handler);
    return () => window.removeEventListener("db-studio:gis-agent-ingest-geojson", handler);
  }, [transport, isStandalone]);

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
      const targetHandle = [...(state.scope?.activeInputs ?? []), ...(state.scope?.tempLayers ?? [])]
        .find((handle) => handle.handleId === handleId);
      const totalFeatures = targetHandle?.metadata.featureCount ?? 0;
      const limit = Math.min(2_000, Math.max(500, totalFeatures));
      const preview = await transport.previewLayer(sessionId, handleId, { limit });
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
      const exported = await transport.exportLayer(sessionId, handleId);
      if (exported?.path) message.success({ content: `已导出临时图层：${exported.path}`, duration: 8 });
    } catch (error) {
      pushLocalError(error);
    }
  }

  const previewHandleKey = useMemo(() => [
    ...(state.scope?.activeInputs ?? []),
    ...(state.scope?.tempLayers ?? []),
  ]
    .map((handle) => handle.handleId)
    .join(","), [state.scope]);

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

  useEffect(() => {
    try {
      window.localStorage.setItem(HISTORY_STORAGE_KEY, JSON.stringify(history.slice(0, MAX_HISTORY_ENTRIES)));
    } catch { /* localStorage may be disabled */ }
  }, [history]);

  useEffect(() => {
    if (!historyOpen) return;
    historySectionRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [historyOpen]);

  const toggleAutoApproveAll = (checked: boolean) => {
    setAutoApproveAll(checked);
    try {
      window.localStorage.setItem("dbstudio.gisAgent.autoApproveAll", checked ? "1" : "0");
    } catch { /* localStorage may be disabled */ }
  };

  const saveDragPosition = (position: { left: number; top: number } | null) => {
    try {
      if (position) window.localStorage.setItem("dbstudio.gisAgent.position", JSON.stringify(position));
      else window.localStorage.removeItem("dbstudio.gisAgent.position");
    } catch { /* localStorage may be disabled */ }
  };

  const clampRootPosition = (left: number, top: number) => {
    const rect = rootRef.current?.getBoundingClientRect();
    const bounds = getGisPageBounds();
    const margin = 12;
    const maxAllowedHeight = Math.max(360, bounds.bottom - bounds.top - margin * 2);
    const width = rect?.width && rect.width > 0 ? rect.width : 460;
    const measuredHeight = rect?.height && rect.height > 0 ? rect.height : 0;
    const height = open
      ? Math.min(maxAllowedHeight, Math.max(measuredHeight, 560))
      : (measuredHeight || 40);
    const minLeft = bounds.left + margin;
    const minTop = bounds.top + margin;
    const maxLeft = Math.max(minLeft, bounds.right - width - margin);
    const maxTop = Math.max(minTop, bounds.bottom - height - margin);
    return {
      left: Math.min(Math.max(minLeft, left), maxLeft),
      top: Math.min(Math.max(minTop, top), maxTop),
    };
  };

  useEffect(() => {
    if (isStandalone || !dragPosition || (open && maximized)) return;
    const clamped = clampRootPosition(dragPosition.left, dragPosition.top);
    if (clamped.left !== dragPosition.left || clamped.top !== dragPosition.top) setDragPosition(clamped);
  }, [isStandalone, open, maximized, dragPosition]);

  useEffect(() => {
    if (isStandalone || !open || maximized || !dragPosition) return;
    const node = rootRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      setDragPosition((current) => {
        if (!current) return current;
        const clamped = clampRootPosition(current.left, current.top);
        return clamped.left !== current.left || clamped.top !== current.top ? clamped : current;
      });
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [isStandalone, open, maximized, Boolean(dragPosition)]);

  useEffect(() => {
    const handleResize = () => {
      if (!dragPosition || (open && maximized)) return;
      setDragPosition(clampRootPosition(dragPosition.left, dragPosition.top));
    };
    window.addEventListener("resize", handleResize);
    return () => window.removeEventListener("resize", handleResize);
  }, [dragPosition, open, maximized]);

  const startRootDrag = (event: ReactPointerEvent<HTMLElement>, source: "launcher" | "panel") => {
    if (isStandalone || event.button !== 0 || (source === "panel" && isMaximized)) return;
    if (source === "panel") {
      const target = event.target as HTMLElement | null;
      if (target?.closest("button,input,label,textarea,.ant-checkbox-wrapper,.ant-tag,.ant-select,.ant-input,a")) return;
    }
    const rect = rootRef.current?.getBoundingClientRect();
    if (!rect) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    dragStateRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originLeft: dragPosition?.left ?? rect.left,
      originTop: dragPosition?.top ?? rect.top,
      moved: false,
      source,
    };
    setDragging(true);
  };

  const moveRootDrag = (event: ReactPointerEvent<HTMLElement>) => {
    const drag = dragStateRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    if (!drag.moved && Math.hypot(dx, dy) < 3) return;
    drag.moved = true;
    event.preventDefault();
    setDragPosition(clampRootPosition(drag.originLeft + dx, drag.originTop + dy));
  };

  const endRootDrag = (event: ReactPointerEvent<HTMLElement>) => {
    const drag = dragStateRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    dragStateRef.current = null;
    setDragging(false);
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    if (drag.moved) {
      if (drag.source === "launcher") suppressLauncherClickRef.current = true;
      setDragPosition((current) => {
        if (current) saveDragPosition(current);
        return current;
      });
    }
  };

  const handleLoadSampleWorkspace = async () => {
    if (!transport.addGeoJson || running || busy) return;
    setBusy(true);
    try {
      const sessionId = await ensureActiveSession();
      if (!sessionId) return;
      let latestScope = state.scope;
      for (const sample of SAMPLE_GIS_LAYERS) {
        const added = await transport.addGeoJson(sessionId, {
          filename: sample.filename,
          content: sample.content,
        });
        latestScope = added.scope;
      }
      setSampleLoaded(true);
      setState((previous) => ({ ...previous, scope: latestScope, error: undefined }));
      message.success("已加载内置示范空间数据（行政区 L1 + 路网 L2），可点击下方示例指令直接体验！");
    } catch (error) {
      pushLocalError(error);
    } finally {
      setBusy(false);
    }
  };

  const restoreSavedSession = async (snapshot: SavedGisAgentSessionSnapshot) => {
    if (running || busy) return;
    setBusy(true);
    try {
      if (snapshot.files.length > 0 && !sessionRef.current) {
        await ensureSession(snapshot.files);
      }
      setState((previous) => ({
        ...previous,
        plan: snapshot.state.plan,
        lastMessage: snapshot.state.lastMessage,
        finalOutputs: snapshot.state.finalOutputs,
        runId: snapshot.state.runId,
        error: undefined,
      }));
      setHistoryOpen(false);
      message.success(`已恢复历史会话：${snapshot.title}`);
    } finally {
      setBusy(false);
    }
  };

  const runTemplateBatch = async (template: GisTemplateSummary) => {
    if (running || busy || batchStatus?.running) return;
    let paths: string[] | null = null;
    if (transport.openGisFiles) {
      paths = await transport.openGisFiles();
    } else {
      message.info("请先在桌面端使用原生多文件选择，或在独立版逐批上传文件后复用模板。");
      return;
    }
    if (!paths || paths.length === 0) return;
    setBatchStatus({
      running: true,
      templateName: template.name,
      total: paths.length,
      completed: 0,
      results: [],
    });
    const results: Array<{ file: string; status: "success" | "failed"; detail: string }> = [];
    for (let i = 0; i < paths.length; i++) {
      const filePath = paths[i]!;
      let tempSessionId: string | undefined;
      try {
        const created = await transport.createSession({ files: [filePath], autoApproveTempSteps: true });
        tempSessionId = created.sessionId;
        const started = await transport.runTemplate({
          sessionId: tempSessionId,
          templateId: template.id,
          autoApproveTempSteps: true,
          autoApproveAllSteps: true,
        });
        const outcome = await new Promise<{ ok: boolean; detail: string }>((resolve) => {
          batchWaiterRef.current = { runId: started.runId, resolve };
        });
        results.push({
          file: fileBaseName(filePath),
          status: outcome.ok ? "success" : "failed",
          detail: outcome.detail,
        });
      } catch (error) {
        results.push({
          file: fileBaseName(filePath),
          status: "failed",
          detail: errorText(error),
        });
      } finally {
        batchWaiterRef.current = null;
        if (tempSessionId) {
          await transport.closeSession(tempSessionId).catch(() => undefined);
        }
      }
      setBatchStatus({
        running: i + 1 < paths.length,
        templateName: template.name,
        total: paths.length,
        completed: i + 1,
        results: [...results],
      });
    }
    const okCount = results.filter((r) => r.status === "success").length;
    message.success(`批量作业完成：${okCount}/${paths.length} 个文件成功`);
  };

  const ensureActiveSession = async (): Promise<string | undefined> => {
    if (sessionRef.current) return sessionRef.current;
    try {
      const created = await transport.createSession({});
      sessionRef.current = created.sessionId;
      setState((previous) => ({ ...previous, sessionId: created.sessionId, scope: created.scope, error: undefined }));
      return created.sessionId;
    } catch (error) {
      pushLocalError(error);
      return undefined;
    }
  };

  const handleAuthorizeConnection = async (input: {
    connectionId: string;
    label: string;
    mode: "read_only" | "read_write";
    allowedSchemas?: string[];
  }): Promise<boolean> => {
    if (!transport.authorizeConnection) return false;
    try {
      const sessionId = await ensureActiveSession();
      if (!sessionId) return false;
      const result = await transport.authorizeConnection(sessionId, {
        connectionId: input.connectionId,
        mode: input.mode,
        ...(input.allowedSchemas?.length ? { allowedSchemas: input.allowedSchemas } : {}),
      });
      setConnectionLabels((prev) => ({ ...prev, [input.connectionId]: input.label || input.connectionId }));
      setState((previous) => ({ ...previous, scope: result.scope, error: undefined }));
      message.success(`已授权数据库连接：${input.label || input.connectionId}`);
      return true;
    } catch (error) {
      pushLocalError(error);
      return false;
    }
  };

  const handleRevokeConnection = async (connectionId: string) => {
    const sessionId = sessionRef.current ?? state.sessionId;
    if (!sessionId || !transport.revokeConnection) return;
    try {
      const result = await transport.revokeConnection(sessionId, connectionId);
      setState((previous) => ({ ...previous, scope: result.scope, error: undefined }));
      message.info("已取消该数据库连接授权");
    } catch (error) {
      pushLocalError(error);
    }
  };

  const handleAddPostgisTable = async (input: {
    connectionId: string;
    label: string;
    mode: "read_only" | "read_write";
    allowedSchemas?: string[];
    schema: string;
    tableName: string;
  }): Promise<boolean> => {
    if (!transport.authorizeConnection || !transport.addPostgisTable) return false;
    try {
      const sessionId = await ensureActiveSession();
      if (!sessionId) return false;
      await transport.authorizeConnection(sessionId, {
        connectionId: input.connectionId,
        mode: input.mode,
        ...(input.allowedSchemas?.length ? { allowedSchemas: input.allowedSchemas } : {}),
      });
      const added = await transport.addPostgisTable(sessionId, {
        connectionId: input.connectionId,
        schema: input.schema,
        tableName: input.tableName,
      });
      setConnectionLabels((prev) => ({ ...prev, [input.connectionId]: input.label || input.connectionId }));
      setState((previous) => ({ ...previous, scope: added.scope, error: undefined }));
      message.success(`已添加 PostGIS 表 ${input.schema}.${input.tableName}（${added.added.handleId}）`);
      return true;
    } catch (error) {
      pushLocalError(error);
      return false;
    }
  };

  const ensureSession = async (paths: string[]): Promise<string | undefined> => {
    try {
      if (!paths.length) return sessionRef.current;
      if (sessionRef.current) {
        const result = await transport.addFiles(sessionRef.current, paths);
        result.added.forEach((handle, index) => {
          const filePath = paths[index];
          if (filePath) sessionFilePathsRef.current[handle.handleId] = filePath;
        });
        setState((previous) => ({ ...previous, scope: result.scope, error: undefined }));
        return sessionRef.current;
      }
      const created = await transport.createSession({ files: paths });
      sessionRef.current = created.sessionId;
      created.scope.activeInputs.forEach((handle, index) => {
        const filePath = paths[index];
        if (filePath) sessionFilePathsRef.current[handle.handleId] = filePath;
      });
      setState((previous) => ({ ...previous, sessionId: created.sessionId, scope: created.scope, error: undefined }));
      return created.sessionId;
    } catch (error) {
      pushLocalError(error);
      return undefined;
    }
  };

  const applyHistoryEntry = async (entry: GisAgentHistoryEntry) => {
    if (state.running || busy) return;
    const existingPaths = new Set(Object.values(sessionFilePathsRef.current));
    const pathsToLoad = sessionRef.current
      ? entry.files.filter((filePath) => !existingPaths.has(filePath))
      : entry.files;
    setBusy(true);
    try {
      if (pathsToLoad.length > 0) {
        const sessionId = await ensureSession(pathsToLoad);
        if (!sessionId) return;
      }
      setState((previous) => ({ ...previous, prompt: entry.prompt, error: undefined }));
      setHistoryOpen(false);
      message.success(pathsToLoad.length > 0
        ? `已回填 ${pathsToLoad.length} 个历史文件并填入指令`
        : "已填入历史指令");
    } finally {
      setBusy(false);
    }
  };

  const clearHistory = () => {
    setHistory([]);
    setHistoryOpen(false);
  };

  const deleteHistoryEntry = (entryId: string) => {
    setHistory((previous) => previous.filter((item) => item.id !== entryId));
  };

  const removeInputHandle = async (handleId: string) => {
    if (state.running || busy) return;
    const remainingPaths = Object.entries(sessionFilePathsRef.current)
      .filter(([id]) => id !== handleId)
      .map(([, p]) => p)
      .filter(Boolean);
    delete sessionFilePathsRef.current[handleId];
    const remainingInputs = (state.scope?.activeInputs ?? []).filter((item) => item.handleId !== handleId);
    if (remainingInputs.length === 0 && (state.scope?.tempLayers ?? []).length === 0) {
      await closeSession();
      message.success(`已移除图层 ${handleId}`);
      return;
    }
    setLayerPreviews((prev) => {
      const next = { ...prev };
      delete next[handleId];
      return next;
    });
    setLayerVisibility((prev) => {
      const next = { ...prev };
      delete next[handleId];
      return next;
    });
    setState((prev) => ({
      ...prev,
      scope: prev.scope
        ? { ...prev.scope, activeInputs: prev.scope.activeInputs.filter((item) => item.handleId !== handleId) }
        : prev.scope,
    }));
    if (sessionRef.current && remainingPaths.length > 0 && remainingPaths.length === remainingInputs.length) {
      setBusy(true);
      try {
        await transport.closeSession(sessionRef.current).catch(() => undefined);
        const created = await transport.createSession({ files: remainingPaths, autoApproveTempSteps: true });
        sessionRef.current = created.sessionId;
        sessionFilePathsRef.current = {};
        created.scope.activeInputs.forEach((h, idx) => {
          const p = remainingPaths[idx];
          if (p) sessionFilePathsRef.current[h.handleId] = p;
        });
        setState((prev) => ({ ...prev, sessionId: created.sessionId, scope: created.scope, error: undefined }));
      } catch (error) {
        pushLocalError(error);
      } finally {
        setBusy(false);
      }
    }
    message.success(`已移除图层 ${handleId}`);
  };

  const closeSession = async () => {
    const sessionId = sessionRef.current;
    if (!sessionId) return;
    try {
      await transport.closeSession(sessionId);
    } catch (error) {
      pushLocalError(error);
    } finally {
      sessionRef.current = undefined;
      runRef.current = undefined;
      sessionFilePathsRef.current = {};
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
    setLastSubmittedPrompt(prompt);
    runStartedAtRef.current = Date.now();
    runLogStartRef.current = state.logs.length;
    setRunElapsedMs(0);
    setThinkingOpen(true);
    setBusy(true);
    try {
      let sessionId = sessionRef.current;
      if (!sessionId) {
        // An empty session allows pure knowledge Q&A; data tools stay locked until files are added.
        const created = await transport.createSession({});
        sessionRef.current = created.sessionId;
        sessionId = created.sessionId;
        setState((previous) => ({ ...previous, sessionId: created.sessionId, scope: created.scope, error: undefined }));
      }
      const started = await transport.startRun({
        sessionId,
        prompt,
        ...(autoApproveAll ? { autoApproveAllSteps: true, autoApproveTempSteps: true } : {}),
      });
      runRef.current = started.runId;
      setLastPrompt(prompt);
      const historyFiles = [...new Set(Object.values(sessionFilePathsRef.current)
        .filter((filePath): filePath is string => typeof filePath === "string" && filePath.length > 0))];
      const historyEntry: GisAgentHistoryEntry = {
        id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
        timestamp: new Date().toISOString(),
        prompt,
        files: historyFiles,
      };
      setHistory((previous) => [historyEntry, ...previous].slice(0, MAX_HISTORY_ENTRIES));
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
      await transport.saveTemplate(runId, { name });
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
      const started = await transport.runTemplate({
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
      await transport.deleteTemplate(templateId);
      refreshTemplates();
    } catch (error) {
      pushLocalError(error);
    }
  };

  const resolveCheckpoint = async (decision: CheckpointDecision) => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      await transport.resolveCheckpoint(runId, decision.checkpointId, decision);
    } catch (error) {
      pushLocalError(error);
    }
  };

  const abortRun = async () => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      await transport.abortRun(runId, "用户在 GIS 面板点击停止");
    } catch (error) {
      pushLocalError(error);
    }
  };

  const pauseRun = async () => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      await transport.pauseRun(runId);
    } catch (error) {
      pushLocalError(error);
    }
  };

  const steerRun = async () => {
    const runId = runRef.current ?? state.runId;
    const guidance = steerText.trim();
    if (!runId || !guidance) return;
    try {
      await transport.steerRun(runId, guidance);
      setSteerText("");
    } catch (error) {
      pushLocalError(error);
    }
  };

  const exportLog = async (format: "log" | "json") => {
    const runId = runRef.current ?? state.runId;
    if (!runId) return;
    try {
      const exported = await transport.exportRunLog(runId, format);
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
  const hiddenLayerCount = allHandles.filter((handle) => layerVisibility[handle.handleId] === false).length;
  const outputHandles = temps.length > 0 ? temps : state.finalOutputs;
  const authorizedConnectionCount = Object.keys(state.scope?.authorizedConnections ?? {}).length;
  const locked = activeInputs.length === 0 && temps.length === 0 && authorizedConnectionCount === 0;
  const running = state.running;
  const totalLogCount = state.logs.length;
  // Live elapsed timer while planning or running (stops immediately on terminal state)
  useEffect(() => {
    if (running || busy) {
      if (runStartedAtRef.current === null) {
        runStartedAtRef.current = Date.now();
      }
      const timer = window.setInterval(() => {
        if (runStartedAtRef.current !== null) {
          setRunElapsedMs(Date.now() - runStartedAtRef.current);
        }
      }, 120);
      return () => window.clearInterval(timer);
    }
    if (runStartedAtRef.current !== null) {
      setRunElapsedMs(Date.now() - runStartedAtRef.current);
      runStartedAtRef.current = null;
    }
    return undefined;
  }, [running, busy]);
  // Rust 原生在时间线顶部展示“规划说明”。Web 的 tool-calling 引擎把模型
  // 的规划 narration 作为首条 agent info 日志发出，这里复用同一内容。
  const planNote = state.logs.find((line) =>
    line.source === "agent"
    && line.level === "info"
    && line.text.trim().length > 0
    && !line.text.startsWith("步骤完成")
    && !line.text.startsWith("自动核验")
  )?.text.trim().slice(0, 500) ?? "";

  const totalSteps = state.plan.length;
  const completedSteps = state.plan.filter((step) => step.status === "completed").length;
  const failedStep = state.plan.find((step) => step.status === "failed" && !step.recovered);
  const activeStepIndex = state.plan.findIndex((step) => step.status === "running");
  const activeStep = activeStepIndex >= 0 ? state.plan[activeStepIndex] : undefined;
  const hasWaitingApproval = state.pendingCheckpoints.length > 0 || state.plan.some((step) => step.status === "waiting_approval");
  const isPlanningPhase = (running || busy) && totalSteps === 0 && !hasWaitingApproval;
  const isTaskFailed = !running && !busy && (Boolean(state.error) || Boolean(failedStep));
  const isTaskAborted = !running && !busy && !isTaskFailed && state.plan.some((step) => step.status === "skipped");
  const isTaskCompleted = !running && !busy && !isTaskFailed && !isTaskAborted && !hasWaitingApproval && (totalSteps > 0 || Boolean(lastSubmittedPrompt));
  const showThinkingCard = running || busy || totalSteps > 0 || Boolean(state.error) || Boolean(lastSubmittedPrompt);
  const displayElapsedMs = runElapsedMs > 0
    ? runElapsedMs
    : state.plan.reduce((acc, step) => acc + (step.durationMs ?? 0), 0);
  const elapsedLabel = displayElapsedMs > 0 && displayElapsedMs < 1000
    ? `${(displayElapsedMs / 1000).toFixed(2)}s`
    : `${(displayElapsedMs / 1000).toFixed(1)}s`;
  const thinkingTone = isPlanningPhase || (running && !hasWaitingApproval)
    ? "running"
    : hasWaitingApproval
      ? "waiting"
      : isTaskFailed
        ? "failed"
        : isTaskAborted
          ? "aborted"
          : "completed";
  const thinkingTitle = isPlanningPhase
    ? "正在思考与规划执行方案…"
    : hasWaitingApproval
      ? "等待人工确认后继续执行"
      : running
        ? activeStep
          ? `正在执行第 ${activeStepIndex + 1}/${Math.max(1, totalSteps)} 步：${activeStep.title}`
          : `正在推进任务（已完成 ${completedSteps}/${Math.max(1, totalSteps)} 步）…`
        : isTaskFailed
          ? "任务执行失败"
          : isTaskAborted
            ? "任务已中止"
            : totalSteps > 0
              ? `任务已完成（${completedSteps}/${totalSteps} 步 · ${outputHandles.length} 个临时图层）`
              : "任务已响应";
  const thinkingBadge = isPlanningPhase
    ? `思考中 · ${elapsedLabel}`
    : hasWaitingApproval
      ? `等待确认 · ${elapsedLabel}`
      : running
        ? `执行中 · ${elapsedLabel}`
        : isTaskFailed
          ? `失败 · ${elapsedLabel}`
          : isTaskAborted
            ? `已中止 · ${elapsedLabel}`
            : `已完成 · ${elapsedLabel}`;
  const thinkingProgressPct = totalSteps > 0
    ? Math.min(100, Math.max(8, Math.round(((completedSteps + (activeStep?.percent ? activeStep.percent / 100 : 0.25)) / totalSteps) * 100)))
    : 0;
  const recentThinkingLogs = useMemo(() => {
    const slice = state.logs.slice(Math.min(runLogStartRef.current, state.logs.length));
    const list = slice.length > 0 ? slice : state.logs;
    return list.slice(-6);
  }, [state.logs]);

  return (
    <div
      ref={rootRef}
      className={`gis-agent-root${active ? "" : " is-inactive"}${isStandalone ? " is-standalone" : ""}${isPanelOpen ? " is-open" : ""}${isPanelOpen && isMaximized ? " is-maximized" : ""}${dragging ? " is-dragging" : ""}`}
      style={!isStandalone && !(isPanelOpen && isMaximized) && dragPosition
        ? { left: `${dragPosition.left}px`, top: `${dragPosition.top}px`, right: "auto", bottom: "auto" }
        : undefined}
    >
      {!isPanelOpen ? (
        <button
          type="button"
          className="gis-agent-launcher"
          onPointerDown={(event) => startRootDrag(event, "launcher")}
          onPointerMove={moveRootDrag}
          onPointerUp={endRootDrag}
          onPointerCancel={endRootDrag}
          onClick={() => {
            if (suppressLauncherClickRef.current) {
              suppressLauncherClickRef.current = false;
              return;
            }
            setMaximized(true);
            setOpen(true);
          }}
          aria-label="打开 Spatial Harness"
        >
          <Sparkles size={16} />
          <span>Spatial Harness</span>
        </button>
      ) : (
        <aside className="gis-agent-panel sh-harness-panel" aria-label="Spatial Harness 工作台">
          <header
            className="gis-agent-head sh-harness-head"
            title={isStandalone || isMaximized ? undefined : "按住标题栏拖动面板"}
            onPointerDown={(event) => startRootDrag(event, "panel")}
            onPointerMove={moveRootDrag}
            onPointerUp={endRootDrag}
            onPointerCancel={endRootDrag}
          >
            <div className="gis-agent-head-title">
              <span className="gis-agent-head-icon sh-harness-logo"><Sparkles size={15} /></span>
              <b>Spatial</b>
              <span className="sh-harness-badge">HARNESS</span>
            </div>
            <Space size={6} className="gis-agent-head-actions">
              {!(isStandalone || isMaximized) ? (
                <>
                  <Tooltip title="开启后自动批准全部 L2/L3 操作（含临时步骤与导出/写入），无需逐步确认；设置会记住">
                    <Checkbox
                      className="gis-agent-auto-approve"
                      checked={autoApproveAll}
                      onChange={(event) => toggleAutoApproveAll(event.target.checked)}
                      aria-label="自动批准全部操作"
                    >
                      自动批准
                    </Checkbox>
                  </Tooltip>
                  <Tooltip title="历史记录（可回填文件与指令）">
                    <Button
                      size="small"
                      type="text"
                      className={`gis-agent-history-btn${historyOpen ? " is-active" : ""}`}
                      icon={<History size={13} />}
                      onClick={() => setHistoryOpen((value) => !value)}
                      aria-label="查看历史记录"
                    />
                  </Tooltip>
                </>
              ) : null}
              {(isStandalone || isMaximized) && allHandles.length > 0 ? (
                <Tooltip title={rightCanvasOpen ? "收起右侧空间画布" : "展开右侧空间画布"}>
                  <button
                    type="button"
                    className={`sh-canvas-pill-btn${rightCanvasOpen ? " is-active" : ""}`}
                    onClick={() => setRightCanvasOpen((v) => !v)}
                    aria-label="切换右侧空间画布"
                  >
                    <PanelRight size={13} />
                    <span>{rightCanvasOpen ? "收起画布" : "空间画布"}</span>
                  </button>
                </Tooltip>
              ) : null}
              {!isStandalone ? (
                <>
                  <Tooltip title={isMaximized ? "还原面板" : "最大化"}>
                    <Button
                      size="small"
                      type="text"
                      icon={isMaximized ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
                      onClick={() => setMaximized((value) => !value)}
                      aria-label={isMaximized ? "还原 Spatial Harness" : "最大化 Spatial Harness"}
                    />
                  </Tooltip>
                  <Button
                    size="small"
                    type="text"
                    icon={<X size={13} />}
                    onClick={() => { setOpen(false); setMaximized(false); }}
                    aria-label="收起 Spatial Harness"
                  />
                </>
              ) : null}
            </Space>
          </header>

          {!(isStandalone || isMaximized) || allHandles.length === 0 ? (
            <ActiveLayersBar
              scope={state.scope}
              disabled={running || busy}
              transport={transport}
              connectionLabels={connectionLabels}
              onAddFiles={(paths) => void ensureSession(paths)}
              onLoadSample={transport.addGeoJson ? () => void handleLoadSampleWorkspace() : undefined}
              onOpenDatabaseModal={canConnectDatabase ? () => setDbModalOpen(true) : undefined}
              onRevokeConnection={transport.revokeConnection ? (connId) => void handleRevokeConnection(connId) : undefined}
              onClose={() => { setSampleLoaded(false); void closeSession(); }}
            />
          ) : null}

          {!runtimeLoading && runtime && runtime.available && runtime.spatialAnalysisMode === "limited" ? (
            <Alert
              type="warning"
              showIcon
              style={{ margin: "6px 12px 0" }}
              message="当前 GDAL 缺少 SpatiaLite/GEOS，空间分析仅开放基础重投影/筛选/转换；请切换随包 GDAL。"
            />
          ) : null}

          {state.error ? (
            <Alert
              type="error"
              showIcon
              closable
              onClose={() => setState((previous) => ({ ...previous, error: undefined }))}
              style={{ margin: "6px 12px 0" }}
              message={state.error}
            />
          ) : null}

          <div className={`gis-agent-body sh-harness-body${isStandalone || isMaximized ? " has-rail" : ""}${allHandles.length > 0 && (rightCanvasOpen || (!isStandalone && !isMaximized)) ? " has-preview" : ""}`}>
            {(isStandalone || isMaximized) ? (
              <aside className="sh-harness-rail" aria-label="Spatial Harness 导航栏">
                <button
                  type="button"
                  className="sh-rail-new-btn"
                  disabled={running || busy}
                  onClick={() => {
                    setSampleLoaded(false);
                    setLastPrompt("");
                    void closeSession();
                    setState((prev) => ({ ...prev, prompt: "" }));
                  }}
                >
                  <Plus size={14} />
                  <span>新会话</span>
                </button>
                <div className="sh-rail-nav">
                  <button
                    type="button"
                    className={`sh-rail-nav-item${autoApproveAll ? " is-active" : ""}`}
                    onClick={() => toggleAutoApproveAll(!autoApproveAll)}
                  >
                    <Sparkles size={13} />
                    <span className="sh-rail-nav-label">{autoApproveAll ? "自动批准模式" : "标准确认模式"}</span>
                    <span className="sh-rail-badge">{autoApproveAll ? "开" : "审"}</span>
                  </button>
                  <button
                    type="button"
                    className={`sh-rail-nav-item${consoleOpen ? " is-active" : ""}`}
                    onClick={() => setConsoleOpen((v) => !v)}
                  >
                    <SquareTerminal size={13} />
                    <span className="sh-rail-nav-label">运行日志</span>
                    <span className="sh-rail-badge">{totalLogCount}</span>
                  </button>
                </div>
                <div className="sh-rail-divider" />
                <div className="sh-rail-section-title">
                  <span>当前图层</span>
                  <span className="sh-rail-title-actions">
                    {activeInputs.length > 0 && !running && !busy ? (
                      <button type="button" className="sh-rail-clear-btn" onClick={() => void closeSession()} title="清空当前所有图层">清空</button>
                    ) : null}
                    <span className="sh-rail-count-pill">{allHandles.length} 层</span>
                  </span>
                </div>
                <div className="sh-rail-tree">
                  {allHandles.length === 0 ? (
                    <div className="sh-rail-empty">未挂载图层，点输入框左下角 + 添加</div>
                  ) : (
                    allHandles.map((h) => (
                      <div key={h.handleId} className="sh-rail-row-wrap">
                        <button
                          type="button"
                          className={`sh-rail-layer-item${h.kind === "temp_layer" ? " is-temp" : ""}`}
                          title={`${h.handleId}: ${h.displayName}（点击引用到输入框）`}
                          onClick={() => setState((prev) => ({
                            ...prev,
                            prompt: prev.prompt ? `${prev.prompt} @${h.handleId}` : `@${h.handleId} `,
                          }))}
                        >
                          <span className="sh-rail-handle">{h.handleId}</span>
                          <span className="sh-rail-name">{h.displayName}</span>
                        </button>
                        {h.kind !== "temp_layer" && !running && !busy ? (
                          <button
                            type="button"
                            className="sh-rail-del-btn"
                            aria-label={`移除图层 ${h.handleId}`}
                            title="从当前图层移除"
                            onClick={(e) => { e.stopPropagation(); void removeInputHandle(h.handleId); }}
                          >
                            ×
                          </button>
                        ) : null}
                      </div>
                    ))
                  )}
                  {history.length > 0 ? (
                    <>
                      <div className="sh-rail-divider" />
                      <div className="sh-rail-section-title">
                        <span>最近对话</span>
                        <span className="sh-rail-title-actions">
                          <button type="button" className="sh-rail-clear-btn" onClick={clearHistory} title="清空所有最近对话记录">清空</button>
                          <span className="sh-rail-count-pill">{history.length} 条</span>
                        </span>
                      </div>
                      {history.slice(0, 10).map((entry) => (
                        <div key={entry.id} className="sh-rail-row-wrap">
                          <button
                            type="button"
                            className="sh-rail-session-item"
                            disabled={running || busy}
                            onClick={() => void applyHistoryEntry(entry)}
                            title={entry.prompt || "(空指令)"}
                          >
                            <span className="sh-rail-session-title">{entry.prompt || "(空指令)"}</span>
                            <span className="sh-rail-session-time">{formatHistoryTime(entry.timestamp).slice(-5)}</span>
                          </button>
                          <button
                            type="button"
                            className="sh-rail-del-btn"
                            aria-label="删除该条对话记录"
                            title="删除该条对话记录"
                            onClick={(e) => { e.stopPropagation(); deleteHistoryEntry(entry.id); }}
                          >
                            ×
                          </button>
                        </div>
                      ))}
                    </>
                  ) : null}
                  {savedSessions.length > 0 ? (
                    <>
                      <div className="sh-rail-subhead">已保存会话</div>
                      {savedSessions.slice(0, 6).map((snap) => (
                        <button
                          key={snap.id}
                          type="button"
                          className="sh-rail-session-item"
                          disabled={running || busy}
                          onClick={() => void restoreSavedSession(snap)}
                          title={snap.title}
                        >
                          <span className="sh-rail-session-title">{snap.title}</span>
                          <span className="sh-rail-session-time">{formatHistoryTime(snap.updatedAt)}</span>
                        </button>
                      ))}
                    </>
                  ) : null}
                </div>
              </aside>
            ) : null}
            {allHandles.length > 0 && (rightCanvasOpen || (!isStandalone && !isMaximized)) ? (
              <div className="gis-agent-preview-column">
                <section className={`gis-agent-preview-section${collapsedSections.preview ? " is-collapsed" : ""}`} aria-label="图层叠加预览">
                  <button
                    type="button"
                    className="gis-agent-section-title is-collapsible"
                    onClick={() => toggleSection("preview")}
                    aria-expanded={!collapsedSections.preview}
                  >
                    <span className="gis-agent-section-label">
                      <ChevronDown size={14} className="gis-agent-section-caret" />
                      图层叠加预览
                    </span>
                    <span className="gis-agent-section-count">{allHandles.length} 层</span>
                  </button>
                  {!collapsedSections.preview ? (
                    <>
                      {hiddenLayerCount > 0 ? (
                        <div className="sh-layer-showall-row">
                          <button type="button" className="sh-layer-showall" onClick={() => setLayerVisibility({})}>
                            全显 {hiddenLayerCount}
                          </button>
                          <span>显示被隐藏的图层，恢复叠加预览</span>
                        </div>
                      ) : null}
                      <GisAgentMapPreview layers={previewLayers} />
                      {allHandles.length > 0 && hiddenLayerCount === allHandles.length ? (
                        <div className="gis-agent-preview-layer-meta">图层已全部隐藏：点击上方“全显”恢复预览。</div>
                      ) : null}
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
                            {statePreview?.status === "ready"
                              && statePreview.data?.kind === "vector"
                              && statePreview.data.vectorPreview.featureCount !== null
                              && statePreview.data.vectorPreview.features.length < statePreview.data.vectorPreview.featureCount ? (
                                <div className="gis-agent-preview-layer-meta">
                                  预览显示 {statePreview.data.vectorPreview.features.length.toLocaleString("en-US")} / 共 {statePreview.data.vectorPreview.featureCount.toLocaleString("en-US")} 要素，完整数据在导出文件中
                                </div>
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
                    </>
                  ) : null}
                </section>
              </div>
            ) : null}
            <div className="gis-agent-main-column">
            <SpatialManifestStrip
              manifests={state.manifests}
              onReferenceHandle={(handleId) =>
                setState((prev) => ({
                  ...prev,
                  prompt: prev.prompt ? `${prev.prompt} @${handleId}` : `@${handleId} `,
                }))
              }
            />
            {state.failureFrame ? (
              <PausedOnErrorCard
                frame={state.failureFrame}
                onQuickResume={(followUpPrompt) =>
                  setState((prev) => ({ ...prev, prompt: followUpPrompt }))
                }
              />
            ) : null}
            <PipelineLineageBar
              plan={state.plan}
              onCompileToGp={(targetHandle) =>
                setState((prev) => ({
                  ...prev,
                  prompt: `请沿着 @${targetHandle} 的成功血缘路径，将其固化为可复用的本地 GP 工作流模板。`,
                }))
              }
            />
            <PrintLayoutPreviewCard
              previewImagesByStep={state.previewImagesByStep}
              onRefineMap={(instruction) =>
                setState((prev) => ({ ...prev, prompt: instruction }))
              }
            />
            {sampleLoaded && activeInputs.length > 0 && !running ? (
              <details className="sh-preset-collapse">
                <summary className="sh-preset-summary">示例指令</summary>
                <div className="sh-preset-strip">
                  {SAMPLE_GIS_PROMPTS.map((preset) => (
                    <button
                      key={preset.title}
                      type="button"
                      className="sh-preset-pill"
                      title={preset.prompt}
                      onClick={() => setState((prev) => ({ ...prev, prompt: preset.prompt }))}
                    >
                      {preset.title}
                    </button>
                  ))}
                </div>
              </details>
            ) : null}
            {historyOpen ? (
              <section className="gis-agent-history" ref={historySectionRef} aria-label="历史记录">
                <div className="gis-agent-history-head">
                  <span className="gis-agent-history-title">
                    <History size={14} />
                    历史记录
                    <em>{history.length}</em>
                  </span>
                  <Space size={4}>
                    <Button size="small" type="text" disabled={history.length === 0} onClick={clearHistory}>清空</Button>
                    <Button size="small" type="text" icon={<X size={12} />} onClick={() => setHistoryOpen(false)} aria-label="关闭历史记录" />
                  </Space>
                </div>
                {history.length === 0 ? (
                  <div className="gis-agent-placeholder">暂无历史记录。执行指令后会自动记录本次指令与所选文件。</div>
                ) : (
                  <div className="gis-agent-history-list">
                    {savedSessions.length > 0 ? (
                      <div style={{ marginBottom: 8, paddingBottom: 8, borderBottom: "1px solid #e6ebe6" }}>
                        <Text strong style={{ fontSize: 11, display: "block", marginBottom: 4 }}>已保存会话（可跨重启恢复结果）</Text>
                        {savedSessions.slice(0, 6).map((snap) => (
                          <div key={snap.id} className="gis-agent-history-row">
                            <div className="gis-agent-history-main">
                              <div className="gis-agent-history-meta">
                                <span>{formatHistoryTime(snap.updatedAt)}</span>
                                <span>{snap.state.plan.length} 步</span>
                              </div>
                              <div className="gis-agent-history-prompt">{snap.title}</div>
                            </div>
                            <Space size={4}>
                              <Button size="small" disabled={running || busy} onClick={() => void restoreSavedSession(snap)}>恢复</Button>
                              <Button
                                size="small"
                                type="text"
                                danger
                                onClick={() => setSavedSessions(deleteSavedAgentSession(snap.id))}
                              >
                                删
                              </Button>
                            </Space>
                          </div>
                        ))}
                      </div>
                    ) : null}
                    {history.map((entry) => (
                      <div key={entry.id} className="gis-agent-history-row">
                        <div className="gis-agent-history-main">
                          <div className="gis-agent-history-meta">
                            <span>{formatHistoryTime(entry.timestamp)}</span>
                            <span>{entry.files.length > 0 ? `${entry.files.length} 个文件` : "无文件"}</span>
                          </div>
                          <b title={entry.prompt}>{entry.prompt || "(空指令)"}</b>
                          {entry.files.length > 0 ? (
                            <div className="gis-agent-history-files">
                              {entry.files.map((filePath, index) => (
                                <span key={`${filePath}-${index}`} className="gis-agent-history-file" title={filePath}>
                                  {fileBaseName(filePath)}
                                </span>
                              ))}
                            </div>
                          ) : null}
                        </div>
                        <Tooltip title="将该次运行的输入文件回填到当前会话并填入指令">
                          <Button
                            size="small"
                            className="gis-agent-history-apply"
                            disabled={state.running || busy}
                            onClick={() => void applyHistoryEntry(entry)}
                          >
                            回填文件
                          </Button>
                        </Tooltip>
                      </div>
                    ))}
                  </div>
                )}
              </section>
            ) : null}
            <section className={`gis-agent-chat sh-harness-chat${!lastPrompt && state.plan.length === 0 ? " is-hero" : ""}`} aria-label="AI 对话">
              {!lastPrompt && state.plan.length === 0 ? (
                <div className="sh-harness-hero">
                  <div className="sh-harness-hero-title">
                    <span className="sh-harness-hero-icon"><Sparkles size={20} /></span>
                    <h2>探索空间智能</h2>
                  </div>
                  <div className="sh-harness-context-row">
                    <span className="sh-context-chip">
                      <FolderOpen size={12} />
                      {activeInputs.length > 0 ? `工作集 (${activeInputs.length} 层)` : "未挂载工作集"}
                    </span>
                    <button
                      type="button"
                      className="sh-context-chip is-btn"
                      onClick={() => toggleAutoApproveAll(!autoApproveAll)}
                    >
                      <Sparkles size={12} />
                      {autoApproveAll ? "自动批准模式" : "标准确认模式"}
                    </button>
                    {activeInputs.length === 0 && transport.addGeoJson ? (
                      <button
                        type="button"
                        className="sh-context-chip is-btn"
                        onClick={() => void handleLoadSampleWorkspace()}
                      >
                        加载示例数据
                      </button>
                    ) : null}
                  </div>
                </div>
              ) : lastPrompt ? (
                <div className="gis-agent-last-prompt" title={lastPrompt}>
                  <span>最近指令</span>
                  <b>{lastPrompt}</b>
                </div>
              ) : null}
              <div className="sh-harness-composer">
                <Input.TextArea
                  className="sh-harness-textarea"
                  variant="borderless"
                  value={state.prompt}
                  disabled={running || busy}
                  onChange={(event) => setState((previous) => ({ ...previous, prompt: event.target.value }))}
                  autoSize={{ minRows: 2, maxRows: 5 }}
                  placeholder={locked ? "描述你想要分析的空间问题，或点左下角 + 挂载 SHP / GPKG / GeoJSON…" : "描述空间分析需求，/ 调用工具，@ 引用图层句柄 (如 @L1 缓冲 50 米并出图)"}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                      event.preventDefault();
                      void startRun();
                    }
                  }}
                />
                <div className="sh-harness-composer-bar">
                  <div className="sh-composer-left">
                    {transport.openGisFiles ? (
                      <Tooltip title="挂载矢量 / 栅格文件到工作集">
                        <button
                          type="button"
                          className="sh-composer-plus"
                          disabled={running || busy}
                          onClick={async () => {
                            const paths = await transport.openGisFiles?.();
                            if (paths && paths.length > 0) void ensureSession(paths);
                          }}
                          aria-label="添加空间文件"
                        >
                          <Plus size={14} />
                        </button>
                      </Tooltip>
                    ) : null}
                    {canConnectDatabase ? (
                      <Tooltip title="关联 PostGIS 数据库">
                        <button
                          type="button"
                          className="sh-composer-mode-pill"
                          disabled={running || busy}
                          onClick={() => setDbModalOpen(true)}
                        >
                          <Database size={12} />
                          <span>数据库</span>
                        </button>
                      </Tooltip>
                    ) : null}
                    <button
                      type="button"
                      className="sh-composer-mode-pill"
                      onClick={() => toggleAutoApproveAll(!autoApproveAll)}
                    >
                      <span>{locked ? "纯问答模式" : autoApproveAll ? "工作区内自动执行" : "工作区内确认执行"}</span>
                    </button>
                  </div>
                  <div className="sh-composer-right">
                    <span className="sh-composer-meta-pill">63 工具</span>
                    {running ? (
                      <Space size={4}>
                        <Button size="small" danger icon={<CircleStop size={13} />} onClick={() => void abortRun()}>
                          停止
                        </Button>
                        <Button size="small" icon={<Pause size={13} />} onClick={() => void pauseRun()}>
                          暂停
                        </Button>
                      </Space>
                    ) : (
                      <button
                        type="button"
                        className={`sh-composer-send${state.prompt.trim() && !busy ? " is-ready" : ""}`}
                        disabled={running || busy || !state.prompt.trim()}
                        onClick={() => void startRun()}
                        aria-label={locked ? "提问" : "发送指令"}
                        title="Ctrl + Enter 发送"
                      >
                        <ArrowUp size={15} />
                      </button>
                    )}
                  </div>
                </div>
                {running ? (
                  <Space.Compact size="small" style={{ width: "100%", marginTop: 8 }}>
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

            {lastSubmittedPrompt ? (
              <div
                style={{
                  padding: "6px 10px",
                  borderRadius: 6,
                  background: "var(--ga-soft-bg, rgba(22, 119, 255, 0.08))",
                  border: "1px solid var(--ga-border, #d9d9d9)",
                  fontSize: 12,
                  lineHeight: 1.45,
                }}
              >
                <strong style={{ marginRight: 6 }}>当前指令：</strong>
                <span>{lastSubmittedPrompt}</span>
              </div>
            ) : null}

            {showThinkingCard ? (
              <section className={`sh-thinking-card is-${thinkingTone}`} aria-label="任务思考与执行状态">
                <div className="sh-thinking-header">
                  <div className="sh-thinking-title-wrap">
                    <span className={`sh-thinking-indicator is-${thinkingTone}`} aria-hidden="true">
                      {thinkingTone === "running"
                        ? ""
                        : thinkingTone === "failed"
                          ? "✕"
                          : thinkingTone === "waiting"
                            ? "⏸"
                            : thinkingTone === "aborted"
                              ? "■"
                              : "✓"}
                    </span>
                    <strong className="sh-thinking-title">{thinkingTitle}</strong>
                  </div>
                  <div className="sh-thinking-actions">
                    <span className={`sh-thinking-badge is-${thinkingTone}`}>{thinkingBadge}</span>
                    {running ? (
                      <button
                        type="button"
                        className="sh-thinking-stop-btn"
                        onClick={() => void abortRun()}
                      >
                        停止
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="sh-thinking-toggle-btn"
                      onClick={() => setThinkingOpen((prev) => !prev)}
                      aria-expanded={thinkingOpen}
                    >
                      {thinkingOpen ? "收起思考 ▴" : "展开思考 ▾"}
                    </button>
                  </div>
                </div>

                {running || busy ? (
                  <div className="sh-thinking-progress-track" role="progressbar" aria-valuenow={totalSteps > 0 ? thinkingProgressPct : undefined}>
                    <div
                      className={`sh-thinking-progress-bar${isPlanningPhase || totalSteps === 0 ? " is-indeterminate" : ""}`}
                      style={isPlanningPhase || totalSteps === 0 ? undefined : { width: `${thinkingProgressPct}%` }}
                    />
                  </div>
                ) : null}

                {thinkingOpen ? (
                  <div className="sh-thinking-trace">
                    <div className="sh-thinking-stage is-done">
                      <span className="sh-thinking-stage-icon">✓</span>
                      <span>1. 理解指令与工作集上下文（当前挂载 {activeInputs.length} 个图层）</span>
                    </div>
                    <div className={`sh-thinking-stage ${isPlanningPhase ? "is-active" : isTaskFailed && totalSteps === 0 ? "is-error" : "is-done"}`}>
                      <span className="sh-thinking-stage-icon">
                        {isPlanningPhase ? "⟳" : isTaskFailed && totalSteps === 0 ? "✕" : "✓"}
                      </span>
                      <span>
                        {isPlanningPhase
                          ? "2. 正在分析空间指纹并规划执行方案…"
                          : isTaskFailed && totalSteps === 0
                            ? "2. 规划阶段失败或未通过校验"
                            : totalSteps > 0
                              ? `2. 已生成执行计划（共 ${totalSteps} 步）`
                              : "2. 直接问答响应（未触发空间算子）"}
                      </span>
                    </div>
                    {totalSteps > 0 ? (
                      <div className={`sh-thinking-stage ${hasWaitingApproval ? "is-warn" : running ? "is-active" : failedStep ? "is-error" : isTaskAborted ? "is-warn" : "is-done"}`}>
                        <span className="sh-thinking-stage-icon">
                          {hasWaitingApproval ? "⏸" : running ? "⟳" : failedStep ? "✕" : isTaskAborted ? "■" : "✓"}
                        </span>
                        <span>
                          {hasWaitingApproval
                            ? `3. 等待人工审批确认（已完成 ${completedSteps}/${totalSteps} 步）`
                            : running
                              ? `3. 正在执行工具：${activeStep?.title ?? "准备下一步"}（已完成 ${completedSteps}/${totalSteps} 步）`
                              : failedStep
                                ? `3. 工具执行中断（已完成 ${completedSteps}/${totalSteps} 步）`
                                : isTaskAborted
                                  ? `3. 已中止执行（已完成 ${completedSteps}/${totalSteps} 步）`
                                  : `3. 全部工具与空间护栏校验已完成（${completedSteps}/${totalSteps} 步）`}
                        </span>
                      </div>
                    ) : null}
                    <div className={`sh-thinking-stage ${isTaskCompleted ? "is-done" : isTaskFailed ? "is-error" : "is-pending"}`}>
                      <span className="sh-thinking-stage-icon">
                        {isTaskCompleted ? "✓" : isTaskFailed ? "✕" : "○"}
                      </span>
                      <span>
                        {isTaskCompleted
                          ? `4. 结果已汇总（产出 ${outputHandles.length} 个临时图层，总耗时 ${elapsedLabel}）`
                          : isTaskFailed
                            ? "4. 任务未完成，请查看下方错误详情后重试"
                            : "4. 等待全部步骤结束后汇总最终结果与图层产出"}
                      </span>
                    </div>

                    {planNote ? (
                      <div className="sh-thinking-note">规划思路：{planNote}</div>
                    ) : null}

                    {recentThinkingLogs.length > 0 ? (
                      <div className="sh-thinking-logs">
                        {recentThinkingLogs.map((entry) => (
                          <div key={entry.id} className={`sh-thinking-log-line is-${entry.level}`}>
                            [{entry.source.toUpperCase()}] {entry.text}
                          </div>
                        ))}
                      </div>
                    ) : null}
                  </div>
                ) : null}

                {isTaskFailed ? (
                  <div className="sh-thinking-summary is-error">
                    失败原因：{state.error ?? failedStep?.summary ?? "执行过程中出现错误，请查看实时日志控制台。"}
                  </div>
                ) : isTaskCompleted && (state.finalAnswer || state.plan.some((s) => Boolean(s.summary))) ? (
                  <div className="sh-thinking-summary is-done">
                    {state.finalAnswer ? (
                      <MarkdownView content={state.finalAnswer} />
                    ) : (
                      state.plan
                        .filter((s) => Boolean(s.summary))
                        .slice(0, 4)
                        .map((s) => (
                          <div key={s.stepId}>• {s.title}：{s.summary}</div>
                        ))
                    )}
                  </div>
                ) : null}
              </section>
            ) : null}

            <section className={`gis-agent-plan-wrap${collapsedSections.timeline ? " is-collapsed" : ""}`} aria-label="流程时间线">
              <button
                type="button"
                className="gis-agent-section-title is-collapsible"
                onClick={() => toggleSection("timeline")}
                aria-expanded={!collapsedSections.timeline}
              >
                <span className="gis-agent-section-label">
                  <ChevronDown size={14} className="gis-agent-section-caret" />
                  流程时间线
                </span>
                <span className="gis-agent-section-count">{state.plan.length} 步</span>
              </button>
              {!collapsedSections.timeline ? (
                <>
                  {planNote ? (
                    <div className="sh-plan-note" aria-label="规划说明">
                      <b>规划说明</b>
                      <span>{planNote}</span>
                    </div>
                  ) : null}
                  <PlanTimeline plan={state.plan} />
                </>
              ) : null}
            </section>

            {outputHandles.length > 0 ? (
              <section className={`gis-agent-outputs${collapsedSections.outputs ? " is-collapsed" : ""}`}>
                <button
                  type="button"
                  className="gis-agent-section-title is-collapsible"
                  onClick={() => toggleSection("outputs")}
                  aria-expanded={!collapsedSections.outputs}
                >
                  <span className="gis-agent-section-label">
                    <ChevronDown size={14} className="gis-agent-section-caret" />
                    产出（临时图层）
                  </span>
                  <span className="gis-agent-section-count">{outputHandles.length} 个</span>
                </button>
                {!collapsedSections.outputs ? (
                  <>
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
                            <Space size={4}>
                              <Button size="small" className="sh-mini-btn" icon={<Download size={11} />} onClick={() => void exportTempLayer(handle.handleId)}>导出</Button>
                              {onImportToDatabase && previewPath ? (
                                <Button
                                  size="small"
                                  className="sh-mini-btn is-accent"
                                  icon={<Database size={11} />}
                                  onClick={() => {
                                    onImportToDatabase(previewPath, handle.displayName);
                                    if (!isStandalone) setOpen(false);
                                  }}
                                >
                                  导入数据库
                                </Button>
                              ) : null}
                            </Space>
                          ) : null}
                          {previewPath ? (
                            <code className="gis-agent-output-path" title={previewPath}>{previewPath}</code>
                          ) : null}
                        </div>
                      );
                    })}
                  </>
                ) : null}
              </section>
            ) : null}

            <section className="gis-agent-templates" aria-label="可复用流水线模板">
              <div className="gis-agent-section-title">
                <span className="gis-agent-section-label">流水线模板</span>
                <span className="gis-agent-section-count">{templates.length} 个</span>
              </div>
              {!running && state.runId && state.plan.length > 0 && state.plan.some((step) => step.status === "completed") && state.plan.every((step) => step.status === "completed" || step.recovered) ? (
                <div className="gis-agent-template-save">
                  <Input
                    size="small"
                    value={templateName}
                    onChange={(event) => setTemplateName(event.target.value)}
                    placeholder="模板名称（保存后可在任意匹配输入的会话复用）"
                    onPressEnter={() => void saveTemplate()}
                  />
                  <Button size="small" className="sh-mini-btn is-accent" onClick={() => void saveTemplate()}>保存为模板</Button>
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
                    <Tooltip title="使用当前会话工作集按模板执行（L3 步骤仍需确认）">
                      <Button size="small" className="sh-mini-btn is-accent" disabled={running || busy || !sessionRef.current} onClick={() => void runTemplate(template.id)}>运行</Button>
                    </Tooltip>
                    {transport.openGisFiles ? (
                      <Tooltip title="一次选择多个矢量文件，自动按该模板逐个批量处理并生成汇总报告">
                        <Button size="small" className="sh-mini-btn" disabled={running || busy || Boolean(batchStatus?.running)} onClick={() => void runTemplateBatch(template)}>批量</Button>
                      </Tooltip>
                    ) : null}
                    <Button size="small" className="sh-mini-btn is-danger" onClick={() => void deleteTemplate(template.id)}>删除</Button>
                  </Space>
                </div>
              ))}
              {batchStatus ? (
                <div style={{ marginTop: 8, padding: 8, borderRadius: 8, border: "1px solid #dbe4ee", background: "#f8fafc", fontSize: 11 }}>
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 4 }}>
                    <b>批量作业 · {batchStatus.templateName}（{batchStatus.completed}/{batchStatus.total}）</b>
                    <Space size={4}>
                      {!batchStatus.running ? (
                        <Button
                          size="small"
                          onClick={() => downloadText(
                            `gis-batch-report-${Date.now()}.json`,
                            JSON.stringify(batchStatus, null, 2),
                            "application/json",
                          )}
                        >
                          导出报告
                        </Button>
                      ) : null}
                      {!batchStatus.running ? (
                        <Button size="small" type="text" icon={<X size={12} />} onClick={() => setBatchStatus(null)} />
                      ) : null}
                    </Space>
                  </div>
                  <Progress percent={Math.round((batchStatus.completed / Math.max(1, batchStatus.total)) * 100)} size="small" />
                  <div style={{ display: "flex", flexDirection: "column", gap: 3, marginTop: 6, maxHeight: 120, overflowY: "auto" }}>
                    {batchStatus.results.map((item, idx) => (
                      <div key={`${item.file}-${idx}`} style={{ display: "flex", justifyContent: "space-between", gap: 8 }}>
                        <span>{item.file}</span>
                        <Tag color={item.status === "success" ? "green" : "red"} style={{ marginInlineEnd: 0 }}>
                          {item.status === "success" ? `成功 · ${item.detail}` : `失败 · ${item.detail}`}
                        </Tag>
                      </div>
                    ))}
                  </div>
                </div>
              ) : null}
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
      {canConnectDatabase ? (
        <DatabaseConnectModal
          open={dbModalOpen}
          transport={transport}
          onClose={() => setDbModalOpen(false)}
          onAuthorize={handleAuthorizeConnection}
          onAddTable={handleAddPostgisTable}
        />
      ) : null}
    </div>
  );
}
