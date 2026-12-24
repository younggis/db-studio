export type TcpProbeStatus = "reachable" | "refused" | "host_unreachable" | "timeout" | "dns_error" | "error";
export interface TcpProbeResult {
    host: string;
    port: number;
    status: TcpProbeStatus;
    latencyMs: number;
    code?: string;
    message?: string;
}
export interface DiagnosticTarget {
    engine: string;
    uri?: string;
    host?: string;
    port?: number;
    database?: string;
    path?: string;
    timeoutMs?: number;
}
export declare function probeTcpHost(host: string, port: number, timeoutMs?: number): Promise<TcpProbeResult>;
export declare function formatMongoUriValidationError(error: unknown): string;
export declare function diagnoseMongoConnectionError(error: unknown, uri: string, timeoutMs?: number, probeFn?: (host: string, port: number, timeoutMs?: number) => Promise<TcpProbeResult>): Promise<string>;
export declare function diagnoseDatabaseConnectionError(error: unknown, target: DiagnosticTarget, probeFn?: (host: string, port: number, timeoutMs?: number) => Promise<TcpProbeResult>): Promise<string>;
//# sourceMappingURL=connection-diagnostics.d.ts.map