import { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  AutoComplete,
  Button,
  Checkbox,
  Divider,
  Input,
  InputNumber,
  Modal,
  Popconfirm,
  Segmented,
  Select,
  Space,
  Switch,
  Table,
  Tabs,
  Tag,
  Tooltip,
  message,
} from "antd";
import type { EncodingIssue, GisDatasetInfo } from "@db-studio/gis";
import type { DatabaseEngine, TableInfo } from "@db-studio/shared";
import {
  CheckCircle2,
  Database,
  FilePlus2,
  FileUp,
  FolderOpen,
  Hand,
  Image as ImageIcon,
  Magnet,
  MousePointer,
  Move,
  Pencil,
  Plus,
  Redo2,
  RefreshCw,
  Save,
  SearchCode,
  Sliders,
  Trash2,
  Undo2,
  Upload,
  Wrench,
} from "lucide-react";
import GisEditMap from "./GisEditMap";
import GisGeorefPanel from "./GisGeorefPanel";
import {
  addFeatureState,
  addGcpAndStartMapPickState,
  addGcpState,
  adjustEdgeState,
  applyWriteBackResultState,
  assignMapPointToPickingGcpState,
  buildExportLayerInput,
  buildWriteBackInput,
  canWriteBackSession,
  createLoadedLayerEditorState,
  createNewLayerEditorState,
  deleteFeatureState,
  deleteGcpState,
  deleteVertexState,
  fitExtentToGeorefState,
  fitExtentToLayerState,
  getEditDiffSummary,
  insertVertexState,
  moveFeatureState,
  moveVertexState,
  redoState,
  repairFeatureGeometryState,
  selectFeatureState,
  selectVertexState,
  setGeorefModeState,
  setGeorefOverlayState,
  setReferenceImageState,
  setSnapConfigState,
  setToolModeState,
  switchLayerCrsState,
  undoState,
  updateAttributesState,
  updateFieldSchemaState,
  updateGcpState,
  validateEditGeometry,
  validateFieldSchema,
  type EditFeature,
  type EditFieldDef,
  type EditGeometryType,
  type FieldDataType,
  type GisEditToolMode,
  type GisEditorState,
} from "./gis-edit-state";
import { PICKER_TABLE_LIMIT } from "./table-listing-limits";
import RemoteTableSelect from "./RemoteTableSelect";

export interface EditConnectionChoice {
  id: string;
  name: string;
  engine: DatabaseEngine;
  database?: string;
  user?: string;
}

interface GisEditWorkspaceProps {
  connections: EditConnectionChoice[];
}

const EXPORT_FORMATS = [
  { value: ".gpkg", label: "GeoPackage" },
  { value: ".geojson", label: "GeoJSON" },
  { value: ".shp", label: "Shapefile" },
  { value: ".kml", label: "KML" },
  { value: ".tab", label: "MapInfo TAB" },
  { value: ".mif", label: "MapInfo MIF/MID" },
  { value: ".sqlite", label: "SpatiaLite" },
  { value: ".gml", label: "GML" },
  { value: ".gpx", label: "GPX" },
  { value: ".fgb", label: "FlatGeobuf" },
  { value: ".parquet", label: "GeoParquet" },
  { value: ".arrow", label: "GeoArrow" },
  { value: ".geojsonl", label: "GeoJSON Lines" },
  { value: ".jsonfg", label: "OGC JSON-FG" },
  { value: ".gdb", label: "FileGDB" },
];

const CRS_PRESETS = [
  { value: "EPSG:4326", label: "EPSG:4326 (WGS 84 经纬度)" },
  { value: "EPSG:4490", label: "EPSG:4490 (CGCS2000 经纬度)" },
  { value: "EPSG:3857", label: "EPSG:3857 (Web Mercator)" },
  { value: "EPSG:4547", label: "EPSG:4547 (CGCS2000 3度带 114E)" },
  { value: "EPSG:32650", label: "EPSG:32650 (WGS 84 / UTM 50N)" },
];

const FIELD_TYPES: Array<{ value: FieldDataType; label: string }> = [
  { value: "String", label: "文本 (String)" },
  { value: "Integer", label: "整数 (Integer)" },
  { value: "Integer64", label: "长整型 (Integer64)" },
  { value: "Real", label: "浮点 (Real)" },
  { value: "Boolean", label: "布尔 (Boolean)" },
  { value: "Date", label: "日期 (Date)" },
  { value: "DateTime", label: "日期时间 (DateTime)" },
];

export const EDITOR_ENCODING_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "", label: "自动检测（由文件元数据或属性样本推断）" },
  { value: "UTF-8", label: "UTF-8 · Unicode" },
  { value: "CP936", label: "GBK / GB2312 · 简体中文 (CP936)" },
  { value: "GB18030", label: "GB18030 · 简体中文" },
  { value: "CP950", label: "Big5 · 繁体中文 (CP950)" },
  { value: "CP932", label: "Shift-JIS · 日文 (CP932)" },
  { value: "CP949", label: "EUC-KR · 韩文 (CP949)" },
  { value: "ISO-8859-1", label: "ISO-8859-1 · 西欧 / Latin-1" },
  { value: "CP1252", label: "Windows-1252 (CP1252)" },
  { value: "UTF-16LE", label: "UTF-16LE" },
];

export interface VectorFilePickState {
  open: boolean;
  filePath: string;
  layers: string[];
  selectedLayer: string;
  sourceEncoding: string;
  inspectedEncoding: string;
  acceptGarbledText: boolean;
  detectedEncodingSummary: string;
  encodingIssue?: EncodingIssue;
  errorMessage?: string;
}

export interface ParsedVectorEncodingError {
  isEncodingError: boolean;
  isGarbledBlocked: boolean;
  message: string;
  encodingIssue?: EncodingIssue;
}

export function createInitialVectorFilePickState(): VectorFilePickState {
  return {
    open: false,
    filePath: "",
    layers: [],
    selectedLayer: "",
    sourceEncoding: "",
    inspectedEncoding: "",
    acceptGarbledText: false,
    detectedEncodingSummary: "未识别",
  };
}

export function formatDetectedEncodingSummary(encoding?: GisDatasetInfo["encoding"]): string {
  if (!encoding) return "未识别";
  const name = encoding.detectedEncoding ?? encoding.declaredEncoding;
  if (!name) return "未能识别，建议手动指定源编码";
  if (encoding.source === "heuristic" && typeof encoding.confidence === "number") {
    return `${name} · 启发式推断（置信度 ${Math.round(encoding.confidence * 100)}%）`;
  }
  return `${name} · ${encoding.source}`;
}

export function buildEditLoadFileOptions(input: {
  sourceLayer?: string;
  sourceEncoding?: string;
  acceptGarbledText?: boolean;
}): {
  sourceLayer?: string;
  sourceEncoding?: string;
  acceptGarbledText?: boolean;
} {
  const sourceLayer = input.sourceLayer?.trim();
  const sourceEncoding = input.sourceEncoding?.trim();
  return {
    ...(sourceLayer ? { sourceLayer } : {}),
    ...(sourceEncoding ? { sourceEncoding } : {}),
    ...(input.acceptGarbledText ? { acceptGarbledText: true } : {}),
  };
}

export function hasPendingEncodingChange(
  state: Pick<VectorFilePickState, "sourceEncoding" | "inspectedEncoding">,
): boolean {
  return state.sourceEncoding.trim() !== state.inspectedEncoding.trim();
}

export function canSubmitVectorFilePick(
  state: Pick<
    VectorFilePickState,
    "filePath" | "layers" | "selectedLayer" | "sourceEncoding" | "inspectedEncoding" | "acceptGarbledText" | "encodingIssue"
  >,
): boolean {
  if (!state.filePath.trim()) return false;
  if (state.layers.length > 0 && !state.selectedLayer.trim()) return false;
  if (state.encodingIssue && !state.acceptGarbledText && !hasPendingEncodingChange(state)) {
    return false;
  }
  return true;
}

function isEncodingIssueShape(value: unknown): value is EncodingIssue {
  if (!value || typeof value !== "object") return false;
  const obj = value as Record<string, unknown>;
  return (
    obj.code === "garbled-text-blocked"
    && (obj.status === "uncertain" || obj.status === "irrecoverable")
    && Array.isArray(obj.fields)
    && Array.isArray(obj.samples)
    && typeof obj.message === "string"
  );
}

export function parseVectorLoadEncodingError(
  error: unknown,
  context?: { layer?: string; datasetEncodingIssue?: EncodingIssue },
): ParsedVectorEncodingError {
  const errObj = error && typeof error === "object" ? (error as Record<string, unknown>) : undefined;
  const rawMessage = error instanceof Error
    ? error.message
    : typeof error === "string"
      ? error
      : typeof errObj?.message === "string"
        ? errObj.message
        : "";
  const structuredIssue = isEncodingIssueShape(errObj?.encodingIssue)
    ? errObj.encodingIssue
    : isEncodingIssueShape(errObj?.issue)
      ? errObj.issue
      : context?.datasetEncodingIssue;

  const isGarbledBlocked = Boolean(structuredIssue)
    || errObj?.code === "garbled-text-blocked"
    || /garbled[- ]text[- ]blocked|Detected\s+\d+\s+garbled text sample|Detected garbled text in layers|irreversible replacement artifacts|ambiguous repairs|乱码/i.test(rawMessage);

  const isEncodingError = isGarbledBlocked
    || /(encoding|utf-?8|utf-?16|utf-?32|cp936|cp950|cp932|cp949|cp125[0-8]|gbk|gb18030|gb2312|big5|shift[_-]?jis|euc[_-]?kr|iso-8859|latin-?1|iconv|invalid byte sequence|charset|乱码|编码)/i.test(rawMessage);

  let encodingIssue = structuredIssue;
  if (!encodingIssue && isGarbledBlocked) {
    const isIrrecoverable = /irreversible|irrecoverable|replacement artifacts|不可.*恢复/i.test(rawMessage);
    encodingIssue = {
      code: "garbled-text-blocked",
      ...(context?.layer ? { layer: context.layer } : {}),
      status: isIrrecoverable ? "irrecoverable" : "uncertain",
      fields: [],
      samples: [],
      message: rawMessage || "检测到无法自动恢复的乱码文本，请手动指定源编码或确认按原样继续加载。",
    };
  }

  return {
    isEncodingError,
    isGarbledBlocked,
    message: rawMessage || encodingIssue?.message || "矢量文件字符编码解析失败。",
    ...(encodingIssue ? { encodingIssue } : {}),
  };
}

