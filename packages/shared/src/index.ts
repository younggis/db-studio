import { databaseEngines } from "./database-engines.js";
import type { QueryResultGraph } from "./graph.js";
export { schemaTableKey } from "./schema-table-key.js";
export { databaseEngines };
export {
  getEngineCapabilities,
  getEngineDefaultPort,
  getEngineDisplayName,
  type EngineCapabilities,
  type RowCountMode,
} from "./engine-capabilities.js";
export {
  getCommercialCapabilities,
  type CommercialCapabilities,
  type EnvironmentTag,
  type ExplainMode,
  type RbacSupportLevel,
  type SupportedObjectFlags,
} from "./commercial-capabilities.js";
export { BUILTIN_SNIPPETS, getSnippetsForEngine, type SqlSnippet } from "./snippets.js";
export {
  REPLACEMENT_MOJIBAKE_MARKER,
  countUtf8FffdBytes,
  diagnoseTextEncoding,
  recoveryGradeLabelZh,
  type RecoveryGrade,
  type TextRecoveryDiagnosis,
} from "./encoding-diag.js";
export { cronMatchesLocal, describeSchedule, isCronTaskDue } from "./cron.js";
export { exportMarkdown, exportNdjson, exportSqlInserts } from "./result-export.js";
export { buildGrantRevokeSql, type PrivilegeDiff } from "./rbac.js";
export {
  parseMysqlExplainJson,
  parsePostgresExplainJson,
  type ExplainNode,
  type ExplainPlan,
} from "./explain-parser.js";
export { oracleSdo2dWkbToDimensionalWkb } from "./oracle-gis-wkb.js";
export { decodeGeoPackageGeometry, encodeGeoPackageGeometry, importColumnTypeFromSqliteDeclaration } from "./geopackage.js";
export { decodeSpatiaLiteGeometry, encodeSpatiaLiteGeometry, isSpatiaLiteGeometryBlob } from "./spatialite.js";
export { parseWkbToGeojson, batchParseWkb, getWkbGeometryType } from "./wkb-geojson.js";
export { createChartAccumulator, prepareChartData, type Aggregation, type ChartData, type ChartType } from "./chart-data.js";
export type { GeoJSONGeometry, WkbParseResult, WkbParseOptions } from "./wkb-geojson.js";

export type DatabaseEngine = (typeof databaseEngines)[number];

/**
 * TLS mode for a connection.
 *
 * - `disable`  no TLS (plaintext)
 * - `require`  TLS, but the server certificate is not verified
 * - `verify-ca` TLS, the certificate chain is verified against the system
 *              trust store, but the host name is not checked
 * - `verify-full` TLS with full certificate and host name verification
 *
 * `require` matches PostgreSQL's `sslmode=require`: it protects the
 * connection against passive eavesdropping but not against an active
 * man-in-the-middle. It is the mode to use for a cluster that presents a
 * self-signed certificate, such as a managed Citus deployment.
 *
 * Engine support differs: PostgreSQL and MySQL honour all four modes. The
 * Oracle thin driver can only validate the chain against an Oracle wallet,
 * so without a wallet `verify-ca` degrades to `require`.
 */
export type TlsMode = "disable" | "require" | "verify-ca" | "verify-full";

export const tlsModes: readonly TlsMode[] = ["disable", "require", "verify-ca", "verify-full"];

/** Certificate authorities the user supplied for `verify-ca` / `verify-full`. */
export interface TlsCaCertificate {
  /** PEM encoded certificate authority. */
  pem: string;
  /** Optional label shown in the UI so several CAs can be told apart. */
  label?: string;
}

export interface DatabaseCapabilities {
  sql: boolean;
  documents: boolean;
  schemas: boolean;
  spatial: boolean;
}

export interface QueryExecutionMetrics {
  startTime: Date;
  endTime: Date;
  /** Query execution duration in milliseconds */
  duration: number;
  /** Number of rows returned (SELECT) or affected (INSERT/UPDATE/DELETE); 'unknown' for streaming queries */
  rowCount: number | 'unknown';
  /** Rows affected by DML statements (INSERT/UPDATE/DELETE) */
  affectedRows?: number;
  status: 'success' | 'error' | 'cancelled';
  errorMessage?: string;
}

/** Geometry type for spatial columns */
export type GeometryType =
  | 'Point'
  | 'LineString'
  | 'Polygon'
  | 'MultiPoint'
  | 'MultiLineString'
  | 'MultiPolygon'
  | 'GeometryCollection'
  | 'Unknown';

