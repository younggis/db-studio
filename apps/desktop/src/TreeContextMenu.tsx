import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

export interface ContextMenuItem {
  key?: string | number;
  label?: ReactNode;
  children?: ContextMenuItem[];
  danger?: boolean;
  disabled?: boolean;
  type?: "divider" | "group" | "item";
  onClick?: () => void;
}

interface TreeContextMenuProps {
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
}

interface MenuListProps {
  items: ContextMenuItem[];
  onChoose: (item: ContextMenuItem) => void;
  nested?: boolean;
}

/**
 * One menu panel. Panels nest, because the tree offers submenus inside
 * submenus (空间结构 → 添加约束 → …); each level tracks its own open child.
 */
function MenuList({ items, onChoose, nested }: MenuListProps) {
  const [openKey, setOpenKey] = useState<string | number | undefined>(undefined);

  return (
    <div className={nested ? "tree-context-menu tree-context-submenu" : "tree-context-menu"} role="menu">
      {items.map((item, index) => {
        if (item.type === "divider") {
          return <div key={item.key ?? `divider-${index}`} className="tree-context-divider" role="separator" />;
        }
        const key = item.key ?? `item-${index}`;
        const hasChildren = Boolean(item.children?.length);
        const className = [
          "tree-context-item",
          item.danger ? "is-danger" : "",
          item.disabled ? "is-disabled" : "",
          openKey === key ? "is-open" : "",
        ].filter(Boolean).join(" ");
        return (
          <div key={key} className="tree-context-row" onMouseEnter={() => setOpenKey(hasChildren ? key : undefined)}>
            <button
              type="button"
              role="menuitem"
              aria-haspopup={hasChildren || undefined}
              aria-expanded={hasChildren ? openKey === key : undefined}
              className={className}
              disabled={item.disabled}
              onClick={() => { if (!hasChildren) onChoose(item); }}
            >
              <span className="tree-context-label">{item.label}</span>
            </button>
            {hasChildren && openKey === key ? (
              <MenuList items={item.children ?? []} onChoose={onChoose} nested />
            ) : null}
          </div>
        );
      })}
    </div>
  );
}

/**
 * A right-click menu that renders its own panels instead of an Ant Design
 * `Dropdown`.
 *
 * The tree's menu is opened from a `contextmenu` event on Windows Server 2012
 * R2, where the rc-trigger popup opened and closed within one frame, so a
 * right click never produced a usable menu. These panels are fixed-position
 * normal DOM (no portal, no animation), so the menu stays open until an item
 * is chosen or the user clicks away.
 */
export default function TreeContextMenu({ x, y, items, onClose }: TreeContextMenuProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: x, top: y });

  // Clamp the menu into the viewport once its size is known.
  useLayoutEffect(() => {
    const element = rootRef.current;
    if (!element) return;
    const rect = element.getBoundingClientRect();
    const left = Math.max(4, Math.min(x, window.innerWidth - rect.width - 4));
    const top = Math.max(4, Math.min(y, window.innerHeight - rect.height - 4));
    setPosition({ left, top });
  }, [x, y, items]);

  // Close on any press outside, on Escape, and when the window moves.
  useEffect(() => {
    const handleMouseDown = (event: MouseEvent) => {
      if (rootRef.current?.contains(event.target as Node)) return;
      // When right-clicking another tree row directly, let its contextmenu handler
      // replace this menu in-place instead of closing and racing.
      if (event.button === 2 && (event.target as HTMLElement | null)?.closest?.(".object-tree .ant-tree-treenode")) {
        return;
      }
      onClose();
    };
    const handleContextMenu = (event: MouseEvent) => {
      if (rootRef.current?.contains(event.target as Node)) return;
      if ((event.target as HTMLElement | null)?.closest?.(".object-tree .ant-tree-treenode")) {
        return;
      }
      onClose();
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      }
    };
    document.addEventListener("mousedown", handleMouseDown, true);
    document.addEventListener("contextmenu", handleContextMenu, true);
    document.addEventListener("keydown", handleKeyDown);
    window.addEventListener("blur", onClose);
    return () => {
      document.removeEventListener("mousedown", handleMouseDown, true);
      document.removeEventListener("contextmenu", handleContextMenu, true);
      document.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("blur", onClose);
    };
  }, [onClose]);

  function choose(item: ContextMenuItem) {
    if (item.disabled) return;
    item.onClick?.();
    onClose();
  }

  return (
    <div ref={rootRef} className="tree-context-anchor" style={{ left: position.left, top: position.top }}>
      <MenuList items={items} onChoose={choose} />
    </div>
  );
}
