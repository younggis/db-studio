/**
 * Query result formatters for copy/export operations
 *
 * Supports multiple output formats:
 * - Plain text (tab-delimited)
 * - CSV
 * - JSON
 * - SQL INSERT statements
 */
import { isMvtPreviewValue } from "./mvt.js";
import { isSpatialPreviewValue } from "./spatial-preview.js";
function isDeferredPreview(value) {
    return typeof value === "object" && value !== null
        && value.__dbStudioDeferred === true
        && typeof value.preview === "string";
}
/**
 * Format selection as plain text (tab-delimited)
 */
export function formatSelectionAsPlainText(selectedData, delimiter = '\t') {
    if (selectedData.length === 0)
        return '';
    return selectedData
        .map(row => row.map(cell => formatCellValue(cell)).join(delimiter))
        .join('\n');
}
/**
 * Format selection as CSV
 */
export function formatSelectionAsCsv(selectedData, includeHeader = false, columns) {
    if (selectedData.length === 0)
        return '';
    const lines = [];
    // Add header if requested
    if (includeHeader && columns) {
        lines.push(columns.map(escapeCsvValue).join(','));
    }
    // Add data rows
    for (const row of selectedData) {
        lines.push(row.map(cell => escapeCsvValue(formatCellValue(cell))).join(','));
    }
    return lines.join('\n');
}
/**
 * Format selection as JSON array
 */
export function formatSelectionAsJson(selectedData, columns, pretty = true) {
    if (selectedData.length === 0)
        return '[]';
    const objects = selectedData.map(row => {
        const obj = {};
        row.forEach((cell, idx) => {
            if (idx < columns.length) {
                obj[columns[idx]] = cell;
            }
        });
        return obj;
    });
    return JSON.stringify(objects, null, pretty ? 2 : 0);
}
/**
 * Format selection as SQL INSERT statements
 */
export function formatSelectionAsInsert(selectedData, columns, tableName, schemaName) {
    if (selectedData.length === 0)
        return '';
    const qualifiedTable = schemaName
        ? `"${schemaName}"."${tableName}"`
        : `"${tableName}"`;
    const columnList = columns.map(c => `"${c}"`).join(', ');
    const values = selectedData
        .map(row => `  (${row.map(formatSqlValue).join(', ')})`)
        .join(',\n');
    return `INSERT INTO ${qualifiedTable} (${columnList})\nVALUES\n${values};`;
}
/**
 * Format selection with column names (for copying with headers)
 */
export function formatSelectionWithHeaders(selectedData, columns, delimiter = '\t') {
    if (selectedData.length === 0)
        return '';
    const header = columns.join(delimiter);
    const data = formatSelectionAsPlainText(selectedData, delimiter);
    return `${header}\n${data}`;
}
function toUint8Array(value) {
    if (value instanceof Uint8Array)
        return value;
    if (typeof value === "object"
        && value !== null
        && value.type === "Buffer"
        && Array.isArray(value.data)) {
        return Uint8Array.from(value.data);
    }
    return null;
}
function bytesToHex(bytes) {
    let hex = "";
    for (let i = 0; i < bytes.byteLength; i += 1) {
        hex += bytes[i].toString(16).padStart(2, "0");
    }
    return hex;
}
/**
 * Format a single cell value as string
 */
function formatCellValue(value) {
    if (value === null || value === undefined) {
        return '';
    }
    if (isDeferredPreview(value)) {
        return value.preview;
    }
    if (isSpatialPreviewValue(value)) {
        return value.wktExcerpt;
    }
    if (isMvtPreviewValue(value)) {
        return value.summary;
    }
    const bytes = toUint8Array(value);
    if (bytes) {
        return `0x${bytesToHex(bytes)}`;
    }
    if (value instanceof Date) {
        return value.toISOString();
    }
    if (typeof value === 'object') {
        return JSON.stringify(value);
    }
    return String(value);
}
/**
 * Escape a value for CSV format
 */
function escapeCsvValue(value) {
    // If value contains comma, quote, or newline, wrap in quotes and escape quotes
    if (value.includes(',') || value.includes('"') || value.includes('\n') || value.includes('\r')) {
        return `"${value.replace(/"/g, '""')}"`;
    }
    return value;
}
/**
 * Format a value for SQL INSERT statement
 */
function formatSqlValue(value) {
    if (value === null || value === undefined) {
        return 'NULL';
    }
    if (isDeferredPreview(value)) {
        return value.preview;
    }
    if (isSpatialPreviewValue(value)) {
        return `'${value.wktExcerpt.replace(/'/g, "''")}'`;
    }
    if (isMvtPreviewValue(value)) {
        return `'${value.summary.replace(/'/g, "''")}'`;
    }
    if (typeof value === 'number') {
        return String(value);
    }
    if (typeof value === 'boolean') {
        return value ? 'TRUE' : 'FALSE';
    }
    const bytes = toUint8Array(value);
    if (bytes) {
        return `'\\x${bytesToHex(bytes)}'`;
    }
    if (value instanceof Date) {
        return `'${value.toISOString()}'`;
    }
    if (typeof value === 'object') {
        // JSON data
        return `'${JSON.stringify(value).replace(/'/g, "''")}'`;
    }
    // String: escape single quotes
    return `'${String(value).replace(/'/g, "''")}'`;
}
export function calculateSelectionStats(selectedData) {
    if (selectedData.length === 0) {
        return { cellCount: 0, rowCount: 0, colCount: 0, estimatedSize: 0 };
    }
    const rowCount = selectedData.length;
    const colCount = selectedData[0]?.length ?? 0;
    const cellCount = selectedData.reduce((sum, row) => sum + row.length, 0);
    // Estimate size (rough approximation)
    let estimatedSize = 0;
    for (const row of selectedData) {
        for (const cell of row) {
            if (cell === null || cell === undefined) {
                estimatedSize += 4; // "NULL"
            }
            else if (typeof cell === 'string') {
                estimatedSize += cell.length;
            }
            else if (typeof cell === 'number') {
                estimatedSize += 8;
            }
            else if (isSpatialPreviewValue(cell)) {
                estimatedSize += cell.wktExcerpt.length;
            }
            else {
                const bytes = toUint8Array(cell);
                if (bytes) {
                    estimatedSize += bytes.byteLength * 2;
                }
                else {
                    estimatedSize += JSON.stringify(cell).length;
                }
            }
        }
    }
    return { cellCount, rowCount, colCount, estimatedSize };
}
/**
 * Check if selection is too large for copy
 */
export function isSelectionTooLarge(stats, maxCells = 10_000, maxSize = 10_000_000 // 10 MB
) {
    return stats.cellCount > maxCells || stats.estimatedSize > maxSize;
}
//# sourceMappingURL=result-formatters.js.map