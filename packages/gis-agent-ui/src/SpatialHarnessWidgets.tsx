import React from "react";
import type {
  FailureFrame,
  GuardrailDecision,
  SpatialManifest,
  VerifierReport,
} from "@db-studio/gis-agent";
import type { GisAgentUiPlanStep } from "./gis-agent-state.js";

/**
 * #7 Spatial Agent Workspace UI widgets:
 * - Spatial Manifest pills + cross-layer conflict banner
 * - Step-level Guardrail & Verifier badges
 * - Paused-on-Error resumable continuation card
 * - Pipeline DAG lineage strip + Compile-to-GP action
 * - Print Layout preview & multi-turn refinement chips
 */

export function SpatialManifestStrip(props: {
  manifests: Record<string, SpatialManifest>;
  onReferenceHandle?: (handleId: string) => void;
}) {
  const list = Object.values(props.manifests);
  if (list.length === 0) return null;

  const warnings = Array.from(
    new Set(list.flatMap((m) => m.crossLayerWarnings ?? [])),
  );

  return (
    <div className="sh-manifest-strip">
      <div className="sh-manifest-pills">
        {list.map((m) => (
          <button
            key={m.handleId}
            type="button"
            className="sh-manifest-pill"
            title={`${m.displayName} | CRS: ${m.crs.code ?? "未知"} (${m.crs.unit}) | 要素: ${m.featureCount ?? "未知"}`}
            onClick={() => props.onReferenceHandle?.(m.handleId)}
          >
            <span className="sh-pill-handle">@{m.handleId}</span>
            <span className="sh-pill-meta">
              {m.crs.code ?? "未知CRS"} · {m.featureCount ?? "?"}要素
            </span>
          </button>
        ))}
      </div>
      {warnings.length > 0 && (
        <div className="sh-cross-warning-banner" role="alert">
          <strong>空间冲突预警：</strong>
          <span>{warnings.join("；")}</span>
        </div>
      )}
    </div>
  );
}

export function StepHarnessBadges(props: {
  verifierReport?: VerifierReport;
  guardrailDecisions?: GuardrailDecision[];
}) {
  const { verifierReport, guardrailDecisions } = props;
  if (!verifierReport && (!guardrailDecisions || guardrailDecisions.length === 0)) {
    return null;
  }

  return (
    <div className="sh-step-badges">
      {guardrailDecisions?.map((d, idx) => (
        <span
          key={`${d.ruleCode}-${idx}`}
          className={`sh-badge sh-badge-${d.action === "block_with_hint" ? "fail" : "warn"}`}
          title={d.suggestedFix ?? d.message}
        >
          护栏 [{d.ruleCode}]
        </span>
      ))}
      {verifierReport && (
        <span
          className={`sh-badge sh-badge-${verifierReport.passed ? "pass" : "fail"}`}
          title={verifierReport.checks.map((c) => `${c.name}: ${c.detail}`).join("\n")}
        >
          {verifierReport.passed ? "✓ 空间校验通过" : "✕ 空间校验异常"}
        </span>
      )}
    </div>
  );
}

export function PausedOnErrorCard(props: {
  frame: FailureFrame;
  onQuickResume: (followUpPrompt: string) => void;
}) {
  const { frame, onQuickResume } = props;
  const preserved = frame.preservedHandles.length
    ? frame.preservedHandles.map((h) => `@${h}`).join(", ")
    : "无";

  return (
    <div className="sh-paused-card" role="region" aria-label="Paused-on-Error 断点续跑">
      <div className="sh-paused-header">
        <span className="sh-paused-tag">Paused-on-Error · 断点已保留</span>
        <span className="sh-paused-step">
          失败步骤：{frame.stepTitle}（{frame.toolName}）
        </span>
      </div>
      <div className="sh-paused-error">
        [{frame.errorCode}] {frame.errorMessage}
      </div>
      <div className="sh-paused-meta">
        已保留的前序中间句柄：{preserved}（续跑将直接复用，无需从头重算）
      </div>
      <div className="sh-paused-actions">
        <button
          type="button"
          className="sh-btn sh-btn-primary"
          onClick={() =>
            onQuickResume(
              `步骤 ${frame.stepTitle}（${frame.toolName}）失败：${frame.errorMessage}。请复用已保留句柄 ${preserved}，先自动排查并修复前置问题（如几何有效性或坐标系），然后从断点继续执行。`,
            )
          }
        >
          自动修复并续跑
        </button>
        <button
          type="button"
          className="sh-btn"
          onClick={() =>
            onQuickResume(
              `请保留前序产物 ${preserved}，调整 ${frame.toolName} 的参数或改用替代算子重新尝试该步骤。`,
            )
          }
        >
          换参重试该步
        </button>
      </div>
    </div>
  );
}

export function PipelineLineageBar(props: {
  plan: GisAgentUiPlanStep[];
  onCompileToGp?: (targetHandle: string) => void;
}) {
  const completedOutputs = props.plan.filter(
    (s) => s.status === "completed" && s.outputHandle,
  );
  if (completedOutputs.length === 0) return null;
  const lastHandle = completedOutputs[completedOutputs.length - 1]!.outputHandle!;

  return (
    <div className="sh-lineage-bar">
      <div className="sh-lineage-nodes">
        {completedOutputs.map((step, i) => (
          <React.Fragment key={step.stepId}>
            {i > 0 && <span className="sh-lineage-arrow">→</span>}
            <span className="sh-lineage-node" title={step.toolName}>
              {step.title} (<strong>@{step.outputHandle}</strong>)
            </span>
          </React.Fragment>
        ))}
      </div>
      {props.onCompileToGp && (
        <button
          type="button"
          className="sh-btn sh-btn-subtle"
          onClick={() => props.onCompileToGp?.(lastHandle)}
        >
          固化为 GP 模板
        </button>
      )}
    </div>
  );
}

export function PrintLayoutPreviewCard(props: {
  previewImagesByStep: Record<string, string>;
  onRefineMap?: (instruction: string) => void;
}) {
  const entries = Object.entries(props.previewImagesByStep);
  if (entries.length === 0) return null;
  const [stepId, imagePath] = entries[entries.length - 1]!;

  return (
    <div className="sh-print-preview">
      <div className="sh-print-header">
        <span>专题出图预览（步骤 {stepId}）</span>
        <span className="sh-print-path" title={imagePath}>{imagePath}</span>
      </div>
      {props.onRefineMap && (
        <div className="sh-print-chips">
          <button
            type="button"
            className="sh-chip"
            onClick={() => props.onRefineMap?.("将专题图底图切换为深色底图（carto_dark）并重新预览")}
          >
            换深色底图
          </button>
          <button
            type="button"
            className="sh-chip"
            onClick={() => props.onRefineMap?.("将专题图底图切换为卫星影像底图（satellite_hybrid）并重新预览")}
          >
            叠加卫星图
          </button>
          <button
            type="button"
            className="sh-chip"
            onClick={() => props.onRefineMap?.("按当前样式导出 300 DPI 高清 PNG 专题图（含图例、比例尺与指北针）")}
          >
            导出 300 DPI 高清图
          </button>
        </div>
      )}
    </div>
  );
}
