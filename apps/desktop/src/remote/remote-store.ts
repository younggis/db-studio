/**
 * Zustand store managing saved remote hosts, snippets, active terminal/file/editor tabs,
 * and the transfer progress queue.
 */
import { create } from "zustand";
import type {
  EnvironmentTag,
  RemoteHostProfile,
  RemoteProtocol,
  RemoteSnippet,
  TransferProgress,
} from "./remote-bridge";

export type RemoteTabKind = "ssh" | "fs" | "editor";

export interface RemoteTab {
  id: string;
  kind: RemoteTabKind;
  title: string;
  profileId: string;
  protocol: RemoteProtocol;
  environment?: EnvironmentTag;
  /** For `ssh` tabs: active session id once connected */
  sshSessionId?: string;
  /** For `fs` tabs: active fs session id */
  fsSessionId?: string;
  /** Optional parent SSH session id if SFTP reused an existing SSH channel */
  fromSshSessionId?: string;
  /** Initial directory for `fs` tab */
  initialDir?: string;
  /** For `editor` tabs: remote file path and loaded content */
  remotePath?: string;
  content?: string;
  dirty?: boolean;
  connected?: boolean;
}

export interface HostKeyPromptState {
  profileId: string;
  host: string;
  port: number;
  keyType?: string;
  expectedFingerprint?: string;
  actualFingerprint: string;
  mode: "ssh" | "fs" | "test";
  pendingTabId?: string;
}

interface RemoteStoreState {
  hosts: RemoteHostProfile[];
  snippets: RemoteSnippet[];
  tabs: RemoteTab[];
  activeTabId: string | null;
  transfers: Record<string, TransferProgress>;
  hostKeyPrompt: HostKeyPromptState | null;

  setHosts: (hosts: RemoteHostProfile[]) => void;
  setSnippets: (snippets: RemoteSnippet[]) => void;
  openTab: (tab: RemoteTab) => void;
  updateTab: (id: string, patch: Partial<RemoteTab>) => void;
  closeTab: (id: string) => void;
  setActiveTab: (id: string | null) => void;
  upsertTransfer: (progress: TransferProgress) => void;
  clearFinishedTransfers: () => void;
  setHostKeyPrompt: (prompt: HostKeyPromptState | null) => void;
}

export const useRemoteStore = create<RemoteStoreState>((set) => ({
  hosts: [],
  snippets: [],
  tabs: [],
  activeTabId: null,
  transfers: {},
  hostKeyPrompt: null,

  setHosts: (hosts) => set({ hosts }),
  setSnippets: (snippets) => set({ snippets }),

  openTab: (tab) =>
    set((state) => ({
      tabs: [...state.tabs, tab],
      activeTabId: tab.id,
    })),

  updateTab: (id, patch) =>
    set((state) => ({
      tabs: state.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)),
    })),

  closeTab: (id) =>
    set((state) => {
      const idx = state.tabs.findIndex((t) => t.id === id);
      const next = state.tabs.filter((t) => t.id !== id);
      let activeTabId = state.activeTabId;
      if (activeTabId === id) {
        activeTabId = next[Math.min(idx, next.length - 1)]?.id ?? null;
      }
      return { tabs: next, activeTabId };
    }),

  setActiveTab: (activeTabId) => set({ activeTabId }),

  upsertTransfer: (progress) =>
    set((state) => ({
      transfers: { ...state.transfers, [progress.transferId]: progress },
    })),

  clearFinishedTransfers: () =>
    set((state) => {
      const next: Record<string, TransferProgress> = {};
      for (const [k, v] of Object.entries(state.transfers)) {
        if (v.status === "running") next[k] = v;
      }
      return { transfers: next };
    }),

  setHostKeyPrompt: (hostKeyPrompt) => set({ hostKeyPrompt }),
}));
