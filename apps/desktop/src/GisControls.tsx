// Pure Ant Design GIS controls (vendor-free).
import type { ComponentProps } from "react";
import { Checkbox, Progress } from "antd";

type CheckboxProps = ComponentProps<typeof Checkbox>;
type ProgressProps = ComponentProps<typeof Progress>;

export function GisCheckbox(props: CheckboxProps) {
  return <Checkbox {...props} />;
}

export function GisProgress(props: ProgressProps) {
  return <Progress {...props} />;
}
