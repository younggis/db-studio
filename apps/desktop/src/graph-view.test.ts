import { describe, expect, it } from "vitest";
import { GRAPH_WEB_NODE_LIMIT, graphSpatialEdges, normalizeGraphResult, type QueryResultGraph } from "@db-studio/shared";
import {
  GRAPH_TRUNCATION_NOTICE,
  buildLabelPreviewCypher,
  buildNeighborCypher,
  buildRelationshipPreviewCypher,
  escapeCypherIdentifier,
  escapeCypherString,
  graphSpatialQueryResult,
  layoutGraph,
  mergeGraphResults,
  visibleGraphLabelIds,
} from "./graph-view";

const graph: QueryResultGraph = {
  nodes: [
    { id: "4:a:1", labels: ["Person"], properties: { name: "Ada", lon: 104.06, lat: 30.67 } },
    { id: "4:a:2", labels: ["Place"], properties: { name: "Chengdu", lat: 30.66, lon: 104.07 } },
    { id: "4:a:3", labels: ["Person"], properties: { name: "Lin", location: "POINT(116.4 39.9)" } },
  ],
  edges: [
    { id: "5:a:1", source: "4:a:1", target: "4:a:2", type: "LIVES_IN", properties: { since: 2020 } },
    { id: "5:a:2", source: "4:a:1", target: "4:a:3", type: "KNOWS", properties: {} },
  ],
  truncated: false,
};

describe("graph-view helpers", () => {
  it("computes a deterministic bounded layout with degree and edge filtering", () => {
    const first = layoutGraph(graph);
    const second = layoutGraph(graph);
    expect(first.nodes).toHaveLength(3);
    expect(first.edges).toHaveLength(2);
    expect(first.nodes.map((node) => [node.id, node.x, node.y])).toEqual(
      second.nodes.map((node) => [node.id, node.x, node.y]),
    );
    expect(first.nodes.every((node) => Number.isFinite(node.x) && Number.isFinite(node.y))).toBe(true);
    expect(first.nodes.find((node) => node.id === "4:a:1")?.degree).toBe(2);
    expect(first.truncated).toBe(false);
    const dangling = layoutGraph({ ...graph, edges: [...graph.edges, { id: "bad", source: "4:a:1", target: "missing", type: "X", properties: {} }] });
    expect(dangling.edges).toHaveLength(2);
  });

  it("caps oversized graphs and exposes a visible truncation notice", () => {
    const nodes = Array.from({ length: GRAPH_WEB_NODE_LIMIT + 10 }, (_, index) => ({
      id: `4:x:${index}`, labels: ["Item"], properties: {},
    }));
    const layout = layoutGraph({ nodes, edges: [], truncated: true });
    expect(layout.nodes).toHaveLength(GRAPH_WEB_NODE_LIMIT);
    expect(layout.truncated).toBe(true);
    expect(GRAPH_TRUNCATION_NOTICE).toContain(String(GRAPH_WEB_NODE_LIMIT));
    expect(GRAPH_TRUNCATION_NOTICE).toContain("截断");
  });

  it("reduces label density at low zoom and on dense graphs", () => {
    const layout = layoutGraph(graph);
    expect(visibleGraphLabelIds(layout, 0.4).size).toBe(0);
    expect(visibleGraphLabelIds(layout, 0.8).size).toBe(0);
    expect(visibleGraphLabelIds(layout, 1.2).size).toBeLessThan(layout.nodes.length);
    expect(visibleGraphLabelIds(layout, 1.8).size).toBe(layout.nodes.length);
    expect([...visibleGraphLabelIds(layout, 1.2)]).toContain("4:a:1");
    const dense = layoutGraph({
      nodes: Array.from({ length: 120 }, (_, index) => ({ id: `4:d:${index}`, labels: ["N"], properties: {} })),
      edges: [],
      truncated: false,
    });
    expect(visibleGraphLabelIds(dense, 0.9).size).toBe(0);
  });

  it("builds safely escaped real Cypher drafts and neighbor expansion queries", () => {
    expect(buildNeighborCypher("4:abc:12")).toBe(
      "MATCH (n)-[r]-(m) WHERE elementId(n) = '4:abc:12' RETURN n, r, m LIMIT 50",
    );
    expect(buildNeighborCypher("4:a'b\\c:12")).toBe(
      "MATCH (n)-[r]-(m) WHERE elementId(n) = '4:a\\'b\\\\c:12' RETURN n, r, m LIMIT 50",
    );
    expect(escapeCypherString("a\nb'c")).toBe("a b\\'c");
    expect(escapeCypherIdentifier("Place")).toBe("Place");
    expect(escapeCypherIdentifier("my`label")).toBe("`my``label`");
    expect(buildLabelPreviewCypher("my`label")).toContain("MATCH (n:`my``label`) RETURN n LIMIT 25");
    expect(buildRelationshipPreviewCypher("KNOWS")).toContain("-[r:KNOWS]->");
  });

  it("merges expanded neighbors without duplicating nodes or edges", () => {
    const expansion: QueryResultGraph = {
      nodes: [graph.nodes[0]!, { id: "4:a:4", labels: ["City"], properties: { name: "Beijing" } }],
      edges: [{ id: "5:a:3", source: "4:a:1", target: "4:a:4", type: "VISITED", properties: {} }],
      truncated: false,
    };
    const merged = mergeGraphResults(graph, expansion);
    expect(merged.nodes).toHaveLength(4);
    expect(merged.edges).toHaveLength(3);
    expect(merged.truncated).toBe(false);
    expect(mergeGraphResults({ ...graph, truncated: true }, expansion).truncated).toBe(true);
  });

  it("projects directed spatial edges and coordinates into map-preview rows", () => {
    const normalized = normalizeGraphResult(graph, GRAPH_WEB_NODE_LIMIT)!;
    const spatial = graphSpatialEdges(normalized);
    expect(spatial.points).toHaveLength(3);
    expect(spatial.lines).toHaveLength(2);
    const preview = graphSpatialQueryResult(spatial);
    expect(preview.columns).toContain("geometry");
    expect(preview.rows).toContainEqual(expect.objectContaining({
      id: "4:a:1", kind: "节点", geometry: "POINT(104.06 30.67)",
    }));
    expect(preview.rows).toContainEqual(expect.objectContaining({
      id: "5:a:1", kind: "有向边", source: "4:a:1", target: "4:a:2", type: "LIVES_IN",
      geometry: "LINESTRING(104.06 30.67, 104.07 30.66)",
    }));
  });
});
