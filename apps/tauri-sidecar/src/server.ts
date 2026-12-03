// Node sidecar for the Tauri desktop shell.
//
// The Electron main process bundled every responsibility in one file: Core
// service orchestration, the encrypted connection store, native file dialogs
// and the window chrome. The Tauri shell splits those apart:
//
//   - Core orchestration stays here, on Node, reusing the same
//     `@db-studio/core` services the CLI uses.
//   - The encrypted store moves into the Rust shell, which owns the
//     platform secret storage.
//   - File dialogs move into Tauri plugins.
//
// The renderer talks to this sidecar through the Rust shell's `invoke_ipc`
// command, which forwards one IPC channel and its arguments. Keeping the
// channel names identical to the Electron preload means the renderer needs no
// change at all: `window.dbStudio` is reconstructed in the Tauri init script
// from the same channel list.
//
// Each handler is a unit that rust-anything can port to Rust later. The
// behavior is the contract, not the location: a handler moves to the Rust
// shell only after the recorded cases match.

import { createInterface } from "node:readline";
import { CoreService, MongoDocumentService } from "@db-studio/core";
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

/** A connection the shell has opened on the renderer's behalf. */
interface OpenedConnection {
  engine: DatabaseEngine;
  core: CoreService | MongoDocumentService;
}

const connections = new Map<string, OpenedConnection>();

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

function openConnection(settings: ConnectionSettings): OpenedConnection {
  const engine = settings.engine;
  if (engine === "mongodb") {
    return {
      engine,
      core: MongoDocumentService.fromConfig({
        uri: settings.uri ?? "",
        database: settings.database ?? "",
        connectTimeoutMS: 8_000,
      }),
    };
  }
  if (engine === "sqlite") {
    return {
      engine,
      core: CoreService.fromSqliteConfig({ path: settings.path ?? "" }),
    };
  }
  if (engine === "postgres") {
    return {
      engine,
      core: CoreService.fromPostgresConfig({
        host: settings.host ?? "127.0.0.1",
        port: settings.port ?? 5432,
        database: settings.database ?? "postgres",
        user: settings.user ?? "postgres",
        password: settings.password,
        // `tlsMode` supersedes the boolean `ssl`; a profile saved before the
        // TLS mode existed carries only `ssl`, and `ssl: true` meant
        // "encrypt, do not verify", which is the `require` mode.
        tlsMode: settings.tlsMode ?? (settings.ssl ? "require" : undefined),
        tlsCaCertificates: settings.tlsCaCertificates,
      }),
    };
  }
  if (engine === "mysql" || engine === "mariadb") {
    const config = {
      host: settings.host ?? "127.0.0.1",
      port: settings.port ?? 3306,
      user: settings.user ?? "",
      password: settings.password,
      database: settings.database,
      connectTimeout: 8_000,
      tlsMode: settings.tlsMode ?? (settings.ssl ? "require" : "disable"),
      tlsCaCertificates: settings.tlsCaCertificates,
    };
    return {
      engine,
      core: engine === "mariadb"
        ? CoreService.fromMariaDbConfig(config)
        : CoreService.fromMySqlConfig(config),
    };
  }
  if (engine === "sqlserver") {
    return {
      engine,
      core: CoreService.fromSqlServerConfig({
        server: settings.host ?? "127.0.0.1",
        port: settings.port ?? 1433,
        user: settings.user ?? "",
        password: settings.password ?? "",
        database: settings.database,
        encrypt: settings.encrypt ?? true,
        trustServerCertificate: settings.trustServerCertificate ?? true,
        connectionTimeout: 8_000,
        requestTimeout: 30_000,
      }),
    };
  }
  if (engine === "oracle") {
    return {
      engine,
      core: CoreService.fromOracleConfig({
        user: settings.user ?? "",
        password: settings.password ?? "",
        connectString: `//${settings.host ?? "127.0.0.1"}:${settings.port ?? 1521}/${settings.database ?? ""}`,
        connectTimeout: 8,
        callTimeout: 30_000,
        tlsMode: settings.tlsMode ?? (settings.ssl ? "require" : "disable"),
        tlsCaCertificates: settings.tlsCaCertificates,
      }),
    };
  }
  throw new Error(`不支持的数据库类型：${engine}`);
}

/**
 * Returns the service for a connection, opening it from its settings when
 * the shell has not done so yet.
 */
function serviceFor(connectionId: string): OpenedConnection {
  const opened = connections.get(connectionId);
  if (opened) return opened;
  throw new Error(`连接 ${connectionId} 未在服务进程中打开。`);
}

function coreFor(connectionId: string): CoreService {
  return serviceFor(connectionId).core as CoreService;
}

