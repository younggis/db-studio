import { gunzipSync } from "node:zlib";
import { createMvtPreviewValue, createSpatialPreviewValue } from "@db-studio/shared";
const MAX_ROWS = 1_000;
const MAX_CELL_BYTES = 64 * 1024;
const MAX_SPATIAL_CELL_BYTES = 4 * 1024 * 1024;
const MAX_PREVIEW_BYTES = 16 * 1024 * 1024;
const OMITTED_VALUE = "〔大字段已省略〕";
export const OMIT_QUERY_VALUE = Symbol("omitQueryValue");
/** Stops sizing before traversing a large structured value or expanding a Buffer to JSON. */
function jsonSize(value, budget, depth = 0) {
    if (budget <= 0 || depth > 16)
        return Infinity;
    if (typeof value === "string") {
        // Six bytes per UTF-16 code unit also covers JSON escapes and lone surrogates.
        return 2 + value.length * 6;
    }
    if (value === OMIT_QUERY_VALUE)
        return Infinity;
    if (value instanceof Uint8Array) {
        // Node Buffer has an array representation. SQLite's Uint8Array represents
        // the same bytes as an object with an indexed property per element.
        return 32 + value.byteLength * (Buffer.isBuffer(value) ? 4 : 16);
    }
    if (value instanceof Date)
        return 26;
    if (value === null || typeof value !== "object")
        return 32;
    let size = 2;
    if (Array.isArray(value)) {
        for (const item of value) {
            size += 1 + jsonSize(item, budget - size, depth + 1);
            if (size > budget)
                break;
        }
        return size;
    }
    for (const key of Object.keys(value)) {
        size += 2 + jsonSize(key, budget - size, depth + 1);
        size += jsonSize(value[key], budget - size, depth + 1);
        if (size > budget)
            break;
    }
    return size;
}
function tryCreateMvtPreview(value) {
    if (!(value instanceof Uint8Array) || value.byteLength < 4 || value.byteLength > MAX_SPATIAL_CELL_BYTES) {
        return undefined;
    }
    let bytes = value;
    if (bytes[0] === 0x1f && bytes[1] === 0x8b) {
        try {
            const unzipped = gunzipSync(bytes, { maxOutputLength: MAX_SPATIAL_CELL_BYTES });
            bytes = new Uint8Array(unzipped.buffer, unzipped.byteOffset, unzipped.byteLength);
        }
        catch {
            return undefined;
        }
    }
    return createMvtPreviewValue(bytes);
}
/** Keeps the desktop IPC response small without changing the SQL or its execution semantics. */
export class QueryPreview {
    deferLargeCells;
    constructor(deferLargeCells = false) {
        this.deferLargeCells = deferLargeCells;
    }
    rows = [];
    omittedCells = 0;
    omittedFields = [];
    omittedRows = 0;
    totalBytes = 0;
    get acceptingRows() {
        return this.omittedRows === 0 && this.rows.length < MAX_ROWS;
    }
    add(row) {
        if (!this.acceptingRows) {
            this.omittedRows++;
            return;
        }
        const cells = [];
        const omittedInRow = [];
        let rowBytes = 3;
        for (const [key, value] of Object.entries(row)) {
            const limit = this.deferLargeCells && (typeof value === "string" || value instanceof Uint8Array)
                ? MAX_SPATIAL_CELL_BYTES : MAX_CELL_BYTES;
            const bytes = jsonSize(value, limit);
            const oversized = bytes > limit;
            if (oversized) {
                const spatialPreview = createSpatialPreviewValue(value, Number.MAX_SAFE_INTEGER);
                const spatialBytes = spatialPreview ? jsonSize(spatialPreview, MAX_SPATIAL_CELL_BYTES) : Infinity;
                if (spatialPreview && spatialBytes <= MAX_SPATIAL_CELL_BYTES) {
                    cells.push([key, spatialPreview]);
                    rowBytes += jsonSize(key, Infinity) + 2 + spatialBytes;
                }
                else {
                    const mvtPreview = tryCreateMvtPreview(value);
                    const mvtBytes = mvtPreview ? jsonSize(mvtPreview, MAX_SPATIAL_CELL_BYTES) : Infinity;
                    if (mvtPreview && mvtBytes <= MAX_SPATIAL_CELL_BYTES) {
                        cells.push([key, mvtPreview]);
                        rowBytes += jsonSize(key, Infinity) + 2 + mvtBytes;
                    }
                    else {
                        cells.push([key, OMITTED_VALUE]);
                        rowBytes += jsonSize(key, Infinity) + 2 + jsonSize(OMITTED_VALUE, Infinity);
                    }
                }
                omittedInRow.push(key);
            }
            else {
                const mvtPreview = tryCreateMvtPreview(value);
                if (mvtPreview) {
                    cells.push([key, mvtPreview]);
                    rowBytes += jsonSize(key, Infinity) + 2 + jsonSize(mvtPreview, MAX_SPATIAL_CELL_BYTES);
                }
                else {
                    cells.push([key, value]);
                    rowBytes += jsonSize(key, Infinity) + 2 + bytes;
                }
            }
        }
        if (this.totalBytes + rowBytes > MAX_PREVIEW_BYTES) {
            this.omittedRows++;
            return;
        }
        this.totalBytes += rowBytes;
        this.omittedCells += omittedInRow.length;
        if (omittedInRow.length)
            this.omittedFields.push([this.rows.length, omittedInRow]);
        const modifiedRow = omittedInRow.length > 0 || cells.some(([k, v]) => row[k] !== v);
        this.rows.push(modifiedRow ? Object.fromEntries(cells) : row);
    }
    get omissions() {
        const { omittedRows, omittedCells, omittedFields } = this;
        return omittedRows || omittedCells ? {
            omittedRows, omittedCells, ...(omittedFields.length ? { omittedFields } : {}),
        } : undefined;
    }
}
//# sourceMappingURL=query-preview.js.map