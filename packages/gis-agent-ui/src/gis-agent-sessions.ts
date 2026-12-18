import type { GisAgentUiState } from "./gis-agent-state";

export interface SavedGisAgentSessionSnapshot {
  id: string;
  updatedAt: string;
  title: string;
  files: string[];
  state: Pick<GisAgentUiState, "plan" | "lastMessage" | "finalOutputs" | "runId">;
}

const SESSIONS_STORAGE_KEY = "dbstudio.gisAgent.savedSessions.v1";
const MAX_SAVED_SESSIONS = 20;

export function loadSavedAgentSessions(): SavedGisAgentSessionSnapshot[] {
  try {
    const raw = window.localStorage.getItem(SESSIONS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is SavedGisAgentSessionSnapshot =>
      Boolean(item) && typeof item === "object" && typeof (item as SavedGisAgentSessionSnapshot).id === "string",
    ).slice(0, MAX_SAVED_SESSIONS);
  } catch {
    return [];
  }
}

export function upsertSavedAgentSession(snapshot: SavedGisAgentSessionSnapshot): SavedGisAgentSessionSnapshot[] {
  const existing = loadSavedAgentSessions().filter((item) => item.id !== snapshot.id);
  const next = [snapshot, ...existing].slice(0, MAX_SAVED_SESSIONS);
  try {
    window.localStorage.setItem(SESSIONS_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
  return next;
}

export function deleteSavedAgentSession(id: string): SavedGisAgentSessionSnapshot[] {
  const next = loadSavedAgentSessions().filter((item) => item.id !== id);
  try {
    window.localStorage.setItem(SESSIONS_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  return next;
}
