import { createSpatialPreviewValue } from "@db-studio/shared";
const MAX_ROWS = 1_000;
const MAX_CELL_BYTES = 64 * 1024;
const MAX_PREVIEW_BYTES = 2 * 1024 * 1024;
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
/** Keeps the desktop IPC response small without changing the SQL or its execution semantics. */
export class QueryPreview {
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
            const bytes = jsonSize(value, MAX_CELL_BYTES);
            const oversized = bytes > MAX_CELL_BYTES;
            if (oversized) {
                const spatialPreview = createSpatialPreviewValue(value, 256);
                const spatialBytes = spatialPreview ? jsonSize(spatialPreview, MAX_CELL_BYTES) : Infinity;
                if (spatialPreview && spatialBytes <= MAX_CELL_BYTES) {
                    cells.push([key, spatialPreview]);
                    rowBytes += jsonSize(key, Infinity) + 2 + spatialBytes;
                }
                else {
                    cells.push([key, OMITTED_VALUE]);
                    rowBytes += jsonSize(key, Infinity) + 2 + jsonSize(OMITTED_VALUE, Infinity);
                }
                omittedInRow.push(key);
            }
            else {
                cells.push([key, value]);
                rowBytes += jsonSize(key, Infinity) + 2 + bytes;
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
        this.rows.push(omittedInRow.length ? Object.fromEntries(cells) : row);
    }
    get omissions() {
        const { omittedRows, omittedCells, omittedFields } = this;
        return omittedRows || omittedCells ? {
            omittedRows, omittedCells, ...(omittedFields.length ? { omittedFields } : {}),
        } : undefined;
    }
}
//# sourceMappingURL=query-preview.js.map