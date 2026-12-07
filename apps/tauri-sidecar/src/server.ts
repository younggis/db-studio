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
  error?: string;
}

function secureStorageUnavailable(): never {
  throw new Error("此平台的 Tauri 版本尚未接入系统安全存储。");
}

export async function serve(): Promise<void> {
  const directory = process.env.DBSTUDIO_TAURI_CONFIG_DIR
    || path.join(os.homedir(), ".config", "db-studio-tauri");

  const pendingDialogs = new Map<number, {
    resolve: (paths: string[]) => void;
    reject: (error: Error) => void;
  }>();
  const handlers = new Map<string, DesktopHandler>();
  let nextDialogId = 0;
  let closing = false;
  function send(message: unknown) {
    if (!closing && process.stdout.writable) process.stdout.write(JSON.stringify(message) + "\n");
  }

  function dialogRequest(kind: "open" | "save", options: DesktopDialogOptions): Promise<string[]> {
    return new Promise((resolve, reject) => {
      const id = ++nextDialogId;
      pendingDialogs.set(id, { resolve, reject });
      send({ hostRequest: id, kind, options });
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
    void services.sshTunnelManager.closeAll().catch(() => {});
  });
  process.stdout.on("error", (error: NodeJS.ErrnoException) => {
    if (error.code === "EPIPE") input.close();
    else throw error;
  });
}
