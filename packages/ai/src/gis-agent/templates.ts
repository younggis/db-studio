import { randomUUID } from "node:crypto";
import type {
  DatasetHandle,
  DatasetHandleId,
  DatasetHandleMetadata,
  PlanStepSummary,
  RiskLevel,
  SessionScope,
} from "./types.js";

export class TemplateError extends Error {
  constructor(message: string, readonly code: string) {
    super(message);
    this.name = "TemplateError";
  }
}

export interface PipelineTemplateInput {
  /** Original handle ID used by the recorded steps (e.g. L1). */
  handleId: DatasetHandleId;
  displayName: string;
  metadata: DatasetHandleMetadata;
}

export interface PipelineTemplateStep {
  index: number;
  title: string;
  toolName: string;
  risk: RiskLevel;
  args: Record<string, unknown>;
  inputHandles: DatasetHandleId[];
  outputHandle?: DatasetHandleId;
}

export interface GisPipelineTemplate {
  version: 1;
  id: string;
  name: string;
  description?: string;
  createdAt: string;
  sourceRunId: string;
  inputs: PipelineTemplateInput[];
  steps: PipelineTemplateStep[];
  /** Final temporary outputs that are not consumed by later template steps. */
  outputs: DatasetHandleId[];
}

export interface CompilePipelineTemplateInput {
  name: string;
  description?: string;
  sourceRunId: string;
  plan: PlanStepSummary[];
  scope: SessionScope;
  id?: string;
  createdAt?: string;
}

const SECRET_KEY = /(api[-_]?key|password|passwd|pwd|secret|token|authorization|private[-_]?key|connection[-_]?string|credential)/i;
const HANDLE_PATTERN = /^[LT]\d+$/;
const RISK_LEVELS: RiskLevel[] = ["L1", "L2", "L3"];

function cloneJson<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function collectHandleRefs(value: unknown, output: Set<DatasetHandleId>): void {
  if (typeof value === "string") {
    if (HANDLE_PATTERN.test(value)) output.add(value as DatasetHandleId);
    return;
  }
  if (Array.isArray(value)) {
    for (const item of value) collectHandleRefs(item, output);
    return;
  }
  if (value && typeof value === "object") {
    for (const entry of Object.values(value as Record<string, unknown>)) collectHandleRefs(entry, output);
  }
}

function assertNoSecretKeys(value: unknown, path = "args"): void {
  if (Array.isArray(value)) {
    value.forEach((item, index) => assertNoSecretKeys(item, `${path}[${index}]`));
    return;
  }
  if (!value || typeof value !== "object") return;
  for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
    if (SECRET_KEY.test(key)) {
      throw new TemplateError(`模板参数包含敏感字段 ${path}.${key}，拒绝保存。`, "TEMPLATE_SECRET_REJECTED");
    }
    assertNoSecretKeys(entry, `${path}.${key}`);
  }
}

function handleSortKey(handleId: DatasetHandleId): number {
  return Number(handleId.slice(1)) * 2 + (handleId.startsWith("L") ? 0 : 1);
}

function cloneMetadata(metadata: DatasetHandleMetadata): DatasetHandleMetadata {
  return {
    driver: metadata.driver,
    geometryType: metadata.geometryType,
    featureCount: metadata.featureCount,
    crsCode: metadata.crsCode,
    crsUnit: metadata.crsUnit,
    bbox: metadata.bbox ? [...metadata.bbox] as [number, number, number, number] : null,
    ...(metadata.encoding ? { encoding: metadata.encoding } : {}),
    ...(metadata.geometryColumn ? { geometryColumn: metadata.geometryColumn } : {}),
    fields: metadata.fields.map((field) => ({ ...field })),
  };
}

/**
 * Compiles a successful run plan into a reusable, deterministic ETL template.
 * Only completed steps are accepted; no credentials or absolute local paths
 * are embedded because steps reference handles and inputs store metadata only.
 */
