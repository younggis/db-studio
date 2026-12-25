import {
  GRAPH_WEB_NODE_LIMIT,
  normalizeGraphResult,
  type GraphEdge,
  type GraphNode,
  type GraphSpatialEdges,
  type QueryResult,
  type QueryResultGraph,
} from "@db-studio/shared";

export const GRAPH_TRUNCATION_NOTICE = `图谱超过 ${GRAPH_WEB_NODE_LIMIT} 节点上限，已截断显示；请使用 WHERE 或 LIMIT 缩小查询范围。`;
export const GRAPH_NEIGHBOR_LIMIT = 50;

export interface GraphLayoutNode extends GraphNode {
  x: number;
  y: number;
  degree: number;
}

export interface GraphLayout {
  nodes: GraphLayoutNode[];
  edges: GraphEdge[];
  width: number;
  height: number;
  truncated: boolean;
}

/** Backtick-escaped Cypher identifier for labels, relationship types and property keys. */
export function escapeCypherIdentifier(name: string): string {
  if (!name || /[\0\r\n]/.test(name) || name.length > 512) throw new Error("无效的 Cypher 对象名称。");
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) ? name : "`" + name.replaceAll("`", "``") + "`";
}

export function escapeCypherString(value: string): string {
  return value.replace(/\\/g, "\\\\").replace(/'/g, "\\'").replace(/[\r\n\0]/g, " ");
}

export function buildLabelPreviewCypher(label: string, limit = 25): string {
  return `MATCH (n:${escapeCypherIdentifier(label)}) RETURN n LIMIT ${Math.max(1, Math.min(1000, Math.floor(limit)))}`;
}

export function buildRelationshipPreviewCypher(relationshipType: string, limit = 25): string {
  return `MATCH ()-[r:${escapeCypherIdentifier(relationshipType)}]->() RETURN r LIMIT ${Math.max(1, Math.min(1000, Math.floor(limit)))}`;
}

export function buildNeighborCypher(elementId: string, limit = GRAPH_NEIGHBOR_LIMIT): string {
  const bounded = Math.max(1, Math.min(500, Math.floor(limit)));
  return `MATCH (n)-[r]-(m) WHERE elementId(n) = '${escapeCypherString(elementId)}' RETURN n, r, m LIMIT ${bounded}`;
}

/** Deterministic force-directed layout with optional previous positions for stable expansion. */
export function layoutGraph(
  graph: QueryResultGraph | undefined,
  previous?: ReadonlyMap<string, { x: number; y: number }>,
): GraphLayout {
  const width = 760;
  const height = 520;
  const padding = 56;
  if (!graph || graph.nodes.length === 0) {
    return { nodes: [], edges: [], width, height, truncated: Boolean(graph?.truncated) };
  }
  const maxEdges = Math.max(500, GRAPH_WEB_NODE_LIMIT * 4);
  const truncated = Boolean(graph.truncated) || graph.nodes.length > GRAPH_WEB_NODE_LIMIT || graph.edges.length > maxEdges;
  const nodes = graph.nodes.slice(0, GRAPH_WEB_NODE_LIMIT);
  const ids = new Set(nodes.map((node) => node.id));
  const edges = graph.edges.filter((edge) => ids.has(edge.source) && ids.has(edge.target)).slice(0, maxEdges);
  const degree = new Map<string, number>();
  for (const edge of edges) {
    degree.set(edge.source, (degree.get(edge.source) ?? 0) + 1);
    degree.set(edge.target, (degree.get(edge.target) ?? 0) + 1);
  }
  const ordered = [...nodes].sort((a, b) =>
    (degree.get(b.id) ?? 0) - (degree.get(a.id) ?? 0) || a.id.localeCompare(b.id));
  const positions = new Map<string, { x: number; y: number }>();
  const goldenAngle = Math.PI * (3 - Math.sqrt(5));
  ordered.forEach((node, index) => {
    const prior = previous?.get(node.id);
    if (prior) {
      positions.set(node.id, { x: prior.x, y: prior.y });
      return;
    }
    const radius = 36 * Math.sqrt(index + 1);
    const angle = index * goldenAngle;
    positions.set(node.id, { x: radius * Math.cos(angle), y: radius * Math.sin(angle) });
  });

  const adjacency = new Map<string, string[]>();
  for (const edge of edges) {
    if (!adjacency.has(edge.source)) adjacency.set(edge.source, []);
    if (!adjacency.has(edge.target)) adjacency.set(edge.target, []);
    adjacency.get(edge.source)!.push(edge.target);
    adjacency.get(edge.target)!.push(edge.source);
  }
  const idsList = ordered.map((node) => node.id);
  for (let iteration = 0; iteration < 60; iteration += 1) {
    const forces = new Map<string, { x: number; y: number }>();
    for (const id of idsList) forces.set(id, { x: 0, y: 0 });
    for (let i = 0; i < idsList.length; i += 1) {
      const aId = idsList[i]!;
      const a = positions.get(aId)!;
      for (let j = i + 1; j < idsList.length; j += 1) {
        const bId = idsList[j]!;
        const b = positions.get(bId)!;
        let dx = a.x - b.x;
        let dy = a.y - b.y;
        let distSq = dx * dx + dy * dy;
        if (distSq < 1) {
          dx = ((i * 17 + j * 31) % 11 - 5) * 0.2 + 0.1;
          dy = ((i * 29 + j * 13) % 11 - 5) * 0.2 + 0.1;
          distSq = dx * dx + dy * dy;
        }
        const dist = Math.sqrt(distSq);
        const repulsion = Math.min(900, 24_000 / distSq);
        const fx = (dx / dist) * repulsion;
        const fy = (dy / dist) * repulsion;
        forces.get(aId)!.x += fx;
        forces.get(aId)!.y += fy;
        forces.get(bId)!.x -= fx;
        forces.get(bId)!.y -= fy;
      }
    }
    for (const edge of edges) {
      const a = positions.get(edge.source)!;
      const b = positions.get(edge.target)!;
      const dx = b.x - a.x;
      const dy = b.y - a.y;
      const dist = Math.max(1, Math.sqrt(dx * dx + dy * dy));
      const pull = (dist - 110) * 0.045;
      const fx = (dx / dist) * pull;
      const fy = (dy / dist) * pull;
      forces.get(edge.source)!.x += fx;
      forces.get(edge.source)!.y += fy;
      forces.get(edge.target)!.x -= fx;
      forces.get(edge.target)!.y -= fy;
    }
    const cooling = 1 - iteration / 70;
    for (const id of idsList) {
      const pos = positions.get(id)!;
      const force = forces.get(id)!;
      force.x -= pos.x * 0.018;
      force.y -= pos.y * 0.018;
      const step = Math.min(18, Math.hypot(force.x, force.y)) * cooling;
      const magnitude = Math.max(0.0001, Math.hypot(force.x, force.y));
      pos.x += (force.x / magnitude) * step;
      pos.y += (force.y / magnitude) * step;
    }
  }

  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (const pos of positions.values()) {
    minX = Math.min(minX, pos.x);
    maxX = Math.max(maxX, pos.x);
    minY = Math.min(minY, pos.y);
    maxY = Math.max(maxY, pos.y);
  }
  const spanX = Math.max(1, maxX - minX);
  const spanY = Math.max(1, maxY - minY);
  const scale = Math.min((width - padding * 2) / spanX, (height - padding * 2) / spanY);
  const offsetX = (width - spanX * scale) / 2 - minX * scale;
  const offsetY = (height - spanY * scale) / 2 - minY * scale;
  const layoutNodes: GraphLayoutNode[] = ordered.map((node) => {
    const pos = positions.get(node.id)!;
    return {
      ...node,
      degree: adjacency.get(node.id)?.length ?? 0,
      x: pos.x * scale + offsetX,
      y: pos.y * scale + offsetY,
    };
  });
  return { nodes: layoutNodes, edges, width, height, truncated };
}

/** Level-of-detail label visibility: hide labels when zoomed out or the graph is dense. */
export function visibleGraphLabelIds(layout: GraphLayout, zoom: number): Set<string> {
  if (zoom < 0.55 || (layout.nodes.length > 100 && zoom < 1)) return new Set();
  const budget = zoom < 1
    ? Math.min(24, Math.floor(layout.nodes.length * 0.2))
    : zoom < 1.45
      ? Math.min(80, Math.floor(layout.nodes.length * 0.6))
      : layout.nodes.length;
  return new Set([...layout.nodes]
    .sort((a, b) => b.degree - a.degree || a.id.localeCompare(b.id))
    .slice(0, budget)
    .map((node) => node.id));
}

export function mergeGraphResults(current: QueryResultGraph, incoming?: QueryResultGraph): QueryResultGraph {
  if (!incoming) return current;
  const merged = normalizeGraphResult({
    nodes: [...current.nodes, ...incoming.nodes],
    edges: [...current.edges, ...incoming.edges],
  }, GRAPH_WEB_NODE_LIMIT);
  if (!merged) return current;
  return {
    ...merged,
    truncated: current.truncated || incoming.truncated || merged.truncated,
  };
}

/** Projects the shared spatial projection into a table result the existing map panel can render. */
export function graphSpatialQueryResult(spatial: GraphSpatialEdges): QueryResult {
  const columns = ["id", "kind", "labels", "type", "source", "target", "direction", "geometry"];
  const rows: Record<string, unknown>[] = [];
  for (const point of spatial.points) {
    rows.push({
      ...point.properties,
      id: point.id,
      kind: "节点",
      labels: point.labels.join(", "),
      geometry: `POINT(${point.lon} ${point.lat})`,
    });
  }
  for (const line of spatial.lines) {
    rows.push({
      id: line.id,
      kind: "有向边",
      type: line.type,
      source: line.source,
      target: line.target,
      direction: `${line.source} → ${line.target}`,
      geometry: `LINESTRING(${line.from[0]} ${line.from[1]}, ${line.to[0]} ${line.to[1]})`,
    });
  }
  return { columns, rows, rowCount: rows.length };
}
