import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { Check, ChevronDown } from "lucide-react";

export interface InlineOption<T extends string = string> {
  value: T;
  label: string;
}

interface InlineSelectProps<T extends string> {
  value?: T;
  onChange?: (value: T) => void;
  options: InlineOption<T>[];
  id?: string;
  disabled?: boolean;
  placeholder?: string;
  listLabel?: string;
  "aria-required"?: boolean;
  "aria-invalid"?: boolean;
  "aria-describedby"?: string;
}

/**
 * A select that renders its options inline instead of through a portal.
 *
 * The connection dialog is used on Windows Server 2012 R2, where the renderer
 * runs on WebView2 109 in a remote session with software compositing. The
 * Ant Design popup (body portal, keyframe animation, virtual list and its
 * ResizeObserver measurement) is invisible on that combination, while this
 * plain button plus an inline list has no portal, no animation and no
 * measurement, so a click that reaches the field always shows the options.
 */
export default function InlineSelect<T extends string>({
  value,
  onChange,
  options,
  id,
  disabled,
  placeholder = "请选择",
  listLabel,
  "aria-required": ariaRequired,
  "aria-invalid": ariaInvalid,
  "aria-describedby": ariaDescribedBy,
}: InlineSelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(() => Math.max(0, options.findIndex((option) => option.value === value)));
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const keyboardOpen = useRef(false);
  const listId = useId();
  const selected = options.find((option) => option.value === value);

  // A click anywhere else closes the list. Capture phase keeps the dialog's
  // own handlers from acting on the click that only dismissed the list.
  useEffect(() => {
    if (!open) return;
    const handlePointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", handlePointerDown, true);
    return () => document.removeEventListener("mousedown", handlePointerDown, true);
  }, [open]);

  useLayoutEffect(() => {
    if (!open) return;
    setActiveIndex(Math.max(0, options.findIndex((option) => option.value === value)));
  }, [open, options, value]);

  // Keep the highlighted option visible when the list is longer than its box.
  useEffect(() => {
    if (!open) return;
    const item = listRef.current?.querySelector<HTMLElement>(`[data-index="${activeIndex}"]`);
    item?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, open]);

  // A list opened with the keyboard has to receive focus, otherwise the arrow
  // and Enter keys keep going to the trigger button.
  useLayoutEffect(() => {
    if (!open || !keyboardOpen.current) return;
    keyboardOpen.current = false;
    listRef.current?.focus();
  }, [open]);

  function commit(option: InlineOption<T>) {
    onChange?.(option.value);
    setOpen(false);
    triggerRef.current?.focus();
  }

  function handleTriggerKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      keyboardOpen.current = true;
      setOpen(true);
    }
  }

  function handleListKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    switch (event.key) {
      case "Escape":
        event.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
        break;
      case "Tab":
        setOpen(false);
        break;
      case "ArrowDown":
        event.preventDefault();
        setActiveIndex((index) => Math.min(options.length - 1, index + 1));
        break;
      case "ArrowUp":
        event.preventDefault();
        setActiveIndex((index) => Math.max(0, index - 1));
        break;
      case "Home":
        event.preventDefault();
        setActiveIndex(0);
        break;
      case "End":
        event.preventDefault();
        setActiveIndex(options.length - 1);
        break;
      case "Enter":
      case " ": {
        event.preventDefault();
        const option = options[activeIndex];
        if (option) commit(option);
        break;
      }
      default:
        break;
    }
  }

  return (
    <div className="conn-engine-select" ref={rootRef}>
      <button
        type="button"
        id={id}
        ref={triggerRef}
        className="conn-engine-trigger"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-required={ariaRequired}
        aria-invalid={ariaInvalid}
        aria-describedby={ariaDescribedBy}
        disabled={disabled}
        onClick={() => setOpen((current) => !current)}
        onKeyDown={handleTriggerKeyDown}
      >
        <span className="conn-engine-value">{selected?.label ?? placeholder}</span>
        <ChevronDown size={14} className={open ? "conn-engine-chevron is-open" : "conn-engine-chevron"} aria-hidden />
      </button>
      {open && (
        <div
          className="conn-engine-popup"
          id={listId}
          ref={listRef}
          role="listbox"
          aria-label={listLabel ?? placeholder}
          tabIndex={-1}
          onKeyDown={handleListKeyDown}
        >
          {options.map((option, index) => (
            <div
              key={option.value}
              role="option"
              data-index={index}
              aria-selected={option.value === value}
              className={[
                "conn-engine-option",
                index === activeIndex ? "is-active" : "",
                option.value === value ? "is-selected" : "",
              ].filter(Boolean).join(" ")}
              onMouseEnter={() => setActiveIndex(index)}
              // The list closes on mousedown anywhere outside itself; selecting
              // has to happen before the document handler can see it.
              onMouseDown={(event) => {
                event.preventDefault();
                commit(option);
              }}
            >
              <span>{option.label}</span>
              {option.value === value ? <Check size={13} aria-hidden /> : null}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
