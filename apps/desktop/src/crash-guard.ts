// Global renderer crash guard and structured error recorder.
// Captures React boundary errors, uncaught window errors, and unhandled
// promise rejections into console + localStorage ring buffer so crashes
// can always be diagnosed without leaving an unexplained white screen.

export interface CrashRecord {
  timestamp: string;
  source: "react-boundary" | "window-error" | "unhandled-rejection";
  context?: string;
  message: string;
  stack?: string;
  componentStack?: string;
}

const CRASH_LOG_KEY = "db-studio:crash-log";
const MAX_CRASH_RECORDS = 30;
let installed = false;

export function copyTextWithFallback(text: string): Promise<void> {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    return navigator.clipboard.writeText(text).catch(() => fallbackExecCopy(text));
  }
  return fallbackExecCopy(text);
}

function fallbackExecCopy(text: string): Promise<void> {
  return new Promise((resolve, reject) => {
    try {
      const textarea = document.createElement("textarea");
      textarea.value = text;
      textarea.setAttribute("readonly", "");
      textarea.style.position = "fixed";
      textarea.style.top = "-9999px";
      textarea.style.left = "-9999px";
      textarea.style.opacity = "0";
      document.body.appendChild(textarea);
      textarea.focus();
      textarea.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(textarea);
      if (ok) resolve();
      else reject(new Error("浏览器拒绝写入剪贴板。"));
    } catch (error) {
      reject(error instanceof Error ? error : new Error(String(error)));
    }
  });
}

export function recordRendererCrash(
  source: CrashRecord["source"],
  error: unknown,
  extra?: { context?: string; componentStack?: string },
): CrashRecord {
  const err = error instanceof Error ? error : new Error(typeof error === "string" ? error : String(error));
  const record: CrashRecord = {
    timestamp: new Date().toISOString(),
    source,
    context: extra?.context,
    message: err.message || String(error),
    stack: err.stack,
    componentStack: extra?.componentStack,
  };
  console.error(`[DB Studio Crash][${source}]${extra?.context ? ` (${extra.context})` : ""}`, err, extra?.componentStack ?? "");
  try {
    const existingRaw = window.localStorage.getItem(CRASH_LOG_KEY);
    const existing: CrashRecord[] = existingRaw ? JSON.parse(existingRaw) : [];
    const next = Array.isArray(existing) ? [...existing.slice(-(MAX_CRASH_RECORDS - 1)), record] : [record];
    window.localStorage.setItem(CRASH_LOG_KEY, JSON.stringify(next));
  } catch {
    // Ignore localStorage failures in restricted environments.
  }
  return record;
}

export function getRecentCrashRecords(): CrashRecord[] {
  try {
    const raw = window.localStorage.getItem(CRASH_LOG_KEY);
    const parsed = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function installGlobalCrashHandlers(): void {
  if (installed || typeof window === "undefined") return;
  installed = true;

  window.addEventListener("error", (event) => {
    // Ignore benign ResizeObserver loop notifications emitted by Chromium/WebView2.
    if (typeof event.message === "string" && event.message.includes("ResizeObserver loop")) {
      return;
    }
    recordRendererCrash("window-error", event.error ?? event.message, {
      context: event.filename ? `${event.filename}:${event.lineno}:${event.colno}` : undefined,
    });
  });

  window.addEventListener("unhandledrejection", (event) => {
    recordRendererCrash("unhandled-rejection", event.reason);
  });
}
