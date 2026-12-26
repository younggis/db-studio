// B3: Parameterized SQL Templates
// - Extracts :param and {{param}} parameters
// - Validates required parameters before execution
// - Supports dialect-aware identifier validation & quoting + driver-bound parameter values
// - NEVER saves sensitive/password parameter values into stored/exported templates

import type { DatabaseEngine } from "@db-studio/shared";

export type SqlParamType = "string" | "number" | "date" | "enum" | "multi-select" | "identifier";

export interface SqlParamDefinition {
  name: string;
  label?: string;
  type: SqlParamType;
  required?: boolean;
  defaultValue?: string | number | string[];
  enumOptions?: string[];
  sensitive?: boolean;
}

export interface ParameterizedSqlTemplate {
  id: string;
  name: string;
  description?: string;
  sql: string;
  engine?: DatabaseEngine;
  params: SqlParamDefinition[];
  favorite?: boolean;
  updatedAt: number;
}

export interface BoundSqlOutput {
  /** SQL with dialect parameter placeholders ($1, ?, @p1, :1) for driver binding */
  boundSql: string;
  /** Ordered bound values passed to the database driver */
  boundValues: unknown[];
  /** Preview SQL with safely formatted literals (for user inspection only) */
  previewSql: string;
}

const TEMPLATES_STORAGE_KEY = "db-studio:param-sql-templates:v1";
const SENSITIVE_NAME_RE = /(password|passwd|pwd|secret|token|api[_-]?key|credential)/i;
const IDENTIFIER_RE = /^[a-zA-Z_][a-zA-Z0-9_$]*(\.[a-zA-Z_][a-zA-Z0-9_$]*)?$/;

export function isSensitiveParam(param: Pick<SqlParamDefinition, "name" | "sensitive">): boolean {
  return Boolean(param.sensitive || SENSITIVE_NAME_RE.test(param.name));
}

/**
 * Extracts parameter names from `:param` and `{{param}}` syntax while ignoring SQL string literals
 * and PostgreSQL type casts (`::integer`).
 */
export function extractSqlParameters(sql: string): string[] {
  const found: string[] = [];
  const seen = new Set<string>();
  let inSingleQuote = false;
  let inDoubleQuote = false;

  for (let i = 0; i < sql.length; i++) {
    const ch = sql[i]!;
    if (ch === "'" && !inDoubleQuote) {
      inSingleQuote = !inSingleQuote;
      continue;
    }
    if (ch === '"' && !inSingleQuote) {
      inDoubleQuote = !inDoubleQuote;
      continue;
    }
    if (inSingleQuote || inDoubleQuote) continue;

    // {{param}}
    if (ch === "{" && sql[i + 1] === "{") {
      const end = sql.indexOf("}}", i + 2);
      if (end > i + 2) {
        const name = sql.slice(i + 2, end).trim();
        if (/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(name) && !seen.has(name)) {
          seen.add(name);
          found.push(name);
        }
        i = end + 1;
        continue;
      }
    }

    // :param (skip ::cast)
    if (ch === ":" && sql[i - 1] !== ":" && sql[i + 1] !== ":") {
      const m = /^([a-zA-Z_][a-zA-Z0-9_]*)/.exec(sql.slice(i + 1));
      if (m && m[1]) {
        const name = m[1];
        if (!seen.has(name)) {
          seen.add(name);
          found.push(name);
        }
        i += name.length;
      }
    }
  }

  return found;
}

function quoteDialectIdentifier(ident: string, engine?: DatabaseEngine): string {
  if (!IDENTIFIER_RE.test(ident)) {
    throw new Error(`非法标识符 "${ident}"：仅允许字母、数字、下划线及 schema.table 格式`);
  }
  const quotePart = (part: string) => {
    if (engine === "mysql" || engine === "mariadb" || engine === "doris" || engine === "starrocks" || engine === "tidb") {
      return `\`${part}\``;
    }
    if (engine === "sqlserver") {
      return `[${part}]`;
    }
    return `"${part}"`;
  };
  return ident.split(".").map(quotePart).join(".");
}

function placeholderFor(engine: DatabaseEngine | undefined, index1: number): string {
  if (!engine || engine === "postgres" || engine === "kingbase" || engine === "opengauss") {
    return `$${index1}`;
  }
  if (engine === "sqlserver") return `@p${index1}`;
  if (engine === "oracle" || engine === "dm8") return `:${index1}`;
  return "?";
}

