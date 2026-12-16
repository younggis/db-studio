// Bounded memory retention for inactive SQL query tabs.
//
// Keeping full result sets for every open tab grows the V8 heap linearly and
// triggers long Major GC pauses when switching tabs (especially noticeable on
// WebView2 109 / low-memory Windows Server 2012 R2 machines). The active tab
// and the most recently used inactive tabs stay untouched; once total inactive
// rows exceed the budget, older inactive tabs are trimmed down to a compact
// preview while preserving columns, metrics, and resultId.
import type { QueryResult } from "@db-studio/shared";

export const DEFAULT_MAX_INACTIVE_ROWS = 4_000;
export const DEFAULT_TRIM_PREVIEW_ROWS = 200;

export function trimQueryResultToPreview(result: QueryResult, maxRows: number): QueryResult {
  if (result.rows.length <= maxRows) return result;
  const dropped = result.rows.length - maxRows;
  const prevPreview = result.preview;
  return {
    ...result,
    rows: result.rows.slice(0, maxRows),
    preview: {
      hasMore: prevPreview?.hasMore,
      omittedRows: (prevPreview?.omittedRows ?? 0) + dropped,
      omittedCells: prevPreview?.omittedCells ?? 0,
      omittedFields: prevPreview?.omittedFields?.filter(([rowIndex]) => rowIndex < maxRows),
    },
  };
}

function countTabRows(tab: { result?: QueryResult; results?: Array<{ result?: QueryResult }> }): number {
  if (tab.results && tab.results.length > 0) {
    let total = 0;
    for (const item of tab.results) total += item.result?.rows.length ?? 0;
    return total;
  }
  return tab.result?.rows.length ?? 0;
}

export function enforceInactiveTabResultBudget<
  T extends { id: string; result?: QueryResult; results?: Array<{ result?: QueryResult }> },
>(
  tabs: T[],
  activeId: string,
  recentTabIds: readonly string[],
  options: { maxInactiveRows?: number; trimToRows?: number } = {},
): T[] {
  const maxInactiveRows = options.maxInactiveRows ?? DEFAULT_MAX_INACTIVE_ROWS;
  const trimToRows = options.trimToRows ?? DEFAULT_TRIM_PREVIEW_ROWS;

  // Order inactive tabs by recency (most recently viewed first).
  const recencyRank = new Map<string, number>();
  for (let index = 0; index < recentTabIds.length; index++) {
    recencyRank.set(recentTabIds[index]!, index);
  }
  const inactiveIndices = tabs
    .map((tab, index) => ({ tab, index }))
    .filter(({ tab }) => tab.id !== activeId && countTabRows(tab) > 0)
    .sort((a, b) => {
      const rankA = recencyRank.get(a.tab.id) ?? Number.MAX_SAFE_INTEGER;
      const rankB = recencyRank.get(b.tab.id) ?? Number.MAX_SAFE_INTEGER;
      return rankA - rankB;
    });

  let remainingBudget = maxInactiveRows;
  let mutated = false;
  let nextTabs: T[] | null = null;

  for (const { tab, index } of inactiveIndices) {
    const tabRows = countTabRows(tab);
    if (tabRows <= remainingBudget) {
      remainingBudget -= tabRows;
      continue;
    }
    // Over budget: trim this tab's cached result(s) down to preview size.
    const nextResult = tab.result ? trimQueryResultToPreview(tab.result, trimToRows) : tab.result;
    let nextResults = tab.results;
    let resultsChanged = false;
    if (tab.results && tab.results.length > 0) {
      nextResults = tab.results.map((item) => {
        if (!item.result) return item;
        const trimmed = trimQueryResultToPreview(item.result, trimToRows);
        if (trimmed !== item.result) {
          resultsChanged = true;
          return { ...item, result: trimmed };
        }
        return item;
      });
    }
    if (nextResult !== tab.result || resultsChanged) {
      if (!nextTabs) nextTabs = tabs.slice();
      nextTabs[index] = {
        ...tab,
        result: nextResult,
        ...(resultsChanged ? { results: nextResults } : {}),
      };
      mutated = true;
    }
    remainingBudget = Math.max(0, remainingBudget - Math.min(tabRows, trimToRows));
  }

  return mutated && nextTabs ? nextTabs : tabs;
}
