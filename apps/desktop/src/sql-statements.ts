/**
 * Split a SQL script into individual executable statements while respecting:
 * - Single-quoted strings ('...' with '' and \' escapes)
 * - Double-quoted identifiers ("..." with "" escapes)
 * - Backtick identifiers (`...` with `` escapes)
 * - PostgreSQL dollar-quoted strings ($$...$$ and $tag$...$tag$)
 * - Line comments (-- ... and # ...)
 * - Block comments (/* ... * /, including nested block comments)
 *
 * Pure comment-only fragments (with no SQL tokens) are omitted.
 */
export function splitSqlStatements(sql: string): string[] {
  const statements: string[] = [];
  let start = 0;
  let hasCodeToken = false;
  let quote: "'" | '"' | "`" | null = null;
  let dollarTag: string | null = null;
  let lineComment = false;
  let blockCommentDepth = 0;

  const pushSlice = (end: number) => {
    if (!hasCodeToken) return;
    const text = sql.slice(start, end).trim();
    if (text) statements.push(text);
  };

  for (let i = 0; i < sql.length; i++) {
    const ch = sql[i]!;
    const next = sql[i + 1];

    if (lineComment) {
      if (ch === "\n") lineComment = false;
      continue;
    }

    if (blockCommentDepth > 0) {
      if (ch === "/" && next === "*") {
        blockCommentDepth++;
        i++;
      } else if (ch === "*" && next === "/") {
        blockCommentDepth--;
        i++;
      }
      continue;
    }

    if (dollarTag !== null) {
      if (ch === "$" && sql.startsWith(dollarTag, i)) {
        i += dollarTag.length - 1;
        dollarTag = null;
      }
      continue;
    }

    if (quote !== null) {
      if (ch === "\\" && quote === "'" && next !== undefined) {
        i++;
        continue;
      }
      if (ch === quote) {
        if (next === quote) {
          i++;
          continue;
        }
        quote = null;
      }
      continue;
    }

    // Comments
    if (ch === "-" && next === "-") {
      lineComment = true;
      i++;
      continue;
    }
    if (ch === "/" && next === "*") {
      blockCommentDepth = 1;
      i++;
      continue;
    }

    // PostgreSQL dollar-quoted string: $$ or $tag$
    if (ch === "$") {
      const match = /^\$([A-Za-z_][A-Za-z0-9_]*)?\$/.exec(sql.slice(i));
      if (match) {
        dollarTag = match[0];
        hasCodeToken = true;
        i += dollarTag.length - 1;
        continue;
      }
    }

    // Quotes
    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
      hasCodeToken = true;
      continue;
    }

    // Top-level statement delimiter
    if (ch === ";") {
      pushSlice(i);
      start = i + 1;
      hasCodeToken = false;
      continue;
    }

    if (!/\s/.test(ch)) {
      hasCodeToken = true;
    }
  }

  pushSlice(sql.length);
  return statements;
}

/** Build a compact one-line preview of a SQL statement for result tab tooltips. */
export function summarizeSqlStatement(sql: string, maxLength = 120): string {
  const collapsed = sql.replace(/\s+/g, " ").trim();
  if (collapsed.length <= maxLength) return collapsed;
  return `${collapsed.slice(0, maxLength - 1)}…`;
}
