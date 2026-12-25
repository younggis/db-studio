/**
 * Frontend IPC bridge for Tauri native `remote-core` SSH / SFTP / FTP commands.
 * Matches the convention in `dm8-bridge.ts` by calling `__TAURI_INTERNALS__.invoke`
 * directly without requiring the Node sidecar.
 */

export type RemoteProtocol =
  | "ssh"
  | "sftp"
  | "ftp"
  | "ftps_explicit"
  | "ftps_implicit";

export type RemoteAuthMode = "password" | "private_key" | "anonymous";

export type EnvironmentTag = "prod" | "staging" | "test" | "dev" | "local";

export interface RemoteHostProfile {
  id: string;
  name: string;
  group?: string;
  protocol: RemoteProtocol;
  host: string;
  port: number;
  username: string;
  authMode: RemoteAuthMode;
  password?: string;
  privateKeyPath?: string;
  privateKeyPem?: string;
  passphrase?: string;
  initialRemoteDir?: string;
  ftpPassive: boolean;
  ftpEncoding?: string;
  keepaliveSecs: number;
  environment?: EnvironmentTag;
  knownHostFingerprint?: string;
  linkedDbConnectionId?: string;
  createdAt: string;
  updatedAt: string;
}

export interface RemoteSnippet {
  id: string;
  name: string;
  command: string;
  group?: string;
  appendNewline: boolean;
}

export interface RemoteErrorPayload {
  code: string;
  message: string;
  host?: string;
  port?: number;
  keyType?: string;
  expectedFingerprint?: string;
  actualFingerprint?: string;
}

export interface SshOutputChunk {
  sessionId: string;
  data: number[];
  isStderr: boolean;
  closed: boolean;
  exitCode?: number;
}

export interface SshTestResult {
  ok: boolean;
  latencyMs: number;
  hostFingerprint?: string;
  message: string;
}

export interface RemoteEntry {
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  modifiedAt?: number;
  permissions?: number;
}

export interface TransferProgress {
  transferId: string;
  direction: "upload" | "download";
  localPath: string;
  remotePath: string;
  bytesDone: number;
  bytesTotal: number;
  speedBps: number;
  status: "running" | "done" | "cancelled" | "error";
  error?: string;
}

export interface OpenSshResponse {
  sessionId: string;
  hostFingerprint: string;
}

export interface OpenFsResponse {
  fsSessionId: string;
  initialDir: string;
  hostFingerprint?: string;
}

type TauriInternals = {
  invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  transformCallback?: (cb: (msg: unknown) => void, once?: boolean) => number;
  unregisterCallback?: (id: number) => void;
};

function getInternals(): TauriInternals | null {
  const w = window as unknown as {
    __TAURI_INTERNALS__?: TauriInternals;
    __TAURI__?: { core?: { invoke?: TauriInternals["invoke"] } };
  };
  if (w.__TAURI_INTERNALS__?.invoke) return w.__TAURI_INTERNALS__;
  if (w.__TAURI__?.core?.invoke) return { invoke: w.__TAURI__.core.invoke };
  return null;
}

export function isTauriRemoteAvailable(): boolean {
  return getInternals()?.invoke !== undefined;
}

async function invokeRemote<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const internals = getInternals();
  if (!internals?.invoke) {
    throw new Error("远程 SSH / FTP 功能需要通过 Tauri 桌面宿主运行。");
  }
  return internals.invoke<T>(cmd, args);
}

/**
 * Minimal Tauri v2 IPC Channel implementation using `__TAURI_INTERNALS__.transformCallback`.
 */
export class RemoteChannel<T> {
  readonly id: number;
  private readonly internals: TauriInternals | null;
  private closed = false;

  constructor(onMessage: (message: T) => void) {
    this.internals = getInternals();
    if (this.internals?.transformCallback) {
      this.id = this.internals.transformCallback((raw: unknown) => {
        if (!this.closed) {
          onMessage(raw as T);
        }
      });
    } else {
      this.id = -1;
    }
  }

  toJSON(): string {
    return `__CHANNEL__:${this.id}`;
  }

  close(): void {
    this.closed = true;
    if (this.id >= 0) {
      this.internals?.unregisterCallback?.(this.id);
    }
  }
}

export function parseRemoteError(err: unknown): RemoteErrorPayload {
  const raw = err instanceof Error ? err.message : String(err);
  try {
    const parsed = JSON.parse(raw) as Partial<RemoteErrorPayload>;
    if (parsed && typeof parsed.code === "string" && typeof parsed.message === "string") {
      return parsed as RemoteErrorPayload;
    }
  } catch {
    // plain string error
  }
  return { code: "PROTOCOL_ERROR", message: raw };
}

export function defaultPortForProtocol(protocol: RemoteProtocol): number {
  switch (protocol) {
    case "ssh":
    case "sftp":
      return 22;
    case "ftp":
    case "ftps_explicit":
      return 21;
    case "ftps_implicit":
      return 990;
  }
}

export function protocolLabel(protocol: RemoteProtocol): string {
  switch (protocol) {
    case "ssh":
      return "SSH";
    case "sftp":
      return "SFTP";
    case "ftp":
      return "FTP";
    case "ftps_explicit":
      return "FTPS (Explicit)";
    case "ftps_implicit":
      return "FTPS (Implicit)";
  }
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let i = 0;
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024;
    i++;
  }
  return `${value.toFixed(value >= 100 ? 0 : 1)} ${units[i]}`;
}

