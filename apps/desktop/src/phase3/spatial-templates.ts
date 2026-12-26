// C5: Spatial Processing Templates (Spatial Harness Pipeline Templates)
// Saves verified import -> QA -> analysis/repair -> export steps and re-validates
// fields, CRS, and edition capabilities when datasource changes.

export type SpatialPipelineStepKind = "import" | "qa-check" | "repair" | "analysis" | "export";

export interface SpatialPipelineStep {
  stepId: string;
  title: string;
  kind: SpatialPipelineStepKind;
  toolName: string;
  riskLevel: "L1" | "L2" | "L3";
  params: Record<string, unknown>;
  requiredFields?: string[];
  requiresCrs?: boolean;
  supportedEditions?: Array<"web" | "rust">;
}

export interface SpatialPipelineTemplate {
  id: string;
  name: string;
  description?: string;
  expectedSrid?: number;
  steps: SpatialPipelineStep[];
  createdAt: number;
  updatedAt: number;
}

export interface TemplateRevalidationResult {
  valid: boolean;
  missingFields: string[];
  crsMismatch: boolean;
  unsupportedSteps: Array<{ stepId: string; title: string; reason: string }>;
  warnings: string[];
}

const SPATIAL_TEMPLATES_KEY = "db-studio:spatial-pipeline-templates:v1";

export function revalidateSpatialTemplate(
  template: SpatialPipelineTemplate,
  datasource: { fields: string[]; srid: number | null; edition: "web" | "rust" },
): TemplateRevalidationResult {
  const fieldSet = new Set(datasource.fields);
  const missingFieldsSet = new Set<string>();
  const unsupportedSteps: Array<{ stepId: string; title: string; reason: string }> = [];
  const warnings: string[] = [];

  for (const step of template.steps) {
    if (step.supportedEditions && !step.supportedEditions.includes(datasource.edition)) {
      unsupportedSteps.push({
        stepId: step.stepId,
        title: step.title,
        reason: `当前版本 (${datasource.edition}) 不支持步骤工具 ${step.toolName}`,
      });
    }
    for (const f of step.requiredFields ?? []) {
      if (!fieldSet.has(f)) missingFieldsSet.add(f);
    }
    if (step.requiresCrs && (!datasource.srid || datasource.srid <= 0)) {
      warnings.push(`步骤 "${step.title}" 需要明确的坐标系 (SRID)，当前数据源 CRS 未知`);
    }
  }

  const missingFields = Array.from(missingFieldsSet);
  if (missingFields.length > 0) {
    warnings.push(`新数据源缺少模板所需字段：${missingFields.join(", ")}`);
  }

  const crsMismatch =
    template.expectedSrid !== undefined &&
    datasource.srid !== null &&
    template.expectedSrid !== datasource.srid;
  if (crsMismatch) {
    warnings.push(`坐标系不一致：模板期望 EPSG:${template.expectedSrid}，新数据源为 EPSG:${datasource.srid}`);
  }

  return {
    valid: missingFields.length === 0 && unsupportedSteps.length === 0 && !crsMismatch && warnings.length === 0,
    missingFields,
    crsMismatch,
    unsupportedSteps,
    warnings,
  };
}

export function loadSpatialTemplates(): SpatialPipelineTemplate[] {
  try {
    const raw = localStorage.getItem(SPATIAL_TEMPLATES_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function saveSpatialTemplate(template: SpatialPipelineTemplate): SpatialPipelineTemplate[] {
  const next = [
    { ...template, updatedAt: Date.now() },
    ...loadSpatialTemplates().filter((t) => t.id !== template.id),
  ];
  try {
    localStorage.setItem(SPATIAL_TEMPLATES_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  return next;
}
