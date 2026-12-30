import { useEffect, useMemo, useRef, useState } from "react";
import { Select } from "antd";
import type { SelectProps } from "antd";
import type { TableInfo } from "@db-studio/shared";
import { PICKER_TABLE_LIMIT } from "./table-listing-limits";

export interface RemoteTableSelectProps
  extends Omit<SelectProps<string>, "options" | "showSearch" | "onSearch"> {
  connectionId?: string;
  schema?: string;
  /** Base table list loaded by the caller (may be truncated at PICKER_TABLE_LIMIT). */
  tables: Array<TableInfo | string>;
  /**
   * Option value format:
   * - `"qualified"` → `"schema.name"` (used by GIS pickers)
   * - `"name"` → `"name"` (used by data sync, table designer, spatial index)
   * - `"null-delimited"` → `"schema\0name"` with label `"name"` (used by table transfer)
   */
  valueMode?: "name" | "qualified" | "null-delimited";
  /** Filter remote search hits to `type === "table"` only (defaults to `true`). */
  tablesOnly?: boolean;
  /** Explicitly indicate whether the base catalog query hit the listing cap. */
  truncated?: boolean;
  /** Optional hint shown under the select when truncated. */
  showTruncatedHint?: boolean;
  /** Optional callback receiving newly discovered remote tables. */
  onDiscoveredTables?: (tables: TableInfo[]) => void;
}

function optionValue(item: TableInfo | string, valueMode: "name" | "qualified" | "null-delimited"): string {
  if (typeof item === "string") return item;
  if (valueMode === "qualified") return `${item.schema}.${item.name}`;
  if (valueMode === "null-delimited") return `${item.schema}\0${item.name}`;
  return item.name;
}

function optionLabel(item: TableInfo | string, valueMode: "name" | "qualified" | "null-delimited"): string {
  if (typeof item === "string") return item;
  return valueMode === "qualified" ? `${item.schema}.${item.name}` : item.name;
}

/**
 * Shared database table picker that transparently falls back to server-side
 * `database.tables(connId, schema, { limit: 200, search })` whenever the base
 * list is truncated at `PICKER_TABLE_LIMIT`, so tables sorted past the default
 * display ceiling (e.g. `t_*` on a 10k+ table schema) remain searchable and
 * selectable everywhere without duplicating debounce/merge logic.
 */
export default function RemoteTableSelect({
  connectionId,
  schema,
  tables,
  valueMode = "name",
  tablesOnly = true,
  truncated,
  showTruncatedHint = true,
  onDiscoveredTables,
  placeholder = "选择或输入表名搜索",
  ...selectProps
}: RemoteTableSelectProps) {
  const [remoteTables, setRemoteTables] = useState<TableInfo[]>([]);
  const [searchKeyword, setSearchKeyword] = useState("");
  const [searching, setSearching] = useState(false);
  const timerRef = useRef<number | undefined>(undefined);
  const seqRef = useRef(0);

  const isTruncated = truncated ?? tables.length >= PICKER_TABLE_LIMIT;

  useEffect(() => {
    setRemoteTables([]);
    setSearchKeyword("");
    setSearching(false);
    seqRef.current += 1;
    window.clearTimeout(timerRef.current);
  }, [connectionId, schema]);

  useEffect(() => () => {
    window.clearTimeout(timerRef.current);
  }, []);

  function handleSearch(keyword: string) {
    setSearchKeyword(keyword);
    window.clearTimeout(timerRef.current);
    const trimmed = keyword.trim();
    if (!trimmed || !connectionId || (!isTruncated && trimmed.length < 2)) {
      setSearching(false);
      return;
    }
    setSearching(true);
    timerRef.current = window.setTimeout(() => {
      const seq = ++seqRef.current;
      void window.dbStudio.database
        .tables(connectionId, schema, { limit: 200, search: trimmed })
        .then((found) => {
          if (seqRef.current !== seq || !Array.isArray(found)) return;
          const filtered = tablesOnly ? found.filter((t) => t.type === "table") : found;
          if (!filtered.length) return;
          setRemoteTables((prev) => {
            const seen = new Set(prev.map((t) => `${t.schema}.${t.name}`));
            const additions = filtered.filter((t) => !seen.has(`${t.schema}.${t.name}`));
            return additions.length ? [...prev, ...additions] : prev;
          });
          onDiscoveredTables?.(filtered);
        })
        .catch(() => undefined)
        .finally(() => {
          if (seqRef.current === seq) setSearching(false);
        });
    }, 250);
  }

  const options = useMemo(() => {
    const seen = new Set<string>();
    const out: Array<{ value: string; label: string; bareName: string }> = [];
    const bareOf = (item: TableInfo | string) => (typeof item === "string" ? (item.includes(".") ? item.slice(item.lastIndexOf(".") + 1) : item) : item.name);
    for (const item of tables) {
      const value = optionValue(item, valueMode);
      if (!seen.has(value)) {
        seen.add(value);
        out.push({ value, label: optionLabel(item, valueMode), bareName: bareOf(item) });
      }
    }
    for (const item of remoteTables) {
      const value = optionValue(item, valueMode);
      if (!seen.has(value)) {
        seen.add(value);
        out.push({ value, label: optionLabel(item, valueMode), bareName: bareOf(item) });
      }
    }
    const needle = searchKeyword.trim().toLowerCase();
    if (needle) {
      const rank = (entry: { label: string; bareName: string }) => {
        const bare = entry.bareName.toLowerCase();
        const full = entry.label.toLowerCase();
        if (bare === needle || full === needle) return 0;
        if (bare.startsWith(needle) || full.startsWith(needle)) return 1;
        return 2;
      };
      out.sort((a, b) => rank(a) - rank(b) || a.label.localeCompare(b.label));
    }
    return out.map(({ value, label }) => ({ value, label }));
  }, [tables, remoteTables, valueMode, searchKeyword]);

  return (
    <>
      <Select
        {...selectProps}
        showSearch
        optionFilterProp="label"
        loading={selectProps.loading || searching}
        onSearch={handleSearch}
        options={options}
        placeholder={placeholder}
      />
      {showTruncatedHint && isTruncated && (
        <div style={{ marginTop: 4, fontSize: 12, color: "var(--text-secondary)" }}>
          表数量超过 {PICKER_TABLE_LIMIT} 张，默认加载前 {PICKER_TABLE_LIMIT} 张；输入关键词可实时检索全部表。
        </div>
      )}
    </>
  );
}
