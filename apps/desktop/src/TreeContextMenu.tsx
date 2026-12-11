import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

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
  anchorRect?: { left: number; right: number; top: number; bottom: number };
}

/**
 * One menu panel. Panels nest, because the tree offers submenus inside
 * submenus (空间结构 → 添加约束 → …); each level tracks its own open child.
 * Nested submenus are rendered via a fixed-position portal on document.body so
 * a scrollable parent menu (`overflow-y: auto`) never clips its submenus.
 */
function MenuList({ items, onChoose, nested, anchorRect }: MenuListProps) {
  const [openState, setOpenState] = useState<{
    key: string | number;
    rect: { left: number; right: number; top: number; bottom: number };
  } | null>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [fixedPos, setFixedPos] = useState<{ left: number; top: number } | null>(() => (
    nested && anchorRect ? { left: anchorRect.right + 2, top: anchorRect.top - 4 } : null
  ));

  useLayoutEffect(() => {
    if (!nested || !anchorRect) {
      setFixedPos(null);
      return;
    }
    const el = panelRef.current;
    const width = el?.offsetWidth ?? 196;
    const height = el?.offsetHeight ?? 160;
    const rightSpace = window.innerWidth - anchorRect.right - 6;
    const left = rightSpace >= width
      ? anchorRect.right + 2
      : Math.max(4, anchorRect.left - width - 2);
    const top = Math.max(4, Math.min(anchorRect.top - 4, window.innerHeight - height - 4));
    setFixedPos({ left, top });
  }, [nested, anchorRect, items]);

  const openKey = openState?.key;
  const openItem = openState
    ? items.find((item, index) => (item.key ?? `item-${index}`) === openState.key)
    : undefined;

  const panel = (
    <div
      ref={panelRef}
      data-tree-context-menu="true"
      className={nested ? "tree-context-menu tree-context-submenu" : "tree-context-menu"}
      style={nested && fixedPos ? { position: "fixed", left: fixedPos.left, top: fixedPos.top, marginLeft: 0, zIndex: 3250 } : undefined}
      role="menu"
    >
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
          <div
            key={key}
            className="tree-context-row"
            onMouseEnter={(event) => {
              if (!hasChildren) {
                setOpenState(null);
                return;
              }
              const r = event.currentTarget.getBoundingClientRect();
              setOpenState({ key, rect: { left: r.left, right: r.right, top: r.top, bottom: r.bottom } });
            }}
          >
            <button
              type="button"
              role="menuitem"
              aria-haspopup={hasChildren || undefined}
              aria-expanded={hasChildren ? openKey === key : undefined}
              className={className}
              disabled={item.disabled}
              onClick={(event) => {
                if (hasChildren) {
                  const r = event.currentTarget.getBoundingClientRect();
                  setOpenState((prev) => (prev?.key === key ? null : { key, rect: { left: r.left, right: r.right, top: r.top, bottom: r.bottom } }));
                  return;
                }
                onChoose(item);
              }}
            >
              <span className="tree-context-label">{item.label}</span>
            </button>
          </div>
        );
      })}
      {openState && openItem?.children?.length ? (
        <MenuList items={openItem.children} onChoose={onChoose} nested anchorRect={openState.rect} />
      ) : null}
    </div>
  );

  return nested ? createPortal(panel, document.body) : panel;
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

  // Close on outside left/middle click, Escape, window blur, or another menu opening.
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const close = () => onCloseRef.current();
    const handleMouseDown = (event: MouseEvent) => {
      const target = event.target as Element | null;
      if (rootRef.current?.contains(target) || target?.closest?.("[data-tree-context-menu]")) return;
      if (event.button === 2) return;
      close();
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close();
      }
    };
    document.addEventListener("mousedown", handleMouseDown, true);
    document.addEventListener("keydown", handleKeyDown);
    window.addEventListener("blur", close);
    window.addEventListener("db-studio:close-context-menus", close);
    return () => {
      document.removeEventListener("mousedown", handleMouseDown, true);
      document.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("blur", close);
      window.removeEventListener("db-studio:close-context-menus", close);
    };
  }, []);

  function choose(item: ContextMenuItem) {
    if (item.disabled) return;
    item.onClick?.();
    onClose();
  }

  return createPortal(
    <div ref={rootRef} className="tree-context-anchor" style={{ left: position.left, top: position.top }}>
      <MenuList items={items} onChoose={choose} />
    </div>,
    document.body,
  );
}
