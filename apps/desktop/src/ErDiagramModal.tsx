import { useCallback, useEffect, useMemo, useState } from "react";
import { Alert, Button, Empty, Modal, Select, Space, Spin, Tag, message } from "antd";
import { Download, RefreshCw, Share2 } from "lucide-react";
import type { ColumnInfo, TableForeignKeyInfo, TableInfo } from "@db-studio/shared";

interface ErTableNode {
  table: TableInfo;
  columns: ColumnInfo[];
  fks: TableForeignKeyInfo[];
  x: number;
  y: number;
}

interface ErDiagramModalProps {
  open: boolean;
  connectionId?: string;
  connectionName?: string;
  schemas: string[];
  onClose: () => void;
}

const CARD_W = 240;
const ROW_H = 22;
const HEAD_H = 30;
const GAP_X = 64;
const GAP_Y = 48;
const MAX_TABLES = 24;

export default function ErDiagramModal({ open, connectionId, connectionName, schemas, onClose }: ErDiagramModalProps) {
  const [schema, setSchema] = useState<string | undefined>(() => schemas[0]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string>();
  const [nodes, setNodes] = useState<ErTableNode[]>([]);
  const [truncatedCount, setTruncatedCount] = useState(0);

  useEffect(() => {
    if (!schema && schemas.length > 0) setSchema(schemas[0]);
  }, [schemas, schema]);

  const loadDiagram = useCallback(async () => {
    if (!connectionId) return;
    setLoading(true);
    setError(undefined);
    try {
      const tables = await window.dbStudio.database.tables(connectionId, schema, { limit: MAX_TABLES + 20 });
      const tableOnly = tables.filter((t) => (t.type ?? "table").toLowerCase().includes("table"));
      const slice = tableOnly.slice(0, MAX_TABLES);
      setTruncatedCount(Math.max(0, tableOnly.length - slice.length));

      const colsPerRow = Math.max(2, Math.min(4, Math.ceil(Math.sqrt(slice.length || 1))));
      const loaded: ErTableNode[] = [];
      let rowY = 24;
      let maxRowH = 0;

      for (let i = 0; i < slice.length; i++) {
        const t = slice[i]!;
        const [columns, fks] = await Promise.all([
          window.dbStudio.database.columns(connectionId, t.name, t.schema ?? schema).catch(() => []),
          window.dbStudio.database.foreignKeys(connectionId, t.name, t.schema ?? schema).catch(() => []),
        ]);
        const colIdx = i % colsPerRow;
        if (i > 0 && colIdx === 0) {
          rowY += maxRowH + GAP_Y;
          maxRowH = 0;
        }
        const visibleCols = Math.min(columns.length, 16);
        const h = HEAD_H + Math.max(1, visibleCols) * ROW_H + 8;
        maxRowH = Math.max(maxRowH, h);
        loaded.push({
          table: t,
          columns,
          fks,
          x: 24 + colIdx * (CARD_W + GAP_X),
          y: rowY,
        });
      }
      setNodes(loaded);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setNodes([]);
    } finally {
      setLoading(false);
    }
  }, [connectionId, schema]);

  useEffect(() => {
    if (open && connectionId) void loadDiagram();
  }, [open, connectionId, loadDiagram]);

  const edges = useMemo(() => {
    const byName = new Map(nodes.map((n) => [n.table.name.toLowerCase(), n]));
    const list: Array<{ key: string; x1: number; y1: number; x2: number; y2: number; label: string }> = [];
    for (const node of nodes) {
      for (const fk of node.fks) {
        const target = byName.get((fk.referencedTable || "").toLowerCase());
        if (!target) continue;
        const srcCol = fk.columns[0] ?? "";
        const dstCol = fk.referencedColumns[0] ?? "";
        const srcIdx = node.columns.findIndex((c) => c.name === srcCol);
        const dstIdx = target.columns.findIndex((c) => c.name === dstCol);
        const y1 = node.y + HEAD_H + (srcIdx >= 0 ? Math.min(srcIdx, 15) : 0) * ROW_H + ROW_H * 0.5;
        const y2 = target.y + HEAD_H + (dstIdx >= 0 ? Math.min(dstIdx, 15) : 0) * ROW_H + ROW_H * 0.5;
        const x1 = node.x + (node.x < target.x ? CARD_W : 0);
        const x2 = target.x + (node.x < target.x ? 0 : CARD_W);
        list.push({
          key: `${node.table.name}.${srcCol}->${target.table.name}.${dstCol}`,
          x1,
          y1,
          x2,
          y2,
          label: `${srcCol} → ${dstCol}`,
        });
      }
    }
    return list;
  }, [nodes]);

  const canvasSize = useMemo(() => {
    let maxW = 760;
    let maxH = 420;
    for (const n of nodes) {
      const h = HEAD_H + Math.max(1, Math.min(n.columns.length, 16)) * ROW_H + 16;
      maxW = Math.max(maxW, n.x + CARD_W + 40);
      maxH = Math.max(maxH, n.y + h + 40);
    }
    return { w: maxW, h: maxH };
  }, [nodes]);

  const exportSvg = () => {
    const el = document.getElementById("db-studio-er-svg");
    if (!el) return;
    const blob = new Blob([el.outerHTML], { type: "image/svg+xml;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `er-diagram-${schema || "default"}.svg`;
    a.click();
    URL.revokeObjectURL(url);
    message.success("已导出 ER 图 SVG");
  };

  return (
    <Modal
      open={open}
      onCancel={onClose}
      width={1060}
      title={
        <Space size={8}>
          <Share2 size={16} />
          <span>ER 实体关系图{connectionName ? ` · ${connectionName}` : ""}</span>
        </Space>
      }
      footer={[
        <Button key="export" icon={<Download size={14} />} disabled={nodes.length === 0} onClick={exportSvg}>
          导出 SVG
        </Button>,
        <Button key="close" type="primary" onClick={onClose}>
          关闭
        </Button>,
      ]}
    >
      <Space style={{ marginBottom: 12 }} wrap>
        {schemas.length > 0 && (
          <Select
            style={{ width: 200 }}
            value={schema}
            placeholder="选择 Schema"
            onChange={(v: string) => setSchema(v)}
            options={schemas.map((s) => ({ value: s, label: s }))}
          />
        )}
        <Button icon={<RefreshCw size={14} />} loading={loading} onClick={() => void loadDiagram()}>
          刷新
        </Button>
        <Tag>{nodes.length} 张表</Tag>
        <Tag color="blue">{edges.length} 条外键关系</Tag>
      </Space>

      {truncatedCount > 0 && (
        <Alert
          type="warning"
          showIcon
          style={{ marginBottom: 10 }}
          message={`为保障 WebView 渲染流畅，仅展示前 ${MAX_TABLES} 张表，另有 ${truncatedCount} 张表已省略。`}
        />
      )}
      {error && <Alert type="error" showIcon message={error} style={{ marginBottom: 10 }} />}

      <div
        style={{
          height: 560,
          overflow: "auto",
          border: "1px solid var(--wb-border, #cfd7d1)",
          borderRadius: 6,
          background: "var(--wb-bg-app, #f4f6f2)",
        }}
      >
        {loading ? (
          <div style={{ height: "100%", display: "grid", placeItems: "center" }}>
            <Spin tip="正在读取表结构与外键关系..." />
          </div>
        ) : nodes.length === 0 ? (
          <div style={{ height: "100%", display: "grid", placeItems: "center" }}>
            <Empty description="当前 Schema 下没有可展示的表" />
          </div>
        ) : (
          <svg
            id="db-studio-er-svg"
            xmlns="http://www.w3.org/2000/svg"
            width={canvasSize.w}
            height={canvasSize.h}
            viewBox={`0 0 ${canvasSize.w} ${canvasSize.h}`}
          >
            <defs>
              <marker id="er-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                <path d="M 0 0 L 10 5 L 0 10 z" fill="#315e87" />
              </marker>
            </defs>
            {edges.map((e) => {
              const midX = (e.x1 + e.x2) * 0.5;
              return (
                <g key={e.key}>
                  <path
                    d={`M ${e.x1} ${e.y1} C ${midX} ${e.y1}, ${midX} ${e.y2}, ${e.x2} ${e.y2}`}
                    fill="none"
                    stroke="#315e87"
                    strokeWidth={1.5}
                    markerEnd="url(#er-arrow)"
                    opacity={0.78}
                  />
                  <title>{e.label}</title>
                </g>
              );
            })}
            {nodes.map((node) => {
              const visibleCols = node.columns.slice(0, 16);
              const h = HEAD_H + Math.max(1, visibleCols.length) * ROW_H + 8;
              return (
                <g key={node.table.name} transform={`translate(${node.x},${node.y})`}>
                  <rect width={CARD_W} height={h} rx={6} fill="#ffffff" stroke="#b8c3bc" strokeWidth={1} />
                  <path d={`M 0 6 Q 0 0 6 0 L ${CARD_W - 6} 0 Q ${CARD_W} 0 ${CARD_W} 6 L ${CARD_W} ${HEAD_H} L 0 ${HEAD_H} Z`} fill="#e8eff6" />
                  <text x={10} y={20} fontSize={12} fontWeight={600} fill="#141916">
                    {node.table.name.slice(0, 28)}
                  </text>
                  {visibleCols.map((col, idx) => (
                    <g key={col.name} transform={`translate(0,${HEAD_H + idx * ROW_H})`}>
                      <text x={10} y={15} fontSize={11} fill={col.primaryKey ? "#315e87" : "#232925"} fontWeight={col.primaryKey ? 600 : 400}>
                        {col.primaryKey ? "🔑 " : ""}
                        {col.name.slice(0, 18)}
                      </text>
                      <text x={CARD_W - 10} y={15} fontSize={10} fill="#66736a" textAnchor="end">
                        {(col.dataType || "").slice(0, 12)}
                      </text>
                    </g>
                  ))}
                  {node.columns.length > 16 && (
                    <text x={10} y={h - 6} fontSize={10} fill="#66736a">
                      … 还有 {node.columns.length - 16} 列
                    </text>
                  )}
                </g>
              );
            })}
          </svg>
        )}
      </div>
    </Modal>
  );
}
