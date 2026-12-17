import { describe, expect, it } from "vitest";
import {
  createEditorHistory,
  recordEditorChange,
  redoEditorHistory,
  trimDoubleClickSelection,
  undoEditorHistory,
} from "./sql-editor-history";

describe("sql-editor-history", () => {
  it("supports multi-step undo and redo across discrete edits", () => {
    let h = createEditorHistory("SELECT 1", 1000);
    h = recordEditorChange(h, "SELECT 2", 8, 8, { now: 2000, discrete: true });
    h = recordEditorChange(h, "SELECT 3", 8, 8, { now: 3000, discrete: true });
    h = recordEditorChange(h, "SELECT 4", 8, 8, { now: 4000, discrete: true });

    const u1 = undoEditorHistory(h);
    expect(u1?.snapshot.value).toBe("SELECT 3");
    const u2 = undoEditorHistory(u1!.state);
    expect(u2?.snapshot.value).toBe("SELECT 2");
    const u3 = undoEditorHistory(u2!.state);
    expect(u3?.snapshot.value).toBe("SELECT 1");
    expect(undoEditorHistory(u3!.state)).toBeNull();

    const r1 = redoEditorHistory(u3!.state);
    expect(r1?.snapshot.value).toBe("SELECT 2");
    const r2 = redoEditorHistory(r1!.state);
    expect(r2?.snapshot.value).toBe("SELECT 3");
    const r3 = redoEditorHistory(r2!.state);
    expect(r3?.snapshot.value).toBe("SELECT 4");
    expect(redoEditorHistory(r3!.state)).toBeNull();
  });

  it("coalesces rapid typing into one undo step and splits on pause or newline", () => {
    let h = createEditorHistory("SELECT ", 1000);
    h = recordEditorChange(h, "SELECT a", 8, 8, { now: 1100 });
    h = recordEditorChange(h, "SELECT ab", 9, 9, { now: 1200 });
    h = recordEditorChange(h, "SELECT abc", 10, 10, { now: 1300 });
    expect(h.undoStack).toHaveLength(1);

    // Pause > 600ms creates a new undo checkpoint
    h = recordEditorChange(h, "SELECT abc,", 11, 11, { now: 2500 });
    expect(h.undoStack).toHaveLength(2);

    // Newline always creates a new undo checkpoint
    h = recordEditorChange(h, "SELECT abc,\n", 12, 12, { now: 2600 });
    expect(h.undoStack).toHaveLength(3);

    const u1 = undoEditorHistory(h)!;
    expect(u1.snapshot.value).toBe("SELECT abc,");
    const u2 = undoEditorHistory(u1.state)!;
    expect(u2.snapshot.value).toBe("SELECT abc");
    const u3 = undoEditorHistory(u2.state)!;
    expect(u3.snapshot.value).toBe("SELECT ");
  });

  it("clears redo stack when a new edit happens after undo", () => {
    let h = createEditorHistory("A", 1000);
    h = recordEditorChange(h, "AB", 2, 2, { now: 2000, discrete: true });
    h = recordEditorChange(h, "ABC", 3, 3, { now: 3000, discrete: true });
    const u1 = undoEditorHistory(h)!;
    expect(u1.state.redoStack).toHaveLength(1);
    const branched = recordEditorChange(u1.state, "ABD", 3, 3, { now: 4000, discrete: true });
    expect(branched.redoStack).toHaveLength(0);
    expect(redoEditorHistory(branched)).toBeNull();
  });
});

describe("trimDoubleClickSelection", () => {
  it("removes trailing spaces and tabs after a double-clicked word", () => {
    const sql = "SELECT name   FROM users";
    // Browser selects "name   " (7..14)
    expect(trimDoubleClickSelection(sql, 7, 14)).toEqual({ start: 7, end: 11 });
    expect(sql.slice(7, 11)).toBe("name");
  });

  it("keeps selection unchanged when there is no trailing whitespace", () => {
    const sql = "SELECT name, id FROM users";
    expect(trimDoubleClickSelection(sql, 7, 11)).toEqual({ start: 7, end: 11 });
  });

  it("preserves pure whitespace selection when user double-clicks spaces", () => {
    const sql = "SELECT    name";
    expect(trimDoubleClickSelection(sql, 6, 10)).toEqual({ start: 6, end: 10 });
  });
});
