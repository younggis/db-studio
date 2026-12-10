import { useState, useCallback, useRef, useEffect } from 'react';

export interface CellPosition {
  row: number;
  col: number;
}

export interface SelectionRange {
  start: CellPosition;
  end: CellPosition;
}

export interface UseTableSelectionOptions {
  rowCount: number;
  colCount: number;
  onSelectionChange?: (selectedCells: Set<string>) => void;
}

export interface SelectionModifierOptions {
  ctrlKey?: boolean;
  shiftKey?: boolean;
}

export interface UseTableSelectionReturn {
  selectedCells: Set<string>;
  selectionMode: 'single' | 'multi' | 'range';
  anchorCell: CellPosition | null;
  handleCellClick: (row: number, col: number, ctrlKey: boolean, shiftKey: boolean) => void;
  handleCellMouseDown: (row: number, col: number) => void;
  handleCellMouseEnter: (row: number, col: number) => void;
  handleMouseUp: () => void;
  clearSelection: () => void;
  selectAll: () => void;
  selectRow: (row: number, modifiers?: SelectionModifierOptions) => void;
  selectColumn: (col: number, modifiers?: SelectionModifierOptions) => void;
  isSelected: (row: number, col: number) => boolean;
  isColumnSelected: (col: number) => boolean;
  getSelectedColumnIndices: () => number[];
  getSelectedData: <T extends Record<string, unknown>>(rows: T[], columns: string[]) => Array<Array<unknown>>;
}

/**
 * Hook for managing Navicat-style table cell/row/column selection state.
 *
 * Supports:
 * - Single cell selection (click)
 * - Multi-cell selection (Ctrl+Click)
 * - Range selection (Shift+Click)
 * - Drag selection (mouse down + drag)
 * - Single, multi (Ctrl+Click), and range (Shift+Click) column & row selection
 * - Select all (Ctrl+A)
 */
