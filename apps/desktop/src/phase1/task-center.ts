// A3: Unified Background Task Center
// Tracks query export, GIS import/export/convert/migrate, file transfer, backup/restore, spatial analysis.
// SAFETY INVARIANTS:
// - Cancelling one task never affects other running tasks.
// - After restart, any previously running task is marked "interrupted" (待核查).
// - Write tasks (isWriteTask = true) NEVER auto-retry.
// - Logs are sanitized before storing/displaying.

import { createStore } from "zustand/vanilla";
import { useStore } from "zustand";
import { sanitizeErrorForCopy } from "./high-freq-actions";

export type TaskKind =
  | "query-export"
  | "gis-import"
  | "gis-export"
  | "gis-convert"
  | "gis-migrate"
  | "file-transfer"
  | "backup-restore"
  | "spatial-analysis"
  | "harness-run";

export type TaskStatus =
  | "queued"
  | "running"
  | "waiting"
  | "paused"
  | "succeeded"
  | "failed"
  | "cancelled"
  | "interrupted";

export interface TaskArtifact {
  label: string;
  path: string;
  resourceRef?: string;
}

export interface TaskLogEntry {
  at: number;
  level: "info" | "warn" | "error";
  message: string;
}

export interface BackgroundTask {
  id: string;
  kind: TaskKind;
  title: string;
  status: TaskStatus;
  progress?: number; // 0..100
  detail?: string;
  isWriteTask: boolean;
  canRetry: boolean;
  artifacts: TaskArtifact[];
  logs: TaskLogEntry[];
  createdAt: number;
  updatedAt: number;
  finishedAt?: number;
  error?: string;
  runRef?: string;
}

export interface StartTaskInput {
  id?: string;
  kind: TaskKind;
  title: string;
  detail?: string;
  isWriteTask: boolean;
  onCancel?: () => void | Promise<void>;
  onRetry?: () => void | Promise<void>;
}

const STORAGE_KEY = "db-studio:task-center:v1";
const MAX_TASKS = 80;
const MAX_LOGS_PER_TASK = 100;

const cancelHandlers = new Map<string, () => void | Promise<void>>();
const retryHandlers = new Map<string, () => void | Promise<void>>();

export const TASK_KIND_LABELS: Record<TaskKind, string> = {
  "query-export": "查询导出",
  "gis-import": "GIS 导入",
  "gis-export": "GIS 导出",
  "gis-convert": "矢量转换",
  "gis-migrate": "空间迁移",
  "file-transfer": "文件传输",
  "backup-restore": "备份与恢复",
  "spatial-analysis": "空间分析",
  "harness-run": "Harness 任务",
};

export const TASK_STATUS_LABELS: Record<TaskStatus, string> = {
  queued: "排队中",
  running: "运行中",
  waiting: "待审批",
  paused: "已暂停",
  succeeded: "已完成",
  failed: "失败",
  cancelled: "已取消",
  interrupted: "已中断（待核查）",
};

function loadInitialTasks(): BackgroundTask[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const now = Date.now();
    return parsed.slice(0, MAX_TASKS).map((item: BackgroundTask) => {
      // Any task that was still running/queued when the app exited becomes "interrupted".
      // Write tasks MUST NOT auto-retry.
      if (item.status === "running" || item.status === "queued") {
        return {
          ...item,
          status: "interrupted" as const,
          canRetry: false,
          updatedAt: now,
          detail: item.isWriteTask
            ? "应用重启导致任务中断，写入任务不会自动重试，请先核查目标数据状态"
            : "应用重启导致任务中断，未确认完成",
          logs: [
            ...(Array.isArray(item.logs) ? item.logs : []),
            {
              at: now,
              level: "warn" as const,
              message: item.isWriteTask
                ? "重启恢复：任务状态未知（已中断），已禁止自动重试写入任务。"
                : "重启恢复：任务未确认完成，标记为已中断。",
            },
          ].slice(-MAX_LOGS_PER_TASK),
        };
      }
      return {
        ...item,
        canRetry: false, // runtime retry callback not persisted across restarts
      };
    });
  } catch {
    return [];
  }
}

function persistTasks(tasks: BackgroundTask[]): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(tasks.slice(0, MAX_TASKS)));
  } catch {
    // ignore quota errors
  }
}

export interface TaskCenterState {
  tasks: BackgroundTask[];
  drawerOpen: boolean;
  selectedTaskId: string | null;
  setDrawerOpen: (open: boolean) => void;
  selectTask: (id: string | null) => void;
  startTask: (input: StartTaskInput) => string;
  updateProgress: (id: string, progress: number, detail?: string) => void;
  appendLog: (id: string, level: TaskLogEntry["level"], message: string) => void;
  addArtifact: (id: string, artifact: TaskArtifact) => void;
  completeTask: (id: string, detail?: string, artifacts?: TaskArtifact[]) => void;
  failTask: (id: string, error: string) => void;
  cancelTask: (id: string) => Promise<void>;
  retryTask: (id: string) => Promise<boolean>;
  clearFinished: () => void;
  /** Re-hydrates from storage (useful for tests simulating app restart). */
  reloadFromStorage: () => void;
}