export function formatPermissions(mode?: number): string {
  if (mode === undefined || mode === null) return "---------";
  const bits = mode & 0o777;
  let out = "";
  for (const shift of [6, 3, 0]) {
    const t = (bits >> shift) & 0o7;
    out += t & 4 ? "r" : "-";
    out += t & 2 ? "w" : "-";
    out += t & 1 ? "x" : "-";
  }
  return out;
}

export function joinRemotePath(dir: string, name: string): string {
  if (name.startsWith("/")) return name;
  const clean = dir.replace(/\/+$/, "") || "/";
  return clean === "/" ? `/${name}` : `${clean}/${name}`;
}

export function parentRemotePath(path: string): string {
  const clean = path.replace(/\/+$/, "");
  if (!clean || clean === "/") return "/";
  const idx = clean.lastIndexOf("/");
  return idx <= 0 ? "/" : clean.slice(0, idx);
}

export const remoteApi = {
  listHosts: () => invokeRemote<RemoteHostProfile[]>("remote_hosts_list"),
  saveHost: (profile: RemoteHostProfile) =>
    invokeRemote<RemoteHostProfile>("remote_hosts_save", { profile }),
  deleteHost: (id: string) =>
    invokeRemote<boolean>("remote_hosts_delete", { id }),
  trustFingerprint: (id: string, fingerprint: string) =>
    invokeRemote<void>("remote_hosts_trust_fingerprint", { id, fingerprint }),

  listSnippets: () => invokeRemote<RemoteSnippet[]>("remote_snippets_list"),
  saveSnippet: (snippet: RemoteSnippet) =>
    invokeRemote<RemoteSnippet>("remote_snippets_save", { snippet }),
  deleteSnippet: (id: string) =>
    invokeRemote<boolean>("remote_snippets_delete", { id }),

  testHost: (profile: RemoteHostProfile, acceptFingerprint?: string) =>
    invokeRemote<SshTestResult>("remote_host_test", { profile, acceptFingerprint }),

  sshOpen: (
    profileId: string,
    cols: number,
    rows: number,
    onOutput: RemoteChannel<SshOutputChunk>,
    acceptFingerprint?: string,
  ) =>
    invokeRemote<OpenSshResponse>("remote_ssh_open", {
      profileId,
      cols,
      rows,
      acceptFingerprint,
      onOutput,
    }),
  sshWrite: (sessionId: string, data: number[]) =>
    invokeRemote<void>("remote_ssh_write", { sessionId, data }),
  sshResize: (sessionId: string, cols: number, rows: number) =>
    invokeRemote<void>("remote_ssh_resize", { sessionId, cols, rows }),
  sshClose: (sessionId: string) =>
    invokeRemote<void>("remote_ssh_close", { sessionId }),

  fsOpen: (params: {
    profileId?: string;
    fromSshSessionId?: string;
    acceptFingerprint?: string;
  }) => invokeRemote<OpenFsResponse>("remote_fs_open", params),
  fsClose: (fsSessionId: string) =>
    invokeRemote<void>("remote_fs_close", { fsSessionId }),
  fsList: (fsSessionId: string, path: string) =>
    invokeRemote<RemoteEntry[]>("remote_fs_list", { fsSessionId, path }),
  fsMkdir: (fsSessionId: string, path: string) =>
    invokeRemote<void>("remote_fs_mkdir", { fsSessionId, path }),
  fsRename: (fsSessionId: string, from: string, to: string) =>
    invokeRemote<void>("remote_fs_rename", { fsSessionId, from, to }),
  fsRemove: (fsSessionId: string, path: string, isDir: boolean) =>
    invokeRemote<void>("remote_fs_remove", { fsSessionId, path, isDir }),
  fsChmod: (fsSessionId: string, path: string, mode: number) =>
    invokeRemote<void>("remote_fs_chmod", { fsSessionId, path, mode }),
  fsReadText: (fsSessionId: string, path: string) =>
    invokeRemote<string>("remote_fs_read_text", { fsSessionId, path }),
  fsWriteText: (fsSessionId: string, path: string, content: string) =>
    invokeRemote<void>("remote_fs_write_text", { fsSessionId, path, content }),
  fsUpload: (
    fsSessionId: string,
    localPath: string,
    remotePath: string,
    onProgress: RemoteChannel<TransferProgress>,
  ) =>
    invokeRemote<string>("remote_fs_upload", {
      fsSessionId,
      localPath,
      remotePath,
      onProgress,
    }),
  fsUploadDir: (
    fsSessionId: string,
    localDir: string,
    remoteDir: string,
    onProgress: RemoteChannel<TransferProgress>,
  ) =>
    invokeRemote<string>("remote_fs_upload_dir", {
      fsSessionId,
      localDir,
      remoteDir,
      onProgress,
    }),
  fsDownload: (
    fsSessionId: string,
    remotePath: string,
    localPath: string,
    onProgress: RemoteChannel<TransferProgress>,
  ) =>
    invokeRemote<string>("remote_fs_download", {
      fsSessionId,
      remotePath,
      localPath,
      onProgress,
    }),
  fsCancelTransfer: (transferId: string) =>
    invokeRemote<boolean>("remote_fs_cancel_transfer", { transferId }),
};