/** Extended column metadata for query results */
export interface QueryResultColumn {
  name: string;
  /** Original database type name */
  dataType?: string;
  /** Geometry type if this is a spatial column */
  geometryType?: GeometryType;
  /** SRID (Spatial Reference System Identifier) for spatial columns */
  srid?: number | null;
  /** Coordinate dimension: 2=XY, 3=XYZ or XYM, 4=XYZM */
  coordinateDimension?: 2 | 3 | 4;
}

export interface DeferredCellValue {
  __dbStudioDeferred: true;
  preview: string;
  length: number;
  kind: "text" | "binary" | "spatial" | "mvt";
}

export function isDeferredCellValue(value: unknown): value is DeferredCellValue {
  return typeof value === "object" && value !== null
    && (value as { __dbStudioDeferred?: unknown }).__dbStudioDeferred === true
    && typeof (value as { preview?: unknown }).preview === "string";
}

export interface QueryResult {
  columns: string[];
  rows: Record<string, unknown>[];
  rowCount: number;
  command?: string;
  /** Execution metrics including timing, row counts, and status */
  metrics?: QueryExecutionMetrics;
  /** Extended column metadata with geometry information */
  columnMetadata?: QueryResultColumn[];
  /** Present when the desktop grid leaves rows or large values out of its preview. */
  preview?: { hasMore?: boolean; omittedRows: number; omittedCells: number; omittedFields?: [rowIndex: number, fields: string[]][] };
  /** Sidecar cache handle for hydrating full un-truncated cells/geometries on demand. */
  resultId?: string;
  /** True when large cell payloads (e.g. geometries/blobs) were deferred in the initial table payload. */
  deferredLargeValues?: boolean;
  /** Optional normalized graph payload for graph-capable engines (e.g. Neo4j). */
  graph?: QueryResultGraph;
}

export interface QueryResultBatch {
  columns: string[];
  rows: Record<string, unknown>[];
  /** Number of rows in this batch, or affected rows for a non-row statement. */
  rowCount: number;
  command?: string;
}

/** A database value that must be consumed as a stream by queryStream callers. */
export interface QueryStreamCell {
  readonly __dbStudioQueryStreamCell: true;
  /** UTF-8 text is emitted as a JSON string; binary data follows Buffer.toJSON(). */
  readonly encoding: "utf8" | "buffer";
  readonly stream: AsyncIterable<string | Uint8Array>;
  destroy(): void;
}

export function isQueryStreamCell(value: unknown): value is QueryStreamCell {
  if (!value || typeof value !== "object") return false;
  const cell = value as Partial<QueryStreamCell>;
  return cell.__dbStudioQueryStreamCell === true
    && (cell.encoding === "utf8" || cell.encoding === "buffer")
    && typeof cell.stream?.[Symbol.asyncIterator] === "function"
    && typeof cell.destroy === "function";
}

export interface QueryStreamOptions {
  /** Maximum rows retained by the adapter before yielding to its consumer. */
  batchSize?: number;
  /** Whether an adapter may retry with a buffered query when a cursor is unavailable. */
  allowBufferedFallback?: boolean;
  signal?: AbortSignal;
}

export interface ParameterizedSqlStatement {
  sql: string;
  parameters: unknown[];
}

export interface TableRowChange {
  primaryKeyValues: Record<string, unknown>;
  values: Record<string, unknown>;
}

export { buildTimeRangeSql } from "./time-range.js";
export {
  TABLE_IMPORT_ENCODING_OPTIONS,
  TABLE_IMPORT_DELIMITER_OPTIONS,
  normalizeTableImportEncoding,
} from "./table-import.js";
export {
  GRAPH_RUST_NODE_LIMIT,
  GRAPH_WEB_NODE_LIMIT,
  graphSpatialEdges,
  normalizeGraphResult,
  type GraphEdge,
  type GraphNode,
  type GraphSpatialEdges,
  type GraphSpatialLine,
  type GraphSpatialPoint,
  type QueryResultGraph,
} from "./graph.js";

export interface TableInfo {
  timeSeriesKind?: "stable" | "child" | "normal";
  stableName?: string;
  distribution?: string;
  schema: string;
  name: string;
  type: "table" | "view";
  comment?: string | null;
  /** Parent table name when this table is a partition child. */
  parentName?: string | null;
  /**
   * Number of child partitions when this table is a partitioned parent.
   *
   * Partition children are excluded from the main listing and fetched lazily,
   * so the count lets the object browser show "分区 (N)" without pulling every
   * child row across the IPC boundary.
   */
  partitionCount?: number;
}

