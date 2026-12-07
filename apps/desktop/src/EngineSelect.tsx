import type { DatabaseEngine } from "@db-studio/shared";
import InlineSelect from "./InlineSelect";

export interface EngineOption {
  value: DatabaseEngine;
  label: string;
}

interface EngineSelectProps {
  value?: DatabaseEngine;
  onChange?: (value: DatabaseEngine) => void;
  options: EngineOption[];
  id?: string;
  disabled?: boolean;
  "aria-required"?: boolean;
  "aria-invalid"?: boolean;
  "aria-describedby"?: string;
}

/**
 * The database-engine picker of the connection dialog.
 *
 * It is deliberately not an Ant Design `Select`. The dialog lives in a portal,
 * the form re-renders on every keystroke and Windows Server 2012 R2 runs the
 * same renderer on a software compositor; the rc-select popup (body portal,
 * keyframe animation, virtual list and its ResizeObserver measurement) is the
 * most fragile thing in that combination. A plain button with an inline list
 * has no portal and no animation, so a click that reaches the field always
 * shows the options. See `InlineSelect`.
 */
export default function EngineSelect(props: EngineSelectProps) {
  return <InlineSelect {...props} placeholder="选择数据库类型" listLabel="数据库类型" />;
}
