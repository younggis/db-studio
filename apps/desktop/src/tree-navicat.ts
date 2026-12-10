import type { DataNode } from "antd/es/tree";
import { groupTablesByParent } from "./tree-partition";

// Navicat-style grouping: Tables group with lazy metadata children, partition
// children are folded under their parent, and functions get their own group.
interface PartitionedDataNode extends DataNode {
  parentName?: string | null;
  objectType?: "table" | "view" | "function";
  partitionCount?: number;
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
        if (!schema.children?.length) return schema;
        const objects = schema.children as PartitionedDataNode[];
        const views = objects.filter((item) => item.objectType === "view").map((item) => tableNode(item));
        const functions = objects.filter((item) => item.objectType === "function").map((item) => ({
          ...item,
          isLeaf: true,
          children: undefined,
        }));
        const tagged = objects.filter((item) => item.objectType !== "view" && item.objectType !== "function").map((item) => ({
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
          children: [...(tables.length ? [{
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
