import { describe, expect, it } from "vitest";
import {
  GRAPH_RUST_NODE_LIMIT,
  GRAPH_WEB_NODE_LIMIT,
  graphSpatialEdges,
  normalizeGraphResult,
} from "./graph.js";

describe("shared graph kernel", () => {
  it("stringifies numeric IDs, deduplicates nodes, and drops dangling and duplicate edges", () => {
    const result = normalizeGraphResult({
      nodes: [
        { id: 1, labels: ["Place"], properties: { lat: 30, lon: 120 } },
        { id: "1", labels: ["Place"], properties: { lat: 30, lon: 120 } },
        { id: 2, labels: ["Route"], properties: { lat: 31, lon: 121 } },
      ],
      edges: [
        { id: "e1", source: 1, target: 2, type: "LINKS" },
        { id: "e1", source: "1", target: "2", type: "LINKS" },
        { id: "e-bad", source: "1", target: "999", type: "LINKS" },
      ],
    });
    expect(result?.nodes.map(n => n.id)).toEqual(["1", "2"]);
    expect(result?.edges.map(e => e.id)).toEqual(["e1"]);
    expect(result?.truncated).toBe(false);
  });

  it("truncates above the Web and Rust caps and flags truncated", () => {
    const nodes = Array.from({ length: GRAPH_RUST_NODE_LIMIT + 5 }, (_, i) => ({ id: String(i), labels: [], properties: {} }));
    const edges = nodes.slice(1).map((_, i) => ({ id: `e${i}`, source: String(i), target: String(i + 1), type: "NEXT" }));
    expect(normalizeGraphResult({ nodes, edges })?.nodes).toHaveLength(GRAPH_WEB_NODE_LIMIT);
    const rust = normalizeGraphResult({ nodes, edges }, GRAPH_RUST_NODE_LIMIT);
    expect(rust?.nodes).toHaveLength(GRAPH_RUST_NODE_LIMIT);
    expect(rust?.truncated).toBe(true);
  });

  it("returns undefined for input without node or edge arrays", () => {
    expect(normalizeGraphResult(null)).toBeUndefined();
    expect(normalizeGraphResult({ columns: [], rows: [] })).toBeUndefined();
  });

  it("projects valid WGS84 point properties to points and directed spatial lines", () => {
    const graph = normalizeGraphResult({
      nodes: [
        { id: "a", labels: ["City"], properties: { latitude: 31.2, longitude: 121.5 } },
        { id: "b", labels: ["City"], properties: { location: { type: "Point", coordinates: [116.4, 39.9] } } },
        { id: "c", labels: ["City"], properties: { geo: "POINT(113.3 23.1)" } },
        { id: "bad", labels: ["City"], properties: { lat: 999, lon: 999 } },
      ],
      edges: [
        { id: "e1", source: "a", target: "b", type: "ROUTE" },
        { id: "e2", source: "b", target: "bad", type: "ROUTE" },
      ],
    });
    const spatial = graphSpatialEdges(graph);
    expect(spatial.points.map(p => p.id)).toEqual(["a", "b", "c"]);
    expect(spatial.lines).toEqual([
      { id: "e1", source: "a", target: "b", type: "ROUTE", from: [121.5, 31.2], to: [116.4, 39.9] },
    ]);
  });
});
