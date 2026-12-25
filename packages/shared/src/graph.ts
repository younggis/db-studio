import { vectorPayloadPoint } from "./vector-payload.js";

export interface GraphNode {
  id: string;
  labels: string[];
  properties: Record<string, unknown>;
}

export interface GraphEdge {
  id: string;
  source: string;
  target: string;
  type: string;
  properties: Record<string, unknown>;
}

export interface QueryResultGraph {
  nodes: GraphNode[];
  edges: GraphEdge[];
  truncated: boolean;
}

export interface GraphSpatialPoint {
  id: string;
  lon: number;
  lat: number;
  labels: string[];
  properties: Record<string, unknown>;
}

export interface GraphSpatialLine {
  id: string;
  source: string;
  target: string;
  type: string;
  from: [number, number];
  to: [number, number];
}

export interface GraphSpatialEdges {
  points: GraphSpatialPoint[];
  lines: GraphSpatialLine[];
}

export const GRAPH_WEB_NODE_LIMIT = 200;
export const GRAPH_RUST_NODE_LIMIT = 500;

function stringId(value: unknown): string | undefined {
  if (typeof value === "string") return value.trim() || undefined;
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  if (typeof value === "bigint") return String(value);
  return undefined;
}

function objectValue(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : {};
}

/** Deduplicates string node IDs, drops dangling edges, and caps node count. */
export function normalizeGraphResult(input: unknown, limit = GRAPH_WEB_NODE_LIMIT): QueryResultGraph | undefined {
  if (!input || typeof input !== "object") return undefined;
  const raw = objectValue(input);
  if (!Array.isArray(raw.nodes) && !Array.isArray(raw.edges)) return undefined;
  const cap = Math.max(1, Math.floor(limit));
  const seen = new Set<string>();
  const nodes: GraphNode[] = [];
  let truncated = false;
  for (const item of Array.isArray(raw.nodes) ? raw.nodes : []) {
    const rec = objectValue(item);
    const id = stringId(rec.id ?? rec.elementId ?? rec.nodeId);
    if (!id || seen.has(id)) continue;
    if (nodes.length >= cap) {
      truncated = true;
      continue;
    }
    seen.add(id);
    const labels = Array.isArray(rec.labels)
      ? rec.labels.filter((label): label is string => typeof label === "string")
      : typeof rec.label === "string" ? [rec.label] : [];
    nodes.push({ id, labels, properties: objectValue(rec.properties ?? rec) });
  }
  const edges: GraphEdge[] = [];
  const edgeIds = new Set<string>();
  for (const item of Array.isArray(raw.edges) ? raw.edges : []) {
    const rec = objectValue(item);
    const source = stringId(rec.source ?? rec.start ?? rec.startNode ?? rec.startNodeId);
    const target = stringId(rec.target ?? rec.end ?? rec.endNode ?? rec.endNodeId);
    if (!source || !target || !seen.has(source) || !seen.has(target)) continue;
    const type = typeof rec.type === "string" ? rec.type : "";
    const id = stringId(rec.id ?? rec.relationshipId ?? rec.elementId)
      ?? `${source}->${target}:${type}:${edges.length}`;
    if (edgeIds.has(id)) continue;
    edgeIds.add(id);
    edges.push({ id, source, target, type, properties: objectValue(rec.properties ?? rec) });
  }
  return { nodes, edges, truncated };
}

function nodeCoordinates(properties: Record<string, unknown>): [number, number] | undefined {
  const wkt = vectorPayloadPoint(properties);
  if (!wkt) return undefined;
  const match = /^POINT\(([-+.\deE]+) ([-+.\deE]+)\)$/.exec(wkt);
  if (!match) return undefined;
  const lon = Number(match[1]);
  const lat = Number(match[2]);
  return Number.isFinite(lon) && Number.isFinite(lat) && Math.abs(lon) <= 180 && Math.abs(lat) <= 90
    ? [lon, lat] : undefined;
}

/** Projects geo-located graph nodes and their edges to WGS84 points and directed lines. */
export function graphSpatialEdges(graph: QueryResultGraph | undefined | null): GraphSpatialEdges {
  const points: GraphSpatialPoint[] = [];
  const byId = new Map<string, [number, number]>();
  if (!graph) return { points, lines: [] };
  for (const node of graph.nodes) {
    const coords = nodeCoordinates(node.properties);
    if (!coords) continue;
    byId.set(node.id, coords);
    points.push({ id: node.id, lon: coords[0], lat: coords[1], labels: node.labels, properties: node.properties });
  }
  const lines: GraphSpatialLine[] = [];
  for (const edge of graph.edges) {
    const from = byId.get(edge.source);
    const to = byId.get(edge.target);
    if (!from || !to) continue;
    lines.push({ id: edge.id, source: edge.source, target: edge.target, type: edge.type, from, to });
  }
  return { points, lines };
}
