import type { DataNode } from "antd/es/tree";
import type { ColumnInfo, DatabaseEngine, QueryResult } from "@db-studio/shared";
import { vectorType } from "./vector-cell";

export function isCollectionEngine(engine?: DatabaseEngine): engine is "qdrant" | "milvus" {
  return engine === "qdrant" || engine === "milvus";
}

export function collectionQuery(collection: string) {
  return JSON.stringify({ collection, limit: 25 }, null, 2);
}

export function collectionFields(key: string, columns: Pick<ColumnInfo, "name" | "dataType" | "comment">[]): DataNode[] {
  const vectors: DataNode[] = [];
  const payload: DataNode[] = [];
  columns.forEach((field, index) => {
    const group = vectorType(field.dataType) ? vectors : payload;
    group.push({
      key: key + ":attribute:" + index, isLeaf: true, selectable: false,
      title: [field.name, field.dataType, field.comment].filter(Boolean).join(" · "),
    });
  });
  const groups = [
    { key: key + ":vectors", title: "Vector Fields", children: vectors },
    { key: key + ":payload", title: "Payload 标量字段", children: payload },
  ];
  return [
    ...groups.map(group => ({ ...group, isLeaf: !group.children.length, selectable: false,
      title: group.title + " (" + group.children.length + ")" })),
    { key: key + ":indexes", title: "Indexes", isLeaf: false },
  ];
}

export function hasCollectionGeometry(result?: QueryResult) {
  return Boolean(result?.columns.includes("geometry") && result.rows.some(row => row.geometry != null));
}
