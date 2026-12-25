import { memo, useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import {
  GRAPH_TRUNCATION_NOTICE,
  buildNeighborCypher,
  layoutGraph,
  mergeGraphResults,
  visibleGraphLabelIds,
  type GraphLayout,
} from "./graph-view";
import type { QueryResultGraph } from "@db-studio/shared";

interface GraphViewProps {
  graph: QueryResultGraph;
  /** Must run the supplied Cypher statement against the active connection. */
  onExpandNode?: (elementId: string, cypher: string) => Promise<QueryResultGraph | undefined>;
}

type GraphSelection = { kind: "node" | "edge"; id: string } | null;

const GRAPH_VIEW_CSS = `
.wb-graph-view { position: relative; display: flex; flex-direction: column; flex: 1 1 auto; min-height: 240px; overflow: hidden; background: #f8fafc; }
.wb-graph-truncated { padding: 6px 12px; background: #fffbeb; border-bottom: 1px solid #fde68a; color: #92400e; font-size: 12px; }
.wb-graph-toolbar { display: flex; align-items: center; gap: 8px; padding: 6px 12px; border-bottom: 1px solid var(--wb-border, #e2e8f0); background: var(--wb-bg-surface, #ffffff); font-size: 12px; color: var(--wb-text-secondary, #475569); }
.wb-graph-toolbar button { padding: 2px 8px; border: 1px solid var(--wb-border, #d8dee6); border-radius: 4px; background: var(--wb-bg-surface, #ffffff); color: var(--wb-text, #0f172a); cursor: pointer; font-size: 11px; }
.wb-graph-toolbar button:hover { background: var(--wb-bg-hover, #f1f5f9); }
.wb-graph-hint { margin-left: auto; font-size: 11px; opacity: 0.8; }
.wb-graph-canvas { display: block; flex: 1 1 auto; touch-action: none; }
.wb-graph-empty { display: flex; align-items: center; justify-content: center; flex: 1 1 auto; color: var(--wb-text-secondary, #64748b); font-size: 13px; }
.wb-graph-error { padding: 6px 12px; background: #fff1f0; color: #cf1322; font-size: 12px; }
.wb-graph-inspector { position: absolute; right: 12px; top: 46px; width: 280px; max-height: calc(100% - 60px); display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; border: 1px solid var(--wb-border, #d8dee6); border-radius: 6px; background: var(--wb-bg-surface, #ffffff); box-shadow: 0 6px 18px rgba(15, 23, 42, 0.12); font-size: 12px; }
.wb-graph-inspector-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.wb-graph-inspector-head button { border: none; background: transparent; cursor: pointer; font-size: 16px; line-height: 1; }
.wb-graph-inspector-meta { color: var(--wb-text-secondary, #475569); font-size: 11px; word-break: break-all; }
.wb-graph-expand { align-self: flex-start; padding: 3px 8px; border: 1px solid var(--wb-brand, #1677ff); border-radius: 4px; background: var(--wb-brand, #1677ff); color: #ffffff; cursor: pointer; font-size: 11px; }
.wb-graph-expand:disabled { opacity: 0.6; cursor: wait; }
.wb-graph-properties { margin: 0; padding: 8px; border-radius: 4px; background: #f8fafc; overflow: auto; max-height: 240px; font-size: 11px; line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
`;

function colorForLabel(label: string): string {
  const palette = ["#3b82f6", "#10b981", "#f59e0b", "#8b5cf6", "#ef4444", "#06b6d4", "#ec4899", "#84cc16"];
  let hash = 0;
  for (let i = 0; i < label.length; i += 1) hash = (hash * 31 + label.charCodeAt(i)) | 0;
  return palette[Math.abs(hash) % palette.length]!;
}

function nodeTitle(node: { labels: string[]; properties: Record<string, unknown>; id: string }): string {
  const name = node.properties.name ?? node.properties.title ?? node.properties.label;
  const text = typeof name === "string" || typeof name === "number" ? String(name) : "";
  return text || node.labels[0] || node.id.slice(0, 24);
}

function distanceToSegment(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const dx = bx - ax;
  const dy = by - ay;
  const lenSq = dx * dx + dy * dy;
  const t = lenSq ? Math.min(1, Math.max(0, ((px - ax) * dx + (py - ay) * dy) / lenSq)) : 0;
  return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}

function GraphView({ graph, onExpandNode }: GraphViewProps) {
  const [graphState, setGraphState] = useState(graph);
  const [transform, setTransform] = useState({ x: 0, y: 0, scale: 1 });
  const [size, setSize] = useState({ width: 760, height: 520 });
  const [selection, setSelection] = useState<GraphSelection>(null);
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [expandError, setExpandError] = useState<string | null>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const hostRef = useRef<HTMLDivElement>(null);
  const previousPositionsRef = useRef<Map<string, { x: number; y: number }> | undefined>(undefined);
  const dragRef = useRef<{ pointerX: number; pointerY: number; originX: number; originY: number; moved: boolean } | null>(null);

  useEffect(() => {
    setGraphState(graph);
    setSelection(null);
    setExpandError(null);
    previousPositionsRef.current = undefined;
    setTransform({ x: 0, y: 0, scale: 1 });
  }, [graph]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const update = () => setSize({ width: Math.max(240, host.clientWidth), height: Math.max(200, host.clientHeight) });
    update();
    const observer = new ResizeObserver(update);
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  const layout: GraphLayout = useMemo(
    () => layoutGraph(graphState, previousPositionsRef.current),
    [graphState],
  );
  const positionById = useMemo(() => new Map(layout.nodes.map((node) => [node.id, node])), [layout]);
  const visibleLabels = useMemo(() => visibleGraphLabelIds(layout, transform.scale), [layout, transform.scale]);

  const zoomAt = useCallback((factor: number, cx = size.width / 2, cy = size.height / 2) => {
    setTransform((current) => {
      const scale = Math.min(4, Math.max(0.2, current.scale * factor));
      const ratio = scale / current.scale;
      return { scale, x: cx - (cx - current.x) * ratio, y: cy - (cy - current.y) * ratio };
    });
  }, [size.width, size.height]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const rect = canvas.getBoundingClientRect();
      zoomAt(event.deltaY < 0 ? 1.15 : 1 / 1.15, event.clientX - rect.left, event.clientY - rect.top);
    };
    canvas.addEventListener("wheel", onWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", onWheel);
  }, [zoomAt]);

  const hitTest = useCallback((screenX: number, screenY: number): GraphSelection => {
    const x = (screenX - transform.x) / transform.scale;
    const y = (screenY - transform.y) / transform.scale;
    const nodeRadius = Math.max(12, 10 / transform.scale);
    for (let i = layout.nodes.length - 1; i >= 0; i -= 1) {
      const node = layout.nodes[i]!;
      if (Math.hypot(node.x - x, node.y - y) <= nodeRadius) return { kind: "node", id: node.id };
    }
    const edgeThreshold = Math.max(4, 6 / transform.scale);
    let best: { id: string; distance: number } | null = null;
    for (const edge of layout.edges) {
      const from = positionById.get(edge.source);
      const to = positionById.get(edge.target);
      if (!from || !to) continue;
      const distance = distanceToSegment(x, y, from.x, from.y, to.x, to.y);
      if (distance <= edgeThreshold && (!best || distance < best.distance)) best = { id: edge.id, distance };
    }
    return best ? { kind: "edge", id: best.id } : null;
  }, [layout, positionById, transform]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.floor(size.width * dpr);
    canvas.height = Math.floor(size.height * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, size.width, size.height);
    ctx.fillStyle = "#f8fafc";
    ctx.fillRect(0, 0, size.width, size.height);
    ctx.save();
    ctx.translate(transform.x, transform.y);
    ctx.scale(transform.scale, transform.scale);

    for (const edge of layout.edges) {
      const from = positionById.get(edge.source);
      const to = positionById.get(edge.target);
      if (!from || !to) continue;
      const selected = selection?.kind === "edge" && selection.id === edge.id;
      ctx.strokeStyle = selected ? "#dc2626" : "#94a3b8";
      ctx.lineWidth = selected ? 3 : 1.5;
      ctx.beginPath();
      ctx.moveTo(from.x, from.y);
      ctx.lineTo(to.x, to.y);
      ctx.stroke();
      const angle = Math.atan2(to.y - from.y, to.x - from.x);
      const arrow = 9;
      const tipX = to.x - Math.cos(angle) * 16;
      const tipY = to.y - Math.sin(angle) * 16;
      ctx.fillStyle = selected ? "#dc2626" : "#94a3b8";
      ctx.beginPath();
      ctx.moveTo(tipX, tipY);
      ctx.lineTo(tipX - arrow * Math.cos(angle - 0.45), tipY - arrow * Math.sin(angle - 0.45));
      ctx.lineTo(tipX - arrow * Math.cos(angle + 0.45), tipY - arrow * Math.sin(angle + 0.45));
      ctx.closePath();
      ctx.fill();
      if (transform.scale >= 1.4 && layout.edges.length <= 80 && edge.type) {
        ctx.fillStyle = "#475569";
        ctx.font = "10px sans-serif";
        ctx.textAlign = "center";
        ctx.fillText(edge.type, (from.x + to.x) / 2, (from.y + to.y) / 2 - 4);
      }
    }

    for (const node of layout.nodes) {
      const label = node.labels[0] ?? "Node";
      const fill = colorForLabel(label);
      const selected = selection?.kind === "node" && selection.id === node.id;
      const hovered = hoverId === node.id;
      ctx.beginPath();
      ctx.arc(node.x, node.y, selected || hovered ? 15 : 12, 0, Math.PI * 2);
      ctx.fillStyle = fill;
      ctx.fill();
      ctx.lineWidth = selected ? 3 : busyId === node.id ? 3 : 1.5;
      ctx.strokeStyle = selected ? "#0f172a" : "#ffffff";
      ctx.stroke();
      if (visibleLabels.has(node.id)) {
        ctx.fillStyle = "#0f172a";
        ctx.font = `${selected ? "600 " : ""}11px sans-serif`;
        ctx.textAlign = "center";
        ctx.fillText(nodeTitle(node), node.x, node.y - 19);
      }
    }
    ctx.restore();
  }, [layout, positionById, transform, size, selection, hoverId, visibleLabels, busyId]);

  const expandNode = useCallback(async (nodeId: string) => {
    if (!onExpandNode || busyId) return;
    const cypher = buildNeighborCypher(nodeId);
    setBusyId(nodeId);
    setExpandError(null);
    try {
      const incoming = await onExpandNode(nodeId, cypher);
      if (incoming) {
        previousPositionsRef.current = new Map(layout.nodes.map((node) => [node.id, { x: node.x, y: node.y }]));
        setGraphState((current) => mergeGraphResults(current, incoming));
      }
    } catch (cause) {
      setExpandError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusyId(null);
    }
  }, [onExpandNode, busyId, layout.nodes]);

  const onPointerDown = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    dragRef.current = {
      pointerX: event.clientX,
      pointerY: event.clientY,
      originX: transform.x,
      originY: transform.y,
      moved: false,
    };
    event.currentTarget.setPointerCapture?.(event.pointerId);
  };

  const onPointerMove = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    if (drag) {
      const dx = event.clientX - drag.pointerX;
      const dy = event.clientY - drag.pointerY;
      if (Math.hypot(dx, dy) > 4) drag.moved = true;
      if (drag.moved) setTransform((current) => ({ ...current, x: drag.originX + dx, y: drag.originY + dy }));
      return;
    }
    const rect = event.currentTarget.getBoundingClientRect();
    const hit = hitTest(event.clientX - rect.left, event.clientY - rect.top);
    setHoverId(hit?.id ?? null);
  };

  const onPointerUp = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    dragRef.current = null;
    if (!drag || drag.moved) return;
    const rect = event.currentTarget.getBoundingClientRect();
    setSelection(hitTest(event.clientX - rect.left, event.clientY - rect.top));
  };

  const onDoubleClick = (event: ReactMouseEvent<HTMLCanvasElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const hit = hitTest(event.clientX - rect.left, event.clientY - rect.top);
    if (hit?.kind === "node") {
      setSelection(hit);
      void expandNode(hit.id);
    }
  };

  const selectedNode = selection?.kind === "node" ? positionById.get(selection.id) : undefined;
  const selectedEdge = selection?.kind === "edge" ? layout.edges.find((edge) => edge.id === selection.id) : undefined;

  return (
    <div className="wb-graph-view" ref={hostRef}>
      <style>{GRAPH_VIEW_CSS}</style>
      {layout.truncated && <div className="wb-graph-truncated" role="status">{GRAPH_TRUNCATION_NOTICE}</div>}
      <div className="wb-graph-toolbar">
        <span>{layout.nodes.length} 节点 · {layout.edges.length} 关系</span>
        <button type="button" onClick={() => zoomAt(1.2)}>放大</button>
        <button type="button" onClick={() => zoomAt(1 / 1.2)}>缩小</button>
        <button type="button" onClick={() => setTransform({ x: 0, y: 0, scale: 1 })}>重置视图</button>
        <span className="wb-graph-hint">滚轮缩放 · 拖拽平移 · 单击查看属性 · 双击节点展开一度邻居</span>
      </div>
      {expandError && <div className="wb-graph-error" role="alert">{expandError}</div>}
      {layout.nodes.length === 0 ? (
        <div className="wb-graph-empty" role="status">当前查询未返回可展示的节点或关系。</div>
      ) : (
        <canvas
          ref={canvasRef}
          className="wb-graph-canvas"
          style={{ width: size.width, height: size.height, cursor: hoverId ? "pointer" : "grab" }}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={() => { dragRef.current = null; }}
          onDoubleClick={onDoubleClick}
          aria-label="查询结果图谱画布"
        />
      )}
      {selection && (selectedNode || selectedEdge) && (
        <div className="wb-graph-inspector" role="region" aria-label="图元素属性">
          <div className="wb-graph-inspector-head">
            <b>{selectedNode ? `节点 · ${nodeTitle(selectedNode)}` : `关系 · ${selectedEdge?.type || "(未命名)"}`}</b>
            <button type="button" onClick={() => setSelection(null)} aria-label="关闭属性面板">×</button>
          </div>
          {selectedNode ? (
            <>
              <div className="wb-graph-inspector-meta">标签：{selectedNode.labels.join(", ") || "无"}</div>
              <div className="wb-graph-inspector-meta">elementId：{selectedNode.id}</div>
              {onExpandNode && (
                <button
                  type="button"
                  className="wb-graph-expand"
                  disabled={busyId === selectedNode.id}
                  onClick={() => void expandNode(selectedNode.id)}
                >
                  {busyId === selectedNode.id ? "正在查询一度邻居…" : "展开一度邻居"}
                </button>
              )}
            </>
          ) : (
            <div className="wb-graph-inspector-meta">{selectedEdge?.source} → {selectedEdge?.target}</div>
          )}
          <pre className="wb-graph-properties">
            {JSON.stringify(selectedNode?.properties ?? selectedEdge?.properties ?? {}, null, 2)}
          </pre>
        </div>
      )}
    </div>
  );
}

export default memo(GraphView);
