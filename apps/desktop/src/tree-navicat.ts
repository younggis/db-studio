import type { DataNode } from "antd/es/tree";
import type { TableInfo } from "@db-studio/shared";
import { groupTablesByParent } from "./tree-partition";

// Navicat-style grouping: Tables group with lazy metadata children, partition
// children are folded under their parent, and functions get their own group.
interface PartitionedDataNode extends DataNode {
  parentName?: string | null;
  objectType?: "table" | "view" | "function";
  partitionCount?: number;
  timeSeriesKind?: TableInfo["timeSeriesKind"];
  stableName?: string;
  collection?: boolean;
  graphGroup?: boolean;
}

function tableNode(table: DataNode, extraChildren: DataNode[] = []): DataNode {
  return {
    ...table,
    isLeaf: false,
    // Explicit null keeps table rows on the disclosure-chevron treatment.
    icon: null,
    className: "tree-chevron-only",
    children: [
      ...extraChildren,
      {
        key: `${String(table.key)}:fields`,
        title: "Fields",
        isLeaf: false,
        className: "tree-chevron-only",
      },
      {
        key: `${String(table.key)}:indexes`,
        title: "Indexes",
        isLeaf: false,
        className: "tree-chevron-only",
      },
      {
        key: `${String(table.key)}:foreign-keys`,
        title: "Foreign Keys",
        isLeaf: false,
        className: "tree-chevron-only",
      },
    ],
  };
}

export function navicatTransform(nodes: DataNode[]): DataNode[] {
  return nodes.map((node) => {
    if (!node.children?.length) return node;
    return {
      ...node,
      children: node.children.map((schema) => {
        if (String(schema.key).startsWith("db:")) return navicatTransform([schema])[0];
        if ((schema as PartitionedDataNode).graphGroup) {
          return { ...schema, children: (schema.children ?? []).map((item) => ({ ...item, isLeaf: true, children: undefined })) };
        }
        if (!schema.children?.length) return schema;
        const objects = schema.children as PartitionedDataNode[];
        if (objects[0]?.collection) {
          return { ...schema, children: objects.map(item => ({ ...item, isLeaf: false })) };
        }
        const views = objects.filter((item) => item.objectType === "view").map((item) => tableNode(item));
        const functions = objects.filter((item) => item.objectType === "function").map((item) => ({
          ...item,
          isLeaf: true,
          children: undefined,
        }));
        // Keep child tables discoverable even if the parent STable is outside
        // the current catalog page. Never change keys used for metadata IPC.
        const timeSeriesGroups = (["stable", "child", "normal"] as const).flatMap((kind) => {
          const children = objects.filter((item) => item.timeSeriesKind === kind).map((item) => ({
            ...item,
            title: kind === "child" && item.stableName ? String(item.title) + " · " + item.stableName : item.title,
            isLeaf: false,
            children: [{ key: String(item.key) + ":fields", title: "Fields", isLeaf: false }],
          }));
          if (!children.length) return [];
          const label = { stable: "超级表 (STable)", child: "子表", normal: "普通表" }[kind];
          return [{ key: String(schema.key) + ":td-" + kind, title: label, children }];
        });
        const tagged = objects.filter((item) => !item.timeSeriesKind && item.objectType !== "view" && item.objectType !== "function").map((item) => ({
          key: String(item.key),
          title: String(item.title),
          parentName: item.parentName,
          node: item,
        }));
        const tables = groupTablesByParent(tagged).map((group) => {
          const partitionNodes = group.partitions.map((child) => tableNode(child.node));
          // Partition children are excluded from the catalog listing and are
          // fetched on demand, so the group is created from the reported count
          // and left without inline children when nothing was pre-fetched.
          const partitionCount = partitionNodes.length
            || (group.node as PartitionedDataNode).partitionCount
            || 0;
          const extra = partitionCount ? [{
            key: `${group.key}:partitions`,
            title: `分区 (${partitionCount})`,
            icon: null,
            className: "tree-chevron-only",
            isLeaf: false,
            children: partitionNodes.length ? partitionNodes : undefined,
          }] : [];
          return tableNode(group.node, extra);
        });
        return {
          ...schema,
          children: [...timeSeriesGroups, ...(tables.length ? [{
            key: `${String(schema.key)}:tables`,
            title: "Tables",
            icon: null,
            className: "tree-chevron-only",
            children: tables,
          }] : []), ...(views.length ? [{
            key: `${String(schema.key)}:views`,
            title: "Views",
            icon: null,
            className: "tree-chevron-only",
            children: views,
          }] : []), ...(functions.length ? [{
            key: `${String(schema.key)}:functions`,
            title: "Functions",
            icon: null,
            className: "tree-chevron-only",
            children: functions,
          }] : [])],
        };
      }),
    };
  });
}
