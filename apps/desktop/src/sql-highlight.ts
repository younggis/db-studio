// Incremental, line-cached SQL syntax tokenizer for SqlCodeEditor.
//
// Keying the per-render line cache by `${startState}\0${line}` gives O(1) reuse
// for every unchanged line even when lines are inserted or deleted above, while
// accurately propagating multi-line block comments and quoted literals.

export const HIGHLIGHT_MAX_CHARS = 50_000;

export const HIGHLIGHT_KEYWORDS = new Set([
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
  "BEGIN", "COMMIT", "ROLLBACK", "GRANT", "REVOKE", "REPLACE", "TEMP", "TEMPORARY",
  "MATERIALIZED", "SEQUENCE", "FUNCTION", "PROCEDURE", "TRIGGER", "EXTENSION",
  "INT", "INTEGER", "BIGINT", "SMALLINT", "NUMERIC", "DECIMAL", "REAL", "DOUBLE",
  "PRECISION", "FLOAT", "BOOLEAN", "BOOL", "VARCHAR", "CHAR", "TEXT", "DATE",
  "TIME", "TIMESTAMP", "TIMESTAMPTZ", "JSON", "JSONB", "BYTEA", "UUID", "GEOMETRY",
  "GEOGRAPHY",
]);

export interface HighlightSpan {
  type: "plain" | "keyword" | "function" | "string" | "ident" | "number" | "comment" | "operator";
  text: string;
}

/** Multi-line lexical state carried across line boundaries. */
export const enum LexState {
  Normal = 0,
  BlockComment = 1,
  SingleQuote = 2,
  DoubleQuote = 3,
  Backtick = 4,
}

export interface HighlightLineEntry {
  spans: HighlightSpan[];
  endState: LexState;
}

export interface HighlightLineCache {
  lines: HighlightLineEntry[];
  /** Lookup map built from this pass so the next pass reuses unchanged lines in O(1). */
  byKey: Map<string, HighlightLineEntry>;
}

function isDigit(code: number): boolean {
  return code >= 48 && code <= 57; // 0-9
}

function isNumberCont(code: number): boolean {
  return (
    (code >= 48 && code <= 57) // 0-9
    || code === 46 // .
    || code === 120 || code === 88 // x, X
    || (code >= 97 && code <= 102) // a-f
    || (code >= 65 && code <= 70) // A-F
  );
}

function isIdentStart(code: number): boolean {
  return (
    (code >= 65 && code <= 90) // A-Z
    || (code >= 97 && code <= 122) // a-z
    || code === 95 // _
  );
}

function isIdentPart(code: number): boolean {
  return isIdentStart(code) || isDigit(code) || code === 36; // $
}

function isOperator(code: number): boolean {
  switch (code) {
    case 61: // =
    case 60: // <
    case 62: // >
    case 33: // !
    case 43: // +
    case 45: // -
    case 42: // *
    case 47: // /
    case 37: // %
    case 44: // ,
    case 59: // ;
    case 40: // (
    case 41: // )
    case 46: // .
    case 58: // :
      return true;
    default:
      return false;
  }
}

