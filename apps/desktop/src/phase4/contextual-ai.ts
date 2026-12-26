// D3: Contextual AI Entrypoints & Local Diagnostics Fallback
// - Entrypoints: sql-error, result-selection, table-schema, map-qa-issue
// - Always previews sanitized context before sending; omits full business data by default
// - Provides local offline diagnostics when AI model is unavailable
// - Generated SQL is ALWAYS inserted as a draft (never auto-executed)

import { sanitizeErrorForCopy } from "../phase1/high-freq-actions";

export type ContextAiEntrypoint =
  | "sql-error"
  | "result-selection"
  | "table-schema"
  | "map-qa-issue";

export interface ContextAiInput {
  entrypoint: ContextAiEntrypoint;
  engine?: string;
  sql?: string;
  errorMessage?: string;
  tableName?: string;
  columns?: Array<{ name: string; dataType: string }>;
  selectedRowCount?: number;
  sampleRows?: Record<string, unknown>[];
  qaSummary?: string;
  includeSampleData?: boolean; // default false!
}

export interface ContextAiPreview {
  entrypoint: ContextAiEntrypoint;
  sanitizedPayload: string;
  omittedBusinessData: boolean;
  localDiagnostics: string[];
  insertAsDraftOnly: true;
}

export function runLocalDiagnostics(input: ContextAiInput): string[] {
  const tips: string[] = [];
  const err = (input.errorMessage ?? "").toLowerCase();

  if (input.entrypoint === "sql-error") {
    if (err.includes("syntax error")) {
      tips.push("本地诊断：检测到 SQL 语法错误，建议检查错误行附近的关键字拼写、括号配对或引号闭合。");
    }
    if (err.includes("does not exist") || err.includes("unknown column") || err.includes("no such table")) {
      tips.push("本地诊断：对象或字段不存在，请核对当前数据库/Schema 及大小写引号。");
    }
    if (err.includes("srid") || err.includes("mixed srid")) {
      tips.push("本地诊断：PostGIS 空间运算涉及不同 SRID，建议使用 ST_Transform 统一坐标系后再比较。");
    }
    if (err.includes("permission denied")) {
      tips.push("本地诊断：数据库角色权限不足，请检查 GRANT 授权或切换具备对应权限的账号。");
    }
  } else if (input.entrypoint === "map-qa-issue") {
    tips.push("本地诊断：可先在「GIS 空间数据治理」中生成修复预览，确认无误后再按批次提交并复检。");
  } else if (input.entrypoint === "table-schema") {
    tips.push("本地诊断：建议检查主键、高频过滤列索引及空间列的 GiST/R-Tree 索引覆盖情况。");
  }

  if (tips.length === 0) {
    tips.push("本地诊断：当前上下文已脱敏就绪；若模型暂不可用，可结合执行计划与错误行定位排查。");
  }
  return tips;
}

export function buildContextAiPreview(input: ContextAiInput): ContextAiPreview {
  const includeSampleData = Boolean(input.includeSampleData);
  const payloadObj: Record<string, unknown> = {
    entrypoint: input.entrypoint,
    engine: input.engine ?? "unknown",
  };
  if (input.tableName) payloadObj.tableName = input.tableName;
  if (input.columns?.length) payloadObj.columns = input.columns;
  if (input.sql) payloadObj.sql = sanitizeErrorForCopy(input.sql.slice(0, 4000));
  if (input.errorMessage) payloadObj.errorMessage = sanitizeErrorForCopy(input.errorMessage);
  if (input.qaSummary) payloadObj.qaSummary = sanitizeErrorForCopy(input.qaSummary);
  if (input.selectedRowCount !== undefined) payloadObj.selectedRowCount = input.selectedRowCount;

  if (includeSampleData && input.sampleRows?.length) {
    payloadObj.sampleRows = input.sampleRows.slice(0, 5);
  }

  return {
    entrypoint: input.entrypoint,
    sanitizedPayload: JSON.stringify(payloadObj, null, 2),
    omittedBusinessData: !includeSampleData,
    localDiagnostics: runLocalDiagnostics(input),
    insertAsDraftOnly: true,
  };
}