export function compilePipelineTemplate(input: CompilePipelineTemplateInput): GisPipelineTemplate {
  const name = typeof input.name === "string" ? input.name.trim() : "";
  if (!name || name.length > 100) {
    throw new TemplateError("模板名称必须为 1-100 个字符。", "INVALID_TEMPLATE");
  }
  const description = input.description?.trim();
  if (description && description.length > 500) {
    throw new TemplateError("模板描述不能超过 500 个字符。", "INVALID_TEMPLATE");
  }
  if (!input.sourceRunId?.trim()) {
    throw new TemplateError("缺少来源运行标识 sourceRunId。", "INVALID_TEMPLATE");
  }
  const plan = Array.isArray(input.plan) ? input.plan : [];
  if (plan.length === 0) throw new TemplateError("运行计划为空，无法保存为模板。", "EMPTY_TEMPLATE");
  const incomplete = plan.find((step) => step.status === "failed" || step.status === "aborted");
  if (incomplete) {
    throw new TemplateError(`运行包含未成功步骤（${incomplete.toolName}: ${incomplete.status}），不能保存为可复用模板。`, "TEMPLATE_NOT_SUCCESSFUL");
  }
  const completed = plan.filter((step) => step.status === "completed");
  if (completed.length === 0) {
    throw new TemplateError("运行没有已完成的步骤，无法保存为模板。", "EMPTY_TEMPLATE");
  }
  const stepHandleRefs = new Map<string, Set<DatasetHandleId>>();
  for (const step of completed) {
    if (typeof step.toolName !== "string" || !/^gis_[a-z_]+$/.test(step.toolName)) {
      throw new TemplateError(`步骤 ${step.stepId} 使用了未授权的工具名 ${String(step.toolName)}。`, "TEMPLATE_TOOL_REJECTED");
    }
    const args = step.args ? cloneJson(step.args) : {};
    assertNoSecretKeys(args);
    if (!RISK_LEVELS.includes(step.risk)) {
      throw new TemplateError(`步骤 ${step.stepId} 风险级别无效。`, "INVALID_TEMPLATE");
    }
    const refs = new Set<DatasetHandleId>();
    collectHandleRefs(args, refs);
    for (const handleId of step.inputHandles ?? []) {
      if (HANDLE_PATTERN.test(handleId)) refs.add(handleId);
    }
    stepHandleRefs.set(step.stepId, refs);
    if (step.outputHandle && !/^T\d+$/.test(step.outputHandle)) {
      throw new TemplateError(`步骤 ${step.stepId} 输出句柄无效：${String(step.outputHandle)}`, "INVALID_TEMPLATE");
    }
  }
  const inputIds = new Set<DatasetHandleId>();
  for (const refs of stepHandleRefs.values()) {
    for (const handleId of refs) if (handleId.startsWith("L")) inputIds.add(handleId);
  }
  if (inputIds.size === 0) {
    throw new TemplateError("模板至少需要引用一个已选择的工作集输入句柄（L1…）。", "EMPTY_TEMPLATE");
  }
  const inputs: PipelineTemplateInput[] = [...inputIds]
    .sort((a, b) => handleSortKey(a) - handleSortKey(b))
    .map((handleId) => {
      const handle = input.scope.activeInputs.get(handleId);
      if (!handle) {
        throw new TemplateError(`步骤引用了不存在的工作集输入句柄 ${handleId}。`, "UNKNOWN_INPUT_HANDLE");
      }
      return {
        handleId,
        displayName: handle.displayName,
        metadata: cloneMetadata(handle.metadata),
      };
    });

  const steps: PipelineTemplateStep[] = completed.map((step, index) => ({
    index,
    title: step.title,
    toolName: step.toolName,
    risk: step.risk,
    args: step.args ? cloneJson(step.args) : {},
    inputHandles: [...(step.inputHandles ?? [])],
    ...(step.outputHandle ? { outputHandle: step.outputHandle } : {}),
  }));

  const finalOutputIds: DatasetHandleId[] = [];
  for (let index = 0; index < steps.length; index += 1) {
    const output = steps[index]!.outputHandle;
    if (!output) continue;
    let usedLater = false;
    for (let later = index + 1; later < steps.length; later += 1) {
      const refs = stepHandleRefs.get(completed[later]!.stepId);
      if (refs?.has(output)) {
        usedLater = true;
        break;
      }
    }
    if (!usedLater && !finalOutputIds.includes(output)) finalOutputIds.push(output);
  }
  if (finalOutputIds.length === 0) {
    const lastOutput = [...steps].reverse().find((step) => step.outputHandle)?.outputHandle;
    if (lastOutput) finalOutputIds.push(lastOutput);
  }

  const id = input.id?.trim() || `tpl-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}`;
  if (!/^[A-Za-z0-9_.:-]{1,128}$/.test(id)) {
    throw new TemplateError("模板 ID 只能包含字母、数字、下划线、点、冒号和短横线。", "INVALID_TEMPLATE");
  }
  return {
    version: 1,
    id,
    name,
    ...(description ? { description } : {}),
    createdAt: input.createdAt ?? new Date().toISOString(),
    sourceRunId: input.sourceRunId,
    inputs,
    steps,
    outputs: finalOutputIds,
  };
}