export function tokenizeSqlLine(line: string, startState: LexState): HighlightLineEntry {
  const spans: HighlightSpan[] = [];
  const n = line.length;
  let i = 0;
  let state = startState;

  const push = (type: HighlightSpan["type"], text: string) => {
    if (!text) return;
    const prev = spans[spans.length - 1];
    if (prev && prev.type === type) prev.text += text;
    else spans.push({ type, text });
  };

  while (i < n) {
    if (state === LexState.BlockComment) {
      const end = line.indexOf("*/", i);
      if (end < 0) {
        push("comment", line.slice(i));
        i = n;
      } else {
        push("comment", line.slice(i, end + 2));
        i = end + 2;
        state = LexState.Normal;
      }
      continue;
    }

    if (state === LexState.SingleQuote || state === LexState.DoubleQuote || state === LexState.Backtick) {
      const quoteChar = state === LexState.SingleQuote ? "'" : state === LexState.DoubleQuote ? '"' : "`";
      const tokenType = state === LexState.SingleQuote ? "string" : "ident";
      let j = i;
      let closed = false;
      while (j < n) {
        if (line[j] === quoteChar) {
          if (line[j + 1] === quoteChar) {
            j += 2;
            continue;
          }
          j += 1;
          closed = true;
          break;
        }
        j += 1;
      }
      push(tokenType, line.slice(i, j));
      i = j;
      if (closed) state = LexState.Normal;
      continue;
    }

    const code = line.charCodeAt(i);

    // Line comment --
    if (code === 45 && line.charCodeAt(i + 1) === 45) {
      push("comment", line.slice(i));
      i = n;
      continue;
    }

    // Block comment /*
    if (code === 47 && line.charCodeAt(i + 1) === 42) {
      const end = line.indexOf("*/", i + 2);
      if (end < 0) {
        push("comment", line.slice(i));
        i = n;
        state = LexState.BlockComment;
      } else {
        push("comment", line.slice(i, end + 2));
        i = end + 2;
      }
      continue;
    }

    // Single-quoted string
    if (code === 39) {
      let j = i + 1;
      let closed = false;
      while (j < n) {
        if (line.charCodeAt(j) === 39) {
          if (line.charCodeAt(j + 1) === 39) { j += 2; continue; }
          j += 1;
          closed = true;
          break;
        }
        j += 1;
      }
      push("string", line.slice(i, j));
      i = j;
      if (!closed) state = LexState.SingleQuote;
      continue;
    }

    // Double-quoted or backtick identifier
    if (code === 34 || code === 96) {
      let j = i + 1;
      let closed = false;
      while (j < n) {
        if (line.charCodeAt(j) === code) {
          if (line.charCodeAt(j + 1) === code) { j += 2; continue; }
          j += 1;
          closed = true;
          break;
        }
        j += 1;
      }
      push("ident", line.slice(i, j));
      i = j;
      if (!closed) state = code === 34 ? LexState.DoubleQuote : LexState.Backtick;
      continue;
    }

    // Number
    if (isDigit(code)) {
      let j = i + 1;
      while (j < n && isNumberCont(line.charCodeAt(j))) j += 1;
      push("number", line.slice(i, j));
      i = j;
      continue;
    }

    // Word / keyword / function call
    if (isIdentStart(code)) {
      let j = i + 1;
      while (j < n && isIdentPart(line.charCodeAt(j))) j += 1;
      const word = line.slice(i, j);
      let k = j;
      while (k < n && (line.charCodeAt(k) === 32 || line.charCodeAt(k) === 9)) k += 1;
      const isCall = line.charCodeAt(k) === 40; // '('
      const upper = word.toUpperCase();
      if (isCall && !HIGHLIGHT_KEYWORDS.has(upper)) {
        push("function", word);
      } else if (HIGHLIGHT_KEYWORDS.has(upper)) {
        push("keyword", word);
      } else {
        push("plain", word);
      }
      i = j;
      continue;
    }

    // Operator
    if (isOperator(code)) {
      push("operator", line[i]!);
      i += 1;
      continue;
    }

    // Plain run (batch consecutive plain chars to avoid per-char slice/concat)
    let j = i + 1;
    while (j < n) {
      const next = line.charCodeAt(j);
      if (
        next === 45 || next === 47 || next === 39 || next === 34 || next === 96
        || isDigit(next) || isIdentStart(next) || isOperator(next)
      ) {
        break;
      }
      j += 1;
    }
    push("plain", line.slice(i, j));
    i = j;
  }

  return { spans, endState: state };
}

export function tokenizeSqlIncremental(
  source: string,
  prevCache: HighlightLineCache | null,
): HighlightLineCache {
  const normalized = source.includes("\r") ? source.replace(/\r\n?/g, "\n") : source;
  if (normalized.length > HIGHLIGHT_MAX_CHARS) {
    return {
      lines: [{ spans: [{ type: "plain", text: normalized }], endState: LexState.Normal }],
      byKey: new Map(),
    };
  }
  const rawLines = normalized.split("\n");
  const prevByKey = prevCache?.byKey;
  const nextByKey = new Map<string, HighlightLineEntry>();
  const lines: HighlightLineEntry[] = new Array(rawLines.length);
  let state: LexState = LexState.Normal;

  for (let index = 0; index < rawLines.length; index++) {
    const text = rawLines[index]!;
    const key: string = `${state}\0${text}`;
    let entry: HighlightLineEntry | undefined = prevByKey?.get(key) ?? nextByKey.get(key);
    if (!entry) {
      entry = tokenizeSqlLine(text, state);
    }
    nextByKey.set(key, entry);
    lines[index] = entry;
    state = entry.endState;
  }

  return { lines, byKey: nextByKey };
}
