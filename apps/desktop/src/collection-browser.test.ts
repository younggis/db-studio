import { describe, expect, it } from "vitest";
import { collectionFields, collectionQuery, hasCollectionGeometry, isCollectionEngine } from "./collection-browser";
import { navicatTransform } from "./tree-navicat";
import { buildTablePreviewSql } from "./table-data-edit";

describe("vector collection browsing", () => {
  it.each(["qdrant", "milvus"] as const)("uses native JSON previews for %s", engine => {
    expect(isCollectionEngine(engine)).toBe(true);
    expect(JSON.parse(buildTablePreviewSql(engine, "Collections", 'a"b', 2000))).toEqual({ collection: 'a"b', limit: 1000 });
    expect(JSON.parse(collectionQuery("items"))).toEqual({ collection: "items", limit: 25 });
  });

  it("keeps collection nodes lazy and displays vector metrics, scalar fields and indexes", () => {
    const key = "id:Collections.items";
    const objects = [{ key, title: "items", collection: true }];
    const tree = navicatTransform([{ key: "db:id", children: [{ key: "obj:id:Collections", children: objects }] }]);
    expect(tree[0].children![0].children![0]).toMatchObject({ key, isLeaf: false });
    const children = collectionFields(key, [
      { name: "(default)", dataType: "vector(256)", comment: "Cosine" },
      { name: "kind", dataType: "keyword" },
    ]);
    expect(children[0].children![0].title).toBe("(default) · vector(256) · Cosine");
    expect(children[1].children![0].title).toBe("kind · keyword");
    expect(children[2].key).toBe("id:Collections.items:indexes");
  });

  it("enables the map even for sparse geographic matches", () => {
    const empty = { columns: ["score", "geometry"], rows: Array(100).fill({ geometry: null }), rowCount: 100 };
    expect(hasCollectionGeometry(empty)).toBe(false);
    empty.rows[1] = { geometry: "POINT(101 30)", score: 0.8 };
    expect(hasCollectionGeometry(empty)).toBe(true);
  });
});