/** Validates a template loaded from disk or IPC before it can be replayed. */
export function validatePipelineTemplate(value: unknown): GisPipelineTemplate {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new TemplateError("模板必须是 JSON 对象。", "INVALID_TEMPLATE");
  }
  const record = value as Record<string, unknown>;
  if (record.version !== 1) throw new TemplateError("不支持的模板版本。", "INVALID_TEMPLATE");
  if (typeof record.id !== "string" || !/^[A-Za-z0-9_.:-]{1,128}$/.test(record.id)) {
    throw new TemplateError("模板 ID 无效。", "INVALID_TEMPLATE");
  }
  if (typeof record.name !== "string" || !record.name.trim() || record.name.length > 100) {
    throw new TemplateError("模板名称无效。", "INVALID_TEMPLATE");
  }
  if (typeof record.createdAt !== "string" || typeof record.sourceRunId !== "string") {
    throw new TemplateError("模板缺少 created/sourceRunId 元数据。", "INVALID_TEMPLATE");
  }
  if (!Array.isArray(record.inputs) || record.inputs.length === 0 || record.inputs.length > 100) {
    throw new TemplateError("模板必须包含 1-100 个输入句柄。", "INVALID_TEMPLATE");
  }
  const inputIds = new Set<string>();
  const inputs: PipelineTemplateInput[] = record.inputs.map((entry) => {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new TemplateError("模板输入定义无效。", "INVALID_TEMPLATE");
    }
    const item = entry as Record<string, unknown>;
    if (typeof item.handleId !== "string" || !/^L\d+$/.test(item.handleId)) {
      throw new TemplateError("模板输入句柄必须为 L<n>。", "INVALID_TEMPLATE");
    }
    if (inputIds.has(item.handleId)) throw new TemplateError(`模板输入句柄重复：${item.handleId}`, "INVALID_TEMPLATE");
    inputIds.add(item.handleId);
    if (typeof item.displayName !== "string" || !item.displayName) {
      throw new TemplateError("模板输入缺少 displayName。", "INVALID_TEMPLATE");
    }
    const metadata = item.metadata;
    if (!metadata || typeof metadata !== "object" || Array.isArray(metadata)) {
      throw new TemplateError("模板输入缺少 metadata。", "INVALID_TEMPLATE");
    }
    const meta = metadata as Record<string, unknown>;
    if (typeof meta.geometryType !== "string" || typeof meta.driver !== "string"
      || !Array.isArray(meta.fields) || typeof meta.crsUnit !== "string") {
      throw new TemplateError("模板输入 metadata 格式无效。", "INVALID_TEMPLATE");
    }
    return {
      handleId: item.handleId as DatasetHandleId,
      displayName: item.displayName,
      metadata: cloneMetadata(meta as unknown as DatasetHandleMetadata),
    };
  });
  if (!Array.isArray(record.steps) || record.steps.length === 0 || record.steps.length > 200) {
    throw new TemplateError("模板必须包含 1-200 个步骤。", "INVALID_TEMPLATE");
  }
  const outputsInSteps = new Set<string>();
  const steps: PipelineTemplateStep[] = record.steps.map((entry, index) => {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new TemplateError(`模板步骤 ${index} 无效。`, "INVALID_TEMPLATE");
    }
    const step = entry as Record<string, unknown>;
    if (typeof step.toolName !== "string" || !/^gis_[a-z_]+$/.test(step.toolName)) {
      throw new TemplateError(`模板步骤 ${index} 工具名未授权：${String(step.toolName)}`, "TEMPLATE_TOOL_REJECTED");
    }
    if (!step.args || typeof step.args !== "object" || Array.isArray(step.args)) {
      throw new TemplateError(`模板步骤 ${index} args 必须是对象。`, "INVALID_TEMPLATE");
    }
    assertNoSecretKeys(step.args);
    if (typeof step.risk !== "string" || !RISK_LEVELS.includes(step.risk as RiskLevel)) {
      throw new TemplateError(`模板步骤 ${index} 风险级别无效。`, "INVALID_TEMPLATE");
    }
    const outputHandle = typeof step.outputHandle === "string" && /^T\d+$/.test(step.outputHandle)
      ? step.outputHandle as DatasetHandleId
      : undefined;
    if (step.outputHandle !== undefined && !outputHandle) {
      throw new TemplateError(`模板步骤 ${index} 输出句柄无效。`, "INVALID_TEMPLATE");
    }
    if (outputHandle) {
      if (outputsInSteps.has(outputHandle)) {
        throw new TemplateError(`模板步骤输出句柄重复：${outputHandle}`, "INVALID_TEMPLATE");
      }
      outputsInSteps.add(outputHandle);
    }
    return {
      index,
      title: typeof step.title === "string" && step.title ? step.title.slice(0, 200) : step.toolName,
      toolName: step.toolName,
      risk: step.risk as RiskLevel,
      args: cloneJson(step.args as Record<string, unknown>),
      inputHandles: Array.isArray(step.inputHandles)
        ? step.inputHandles.filter((item): item is DatasetHandleId => typeof item === "string" && HANDLE_PATTERN.test(item))
        : [],
      ...(outputHandle ? { outputHandle } : {}),
    };
  });
  const outputs = Array.isArray(record.outputs)
    ? record.outputs.filter((item): item is DatasetHandleId => typeof item === "string" && /^T\d+$/.test(item))
    : [];
  // Ensure every input handle referenced by any step is declared as a template input.
  for (const step of steps) {
    const refs = new Set<DatasetHandleId>();
    collectHandleRefs(step.args, refs);
    for (const ref of refs) {
      if (ref.startsWith("L") && !inputIds.has(ref)) {
        throw new TemplateError(`模板步骤 ${step.index} 引用了未声明的输入句柄 ${ref}。`, "INVALID_TEMPLATE");
      }
    }
  }
  return {
    version: 1,
    id: record.id,
    name: record.name.trim(),
    ...(typeof record.description === "string" && record.description ? { description: record.description } : {}),
    createdAt: record.createdAt,
    sourceRunId: record.sourceRunId,
    inputs,
    steps,
    outputs,
  };
}

