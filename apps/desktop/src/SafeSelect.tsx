import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Check, ChevronDown, X } from "lucide-react";

export interface SafeSelectOption {
  value?: string | number;
  label?: ReactNode;
  disabled?: boolean;
  title?: string;
  options?: SafeSelectOption[];
}

export interface SafeSelectProps {
  value?: any;
  defaultValue?: any;
  onChange?: (value: any, option?: any) => void;
  options?: SafeSelectOption[];
  mode?: "multiple" | "tags";
  allowClear?: boolean | { clearIcon?: ReactNode };
  showSearch?: boolean | Record<string, unknown>;
  onSearch?: (value: string) => void;
  filterOption?: boolean | ((input: string, option?: SafeSelectOption) => boolean);
  optionFilterProp?: string;
  placeholder?: ReactNode;
  notFoundContent?: ReactNode;
  disabled?: boolean;
  loading?: boolean;
  size?: "small" | "middle" | "large";
  style?: CSSProperties;
  className?: string;
  id?: string;
  maxTagCount?: number | "responsive";
  popupMatchSelectWidth?: boolean | number;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-required"?: boolean;
  "aria-invalid"?: boolean;
  "aria-describedby"?: string;
  [key: string]: unknown;
}

function flattenOptions(options: SafeSelectOption[] = []): SafeSelectOption[] {
  const flat: SafeSelectOption[] = [];
  for (const opt of options) {
    if (Array.isArray(opt.options)) {
      for (const child of opt.options) flat.push(child);
    } else {
      flat.push(opt);
    }
  }
  return flat;
}

function optionText(opt: SafeSelectOption): string {
  if (typeof opt.label === "string" || typeof opt.label === "number") return String(opt.label);
  if (typeof opt.title === "string") return opt.title;
  return opt.value !== undefined ? String(opt.value) : "";
}

/**
 * Positions a fixed dropdown flush against its trigger element and compensates
 * for any ancestor containing block (transform, filter, backdrop-filter,
 * contain, will-change, zoom, etc.) by measuring the rendered bounding box.
 */
function positionDropdown(
  trigger: HTMLElement | null,
  list: HTMLElement | null,
  popupMatchSelectWidth?: boolean | number,
): void {
  if (!trigger || !list) return;
  const rect = trigger.getBoundingClientRect();
  const maxHeight = 256;
  const spaceBelow = window.innerHeight - rect.bottom - 8;
  const spaceAbove = rect.top - 8;
  const openUp = spaceBelow < 160 && spaceAbove > spaceBelow;
  const width = typeof popupMatchSelectWidth === "number"
    ? popupMatchSelectWidth
    : Math.max(rect.width, 120);
  const availHeight = openUp
    ? Math.min(maxHeight, Math.max(120, spaceAbove))
    : Math.min(maxHeight, Math.max(120, spaceBelow));

  list.style.position = "fixed";
  list.style.margin = "0";
  list.style.transform = "none";
  list.style.minWidth = `${width}px`;
  list.style.maxWidth = `${Math.max(width, 360)}px`;
  list.style.maxHeight = `${availHeight}px`;
  list.style.zIndex = "2600";

  const measuredHeight = Math.min(list.offsetHeight || availHeight, availHeight);
  const targetLeft = Math.max(4, Math.min(rect.left, window.innerWidth - width - 4));
  const targetTop = openUp
    ? Math.max(4, rect.top - measuredHeight - 4)
    : rect.bottom + 4;

  list.style.left = `${targetLeft}px`;
  list.style.top = `${targetTop}px`;
  const actual = list.getBoundingClientRect();
  const dx = actual.left - targetLeft;
  const dy = actual.top - targetTop;
  if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5) {
    list.style.left = `${targetLeft - dx}px`;
    list.style.top = `${targetTop - dy}px`;
  }
}

/**
 * Portal-free, animation-free drop-in replacement for Ant Design Select.
 * Renders cleanly on Windows Server 2012 R2 / WebView2 109 with software compositing
 * while preserving the `.ant-select-*` classes expected by styles and E2E tests.
 */
