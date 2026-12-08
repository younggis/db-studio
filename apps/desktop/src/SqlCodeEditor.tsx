import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent as ReactMouseEvent, type RefObject } from "react";
import { createPortal } from "react-dom";
import { CheckSquare, Clipboard, Copy, Eraser, MessageSquareCode, Play, Scissors, Type, Wand2 } from "lucide-react";
import { copyTextWithFallback } from "./crash-guard";

const HIGHLIGHT_KEYWORDS = new Set([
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

interface HighlightSpan {
  type: "plain" | "keyword" | "function" | "string" | "ident" | "number" | "comment" | "operator";
  text: string;
}

function tokenizeForHighlight(source: string): HighlightSpan[] {
  const spans: HighlightSpan[] = [];
  let i = 0;
  const n = source.length;
  const push = (type: HighlightSpan["type"], text: string) => {
    const prev = spans[spans.length - 1];
    if (prev && prev.type === type) prev.text += text;
    else spans.push({ type, text });
  };

  while (i < n) {
    const ch = source[i]!;

    if (ch === "-" && source[i + 1] === "-") {
      let j = i + 2;
      while (j < n && source[j] !== "\n") j += 1;
      push("comment", source.slice(i, j));
      i = j;
      continue;
    }

    if (ch === "/" && source[i + 1] === "*") {
      let j = i + 2;
      while (j < n && !(source[j] === "*" && source[j + 1] === "/")) j += 1;
      j = Math.min(n, j + 2);
      push("comment", source.slice(i, j));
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
      push("string", source.slice(i, j));
      i = j;
      continue;
    }

    if (ch === '"' || ch === "`") {
      const q = ch;
      let j = i + 1;
      while (j < n) {
        if (source[j] === q && source[j + 1] === q) { j += 2; continue; }
        if (source[j] === q) { j += 1; break; }
        j += 1;
      }
      push("ident", source.slice(i, j));
      i = j;
      continue;
    }

    if (/[0-9]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[0-9.xXa-fA-F]/.test(source[j]!)) j += 1;
      push("number", source.slice(i, j));
      i = j;
      continue;
    }

    if (/[A-Za-z_]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[A-Za-z0-9_$]/.test(source[j]!)) j += 1;
      const word = source.slice(i, j);
      let k = j;
      while (k < n && (source[k] === " " || source[k] === "\t")) k += 1;
      const isCall = source[k] === "(";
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

    if (/[=<>!+\-*/%,;().:]/.test(ch)) {
      push("operator", ch);
      i += 1;
      continue;
    }

    push("plain", ch);
    i += 1;
  }

  return spans;
}

interface SqlCodeEditorProps {
  value: string;
  onChange: (next: string) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onRun?: () => void;
  onFormat?: () => void;
  placeholder?: string;
  ariaLabel?: string;
}

export default function SqlCodeEditor({
  value,
  onChange,
  textareaRef,
  onRun,
  onFormat,
  placeholder = "SELECT * FROM table",
  ariaLabel = "SQL 编辑器",
}: SqlCodeEditorProps) {
  const preRef = useRef<HTMLPreElement>(null);
  const gutterRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menuPos, setMenuPos] = useState<{ x: number; y: number } | null>(null);
  const [clampedPos, setClampedPos] = useState<{ left: number; top: number } | null>(null);

  const tokens = useMemo(() => tokenizeForHighlight(value), [value]);
  const lineCount = useMemo(() => {
    let count = 1;
    for (let i = 0; i < value.length; i += 1) {
      if (value[i] === "\n") count += 1;
    }
    return count;
  }, [value]);

  const syncScroll = () => {
    const el = textareaRef.current;
    if (!el) return;
    if (preRef.current) {
      preRef.current.scrollTop = el.scrollTop;
      preRef.current.scrollLeft = el.scrollLeft;
    }
    if (gutterRef.current) {
      gutterRef.current.scrollTop = el.scrollTop;
    }
  };

  useLayoutEffect(() => {
    if (!menuPos || !menuRef.current) {
      setClampedPos(null);
      return;
    }
    const rect = menuRef.current.getBoundingClientRect();
    setClampedPos({
      left: Math.max(4, Math.min(menuPos.x, window.innerWidth - rect.width - 4)),
      top: Math.max(4, Math.min(menuPos.y, window.innerHeight - rect.height - 4)),
    });
  }, [menuPos]);

  useEffect(() => {
    if (!menuPos) return;
    const close = () => setMenuPos(null);
    const onMouseDown = (event: MouseEvent) => {
      if (menuRef.current?.contains(event.target as Node)) return;
      if (event.button === 2) return;
      close();
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    document.addEventListener("mousedown", onMouseDown, true);
    document.addEventListener("keydown", onKeyDown);
    window.addEventListener("blur", close);
    window.addEventListener("db-studio:close-context-menus", close);
    return () => {
      document.removeEventListener("mousedown", onMouseDown, true);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("blur", close);
      window.removeEventListener("db-studio:close-context-menus", close);
    };
  }, [menuPos]);

  const applySelectionEdit = (
    nextText: string,
    selStart: number,
    selEnd: number,
  ) => {
    onChange(nextText);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (!el) return;
      el.focus();
      el.selectionStart = selStart;
      el.selectionEnd = selEnd;
    });
  };

  const indentLines = (unindent: boolean) => {
    const el = textareaRef.current;
    if (!el) return;
    const start = el.selectionStart ?? 0;
    const end = el.selectionEnd ?? start;
    const hasMultiline = value.slice(start, end).includes("\n");

    if (!unindent && !hasMultiline && start === end) {
      applySelectionEdit(`${value.slice(0, start)}  ${value.slice(end)}`, start + 2, start + 2);
      return;
    }

    const lineStart = value.lastIndexOf("\n", start - 1) + 1;
    const endPos = end > start && value[end - 1] === "\n" ? end - 1 : end;
    const nextNl = value.indexOf("\n", endPos);
    const lineEnd = nextNl < 0 ? value.length : nextNl;
    const block = value.slice(lineStart, lineEnd);
    const lines = block.split("\n");

    let firstDelta = 0;
    let totalDelta = 0;
    const updated = lines.map((line, index) => {
      if (unindent) {
        if (line.startsWith("  ")) {
          if (index === 0) firstDelta = -2;
          totalDelta -= 2;
          return line.slice(2);
        }
        if (line.startsWith("\t") || line.startsWith(" ")) {
          if (index === 0) firstDelta = -1;
          totalDelta -= 1;
          return line.slice(1);
        }
        return line;
      }
      if (index === 0) firstDelta = 2;
      totalDelta += 2;
      return `  ${line}`;
    });

    const nextText = `${value.slice(0, lineStart)}${updated.join("\n")}${value.slice(lineEnd)}`;
    const nextStart = Math.max(lineStart, start + firstDelta);
    const nextEnd = Math.max(nextStart, end + totalDelta);
    applySelectionEdit(nextText, nextStart, nextEnd);
  };

  const toggleLineComment = () => {
    const el = textareaRef.current;
    if (!el) return;
    const start = el.selectionStart ?? 0;
    const end = el.selectionEnd ?? start;
    const lineStart = value.lastIndexOf("\n", start - 1) + 1;
    const endPos = end > start && value[end - 1] === "\n" ? end - 1 : end;
    const nextNl = value.indexOf("\n", endPos);
    const lineEnd = nextNl < 0 ? value.length : nextNl;
    const lines = value.slice(lineStart, lineEnd).split("\n");
    const allCommented = lines.every((line) => line.trim() === "" || /^\s*--/.test(line));
    const updated = lines.map((line) => {
      if (line.trim() === "") return line;
      if (allCommented) return line.replace(/^(\s*)--\s?/, "$1");
      return `-- ${line}`;
    });
    const replaced = updated.join("\n");
    applySelectionEdit(
      `${value.slice(0, lineStart)}${replaced}${value.slice(lineEnd)}`,
      lineStart,
      lineStart + replaced.length,
    );
  };

  const transformSelectionCase = (mode: "upper" | "lower") => {
    const el = textareaRef.current;
    if (!el) return;
    const start = el.selectionStart ?? 0;
    const end = el.selectionEnd ?? start;
    if (end <= start) return;
    const target = value.slice(start, end);
    const transformed = mode === "upper" ? target.toUpperCase() : target.toLowerCase();
    applySelectionEdit(`${value.slice(0, start)}${transformed}${value.slice(end)}`, start, end);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      onRun?.();
      return;
    }
    if (
      ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === "f")
      || (event.shiftKey && event.altKey && event.key.toLowerCase() === "f")
    ) {
      event.preventDefault();
      onFormat?.();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.key === "/") {
      event.preventDefault();
      toggleLineComment();
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      indentLines(event.shiftKey);
      return;
    }
    if (event.key === "Enter" && !event.ctrlKey && !event.metaKey && !event.altKey) {
      const el = event.currentTarget;
      const start = el.selectionStart ?? 0;
      const end = el.selectionEnd ?? start;
      const lineStart = value.lastIndexOf("\n", start - 1) + 1;
      const currentLine = value.slice(lineStart, start);
      const indentMatch = /^([ \t]+)/.exec(currentLine);
      if (indentMatch) {
        event.preventDefault();
        const insertion = `\n${indentMatch[1]}`;
        applySelectionEdit(
          `${value.slice(0, start)}${insertion}${value.slice(end)}`,
          start + insertion.length,
          start + insertion.length,
        );
      }
    }
  };

  const handleContextMenu = (event: ReactMouseEvent<HTMLTextAreaElement>) => {
    event.preventDefault();
    event.stopPropagation();
    window.dispatchEvent(new CustomEvent("db-studio:close-context-menus"));
    setMenuPos({ x: event.clientX, y: event.clientY });
  };

  const el = textareaRef.current;
  const selStart = el?.selectionStart ?? 0;
  const selEnd = el?.selectionEnd ?? 0;
  const hasSelection = selEnd > selStart;
  const selectedText = hasSelection ? value.slice(selStart, selEnd) : "";

  return (
    <div className="wb-sql-code-host">
      <div ref={gutterRef} className="wb-sql-gutter" aria-hidden="true">
        {Array.from({ length: lineCount }, (_, index) => (
          <div key={index} className="wb-sql-line-num">{index + 1}</div>
        ))}
      </div>
      <div className="wb-sql-code-layer">
        <pre ref={preRef} className="wb-sql-highlight" aria-hidden="true">
          {tokens.map((span, index) => (
            span.type === "plain"
              ? span.text
              : <span key={index} className={`sql-tok-${span.type}`}>{span.text}</span>
          ))}
          {value.endsWith("\n") ? " " : ""}
        </pre>
        <textarea
          ref={textareaRef}
          className="wb-sql-input"
          value={value}
          onChange={(event) => onChange(event.target.value)}
          onScroll={syncScroll}
          onKeyDown={handleKeyDown}
          onContextMenu={handleContextMenu}
          spellCheck={false}
          autoCapitalize="off"
          autoComplete="off"
          autoCorrect="off"
          wrap="off"
          placeholder={placeholder}
          aria-label={ariaLabel}
        />
      </div>
      {menuPos && createPortal(
        <div
          ref={menuRef}
          className="wb-result-context-menu"
          role="menu"
          style={{
            position: "fixed",
            left: clampedPos?.left ?? menuPos.x,
            top: clampedPos?.top ?? menuPos.y,
            zIndex: 3200,
            border: "1px solid var(--wb-border, #d8dee6)",
            borderRadius: 6,
            boxShadow: "0 6px 20px rgba(15, 23, 42, 0.16)",
          }}
        >
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!value.trim()}
            onClick={() => { setMenuPos(null); onRun?.(); }}
          >
            <span className="wb-result-context-icon"><Play size={13} /></span>
            <span className="wb-result-context-label">{hasSelection ? "运行已选择的 SQL" : "运行 SQL"}</span>
            <span className="wb-result-context-shortcut">Ctrl+Enter</span>
          </button>
          <div className="wb-result-context-divider" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!value.trim()}
            onClick={() => { setMenuPos(null); onFormat?.(); }}
          >
            <span className="wb-result-context-icon"><Wand2 size={13} /></span>
            <span className="wb-result-context-label">{hasSelection ? "美化选中 SQL" : "美化 / 格式化 SQL"}</span>
            <span className="wb-result-context-shortcut">Ctrl+Shift+F</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            onClick={() => { setMenuPos(null); toggleLineComment(); }}
          >
            <span className="wb-result-context-icon"><MessageSquareCode size={13} /></span>
            <span className="wb-result-context-label">注释 / 取消注释</span>
            <span className="wb-result-context-shortcut">Ctrl+/</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!hasSelection}
            onClick={() => { setMenuPos(null); transformSelectionCase("upper"); }}
          >
            <span className="wb-result-context-icon"><Type size={13} /></span>
            <span className="wb-result-context-label">选中转为大写</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!hasSelection}
            onClick={() => { setMenuPos(null); transformSelectionCase("lower"); }}
          >
            <span className="wb-result-context-icon"><Type size={13} /></span>
            <span className="wb-result-context-label">选中转为小写</span>
          </button>
          <div className="wb-result-context-divider" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!hasSelection}
            onClick={() => {
              setMenuPos(null);
              void copyTextWithFallback(selectedText);
              applySelectionEdit(`${value.slice(0, selStart)}${value.slice(selEnd)}`, selStart, selStart);
            }}
          >
            <span className="wb-result-context-icon"><Scissors size={13} /></span>
            <span className="wb-result-context-label">剪切</span>
            <span className="wb-result-context-shortcut">Ctrl+X</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!hasSelection}
            onClick={() => {
              setMenuPos(null);
              void copyTextWithFallback(selectedText);
            }}
          >
            <span className="wb-result-context-icon"><Copy size={13} /></span>
            <span className="wb-result-context-label">复制</span>
            <span className="wb-result-context-shortcut">Ctrl+C</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            onClick={() => {
              setMenuPos(null);
              void navigator.clipboard?.readText?.().then((clip) => {
                if (typeof clip !== "string") return;
                applySelectionEdit(`${value.slice(0, selStart)}${clip}${value.slice(selEnd)}`, selStart + clip.length, selStart + clip.length);
              }).catch(() => {
                textareaRef.current?.focus();
                document.execCommand("paste");
              });
            }}
          >
            <span className="wb-result-context-icon"><Clipboard size={13} /></span>
            <span className="wb-result-context-label">粘贴</span>
            <span className="wb-result-context-shortcut">Ctrl+V</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!value.length}
            onClick={() => {
              setMenuPos(null);
              const target = textareaRef.current;
              if (!target) return;
              target.focus();
              target.selectionStart = 0;
              target.selectionEnd = value.length;
            }}
          >
            <span className="wb-result-context-icon"><CheckSquare size={13} /></span>
            <span className="wb-result-context-label">全选</span>
            <span className="wb-result-context-shortcut">Ctrl+A</span>
          </button>
          <div className="wb-result-context-divider" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="wb-result-context-item"
            disabled={!value.length}
            onClick={() => {
              setMenuPos(null);
              applySelectionEdit("", 0, 0);
            }}
          >
            <span className="wb-result-context-icon"><Eraser size={13} /></span>
            <span className="wb-result-context-label">清空编辑器</span>
          </button>
        </div>,
        document.body,
      )}
    </div>
  );
}
