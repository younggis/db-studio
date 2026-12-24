export declare function formatMongoUriValidationError(error: unknown): string;
export declare function parseMongoUri(input: string): {
    protocol: string;
    hostList: string;
    database: string | undefined;
};
interface DiagnosticTarget {
    engine: string;
    host?: string;
    port?: number;
    database?: string;
    path?: string;
    timeoutMs?: number;
}
export declare function diagnoseDatabaseConnectionError(error: unknown, target: DiagnosticTarget): string;
export declare function diagnoseMongoConnectionError(error: unknown, uri: string, _timeoutMs?: number): string;
export {};
//# sourceMappingURL=connection-diagnostics.d.ts.map