function formatPreviewLiteral(value: unknown): string {
  if (value === null || value === undefined) return "NULL";
  if (typeof value === "number") return String(value);
  if (typeof value === "boolean") return value ? "TRUE" : "FALSE";
  return `'${String(value).replaceAll("'", "''")}'`;
}

export function bindParameterizedSql(
  sql: string,
  defs: SqlParamDefinition[],
  values: Record<string, unknown>,
  engine?: DatabaseEngine,
): BoundSqlOutput {
  const defMap = new Map<string, SqlParamDefinition>();
  for (const d of defs) defMap.set(d.name, d);

  const referenced = extractSqlParameters(sql);
  const missing: string[] = [];
  for (const name of referenced) {
    const def = defMap.get(name);
    const val = values[name] ?? def?.defaultValue;
    const isEmpty =
      val === undefined ||
      val === null ||
      (typeof val === "string" && val.trim() === "") ||
      (Array.isArray(val) && val.length === 0);
    if ((def?.required ?? true) && isEmpty) {
      missing.push(name);
    }
  }
  if (missing.length > 0) {
    throw new Error(`缺少必填参数，已阻止执行：${missing.join(", ")}`);
  }

  const boundValues: unknown[] = [];
  let boundSql = "";
  let previewSql = "";
  let inSingle = false;
  let inDouble = false;

  for (let i = 0; i < sql.length; i++) {
    const ch = sql[i]!;
    if (ch === "'" && !inDouble) {
      inSingle = !inSingle;
      boundSql += ch;
      previewSql += ch;
      continue;
    }
    if (ch === '"' && !inSingle) {
      inDouble = !inDouble;
      boundSql += ch;
      previewSql += ch;
      continue;
    }
    if (inSingle || inDouble) {
      boundSql += ch;
      previewSql += ch;
      continue;
    }

    let paramName: string | null = null;
    let advance = 0;
    if (ch === "{" && sql[i + 1] === "{") {
      const end = sql.indexOf("}}", i + 2);
      if (end > i + 2) {
        const candidate = sql.slice(i + 2, end).trim();
        if (/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(candidate)) {
          paramName = candidate;
          advance = end + 1 - i;
        }
      }
    } else if (ch === ":" && sql[i - 1] !== ":" && sql[i + 1] !== ":") {
      const m = /^([a-zA-Z_][a-zA-Z0-9_]*)/.exec(sql.slice(i + 1));
      if (m && m[1]) {
        paramName = m[1];
        advance = m[1].length;
      }
    }

    if (!paramName) {
      boundSql += ch;
      previewSql += ch;
      continue;
    }

    const def = defMap.get(paramName);
    const rawVal = values[paramName] ?? def?.defaultValue;

    if (def?.type === "identifier") {
      const quoted = quoteDialectIdentifier(String(rawVal), engine);
      boundSql += quoted;
      previewSql += quoted;
    } else if (def?.type === "multi-select" || Array.isArray(rawVal)) {
      const list = Array.isArray(rawVal) ? rawVal : [rawVal];
      const phs: string[] = [];
      const lits: string[] = [];
      for (const item of list) {
        boundValues.push(item);
        phs.push(placeholderFor(engine, boundValues.length));
        lits.push(formatPreviewLiteral(item));
      }
      boundSql += phs.join(", ");
      previewSql += lits.join(", ");
    } else {
      const typedVal = def?.type === "number" ? Number(rawVal) : rawVal;
      if (def?.type === "number" && !Number.isFinite(typedVal)) {
        throw new Error(`参数 ${paramName} 必须为有效数值`);
      }
      boundValues.push(typedVal);
      boundSql += placeholderFor(engine, boundValues.length);
      previewSql += formatPreviewLiteral(typedVal);
    }

    i += advance;
  }

  return { boundSql, boundValues, previewSql };
}

/** Strips defaultValue from any sensitive parameter before persisting or exporting a template. */
export function sanitizeTemplateForStorage(template: ParameterizedSqlTemplate): ParameterizedSqlTemplate {
  return {
    ...template,
    params: template.params.map((p) =>
      isSensitiveParam(p)
        ? { ...p, sensitive: true, defaultValue: undefined }
        : p,
    ),
  };
}

export function loadParameterizedTemplates(): ParameterizedSqlTemplate[] {
  try {
    const raw = localStorage.getItem(TEMPLATES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function saveParameterizedTemplate(template: ParameterizedSqlTemplate): ParameterizedSqlTemplate[] {
  const clean = sanitizeTemplateForStorage(template);
  const next = [clean, ...loadParameterizedTemplates().filter((t) => t.id !== clean.id)];
  try {
    localStorage.setItem(TEMPLATES_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  return next;
}