export function SafeSelect({
  value: controlledValue,
  defaultValue,
  onChange,
  options,
  mode,
  allowClear,
  showSearch,
  onSearch,
  filterOption,
  placeholder,
  notFoundContent = "无数据",
  disabled,
  size,
  style,
  className,
  id,
  popupMatchSelectWidth,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  "aria-required": ariaRequired,
  "aria-invalid": ariaInvalid,
  "aria-describedby": ariaDescribedBy,
}: SafeSelectProps) {
  const isControlled = controlledValue !== undefined;
  const [internalValue, setInternalValue] = useState(defaultValue);
  const currentValue = isControlled ? controlledValue : internalValue;
  const isMultiple = mode === "multiple" || mode === "tags";
  const selectedValues = useMemo<Array<string | number>>(
    () => (isMultiple ? (Array.isArray(currentValue) ? currentValue : []) : (currentValue !== undefined && currentValue !== null && currentValue !== "" ? [currentValue] : [])),
    [isMultiple, currentValue],
  );

  const flatOptions = useMemo(() => flattenOptions(options), [options]);
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);

  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listId = useId();

  const filteredOptions = useMemo(() => {
    const query = search.trim().toLowerCase();
    if (!query) return flatOptions;
    const matched = flatOptions.filter((opt) => {
      if (typeof filterOption === "function") return filterOption(search, opt);
      if (filterOption === false) return true;
      const text = optionText(opt).toLowerCase();
      const val = opt.value !== undefined ? String(opt.value).toLowerCase() : "";
      return text.includes(query) || val.includes(query);
    });
    // Rank exact matches first (matching either full label or bare table name
    // after `schema.`), then prefix matches, then substring matches.
    const rank = (opt: SafeSelectOption) => {
      const text = optionText(opt).toLowerCase();
      const dot = text.lastIndexOf(".");
      const bare = dot >= 0 ? text.slice(dot + 1) : text;
      const val = opt.value !== undefined ? String(opt.value).toLowerCase() : "";
      if (bare === query || text === query || val === query) return 0;
      if (bare.startsWith(query) || text.startsWith(query) || val.startsWith(query)) return 1;
      return 2;
    };
    return [...matched].sort((a, b) => rank(a) - rank(b));
  }, [flatOptions, search, filterOption]);

  useLayoutEffect(() => {
    if (!open) return;
    positionDropdown(triggerRef.current, listRef.current, popupMatchSelectWidth);
  }, [open, popupMatchSelectWidth, filteredOptions.length]);

  useEffect(() => {
    if (!open) return;
    const reposition = () => positionDropdown(triggerRef.current, listRef.current, popupMatchSelectWidth);
    const handlePointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) {
        setOpen(false);
        setSearch("");
        onSearch?.("");
      }
    };
    const handleKey = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpen(false);
        setSearch("");
        onSearch?.("");
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", handlePointerDown, true);
    document.addEventListener("keydown", handleKey, true);
    window.addEventListener("resize", reposition);
    window.addEventListener("scroll", reposition, true);
    return () => {
      document.removeEventListener("mousedown", handlePointerDown, true);
      document.removeEventListener("keydown", handleKey, true);
      window.removeEventListener("resize", reposition);
      window.removeEventListener("scroll", reposition, true);
    };
  }, [open, popupMatchSelectWidth]);

  useEffect(() => {
    if (!open) return;
    if (showSearch) searchRef.current?.focus();
    const selectedIdx = filteredOptions.findIndex((o) => selectedValues.includes(o.value as never));
    setActiveIndex(Math.max(0, selectedIdx));
  }, [open, showSearch]);

  function commitSingle(opt: SafeSelectOption) {
    if (opt.disabled) return;
    if (!isControlled) setInternalValue(opt.value);
    onChange?.(opt.value, opt);
    setOpen(false);
    setSearch("");
    onSearch?.("");
    triggerRef.current?.focus();
  }

  function toggleMultiple(opt: SafeSelectOption) {
    if (opt.disabled || opt.value === undefined) return;
    const exists = selectedValues.includes(opt.value);
    const next = exists
      ? selectedValues.filter((v) => v !== opt.value)
      : [...selectedValues, opt.value];
    if (!isControlled) setInternalValue(next);
    onChange?.(next, opt);
  }

  function handleClear(event: React.MouseEvent) {
    event.stopPropagation();
    event.preventDefault();
    const next = isMultiple ? [] : undefined;
    if (!isControlled) setInternalValue(next);
    onChange?.(next, undefined);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (disabled) return;
    if (!open) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        setOpen(true);
      }
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((i) => Math.min(filteredOptions.length - 1, i + 1));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((i) => Math.max(0, i - 1));
    } else if (event.key === "Enter") {
      event.preventDefault();
      const opt = filteredOptions[activeIndex];
      if (opt) {
        if (isMultiple) toggleMultiple(opt);
        else commitSingle(opt);
      }
    }
  }

  const singleOption = !isMultiple
    ? flatOptions.find((o) => o.value === currentValue)
    : undefined;
  const hasValue = isMultiple
    ? selectedValues.length > 0
    : (currentValue !== undefined && currentValue !== null && currentValue !== "");

  const displayLabel: ReactNode = isMultiple
    ? (selectedValues.length > 0
      ? selectedValues.map((val) => {
          const found = flatOptions.find((o) => o.value === val);
          return found ? optionText(found) : String(val);
        }).join(", ")
      : placeholder)
    : (singleOption
      ? (singleOption.label ?? String(singleOption.value ?? ""))
      : (hasValue ? String(currentValue) : placeholder));

  const rootClass = [
    "ant-select",
    "safe-select",
    size === "small" ? "ant-select-sm safe-select-sm" : "",
    open ? "ant-select-open safe-select-open" : "",
    disabled ? "ant-select-disabled safe-select-disabled" : "",
    className ?? "",
  ].filter(Boolean).join(" ");

  return (
    <div ref={rootRef} className={rootClass} style={style}>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        className="safe-select-trigger ant-select-selector"
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-required={ariaRequired}
        aria-invalid={ariaInvalid}
        aria-describedby={ariaDescribedBy}
        disabled={disabled}
        onClick={() => {
          if (disabled) return;
          setOpen((prev) => {
            if (prev) setSearch("");
            return !prev;
          });
        }}
        onKeyDown={handleKeyDown}
      >
        <span
          className={`ant-select-content safe-select-value${hasValue ? "" : " safe-select-placeholder"}`}
          title={hasValue && typeof displayLabel === "string" ? displayLabel : undefined}
        >
          {displayLabel}
        </span>
        {allowClear && hasValue && !disabled && (
          <span
            className="safe-select-clear"
            role="button"
            aria-label="清除"
            onMouseDown={(e) => e.preventDefault()}
            onClick={handleClear}
          >
            <X size={12} />
          </span>
        )}
        <ChevronDown size={13} className="safe-select-arrow" aria-hidden="true" />
      </button>

      {open && (
        <div
          ref={listRef}
          id={listId}
          role="listbox"
          aria-multiselectable={isMultiple || undefined}
          className="ant-select-dropdown safe-select-dropdown"
          onKeyDown={handleKeyDown}
        >
          {showSearch && (
            <div className="safe-select-search">
              <input
                ref={searchRef}
                type="text"
                className="safe-select-search-input"
                value={search}
                placeholder="搜索..."
                onChange={(e) => {
                  const next = e.target.value;
                  setSearch(next);
                  setActiveIndex(0);
                  onSearch?.(next);
                }}
              />
            </div>
          )}
          <div className="safe-select-list">
            {filteredOptions.length === 0 ? (
              <div className="safe-select-empty">{notFoundContent}</div>
            ) : (
              filteredOptions.map((opt, idx) => {
                const isSelected = opt.value !== undefined && selectedValues.includes(opt.value);
                const isActive = idx === activeIndex;
                return (
                  <div
                    key={`${String(opt.value ?? idx)}-${idx}`}
                    role="option"
                    aria-selected={isSelected}
                    aria-disabled={opt.disabled || undefined}
                    className={[
                      "ant-select-item",
                      "ant-select-item-option",
                      "safe-select-option",
                      isSelected ? "ant-select-item-option-selected safe-select-option-selected" : "",
                      isActive ? "ant-select-item-option-active safe-select-option-active" : "",
                      opt.disabled ? "ant-select-item-option-disabled safe-select-option-disabled" : "",
                    ].filter(Boolean).join(" ")}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => {
                      if (isMultiple) toggleMultiple(opt);
                      else commitSingle(opt);
                    }}
                  >
                    <span className="ant-select-item-option-content safe-select-option-label">
                      {opt.label ?? String(opt.value ?? "")}
                    </span>
                    {isSelected && <Check size={13} className="safe-select-check" aria-hidden="true" />}
                  </div>
                );
              })
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export interface SafeAutoCompleteProps {
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  onSelect?: (value: string, option?: SafeSelectOption) => void;
  options?: SafeSelectOption[];
  placeholder?: string;
  disabled?: boolean;
  style?: CSSProperties;
  className?: string;
  id?: string;
  "aria-label"?: string;
  [key: string]: unknown;
}

/** Portal-free, animation-free drop-in replacement for Ant Design AutoComplete. */
export function SafeAutoComplete({
  value: controlledValue,
  defaultValue = "",
  onChange,
  onSelect,
  options = [],
  placeholder,
  disabled,
  style,
  className,
  id,
  "aria-label": ariaLabel,
}: SafeAutoCompleteProps) {
  const isControlled = controlledValue !== undefined;
  const [internalValue, setInternalValue] = useState(defaultValue);
  const currentValue = isControlled ? controlledValue : internalValue;
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const flatOptions = useMemo(() => flattenOptions(options), [options]);
  const filtered = useMemo(() => {
    const query = String(currentValue ?? "").trim().toLowerCase();
    if (!query) return flatOptions;
    const matches = flatOptions.filter((opt) =>
      optionText(opt).toLowerCase().includes(query)
      || String(opt.value ?? "").toLowerCase().includes(query));
    return matches.length ? matches : flatOptions;
  }, [flatOptions, currentValue]);

  useLayoutEffect(() => {
    if (!open) return;
    positionDropdown(inputRef.current, listRef.current);
  }, [open, filtered.length]);

  useEffect(() => {
    if (!open) return;
    const reposition = () => positionDropdown(inputRef.current, listRef.current);
    const handlePointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", handlePointerDown, true);
    window.addEventListener("resize", reposition);
    window.addEventListener("scroll", reposition, true);
    return () => {
      document.removeEventListener("mousedown", handlePointerDown, true);
      window.removeEventListener("resize", reposition);
      window.removeEventListener("scroll", reposition, true);
    };
  }, [open]);

  function update(next: string) {
    if (!isControlled) setInternalValue(next);
    onChange?.(next);
  }

  return (
    <div ref={rootRef} className={`ant-select ant-select-auto-complete safe-select ${className ?? ""}`} style={style}>
      <input
        ref={inputRef}
        id={id}
        type="text"
        role="combobox"
        aria-label={ariaLabel}
        aria-expanded={open}
        className="safe-select-input"
        value={currentValue ?? ""}
        placeholder={placeholder}
        disabled={disabled}
        onFocus={() => { if (!disabled) setOpen(true); }}
        onClick={() => { if (!disabled) setOpen(true); }}
        onChange={(e) => {
          update(e.target.value);
          if (!open) setOpen(true);
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") setOpen(false);
        }}
      />
      {open && filtered.length > 0 && (
        <div ref={listRef} className="ant-select-dropdown safe-select-dropdown" role="listbox">
          <div className="safe-select-list">
            {filtered.map((opt, idx) => {
              const val = String(opt.value ?? "");
              const isSelected = val === currentValue;
              return (
                <div
                  key={`${val}-${idx}`}
                  role="option"
                  aria-selected={isSelected}
                  className={[
                    "ant-select-item",
                    "ant-select-item-option",
                    "safe-select-option",
                    isSelected ? "ant-select-item-option-selected safe-select-option-selected" : "",
                  ].filter(Boolean).join(" ")}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => {
                    update(val);
                    onSelect?.(val, opt);
                    setOpen(false);
                  }}
                >
                  <span className="ant-select-item-option-content safe-select-option-label">
                    {opt.label ?? val}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

export default SafeSelect;
