import { useEffect, useMemo, useRef, useState } from "react";
import { Button, Space } from "antd";

export interface Geometry { type: string; coordinates?: unknown; geometries?: Geometry[] }
type Point = [number, number];
type Shape = { points: Point[]; polygon: boolean };
export interface MapLayer { label: string; crs?: string; geometries: Geometry[] }

function shapes(g: Geometry | null): Shape[] {
  if (!g) return [];
  const point = (v: unknown): v is Point => Array.isArray(v) && Number.isFinite(v[0]) && Number.isFinite(v[1]);
  const c = g.coordinates;
  if (g.type === "GeometryCollection") return (g.geometries ?? []).flatMap(shapes);
  if (!Array.isArray(c)) return [];
  if (g.type === "Point") return point(c) ? [{ points: [c], polygon: false }] : [];
  if (g.type === "LineString") return [{ points: c.filter(point), polygon: false }];
  if (g.type === "Polygon") return c.filter(Array.isArray).map(ring => ({ points: ring.filter(point), polygon: true }));
  if (g.type.startsWith("Multi")) return c.flatMap(coordinates => shapes({ type: g.type.slice(5), coordinates }));
  return [];
}

const colors = ["#1463cc", "#c65317", "#047857", "#8846b2", "#bc355c"];
const reset = { zoom: 1, x: 0, y: 0 };

