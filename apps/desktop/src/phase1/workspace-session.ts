// A2: Workspace Session Recovery — per-project tab order, pinned tabs, unsaved SQL drafts,
// cursor position, connection/database/schema refs, layout preferences, reopen closed tabs,
// auto-recovery toggle, backup fallback on corruption, and dangling connection detection.
// SAFETY INVARIANT: Recovery NEVER auto-executes SQL.

export const WORKSPACE_SESSION_SCHEMA_VERSION = 2;
const SESSION_KEY_PREFIX = "db-studio:workspace-session:v2:";
const SESSION_BACKUP_SUFFIX = ":bak";
const SETTINGS_KEY = "db-studio:workspace-recovery-settings:v1";
const ACTIVE_PROJECT_KEY = "db-studio:active-project-id:v1";
const MAX_TABS = 30;
const MAX_CLOSED_TABS = 20;
const MAX_SQL_LENGTH = 250_000;

export interface PersistedTabDraft {
  id: string;
  title: string;
  pinned?: boolean;
  filePath?: string;
  dirty?: boolean;
  sql: string;
  cursorLine?: number;
  cursorColumn?: number;
  connectionId: string;
  databaseName?: string;
  schema: string;
  closedAt?: number;
}

export interface WorkspaceLayoutSnapshot {
  sidebarWidth?: number;
  editorShare?: number;
  darkTheme?: boolean;
}

export interface WorkspaceSessionSnapshot {
  schemaVersion: number;
  projectId: string;
  savedAt: number;
  activeTabId: string;
  tabs: PersistedTabDraft[];
  closedTabs: PersistedTabDraft[];
  layout?: WorkspaceLayoutSnapshot;
}

export interface WorkspaceRecoverySettings {
  autoRecover: boolean;
}

export interface WorkspaceRecoveryResult {
  snapshot: WorkspaceSessionSnapshot | null;
  recoveredFromBackup: boolean;
  skippedCorruptedTabs: number;
  missingConnectionTabIds: string[];
  autoRecoverDisabled: boolean;
}

export function getActiveProjectId(): string {
  try {
    const val = localStorage.getItem(ACTIVE_PROJECT_KEY);
    return val && val.trim() ? val.trim() : "default";
  } catch {
    return "default";
  }
}

export function setActiveProjectId(projectId: string): string {
  const normalized = projectId.trim() || "default";
  try {
    localStorage.setItem(ACTIVE_PROJECT_KEY, normalized);
  } catch {
    // ignore
  }
  return normalized;
}

export function loadRecoverySettings(): WorkspaceRecoverySettings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (!raw) return { autoRecover: true };
    const parsed = JSON.parse(raw) as Partial<WorkspaceRecoverySettings>;
    return { autoRecover: parsed.autoRecover !== false };
  } catch {
    return { autoRecover: true };
  }
}

export function saveRecoverySettings(settings: WorkspaceRecoverySettings): void {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
  } catch {
    // ignore
  }
}

function sessionKey(projectId: string): string {
  return `${SESSION_KEY_PREFIX}${encodeURIComponent(projectId.trim() || "default")}`;
}

function backupKey(projectId: string): string {
  return `${sessionKey(projectId)}${SESSION_BACKUP_SUFFIX}`;
}

function sanitizeTab(raw: unknown, fallbackIndex: number): PersistedTabDraft | null {
  if (!raw || typeof raw !== "object") return null;
  const item = raw as Record<string, unknown>;
  if (typeof item.sql !== "string" && item.sql !== undefined) return null;
  const id = typeof item.id === "string" && item.id.trim() ? item.id.trim() : `q${fallbackIndex + 1}`;
  const title = typeof item.title === "string" && item.title.trim() ? item.title.trim() : `查询 ${fallbackIndex + 1}`;
  const sql = typeof item.sql === "string"
    ? (item.sql.length <= MAX_SQL_LENGTH ? item.sql : item.sql.slice(0, MAX_SQL_LENGTH))
    : "";
  return {
    id,
    title,
    pinned: Boolean(item.pinned),
    filePath: typeof item.filePath === "string" ? item.filePath : undefined,
    dirty: Boolean(item.dirty),
    sql,
    cursorLine: typeof item.cursorLine === "number" && Number.isFinite(item.cursorLine) && item.cursorLine >= 1
      ? Math.floor(item.cursorLine)
      : 1,
    cursorColumn: typeof item.cursorColumn === "number" && Number.isFinite(item.cursorColumn) && item.cursorColumn >= 1
      ? Math.floor(item.cursorColumn)
      : 1,
    connectionId: typeof item.connectionId === "string" ? item.connectionId : "",
    databaseName: typeof item.databaseName === "string" ? item.databaseName : undefined,
    schema: typeof item.schema === "string" ? item.schema : "",
    closedAt: typeof item.closedAt === "number" ? item.closedAt : undefined,
  };
}