/** Lists initial handle mapping requirements for a template. */
export function templateInputHandleIds(template: GisPipelineTemplate): DatasetHandleId[] {
  return template.inputs.map((input) => input.handleId);
}

/** Validates caller-supplied input handle mapping against a live session scope. */
export function validateTemplateMapping(
  template: GisPipelineTemplate,
  scope: SessionScope,
  mapping: Record<string, DatasetHandleId>,
): void {
  for (const input of template.inputs) {
    const mapped = mapping[input.handleId];
    if (!mapped) {
      throw new TemplateError(`模板输入 ${input.handleId}（${input.displayName}）缺少映射句柄。`, "TEMPLATE_INPUT_MISSING");
    }
    if (!scope.activeInputs.has(mapped)) {
      throw new TemplateError(`映射目标句柄 ${mapped} 不在当前会话工作集中。`, "TEMPLATE_INPUT_NOT_IN_SCOPE");
    }
  }
}

/**
 * Substitutes the template's recorded handle IDs with the current run's
 * active/temporary handles for one step, validating that all required
 * inputs or previous outputs have already been mapped.
 */
export function instantiateTemplateStepArgs(
  template: GisPipelineTemplate,
  stepIndex: number,
  mapping: Record<string, DatasetHandleId>,
): Record<string, unknown> {
  const step = template.steps[stepIndex];
  if (!step) throw new TemplateError(`模板步骤索引越界：${stepIndex}`, "INVALID_TEMPLATE");
  const refs = new Set<DatasetHandleId>();
  collectHandleRefs(step.args, refs);
  const knownInputs = new Set(template.inputs.map((input) => input.handleId));
  const priorOutputs = new Set(template.steps.slice(0, stepIndex).map((item) => item.outputHandle).filter(Boolean) as DatasetHandleId[]);
  for (const ref of refs) {
    if ((knownInputs.has(ref) || priorOutputs.has(ref)) && !mapping[ref]) {
      throw new TemplateError(`模板步骤 ${stepIndex} 引用的句柄 ${ref} 尚未映射。`, "TEMPLATE_INPUT_MISSING");
    }
  }
  const substituted = substituteTemplateHandles(step.args, mapping);
  return substituted as Record<string, unknown>;
}