export default function LayerMap({ layers, selected, onSelect, onRemove, onTop }: {
  layers: MapLayer[];
  onRemove: (item: MapLayer) => void;
  onTop: (item: MapLayer) => void;
  selected?: { label: string; index: number };
  onSelect: (label: string, index: number) => void;
}) {
  const [palette, setPalette] = useState<Record<string,string>>({});
  const [box, setBox] = useState<[number,number,number,number]>();
  const [hits, setHits] = useState(new Set<string>());
  const [hidden, setHidden] = useState<string[]>([]);
  useEffect(() => { setHits(new Set()); }, [layers, hidden]);
  const colorOf = (label:string) => palette[label] ?? colors[Number(label[1]) - 1] ?? colors[0];
  const [view, setView] = useState(reset);
  const drag = useRef<Point | null>(null);
  const moved = useRef(false);
  const scene = useMemo(() => {
    const data = layers.map(l => l.geometries.map(shapes));
    let left = Infinity, right = -Infinity, top = -Infinity, bottom = Infinity;
    for (const group of data) for (const feature of group) for (const shape of feature) for (const [x, y] of shape.points) {
      left = Math.min(x, left); right = Math.max(x, right);
      top = Math.max(y, top); bottom = Math.min(y, bottom);
    }
    if (!Number.isFinite(left)) return null;
    // Local equirectangular display for WGS84. Stored coordinates remain untouched.
    const aspect = layers[0]?.crs?.toUpperCase() === "EPSG:4326"
      ? Math.max(0.001, Math.cos((top + bottom) * Math.PI / 360)) : 1;
    const scale = Math.min(640 / ((right - left) * aspect || 1e-10), 228 / (top - bottom || 1e-10));
    return data.map(features => features.map(group => {
      const points: Point[] = [];
      const lines: string[] = [], rings: string[] = [];
      for (const s of group) {
        const coords = s.points.map(([x, y]): Point => [350 + (x - (left + right) / 2) * scale * aspect, 135 - (y - (top + bottom) / 2) * scale]);
        if (coords.length === 1) points.push(coords[0]!);
        else if (coords.length > 1) (s.polygon ? rings : lines).push("M" + coords.join("L") + (s.polygon ? "Z" : ""));
      }
      return { points, lines: lines.join(" "), rings: rings.join(" ") };
    }));
  }, [layers]);
  if (!scene) return <p>样本中没有可显示的几何。</p>;
  const zoom = (factor: number) => setView(v => {
    const zoom = Math.min(32, Math.max(0.5, v.zoom * factor));
    return { zoom, x: v.x * zoom / v.zoom, y: v.y * zoom / v.zoom };
  });
  return <div>
    <Space wrap>
      {layers.map(l => <Space key={l.label} size={4}>
        <label style={{ color: colorOf(l.label) }}>
          <input type="checkbox" checked={!hidden.includes(l.label)}
            onChange={() => setHidden(old => old.includes(l.label) ? old.filter(id => id !== l.label) : [...old, l.label])} />
          {l.label}
        </label>
        <input type="color" aria-label={l.label + "颜色"} value={colorOf(l.label)}
          style={{width:28,height:22,padding:0,border:0}}
          onChange={e => setPalette({...palette,[l.label]:e.target.value})} />
        <Button size="small" aria-label={l.label + "置顶"} onClick={() => onTop(l)}>↑</Button>
        <Button size="small" aria-label={l.label + "移除"} onClick={() => onRemove(l)}>×</Button>
      </Space>)}
      <Button size="small" aria-label="缩小" onClick={() => zoom(0.5)}>−</Button>
      <Button size="small" aria-label="放大" onClick={() => zoom(2)}>+</Button>
      <Button size="small" onClick={() => setView(reset)}>全图</Button>
      {hits.size > 0 && <Button size="small" onClick={() => setHits(new Set())}>清除框选 · {hits.size}</Button>}
    </Space>
    <svg viewBox="0 0 700 270" role="img" aria-label="图层样本叠加图"
      style={{ display: "block", width: "100%", marginTop: 8, borderRadius: 8, background: "#f4f7fb", cursor: "grab", touchAction: "none" }}
      onPointerDown={e => { moved.current = false;
        if (e.shiftKey) {
          const rect = e.currentTarget.getBoundingClientRect();
          const k = 700 / rect.width;
          const x = (e.clientX - rect.left) * k, y = (e.clientY - rect.top) * k;
          setBox([x,y,x,y]);
          moved.current = true;
          e.currentTarget.setPointerCapture(e.pointerId);
          return;
        }
        drag.current = [e.clientX, e.clientY];
        (e.target as Element).setPointerCapture(e.pointerId); }}
      onLostPointerCapture={() => { drag.current = null; setBox(undefined); }}
      onPointerUp={e => {
        if (!box) return;
        const rect = e.currentTarget.getBoundingClientRect();
        const k = rect.width / 700;
        const x = rect.left + box[0] * k, y = rect.top + box[1] * k;
        const matches = new Set<string>();
        for (const node of e.currentTarget.querySelectorAll<SVGGElement>("g[data-feature]")) {
          if (!node.childElementCount || !node.querySelector("circle,path[d]:not([d=''])")) continue;
          const r = node.getBoundingClientRect();
          if (r.right >= Math.min(x,e.clientX) && r.left <= Math.max(x,e.clientX) &&
              r.bottom >= Math.min(y,e.clientY) && r.top <= Math.max(y,e.clientY))
            matches.add(node.dataset.feature!);
        }
        setHits(matches);
        setBox(undefined);
      }}
      onPointerMove={e => {
        if (box) {
          const rect = e.currentTarget.getBoundingClientRect();
          const k = 700 / rect.width;
          setBox([box[0],box[1],(e.clientX-rect.left)*k,(e.clientY-rect.top)*k]);
          return;
        }
        if (!drag.current) return;
        const units = 700 / e.currentTarget.getBoundingClientRect().width;
        const dx = (e.clientX - drag.current[0]) * units, dy = (e.clientY - drag.current[1]) * units;
        if (!moved.current && Math.hypot(dx, dy) < 3) return;
        moved.current = true;
        drag.current = [e.clientX, e.clientY];
        setView(v => ({ ...v, x: v.x + dx, y: v.y + dy }));
      }}>
      <defs><pattern id="map-grid" width="25" height="25" patternUnits="userSpaceOnUse">
        <path d="M0 25V0H25" fill="none" stroke="#dfe7f0" /></pattern></defs>
      <rect width="700" height="270" fill="url(#map-grid)" />
      <g transform={`translate(${350 + view.x} ${135 + view.y}) scale(${view.zoom}) translate(-350 -135)`}>
        {scene.map((features, i) => {
          const label = layers[i]!.label;
          if (hidden.includes(label)) return null;
          return features.map((s, index) => {
            const active = hits.has(label + index) || (selected?.label === label && selected.index === index);
            const color = active ? "#be185d" : colorOf(label);
            return <g data-feature={label + index} key={label + index} stroke={color} fill={color} cursor="pointer"
              strokeWidth={(active ? 3 : 1.8) / view.zoom}
              onClick={() => { if (!moved.current) onSelect(label, index); }}>
              <title>{label} · 要素 {index + 1}</title>
              <path d={s.rings} fillRule="evenodd" fillOpacity={active ? 0.35 : 0.12} />
              <path d={s.lines} fill="none" />
              {s.points.map(([x, y], j) => <circle key={j} cx={x} cy={y} r={(active ? 7 : 4.5) / view.zoom} stroke="white" />)}
            </g>;
          });
        })}
      </g>
      {box && <rect x={Math.min(box[0],box[2])} y={Math.min(box[1],box[3])}
        width={Math.abs(box[2]-box[0])} height={Math.abs(box[3]-box[1])}
        stroke="#1463cc" fill="#1463cc22" pointerEvents="none" />}
    </svg>
    <small>本地坐标预览 · Shift 拖动按可见样本外包框选择 · 拖动平移 · 点击要素查看属性</small>
  </div>;
}
