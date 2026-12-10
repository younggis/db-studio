import { useState } from "react";
import { Input } from "antd";

export type DelimiterPreset = "," | "\t" | "|" | ";" | "custom";

export interface DelimiterValue {
  preset: DelimiterPreset;
  custom: string;
}

const STORAGE_KEY = "db-studio:text-delimiter";

const PRESETS: Array<{ value: DelimiterPreset; label: string; title: string }> = [
  { value: ",", label: "逗号 (,)", title: "标准 CSV（字段含逗号时自动加双引号）" },
  { value: "\t", label: "制表符 (Tab)", title: "TSV 制表符分隔，推荐用于包含 WKT 坐标逗号的表" },
  { value: "|", label: "竖线 (|)", title: "竖线分隔，推荐用于包含 WKT 坐标逗号的表" },
  { value: ";", label: "分号 (;)", title: "分号分隔" },
  { value: "custom", label: "自定义", title: "输入任意自定义分隔符（如 ||、^ 等）" },
];

export function loadSavedDelimiter(): DelimiterValue {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return { preset: ",", custom: "|" };
    if (raw === "," || raw === "\t" || raw === "|" || raw === ";") {
      return { preset: raw, custom: "|" };
    }
    return { preset: "custom", custom: raw };
  } catch {
    return { preset: ",", custom: "|" };
  }
}

export function savePreferredDelimiter(delimiter: string): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, delimiter);
  } catch {
    // Ignore storage quota or sandbox errors.
  }
}

export function resolveDelimiter(value: DelimiterValue): string {
  const raw = value.preset === "custom" ? value.custom : value.preset;
  const normalized = raw === "\\t" ? "\t" : raw;
  if (!normalized || /["\r\n]/.test(normalized)) {
    throw new Error("文本分隔符不能为空，且不能包含双引号或换行符。");
  }
  return normalized;
}

export function extensionForDelimiter(delimiter: string): "csv" | "tsv" | "txt" {
  if (delimiter === "\t") return "tsv";
  if (delimiter === "," || delimiter === ";") return "csv";
  return "txt";
}

export function TextDelimiterPicker({
  value,
  onChange,
  hint,
}: {
  value: DelimiterValue;
  onChange: (next: DelimiterValue) => void;
  hint?: string;
}) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ fontSize: 12, fontWeight: 500, color: "#334155" }}>文本分隔符</div>
      <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
        {PRESETS.map((item) => {
          const active = value.preset === item.value;
          return (
            <button
              key={item.value}
              type="button"
              title={item.title}
              onClick={() => onChange({ ...value, preset: item.value })}
              style={{
                height: 26,
                padding: "0 10px",
                borderRadius: 4,
                fontSize: 12,
                cursor: "pointer",
                border: active ? "1px solid #1677ff" : "1px solid #d8dee6",
                background: active ? "#e9f1ff" : "#ffffff",
                color: active ? "#0958d9" : "#202b38",
                fontWeight: active ? 600 : 400,
              }}
            >
              {item.label}
            </button>
          );
        })}
      </div>
      {value.preset === "custom" && (
        <Input
          size="small"
          aria-label="自定义分隔符"
          placeholder="输入自定义分隔符，例如 |、||、^ 或 \t"
          value={value.custom}
          maxLength={8}
          onChange={(event) => onChange({ ...value, custom: event.target.value })}
          style={{ maxWidth: 260 }}
        />
      )}
      {hint && <div style={{ fontSize: 11, color: "#64748b", lineHeight: 1.4 }}>{hint}</div>}
    </div>
  );
}

/**
 * Self-contained wrapper for Modal.confirm content where parent state cannot
 * re-render the modal body automatically.
 */
export function UncontrolledDelimiterField({
  initialValue,
  onChange,
  hint,
}: {
  initialValue: DelimiterValue;
  onChange: (next: DelimiterValue) => void;
  hint?: string;
}) {
  const [value, setValue] = useState<DelimiterValue>(initialValue);
  return (
    <TextDelimiterPicker
      value={value}
      hint={hint}
      onChange={(next) => {
        setValue(next);
        onChange(next);
      }}
    />
  );
}
