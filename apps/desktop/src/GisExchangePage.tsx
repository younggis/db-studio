// Redesigned GIS data exchange page (import/export), mounted as an overlay
// replacing the compiled .gis-workspace. All state is local; all data goes
// through window.dbStudio.gis / .database / .files — no business logic changed.
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert, AutoComplete, Button, Checkbox, Collapse, Input, Progress, Segmented, Select,
  Space, Spin, Table, Tag, Typography, message,
} from "antd";
import {
  ArrowDownToLine, ArrowLeftRight, ArrowUpFromLine, ChevronDown, Database, FileUp, FolderOpen,
  Eye, EyeOff, Layers3, Pencil, Play, Printer, RefreshCw, Repeat,
} from "lucide-react";
import type {
  EncodingIssue, GisAttributePreview, GisDatasetInfo, GisFieldMapping, GisGeometryValidationReport, GisLayerInfo, GisOperationReport,
  GisSpatialExtent,
} from "@db-studio/gis";
import { gisPreviewFeatureLimit } from "@db-studio/gis/preview";
import type { DatabaseEngine, TableInfo } from "@db-studio/shared";
import GisEditWorkspace from "./GisEditWorkspace";
import GisPreviewMap from "./GisPreviewMap";
import GisVectorPreviewPage from "./GisVectorPreviewPage";
import { WbWorkbench, WbToolbar, WbToolButton, WbStatusBar } from "./workbench/Workbench";
import { PICKER_TABLE_LIMIT } from "./table-listing-limits";
import RemoteTableSelect from "./RemoteTableSelect";
import { selectGis, useWorkbenchPage } from "./dom-watch-react";
import { detectMapCrsKind, loadActiveBasemapId, loadBasemaps } from "./basemap-store";
import type { MapPrintLaunchContext, PreviewSampleFeature } from "./map-print-types";
import { basemapConfigToPrintSpec, createDefaultLayerSpec, extractSamplesFromGeometry } from "./map-print-utils";
import { taskCenterStore } from "./phase1/task-center";
import {
  duplicateExchangeProfile,
  loadExchangeProfiles,
  preflightExchangeProfile,
  saveExchangeProfile,
  type GisExchangeProfile,
} from "./phase2/exchange-profiles";

const { Text, Title } = Typography;

function errorText(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  return fallback;
}

interface GisFailureDiagnosis {
  category: string;
  hint: string;
  detail: string;
  warnings: string[];
}

function diagnoseGisFailure(rawError?: string, report?: GisOperationReport): GisFailureDiagnosis {
  const parts: string[] = [];
  if (rawError?.trim()) parts.push(rawError.trim());
  const reportObj = report as (GisOperationReport & { error?: string; diagnostics?: string[] }) | undefined;
  if (reportObj?.error?.trim() && !parts.includes(reportObj.error.trim())) {
    parts.push(reportObj.error.trim());
  }
  if (Array.isArray(reportObj?.diagnostics)) {
    for (const d of reportObj.diagnostics) {
      if (typeof d === "string" && d.trim() && !parts.includes(d.trim())) parts.push(d.trim());
    }
  }
  const detail = parts.join("\n") || "底层 GDAL / 数据库未返回更多错误详情。";
  const warnings = Array.isArray(report?.warnings) ? report.warnings : [];
  const hay = `${detail}\n${warnings.join("\n")}`;

  if (/(encoding|utf-?8|cp936|gbk|gb18030|iconv|invalid byte sequence|charset|编码)/i.test(hay)) {
    return {
      category: "字符编码问题",
      hint: "建议在参数中手动切换「文件编码」（如 CP936 / GB18030 / UTF-8）并重新读取图层后再试。",
      detail,
      warnings,
    };
  }
  if (/(enoent|no such file|not found|unable to open|permission denied|eacces|already exists|companion|缺少|路径|文件)/i.test(hay)) {
    return {
      category: "文件或路径问题",
      hint: "请检查源/目标路径是否存在、是否缺少配套文件（如 .dbf/.shx/.dat/.map），或目标文件是否已被其他程序占用。",
      detail,
      warnings,
    };
  }
  if (/(crs|srs|proj|epsg|coordinate|reproject|transform|坐标系|投影)/i.test(hay)) {
    return {
      category: "坐标系或投影问题",
      hint: "请检查源 CRS 与目标 CRS 是否正确填写（如 EPSG:4326 / EPSG:3857），未定义源坐标系时无法直接投影转换。",
      detail,
      warnings,
    };
  }
  if (/(不存在|未读取到字段|not found|does not exist|no such table)/i.test(hay)) {
    return {
      category: "表或数据源不存在",
      hint: "请确认所选 Schema 与表名是否正确、是否具备读取权限，或刷新表清单后重新选择。",
      detail,
      warnings,
    };
  }
  if (/(connect|timeout|econnrefused|authentication|password|role|permission|database|schema|relation|连接|权限)/i.test(hay)) {
    return {
      category: "数据库连接或权限问题",
      hint: "请检查数据库连接状态、目标 Schema 是否存在以及当前账号是否具备建表/写入/建索引权限。",
      detail,
      warnings,
    };
  }
  if (/(geometry|topology|self-intersection|field|column|type|overflow|numeric|width|truncate|invalid|几何|字段|约束)/i.test(hay)) {
    return {
      category: "几何或字段数据问题",
      hint: "建议勾选「导入前修复无效几何」，或在字段映射中取消勾选异常字段/重命名超长字段名后再试。",
      detail,
      warnings,
    };
  }
  return {
    category: "转换或执行异常",
    hint: "请查看下方具体错误详情排查原因。",
    detail,
    warnings,
  };
}

const CRS_OPTIONS = [
  { value: "EPSG:4326", label: "EPSG:4326", desc: "WGS 84 · 经纬度" },
  { value: "GCJ02", label: "GCJ02", desc: "火星坐标系 · 高德 / 腾讯" },
  { value: "BD09", label: "BD09", desc: "百度坐标系 · 百度地图" },
  { value: "EPSG:4490", label: "EPSG:4490", desc: "CGCS2000 · 经纬度" },
  { value: "EPSG:3857", label: "EPSG:3857", desc: "Web Mercator" },
];

function describeChinaCrsHint(source?: string, target?: string): string | null {
  const norm = (v?: string) => {
    const t = v?.trim() ?? "";
    if (/^(?:gcj[-_\s]?02|mars|火星(?:坐标系)?)$/i.test(t)) return "GCJ02 (火星坐标系)";
    if (/^(?:bd[-_\s]?09(?:ll)?|baidu|百度(?:坐标系)?)$/i.test(t)) return "BD09 (百度坐标系)";
    return null;
  };
  const s = norm(source);
  const t = norm(target);
  if (!s && !t) return null;
  const fromLabel = s ?? (source?.trim() || "WGS84 (EPSG:4326)");
  const toLabel = t ?? (target?.trim() || fromLabel);
  if (fromLabel === toLabel) return `已识别国内坐标系 ${fromLabel}（将按经纬度 EPSG:4326 元数据写入，不改变坐标值）。`;
  return `已启用国内坐标系转换：${fromLabel} → ${toLabel}（支持点 / 线 / 面 / 多部件几何及 Z/M 坐标保留）。`;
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
const ENCODING_OPTIONS = [
  { value: "", label: "自动检测（由文件元数据或属性样本推断）" },
  { value: "UTF-8", label: "UTF-8 · Unicode" },
  { value: "CP936", label: "GBK / GB2312 · 简体中文 (CP936)" },
  { value: "GB18030", label: "GB18030 · 简体中文" },
  { value: "CP950", label: "Big5 · 繁体中文 (CP950)" },
  { value: "CP1252", label: "Windows-1252 · 西欧 / Latin-1" },
  { value: "CP932", label: "Shift-JIS · 日文 (CP932)" },
  { value: "CP949", label: "EUC-KR · 韩文 (CP949)" },
  { value: "UTF-16LE", label: "UTF-16LE" },
];
const ENCODING_OVERRIDE_EXTENSIONS = new Set([".shp", ".tab", ".mif", ".csv", ".tsv", ".json", ".geojson"]);

function supportsEncodingOverride(filePath: string): boolean {
  return ENCODING_OVERRIDE_EXTENSIONS.has(filePath.slice(filePath.lastIndexOf(".")).toLowerCase());
}

type Mode = "preview" | "import" | "export" | "convert" | "migrate" | "edit";

interface ConnectionChoice { id: string; name: string; engine: DatabaseEngine; database?: string; user?: string; }

function outputPathWithExtension(value: string, extension: string): string {
  const separator = Math.max(value.lastIndexOf("/"), value.lastIndexOf("\\"));
  const dot = value.lastIndexOf(".");
  return dot > separator + 1 ? `${value.slice(0, dot)}${extension}` : `${value}${extension}`;
}

function creationOptionsFromText(value: string): string[] {
  return value.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
}

function formatPreviewValue(value: unknown): string {
  if (value === null || value === undefined) return "NULL";
  if (typeof value === "object") {
    try { return JSON.stringify(value); } catch { return String(value); }
  }
  return String(value);
}

const MULTI_DB_ENGINES = new Set<DatabaseEngine>(["postgres", "mysql", "mariadb", "sqlserver"]);

function useGisDatabaseScope(
  profileId: string | undefined,
  connections: Array<{ id: string; name: string; engine: DatabaseEngine; database?: string; user?: string }>,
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
    } catch (error) {
      message.error(error instanceof Error ? error.message : "切换数据库失败。");
    }
  };

  const activeScope = scope && scope.profileId === profileId ? scope : undefined;
  return {
    canSwitch,
    databases,
    database: activeScope?.database ?? conn?.database ?? databases[0] ?? "",
    effectiveConnectionId: activeScope?.connectionId ?? profileId,
    selectDatabase,
  };
}

const GIS_TARGET_TYPE_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "", label: "原类型" },
  { value: "string", label: "String (文本)" },
  { value: "integer", label: "Integer (整数)" },
  { value: "integer64", label: "Integer64 (长整型)" },
  { value: "real", label: "Real (浮点)" },
  { value: "date", label: "Date (日期)" },
  { value: "time", label: "Time (时间)" },
  { value: "datetime", label: "DateTime (日期时间)" },
];

function formatSourceFieldType(field?: { type: string; subType?: string; width?: number; precision?: number }): string {
  if (!field) return "未知";
  const base = field.type || "未知";
  const size = field.width && field.width > 0
    ? (field.precision && field.precision > 0 ? `(${field.width},${field.precision})` : `(${field.width})`)
    : "";
  const sub = field.subType && field.subType !== "None" ? `[${field.subType}]` : "";
  return `${base}${size}${sub}`;
}

