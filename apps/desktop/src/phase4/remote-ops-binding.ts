// D2: Remote Ops Binding
// - Binds a DB connection (scoped by projectId!) to SSH host, remote directory, and netdiag host:port
// - Carries connection-failure context directly into NetDiag or SSH terminal
// - Displays target confirmation summary before opening terminal
// - Project switching NEVER reuses another project's host or credentials

import { sanitizeErrorForCopy } from "../phase1/high-freq-actions";

export interface RemoteOpsBinding {
  projectId: string;
  connectionId: string;
  sshHostId?: string;
  sshLabel?: string;
  remoteDirectory?: string;
  diagHost: string;
  diagPort: number;
  updatedAt: number;
}

export interface FailureDiagContext {
  projectId: string;
  connectionId: string;
  host: string;
  port: number;
  sshHostId?: string;
  sshLabel?: string;
  remoteDirectory?: string;
  sanitizedError: string;
  terminalConfirmationText: string;
}

const BINDING_STORAGE_KEY = "db-studio:remote-ops-bindings:v1";

function bindingKey(projectId: string, connectionId: string): string {
  return `${projectId}::${connectionId}`;
}

export function loadRemoteOpsBindings(): Record<string, RemoteOpsBinding> {
  try {
    const raw = localStorage.getItem(BINDING_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

export function saveRemoteOpsBinding(binding: Omit<RemoteOpsBinding, "updatedAt">): RemoteOpsBinding {
  const all = loadRemoteOpsBindings();
  const record: RemoteOpsBinding = { ...binding, updatedAt: Date.now() };
  all[bindingKey(binding.projectId, binding.connectionId)] = record;
  try {
    localStorage.setItem(BINDING_STORAGE_KEY, JSON.stringify(all));
  } catch {
    // ignore
  }
  return record;
}

export function getRemoteOpsBinding(projectId: string, connectionId: string): RemoteOpsBinding | null {
  const all = loadRemoteOpsBindings();
  const found = all[bindingKey(projectId, connectionId)];
  // Double-check project isolation
  if (!found || found.projectId !== projectId) return null;
  return found;
}

export function buildConnectionFailureContext(opts: {
  projectId: string;
  connectionId: string;
  fallbackHost: string;
  fallbackPort: number;
  errorMessage: string;
}): FailureDiagContext {
  const binding = getRemoteOpsBinding(opts.projectId, opts.connectionId);
  const host = binding?.diagHost || opts.fallbackHost;
  const port = binding?.diagPort || opts.fallbackPort;
  const sanitizedError = sanitizeErrorForCopy(opts.errorMessage);
  const targetLabel = binding?.sshLabel || `${host}:${port}`;
  const dirPart = binding?.remoteDirectory ? ` · 目录 ${binding.remoteDirectory}` : "";

  return {
    projectId: opts.projectId,
    connectionId: opts.connectionId,
    host,
    port,
    sshHostId: binding?.sshHostId,
    sshLabel: binding?.sshLabel,
    remoteDirectory: binding?.remoteDirectory,
    sanitizedError,
    terminalConfirmationText: `即将打开关联终端：项目 ${opts.projectId} · 目标 ${targetLabel}${dirPart}`,
  };
}
