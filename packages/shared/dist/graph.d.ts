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
export declare const GRAPH_WEB_NODE_LIMIT = 200;
export declare const GRAPH_RUST_NODE_LIMIT = 500;
/** Deduplicates string node IDs, drops dangling edges, and caps node count. */
export declare function normalizeGraphResult(input: unknown, limit?: number): QueryResultGraph | undefined;
/** Projects geo-located graph nodes and their edges to WGS84 points and directed lines. */
export declare function graphSpatialEdges(graph: QueryResultGraph | undefined | null): GraphSpatialEdges;
//# sourceMappingURL=graph.d.ts.map