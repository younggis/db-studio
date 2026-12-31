import { collectionQuery, hasCollectionGeometry, isCollectionEngine } from "./collection-browser";
import GraphView from "./GraphView";
import { buildLabelPreviewCypher, buildRelationshipPreviewCypher, graphSpatialQueryResult } from "./graph-view";
// Source-ized SQL workspace built entirely from the shared Workbench primitives.
// Mounted by SqlWorkbenchOverlay over the compiled .query-workspace; reuses the
// same window.dbStudio IPC so query/AI/history behaviour is unchanged.
import { lazy, memo, Suspense, useDeferredValue, useEffect, useMemo, useRef, useState, useCallback, type ReactNode } from "react";
import { VectorSearch, type VectorSearchInput } from "./VectorSearch";
import { fullVectorText, vectorSummary, vectorType } from "./vector-cell";
import { createPortal } from "react-dom";
import { Checkbox, Input, Modal, Select, Tabs, message } from "antd";
import type { MenuProps } from "antd";
import {
  Activity, Braces, Database, Download, FolderOpen, History, ListTree, Loader2, Lock, MapPinned, Play, Plus, RotateCw, Save, Sparkles, Square, Table2, Unlock, Wand2,
} from "lucide-react";
import {
  ENVIRONMENT_META,
  analyzeDangerousSql,
  appendAuditLog,
  getConnectionSafety,
  setConnectionSafety,
  subscribeConnectionSafety,
  type ConnectionEnvironment,
} from "./production-safety";
import type { ColumnInfo, DatabaseEngine, DatabaseFunctionInfo, ExplainNode, ExplainPlan, QueryResult, TableInfo } from "@db-studio/shared";
import {
  buildTimeRangeSql,
  getCommercialCapabilities,
  getEngineCapabilities,
  getSnippetsForEngine,
  exportMarkdown,
  exportNdjson,
  exportSqlInserts,
  formatSelectionAsPlainText,
  formatSelectionAsCsv,
  formatSelectionAsJson,
  formatSelectionAsInsert,
  formatSelectionWithHeaders,
  graphSpatialEdges,
  calculateSelectionStats,
  isDeferredCellValue,
  isMvtPreviewValue,
  isSelectionTooLarge,
  isSpatialPreviewValue,
  queryResultToCsv,
  TABLE_IMPORT_ENCODING_OPTIONS,
} from "@db-studio/shared";
import {
  TextDelimiterPicker,
  UncontrolledDelimiterField,
  extensionForDelimiter,
  loadSavedDelimiter,
  resolveDelimiter,
  savePreferredDelimiter,
  type DelimiterValue,
} from "./TextDelimiterPicker";
import {
  WbWorkbench, WbToolbar, WbToolbarGroup, WbToolButton,
  WbDataTable, WbStatusBar, WbInspector,
} from "./workbench/Workbench";
import AiAssistantPanel from "./AiAssistantPanel";
import QueryHistoryDrawer from "./QueryHistoryDrawer";
import DatabaseObjectTree from "./DatabaseObjectTree";
import TableDataEditorModal from "./TableDataEditorModal";
import QueryMetricsBar from "./QueryMetricsBar";
import CopyContextMenu from "./CopyContextMenu";
import SpatialResultPanel from "./SpatialResultPanel";
import QueryBuilderModal from "./QueryBuilderModal";
import PostgisProcessingModal from "./PostgisProcessingModal";
import PanelErrorBoundary from "./PanelErrorBoundary";
import SqlCodeEditor, { type SqlCompletionSuggestion } from "./SqlCodeEditor";
import { formatSqlDocument } from "./sql-formatting";
import { splitSqlStatements, summarizeSqlStatement } from "./sql-statements";
import { copyTextWithFallback } from "./crash-guard";
import { buildPostgisAddGeometryColumnSql, buildPostgisConstraintSql, buildPostgisSpatialIndexSql, buildPostgisSpatialTableSql, POSTGIS_GEOMETRY_TYPES, type PostgisGeometryType } from "./spatial-ddl";
import { useTableSelection } from "./hooks/useTableSelection";
import { OBJECT_BROWSER_TABLE_LIMIT } from "./table-listing-limits";
import { greenplumCreateStatement, buildDuplicateTableSql, buildRenameColumnSql, buildRenameTableSql, buildTableGrantSql, buildTableMaintenanceDrafts, buildTablePreviewSql, buildViewDefinitionQuery, quoteIdentifier, quoteQualifiedTable } from "./table-data-edit";
import type { DataNode } from "antd/es/tree";
import { getWorkbenchPageState, subscribeWorkbenchPage } from "./dom-watch";
import { selectShowSql, useWorkbenchPage } from "./dom-watch-react";
import { buildExplainSql, buildKillSessionSql, buildListSessionsSql, extractSessionId, parseExplainResult } from "./workbench-parity";
import { enforceInactiveTabResultBudget } from "./tab-result-budget";
import { formatFilterScopeBadge, formatValuesAsInClause, parseSqlErrorLocation, recordRecentObject, sanitizeErrorForCopy } from "./phase1/high-freq-actions";
import { taskCenterStore } from "./phase1/task-center";
import {
  getActiveProjectId,
  loadWorkspaceSession,
  popClosedTab,
  pushClosedTab,
  saveWorkspaceSession,
  type PersistedTabDraft,
} from "./phase1/workspace-session";

const RESULT_PAGINATION = { pageSize: 100, showSizeChanger: false, size: "small" as const };
const INSPECTOR_COLUMNS = [
  { title: "字段", dataIndex: "name" },
  { title: "类型", dataIndex: "dataType", render: (v: string) => <span className="result-column">{v}</span> },
  { title: "非空", dataIndex: "nullable", render: (v: boolean) => (v ? "否" : "是") },
];

/** Isolated elapsed-time readout so the 200ms tick never re-renders the 3k-line workbench,
 *  and pauses completely while the user is viewing another page (e.g. GIS Exchange). */
const ElapsedLabel = memo(function ElapsedLabel({ startedAt }: { startedAt?: number }) {
  const visible = useWorkbenchPage(selectShowSql);
  const [elapsedMs, setElapsedMs] = useState(() => (startedAt ? Math.max(0, Date.now() - startedAt) : 0));

  useEffect(() => {
    if (!startedAt) {
      setElapsedMs(0);
      return;
    }
    setElapsedMs(Math.max(0, Date.now() - startedAt));
    if (!visible) return;
    const timer = window.setInterval(() => {
      setElapsedMs(Math.max(0, Date.now() - startedAt));
    }, 200);
    return () => window.clearInterval(timer);
  }, [startedAt, visible]);

  return (
    <span className="wb-results-elapsed">
      已执行 {elapsedMs < 1000
        ? `${elapsedMs}ms`
        : elapsedMs < 60_000
          ? `${(elapsedMs / 1000).toFixed(1)}s`
          : `${Math.floor(elapsedMs / 60_000)}m ${((elapsedMs % 60_000) / 1000).toFixed(1)}s`}
    </span>
  );
});

const TableTransferModal = lazy(() => import("./TableTransferModal"));
const TableDesignerPanel = lazy(() => import("./TableDesignerPanel"));
const BackupPanel = lazy(() => import("./BackupPanel"));
const DatabaseObjectSearchModal = lazy(() => import("./DatabaseObjectSearchModal"));
const EMPTY_NAMES: string[] = [];
const EMPTY_TABLES: TableInfo[] = [];
const EMPTY_FUNCTIONS: DatabaseFunctionInfo[] = [];
const EMPTY_COLUMNS: ColumnInfo[] = [];
const QUERY_CANCELLABLE_ENGINES = new Set<DatabaseEngine>(["postgres", "mysql", "mariadb", "sqlserver", "oracle"]);

const SQL_TABS_STORAGE_KEY = "db-studio:sql-tabs:v1";

// Persist SQL workbench tabs in memory across page switches (SQL <-> Mongo <-> GIS)
// and to localStorage across app restarts while keeping the overlay unmounted when inactive.
let persistedQueryTabs: QueryTab[] | null = null;
let persistedActiveQueryId = "q1";
let persistedNextQueryId = 2;

