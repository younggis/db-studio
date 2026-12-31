import { databaseEngines } from "./database-engines.js";
export { schemaTableKey } from "./schema-table-key.js";
export { databaseEngines };
export { getEngineCapabilities, getEngineDefaultPort, getEngineDisplayName, } from "./engine-capabilities.js";
export { getCommercialCapabilities, } from "./commercial-capabilities.js";
export { BUILTIN_SNIPPETS, getSnippetsForEngine } from "./snippets.js";
export { REPLACEMENT_MOJIBAKE_MARKER, countUtf8FffdBytes, diagnoseTextEncoding, recoveryGradeLabelZh, } from "./encoding-diag.js";
export { cronMatchesLocal, describeSchedule, isCronTaskDue } from "./cron.js";
export { exportMarkdown, exportNdjson, exportSqlInserts } from "./result-export.js";
export { buildGrantRevokeSql } from "./rbac.js";
export { parseMysqlExplainJson, parsePostgresExplainJson, } from "./explain-parser.js";
export { oracleSdo2dWkbToDimensionalWkb } from "./oracle-gis-wkb.js";
export { decodeGeoPackageGeometry, encodeGeoPackageGeometry, importColumnTypeFromSqliteDeclaration } from "./geopackage.js";
export { decodeSpatiaLiteGeometry, encodeSpatiaLiteGeometry, isSpatiaLiteGeometryBlob } from "./spatialite.js";
export { parseWkbToGeojson, batchParseWkb, getWkbGeometryType } from "./wkb-geojson.js";
export { createChartAccumulator, prepareChartData } from "./chart-data.js";
export const tlsModes = ["disable", "require", "verify-ca", "verify-full"];
export function isDeferredCellValue(value) {
    return typeof value === "object" && value !== null
        && value.__dbStudioDeferred === true
        && typeof value.preview === "string";
}
export function isQueryStreamCell(value) {
    if (!value || typeof value !== "object")
        return false;
    const cell = value;
    return cell.__dbStudioQueryStreamCell === true
        && (cell.encoding === "utf8" || cell.encoding === "buffer")
        && typeof cell.stream?.[Symbol.asyncIterator] === "function"
        && typeof cell.destroy === "function";
}
export { buildTimeRangeSql } from "./time-range.js";
export { TABLE_IMPORT_ENCODING_OPTIONS, TABLE_IMPORT_DELIMITER_OPTIONS, normalizeTableImportEncoding, } from "./table-import.js";
export { GRAPH_RUST_NODE_LIMIT, GRAPH_WEB_NODE_LIMIT, graphSpatialEdges, normalizeGraphResult, } from "./graph.js";
export { parseTabularData, queryResultToCsv } from "./format.js";
export { formatSelectionAsPlainText, formatSelectionAsCsv, formatSelectionAsJson, formatSelectionAsInsert, formatSelectionWithHeaders, calculateSelectionStats, isSelectionTooLarge, } from "./result-formatters.js";
export { parseExcelWorkbook, queryResultToXlsx } from "./spreadsheet.js";
export { appendQueryHistory, clearQueryHistory, createEmptyQueryHistorySnapshot, normalizeQueryHistorySnapshot, parseQueryExecutionRecord, parseQueryFavorite, removeQueryFavorite, upsertQueryFavorite, normalizeQueryHistoryRetention, setQueryHistoryRetention, MAX_QUERY_HISTORY_ENTRIES, MAX_QUERY_FAVORITES, MAX_QUERY_SQL_LENGTH, MIN_QUERY_HISTORY_ENTRIES, MAX_QUERY_HISTORY_ENTRIES_LIMIT, MAX_QUERY_HISTORY_RETENTION_DAYS, DEFAULT_QUERY_HISTORY_RETENTION, } from "./query-history.js";
export function isSpatialTransferValue(value) {
    if (typeof value !== "object" || value === null)
        return false;
    const candidate = value;
    return candidate.kind === "db-studio-spatial-wkb"
        && (candidate.spatialType === "geometry" || candidate.spatialType === "geography")
        && candidate.wkb instanceof Uint8Array
        && (candidate.srid === null || Number.isSafeInteger(candidate.srid));
}
export { createSpatialPreviewValue, isSpatialPreviewValue, looksLikeWkt, parseWkbDataView, parseWktGeometry, } from "./spatial-preview.js";
export { createMvtPreviewValue, extractMercatorEnvelopeFromSql, extractMvtBytes, extractTileZxyFromSql, isMvtPreviewValue, mercatorEnvelopeToZxy, mvtCoordToMercator, parseMvtTile, projectMvtGeometry, } from "./mvt.js";
export { buildPgvectorQuery, pgvectorDimensions } from "./pgvector.js";
export { vectorPayloadPoint } from "./vector-payload.js";
//# sourceMappingURL=index.js.map