export default function GisExchangePage() {
  const [mode, setMode] = useState<Mode>("preview");
  const [previewVisited, setPreviewVisited] = useState(true);
  const [editVisited, setEditVisited] = useState(false);
  const [connections, setConnections] = useState<ConnectionChoice[]>([]);

  // import state
  const [filePath, setFilePath] = useState("");
  const [dragging, setDragging] = useState(false);
  const [info, setInfo] = useState<GisDatasetInfo>();
  const [layerName, setLayerName] = useState("");
  const [preview, setPreview] = useState<GisAttributePreview>();
  const [previewLoading, setPreviewLoading] = useState(false);
  const [selectedPreviewFeature, setSelectedPreviewFeature] = useState<number | null>(null);
  const [previewLayerVisible, setPreviewLayerVisible] = useState(true);
  const [sourceRevision, setSourceRevision] = useState(0);
  const [sourceEncoding, setSourceEncoding] = useState("");
  const [zipFilenameEncoding, setZipFilenameEncoding] = useState("");
  const [appliedSourceEncoding, setAppliedSourceEncoding] = useState("");
  const [appliedZipFilenameEncoding, setAppliedZipFilenameEncoding] = useState("");
  const [acceptGarbledText, setAcceptGarbledText] = useState(false);
  const [importConn, setImportConn] = useState<string>();
  const [targetTable, setTargetTable] = useState("");
  const [importMode, setImportMode] = useState<"create" | "append" | "overwrite">("create");
  const [sourceCrs, setSourceCrs] = useState("");
  const [targetCrs, setTargetCrs] = useState("");
  const [coordinateOperation, setCoordinateOperation] = useState("");
  const [spatialFilter, setSpatialFilter] = useState<GisSpatialExtent | null>(null);
  const [fieldMappings, setFieldMappings] = useState<GisFieldMapping[]>([]);
  const [makeValid, setMakeValid] = useState(false);
  const [createSpatialIndex, setCreateSpatialIndex] = useState(true);
  const [exchangeProfiles, setExchangeProfiles] = useState<GisExchangeProfile[]>(() => loadExchangeProfiles());
  const [activeProfileId, setActiveProfileId] = useState<string>("");
  const [initializeSpatialite, setInitializeSpatialite] = useState(false);
  const [geometryColumn, setGeometryColumn] = useState("geom");
  const [sqlServerSpatialColumnType, setSqlServerSpatialColumnType] = useState<"geometry" | "geography">("geometry");
  const [geometryReport, setGeometryReport] = useState<GisGeometryValidationReport>();
  const [geometryCheckBusy, setGeometryCheckBusy] = useState(false);
  const [busy, setBusy] = useState(false);
  const [activeTask, setActiveTask] = useState<"inspect" | "import" | "export" | "convert-inspect" | "convert" | "migrate" | null>(null);
  const [report, setReport] = useState<GisOperationReport>();
  const [importErrorText, setImportErrorText] = useState<string>();
  const [exportReport, setExportReport] = useState<GisOperationReport>();
  const [exportErrorText, setExportErrorText] = useState<string>();
  const [exportSuccess, setExportSuccess] = useState<{ path: string; featureCount: number | null }>();
  const [convertSuccess, setConvertSuccess] = useState<{ path: string; featureCount: number | null }>();
  const [convertErrorText, setConvertErrorText] = useState<string>();
  const [migrateErrorText, setMigrateErrorText] = useState<string>();
  const [progress, setProgress] = useState(0);

  // export state
  const [exportConn, setExportConn] = useState<string>();
  const [exportTables, setExportTables] = useState<TableInfo[]>([]);
  const [sourceTable, setSourceTable] = useState("");
  const [exportFieldMappings, setExportFieldMappings] = useState<GisFieldMapping[]>([]);
  const [exportFormat, setExportFormat] = useState(".gpkg");
  const [outputPath, setOutputPath] = useState("");
  const [exportTargetLayerName, setExportTargetLayerName] = useState("");
  const [exportSourceCrs, setExportSourceCrs] = useState("");
  const [exportTargetCrs, setExportTargetCrs] = useState("");
  const [exportTargetEncoding, setExportTargetEncoding] = useState("");
  const [exportCoordinateOperation, setExportCoordinateOperation] = useState("");
  const [exportDatasetCreationOptions, setExportDatasetCreationOptions] = useState("");
  const [exportLayerCreationOptions, setExportLayerCreationOptions] = useState("");
  const [advanced, setAdvanced] = useState<string[]>([]);

  // vector file-to-file convert state
  const [convertInputPath, setConvertInputPath] = useState("");
  const [convertInfo, setConvertInfo] = useState<GisDatasetInfo>();
  const [convertSourceLayer, setConvertSourceLayer] = useState("");
  const [convertSourceEncoding, setConvertSourceEncoding] = useState("");
  const [convertFormat, setConvertFormat] = useState(".gpkg");
  const [convertOutputPath, setConvertOutputPath] = useState("");
  const [convertTargetLayerName, setConvertTargetLayerName] = useState("");
  const [convertSourceCrs, setConvertSourceCrs] = useState("");
  const [convertTargetCrs, setConvertTargetCrs] = useState("");
  const [convertTargetEncoding, setConvertTargetEncoding] = useState("");
  const [convertMakeValid, setConvertMakeValid] = useState(false);
  const [convertReport, setConvertReport] = useState<GisOperationReport>();
  const [convertBlockedIssue, setConvertBlockedIssue] = useState<EncodingIssue>();

  // cross-database migration state
  const [migrateSourceConn, setMigrateSourceConn] = useState<string>();
  const [migrateSourceTables, setMigrateSourceTables] = useState<TableInfo[]>([]);
  const [migrateSourceTable, setMigrateSourceTable] = useState("");
  const [migrateTargetConn, setMigrateTargetConn] = useState<string>();
  const [migrateTargetTable, setMigrateTargetTable] = useState("");
  const [migratePageSize, setMigratePageSize] = useState("500");
  const [migrateSummary, setMigrateSummary] = useState<{ sourceRows: number; insertedRows: number; columns: string[] }>();

  const opRef = useRef<string | null>(null);
  const fileRequest = useRef(0);
  const geometryRequest = useRef(0);
  const previewCacheRef = useRef<Map<string, GisAttributePreview>>(new Map());
  const targetTableTouched = useRef(false);
  const gisVisible = useWorkbenchPage(selectGis);
  const gisVisibleRef = useRef(gisVisible);
  gisVisibleRef.current = gisVisible;
  const pendingProgressRef = useRef<number | null>(null);

  useEffect(() => {
    if (gisVisible && pendingProgressRef.current !== null) {
      const next = pendingProgressRef.current;
      pendingProgressRef.current = null;
      setProgress((prev) => (prev === next ? prev : next));
    }
  }, [gisVisible]);

  useEffect(() => window.dbStudio.gis.onProgress((event) => {
    if (event.operationId !== opRef.current) return;
    const next = Math.floor(event.percent);
    if (!gisVisibleRef.current) {
      pendingProgressRef.current = next;
      return;
    }
    setProgress((prev) => (prev === next ? prev : next));
  }), []);

  useEffect(() => {
    window.dbStudio.connections.list().then((items) => {
      const choices = items
        .filter((item) => ["postgres", "sqlite", "mysql", "mariadb", "sqlserver", "oracle"].includes(item.engine))
        .map((item) => ({ id: item.id, name: item.name, engine: item.engine as DatabaseEngine, database: item.database, user: item.user }));
      setConnections(choices);
      setImportConn((c) => c ?? choices[0]?.id);
      setExportConn((c) => c ?? choices[0]?.id);
      setMigrateSourceConn((c) => c ?? choices[0]?.id);
      setMigrateTargetConn((c) => c ?? choices[1]?.id ?? choices[0]?.id);
    }).catch(() => undefined);
  }, []);

  const importConnInfo = connections.find((c) => c.id === importConn);
  const exportConnInfo = connections.find((c) => c.id === exportConn);
  const importDb = useGisDatabaseScope(importConn, connections);
  const exportDb = useGisDatabaseScope(exportConn, connections);
  const migrateSourceDb = useGisDatabaseScope(migrateSourceConn, connections);
  const migrateTargetDb = useGisDatabaseScope(migrateTargetConn, connections);
  useEffect(() => window.dbStudio.files.onDrop?.(({ paths, position }) => {
    const target = document.elementFromPoint(position.x / window.devicePixelRatio, position.y / window.devicePixelRatio);
    if (!target?.closest(".gis-exchange .gx-dropzone") || !paths[0] || opRef.current) return;
    void window.dbStudio.files.rememberPath(paths[0]).catch(() => undefined);
    void loadFile(paths[0]);
  }), [filePath, sourceEncoding, zipFilenameEncoding, importConnInfo]);
  const sourceOptionsPending = sourceEncoding.trim() !== appliedSourceEncoding.trim()
    || zipFilenameEncoding.trim() !== appliedZipFilenameEncoding.trim();

  function suggestTable(name?: string, connection = importConnInfo) {
    const base = (name ?? "imported_data").toLowerCase().replace(/[^a-z0-9_]+/g, "_").replace(/^_+|_+$/g, "") || "imported_data";
    const safe = /^[a-z_]/.test(base) ? base : `layer_${base}`;
    const table = safe.slice(0, connection?.engine === "oracle" ? 30 : 56);
    if (connection?.engine === "postgres") return `public.${table}`;
    if (connection?.engine === "sqlserver") return `dbo.${table}`;
    if (connection?.engine === "oracle") return `${connection.user?.trim() || "SCHEMA"}.${table}`;
    return table;
  }

  useEffect(() => {
    if (!targetTableTouched.current && layerName && importConnInfo) setTargetTable(suggestTable(layerName, importConnInfo));
  }, [importConnInfo, layerName]);

  function invalidateGeometryReport() {
    geometryRequest.current += 1;
    setGeometryReport(undefined);
    setGeometryCheckBusy(false);
  }

  async function pickFile() {
    if (opRef.current) return;
    try {
      const path = await window.dbStudio.files.openVector();
      if (path) await loadFile(path);
    } catch (error) {
      message.error(error instanceof Error ? error.message : String(error));
    }
  }
  async function pickDirectory() {
    if (opRef.current) return;
    try {
      const directory = await window.dbStudio.files.openVectorDirectory();
      if (directory) await loadFile(directory);
    } catch (error) {
      message.error(error instanceof Error ? error.message : String(error));
    }
  }
  useEffect(() => {
    const handler = (event: Event) => {
      const detail = (event as CustomEvent<{ path?: string; label?: string }>).detail;
      if (!detail?.path) return;
      setMode("import");
      void loadFile(detail.path);
      message.info(`已载入「${detail.label ?? detail.path}」到导入矢量数据面板，请选择目标库表后执行导入。`);
    };
    window.addEventListener("dbstudio:gis-import-file", handler);
    return () => window.removeEventListener("dbstudio:gis-import-file", handler);
  });
  async function loadFile(path: string, overrideSourceEncoding?: string, overrideZipEncoding?: string) {
    if (opRef.current) return;
    const isSameFile = path === filePath;
    const nextSourceEncoding = overrideSourceEncoding !== undefined
      ? overrideSourceEncoding.trim()
      : (isSameFile ? sourceEncoding.trim() : "");
    const nextZipEncoding = overrideZipEncoding !== undefined
      ? overrideZipEncoding.trim()
      : (isSameFile ? zipFilenameEncoding.trim() : "");
    const request = ++fileRequest.current;
    invalidateGeometryReport();
    setFilePath(path);
    setInfo(undefined);
    setLayerName("");
    setPreview(undefined);
    setAcceptGarbledText(false);
    setSelectedPreviewFeature(null);
    setPreviewLayerVisible(true);
    setSpatialFilter(null);
    setFieldMappings([]);
    setSourceCrs("");
    if (!isSameFile) {
      targetTableTouched.current = false;
      setSourceEncoding("");
      setZipFilenameEncoding("");
    }
    for (const key of Array.from(previewCacheRef.current.keys())) {
      if (key.startsWith(`${path}::`)) previewCacheRef.current.delete(key);
    }
    setAppliedSourceEncoding(nextSourceEncoding);
    setAppliedZipFilenameEncoding(nextZipEncoding);
    setTargetCrs("");
    setCoordinateOperation("");
    setReport(undefined);
    setBusy(true);
    setActiveTask("inspect");
    try {
      const dataset = await window.dbStudio.gis.inspect(path, {
        sourceEncoding: nextSourceEncoding || undefined,
        zipFilenameEncoding: nextZipEncoding || undefined,
      });
      if (request !== fileRequest.current) return;
      setInfo(dataset);
      const first = (isSameFile ? dataset.layers.find((item) => item.name === layerName) : undefined) ?? dataset.layers[0];
      setLayerName(first?.name ?? "");
      setSourceCrs(first?.crs ?? "");
      if (!isSameFile || !targetTableTouched.current) setTargetTable(suggestTable(first?.name));
      setSourceRevision((revision) => revision + 1);
    } catch (e) {
      if (request === fileRequest.current) message.error(e instanceof Error ? e.message : "读取文件失败。");
    } finally {
      if (request === fileRequest.current) {
        setBusy(false);
        setActiveTask((curr) => (curr === "inspect" ? null : curr));
      }
    }
  }
  useEffect(() => {
    if (!filePath || !sourceOptionsPending || opRef.current) return;
    const trimmed = sourceEncoding.trim();
    const isKnownPreset = trimmed === "" || ENCODING_OPTIONS.some((opt) => opt.value === trimmed);
    const delay = isKnownPreset ? 120 : 500;
    const timer = window.setTimeout(() => {
      void loadFile(filePath, sourceEncoding, zipFilenameEncoding);
    }, delay);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [filePath, sourceEncoding, zipFilenameEncoding, sourceOptionsPending]);

  useEffect(() => {
    if (!filePath || !layerName || !info) { setPreviewLoading(false); return; }
    const matchedLayer = info.layers.find((item) => item.name === layerName);
    if (!matchedLayer) { setPreviewLoading(false); return; }
    const cacheKey = `${filePath}::${layerName}::${appliedSourceEncoding}::${appliedZipFilenameEncoding}`;
    const cached = previewCacheRef.current.get(cacheKey);
    if (cached) {
      // Promote to most-recently-used so active layers stay warm.
      previewCacheRef.current.delete(cacheKey);
      previewCacheRef.current.set(cacheKey, cached);
      setPreview(cached);
      setFieldMappings((cached.fields ?? []).map((field) => ({ source: field.name, target: field.name, include: true })));
      setPreviewLoading(false);
      return;
    }
    let cancelled = false;
    setPreviewLoading(true);
    window.dbStudio.gis.preview(filePath, {
      sourceLayer: layerName,
      sourceEncoding: appliedSourceEncoding || undefined,
      zipFilenameEncoding: appliedZipFilenameEncoding || undefined,
      limit: gisPreviewFeatureLimit(matchedLayer),
    }).then((result) => {
      if (cancelled) return;
      if (previewCacheRef.current.size >= 6) {
        const oldest = previewCacheRef.current.keys().next().value;
        if (oldest) previewCacheRef.current.delete(oldest);
      }
      previewCacheRef.current.set(cacheKey, result);
      setPreview(result);
      setFieldMappings((result.fields ?? []).map((field) => ({ source: field.name, target: field.name, include: true })));
    }).catch((error) => {
      if (!cancelled) message.error(errorText(error, "读取图层预览失败。"));
    }).finally(() => { if (!cancelled) setPreviewLoading(false); });
    return () => { cancelled = true; };
  }, [filePath, info, layerName, sourceRevision, appliedSourceEncoding, appliedZipFilenameEncoding]);

  const [exportTablesTruncated, setExportTablesTruncated] = useState(false);

  async function loadExportTables() {
    if (!exportDb.effectiveConnectionId) return;
    try {
      const tables = await window.dbStudio.database.tables(exportDb.effectiveConnectionId, undefined, { limit: PICKER_TABLE_LIMIT });
      setExportTablesTruncated(Array.isArray(tables) && tables.length >= PICKER_TABLE_LIMIT);
      setExportTables(Array.isArray(tables) ? tables.filter((t) => t.type === "table") : []);
    } catch (error) {
      message.error(error instanceof Error ? error.message : "加载导出表清单失败。");
    }
  }
  useEffect(() => { if (mode === "export" && exportDb.effectiveConnectionId) void loadExportTables(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, [mode, exportDb.effectiveConnectionId]);

  useEffect(() => {
    if (mode !== "export" || !exportDb.effectiveConnectionId || !sourceTable) {
      setExportFieldMappings([]);
      return;
    }
    let cancelled = false;
    const dotIdx = sourceTable.indexOf(".");
    const schemaName = dotIdx > 0 ? sourceTable.slice(0, dotIdx) : undefined;
    const tableName = dotIdx > 0 ? sourceTable.slice(dotIdx + 1) : sourceTable;
    window.dbStudio.database.columns(exportDb.effectiveConnectionId, tableName, schemaName)
      .then((cols) => {
        if (cancelled) return;
        const attrs = cols.filter((col) => !/(geometry|geography|sdo_geometry)/i.test(col.dataType ?? ""));
        setExportFieldMappings(attrs.map((col) => ({ source: col.name, target: col.name, include: true })));
      })
      .catch(() => {
        if (!cancelled) setExportFieldMappings([]);
      });
    return () => { cancelled = true; };
  }, [mode, exportDb.effectiveConnectionId, sourceTable]);

  const [migrateTablesTruncated, setMigrateTablesTruncated] = useState(false);

  async function loadMigrateTables() {
    if (!migrateSourceDb.effectiveConnectionId) return;
    try {
      const tables = await window.dbStudio.database.tables(migrateSourceDb.effectiveConnectionId, undefined, { limit: PICKER_TABLE_LIMIT });
      setMigrateTablesTruncated(Array.isArray(tables) && tables.length >= PICKER_TABLE_LIMIT);
      setMigrateSourceTables(Array.isArray(tables) ? tables.filter((t) => t.type === "table") : []);
    } catch (error) {
      message.error(error instanceof Error ? error.message : "加载源库表清单失败。");
    }
  }
  useEffect(() => { if (mode === "migrate" && migrateSourceDb.effectiveConnectionId) void loadMigrateTables(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, [mode, migrateSourceDb.effectiveConnectionId]);

  async function inspectConvertFile(path: string, encodingOverride?: string) {
    setConvertInputPath(path);
    setConvertInfo(undefined);
    setConvertBlockedIssue(undefined);
    setAcceptGarbledText(false);
    setConvertSourceLayer("");
    setConvertReport(undefined);
    if (!convertOutputPath.trim()) {
      setConvertOutputPath(outputPathWithExtension(`${path}_converted`, convertFormat));
    }
    setBusy(true);
    setActiveTask("convert-inspect");
    try {
      const dataset = await window.dbStudio.gis.inspect(path, {
        sourceEncoding: (encodingOverride ?? convertSourceEncoding).trim() || undefined,
      });
      setConvertInfo(dataset);
      setConvertSourceLayer(dataset.layers[0]?.name ?? "");
    } catch (error) {
      message.error(error instanceof Error ? error.message : "读取待转换矢量文件失败。");
    } finally {
      setBusy(false);
      setActiveTask((curr) => (curr === "convert-inspect" ? null : curr));
    }
  }

  async function doConvert() {
    if (!convertInputPath.trim() || !convertOutputPath.trim()) {
      message.warning("请选择源矢量文件并填写输出路径。");
      return;
    }
    if (convertEncodingIssue && !convertEncodingConfirmed) {
      message.warning("检测到乱码文本，请勾选“按原样继续转换（不可自动恢复）”后再转换。");
      return;
    }
    const op = globalThis.crypto?.randomUUID?.() ?? `gis-convert-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    opRef.current = op;
    setBusy(true); setActiveTask("convert"); setProgress(0); setConvertReport(undefined); setConvertSuccess(undefined); setConvertErrorText(undefined);
    const normalizedOutputPath = outputPathWithExtension(convertOutputPath.trim(), convertFormat);
    setConvertOutputPath(normalizedOutputPath);
    try {
      const result = await window.dbStudio.gis.convert(convertInputPath.trim(), normalizedOutputPath, {
        sourceLayer: convertSourceLayer || undefined,
        sourceEncoding: convertSourceEncoding.trim() || undefined,
        acceptGarbledText: convertEncodingConfirmed ? true : undefined,
        sourceCrs: convertSourceCrs.trim() || undefined,
        targetLayerName: convertTargetLayerName.trim() || undefined,
        targetCrs: convertTargetCrs.trim() || undefined,
        targetEncoding: convertTargetEncoding.trim() || undefined,
        makeValid: convertMakeValid,
      }, op);
      if (result?.ok) {
        setProgress(100);
        setConvertBlockedIssue(undefined);
        const count = result.dataset?.layers?.[0]?.featureCount ?? null;
        setConvertSuccess({ path: normalizedOutputPath, featureCount: count });
        message.success({ content: `矢量文件转换完成 · ${count ?? "未知"} 个要素`, duration: 8 });
      } else {
        if (result?.report) setConvertReport(result.report);
        if (result?.encodingIssue) {
          setConvertBlockedIssue(result.encodingIssue);
          setAcceptGarbledText(false);
        }
        const err = result?.error ?? "矢量文件转换失败。";
        setConvertErrorText(err);
        message.error({ content: err, duration: 8 });
      }
    } catch (error) {
      const issue = (error as { encodingIssue?: EncodingIssue } | null)?.encodingIssue;
      if (issue) {
        setConvertBlockedIssue(issue);
        setAcceptGarbledText(false);
      }
      const err = errorText(error, "矢量文件转换失败。");
      setConvertErrorText(err);
      message.error({ content: err, duration: 8 });
    } finally {
      setBusy(false); setActiveTask((curr) => (curr === "convert" ? null : curr)); opRef.current = null;
    }
  }

  async function doMigrate() {
    if (!migrateSourceConn || !migrateSourceTable || !migrateTargetConn || !migrateTargetTable.trim()) {
      message.warning("请选择源连接、源表、目标连接和目标表名。");
      return;
    }
    const dotIdx = migrateSourceTable.indexOf(".");
    const sourceSchema = dotIdx > 0 ? migrateSourceTable.slice(0, dotIdx) : undefined;
    const sourceTableName = dotIdx > 0 ? migrateSourceTable.slice(dotIdx + 1) : migrateSourceTable;
    const targetDot = migrateTargetTable.trim().indexOf(".");
    const targetSchema = targetDot > 0 ? migrateTargetTable.trim().slice(0, targetDot) : undefined;
    const targetTableName = targetDot > 0 ? migrateTargetTable.trim().slice(targetDot + 1) : migrateTargetTable.trim();
    const parsedPageSize = Math.max(1, Math.min(10000, Number(migratePageSize) || 500));

    setBusy(true); setActiveTask("migrate"); setMigrateSummary(undefined); setMigrateErrorText(undefined);
    try {
      const summary = await window.dbStudio.database.transferTable(migrateSourceDb.effectiveConnectionId!, {
        targetConnectionId: migrateTargetDb.effectiveConnectionId!,
        sourceTable: sourceTableName,
        sourceSchema,
        targetTable: targetTableName,
        targetSchema,
        pageSize: parsedPageSize,
      });
      setMigrateSummary(summary);
      message.success({ content: `数据库迁移完成 · 共写入 ${summary.insertedRows} 行`, duration: 8 });
    } catch (error) {
      const err = errorText(error, "数据库迁移失败。");
      setMigrateErrorText(err);
      message.error({ content: err, duration: 8 });
    } finally {
      setBusy(false); setActiveTask((curr) => (curr === "migrate" ? null : curr));
    }
  }

  async function doImport() {
    if (busy || previewLoading || geometryCheckBusy || !info || !layerName || !importConn || !targetTable.trim()) return;
    if (preview?.requiresUserChoice && !importEncodingConfirmed) {
      message.warning(previewEncodingIssue && !acceptGarbledText
        ? "检测到乱码文本，请勾选“按原样继续导入（不可自动恢复）”后再导入。"
        : "请先确认源编码并预览属性后再导入。");
      return;
    }
    if (sourceOptionsPending) {
      message.warning("源文件编码已修改，请先应用编码并重新读取图层。");
      return;
    }
    const activeProfile = exchangeProfiles.find((p) => p.id === activeProfileId);
    if (activeProfile) {
      const currentFields = fieldMappings.map((m) => m.source);
      const preflight = preflightExchangeProfile(activeProfile, currentFields, {
        connectionId: importDb.effectiveConnectionId ?? importConn ?? "",
        table: targetTable.trim(),
      });
      if (preflight.needsReconfirmation) {
        message.warning(`交换方案预检提示：${preflight.warnings.join("；")}`);
      }
    }
    const op = globalThis.crypto?.randomUUID?.() ?? `gis-import-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    opRef.current = op;
    const taskId = taskCenterStore.getState().startTask({
      kind: "gis-import",
      title: `GIS 导入 → ${targetTable.trim()}`,
      detail: `${filePath} (${importMode})`,
      isWriteTask: true,
      onCancel: () => { window.dbStudio.gis.cancel(op); },
    });
    setBusy(true); setActiveTask("import"); setProgress(0); setReport(undefined); setImportErrorText(undefined);
    try {
      const result = await window.dbStudio.gis.import(importDb.effectiveConnectionId!, filePath, targetTable.trim(), {
        mode: importMode,
        sourceLayer: layerName || undefined,
        sourceCrs: sourceCrs || undefined,
        targetCrs: targetCrs || undefined,
        coordinateOperation: coordinateOperation.trim() || undefined,
        fieldMappings,
        sourceEncoding: appliedSourceEncoding || undefined,
        acceptGarbledText: importEncodingConfirmed ? true : undefined,
        zipFilenameEncoding: appliedZipFilenameEncoding || undefined,
        spatialFilter: spatialFilter ?? undefined,
        makeValid,
        geometryColumn: geometryColumn.trim() || undefined,
        createSpatialIndex: Boolean(createSpatialIndex && ["postgres", "sqlite", "oracle", "mysql", "mariadb", "sqlserver"].includes(importConnInfo?.engine ?? "")),
        initializeSpatialite: importConnInfo?.engine === "sqlite" && importMode === "create" && initializeSpatialite,
        spatialColumnType: importConnInfo?.engine === "sqlserver" ? sqlServerSpatialColumnType : undefined,
      }, op);
      if (result?.report) setReport(result.report);
      if (result?.ok) {
        setProgress(100);
        taskCenterStore.getState().completeTask(
          taskId,
          `导入完成 · 共 ${result.report?.successfulFeatures ?? "未知"} 个要素`,
        );
        if (activeProfile) {
          const updated = saveExchangeProfile({
            ...activeProfile,
            history: [
              {
                at: Date.now(),
                sourcePath: filePath,
                targetConnectionId: importDb.effectiveConnectionId ?? importConn ?? "",
                targetTable: targetTable.trim(),
                status: "succeeded" as const,
                rowCount: result.report?.successfulFeatures ?? undefined,
              },
              ...activeProfile.history,
            ].slice(0, 20),
          });
          setExchangeProfiles(updated);
        }
        message.success({ content: `矢量数据导入完成 · 共导入 ${result.report?.successfulFeatures ?? "未知"} 个要素`, duration: 8 });
      } else {
        const err = result?.error ?? "导入失败。";
        taskCenterStore.getState().failTask(taskId, err);
        setImportErrorText(err);
        message.error({ content: err, duration: 8 });
      }
    } catch (e) {
      const err = errorText(e, "导入失败。");
      taskCenterStore.getState().failTask(taskId, err);
      setImportErrorText(err);
      message.error({ content: err, duration: 8 });
    }
    finally { setBusy(false); setActiveTask((curr) => (curr === "import" ? null : curr)); opRef.current = null; }
  }

  async function checkGeometry() {
    if (!info || !filePath || !layerName || busy || previewLoading) return;
    if (sourceOptionsPending) {
      message.warning("源文件编码已修改，请先应用编码并重新读取图层。");
      return;
    }
    const request = ++geometryRequest.current;
    setGeometryCheckBusy(true);
    setGeometryReport(undefined);
    try {
      const result = await window.dbStudio.gis.validate(filePath, {
        sourceLayer: layerName,
        sourceEncoding: appliedSourceEncoding || undefined,
        acceptGarbledText: importEncodingConfirmed ? true : undefined,
        zipFilenameEncoding: appliedZipFilenameEncoding || undefined,
      });
      if (request === geometryRequest.current) setGeometryReport(result);
    } catch (error) {
      if (request === geometryRequest.current) message.error(error instanceof Error ? error.message : "几何检查失败。");
    } finally {
      if (request === geometryRequest.current) setGeometryCheckBusy(false);
    }
  }

  async function doExport() {
    if (!exportConn || !sourceTable || !outputPath.trim()) { message.warning("请选择源表并填写输出路径。"); return; }
    const op = globalThis.crypto?.randomUUID?.() ?? `gis-export-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    opRef.current = op;
    setBusy(true); setActiveTask("export"); setProgress(0); setExportReport(undefined); setExportSuccess(undefined); setExportErrorText(undefined);
    const normalizedOutputPath = outputPathWithExtension(outputPath.trim(), exportFormat);
    setOutputPath(normalizedOutputPath);
    const exportTaskId = taskCenterStore.getState().startTask({
      kind: "gis-export",
      title: `GIS 导出 ${sourceTable}`,
      detail: normalizedOutputPath,
      isWriteTask: false,
      onCancel: () => { window.dbStudio.gis.cancel(op); },
    });
    try {
      const hasExportFieldChanges = exportFieldMappings.some((m) => m.include === false || m.source !== m.target);
      const result = await window.dbStudio.gis.export(exportDb.effectiveConnectionId!, sourceTable, normalizedOutputPath, {
        targetLayerName: exportTargetLayerName.trim() || undefined,
        sourceCrs: exportSourceCrs.trim() || undefined,
        targetCrs: exportTargetCrs.trim() || undefined,
        targetEncoding: exportTargetEncoding.trim() || undefined,
        coordinateOperation: exportCoordinateOperation.trim() || undefined,
        ...(hasExportFieldChanges ? { fieldMappings: exportFieldMappings } : {}),
        datasetCreationOptions: creationOptionsFromText(exportDatasetCreationOptions),
        layerCreationOptions: creationOptionsFromText(exportLayerCreationOptions),
      }, op);
      if (result?.ok) {
        setProgress(100);
        const count = result.dataset?.layers?.[0]?.featureCount ?? null;
        setExportSuccess({ path: normalizedOutputPath, featureCount: count });
        taskCenterStore.getState().completeTask(
          exportTaskId,
          `导出完成 · ${count ?? "未知"} 个要素`,
          [{ label: "导出矢量文件", path: normalizedOutputPath }],
        );
        message.success({ content: `矢量数据导出完成 · 共导出 ${count ?? "未知"} 个要素`, duration: 8 });
      } else {
        if (result?.report) setExportReport(result.report);
        const err = result?.error ?? "导出失败。";
        taskCenterStore.getState().failTask(exportTaskId, err);
        setExportErrorText(err);
        message.error({ content: err, duration: 8 });
      }
    } catch (e) {
      taskCenterStore.getState().failTask(exportTaskId, errorText(e, "导出失败。"));
      const err = errorText(e, "导出失败。");
      setExportErrorText(err);
      message.error({ content: err, duration: 8 });
    }
    finally { setBusy(false); setActiveTask((curr) => (curr === "export" ? null : curr)); opRef.current = null; }
  }

  const crsOptions = useMemo(() => CRS_OPTIONS.map((o) => ({ value: o.value, label: <span className="gx-crs-option">{o.label}<small>{o.desc}</small></span> })), []);
  const layer = info?.layers.find((l) => l.name === layerName);
  const previewEncodingIssue = preview?.encodingIssue;
  const convertEncodingIssue = convertBlockedIssue ?? convertInfo?.encoding?.issue;
  const importEncodingConfirmed = Boolean(previewEncodingIssue && acceptGarbledText);
  const importBlocked = Boolean(preview && preview.requiresUserChoice && !importEncodingConfirmed);
  const convertEncodingConfirmed = Boolean(convertEncodingIssue && acceptGarbledText);
  const convertBlocked = Boolean(convertEncodingIssue && !convertEncodingConfirmed);
  const previewColumns = useMemo(() => (preview?.fields ?? []).map((f) => ({
    title: f.name, dataIndex: f.name, key: f.name, ellipsis: true, width: 140,
    render: (v: unknown) => String(v ?? ""),
  })), [preview]);
  const previewRowIndexes = useMemo(
    () => new Map((preview?.rows ?? []).map((row, index) => [row, index] as const)),
    [preview],
  );
  const selectedAttributes = selectedPreviewFeature === null ? undefined : preview?.rows[selectedPreviewFeature];

  return (
    <WbWorkbench
      className={`gis-exchange${mode === "preview" ? " is-full-height" : ""}`}
      toolbar={
        <WbToolbar>
          <div className="gx-head">
            <div>
              <Title level={5} className="gx-title">
                {mode === "preview" ? "矢量数据预览" : mode === "import" ? "导入矢量数据" : mode === "export" ? "导出矢量数据" : mode === "convert" ? "矢量文件转换" : mode === "edit" ? "图层编辑与配准" : "数据库之间迁移"}
              </Title>
              <div className="gx-subtitle">
                {mode === "preview"
                  ? "QGIS 式多图层矢量预览 · 勾选显隐 · 底图叠加 · 点击查询字段属性"
                  : mode === "import"
                  ? `矢量文件 → 空间数据表${importConnInfo ? ` · 导入到 ${importConnInfo.name}` : ""}`
                  : mode === "export"
                    ? `空间数据表 → 矢量文件${exportConnInfo ? ` · 来自 ${exportConnInfo.name}` : ""}`
                    : mode === "convert"
                      ? "本地矢量文件格式互转（SHP / TAB / GeoJSON / GPKG / FileGDB 等 15 种格式）"
                      : mode === "edit"
                        ? "参考图配准叠加 · 新建/打开矢量图层与数据库表 · 节点/边界编辑 · ArcMap 捕捉"
                        : "跨数据库连接批量迁移数据表与空间字段"}
              </div>
            </div>
            <Segmented
              className="gx-mode-tabs"
              value={mode}
              onChange={(v) => {
                const nextMode = v as Mode;
                setMode(nextMode);
                if (nextMode === "preview") setPreviewVisited(true);
                if (nextMode === "edit") setEditVisited(true);
                setConvertBlockedIssue(undefined);
                setAcceptGarbledText(false);
                setReport(undefined);
                setExportReport(undefined);
                setConvertReport(undefined);
              }}
              options={[
                { value: "preview", label: <span className="gx-mode-tab-label"><Eye size={14} /><span>矢量预览</span></span> },
                { value: "import", label: <span className="gx-mode-tab-label"><ArrowDownToLine size={14} /><span>导入矢量数据</span></span> },
                { value: "export", label: <span className="gx-mode-tab-label"><ArrowUpFromLine size={14} /><span>从数据库导出</span></span> },
                { value: "convert", label: <span className="gx-mode-tab-label"><Repeat size={14} /><span>矢量文件转换</span></span> },
                { value: "migrate", label: <span className="gx-mode-tab-label"><ArrowLeftRight size={14} /><span>数据库之间迁移</span></span> },
                { value: "edit", label: <span className="gx-mode-tab-label"><Pencil size={14} /><span>图层编辑</span></span> },
              ]}
            />
          </div>
        </WbToolbar>
      }
      statusbar={<WbStatusBar left={`GIS 数据交换 · ${mode === "preview" ? "矢量预览" : mode === "import" ? "导入" : mode === "export" ? "导出" : mode === "convert" ? "矢量文件转换" : mode === "edit" ? "图层编辑" : "数据库之间迁移"}`} right={busy ? `处理中 ${progress}%` : geometryCheckBusy ? "正在检查几何…" : "就绪"} />}
    >
      {previewVisited && (
        <div style={{ display: mode === "preview" ? "flex" : "none", flexDirection: "column", flex: 1, minHeight: 0 }}>
          <GisVectorPreviewPage />
        </div>
      )}
      {mode === "preview" ? null : mode === "import" ? (
        <>
          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">1</span><span className="gx-step-title">源文件</span></div>
            <div
              className={`gx-dropzone ${dragging ? "dragover" : ""}`}
              role="button"
              tabIndex={0}
              aria-label="选择矢量文件"
              onClick={() => void pickFile()}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  void pickFile();
                }
              }}
              onDragOver={(e) => { e.preventDefault(); setDragging(true); }}
              onDragLeave={() => setDragging(false)}
              onDrop={(event) => {
                event.preventDefault();
                setDragging(false);
                const file = event.dataTransfer.files[0];
                if (!file || opRef.current) return;
                const path = window.dbStudio.files.pathForFile(file);
                if (path) {
                  void window.dbStudio.files.rememberPath(path).catch(() => undefined);
                  void loadFile(path);
                }
                else message.warning("请拖入本地矢量文件，或点击选择文件。");
              }}
            >
              <FileUp size={28} color="var(--ds-brand)" />
              {filePath ? <><b>{filePath.split(/[\\/]/).pop()}</b><span>{filePath}</span></> : <><b>点击选择或拖拽矢量文件到此处</b><span>选择 .tab 会自动加载同目录的 .dat / .map / .id；也支持 SHP · GeoJSON · KML · GPKG · GML · DXF 等</span></>}
            </div>
            <div className="gx-file-actions">
              <Button size="small" icon={<FolderOpen size={13} />} onClick={() => void pickDirectory()}>选择文件夹（.gdb 等目录型数据）</Button>
              <Text type="secondary">普通矢量文件请直接点上方区域选择文件</Text>
            </div>
            {activeTask === "inspect" && (
              <div role="status" aria-live="polite" style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10, padding: "8px 12px", borderRadius: 6, background: "var(--wb-bg-selected, #e9f1ff)", color: "var(--wb-brand, #1677ff)", fontSize: 12 }}>
                <Spin size="small" />
                <span>正在解析矢量文件元数据与编码，大文件请稍候…</span>
              </div>
            )}
            {info && (
              <div className="gx-encoding-summary">
                编码：{info.encoding?.detectedEncoding ?? info.encoding?.declaredEncoding ?? "未识别"}
                （{info.encoding?.source ?? "unknown"}）· 可在“导入参数”中手动切换
              </div>
            )}
            {info && (
              <div className="gx-field" style={{ marginTop: 12 }}>
                <label>源图层</label>
                <Select aria-label="源图层" value={layerName} disabled={busy} onChange={(name) => {
                  invalidateGeometryReport();
                  setPreview(undefined);
                  setAcceptGarbledText(false);
                  setSelectedPreviewFeature(null);
                  setPreviewLayerVisible(true);
                  setSpatialFilter(null);
                  setFieldMappings([]);
                  setPreviewLoading(true);
                  setLayerName(name);
                  setSourceCrs(info.layers.find((layer) => layer.name === name)?.crs ?? "");
                  if (!targetTableTouched.current) setTargetTable(suggestTable(name));
                }} options={info.layers.map((l) => ({ value: l.name, label: `${l.name} · ${l.featureCount ?? "?"} 要素` }))} />
              </div>
            )}
          </section>

          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">2</span><span className="gx-step-title">目标数据库</span></div>
            <div className="gx-row">
              <div className="gx-field"><label>连接</label><Select value={importConn} onChange={(id) => {
                setImportConn(id);
                if (!targetTableTouched.current && layerName) setTargetTable(suggestTable(layerName, connections.find((connection) => connection.id === id)));
              }} options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))} /></div>
              {importDb.canSwitch && (
                <div className="gx-field"><label>数据库</label>
                  <Select
                    value={importDb.database || undefined}
                    onChange={(db) => { void importDb.selectDatabase(db); }}
                    options={importDb.databases.map((name) => ({ value: name, label: name }))}
                    showSearch
                    placeholder="选择目标数据库"
                  />
                </div>
              )}
              <div className="gx-field">
                <label>{["postgres", "sqlserver", "oracle"].includes(importConnInfo?.engine ?? "") ? "目标表（schema.table）" : "目标表"}</label>
                <Input value={targetTable} onChange={(e) => { targetTableTouched.current = true; setTargetTable(e.target.value); }} placeholder={importConnInfo?.engine === "postgres" ? "public.roads" : importConnInfo?.engine === "sqlserver" ? "dbo.roads" : importConnInfo?.engine === "oracle" ? "SCHEMA.ROADS" : "roads"} />
              </div>
            </div>
            <div className="gx-field"><label>导入模式</label>
              <Segmented value={importMode} onChange={(v) => setImportMode(v as typeof importMode)} options={[
                { value: "create", label: "新建表" }, { value: "append", label: "追加" }, { value: "overwrite", label: "覆盖" },
              ]} />
            </div>
          </section>

          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">3</span><span className="gx-step-title">导入参数</span></div>
            <div className="gx-row">
              <div className="gx-field"><label>文件编码</label>
                <AutoComplete
                  aria-label="文件编码"
                  value={sourceEncoding}
                  onChange={(value) => { setSourceEncoding(value ?? ""); setAcceptGarbledText(false); invalidateGeometryReport(); }}
                  options={ENCODING_OPTIONS}
                  disabled={!filePath || !supportsEncodingOverride(filePath)}
                  placeholder="自动识别；例如 UTF-8、CP936"
                />
              </div>
              <div className="gx-field"><label>自动识别结果</label>
                <div className="gx-encoding-detected">
                  {!info ? "—" : (info.encoding?.detectedEncoding ?? info.encoding?.declaredEncoding)
                    ? `${info.encoding.detectedEncoding ?? info.encoding.declaredEncoding}${info.encoding.source === "heuristic" ? ` · 置信度 ${Math.round((info.encoding.confidence ?? 0) * 100)}%` : ` · ${info.encoding.source}`}`
                    : "未能识别，请手动选择"}
                </div>
              </div>
            </div>
            {previewEncodingIssue && (
              <Alert
                type="warning"
                showIcon
                style={{ marginBottom: 10 }}
                message="检测到乱码文本，导入前需确认"
                description={
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div>{previewEncodingIssue.message}</div>
                    <div>图层：{previewEncodingIssue.layer ?? layerName ?? "—"}；字段：{previewEncodingIssue.fields.join("、") || "—"}</div>
                    {previewEncodingIssue.samples.length > 0 && (
                      <ul style={{ margin: 0, paddingLeft: 18 }}>
                        {previewEncodingIssue.samples.map((sample, index) => (
                          <li key={`${sample.field ?? "sample"}-${index}`}>
                            {sample.field ? `${sample.field}: ` : ""}<code>{sample.before}</code>
                          </li>
                        ))}
                      </ul>
                    )}
                    <Checkbox
                      checked={acceptGarbledText}
                      disabled={busy}
                      onChange={(event) => setAcceptGarbledText(event.target.checked)}
                    >
                      按原样继续导入（不可自动恢复）
                    </Checkbox>
                  </div>
                }
              />
            )}
            <div className="gx-row">
              <div className="gx-field"><label>源 CRS</label><AutoComplete value={sourceCrs} onChange={setSourceCrs} options={crsOptions} placeholder="EPSG:4326 / GCJ02 / BD09 或留空" /></div>
              <div className="gx-field"><label>目标 CRS</label><AutoComplete value={targetCrs} onChange={setTargetCrs} options={crsOptions} placeholder="EPSG:4326 / GCJ02 / BD09 或留空" /></div>
            </div>
            {describeChinaCrsHint(sourceCrs, targetCrs) && (
              <Alert type="info" showIcon style={{ marginBottom: 10 }} message={describeChinaCrsHint(sourceCrs, targetCrs)} />
            )}
            <Space wrap>
              <Button size="small" loading={geometryCheckBusy} disabled={!info || !layerName || busy || previewLoading || sourceOptionsPending} onClick={() => void checkGeometry()}>检查几何</Button>
              <label><input type="checkbox" checked={makeValid} onChange={(e) => setMakeValid(e.target.checked)} /> 导入前修复无效几何</label>
              {["postgres", "sqlite", "oracle", "mysql", "mariadb", "sqlserver"].includes(importConnInfo?.engine ?? "") && <label><input type="checkbox" checked={createSpatialIndex} onChange={(e) => setCreateSpatialIndex(e.target.checked)} /> 导入后同步创建空间索引</label>}
              {importConnInfo?.engine === "sqlite" && importMode === "create" && <label><input type="checkbox" checked={initializeSpatialite} onChange={(e) => setInitializeSpatialite(e.target.checked)} /> 初始化 SpatiaLite 元数据</label>}
            </Space>
            {importConnInfo?.engine === "sqlserver" && (
              <div className="gx-row gx-engine-options">
                <div className="gx-field"><label>SQL Server 空间列类型</label><Select value={sqlServerSpatialColumnType} onChange={setSqlServerSpatialColumnType} options={[{ value: "geometry", label: "geometry" }, { value: "geography", label: "geography" }]} /></div>
                <div className="gx-field"><label>几何列名</label><Input value={geometryColumn} onChange={(event) => setGeometryColumn(event.target.value)} placeholder="geom" /></div>
              </div>
            )}
            {["postgres", "mysql", "mariadb", "oracle"].includes(importConnInfo?.engine ?? "") && (
              <div className="gx-field gx-engine-options"><label>几何列名</label><Input value={geometryColumn} onChange={(event) => setGeometryColumn(event.target.value)} placeholder="geom" /></div>
            )}
            <Collapse ghost className="gx-advanced" style={{ marginTop: 12 }} activeKey={advanced} onChange={(k) => setAdvanced(k as string[])} items={[{
              key: "advanced",
              label: <span><ChevronDown size={13} /> 高级选项（GDAL / PROJ 参数）</span>,
              children: <div className="gx-row">
                <div className="gx-field" style={{ gridColumn: "1 / -1" }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 6 }}>
                    <label style={{ margin: 0 }}>
                      字段选择、类型与长度映射（已选 {fieldMappings.filter((m) => m.include !== false).length} / {fieldMappings.length}，长度留空默认不限）
                    </label>
                    {fieldMappings.length > 0 && (
                      <Space size={8}>
                        <Select
                          size="small"
                          style={{ width: 150 }}
                          placeholder="加载交换方案 (B5)"
                          value={activeProfileId || undefined}
                          allowClear
                          onChange={(pid) => {
                            setActiveProfileId(pid ?? "");
                            const found = exchangeProfiles.find((p) => p.id === pid);
                            if (found) {
                              if (found.targetTable) setTargetTable(found.targetTable);
                              if (found.targetCrs) setTargetCrs(found.targetCrs);
                              if (found.sourceCrs) setSourceCrs(found.sourceCrs);
                              setMakeValid(found.fixInvalidGeometry);
                              setCreateSpatialIndex(found.createSpatialIndex);
                              message.success(`已应用交换方案：${found.name}`);
                            }
                          }}
                          options={exchangeProfiles.map((p) => ({ value: p.id, label: p.name }))}
                        />
                        <Button
                          size="small"
                          type="link"
                          style={{ padding: 0, height: "auto" }}
                          onClick={() => {
                            const saved = saveExchangeProfile({
                              id: activeProfileId || `gxp-${Date.now()}`,
                              name: `${layerName || "图层"} → ${targetTable || "目标表"}`,
                              encoding: appliedSourceEncoding || "UTF-8",
                              sourceCrs: sourceCrs || undefined,
                              targetCrs: targetCrs || undefined,
                              writeStrategy: importMode === "overwrite" ? "overwrite" : importMode === "append" ? "append" : "create",
                              targetConnectionId: importDb.effectiveConnectionId ?? importConn ?? "",
                              targetTable: targetTable.trim(),
                              geomColumn: geometryColumn.trim() || "geom",
                              checkGeometry: true,
                              fixInvalidGeometry: makeValid,
                              createSpatialIndex,
                              fieldMappings: fieldMappings.map((m) => ({
                                sourceField: m.source,
                                targetField: m.target,
                                targetType: m.targetType,
                                include: m.include !== false,
                              })),
                              history: exchangeProfiles.find((p) => p.id === activeProfileId)?.history ?? [],
                              updatedAt: Date.now(),
                            });
                            setExchangeProfiles(saved);
                            if (saved[0]) setActiveProfileId(saved[0].id);
                            message.success("已保存 GIS 交换方案 (B5)");
                          }}
                        >
                          保存方案
                        </Button>
                        {activeProfileId && (
                          <Button
                            size="small"
                            type="link"
                            style={{ padding: 0, height: "auto" }}
                            onClick={() => {
                              const cur = exchangeProfiles.find((p) => p.id === activeProfileId);
                              if (!cur) return;
                              const copy = duplicateExchangeProfile(cur);
                              const next = saveExchangeProfile(copy);
                              setExchangeProfiles(next);
                              setActiveProfileId(copy.id);
                              message.success(`已复制方案：${copy.name}`);
                            }}
                          >
                            复制方案
                          </Button>
                        )}
                        <Button size="small" type="link" style={{ padding: 0, height: "auto" }} onClick={() => setFieldMappings((cur) => cur.map((x) => ({ ...x, include: true })))}>全选</Button>
                        <Button size="small" type="link" style={{ padding: 0, height: "auto" }} onClick={() => setFieldMappings((cur) => cur.map((x) => ({ ...x, include: false })))}>全不选</Button>
                      </Space>
                    )}
                  </div>
                  {fieldMappings.length > 0 && (
                    <div
                      style={{
                        display: "grid",
                        gridTemplateColumns: "22px minmax(110px, 1.1fr) 115px 14px minmax(110px, 1.1fr) 132px 78px",
                        gap: 6,
                        alignItems: "center",
                        fontSize: 11,
                        color: "var(--wb-text-muted, #64748b)",
                        padding: "0 4px 4px 0",
                      }}
                    >
                      <span />
                      <span>源字段</span>
                      <span>源类型</span>
                      <span />
                      <span>目标字段</span>
                      <span>目标类型</span>
                      <span>字符长度</span>
                    </div>
                  )}
                  <div style={{ maxHeight: 240, overflowY: "auto", paddingRight: 4 }}>
                    {fieldMappings.map((m, i) => {
                      const included = m.include !== false;
                      const fieldMeta = layer?.fields.find((f) => f.name === m.source);
                      const isStringEffective = m.targetType === "string"
                        || (!m.targetType && /^string$/i.test(fieldMeta?.type ?? ""));
                      return (
                        <div
                          key={m.source}
                          style={{
                            display: "grid",
                            gridTemplateColumns: "22px minmax(110px, 1.1fr) 115px 14px minmax(110px, 1.1fr) 132px 78px",
                            gap: 6,
                            alignItems: "center",
                            marginBottom: 4,
                            opacity: included ? 1 : 0.55,
                          }}
                        >
                          <Checkbox
                            checked={included}
                            onChange={(e) => setFieldMappings((cur) => cur.map((x, j) => j === i ? { ...x, include: e.target.checked } : x))}
                          />
                          <Input size="small" value={m.source} readOnly title={m.source} />
                          <Tag style={{ margin: 0, textAlign: "center", overflow: "hidden", textOverflow: "ellipsis" }} title={formatSourceFieldType(fieldMeta)}>
                            {formatSourceFieldType(fieldMeta)}
                          </Tag>
                          <span style={{ textAlign: "center", color: "var(--wb-text-muted, #94a3b8)" }}>→</span>
                          <Input
                            size="small"
                            value={m.target}
                            disabled={!included}
                            onChange={(e) => setFieldMappings((cur) => cur.map((x, j) => j === i ? { ...x, target: e.target.value } : x))}
                          />
                          <Select
                            size="small"
                            disabled={!included}
                            value={m.targetType ?? ""}
                            options={GIS_TARGET_TYPE_OPTIONS}
                            onChange={(nextType) => setFieldMappings((cur) => cur.map((x, j) => {
                              if (j !== i) return x;
                              const typed = (nextType || undefined) as GisFieldMapping["targetType"];
                              const staysString = typed === "string" || (!typed && /^string$/i.test(fieldMeta?.type ?? ""));
                              return {
                                ...x,
                                targetType: typed,
                                targetWidth: staysString ? x.targetWidth : undefined,
                              };
                            }))}
                          />
                          <Input
                            size="small"
                            disabled={!included || !isStringEffective}
                            placeholder={isStringEffective ? "不限" : "-"}
                            value={m.targetWidth !== undefined ? String(m.targetWidth) : ""}
                            onChange={(e) => {
                              const raw = e.target.value.replace(/[^\d]/g, "");
                              const parsed = raw ? Number(raw) : undefined;
                              setFieldMappings((cur) => cur.map((x, j) => j === i
                                ? { ...x, targetWidth: parsed && parsed > 0 ? parsed : undefined }
                                : x));
                            }}
                          />
                        </div>
                      );
                    })}
                  </div>
                </div>
                <div>
                  <div className="gx-row">
                    <div className="gx-field"><label>ZIP 成员名编码</label><Input value={zipFilenameEncoding} onChange={(event) => { setZipFilenameEncoding(event.target.value); invalidateGeometryReport(); }} placeholder="默认；必要时填写 UTF-8 / CP936" /></div>
                  </div>
                  <div className="gx-encoding-actions">
                    {sourceOptionsPending && <Text type="secondary">编码已更改，重读图层后再预览或导入。</Text>}
                    <Button size="small" icon={<RefreshCw size={13} />} disabled={!filePath || busy || geometryCheckBusy} onClick={() => void loadFile(filePath)}>应用编码并重新读取</Button>
                  </div>
                  <div className="gx-field" style={{ marginTop: 12 }}><label>坐标操作（PROJ pipeline，可选）</label><Input.TextArea value={coordinateOperation} onChange={(event) => setCoordinateOperation(event.target.value)} rows={3} placeholder="需同时指定目标 CRS" /></div>
                </div>
              </div>,
            }]} />
            <div style={{ marginTop: 16, textAlign: "right" }}>
              <Button type="primary" className="gx-primary" icon={<Play size={15} />} loading={busy} disabled={previewLoading || geometryCheckBusy || sourceOptionsPending || importBlocked || !info || !layerName || !targetTable.trim() || !importConn} onClick={() => void doImport()}>导入数据</Button>
            </div>
            {activeTask === "import" && (
              <div role="status" aria-live="polite" style={{ marginTop: 12, padding: "10px 12px", borderRadius: 6, border: "1px solid var(--wb-border, #d8dee6)", background: "var(--wb-bg-subtle, #f8fafc)" }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 6, fontSize: 12 }}>
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}><Spin size="small" />正在导入矢量数据至目标表…</span>
                  {opRef.current && <Button size="small" danger onClick={() => { if (opRef.current) void window.dbStudio.gis.cancel(opRef.current); }}>取消导入</Button>}
                </div>
                <Progress percent={Math.round(progress)} size="small" status="active" />
              </div>
            )}
          </section>

          {previewLoading && !preview && (
            <section className="gx-card" role="status" aria-live="polite">
              <div className="gx-step-head"><span className="gx-step-num">…</span><span className="gx-step-title">数据与字段预览</span></div>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "center", gap: 10, padding: "36px 16px", color: "var(--wb-text-secondary, #64748b)", fontSize: 13 }}>
                <Spin />
                <span>正在加载图层几何与属性预览，大文件请稍候…</span>
              </div>
            </section>
          )}

          {layer && preview && (
            <section className="gx-card">
              <div className="gx-step-head" style={{ justifyContent: "space-between" }}>
                <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                  <span className="gx-step-num">✓</span>
                  <span className="gx-step-title">数据与字段预览</span>
                </span>
                <Button
                  size="small"
                  icon={<Printer size={13} />}
                  onClick={() => {
                    const effectiveCrs = sourceCrs || layer.crs || undefined;
                    const geomType = layer.geometryType || "";
                    const geomKind: "point" | "line" | "polygon" = /line/i.test(geomType)
                      ? "line"
                      : /poly/i.test(geomType)
                        ? "polygon"
                        : "point";
                    const samples: PreviewSampleFeature[] = [];
                    const budget = { remaining: 200 };
                    const boundsAcc = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity };
                    const step = preview.features.length > 200 ? preview.features.length / 200 : 1;
                    for (let i = 0; i < preview.features.length && budget.remaining > 0; i += step) {
                      const feat = preview.features[Math.floor(i)];
                      if (feat?.geometry) extractSamplesFromGeometry(feat.geometry, samples, budget, boundsAcc);
                    }
                    const previewBounds: [number, number, number, number] | undefined = Number.isFinite(boundsAcc.minX)
                      ? [boundsAcc.minX, boundsAcc.minY, boundsAcc.maxX, boundsAcc.maxY]
                      : undefined;
                    const activeBounds = spatialFilter
                      ? [spatialFilter.minX, spatialFilter.minY, spatialFilter.maxX, spatialFilter.maxY] as [number, number, number, number]
                      : previewBounds;
                    const crsKind = detectMapCrsKind({
                      crsText: effectiveCrs,
                      bounds: activeBounds ? { minX: activeBounds[0], minY: activeBounds[1], maxX: activeBounds[2], maxY: activeBounds[3] } : undefined,
                    });
                    const basemaps = loadBasemaps().filter((b) => b.enabled);
                    const activeBmId = loadActiveBasemapId();
                    const activeBm = basemaps.find((b) => b.id === activeBmId) ?? basemaps[0];
                    const printLayer = createDefaultLayerSpec(
                      {
                        kind: "localFile",
                        path: filePath,
                        layerName: layerName || null,
                        sourceCrs: effectiveCrs ?? null,
                        encoding: appliedSourceEncoding || null,
                        openOptions: [],
                      },
                      layerName || filePath.split(/[\\/]/).pop() || "矢量图层",
                      geomKind,
                    );
                    const detail: MapPrintLaunchContext = {
                      sourceLabel: "GIS 数据交换",
                      title: layerName || undefined,
                      extent: activeBounds && (crsKind === "4326" || crsKind === "3857")
                        ? {
                          mode: "bbox",
                          crs: crsKind === "3857" ? "EPSG:3857" : "EPSG:4326",
                          minX: activeBounds[0],
                          minY: activeBounds[1],
                          maxX: activeBounds[2],
                          maxY: activeBounds[3],
                        }
                        : undefined,
                      basemap: activeBm ? basemapConfigToPrintSpec(activeBm) : undefined,
                      layers: [{
                        layer: printLayer,
                        isSessionTemp: false,
                        sampleFeatures: crsKind === "4326" ? samples : undefined,
                        bounds: crsKind === "4326" ? activeBounds : undefined,
                      }],
                    };
                    window.dispatchEvent(new CustomEvent("db-studio:open-map-print", { detail }));
                  }}
                >
                  高清出图
                </Button>
              </div>
              <div className="gx-map-workspace">
                <GisPreviewMap
                  features={preview.features}
                  totalFeatureCount={preview.featureCount}
                    geometrySimplified={preview.geometrySimplified}
                  selectedExtent={spatialFilter}
                  coordinateReference={sourceCrs || (layer.crs ?? undefined)}
                  selectedFeatureIndex={selectedPreviewFeature}
                  visible={previewLayerVisible}
                  disabled={busy || geometryCheckBusy || sourceOptionsPending}
                  onExtentChange={setSpatialFilter}
                  onFeatureSelect={setSelectedPreviewFeature}
                />
                <aside className="gx-inspect-sidebar" aria-label="图层与要素检查">
                  <section className="gx-layer-panel">
                    <div className="gx-inspector-heading"><Layers3 size={14} /><b>图层</b><span>1</span></div>
                    <Checkbox
                      className="gx-layer-toggle"
                      checked={previewLayerVisible}
                      onChange={(event) => setPreviewLayerVisible(event.target.checked)}
                      disabled={busy || geometryCheckBusy}
                    >
                      <span className="gx-layer-swatch" />
                      <span className="gx-layer-name" title={layerName}>{layerName}</span>
                    </Checkbox>
                    <dl className="gx-layer-metadata">
                      <div><dt>几何</dt><dd>{layer.geometryType || "未知"}</dd></div>
                      <div><dt>坐标系</dt><dd>{sourceCrs || layer.crs || "未定义"}</dd></div>
                      <div><dt>要素总数</dt><dd>{layer.featureCount ?? "未知"}</dd></div>
                    </dl>
                  </section>
                  <section className="gx-identify-panel" aria-live="polite">
                    <div className="gx-inspector-heading">
                      {previewLayerVisible ? <Eye size={14} /> : <EyeOff size={14} />}
                      <b>识别结果</b>
                      {selectedPreviewFeature !== null && <Tag color="blue">#{selectedPreviewFeature + 1}</Tag>}
                    </div>
                    {selectedAttributes ? (
                      <dl className="gx-feature-attributes">
                        {preview.fields.map((field) => (
                          <div key={field.name}>
                            <dt title={field.name}>{field.name}</dt>
                            <dd title={formatPreviewValue(selectedAttributes[field.name])}>{formatPreviewValue(selectedAttributes[field.name])}</dd>
                          </div>
                        ))}
                      </dl>
                    ) : (
                      <div className="gx-identify-empty">切换到“识别要素”后点击地图，或选择下方属性表中的一行。</div>
                    )}
                    <div className="gx-inspector-footnote">只检查当前预览样本，不会查询整层数据。</div>
                  </section>
                </aside>
              </div>
              <div className="gx-preview-table-heading">
                <b>属性表</b>
                <span>显示 {preview.rows.length} 条样本 / {preview.featureCount ?? "未知"} 个要素 · 点击行定位地图</span>
              </div>
              <div className="gx-preview-wrap">
                  <Table
                  size="small"
                    pagination={{ defaultPageSize: 100, pageSizeOptions: ["50", "100", "250"], showSizeChanger: true, size: "small" }}
                    dataSource={preview.rows}
                    rowKey={(record) => previewRowIndexes.get(record) ?? 0}
                  columns={previewColumns}
                    rowClassName={(record) => previewRowIndexes.get(record) === selectedPreviewFeature ? "gx-feature-row-selected" : ""}
                    onRow={(record) => ({ onClick: () => setSelectedPreviewFeature(previewRowIndexes.get(record) ?? null) })}
                  scroll={{ x: "max-content", y: 210 }}
                />
              </div>
            </section>
          )}
          {geometryReport && (
            <section className="gx-card gx-geometry-report" aria-live="polite">
              <div className="gx-step-head"><span className="gx-step-num">✓</span><span className="gx-step-title">几何检查报告 · {geometryReport.layer}</span></div>
              <Alert
                showIcon
                type={geometryReport.issueCount > 0 ? "warning" : "success"}
                message={geometryReport.issueCount > 0 ? `发现 ${geometryReport.issueCount} 个几何问题` : "未发现可检查的几何问题"}
                description={`要素 ${geometryReport.featureCount ?? "未知"} · 展示 ${geometryReport.issues.length} 个样例${geometryReport.issuesTruncated ? "（样例已截断）" : ""}`}
              />
              {geometryReport.geometryCounts.length > 0 && (
                <div className="gx-geometry-counts">
                  {geometryReport.geometryCounts.map((count) => <Tag key={count.field ?? "geometry"}>{count.field || "几何"} · 空值 {count.nullGeometryCount} · 空几何 {count.emptyGeometryCount}</Tag>)}
                </div>
              )}
              {geometryReport.issues.length > 0 && (
                <ol className="gx-geometry-issues">
                  {geometryReport.issues.map((issue, index) => <li key={`${index}-${issue.reason}`}><b>{issue.reason}</b>{issue.locations.length > 0 && <Text type="secondary"> · {issue.locations.map((point) => `${point.x}, ${point.y}`).join("；")}</Text>}</li>)}
                </ol>
              )}
              {geometryReport.warnings.map((warning) => <div key={warning} className="gx-geometry-warning">{warning}</div>)}
            </section>
          )}
          {report && report.status === "completed" && (
            <Alert
              showIcon
              closable
              type="success"
              message="矢量数据导入完成"
              description={`成功导入 ${report.successfulFeatures ?? "未知"} 个要素 / 失败 ${report.failedFeatures ?? 0} 个${createSpatialIndex ? "（已同步创建空间索引）" : ""}`}
            />
          )}
          {report && report.status === "cancelled" && (
            <Alert
              showIcon
              closable
              type="warning"
              message="导入已取消"
              description={`成功 ${report.successfulFeatures ?? 0} / 失败 ${report.failedFeatures ?? 0}`}
            />
          )}
          {((report && report.status !== "completed" && report.status !== "cancelled") || importErrorText) && (() => {
            const diag = diagnoseGisFailure(importErrorText, report);
            return (
              <Alert
                showIcon
                closable
                type="error"
                message={<span>导入失败 · <Tag color="error" style={{ marginInlineStart: 4 }}>{diag.category}</Tag></span>}
                description={
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div>{diag.hint}</div>
                    <pre style={{ margin: 0, padding: "6px 8px", borderRadius: 4, background: "rgba(0,0,0,0.04)", fontSize: 12, whiteSpace: "pre-wrap", wordBreak: "break-word", maxHeight: 160, overflowY: "auto" }}>{diag.detail}</pre>
                    {diag.warnings.length > 0 && <div style={{ fontSize: 12, color: "var(--wb-text-secondary)" }}>附带提示：{diag.warnings.join("；")}</div>}
                  </div>
                }
              />
            );
          })()}
        </>
      ) : mode === "export" ? (
        <>
          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">1</span><span className="gx-step-title">源数据库与表</span></div>
            <div className="gx-row">
              <div className="gx-field"><label>连接</label><Select value={exportConn} onChange={(v) => { setExportConn(v); setSourceTable(""); setExportReport(undefined); }} options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))} /></div>
              {exportDb.canSwitch && (
                <div className="gx-field"><label>数据库</label>
                  <Select
                    value={exportDb.database || undefined}
                    onChange={(db) => { setSourceTable(""); setExportReport(undefined); void exportDb.selectDatabase(db); }}
                    options={exportDb.databases.map((name) => ({ value: name, label: name }))}
                    showSearch
                    placeholder="选择源数据库"
                  />
                </div>
              )}
              <div className="gx-field"><label>源表</label>
                <RemoteTableSelect
                  connectionId={exportDb.effectiveConnectionId}
                  tables={exportTables}
                  valueMode="qualified"
                  truncated={exportTablesTruncated}
                  value={sourceTable || undefined}
                  onChange={setSourceTable}
                  placeholder="选择或输入表名搜索"
                />
              </div>
            </div>
            <Button size="small" icon={<RefreshCw size={13} />} onClick={() => void loadExportTables()}>刷新表清单</Button>
          </section>

          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">2</span><span className="gx-step-title">导出格式与参数</span></div>
            <div className="gx-field"><label>输出格式</label>
              <div className="gx-format-pills">
                {EXPORT_FORMATS.map((f) => <span key={f.value} className={`gx-format-pill ${exportFormat === f.value ? "active" : ""}`} onClick={() => { setExportFormat(f.value); setOutputPath((p) => p ? outputPathWithExtension(p, f.value) : p); }}>{f.label}</span>)}
              </div>
            </div>
            <div className="gx-field"><label>输出路径</label>
              <Space.Compact style={{ width: "100%" }}>
                <Input value={outputPath} onChange={(e) => setOutputPath(e.target.value)} placeholder={`选择路径并保存为 ${exportFormat}`} />
                <Button icon={<FolderOpen size={13} />} onClick={async () => {
                  try {
                    const p = await window.dbStudio.files.saveVector();
                    if (p) setOutputPath(outputPathWithExtension(p, exportFormat));
                  } catch (error) {
                    message.error(error instanceof Error ? error.message : "选择保存路径失败。");
                  }
                }}>选择路径</Button>
              </Space.Compact>
            </div>
            <div className="gx-row">
              <div className="gx-field"><label>输出图层名（可选）</label><Input value={exportTargetLayerName} onChange={(event) => setExportTargetLayerName(event.target.value)} placeholder="留空使用文件名" /></div>
              <div className="gx-field"><label>源 CRS（可选）</label><AutoComplete value={exportSourceCrs} onChange={setExportSourceCrs} options={crsOptions} placeholder="默认读取表 CRS；GCJ02 / BD09 可手动指定" /></div>
              <div className="gx-field"><label>目标 CRS</label><AutoComplete value={exportTargetCrs} onChange={setExportTargetCrs} options={crsOptions} placeholder="EPSG:4326 / GCJ02 / BD09 或留空" /></div>
            </div>
            {describeChinaCrsHint(exportSourceCrs, exportTargetCrs) && (
              <Alert type="info" showIcon style={{ marginBottom: 10 }} message={describeChinaCrsHint(exportSourceCrs, exportTargetCrs)} />
            )}
            <div className="gx-field"><label>目标文本编码</label><Input value={exportTargetEncoding} onChange={(event) => setExportTargetEncoding(event.target.value)} placeholder="默认；SHP / TAB 可指定 UTF-8、CP936" /></div>
            <Collapse ghost className="gx-advanced" activeKey={advanced} onChange={(k) => setAdvanced(k as string[])} items={[{
              key: "advanced",
              label: <span><ChevronDown size={13} /> 高级选项（字段筛选映射 / GDAL / PROJ 参数）</span>,
              children: <div className="gx-row">
                {exportFieldMappings.length > 0 && (
                  <div className="gx-field">
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 6 }}>
                      <label style={{ margin: 0 }}>
                        导出字段（已选 {exportFieldMappings.filter((m) => m.include !== false).length} / {exportFieldMappings.length}，未勾选字段不导出）
                      </label>
                      <Space size={4}>
                        <Button size="small" type="link" style={{ padding: 0, height: "auto" }} onClick={() => setExportFieldMappings((cur) => cur.map((x) => ({ ...x, include: true })))}>全选</Button>
                        <Button size="small" type="link" style={{ padding: 0, height: "auto" }} onClick={() => setExportFieldMappings((cur) => cur.map((x) => ({ ...x, include: false })))}>全不选</Button>
                      </Space>
                    </div>
                    <div style={{ maxHeight: 200, overflowY: "auto", paddingRight: 4 }}>
                      {exportFieldMappings.map((m, i) => {
                        const included = m.include !== false;
                        return (
                          <Space key={m.source} size={6} style={{ width: "100%", marginBottom: 4, opacity: included ? 1 : 0.55 }}>
                            <Checkbox
                              checked={included}
                              onChange={(e) => setExportFieldMappings((cur) => cur.map((x, j) => j === i ? { ...x, include: e.target.checked } : x))}
                            />
                            <Input size="small" value={m.source} readOnly style={{ width: 120 }} />
                            <span>→</span>
                            <Input
                              size="small"
                              value={m.target}
                              disabled={!included}
                              onChange={(e) => setExportFieldMappings((cur) => cur.map((x, j) => j === i ? { ...x, target: e.target.value } : x))}
                            />
                          </Space>
                        );
                      })}
                    </div>
                  </div>
                )}
                <div><div className="gx-field"><label>数据集创建选项（NAME=VALUE，每行一个）</label><Input.TextArea value={exportDatasetCreationOptions} onChange={(event) => setExportDatasetCreationOptions(event.target.value)} rows={2} placeholder="VERSION=1.2" /></div><div className="gx-field"><label>图层创建选项</label><Input.TextArea value={exportLayerCreationOptions} onChange={(event) => setExportLayerCreationOptions(event.target.value)} rows={2} placeholder="SPATIAL_INDEX=NO" /></div><div className="gx-field"><label>坐标操作（PROJ pipeline）</label><Input.TextArea value={exportCoordinateOperation} onChange={(event) => setExportCoordinateOperation(event.target.value)} rows={2} placeholder="需同时指定目标 CRS" /></div></div>
              </div>,
            }]} />
            <div style={{ marginTop: 16, textAlign: "right" }}>
              <Button type="primary" className="gx-primary" icon={<ArrowUpFromLine size={15} />} loading={busy} disabled={!sourceTable || !outputPath.trim() || !exportConn} onClick={() => void doExport()}>选择路径并导出</Button>
            </div>
            {activeTask === "export" && (
              <div role="status" aria-live="polite" style={{ marginTop: 12, padding: "10px 12px", borderRadius: 6, border: "1px solid var(--wb-border, #d8dee6)", background: "var(--wb-bg-subtle, #f8fafc)" }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 6, fontSize: 12 }}>
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}><Spin size="small" />正在从数据库导出矢量文件…</span>
                  {opRef.current && <Button size="small" danger onClick={() => { if (opRef.current) void window.dbStudio.gis.cancel(opRef.current); }}>取消导出</Button>}
                </div>
                <Progress percent={Math.round(progress)} size="small" status="active" />
              </div>
            )}
          </section>
          {exportSuccess && (
            <Alert
              showIcon
              closable
              type="success"
              message="矢量数据导出完成"
              description={`已成功导出 ${exportSuccess.featureCount ?? "未知"} 个要素至：${exportSuccess.path}`}
            />
          )}
          {(exportReport || exportErrorText) && (() => {
            if (exportReport?.status === "cancelled") {
              return <Alert showIcon closable type="warning" message="导出已取消" description={`已处理 ${exportReport.successfulFeatures ?? 0} 个要素`} />;
            }
            const diag = diagnoseGisFailure(exportErrorText, exportReport);
            return (
              <Alert
                showIcon
                closable
                type="error"
                message={<span>导出失败 · <Tag color="error" style={{ marginInlineStart: 4 }}>{diag.category}</Tag></span>}
                description={
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div>{diag.hint}</div>
                    <pre style={{ margin: 0, padding: "6px 8px", borderRadius: 4, background: "rgba(0,0,0,0.04)", fontSize: 12, whiteSpace: "pre-wrap", wordBreak: "break-word", maxHeight: 160, overflowY: "auto" }}>{diag.detail}</pre>
                    {diag.warnings.length > 0 && <div style={{ fontSize: 12, color: "var(--wb-text-secondary)" }}>附带提示：{diag.warnings.join("；")}</div>}
                  </div>
                }
              />
            );
          })()}
        </>
      ) : mode === "convert" ? (
        <>
          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">1</span><span className="gx-step-title">源矢量文件</span></div>
            <div className="gx-field"><label>源文件路径</label>
              <Space.Compact style={{ width: "100%" }}>
                <Input value={convertInputPath} onChange={(e) => { setConvertInputPath(e.target.value); setConvertBlockedIssue(undefined); setAcceptGarbledText(false); }} placeholder="选择待转换的矢量文件或 .gdb 目录" />
                <Button icon={<FileUp size={13} />} onClick={async () => {
                  try {
                    const p = await window.dbStudio.files.openVector();
                    if (p) await inspectConvertFile(p);
                  } catch (error) {
                    message.error(error instanceof Error ? error.message : "选择源文件失败。");
                  }
                }}>选择文件</Button>
                <Button icon={<FolderOpen size={13} />} onClick={async () => {
                  try {
                    const dir = await window.dbStudio.files.openVectorDirectory();
                    if (dir) await inspectConvertFile(dir);
                  } catch (error) {
                    message.error(error instanceof Error ? error.message : "选择文件夹失败。");
                  }
                }}>.gdb 目录</Button>
              </Space.Compact>
            </div>
            {activeTask === "convert-inspect" && (
              <div role="status" aria-live="polite" style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 10, padding: "8px 12px", borderRadius: 6, background: "var(--wb-bg-selected, #e9f1ff)", color: "var(--wb-brand, #1677ff)", fontSize: 12 }}>
                <Spin size="small" />
                <span>正在解析待转换矢量文件的图层与编码，请稍候…</span>
              </div>
            )}
            <div className="gx-row">
              <div className="gx-field"><label>源图层</label>
                <Select
                  value={convertSourceLayer || undefined}
                  onChange={(value) => { setConvertSourceLayer(value); setConvertBlockedIssue(undefined); setAcceptGarbledText(false); }}
                  disabled={!convertInfo?.layers?.length}
                  placeholder="读取文件后自动填充"
                  options={(convertInfo?.layers ?? []).map((l) => ({ value: l.name, label: `${l.name} · ${l.featureCount ?? "?"} 要素` }))}
                />
              </div>
              <div className="gx-field"><label>源文件编码</label>
                <AutoComplete
                  value={convertSourceEncoding}
                  onChange={(value) => {
                    const next = value ?? "";
                    setConvertSourceEncoding(next);
                    setConvertBlockedIssue(undefined);
                    setAcceptGarbledText(false);
                    if (convertInputPath && (next === "" || ENCODING_OPTIONS.some((o) => o.value === next))) {
                      void inspectConvertFile(convertInputPath, next);
                    }
                  }}
                  options={ENCODING_OPTIONS}
                  placeholder={convertInfo?.encoding?.detectedEncoding ? `自动识别：${convertInfo.encoding.detectedEncoding}` : "自动识别；例如 UTF-8、CP936"}
                />
              </div>
            </div>
            {convertEncodingIssue && (
              <Alert
                type="warning"
                showIcon
                style={{ marginBottom: 10 }}
                message="检测到乱码文本，转换前需确认"
                description={
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div>{convertEncodingIssue.message}</div>
                    <div>图层：{convertEncodingIssue.layer ?? convertSourceLayer ?? "—"}；字段：{convertEncodingIssue.fields.join("、") || "—"}</div>
                    {convertEncodingIssue.samples.length > 0 && (
                      <ul style={{ margin: 0, paddingLeft: 18 }}>
                        {convertEncodingIssue.samples.map((sample, index) => (
                          <li key={`${sample.field ?? "sample"}-${index}`}>
                            {sample.field ? `${sample.field}: ` : ""}<code>{sample.before}</code>
                          </li>
                        ))}
                      </ul>
                    )}
                    <Checkbox
                      checked={acceptGarbledText}
                      disabled={busy}
                      onChange={(event) => setAcceptGarbledText(event.target.checked)}
                    >
                      按原样继续转换（不可自动恢复）
                    </Checkbox>
                  </div>
                }
              />
            )}
          </section>

          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">2</span><span className="gx-step-title">目标格式与输出</span></div>
            <div className="gx-field"><label>输出格式</label>
              <div className="gx-format-pills">
                {EXPORT_FORMATS.map((f) => (
                  <span
                    key={f.value}
                    className={`gx-format-pill ${convertFormat === f.value ? "active" : ""}`}
                    onClick={() => {
                      setConvertFormat(f.value);
                      setConvertOutputPath((p) => p ? outputPathWithExtension(p, f.value) : p);
                    }}
                  >
                    {f.label}
                  </span>
                ))}
              </div>
            </div>
            <div className="gx-field"><label>输出路径</label>
              <Space.Compact style={{ width: "100%" }}>
                <Input value={convertOutputPath} onChange={(e) => setConvertOutputPath(e.target.value)} placeholder={`选择路径并保存为 ${convertFormat}`} />
                <Button icon={<FolderOpen size={13} />} onClick={async () => {
                  try {
                    const p = await window.dbStudio.files.saveVector();
                    if (p) setConvertOutputPath(outputPathWithExtension(p, convertFormat));
                  } catch (error) {
                    message.error(error instanceof Error ? error.message : "选择保存路径失败。");
                  }
                }}>选择路径</Button>
              </Space.Compact>
            </div>
            <div className="gx-row">
              <div className="gx-field"><label>输出图层名（可选）</label><Input value={convertTargetLayerName} onChange={(e) => setConvertTargetLayerName(e.target.value)} placeholder="留空使用源图层或文件名" /></div>
              <div className="gx-field"><label>源 CRS（可选）</label><AutoComplete value={convertSourceCrs} onChange={setConvertSourceCrs} options={crsOptions} placeholder="默认读取文件 CRS；GCJ02 / BD09 可手动指定" /></div>
              <div className="gx-field"><label>目标 CRS（可选）</label><AutoComplete value={convertTargetCrs} onChange={setConvertTargetCrs} options={crsOptions} placeholder="EPSG:4326 / GCJ02 / BD09 或留空" /></div>
            </div>
            {describeChinaCrsHint(convertSourceCrs, convertTargetCrs) && (
              <Alert type="info" showIcon style={{ marginBottom: 10 }} message={describeChinaCrsHint(convertSourceCrs, convertTargetCrs)} />
            )}
            <div className="gx-row">
              <div className="gx-field"><label>目标文本编码</label>
                <AutoComplete value={convertTargetEncoding} onChange={(v) => setConvertTargetEncoding(v ?? "")} options={ENCODING_OPTIONS} placeholder="默认 UTF-8；MapInfo/SHP 可选 CP936" />
              </div>
              <div className="gx-field" style={{ justifyContent: "flex-end" }}>
                <label style={{ display: "inline-flex", alignItems: "center", gap: 6, height: 30 }}>
                  <input type="checkbox" checked={convertMakeValid} onChange={(e) => setConvertMakeValid(e.target.checked)} />
                  转换前修复无效几何
                </label>
              </div>
            </div>
            <div style={{ marginTop: 16, textAlign: "right" }}>
              <Button type="primary" className="gx-primary" icon={<Repeat size={15} />} loading={busy} disabled={!convertInputPath.trim() || !convertOutputPath.trim() || convertBlocked} onClick={() => void doConvert()}>开始转换</Button>
            </div>
            {activeTask === "convert" && (
              <div role="status" aria-live="polite" style={{ marginTop: 12, padding: "10px 12px", borderRadius: 6, border: "1px solid var(--wb-border, #d8dee6)", background: "var(--wb-bg-subtle, #f8fafc)" }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 6, fontSize: 12 }}>
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}><Spin size="small" />正在转换矢量文件格式…</span>
                  {opRef.current && <Button size="small" danger onClick={() => { if (opRef.current) void window.dbStudio.gis.cancel(opRef.current); }}>取消转换</Button>}
                </div>
                <Progress percent={Math.round(progress)} size="small" status="active" />
              </div>
            )}
          </section>
          {convertSuccess && (
            <Alert
              showIcon
              closable
              type="success"
              message="矢量文件转换完成"
              description={`已成功转换 ${convertSuccess.featureCount ?? "未知"} 个要素至：${convertSuccess.path}`}
            />
          )}
          {(convertReport || convertErrorText) && (() => {
            if (convertReport?.status === "cancelled") {
              return <Alert showIcon closable type="warning" message="转换已取消" />;
            }
            const diag = diagnoseGisFailure(convertErrorText, convertReport);
            return (
              <Alert
                showIcon
                closable
                type="error"
                message={<span>转换失败 · <Tag color="error" style={{ marginInlineStart: 4 }}>{diag.category}</Tag></span>}
                description={
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div>{diag.hint}</div>
                    <pre style={{ margin: 0, padding: "6px 8px", borderRadius: 4, background: "rgba(0,0,0,0.04)", fontSize: 12, whiteSpace: "pre-wrap", wordBreak: "break-word", maxHeight: 160, overflowY: "auto" }}>{diag.detail}</pre>
                  </div>
                }
              />
            );
          })()}
        </>
      ) : mode === "migrate" ? (
        <>
          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">1</span><span className="gx-step-title">源数据库与源表</span></div>
            <div className="gx-row">
              <div className="gx-field"><label>源连接</label>
                <Select
                  value={migrateSourceConn}
                  onChange={(v) => { setMigrateSourceConn(v); setMigrateSourceTable(""); setMigrateSummary(undefined); }}
                  options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))}
                />
              </div>
              {migrateSourceDb.canSwitch && (
                <div className="gx-field"><label>源数据库</label>
                  <Select
                    value={migrateSourceDb.database || undefined}
                    onChange={(db) => { setMigrateSourceTable(""); setMigrateSummary(undefined); void migrateSourceDb.selectDatabase(db); }}
                    options={migrateSourceDb.databases.map((name) => ({ value: name, label: name }))}
                    showSearch
                    placeholder="选择源数据库"
                  />
                </div>
              )}
              <div className="gx-field"><label>源表</label>
                <RemoteTableSelect
                  connectionId={migrateSourceDb.effectiveConnectionId}
                  tables={migrateSourceTables}
                  valueMode="qualified"
                  truncated={migrateTablesTruncated}
                  value={migrateSourceTable || undefined}
                  onChange={(value) => {
                    setMigrateSourceTable(value);
                    const targetConnInfo = connections.find((c) => c.id === migrateTargetConn);
                    const tableOnly = value.includes(".") ? value.slice(value.indexOf(".") + 1) : value;
                    setMigrateTargetTable(suggestTable(tableOnly, targetConnInfo));
                  }}
                  placeholder="选择或输入表名搜索"
                />
              </div>
            </div>
            <Button size="small" icon={<RefreshCw size={13} />} onClick={() => void loadMigrateTables()}>刷新源表清单</Button>
          </section>

          <section className="gx-card">
            <div className="gx-step-head"><span className="gx-step-num">2</span><span className="gx-step-title">目标数据库与目标表</span></div>
            <div className="gx-row">
              <div className="gx-field"><label>目标连接</label>
                <Select
                  value={migrateTargetConn}
                  onChange={(v) => {
                    setMigrateTargetConn(v);
                    if (migrateSourceTable) {
                      const targetConnInfo = connections.find((c) => c.id === v);
                      const tableOnly = migrateSourceTable.includes(".") ? migrateSourceTable.slice(migrateSourceTable.indexOf(".") + 1) : migrateSourceTable;
                      setMigrateTargetTable(suggestTable(tableOnly, targetConnInfo));
                    }
                  }}
                  options={connections.map((c) => ({ value: c.id, label: `${c.name} · ${c.engine}` }))}
                />
              </div>
              {migrateTargetDb.canSwitch && (
                <div className="gx-field"><label>目标数据库</label>
                  <Select
                    value={migrateTargetDb.database || undefined}
                    onChange={(db) => { void migrateTargetDb.selectDatabase(db); }}
                    options={migrateTargetDb.databases.map((name) => ({ value: name, label: name }))}
                    showSearch
                    placeholder="选择目标数据库"
                  />
                </div>
              )}
              <div className="gx-field"><label>目标表（schema.table）</label>
                <Input value={migrateTargetTable} onChange={(e) => setMigrateTargetTable(e.target.value)} placeholder="例如：public.target_table 或 dbo.target_table" />
              </div>
            </div>
            <div className="gx-row">
              <div className="gx-field"><label>每批写入行数（pageSize）</label>
                <Input value={migratePageSize} onChange={(e) => setMigratePageSize(e.target.value)} placeholder="500" />
              </div>
              <div className="gx-field" />
            </div>
            <div style={{ marginTop: 16, textAlign: "right" }}>
              <Button type="primary" className="gx-primary" icon={<ArrowLeftRight size={15} />} loading={busy} disabled={!migrateSourceConn || !migrateSourceTable || !migrateTargetConn || !migrateTargetTable.trim()} onClick={() => void doMigrate()}>开始迁移</Button>
            </div>
            {activeTask === "migrate" && (
              <div role="status" aria-live="polite" style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 12, padding: "10px 12px", borderRadius: 6, border: "1px solid var(--wb-border, #d8dee6)", background: "var(--wb-bg-subtle, #f8fafc)", fontSize: 12 }}>
                <Spin size="small" />
                <span>正在跨库迁移数据与空间字段（表较大时请稍候）…</span>
              </div>
            )}
          </section>
          {migrateSummary && (
            <Alert
              showIcon
              closable
              type="success"
              message="数据库迁移完成"
              description={`读取 ${migrateSummary.sourceRows} 行，成功写入 ${migrateSummary.insertedRows} 行（共 ${migrateSummary.columns.length} 列）`}
            />
          )}
          {migrateErrorText && (() => {
            const diag = diagnoseGisFailure(migrateErrorText);
            return (
              <Alert
                showIcon
                closable
                type="error"
                message={<span>迁移失败 · <Tag color="error" style={{ marginInlineStart: 4 }}>{diag.category}</Tag></span>}
                description={
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div>{diag.hint}</div>
                    <pre style={{ margin: 0, padding: "6px 8px", borderRadius: 4, background: "rgba(0,0,0,0.04)", fontSize: 12, whiteSpace: "pre-wrap", wordBreak: "break-word", maxHeight: 160, overflowY: "auto" }}>{diag.detail}</pre>
                  </div>
                }
              />
            );
          })()}
        </>
      ) : null}
      {editVisited && (
        <div style={{ display: mode === "edit" ? "block" : "none" }}>
          <GisEditWorkspace connections={connections} />
        </div>
      )}
    
    </WbWorkbench>
  );
}
