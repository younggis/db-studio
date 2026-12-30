import type { HttpKvItem } from "./netdiag-types";

function decodeSafe(value: string): string {
  try {
    return decodeURIComponent(value.replace(/\+/g, " "));
  } catch {
    return value;
  }
}

function encodePreservingVars(value: string): string {
  return value
    .split(/(\{\{[^{}]+\}\})/)
    .map((chunk) =>
      chunk.startsWith("{{") && chunk.endsWith("}}") ? chunk : encodeURIComponent(chunk),
    )
    .join("");
}

/** 将含查询串的 URL 拆分为基础 URL + Query 参数列表（用于 URL 与 Params 双向同步）。 */
export function splitUrlQuery(url: string): { base: string; items: HttpKvItem[] } {
  const idx = url.indexOf("?");
  if (idx < 0) return { base: url, items: [] };
  const base = url.slice(0, idx);
  const items = url
    .slice(idx + 1)
    .split("&")
    .filter((pair) => pair.length > 0)
    .map((pair) => {
      const eq = pair.indexOf("=");
      const key = eq < 0 ? pair : pair.slice(0, eq);
      const value = eq < 0 ? "" : pair.slice(eq + 1);
      return { key: decodeSafe(key), value: decodeSafe(value), enabled: true };
    });
  return { base, items };
}

/** 将基础 URL + Query 参数列表拼回完整 URL（保留 `{{var}}` 占位符）。 */
export function joinUrlQuery(base: string, items: HttpKvItem[]): string {
  const active = items.filter((item) => item.enabled && item.key.trim().length > 0);
  if (active.length === 0) return base;
  const query = active
    .map((item) => `${encodePreservingVars(item.key)}=${encodePreservingVars(item.value)}`)
    .join("&");
  return `${base}${base.includes("?") ? "&" : "?"}${query}`;
}

export function tryPrettyJson(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

export interface DiffLine {
  kind: "same" | "added" | "removed";
  text: string;
}

/** 轻量按行对比基准响应与当前响应（无外部 diff 依赖）。 */
export function computeLineDiff(baseline: string, current: string): DiffLine[] {
  const a = baseline.split(/\r?\n/);
  const b = current.split(/\r?\n/);
  const max = Math.max(a.length, b.length);
  const out: DiffLine[] = [];
  for (let i = 0; i < max; i++) {
    const left = a[i];
    const right = b[i];
    if (left === right && left !== undefined) {
      out.push({ kind: "same", text: left });
    } else {
      if (left !== undefined) out.push({ kind: "removed", text: left });
      if (right !== undefined) out.push({ kind: "added", text: right });
    }
  }
  return out;
}
