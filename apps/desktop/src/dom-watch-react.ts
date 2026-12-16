import { useCallback, useSyncExternalStore } from "react";
import { getWorkbenchPageState, subscribeWorkbenchPage, type WorkbenchPageState } from "./dom-watch";

/**
 * Select a slice of the compiled shell's page state. Components re-render only
 * when the selected value changes (Object.is), so return primitives or stable
 * element references from the selector.
 */
export function useWorkbenchPage<T>(selector: (state: WorkbenchPageState) => T): T {
  const getSnapshot = useCallback(() => selector(getWorkbenchPageState()), [selector]);
  return useSyncExternalStore(subscribeWorkbenchPage, getSnapshot, getSnapshot);
}

export const selectShowSql = (state: WorkbenchPageState) => state.showSql;
export const selectShowTreeOnly = (state: WorkbenchPageState) => state.showTreeOnly;
export const selectGis = (state: WorkbenchPageState) => state.gis;
export const selectTopbar = (state: WorkbenchPageState) => state.topbar;
export const selectSelectedCardName = (state: WorkbenchPageState) => state.selectedCardName;
export const selectQueryWorkspace = (state: WorkbenchPageState) => state.queryWorkspace;
export const selectHasSidebar = (state: WorkbenchPageState) => state.connectionList !== null;
export const selectStatusText = (state: WorkbenchPageState) => state.statusText;