export type EditorMutationResult =
  | { ok: true; state: GisEditorState }
  | { ok: false; error: string };

export function executeSyncEditorMutation(
  stateRef: { current: GisEditorState },
  commit: (next: GisEditorState) => void,
  mutator: (prev: GisEditorState) => GisEditorState,
  errorFallback: string,
  onError?: (msg: string) => void,
): EditorMutationResult {
  try {
    const next = mutator(stateRef.current);
    stateRef.current = next;
    commit(next);
    return { ok: true, state: next };
  } catch (err) {
    const msg = err instanceof Error && err.message.trim() ? err.message : errorFallback;
    onError?.(msg);
    return { ok: false, error: msg };
  }
}

const MULTI_DB_ENGINES = new Set<DatabaseEngine>(["postgres", "mysql", "mariadb", "sqlserver"]);

function withExtension(pathVal: string, ext: string): string {
  const sep = Math.max(pathVal.lastIndexOf("/"), pathVal.lastIndexOf("\\"));
  const dot = pathVal.lastIndexOf(".");
  return dot > sep + 1 ? `${pathVal.slice(0, dot)}${ext}` : `${pathVal}${ext}`;
}

function useScopedConnection(
  profileId: string | undefined,
  connections: EditConnectionChoice[],
) {
  const conn = connections.find((c) => c.id === profileId);
  const canSwitch = Boolean(conn && MULTI_DB_ENGINES.has(conn.engine));
  const [databases, setDatabases] = useState<string[]>([]);
  const [scope, setScope] = useState<{ profileId: string; database: string; connectionId: string }>();

  useEffect(() => {
    if (!profileId || !canSwitch) {
      setDatabases([]);
      setScope(undefined);
      return;
    }
    let cancelled = false;
    const defaultDb = conn?.database ?? "";
    setDatabases(defaultDb ? [defaultDb] : []);
    setScope(defaultDb ? { profileId, database: defaultDb, connectionId: profileId } : undefined);
    void window.dbStudio.database.databases(profileId).then((names) => {
      if (cancelled) return;
      const merged = [...new Set([defaultDb, ...(Array.isArray(names) ? names : [])].filter(Boolean))];
      setDatabases(merged);
      if (!defaultDb && merged[0]) {
        setScope({ profileId, database: merged[0], connectionId: profileId });
      }
    }).catch(() => undefined);
    return () => { cancelled = true; };
  }, [profileId, canSwitch, conn?.database]);

  const selectDatabase = async (dbName: string) => {
    if (!profileId) return;
    if (dbName === conn?.database) {
      setScope({ profileId, database: dbName, connectionId: profileId });
      return;
    }
    try {
      const scopedId = await window.dbStudio.database.openScope(profileId, dbName);
      setScope({ profileId, database: dbName, connectionId: scopedId });
    } catch (err) {
      message.error(err instanceof Error ? err.message : "切换数据库失败");
    }
  };

  const activeScope = scope && scope.profileId === profileId ? scope : undefined;
  return {
    conn,
    canSwitch,
    databases,
    database: activeScope?.database ?? conn?.database ?? databases[0] ?? "",
    effectiveConnectionId: activeScope?.connectionId ?? profileId,
    selectDatabase,
  };
}

const EDIT_DRAFT_STORAGE_KEY = "db-studio:gis-edit-draft:v1";
const EDIT_DRAFT_MAX_BYTES = 4 * 1024 * 1024;

interface EditDraftPayload {
  layerName: string;
  geometryType: EditGeometryType;
  crs: string;
  fields: EditFieldDef[];
  features: EditFeature[];
}

