import { describe, expect, it } from "vitest";
import { groupTablesByParent } from "./tree-partition";
import { navicatTransform } from "./tree-navicat";

interface TreeNodeShape {
  key?: string;
  title?: unknown;
  isLeaf?: boolean;
  children?: TreeNodeShape[];
}

describe("object tree partition folding", () => {
  const tables = [
    { key: "c:orders", title: "orders", parentName: null },
    { key: "c:orders_2024", title: "orders_2024", parentName: "public.orders" },
    { key: "c:orders_2025", title: "orders_2025", parentName: "public.orders" },
    { key: "c:users", title: "users" },
  ];

  it("folds partition children under their parent table", () => {
    const grouped = groupTablesByParent(tables);
    expect(grouped.map((group) => group.title)).toEqual(["orders", "users"]);
    expect(grouped[0].partitions.map((child) => child.title)).toEqual(["orders_2024", "orders_2025"]);
    expect(grouped[1].partitions).toEqual([]);
  });

  it("keeps every table key and order intact", () => {
    const grouped = groupTablesByParent(tables);
    expect(grouped.map((group) => group.key)).toEqual(["c:orders", "c:users"]);
    expect(grouped[0].partitions.map((child) => child.key))
      .toEqual(["c:orders_2024", "c:orders_2025"]);
  });

  it("is a no-op when there are no partitions", () => {
    const plain = [{ key: "c:users", title: "users" }, { key: "c:logs", title: "logs" }];
    const grouped = groupTablesByParent(plain);
    expect(grouped.map((group) => group.title)).toEqual(["users", "logs"]);
    expect(grouped.every((group) => group.partitions.length === 0)).toBe(true);
  });

  it("shows a partition group from the reported count when children are not pre-fetched", () => {
    // Partition children are excluded from the catalog listing, so the tree
    // learns the child count from the parent row and loads the children on
    // demand when the group is expanded.
    const transformed = navicatTransform([{
      key: "db:connection:demo",
      title: "demo",
      children: [{
        key: "obj:connection:public",
        title: "public",
        children: [{
          key: "connection:public.orders",
          title: "orders",
          objectType: "table",
          partitionCount: 128,
        }],
      }],
    } as never]) as TreeNodeShape[];

    const tables = transformed[0]?.children?.[0]?.children?.[0];
    expect(tables?.title).toBe("Tables");
    const table = tables?.children?.[0];
    expect(table?.key).toBe("connection:public.orders");
    const partitionGroup = table?.children?.[0];
    expect(partitionGroup?.title).toBe("分区 (128)");
    // No inline children: the group is expanded lazily.
    expect(partitionGroup?.children).toBeUndefined();
  });

  it("shows schema functions under a collapsible Functions group", () => {
    const transformed = navicatTransform([{
      key: "db:connection:demo",
      title: "demo",
      children: [{
        key: "obj:connection:public",
        title: "public",
        children: [{
          key: "connection:public.calculate_area(integer)",
          title: "calculate_area(integer)",
          objectType: "function",
          isLeaf: true,
        }],
      }],
    } as never]) as TreeNodeShape[];

    const schema = transformed[0]?.children?.[0]?.children?.[0];
    expect(schema?.title).toBe("Functions");
    expect(schema?.children?.[0]).toMatchObject({
      key: "connection:public.calculate_area(integer)",
      title: "calculate_area(integer)",
      isLeaf: true,
    });
  });
});
