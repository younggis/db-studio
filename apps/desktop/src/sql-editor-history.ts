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

function classifySingleCharEdit(prev: string, next: string): "insert" | "delete" | "discrete" {
  const diff = next.length - prev.length;
  if (diff === 1) {
    // Check if inserted char is a newline (always start a fresh undo step on Enter).
    let i = 0;
    while (i < prev.length && prev[i] === next[i]) i++;
    return next[i] === "\n" ? "discrete" : "insert";
  }
  if (diff === -1) {
    let i = 0;
    while (i < next.length && prev[i] === next[i]) i++;
    return prev[i] === "\n" ? "discrete" : "delete";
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
    : classifySingleCharEdit(state.current.value, nextValue);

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
