/**
 * Lightweight frontend bridge to Tauri's native Rust DM8 (`dmdpi.dll`) commands.
 * Bypasses the Node.js sidecar so the Web/Tauri edition shares `crates/db-core/src/dm8.rs`
 * directly with the native Rust edition.
 */

export interface Dm8ProfileInput {
  id?: string;
  name?: string;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  password?: string;
  serviceName?: string;
}

export interface Dm8TestResult {
  database: string;
  serverVersion: string;
}

function getTauriInvoke(): (<T>(cmd: string, args?: Record<string, unknown>) => Promise<T>) | null {
  const w = window as unknown as {
    __TAURI_INTERNALS__?: { invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> };
    __TAURI__?: { core?: { invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> } };
  };
  return w.__TAURI_INTERNALS__?.invoke ?? w.__TAURI__?.core?.invoke ?? null;
}

export function isTauriDm8Available(): boolean {
  return getTauriInvoke() !== null;
}

export async function dm8TestConnection(profile: Dm8ProfileInput): Promise<Dm8TestResult> {
  const invoke = getTauriInvoke();
  if (!invoke) {
    throw new Error("达梦 DM8 需要通过 Tauri 桌面宿主直连 dmdpi.dll。");
  }
  return invoke<Dm8TestResult>("dm8_test_connection", { profile });
}

export async function dm8ListSchemas(profile: Dm8ProfileInput): Promise<string[]> {
  const invoke = getTauriInvoke();
  if (!invoke) throw new Error("当前环境不支持达梦 DM8 原生桥接。");
  return invoke<string[]>("dm8_list_schemas", { profile });
}

export async function dm8Query(profile: Dm8ProfileInput, sql: string): Promise<unknown> {
  const invoke = getTauriInvoke();
  if (!invoke) throw new Error("当前环境不支持达梦 DM8 原生桥接。");
  return invoke("dm8_query", { profile, sql });
}
