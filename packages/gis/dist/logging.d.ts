/** Removes credentials from arbitrary log/diagnostic text. */
export declare function sanitizeGdalLogText(value: string): string;
/** Sanitizes an ogr2ogr argument vector for logs or UI export. */
export declare function sanitizeGdalArgs(args: readonly string[]): string[];
/** Quotes a sanitized argument vector into a copyable CLI command. */
export declare function formatGdalCommand(executable: string, args: readonly string[]): string;
export declare function sanitizeSecretKey(key: string): string;
export type GdalLogLevel = "debug" | "info" | "warn" | "error";
export interface GdalStructuredLog {
    timestamp: string;
    level: GdalLogLevel;
    source: "gdal";
    event: "ogr2ogr:start" | "ogr2ogr:stderr" | "ogr2ogr:done" | "capabilities" | `${string}:start` | `${string}:done` | `${string}:failed`;
    text: string;
    args?: string[];
    durationMs?: number;
}
//# sourceMappingURL=logging.d.ts.map