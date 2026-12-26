import { Copy, FileText, Braces, Code, Table as TableIcon, CheckSquare, Columns3, Rows3 } from 'lucide-react';

export interface CopyContextMenuProps {
  hasSelection: boolean;
  selectionStats: {
    cellCount: number;
    rowCount: number;
    colCount: number;
  };
  onCopy: (format: 'plain' | 'csv' | 'csv-headers' | 'json' | 'insert' | 'in-clause') => void;
  onCopyWithHeaders: () => void;
  onCopyHeadersOnly: () => void;
  onCopyCell: () => void;
  onCopyRow: () => void;
  onCopyColumn: (withHeader: boolean) => void;
  onCopyColumnName: () => void;
  onSelectAll: () => void;
  contextCell?: { row: number; col: number };
}

interface MenuEntry {
  key: string;
  label?: string;
  shortcut?: string;
  icon?: React.ReactNode;
  divider?: boolean;
  disabled?: boolean;
  onClick?: () => void;
}

/**
 * Portal-free Navicat-style context menu for query result table copy & selection.
 */
export default function CopyContextMenu({
  hasSelection,
  selectionStats,
  onCopy,
  onCopyWithHeaders,
  onCopyHeadersOnly,
  onCopyCell,
  onCopyRow,
  onCopyColumn,
  onCopyColumnName,
  onSelectAll,
  contextCell,
}: CopyContextMenuProps) {
  const entries: MenuEntry[] = [];

  if (hasSelection) {
    entries.push(
      {
        key: 'copy-plain',
        label: '复制数据（Tab 分隔）',
        shortcut: 'Ctrl+C',
        icon: <Copy size={13} />,
        onClick: () => onCopy('plain'),
      },
      {
        key: 'copy-with-headers',
        label: '复制表头和数据',
        shortcut: 'Ctrl+Shift+C',
        icon: <FileText size={13} />,
        onClick: onCopyWithHeaders,
      },
      {
        key: 'copy-headers-only',
        label: '仅复制表头（选中列名）',
        icon: <Columns3 size={13} />,
        onClick: onCopyHeadersOnly,
      },
      { key: 'div-formats', divider: true },
      {
        key: 'copy-csv-headers',
        label: '复制为 CSV（含表头）',
        icon: <TableIcon size={13} />,
        onClick: () => onCopy('csv-headers'),
      },
      {
        key: 'copy-csv',
        label: '复制为 CSV（仅数据）',
        icon: <TableIcon size={13} />,
        onClick: () => onCopy('csv'),
      },
      {
        key: 'copy-json',
        label: '复制为 JSON',
        icon: <Braces size={13} />,
        onClick: () => onCopy('json'),
      },
      {
        key: 'copy-insert',
        label: '复制为 INSERT 语句',
        icon: <Code size={13} />,
        onClick: () => onCopy('insert'),
      },
      {
        key: 'copy-in-clause',
        label: '复制为 SQL IN (...) 条件',
        icon: <Code size={13} />,
        onClick: () => onCopy('in-clause'),
      },
    );
  }

  if (contextCell) {
    if (entries.length > 0) entries.push({ key: 'div-context', divider: true });
    if (contextCell.row >= 0) {
      entries.push(
        {
          key: 'copy-cell',
          label: '复制当前单元格',
          icon: <Copy size={13} />,
          onClick: onCopyCell,
        },
        {
          key: 'copy-row',
          label: '复制整行',
          icon: <Rows3 size={13} />,
          onClick: onCopyRow,
        },
      );
    }
    entries.push(
      {
        key: 'copy-col-with-header',
        label: '复制整列（含表头）',
        icon: <Columns3 size={13} />,
        onClick: () => onCopyColumn(true),
      },
      {
        key: 'copy-col-data',
        label: '复制整列（仅数据）',
        icon: <Columns3 size={13} />,
        onClick: () => onCopyColumn(false),
      },
      {
        key: 'copy-col-name',
        label: '复制当前列名',
        icon: <FileText size={13} />,
        onClick: onCopyColumnName,
      },
    );
  }

  if (entries.length > 0) entries.push({ key: 'div-select', divider: true });
  entries.push({
    key: 'select-all',
    label: '全选结果',
    shortcut: 'Ctrl+A',
    icon: <CheckSquare size={13} />,
    onClick: onSelectAll,
  });

  const selectionLabel = selectionStats.cellCount === 1
    ? '1 个单元格'
    : selectionStats.rowCount === 1
      ? `${selectionStats.colCount} 列`
      : selectionStats.colCount === 1
        ? `${selectionStats.rowCount} 行`
        : `${selectionStats.rowCount} 行 × ${selectionStats.colCount} 列`;

  return (
    <div className="wb-result-context-menu" role="menu">
      {entries.map((entry) => {
        if (entry.divider) {
          return <div key={entry.key} className="wb-result-context-divider" role="separator" />;
        }
        return (
          <button
            key={entry.key}
            type="button"
            role="menuitem"
            disabled={entry.disabled}
            className="wb-result-context-item"
            onClick={(event) => {
              event.stopPropagation();
              entry.onClick?.();
            }}
          >
            <span className="wb-result-context-icon">{entry.icon}</span>
            <span className="wb-result-context-label">{entry.label}</span>
            {entry.shortcut && <span className="wb-result-context-shortcut">{entry.shortcut}</span>}
          </button>
        );
      })}
      {hasSelection && (
        <div className="wb-result-context-footer">已选择：{selectionLabel}</div>
      )}
    </div>
  );
}

export function formatSelectionSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