function substituteTemplateHandles(value: unknown, mapping: Record<string, DatasetHandleId>): unknown {
  if (typeof value === "string") return mapping[value] ?? value;
  if (Array.isArray(value)) return value.map((item) => substituteTemplateHandles(item, mapping));
  if (value && typeof value === "object") {
    const output: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      output[key] = substituteTemplateHandles(entry, mapping);
    }
    return output;
  }
  return value;
}

export function defaultTemplateInputMapping(
  template: GisPipelineTemplate,
  scope: SessionScope,
): Record<string, DatasetHandleId> {
  const activeIds = [...scope.activeInputs.keys()].sort((a, b) => handleSortKey(a) - handleSortKey(b));
  if (activeIds.length < template.inputs.length) {
    throw new TemplateError(
      `模板需要 ${template.inputs.length} 个已选择输入图层，当前会话仅有 ${activeIds.length} 个。`,
      "TEMPLATE_INPUT_MISSING",
    );
  }
  const mapping: Record<string, DatasetHandleId> = {};
  template.inputs.forEach((input, index) => {
    mapping[input.handleId] = activeIds[index]!;
  });
  return mapping;
}

export function templateSummary(template: GisPipelineTemplate): {
  id: string;
  name: string;
  description?: string;
  createdAt: string;
  sourceRunId: string;
  stepCount: number;
  inputHandles: DatasetHandleId[];
  outputs: DatasetHandleId[];
} {
  return {
    id: template.id,
    name: template.name,
    ...(template.description ? { description: template.description } : {}),
    createdAt: template.createdAt,
    sourceRunId: template.sourceRunId,
    stepCount: template.steps.length,
    inputHandles: template.inputs.map((input) => input.handleId),
    outputs: [...template.outputs],
  };
}

export type { DatasetHandle };