function parseSnapshotJson(
  raw: string,
  expectedProjectId: string,
): { snapshot: WorkspaceSessionSnapshot; skippedCorruptedTabs: number } | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object" || !Array.isArray(parsed.tabs)) {
      return null;
    }
    const projectId = typeof parsed.projectId === "string" && parsed.projectId.trim()
      ? parsed.projectId.trim()
      : expectedProjectId;
    // Prevent cross-project contamination
    if (projectId !== expectedProjectId) {
      return null;
    }
    let skipped = 0;
    const tabs: PersistedTabDraft[] = [];
    for (let i = 0; i < Math.min(parsed.tabs.length, MAX_TABS); i++) {
      const sanitized = sanitizeTab(parsed.tabs[i], i);
      if (sanitized) tabs.push(sanitized);
      else skipped += 1;
    }
    if (tabs.length === 0) return null;

    const closedTabs: PersistedTabDraft[] = [];
    if (Array.isArray(parsed.closedTabs)) {
      for (let i = 0; i < Math.min(parsed.closedTabs.length, MAX_CLOSED_TABS); i++) {
        const sanitized = sanitizeTab(parsed.closedTabs[i], i);
        if (sanitized) closedTabs.push(sanitized);
      }
    }

    const activeTabId = typeof parsed.activeTabId === "string" && tabs.some((t) => t.id === parsed.activeTabId)
      ? parsed.activeTabId
      : tabs[0]!.id;

    const layoutRaw = parsed.layout as Record<string, unknown> | undefined;
    const layout: WorkspaceLayoutSnapshot | undefined = layoutRaw && typeof layoutRaw === "object"
      ? {
          sidebarWidth: typeof layoutRaw.sidebarWidth === "number" ? layoutRaw.sidebarWidth : undefined,
          editorShare: typeof layoutRaw.editorShare === "number" ? layoutRaw.editorShare : undefined,
          darkTheme: typeof layoutRaw.darkTheme === "boolean" ? layoutRaw.darkTheme : undefined,
        }
      : undefined;

    return {
      snapshot: {
        schemaVersion: WORKSPACE_SESSION_SCHEMA_VERSION,
        projectId,
        savedAt: typeof parsed.savedAt === "number" ? parsed.savedAt : Date.now(),
        activeTabId,
        tabs,
        closedTabs,
        layout,
      },
      skippedCorruptedTabs: skipped,
    };
  } catch {
    return null;
  }
}

export function saveWorkspaceSession(snapshot: Omit<WorkspaceSessionSnapshot, "schemaVersion" | "savedAt">): {
  ok: boolean;
  error?: string;
} {
  const projectId = snapshot.projectId.trim() || "default";
  const key = sessionKey(projectId);
  const bak = backupKey(projectId);

  const normalized: WorkspaceSessionSnapshot = {
    schemaVersion: WORKSPACE_SESSION_SCHEMA_VERSION,
    projectId,
    savedAt: Date.now(),
    activeTabId: snapshot.activeTabId,
    tabs: snapshot.tabs.slice(0, MAX_TABS).map((tab, idx) => sanitizeTab(tab, idx)!).filter(Boolean),
    closedTabs: snapshot.closedTabs.slice(0, MAX_CLOSED_TABS).map((tab, idx) => sanitizeTab(tab, idx)!).filter(Boolean),
    layout: snapshot.layout,
  };

  try {
    // Preserve previous valid snapshot as backup before overwriting
    const existing = localStorage.getItem(key);
    if (existing && parseSnapshotJson(existing, projectId)) {
      try {
        localStorage.setItem(bak, existing);
      } catch {
        // backup write best-effort
      }
    }
    localStorage.setItem(key, JSON.stringify(normalized));
    return { ok: true };
  } catch (err) {
    return {
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

export function loadWorkspaceSession(
  projectId: string,
  validConnectionIds?: Iterable<string>,
): WorkspaceRecoveryResult {
  const settings = loadRecoverySettings();
  if (!settings.autoRecover) {
    return {
      snapshot: null,
      recoveredFromBackup: false,
      skippedCorruptedTabs: 0,
      missingConnectionTabIds: [],
      autoRecoverDisabled: true,
    };
  }

  const normalizedProjectId = projectId.trim() || "default";
  const key = sessionKey(normalizedProjectId);
  const bak = backupKey(normalizedProjectId);

  let recoveredFromBackup = false;
  let parsed: { snapshot: WorkspaceSessionSnapshot; skippedCorruptedTabs: number } | null = null;

  try {
    const primaryRaw = localStorage.getItem(key);
    if (primaryRaw) {
      parsed = parseSnapshotJson(primaryRaw, normalizedProjectId);
    }
    if (!parsed) {
      const backupRaw = localStorage.getItem(bak);
      if (backupRaw) {
        parsed = parseSnapshotJson(backupRaw, normalizedProjectId);
        if (parsed) recoveredFromBackup = true;
      }
    }
  } catch {
    parsed = null;
  }

  if (!parsed) {
    return {
      snapshot: null,
      recoveredFromBackup: false,
      skippedCorruptedTabs: 0,
      missingConnectionTabIds: [],
      autoRecoverDisabled: false,
    };
  }

  const missingConnectionTabIds: string[] = [];
  if (validConnectionIds) {
    const validSet = new Set(validConnectionIds);
    for (const tab of parsed.snapshot.tabs) {
      if (tab.connectionId && !validSet.has(tab.connectionId)) {
        missingConnectionTabIds.push(tab.id);
      }
    }
  }

  return {
    snapshot: parsed.snapshot,
    recoveredFromBackup,
    skippedCorruptedTabs: parsed.skippedCorruptedTabs,
    missingConnectionTabIds,
    autoRecoverDisabled: false,
  };
}

export function pushClosedTab(closedTabs: PersistedTabDraft[], tab: PersistedTabDraft): PersistedTabDraft[] {
  const entry: PersistedTabDraft = { ...tab, closedAt: Date.now() };
  return [entry, ...closedTabs.filter((item) => item.id !== tab.id)].slice(0, MAX_CLOSED_TABS);
}

export function popClosedTab(closedTabs: PersistedTabDraft[]): {
  tab: PersistedTabDraft | null;
  remaining: PersistedTabDraft[];
} {
  if (closedTabs.length === 0) return { tab: null, remaining: [] };
  const [first, ...rest] = closedTabs;
  return { tab: first!, remaining: rest };
}