export interface DatabaseFunctionInfo {
  schema: string;
  name: string;
  /** Argument types/names used to distinguish overloaded functions. */
  signature: string;
  returnType?: string;
  /** Oracle packaged functions are displayed as Package.Function. */
  packageName?: string;
}

export interface ColumnInfo {
  name: string;
  dataType: string;
  /** Maximum declared string/binary length where the engine exposes it; -1 means MAX. */
  maximumLength?: number | null;
  nullable: boolean;
  defaultValue: string | null;
  primaryKey: boolean;
  ordinalPosition: number;
  comment?: string | null;
}

export interface TableForeignKeyInfo {
  name: string;
  columns: string[];
  referencedSchema?: string;
  referencedTable: string;
  referencedColumns: string[];
}

export interface TableIndexInfo {
  name: string;
  columns: string[];
  unique: boolean;
  primaryKey: boolean;
  method?: string;
}

export { parseTabularData, queryResultToCsv } from "./format.js";
export type { TabularData } from "./format.js";
export {
  formatSelectionAsPlainText,
  formatSelectionAsCsv,
  formatSelectionAsJson,
  formatSelectionAsInsert,
  formatSelectionWithHeaders,
  calculateSelectionStats,
  isSelectionTooLarge,
} from "./result-formatters.js";
export type { SelectionStats } from "./result-formatters.js";
export { parseExcelWorkbook, queryResultToXlsx } from "./spreadsheet.js";
export {
  appendQueryHistory,
  clearQueryHistory,
  createEmptyQueryHistorySnapshot,
  normalizeQueryHistorySnapshot,
  parseQueryExecutionRecord,
  parseQueryFavorite,
  removeQueryFavorite,
  upsertQueryFavorite,
  normalizeQueryHistoryRetention,
  setQueryHistoryRetention,
  MAX_QUERY_HISTORY_ENTRIES,
  MAX_QUERY_FAVORITES,
  MAX_QUERY_SQL_LENGTH,
  MIN_QUERY_HISTORY_ENTRIES,
  MAX_QUERY_HISTORY_ENTRIES_LIMIT,
  MAX_QUERY_HISTORY_RETENTION_DAYS,
  DEFAULT_QUERY_HISTORY_RETENTION,
} from "./query-history.js";
export type { QueryExecutionRecord, QueryFavorite, QueryHistorySnapshot, QueryHistoryRetention } from "./query-history.js";

export interface ColumnInfo {
  name: string;
  dataType: string;
  nullable: boolean;
  defaultValue: string | null;
  primaryKey: boolean;
  ordinalPosition: number;
}

export interface SpatialTransferValue {
  kind: "db-studio-spatial-wkb";
  spatialType: "geometry" | "geography";
  wkb: Uint8Array;
  srid: number | null;
}

export function isSpatialTransferValue(value: unknown): value is SpatialTransferValue {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Partial<SpatialTransferValue>;
  return candidate.kind === "db-studio-spatial-wkb"
    && (candidate.spatialType === "geometry" || candidate.spatialType === "geography")
    && candidate.wkb instanceof Uint8Array
    && (candidate.srid === null || Number.isSafeInteger(candidate.srid));
}

export {
  createSpatialPreviewValue,
  isSpatialPreviewValue,
  looksLikeWkt,
  parseWkbDataView,
  parseWktGeometry,
} from "./spatial-preview.js";
export type { ParsedSpatialGeometry, SpatialPreviewValue } from "./spatial-preview.js";
export {
  createMvtPreviewValue,
  extractMercatorEnvelopeFromSql,
  extractMvtBytes,
  extractTileZxyFromSql,
  isMvtPreviewValue,
  mercatorEnvelopeToZxy,
  mvtCoordToMercator,
  parseMvtTile,
  projectMvtGeometry,
} from "./mvt.js";
export type { MvtDecodedFeature, MvtDecodedLayer, MvtDecodedTile, MvtPreviewValue } from "./mvt.js";

export interface ConnectionSummary {
  name: string;
  engine: DatabaseEngine;
  source: "environment" | "saved";
  host?: string;
  port?: number;
  database?: string;
  path?: string;
}
export { buildPgvectorQuery, pgvectorDimensions, type PgvectorSearchInput, type VectorMetric } from "./pgvector.js";
export { vectorPayloadPoint } from "./vector-payload.js";
