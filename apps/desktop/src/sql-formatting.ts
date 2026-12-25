import type { DatabaseEngine } from "@db-studio/shared";

const MAJOR_CLAUSES = [
  "SELECT DISTINCT",
  "SELECT",
  "FROM",
  "LEFT OUTER JOIN",
  "RIGHT OUTER JOIN",
  "FULL OUTER JOIN",
  "LEFT JOIN",
  "RIGHT JOIN",
  "INNER JOIN",
  "FULL JOIN",
  "CROSS JOIN",
  "JOIN",
  "WHERE",
  "GROUP BY",
  "ORDER BY",
  "HAVING",
  "LIMIT",
  "OFFSET",
  "FETCH FIRST",
  "UNION ALL",
  "UNION",
  "INTERSECT",
  "EXCEPT",
  "INSERT INTO",
  "VALUES",
  "UPDATE",
  "SET",
  "DELETE FROM",
  "RETURNING",
  "ON CONFLICT",
  "WITH RECURSIVE",
  "WITH",
];

const CYPHER_CLAUSES = [
  "MATCH", "OPTIONAL MATCH", "WHERE", "WITH", "UNWIND", "RETURN", "ORDER BY",
  "SKIP", "LIMIT", "CREATE", "MERGE", "DELETE", "DETACH DELETE", "SET", "REMOVE",
  "CALL", "YIELD", "UNION", "FOREACH",
];

const CYPHER_KEYWORDS = new Set([
  "MATCH", "OPTIONAL", "WHERE", "RETURN", "WITH", "AS", "AND", "OR", "NOT", "IN",
  "IS", "NULL", "TRUE", "FALSE", "ORDER", "BY", "ASC", "DESC", "SKIP", "LIMIT",
  "CREATE", "MERGE", "ON", "SET", "REMOVE", "DELETE", "DETACH", "UNWIND", "CALL",
  "YIELD", "DISTINCT", "CASE", "WHEN", "THEN", "ELSE", "END", "UNION", "USING",
]);

const INDENTED_CLAUSES = new Set(["AND", "OR", "ON", "WHEN", "ELSE"]);

const SQL_KEYWORDS = new Set([
  "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "IN", "IS", "NULL", "AS", "ON",
  "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "FULL", "CROSS", "UNION", "ALL",
  "INTERSECT", "EXCEPT", "GROUP", "BY", "ORDER", "ASC", "DESC", "NULLS", "FIRST",
  "LAST", "HAVING", "LIMIT", "OFFSET", "FETCH", "NEXT", "ROWS", "ONLY", "TOP",
  "DISTINCT", "INTO", "INSERT", "VALUES", "UPDATE", "SET", "DELETE", "CREATE",
  "ALTER", "DROP", "TABLE", "VIEW", "INDEX", "SCHEMA", "DATABASE", "TRUNCATE",
  "IF", "EXISTS", "CASCADE", "RESTRICT", "PRIMARY", "KEY", "FOREIGN", "REFERENCES",
  "UNIQUE", "CHECK", "DEFAULT", "CONSTRAINT", "ADD", "COLUMN", "RENAME", "TO",
  "WITH", "RECURSIVE", "CASE", "WHEN", "THEN", "ELSE", "END", "BETWEEN", "LIKE",
  "ILIKE", "SIMILAR", "CAST", "TRUE", "FALSE", "OVER", "PARTITION", "WINDOW",
  "RETURNING", "CONFLICT", "DO", "NOTHING", "USING", "EXPLAIN", "ANALYZE",
  "BEGIN", "COMMIT", "ROLLBACK", "GRANT", "REVOKE",
]);

interface SqlToken {
  type: "comment" | "string" | "ident" | "word" | "symbol" | "whitespace";
  value: string;
}

function scanSqlTokens(source: string): SqlToken[] {
  const tokens: SqlToken[] = [];
  let i = 0;
  const n = source.length;
  while (i < n) {
    const ch = source[i]!;
    if (/\s/.test(ch)) {
      let j = i + 1;
      while (j < n && /\s/.test(source[j]!)) j += 1;
      tokens.push({ type: "whitespace", value: source.slice(i, j) });
      i = j;
      continue;
    }
    if ((ch === "-" && source[i + 1] === "-") || (ch === "/" && source[i + 1] === "/")) {
      let j = i + 2;
      while (j < n && source[j] !== "\n") j += 1;
      tokens.push({ type: "comment", value: source.slice(i, j) });
      i = j;
      continue;
    }
    if (ch === "/" && source[i + 1] === "*") {
      let j = i + 2;
      while (j < n && !(source[j] === "*" && source[j + 1] === "/")) j += 1;
      j = Math.min(n, j + 2);
      tokens.push({ type: "comment", value: source.slice(i, j) });
      i = j;
      continue;
    }
    if (ch === "'") {
      let j = i + 1;
      while (j < n) {
        if (source[j] === "'" && source[j + 1] === "'") { j += 2; continue; }
        if (source[j] === "'") { j += 1; break; }
        j += 1;
      }
      tokens.push({ type: "string", value: source.slice(i, j) });
      i = j;
      continue;
    }
    if (ch === '"' || ch === "`") {
      const quote = ch;
      let j = i + 1;
      while (j < n) {
        if (source[j] === quote && source[j + 1] === quote) { j += 2; continue; }
        if (source[j] === quote) { j += 1; break; }
        j += 1;
      }
      tokens.push({ type: "ident", value: source.slice(i, j) });
      i = j;
      continue;
    }
    if (/[A-Za-z_]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[A-Za-z0-9_$]/.test(source[j]!)) j += 1;
      tokens.push({ type: "word", value: source.slice(i, j) });
      i = j;
      continue;
    }
    if (/[0-9]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[0-9.xXa-fA-F]/.test(source[j]!)) j += 1;
      tokens.push({ type: "ident", value: source.slice(i, j) });
      i = j;
      continue;
    }
    // Two-character operators
    const pair = source.slice(i, i + 2);
    if (["<>", "!=", "<=", ">=", "||", "::", "->"].includes(pair)) {
      tokens.push({ type: "symbol", value: pair });
      i += 2;
      continue;
    }
    tokens.push({ type: "symbol", value: ch });
    i += 1;
  }
  return tokens;
}

