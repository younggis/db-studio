// B5: GIS Exchange Profiles / Presets
// Saves field mapping, encoding, CRS, write strategy, validation params, execution history,
// and performs preflight diff checks when source schema / target DB changes or overwrite mode is active.

export type ExchangeWriteStrategy = "create" | "append" | "overwrite";

export interface ExchangeFieldMappingEntry {
  sourceField: string;
  targetField: string;
  targetType?: string;
  include: boolean;
}

export interface ExchangeExecutionRecord {
  at: number;
  sourcePath: string;
  targetConnectionId: string;
  targetTable: string;
  status: "succeeded" | "failed" | "cancelled";
  rowCount?: number;
  message?: string;
}

export interface GisExchangeProfile {
  id: string;
  name: string;
  encoding: string;
  sourceCrs?: string;
  targetCrs?: string;
  writeStrategy: ExchangeWriteStrategy;
  targetConnectionId: string;
  targetTable: string;
  geomColumn: string;
  checkGeometry: boolean;
  fixInvalidGeometry: boolean;
  createSpatialIndex: boolean;
  fieldMappings: ExchangeFieldMappingEntry[];
  history: ExchangeExecutionRecord[];
  updatedAt: number;
}

export interface ExchangePreflightDiff {
  needsReconfirmation: boolean;
  addedSourceFields: string[];
  missingSourceFields: string[];
  targetChanged: boolean;
  overwriteWarning: boolean;
  warnings: string[];
}

const PROFILES_STORAGE_KEY = "db-studio:gis-exchange-profiles:v1";

export function loadExchangeProfiles(): GisExchangeProfile[] {
  try {
    const raw = localStorage.getItem(PROFILES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function saveExchangeProfile(profile: GisExchangeProfile): GisExchangeProfile[] {
  const next = [
    { ...profile, updatedAt: Date.now() },
    ...loadExchangeProfiles().filter((p) => p.id !== profile.id),
  ];
  try {
    localStorage.setItem(PROFILES_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  return next;
}

export function duplicateExchangeProfile(profile: GisExchangeProfile, newName?: string): GisExchangeProfile {
  return {
    ...profile,
    id: `gxp-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    name: newName ?? `${profile.name} (副本)`,
    history: [],
    updatedAt: Date.now(),
  };
}

export function preflightExchangeProfile(
  profile: GisExchangeProfile,
  currentSourceFields: string[],
  currentTarget: { connectionId: string; table: string },
): ExchangePreflightDiff {
  const profileSourceSet = new Set(profile.fieldMappings.map((f) => f.sourceField));
  const currentSourceSet = new Set(currentSourceFields);

  const addedSourceFields = currentSourceFields.filter((f) => !profileSourceSet.has(f));
  const missingSourceFields = profile.fieldMappings
    .filter((f) => f.include && !currentSourceSet.has(f.sourceField))
    .map((f) => f.sourceField);

  const targetChanged =
    profile.targetConnectionId !== currentTarget.connectionId ||
    profile.targetTable !== currentTarget.table;
  const overwriteWarning = profile.writeStrategy === "overwrite";

  const warnings: string[] = [];
  if (missingSourceFields.length > 0) {
    warnings.push(`源文件缺少方案中已映射的字段：${missingSourceFields.join(", ")}`);
  }
  if (addedSourceFields.length > 0) {
    warnings.push(`源文件新增未映射字段：${addedSourceFields.join(", ")}`);
  }
  if (targetChanged) {
    warnings.push(`目标库/目标表已从 ${profile.targetTable} 变更为 ${currentTarget.table}`);
  }
  if (overwriteWarning) {
    warnings.push("当前写入策略为覆盖 (overwrite)，执行前必须重新预检并确认");
  }

  return {
    needsReconfirmation: warnings.length > 0,
    addedSourceFields,
    missingSourceFields,
    targetChanged,
    overwriteWarning,
    warnings,
  };
}