function loadStoredQueryTabs(): { tabs: QueryTab[]; activeId: string; nextId: number; closedTabs: PersistedTabDraft[] } | null {
  try {
    const projectId = getActiveProjectId();
    const recovered = loadWorkspaceSession(projectId);
    if (recovered.autoRecoverDisabled) return null;
    if (recovered.snapshot && recovered.snapshot.tabs.length > 0) {
      const tabs: QueryTab[] = recovered.snapshot.tabs.map((item) => ({
        id: item.id,
        title: item.title,
        filePath: item.filePath,
        dirty: item.dirty,
        sql: item.sql,
        connectionId: item.connectionId,
        schema: item.schema,
        busy: false,
        columns: [],
      }));
      const activeId = tabs.some((t) => t.id === recovered.snapshot!.activeTabId)
        ? recovered.snapshot.activeTabId
        : tabs[0]!.id;
      const maxNum = tabs.reduce((max, tab) => {
        const m = /^q(\d+)$/.exec(tab.id);
        return m ? Math.max(max, Number(m[1])) : max;
      }, tabs.length);
      return { tabs, activeId, nextId: maxNum + 1, closedTabs: recovered.snapshot.closedTabs };
    }
    const raw = localStorage.getItem(SQL_TABS_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { tabs?: Array<Partial<QueryTab>>; activeId?: string };
    if (!Array.isArray(parsed.tabs) || parsed.tabs.length === 0) return null;
    const tabs: QueryTab[] = parsed.tabs.slice(0, 20).map((item, idx) => ({
      id: typeof item.id === "string" && item.id ? item.id : `q${idx + 1}`,
      title: typeof item.title === "string" && item.title.trim() ? item.title : `查询 ${idx + 1}`,
      filePath: typeof item.filePath === "string" ? item.filePath : undefined,
      dirty: Boolean(item.dirty),
      sql: typeof item.sql === "string" ? item.sql : "",
      connectionId: typeof item.connectionId === "string" ? item.connectionId : "",
      schema: typeof item.schema === "string" ? item.schema : "",
      busy: false,
      columns: [],
    }));
    const activeId = tabs.some((t) => t.id === parsed.activeId) ? parsed.activeId! : tabs[0]!.id;
    const maxNum = tabs.reduce((max, tab) => {
      const m = /^q(\d+)$/.exec(tab.id);
      return m ? Math.max(max, Number(m[1])) : max;
    }, tabs.length);
    return { tabs, activeId, nextId: maxNum + 1, closedTabs: [] };
  } catch {
    return null;
  }
}

function functionNodeKey(connectionId: string, fn: DatabaseFunctionInfo): string {
  return `fn:${[connectionId, fn.schema, fn.packageName ?? "", fn.name, fn.signature].map(encodeURIComponent).join(":")}`;
}

type Connection = { id: string; name: string; engine: DatabaseEngine; database?: string; path?: string };

// Emitted by the preserved compiled object browser when its "查询前 100 条"
// action is used while a source overlay page is mounted. The source workbench
// owns the visible SQL editor, so it must open and run the draft itself.
type TablePreviewRequest = {
  connectionId: string;
  connectionName?: string;
  engine: string;
  schema: string;
  table: string;
  sql: string;
  at: number;
};

// A query window owns its SQL text, database context and execution state, so
// switching windows never overwrites another window's work and the single
// object browser simply follows the active window (Navicat-style).
type StatementQueryResult = {
  id: string;
  index: number;
  sql: string;
  result?: QueryResult;
  error?: string;
};

type QueryTab = {
  id: string;
  title: string;
  filePath?: string;
  dirty?: boolean;
  sql: string;
  executedSql?: string;
  executedParameters?: unknown[];
  connectionId: string;
  databaseScope?: { id: string; name: string };
  schema: string;
  result?: QueryResult;
  results?: StatementQueryResult[];
  activeResultIndex?: number;
  progressText?: string;
  error?: string;
  busy: boolean;
  startedAt?: number;
  operationId?: string;
  canCancel?: boolean;
  inspected?: TableInfo;
  columns: ColumnInfo[];
};

export default function SqlWorkbenchPage() {
  const [connections, setConnections] = useState<Connection[]>([]);
  const [schemaMetadata, setSchemaMetadata] = useState<{ id: string; items: string[]; failed?: boolean }>();
  const [catalog, setCatalog] = useState<{ profileId: string; names: string[] }>();
  const [databaseSchemas, setDatabaseSchemas] = useState<Record<string, { id: string; items: string[] }>>({});
  const [tableMetadata, setTableMetadata] = useState<{ id: string; schema: string; items: TableInfo[]; truncated?: boolean }>();
  const [functionMetadata, setFunctionMetadata] = useState<{ id: string; schema: string; items: DatabaseFunctionInfo[]; failed?: boolean }>();
  const [metadataRevision, setMetadataRevision] = useState(0);
  const [editingTable, setEditingTable] = useState<{ connectionId: string; engine: DatabaseEngine; table: TableInfo }>();
  const [transferSource, setTransferSource] = useState<{ connectionId: string; name: string; table: TableInfo }>();
  const [designer, setDesigner] = useState<{ connectionId: string; schema: string; table?: string; scopedConnection?: Connection }>();
  const [backup, setBackup] = useState<{ connectionId: string; name: string; schema?: string; tab: "backup" | "restore" }>();
  // Multiple query windows: only the active window's state is surfaced below.
  const initialTabState = useMemo(() => {
    if (persistedQueryTabs) {
      return { tabs: persistedQueryTabs, activeId: persistedActiveQueryId, nextId: persistedNextQueryId, closedTabs: [] as PersistedTabDraft[] };
    }
    return loadStoredQueryTabs() ?? {
      tabs: [{
        id: "q1", title: "查询 1", sql: "SELECT 1 AS value",
        connectionId: "", schema: "", busy: false, columns: [],
      }],
      activeId: "q1",
      nextId: 2,
      closedTabs: [] as PersistedTabDraft[],
    };
  }, []);
  const [queryTabs, setQueryTabs] = useState<QueryTab[]>(() => initialTabState.tabs);
  const [closedTabs, setClosedTabs] = useState<PersistedTabDraft[]>(() => initialTabState.closedTabs);
  const [activeQueryId, setActiveQueryId] = useState(() => initialTabState.activeId);
  const nextQueryId = useRef(initialTabState.nextId);
  const [resultFilter, setResultFilter] = useState("");
  const [locatedRowIndex, setLocatedRowIndex] = useState<number | null>(null);
  const [inspectingCell, setInspectingCell] = useState<{
    column: string;
    rowIndex: number;
    text: string;
    isJson: boolean;
  } | null>(null);
  useEffect(() => {
    persistedQueryTabs = queryTabs;
    persistedActiveQueryId = activeQueryId;
    persistedNextQueryId = nextQueryId.current;
    const timer = window.setTimeout(() => {
      try {
        saveWorkspaceSession({
          projectId: getActiveProjectId(),
          activeTabId: activeQueryId,
          tabs: queryTabs.slice(0, 20).map((tab) => ({
            id: tab.id,
            title: tab.title,
            filePath: tab.filePath,
            dirty: tab.dirty,
            sql: tab.sql.length <= 200_000 ? tab.sql : tab.sql.slice(0, 200_000),
            connectionId: tab.connectionId,
            databaseName: tab.databaseScope?.name,
            schema: tab.schema,
          })),
          closedTabs,
        });
      } catch { /* ignore storage quota errors */ }
    }, 350);
    return () => window.clearTimeout(timer);
  }, [queryTabs, activeQueryId, closedTabs]);
  useEffect(() => {
    const onInsertDraft = (event: Event) => {
      const draft = (event as CustomEvent<string>).detail;
      if (typeof draft !== "string" || !draft.trim()) return;
      setQueryTabs((prev) => prev.map((t) => (t.id === activeQueryId ? { ...t, sql: draft, dirty: true } : t)));
    };
    const onLocateRow = (event: Event) => {
      const detail = (event as CustomEvent<{ sourceRowIndex?: number }>).detail;
      if (typeof detail?.sourceRowIndex === "number") {
        setLocatedRowIndex(detail.sourceRowIndex);
        message.info(`已定位到源结果第 ${detail.sourceRowIndex + 1} 行`);
      }
    };
    const onReopenClosed = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === "t") {
        event.preventDefault();
        setClosedTabs((prev) => {
          const { tab, remaining } = popClosedTab(prev);
          if (tab) {
            setQueryTabs((tabs) => [
              ...tabs,
              {
                id: tab.id,
                title: tab.title,
                filePath: tab.filePath,
                dirty: tab.dirty,
                sql: tab.sql,
                connectionId: tab.connectionId,
                schema: tab.schema,
                busy: false,
                columns: [],
              },
            ]);
            setActiveQueryId(tab.id);
            message.success(`已恢复已关闭标签：${tab.title}`);
          }
          return remaining;
        });
      }
    };
    window.addEventListener("db-studio:insert-sql-draft", onInsertDraft);
    window.addEventListener("db-studio:locate-result-row", onLocateRow);
    window.addEventListener("keydown", onReopenClosed);
    return () => {
      window.removeEventListener("db-studio:insert-sql-draft", onInsertDraft);
      window.removeEventListener("db-studio:locate-result-row", onLocateRow);
      window.removeEventListener("keydown", onReopenClosed);
    };
  }, [activeQueryId]);
  const cancellationRequests = useRef(new Set<string>());
  const activeQuery = queryTabs.find((tab) => tab.id === activeQueryId) ?? queryTabs[0];
  const sql = activeQuery?.sql ?? "";
  const profileId = activeQuery?.connectionId ?? "";
  const databaseScope = activeQuery?.databaseScope;
  const connectionId = databaseScope?.id ?? profileId;
  const activeConnection = connections.find((c) => c.id === profileId);
  const collection = isCollectionEngine(activeConnection?.engine);
  const graphEngine = activeConnection ? getEngineCapabilities(activeConnection.engine).supportsGraphView : false;
  const [graphCatalog, setGraphCatalog] = useState<{
    labels: TableInfo[];
    relationshipTypes: TableInfo[];
    propertyKeys: TableInfo[];
    indexes: TableInfo[];
    constraints: TableInfo[];
  }>();
  useEffect(() => {
    if (!graphEngine || !connectionId) {
      setGraphCatalog(undefined);
      return;
    }
    let cancelled = false;
    const groups = ["Labels", "Relationship Types", "Property Keys", "Indexes", "Constraints"] as const;
    void Promise.all(groups.map((group) =>
      window.dbStudio.database.tables(connectionId, group).catch(() => [] as TableInfo[]),
    )).then(([labels, relationshipTypes, propertyKeys, indexes, constraints]) => {
      if (!cancelled) setGraphCatalog({ labels, relationshipTypes, propertyKeys, indexes, constraints });
    });
    return () => { cancelled = true; };
  }, [graphEngine, connectionId, metadataRevision]);
  const defaultDatabase = activeConnection?.database || activeConnection?.path?.split(/[\\/]/).pop() || "默认数据库";
  const databaseLabel = databaseScope?.name ?? defaultDatabase;
  const databaseKey = `db:${profileId}:${databaseLabel}`;
  const schema = activeQuery?.schema ?? "";
  const schemas = schemaMetadata?.id === connectionId ? schemaMetadata.items : EMPTY_NAMES;
  const tables = tableMetadata?.id === connectionId && tableMetadata.schema === schema ? tableMetadata.items : EMPTY_TABLES;
  const functions = functionMetadata?.id === connectionId && functionMetadata.schema === schema ? functionMetadata.items : EMPTY_FUNCTIONS;
  const inspected = activeQuery?.inspected;
  const columns = activeQuery?.columns ?? EMPTY_COLUMNS;
  const vectorFields = useMemo(() => activeConnection && getEngineCapabilities(activeConnection.engine).supportsVectorSearch
    ? columns.filter(column => vectorType(column.dataType)) : [], [columns, activeConnection?.engine]);
  const queryResults = activeQuery?.results ?? [];
  const activeResultIndex = queryResults.length > 0
    ? Math.min(activeQuery?.activeResultIndex ?? 0, queryResults.length - 1)
    : 0;
  const activeStatementResult = queryResults[activeResultIndex];
  const result = activeStatementResult ? activeStatementResult.result : activeQuery?.result;
  const geoMatches = useMemo(() => collection && hasCollectionGeometry(result), [collection, result]);
  const hasGraphResult = graphEngine && Boolean(result?.graph?.nodes.length);
  const graphSpatial = useMemo(
    () => hasGraphResult ? graphSpatialEdges(result?.graph) : undefined,
    [hasGraphResult, result?.graph],
  );
  const graphSpatialResult = useMemo(
    () => graphSpatial && (graphSpatial.points.length || graphSpatial.lines.length)
      ? graphSpatialQueryResult(graphSpatial) : undefined,
    [graphSpatial],
  );
  const [graphOpen, setGraphOpen] = useState(false);
  useEffect(() => {
    if (!hasGraphResult) setGraphOpen(false);
  }, [hasGraphResult]);
  const busy = activeQuery?.busy ?? false;
  const activeStartedAt = activeQuery?.startedAt;
  const progressText = activeQuery?.progressText;
  const error = activeStatementResult ? activeStatementResult.error : activeQuery?.error;

  function patchActive(patch: Partial<QueryTab>) {
    setQueryTabs((tabs) => tabs.map((tab) =>
      tab.id === activeQueryId ? { ...tab, ...patch } : tab));
  }
  function patchQuery(id: string, patch: Partial<QueryTab>) {
    setQueryTabs((tabs) => tabs.map((tab) =>
      tab.id === id ? { ...tab, ...patch } : tab));
  }
  const [aiOpen, setAiOpen] = useState(false);
  const [aiMounted, setAiMounted] = useState(false);
  const [aiSettingsRevision, setAiSettingsRevision] = useState(0);
  useEffect(() => {
    const onSaved = () => setAiSettingsRevision((revision) => revision + 1);
    window.addEventListener("db-studio:ai-settings-changed", onSaved);
    return () => window.removeEventListener("db-studio:ai-settings-changed", onSaved);
  }, []);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [explainOpen, setExplainOpen] = useState(false);
  const [explainLoading, setExplainLoading] = useState(false);
  const [explainError, setExplainError] = useState<string | null>(null);
  const [explainPlan, setExplainPlan] = useState<ExplainPlan | null>(null);
  const [sessionOpen, setSessionOpen] = useState(false);
  const [sessionLoading, setSessionLoading] = useState(false);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [sessionResult, setSessionResult] = useState<QueryResult | null>(null);
  const [spatialOpen, setSpatialOpen] = useState(false);
  const [queryBuilderOpen, setQueryBuilderOpen] = useState(false);
  const [spatialProcessingSource, setSpatialProcessingSource] = useState<{ connectionId: string; schema: string; table: string }>();
  const [objectSearchOpen, setObjectSearchOpen] = useState(false);
  const [objectSearchSchema, setObjectSearchSchema] = useState<string>();
  const [exportResultOpen, setExportResultOpen] = useState(false);
  const [exportResultFormat, setExportResultFormat] = useState<"text" | "json">("text");
  const [exportResultDelimiter, setExportResultDelimiter] = useState<DelimiterValue>(() => loadSavedDelimiter());
  const [exportResultIncludeHeader, setExportResultIncludeHeader] = useState(true);
  const [contextMenuCell, setContextMenuCell] = useState<{ row: number; col: number } | null>(null);
  const [contextMenuPos, setContextMenuPos] = useState<{ x: number; y: number } | null>(null);
  const resultMenuRef = useRef<HTMLDivElement>(null);
  const [tabContextMenu, setTabContextMenu] = useState<{ tabId: string; x: number; y: number } | null>(null);
  const tabMenuRef = useRef<HTMLDivElement>(null);
  const [renamingTab, setRenamingTab] = useState<{ id: string; title: string } | null>(null);

  useEffect(() => {
    if (!contextMenuPos) return;
    const hide = () => setContextMenuPos(null);
    const close = (event: MouseEvent) => {
      if (resultMenuRef.current?.contains(event.target as Node)) return;
      if (event.button === 2) return;
      hide();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") hide();
    };
    document.addEventListener("mousedown", close, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", hide);
    window.addEventListener("db-studio:close-context-menus", hide);
    return () => {
      document.removeEventListener("mousedown", close, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("blur", hide);
      window.removeEventListener("db-studio:close-context-menus", hide);
    };
  }, [contextMenuPos]);
  useEffect(() => {
    if (!tabContextMenu) return;
    const hide = () => setTabContextMenu(null);
    const close = (event: MouseEvent) => {
      if (tabMenuRef.current?.contains(event.target as Node)) return;
      if (event.button === 2) return;
      hide();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") hide();
    };
    document.addEventListener("mousedown", close, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", hide);
    window.addEventListener("db-studio:close-context-menus", hide);
    return () => {
      document.removeEventListener("mousedown", close, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("blur", hide);
      window.removeEventListener("db-studio:close-context-menus", hide);
    };
  }, [tabContextMenu]);

  const sqlRef = useRef<HTMLTextAreaElement>(null);

  // Editor and results are stacked vertically, with a draggable splitter.
  const [editorShare, setEditorShare] = useState(() => {
    try {
      const raw = localStorage.getItem("db-studio:sql-editor-share");
      const value = raw === null ? NaN : Number(raw);
      return Number.isFinite(value) ? Math.min(0.8, Math.max(0.2, value)) : 0.45;
    } catch { return 0.45; }
  });
  const [draggingSplit, setDraggingSplit] = useState(false);
  const splitRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    try { localStorage.setItem("db-studio:sql-editor-share", String(editorShare)); } catch { /* ignore */ }
  }, [editorShare]);

  // A drag that ends outside the window (or is cancelled) must not leave the
  // body cursor or the dragging state behind — Chromium otherwise
  // keeps showing no pointer over the editor until the window is recreated.
  const clearSplitCursor = useCallback(() => {
    if (document.body.style.cursor === "row-resize") document.body.style.cursor = "";
  }, []);
  const stopSplitDrag = useCallback(() => {
    setDraggingSplit(false);
    clearSplitCursor();
  }, [clearSplitCursor]);
  useEffect(() => () => clearSplitCursor(), [clearSplitCursor]);
  useEffect(() => {
    if (!draggingSplit) return;
    const move = (event: PointerEvent) => {
      const host = splitRef.current?.parentElement;
      if (!host) return;
      const rect = host.getBoundingClientRect();
      setEditorShare(Math.min(0.8, Math.max(0.2, (event.clientY - rect.top) / rect.height)));
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stopSplitDrag);
    window.addEventListener("pointercancel", stopSplitDrag);
    window.addEventListener("blur", stopSplitDrag);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stopSplitDrag);
      window.removeEventListener("pointercancel", stopSplitDrag);
      window.removeEventListener("blur", stopSplitDrag);
    };
  }, [draggingSplit, stopSplitDrag]);

  // Table selection state
  const {
    selectedCells,
    handleCellClick,
    handleCellMouseDown,
    handleCellMouseEnter,
    handleMouseUp,
    clearSelection,
    selectAll,
    selectRow,
    selectColumn,
    isSelected,
    isColumnSelected,
    getSelectedColumnIndices,
    getSelectedData,
  } = useTableSelection({
    rowCount: result?.rows.length ?? 0,
    colCount: result?.columns.length ?? 0,
  });

  // Draggable column widths for the result grid (keyed by column name).
  const [columnWidths, setColumnWidths] = useState<Record<string, number>>({});
  const [resizingColumn, setResizingColumn] = useState<string | null>(null);
  const startColumnResize = useCallback((columnName: string, initialWidth: number, event: React.PointerEvent<HTMLSpanElement>) => {
    event.preventDefault();
    event.stopPropagation();
    const handle = event.currentTarget;
    const th = handle.closest("th");
    const measuredWidth = th ? Math.round(th.getBoundingClientRect().width) : initialWidth;
    const startWidth = measuredWidth > 0 ? measuredWidth : initialWidth;
    const startX = event.clientX;
    handle.setPointerCapture?.(event.pointerId);
    setResizingColumn(columnName);
    document.body.style.cursor = "col-resize";
    const onMove = (moveEvent: PointerEvent) => {
      const nextWidth = Math.max(60, Math.min(4000, Math.round(startWidth + (moveEvent.clientX - startX))));
      setColumnWidths((current) => (current[columnName] === nextWidth ? current : { ...current, [columnName]: nextWidth }));
    };
    const onUp = () => {
      setResizingColumn(null);
      if (document.body.style.cursor === "col-resize") document.body.style.cursor = "";
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      window.removeEventListener("blur", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    window.addEventListener("blur", onUp);
  }, []);

  function resetSelectionState() {
    clearSelection();
    setContextMenuCell(null);
  }

  function newQuery() {
    openQuery();
  }

  function openQuery(draft: Partial<Pick<QueryTab, "title" | "filePath" | "sql" | "connectionId" | "schema" | "databaseScope">> = {}) {
    const id = `q${nextQueryId.current++}`;
    const current = queryTabs.find((tab) => tab.id === activeQueryId);
    setQueryTabs((tabs) => [...tabs, {
      id,
      title: `查询 ${tabs.length + 1}`,
      sql: "",
      connectionId: current?.connectionId ?? "",
      databaseScope: draft.connectionId && draft.connectionId !== current?.connectionId ? undefined : current?.databaseScope,
      schema: current?.schema ?? "",
      busy: false,
      columns: [],
      ...draft,
    }]);
    setActiveQueryId(id);
    resetSelectionState();
    if (document.body.classList.contains("gis-page-active")) {
      const sqlButton = Array.from(document.querySelectorAll<HTMLButtonElement>("#root .workspace-head button"))
        .find((button) => (button.textContent ?? "").includes("SQL"));
      sqlButton?.click();
    }
    return id;
  }

  function closeQuery(id: string) {
    const index = queryTabs.findIndex((tab) => tab.id === id);
    if (index < 0) return;
    const closingTab = queryTabs[index];
    if (closingTab?.operationId && closingTab.canCancel) cancelQuery(id);
    if (closingTab) {
      setClosedTabs((prev) =>
        pushClosedTab(prev, {
          id: closingTab.id,
          title: closingTab.title,
          filePath: closingTab.filePath,
          dirty: closingTab.dirty,
          sql: closingTab.sql,
          connectionId: closingTab.connectionId,
          databaseName: closingTab.databaseScope?.name,
          schema: closingTab.schema,
        }),
      );
    }
    let next = queryTabs.filter((tab) => tab.id !== id);
    if (next.length === 0) {
      const current = queryTabs.find((tab) => tab.id === activeQueryId);
      next = [{
        id: `q${nextQueryId.current++}`, title: "查询 1", sql: "",
        connectionId: current?.connectionId ?? "", schema: current?.schema ?? "", databaseScope: current?.databaseScope,
        busy: false, columns: [],
      }];
    }
    setQueryTabs(next);
    if (activeQueryId === id) setActiveQueryId(next[Math.min(index, next.length - 1)].id);
    resetSelectionState();
  }

  function renameQueryTab(id: string, nextTitle: string) {
    const trimmed = nextTitle.trim();
    if (!trimmed) return;
    setQueryTabs((tabs) => tabs.map((tab) => (tab.id === id ? { ...tab, title: trimmed } : tab)));
  }

  function duplicateQueryTab(id: string) {
    const source = queryTabs.find((tab) => tab.id === id);
    if (!source) return;
    openQuery({
      title: `${source.title} (副本)`,
      sql: source.sql,
      connectionId: source.connectionId,
      databaseScope: source.databaseScope,
      schema: source.schema,
    });
  }

  function closeOtherQueries(keepId: string) {
    const target = queryTabs.find((tab) => tab.id === keepId);
    if (!target) return;
    for (const tab of queryTabs) {
      if (tab.id !== keepId && tab.operationId && tab.canCancel) cancelQuery(tab.id);
    }
    setQueryTabs([target]);
    if (activeQueryId !== keepId) {
      setActiveQueryId(keepId);
      resetSelectionState();
    }
  }

  function closeRightQueries(anchorId: string) {
    const index = queryTabs.findIndex((tab) => tab.id === anchorId);
    if (index < 0 || index >= queryTabs.length - 1) return;
    const removed = queryTabs.slice(index + 1);
    for (const tab of removed) {
      if (tab.operationId && tab.canCancel) cancelQuery(tab.id);
    }
    const next = queryTabs.slice(0, index + 1);
    setQueryTabs(next);
    if (removed.some((tab) => tab.id === activeQueryId)) {
      setActiveQueryId(anchorId);
      resetSelectionState();
    }
  }

  function closeAllQueries() {
    for (const tab of queryTabs) {
      if (tab.operationId && tab.canCancel) cancelQuery(tab.id);
    }
    const current = queryTabs.find((tab) => tab.id === activeQueryId);
    const freshId = `q${nextQueryId.current++}`;
    setQueryTabs([{
      id: freshId,
      title: "查询 1",
      sql: "",
      connectionId: current?.connectionId ?? "",
      schema: current?.schema ?? "",
      databaseScope: current?.databaseScope,
      busy: false,
      columns: [],
    }]);
    setActiveQueryId(freshId);
    resetSelectionState();
  }

  const recentTabIdsRef = useRef<string[]>([activeQueryId]);
  const activeQueryIdRef = useRef(activeQueryId);
  activeQueryIdRef.current = activeQueryId;

  function switchQuery(id: string) {
    if (id === activeQueryId) return;
    recentTabIdsRef.current = [id, ...recentTabIdsRef.current.filter((item) => item !== id)].slice(0, 24);
    setActiveQueryId(id);
    setQueryTabs((tabs) => enforceInactiveTabResultBudget(tabs, id, recentTabIdsRef.current));
    resetSelectionState();
  }

  // Keyboard shortcut: Ctrl+C to copy (registered after handleCopy is declared)
  // This placeholder is overwritten by the real useEffect below the copy handlers
  const refreshConnectionsRef = useRef<() => void>(() => undefined);
  useEffect(() => {
    let request = 0;
    const refresh = () => {
      const latest = ++request;
      void window.dbStudio.connections.list().then((items) => {
        if (latest !== request) return;
        const list = items.map(({ id, name, engine, database, path }) => ({ id, name, engine, database, path }));
        setConnections(list);
        const first = list.find((item) => item.engine !== "mongodb")?.id ?? "";
        setQueryTabs((tabs) => tabs.map((tab) =>
          tab.connectionId ? tab : { ...tab, connectionId: first }));
      }).catch(() => undefined);
    };
    refreshConnectionsRef.current = refresh;
    refresh();
    window.addEventListener("db-studio:profiles-changed", refresh);
    return () => { request++; window.removeEventListener("db-studio:profiles-changed", refresh); };
  }, []);

  useEffect(() => {
    if (!connectionId || !activeConnection || activeConnection.engine === "mongodb") return;
    const queryId = activeQueryId;
    let cancelled = false;
    window.dbStudio.database.schemas(connectionId).then((items) => {
      if (cancelled) return;
      setSchemaMetadata({ id: connectionId, items, failed: false });
      setDatabaseSchemas((previous) => ({ ...previous, [databaseKey]: { id: connectionId, items } }));
      setQueryTabs((tabs) => tabs.map((tab) => {
        if (tab.id !== queryId || (tab.databaseScope?.id ?? tab.connectionId) !== connectionId || (tab.schema && items.includes(tab.schema))) return tab;
        const fallback = items.includes("public") ? "public" : (items[0] ?? "");
        return fallback === tab.schema ? tab : { ...tab, schema: fallback, inspected: undefined, columns: [] };
      }));
    }).catch(() => { if (!cancelled) setSchemaMetadata({ id: connectionId, items: [], failed: true }); });
    return () => { cancelled = true; };
  }, [connectionId, activeQueryId, metadataRevision, activeConnection, databaseKey]);

  useEffect(() => {
    if (!connectionId || !schema || !activeConnection || activeConnection.engine === "mongodb") return;
    let cancelled = false;
    void window.dbStudio.database.tables(connectionId, schema, { limit: OBJECT_BROWSER_TABLE_LIMIT }).then((items) => {
      if (!cancelled) setTableMetadata({
        id: connectionId,
        schema,
        items,
        // A full page means the catalog listing hit the ceiling and the
        // browser is showing only part of the schema.
        truncated: items.length >= OBJECT_BROWSER_TABLE_LIMIT,
      });
    }).catch(() => { if (!cancelled) setTableMetadata({ id: connectionId, schema, items: [] }); });
    return () => { cancelled = true; };
  }, [connectionId, schema, metadataRevision, activeConnection]);

  useEffect(() => {
    if (!connectionId || !schema || !activeConnection || activeConnection.engine === "mongodb") return;
    let cancelled = false;
    void window.dbStudio.database.functions(connectionId, schema).then((items) => {
      if (!cancelled) setFunctionMetadata({ id: connectionId, schema, items });
    }).catch(() => {
      if (!cancelled) setFunctionMetadata({ id: connectionId, schema, items: [], failed: true });
    });
    return () => { cancelled = true; };
  }, [connectionId, schema, metadataRevision, activeConnection]);

  // The left connection list is shared compiled chrome. Selecting a card there
  // updates the active query window's database context, so the object browser
  // (which follows the active window) changes with it.
  const lastSelectedCard = useRef<string | undefined>(undefined);
  const hasSeenSelectedCard = useRef(false);
  const userSelectedCard = useRef<string | undefined>(undefined);
  const lastDomCardSignature = useRef<string>("");
  useEffect(() => {
    const knownIds = new Set(connections.map((item) => item.id));
    const markUserSelection = (event: MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (target.closest(".connection-tools")) return;
      const card = target.closest<HTMLElement>(".connection-card");
      const id = card?.dataset.connectionId;
      if (!id) return;
      userSelectedCard.current = id;
      if (!knownIds.has(id)) {
        refreshConnectionsRef.current();
        return;
      }
      if (!connections.some((item) => item.id === id && item.engine !== "mongodb")) return;
      lastSelectedCard.current = id;
      hasSeenSelectedCard.current = true;
      if (profileId === id && !databaseScope) return;
      setSchemaMetadata(undefined);
      setTableMetadata(undefined);
      setFunctionMetadata(undefined);
      setCatalog(undefined);
      setDatabaseSchemas({});
      setQueryTabs((tabs) => tabs.map((tab) =>
        tab.id === activeQueryId && (tab.connectionId !== id || tab.databaseScope)
          ? { ...tab, connectionId: id, databaseScope: undefined, schema: "", inspected: undefined, columns: [], result: undefined, error: undefined }
          : tab));
    };
    const sync = () => {
      const page = getWorkbenchPageState();
      const signature = page.cardSignature;
      if (signature !== lastDomCardSignature.current) {
        lastDomCardSignature.current = signature;
        const domIds = signature ? signature.split("|") : [];
        if (domIds.some((cid) => !knownIds.has(cid)) || domIds.length !== connections.length) {
          refreshConnectionsRef.current();
        }
      }
      const id = page.selectedCardId;
      if (!id) return;
      if (!knownIds.has(id)) {
        refreshConnectionsRef.current();
        return;
      }
      if (!connections.some((item) => item.id === id && item.engine !== "mongodb")) return;
      if (id === lastSelectedCard.current) return;
      lastSelectedCard.current = id;
      const initialSelection = !hasSeenSelectedCard.current;
      hasSeenSelectedCard.current = true;
      const selectedByUser = userSelectedCard.current === id;
      userSelectedCard.current = undefined;
      // The compiled shell may change its highlighted card when the active
      // query tab changes. Only a real initial selection or a user click may
      // flow back into the active tab; programmatic highlights must not
      // overwrite that tab's independent connection context.
      if (!initialSelection && !selectedByUser) return;
      setQueryTabs((tabs) => tabs.map((tab) =>
        tab.id === activeQueryId && (!tab.connectionId || selectedByUser) && tab.connectionId !== id
          ? { ...tab, connectionId: id, databaseScope: undefined, schema: "", inspected: undefined, columns: [], result: undefined, error: undefined }
          : tab));
    };
    document.addEventListener("click", markUserSelection, true);
    // Shared frame-coalesced page store (dom-watch); notifies only when the
    // derived state (cards, selection, page) actually changes.
    const unsubscribe = subscribeWorkbenchPage(sync);
    sync();
    return () => {
      unsubscribe();
      document.removeEventListener("click", markUserSelection, true);
    };
  }, [connections, activeQueryId, profileId, databaseScope]);

  // Navicat-style object tree: only the selected connection's schema/tables.
  // (Connection selection lives in the leftmost compiled connection panel.)
  const schemasLoading = !!connectionId && schemaMetadata?.id !== connectionId;
  const schemasError = schemaMetadata?.id === connectionId && !!schemaMetadata.failed;
  const catalogRequest = useRef(0);
  function refreshCatalog(id: string) {
    const request = ++catalogRequest.current;
    void window.dbStudio.database.databases(id).then((names) => {
      if (request === catalogRequest.current) setCatalog({ profileId: id, names });
    }).catch(() => {
      if (request === catalogRequest.current) setCatalog({ profileId: id, names: [] });
    });
  }
  const canSwitchDatabase = ["postgres", "mysql", "mariadb", "sqlserver", "oceanbase", "greenplum", "tdengine"].includes(activeConnection?.engine ?? "");
  useEffect(() => {
    if (profileId && canSwitchDatabase) refreshCatalog(profileId);
    return () => { catalogRequest.current++; };
  }, [profileId, canSwitchDatabase]);

  const databaseNames = useMemo(() => [...new Set([defaultDatabase,
    ...(catalog?.profileId === profileId && canSwitchDatabase ? catalog.names : []),
    databaseLabel,
  ])], [catalog, profileId, canSwitchDatabase, defaultDatabase, databaseLabel]);

  const openDatabaseRequest = useRef(0);
  async function resolveDatabase(name: string) {
    const id = name === defaultDatabase ? profileId : await window.dbStudio.database.openScope(profileId, name);
    return { id, scope: id === profileId ? undefined : { id, name } };
  }
  async function loadDatabaseSchemas(key: string) {
    const name = databaseNames.find((item) => key === `db:${profileId}:${item}`);
    if (!name || name === databaseLabel) return;
    try {
      const { id } = await resolveDatabase(name);
      const items = await window.dbStudio.database.schemas(id);
      setDatabaseSchemas((previous) => ({ ...previous, [key]: { id, items } }));
    } catch (cause) { message.error(String(cause)); }
  }

  async function openDatabase(name: string, newTab: boolean, targetSchema = "") {
    if (!profileId) return;
    const request = newTab ? undefined : ++openDatabaseRequest.current;
    const queryId = activeQueryId;
    const sourceProfileId = profileId;
    try {
      const { scope } = await resolveDatabase(name);
      if (request !== undefined && request !== openDatabaseRequest.current) return;
      if (newTab) openQuery({ connectionId: sourceProfileId, databaseScope: scope, schema: "" });
      else setQueryTabs((tabs) => tabs.map((tab) => tab.id === queryId && tab.connectionId === sourceProfileId && !tab.busy
        ? { ...tab, databaseScope: scope, schema: targetSchema, inspected: undefined, columns: [], result: undefined, error: undefined }
        : tab));
    } catch (cause) { message.error(String(cause)); }
  }
  const schemaPrefix = `obj:${connectionId}:`;
  function openObjectSearch(initialSchema?: string) {
    setObjectSearchSchema(initialSchema);
    setObjectSearchOpen(true);
  }
  const treeData = useMemo<DataNode[]>(() => {
    if (!connectionId) return [];
    const rootKey = `obj:${profileId}`;
    return [{
      key: rootKey,
      title: activeConnection?.name ?? "当前连接",
      icon: <Database size={13} />,
      children: databaseNames.map((name) => {
        const key = `db:${profileId}:${name}`;
        const cached = databaseSchemas[key];
        return {
          key,
          title: name,
          icon: <Database size={13} />,
          isLeaf: false,
          children: name === databaseLabel && graphEngine
            ? (["Labels", "Relationship Types", "Property Keys", "Indexes", "Constraints"] as const).map((group) => {
              const items = graphCatalog?.[group === "Labels" ? "labels"
                : group === "Relationship Types" ? "relationshipTypes"
                  : group === "Property Keys" ? "propertyKeys"
                    : group === "Indexes" ? "indexes" : "constraints"] ?? [];
              return {
                key: `obj:${connectionId}:${group}`,
                title: `${group} (${items.length})`,
                graphGroup: true,
                isLeaf: false,
                children: items.map((item) => ({
                  key: `${connectionId}:${group}.${item.name}`,
                  title: item.comment ? `${item.name} · ${item.comment}` : item.name,
                  isLeaf: true,
                  selectable: false,
                })),
              };
            })
            : name === databaseLabel ? [...new Set([...schemas, ...(schema ? [schema] : [])])].map((name) => {
            const tablesLoaded = tableMetadata?.id === connectionId && tableMetadata.schema === name;
            const functionsLoaded = functionMetadata?.id === connectionId && functionMetadata.schema === name;
            const objects = name === schema ? [
              ...tables.map((table) => ({
                key: `${connectionId}:${table.schema || schema}.${table.name}`,
                title: table.name,
                icon: <Table2 size={13} />,
                objectType: table.type,
                collection,
                timeSeriesKind: table.timeSeriesKind,
                stableName: table.stableName,
                parentName: table.parentName,
                partitionCount: table.partitionCount,
              })),
              ...functions.map((fn) => ({
                key: functionNodeKey(connectionId, fn),
                title: `${fn.packageName ? `${fn.packageName}.` : ""}${fn.name}(${fn.signature})`,
                icon: <Braces size={13} />,
                objectType: "function",
                returnType: fn.returnType,
                isLeaf: true,
              })),
            ] : [];
            return {
              key: `${schemaPrefix}${name}`,
              title: name,
              icon: <Database size={13} />,
              isLeaf: name === schema && tablesLoaded && functionsLoaded && objects.length === 0,
              children: objects.length ? objects : undefined,
            };
          }) : cached?.items.map((item) => ({
            key: `obj:${cached.id}:${item}`,
            title: item,
            icon: <Database size={13} />,
            isLeaf: false,
          })),
        };
      }),
    }];
  }, [connectionId, profileId, schema, schemas, tables, functions, tableMetadata, functionMetadata, activeConnection?.name, databaseNames, databaseLabel, schemaPrefix, databaseSchemas, collection, graphEngine, graphCatalog]);

  async function inspect(table: TableInfo) {
    if (!connectionId) return;
    const queryId = activeQueryId;
    patchQuery(queryId, { inspected: table, columns: [] });
    try {
      const cols = await window.dbStudio.database.columns(connectionId, table.name, table.schema);
      setQueryTabs((tabs) => tabs.map((tab) => tab.id === queryId && tab.inspected === table
        && (tab.databaseScope?.id ?? tab.connectionId) === connectionId ? { ...tab, columns: cols } : tab));
    } catch (cause) { message.error(String(cause)); }
  }

  async function searchVectors(input: VectorSearchInput) {
    const operationId = crypto.randomUUID();
    const id = openQuery({ title: "相似检索 · " + input.table, schema: input.schema });
    patchQuery(id, { busy: true, startedAt: Date.now(), operationId, canCancel: true, progressText: "生成向量并检索…" });
    let response: Partial<QueryTab>;
    try {
      response = { result: await window.dbStudio.database.vectorSearch(connectionId, input, operationId) };
    } catch (cause) {
      response = { error: cause instanceof Error ? cause.message : String(cause) };
    }
    setQueryTabs(tabs => enforceInactiveTabResultBudget(tabs.map(tab => {
      if (tab.id !== id || tab.operationId !== operationId) return tab;
      const sameConnection = (tab.databaseScope?.id ?? tab.connectionId) === connectionId;
      return { ...tab, ...(sameConnection ? response : {}), busy: false, startedAt: undefined,
        progressText: undefined, operationId: undefined, canCancel: false };
    }), activeQueryIdRef.current, recentTabIdsRef.current));
  }

  const [safetyRevision, setSafetyRevision] = useState(0);
  useEffect(() => subscribeConnectionSafety(() => setSafetyRevision((v) => v + 1)), []);
  const activeSafety = useMemo(
    () => getConnectionSafety(profileId || connectionId),
    [profileId, connectionId, safetyRevision],
  );

  async function runQuery(sqlText = sql, queryId = activeQueryId, exportResult = false) {
    if (!connectionId || !sqlText.trim()) return;
    if (queryTabs.some((tab) => tab.id === queryId && tab.busy)) return;
    const safetyTargetId = profileId || connectionId;
    const safety = getConnectionSafety(safetyTargetId);
    const danger = analyzeDangerousSql(sqlText, activeConnection?.engine);
    if (safety.readOnly && danger.isWriteOrDdl) {
      message.error("当前连接已开启「只读保护锁」，禁止执行写入或 DDL 语句。");
      appendAuditLog({
        connectionId: safetyTargetId,
        connectionName: activeConnection?.name,
        environment: safety.environment,
        category: "sql",
        action: "只读保护拦截",
        summary: sqlText.trim().slice(0, 160),
        status: "blocked",
      });
      return;
    }
    if (danger.dangerous || (safety.environment === "prod" && danger.isWriteOrDdl)) {
      const reasons = [
        ...(safety.environment === "prod" && danger.isWriteOrDdl ? ["当前连接标记为「生产环境」，即将执行写入/结构变更语句"] : []),
        ...danger.reasons,
      ];
      const confirmed = await new Promise<boolean>((resolve) => {
        Modal.confirm({
          title: safety.environment === "prod" ? "生产环境高危 SQL 确认" : "高危 SQL 执行确认",
          okText: "确认继续执行",
          cancelText: "取消",
          okButtonProps: { danger: true },
          content: (
            <div style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12 }}>
              <div>目标连接：<b>{activeConnection?.name ?? safetyTargetId}</b>（{ENVIRONMENT_META[safety.environment].label}）</div>
              <ul style={{ margin: "4px 0 0 18px", padding: 0, color: "#b91c1c" }}>
                {reasons.map((item) => <li key={item}>{item}</li>)}
              </ul>
              <pre style={{ margin: "6px 0 0", padding: 8, background: "#f8fafc", border: "1px solid #e2e8f0", borderRadius: 4, maxHeight: 120, overflow: "auto", fontSize: 11 }}>
                {sqlText.trim().slice(0, 400)}
              </pre>
            </div>
          ),
          onOk: () => resolve(true),
          onCancel: () => resolve(false),
        });
      });
      if (!confirmed) {
        appendAuditLog({
          connectionId: safetyTargetId,
          connectionName: activeConnection?.name,
          environment: safety.environment,
          category: "sql",
          action: "用户取消高危 SQL",
          summary: sqlText.trim().slice(0, 160),
          status: "blocked",
        });
        return;
      }
    }
    // The query belongs to the window where it was started, even if the user
    // switches windows while it is running.
    const operationId = crypto.randomUUID();
    const canCancel = QUERY_CANCELLABLE_ENGINES.has(activeConnection?.engine as DatabaseEngine);
    const startedAt = Date.now();
    const executedAt = new Date(startedAt).toISOString();
    // Execution may use only a selected fragment; preserve the full editor
    // draft so running that fragment never replaces the user's SQL document.
    // Clear previous query results immediately when a new query starts.
    patchQuery(queryId, {
      busy: true,
      error: undefined,
      result: undefined,
      results: undefined,
      activeResultIndex: 0,
      progressText: undefined,
      startedAt,
      operationId,
      canCancel,
    });
    clearSelection();
    const finish = (patch: Partial<QueryTab>) => setQueryTabs((tabs) => {
      const updated = tabs.map((tab) => {
        if (tab.id !== queryId) return tab;
        return (tab.databaseScope?.id ?? tab.connectionId) === connectionId
          ? { ...tab, ...patch, busy: false, progressText: undefined, startedAt: undefined, operationId: undefined, canCancel: false }
          : { ...tab, busy: false, progressText: undefined, startedAt: undefined, operationId: undefined, canCancel: false };
      });
      return enforceInactiveTabResultBudget(updated, activeQueryIdRef.current, recentTabIdsRef.current);
    });
    let outcome: "success" | "error" = "error";
    let rowCount: number | undefined;
    let command: string | undefined;
    try {
      if (exportResult) {
        const taskId = taskCenterStore.getState().startTask({
          kind: "query-export",
          title: `查询导出 (${activeQuery?.title ?? "SQL"})`,
          detail: sqlText.trim().slice(0, 120),
          isWriteTask: false,
          onCancel: async () => {
            cancellationRequests.current.add(operationId);
            await window.dbStudio.database.cancelQuery?.(operationId).catch(() => undefined);
          },
        });
        try {
          const saved = await window.dbStudio.database.exportQuery(connectionId, sqlText, [], operationId);
          finish({});
          if (saved) {
            outcome = "success";
            rowCount = saved.rowCount;
            command = "EXPORT";
            taskCenterStore.getState().completeTask(
              taskId,
              `已导出 ${saved.rowCount} 行`,
              [{ label: "导出文件", path: saved.path }],
            );
            message.success(`已导出 ${saved.rowCount} 行至 ${saved.path}`);
          } else {
            taskCenterStore.getState().cancelTask(taskId);
            return;
          }
        } catch (exportErr) {
          const msg = exportErr instanceof Error ? exportErr.message : String(exportErr);
          if (!cancellationRequests.current.has(operationId)) {
            taskCenterStore.getState().failTask(taskId, msg);
          }
          throw exportErr;
        }
      } else {
        const statements = collection ? [sqlText] : splitSqlStatements(sqlText);
        if (statements.length <= 1) {
          const singleSql = statements[0] ?? sqlText;
          const data = await window.dbStudio.database.query(connectionId, singleSql, [], operationId, { preview: collection, deferLargeCells: true });
          outcome = "success";
          rowCount = data.rowCount;
          command = data.command;
          finish({ result: data, results: undefined, activeResultIndex: 0, executedSql: singleSql, executedParameters: [] });
        } else {
          const collected: StatementQueryResult[] = [];
          let totalRows = 0;
          let anyError = false;
          for (let i = 0; i < statements.length; i++) {
            if (cancellationRequests.current.has(operationId)) break;
            const stmt = statements[i]!;
            patchQuery(queryId, { progressText: `第 ${i + 1} / ${statements.length} 条` });
            try {
              const data = await window.dbStudio.database.query(connectionId, stmt, [], operationId, { deferLargeCells: true });
              totalRows += data.rowCount;
              collected.push({ id: `${operationId}-${i}`, index: i + 1, sql: stmt, result: data });
              patchQuery(queryId, { results: [...collected], result: collected[0]?.result });
            } catch (stmtCause) {
              anyError = true;
              const cancelled = cancellationRequests.current.has(operationId);
              collected.push({
                id: `${operationId}-${i}`,
                index: i + 1,
                sql: stmt,
                error: cancelled
                  ? "查询已取消。"
                  : stmtCause instanceof Error ? stmtCause.message : String(stmtCause),
              });
              patchQuery(queryId, { results: [...collected] });
              if (cancelled) break;
            }
          }
          outcome = anyError ? "error" : "success";
          rowCount = totalRows;
          command = `BATCH(${collected.length})`;
          const firstWithRows = collected.findIndex((item) => item.result && item.result.rows.length > 0);
          const initialIndex = firstWithRows >= 0 ? firstWithRows : 0;
          finish({
            results: collected,
            activeResultIndex: initialIndex,
            result: collected[initialIndex]?.result,
            error: collected[initialIndex]?.error,
          });
        }
      }
    } catch (cause) {
      finish({
        error: cancellationRequests.current.has(operationId)
          ? "查询已取消。"
          : cause instanceof Error ? cause.message : String(cause),
      });
    } finally {
      const wasCancelled = cancellationRequests.current.has(operationId);
      cancellationRequests.current.delete(operationId);
      if (activeConnection && !wasCancelled) {
        appendAuditLog({
          connectionId: profileId || connectionId,
          connectionName: activeConnection.name,
          environment: safety.environment,
          category: "sql",
          action: command || (danger.isWriteOrDdl ? "SQL 写入/DDL" : "SQL 查询"),
          summary: sqlText.trim().slice(0, 160),
          status: outcome,
        });
        void window.dbStudio.queryHistory.record({
          id: globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(36).slice(2)}`,
          connectionId: profileId || connectionId,
          connectionName: activeConnection.name,
          engine: activeConnection.engine,
          sql: sqlText,
          executedAt,
          durationMs: Math.max(0, Date.now() - startedAt),
          outcome,
          ...(rowCount === undefined ? {} : { rowCount }),
          ...(command ? { command } : {}),
        }).catch(() => undefined);
      }
    }
  }

  function runEditorQuery(exportResult = false) {
    const editor = sqlRef.current;
    const liveSql = editor ? editor.value : sql;
    if (liveSql !== sql) {
      patchActive({ sql: liveSql, dirty: true });
    }
    if (editor && editor.selectionStart !== editor.selectionEnd) {
      void runQuery(liveSql.slice(editor.selectionStart, editor.selectionEnd), activeQueryId, exportResult);
      return;
    }
    void runQuery(liveSql, activeQueryId, exportResult);
  }

  function cancelQuery(queryId = activeQueryId) {
    const operationId = queryTabs.find((tab) => tab.id === queryId)?.operationId;
    if (!operationId || cancellationRequests.current.has(operationId)) return;
    cancellationRequests.current.add(operationId);
    void window.dbStudio.database.cancelQuery(operationId).then((accepted) => {
      if (!accepted) cancellationRequests.current.delete(operationId);
    }).catch(() => cancellationRequests.current.delete(operationId));
  }

  function saveSpatialQueryLayer(name: string) {
    if (activeConnection?.engine !== "postgres") return;
    const query = sql.trim().replace(/;+\s*$/, "");
    if (!/^\s*(select|with)\b/i.test(query)) {
      message.warning("命名空间图层需要由单条 SELECT 查询生成。");
      return;
    }
    const viewName = quoteQualifiedTable("postgres", schema || "public", name);
    openQuery({
      title: `空间查询图层 · ${name}`,
      schema: schema || "public",
      sql: `CREATE VIEW ${viewName} AS\n${query};`,
    });
  }

  function refreshMetadata() {
    refreshConnectionsRef.current();
    if (!connectionId) return;
    if (profileId && canSwitchDatabase) refreshCatalog(profileId);
    setDatabaseSchemas({});
    setSchemaMetadata(undefined);
    setTableMetadata(undefined);
    setFunctionMetadata(undefined);
    setMetadataRevision((previous) => previous + 1);
  }

  function openNewDatabaseDraft(targetConnectionId: string) {
    const target = connections.find((item) => item.id === targetConnectionId);
    if (!target || !["postgres", "mysql", "mariadb", "sqlserver"].includes(target.engine)) return;
    let name = "";
    Modal.confirm({
      title: `新建数据库 · ${target.name}`,
      content: <Input aria-label="数据库名称" onChange={(event) => { name = event.target.value; }} />,
      okText: "生成 SQL 草稿",
      cancelText: "取消",
      onOk: () => {
        const databaseName = name.trim();
        if (!databaseName || databaseName.includes("\0")) {
          message.warning("请输入有效的数据库名称");
          throw new Error("数据库名称无效");
        }
        openQuery({
          connectionId: target.id,
          databaseScope: undefined,
          schema: "",
          title: `新建数据库 · ${databaseName}`,
          sql: `CREATE DATABASE ${quoteIdentifier(target.engine, databaseName)};`,
        });
      },
    });
  }

  const connectionQueryAction = useRef<(name: string) => void>(() => undefined);
  connectionQueryAction.current = (id) => {
    const selected = connections.find((item) => item.id === id);
    if (selected) openQuery({ connectionId: selected.id, databaseScope: undefined, schema: "" });
  };
  const connectionSqlFileAction = useRef<(id: string) => void>(() => undefined);
  connectionSqlFileAction.current = (id) => {
    const selected = connections.find((item) => item.id === id);
    if (!selected) return;
    void (async () => {
      const file = await window.dbStudio.files.openSql();
      if (!file) return;
      openQuery({
        connectionId: selected.id,
        databaseScope: undefined,
        schema: "",
        title: file.path.split(/[\\/]/).pop() ?? "SQL 文件",
        sql: file.content,
      });
    })().catch((cause) => message.error(String(cause)));
  };
  const connectionNewDatabaseAction = useRef<(id: string) => void>(() => undefined);
  connectionNewDatabaseAction.current = openNewDatabaseDraft;
  const connectionRefreshAction = useRef<(id: string) => void>(() => undefined);
  connectionRefreshAction.current = (id) => {
    refreshCatalog(id);
    if (id === profileId) refreshMetadata();
  };
  const flushConnectionDraftAction = useRef<(id: string) => void>(() => undefined);
  flushConnectionDraftAction.current = (id) => {
    const target = connections.find((item) => item.id === id);
    if (!target || (target.engine !== "mysql" && target.engine !== "mariadb")) return;
    const options = [
      { value: "TABLES", label: "刷新表缓存" },
      { value: "PRIVILEGES", label: "重新加载权限表" },
      { value: "LOGS", label: "重新打开日志文件" },
      { value: "HOSTS", label: "清理主机缓存" },
      { value: "STATUS", label: "重置服务状态统计" },
      { value: "USER_RESOURCES", label: "重置用户资源计数" },
    ];
    let statement = "TABLES";
    Modal.confirm({
      title: `刷新服务状态 · ${target.name}`,
      content: <>
        <p>选择要生成的 FLUSH 语句。将打开 SQL 草稿，不会自动执行；可用语法和权限取决于服务器版本及账号权限。</p>
        <Select
          aria-label="FLUSH 操作"
          defaultValue={statement}
          options={options}
          style={{ width: "100%" }}
          onChange={(value: string) => { statement = value; }}
        />
      </>,
      okText: "生成 SQL 草稿",
      cancelText: "取消",
      onOk: () => openQuery({
        connectionId: target.id,
        databaseScope: undefined,
        schema: "",
        title: `FLUSH ${statement} · ${target.name}`,
        sql: `FLUSH ${statement};`,
      }),
    });
  };
  useEffect(() => {
    window.dispatchEvent(new CustomEvent("db-studio:connection-engine-map", {
      detail: Object.fromEntries(connections.map(({ id, engine }) => [id, engine])),
    }));
  }, [connections]);
  useEffect(() => {
    const listener = (event: Event) => connectionQueryAction.current((event as CustomEvent<string>).detail);
    window.addEventListener("db-studio:connection-new-query", listener);
    return () => window.removeEventListener("db-studio:connection-new-query", listener);
  }, []);
  const tablePreviewAction = useRef<(detail: TablePreviewRequest) => void>(() => undefined);
  tablePreviewAction.current = (detail) => {
    const queryId = openQuery({
      connectionId: detail.connectionId,
      schema: detail.schema || "",
      title: detail.table || "查询前 100 条",
      sql: detail.sql,
    });
    const operationId = crypto.randomUUID();
    patchQuery(queryId, {
      busy: true,
      error: undefined,
      operationId,
      canCancel: QUERY_CANCELLABLE_ENGINES.has(detail.engine as DatabaseEngine),
    });
    void window.dbStudio.database.query(detail.connectionId, detail.sql, [], operationId, { preview: true }).then((data) => {
      patchQuery(queryId, { result: data, results: undefined, activeResultIndex: 0, executedSql: detail.sql, executedParameters: [], busy: false, operationId: undefined, canCancel: false });
      message.success(`已读取 ${detail.table} · ${data.rowCount} 行。`);
    }).catch((cause) => {
      patchQuery(queryId, {
        error: cause instanceof Error ? cause.message : String(cause),
        busy: false, operationId: undefined, canCancel: false,
      });
    });
  };
  useEffect(() => {
    const listener = (event: Event) => tablePreviewAction.current((event as CustomEvent<TablePreviewRequest>).detail);
    window.addEventListener("db-studio:table-preview", listener);
    const pendingKey = "__dbStudioPendingTablePreview" as const;
    const host = window as unknown as { [pendingKey]?: TablePreviewRequest };
    const pending = host[pendingKey];
    if (pending && Date.now() - pending.at < 10_000) {
      delete host[pendingKey];
      tablePreviewAction.current(pending);
    }
    return () => window.removeEventListener("db-studio:table-preview", listener);
  }, []);
  useEffect(() => {
    const listeners: Array<[string, (id: string) => void]> = [
      ["db-studio:connection-open-sql-file", (id) => connectionSqlFileAction.current(id)],
      ["db-studio:connection-new-database", (id) => connectionNewDatabaseAction.current(id)],
      ["db-studio:connection-refresh", (id) => connectionRefreshAction.current(id)],
      ["db-studio:connection-flush", (id) => flushConnectionDraftAction.current(id)],
    ];
    const handlers = listeners.map(([name, action]) => {
      const handler = (event: Event) => action((event as CustomEvent<string>).detail);
      window.addEventListener(name, handler);
      return [name, handler] as const;
    });
    return () => handlers.forEach(([name, handler]) => window.removeEventListener(name, handler));
  }, []);

  // Navicat-style object-browser context menu. Keys come from treeData:
  // obj:<connection>, obj:<connection>:<schema>, <connection>:<schema>.<table>.
  function getTreeNodeMenuItems(node: DataNode): MenuProps["items"] {
    const key = String(node.key ?? "");
    const refresh = { key: "refresh", label: "刷新", onClick: refreshMetadata };
    const connection = activeConnection;
    const openFileIn = (targetSchema: string) => ({
      key: "open-sql", label: "打开 SQL 文件…",
      onClick: () => {
        void window.dbStudio.files.openSql().then((file) => {
          if (file) openQuery({ schema: targetSchema, title: file.path.split(/[\\/]/).pop(), sql: file.content });
        }).catch((cause) => message.error(String(cause)));
      },
    });
    const openFile = openFileIn(schema);
    const copy = (label: string, value: string, itemKey = "copy-name") => ({
      key: itemKey, label,
      onClick: () => { void navigator.clipboard.writeText(value).catch((cause) => message.error(String(cause))); },
    });
    if (graphEngine) {
      const prefix = `${connectionId}:`;
      const dot = key.indexOf(".", prefix.length);
      const group = dot > prefix.length ? key.slice(prefix.length, dot) : "";
      const name = dot > prefix.length ? key.slice(dot + 1) : "";
      if (group === "Labels" && name) {
        const draft = buildLabelPreviewCypher(name);
        return [
          { key: "cypher", label: "新建 Cypher 查询", onClick: () => openQuery({ title: name, sql: draft }) },
          { key: "preview", label: "预览前 25 个节点", onClick: () => {
            const id = openQuery({ title: name, sql: draft });
            void runQuery(draft, id);
          } },
          copy("复制标签名", name), refresh,
        ];
      }
      if (group === "Relationship Types" && name) {
        const draft = buildRelationshipPreviewCypher(name);
        return [
          { key: "cypher", label: "新建 Cypher 关系查询", onClick: () => openQuery({ title: name, sql: draft }) },
          copy("复制关系类型", name), refresh,
        ];
      }
      if (name) return [copy("复制对象名", name), refresh];
      return [
        { key: "cypher", label: "新建 Cypher 查询", onClick: () => openQuery({ title: "Cypher 查询", sql: "MATCH (n) RETURN n LIMIT 25" }) },
        refresh,
      ];
    }
    if (collection) {
      const item = tables.find(t => key === connectionId + ":" + (t.schema || schema) + "." + t.name);
      if (!item) return [
        { key: "json", label: "新建 JSON 查询", onClick: newQuery }, refresh,
      ];
      const draft = collectionQuery(item.name);
      return [
        { key: "inspect", label: "集合字段与语义检索", onClick: () => { void inspect(item); } },
        { key: "json", label: "新建 JSON 查询", onClick: () => openQuery({ title: item.name, sql: draft }) },
        { key: "preview", label: "预览前 25 条", onClick: () => {
          const id = openQuery({ title: item.name, sql: draft });
          void runQuery(draft, id);
        } },
        copy("复制集合名", item.name), refresh,
      ];
    }
    const sqlDraft = (key: string, label: string, statement: string, danger = false) => ({
      key, label, danger,
      onClick: () => openQuery({ title: label, sql: statement }),
    });
    const namedDraft = (
      key: string, label: string, makeSql: (name: string) => string,
      description?: string, draftDatabase?: string, inputLabel = "对象名称",
    ) => ({
      key, label,
      onClick: () => {
        let name = "";
        Modal.confirm({
          title: label,
          content: <>
            {description && <p>{description}</p>}
            <Input aria-label={inputLabel} onChange={(event) => { name = event.target.value; }} />
          </>,
          okText: "生成 SQL 草稿",
          cancelText: "取消",
          onOk: async () => {
            if (!name.trim() || name.includes("\0")) {
              message.warning("请输入有效的对象名称");
              throw new Error("对象名称无效");
            }
            const sql = makeSql(name.trim());
            if (draftDatabase === undefined) {
              openQuery({ title: label, sql });
              return;
            }
            try {
              const { scope } = await resolveDatabase(draftDatabase);
              openQuery({ connectionId: profileId, databaseScope: scope, schema: "", title: label, sql });
            } catch (cause) {
              message.error(String(cause));
              throw cause;
            }
          },
        });
      },
    });
    const newDatabase = connection && ["postgres", "mysql", "mariadb", "sqlserver"].includes(connection.engine)
      ? [{ key: "new-db", label: "新建数据库…", onClick: () => openNewDatabaseDraft(profileId) }]
      : [];
    const backupMenu = (targetSchema?: string): NonNullable<MenuProps["items"]> => {
      if (!connection || !getEngineCapabilities(connection.engine).supportsBackupSql) return [];
      return [
        { key: "backup", label: "导出 SQL 备份…", onClick: () => setBackup({
          connectionId, name: `${activeConnection?.name ?? connection.name} · ${databaseLabel}`, schema: targetSchema, tab: "backup",
        }) },
        ...(!targetSchema ? [{ key: "restore", label: "从 SQL 备份恢复…", onClick: () => setBackup({
          connectionId, name: `${activeConnection?.name ?? connection.name} · ${databaseLabel}`, tab: "restore",
        }) }] : []),
      ];
    };
    const postgresExtensionsMenu = (database: string): NonNullable<MenuProps["items"]> =>
      connection?.engine === "postgres" ? [{
        key: "manage-extensions",
        label: "管理扩展",
        children: [
          {
            key: "list-extensions",
            label: "查看已安装扩展",
            onClick: () => {
              void resolveDatabase(database).then(({ scope }) => openQuery({
                connectionId: profileId,
                databaseScope: scope,
                schema: "",
                title: `PostgreSQL 扩展 · ${database}`,
                sql: "SELECT e.extname AS extension, e.extversion AS version, n.nspname AS schema FROM pg_catalog.pg_extension AS e JOIN pg_catalog.pg_namespace AS n ON n.oid = e.extnamespace ORDER BY e.extname;",
              })).catch((cause) => message.error(String(cause)));
            },
          },
          namedDraft("create-extension", "生成 CREATE EXTENSION 草稿", (name) =>
            `CREATE EXTENSION IF NOT EXISTS ${quoteIdentifier("postgres", name)};`,
          "扩展须已安装在服务器上，且当前账号具备创建权限。", database),
          namedDraft("drop-extension", "生成 DROP EXTENSION 草稿", (name) =>
            `DROP EXTENSION ${quoteIdentifier("postgres", name)} RESTRICT;`,
          "RESTRICT 会保留依赖该扩展的对象；草稿不会自动执行。", database),
        ],
      }] : [];
    const databaseMaintenanceMenu = (database: string): NonNullable<MenuProps["items"]> => {
      const engine = connection?.engine;
      const drafts = engine === "postgres" ? [
        { key: "vacuum-analyze", label: "VACUUM (ANALYZE)", sql: "VACUUM (ANALYZE);" },
        { key: "reindex-database", label: "REINDEX DATABASE", sql: `REINDEX DATABASE ${quoteIdentifier(engine, database)};` },
      ] : engine === "sqlserver" ? [
        { key: "check-database", label: "DBCC CHECKDB", sql: `DBCC CHECKDB (N'${database.replaceAll("'", "''")}') WITH NO_INFOMSGS;` },
      ] : engine === "sqlite" ? [
        { key: "vacuum-database", label: "VACUUM", sql: "VACUUM;" },
        { key: "optimize-database", label: "PRAGMA optimize", sql: "PRAGMA optimize;" },
      ] : [];
      if (!drafts.length) return [];
      return [{
        key: "maintain-database",
        label: "维护",
        children: drafts.map((draft) => ({
          key: draft.key,
          label: `生成 ${draft.label} 草稿`,
          onClick: () => {
            void resolveDatabase(database).then(({ scope }) => openQuery({
              connectionId: profileId,
              databaseScope: scope,
              schema: "",
              title: `${draft.label} · ${database}`,
              sql: draft.sql,
            })).catch((cause) => message.error(String(cause)));
          },
        })),
      }];
    };
    const openDesigner = (targetSchema: string, table?: string) => setDesigner({
        connectionId, schema: targetSchema, table,
        scopedConnection: databaseScope && connection
          ? { ...connection, id: connectionId, name: `${connection.name} · ${databaseLabel}` }
          : undefined,
    });
    const createTable = (targetSchema: string) => connection?.engine === "postgres" ? ({
      key: "new-table", label: "新建表",
      children: [
        { key: "new-normal-table", label: "普通表…", onClick: () => openDesigner(targetSchema) },
        namedDraft("new-foreign-table", "Foreign 表 SQL 草稿…", (name) =>
          `CREATE FOREIGN TABLE ${quoteQualifiedTable("postgres", targetSchema, name)} (\n  id bigint\n) SERVER ${quoteIdentifier("postgres", "foreign_server")};`,
        "请将示例字段和 foreign_server 替换为远程表结构和已配置的外部服务器。草稿不会自动执行。"),
        namedDraft("new-partitioned-table", "分区表 SQL 草稿…", (name) =>
          `CREATE TABLE ${quoteQualifiedTable("postgres", targetSchema, name)} (\n  id bigint NOT NULL\n) PARTITION BY RANGE (id);`,
        "请按业务需要调整分区键并添加分区定义。草稿不会自动执行。"),
      ],
    }) : ({
      key: "new-table", label: "新建表…",
      onClick: () => openDesigner(targetSchema),
    });
    const spatialCreateTableDraft = (targetSchema: string, targetDatabase?: string) => ({
      key: "new-spatial-table",
      label: "新建空间表…",
      onClick: () => {
        let tableName = "new_spatial_table";
        let geometryColumn = "geom";
        let geometryType: PostgisGeometryType = "POINT";
        let srid = "4326";
        let dimension = 2;
        let createIndex = true;
        Modal.confirm({
          title: `新建 PostGIS 空间表 · ${targetSchema}`,
          width: 520,
          className: "wb-surface",
          content: <div style={{ display: "grid", gridTemplateColumns: "104px minmax(0, 1fr)", gap: "10px 12px", alignItems: "center" }}>
            <span>表名</span><Input aria-label="空间表名称" value={tableName} onChange={(event) => { tableName = event.target.value; }} />
            <span>几何列</span><Input aria-label="几何列名称" value={geometryColumn} onChange={(event) => { geometryColumn = event.target.value; }} />
            <span>几何类型</span><Select aria-label="几何类型" value={geometryType} onChange={(value: PostgisGeometryType) => { geometryType = value; }} options={POSTGIS_GEOMETRY_TYPES.map((value) => ({ value, label: value }))} />
            <span>SRID</span><Input aria-label="空间 SRID" value={srid} inputMode="numeric" onChange={(event) => { srid = event.target.value; }} />
            <span>坐标维度</span><Select aria-label="坐标维度" value={dimension} onChange={(value: number) => { dimension = value; }} options={[2, 3, 4].map((value) => ({ value, label: `${value}D` }))} />
            <span>空间索引</span><Checkbox aria-label="创建空间索引" checked={createIndex} onChange={(event) => { createIndex = event.target.checked; }}>创建 GiST 索引</Checkbox>
          </div>,
          okText: "生成 SQL 草稿",
          cancelText: "取消",
          onOk: async () => {
            let sql: string;
            try {
              sql = buildPostgisSpatialTableSql({
                schema: targetSchema, table: tableName, geometryColumn, geometryType,
                srid: Number(srid), dimension, spatialIndex: createIndex,
              }).join("\n\n");
            } catch (cause) {
              message.warning(cause instanceof Error ? cause.message : String(cause));
              throw cause;
            }
            if (targetDatabase) {
              const { scope } = await resolveDatabase(targetDatabase);
              openQuery({ connectionId: profileId, databaseScope: scope, schema: targetSchema, title: `新建空间表 · ${tableName.trim()}`, sql });
            } else {
              openQuery({ schema: targetSchema, title: `新建空间表 · ${tableName.trim()}`, sql });
            }
          },
        });
      },
    });
    const spatialTableActions = (targetSchema: string, tableName: string): NonNullable<MenuProps["items"]> => {
      if (connection?.engine !== "postgres") return [];
      const openAddGeometryColumnDraft = () => {
        let geometryColumn = "geom";
        let geometryType: PostgisGeometryType = "POINT";
        let srid = "4326";
        let dimension = 2;
        let createIndex = true;
        Modal.confirm({
          title: `添加几何列 · ${tableName}`,
          width: 520,
          className: "wb-surface",
          content: <div style={{ display: "grid", gridTemplateColumns: "104px minmax(0, 1fr)", gap: "10px 12px", alignItems: "center" }}>
            <span>几何列</span><Input aria-label="新几何列名称" value={geometryColumn} onChange={(event) => { geometryColumn = event.target.value; }} />
            <span>几何类型</span><Select aria-label="新几何类型" value={geometryType} onChange={(value: PostgisGeometryType) => { geometryType = value; }} options={POSTGIS_GEOMETRY_TYPES.map((value) => ({ value, label: value }))} />
            <span>SRID</span><Input aria-label="新几何 SRID" value={srid} inputMode="numeric" onChange={(event) => { srid = event.target.value; }} />
            <span>坐标维度</span><Select aria-label="新几何坐标维度" value={dimension} onChange={(value: number) => { dimension = value; }} options={[2, 3, 4].map((value) => ({ value, label: `${value}D` }))} />
            <span>空间索引</span><Checkbox aria-label="同时创建空间索引" checked={createIndex} onChange={(event) => { createIndex = event.target.checked; }}>创建 GiST 索引</Checkbox>
          </div>,
          okText: "生成 SQL 草稿",
          cancelText: "取消",
          onOk: () => {
            try {
              const sql = buildPostgisAddGeometryColumnSql({
                schema: targetSchema, table: tableName, geometryColumn, geometryType,
                srid: Number(srid), dimension, spatialIndex: createIndex,
              }).join("\n\n");
              openQuery({ schema: targetSchema, title: `添加几何列 · ${tableName}`, sql });
            } catch (cause) {
              message.warning(cause instanceof Error ? cause.message : String(cause));
              throw cause;
            }
          },
        });
      };
      const openSpatialIndexDraft = async () => {
        try {
          const columns = await window.dbStudio.database.columns(connectionId, tableName, targetSchema);
          const geometryColumns = columns.filter((column) => /^(geometry|geography)$/i.test(column.dataType.trim()));
          if (!geometryColumns.length) {
            message.warning("此表没有可识别的 geometry/geography 列。");
            return;
          }
          let geometryColumn = geometryColumns[0].name;
          Modal.confirm({
            title: `创建空间索引 · ${tableName}`,
            className: "wb-surface",
            content: <Select aria-label="空间索引几何列" style={{ width: "100%" }} value={geometryColumn} onChange={(value) => { geometryColumn = value; }} options={geometryColumns.map((column) => ({ value: column.name, label: `${column.name} · ${column.dataType}` }))} />,
            okText: "生成 SQL 草稿",
            cancelText: "取消",
            onOk: () => openQuery({
              schema: targetSchema,
              title: `创建空间索引 · ${tableName}`,
              sql: buildPostgisSpatialIndexSql(targetSchema, tableName, geometryColumn),
            }),
          });
        } catch (cause) { message.error(String(cause)); }
      };
      return [{
        key: "spatial-structure",
        label: "空间结构",
        children: [
          { key: "spatial-processing", label: "空间处理器…", onClick: () => setSpatialProcessingSource({ connectionId, schema: targetSchema, table: tableName }) },
          { key: "add-geometry-column", label: "添加几何列…", onClick: openAddGeometryColumnDraft },
          { key: "create-spatial-index", label: "创建空间索引…", onClick: () => { void openSpatialIndexDraft(); } },
          {
            key: "add-table-constraint",
            label: "添加约束",
            children: [
              namedDraft("add-primary-key", "添加主键…", (column) => buildPostgisConstraintSql(targetSchema, tableName, column, "primary-key"), "生成 ALTER TABLE 草稿。", undefined, "字段名称"),
              namedDraft("add-unique-constraint", "添加唯一约束…", (column) => buildPostgisConstraintSql(targetSchema, tableName, column, "unique"), "生成 ALTER TABLE 草稿。", undefined, "字段名称"),
            ],
          },
        ],
      }];
    };
    const importNewTable = (targetSchema: string) => ({
      key: "import-new-table", label: "从文件导入为新表…",
      onClick: () => {
        let name = "imported_data";
        let delimiterSelection = loadSavedDelimiter();
        let encoding = "AUTO";
        Modal.confirm({
          title: `导入到 ${targetSchema}`,
          width: 460,
          content: (
            <div style={{ display: "flex", flexDirection: "column", gap: 12, marginTop: 8 }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <div style={{ fontSize: 12, fontWeight: 500, color: "#334155" }}>新表名称</div>
                <Input aria-label="新表名称" defaultValue={name} onChange={(event) => { name = event.target.value; }} />
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <div style={{ fontSize: 12, fontWeight: 500, color: "#334155" }}>源文件编码</div>
                <Select aria-label="源文件编码" style={{ width: "100%" }} value={encoding} onChange={(v) => { encoding = v; }} options={TABLE_IMPORT_ENCODING_OPTIONS.map((o) => ({ value: o.value, label: o.label }))} />
              </div>
              <UncontrolledDelimiterField
                initialValue={delimiterSelection}
                onChange={(next) => { delimiterSelection = next; }}
                hint="适用于 .csv / .tsv / .txt 文本文件；含 WKT 字段建议使用制表符 (Tab) 或竖线 (|)。JSON / Excel 自动忽略此项。"
              />
            </div>
          ),
          okText: "选择文件并导入",
          cancelText: "取消",
          onOk: async () => {
            if (!name.trim()) throw new Error("请输入新表名称");
            const delimiter = resolveDelimiter(delimiterSelection);
            savePreferredDelimiter(delimiter);
            try {
              const imported = await window.dbStudio.database.importTableToNewTable(
                connectionId,
                name.trim(),
                targetSchema,
                { delimiter, encoding },
              );
              if (imported) {
                message.success(`已导入 ${imported.insertedRows} 行到 ${imported.table}`);
                refreshMetadata();
              }
            } catch (cause) { message.error(String(cause)); }
          },
        });
      },
    });
    if (key === `obj:${profileId}`) return [
      { key: "new-query", label: "新建 SQL 查询", onClick: newQuery },
      ...newDatabase,
      ...(connection?.engine === "oceanbase" ? [
        sqlDraft("tenant-info", "查看租户元数据 SQL", "SELECT TENANT_ID AS id, TENANT_NAME AS name FROM oceanbase.DBA_OB_TENANTS ORDER BY TENANT_ID;"),
      ] : []),
      {
        key: "test", label: "测试连接",
        onClick: () => {
          void window.dbStudio.connections.test(profileId)
            .then((result) => message.success(`连接成功 · ${result.database}`))
            .catch(() => message.error("连接失败"));
        },
      },
      ...(connection && (connection.engine === "mysql" || connection.engine === "mariadb") ? [{
        key: "flush-connection",
        label: "刷新服务状态…",
        onClick: () => flushConnectionDraftAction.current(connection.id),
      }] : []),
      { type: "divider" },
      openFile,
      ...(canSwitchDatabase ? [{ key: "refresh-db-list", label: "刷新数据库列表", onClick: () => refreshCatalog(profileId) }] : []),
      refresh,
    ];
    const targetDatabase = databaseNames.find((name) => key === `db:${profileId}:${name}`);
    const schemaDraft = (database: string): NonNullable<MenuProps["items"]> => {
      const engine = connection?.engine;
      if (engine !== "postgres" && engine !== "sqlserver") return [];
      return [namedDraft("new-schema", "新建 Schema…", (name) => `CREATE SCHEMA ${quoteIdentifier(engine, name)};`,
        `目标数据库：${database}`, database)];
    };
    const editSchemaOwnerDraft = (targetSchema: string): NonNullable<MenuProps["items"]> => {
      const engine = connection?.engine;
      if (engine === "postgres") return [namedDraft(
        "edit-schema-owner", "修改 Schema 所有者…",
        (owner) => `ALTER SCHEMA ${quoteIdentifier(engine, targetSchema)} OWNER TO ${quoteIdentifier(engine, owner)};`,
        "输入数据库角色名称；此操作会生成 SQL 草稿，不会自动执行。", undefined, "Schema 所有者",
      )];
      if (engine === "sqlserver") return [namedDraft(
        "edit-schema-owner", "修改 Schema 所有者…",
        (owner) => `ALTER AUTHORIZATION ON SCHEMA::${quoteIdentifier(engine, targetSchema)} TO ${quoteIdentifier(engine, owner)};`,
        "输入数据库主体名称；此操作会生成 SQL 草稿，不会自动执行。", undefined, "Schema 所有者",
      )];
      return [];
    };
    const catalogRefresh = canSwitchDatabase
      ? [{ key: "refresh-db-list", label: "刷新数据库列表", onClick: () => refreshCatalog(profileId) }]
      : [];
    const renameDatabaseDraft = (database: string): NonNullable<MenuProps["items"]> => {
      const engine = connection?.engine;
      if (engine !== "postgres" && engine !== "sqlserver") return [];
      if (engine === "sqlserver" && ["master", "model", "msdb", "tempdb"].includes(database.toLowerCase())) return [];
      if (engine === "postgres" && ["template0", "template1"].includes(database)) return [];
      const maintenanceDatabase = engine === "sqlserver"
        ? databaseNames.find((name) => name.toLowerCase() === "master")
        : [defaultDatabase, "postgres", ...databaseNames].find((name) =>
          name !== database && databaseNames.includes(name) && !["template0", "template1"].includes(name));
      if (!maintenanceDatabase) return [];
      const operator = engine === "postgres" ? "RENAME TO" : "MODIFY NAME =";
      const note = database === defaultDatabase ? "执行成功后，请更新连接配置中的默认数据库名。" : "";
      return [namedDraft("rename-database", "重命名数据库…", (name) =>
        `ALTER DATABASE ${quoteIdentifier(engine, database)} ${operator} ${quoteIdentifier(engine, name)};`,
        `目标数据库：${database}。草稿将在 ${maintenanceDatabase} 中打开。${note}`, maintenanceDatabase)];
    };
    const editDatabaseOwnerDraft = (database: string): NonNullable<MenuProps["items"]> => {
      const engine = connection?.engine;
      if (engine !== "postgres" && engine !== "sqlserver") return [];
      const maintenanceDatabase = engine === "sqlserver"
        ? databaseNames.find((name) => name.toLowerCase() === "master" && name !== database)
        : [defaultDatabase, "postgres", ...databaseNames].find((name) =>
          name !== database && databaseNames.includes(name) && !["template0", "template1"].includes(name))
          ?? (databaseNames.includes(database) && !["template0", "template1"].includes(database) ? database : undefined);
      if (!maintenanceDatabase) return [];
      const sql = engine === "postgres"
        ? (owner: string) => `ALTER DATABASE ${quoteIdentifier(engine, database)} OWNER TO ${quoteIdentifier(engine, owner)};`
        : (owner: string) => `ALTER AUTHORIZATION ON DATABASE::${quoteIdentifier(engine, database)} TO ${quoteIdentifier(engine, owner)};`;
      return [namedDraft("edit-database-owner", "修改数据库所有者…", sql,
        `目标数据库：${database}。草稿将在 ${maintenanceDatabase} 中打开。`, maintenanceDatabase, "数据库所有者")];
    };
    const dropDatabaseDraft = (database: string): NonNullable<MenuProps["items"]> => {
      const engine = connection?.engine;
      if (!engine || !["postgres", "mysql", "mariadb", "sqlserver"].includes(engine)) return [];
      const protectedNames = engine === "postgres"
        ? ["template0", "template1"]
        : engine === "sqlserver"
          ? ["master", "model", "msdb", "tempdb"]
          : ["information_schema", "mysql", "performance_schema", "sys"];
      if (protectedNames.includes(database.toLowerCase())) return [];
      const maintenanceDatabase = engine === "sqlserver"
        ? databaseNames.find((name) => name.toLowerCase() === "master" && name !== database)
        : [defaultDatabase, "postgres", ...databaseNames].find((name) =>
          name !== database && databaseNames.includes(name) && !protectedNames.includes(name.toLowerCase()));
      if (!maintenanceDatabase) return [];
      return [{
        key: "drop-database-draft",
        label: "生成删除数据库草稿",
        danger: true,
        onClick: () => Modal.confirm({
          title: `生成删除数据库草稿？`,
          content: `将在「${maintenanceDatabase}」上下文中打开 DROP DATABASE SQL 草稿，不会自动执行。`,
          okText: "生成 SQL 草稿",
          cancelText: "取消",
          onOk: async () => {
            try {
              const { scope } = await resolveDatabase(maintenanceDatabase);
              openQuery({
                connectionId: profileId,
                databaseScope: scope,
                schema: "",
                title: `删除数据库 · ${database}`,
                sql: `DROP DATABASE ${quoteIdentifier(engine, database)};`,
              });
            } catch (cause) {
              message.error(String(cause));
              throw cause;
            }
          },
        }),
      }];
    };
    if (targetDatabase && key !== databaseKey) return [
      { key: "open-db", label: "打开数据库", disabled: busy, onClick: () => { void openDatabase(targetDatabase, false); } },
      { key: "new-query", label: "在此数据库新建查询", onClick: () => { void openDatabase(targetDatabase, true); } },
      ...(connection?.engine === "postgres" ? [spatialCreateTableDraft("public", targetDatabase)] : []),
      ...postgresExtensionsMenu(targetDatabase),
      ...databaseMaintenanceMenu(targetDatabase),
      ...schemaDraft(targetDatabase),
      ...editDatabaseOwnerDraft(targetDatabase),
      ...renameDatabaseDraft(targetDatabase),
      ...dropDatabaseDraft(targetDatabase),
      {
        key: "open-sql", label: "在此数据库打开 SQL 文件…",
        onClick: () => {
          void (async () => {
            const file = await window.dbStudio.files.openSql();
            if (!file) return;
            const { scope } = await resolveDatabase(targetDatabase);
            openQuery({ connectionId: profileId, databaseScope: scope, schema: "", title: file.path.split(/[\\/]/).pop(), sql: file.content });
          })().catch((cause) => message.error(String(cause)));
        },
      },
      ...(connection && getEngineCapabilities(connection.engine).supportsBackupSql ? ["backup", "restore"] as const : []).map((tab) => ({
        key: tab, label: tab === "backup" ? "导出 SQL 备份…" : "从 SQL 备份恢复…",
        onClick: () => {
          void resolveDatabase(targetDatabase).then(({ id }) => setBackup({
            connectionId: id, name: `${connection?.name ?? ""} · ${targetDatabase}`, tab,
          })).catch((cause) => message.error(String(cause)));
        },
      })),
      copy("复制数据库名称", targetDatabase),
      ...catalogRefresh,
    ];
    if (key === databaseKey) return [
      { key: "new-query", label: "新建 SQL 查询", onClick: newQuery },
      ...newDatabase,
      ...(connection?.engine === "postgres" ? [spatialCreateTableDraft(schema || "public")] : []),
      ...postgresExtensionsMenu(databaseLabel),
      ...databaseMaintenanceMenu(databaseLabel),
      ...schemaDraft(databaseLabel),
      ...editDatabaseOwnerDraft(databaseLabel),
      ...renameDatabaseDraft(databaseLabel),
      ...dropDatabaseDraft(databaseLabel),
      ...(databaseScope ? [{
        key: "return-default-db", label: "返回默认数据库", disabled: busy,
        onClick: () => { void openDatabase(defaultDatabase, false); },
      }] : []),
      openFile,
      ...backupMenu(),
      copy("复制数据库名称", databaseLabel),
      { type: "divider" },
      ...catalogRefresh,
      refresh,
    ];
    const functionObject = functions.find((fn) => functionNodeKey(connectionId, fn) === key);
    if (functionObject && connection) {
      const qualifiedName = [
        quoteIdentifier(connection.engine, functionObject.schema),
        ...(functionObject.packageName ? [quoteIdentifier(connection.engine, functionObject.packageName)] : []),
        quoteIdentifier(connection.engine, functionObject.name),
      ].join(".");
      return [
        copy("复制函数名", qualifiedName, "copy-function-name"),
        { key: "insert-function-name", label: "插入函数名到 SQL", onClick: () => insertSql(qualifiedName) },
        refresh,
      ];
    }
    const targetSchema = key.startsWith(schemaPrefix) ? key.slice(schemaPrefix.length) : "";
    const groupSchema = key.endsWith(":tables") ? targetSchema.slice(0, -":tables".length) : "";
    if (connection?.engine === "tdengine" && schemas.includes(targetSchema)) return [
      { key: "open-schema", label: "浏览时序库", onClick: () => patchActive({ schema: targetSchema, inspected: undefined, columns: [] }) },
      { key: "new-query", label: "新建 SQL 查询", onClick: () => openQuery({ schema: targetSchema }) },
      refresh,
    ];
    if (groupSchema && schemas.includes(groupSchema) && !schemas.includes(targetSchema)) {
      return [createTable(groupSchema), ...(connection?.engine === "postgres" ? [spatialCreateTableDraft(groupSchema)] : []), importNewTable(groupSchema), { type: "divider" }, refresh];
    }
    if (targetSchema && (schemas.includes(targetSchema) || targetSchema === schema)) return [
      { key: "open-schema", label: "浏览 Schema", onClick: () => patchActive({ schema: targetSchema, inspected: undefined, columns: [] }) },
      { key: "new-query", label: "新建 SQL 查询", onClick: () => openQuery({ schema: targetSchema }) },
      openFileIn(targetSchema),
      { key: "find-in-schema", label: "在此 Schema 搜索对象…", onClick: () => openObjectSearch(targetSchema) },
      ...schemaDraft(databaseLabel),
      ...editSchemaOwnerDraft(targetSchema),
      createTable(targetSchema),
      ...(connection?.engine === "postgres" ? [spatialCreateTableDraft(targetSchema)] : []),
      importNewTable(targetSchema),
      ...backupMenu(targetSchema),
      ...(connection?.engine === "postgres" && targetSchema !== "information_schema" && !targetSchema.startsWith("pg_") ? [
        namedDraft("rename-schema", "重命名 Schema…", (name) =>
          `ALTER SCHEMA ${quoteIdentifier("postgres", targetSchema)} RENAME TO ${quoteIdentifier("postgres", name)};`),
        sqlDraft("drop-schema", "生成删除空 Schema 草稿", `DROP SCHEMA ${quoteIdentifier("postgres", targetSchema)} RESTRICT;`, true),
      ] : []),
      ...(connection?.engine === "sqlserver" && !["dbo", "guest", "sys", "information_schema"].includes(targetSchema.toLowerCase()) ? [
        sqlDraft("drop-schema", "生成删除空 Schema 草稿", `DROP SCHEMA ${quoteIdentifier("sqlserver", targetSchema)};`, true),
      ] : []),
      copy("复制 Schema 名称", targetSchema),
      refresh,
    ];
    const fieldMarker = key.lastIndexOf(":fields:");
    const tableKey = fieldMarker >= 0 ? key.slice(0, fieldMarker) : key;
    const table = tables.find((item) => tableKey === `${connectionId}:${item.schema || schema}.${item.name}`);
    if (table && connection && fieldMarker >= 0) {
      const tableSchema = table.schema || schema;
      const fieldName = typeof node.title === "string" ? node.title : "";
      if (!fieldName) return [refresh];
      if (table.type === "table" && getEngineCapabilities(connection.engine).supportsDdlDesigner && connection.engine !== "mongodb") {
        const engine = connection.engine;
        return [
          {
            key: "design-field-table",
            label: "在表设计器中打开",
            onClick: () => openDesigner(tableSchema, table.name),
          },
          copy("复制字段名", fieldName, "copy-field-name"),
          namedDraft(
          "rename-column",
          "重命名字段…",
          (newName) => buildRenameColumnSql(engine, tableSchema, table.name, fieldName, newName),
          "生成 ALTER TABLE 草稿；确认新字段名后可在 SQL 编辑器中检查并执行。",
          undefined,
          "新字段名",
          ),
          { type: "divider" },
          refresh,
        ];
      }
      return [copy("复制字段名", fieldName, "copy-field-name"), { type: "divider" }, refresh];
    }
    if (table && connection) {
      const engine = connection.engine;
      const tableSchema = table.schema || schema;
      const qualified = quoteQualifiedTable(connection.engine, tableSchema, table.name);
      if (engine === "tdengine") {
        const preview = (sqlText: string) => {
          const id = openQuery({ title: table.name, sql: sqlText, schema: tableSchema });
          void runQuery(sqlText, id);
        };
        return [
          { key: "preview", label: "查询前 100 条", onClick: () => preview(buildTablePreviewSql(engine, tableSchema, table.name)) },
          {
            key: "time-range", label: "按时间范围查询",
            children: [15, 60, 1440].map((minutes) => ({
              key: "range-" + minutes,
              label: minutes < 60 ? "最近 15 分钟" : "最近 " + minutes / 60 + " 小时",
              onClick: () => {
                try {
                  const end = new Date();
                  const start = new Date(end.getTime() - minutes * 60_000);
                  preview(buildTimeRangeSql(engine, tableSchema, table.name, "_rowts", start, end));
                } catch (cause) { message.error(String(cause)); }
              },
            })),
          },
          { key: "fields", label: "查看字段", onClick: () => { void inspect(table); } },
          copy("复制限定表名", qualified),
          refresh,
        ];
      }
      const dumpTableStructure = async () => {
        try {
          const [columns, indexes, foreignKeys] = await Promise.all([
            window.dbStudio.database.columns(connectionId, table.name, tableSchema),
            window.dbStudio.database.indexes(connectionId, table.name, tableSchema),
            window.dbStudio.database.foreignKeys(connectionId, table.name, tableSchema),
          ]);
          const statements = await window.dbStudio.designer.preview(connectionId, tableSchema, "create", {
            name: table.name,
            columns: columns.map(({ name, dataType, nullable, defaultValue, primaryKey }) => ({
              name, dataType, nullable, defaultValue, primaryKey,
            })),
            indexes: indexes.filter((index) => !index.primaryKey && index.columns.length > 0)
              .map(({ name, columns: indexColumns, unique }) => ({
                name, columns: indexColumns, unique,
              })),
            foreignKeys: foreignKeys.map(({ name, columns: foreignKeyColumns, referencedSchema, referencedTable, referencedColumns }) => ({
              name, columns: foreignKeyColumns, referencedSchema, referencedTable, referencedColumns,
            })),
          });
          const ddl = engine === "greenplum"
            ? statements.map((statement) => greenplumCreateStatement(statement, table.distribution))
            : statements;
          const path = await window.dbStudio.files.saveSql(table.name + ".sql", ddl.join("\n\n"));
          if (path) message.success(`表结构 SQL 已保存：${path}`);
        } catch (cause) {
          message.error(String(cause));
        }
      };
      return [
        {
          key: "preview", label: "查询前 100 条",
          onClick: () => {
            recordRecentObject({
              connectionId: connection.id,
              connectionName: connection.name,
              schema: tableSchema,
              name: table.name,
              objectType: table.type === "view" ? "view" : "table",
            });
            const sqlText = buildTablePreviewSql(connection.engine, tableSchema, table.name);
            const queryId = openQuery({ title: table.name, sql: sqlText, schema: tableSchema });
            void runQuery(sqlText, queryId);
          },
        },
        { key: "fields", label: "查看字段", onClick: () => { void inspect(table); } },
        ...(table.type === "table" && engine !== "mongodb" ? [{
          key: "dump-table-structure",
          label: "转储 SQL 文件",
          children: [{
            key: "dump-table-ddl",
            label: "表结构 SQL…",
            title: "包含字段、默认值、主键、可识别索引和外键。",
            onClick: () => { void dumpTableStructure(); },
          }],
        }] : []),
        ...(table.type === "table" ? [{
          key: "open-table", label: "打开表",
          onClick: () => setEditingTable({ connectionId, engine: connection.engine, table }),
        }, {
          key: "design-table", label: "设计表…",
          onClick: () => openDesigner(tableSchema, table.name),
        }] : []),
        ...(table.type === "table" ? spatialTableActions(tableSchema, table.name) : []),
        { key: "select-sql", label: "在新窗口生成 SELECT", onClick: () => openQuery({
          title: table.name, sql: buildTablePreviewSql(connection.engine, tableSchema, table.name),
        }) },
        ...(table.type === "table" ? [
          {
            key: "import", label: "导入数据…",
            onClick: () => {
              let delimiterSelection = loadSavedDelimiter();
              let encoding = "AUTO";
              Modal.confirm({
                title: `向 ${tableSchema}.${table.name} 追加数据`,
                width: 460,
                content: (
                  <div style={{ display: "flex", flexDirection: "column", gap: 12, marginTop: 8 }}>
                    <div style={{ fontSize: 12, color: "#475569" }}>文件列名须与目标表匹配，导入会追加记录。支持 CSV / TSV / TXT / JSON / XLSX。</div>
                    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                      <div style={{ fontSize: 12, fontWeight: 500, color: "#334155" }}>源文件编码</div>
                      <Select aria-label="源文件编码" style={{ width: "100%" }} value={encoding} onChange={(v) => { encoding = v; }} options={TABLE_IMPORT_ENCODING_OPTIONS.map((o) => ({ value: o.value, label: o.label }))} />
                    </div>
                    <UncontrolledDelimiterField
                      initialValue={delimiterSelection}
                      onChange={(next) => { delimiterSelection = next; }}
                      hint="适用于 .csv / .tsv / .txt 文本文件；含 WKT 字段建议使用制表符 (Tab) 或竖线 (|)。"
                    />
                  </div>
                ),
                okText: "选择文件并导入",
                cancelText: "取消",
                onOk: async () => {
                  const delimiter = resolveDelimiter(delimiterSelection);
                  savePreferredDelimiter(delimiter);
                  try {
                    const imported = await window.dbStudio.database.importTable(
                      connectionId,
                      table.name,
                      tableSchema,
                      { delimiter, encoding },
                    );
                    if (imported) message.success(`已追加 ${imported.insertedRows} 行`);
                  } catch (cause) { message.error(String(cause)); }
                },
              });
            },
          },
          {
            key: "transfer", label: "传输数据到其他表…",
            onClick: () => setTransferSource({ connectionId, name: connection.name, table: { ...table, schema: tableSchema } }),
          },
          ...(engine !== "mongodb" && engine !== "sqlite" ? [namedDraft(
            "table-privileges", "设置表权限…",
            (role) => buildTableGrantSql(engine, tableSchema, table.name, role),
            "按常用数据读写权限生成 GRANT 草稿，可在 SQL 编辑器中继续修改；不会自动执行。", undefined, "数据库角色或用户",
          )] : []),
        ] : []),
        {
          key: "export", label: "导出表…",
          onClick: () => {
            let delimiterSelection = loadSavedDelimiter();
            Modal.confirm({
              title: `导出 ${tableSchema}.${table.name}`,
              width: 460,
              content: (
                <div style={{ display: "flex", flexDirection: "column", gap: 12, marginTop: 8 }}>
                  <div style={{ fontSize: 12, color: "#475569" }}>可在保存对话框中选择 .csv / .tsv / .txt / .json / .xlsx 格式。</div>
                  <UncontrolledDelimiterField
                    initialValue={delimiterSelection}
                    onChange={(next) => { delimiterSelection = next; }}
                    hint="适用于文本导出；表含 WKT 坐标逗号时推荐选择制表符 (Tab) 或竖线 (|)。"
                  />
                </div>
              ),
              okText: "选择路径并导出",
              cancelText: "取消",
              onOk: async () => {
                const delimiter = resolveDelimiter(delimiterSelection);
                savePreferredDelimiter(delimiter);
                try {
                  const exported = await window.dbStudio.database.exportTable(
                    connectionId,
                    table.name,
                    tableSchema,
                    { delimiter },
                  );
                  if (exported) message.success(`已导出 ${exported.rowCount} 行`);
                } catch (cause) { message.error(String(cause)); }
              },
            });
          },
        },
        {
          key: "copy", label: "复制",
          children: [
            copy(table.type === "view" ? "复制限定视图名" : "复制限定表名", qualified, "copy-qualified-name"),
            copy(table.type === "view" ? "复制视图名" : "复制表名", table.name, "copy-object-name"),
          ],
        },
        ...(table.type === "view" && engine !== "mongodb" ? [
          {
            key: "view-definition", label: "查看视图定义…",
            onClick: () => {
              const viewQuery = buildViewDefinitionQuery(engine, tableSchema, table.name);
              if (!viewQuery) {
                message.warning("当前数据库引擎暂不支持查看视图定义。");
                return;
              }
              const { sql, parameters } = viewQuery;
              void window.dbStudio.database.query(connectionId, sql, parameters, undefined, { preview: true }).then((output) => {
                const definition = output.rows[0]?.definition;
                if (typeof definition !== "string" || !definition.trim()) {
                  message.warning("无法读取视图定义，请检查视图是否存在及当前账号的权限。");
                  return;
                }
                Modal.info({
                  title: `视图定义 · ${qualified}`,
                  width: 760,
                  className: "wb-surface",
                  content: <Input.TextArea aria-label="视图 SQL 定义" value={definition} readOnly rows={14} />,
                  okText: "关闭",
                });
              }).catch((cause) => message.error(String(cause)));
            },
          },
          sqlDraft("drop-view", "生成 DROP VIEW 草稿", `DROP VIEW ${qualified};`, true),
        ] : []),
        ...(table.type === "table" && engine !== "mongodb" && getEngineCapabilities(engine).supportsDdlDesigner ? [
          namedDraft("rename-table", "重命名表…", (name) =>
            buildRenameTableSql(engine, tableSchema, table.name, name)),
        ] : []),
        ...(table.type === "table" && engine !== "mongodb" && getEngineCapabilities(engine).supportsDdlDesigner ? [{
          key: "duplicate-table", label: "复制表",
          children: [
            namedDraft("duplicate-with-data", "结构与数据…", (name) =>
              buildDuplicateTableSql(engine, tableSchema, table.name, name),
            "生成可编辑 SQL 草稿。数据库方言决定索引、约束、触发器等结构是否一并复制。"),
            namedDraft("duplicate-structure-only", "仅结构…", (name) => {
              const target = quoteQualifiedTable(engine, tableSchema, name);
              if (engine === "postgres" || engine === "kingbase" || engine === "opengauss" || engine === "greenplum") return `CREATE TABLE ${target} (LIKE ${qualified} INCLUDING ALL);`;
              if (engine === "mysql" || engine === "mariadb" || engine === "tidb" || engine === "oceanbase") return `CREATE TABLE ${target} LIKE ${qualified};`;
              if (engine === "sqlserver") return `SELECT * INTO ${target} FROM ${qualified} WHERE 1 = 0;`;
              return `CREATE TABLE ${target} AS SELECT * FROM ${qualified} WHERE 1 = 0;`;
            }, "生成空表结构草稿。SQL Server、SQLite 和 Oracle 的复制语法不包含索引、约束和触发器。"),
          ],
        }] : []),
        ...(table.type === "table" && engine !== "mongodb" && getEngineCapabilities(engine).supportsSql && buildTableMaintenanceDrafts(engine, tableSchema, table.name).length > 0 ? [
          {
            key: "maintain", label: "维护",
            children: [
              ...buildTableMaintenanceDrafts(engine, tableSchema, table.name).map((draft) => ({
                key: `maintain-${draft.key}`,
                label: `生成 ${draft.label} 草稿`,
                onClick: () => openQuery({ title: `${draft.label} · ${table.name}`, sql: draft.sql, schema: tableSchema }),
              })),
            ],
          },
        ] : []),
        ...(table.type === "table" && (getEngineCapabilities(engine).supportsDdlDesigner || getEngineCapabilities(engine).supportsRowEdit) ? [{
          key: "table-ddl", label: "删除与清空草稿",
          children: [
            sqlDraft("drop-table", "生成 DROP TABLE 草稿", `DROP TABLE ${qualified};`, true),
            ...(connection.engine === "sqlite" ? [
              sqlDraft("delete-all", "生成 DELETE 全表草稿", `DELETE FROM ${qualified};`, true),
            ] : [
              sqlDraft("truncate-table", "生成 TRUNCATE TABLE 草稿", `TRUNCATE TABLE ${qualified};`, true),
            ]),
          ],
        }] : []),
        { type: "divider" },
        refresh,
      ];
    }
    return [refresh];
  }

  function insertSql(text: string) {
    const queryId = activeQueryId;
    setQueryTabs((tabs) => tabs.map((tab) =>
      tab.id === queryId ? { ...tab, sql: `${tab.sql.trimEnd()}\n${text}\n` } : tab));
    sqlRef.current?.focus();
  }

  function formatEditorSql() {
    const editor = sqlRef.current;
    const liveSql = editor ? editor.value : sql;
    if (!liveSql.trim()) return;
    if (collection) {
      try { patchActive({ sql: JSON.stringify(JSON.parse(liveSql), null, 2), dirty: true }); }
      catch { message.error("请输入有效的 JSON 对象"); }
      return;
    }
    const start = editor?.selectionStart ?? 0;
    const end = editor?.selectionEnd ?? 0;
    if (editor && end > start) {
      const selected = liveSql.slice(start, end);
      const formatted = formatSqlDocument(selected, activeConnection?.engine);
      const next = `${liveSql.slice(0, start)}${formatted}${liveSql.slice(end)}`;
      patchActive({ sql: next, dirty: true });
      window.requestAnimationFrame(() => {
        editor.focus();
        editor.selectionStart = start;
        editor.selectionEnd = start + formatted.length;
      });
    } else {
      patchActive({ sql: formatSqlDocument(liveSql, activeConnection?.engine), dirty: true });
    }
  }

  function restoreQuerySource(source: { sql: string; connectionId?: string }) {
    const savedConnection = source.connectionId
      ? connections.find((item) => item.id === source.connectionId)
      : undefined;
    setQueryTabs((tabs) => tabs.map((tab) => tab.id === activeQueryId
      ? {
        ...tab,
        sql: source.sql,
        ...(savedConnection ? {
          connectionId: savedConnection.id,
          databaseScope: undefined,
          schema: "",
          inspected: undefined,
          columns: [],
          result: undefined,
          error: undefined,
        } : {}),
      }
      : tab));
    if (source.connectionId && !savedConnection) {
      message.info("原连接已不存在；SQL 已载入，请选择其他数据库连接后再执行。");
    }
  }

  // Copy selected cells to clipboard (Navicat-style formats)
  const handleCopy = useCallback(async (format: 'plain' | 'csv' | 'csv-headers' | 'json' | 'insert' | 'in-clause') => {
    if (!result || selectedCells.size === 0) return;

    try {
      const data = getSelectedData(result.rows, result.columns);
      if (data.length === 0) return;

      const stats = calculateSelectionStats(data);
      if (isSelectionTooLarge(stats)) {
        message.warning(`选择内容过大（${stats.cellCount} 个单元格），请缩小选择范围`);
        return;
      }

      const selectedCols = getSelectedColumnIndices().map((i) => result.columns[i] ?? '');
      let text = '';
      let note: string | undefined;
      switch (format) {
        case 'plain':       text = formatSelectionAsPlainText(data); break;
        case 'csv':         text = formatSelectionAsCsv(data, false); break;
        case 'csv-headers': text = formatSelectionAsCsv(data, true, selectedCols); break;
        case 'json':        text = formatSelectionAsJson(data, selectedCols); break;
        case 'insert':      text = formatSelectionAsInsert(data, selectedCols, 'table'); break;
        case 'in-clause': {
          const flatValues = data.flat();
          const inRes = formatValuesAsInClause(flatValues, {
            columnName: selectedCols.length === 1 ? selectedCols[0] : undefined,
          });
          text = inRes.sql;
          note = inRes.note;
          break;
        }
      }

      await copyTextWithFallback(text);
      message.success(note ? `已复制 IN 条件（${note}）` : `已复制 ${stats.rowCount} 行 × ${stats.colCount} 列`);
    } catch (cause) {
      message.error(`复制失败：${sanitizeErrorForCopy(cause instanceof Error ? cause.message : String(cause))}`);
    }
  }, [result, selectedCells, getSelectedData, getSelectedColumnIndices]);

  const handleCopyWithHeaders = useCallback(async () => {
    if (!result || selectedCells.size === 0) return;
    try {
      const data = getSelectedData(result.rows, result.columns);
      if (data.length === 0) return;
      const stats = calculateSelectionStats(data);
      if (isSelectionTooLarge(stats)) {
        message.warning(`选择内容过大（${stats.cellCount} 个单元格），请缩小选择范围`);
        return;
      }
      const selectedCols = getSelectedColumnIndices().map((i) => result.columns[i] ?? '');
      const text = formatSelectionWithHeaders(data, selectedCols);
      await copyTextWithFallback(text);
      message.success(`已复制表头和数据（${stats.rowCount} 行 × ${stats.colCount} 列）`);
    } catch (cause) {
      message.error(`复制失败：${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }, [result, selectedCells, getSelectedData, getSelectedColumnIndices]);

  const handleCopyHeadersOnly = useCallback(async () => {
    if (!result) return;
    try {
      const indices = getSelectedColumnIndices();
      const cols = indices.length > 0
        ? indices.map((i) => result.columns[i] ?? '')
        : result.columns;
      if (cols.length === 0) return;
      await copyTextWithFallback(cols.join('\t'));
      message.success(`已复制 ${cols.length} 个列名`);
    } catch (cause) {
      message.error(`复制失败：${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }, [result, getSelectedColumnIndices]);

  const handleCopyCell = useCallback(async () => {
    if (!result || !contextMenuCell || contextMenuCell.row < 0) return;
    try {
      const colName = result.columns[contextMenuCell.col];
      const row = result.rows[contextMenuCell.row];
      if (!colName || !row) return;
      const text = formatSelectionAsPlainText([[row[colName]]]);
      await copyTextWithFallback(text);
      message.success('已复制当前单元格');
    } catch (cause) {
      message.error(`复制失败：${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }, [result, contextMenuCell]);

  const handleCopyRow = useCallback(async () => {
    if (!result || !contextMenuCell || contextMenuCell.row < 0) return;
    try {
      const row = result.rows[contextMenuCell.row];
      if (!row) return;
      const text = formatSelectionAsPlainText([result.columns.map((col) => row[col])]);
      await copyTextWithFallback(text);
      message.success('已复制整行');
    } catch (cause) {
      message.error(`复制失败：${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }, [result, contextMenuCell]);

  const handleCopyColumn = useCallback(async (withHeader: boolean) => {
    if (!result || !contextMenuCell) return;
    try {
      const colName = result.columns[contextMenuCell.col];
      if (!colName) return;
      const data = result.rows.map((row) => [row[colName]]);
      const text = withHeader
        ? formatSelectionWithHeaders(data, [colName])
        : formatSelectionAsPlainText(data);
      await copyTextWithFallback(text);
      message.success(`已复制 "${colName}" 列${withHeader ? '（含表头）' : ''} (${data.length} 行)`);
    } catch (cause) {
      message.error(`复制失败：${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }, [result, contextMenuCell]);

  const handleCopyColumnName = useCallback(async () => {
    if (!result || !contextMenuCell) return;
    try {
      const colName = result.columns[contextMenuCell.col];
      if (!colName) return;
      await copyTextWithFallback(colName);
      message.success(`已复制列名 "${colName}"`);
    } catch (cause) {
      message.error(`复制失败：${cause instanceof Error ? cause.message : String(cause)}`);
    }
  }, [result, contextMenuCell]);

  // Keyboard shortcuts for result selection: Ctrl+C, Ctrl+Shift+C, Ctrl+A.
  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (!(e.ctrlKey || e.metaKey)) return;
      const active = document.activeElement;
      if (active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement || (active as HTMLElement | null)?.isContentEditable) return;
      const key = e.key.toLowerCase();
      if (key === 'c' && selectedCells.size > 0) {
        e.preventDefault();
        if (e.shiftKey) void handleCopyWithHeaders();
        else void handleCopy('plain');
      } else if (key === 'a' && result && result.rows.length > 0) {
        e.preventDefault();
        selectAll();
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [selectedCells, result, handleCopy, handleCopyWithHeaders, selectAll]);

  const columnsDefs = useMemo(() => {
    const metadata = result?.columnMetadata;
    const dataCols = (result?.columns ?? []).map((name, index) => {
      const columnMeta = metadata?.[index];
      const isGeometry = columnMeta?.geometryType !== undefined;
      const defaultWidth = vectorType(columnMeta?.dataType) ? 280 : isGeometry ? 220 : 160;
      const width = columnWidths[name] ?? defaultWidth;
      const colSelected = isColumnSelected(index);

      return {
        title: (
          <div
            className="wb-col-header-cell"
            title={`${name}（单击选整列，Ctrl/Shift 多选列，拖动右边缘调列宽）`}
            onClick={(e) => selectColumn(index, { ctrlKey: e.ctrlKey || e.metaKey, shiftKey: e.shiftKey })}
            onContextMenu={(e) => {
              e.preventDefault();
              e.stopPropagation();
              window.dispatchEvent(new CustomEvent("db-studio:close-context-menus"));
              if (!isColumnSelected(index)) {
                selectColumn(index);
              }
              setContextMenuCell({ row: -1, col: index });
              setContextMenuPos({
                x: Math.min(e.clientX, window.innerWidth - 230),
                y: Math.min(e.clientY, window.innerHeight - 360),
              });
            }}
          >
            <span className="result-column wb-col-header-text">
              {name}
              {columnMeta?.geometryType && (
                <span style={{ marginLeft: 4, fontSize: 11, color: '#1890ff' }}>
                  ({columnMeta.geometryType})
                </span>
              )}
            </span>
            <span
              className={`wb-col-resize-handle${resizingColumn === name ? " is-resizing" : ""}`}
              title="拖动调整列宽，双击恢复默认"
              onClick={(e) => e.stopPropagation()}
              onDoubleClick={(e) => {
                e.stopPropagation();
                setColumnWidths((current) => {
                  if (!(name in current)) return current;
                  const next = { ...current };
                  delete next[name];
                  return next;
                });
              }}
              onPointerDown={(e) => startColumnResize(name, width, e)}
            />
          </div>
        ),
        dataIndex: name,
        key: name,
        ellipsis: true,
        width,
        onHeaderCell: () => ({
          className: colSelected ? "wb-col-selected" : undefined,
        }),
        onCell: ({ key: rowIndex }: { key: number }) => ({
          onClick: (e: React.MouseEvent) => {
            if (rowIndex !== undefined) handleCellClick(rowIndex, index, e.ctrlKey || e.metaKey, e.shiftKey);
          },
          onMouseDown: (e: React.MouseEvent) => {
            if (rowIndex !== undefined && e.buttons === 1 && !e.ctrlKey && !e.shiftKey) {
              handleCellMouseDown(rowIndex, index);
            }
          },
          onMouseEnter: () => {
            if (rowIndex !== undefined) handleCellMouseEnter(rowIndex, index);
          },
          onMouseUp: handleMouseUp,
          onDoubleClick: () => {
            if (rowIndex !== undefined && result?.rows[rowIndex]) {
              openCellInspector(rowIndex, name, result.rows[rowIndex]![name]);
            }
          },
          onContextMenu: (e: React.MouseEvent) => {
            e.preventDefault();
            e.stopPropagation();
            window.dispatchEvent(new CustomEvent("db-studio:close-context-menus"));
            if (rowIndex !== undefined) {
              setContextMenuCell({ row: rowIndex, col: index });
              setContextMenuPos({
                x: Math.min(e.clientX, window.innerWidth - 230),
                y: Math.min(e.clientY, window.innerHeight - 360),
              });
              // Ensure at least the right-clicked cell is selected
              if (!isSelected(rowIndex, index)) {
                handleCellClick(rowIndex, index, false, false);
              }
            }
          },
          className: rowIndex !== undefined && isSelected(rowIndex, index) ? "wb-cell-selected" : undefined,
          style: {
            cursor: 'default',
            userSelect: 'none' as const,
          },
        }),
        render: (value: unknown, record: { key: number }) => {
          const summary = vectorSummary(value, columnMeta?.dataType);
          if (summary) {
            return <button type="button" className="wb-tool-btn"
              style={{ maxWidth: "100%", overflow: "hidden", whiteSpace: "nowrap" }}
              title={summary + " · 单击复制完整向量"}
              onMouseDown={event => event.stopPropagation()}
              onClick={async event => {
                event.stopPropagation();
                try {
                  const full = await fullVectorText(value, async () => result?.resultId
                    ? window.dbStudio.database.getCachedCell(result.resultId, record.key, name) : null);
                  await navigator.clipboard.writeText(full);
                  message.success("已复制完整向量");
                } catch (cause) { message.error(String(cause)); }
              }}>{summary}</button>;
          }
          let text: string;
          if (value === null) {
            text = "null";
          } else if (value === undefined) {
            text = "";
          } else if (isDeferredCellValue(value)) {
            text = value.preview;
          } else if (isSpatialPreviewValue(value)) {
            text = value.wktExcerpt;
          } else if (isMvtPreviewValue(value)) {
            text = value.summary;
          } else if (value instanceof Uint8Array) {
            const limit = Math.min(value.byteLength, 128);
            let hex = "0x";
            for (let i = 0; i < limit; i += 1) hex += value[i]!.toString(16).padStart(2, "0");
            text = value.byteLength > limit ? `${hex}…` : hex;
          } else if (typeof value === "object" && (value as { type?: string; data?: unknown }).type === "Buffer" && Array.isArray((value as { data?: unknown }).data)) {
            const bytes = (value as { data: number[] }).data;
            const limit = Math.min(bytes.length, 128);
            let hex = "0x";
            for (let i = 0; i < limit; i += 1) hex += (bytes[i]! & 0xff).toString(16).padStart(2, "0");
            text = bytes.length > limit ? `${hex}…` : hex;
          } else if (typeof value === "object") {
            text = JSON.stringify(value);
          } else {
            text = String(value);
          }
          const display = text.length > 256 ? `${text.slice(0, 256)}…` : text;
          return (
            <span className={typeof value === "number" ? "numeric-value" : "mongo-cell"} title={display}>
              {display}
            </span>
          );
        },
      };
    });
    if (dataCols.length === 0) return [];
    const rowNumColumn = {
      title: (
        <span
          className="wb-row-num-head"
          title="单击全选所有结果单元格"
          onClick={() => selectAll()}
        >
          #
        </span>
      ),
      key: "__wb_row_number__",
      width: 52,
      align: "right" as const,
      onHeaderCell: () => ({
        className: "wb-row-num-th",
      }),
      onCell: ({ key: rowIndex }: { key: number }) => ({
        className: "wb-row-num-cell",
        title: `第 ${rowIndex + 1} 行（单击选整行，复制时不包含序号列）`,
        onClick: (e: React.MouseEvent) => {
          if (rowIndex !== undefined) selectRow(rowIndex, { ctrlKey: e.ctrlKey || e.metaKey, shiftKey: e.shiftKey });
        },
      }),
      render: (_value: unknown, record: { key: number }) => record.key + 1,
    };
    return [rowNumColumn, ...dataCols];
  }, [result, isSelected, isColumnSelected, columnWidths, resizingColumn, startColumnResize, handleCellClick, handleCellMouseDown, handleCellMouseEnter, handleMouseUp, selectColumn, selectRow, selectAll]);

  const openCellInspector = useCallback((rowIndex: number, column: string, value: unknown) => {
    const presentValue = (resolved: unknown) => {
      if (resolved === null || resolved === undefined) {
        setInspectingCell({ column, rowIndex: rowIndex + 1, text: "NULL", isJson: false });
        return;
      }
      if (isSpatialPreviewValue(resolved)) {
        setInspectingCell({ column, rowIndex: rowIndex + 1, text: resolved.wktExcerpt || JSON.stringify(resolved.geometry, null, 2), isJson: false });
        return;
      }
      if (isMvtPreviewValue(resolved)) {
        setInspectingCell({
          column,
          rowIndex: rowIndex + 1,
          text: JSON.stringify({ summary: resolved.summary, layers: resolved.layers, layerCount: resolved.layerCount, featureCount: resolved.featureCount, byteLength: resolved.byteLength }, null, 2),
          isJson: true,
        });
        return;
      }
      if (typeof resolved === "object") {
        try {
          setInspectingCell({ column, rowIndex: rowIndex + 1, text: JSON.stringify(resolved, null, 2), isJson: true });
          return;
        } catch { /* fall through */ }
      }
      const rawText = String(resolved);
      const trimmed = rawText.trim();
      if ((trimmed.startsWith("{") && trimmed.endsWith("}")) || (trimmed.startsWith("[") && trimmed.endsWith("]"))) {
        try {
          const parsed = JSON.parse(trimmed);
          setInspectingCell({ column, rowIndex: rowIndex + 1, text: JSON.stringify(parsed, null, 2), isJson: true });
          return;
        } catch { /* not valid json */ }
      }
      setInspectingCell({ column, rowIndex: rowIndex + 1, text: rawText, isJson: false });
    };

    if (isDeferredCellValue(value)) {
      setInspectingCell({ column, rowIndex: rowIndex + 1, text: `${value.preview}\n\n（正在加载完整内容…）`, isJson: false });
      const rid = result?.resultId;
      if (rid) {
        void window.dbStudio.database.getCachedCell(rid, rowIndex, column)
          .then((full) => presentValue(full !== undefined ? full : value.preview))
          .catch(() => presentValue(value.preview));
      } else {
        presentValue(value.preview);
      }
      return;
    }

    presentValue(value);
  }, [result?.resultId]);

  const saveActiveSql = useCallback(async () => {
    try {
      const liveSql = sqlRef.current ? sqlRef.current.value : sql;
      const savedPath = await window.dbStudio.files.saveSql(activeQuery?.filePath ?? null, liveSql);
      if (savedPath) {
        const fileName = savedPath.split(/[\\/]/).pop() || savedPath;
        patchActive({ title: fileName, filePath: savedPath, sql: liveSql, dirty: false });
        message.success(`已保存至 ${savedPath}`);
      }
    } catch (cause) {
      message.error(cause instanceof Error ? cause.message : String(cause));
    }
  }, [activeQuery?.filePath, sql]);

  // Keep DatabaseObjectTree callback identities stable so typing in the SQL editor
  // never re-renders large Citus/PostGIS object trees.
  const remoteTreeSearchRef = useRef(0);
  const runTreeRemoteSearch = useCallback((keyword: string) => {
    const trimmed = keyword.trim();
    if (!connectionId || !schema || !trimmed) return;
    const reqId = ++remoteTreeSearchRef.current;
    const targetConnId = connectionId;
    const targetSchema = schema;
    void window.dbStudio.database.tables(targetConnId, targetSchema, { limit: 200, search: trimmed })
      .then((found) => {
        if (remoteTreeSearchRef.current !== reqId || !Array.isArray(found) || !found.length) return;
        setTableMetadata((prev) => {
          if (!prev || prev.id !== targetConnId || prev.schema !== targetSchema) return prev;
          const seen = new Set(prev.items.map((item) => `${item.schema}.${item.name}`));
          const additions = found.filter((item) => !seen.has(`${item.schema}.${item.name}`));
          if (!additions.length) return prev;
          return {
            ...prev,
            items: [...prev.items, ...additions],
          };
        });
      })
      .catch(() => undefined);
  }, [connectionId, schema]);

  const treeHandlersRef = useRef({
    onExpandDatabase: loadDatabaseSchemas,
    onRemoteSearch: runTreeRemoteSearch,
    onSearch: () => openObjectSearch(),
    onRefresh: refreshMetadata,
    getContextMenuItems: getTreeNodeMenuItems,
    onSelect: (keys: Array<string | number | bigint>) => {
      const key = String(keys[0] ?? "");
      const targetDatabase = databaseNames.find((name) => key === `db:${profileId}:${name}`);
      if (targetDatabase && targetDatabase !== databaseLabel && !busy) {
        void openDatabase(targetDatabase, false);
        return;
      }
      const targetSchema = key.startsWith(schemaPrefix) ? key.slice(schemaPrefix.length) : "";
      if (targetSchema && schemas.includes(targetSchema) && targetSchema !== schema) {
        patchActive({ schema: targetSchema, inspected: undefined, columns: EMPTY_COLUMNS });
        return;
      }
      if (!busy) {
        const database = databaseNames.find((name) => {
          const cached = databaseSchemas[`db:${profileId}:${name}`];
          return name !== databaseLabel && cached && key.startsWith(`obj:${cached.id}:`);
        });
        if (database) {
          const { id } = databaseSchemas[`db:${profileId}:${database}`];
          void openDatabase(database, false, key.slice(`obj:${id}:`.length));
          return;
        }
      }
      const table = tables.find((item) => key === `${connectionId}:${item.schema || schema}.${item.name}`);
      if (table) void inspect(table);
    },
  });
  treeHandlersRef.current = {
    onExpandDatabase: loadDatabaseSchemas,
    onRemoteSearch: runTreeRemoteSearch,
    onSearch: () => openObjectSearch(),
    onRefresh: refreshMetadata,
    getContextMenuItems: getTreeNodeMenuItems,
    onSelect: (keys) => {
      const key = String(keys[0] ?? "");
      const targetDatabase = databaseNames.find((name) => key === `db:${profileId}:${name}`);
      if (targetDatabase && targetDatabase !== databaseLabel && !busy) {
        void openDatabase(targetDatabase, false);
        return;
      }
      const targetSchema = key.startsWith(schemaPrefix) ? key.slice(schemaPrefix.length) : "";
      if (targetSchema && schemas.includes(targetSchema) && targetSchema !== schema) {
        patchActive({ schema: targetSchema, inspected: undefined, columns: EMPTY_COLUMNS });
        return;
      }
      if (!busy) {
        const database = databaseNames.find((name) => {
          const cached = databaseSchemas[`db:${profileId}:${name}`];
          return name !== databaseLabel && cached && key.startsWith(`obj:${cached.id}:`);
        });
        if (database) {
          const { id } = databaseSchemas[`db:${profileId}:${database}`];
          void openDatabase(database, false, key.slice(`obj:${id}:`.length));
          return;
        }
      }
      const table = tables.find((item) => key === `${connectionId}:${item.schema || schema}.${item.name}`);
      if (table) void inspect(table);
    },
  };
  const handleTreeExpandDatabase = useCallback((key: string) => treeHandlersRef.current.onExpandDatabase(key), []);
  const handleTreeRemoteSearch = useCallback((keyword: string) => treeHandlersRef.current.onRemoteSearch(keyword), []);
  const handleTreeSearch = useCallback(() => treeHandlersRef.current.onSearch(), []);
  const handleTreeRefresh = useCallback(() => treeHandlersRef.current.onRefresh(), []);
  const handleTreeContextMenuItems = useCallback((node: DataNode) => treeHandlersRef.current.getContextMenuItems(node), []);
  const handleTreeSelect = useCallback((keys: Array<string | number | bigint>) => treeHandlersRef.current.onSelect(keys), []);

  // Stabilize SqlCodeEditor callbacks so memo(SqlCodeEditor) skips re-renders when
  // result cells, inspector, or splitters change.
  const editorHandlersRef = useRef({
    onChange: (_next: string) => {},
    onRun: () => {},
    onFormat: () => {},
    onSave: () => {},
  });
  editorHandlersRef.current = {
    onChange: (next: string) => patchActive({ sql: next, dirty: true }),
    onRun: () => void runEditorQuery(false),
    onFormat: formatEditorSql,
    onSave: () => void saveActiveSql(),
  };
  const handleEditorChange = useCallback((next: string) => editorHandlersRef.current.onChange(next), []);
  const handleEditorRun = useCallback(() => editorHandlersRef.current.onRun(), []);
  const handleEditorFormat = useCallback(() => editorHandlersRef.current.onFormat(), []);
  const handleEditorSave = useCallback(() => editorHandlersRef.current.onSave(), []);
  const handleExpandGraphNode = useCallback(async (_elementId: string, cypher: string) => {
    if (!connectionId) return undefined;
    const expanded = await window.dbStudio.database.query(connectionId, cypher);
    return expanded.graph;
  }, [connectionId]);

  const connectionNameMap = useMemo(() => new Map(connections.map((c) => [c.id, c.name])), [connections]);
  const inspectorRows = useMemo(() => columns.map((c) => ({ ...c, key: c.name })), [columns]);

  const completionItems = useMemo<SqlCompletionSuggestion[]>(() => {
    if (graphEngine) {
      return [
        ...(graphCatalog?.labels ?? []).map((item) => ({ label: item.name, kind: "table" as const, detail: "Label" })),
        ...(graphCatalog?.relationshipTypes ?? []).map((item) => ({ label: item.name, kind: "table" as const, detail: "关系类型" })),
        ...(graphCatalog?.propertyKeys ?? []).map((item) => ({ label: item.name, kind: "column" as const, detail: "属性" })),
      ];
    }
    const items: SqlCompletionSuggestion[] = [];
    for (const table of tables) {
      items.push({ label: table.name, kind: "table", detail: table.type === "view" ? "视图" : (table.schema || schema || "表") });
    }
    for (const col of columns) {
      items.push({ label: col.name, kind: "column", detail: col.dataType });
    }
    for (const fn of functions) {
      items.push({ label: fn.name, kind: "function", detail: fn.schema || "函数" });
    }
    return items;
  }, [tables, columns, functions, schema, graphEngine, graphCatalog]);

  useEffect(() => {
    setResultFilter("");
  }, [activeQueryId, result]);

  const deferredResultFilter = useDeferredValue(resultFilter);
  const rows = useMemo(() => (result?.rows ?? []).map((row, index) => ({ ...row, key: index })), [result]);
  const filteredRows = useMemo(() => {
    const q = deferredResultFilter.trim().toLowerCase();
    if (!q || !result) return rows;
    return rows.filter((row) =>
      result.columns.some((col) => {
        const val = (row as Record<string, unknown>)[col];
        if (val === null || val === undefined) return false;
        const text = isDeferredCellValue(val)
          ? val.preview
          : isSpatialPreviewValue(val)
          ? val.wktExcerpt
          : isMvtPreviewValue(val)
            ? val.summary
            : typeof val === "object"
            ? (() => { try { return JSON.stringify(val); } catch { return ""; } })()
            : String(val);
        return text.toLowerCase().includes(q);
      }),
    );
  }, [rows, deferredResultFilter, result]);
  const totalResultTableWidth = useMemo(
    () => columnsDefs.reduce((sum, col) => sum + (typeof col.width === "number" ? col.width : 160), 0),
    [columnsDefs],
  );

  const openExplainAction = useCallback(async () => {
    if (!activeConnection) { message.warning("请先选择一个数据库连接"); return; }
    const explainSql = buildExplainSql(activeConnection.engine, sql);
    if (!explainSql) { message.info("当前引擎或 SQL 不支持执行计划分析"); return; }
    setExplainOpen(true);
    setExplainLoading(true);
    setExplainError(null);
    setExplainPlan(null);
    try {
      const data = await window.dbStudio.database.query(activeConnection.id, explainSql, [], crypto.randomUUID(), { deferLargeCells: true });
      setExplainPlan(parseExplainResult(activeConnection.engine, data));
    } catch (cause) {
      setExplainError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setExplainLoading(false);
    }
  }, [activeConnection, sql]);

  const openSessionsAction = useCallback(async () => {
    if (!activeConnection) { message.warning("请先选择一个数据库连接"); return; }
    const listSql = buildListSessionsSql(activeConnection.engine);
    if (!listSql) { message.info("当前引擎不支持活动会话监控"); return; }
    setSessionOpen(true);
    setSessionLoading(true);
    setSessionError(null);
    try {
      const data = await window.dbStudio.database.query(activeConnection.id, listSql, [], crypto.randomUUID(), { deferLargeCells: true });
      setSessionResult(data);
    } catch (cause) {
      setSessionError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSessionLoading(false);
    }
  }, [activeConnection]);

  const openSnippetsAction = useCallback(() => {
    if (!activeConnection) { message.warning("请先选择一个数据库连接"); return; }
    const items = getSnippetsForEngine(activeConnection.engine);
    Modal.info({
      title: "SQL / DSL 代码片段库",
      width: 640,
      className: "wb-surface",
      okText: "关闭",
      content: (
        <div style={{ maxHeight: 380, overflowY: "auto", display: "grid", gap: 8 }}>
          {items.length === 0 ? (
            <div>当前引擎暂无内置片段。</div>
          ) : items.map((s) => (
            <div key={s.id} style={{ border: "1px solid var(--wb-border, #d9d9d9)", borderRadius: 6, padding: 8 }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 4 }}>
                <strong>{s.title} <code style={{ fontSize: 11 }}>[{s.trigger}]</code></strong>
                <button
                  type="button"
                  className="ant-btn ant-btn-sm"
                  onClick={() => {
                    openQuery({ title: s.title, sql: s.body });
                    message.success(`已插入：${s.title}`);
                  }}
                >
                  插入
                </button>
              </div>
              <pre style={{ margin: 0, fontSize: 11, whiteSpace: "pre-wrap" }}>{s.body}</pre>
            </div>
          ))}
        </div>
      ),
    });
  }, [activeConnection, openQuery]);

  useEffect(() => {
    const onExplain = () => { void openExplainAction(); };
    const onSessions = () => { void openSessionsAction(); };
    const onSnippets = () => { openSnippetsAction(); };
    window.addEventListener("db-studio:open-explain", onExplain);
    window.addEventListener("db-studio:open-sessions", onSessions);
    window.addEventListener("db-studio:open-snippets", onSnippets);
    return () => {
      window.removeEventListener("db-studio:open-explain", onExplain);
      window.removeEventListener("db-studio:open-sessions", onSessions);
      window.removeEventListener("db-studio:open-snippets", onSnippets);
    };
  }, [openExplainAction, openSessionsAction, openSnippetsAction]);

  return (
    <WbWorkbench
      className="sql-workbench wb-app sql-wb"
      toolbar={
        <WbToolbar className="panel-toolbar">
          <WbToolbarGroup>
            <Select value={profileId || undefined} aria-label="当前查询连接" disabled={busy}
              onChange={(id) => patchActive({ connectionId: id, databaseScope: undefined, schema: "", inspected: undefined, columns: [], result: undefined, error: undefined })}
              style={{ width: 220 }}
              options={connections.filter((c) => c.engine !== "mongodb").map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))} />
            {canSwitchDatabase && <Select value={databaseLabel} aria-label="当前查询数据库" disabled={busy}
              style={{ width: 136 }}
              options={databaseNames.map((name) => ({ value: name, label: name }))}
              onChange={(name) => { void openDatabase(name, false); }} />}
            <Select value={schema || undefined} aria-label="当前查询 Schema"
              onChange={(value) => patchActive({ schema: value, inspected: undefined, columns: [] })}
              style={{ width: 160 }}
              options={schemas.map((s) => ({ value: s, label: s }))} />
            {profileId ? (
              <>
                <Select<ConnectionEnvironment>
                  size="small"
                  aria-label="连接环境标签"
                  value={activeSafety.environment}
                  style={{ width: 78 }}
                  onChange={(env) => setConnectionSafety(profileId, { ...activeSafety, environment: env })}
                  options={[
                    { value: "default", label: "默认" },
                    { value: "dev", label: "开发" },
                    { value: "staging", label: "测试" },
                    { value: "prod", label: "生产" },
                  ]}
                />
                <WbToolButton
                  icon={activeSafety.readOnly ? <Lock size={13} /> : <Unlock size={13} />}
                  label={activeSafety.readOnly ? "只读锁" : undefined}
                  tooltip={activeSafety.readOnly ? "已开启只读保护锁（点击解锁）" : "点击开启只读保护锁，阻止写入/DDL"}
                  onClick={() => setConnectionSafety(profileId, { ...activeSafety, readOnly: !activeSafety.readOnly })}
                />
              </>
            ) : null}
          </WbToolbarGroup>
          <span className="toolbar-actions"><WbToolbarGroup>
            <WbToolButton icon={<Plus size={14} />} label="新建查询" tooltip="再开一个 SQL 编辑窗口" onClick={newQuery} />
            {busy && activeQuery?.canCancel
              ? (
                <WbToolButton
                  className="wb-sql-run-btn is-stop"
                  icon={<Square size={12} fill="currentColor" />}
                  label="取消查询"
                  tooltip="向数据库请求中止当前查询"
                  onClick={() => cancelQuery(activeQueryId)}
                />
              )
              : busy
                ? (
                  <WbToolButton
                    className="wb-sql-run-btn is-running"
                    icon={<Loader2 size={14} className="wb-sql-run-spin" />}
                    label="执行查询"
                    tooltip="查询正在执行中…"
                    disabled
                  />
                )
                : (
                  <WbToolButton
                    className={`wb-sql-run-btn ${connectionId && sql.trim() ? "is-ready" : "is-disabled"}`}
                    icon={<Play size={14} fill="currentColor" />}
                    label="执行查询"
                    tooltip={!connectionId ? "请先选择数据库连接" : !sql.trim() ? "请输入 SQL 语句" : "执行查询（F5 / Ctrl+Enter；选中部分 SQL 时仅执行选中内容）"}
                    disabled={!connectionId || !sql.trim()}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => runEditorQuery(false)}
                  />
                )}
            <WbToolButton
              icon={<FolderOpen size={14} />}
              tooltip="打开 SQL 文件"
              onClick={async () => {
                try {
                  const file = await window.dbStudio.files.openSql();
                  if (!file) return;
                  const fileName = file.path.split(/[\\/]/).pop() || "SQL 文件";
                  const currentIsBlank = !sql.trim() || sql.trim() === "SELECT * FROM table";
                  if (currentIsBlank && !activeQuery?.result && !activeQuery?.filePath) {
                    patchActive({ title: fileName, filePath: file.path, sql: file.content, error: undefined });
                  } else {
                    openQuery({
                      connectionId: profileId,
                      databaseScope: activeQuery?.databaseScope,
                      schema,
                      title: fileName,
                      filePath: file.path,
                      sql: file.content,
                    });
                  }
                } catch (cause) {
                  message.error(cause instanceof Error ? cause.message : String(cause));
                }
              }}
            />
            <WbToolButton
              icon={<Save size={14} />}
              tooltip="保存 SQL (Ctrl+S)"
              onClick={() => void saveActiveSql()}
            />
            <WbToolButton icon={<Wand2 size={14} />} label="格式化" tooltip="美化 / 格式化 SQL（Ctrl+Shift+F；支持仅格式化选中部分）" disabled={!sql.trim()} onMouseDown={(event) => event.preventDefault()} onClick={formatEditorSql} />
            <WbToolButton icon={<Braces size={14} />} label="查询构建器" tooltip="按表、字段和过滤条件生成 SELECT 草稿" disabled={!activeConnection || !tables.length || busy} onClick={() => setQueryBuilderOpen(true)} />
            <WbToolButton
              icon={<Download size={14} />}
              tooltip={result?.preview ? "导出当前预览（可指定分隔符）" : "导出查询结果（可指定分隔符）"}
              disabled={!result}
              onClick={() => {
                if (!result) return;
                setExportResultDelimiter(loadSavedDelimiter());
                setExportResultOpen(true);
              }}
            />
            {!collection && <WbToolButton label="执行并导出" tooltip="执行选中的 SQL 或当前编辑内容，将完整结果保存为 NDJSON" disabled={!connectionId || !sql.trim() || busy} onMouseDown={(event) => event.preventDefault()} onClick={() => runEditorQuery(true)} />}
            <WbToolButton icon={<MapPinned size={14} />} ariaLabel="空间结果预览" tooltip="空间结果预览（原始几何完整渲染）" disabled={!result} onClick={() => setSpatialOpen(true)} />
            <WbToolButton icon={<Sparkles size={14} />} label="AI 助手" onClick={() => { setAiMounted(true); setAiOpen(true); }} />
            <WbToolButton icon={<History size={14} />} label="历史" tooltip="最近查询与已收藏 SQL 预设" onClick={() => setHistoryOpen(true)} />
            <WbToolButton icon={<RotateCw size={14} />} tooltip="刷新元数据" onClick={refreshMetadata} />
          </WbToolbarGroup></span>
        </WbToolbar>
      }
      sidebar={
        <DatabaseObjectTree
          data={treeData}
          activeDatabaseKey={databaseKey}
          onExpandDatabase={handleTreeExpandDatabase}
          loading={schemasLoading}
          error={schemasError ? "加载对象列表失败，请检查连接状态" : undefined}
          truncated={tableMetadata?.id === connectionId && tableMetadata.schema === schema
            ? tableMetadata.truncated
            : false}
          onRemoteSearch={handleTreeRemoteSearch}
          onSearch={handleTreeSearch}
          onRefresh={handleTreeRefresh}
          getContextMenuItems={handleTreeContextMenuItems}
          onSelect={handleTreeSelect}
        />
      }
      inspector={
        <WbInspector open={!!inspected} title={inspected ? `${inspected.schema}.${inspected.name}` : "表结构"} onClose={() => patchActive({ inspected: undefined })}>
          {inspected && vectorFields.length > 0 && <VectorSearch
            key={JSON.stringify([connectionId, inspected.schema, inspected.name])}
            fields={vectorFields} collection={collection} table={inspected.name} schema={inspected.schema || schema}
            onSearch={input => { void searchVectors(input); }} />}
          {inspected?.distribution && <pre style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{inspected.distribution}</pre>}
          {activeConnection?.engine === "qdrant" && <p>Payload 包含索引字段和最多 8 条样本中的字段，可能不完整。</p>}
          <WbDataTable rowKey="name" dataSource={inspectorRows} pagination={false} size="small" columns={INSPECTOR_COLUMNS} />
        </WbInspector>
      }
      statusbar={<WbStatusBar left={error ?? "就绪"} right={`${profileId ? databaseLabel : "未选择连接"}${schema ? ` · ${schema}` : ""} · ${selectedCells.size > 0 ? `选中 ${selectedCells.size} 个 · ` : ""}${result?.rows.length ?? 0} 行`} />}
    >
      <div className="wb-sql-split">
        <section className="wb-sql-pane wb-sql-pane-editor" style={{ flex: `${editorShare} 1 0%` }}>
          <div className="wb-pane-head"><Braces size={13} /> {collection ? "JSON 查询编辑器" : "SQL 编辑器"}</div>
          <div className="wb-sql-editor">
            <Tabs
              className="wb-query-tabs"
              type="editable-card"
              size="small"
              activeKey={activeQueryId}
              onChange={switchQuery}
              onEdit={(keyOrEvent, action) => {
                if (action === "add") newQuery();
                else closeQuery(String(keyOrEvent));
              }}
              items={queryTabs.map((tab) => {
                const connectionName = tab.connectionId ? connectionNameMap.get(tab.connectionId) : undefined;
                return {
                  key: tab.id,
                  closable: true,
                  label: (
                    <span
                      title={`${connectionName ?? "未选择连接"} · ${tab.schema || "未选择 Schema"}（右键更多操作，双击重命名）`}
                      onDoubleClick={(event) => {
                        event.stopPropagation();
                        setRenamingTab({ id: tab.id, title: tab.title });
                      }}
                      onContextMenu={(event) => {
                        event.preventDefault();
                        event.stopPropagation();
                        window.dispatchEvent(new CustomEvent("db-studio:close-context-menus"));
                        setTabContextMenu({
                          tabId: tab.id,
                          x: Math.min(event.clientX, window.innerWidth - 210),
                          y: Math.min(event.clientY, window.innerHeight - 280),
                        });
                      }}
                    >
                      {tab.dirty && <span className="wb-query-tab-dirty" title="未保存修改">•</span>}
                      {tab.title}
                      {connectionName && <small className="wb-query-tab-context">{connectionName}</small>}
                    </span>
                  ),
                };
              })}
            />
            <SqlCodeEditor
              documentId={activeQueryId}
              textareaRef={sqlRef}
              value={sql}
              onChange={handleEditorChange}
              onRun={handleEditorRun}
              onFormat={handleEditorFormat}
              onSave={handleEditorSave}
              completionItems={completionItems}
              dialect={graphEngine ? "cypher" : "sql"}
              placeholder={graphEngine ? "MATCH (n) RETURN n LIMIT 25" : collection ? collectionQuery(tables[0]?.name ?? "collection") : "SELECT * FROM table"}
              ariaLabel={graphEngine ? "Cypher 编辑器" : collection ? "JSON 查询编辑器" : "SQL 编辑器"}
            />
          </div>
        </section>

        <div
          ref={splitRef}
          className={`wb-sql-splitter${draggingSplit ? " is-dragging" : ""}`}
          role="separator"
          aria-label="调整编辑器与结果区高度"
          aria-orientation="horizontal"
          tabIndex={0}
          title="拖动调整编辑器与结果区高度；方向键微调，Shift + 方向键大幅调整"
          onPointerDown={(event) => {
            event.preventDefault();
            event.currentTarget.setPointerCapture?.(event.pointerId);
            document.body.style.cursor = "row-resize";
            setDraggingSplit(true);
          }}
          onLostPointerCapture={stopSplitDrag}
          onKeyDown={(event) => {
            if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
            event.preventDefault();
            const delta = event.shiftKey ? 0.1 : 0.02;
            setEditorShare((current) => Math.min(0.8, Math.max(0.2,
              current + (event.key === "ArrowUp" ? -delta : delta))));
          }}
        ><span /></div>

        <section className="wb-sql-pane wb-sql-pane-results" style={{ flex: `${1 - editorShare} 1 0%` }}>
          <div className="wb-pane-head">
            <Table2 size={13} />
            {queryResults.length > 1 ? (
              <div className="wb-result-tabs" role="tablist" aria-label="多条 SQL 查询结果">
                {queryResults.map((item, idx) => {
                  const isActive = idx === activeResultIndex;
                  const hasError = Boolean(item.error);
                  const countLabel = hasError
                    ? "失败"
                    : item.result
                      ? `${(item.result.rowCount ?? item.result.rows.length).toLocaleString()} 行`
                      : "";
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="tab"
                      aria-selected={isActive}
                      className={`wb-result-tab${isActive ? " is-active" : ""}${hasError ? " is-error" : ""}`}
                      title={summarizeSqlStatement(item.sql)}
                      onClick={() => {
                        if (idx === activeResultIndex) return;
                        patchActive({ activeResultIndex: idx });
                        clearSelection();
                        setResultFilter("");
                      }}
                    >
                      <span>结果 {item.index}</span>
                      {countLabel && <span className="wb-result-tab-badge">{countLabel}</span>}
                    </button>
                  );
                })}
              </div>
            ) : (
              <>
                <span>查询结果</span>
                {!busy && result && (
                  <span className="wb-result-tab-badge" style={{ marginLeft: 4 }}>
                    {result.preview && (result.preview.omittedRows ?? 0) > 0
                      ? `共 ${result.rowCount.toLocaleString()} 条（预览前 ${result.rows.length.toLocaleString()} 条）· ${result.metrics?.duration ?? 0} ms`
                      : result.preview?.hasMore
                        ? `预览前 ${result.rows.length.toLocaleString()} 条（还有更多）· ${result.metrics?.duration ?? 0} ms`
                        : `共 ${(result.rowCount ?? result.rows.length).toLocaleString()} 条 · ${result.metrics?.duration ?? 0} ms`}
                  </span>
                )}
              </>
            )}
            {(geoMatches || graphSpatialResult) && <button type="button" className="wb-result-tab" onClick={() => setSpatialOpen(true)}>
              地图预览
            </button>}
            {hasGraphResult && (
              <button
                type="button"
                role="tab"
                aria-selected={graphOpen}
                className={`wb-result-tab${graphOpen ? " is-active" : ""}`}
                onClick={() => setGraphOpen((open) => !open)}
              >
                图谱
              </button>
            )}
            {result && result.rows.length > 0 && (
              <div className="wb-result-filter-wrap">
                <button
                  type="button"
                  className="ant-btn ant-btn-sm"
                  title="复制当前结果集为 NDJSON"
                  onClick={() => {
                    void copyTextWithFallback(exportNdjson(result)).then(() => message.success("已复制 NDJSON"));
                  }}
                >
                  NDJSON
                </button>
                <button
                  type="button"
                  className="ant-btn ant-btn-sm"
                  title="复制当前结果集为 Markdown 表格"
                  onClick={() => {
                    void copyTextWithFallback(exportMarkdown(result)).then(() => message.success("已复制 Markdown"));
                  }}
                >
                  MD
                </button>
                {activeConnection && getCommercialCapabilities(activeConnection.engine).supportsSqlInsertExport && (
                  <button
                    type="button"
                    className="ant-btn ant-btn-sm"
                    title="复制当前结果集为 SQL INSERT 语句"
                    onClick={() => {
                      try {
                        const text = exportSqlInserts(activeConnection.engine, schema || "", "query_result", result);
                        void copyTextWithFallback(text).then(() => message.success("已复制 SQL INSERT"));
                      } catch (cause) {
                        message.error(cause instanceof Error ? cause.message : String(cause));
                      }
                    }}
                  >
                    INSERT
                  </button>
                )}
                <button
                  type="button"
                  className="ant-btn ant-btn-sm"
                  title="固定当前查询结果为快照，用于 B1 主键对比、B2 数据画像或 B4 本地关联"
                  onClick={() => {
                    const snapId = `snap-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
                    const label = `${activeQuery?.title ?? "查询"} (${new Date().toLocaleTimeString("zh-CN", { hour12: false })})`;
                    window.dispatchEvent(new CustomEvent("db-studio:pin-result-snapshot", {
                      detail: {
                        resultId: snapId,
                        label,
                        connectionId,
                        sourceSql: activeQuery?.executedSql ?? sql,
                        capturedAt: Date.now(),
                        columns: result.columns,
                        rows: result.rows,
                        truncated: Boolean(result.preview),
                        totalRowCount: result.rowCount,
                      },
                    }));
                    message.success(`已固定结果快照「${label}」（${result.rows.length} 行）`);
                  }}
                >
                  固定快照
                </button>
                <button
                  type="button"
                  className="ant-btn ant-btn-sm"
                  title="打开数据分析抽屉（快照对比 / 数据画像 / 参数化 SQL / 本地关联）"
                  onClick={() => window.dispatchEvent(new CustomEvent("db-studio:open-result-analysis"))}
                >
                  对比/画像
                </button>
                <input
                  type="search"
                  className="wb-result-filter-input"
                  value={resultFilter}
                  onChange={(event) => setResultFilter(event.target.value)}
                  placeholder="快速筛选结果行…"
                  aria-label="筛选查询结果"
                />
                {resultFilter.trim() && (
                  <span className="wb-result-filter-count">
                    {formatFilterScopeBadge({
                      matchedRows: filteredRows.length,
                      loadedRows: rows.length,
                      totalRows: result.rowCount,
                      truncated: Boolean(result.preview),
                    })}
                  </span>
                )}
              </div>
            )}
          </div>
          <div
            className="wb-results"
            onMouseUp={handleMouseUp}
            onMouseLeave={handleMouseUp}
          >
            {busy && (
              <div className="wb-results-running" role="status" aria-live="polite">
                <Loader2 size={13} className="wb-sql-run-spin" />
                <span>正在执行 SQL{progressText ? `（${progressText}）` : ""}…</span>
                <ElapsedLabel startedAt={activeStartedAt} />
              </div>
            )}
            {!busy && result?.metrics && <QueryMetricsBar metrics={result.metrics} />}
            {result?.preview && <div className="wb-results-head" role="status">
              {(result.preview.omittedRows ?? 0) > 0
                ? `共查询到 ${result.rowCount.toLocaleString()} 条记录，当前网格预览前 ${result.rows.length.toLocaleString()} 条（已省略 ${(result.preview.omittedRows ?? 0).toLocaleString()} 条）。`
                : result.preview.hasMore
                  ? `当前网格预览前 ${result.rows.length.toLocaleString()} 条（还有更多记录，未统计总数）。`
                  : ""}
              {(result.preview.omittedCells ?? 0) > 0 ? `已省略 ${result.preview.omittedCells} 个大字段。` : ""}
              复制和网格导出仅包含预览，完整数据请使用查询导出。
            </div>}
            {profileId && connections.length > 0 && !activeConnection && (
              <div className="wb-results-head" role="alert">
                当前标签关联的连接已不存在或已删除，已保留 SQL 草稿且不会自动执行，请在上方重新选择连接。
              </div>
            )}
            {locatedRowIndex !== null && (
              <div className="wb-results-head" role="status">
                空间联动定位：当前高亮源结果第 {locatedRowIndex + 1} 行
                <button type="button" className="ant-btn ant-btn-sm" style={{ marginLeft: 8 }} onClick={() => setLocatedRowIndex(null)}>清除定位</button>
              </div>
            )}
            {error && (() => {
              const errLoc = parseSqlErrorLocation(error, sql);
              return (
                <div className="wb-error" style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
                  <span style={{ flex: 1, minWidth: 200 }}>{error}</span>
                  {errLoc && (
                    <button
                      type="button"
                      className="ant-btn ant-btn-sm"
                      onClick={() => {
                        const editor = sqlRef.current;
                        if (editor) {
                          const lines = sql.split("\n");
                          let offset = 0;
                          for (let i = 0; i < Math.min(errLoc.line - 1, lines.length); i++) {
                            offset += lines[i]!.length + 1;
                          }
                          offset += Math.max(0, errLoc.column - 1);
                          editor.focus();
                          editor.setSelectionRange(offset, offset);
                        }
                        message.info(`已定位至第 ${errLoc.line} 行第 ${errLoc.column} 列`);
                      }}
                    >
                      定位第 {errLoc.line} 行
                    </button>
                  )}
                  <button
                    type="button"
                    className="ant-btn ant-btn-sm"
                    onClick={() => {
                      void copyTextWithFallback(sanitizeErrorForCopy(error)).then(() => message.success("已复制脱敏错误详情"));
                    }}
                  >
                    复制脱敏详情
                  </button>
                  <button
                    type="button"
                    className="ant-btn ant-btn-sm"
                    onClick={() => {
                      window.dispatchEvent(new CustomEvent("db-studio:open-context-ai", {
                        detail: { entrypoint: "sql-error", engine: activeConnection?.engine, sql, errorMessage: error },
                      }));
                    }}
                  >
                    AI 解释错误
                  </button>
                  <button
                    type="button"
                    className="ant-btn ant-btn-sm"
                    onClick={() => {
                      window.dispatchEvent(new CustomEvent("db-studio:open-ops-intel", {
                        detail: { tab: "remote-bind", errorMessage: error },
                      }));
                    }}
                  >
                    关联诊断
                  </button>
                </div>
              );
            })()}
            {graphOpen && result?.graph ? (
              <GraphView graph={result.graph} onExpandNode={handleExpandGraphNode} />
            ) : (
              <div
                className="wb-results-table-host"
                style={totalResultTableWidth > 0 ? { ["--wb-result-table-width" as string]: `${totalResultTableWidth}px` } : undefined}
              >
                <WbDataTable
                  rowKey="key"
                  tableLayout="fixed"
                  columns={columnsDefs}
                  dataSource={filteredRows}
                  pagination={filteredRows.length > 100 ? RESULT_PAGINATION : false}
                  size="small"
                />
              </div>
            )}
            {tabContextMenu && (() => {
        const targetIndex = queryTabs.findIndex((tab) => tab.id === tabContextMenu.tabId);
        const targetTab = targetIndex >= 0 ? queryTabs[targetIndex] : undefined;
        if (!targetTab) return null;
        const hasOthers = queryTabs.length > 1;
        const hasRight = targetIndex < queryTabs.length - 1;
        return createPortal(
          <div
            ref={tabMenuRef}
            className="wb-result-context-menu"
            role="menu"
            style={{
              position: "fixed",
              left: tabContextMenu.x,
              top: tabContextMenu.y,
              zIndex: 3200,
              border: "1px solid var(--wb-border, #d8dee6)",
              borderRadius: 6,
              boxShadow: "0 6px 20px rgba(15, 23, 42, 0.16)",
            }}
          >
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              onClick={() => {
                setTabContextMenu(null);
                setRenamingTab({ id: targetTab.id, title: targetTab.title });
              }}
            >
              <span className="wb-result-context-label">重命名…</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              onClick={() => {
                setTabContextMenu(null);
                newQuery();
              }}
            >
              <span className="wb-result-context-label">新建查询</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              onClick={() => {
                setTabContextMenu(null);
                duplicateQueryTab(targetTab.id);
              }}
            >
              <span className="wb-result-context-label">复制标签页</span>
            </button>
            <div className="wb-result-context-divider" role="separator" />
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              onClick={() => {
                setTabContextMenu(null);
                closeQuery(targetTab.id);
              }}
            >
              <span className="wb-result-context-label">关闭</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              disabled={!hasOthers}
              onClick={() => {
                setTabContextMenu(null);
                closeOtherQueries(targetTab.id);
              }}
            >
              <span className="wb-result-context-label">关闭其他标签页</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              disabled={!hasRight}
              onClick={() => {
                setTabContextMenu(null);
                closeRightQueries(targetTab.id);
              }}
            >
              <span className="wb-result-context-label">关闭右侧标签页</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="wb-result-context-item"
              onClick={() => {
                setTabContextMenu(null);
                closeAllQueries();
              }}
            >
              <span className="wb-result-context-label">关闭所有标签页</span>
            </button>
          </div>,
          document.body,
        );
      })()}
      <Modal
        open={Boolean(renamingTab)}
        title="重命名查询标签"
        okText="确定"
        cancelText="取消"
        width={380}
        destroyOnHidden
        onCancel={() => setRenamingTab(null)}
        onOk={() => {
          if (renamingTab) renameQueryTab(renamingTab.id, renamingTab.title);
          setRenamingTab(null);
        }}
      >
        <Input
          autoFocus
          value={renamingTab?.title ?? ""}
          placeholder="输入查询标签名称"
          maxLength={100}
          onChange={(event) => setRenamingTab((prev) => (prev ? { ...prev, title: event.target.value } : null))}
          onPressEnter={() => {
            if (renamingTab) renameQueryTab(renamingTab.id, renamingTab.title);
            setRenamingTab(null);
          }}
        />
      </Modal>
      <Modal
        open={Boolean(inspectingCell)}
        title={inspectingCell ? `单元格详情 · 第 ${inspectingCell.rowIndex} 行 · ${inspectingCell.column}${inspectingCell.isJson ? " (JSON)" : ""}` : "单元格详情"}
        width={680}
        footer={
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
            <button
              type="button"
              className="ant-btn ant-btn-default"
              onClick={() => {
                if (!inspectingCell) return;
                void copyTextWithFallback(inspectingCell.text).then(
                  () => message.success("已复制单元格内容"),
                  () => message.error("复制失败"),
                );
              }}
            >
              复制内容
            </button>
            <button
              type="button"
              className="ant-btn ant-btn-primary"
              onClick={() => setInspectingCell(null)}
            >
              关闭
            </button>
          </div>
        }
        onCancel={() => setInspectingCell(null)}
      >
        <pre className="wb-cell-inspector-pre">{inspectingCell?.text ?? ""}</pre>
      </Modal>
      {contextMenuPos && createPortal(
              <div
                ref={resultMenuRef}
                style={{
                  position: "fixed",
                  left: Math.max(4, contextMenuPos.x),
                  top: Math.max(4, contextMenuPos.y),
                  zIndex: 3200,
                  background: "var(--wb-bg-surface, #ffffff)",
                  border: "1px solid var(--wb-border, #d8dee6)",
                  borderRadius: 6,
                  boxShadow: "0 6px 20px rgba(15, 23, 42, 0.16)",
                }}
              >
                <CopyContextMenu
                  hasSelection={selectedCells.size > 0}
                  selectionStats={calculateSelectionStats(
                    result && selectedCells.size > 0
                      ? getSelectedData(result.rows, result.columns)
                      : []
                  )}
                  onCopy={(fmt) => { setContextMenuPos(null); void handleCopy(fmt); }}
                  onCopyWithHeaders={() => { setContextMenuPos(null); void handleCopyWithHeaders(); }}
                  onCopyHeadersOnly={() => { setContextMenuPos(null); void handleCopyHeadersOnly(); }}
                  onCopyCell={() => { setContextMenuPos(null); void handleCopyCell(); }}
                  onCopyRow={() => { setContextMenuPos(null); void handleCopyRow(); }}
                  onCopyColumn={(withHeader) => { setContextMenuPos(null); void handleCopyColumn(withHeader); }}
                  onCopyColumnName={() => { setContextMenuPos(null); void handleCopyColumnName(); }}
                  onSelectAll={() => { setContextMenuPos(null); selectAll(); }}
                  contextCell={contextMenuCell ?? undefined}
                />
              </div>,
              document.body,
            )}
            {selectedCells.size > 0 && (
              <div className="wb-selection-bar">
                <span>已选择 {selectedCells.size} 个单元格</span>
                <span className="wb-selection-hint">单击表头选整列（Ctrl/Shift 多选）| Ctrl+C 复制 | Ctrl+Shift+C 含表头复制 | 右键更多</span>
                <span className="wb-selection-actions">
                  <button type="button" onClick={() => void handleCopy('plain')}>复制数据</button>
                  <button type="button" onClick={() => void handleCopyWithHeaders()}>复制表头+数据</button>
                  <button type="button" onClick={() => void handleCopyHeadersOnly()}>仅复制表头</button>
                  <button type="button" onClick={selectAll}>全选</button>
                  <button type="button" onClick={clearSelection}>清除选择</button>
                </span>
              </div>
            )}
          </div>
        </section>
      </div>
      {(aiOpen || aiMounted) && <AiAssistantPanel
        open={aiOpen}
        connectionId={connectionId}
        profileId={profileId}
        connectionName={activeConnection ? `${activeConnection.name}${databaseLabel ? ` / ${databaseLabel}` : ""}` : undefined}
        engine={activeConnection?.engine}
        connections={connections.filter((c) => c.engine !== "mongodb")}
        onConnectionChange={(id) => patchActive({ connectionId: id, databaseScope: undefined, schema: "", inspected: undefined, columns: [], result: undefined, error: undefined })}
        database={canSwitchDatabase ? databaseLabel : undefined}
        databases={canSwitchDatabase ? databaseNames : undefined}
        onDatabaseChange={canSwitchDatabase ? (name) => { void openDatabase(name, false); } : undefined}
        schema={schema}
        schemas={schemas}
        sql={sql}
        selectedSql={sql}
        settingsRevision={aiSettingsRevision}
        onClose={() => setAiOpen(false)}
        onOpenSettings={() => window.dispatchEvent(new CustomEvent("db-studio:open-ai-settings"))}
        onInsertSql={insertSql}
      />}
      {historyOpen && <QueryHistoryDrawer
        open={historyOpen} sql={sql}
        connection={activeConnection}
        connections={connections}
        onClose={() => setHistoryOpen(false)} onRestore={restoreQuerySource}
      />}
      {editingTable && <TableDataEditorModal {...editingTable} onClose={() => setEditingTable(undefined)} />}
      <Suspense fallback={null}>
        {activeConnection && activeConnection.engine !== "mongodb" && <DatabaseObjectSearchModal
          open={objectSearchOpen}
          connectionId={connectionId}
          connectionName={`${activeConnection.name} · ${databaseLabel}`}
          schemas={schemas}
          currentSchema={schema}
          initialSchema={objectSearchSchema}
          schemasLoading={schemasLoading}
          schemasError={schemasError}
          onClose={() => setObjectSearchOpen(false)}
          onOpenTable={(table) => {
            setObjectSearchOpen(false);
            const sqlText = buildTablePreviewSql(activeConnection.engine, table.schema, table.name);
            const queryId = openQuery({ title: table.name, sql: sqlText, schema: table.schema });
            void runQuery(sqlText, queryId);
          }}
        />}
        {backup && <BackupPanel open connectionId={backup.connectionId} connectionName={backup.name}
          initialSchema={backup.schema} initialTab={backup.tab} onClose={() => setBackup(undefined)} />}
        {designer && <TableDesignerPanel open activeId={designer.connectionId} initialSchema={designer.schema} initialTable={designer.table}
          scopedConnection={designer.scopedConnection} onClose={() => setDesigner(undefined)} onApplied={refreshMetadata} />}
        {transferSource && <TableTransferModal open
          sourceConnectionId={transferSource.connectionId}
          sourceConnectionName={transferSource.name}
          sourceTable={transferSource.table}
          connections={connections}
          onClose={() => setTransferSource(undefined)}
          onTransfer={(target) => window.dbStudio.database.transferTable(transferSource.connectionId, {
            targetConnectionId: target.connectionId,
            sourceTable: transferSource.table.name,
            sourceSchema: transferSource.table.schema,
            targetTable: target.table,
            targetSchema: target.schema,
            columnMappings: target.columnMappings,
          })}
        />}
      </Suspense>
      {spatialOpen && <PanelErrorBoundary onReset={() => setSpatialOpen(false)}>
        <SpatialResultPanel
          open={spatialOpen}
          scoreLabels={geoMatches}
          result={graphSpatialResult ?? result}
          sql={sql}
          connectionId={connectionId}
          executedSql={activeStatementResult?.sql ?? activeQuery?.executedSql ?? sql}
          executedParameters={activeStatementResult ? [] : (activeQuery?.executedParameters ?? [])}
          onClose={() => setSpatialOpen(false)}
          canSaveLayer={activeConnection?.engine === "postgres"}
          onSaveLayer={saveSpatialQueryLayer}
        />
      </PanelErrorBoundary>}
      {activeConnection && <QueryBuilderModal
        open={queryBuilderOpen}
        connectionId={connectionId}
        engine={activeConnection.engine}
        schema={schema}
        tables={tables}
        onCancel={() => setQueryBuilderOpen(false)}
        onApply={(sqlText) => patchActive({ sql: sqlText, result: undefined, error: undefined })}
      />}
      {spatialProcessingSource && <PostgisProcessingModal
        open
        connectionId={spatialProcessingSource.connectionId}
        schema={spatialProcessingSource.schema}
        table={spatialProcessingSource.table}
        tables={tables}
        onCancel={() => setSpatialProcessingSource(undefined)}
        onGenerate={(sqlText) => openQuery({
          schema: spatialProcessingSource.schema,
          title: `空间分析 · ${spatialProcessingSource.table}`,
          sql: sqlText,
        })}
      />}
      <Modal
        open={exportResultOpen}
        title={result?.preview ? "导出当前预览结果" : "导出查询结果"}
        width={460}
        okText="选择路径并导出"
        cancelText="取消"
        onCancel={() => setExportResultOpen(false)}
        onOk={async () => {
          if (!result) return;
          try {
            const exportTarget = result.deferredLargeValues && result.resultId
              ? ((await window.dbStudio.database.getCachedResult(result.resultId)) ?? result)
              : result;
            if (exportResultFormat === "json") {
              const content = `${JSON.stringify({ columns: exportTarget.columns, rows: exportTarget.rows, rowCount: exportTarget.rowCount }, null, 2)}\n`;
              const savedPath = await window.dbStudio.files.saveResult("json", content);
              if (savedPath) {
                message.success(`已导出 ${exportTarget.rows.length} 行至 ${savedPath}`);
                setExportResultOpen(false);
              }
              return;
            }
            const delimiter = resolveDelimiter(exportResultDelimiter);
            savePreferredDelimiter(delimiter);
            const ext = extensionForDelimiter(delimiter);
            const content = `\uFEFF${queryResultToCsv(exportTarget, {
              delimiter,
              includeHeader: exportResultIncludeHeader,
            })}\n`;
            const savedPath = await window.dbStudio.files.saveResult(ext, content);
            if (savedPath) {
              message.success(`已导出 ${exportTarget.rows.length} 行至 ${savedPath}`);
              setExportResultOpen(false);
            }
          } catch (cause) {
            message.error(cause instanceof Error ? cause.message : String(cause));
          }
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 14, marginTop: 8 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div style={{ fontSize: 12, fontWeight: 500, color: "#334155" }}>导出格式</div>
            <div style={{ display: "flex", gap: 6 }}>
              {([
                { value: "text", label: "分隔符文本 (CSV / TSV / TXT)" },
                { value: "json", label: "JSON" },
              ] as const).map((item) => {
                const active = exportResultFormat === item.value;
                return (
                  <button
                    key={item.value}
                    type="button"
                    onClick={() => setExportResultFormat(item.value)}
                    style={{
                      height: 26,
                      padding: "0 10px",
                      borderRadius: 4,
                      fontSize: 12,
                      cursor: "pointer",
                      border: active ? "1px solid #1677ff" : "1px solid #d8dee6",
                      background: active ? "#e9f1ff" : "#ffffff",
                      color: active ? "#0958d9" : "#202b38",
                      fontWeight: active ? 600 : 400,
                    }}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>
          </div>
          {exportResultFormat === "text" && (
            <>
              <TextDelimiterPicker
                value={exportResultDelimiter}
                onChange={setExportResultDelimiter}
                hint="包含 WKT 坐标逗号时推荐选择制表符 (Tab) 或竖线 (|)；若仍使用逗号，含逗号的字段会自动用双引号包裹。"
              />
              <Checkbox
                checked={exportResultIncludeHeader}
                onChange={(event) => setExportResultIncludeHeader(event.target.checked)}
              >
                首行包含列名（表头）
              </Checkbox>
            </>
          )}
        </div>
      </Modal>
      <Modal
        open={explainOpen}
        title={activeConnection ? `执行计划 — ${activeConnection.engine.toUpperCase()}` : "执行计划"}
        width={760}
        className="wb-surface"
        footer={null}
        onCancel={() => setExplainOpen(false)}
      >
        {explainLoading ? (
          <div style={{ padding: 16 }}>正在获取执行计划…</div>
        ) : explainError ? (
          <div className="wb-error">{explainError}</div>
        ) : explainPlan ? (
          <div style={{ display: "grid", gap: 10 }}>
            <div style={{ fontSize: 13, fontWeight: 600 }}>{explainPlan.summary}</div>
            {explainPlan.warnings.length > 0 && (
              <div style={{ background: "#fffbe6", border: "1px solid #ffe58f", borderRadius: 6, padding: "6px 10px", fontSize: 12 }}>
                {explainPlan.warnings.map((w, i) => <div key={i}>⚠ {w}</div>)}
              </div>
            )}
            <div style={{ maxHeight: 280, overflowY: "auto", border: "1px solid var(--wb-border, #d9d9d9)", borderRadius: 6, padding: 8, fontFamily: "monospace", fontSize: 12 }}>
              {(() => {
                const renderNode = (node: ExplainNode, depth: number, key: string): ReactNode => (
                  <div key={key} style={{ paddingLeft: depth * 16, marginBottom: 4 }}>
                    <div>
                      <strong>{node.operation}</strong>
                      {node.relation ? ` on ${node.relation}` : ""}
                      {node.estimatedRows !== undefined ? ` · rows≈${node.estimatedRows}` : ""}
                      {node.totalCost !== undefined ? ` · cost=${node.totalCost.toFixed(2)}` : ""}
                      {node.warning ? <span style={{ color: "#cf1322", marginLeft: 6 }}>[{node.warning}]</span> : null}
                    </div>
                    {node.children.map((child, idx) => renderNode(child, depth + 1, `${key}-${idx}`))}
                  </div>
                );
                return explainPlan.rootNodes.map((n, i) => renderNode(n, 0, `root-${i}`));
              })()}
            </div>
            <details>
              <summary style={{ cursor: "pointer", fontSize: 12 }}>查看原始输出</summary>
              <pre style={{ maxHeight: 180, overflow: "auto", fontSize: 11, marginTop: 6 }}>{explainPlan.rawText}</pre>
            </details>
          </div>
        ) : null}
      </Modal>
      <Modal
        open={sessionOpen}
        title={activeConnection ? `活动会话监控 — ${activeConnection.name}` : "活动会话监控"}
        width={920}
        className="wb-surface"
        footer={null}
        onCancel={() => setSessionOpen(false)}
      >
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 8 }}>
          <span style={{ fontSize: 12, opacity: 0.8 }}>
            {sessionResult ? `共 ${sessionResult.rows.length} 条会话` : "尚未加载"}
          </span>
          <button
            type="button"
            className="ant-btn ant-btn-sm"
            disabled={sessionLoading || !activeConnection}
            onClick={async () => {
              if (!activeConnection) return;
              const listSql = buildListSessionsSql(activeConnection.engine);
              if (!listSql) return;
              setSessionLoading(true);
              setSessionError(null);
              try {
                const data = await window.dbStudio.database.query(activeConnection.id, listSql, [], crypto.randomUUID(), { deferLargeCells: true });
                setSessionResult(data);
              } catch (cause) {
                setSessionError(cause instanceof Error ? cause.message : String(cause));
              } finally {
                setSessionLoading(false);
              }
            }}
          >
            {sessionLoading ? "刷新中…" : "刷新"}
          </button>
        </div>
        {sessionError ? (
          <div className="wb-error">{sessionError}</div>
        ) : sessionResult ? (
          <div style={{ maxHeight: 420, overflow: "auto" }}>
            <WbDataTable
              rowKey="key"
              size="small"
              pagination={false}
              columns={[
                ...sessionResult.columns.map((col) => ({
                  title: col,
                  dataIndex: col,
                  key: col,
                  ellipsis: true,
                })),
                ...(activeConnection && getCommercialCapabilities(activeConnection.engine).supportsKillQuery && buildKillSessionSql(activeConnection.engine, "1") ? [{
                  title: "操作",
                  key: "__kill",
                  width: 72,
                  render: (_: unknown, row: Record<string, unknown>) => {
                    const pid = extractSessionId(row);
                    if (!pid) return null;
                    return (
                      <button
                        type="button"
                        className="ant-btn ant-btn-sm ant-btn-dangerous"
                        onClick={() => {
                          if (!activeConnection) return;
                          const killSql = buildKillSessionSql(activeConnection.engine, pid);
                          if (!killSql) {
                            message.warning("当前引擎不支持通过 SQL 直接终止此会话");
                            return;
                          }
                          Modal.confirm({
                            title: `终止会话 ${pid}？`,
                            content: `将执行：${killSql}`,
                            okText: "终止",
                            okButtonProps: { danger: true },
                            cancelText: "取消",
                            onOk: async () => {
                              try {
                                await window.dbStudio.database.query(activeConnection.id, killSql, [], crypto.randomUUID(), { deferLargeCells: true });
                                message.success(`已发送终止指令：${pid}`);
                                const listSql = buildListSessionsSql(activeConnection.engine);
                                if (listSql) {
                                  const refreshed = await window.dbStudio.database.query(activeConnection.id, listSql, [], crypto.randomUUID(), { deferLargeCells: true });
                                  setSessionResult(refreshed);
                                }
                              } catch (cause) {
                                message.error(cause instanceof Error ? cause.message : String(cause));
                              }
                            },
                          });
                        }}
                      >
                        终止
                      </button>
                    );
                  },
                }] : []),
              ]}
              dataSource={sessionResult.rows.map((row, idx) => ({ ...row, key: String(idx) }))}
            />
          </div>
        ) : (
          <div style={{ padding: 16 }}>正在加载会话列表…</div>
        )}
      </Modal>
    </WbWorkbench>
  );
}
