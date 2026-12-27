import { useEffect, useMemo, useRef, useState } from "react";
import { Modal, Tag, Input, message } from "antd";
import { Command, Clock3, AlertTriangle, Search, Settings2 } from "lucide-react";
import {
  COMMAND_CATEGORY_LABELS,
  filterAndRankCommands,
  loadCommandMru,
  loadCommandPaletteConfig,
  recordCommandUse,
  saveCommandPaletteConfig,
  type CommandItem,
} from "./command-palette";

export interface CommandPaletteModalProps {
  open: boolean;
  commands: CommandItem[];
  onClose: () => void;
}

const SHORTCUT_PRESETS = ["Ctrl+K", "Ctrl+Shift+P", "Alt+P"];

export default function CommandPaletteModal({ open, commands, onClose }: CommandPaletteModalProps) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [mru, setMru] = useState<string[]>(() => loadCommandMru());
  const [showShortcutConfig, setShowShortcutConfig] = useState(false);
  const [shortcut, setShortcut] = useState(() => loadCommandPaletteConfig().shortcut);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIndex(0);
      setMru(loadCommandMru());
      setTimeout(() => inputRef.current?.focus(), 30);
    }
  }, [open]);

  const ranked = useMemo(() => filterAndRankCommands(commands, query, mru), [commands, query, mru]);

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  async function runItem(item: CommandItem) {
    if (item.disabledReason) {
      message.warning(item.disabledReason);
      return;
    }
    setMru(recordCommandUse(item.id));
    onClose();
    try {
      await item.execute();
    } catch (err) {
      message.error(err instanceof Error ? err.message : String(err));
    }
  }

  function handleKeyDown(e: React.KeyboardEvent) {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIndex((prev) => (ranked.length ? (prev + 1) % ranked.length : 0));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIndex((prev) => (ranked.length ? (prev - 1 + ranked.length) % ranked.length : 0));
    } else if (e.key === "Enter") {
      e.preventDefault();
      const target = ranked[activeIndex];
      if (target) void runItem(target.item);
    } else if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  }

  function applyShortcut(next: string) {
    setShortcut(next);
    saveCommandPaletteConfig({ shortcut: next });
    window.dispatchEvent(new CustomEvent("db-studio:command-palette-shortcut-changed", { detail: next }));
    message.success(`命令面板快捷键已更新为 ${next}（Ctrl+P 仍保留给对象搜索）`);
    setShowShortcutConfig(false);
  }

  return (
    <Modal
      open={open}
      onCancel={onClose}
      footer={null}
      width={620}
      destroyOnHidden
      closable={false}
      className="p1-command-palette-modal"
      styles={{ body: { padding: 0 } }}
    >
      <div className="p1-cp-shell" onKeyDown={handleKeyDown}>
        <div className="p1-cp-search-row">
          <Search size={15} className="p1-cp-search-icon" />
          <input
            ref={inputRef}
            className="p1-cp-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="输入命令、表名、拼音首字母（如 gsjh / bfhf / cx）…"
            aria-label="全局命令搜索"
          />
          <button
            type="button"
            className="p1-cp-shortcut-btn"
            title="配置命令面板快捷键"
            onClick={() => setShowShortcutConfig((v) => !v)}
          >
            <Settings2 size={13} />
            <span>{shortcut}</span>
          </button>
        </div>

        {showShortcutConfig && (
          <div className="p1-cp-shortcut-bar">
            <span>快捷键：</span>
            {SHORTCUT_PRESETS.map((preset) => (
              <button
                key={preset}
                type="button"
                className={`p1-cp-preset${shortcut === preset ? " is-active" : ""}`}
                onClick={() => applyShortcut(preset)}
              >
                {preset}
              </button>
            ))}
            <Input
              size="small"
              style={{ width: 120 }}
              value={shortcut}
              onChange={(e) => setShortcut(e.target.value)}
              onPressEnter={() => applyShortcut(shortcut)}
              placeholder="自定义如 Ctrl+K"
            />
          </div>
        )}

        <div className="p1-cp-list" role="listbox" aria-label="命令列表">
          {ranked.length === 0 ? (
            <div className="p1-cp-empty">未匹配到命令，请尝试其他关键字或拼音首字母</div>
          ) : (
            ranked.slice(0, 60).map((entry, idx) => {
              const { item } = entry;
              const isSelected = idx === activeIndex;
              return (
                <button
                  key={item.id}
                  type="button"
                  role="option"
                  aria-selected={isSelected}
                  className={`p1-cp-item${isSelected ? " is-active" : ""}${item.disabledReason ? " is-disabled" : ""}`}
                  onMouseEnter={() => setActiveIndex(idx)}
                  onClick={() => void runItem(item)}
                >
                  <div className="p1-cp-item-main">
                    <span className="p1-cp-item-title">
                      {item.dangerous && <AlertTriangle size={13} className="p1-cp-danger-icon" />}
                      {item.title}
                    </span>
                    {item.subtitle && <span className="p1-cp-item-sub">{item.subtitle}</span>}
                    {item.disabledReason && <span className="p1-cp-item-reason">{item.disabledReason}</span>}
                  </div>
                  <div className="p1-cp-item-meta">
                    {entry.recentRank >= 0 && (
                      <span className="p1-cp-recent" title="最近使用">
                        <Clock3 size={11} />
                      </span>
                    )}
                    <Tag className="p1-cp-cat">{COMMAND_CATEGORY_LABELS[item.category]}</Tag>
                    {item.shortcut && <kbd className="p1-cp-kbd">{item.shortcut}</kbd>}
                  </div>
                </button>
              );
            })
          )}
        </div>

        <div className="p1-cp-footer">
          <span><Command size={12} /> ↑↓ 选择 · Enter 执行 · Esc 关闭</span>
          <span>Ctrl+P 保留给对象搜索</span>
        </div>
      </div>
    </Modal>
  );
}
