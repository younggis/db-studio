import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent as ReactMouseEvent, type RefObject } from "react";
import { createPortal } from "react-dom";
import { CheckSquare, ChevronDown, ChevronUp, Clipboard, Copy, Eraser, MessageSquareCode, Play, Replace, Scissors, Search, Type, Wand2, X } from "lucide-react";
import { copyTextWithFallback } from "./crash-guard";
import { buildCompletionIndex, queryCompletionIndex, type SqlCompletionSuggestion } from "./sql-completion";

export type { SqlCompletionSuggestion };

const HIGHLIGHT_MAX_CHARS = 50_000;
const DRAFT_SYNC_DEBOUNCE_MS = 150;
const COMPLETION_DEBOUNCE_MS = 120;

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
  if (source.length > HIGHLIGHT_MAX_CHARS) {
    return [{ type: "plain", text: source }];
  }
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

const COMMON_SPATIAL_FUNCTIONS = [
  "ST_Area", "ST_AsGeoJSON", "ST_AsMVT", "ST_AsMVTGeom", "ST_AsText", "ST_Buffer",
  "ST_Centroid", "ST_Collect", "ST_Contains", "ST_Difference", "ST_Distance",
  "ST_Dump", "ST_DumpPoints", "ST_DWithin", "ST_Envelope", "ST_Extent",
  "ST_GeomFromGeoJSON", "ST_GeomFromText", "ST_Intersection", "ST_Intersects",
  "ST_IsValid", "ST_Length", "ST_LineMerge", "ST_MakePoint", "ST_MakeValid",
  "ST_Multi", "ST_Segmentize", "ST_SetSRID", "ST_Simplify",
  "ST_SimplifyPreserveTopology", "ST_SRID", "ST_TileEnvelope", "ST_Touches",
  "ST_Transform", "ST_Union", "ST_Within",
];

const STATIC_COMPLETION_ITEMS: SqlCompletionSuggestion[] = [
  ...COMMON_SPATIAL_FUNCTIONS.map((fn) => ({ label: fn, kind: "function" as const, detail: "PostGIS" })),
  ...Array.from(HIGHLIGHT_KEYWORDS, (kw) => ({ label: kw, kind: "keyword" as const })),
];

const COMPLETION_KIND_LABEL: Record<SqlCompletionSuggestion["kind"], string> = {
  table: "表",
  column: "列",
  function: "函数",
  keyword: "关键字",
};

interface SqlCodeEditorProps {
  value: string;
  onChange: (next: string) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onRun?: () => void;
  onFormat?: () => void;
  onSave?: () => void;
  completionItems?: SqlCompletionSuggestion[];
  placeholder?: string;
  ariaLabel?: string;
}