export const taskCenterStore = createStore<TaskCenterState>((set, get) => ({
  tasks: loadInitialTasks(),
  drawerOpen: false,
  selectedTaskId: null,

  setDrawerOpen: (drawerOpen) => set({ drawerOpen }),
  selectTask: (selectedTaskId) => set({ selectedTaskId }),

  startTask: (input) => {
    const id = input.id ?? `task-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    const now = Date.now();
    const record: BackgroundTask = {
      id,
      kind: input.kind,
      title: input.title,
      status: "running",
      progress: 0,
      detail: input.detail,
      isWriteTask: input.isWriteTask,
      canRetry: Boolean(input.onRetry) && !input.isWriteTask,
      artifacts: [],
      logs: [{ at: now, level: "info", message: sanitizeErrorForCopy(input.detail || `开始任务：${input.title}`) }],
      createdAt: now,
      updatedAt: now,
    };
    if (input.onCancel) cancelHandlers.set(id, input.onCancel);
    if (input.onRetry) retryHandlers.set(id, input.onRetry);

    const next = [record, ...get().tasks.filter((t) => t.id !== id)].slice(0, MAX_TASKS);
    persistTasks(next);
    set({ tasks: next });
    return id;
  },

  updateProgress: (id, progress, detail) => {
    const clamped = Math.max(0, Math.min(100, Math.round(progress)));
    const now = Date.now();
    const next = get().tasks.map((task) => {
      if (task.id !== id || task.status !== "running") return task;
      return {
        ...task,
        progress: clamped,
        detail: detail !== undefined ? sanitizeErrorForCopy(detail) : task.detail,
        updatedAt: now,
      };
    });
    persistTasks(next);
    set({ tasks: next });
  },

  appendLog: (id, level, message) => {
    const now = Date.now();
    const clean = sanitizeErrorForCopy(message);
    const next = get().tasks.map((task) => {
      if (task.id !== id) return task;
      return {
        ...task,
        updatedAt: now,
        logs: [...task.logs, { at: now, level, message: clean }].slice(-MAX_LOGS_PER_TASK),
      };
    });
    persistTasks(next);
    set({ tasks: next });
  },

  addArtifact: (id, artifact) => {
    const now = Date.now();
    const next = get().tasks.map((task) => {
      if (task.id !== id) return task;
      const exists = task.artifacts.some((a) => a.path === artifact.path);
      if (exists) return task;
      return {
        ...task,
        updatedAt: now,
        artifacts: [...task.artifacts, artifact],
      };
    });
    persistTasks(next);
    set({ tasks: next });
  },

  completeTask: (id, detail, artifacts) => {
    const now = Date.now();
    cancelHandlers.delete(id);
    const next = get().tasks.map((task) => {
      // Guard against race: if already cancelled, do not flip back to succeeded
      if (task.id !== id || task.status === "cancelled") return task;
      const mergedArtifacts = artifacts
        ? [...task.artifacts, ...artifacts.filter((a) => !task.artifacts.some((b) => b.path === a.path))]
        : task.artifacts;
      return {
        ...task,
        status: "succeeded" as const,
        progress: 100,
        detail: detail ? sanitizeErrorForCopy(detail) : task.detail,
        artifacts: mergedArtifacts,
        updatedAt: now,
        finishedAt: now,
        logs: [
          ...task.logs,
          { at: now, level: "info" as const, message: sanitizeErrorForCopy(detail || "任务完成") },
        ].slice(-MAX_LOGS_PER_TASK),
      };
    });
    persistTasks(next);
    set({ tasks: next });
  },

  failTask: (id, error) => {
    const now = Date.now();
    cancelHandlers.delete(id);
    const cleanErr = sanitizeErrorForCopy(error);
    const next = get().tasks.map((task) => {
      if (task.id !== id || task.status === "cancelled") return task;
      return {
        ...task,
        status: "failed" as const,
        error: cleanErr,
        detail: cleanErr,
        updatedAt: now,
        finishedAt: now,
        logs: [...task.logs, { at: now, level: "error" as const, message: cleanErr }].slice(-MAX_LOGS_PER_TASK),
      };
    });
    persistTasks(next);
    set({ tasks: next });
  },

  cancelTask: async (id) => {
    const task = get().tasks.find((t) => t.id === id);
    if (!task || (task.status !== "running" && task.status !== "queued")) return;
    const handler = cancelHandlers.get(id);
    cancelHandlers.delete(id);
    const now = Date.now();
    const next = get().tasks.map((t) => {
      if (t.id !== id) return t;
      return {
        ...t,
        status: "cancelled" as const,
        detail: "已由用户取消",
        updatedAt: now,
        finishedAt: now,
        logs: [...t.logs, { at: now, level: "warn" as const, message: "用户取消了该任务" }].slice(-MAX_LOGS_PER_TASK),
      };
    });
    persistTasks(next);
    set({ tasks: next });
    if (handler) {
      try {
        await handler();
      } catch {
        // cancellation callback failure should not affect other tasks
      }
    }
  },

  retryTask: async (id) => {
    const task = get().tasks.find((t) => t.id === id);
    if (!task || task.isWriteTask) return false;
    const handler = retryHandlers.get(id);
    if (!handler) return false;
    await handler();
    return true;
  },

  clearFinished: () => {
    const next = get().tasks.filter((t) => t.status === "running" || t.status === "queued");
    persistTasks(next);
    set({ tasks: next });
  },

  reloadFromStorage: () => {
    cancelHandlers.clear();
    retryHandlers.clear();
    set({ tasks: loadInitialTasks() });
  },
}));

export function useTaskCenter<T>(selector: (state: TaskCenterState) => T): T {
  return useStore(taskCenterStore, selector);
}
