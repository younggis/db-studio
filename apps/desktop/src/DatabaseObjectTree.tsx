import { collectionFields } from "./collection-browser";
import { memo, useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import type { Key } from "react";
import { Space } from "antd";
import TreeContextMenu, { type ContextMenuItem } from "./TreeContextMenu";
import type { MenuProps } from "antd";
import type { DataNode } from "antd/es/tree";
import { ChevronUp, RefreshCw } from "lucide-react";
import type { TableForeignKeyInfo, TableIndexInfo, TableInfo } from "@db-studio/shared";
import { navicatTransform } from "./tree-navicat";
import { OBJECT_BROWSER_TABLE_LIMIT } from "./table-listing-limits";
import { WbTreeSidebar, WbToolButton } from "./workbench/Workbench";

interface DatabaseObjectTreeProps {
  data: DataNode[];
  loading: boolean;
  error?: string;
  /**
   * Set when the catalog listing was cut short by the object-browser ceiling.
   * The tree shows a hint instead of silently presenting a partial list.
   */
  truncated?: boolean;
  /**
   * Optional server-side catalog search invoked when the tree list is truncated
   * and the user types a filter keyword, so tables sorted past the listing cap
   * remain discoverable right inside the object browser.
   */
  onRemoteSearch?: (keyword: string) => void;
  onSearch: () => void;
  onRefresh: () => void;
  onSelect: (keys: Key[]) => void;
  onExpandDatabase?: (key: string) => void;
  activeDatabaseKey?: string;
  getContextMenuItems?: (node: DataNode) => MenuProps["items"];
}

interface TableRef { connectionId: string; schema: string; table: string }
interface FieldInfo { name: string; dataType: string; primaryKey: boolean; nullable: boolean }

function parseTableRef(key: string): TableRef | undefined {
  const colon = key.indexOf(":");
  if (colon < 0) return undefined;
  const connectionId = key.slice(0, colon);
  const qualified = key.slice(colon + 1).replace(/:(fields|foreign-keys|indexes|partitions)$/, "");
  const dot = qualified.indexOf(".");
  if (dot < 0) return undefined;
  return { connectionId, schema: qualified.slice(0, dot), table: qualified.slice(dot + 1) };
}

function isFieldsNode(key: string) { return key.endsWith(":fields"); }
function isFieldLeaf(key: string) { return key.includes(":fields:"); }
function isForeignKeysNode(key: string) { return key.endsWith(":foreign-keys"); }
function isIndexesNode(key: string) { return key.endsWith(":indexes"); }
function isPartitionsNode(key: string) { return key.endsWith(":partitions"); }

function DatabaseObjectTree({
  data,
  loading,
  error,
  truncated,
  onRemoteSearch,
  onSearch,
  onRefresh,
  onSelect,
  onExpandDatabase,
  activeDatabaseKey,
  getContextMenuItems,
}: DatabaseObjectTreeProps) {
  const [collections, setCollections] = useState<Record<string, DataNode[]>>({});
  const [fieldCache, setFieldCache] = useState<Record<string, FieldInfo[]>>({});
  const [foreignKeyCache, setForeignKeyCache] = useState<Record<string, TableForeignKeyInfo[]>>({});
  const [foreignKeyErrors, setForeignKeyErrors] = useState<Record<string, string>>({});
  const [indexCache, setIndexCache] = useState<Record<string, TableIndexInfo[]>>({});
  const [indexErrors, setIndexErrors] = useState<Record<string, string>>({});
  const [partitionCache, setPartitionCache] = useState<Record<string, TableInfo[]>>({});
  const [partitionErrors, setPartitionErrors] = useState<Record<string, string>>({});
  const [expandedKeys, setExpandedKeys] = useState<Key[]>([]);
  const [filter, setFilter] = useState("");
  const deferredFilter = useDeferredValue(filter);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    items: NonNullable<MenuProps["items"]>;
  }>();
  const searchRef = useRef<HTMLInputElement>(null);
  const treeHostRef = useRef<HTMLDivElement>(null);
  const [treeHeight, setTreeHeight] = useState(1);
  const rawTreeData = useMemo(() => navicatTransform(data), [data]);

  // Virtual scrolling needs an explicit height. Measure the available sidebar
  // area instead of hard-coding it so splitter/layout changes stay correct.
  useEffect(() => {
    const host = treeHostRef.current;
    if (!host) return;
    const update = () => setTreeHeight(Math.max(1, host.clientHeight));
    update();
    const observer = new ResizeObserver(update);
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  // Default: expand only the connection(s), never the whole tree.
  // When switching to a different connection root, reset expandedKeys so the
  // newly selected connection and its active database expand immediately.
  const lastRootKeyRef = useRef<string | null>(null);
  useEffect(() => {
    const nextRootKey = data[0]?.key != null ? String(data[0].key) : null;
    const switchedRoot = nextRootKey !== null && nextRootKey !== lastRootKeyRef.current;
    if (switchedRoot) {
      lastRootKeyRef.current = nextRootKey;
    }
    if (data.length && (switchedRoot || !expandedKeys.length)) {
      setExpandedKeys(data.flatMap((node) => [
        node.key,
        ...(node.children ?? []).filter((child) => activeDatabaseKey
          ? child.key === activeDatabaseKey : String(child.key).startsWith("db:")).map((child) => child.key),
      ]).filter((key): key is Key => key != null));
    }
  }, [data, activeDatabaseKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const expandNode = (keys: Key[]) => {
    const newlyExpanded = keys.find((key) => !expandedKeys.includes(key));
    setExpandedKeys(keys);
    if (newlyExpanded == null) return;
    if (String(newlyExpanded).startsWith("db:")) {
      onExpandDatabase?.(String(newlyExpanded));
      return;
    }

    // Expanding a schema is the Navicat-style lazy-load affordance: selecting
    // the schema updates the query context, whose metadata request fills the
    // already-expanded branch with Tables and Views.
    const schemaNodes = rawTreeData
      .flatMap((root) => root.children ?? [])
      .flatMap((database) => database.children ?? []);
    if (schemaNodes.some((node) => String(node.key) === String(newlyExpanded))) {
      onSelect([newlyExpanded]);
    }
  };

  // Cmd/Ctrl+P focuses the tree filter.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "p") {
        event.preventDefault();
        searchRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Trigger a debounced server-side search whenever the user types >= 2 chars
  // (or any char on a truncated list) so tables sorted past the listing cap
  // appear immediately even while the initial catalog fetch is still running.
  useEffect(() => {
    const keyword = deferredFilter.trim();
    if (!onRemoteSearch || !keyword || (!truncated && keyword.length < 2)) return;
    const timer = window.setTimeout(() => {
      onRemoteSearch(keyword);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [deferredFilter, truncated, onRemoteSearch]);

  // Refresh re-fetches top-level schemas/tables/functions via `onRefresh`, and
  // must also drop lazily-loaded per-table Fields/Foreign Keys/Indexes caches
  // so they reload from the database instead of showing stale data.
  const handleRefresh = useCallback(() => {
    setFieldCache({});
    setCollections({});
    setForeignKeyCache({});
    setForeignKeyErrors({});
    setIndexCache({});
    setIndexErrors({});
    setPartitionCache({});
    setPartitionErrors({});
    onRefresh();
  }, [onRefresh]);

  // Filter tree by table/schema name; keep ancestors of matches.
  // Uses deferredFilter + direct loop (no per-node flatMap array allocations)
  // so typing in a 10,000-table schema stays responsive.
  const treeData = useMemo(() => {
    const term = deferredFilter.trim().toLowerCase();
    if (!term) return rawTreeData;
    const rankLabel = (label: string) => {
      if (label === term) return 0;
      if (label.startsWith(term)) return 1;
      if (label.includes(term)) return 2;
      return 3;
    };
    const filterNodes = (nodes: DataNode[]): DataNode[] => {
      const out: DataNode[] = [];
      for (let i = 0; i < nodes.length; i += 1) {
        const node = nodes[i]!;
        const label = typeof node.title === "string" ? node.title.toLowerCase() : "";
        const children = node.children ? filterNodes(node.children) : undefined;
        if (label.includes(term) || (children && children.length > 0)) {
          out.push(children !== node.children ? { ...node, children } : node);
        }
      }
      if (out.length > 1) {
        out.sort((a, b) => {
          const la = typeof a.title === "string" ? a.title.toLowerCase() : "";
          const lb = typeof b.title === "string" ? b.title.toLowerCase() : "";
          return rankLabel(la) - rankLabel(lb);
        });
      }
      return out;
    };
    return filterNodes(rawTreeData);
  }, [rawTreeData, deferredFilter]);

  const loadData = useCallback(async (node: DataNode) => {
    const key = String(node.key ?? "");
    if ((node as DataNode & { collection?: boolean }).collection) {
      const ref = parseTableRef(key);
      if (!ref || collections[key]) return;
      try {
        const columns = await window.dbStudio.database.columns(ref.connectionId, ref.table, ref.schema);
        setCollections(current => ({ ...current, [key]: collectionFields(key, columns) }));
      } catch (cause) {
        setCollections(current => ({ ...current, [key]: [{ key: key + ":error", title: String(cause), isLeaf: true }] }));
      }
      return;
    }
    const isFields = isFieldsNode(key);
    const isForeignKeys = isForeignKeysNode(key);
    const isIndexes = isIndexesNode(key);
    const isPartitions = isPartitionsNode(key);
    if (!isFields && !isForeignKeys && !isIndexes && !isPartitions) return;
    if (isFields && fieldCache[key]) return;
    if (isForeignKeys && foreignKeyCache[key]) return;
    if (isIndexes && indexCache[key]) return;
    if (isPartitions && partitionCache[key]) return;
    const ref = parseTableRef(key);
    if (!ref) return;
    try {
      if (isFields) {
        const columns = await window.dbStudio.database.columns(ref.connectionId, ref.table, ref.schema);
        setFieldCache((current) => ({
          ...current,
          [key]: columns.map((column) => ({
            name: column.name,
            dataType: column.dataType,
            primaryKey: column.primaryKey,
            nullable: column.nullable,
          })),
        }));
      } else if (isForeignKeys) {
        const foreignKeys = await window.dbStudio.database.foreignKeys(ref.connectionId, ref.table, ref.schema);
        setForeignKeyCache((current) => ({ ...current, [key]: foreignKeys }));
      } else if (isPartitions) {
        // Partition children are fetched on demand: a Citus cluster has one
        // child per shard, and pulling them all up front would flood the tree.
        const partitions = await window.dbStudio.database.partitions(ref.connectionId, ref.table, ref.schema);
        setPartitionCache((current) => ({ ...current, [key]: partitions }));
      } else {
        const indexes = await window.dbStudio.database.indexes(ref.connectionId, ref.table, ref.schema);
        setIndexCache((current) => ({ ...current, [key]: indexes }));
      }
    } catch {
      if (isFields) {
        setFieldCache((current) => ({ ...current, [key]: [] }));
      } else if (isForeignKeys) {
        setForeignKeyErrors((current) => ({ ...current, [key]: "读取失败" }));
        setForeignKeyCache((current) => ({ ...current, [key]: [] }));
      } else if (isPartitions) {
        setPartitionErrors((current) => ({ ...current, [key]: "读取失败" }));
        setPartitionCache((current) => ({ ...current, [key]: [] }));
      } else {
        setIndexErrors((current) => ({ ...current, [key]: "读取失败" }));
        setIndexCache((current) => ({ ...current, [key]: [] }));
      }
    }
  }, [fieldCache, foreignKeyCache, indexCache, partitionCache, collections]);

  const withLazyChildren = (nodes: DataNode[]): DataNode[] => nodes.map((node) => {
    const key = String(node.key ?? "");
    if (collections[key]) return { ...node, children: withLazyChildren(collections[key]) };
    if (isFieldsNode(key) && fieldCache[key]) {
      return {
        ...node,
        isLeaf: fieldCache[key].length === 0,
        selectable: false,
        children: fieldCache[key].map((field, index) => ({
          key: `${key}:${index}`,
          title: field.name,
          isLeaf: true,
          selectable: false,
        })),
      };
    }
    if (isForeignKeysNode(key) && foreignKeyCache[key]) {
      const error = foreignKeyErrors[key];
      const children = error ? [{
        key: `${key}:error`,
        title: error,
        isLeaf: true,
        selectable: false,
      }] : foreignKeyCache[key].map((foreignKey, index) => ({
        key: `${key}:${index}`,
        title: `${foreignKey.name} · ${foreignKey.columns.join(", ")} → ${foreignKey.referencedSchema ? `${foreignKey.referencedSchema}.` : ""}${foreignKey.referencedTable} (${foreignKey.referencedColumns.join(", ")})`,
        isLeaf: true,
        selectable: false,
      }));
      return {
        ...node,
        isLeaf: children.length === 0,
        selectable: false,
        children,
      };
    }
    if (isIndexesNode(key) && indexCache[key]) {
      const error = indexErrors[key];
      const children = error ? [{
        key: `${key}:error`,
        title: error,
        isLeaf: true,
        selectable: false,
      }] : indexCache[key].map((index, position) => ({
        key: `${key}:${position}`,
        title: `${index.name}${index.columns.length ? ` (${index.columns.join(", ")})` : ""}${index.primaryKey ? " · PK" : index.unique ? " · UNIQUE" : ""}${index.method ? ` · ${index.method}` : ""}`,
        isLeaf: true,
        selectable: false,
      }));
      return {
        ...node,
        isLeaf: children.length === 0,
        selectable: false,
        children,
      };
    }
    if (isPartitionsNode(key) && partitionCache[key]) {
      const error = partitionErrors[key];
      const children = error ? [{
        key: `${key}:error`,
        title: error,
        isLeaf: true,
        selectable: false,
      }] : partitionCache[key].map((partition, position) => ({
        key: `${key}:${position}`,
        title: partition.name,
        isLeaf: true,
        selectable: false,
      }));
      return {
        ...node,
        isLeaf: children.length === 0,
        selectable: false,
        children,
      };
    }
    return node.children ? { ...node, children: withLazyChildren(node.children) } : node;
  });

  // Memoize lazy-children enrichment so opening/closing the right-click menu
  // never re-clones a 10,000-node tree or forces Ant Design Tree to re-flatten.
  const displayTreeData = useMemo(
    () => withLazyChildren(treeData),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [treeData, collections, fieldCache, foreignKeyCache, foreignKeyErrors, indexCache, indexErrors, partitionCache, partitionErrors],
  );

  const openNodeContextMenu = useCallback((event: React.MouseEvent, node: DataNode) => {
    window.dispatchEvent(new CustomEvent("db-studio:close-context-menus"));
    const items = getContextMenuItems?.(node);
    if (!items?.length) {
      setContextMenu(undefined);
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    setContextMenu({ x: event.clientX, y: event.clientY, items });
  }, [getContextMenuItems]);

  // Look up field metadata for a leaf from its key (`...:fields:<index>`).
  const fieldFor = (key: string): FieldInfo | undefined => {
    const marker = key.lastIndexOf(":fields:");
    if (marker < 0) return undefined;
    const fieldsKey = key.slice(0, marker + 7);
    const index = Number(key.slice(marker + 8));
    return fieldCache[fieldsKey]?.[index];
  };

  return (
    <>
    <WbTreeSidebar
      className="object-tree"
      headClassName="tree-label"
      searchClassName="tree-filter-wrap"
      hostClassName="tree-virtual-host"
      hostRef={treeHostRef}
      height={treeHeight}
      title={<span>对象浏览器</span>}
      actions={
        <Space size={0}>
          <WbToolButton ariaLabel="折叠全部对象" tooltip="折叠全部对象" icon={<ChevronUp size={13} />} onClick={() => setExpandedKeys([])} />
          <WbToolButton ariaLabel="刷新对象列表" tooltip="刷新对象列表" icon={<RefreshCw size={13} />} onClick={handleRefresh} />
        </Space>
      }
      searchValue={filter}
      onSearchChange={setFilter}
      searchPlaceholder="过滤对象 / Schema…"
      searchSuffix={
        <button
          type="button"
          className="tree-filter-kbd"
          title="全局搜索数据库对象（Ctrl+P）"
          style={{ cursor: "pointer" }}
          onClick={onSearch}
        >
          ⌘P
        </button>
      }
      searchInputRef={searchRef}
      loading={loading}
      treeData={displayTreeData}
      expandedKeys={expandedKeys}
      onExpand={expandNode}
      selectedKeys={[]}
      onSelect={(keys) => onSelect(keys)}
      onRightClick={({ event, node }) => openNodeContextMenu(event, node)}
      loadData={loadData}
      titleRender={(node) => {
        const key = String(node.key ?? "");
        const handleContextMenu = (event: React.MouseEvent) => openNodeContextMenu(event, node);
        if (isFieldLeaf(key)) {
          const field = fieldFor(key);
          if (field) {
            return (
              <span className="tree-field" onContextMenu={handleContextMenu}>
                <span className="tree-field-name">{field.name}</span>
                <span className="tree-field-type">{field.dataType}</span>
                {field.primaryKey && <span className="tree-field-pk">PK</span>}
              </span>
            );
          }
        }
        const title = typeof node.title === "function" ? node.title(node) : node.title;
        return (
          <span className="tree-node-title" onContextMenu={handleContextMenu}>
            <span className="tree-node-title-text">{title}</span>
          </span>
        );
      }}
      footer={truncated ? (
        <div className="tree-truncated-hint" role="status">
          对象过多，默认仅显示前 {OBJECT_BROWSER_TABLE_LIMIT} 项；输入关键词可检索全部表，或使用 ⌘P 全局搜索。
        </div>
      ) : undefined}
    />
    {contextMenu ? (
      <TreeContextMenu
        x={contextMenu.x}
        y={contextMenu.y}
        items={contextMenu.items as ContextMenuItem[]}
        onClose={() => setContextMenu(undefined)}
      />
    ) : null}
  
    </>
  );
}

export default memo(DatabaseObjectTree);