/** Navicat-style SQL formatter that preserves string literals and comments. */
export function formatSqlDocument(source: string, engine?: DatabaseEngine): string {
  const trimmed = source.trim();
  if (!trimmed) return "";
  const clauses = engine === "neo4j" ? CYPHER_CLAUSES : MAJOR_CLAUSES;
  const keywords = engine === "neo4j" ? CYPHER_KEYWORDS : SQL_KEYWORDS;

  const rawTokens = scanSqlTokens(trimmed).filter((t) => t.type !== "whitespace");
  if (rawTokens.length === 0) return "";

  const out: string[] = [];
  let parenDepth = 0;
  let inSelectList = false;

  const pushSpace = () => {
    const last = out[out.length - 1];
    if (!last || last.endsWith("\n") || last.endsWith(" ") || last.endsWith("(") || last.endsWith(".") || last.endsWith("::")) return;
    out.push(" ");
  };

  const pushNewline = (indent = 0) => {
    while (out.length > 0 && out[out.length - 1] === " ") out.pop();
    if (out.length > 0 && !out[out.length - 1]!.endsWith("\n")) out.push("\n");
    if (indent > 0) out.push("  ".repeat(indent));
  };

  const matchClauseAt = (index: number): { clause: string; consumed: number } | null => {
    for (const clause of clauses) {
      const parts = clause.split(" ");
      if (index + parts.length > rawTokens.length) continue;
      let ok = true;
      for (let k = 0; k < parts.length; k += 1) {
        const tok = rawTokens[index + k]!;
        if (tok.type !== "word" || tok.value.toUpperCase() !== parts[k]) {
          ok = false;
          break;
        }
      }
      if (ok) return { clause, consumed: parts.length };
    }
    return null;
  };

  for (let i = 0; i < rawTokens.length;) {
    const token = rawTokens[i]!;

    if (token.type === "comment") {
      if (out.length > 0 && !out[out.length - 1]!.endsWith("\n")) pushSpace();
      out.push(token.value);
      if (token.value.startsWith("--") || token.value.startsWith("//")) pushNewline(parenDepth);
      i += 1;
      continue;
    }

    if (token.type === "symbol") {
      if (token.value === "(") {
        const prev = rawTokens[i - 1];
        const isFunctionCall = prev?.type === "word" && !keywords.has(prev.value.toUpperCase());
        if (!isFunctionCall) pushSpace();
        out.push("(");
        parenDepth += 1;
      } else if (token.value === ")") {
        parenDepth = Math.max(0, parenDepth - 1);
        while (out.length > 0 && out[out.length - 1] === " ") out.pop();
        out.push(")");
      } else if (token.value === ",") {
        while (out.length > 0 && out[out.length - 1] === " ") out.pop();
        out.push(",");
        if (parenDepth === 0 && inSelectList) {
          pushNewline(1);
        } else {
          out.push(" ");
        }
      } else if (token.value === ";") {
        while (out.length > 0 && out[out.length - 1] === " ") out.pop();
        out.push(";");
        inSelectList = false;
        if (i < rawTokens.length - 1) out.push("\n\n");
      } else if (token.value === "." || token.value === "::") {
        while (out.length > 0 && out[out.length - 1] === " ") out.pop();
        out.push(token.value);
      } else {
        pushSpace();
        out.push(token.value);
      }
      i += 1;
      continue;
    }

    if (token.type === "word") {
      const upper = token.value.toUpperCase();
      if (parenDepth === 0) {
        const major = matchClauseAt(i);
        if (major) {
          if (out.length > 0) pushNewline(0);
          out.push(major.clause);
          inSelectList = engine !== "neo4j" && (major.clause === "SELECT" || major.clause === "SELECT DISTINCT");
          if (inSelectList) pushNewline(1);
          i += major.consumed;
          continue;
        }
        if (INDENTED_CLAUSES.has(upper)) {
          pushNewline(1);
          out.push(upper);
          i += 1;
          continue;
        }
      }
      pushSpace();
      const next = rawTokens[i + 1];
      const isFunctionCall = next?.type === "symbol" && next.value === "(";
      out.push(!isFunctionCall && keywords.has(upper) ? upper : token.value);
      i += 1;
      continue;
    }

    pushSpace();
    out.push(token.value);
    i += 1;
  }

  return out.join("").replace(/[ \t]+\n/g, "\n").trim();
}

export function sqlFormattingLanguage(engine?: DatabaseEngine): string {
  return engine === "postgres" ? "PostgreSQL"
    : engine === "sqlite" ? "SQLite"
    : engine === "mysql" || engine === "mariadb" ? "MySQL"
    : engine === "sqlserver" ? "SQL Server"
    : engine === "oracle" ? "Oracle"
    : engine === "neo4j" ? "Neo4j Cypher"
      : engine ?? "SQL";
}
