import type {
  CapabilitiesResponse,
  HarnessError,
  HarnessEvent,
  RunSnapshot,
  RunStatus,
  TaskMode,
} from "./protocol.generated";

export interface HarnessV2UiState {
  mode: TaskMode;
  capabilities: CapabilitiesResponse | null;
  activeRun: RunSnapshot | null;
  events: HarnessEvent[];
  lastSeq: number;
  needsResync: boolean;
  loading: boolean;
  error: HarnessError | null;
}

export function createInitialHarnessV2State(): HarnessV2UiState {
  return {
    mode: "general",
    capabilities: null,
    activeRun: null,
    events: [],
    lastSeq: 0,
    needsResync: false,
    loading: false,
    error: null,
  };
}

export type HarnessV2Action =
  | { type: "SET_MODE"; mode: TaskMode }
  | { type: "SET_CAPABILITIES"; capabilities: CapabilitiesResponse }
  | { type: "SET_LOADING"; loading: boolean }
  | { type: "SET_ERROR"; error: HarnessError | null }
  | { type: "SET_SNAPSHOT"; snapshot: RunSnapshot }
  | { type: "APPLY_EVENTS"; runId: string; events: HarnessEvent[] }
  | { type: "RESET_RUN" };

export function harnessV2Reducer(
  state: HarnessV2UiState,
  action: HarnessV2Action,
): HarnessV2UiState {
  switch (action.type) {
    case "SET_MODE":
      return { ...state, mode: action.mode };

    case "SET_CAPABILITIES":
      return { ...state, capabilities: action.capabilities, error: null };

    case "SET_LOADING":
      return { ...state, loading: action.loading };

    case "SET_ERROR":
      return { ...state, error: action.error, loading: false };

    case "SET_SNAPSHOT": {
      const snap = action.snapshot;
      // Ignore stale snapshot for the same run
      if (
        state.activeRun &&
        state.activeRun.runId === snap.runId &&
        snap.revision < state.activeRun.revision
      ) {
        return state;
      }
      const sameRun = state.activeRun?.runId === snap.runId;
      return {
        ...state,
        activeRun: snap,
        lastSeq: Math.max(sameRun ? state.lastSeq : 0, snap.lastSeq),
        events: sameRun ? state.events : [],
        needsResync: false,
        loading: false,
        error: snap.error ?? null,
      };
    }

    case "APPLY_EVENTS": {
      if (!state.activeRun || state.activeRun.runId !== action.runId) {
        // Ignore events for other or stale runs
        return state;
      }
      if (action.events.length === 0) return state;

      const sorted = [...action.events].sort((a, b) => a.seq - b.seq);
      const seenSeqs = new Set(state.events.map((e) => e.seq));
      let lastSeq = state.lastSeq;
      let needsResync = state.needsResync;
      const merged = [...state.events];
      let nextStatus: RunStatus = state.activeRun.status;
      let nextRevision = state.activeRun.revision;

      for (const ev of sorted) {
        if (ev.runId !== state.activeRun.runId) continue;
        if (seenSeqs.has(ev.seq) || ev.seq <= state.lastSeq) {
          // Deduplicate already-seen seq
          continue;
        }
        if (lastSeq > 0 && ev.seq > lastSeq + 1) {
          // Sequence gap detected -> caller must resync from snapshot
          needsResync = true;
        }
        seenSeqs.add(ev.seq);
        merged.push(ev);
        if (ev.seq > lastSeq) lastSeq = ev.seq;
        if (ev.revision > nextRevision) nextRevision = ev.revision;
        if (ev.type === "runStateChanged" && typeof ev.payload?.status === "string") {
          nextStatus = ev.payload.status as RunStatus;
        }
      }

      return {
        ...state,
        activeRun: {
          ...state.activeRun,
          revision: nextRevision,
          status: nextStatus,
          lastSeq,
        },
        events: merged,
        lastSeq,
        needsResync,
      };
    }

    case "RESET_RUN":
      return {
        ...state,
        activeRun: null,
        events: [],
        lastSeq: 0,
        needsResync: false,
        error: null,
      };

    default:
      return state;
  }
}
