export interface EditorSnapshot {
  value: string;
  selectionStart: number;
  selectionEnd: number;
  timestamp: number;
}

export type EditorEditKind = "insert" | "delete" | "discrete" | null;

export interface EditorHistoryState {
  undoStack: EditorSnapshot[];
  redoStack: EditorSnapshot[];
  current: EditorSnapshot;
  lastEditKind: EditorEditKind;
}

export const MAX_EDITOR_HISTORY = 300;
export const MAX_EDITOR_HISTORY_CHARS = 16_000_000;
export const MIN_LARGE_HISTORY_ENTRIES = 8;
export const HISTORY_COALESCE_MS = 600;

export function createEditorHistory(
  initialValue: string,
  now = Date.now(),
): EditorHistoryState {
  const pos = initialValue.length;
  return {
    undoStack: [],
    redoStack: [],
    current: {
      value: initialValue,
      selectionStart: pos,
      selectionEnd: pos,
      timestamp: now,
    },
    lastEditKind: null,
  };
}

export interface RecordChangeOptions {
  now?: number;
  discrete?: boolean;
  prevSelectionStart?: number;
  prevSelectionEnd?: number;
}

function classifySingleCharEdit(
  prev: string,
  next: string,
  nextSelectionStart?: number,
): "insert" | "delete" | "discrete" {
  const diff = next.length - prev.length;
  if (diff === 1) {
    // O(1) fast-path using the post-edit cursor position (avoids scanning millions
    // of characters on every keystroke in large SQL scripts).
    if (
      nextSelectionStart !== undefined
      && nextSelectionStart >= 1
      && nextSelectionStart <= next.length
    ) {
      const idx = nextSelectionStart - 1;
      if (
        (idx === 0 || prev.charCodeAt(idx - 1) === next.charCodeAt(idx - 1))
        && (idx === prev.length || prev.charCodeAt(idx) === next.charCodeAt(idx + 1))
      ) {
        return next.charCodeAt(idx) === 10 ? "discrete" : "insert";
      }
    }
    let i = 0;
    while (i < prev.length && prev.charCodeAt(i) === next.charCodeAt(i)) i++;
    return next.charCodeAt(i) === 10 ? "discrete" : "insert";
  }
  if (diff === -1) {
    if (
      nextSelectionStart !== undefined
      && nextSelectionStart >= 0
      && nextSelectionStart <= next.length
    ) {
      const idx = nextSelectionStart;
      if (
        (idx === 0 || prev.charCodeAt(idx - 1) === next.charCodeAt(idx - 1))
        && (idx === next.length || prev.charCodeAt(idx + 1) === next.charCodeAt(idx))
      ) {
        return prev.charCodeAt(idx) === 10 ? "discrete" : "delete";
      }
    }
    let i = 0;
    while (i < next.length && prev.charCodeAt(i) === next.charCodeAt(i)) i++;
    return prev.charCodeAt(i) === 10 ? "discrete" : "delete";
  }
  return "discrete";
}

export function recordEditorChange(
  state: EditorHistoryState,
  nextValue: string,
  nextSelectionStart: number,
  nextSelectionEnd: number,
  options: RecordChangeOptions = {},
): EditorHistoryState {
  const now = options.now ?? Date.now();
  if (nextValue === state.current.value) {
    return {
      ...state,
      current: {
        ...state.current,
        selectionStart: nextSelectionStart,
        selectionEnd: nextSelectionEnd,
      },
    };
  }

  const editKind: "insert" | "delete" | "discrete" = options.discrete
    ? "discrete"
    : classifySingleCharEdit(state.current.value, nextValue, nextSelectionStart);

  const canCoalesce =
    !options.discrete
    && editKind !== "discrete"
    && state.undoStack.length > 0
    && state.lastEditKind === editKind
    && now - state.current.timestamp <= HISTORY_COALESCE_MS;

  let nextUndoStack = state.undoStack;
  if (!canCoalesce) {
    const prevSnapshot: EditorSnapshot = {
      value: state.current.value,
      selectionStart: options.prevSelectionStart ?? state.current.selectionStart,
      selectionEnd: options.prevSelectionEnd ?? state.current.selectionEnd,
      timestamp: state.current.timestamp,
    };
    nextUndoStack = [...state.undoStack, prevSnapshot];
    if (nextUndoStack.length > MAX_EDITOR_HISTORY) {
      nextUndoStack = nextUndoStack.slice(nextUndoStack.length - MAX_EDITOR_HISTORY);
    }
    // Bound total retained character footprint so editing multi-MB SQL scripts
    // cannot exhaust renderer heap while preserving at least MIN_LARGE_HISTORY_ENTRIES steps.
    if (nextUndoStack.length > MIN_LARGE_HISTORY_ENTRIES) {
      let totalChars = 0;
      for (let i = nextUndoStack.length - 1; i >= 0; i -= 1) {
        totalChars += nextUndoStack[i]!.value.length;
        const kept = nextUndoStack.length - i;
        if (kept >= MIN_LARGE_HISTORY_ENTRIES && totalChars > MAX_EDITOR_HISTORY_CHARS) {
          nextUndoStack = nextUndoStack.slice(i + 1);
          break;
        }
      }
    }
  }

  return {
    undoStack: nextUndoStack,
    redoStack: [],
    current: {
      value: nextValue,
      selectionStart: nextSelectionStart,
      selectionEnd: nextSelectionEnd,
      timestamp: now,
    },
    lastEditKind: editKind,
  };
}

export function undoEditorHistory(
  state: EditorHistoryState,
): { state: EditorHistoryState; snapshot: EditorSnapshot } | null {
  if (state.undoStack.length === 0) return null;
  const previous = state.undoStack[state.undoStack.length - 1]!;
  const nextUndo = state.undoStack.slice(0, -1);
  const nextRedo = [...state.redoStack, state.current];
  return {
    snapshot: previous,
    state: {
      undoStack: nextUndo,
      redoStack: nextRedo,
      current: previous,
      lastEditKind: null,
    },
  };
}

export function redoEditorHistory(
  state: EditorHistoryState,
): { state: EditorHistoryState; snapshot: EditorSnapshot } | null {
  if (state.redoStack.length === 0) return null;
  const next = state.redoStack[state.redoStack.length - 1]!;
  const nextRedo = state.redoStack.slice(0, -1);
  const nextUndo = [...state.undoStack, state.current];
  return {
    snapshot: next,
    state: {
      undoStack: nextUndo,
      redoStack: nextRedo,
      current: next,
      lastEditKind: null,
    },
  };
}

/**
 * Windows/Chromium `<textarea>` double-click selects trailing spaces after a word
 * (e.g. `"name "` instead of `"name"`). Strip trailing whitespace when the selection
 * contains at least one non-whitespace character, while preserving pure-whitespace
 * selections when the user explicitly double-clicks inside spaces.
 */
export function trimDoubleClickSelection(
  text: string,
  start: number,
  end: number,
): { start: number; end: number } {
  if (end <= start || start < 0 || end > text.length) {
    return { start, end };
  }
  const selected = text.slice(start, end);
  if (!/\S/.test(selected)) {
    return { start, end };
  }
  let trimmedEnd = end;
  while (trimmedEnd > start && /\s/.test(text[trimmedEnd - 1]!)) {
    trimmedEnd -= 1;
  }
  return { start, end: trimmedEnd };
}
