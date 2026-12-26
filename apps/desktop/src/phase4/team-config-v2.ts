// D5: Team Config Package v2
// - Selective sharing of project layouts, parameterized SQL templates, GIS exchange profiles, and spatial QA rules
// - Export strictly strips credentials, unsaved SQL draft bodies, raw query results, and sensitive local paths
// - Import previews overwrite scope, handles conflicts (skip/overwrite/rename), and checks schema version

import { sanitizeTemplateForStorage, type ParameterizedSqlTemplate } from "../phase2/parameterized-sql";
import type { GisExchangeProfile } from "../phase2/exchange-profiles";
import type { SpatialQaConfig } from "../phase3/spatial-qa";
import type { WorkspaceLayoutSnapshot } from "../phase1/workspace-session";

export const TEAM_CONFIG_V2_VERSION = 2;

export interface TeamConfigExportSelection {
  includeLayouts: boolean;
  includeSqlTemplates: boolean;
  includeExchangeProfiles: boolean;
  includeSpatialQaRules: boolean;
}

export interface TeamConfigV2Bundle {
  schemaVersion: number;
  exportedAt: string;
  projectLayouts?: Record<string, WorkspaceLayoutSnapshot>;
  parameterizedSqlTemplates?: ParameterizedSqlTemplate[];
  gisExchangeProfiles?: Array<Omit<GisExchangeProfile, "history">>;
  spatialQaRules?: Array<{ id: string; name: string; config: SpatialQaConfig }>;
}

const LOCAL_PATH_RE = /([A-Za-z]:\\[^\s"']+|\/(?:Users|home)\/[^\s"']+)/g;

function stripLocalPaths(text: string): string {
  return text.replace(LOCAL_PATH_RE, "<local-path-redacted>");
}

export function exportTeamConfigV2(
  source: {
    projectLayouts?: Record<string, WorkspaceLayoutSnapshot>;
    parameterizedSqlTemplates?: ParameterizedSqlTemplate[];
    gisExchangeProfiles?: GisExchangeProfile[];
    spatialQaRules?: Array<{ id: string; name: string; config: SpatialQaConfig }>;
  },
  selection: TeamConfigExportSelection,
): TeamConfigV2Bundle {
  const bundle: TeamConfigV2Bundle = {
    schemaVersion: TEAM_CONFIG_V2_VERSION,
    exportedAt: new Date().toISOString(),
  };

  if (selection.includeLayouts && source.projectLayouts) {
    bundle.projectLayouts = { ...source.projectLayouts };
  }

  if (selection.includeSqlTemplates && source.parameterizedSqlTemplates) {
    bundle.parameterizedSqlTemplates = source.parameterizedSqlTemplates.map((tpl) => {
      const clean = sanitizeTemplateForStorage(tpl);
      return {
        ...clean,
        description: clean.description ? stripLocalPaths(clean.description) : undefined,
      };
    });
  }

  if (selection.includeExchangeProfiles && source.gisExchangeProfiles) {
    // Strip execution history (which contains local file paths)
    bundle.gisExchangeProfiles = source.gisExchangeProfiles.map(({ history: _h, ...rest }) => ({
      ...rest,
      name: stripLocalPaths(rest.name),
    }));
  }

  if (selection.includeSpatialQaRules && source.spatialQaRules) {
    bundle.spatialQaRules = source.spatialQaRules.map((r) => ({ ...r }));
  }

  return bundle;
}

export type ImportConflictStrategy = "skip" | "overwrite" | "rename";

export interface TeamConfigImportPreview {
  compatible: boolean;
  versionWarning?: string;
  conflicts: Array<{ section: string; id: string; name: string }>;
  totalIncomingItems: number;
}

export function previewTeamConfigImport(
  bundle: TeamConfigV2Bundle,
  existing: {
    templateIds: string[];
    exchangeProfileIds: string[];
    qaRuleIds: string[];
  },
): TeamConfigImportPreview {
  const compatible = bundle.schemaVersion <= TEAM_CONFIG_V2_VERSION && bundle.schemaVersion >= 1;
  const versionWarning = compatible
    ? undefined
    : `配置包版本 v${bundle.schemaVersion} 高于当前客户端支持版本 v${TEAM_CONFIG_V2_VERSION}`;

  const tplSet = new Set(existing.templateIds);
  const profSet = new Set(existing.exchangeProfileIds);
  const qaSet = new Set(existing.qaRuleIds);
  const conflicts: TeamConfigImportPreview["conflicts"] = [];
  let totalIncomingItems = 0;

  for (const t of bundle.parameterizedSqlTemplates ?? []) {
    totalIncomingItems += 1;
    if (tplSet.has(t.id)) conflicts.push({ section: "参数化 SQL 模板", id: t.id, name: t.name });
  }
  for (const p of bundle.gisExchangeProfiles ?? []) {
    totalIncomingItems += 1;
    if (profSet.has(p.id)) conflicts.push({ section: "GIS 交换方案", id: p.id, name: p.name });
  }
  for (const q of bundle.spatialQaRules ?? []) {
    totalIncomingItems += 1;
    if (qaSet.has(q.id)) conflicts.push({ section: "空间质检规则", id: q.id, name: q.name });
  }

  return { compatible, versionWarning, conflicts, totalIncomingItems };
}

export function mergeIncomingByStrategy<T extends { id: string; name: string }>(
  existing: T[],
  incoming: T[],
  strategy: ImportConflictStrategy,
): T[] {
  const map = new Map<string, T>();
  for (const item of existing) map.set(item.id, item);

  for (const item of incoming) {
    if (!map.has(item.id)) {
      map.set(item.id, item);
    } else if (strategy === "overwrite") {
      map.set(item.id, item);
    } else if (strategy === "rename") {
      const renamedId = `${item.id}-imported-${Date.now().toString(36)}`;
      map.set(renamedId, { ...item, id: renamedId, name: `${item.name} (导入)` });
    }
    // strategy === "skip": keep existing
  }
  return Array.from(map.values());
}
