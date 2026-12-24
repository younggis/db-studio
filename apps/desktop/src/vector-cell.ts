import { isDeferredCellValue } from "@db-studio/shared";

export function vectorType(dataType?: string) {
  return /^vector(?:\s*\(\s*(\d+)\s*\))?$/i.exec(dataType?.trim() ?? "");
}

export function vectorSummary(value: unknown, dataType?: string): string | undefined {
  const type = vectorType(dataType);
  if (!type || value == null) return;
  const deferred = isDeferredCellValue(value);
  const raw = deferred ? value.preview : value;
  if (!Array.isArray(raw) && typeof raw !== "string") return;
  const first = Array.isArray(raw)
    ? raw.slice(0, 3)
    : raw.trim().replace(/^\[/, "").split(",", 3).map(part => part.split("]")[0]);
  const size = Array.isArray(raw) ? raw.length : deferred ? type[1] : type[1] ?? raw.split(",").length;
  const sample = first.map(item => {
    const n = Number(item);
    return Number.isFinite(n) ? Number(n.toPrecision(4)) : "…";
  });
  return "[" + sample.join(", ") + (Number(size) > 3 || deferred ? ", …" : "") + "] (" + (size ?? "?") + "d)";
}

export async function fullVectorText(value: unknown, load: () => Promise<unknown>): Promise<string> {
  const raw = isDeferredCellValue(value) ? await load() : value;
  const failure = new Error("完整向量不可用，请重新查询。");
  let numbers: unknown;
  try { numbers = typeof raw === "string" ? JSON.parse(raw) : raw; }
  catch { throw failure; }
  if (!Array.isArray(numbers) || !numbers.length || !numbers.every(Number.isFinite)) throw failure;
  return typeof raw === "string" ? raw : JSON.stringify(numbers);
}