export default function SqlCodeEditor({
  value: propValue,
  onChange,
  textareaRef,
  onRun,
  onFormat,
  onSave,
  completionItems = [],
  placeholder = "SELECT * FROM table",
  ariaLabel = "SQL 编辑器",
}: SqlCodeEditorProps) {
  const preRef = useRef<HTMLPreElement>(null);
  const gutterRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const pointerMayBeHiddenRef = useRef(true);
  const cursorWakeRafRef = useRef<number | null>(null);
  const [value, setValue] = useState(propValue);
  const valueRef = useRef(propValue);
  const lastSyncedRef = useRef(propValue);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const syncTimerRef = useRef<number | null>(null);
  const completionTimerRef = useRef<number | null>(null);
  const [menuPos, setMenuPos] = useState<{ x: number; y: number } | null>(null);
  const [clampedPos, setClampedPos] = useState<{ left: number; top: number } | null>(null);
  const [findOpen, setFindOpen] = useState(false);
  const [replaceOpen, setReplaceOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [activeMatchIndex, setActiveMatchIndex] = useState(0);
  const [completionState, setCompletionState] = useState<{
    prefix: string;
    startOffset: number;
    endOffset: number;
    top: number;
    left: number;
    selectedIndex: number;
  } | null>(null);

  const flushDraft = () => {
    if (syncTimerRef.current !== null) {
      window.clearTimeout(syncTimerRef.current);
      syncTimerRef.current = null;
    }
    if (valueRef.current !== lastSyncedRef.current) {
      lastSyncedRef.current = valueRef.current;
      onChangeRef.current(valueRef.current);
    }
  };

  const commitValue = (next: string, immediate = false) => {
    valueRef.current = next;
    setValue(next);
    if (syncTimerRef.current !== null) {
      window.clearTimeout(syncTimerRef.current);
      syncTimerRef.current = null;
    }
    if (immediate) {
      lastSyncedRef.current = next;
      onChangeRef.current(next);
      return;
    }
    syncTimerRef.current = window.setTimeout(() => {
      syncTimerRef.current = null;
      if (valueRef.current !== lastSyncedRef.current) {
        lastSyncedRef.current = valueRef.current;
        onChangeRef.current(valueRef.current);
      }
    }, DRAFT_SYNC_DEBOUNCE_MS);
  };

  // Sync external updates (tab switches, opening files, formatting, AI insert) into local draft.
  useEffect(() => {
    if (propValue !== lastSyncedRef.current) {
      if (syncTimerRef.current !== null) {
        window.clearTimeout(syncTimerRef.current);
        syncTimerRef.current = null;
      }
      lastSyncedRef.current = propValue;
      valueRef.current = propValue;
      setValue(propValue);
    }
    pointerMayBeHiddenRef.current = true;
  }, [propValue]);

  useEffect(() => () => {
    if (cursorWakeRafRef.current !== null) {
      cancelAnimationFrame(cursorWakeRafRef.current);
      cursorWakeRafRef.current = null;
    }
    if (completionTimerRef.current !== null) {
      window.clearTimeout(completionTimerRef.current);
      completionTimerRef.current = null;
    }
    if (syncTimerRef.current !== null) {
      window.clearTimeout(syncTimerRef.current);
      syncTimerRef.current = null;
    }
    if (valueRef.current !== lastSyncedRef.current) {
      lastSyncedRef.current = valueRef.current;
      onChangeRef.current(valueRef.current);
    }
  }, []);

  const tokens = useMemo(() => tokenizeForHighlight(value), [value]);

  const completionIndex = useMemo(
    () => buildCompletionIndex(completionItems, STATIC_COMPLETION_ITEMS),
    [completionItems],
  );

  const completionMatches = useMemo<SqlCompletionSuggestion[]>(() => {
    if (!completionState) return [];
    return queryCompletionIndex(completionIndex, completionState.prefix, 8);
  }, [completionState, completionIndex]);

  const findMatches = useMemo<Array<{ start: number; end: number }>>(() => {
    if (!findOpen || !findQuery) return [];
    const haystack = caseSensitive ? value : value.toLowerCase();
    const needle = caseSensitive ? findQuery : findQuery.toLowerCase();
    if (!needle) return [];
    const matches: Array<{ start: number; end: number }> = [];
    let from = 0;
    while (from <= haystack.length - needle.length) {
      const idx = haystack.indexOf(needle, from);
      if (idx < 0) break;
      matches.push({ start: idx, end: idx + needle.length });
      from = idx + Math.max(1, needle.length);
      if (matches.length >= 2000) break;
    }
    return matches;
  }, [findOpen, findQuery, caseSensitive, value]);

  const jumpToMatch = (index: number) => {
    if (!findMatches.length) return;
    const wrapped = ((index % findMatches.length) + findMatches.length) % findMatches.length;
    setActiveMatchIndex(wrapped);
    const match = findMatches[wrapped]!;
    const el = textareaRef.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(match.start, match.end);
    const lineIdx = value.slice(0, match.start).split("\n").length - 1;
    const lineHeight = 20;
    el.scrollTop = Math.max(0, lineIdx * lineHeight - el.clientHeight / 3);
    syncScroll();
  };

  const replaceCurrentMatch = () => {
    if (!findMatches.length) return;
    const idx = Math.min(activeMatchIndex, findMatches.length - 1);
    const match = findMatches[idx]!;
    const next = `${value.slice(0, match.start)}${replaceText}${value.slice(match.end)}`;
    applySelectionEdit(next, match.start, match.start + replaceText.length);
  };

  const replaceAllMatches = () => {
    if (!findMatches.length) return;
    let out = "";
    let cursor = 0;
    for (const match of findMatches) {
      out += value.slice(cursor, match.start) + replaceText;
      cursor = match.end;
    }
    out += value.slice(cursor);
    commitValue(out, true);
    setActiveMatchIndex(0);
  };

  const updateCompletionFromCaret = (text: string, caret: number, force = false) => {
    const before = text.slice(0, caret);
    const match = /([A-Za-z_][A-Za-z0-9_$]*)$/.exec(before);
    const prefix = match?.[1] ?? "";
    const afterDot = before.endsWith(".");
    if (!force && !afterDot && prefix.length < 2) {
      setCompletionState(null);
      return;
    }
    const el = textareaRef.current;
    const linesBefore = before.split("\n");
    const row = linesBefore.length - 1;
    const col = linesBefore[linesBefore.length - 1]?.length ?? 0;
    const lineHeight = 20;
    const charWidth = 7.4;
    const rawTop = (row + 1) * lineHeight + 10 - (el?.scrollTop ?? 0);
    const rawLeft = 42 + col * charWidth + 10 - (el?.scrollLeft ?? 0);
    const hostHeight = el?.clientHeight ?? 240;
    const hostWidth = (el?.clientWidth ?? 500) + 42;
    setCompletionState({
      prefix,
      startOffset: caret - prefix.length,
      endOffset: caret,
      top: Math.max(8, Math.min(rawTop, Math.max(8, hostHeight - 190))),
      left: Math.max(46, Math.min(rawLeft, Math.max(46, hostWidth - 250))),
      selectedIndex: 0,
    });
  };

  const scheduleCompletionFromCaret = (text: string, caret: number) => {
    if (completionTimerRef.current !== null) {
      window.clearTimeout(completionTimerRef.current);
      completionTimerRef.current = null;
    }
    const before = text.slice(0, caret);
    const afterDot = before.endsWith(".");
    const match = /([A-Za-z_][A-Za-z0-9_$]*)$/.exec(before);
    const prefix = match?.[1] ?? "";
    if (!afterDot && prefix.length < 2) {
      setCompletionState((prev) => (prev ? null : prev));
      return;
    }
    completionTimerRef.current = window.setTimeout(() => {
      completionTimerRef.current = null;
      updateCompletionFromCaret(text, caret, false);
    }, COMPLETION_DEBOUNCE_MS);
  };

  const acceptCompletion = (item: SqlCompletionSuggestion) => {
    if (!completionState) return;
    const insertion = item.kind === "function" ? `${item.label}()` : item.label;
    const nextCaret = item.kind === "function"
      ? completionState.startOffset + insertion.length - 1
      : completionState.startOffset + insertion.length;
    const next = `${value.slice(0, completionState.startOffset)}${insertion}${value.slice(completionState.endOffset)}`;
    setCompletionState(null);
    applySelectionEdit(next, nextCaret, nextCaret);
  };

  const openFindBar = (withReplace: boolean) => {
    const el = textareaRef.current;
    const start = el?.selectionStart ?? 0;
    const end = el?.selectionEnd ?? start;
    if (end > start) {
      const sel = value.slice(start, end);
      if (!sel.includes("\n") && sel.length <= 120) setFindQuery(sel);
    }
    setFindOpen(true);
    setReplaceOpen(withReplace);
    setCompletionState(null);
    window.requestAnimationFrame(() => {
      findInputRef.current?.focus();
      findInputRef.current?.select();
    });
  };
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
    commitValue(nextText, true);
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
    pointerMayBeHiddenRef.current = true;
    if (completionState && completionMatches.length > 0) {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        setCompletionState((prev) => (prev ? { ...prev, selectedIndex: (prev.selectedIndex + 1) % completionMatches.length } : null));
        return;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        setCompletionState((prev) => (prev ? { ...prev, selectedIndex: (prev.selectedIndex - 1 + completionMatches.length) % completionMatches.length } : null));
        return;
      }
      if (event.key === "Tab" || (event.key === "Enter" && !event.ctrlKey && !event.metaKey)) {
        event.preventDefault();
        const chosen = completionMatches[Math.min(completionState.selectedIndex, completionMatches.length - 1)];
        if (chosen) acceptCompletion(chosen);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        setCompletionState(null);
        return;
      }
    }
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      setCompletionState(null);
      flushDraft();
      onRun?.();
      return;
    }
    if (event.key === "F5") {
      event.preventDefault();
      setCompletionState(null);
      flushDraft();
      onRun?.();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey && event.key.toLowerCase() === "s") {
      event.preventDefault();
      flushDraft();
      onSave?.();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey && event.key.toLowerCase() === "f") {
      event.preventDefault();
      openFindBar(false);
      return;
    }
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey && event.key.toLowerCase() === "h") {
      event.preventDefault();
      openFindBar(true);
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.code === "Space") {
      event.preventDefault();
      const el = event.currentTarget;
      updateCompletionFromCaret(value, el.selectionStart ?? value.length, true);
      return;
    }
    if (event.key === "Escape" && findOpen) {
      event.preventDefault();
      setFindOpen(false);
      return;
    }
    if (
      ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === "f")
      || (event.shiftKey && event.altKey && event.key.toLowerCase() === "f")
    ) {
      event.preventDefault();
      flushDraft();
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
          onChange={(event) => {
            const next = event.target.value;
            commitValue(next, false);
            scheduleCompletionFromCaret(next, event.target.selectionStart ?? next.length);
          }}
          onScroll={() => {
            syncScroll();
            setCompletionState(null);
          }}
          onBlur={() => {
            flushDraft();
            window.setTimeout(() => setCompletionState(null), 140);
          }}
          onClick={() => setCompletionState(null)}
          onKeyDown={handleKeyDown}
          onPointerMove={(event) => {
            if (event.buttons === 0 && document.body.style.cursor) {
              document.body.style.cursor = "";
            }
            if (pointerMayBeHiddenRef.current) {
              pointerMayBeHiddenRef.current = false;
              const target = event.currentTarget;
              target.style.cursor = "default";
              if (cursorWakeRafRef.current !== null) cancelAnimationFrame(cursorWakeRafRef.current);
              cursorWakeRafRef.current = requestAnimationFrame(() => {
                cursorWakeRafRef.current = null;
                target.style.cursor = "";
              });
            }
          }}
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
      {findOpen && (
        <div className="wb-sql-findbar" role="search" aria-label="查找和替换">
          <div className="wb-sql-findbar-row">
            <Search size={13} className="wb-sql-findbar-icon" />
            <input
              ref={findInputRef}
              type="text"
              className="wb-sql-findbar-input"
              value={findQuery}
              placeholder="查找…"
              onChange={(event) => {
                setFindQuery(event.target.value);
                setActiveMatchIndex(0);
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  jumpToMatch(event.shiftKey ? activeMatchIndex - 1 : activeMatchIndex + 1);
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  setFindOpen(false);
                  textareaRef.current?.focus();
                }
              }}
            />
            <span className="wb-sql-findbar-count">
              {findQuery ? (findMatches.length ? `${Math.min(activeMatchIndex + 1, findMatches.length)} / ${findMatches.length}` : "0 匹配") : ""}
            </span>
            <button type="button" className={`wb-sql-findbar-btn${caseSensitive ? " is-active" : ""}`} title="区分大小写" onClick={() => setCaseSensitive((v) => !v)}>Aa</button>
            <button type="button" className="wb-sql-findbar-btn" title="上一个 (Shift+Enter)" disabled={!findMatches.length} onClick={() => jumpToMatch(activeMatchIndex - 1)}><ChevronUp size={13} /></button>
            <button type="button" className="wb-sql-findbar-btn" title="下一个 (Enter)" disabled={!findMatches.length} onClick={() => jumpToMatch(activeMatchIndex + 1)}><ChevronDown size={13} /></button>
            <button type="button" className={`wb-sql-findbar-btn${replaceOpen ? " is-active" : ""}`} title="展开/收起替换 (Ctrl+H)" onClick={() => setReplaceOpen((v) => !v)}><Replace size={13} /></button>
            <button type="button" className="wb-sql-findbar-btn" title="关闭 (Esc)" onClick={() => { setFindOpen(false); textareaRef.current?.focus(); }}><X size={13} /></button>
          </div>
          {replaceOpen && (
            <div className="wb-sql-findbar-row">
              <Replace size={13} className="wb-sql-findbar-icon" />
              <input
                type="text"
                className="wb-sql-findbar-input"
                value={replaceText}
                placeholder="替换为…"
                onChange={(event) => setReplaceText(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    replaceCurrentMatch();
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    setFindOpen(false);
                    textareaRef.current?.focus();
                  }
                }}
              />
              <button type="button" className="wb-sql-findbar-action" disabled={!findMatches.length} onClick={replaceCurrentMatch}>替换</button>
              <button type="button" className="wb-sql-findbar-action" disabled={!findMatches.length} onClick={replaceAllMatches}>全部替换</button>
            </div>
          )}
        </div>
      )}
      {completionState && completionMatches.length > 0 && (
        <div
          className="wb-sql-completion"
          role="listbox"
          aria-label="SQL 自动补全"
          style={{ top: completionState.top, left: completionState.left }}
        >
          {completionMatches.map((item, index) => (
            <button
              key={`${item.kind}:${item.label}`}
              type="button"
              role="option"
              aria-selected={index === completionState.selectedIndex}
              className={`wb-sql-completion-item${index === completionState.selectedIndex ? " is-active" : ""}`}
              onMouseDown={(event) => {
                event.preventDefault();
                acceptCompletion(item);
              }}
            >
              <span className={`wb-sql-completion-badge kind-${item.kind}`}>{COMPLETION_KIND_LABEL[item.kind]}</span>
              <span className="wb-sql-completion-label">{item.label}</span>
              {item.detail && <span className="wb-sql-completion-detail">{item.detail}</span>}
            </button>
          ))}
        </div>
      )}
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
            onClick={() => { setMenuPos(null); flushDraft(); onRun?.(); }}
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
            onClick={() => { setMenuPos(null); flushDraft(); onFormat?.(); }}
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
