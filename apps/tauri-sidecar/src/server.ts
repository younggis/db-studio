import "./polyfills.js";
import { EventEmitter } from "node:events";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { assertIpcArgs, ipcArgSchemas, type IpcChannel } from "@db-studio/shared/ipc-contracts";
import { configureGdalRuntime, createDesktopServices,
  type DesktopDialogOptions, type DesktopHandler } from "./host/desktop-services.js";

interface Request {
  id?: number;
  channel: string;
  args: unknown[];
}

interface HostReply {
  hostReply: number;
  paths?: string[];
  data?: string;
  error?: string;
}

function secureStorageUnavailable(): never {
  throw new Error("此平台的 Tauri 版本尚未接入系统安全存储。");
}

export async function serve(): Promise<void> {
  // Redirect all console output to stderr so stdout remains a strict JSON-lines IPC pipe.
  const writeStderr = (...args: unknown[]) => {
    try {
      const text = args.map((item) => (typeof item === "string" ? item : (() => {
        try { return JSON.stringify(item); } catch { return String(item); }
      })())).join(" ");
      process.stderr.write(`[sidecar] ${text}\n`);
    } catch { /* ignore */ }
  };
  console.log = writeStderr;
  console.info = writeStderr;
  console.debug = writeStderr;
  console.warn = writeStderr;

  // Keep the sidecar alive on transient driver/network async errors instead of exiting permanently.
  process.on("uncaughtException", (error: Error) => {
    writeStderr("uncaughtException:", error?.stack ?? error?.message ?? String(error));
  });
  process.on("unhandledRejection", (reason: unknown) => {
    writeStderr("unhandledRejection:", reason instanceof Error ? (reason.stack ?? reason.message) : String(reason));
  });

  const directory = process.env.DBSTUDIO_TAURI_CONFIG_DIR
    || path.join(os.homedir(), ".config", "db-studio-tauri");

  const pendingDialogs = new Map<number, {
    resolve: (paths: string[]) => void;
    reject: (error: Error) => void;
  }>();
  const pendingDpapi = new Map<number, {
    resolve: (data: Buffer) => void;
    reject: (error: Error) => void;
  }>();
  const pendingDm8 = new Map<number, {
    resolve: (value: unknown) => void;
    reject: (error: Error) => void;
  }>();
  const handlers = new Map<string, DesktopHandler>();
  let nextDialogId = 0;
  let closing = false;
  function send(message: unknown) {
    if (closing || !process.stdout.writable) return;
    try {
      process.stdout.write(JSON.stringify(message) + "\n");
    } catch (error) {
      const id = (message && typeof message === "object" && "id" in message)
        ? (message as { id?: number }).id
        : undefined;
      const reason = error instanceof RangeError
        ? "查询结果体积过大，超出单次传输上限，请增加 LIMIT 条件或使用「执行并导出」。"
        : (error instanceof Error ? error.message : String(error));
      writeStderr("send failed:", reason);
      if (id !== undefined) {
        try {
          process.stdout.write(JSON.stringify({ id, ok: false, error: reason }) + "\n");
        } catch { /* ignore */ }
      }
    }
  }

  function dialogRequest(kind: "open" | "save", options: DesktopDialogOptions): Promise<string[]> {
    return new Promise((resolve, reject) => {
      const id = ++nextDialogId;
      pendingDialogs.set(id, { resolve, reject });
      send({ hostRequest: id, kind, options });
    });
  }

  function dpapiRequest(operation: "protect" | "unprotect", value: Buffer): Promise<Buffer> {
    return new Promise((resolve, reject) => {
      const id = ++nextDialogId;
      pendingDpapi.set(id, { resolve, reject });
      send({
        hostRequest: id,
        kind: operation === "protect" ? "dpapi-protect" : "dpapi-unprotect",
        data: value.toString("base64"),
      });
    });
  }

  function dm8Request(payload: Record<string, unknown>): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const id = ++nextDialogId;
      pendingDm8.set(id, { resolve, reject });
      send({
        hostRequest: id,
        kind: "dm8",
        data: JSON.stringify(payload),
      });
    });
  }

  const sender = Object.assign(new EventEmitter(), {
    id: 1,
    isDestroyed: () => closing,
    send: (channel: string, payload: unknown) => send({ event: channel, payload }),
  });
  sender.setMaxListeners(0);

  const gdalRoot = process.env.DBSTUDIO_TAURI_GDAL_ROOT;
  if (gdalRoot) configureGdalRuntime(gdalRoot);
  const services = createDesktopServices({
    dataDirectory: directory,
    legacyConnectionsPath: process.env.DBSTUDIO_TAURI_LEGACY_CONNECTIONS,
    ipcMain: {
      handle: (channel, handler) => handlers.set(channel, handler),
      on: (channel, handler) => handlers.set(channel, handler),
    },
    dialog: {
      async showOpenDialog(options) {
        const filePaths = await dialogRequest("open", options);
        return { canceled: filePaths.length === 0, filePaths };
      },
      async showSaveDialog(options) {
        const [filePath] = await dialogRequest("save", options);
        return { canceled: !filePath, filePath };
      },
    },
    safeStorage: {
      isAsyncEncryptionAvailable: async () => false,
      encryptStringAsync: async () => secureStorageUnavailable(),
      decryptStringAsync: async () => secureStorageUnavailable(),
    },
    windowsDpapi: process.platform === "win32" ? dpapiRequest : undefined,
    dm8Request,
    emitEvent: (channel, payload) => send({ event: channel, payload }),
  });
  services.registerHandlers();
  await services.initialize();

  const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
  input.on("line", (line) => {
    if (!line.trim()) return;
    void (async () => {
      let id: number | undefined;
      try {
        const request = JSON.parse(line) as Request | HostReply;
        if ("hostReply" in request) {
          const pending = pendingDialogs.get(request.hostReply);
          if (pending) {
            pendingDialogs.delete(request.hostReply);
            if (request.error) pending.reject(new Error(request.error));
            else pending.resolve(request.paths ?? []);
            return;
          }
          const dpapi = pendingDpapi.get(request.hostReply);
          if (dpapi) {
            pendingDpapi.delete(request.hostReply);
            if (request.error) dpapi.reject(new Error(request.error));
            else if (typeof request.data === "string") dpapi.resolve(Buffer.from(request.data, "base64"));
            else dpapi.reject(new Error("Native DPAPI returned empty data."));
            return;
          }
          const dm8 = pendingDm8.get(request.hostReply);
          if (dm8) {
            pendingDm8.delete(request.hostReply);
            if (request.error) dm8.reject(new Error(request.error));
            else if (typeof request.data === "string") {
              try { dm8.resolve(JSON.parse(request.data)); }
              catch (error) { dm8.reject(error instanceof Error ? error : new Error(String(error))); }
            } else dm8.reject(new Error("Native DM8 bridge returned empty data."));
          }
          return;
        }

        id = request.id;
        if (request.channel === "sidecar:ping") {
          send({ id, ok: true, value: { pong: true } });
          return;
        }
        if (request.channel === "sidecar:channels") {
          send({ id, ok: true, value: [...handlers.keys()].sort() });
          return;
        }
        const handler = handlers.get(request.channel);
        if (!handler) throw new Error(`通道 ${request.channel} 尚未在服务进程中实现。`);
        // JSON turns omitted positional arguments into null. Nested nulls are
        // preserved, including SQL parameters and GIS attribute values.
        const args = request.args.map((arg) => arg ?? undefined);
        if (Object.hasOwn(ipcArgSchemas, request.channel)) assertIpcArgs(request.channel as IpcChannel, args);
        const value = await handler({ sender }, ...args);
        send({ id, ok: true, value: value ?? null });
      } catch (error) {
        send({ id, ok: false, error: error instanceof Error ? error.message : String(error) });
      }
    })();
  });
  input.on("close", () => {
    closing = true;
    sender.emit("destroyed");
    services.cancelOperations();
    for (const pending of pendingDialogs.values()) pending.reject(new Error("窗口已关闭。"));
    pendingDialogs.clear();
    for (const pending of pendingDm8.values()) pending.reject(new Error("窗口已关闭。"));
    pendingDm8.clear();
    void services.sshTunnelManager.closeAll().catch(() => {});
  });
  process.stdout.on("error", (error: NodeJS.ErrnoException) => {
    if (error.code === "EPIPE") input.close();
    else throw error;
  });
}
