import type { DatabaseEngine, TlsCaCertificate, TlsMode } from "@db-studio/shared";
export interface IpcRequest {
    channel: string;
    args: unknown[];
}
export interface IpcResponse {
    ok: boolean;
    value?: unknown;
    error?: string;
}
/**
 * The configuration the shell opens a connection with.
 *
 * The Rust shell owns the encrypted connection store and hands the sidecar
 * the plain settings for the connection the renderer asked to use.
 */
export interface ConnectionSettings {
    id: string;
    engine: DatabaseEngine;
    host?: string;
    port?: number;
    database?: string;
    user?: string;
    password?: string;
    uri?: string;
    path?: string;
    ssl?: boolean;
    tlsMode?: TlsMode;
    tlsCaCertificates?: TlsCaCertificate[];
    encrypt?: boolean;
    trustServerCertificate?: boolean;
}
/**
 * Handles one IPC channel.
 *
 * Returns `undefined` when the channel is not implemented yet: the shell
 * reports that as "not handled" so the renderer can fall back rather than
 * hang on a promise that never settles.
 */
export declare function handleIpc(request: IpcRequest): Promise<unknown | undefined>;
/**
 * Reads newline-delimited IPC requests on stdin and writes one
 * newline-delimited response per request on stdout.
 *
 * The framing has to be newline based rather than a length prefix because
 * the Tauri sidecar channel is a pipe: a partial read has to be recoverable
 * without knowing the total length up front.
 */
export declare function serve(): void;
//# sourceMappingURL=server.d.ts.map