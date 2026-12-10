// Keeps a panel or page render error from unmounting the whole workbench
// (which would leave the user on a blank white screen with no way back).
import { Component, type ErrorInfo, type ReactNode } from "react";
import { copyTextWithFallback, recordRendererCrash, type CrashRecord } from "./crash-guard";

interface PanelErrorBoundaryProps {
  children: ReactNode;
  context?: string;
  onReset?: () => void;
  resetLabel?: string;
}

interface PanelErrorBoundaryState {
  error?: Error;
  record?: CrashRecord;
  copied?: boolean;
}

export default class PanelErrorBoundary extends Component<
  PanelErrorBoundaryProps,
  PanelErrorBoundaryState
> {
  state: PanelErrorBoundaryState = {};

  static getDerivedStateFromError(error: Error): PanelErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    const record = recordRendererCrash("react-boundary", error, {
      context: this.props.context,
      componentStack: info.componentStack ?? undefined,
    });
    this.setState({ record });
  }

  render() {
    if (this.state.error) {
      const details = [
        `时间: ${this.state.record?.timestamp ?? new Date().toISOString()}`,
        this.props.context ? `模块: ${this.props.context}` : "",
        `错误: ${this.state.error.message}`,
        this.state.error.stack ? `\n堆栈:\n${this.state.error.stack}` : "",
        this.state.record?.componentStack ? `\n组件栈:\n${this.state.record.componentStack}` : "",
      ].filter(Boolean).join("\n");

      return (
        <div
          role="alert"
          style={{
            padding: 20,
            margin: 12,
            borderRadius: 6,
            border: "1px solid #fecaca",
            background: "#fff5f5",
            color: "#991b1b",
            fontSize: 12,
            lineHeight: 1.5,
            maxHeight: "100%",
            overflow: "auto",
          }}
        >
          <div style={{ fontWeight: 600, fontSize: 13, marginBottom: 6 }}>
            {this.props.context ? `${this.props.context} 发生异常，已自动拦截以防止白屏` : "页面渲染异常，已自动拦截以防止白屏"}
          </div>
          <div style={{ color: "#7f1d1d", marginBottom: 10 }}>{this.state.error.message}</div>
          <div style={{ display: "flex", gap: 8, marginBottom: 10 }}>
            <button
              type="button"
              style={{
                padding: "4px 12px",
                cursor: "pointer",
                borderRadius: 4,
                border: "1px solid #dc2626",
                background: "#dc2626",
                color: "#ffffff",
                fontSize: 12,
              }}
              onClick={() => {
                this.setState({ error: undefined, record: undefined, copied: false });
                this.props.onReset?.();
              }}
            >
              {this.props.resetLabel ?? "重试恢复"}
            </button>
            <button
              type="button"
              style={{
                padding: "4px 12px",
                cursor: "pointer",
                borderRadius: 4,
                border: "1px solid #d8dee6",
                background: "#ffffff",
                color: "#202b38",
                fontSize: 12,
              }}
              onClick={() => {
                void copyTextWithFallback(details).then(() => this.setState({ copied: true })).catch(() => undefined);
              }}
            >
              {this.state.copied ? "已复制异常日志" : "复制异常详情"}
            </button>
          </div>
          <details style={{ fontSize: 11, color: "#64748b" }}>
            <summary style={{ cursor: "pointer" }}>查看异常堆栈（已记录到本地崩溃日志）</summary>
            <pre style={{ marginTop: 6, whiteSpace: "pre-wrap", wordBreak: "break-word", background: "#ffffff", padding: 8, borderRadius: 4, border: "1px solid #e2e8f0" }}>
              {details}
            </pre>
          </details>
        </div>
      );
    }
    return this.props.children;
  }
}