function mongoFor(connectionId: string): MongoDocumentService {
  return serviceFor(connectionId).core as MongoDocumentService;
}

function requireString(value: unknown, label: string): string {
  if (typeof value !== "string" || !value.trim()) throw new Error(`${label}无效。`);
  return value;
}

/**
 * Handles one IPC channel.
 *
 * Returns `undefined` when the channel is not implemented yet: the shell
 * reports that as "not handled" so the renderer can fall back rather than
 * hang on a promise that never settles.
 */
export async function handleIpc(request: IpcRequest): Promise<unknown | undefined> {
  const { channel, args } = request;
  const [first, second, third, fourth] = args;

  switch (channel) {
    // ---- lifecycle ---------------------------------------------------------
    case "sidecar:ping": {
      // The shell calls this once at startup. It proves the process is
      // alive and that its entry point actually loaded, which a spawned
      // process alone does not show.
      return { pong: true };
    }

    // ---- connections -------------------------------------------------------
    case "connections:open": {
      // The Rust shell owns the encrypted connection store; it decrypts a
      // profile and asks the sidecar to open it.
      const settings = first as ConnectionSettings | undefined;
      if (!settings || typeof settings !== "object") {
        throw new Error("连接配置无效。");
      }
      const id = requireString(settings.id, "连接标识");
      connections.set(id, openConnection({ ...settings, id }));
      return { id, engine: settings.engine };
    }
    case "connections:close": {
      const id = requireString(first, "连接标识");
      connections.delete(id);
      return { id };
    }

    // ---- database metadata -------------------------------------------------
    case "database:schemas": {
      const id = requireString(first, "连接标识");
      return coreFor(id).listSchemas();
    }
    case "database:tables": {
      const id = requireString(first, "连接标识");
      const schema = typeof second === "string" ? second : undefined;
      const options = third && typeof third === "object" ? (third as { limit?: number }) : undefined;
      return coreFor(id).listTables(schema, options);
    }
    case "database:columns": {
      const id = requireString(first, "连接标识");
      const table = requireString(second, "表名");
      const schema = typeof third === "string" ? third : undefined;
      return coreFor(id).getTableColumns(table, schema);
    }
    case "database:functions": {
      const id = requireString(first, "连接标识");
      const schema = typeof second === "string" ? second : undefined;
      return coreFor(id).listFunctions(schema);
    }
    case "database:foreign-keys": {
      const id = requireString(first, "连接标识");
      const table = requireString(second, "表名");
      const schema = typeof third === "string" ? third : undefined;
      return coreFor(id).getTableForeignKeys(table, schema);
    }
    case "database:table-indexes": {
      const id = requireString(first, "连接标识");
      const table = requireString(second, "表名");
      const schema = typeof third === "string" ? third : undefined;
      return coreFor(id).getTableIndexes(table, schema);
    }
    case "database:table-partitions": {
      const id = requireString(first, "连接标识");
      const table = requireString(second, "表名");
      const schema = typeof third === "string" ? third : undefined;
      return coreFor(id).listTablePartitions(table, schema);
    }
    case "database:query": {
      const id = requireString(first, "连接标识");
      const sql = requireString(second, "SQL");
      const parameters = Array.isArray(third) ? third : [];
      return coreFor(id).query(sql, parameters);
    }
    default:
      return undefined;
  }
}

/**
 * Reads newline-delimited IPC requests on stdin and writes one
 * newline-delimited response per request on stdout.
 *
 * The framing has to be newline based rather than a length prefix because
 * the Tauri sidecar channel is a pipe: a partial read has to be recoverable
 * without knowing the total length up front.
 */
export function serve(): void {
  // The shell closes the pipe when the window goes away. Writing to a closed
  // pipe raises EPIPE, which Node reports as an unhandled `error` event and
  // turns into a crash; there is nobody left to answer, so the sidecar just
  // stops.
  process.stdout.on("error", (error: NodeJS.ErrnoException) => {
    if (error.code === "EPIPE") process.exit(0);
    throw error;
  });

  const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
  input.on("line", (line) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    void (async () => {
      let response: IpcResponse;
      try {
        const request = JSON.parse(trimmed) as IpcRequest;
        const value = await handleIpc(request);
        // `undefined` means "channel not handled here"; the shell reports it
        // so the renderer can fall back instead of waiting forever.
        response = value === undefined
          ? { ok: false, error: `通道 ${request.channel} 尚未在服务进程中实现。` }
          : { ok: true, value };
      } catch (error) {
        response = {
          ok: false,
          error: error instanceof Error ? error.message : String(error),
        };
      }
      // An in-flight request can outlive the shell; a closed pipe is not an
      // error worth crashing over.
      if (process.stdout.writable) process.stdout.write(`${JSON.stringify(response)}\n`);
    })();
  });
}