function readEditDraft(): EditDraftPayload | null {
  try {
    const raw = window.localStorage.getItem(EDIT_DRAFT_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<EditDraftPayload>;
    if (
      typeof parsed.layerName === "string"
      && typeof parsed.geometryType === "string"
      && typeof parsed.crs === "string"
      && Array.isArray(parsed.fields)
      && Array.isArray(parsed.features)
    ) {
      return parsed as EditDraftPayload;
    }
    return null;
  } catch {
    return null;
  }
}

function clearEditDraft(): void {
  try {
    window.localStorage.removeItem(EDIT_DRAFT_STORAGE_KEY);
  } catch {
    // ignore storage errors
  }
}

export default function GisEditWorkspace({ connections }: GisEditWorkspaceProps) {
  const [hasActiveLayer, setHasActiveLayer] = useState(false);
  const [showInspector, setShowInspector] = useState(false);
  const [pendingDraft, setPendingDraft] = useState<EditDraftPayload | null>(() => readEditDraft());
  const [draftSaved, setDraftSaved] = useState(false);
  const [state, setState] = useState<GisEditorState>(() => {
    const init = createNewLayerEditorState({
      layerName: "edit_layer",
      geometryType: "Polygon",
      crs: "EPSG:4326",
      fields: [
        { name: "name", dataType: "String", nullable: true },
        { name: "category", dataType: "String", nullable: true },
      ],
    });
    return setToolModeState(init, "pan");
  });
  const latestStateRef = useRef<GisEditorState>(state);
  useEffect(() => {
    latestStateRef.current = state;
  }, [state]);

  function commitEditorState(next: GisEditorState) {
    setHasActiveLayer(true);
    latestStateRef.current = next;
    setState(next);
  }

  function applyEditorMutation(
    mutator: (prev: GisEditorState) => GisEditorState,
    errorFallback: string,
  ): EditorMutationResult {
    return executeSyncEditorMutation(
      latestStateRef,
      setState,
      mutator,
      errorFallback,
      (msg) => {
        message.error(msg);
      },
    );
  }

  const [inspectorTab, setInspectorTab] = useState<"attributes" | "georef" | "schema">("attributes");
  const [busy, setBusy] = useState(false);

  // New Layer Modal
  const [newLayerOpen, setNewLayerOpen] = useState(false);
  const [newLayerName, setNewLayerName] = useState("new_layer");
  const [newLayerGeomType, setNewLayerGeomType] = useState<EditGeometryType>("Polygon");
  const [newLayerCrs, setNewLayerCrs] = useState("EPSG:4326");
  const [newLayerFields, setNewLayerFields] = useState<EditFieldDef[]>([
    { name: "name", dataType: "String", nullable: true },
  ]);

  // Open Vector File Layer & Encoding Recovery Modal (both single-layer and multi-layer files)
  const [filePickModal, setFilePickModal] = useState<VectorFilePickState>(createInitialVectorFilePickState);

  // Load DB Table Modal
  const [dbTableOpen, setDbTableOpen] = useState(false);
  const [dbTableConnId, setDbTableConnId] = useState<string | undefined>(connections[0]?.id);
  const dbTableScope = useScopedConnection(dbTableConnId, connections);
  const [dbTables, setDbTables] = useState<TableInfo[]>([]);
  const [dbSelectedTable, setDbSelectedTable] = useState<string>("");
  const [dbTableGeomCol, setDbTableGeomCol] = useState<string>("");

  // Load DB Query Modal
  const [dbQueryOpen, setDbQueryOpen] = useState(false);
  const [dbQueryConnId, setDbQueryConnId] = useState<string | undefined>(connections[0]?.id);
  const dbQueryScope = useScopedConnection(dbQueryConnId, connections);
  const [dbQuerySql, setDbQuerySql] = useState("SELECT * FROM public.my_table LIMIT 500");
  const [dbQueryGeomCol, setDbQueryGeomCol] = useState("");

  // Export File Modal
  const [exportOpen, setExportOpen] = useState(false);
  const [exportFormat, setExportFormat] = useState(".gpkg");
  const [exportPath, setExportPath] = useState("");
  const [exportLayerName, setExportLayerName] = useState("");
  const [exportTargetCrs, setExportTargetCrs] = useState("");
  const [exportTargetEncoding, setExportTargetEncoding] = useState("");

  // Save as New DB Table Modal
  const [saveNewOpen, setSaveNewOpen] = useState(false);
  const [saveNewConnId, setSaveNewConnId] = useState<string | undefined>(connections[0]?.id);
  const saveNewScope = useScopedConnection(saveNewConnId, connections);
  const [saveNewSchema, setSaveNewSchema] = useState("");
  const [saveNewSchemas, setSaveNewSchemas] = useState<string[]>([]);
  const [saveNewTable, setSaveNewTable] = useState("");
  const [saveNewGeomCol, setSaveNewGeomCol] = useState("geom");
  const [saveNewSrid, setSaveNewSrid] = useState<number>(4326);
  const [saveNewOverwrite, setSaveNewOverwrite] = useState(false);
  const [saveNewSpatialIndex, setSaveNewSpatialIndex] = useState(true);

  // Schema editor draft
  const [schemaDraftFields, setSchemaDraftFields] = useState<EditFieldDef[]>(state.session.fields);
  useEffect(() => {
    setSchemaDraftFields(state.session.fields.map((f) => ({ ...f })));
  }, [state.version, state.session.fields]);

  useEffect(() => {
    if (!dbTableConnId && connections[0]) setDbTableConnId(connections[0].id);
    if (!dbQueryConnId && connections[0]) setDbQueryConnId(connections[0].id);
    if (!saveNewConnId && connections[0]) setSaveNewConnId(connections[0].id);
  }, [connections, dbTableConnId, dbQueryConnId, saveNewConnId]);

  useEffect(() => {
    if (!saveNewOpen || !saveNewScope.effectiveConnectionId) {
      setSaveNewSchemas([]);
      return;
    }
    let cancelled = false;
    void window.dbStudio.database.schemas(saveNewScope.effectiveConnectionId)
      .then((list) => {
        if (!cancelled) {
          const names = Array.isArray(list) ? list : [];
          setSaveNewSchemas(names);
          setSaveNewSchema((prev) => (prev.trim() ? prev : (names[0] ?? "")));
        }
      })
      .catch(() => {
        if (!cancelled) setSaveNewSchemas([]);
      });
    return () => { cancelled = true; };
  }, [saveNewOpen, saveNewScope.effectiveConnectionId]);

  useEffect(() => {
    if (!dbTableOpen || !dbTableScope.effectiveConnectionId) return;
    let cancelled = false;
    void window.dbStudio.database.tables(dbTableScope.effectiveConnectionId, undefined, { limit: PICKER_TABLE_LIMIT })
      .then((list) => {
        if (!cancelled) setDbTables(Array.isArray(list) ? list.filter((t) => t.type === "table") : []);
      })
      .catch((err) => {
        if (!cancelled) message.error(err instanceof Error ? err.message : "加载表清单失败");
      });
    return () => { cancelled = true; };
  }, [dbTableOpen, dbTableScope.effectiveConnectionId]);

  const diff = useMemo(() => getEditDiffSummary(state.session), [state.session, state.version]);
  const writeBackCheck = useMemo(() => canWriteBackSession(state.session), [state.session, state.version]);

  useEffect(() => {
    if (!hasActiveLayer) return;
    if (diff.totalChanges === 0) {
      setDraftSaved(false);
      clearEditDraft();
      return;
    }
    const timer = window.setTimeout(() => {
      try {
        const payload: EditDraftPayload = {
          layerName: state.session.layerName,
          geometryType: state.session.geometryType,
          crs: state.session.crs,
          fields: state.session.fields,
          features: state.session.features,
        };
        const json = JSON.stringify(payload);
        if (json.length <= EDIT_DRAFT_MAX_BYTES) {
          window.localStorage.setItem(EDIT_DRAFT_STORAGE_KEY, json);
          setDraftSaved(true);
        } else {
          setDraftSaved(false);
        }
      } catch {
        setDraftSaved(false);
      }
    }, 800);
    return () => window.clearTimeout(timer);
  }, [hasActiveLayer, diff.totalChanges, state.version, state.session]);
  const canUndo = state.session.undoStack.length > 0;
  const canRedo = state.session.redoStack.length > 0;

  const selectedFeature = state.selectedFeatureIndex !== null
    ? state.session.features[state.selectedFeatureIndex]
    : undefined;

  const selectedGeomCheck = useMemo(() => {
    if (!selectedFeature?.geometry) return null;
    return validateEditGeometry(selectedFeature.geometry, state.session.geometryType);
  }, [selectedFeature, state.session.geometryType]);

  // -------------------------------------------------------------------------
  // Actions: Source Loading & New Layer
  // -------------------------------------------------------------------------

  function handleCreateNewLayer() {
    try {
      validateFieldSchema(newLayerFields);
      const next = createNewLayerEditorState({
        layerName: newLayerName,
        geometryType: newLayerGeomType,
        crs: newLayerCrs,
        fields: newLayerFields,
        snapConfig: latestStateRef.current.snapConfig,
        preserveGeoref: latestStateRef.current.georef,
      });
      commitEditorState(next);
      setNewLayerOpen(false);
      message.success(`已新建编辑图层「${next.session.layerName}」`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "新建图层失败");
    }
  }

  async function tryFetchPreviewEncodingIssue(
    filePath: string,
    sourceLayer: string | undefined,
    sourceEncoding: string,
  ): Promise<EncodingIssue | undefined> {
    if (!sourceLayer) return undefined;
    try {
      const preview = await window.dbStudio.gis.preview(filePath, {
        sourceLayer,
        ...(sourceEncoding.trim() ? { sourceEncoding: sourceEncoding.trim() } : {}),
        limit: 20,
      });
      return preview.encodingIssue;
    } catch {
      return undefined;
    }
  }

  async function handleOpenVectorFileClick() {
    setBusy(true);
    let pickedPath = "";
    try {
      const filePath = await window.dbStudio.files.openVector();
      if (!filePath) return;
      pickedPath = filePath;
      const dataset = await window.dbStudio.gis.inspect(filePath);
      if (!dataset.layers.length) {
        message.error("未在该矢量文件中检测到有效图层");
        return;
      }
      const detectedEncodingSummary = formatDetectedEncodingSummary(dataset.encoding);
      const inspectIssue = dataset.encoding?.issue;

      if (dataset.layers.length === 1 && !inspectIssue) {
        const soleLayer = dataset.layers[0]!.name;
        try {
          const payload = await window.dbStudio.gis.editLoadFile(
            filePath,
            buildEditLoadFileOptions({ sourceLayer: soleLayer }),
          );
          commitEditorState(createLoadedLayerEditorState(payload, {
            sourceFilePath: filePath,
            snapConfig: latestStateRef.current.snapConfig,
            preserveGeoref: latestStateRef.current.georef,
          }));
          message.success(`已载入矢量图层「${payload.name}」（${payload.features.length} 要素）`);
          return;
        } catch (loadErr) {
          const parsed = parseVectorLoadEncodingError(loadErr, {
            layer: soleLayer,
            datasetEncodingIssue: inspectIssue,
          });
          if (!parsed.isEncodingError) {
            throw loadErr;
          }
          let resolvedIssue = parsed.encodingIssue;
          if (!resolvedIssue || resolvedIssue.samples.length === 0) {
            const previewIssue = await tryFetchPreviewEncodingIssue(filePath, soleLayer, "");
            if (previewIssue) resolvedIssue = previewIssue;
          }
          setFilePickModal({
            open: true,
            filePath,
            layers: [soleLayer],
            selectedLayer: soleLayer,
            sourceEncoding: "",
            inspectedEncoding: "",
            acceptGarbledText: false,
            detectedEncodingSummary,
            encodingIssue: resolvedIssue,
            errorMessage: parsed.message,
          });
          return;
        }
      }

      setFilePickModal({
        open: true,
        filePath,
        layers: dataset.layers.map((l) => l.name),
        selectedLayer: dataset.layers[0]!.name,
        sourceEncoding: "",
        inspectedEncoding: "",
        acceptGarbledText: false,
        detectedEncodingSummary,
        encodingIssue: inspectIssue,
        errorMessage: inspectIssue?.message,
      });
    } catch (err) {
      const parsed = parseVectorLoadEncodingError(err);
      if (pickedPath && parsed.isEncodingError) {
        setFilePickModal({
          open: true,
          filePath: pickedPath,
          layers: [],
          selectedLayer: "",
          sourceEncoding: "",
          inspectedEncoding: "",
          acceptGarbledText: false,
          detectedEncodingSummary: "未能识别，请手动指定源编码",
          encodingIssue: parsed.encodingIssue,
          errorMessage: parsed.message,
        });
      } else {
        message.error(err instanceof Error ? err.message : "打开矢量文件失败");
      }
    } finally {
      setBusy(false);
    }
  }

  async function handleReinspectFilePick(encodingOverride?: string) {
    if (!filePickModal.filePath) return;
    const nextEncoding = (encodingOverride ?? filePickModal.sourceEncoding).trim();
    setBusy(true);
    try {
      const dataset = await window.dbStudio.gis.inspect(
        filePickModal.filePath,
        nextEncoding ? { sourceEncoding: nextEncoding } : undefined,
      );
      if (!dataset.layers.length) {
        setFilePickModal((prev) => ({
          ...prev,
          inspectedEncoding: nextEncoding,
          detectedEncodingSummary: formatDetectedEncodingSummary(dataset.encoding),
          encodingIssue: dataset.encoding?.issue,
          errorMessage: "未在该矢量文件中检测到有效图层",
          acceptGarbledText: false,
        }));
        return;
      }
      const nextLayers = dataset.layers.map((l) => l.name);
      const nextLayer = nextLayers.includes(filePickModal.selectedLayer)
        ? filePickModal.selectedLayer
        : nextLayers[0]!;
      let resolvedIssue = dataset.encoding?.issue;
      if (!resolvedIssue && nextLayer) {
        resolvedIssue = await tryFetchPreviewEncodingIssue(filePickModal.filePath, nextLayer, nextEncoding);
      }
      setFilePickModal((prev) => ({
        ...prev,
        layers: nextLayers,
        selectedLayer: nextLayer,
        inspectedEncoding: nextEncoding,
        detectedEncodingSummary: formatDetectedEncodingSummary(dataset.encoding),
        encodingIssue: resolvedIssue,
        errorMessage: resolvedIssue?.message,
        acceptGarbledText: false,
      }));
    } catch (err) {
      const parsed = parseVectorLoadEncodingError(err, { layer: filePickModal.selectedLayer || undefined });
      setFilePickModal((prev) => ({
        ...prev,
        inspectedEncoding: nextEncoding,
        encodingIssue: parsed.encodingIssue,
        errorMessage: parsed.message,
        acceptGarbledText: false,
      }));
    } finally {
      setBusy(false);
    }
  }

  async function handleConfirmFilePick() {
    const trimmedEncoding = filePickModal.sourceEncoding.trim();
    if (filePickModal.encodingIssue && !filePickModal.acceptGarbledText && !hasPendingEncodingChange(filePickModal)) {
      message.warning("检测到乱码文本，请调整源文本编码或勾选「按原样继续加载（不可自动恢复）」后再试。");
      return;
    }

    setBusy(true);
    let targetLayer = filePickModal.selectedLayer || undefined;
    let currentIssue = filePickModal.encodingIssue;
    try {
      if (hasPendingEncodingChange(filePickModal) || filePickModal.layers.length === 0) {
        const dataset = await window.dbStudio.gis.inspect(
          filePickModal.filePath,
          trimmedEncoding ? { sourceEncoding: trimmedEncoding } : undefined,
        );
        if (!dataset.layers.length) {
          setFilePickModal((prev) => ({
            ...prev,
            inspectedEncoding: trimmedEncoding,
            detectedEncodingSummary: formatDetectedEncodingSummary(dataset.encoding),
            errorMessage: "未在该矢量文件中检测到有效图层",
          }));
          return;
        }
        const nextLayers = dataset.layers.map((l) => l.name);
        targetLayer = targetLayer && nextLayers.includes(targetLayer) ? targetLayer : nextLayers[0]!;
        currentIssue = dataset.encoding?.issue;
        const detectedSummary = formatDetectedEncodingSummary(dataset.encoding);
        if (currentIssue && !filePickModal.acceptGarbledText) {
          setFilePickModal((prev) => ({
            ...prev,
            layers: nextLayers,
            selectedLayer: targetLayer!,
            inspectedEncoding: trimmedEncoding,
            detectedEncodingSummary: detectedSummary,
            encodingIssue: currentIssue,
            errorMessage: currentIssue?.message,
            acceptGarbledText: false,
          }));
          return;
        }
        setFilePickModal((prev) => ({
          ...prev,
          layers: nextLayers,
          selectedLayer: targetLayer!,
          inspectedEncoding: trimmedEncoding,
          detectedEncodingSummary: detectedSummary,
          encodingIssue: currentIssue,
          errorMessage: undefined,
        }));
      }

      const payload = await window.dbStudio.gis.editLoadFile(
        filePickModal.filePath,
        buildEditLoadFileOptions({
          sourceLayer: targetLayer,
          sourceEncoding: trimmedEncoding,
          acceptGarbledText: filePickModal.acceptGarbledText,
        }),
      );
      commitEditorState(createLoadedLayerEditorState(payload, {
        sourceFilePath: filePickModal.filePath,
        snapConfig: latestStateRef.current.snapConfig,
        preserveGeoref: latestStateRef.current.georef,
      }));
      setFilePickModal(createInitialVectorFilePickState());
      message.success(`已载入矢量图层「${payload.name}」（${payload.features.length} 要素）`);
    } catch (err) {
      const parsed = parseVectorLoadEncodingError(err, {
        layer: targetLayer,
        datasetEncodingIssue: currentIssue,
      });
      if (parsed.isEncodingError) {
        let resolvedIssue = parsed.encodingIssue;
        if ((!resolvedIssue || resolvedIssue.samples.length === 0) && targetLayer) {
          const previewIssue = await tryFetchPreviewEncodingIssue(filePickModal.filePath, targetLayer, trimmedEncoding);
          if (previewIssue) resolvedIssue = previewIssue;
        }
        setFilePickModal((prev) => ({
          ...prev,
          inspectedEncoding: trimmedEncoding,
          encodingIssue: resolvedIssue,
          errorMessage: parsed.message,
          acceptGarbledText: parsed.isGarbledBlocked ? false : prev.acceptGarbledText,
        }));
        message.warning(resolvedIssue ? "检测到乱码或编码阻塞，请确认编码设置后再加载。" : parsed.message);
      } else {
        setFilePickModal((prev) => ({
          ...prev,
          errorMessage: err instanceof Error ? err.message : "加载图层失败",
        }));
        message.error(err instanceof Error ? err.message : "加载图层失败");
      }
    } finally {
      setBusy(false);
    }
  }

  async function handleLoadDbTable() {
    if (!dbTableScope.effectiveConnectionId || !dbSelectedTable) {
      message.warning("请选择连接与数据表");
      return;
    }
    const dot = dbSelectedTable.indexOf(".");
    const schema = dot > 0 ? dbSelectedTable.slice(0, dot) : undefined;
    const table = dot > 0 ? dbSelectedTable.slice(dot + 1) : dbSelectedTable;
    setBusy(true);
    try {
      const payload = await window.dbStudio.gis.editLoadDbTable(dbTableScope.effectiveConnectionId, {
        schema,
        table,
        geometryColumn: dbTableGeomCol.trim() || undefined,
      });
      commitEditorState(createLoadedLayerEditorState(payload, {
        connectionId: dbTableScope.effectiveConnectionId,
        snapConfig: latestStateRef.current.snapConfig,
        preserveGeoref: latestStateRef.current.georef,
      }));
      setDbTableOpen(false);
      message.success(`已加载库表「${payload.name}」（${payload.features.length} 要素）`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "加载数据库表失败");
    } finally {
      setBusy(false);
    }
  }

  async function handleLoadDbQuery() {
    if (!dbQueryScope.effectiveConnectionId || !dbQuerySql.trim()) {
      message.warning("请选择连接并输入 SELECT 查询");
      return;
    }
    setBusy(true);
    try {
      const payload = await window.dbStudio.gis.editLoadDbQuery(dbQueryScope.effectiveConnectionId, {
        sql: dbQuerySql,
        geometryColumn: dbQueryGeomCol.trim() || undefined,
      });
      commitEditorState(createLoadedLayerEditorState(payload, {
        connectionId: dbQueryScope.effectiveConnectionId,
        snapConfig: latestStateRef.current.snapConfig,
        preserveGeoref: latestStateRef.current.georef,
      }));
      setDbQueryOpen(false);
      message.success(`已加载查询结果（${payload.features.length} 要素）`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "加载查询结果失败");
    } finally {
      setBusy(false);
    }
  }

  // -------------------------------------------------------------------------
  // Actions: Output (Export File, Save as New DB Table, Write Back)
  // -------------------------------------------------------------------------

  function openExportModal() {
    setExportLayerName(state.session.layerName);
    setExportTargetCrs("");
    setExportTargetEncoding("");
    setExportOpen(true);
  }

  async function handleExportFile() {
    if (!exportPath.trim()) {
      message.warning("请先选择输出路径");
      return;
    }
    const finalPath = withExtension(exportPath.trim(), exportFormat);
    setExportPath(finalPath);
    setBusy(true);
    try {
      const res = await window.dbStudio.gis.editExportFile({
        layer: buildExportLayerInput(state.session),
        outputPath: finalPath,
        targetLayerName: exportLayerName.trim() || undefined,
        sourceCrs: state.session.crs,
        targetCrs: exportTargetCrs.trim() || undefined,
        targetEncoding: exportTargetEncoding.trim() || undefined,
      });
      setExportOpen(false);
      const count = res.dataset?.layers?.[0]?.featureCount ?? state.session.features.length;
      message.success(`导出成功：${finalPath}（${count} 要素）`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "导出矢量文件失败");
    } finally {
      setBusy(false);
    }
  }

  function openSaveNewModal() {
    const conn = saveNewScope.conn;
    const defaultSchema = conn?.engine === "postgres" ? "public" : conn?.engine === "sqlserver" ? "dbo" : "";
    setSaveNewSchema(defaultSchema);
    setSaveNewTable(`${state.session.layerName}_edit`);
    setSaveNewGeomCol(state.geometryColumn || "geom");
    setSaveNewSrid(state.srid ?? 4326);
    setSaveNewOpen(true);
  }

  async function handleSaveDbNew() {
    if (!saveNewScope.effectiveConnectionId || !saveNewTable.trim()) {
      message.warning("请选择目标连接与新表名称");
      return;
    }
    setBusy(true);
    try {
      const res = await window.dbStudio.gis.editSaveDbNew(saveNewScope.effectiveConnectionId, {
        schema: saveNewSchema.trim() || undefined,
        table: saveNewTable.trim(),
        geometryColumn: saveNewGeomCol.trim() || "geom",
        srid: saveNewSrid,
        createSpatialIndex: saveNewSpatialIndex,
        overwrite: saveNewOverwrite,
        layer: buildExportLayerInput(state.session),
      });
      setSaveNewOpen(false);
      message.success(`已另存为新表「${res.table}」（写入 ${res.insertedRows} 行）`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "另存为新表失败");
    } finally {
      setBusy(false);
    }
  }

  async function handleWriteBack() {
    if (!writeBackCheck.allowed) {
      message.warning(writeBackCheck.reason ?? "当前图层不支持写回原表");
      return;
    }
    if (state.session.source.kind !== "databaseTable") return;
    setBusy(true);
    try {
      const payload = buildWriteBackInput(state);
      const res = await window.dbStudio.gis.editWriteDbBack(state.session.source.connectionId, payload);
      applyEditorMutation((prev) => applyWriteBackResultState(prev, res), "更新写回状态失败");
      message.success(`写回原表成功：新增 ${res.inserted} / 修改 ${res.updated} / 删除 ${res.deleted}`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "写回原表失败");
    } finally {
      setBusy(false);
    }
  }

  // -------------------------------------------------------------------------
  // Attribute Table Columns
  // -------------------------------------------------------------------------

  const featureIndexByClientId = useMemo(() => {
    const map = new Map<string, number>();
    state.session.features.forEach((f, idx) => map.set(f.clientId, idx));
    return map;
  }, [state.session.features]);

  const attrColumns = useMemo(() => {
    const base = [
      {
        title: "#",
        key: "_idx",
        width: 52,
        render: (_: unknown, record: EditFeature) => {
          const idx = featureIndexByClientId.get(record.clientId);
          return <span>{idx !== undefined ? idx + 1 : "—"}</span>;
        },
      },
      {
        title: "状态",
        key: "_state",
        width: 72,
        render: (_: unknown, record: EditFeature) => (
          <Tag color={record.state === "inserted" ? "green" : record.state === "updated" ? "gold" : "default"}>
            {record.state === "inserted" ? "新增" : record.state === "updated" ? "修改" : "原记录"}
          </Tag>
        ),
      },
    ];
    const dynamic = state.session.fields.slice(0, 8).map((f) => ({
      title: f.name,
      key: f.name,
      width: 120,
      ellipsis: true,
      render: (_: unknown, record: EditFeature) => {
        const val = record.properties[f.name];
        return val === null || val === undefined ? <span className="gxe-null-val">NULL</span> : String(val);
      },
    }));
    const ops = [
      {
        title: "操作",
        key: "_op",
        width: 60,
        render: (_: unknown, record: EditFeature) => (
          <Button
            size="small"
            type="text"
            danger
            icon={<Trash2 size={12} />}
            onClick={(e) => {
              e.stopPropagation();
              const idx = featureIndexByClientId.get(record.clientId);
              if (idx !== undefined) {
                applyEditorMutation((prev) => deleteFeatureState(prev, idx), "删除要素失败");
              }
            }}
          />
        ),
      },
    ];
    return [...base, ...dynamic, ...ops];
  }, [state.session.fields, featureIndexByClientId]);

  const sourceBadge = useMemo(() => {
    if (!hasActiveLayer) return "未指定图层 · 请先新建或打开";
    const s = state.session.source;
    if (s.kind === "newLayer") return `新建: ${state.session.layerName}`;
    if (s.kind === "vectorFile") return `文件: ${s.layerName}`;
    if (s.kind === "databaseTable") return `库表: ${s.schema ? `${s.schema}.` : ""}${s.table}`;
    return "SQL 查询结果";
  }, [hasActiveLayer, state.session.source, state.session.layerName]);

  const toggleInspectorPanel = (tab: "attributes" | "georef" | "schema") => {
    if (showInspector && inspectorTab === tab) {
      setShowInspector(false);
    } else {
      setInspectorTab(tab);
      setShowInspector(true);
    }
  };

  return (
    <div className="gxe-workspace" data-testid="gis-edit-workspace">
      {/* Slim Single-Row Source, Status, Output & Panel Toggle Bar */}
      <section className="gx-card gxe-action-card">
        <div className="gxe-top-row">
          <Space wrap size={6} align="center">
            <Button size="small" type="primary" icon={<FilePlus2 size={13} />} onClick={() => setNewLayerOpen(true)}>
              新建图层
            </Button>
            <Button size="small" icon={<FileUp size={13} />} loading={busy} onClick={() => void handleOpenVectorFileClick()}>
              打开矢量
            </Button>
            <Button size="small" icon={<Database size={13} />} onClick={() => setDbTableOpen(true)}>
              加载库表
            </Button>
            <Button size="small" icon={<SearchCode size={13} />} onClick={() => setDbQueryOpen(true)}>
              SQL 查询
            </Button>
            <Divider type="vertical" />
            <Tag color={hasActiveLayer ? "geekblue" : "default"} style={{ margin: 0 }}>{sourceBadge}</Tag>
            {hasActiveLayer && (
              <>
                <Tag style={{ margin: 0 }}>{state.session.features.length} 要素</Tag>
                <Tag color={diff.totalChanges > 0 ? "orange" : "default"} style={{ margin: 0 }} data-testid="gxe-diff-badge">
                  +{diff.insertedCount} ~{diff.updatedCount} -{diff.deletedCount}{draftSaved ? " · 草稿已暂存" : ""}
                </Tag>
              </>
            )}
          </Space>

          <Space wrap size={6} align="center">
            <Button size="small" icon={<Upload size={13} />} disabled={!hasActiveLayer} onClick={openExportModal}>
              导出
            </Button>
            <Button size="small" icon={<Save size={13} />} disabled={!hasActiveLayer || connections.length === 0} onClick={openSaveNewModal}>
              另存新表
            </Button>
            <Tooltip title={!hasActiveLayer ? "请先新建图层或加载数据库表" : !writeBackCheck.allowed ? writeBackCheck.reason : diff.totalChanges === 0 ? "当前无待写回变更" : "在单个事务中将新增/修改/删除写回原数据库表"}>
              <span>
                <Popconfirm
                  title="确认写回原数据库表？"
                  description={`将执行：新增 ${diff.insertedCount} 条、修改 ${diff.updatedCount} 条、删除 ${diff.deletedCount} 条。`}
                  okText="确认写回"
                  cancelText="取消"
                  disabled={!hasActiveLayer || !writeBackCheck.allowed || diff.totalChanges === 0 || busy}
                  onConfirm={() => void handleWriteBack()}
                >
                  <Button
                    size="small"
                    type="primary"
                    loading={busy}
                    disabled={!hasActiveLayer || !writeBackCheck.allowed || diff.totalChanges === 0}
                  >
                    写回原表
                  </Button>
                </Popconfirm>
              </span>
            </Tooltip>
            <Divider type="vertical" />
            <Button
              size="small"
              type={showInspector && inspectorTab === "georef" ? "primary" : "default"}
              icon={<ImageIcon size={13} />}
              onClick={() => toggleInspectorPanel("georef")}
            >
              配准{state.georef.gcps.length > 0 ? ` (${state.georef.gcps.length})` : ""}
            </Button>
            <Button
              size="small"
              type={showInspector && inspectorTab === "attributes" ? "primary" : "default"}
              icon={<Sliders size={13} />}
              onClick={() => toggleInspectorPanel("attributes")}
            >
              属性表
            </Button>
            <Button
              size="small"
              type={showInspector && inspectorTab === "schema" ? "primary" : "default"}
              onClick={() => toggleInspectorPanel("schema")}
            >
              字段 ({state.session.fields.length})
            </Button>
          </Space>
        </div>

        {/* Auto-save Draft Recovery Banner */}
        {!hasActiveLayer && pendingDraft && (
          <Alert
            type="info"
            showIcon
            style={{ marginTop: 8 }}
            message={`检测到上次未保存的编辑草稿：「${pendingDraft.layerName}」（${pendingDraft.geometryType} · ${pendingDraft.features.length} 个要素）`}
            action={(
              <Space size={6}>
                <Button
                  size="small"
                  type="primary"
                  onClick={() => {
                    const restored = createNewLayerEditorState({
                      layerName: pendingDraft.layerName,
                      geometryType: pendingDraft.geometryType,
                      crs: pendingDraft.crs,
                      fields: pendingDraft.fields,
                      snapConfig: latestStateRef.current.snapConfig,
                      preserveGeoref: latestStateRef.current.georef,
                    });
                    restored.session.features = pendingDraft.features;
                    commitEditorState(restored);
                    setPendingDraft(null);
                    setDraftSaved(true);
                    message.success("已恢复上次未保存的草稿");
                  }}
                >
                  恢复草稿
                </Button>
                <Button
                  size="small"
                  onClick={() => {
                    setPendingDraft(null);
                    clearEditDraft();
                  }}
                >
                  丢弃草稿
                </Button>
              </Space>
            )}
          />
        )}

        {/* Truncation / Ceiling Warnings */}
        {hasActiveLayer && state.truncated && (
          <Alert
            type="warning"
            showIcon
            style={{ marginTop: 8 }}
            message={`已触发 Web 端编辑保守上限，已省略 ${state.omittedRows} 个要素（线/面默认上限 10,000，点上限 100,000 / 16 MiB）`}
            description={state.warnings.join("；") || "如需全量处理大数据集，请使用「从数据库导出」或流式转换功能。"}
          />
        )}
        {hasActiveLayer && !writeBackCheck.allowed && state.session.source.kind !== "newLayer" && (
          <div className="gxe-writeback-hint">
            提示：{writeBackCheck.reason}
          </div>
        )}
      </section>

      {/* Main Split: Dominant Interactive Map Canvas + Collapsible Right Inspector */}
      <div className={`gxe-main-split${showInspector ? "" : " is-map-full"}`}>
        <div className="gxe-map-pane">
          <GisEditMap
            state={state}
            canUndo={hasActiveLayer && canUndo}
            canRedo={hasActiveLayer && canRedo}
            hasActiveLayer={hasActiveLayer}
            toolbarLeft={(
              <div className="gxe-inline-tools">
                <Segmented
                  size="small"
                  value={state.toolMode}
                  onChange={(val) => applyEditorMutation((prev) => setToolModeState(prev, val as GisEditToolMode), "切换工具失败")}
                  options={[
                    { value: "select", disabled: !hasActiveLayer, label: <span className="gxe-tool-lbl"><MousePointer size={13} />选择</span> },
                    { value: "pan", label: <span className="gxe-tool-lbl"><Hand size={13} />平移</span> },
                    { value: "draw", disabled: !hasActiveLayer, label: <span className="gxe-tool-lbl"><Pencil size={13} />绘制</span> },
                    { value: "edit_vertices", disabled: !hasActiveLayer, label: <span className="gxe-tool-lbl"><Sliders size={13} />节点</span> },
                    { value: "adjust_edge", disabled: !hasActiveLayer, label: <span className="gxe-tool-lbl"><Move size={13} />边界</span> },
                    {
                      value: "pick_gcp",
                      label: <span className="gxe-tool-lbl"><ImageIcon size={13} />GCP</span>,
                      disabled: !state.georef.pickingGcpId,
                    },
                  ]}
                />
                <Space size={4} align="center">
                  <Button
                    size="small"
                    icon={<Undo2 size={13} />}
                    disabled={!hasActiveLayer || !canUndo}
                    onClick={() => applyEditorMutation((prev) => undoState(prev), "撤销失败")}
                    title="撤销 (Ctrl+Z)"
                  />
                  <Button
                    size="small"
                    icon={<Redo2 size={13} />}
                    disabled={!hasActiveLayer || !canRedo}
                    onClick={() => applyEditorMutation((prev) => redoState(prev), "重做失败")}
                    title="重做 (Ctrl+Y)"
                  />
                  <Button
                    size="small"
                    danger
                    icon={<Trash2 size={13} />}
                    disabled={!hasActiveLayer || state.selectedFeatureIndex === null}
                    title="删除要素"
                    onClick={() => {
                      if (latestStateRef.current.selectedFeatureIndex !== null) {
                        applyEditorMutation((prev) => deleteFeatureState(prev, prev.selectedFeatureIndex!), "删除要素失败");
                      }
                    }}
                  />
                </Space>
              </div>
            )}
            footerLeft={(
              <Space wrap size={8} align="center" className="gxe-snap-bar">
                <span className="gxe-snap-title">
                  <Magnet size={13} />
                  <Switch
                    size="small"
                    checked={state.snapConfig.enabled}
                    onChange={(enabled) => applyEditorMutation((prev) => setSnapConfigState(prev, { enabled }), "更新捕捉设置失败")}
                  />
                  <b>捕捉</b>
                </span>
                <Checkbox
                  checked={state.snapConfig.endpoint}
                  disabled={!state.snapConfig.enabled}
                  onChange={(e) => applyEditorMutation((prev) => setSnapConfigState(prev, { endpoint: e.target.checked }), "更新捕捉设置失败")}
                >
                  端点
                </Checkbox>
                <Checkbox
                  checked={state.snapConfig.vertex}
                  disabled={!state.snapConfig.enabled}
                  onChange={(e) => applyEditorMutation((prev) => setSnapConfigState(prev, { vertex: e.target.checked }), "更新捕捉设置失败")}
                >
                  顶点
                </Checkbox>
                <Checkbox
                  checked={state.snapConfig.edge}
                  disabled={!state.snapConfig.enabled}
                  onChange={(e) => applyEditorMutation((prev) => setSnapConfigState(prev, { edge: e.target.checked }), "更新捕捉设置失败")}
                >
                  边
                </Checkbox>
                <span className="gxe-snap-tol">
                  容差
                  <InputNumber
                    size="small"
                    min={1}
                    max={100}
                    value={state.snapConfig.tolerancePx}
                    disabled={!state.snapConfig.enabled}
                    onChange={(val) => {
                      if (typeof val === "number" && Number.isFinite(val)) {
                        applyEditorMutation((prev) => setSnapConfigState(prev, { tolerancePx: val }), "更新捕捉容差失败");
                      }
                    }}
                    style={{ width: 54, margin: "0 4px" }}
                  />
                  px
                </span>
              </Space>
            )}
            emptyLayerOverlay={(
              <div className="gxe-empty-layer-card">
                <div className="gxe-empty-layer-title">请先新建图层或加载矢量 / 库表后再开始编辑</div>
                <Space size={8} wrap>
                  <Button size="small" type="primary" icon={<FilePlus2 size={13} />} onClick={() => setNewLayerOpen(true)}>
                    新建图层
                  </Button>
                  <Button size="small" icon={<FileUp size={13} />} onClick={() => void handleOpenVectorFileClick()}>
                    打开矢量
                  </Button>
                  <Button size="small" icon={<Database size={13} />} onClick={() => setDbTableOpen(true)}>
                    加载库表
                  </Button>
                </Space>
              </div>
            )}
            onViewExtentChange={(viewExtent) => applyEditorMutation((prev) => ({ ...prev, viewExtent }), "更新视图范围失败")}
            onFitLayer={() => applyEditorMutation((prev) => fitExtentToLayerState(prev), "缩放至图层失败")}
            onSelectFeature={(idx) => applyEditorMutation((prev) => selectFeatureState(prev, idx), "选择要素失败")}
            onSelectVertex={(v) => applyEditorMutation((prev) => selectVertexState(prev, v), "选择节点失败")}
            onAddFeature={(geom) => applyEditorMutation((prev) => addFeatureState(prev, geom), "添加要素失败").ok}
            onDeleteFeature={(idx) => applyEditorMutation((prev) => deleteFeatureState(prev, idx), "删除要素失败").ok}
            onMoveFeature={(idx, dx, dy) => applyEditorMutation((prev) => moveFeatureState(prev, idx, dx, dy), "移动要素失败").ok}
            onMoveVertex={(idx, pIdx, vIdx, xy) => applyEditorMutation((prev) => moveVertexState(prev, idx, pIdx, vIdx, xy), "移动节点失败").ok}
            onInsertVertex={(idx, pIdx, sIdx, xy) => applyEditorMutation((prev) => insertVertexState(prev, idx, pIdx, sIdx, xy), "插入节点失败").ok}
            onDeleteVertex={(idx, pIdx, vIdx) => applyEditorMutation((prev) => deleteVertexState(prev, idx, pIdx, vIdx), "无法删除节点").ok}
            onAdjustEdge={(idx, pIdx, sIdx, dx, dy) => applyEditorMutation((prev) => adjustEdgeState(prev, idx, pIdx, sIdx, dx, dy), "调整边界失败").ok}
            onPickGcpPoint={(mx, my) => {
              if (!latestStateRef.current.georef.pickingGcpId) return;
              const res = applyEditorMutation((prev) => {
                if (!prev.georef.pickingGcpId) return prev;
                const assigned = assignMapPointToPickingGcpState(prev, mx, my);
                const nextMode: GisEditToolMode = assigned.session.features.length === 0 ? "draw" : "select";
                return setToolModeState(assigned, nextMode);
              }, "拾取控制点失败");
              if (res.ok) {
                message.success(`已拾取控制点地图坐标 (${mx.toFixed(6)}, ${my.toFixed(6)})`);
              }
            }}
            onUndo={() => applyEditorMutation((prev) => undoState(prev), "撤销失败")}
            onRedo={() => applyEditorMutation((prev) => redoState(prev), "重做失败")}
          />
        </div>

        {showInspector && (
        <aside className="gxe-inspector-pane">
          <Tabs
            size="small"
            activeKey={inspectorTab}
            onChange={(k) => setInspectorTab(k as typeof inspectorTab)}
            items={[
              {
                key: "attributes",
                label: "属性与要素",
                children: (
                  <div className="gxe-inspector-section">
                    {selectedFeature && state.selectedFeatureIndex !== null ? (
                      <div className="gxe-selected-editor">
                        <div className="gxe-selected-head">
                          <b>要素 #{state.selectedFeatureIndex + 1}</b>
                          <Space size={6}>
                            {selectedGeomCheck ? (
                              selectedGeomCheck.valid ? (
                                <Tag color="success" icon={<CheckCircle2 size={11} />}>几何有效</Tag>
                              ) : (
                                <>
                                  <Tooltip title={selectedGeomCheck.reasons.join("; ")}>
                                    <Tag color="error">几何无效</Tag>
                                  </Tooltip>
                                  <Button
                                    size="small"
                                    type="primary"
                                    danger
                                    icon={<Wrench size={12} />}
                                    onClick={() => {
                                      const res = applyEditorMutation((prev) => {
                                        if (prev.selectedFeatureIndex === null) {
                                          throw new Error("请先选择需要修复的要素");
                                        }
                                        return repairFeatureGeometryState(prev, prev.selectedFeatureIndex);
                                      }, "自动修复几何失败");
                                      if (res.ok) message.success("已修复当前要素几何");
                                    }}
                                  >
                                    修复几何
                                  </Button>
                                </>
                              )
                            ) : (
                              <Tag color="warning">无几何</Tag>
                            )}
                          </Space>
                        </div>

                        {state.session.fields.length === 0 ? (
                          <div className="gxe-empty-hint">当前图层无自定义属性字段，可在「字段架构」标签页添加。</div>
                        ) : (
                          <div className="gxe-prop-form">
                            {state.session.fields.map((field) => {
                              const val = selectedFeature.properties[field.name];
                              return (
                                <div key={field.name} className="gxe-prop-row">
                                  <label title={`${field.name} (${field.dataType})`}>
                                    {field.name}
                                    <small>{field.dataType}</small>
                                  </label>
                                  {field.dataType === "Boolean" ? (
                                    <Switch
                                      size="small"
                                      checked={Boolean(val)}
                                      onChange={(checked) => {
                                        applyEditorMutation((prev) => {
                                          if (prev.selectedFeatureIndex === null) {
                                            throw new Error("当前未选中要素");
                                          }
                                          return updateAttributesState(prev, prev.selectedFeatureIndex, { [field.name]: checked });
                                        }, "更新属性失败");
                                      }}
                                    />
                                  ) : field.dataType === "Integer" || field.dataType === "Integer64" || field.dataType === "Real" ? (
                                    <InputNumber
                                      size="small"
                                      value={typeof val === "number" ? val : val === null || val === undefined ? null : Number(val)}
                                      onChange={(num) => {
                                        applyEditorMutation((prev) => {
                                          if (prev.selectedFeatureIndex === null) {
                                            throw new Error("当前未选中要素");
                                          }
                                          return updateAttributesState(prev, prev.selectedFeatureIndex, { [field.name]: num });
                                        }, "更新属性失败");
                                      }}
                                      style={{ width: "100%" }}
                                    />
                                  ) : (
                                    <Input
                                      size="small"
                                      value={val === null || val === undefined ? "" : String(val)}
                                      onChange={(e) => {
                                        const v = e.target.value;
                                        applyEditorMutation((prev) => {
                                          if (prev.selectedFeatureIndex === null) {
                                            throw new Error("当前未选中要素");
                                          }
                                          return updateAttributesState(prev, prev.selectedFeatureIndex, {
                                            [field.name]: v === "" && field.nullable ? null : v,
                                          });
                                        }, "更新属性失败");
                                      }}
                                    />
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    ) : (
                      <div className="gxe-empty-hint">点击地图要素或下方属性表行以查看和编辑属性。</div>
                    )}

                    <Divider style={{ margin: "10px 0" }} />
                    <div className="gxe-attr-table-wrap">
                      <Table
                        size="small"
                        pagination={{ defaultPageSize: 20, size: "small" }}
                        dataSource={state.session.features}
                        rowKey={(r) => r.clientId}
                        columns={attrColumns}
                        rowClassName={(record) => (featureIndexByClientId.get(record.clientId) === state.selectedFeatureIndex ? "gx-feature-row-selected" : "")}
                        onRow={(record) => ({
                          onClick: () => {
                            const idx = featureIndexByClientId.get(record.clientId);
                            if (idx !== undefined) applyEditorMutation((prev) => selectFeatureState(prev, idx), "选择要素失败");
                          },
                        })}
                        scroll={{ x: "max-content", y: 210 }}
                      />
                    </div>
                  </div>
                ),
              },
              {
                key: "georef",
                label: `参考图配准${state.georef.gcps.length > 0 ? ` (${state.georef.gcps.length})` : ""}`,
                children: (
                  <GisGeorefPanel
                    georef={state.georef}
                    layerCrs={state.session.crs}
                    isMapPickActive={state.toolMode === "pick_gcp"}
                    onLoadReferenceImage={(img) => applyEditorMutation((prev) => setReferenceImageState(prev, img), "加载参考图失败")}
                    onClearReferenceImage={() => applyEditorMutation((prev) => setReferenceImageState(prev, null), "移除参考图失败")}
                    onAddGcp={(partial) => {
                      applyEditorMutation((prev) => addGcpState(prev, partial).state, "添加控制点失败");
                    }}
                    onAddGcpAndStartMapPick={(partial) => {
                      applyEditorMutation((prev) => addGcpAndStartMapPickState(prev, partial), "添加控制点失败");
                    }}
                    onUpdateGcp={(id, patch) => applyEditorMutation((prev) => updateGcpState(prev, id, patch), "更新控制点失败")}
                    onDeleteGcp={(id) => applyEditorMutation((prev) => deleteGcpState(prev, id), "删除控制点失败")}
                    onChangeMode={(m) => applyEditorMutation((prev) => setGeorefModeState(prev, m), "切换配准模式失败")}
                    onChangeOverlay={(patch) => applyEditorMutation((prev) => setGeorefOverlayState(prev, patch), "更新叠加设置失败")}
                    onRequestMapPick={(gcpId) => {
                      applyEditorMutation((prev) => {
                        const withGcp = setGeorefOverlayState(prev, { pickingGcpId: gcpId });
                        return setToolModeState(withGcp, "pick_gcp");
                      }, "进入地图拾取失败");
                    }}
                    onZoomToGeoref={() => applyEditorMutation((prev) => fitExtentToGeorefState(prev), "缩放至参考图失败")}
                  />
                ),
              },
              {
                key: "schema",
                label: `字段架构 (${state.session.fields.length})`,
                children: (
                  <div className="gxe-schema-panel">
                    <div className="gx-field">
                      <label>当前图层坐标系 (CRS)</label>
                      <AutoComplete
                        size="small"
                        value={state.session.crs}
                        options={CRS_PRESETS}
                        onChange={(val) => applyEditorMutation((prev) => switchLayerCrsState(prev, val), "切换坐标系失败")}
                      />
                    </div>
                    <div className="gxe-schema-head">
                      <b>自定义属性字段</b>
                      <Button
                        size="small"
                        icon={<Plus size={12} />}
                        onClick={() => setSchemaDraftFields((prev) => [
                          ...prev,
                          { name: `field_${prev.length + 1}`, dataType: "String", nullable: true },
                        ])}
                      >
                        新增字段
                      </Button>
                    </div>
                    <div className="gxe-schema-list">
                      {schemaDraftFields.map((f, idx) => (
                        <div key={idx} className="gxe-schema-row">
                          <Input
                            size="small"
                            value={f.name}
                            placeholder="字段名"
                            onChange={(e) => setSchemaDraftFields((prev) => prev.map((x, j) => j === idx ? { ...x, name: e.target.value } : x))}
                          />
                          <Select
                            size="small"
                            value={f.dataType}
                            options={FIELD_TYPES}
                            onChange={(val) => setSchemaDraftFields((prev) => prev.map((x, j) => j === idx ? { ...x, dataType: val } : x))}
                          />
                          <Checkbox
                            checked={f.nullable}
                            onChange={(e) => setSchemaDraftFields((prev) => prev.map((x, j) => j === idx ? { ...x, nullable: e.target.checked } : x))}
                          >
                            可空
                          </Checkbox>
                          <Button
                            size="small"
                            danger
                            icon={<Trash2 size={12} />}
                            onClick={() => setSchemaDraftFields((prev) => prev.filter((_, j) => j !== idx))}
                          />
                        </div>
                      ))}
                    </div>
                    <Button
                      size="small"
                      type="primary"
                      style={{ marginTop: 8 }}
                      onClick={() => {
                        const res = applyEditorMutation(
                          (prev) => updateFieldSchemaState(prev, schemaDraftFields),
                          "字段架构校验失败",
                        );
                        if (res.ok) message.success("图层字段架构已更新");
                      }}
                    >
                      应用字段架构
                    </Button>
                  </div>
                ),
              },
            ]}
          />
        </aside>
        )}
      </div>

      {/* Modal 1: New Layer */}
      <Modal
        className="gxe-modal"
        title="新建编辑图层"
        open={newLayerOpen}
        onCancel={() => setNewLayerOpen(false)}
        onOk={handleCreateNewLayer}
        okText="创建图层"
        cancelText="取消"
        width={600}
        centered
      >
        <div className="gxe-modal-body">
          <div className="gx-row">
            <div className="gx-field">
              <label>图层名称</label>
              <Input
                value={newLayerName}
                onChange={(e) => setNewLayerName(e.target.value)}
                placeholder="例如：roads_edit / parcels"
              />
            </div>
            <div className="gx-field">
              <label>几何类型</label>
              <Select
                value={newLayerGeomType}
                onChange={(v) => setNewLayerGeomType(v as EditGeometryType)}
                options={[
                  { value: "Point", label: "点 (Point)" },
                  { value: "LineString", label: "线 (LineString)" },
                  { value: "Polygon", label: "面 (Polygon)" },
                ]}
              />
            </div>
          </div>

          <div className="gx-field">
            <label>坐标系 (CRS)</label>
            <AutoComplete
              value={newLayerCrs}
              onChange={setNewLayerCrs}
              options={CRS_PRESETS}
              placeholder="EPSG:4326"
            />
            <span className="gxe-field-hint">默认 WGS 84 (EPSG:4326)，支持输入或选择 CGCS2000 / Web 墨卡托等常用坐标系</span>
          </div>

          <div className="gxe-schema-card">
            <div className="gxe-schema-head">
              <div className="gxe-schema-title">
                <span>自定义属性字段</span>
                <span className="gxe-schema-count">{newLayerFields.length} 项</span>
              </div>
              <Button
                size="small"
                icon={<Plus size={12} />}
                onClick={() => setNewLayerFields((prev) => [
                  ...prev,
                  { name: `field_${prev.length + 1}`, dataType: "String", nullable: true },
                ])}
              >
                添加字段
              </Button>
            </div>

            {newLayerFields.length === 0 ? (
              <div className="gxe-schema-empty">暂无自定义属性字段，可点击右上角「添加字段」新增</div>
            ) : (
              <>
                <div className="gxe-schema-cols" aria-hidden="true">
                  <span>字段名称</span>
                  <span>数据类型</span>
                  <span>可空</span>
                  <span />
                </div>
                <div className="gxe-schema-list">
                  {newLayerFields.map((f, idx) => (
                    <div key={idx} className="gxe-schema-row">
                      <Input
                        size="small"
                        value={f.name}
                        placeholder="字段名"
                        onChange={(e) => setNewLayerFields((prev) => prev.map((x, j) => j === idx ? { ...x, name: e.target.value } : x))}
                      />
                      <Select
                        size="small"
                        value={f.dataType}
                        options={FIELD_TYPES}
                        onChange={(val) => setNewLayerFields((prev) => prev.map((x, j) => j === idx ? { ...x, dataType: val } : x))}
                      />
                      <div className="gxe-schema-nullable">
                        <Checkbox
                          checked={f.nullable}
                          onChange={(e) => setNewLayerFields((prev) => prev.map((x, j) => j === idx ? { ...x, nullable: e.target.checked } : x))}
                        >
                          可空
                        </Checkbox>
                      </div>
                      <Button
                        size="small"
                        type="text"
                        danger
                        aria-label="删除字段"
                        icon={<Trash2 size={13} />}
                        onClick={() => setNewLayerFields((prev) => prev.filter((_, j) => j !== idx))}
                      />
                    </div>
                  ))}
                </div>
              </>
            )}
          </div>
        </div>
      </Modal>

      {/* Modal 2: Pick Layer & Encoding Recovery for Vector Files */}
      <Modal
        className="gxe-modal"
        title={
          filePickModal.encodingIssue || filePickModal.errorMessage
            ? "矢量文件编码确认与图层加载"
            : filePickModal.layers.length > 1
              ? "选择矢量文件中的图层"
              : "打开矢量文件"
        }
        open={filePickModal.open}
        onCancel={() => setFilePickModal(createInitialVectorFilePickState())}
        onOk={() => void handleConfirmFilePick()}
        confirmLoading={busy}
        okButtonProps={{ disabled: !canSubmitVectorFilePick(filePickModal) }}
        okText="加载图层"
        cancelText="取消"
        width={580}
      >
        <div className="gx-field">
          <label>源文件</label>
          <Input size="small" value={filePickModal.filePath} readOnly />
        </div>
        {filePickModal.layers.length > 0 && (
          <div className="gx-field">
            <label>图层</label>
            <Select
              value={filePickModal.selectedLayer}
              disabled={busy}
              onChange={(val) => setFilePickModal((p) => ({
                ...p,
                selectedLayer: val,
                acceptGarbledText: false,
              }))}
              options={filePickModal.layers.map((l) => ({ value: l, label: l }))}
            />
          </div>
        )}
        <div className="gx-field">
          <label>自动识别编码</label>
          <div className="gx-encoding-detected">{filePickModal.detectedEncodingSummary}</div>
        </div>
        <div className="gx-field">
          <label>源文本编码（可选）</label>
          <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
            <AutoComplete
              style={{ flex: 1 }}
              value={filePickModal.sourceEncoding}
              disabled={busy}
              options={EDITOR_ENCODING_OPTIONS}
              filterOption={(inputValue, option) => {
                const q = inputValue.trim().toLowerCase();
                if (!q) return true;
                const val = String(option?.value ?? "").toLowerCase();
                const lbl = String(option?.label ?? "").toLowerCase();
                return val.includes(q) || lbl.includes(q);
              }}
              onChange={(val) => setFilePickModal((p) => ({
                ...p,
                sourceEncoding: val ?? "",
                acceptGarbledText: false,
              }))}
              placeholder="自动识别；例如 UTF-8、CP936 / GBK、GB18030、Big5、Shift-JIS、ISO-8859-1"
            />
            <Button
              size="small"
              icon={<RefreshCw size={13} />}
              loading={busy}
              disabled={!filePickModal.filePath}
              onClick={() => void handleReinspectFilePick()}
            >
              重新检测
            </Button>
          </div>
        </div>
        {filePickModal.encodingIssue && (
          <Alert
            type="warning"
            showIcon
            style={{ marginTop: 10 }}
            message="检测到乱码文本，加载前需确认"
            description={
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <div>{filePickModal.encodingIssue.message}</div>
                <div>
                  图层：{filePickModal.encodingIssue.layer ?? (filePickModal.selectedLayer || "—")}；
                  字段：{filePickModal.encodingIssue.fields.join("、") || "—"}
                </div>
                {filePickModal.encodingIssue.samples.length > 0 && (
                  <ul style={{ margin: 0, paddingLeft: 18 }}>
                    {filePickModal.encodingIssue.samples.map((sample, index) => (
                      <li key={`${sample.field ?? "sample"}-${index}`}>
                        {sample.field ? `${sample.field}: ` : ""}<code>{sample.before}</code>
                      </li>
                    ))}
                  </ul>
                )}
                <Checkbox
                  checked={filePickModal.acceptGarbledText}
                  disabled={busy}
                  onChange={(e) => setFilePickModal((p) => ({ ...p, acceptGarbledText: e.target.checked }))}
                >
                  按原样继续加载（不可自动恢复）
                </Checkbox>
              </div>
            }
          />
        )}
        {!filePickModal.encodingIssue && filePickModal.errorMessage && (
          <Alert
            type="error"
            showIcon
            style={{ marginTop: 10 }}
            message="矢量文件加载或编码解析失败"
            description={filePickModal.errorMessage}
          />
        )}
      </Modal>

      {/* Modal 3: Load DB Table */}
      <Modal
        title="加载数据库表进入编辑态"
        open={dbTableOpen}
        onCancel={() => setDbTableOpen(false)}
        onOk={() => void handleLoadDbTable()}
        confirmLoading={busy}
        okText="加载库表"
        cancelText="取消"
      >
        <div className="gx-field">
          <label>数据库连接</label>
          <Select
            value={dbTableConnId}
            onChange={(v) => { setDbTableConnId(v); setDbSelectedTable(""); }}
            options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))}
          />
        </div>
        {dbTableScope.canSwitch && (
          <div className="gx-field">
            <label>数据库</label>
            <Select
              value={dbTableScope.database || undefined}
              onChange={(db) => { setDbSelectedTable(""); void dbTableScope.selectDatabase(db); }}
              options={dbTableScope.databases.map((d) => ({ value: d, label: d }))}
              showSearch
            />
          </div>
        )}
        <div className="gx-field">
          <label>数据表</label>
          <RemoteTableSelect
            connectionId={dbTableScope.effectiveConnectionId}
            tables={dbTables}
            valueMode="qualified"
            value={dbSelectedTable || undefined}
            onChange={setDbSelectedTable}
            placeholder="选择或输入表名搜索"
          />
        </div>
        <div className="gx-field">
          <label>几何列名（可选，留空自动检测）</label>
          <Input value={dbTableGeomCol} onChange={(e) => setDbTableGeomCol(e.target.value)} placeholder="geom" />
        </div>
      </Modal>

      {/* Modal 4: Load DB SQL Query */}
      <Modal
        title="加载 SQL 查询结果进入编辑态"
        open={dbQueryOpen}
        onCancel={() => setDbQueryOpen(false)}
        onOk={() => void handleLoadDbQuery()}
        confirmLoading={busy}
        okText="执行并加载"
        cancelText="取消"
        width={640}
      >
        <div className="gx-field">
          <label>数据库连接</label>
          <Select
            value={dbQueryConnId}
            onChange={setDbQueryConnId}
            options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))}
          />
        </div>
        {dbQueryScope.canSwitch && (
          <div className="gx-field">
            <label>数据库</label>
            <Select
              value={dbQueryScope.database || undefined}
              onChange={(db) => { void dbQueryScope.selectDatabase(db); }}
              options={dbQueryScope.databases.map((d) => ({ value: d, label: d }))}
              showSearch
            />
          </div>
        )}
        <div className="gx-field">
          <label>只读 SELECT / WITH 查询</label>
          <Input.TextArea
            rows={5}
            value={dbQuerySql}
            onChange={(e) => setDbQuerySql(e.target.value)}
            placeholder="SELECT id, name, geom FROM public.roads LIMIT 500"
          />
        </div>
        <div className="gx-field">
          <label>几何列名（可选，多几何列时可指定）</label>
          <Input value={dbQueryGeomCol} onChange={(e) => setDbQueryGeomCol(e.target.value)} placeholder="留空自动识别首个空间列" />
        </div>
      </Modal>

      {/* Modal 5: Export Vector File */}
      <Modal
        title="导出编辑图层为矢量文件"
        open={exportOpen}
        onCancel={() => setExportOpen(false)}
        onOk={() => void handleExportFile()}
        confirmLoading={busy}
        okText="开始导出"
        cancelText="取消"
        width={640}
      >
        <div className="gx-field">
          <label>输出格式（支持全部 15 种矢量格式）</label>
          <div className="gx-format-pills">
            {EXPORT_FORMATS.map((f) => (
              <span
                key={f.value}
                className={`gx-format-pill ${exportFormat === f.value ? "active" : ""}`}
                onClick={() => {
                  setExportFormat(f.value);
                  setExportPath((p) => (p ? withExtension(p, f.value) : p));
                }}
              >
                {f.label}
              </span>
            ))}
          </div>
        </div>
        <div className="gx-field">
          <label>输出文件路径</label>
          <Space.Compact style={{ width: "100%" }}>
            <Input
              value={exportPath}
              onChange={(e) => setExportPath(e.target.value)}
              placeholder={`选择路径并保存为 ${exportFormat}`}
            />
            <Button
              icon={<FolderOpen size={13} />}
              onClick={async () => {
                const picked = await window.dbStudio.files.saveVector();
                if (picked) setExportPath(withExtension(picked, exportFormat));
              }}
            >
              选择路径
            </Button>
          </Space.Compact>
        </div>
        <div className="gx-row">
          <div className="gx-field">
            <label>输出图层名</label>
            <Input value={exportLayerName} onChange={(e) => setExportLayerName(e.target.value)} />
          </div>
          <div className="gx-field">
            <label>目标 CRS（可选）</label>
            <AutoComplete value={exportTargetCrs} onChange={setExportTargetCrs} options={CRS_PRESETS} placeholder="留空保持当前 CRS" />
          </div>
        </div>
        <div className="gx-field">
          <label>目标编码（可选）</label>
          <Input value={exportTargetEncoding} onChange={(e) => setExportTargetEncoding(e.target.value)} placeholder="例如 UTF-8 / CP936" />
        </div>
      </Modal>

      {/* Modal 6: Save as New DB Table */}
      <Modal
        title="另存为数据库新表"
        open={saveNewOpen}
        onCancel={() => setSaveNewOpen(false)}
        onOk={() => void handleSaveDbNew()}
        confirmLoading={busy}
        okText="写入新表"
        cancelText="取消"
      >
        <div className="gx-field">
          <label>目标数据库连接</label>
          <Select
            value={saveNewConnId}
            onChange={setSaveNewConnId}
            options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))}
          />
        </div>
        {saveNewScope.canSwitch && (
          <div className="gx-field">
            <label>目标数据库</label>
            <Select
              value={saveNewScope.database || undefined}
              onChange={(db) => { void saveNewScope.selectDatabase(db); }}
              options={saveNewScope.databases.map((d) => ({ value: d, label: d }))}
              showSearch
            />
          </div>
        )}
        <div className="gx-row">
          <div className="gx-field">
            <label>Schema（可选）</label>
            <AutoComplete
              value={saveNewSchema}
              onChange={setSaveNewSchema}
              options={saveNewSchemas.map((s) => ({ value: s, label: s }))}
              placeholder="选择或输入 public / dbo"
            />
          </div>
          <div className="gx-field">
            <label>新表名</label>
            <Input value={saveNewTable} onChange={(e) => setSaveNewTable(e.target.value)} placeholder="my_edited_layer" />
          </div>
        </div>
        <div className="gx-row">
          <div className="gx-field">
            <label>几何列名</label>
            <Input value={saveNewGeomCol} onChange={(e) => setSaveNewGeomCol(e.target.value)} />
          </div>
          <div className="gx-field">
            <label>SRID</label>
            <InputNumber value={saveNewSrid} onChange={(v) => { if (typeof v === "number") setSaveNewSrid(v); }} style={{ width: "100%" }} />
          </div>
        </div>
        <Space size={16}>
          <Checkbox checked={saveNewOverwrite} onChange={(e) => setSaveNewOverwrite(e.target.checked)}>
            若表已存在则覆盖
          </Checkbox>
          <Checkbox checked={saveNewSpatialIndex} onChange={(e) => setSaveNewSpatialIndex(e.target.checked)}>
            创建空间索引
          </Checkbox>
        </Space>
      </Modal>
    </div>
  );
}