export function useTableSelection({
  rowCount,
  colCount,
  onSelectionChange,
}: UseTableSelectionOptions): UseTableSelectionReturn {
  const [selectedCells, setSelectedCells] = useState<Set<string>>(new Set());
  const [selectionMode, setSelectionMode] = useState<'single' | 'multi' | 'range'>('single');
  const [anchorCell, setAnchorCell] = useState<CellPosition | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const dragStartRef = useRef<CellPosition | null>(null);
  const anchorColRef = useRef<number | null>(null);
  const anchorRowRef = useRef<number | null>(null);

  const cellKey = useCallback((row: number, col: number): string => `${row},${col}`, []);

  const parseCellKey = useCallback((key: string): CellPosition => {
    const [row, col] = key.split(',').map(Number);
    return { row, col };
  }, []);

  useEffect(() => {
    onSelectionChange?.(selectedCells);
  }, [selectedCells, onSelectionChange]);

  const handleCellClick = useCallback((
    row: number,
    col: number,
    ctrlKey: boolean,
    shiftKey: boolean
  ) => {
    if (shiftKey && anchorCell) {
      const newSelection = new Set<string>();
      const minRow = Math.min(anchorCell.row, row);
      const maxRow = Math.max(anchorCell.row, row);
      const minCol = Math.min(anchorCell.col, col);
      const maxCol = Math.max(anchorCell.col, col);

      for (let r = minRow; r <= maxRow; r++) {
        for (let c = minCol; c <= maxCol; c++) {
          newSelection.add(cellKey(r, c));
        }
      }

      setSelectedCells(newSelection);
      setSelectionMode('range');
    } else if (ctrlKey) {
      const key = cellKey(row, col);
      const newSelection = new Set(selectedCells);

      if (newSelection.has(key)) {
        newSelection.delete(key);
      } else {
        newSelection.add(key);
      }

      setSelectedCells(newSelection);
      setSelectionMode('multi');
      setAnchorCell({ row, col });
      anchorColRef.current = col;
      anchorRowRef.current = row;
    } else {
      setSelectedCells(new Set([cellKey(row, col)]));
      setSelectionMode('single');
      setAnchorCell({ row, col });
      anchorColRef.current = col;
      anchorRowRef.current = row;
    }
  }, [anchorCell, selectedCells, cellKey]);

  const handleCellMouseDown = useCallback((row: number, col: number) => {
    setIsDragging(true);
    dragStartRef.current = { row, col };
    setAnchorCell({ row, col });
    anchorColRef.current = col;
    anchorRowRef.current = row;
    setSelectedCells(new Set([cellKey(row, col)]));
    setSelectionMode('range');
  }, [cellKey]);

  const handleCellMouseEnter = useCallback((row: number, col: number) => {
    if (!isDragging || !dragStartRef.current) return;

    const newSelection = new Set<string>();
    const minRow = Math.min(dragStartRef.current.row, row);
    const maxRow = Math.max(dragStartRef.current.row, row);
    const minCol = Math.min(dragStartRef.current.col, col);
    const maxCol = Math.max(dragStartRef.current.col, col);

    for (let r = minRow; r <= maxRow; r++) {
      for (let c = minCol; c <= maxCol; c++) {
        newSelection.add(cellKey(r, c));
      }
    }

    setSelectedCells(newSelection);
  }, [isDragging, cellKey]);

  const handleMouseUp = useCallback(() => {
    setIsDragging(false);
    dragStartRef.current = null;
  }, []);

  useEffect(() => {
    if (!isDragging) return;
    window.addEventListener("pointerup", handleMouseUp);
    window.addEventListener("pointercancel", handleMouseUp);
    window.addEventListener("blur", handleMouseUp);
    return () => {
      window.removeEventListener("pointerup", handleMouseUp);
      window.removeEventListener("pointercancel", handleMouseUp);
      window.removeEventListener("blur", handleMouseUp);
    };
  }, [isDragging, handleMouseUp]);

  const clearSelection = useCallback(() => {
    setSelectedCells(new Set());
    setAnchorCell(null);
    anchorColRef.current = null;
    anchorRowRef.current = null;
    setSelectionMode('single');
  }, []);

  const selectAll = useCallback(() => {
    const allCells = new Set<string>();
    for (let r = 0; r < rowCount; r++) {
      for (let c = 0; c < colCount; c++) {
        allCells.add(cellKey(r, c));
      }
    }
    setSelectedCells(allCells);
    setSelectionMode('range');
  }, [rowCount, colCount, cellKey]);

  const selectRow = useCallback((row: number, modifiers?: SelectionModifierOptions) => {
    const ctrlKey = Boolean(modifiers?.ctrlKey);
    const shiftKey = Boolean(modifiers?.shiftKey);
    if (shiftKey && anchorRowRef.current !== null) {
      const next = new Set<string>();
      const minRow = Math.min(anchorRowRef.current, row);
      const maxRow = Math.max(anchorRowRef.current, row);
      for (let r = minRow; r <= maxRow; r++) {
        for (let c = 0; c < colCount; c++) next.add(cellKey(r, c));
      }
      setSelectedCells(next);
      setSelectionMode('range');
      return;
    }
    if (ctrlKey) {
      setSelectedCells((prev) => {
        const next = new Set(prev);
        let allPresent = colCount > 0;
        for (let c = 0; c < colCount; c++) {
          if (!next.has(cellKey(row, c))) { allPresent = false; break; }
        }
        for (let c = 0; c < colCount; c++) {
          const k = cellKey(row, c);
          if (allPresent) next.delete(k);
          else next.add(k);
        }
        return next;
      });
      anchorRowRef.current = row;
      setSelectionMode('multi');
      return;
    }
    const rowCells = new Set<string>();
    for (let c = 0; c < colCount; c++) {
      rowCells.add(cellKey(row, c));
    }
    anchorRowRef.current = row;
    setAnchorCell({ row, col: 0 });
    setSelectedCells(rowCells);
    setSelectionMode('range');
  }, [colCount, cellKey]);

  const selectColumn = useCallback((col: number, modifiers?: SelectionModifierOptions) => {
    const ctrlKey = Boolean(modifiers?.ctrlKey);
    const shiftKey = Boolean(modifiers?.shiftKey);
    if (shiftKey && anchorColRef.current !== null) {
      const next = new Set<string>();
      const minCol = Math.min(anchorColRef.current, col);
      const maxCol = Math.max(anchorColRef.current, col);
      for (let r = 0; r < rowCount; r++) {
        for (let c = minCol; c <= maxCol; c++) next.add(cellKey(r, c));
      }
      setSelectedCells(next);
      setSelectionMode('range');
      return;
    }
    if (ctrlKey) {
      setSelectedCells((prev) => {
        const next = new Set(prev);
        let allPresent = rowCount > 0;
        for (let r = 0; r < rowCount; r++) {
          if (!next.has(cellKey(r, col))) { allPresent = false; break; }
        }
        for (let r = 0; r < rowCount; r++) {
          const k = cellKey(r, col);
          if (allPresent) next.delete(k);
          else next.add(k);
        }
        return next;
      });
      anchorColRef.current = col;
      setSelectionMode('multi');
      return;
    }
    const colCells = new Set<string>();
    for (let r = 0; r < rowCount; r++) {
      colCells.add(cellKey(r, col));
    }
    anchorColRef.current = col;
    setAnchorCell({ row: 0, col });
    setSelectedCells(colCells);
    setSelectionMode('range');
  }, [rowCount, cellKey]);

  const isSelected = useCallback((row: number, col: number): boolean => {
    return selectedCells.has(cellKey(row, col));
  }, [selectedCells, cellKey]);

  const isColumnSelected = useCallback((col: number): boolean => {
    if (rowCount === 0 || selectedCells.size < rowCount) return false;
    for (let r = 0; r < rowCount; r++) {
      if (!selectedCells.has(cellKey(r, col))) return false;
    }
    return true;
  }, [rowCount, selectedCells, cellKey]);

  const getSelectedColumnIndices = useCallback((): number[] => {
    const cols = new Set<number>();
    for (const key of selectedCells) {
      const { col } = parseCellKey(key);
      if (Number.isInteger(col)) cols.add(col);
    }
    return Array.from(cols).sort((a, b) => a - b);
  }, [selectedCells, parseCellKey]);

  // Build compact 2D array over only the actually selected row & column indices,
  // so Ctrl+Clicking non-adjacent columns copies only those columns cleanly.
  const getSelectedData = useCallback(<T extends Record<string, unknown>>(
    rows: T[],
    columns: string[]
  ): Array<Array<unknown>> => {
    if (selectedCells.size === 0) return [];

    const rowIndexSet = new Set<number>();
    const colIndexSet = new Set<number>();
    for (const key of selectedCells) {
      const { row, col } = parseCellKey(key);
      if (Number.isInteger(row) && row >= 0 && row < rows.length) rowIndexSet.add(row);
      if (Number.isInteger(col) && col >= 0 && col < columns.length) colIndexSet.add(col);
    }

    const rowIndices = Array.from(rowIndexSet).sort((a, b) => a - b);
    const colIndices = Array.from(colIndexSet).sort((a, b) => a - b);
    if (rowIndices.length === 0 || colIndices.length === 0) return [];

    return rowIndices.map((r) =>
      colIndices.map((c) => {
        if (!selectedCells.has(cellKey(r, c))) return null;
        const columnName = columns[c]!;
        return rows[r]?.[columnName] ?? null;
      }),
    );
  }, [selectedCells, parseCellKey, cellKey]);

  return {
    selectedCells,
    selectionMode,
    anchorCell,
    handleCellClick,
    handleCellMouseDown,
    handleCellMouseEnter,
    handleMouseUp,
    clearSelection,
    selectAll,
    selectRow,
    selectColumn,
    isSelected,
    isColumnSelected,
    getSelectedColumnIndices,
    getSelectedData,
  };
}
