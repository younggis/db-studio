// Minimal reconstruction of the workspace store used by the legacy App.tsx.
// The current compiled shell keeps this state inside its bundle; this module
// mirrors the observable shape so the source App can be type-checked/port.
import { createStore } from "zustand/vanilla";
import { useStore } from "zustand";
import { requestDomBatch } from "./dom-watch";

export type WorkspacePage = "query" | "mongo" | "gis" | "remote" | "netdiag";

export interface WorkspaceNetDiagPrefill {
  host: string;
  port: number;
  label?: string;
  autoRun?: boolean;
  nonce: number;
}

export interface WorkspaceState {
  page: WorkspacePage;
  sql: string;
  sqlPath: string | null;
  result: import("@db-studio/shared").QueryResult | undefined;
  netdiagPrefill: WorkspaceNetDiagPrefill | null;
  setPage: (page: WorkspacePage) => void;
  setSql: (sql: string) => void;
  setSqlPath: (path: string | null) => void;
  setResult: (result: WorkspaceState["result"]) => void;
  openNetDiag: (host: string, port: number, label?: string, autoRun?: boolean) => void;
}

function closeSpatialHarnessOverlay(): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent("db-studio:close-spatial-harness"));
  }
}

export const workspaceStore = createStore<WorkspaceState>((set) => ({
  page: "query",
  sql: "",
  sqlPath: null,
  result: undefined,
  netdiagPrefill: null,
  setPage: (page) => {
    closeSpatialHarnessOverlay();
    if (typeof document !== "undefined" && page !== "mongo") {
      document.body.classList.remove("mongo-page-active");
    }
    set({ page });
    if (typeof window !== "undefined") {
      requestDomBatch();
    }
  },
  setSql: (sql) => set({ sql }),
  setSqlPath: (sqlPath) => set({ sqlPath }),
  setResult: (result) => set({ result }),
  openNetDiag: (host, port, label, autoRun = true) => {
    closeSpatialHarnessOverlay();
    set({
      page: "netdiag",
      netdiagPrefill: { host, port, label, autoRun, nonce: Date.now() },
    });
  },
}));

export function useWorkspaceStore<T>(selector: (state: WorkspaceState) => T): T {
  return useStore(workspaceStore, selector);
}

useWorkspaceStore.getState = workspaceStore.getState;
useWorkspaceStore.setState = workspaceStore.setState;
useWorkspaceStore.subscribe = workspaceStore.subscribe;
