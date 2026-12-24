import { useEffect, useMemo, useState } from "react";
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

export default function GisEditWorkspace({ connections }: GisEditWorkspaceProps) {
  const [state, setState] = useState<GisEditorState>(() => createNewLayerEditorState({
    layerName: "edit_layer",
    geometryType: "Polygon",
    crs: "EPSG:4326",
    fields: [
      { name: "name", dataType: "String", nullable: true },
      { name: "category", dataType: "String", nullable: true },
    ],
  }));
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

  // Open Vector File Layer Picker (when multi-layer file)
  const [filePickModal, setFilePickModal] = useState<{
    open: boolean;
    filePath: string;
    layers: string[];
    selectedLayer: string;
    sourceEncoding: string;
  }>({ open: false, filePath: "", layers: [], selectedLayer: "", sourceEncoding: "" });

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
        snapConfig: state.snapConfig,
        preserveGeoref: state.georef,
      });
      setState(next);
      setNewLayerOpen(false);
      message.success(`已新建编辑图层「${next.session.layerName}」`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "新建图层失败");
    }
  }

  async function handleOpenVectorFileClick() {
    setBusy(true);
    try {
      const filePath = await window.dbStudio.files.openVector();
      if (!filePath) return;
      const dataset = await window.dbStudio.gis.inspect(filePath);
      if (!dataset.layers.length) {
        message.error("未在该矢量文件中检测到有效图层");
        return;
      }
      if (dataset.layers.length === 1) {
        const payload = await window.dbStudio.gis.editLoadFile(filePath, {
          sourceLayer: dataset.layers[0]!.name,
        });
        setState(createLoadedLayerEditorState(payload, {
          sourceFilePath: filePath,
          snapConfig: state.snapConfig,
          preserveGeoref: state.georef,
        }));
        message.success(`已载入矢量图层「${payload.name}」（${payload.features.length} 要素）`);
      } else {
        setFilePickModal({
          open: true,
          filePath,
          layers: dataset.layers.map((l) => l.name),
          selectedLayer: dataset.layers[0]!.name,
          sourceEncoding: "",
        });
      }
    } catch (err) {
      message.error(err instanceof Error ? err.message : "打开矢量文件失败");
    } finally {
      setBusy(false);
    }
  }

  async function handleConfirmFilePick() {
    setBusy(true);
    try {
      const payload = await window.dbStudio.gis.editLoadFile(filePickModal.filePath, {
        sourceLayer: filePickModal.selectedLayer || undefined,
        sourceEncoding: filePickModal.sourceEncoding.trim() || undefined,
      });
      setState(createLoadedLayerEditorState(payload, {
        sourceFilePath: filePickModal.filePath,
        snapConfig: state.snapConfig,
        preserveGeoref: state.georef,
      }));
      setFilePickModal((prev) => ({ ...prev, open: false }));
      message.success(`已载入矢量图层「${payload.name}」（${payload.features.length} 要素）`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "加载图层失败");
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
      setState(createLoadedLayerEditorState(payload, {
        connectionId: dbTableScope.effectiveConnectionId,
        snapConfig: state.snapConfig,
        preserveGeoref: state.georef,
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
      setState(createLoadedLayerEditorState(payload, {
        connectionId: dbQueryScope.effectiveConnectionId,
        snapConfig: state.snapConfig,
        preserveGeoref: state.georef,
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
      setState((prev) => applyWriteBackResultState(prev, res));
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
                setState((prev) => deleteFeatureState(prev, idx));
              }
            }}
          />
        ),
      },
    ];
    return [...base, ...dynamic, ...ops];
  }, [state.session.fields, featureIndexByClientId]);

  const sourceBadge = useMemo(() => {
    const s = state.session.source;
    if (s.kind === "newLayer") return "新建图层";
    if (s.kind === "vectorFile") return `文件: ${s.layerName}`;
    if (s.kind === "databaseTable") return `库表: ${s.schema ? `${s.schema}.` : ""}${s.table}`;
    return "SQL 查询结果";
  }, [state.session.source]);

  return (
    <div className="gxe-workspace" data-testid="gis-edit-workspace">
      {/* Top Source & Output Action Bar */}
      <section className="gx-card gxe-action-card">
        <div className="gxe-top-row">
          <Space wrap size={6}>
            <Button size="small" icon={<FilePlus2 size={13} />} onClick={() => setNewLayerOpen(true)}>
              新建图层
            </Button>
            <Button size="small" icon={<FileUp size={13} />} loading={busy} onClick={() => void handleOpenVectorFileClick()}>
              打开矢量文件
            </Button>
            <Button size="small" icon={<Database size={13} />} onClick={() => setDbTableOpen(true)}>
              加载库表
            </Button>
            <Button size="small" icon={<SearchCode size={13} />} onClick={() => setDbQueryOpen(true)}>
              加载 SQL 查询
            </Button>
            <Tag color="geekblue">{sourceBadge}</Tag>
            <Tag>{state.session.features.length} 要素</Tag>
            <Tag color={diff.totalChanges > 0 ? "orange" : "default"} data-testid="gxe-diff-badge">
              +{diff.insertedCount} 新增 / ~{diff.updatedCount} 修改 / -{diff.deletedCount} 删除
            </Tag>
          </Space>

          <Space wrap size={6}>
            <Button size="small" icon={<Upload size={13} />} onClick={openExportModal}>
              导出矢量文件
            </Button>
            <Button size="small" icon={<Save size={13} />} disabled={connections.length === 0} onClick={openSaveNewModal}>
              另存为新表
            </Button>
            <Tooltip title={!writeBackCheck.allowed ? writeBackCheck.reason : diff.totalChanges === 0 ? "当前无待写回变更" : "在单个事务中将新增/修改/删除写回原数据库表"}>
              <span>
                <Popconfirm
                  title="确认写回原数据库表？"
                  description={`将执行：新增 ${diff.insertedCount} 条、修改 ${diff.updatedCount} 条、删除 ${diff.deletedCount} 条。`}
                  okText="确认写回"
                  cancelText="取消"
                  disabled={!writeBackCheck.allowed || diff.totalChanges === 0 || busy}
                  onConfirm={() => void handleWriteBack()}
                >
                  <Button
                    size="small"
                    type="primary"
                    loading={busy}
                    disabled={!writeBackCheck.allowed || diff.totalChanges === 0}
                  >
                    写回原表
                  </Button>
                </Popconfirm>
              </span>
            </Tooltip>
          </Space>
        </div>

        {/* Truncation / Ceiling Warnings */}
        {state.truncated && (
          <Alert
            type="warning"
            showIcon
            style={{ marginTop: 10 }}
            message={`已触发 Web 端编辑保守上限，已省略 ${state.omittedRows} 个要素（线/面默认上限 10,000，点上限 100,000 / 16 MiB）`}
            description={state.warnings.join("；") || "如需全量处理大数据集，请使用「从数据库导出」或流式转换功能。"}
          />
        )}
        {!writeBackCheck.allowed && state.session.source.kind !== "newLayer" && (
          <div className="gxe-writeback-hint">
            提示：{writeBackCheck.reason}
          </div>
        )}
      </section>

      {/* Editor Tool & Snapping Bar */}
      <section className="gx-card gxe-toolbar-card">
        <div className="gxe-toolbar-row">
          <Segmented
            size="small"
            value={state.toolMode}
            onChange={(val) => setState((prev) => setToolModeState(prev, val as GisEditToolMode))}
            options={[
              { value: "select", label: <span className="gxe-tool-lbl"><MousePointer size={13} />选择/移动</span> },
              { value: "pan", label: <span className="gxe-tool-lbl"><Hand size={13} />平移</span> },
              { value: "draw", label: <span className="gxe-tool-lbl"><Pencil size={13} />绘制</span> },
              { value: "edit_vertices", label: <span className="gxe-tool-lbl"><Sliders size={13} />节点编辑</span> },
              { value: "adjust_edge", label: <span className="gxe-tool-lbl"><Move size={13} />调整边界</span> },
              {
                value: "pick_gcp",
                label: <span className="gxe-tool-lbl"><ImageIcon size={13} />地图拾取GCP</span>,
                disabled: !state.georef.pickingGcpId,
              },
            ]}
          />

          <Space size={4}>
            <Button
              size="small"
              icon={<Undo2 size={13} />}
              disabled={!canUndo}
              onClick={() => setState((prev) => undoState(prev))}
              title="撤销 (Ctrl+Z)"
            >
              撤销
            </Button>
            <Button
              size="small"
              icon={<Redo2 size={13} />}
              disabled={!canRedo}
              onClick={() => setState((prev) => redoState(prev))}
              title="重做 (Ctrl+Y)"
            >
              重做
            </Button>
            <Button
              size="small"
              danger
              icon={<Trash2 size={13} />}
              disabled={state.selectedFeatureIndex === null}
              onClick={() => {
                if (state.selectedFeatureIndex !== null) {
                  setState((prev) => deleteFeatureState(prev, state.selectedFeatureIndex!));
                }
              }}
            >
              删除要素
            </Button>
          </Space>

          <Divider type="vertical" />

          {/* ArcMap-style Snapping Controls */}
          <Space wrap size={8} className="gxe-snap-bar">
            <span className="gxe-snap-title">
              <Magnet size={13} />
              <Switch
                size="small"
                checked={state.snapConfig.enabled}
                onChange={(enabled) => setState((prev) => setSnapConfigState(prev, { enabled }))}
              />
              <b>捕捉</b>
            </span>
            <Checkbox
              checked={state.snapConfig.endpoint}
              disabled={!state.snapConfig.enabled}
              onChange={(e) => setState((prev) => setSnapConfigState(prev, { endpoint: e.target.checked }))}
            >
              端点
            </Checkbox>
            <Checkbox
              checked={state.snapConfig.vertex}
              disabled={!state.snapConfig.enabled}
              onChange={(e) => setState((prev) => setSnapConfigState(prev, { vertex: e.target.checked }))}
            >
              顶点
            </Checkbox>
            <Checkbox
              checked={state.snapConfig.edge}
              disabled={!state.snapConfig.enabled}
              onChange={(e) => setState((prev) => setSnapConfigState(prev, { edge: e.target.checked }))}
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
                    setState((prev) => setSnapConfigState(prev, { tolerancePx: val }));
                  }
                }}
                style={{ width: 58, margin: "0 4px" }}
              />
              px
            </span>
          </Space>
        </div>
      </section>

      {/* Main Split: Interactive Map Canvas + Right Inspector */}
      <div className="gxe-main-split">
        <div className="gxe-map-pane">
          <GisEditMap
            state={state}
            canUndo={canUndo}
            canRedo={canRedo}
            onViewExtentChange={(viewExtent) => setState((prev) => ({ ...prev, viewExtent }))}
            onFitLayer={() => setState((prev) => fitExtentToLayerState(prev))}
            onSelectFeature={(idx) => setState((prev) => selectFeatureState(prev, idx))}
            onSelectVertex={(v) => setState((prev) => selectVertexState(prev, v))}
            onAddFeature={(geom) => setState((prev) => addFeatureState(prev, geom))}
            onDeleteFeature={(idx) => setState((prev) => deleteFeatureState(prev, idx))}
            onMoveFeature={(idx, dx, dy) => setState((prev) => moveFeatureState(prev, idx, dx, dy))}
            onMoveVertex={(idx, pIdx, vIdx, xy) => setState((prev) => moveVertexState(prev, idx, pIdx, vIdx, xy))}
            onInsertVertex={(idx, pIdx, sIdx, xy) => setState((prev) => insertVertexState(prev, idx, pIdx, sIdx, xy))}
            onDeleteVertex={(idx, pIdx, vIdx) => setState((prev) => deleteVertexState(prev, idx, pIdx, vIdx))}
            onAdjustEdge={(idx, pIdx, sIdx, dx, dy) => setState((prev) => adjustEdgeState(prev, idx, pIdx, sIdx, dx, dy))}
            onPickGcpPoint={(mx, my) => {
              setState((prev) => {
                const assigned = assignMapPointToPickingGcpState(prev, mx, my);
                const nextMode: GisEditToolMode = assigned.session.features.length === 0 ? "draw" : "select";
                return setToolModeState(assigned, nextMode);
              });
              message.success(`已拾取控制点地图坐标 (${mx.toFixed(6)}, ${my.toFixed(6)})`);
            }}
            onUndo={() => setState((prev) => undoState(prev))}
            onRedo={() => setState((prev) => redoState(prev))}
          />
        </div>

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
                                      try {
                                        setState((prev) => repairFeatureGeometryState(prev, state.selectedFeatureIndex!));
                                        message.success("已修复当前要素几何");
                                      } catch (err) {
                                        message.error(err instanceof Error ? err.message : "自动修复几何失败");
                                      }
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
                                        try {
                                          setState((prev) => updateAttributesState(prev, state.selectedFeatureIndex!, { [field.name]: checked }));
                                        } catch (err) {
                                          message.error(err instanceof Error ? err.message : "更新属性失败");
                                        }
                                      }}
                                    />
                                  ) : field.dataType === "Integer" || field.dataType === "Integer64" || field.dataType === "Real" ? (
                                    <InputNumber
                                      size="small"
                                      value={typeof val === "number" ? val : val === null || val === undefined ? null : Number(val)}
                                      onChange={(num) => {
                                        try {
                                          setState((prev) => updateAttributesState(prev, state.selectedFeatureIndex!, { [field.name]: num }));
                                        } catch (err) {
                                          message.error(err instanceof Error ? err.message : "更新属性失败");
                                        }
                                      }}
                                      style={{ width: "100%" }}
                                    />
                                  ) : (
                                    <Input
                                      size="small"
                                      value={val === null || val === undefined ? "" : String(val)}
                                      onChange={(e) => {
                                        const v = e.target.value;
                                        try {
                                          setState((prev) => updateAttributesState(prev, state.selectedFeatureIndex!, {
                                            [field.name]: v === "" && field.nullable ? null : v,
                                          }));
                                        } catch (err) {
                                          message.error(err instanceof Error ? err.message : "更新属性失败");
                                        }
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
                            if (idx !== undefined) setState((prev) => selectFeatureState(prev, idx));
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
                    onLoadReferenceImage={(img) => setState((prev) => setReferenceImageState(prev, img))}
                    onClearReferenceImage={() => setState((prev) => setReferenceImageState(prev, null))}
                    onAddGcp={(partial) => {
                      setState((prev) => addGcpState(prev, partial).state);
                    }}
                    onAddGcpAndStartMapPick={(partial) => {
                      setState((prev) => addGcpAndStartMapPickState(prev, partial));
                    }}
                    onUpdateGcp={(id, patch) => setState((prev) => updateGcpState(prev, id, patch))}
                    onDeleteGcp={(id) => setState((prev) => deleteGcpState(prev, id))}
                    onChangeMode={(m) => setState((prev) => setGeorefModeState(prev, m))}
                    onChangeOverlay={(patch) => setState((prev) => setGeorefOverlayState(prev, patch))}
                    onRequestMapPick={(gcpId) => {
                      setState((prev) => {
                        const withGcp = setGeorefOverlayState(prev, { pickingGcpId: gcpId });
                        return setToolModeState(withGcp, "pick_gcp");
                      });
                    }}
                    onZoomToGeoref={() => setState((prev) => fitExtentToGeorefState(prev))}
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
                        onChange={(val) => setState((prev) => switchLayerCrsState(prev, val))}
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
                        try {
                          setState((prev) => updateFieldSchemaState(prev, schemaDraftFields));
                          message.success("图层字段架构已更新");
                        } catch (err) {
                          message.error(err instanceof Error ? err.message : "字段架构校验失败");
                        }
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
      </div>

      {/* Modal 1: New Layer */}
      <Modal
        title="新建编辑图层"
        open={newLayerOpen}
        onCancel={() => setNewLayerOpen(false)}
        onOk={handleCreateNewLayer}
        okText="创建图层"
        cancelText="取消"
        width={620}
      >
        <div className="gx-row">
          <div className="gx-field">
            <label>图层名称</label>
            <Input value={newLayerName} onChange={(e) => setNewLayerName(e.target.value)} placeholder="new_layer" />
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
          <AutoComplete value={newLayerCrs} onChange={setNewLayerCrs} options={CRS_PRESETS} />
        </div>
        <div className="gxe-schema-head">
          <b>自定义属性字段</b>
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
              <Checkbox
                checked={f.nullable}
                onChange={(e) => setNewLayerFields((prev) => prev.map((x, j) => j === idx ? { ...x, nullable: e.target.checked } : x))}
              >
                可空
              </Checkbox>
              <Button
                size="small"
                danger
                icon={<Trash2 size={12} />}
                onClick={() => setNewLayerFields((prev) => prev.filter((_, j) => j !== idx))}
              />
            </div>
          ))}
        </div>
      </Modal>

      {/* Modal 2: Pick Layer from Multi-Layer Vector File */}
      <Modal
        title="选择矢量文件中的图层"
        open={filePickModal.open}
        onCancel={() => setFilePickModal((p) => ({ ...p, open: false }))}
        onOk={() => void handleConfirmFilePick()}
        confirmLoading={busy}
        okText="加载图层"
        cancelText="取消"
      >
        <div className="gx-field">
          <label>图层</label>
          <Select
            value={filePickModal.selectedLayer}
            onChange={(val) => setFilePickModal((p) => ({ ...p, selectedLayer: val }))}
            options={filePickModal.layers.map((l) => ({ value: l, label: l }))}
          />
        </div>
        <div className="gx-field">
          <label>源文本编码（可选）</label>
          <Input
            value={filePickModal.sourceEncoding}
            onChange={(e) => setFilePickModal((p) => ({ ...p, sourceEncoding: e.target.value }))}
            placeholder="留空自动识别，例如 UTF-8 / CP936"
          />
        </div>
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
          <Select
            value={dbSelectedTable || undefined}
            onChange={setDbSelectedTable}
            options={dbTables.map((t) => ({ value: `${t.schema}.${t.name}`, label: `${t.schema}.${t.name}` }))}
            showSearch
            placeholder="选择包含空间几何列的表"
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
            <Input value={saveNewSchema} onChange={(e) => setSaveNewSchema(e.target.value)} placeholder="public / dbo" />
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
