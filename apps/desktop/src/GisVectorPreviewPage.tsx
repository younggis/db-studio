import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Checkbox, Select, Spin, Tag, Tooltip, message } from "antd";
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  FolderOpen,
  Layers3,
  Minus,
  Plus,
  Scan,
  Trash2,
  X,
} from "lucide-react";
import type { Map as MapLibreMap, MapMouseEvent } from "maplibre-gl";
import type { GisAttributePreview, GisDatasetInfo } from "@db-studio/gis";
import {
  BASEMAPS_CHANGED_EVENT,
  detectMapCrsKind,
  loadActiveBasemapId,
  loadBasemaps,
  saveActiveBasemapId,
  type BasemapLayerConfig,
} from "./basemap-store";
import { MapLibreCanvas } from "./map/MapLibreCanvas";
import {
  buildGeoJsonFeatureCollection,
  computeGeoJsonBounds,
  isMapLibreCrsSupported,
  mergeBounds,
  type LngLatBoundsTuple,
} from "./map/maplibre-helpers";
import "./gis-vector-preview.css";

const LAYER_COLORS = [
  "#2563eb",
  "#16a34a",
  "#ea580c",
  "#9333ea",
  "#0891b2",
  "#dc2626",
  "#ca8a04",
  "#db2777",
  "#4f46e5",
  "#0d9488",
];

// MapLibre WebGL renders tens/hundreds of thousands of features smoothly on GPU.
const WEBGL_PREVIEW_LIMIT = 200_000;
const HIGHLIGHT_SOURCE_ID = "__vp_highlight_src__";
const HIGHLIGHT_FILL_ID = "__vp_highlight_fill__";
const HIGHLIGHT_LINE_ID = "__vp_highlight_line__";
const HIGHLIGHT_PT_ID = "__vp_highlight_pt__";

interface PreviewLayerItem {
  id: string;
  filePath: string;
  fileName: string;
  layerName: string;
  geometryType?: string;
  crs?: string;
  featureCount: number;
  loadedCount: number;
  truncated: boolean;
  visible: boolean;
  color: string;
  fields: string[];
  geojson: GeoJSON.FeatureCollection;
  bounds: LngLatBoundsTuple | null;
  crsSupported: boolean;
}

interface IdentifyHit {
  layerId: string;
  layerName: string;
  color: string;
  featureIndex: number;
  properties: Record<string, unknown>;
  fields: string[];
  geometry: GeoJSON.Geometry | null;
}

function baseName(p: string): string {
  const clean = p.replace(/[\\/]+$/, "");
  return clean.split(/[\\/]/).pop() || clean;
}

function fmtCoord(v: number): string {
  return Number(v.toPrecision(6)).toString();
}

function formatAttrVal(v: unknown): string {
  if (v === null || v === undefined) return "NULL";
  if (typeof v === "object") {
    try {
      return JSON.stringify(v);
    } catch {
      return String(v);
    }
  }
  return String(v);
}

function srcId(layerId: string): string {
  return `vp-src-${layerId}`;
}
function fillLayerId(layerId: string): string {
  return `vp-fill-${layerId}`;
}
function lineLayerId(layerId: string): string {
  return `vp-line-${layerId}`;
}
function ptLayerId(layerId: string): string {
  return `vp-pt-${layerId}`;
}

export default function GisVectorPreviewPage() {
  const [layers, setLayers] = useState<PreviewLayerItem[]>([]);
  const [loadingCount, setLoadingCount] = useState(0);
  const [dragOver, setDragOver] = useState(false);
  const [basemaps, setBasemaps] = useState<BasemapLayerConfig[]>(() =>
    loadBasemaps().filter((b) => b.enabled),
  );
  const [activeBasemapId, setActiveBasemapId] = useState<string>(() => loadActiveBasemapId());
  const [hits, setHits] = useState<IdentifyHit[]>([]);
  const [activeHitLayerId, setActiveHitLayerId] = useState<string | null>(null);
  const [activeHitIndex, setActiveHitIndex] = useState(0);
  const [mapReady, setMapReady] = useState(false);

  const mapRef = useRef<MapLibreMap | null>(null);
  const layersRef = useRef<PreviewLayerItem[]>([]);
  const cursorLabelRef = useRef<HTMLSpanElement | null>(null);
  const colorSeqRef = useRef(0);
  const syncedIdsRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    layersRef.current = layers;
  }, [layers]);

  useEffect(() => {
    const sync = () => setBasemaps(loadBasemaps().filter((b) => b.enabled));
    sync();
    window.addEventListener(BASEMAPS_CHANGED_EVENT, sync);
    return () => window.removeEventListener(BASEMAPS_CHANGED_EVENT, sync);
  }, []);

  const activeBasemap = useMemo(
    () => basemaps.find((b) => b.id === activeBasemapId) ?? null,
    [basemaps, activeBasemapId],
  );

  const visibleLayers = useMemo(() => layers.filter((l) => l.visible), [layers]);
  const fullBounds = useMemo(
    () => mergeBounds(visibleLayers.map((l) => l.bounds)),
    [visibleLayers],
  );
  const totalRenderedFeatures = useMemo(
    () => visibleLayers.reduce((sum, l) => sum + l.loadedCount, 0),
    [visibleLayers],
  );
  const hasUnsupportedCrs = useMemo(
    () => visibleLayers.some((l) => !l.crsSupported),
    [visibleLayers],
  );

  const ensureHighlightLayers = useCallback((map: MapLibreMap) => {
    if (!map.getSource(HIGHLIGHT_SOURCE_ID)) {
      map.addSource(HIGHLIGHT_SOURCE_ID, {
        type: "geojson",
        data: { type: "FeatureCollection", features: [] },
      });
    }
    if (!map.getLayer(HIGHLIGHT_FILL_ID)) {
      map.addLayer({
        id: HIGHLIGHT_FILL_ID,
        type: "fill",
        source: HIGHLIGHT_SOURCE_ID,
        filter: ["match", ["geometry-type"], ["Polygon", "MultiPolygon"], true, false],
        paint: { "fill-color": "#fbbf24", "fill-opacity": 0.42 },
      });
    }
    if (!map.getLayer(HIGHLIGHT_LINE_ID)) {
      map.addLayer({
        id: HIGHLIGHT_LINE_ID,
        type: "line",
        source: HIGHLIGHT_SOURCE_ID,
        paint: { "line-color": "#f59e0b", "line-width": 3 },
      });
    }
    if (!map.getLayer(HIGHLIGHT_PT_ID)) {
      map.addLayer({
        id: HIGHLIGHT_PT_ID,
        type: "circle",
        source: HIGHLIGHT_SOURCE_ID,
        filter: ["match", ["geometry-type"], ["Point", "MultiPoint"], true, false],
        paint: {
          "circle-radius": 6.5,
          "circle-color": "#fbbf24",
          "circle-stroke-color": "#78350f",
          "circle-stroke-width": 2,
        },
      });
    }
  }, []);

  const syncLayersToMap = useCallback(
    (map: MapLibreMap, nextLayers: PreviewLayerItem[]) => {
      const nextIds = new Set(nextLayers.map((l) => l.id));

      // Remove stale layers/sources
      for (const oldId of Array.from(syncedIdsRef.current)) {
        if (!nextIds.has(oldId)) {
          for (const lid of [ptLayerId(oldId), lineLayerId(oldId), fillLayerId(oldId)]) {
            if (map.getLayer(lid)) map.removeLayer(lid);
          }
          if (map.getSource(srcId(oldId))) map.removeSource(srcId(oldId));
          syncedIdsRef.current.delete(oldId);
        }
      }

      const beforeId = map.getLayer(HIGHLIGHT_FILL_ID) ? HIGHLIGHT_FILL_ID : undefined;

      // Add new layers & update visibility
      for (const layer of nextLayers) {
        const sid = srcId(layer.id);
        if (!syncedIdsRef.current.has(layer.id)) {
          map.addSource(sid, { type: "geojson", data: layer.geojson });
          map.addLayer(
            {
              id: fillLayerId(layer.id),
              type: "fill",
              source: sid,
              filter: ["match", ["geometry-type"], ["Polygon", "MultiPolygon"], true, false],
              paint: { "fill-color": layer.color, "fill-opacity": 0.25 },
            },
            beforeId,
          );
          map.addLayer(
            {
              id: lineLayerId(layer.id),
              type: "line",
              source: sid,
              paint: { "line-color": layer.color, "line-width": 1.6 },
            },
            beforeId,
          );
          map.addLayer(
            {
              id: ptLayerId(layer.id),
              type: "circle",
              source: sid,
              filter: ["match", ["geometry-type"], ["Point", "MultiPoint"], true, false],
              paint: {
                "circle-radius": 4,
                "circle-color": layer.color,
                "circle-stroke-color": "#ffffff",
                "circle-stroke-width": 0.9,
              },
            },
            beforeId,
          );
          syncedIdsRef.current.add(layer.id);
        }
        const vis = layer.visible ? "visible" : "none";
        for (const lid of [fillLayerId(layer.id), lineLayerId(layer.id), ptLayerId(layer.id)]) {
          if (map.getLayer(lid)) map.setLayoutProperty(lid, "visibility", vis);
        }
      }
    },
    [],
  );

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    ensureHighlightLayers(map);
    syncLayersToMap(map, layers);
  }, [layers, mapReady, ensureHighlightLayers, syncLayersToMap]);

  const hitsByLayer = useMemo(() => {
    const map = new Map<string, { layerName: string; color: string; items: IdentifyHit[] }>();
    for (const h of hits) {
      const existing = map.get(h.layerId);
      if (existing) existing.items.push(h);
      else map.set(h.layerId, { layerName: h.layerName, color: h.color, items: [h] });
    }
    return map;
  }, [hits]);

  const activeLayerHits = useMemo(() => {
    if (!activeHitLayerId) return hits;
    return hitsByLayer.get(activeHitLayerId)?.items ?? hits;
  }, [activeHitLayerId, hitsByLayer, hits]);

  const activeHit = activeLayerHits[activeHitIndex] ?? hits[0] ?? null;
  const globalHitPos = activeHit ? hits.indexOf(activeHit) : -1;

  // Update amber WebGL highlight geometry when active hit changes
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(HIGHLIGHT_SOURCE_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    if (!activeHit?.geometry) {
      src.setData({ type: "FeatureCollection", features: [] });
      return;
    }
    src.setData({
      type: "FeatureCollection",
      features: [{ type: "Feature", geometry: activeHit.geometry, properties: {} }],
    });
  }, [activeHit, mapReady]);

  const handleMapReady = useCallback(
    (map: MapLibreMap) => {
      mapRef.current = map;
      ensureHighlightLayers(map);
      setMapReady(true);

      map.on("mousemove", (e: MapMouseEvent) => {
        if (cursorLabelRef.current) {
          cursorLabelRef.current.textContent = `Lon ${fmtCoord(e.lngLat.lng)} · Lat ${fmtCoord(e.lngLat.lat)}`;
        }
      });

      map.on("click", (e: MapMouseEvent) => {
        const currentLayers = layersRef.current.filter((l) => l.visible);
        if (currentLayers.length === 0) return;
        const queryLayerIds: string[] = [];
        for (const l of currentLayers) {
          for (const lid of [ptLayerId(l.id), lineLayerId(l.id), fillLayerId(l.id)]) {
            if (map.getLayer(lid)) queryLayerIds.push(lid);
          }
        }
        if (queryLayerIds.length === 0) return;
        const bbox: [[number, number], [number, number]] = [
          [e.point.x - 6, e.point.y - 6],
          [e.point.x + 6, e.point.y + 6],
        ];
        const rendered = map.queryRenderedFeatures(bbox, { layers: queryLayerIds });
        const seen = new Set<string>();
        const found: IdentifyHit[] = [];
        for (const f of rendered) {
          const matchedLayer = currentLayers.find(
            (l) =>
              f.layer.id === fillLayerId(l.id) ||
              f.layer.id === lineLayerId(l.id) ||
              f.layer.id === ptLayerId(l.id),
          );
          if (!matchedLayer) continue;
          const rawProps = (f.properties ?? {}) as Record<string, unknown>;
          const fIdx = typeof rawProps.__wb_idx === "number" ? rawProps.__wb_idx : -1;
          const dedupKey = `${matchedLayer.id}::${fIdx}`;
          if (seen.has(dedupKey)) continue;
          seen.add(dedupKey);
          const { __wb_idx: _omit, ...cleanProps } = rawProps;
          found.push({
            layerId: matchedLayer.id,
            layerName: matchedLayer.layerName,
            color: matchedLayer.color,
            featureIndex: fIdx >= 0 ? fIdx : found.length,
            properties: cleanProps,
            fields:
              matchedLayer.fields.length > 0 ? matchedLayer.fields : Object.keys(cleanProps),
            geometry: f.geometry ?? null,
          });
        }
        setHits(found);
        setActiveHitIndex(0);
        setActiveHitLayerId(found[0]?.layerId ?? null);
      });
    },
    [ensureHighlightLayers],
  );

  const loadPaths = useCallback(async (paths: string[]) => {
    const uniquePaths = Array.from(new Set(paths.map((p) => p.trim()).filter(Boolean)));
    if (uniquePaths.length === 0) return;

    setLoadingCount((c) => c + uniquePaths.length);
    const added: PreviewLayerItem[] = [];
    for (const filePath of uniquePaths) {
      try {
        const dataset: GisDatasetInfo = await window.dbStudio.gis.inspect(filePath);
        const layerList = dataset.layers && dataset.layers.length > 0 ? dataset.layers : [];
        if (layerList.length === 0) {
          message.warning(`${baseName(filePath)} 未检测到可读图层。`);
          continue;
        }
        for (const lyr of layerList) {
          const preview: GisAttributePreview = await window.dbStudio.gis.preview(filePath, {
            sourceLayer: lyr.name,
            limit: WEBGL_PREVIEW_LIMIT,
          });
          const rawFeatures = preview.features.map((feat, idx) => {
            const props =
              (feat as { attributes?: Record<string, unknown>; properties?: Record<string, unknown> })
                ?.attributes ??
              (feat as { properties?: Record<string, unknown> })?.properties ??
              {};
            return { id: idx, geometry: feat.geometry, properties: props };
          });
          const crsText = lyr.crs ?? "";
          const crsKind = detectMapCrsKind({ crsText });
          const effectiveKind = isMapLibreCrsSupported(crsKind) ? crsKind : "4326";
          const geojson = buildGeoJsonFeatureCollection(rawFeatures, effectiveKind);
          const bounds = computeGeoJsonBounds(geojson.features);
          const color = LAYER_COLORS[colorSeqRef.current % LAYER_COLORS.length]!;
          colorSeqRef.current += 1;
          const totalCount = lyr.featureCount ?? preview.featureCount ?? geojson.features.length;
          added.push({
            id: `${Date.now()}-${colorSeqRef.current}-${Math.random().toString(36).slice(2, 6)}`,
            filePath,
            fileName: baseName(filePath),
            layerName: lyr.name,
            geometryType: lyr.geometryType ?? undefined,
            crs: lyr.crs ?? undefined,
            featureCount: totalCount,
            loadedCount: geojson.features.length,
            truncated: geojson.features.length < totalCount,
            visible: true,
            color,
            fields: preview.fields?.map((f) => f.name) ?? [],
            geojson,
            bounds,
            crsSupported: isMapLibreCrsSupported(crsKind),
          });
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        message.error(`加载 ${baseName(filePath)} 失败：${msg}`);
      } finally {
        setLoadingCount((c) => Math.max(0, c - 1));
      }
    }

    if (added.length > 0) {
      setLayers((prev) => {
        const existingKeys = new Set(prev.map((p) => `${p.filePath}::${p.layerName}`));
        const fresh = added.filter((a) => !existingKeys.has(`${a.filePath}::${a.layerName}`));
        const next = [...prev, ...fresh];
        const nextBounds = mergeBounds(next.filter((l) => l.visible).map((l) => l.bounds));
        if (nextBounds && mapRef.current) {
          mapRef.current.fitBounds(nextBounds, { padding: 48, duration: 250 });
        }
        return next;
      });
      message.success(`已加载 ${added.length} 个图层（WebGL GPU 渲染）`);
    }
  }, []);

  async function pickFiles() {
    const picked = await window.dbStudio.files.openGisFiles();
    if (picked && picked.length > 0) await loadPaths(picked);
  }

  async function pickDirectory() {
    const dir = await window.dbStudio.files.openVectorDirectory();
    if (dir) await loadPaths([dir]);
  }

  function stepGlobalHit(delta: number) {
    if (hits.length === 0) return;
    const nextGlobal = (globalHitPos + delta + hits.length) % hits.length;
    const nextHit = hits[nextGlobal]!;
    setActiveHitLayerId(nextHit.layerId);
    const group = hitsByLayer.get(nextHit.layerId)?.items ?? [];
    setActiveHitIndex(Math.max(0, group.indexOf(nextHit)));
  }

  const handleDrop = (e: React.DragEvent) => {
    e.preventDefault();
    setDragOver(false);
    const dropped = Array.from(e.dataTransfer.files)
      .map((f) => window.dbStudio.files.pathForFile(f))
      .filter(Boolean);
    if (dropped.length > 0) void loadPaths(dropped);
  };

  return (
    <div className="vp-root">
      {/* Left: QGIS-style Layer Panel */}
      <aside
        className={`vp-sidebar ${dragOver ? "is-dragover" : ""}`}
        onDragOver={(e) => {
          e.preventDefault();
          setDragOver(true);
        }}
        onDragLeave={() => setDragOver(false)}
        onDrop={handleDrop}
      >
        <div className="vp-sidebar-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <Layers3 size={14} />
            图层列表 ({layers.length})
          </span>
          {loadingCount > 0 && <Spin size="small" />}
        </div>

        <div className="vp-sidebar-actions">
          <Button size="small" type="primary" icon={<Plus size={13} />} onClick={() => void pickFiles()}>
            添加文件
          </Button>
          <Button size="small" icon={<FolderOpen size={13} />} onClick={() => void pickDirectory()}>
            添加目录
          </Button>
          <Button
            size="small"
            disabled={layers.length === 0}
            onClick={() => {
              const allVisible = layers.every((l) => l.visible);
              setLayers((prev) => prev.map((l) => ({ ...l, visible: !allVisible })));
            }}
          >
            {layers.length > 0 && layers.every((l) => l.visible) ? "全不选" : "全选"}
          </Button>
          <Button
            size="small"
            danger
            disabled={layers.length === 0}
            onClick={() => {
              setLayers([]);
              setHits([]);
              setActiveHitLayerId(null);
            }}
          >
            清空
          </Button>
        </div>

        <div className="vp-layer-list">
          {layers.length === 0 ? (
            <div className="vp-layer-empty">
              点击上方「添加文件」可一次选择多个矢量文件（SHP / GeoJSON / GPKG / KML / TAB / FGB 等），
              或直接拖放矢量文件到此处（MapLibre WebGL GPU 渲染）。
            </div>
          ) : (
            layers.map((layer) => (
              <div
                key={layer.id}
                className={`vp-layer-item ${layer.visible ? "" : "is-hidden"}`}
              >
                <Checkbox
                  checked={layer.visible}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setLayers((prev) =>
                      prev.map((l) => (l.id === layer.id ? { ...l, visible: checked } : l)),
                    );
                  }}
                  style={{ marginTop: 1 }}
                />
                <span className="vp-layer-swatch" style={{ background: layer.color }} />
                <div className="vp-layer-body">
                  <div className="vp-layer-name" title={layer.layerName}>
                    {layer.layerName}
                  </div>
                  <div className="vp-layer-file" title={layer.filePath}>
                    {layer.fileName}
                  </div>
                  <div className="vp-layer-meta">
                    {layer.geometryType && <Tag color="blue">{layer.geometryType}</Tag>}
                    <Tag>{layer.featureCount} 要素</Tag>
                    {layer.crs && <Tag>{layer.crs}</Tag>}
                    {layer.truncated && (
                      <Tooltip title={`单层上限 ${WEBGL_PREVIEW_LIMIT}，已加载前 ${layer.loadedCount} 要素`}>
                        <Tag color="orange">已截断</Tag>
                      </Tooltip>
                    )}
                    {!layer.crsSupported && (
                      <Tooltip title="非 EPSG:4326/3857 坐标系，底图叠合可能偏移">
                        <Tag color="gold">平面CRS</Tag>
                      </Tooltip>
                    )}
                  </div>
                </div>
                <div className="vp-layer-btns">
                  <Tooltip title="缩放到图层">
                    <Button
                      size="small"
                      type="text"
                      icon={<Scan size={13} />}
                      disabled={!layer.bounds}
                      onClick={() => {
                        if (layer.bounds && mapRef.current) {
                          mapRef.current.fitBounds(layer.bounds, { padding: 48, duration: 250 });
                        }
                      }}
                    />
                  </Tooltip>
                  <Tooltip title="移除图层">
                    <Button
                      size="small"
                      type="text"
                      danger
                      icon={<Trash2 size={13} />}
                      onClick={() => {
                        setLayers((prev) => prev.filter((l) => l.id !== layer.id));
                        setHits((prev) => prev.filter((h) => h.layerId !== layer.id));
                      }}
                    />
                  </Tooltip>
                </div>
              </div>
            ))
          )}
        </div>

        <div className="vp-sidebar-foot">
          <span>可见图层：{visibleLayers.length} / {layers.length}</span>
          <span>要素：{totalRenderedFeatures}（WebGL）</span>
        </div>
      </aside>

      {/* Center: MapLibre WebGL GPU Map Canvas */}
      <section className="vp-map-stage">
        <div className="vp-map-toolbar">
          <span style={{ fontSize: 11.5, color: "var(--wb-text-muted, #64748b)" }}>
            {loadingCount > 0
              ? `正在加载 ${loadingCount} 个数据源…`
              : layers.length > 0
                ? `已加载 ${layers.length} 层 · 共 ${totalRenderedFeatures} 要素`
                : "就绪"}
          </span>
          <span style={{ fontSize: 11, color: "var(--wb-text-muted, #64748b)" }}>
            左键拖拽漫游 · 滚轮缩放 · 点击查询属性
          </span>
          <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 4 }}>
            <Select
              size="small"
              style={{ width: 132 }}
              value={activeBasemapId || "__none__"}
              onChange={(v) => {
                const next = v === "__none__" ? "" : v;
                setActiveBasemapId(next);
                saveActiveBasemapId(next);
              }}
              options={[
                { value: "__none__", label: "无底图" },
                ...basemaps.map((b) => ({ value: b.id, label: b.name })),
              ]}
            />
            <Button
              size="small"
              icon={<Plus size={13} />}
              onClick={() => mapRef.current?.zoomIn({ duration: 200 })}
            />
            <Button
              size="small"
              icon={<Minus size={13} />}
              onClick={() => mapRef.current?.zoomOut({ duration: 200 })}
            />
            <Button
              size="small"
              icon={<Scan size={13} />}
              disabled={!fullBounds}
              onClick={() => {
                if (fullBounds && mapRef.current) {
                  mapRef.current.fitBounds(fullBounds, { padding: 48, duration: 250 });
                }
              }}
            >
              全图
            </Button>
          </div>
        </div>

        <div
          className={`vp-map-canvas-wrap ${dragOver ? "is-dragover" : ""}`}
          onDragOver={(e) => {
            e.preventDefault();
            setDragOver(true);
          }}
          onDragLeave={() => setDragOver(false)}
          onDrop={handleDrop}
        >
          <MapLibreCanvas
            basemap={activeBasemap}
            onMapReady={handleMapReady}
            style={{ width: "100%", height: "100%" }}
          >
            {layers.length === 0 && (
              <div className="vp-map-placeholder">
                <Layers3 size={36} strokeWidth={1.5} />
                <span>请在左侧添加并勾选矢量图层开始 WebGL 预览</span>
              </div>
            )}

            {activeBasemap && hasUnsupportedCrs && (
              <div className="vp-crs-warn">
                部分图层非 EPSG:4326/3857 坐标系，与 Web 墨卡托底图叠合可能存在偏移。
              </div>
            )}

            <div className="vp-map-status">
              <span ref={cursorLabelRef}>WebGL GPU 就绪</span>
              <span>可见 {visibleLayers.length} 层</span>
              <span>共 {totalRenderedFeatures} 要素</span>
            </div>
          </MapLibreCanvas>
        </div>
      </section>

      {/* Right: Identify Attributes Popup with Multi-Layer Paging */}
      {activeHit && (
        <aside className="vp-identify-panel" aria-label="要素属性弹窗">
          <div className="vp-identify-head">
            <div className="vp-identify-title">
              <span
                className="vp-layer-swatch"
                style={{ background: activeHit.color, marginTop: 0 }}
              />
              <span>要素属性</span>
              <Tag color="blue" style={{ marginInlineEnd: 0 }}>
                {hits.length} 条命中
              </Tag>
            </div>
            <Button
              size="small"
              type="text"
              icon={<X size={14} />}
              onClick={() => {
                setHits([]);
                setActiveHitLayerId(null);
              }}
            />
          </div>

          {hitsByLayer.size > 1 && (
            <div className="vp-identify-layers">
              {Array.from(hitsByLayer.entries()).map(([lid, group]) => (
                <button
                  key={lid}
                  type="button"
                  className={`vp-identify-layer-pill ${activeHit.layerId === lid ? "is-active" : ""}`}
                  onClick={() => {
                    setActiveHitLayerId(lid);
                    setActiveHitIndex(0);
                  }}
                >
                  <span
                    className="vp-layer-swatch"
                    style={{ background: group.color, marginTop: 0, width: 8, height: 8 }}
                  />
                  <span>{group.layerName}</span>
                  <span>({group.items.length})</span>
                </button>
              ))}
            </div>
          )}

          <div className="vp-identify-pager">
            <span style={{ fontWeight: 600 }}>
              {activeHit.layerName} · #{activeHit.featureIndex + 1}
            </span>
            <div style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
              <Button
                size="small"
                disabled={hits.length <= 1}
                icon={<ChevronLeft size={13} />}
                onClick={() => stepGlobalHit(-1)}
              />
              <span>
                {globalHitPos + 1} / {hits.length}
              </span>
              <Button
                size="small"
                disabled={hits.length <= 1}
                icon={<ChevronRight size={13} />}
                onClick={() => stepGlobalHit(1)}
              />
            </div>
          </div>

          <div className="vp-identify-body">
            <table className="vp-attr-table">
              <tbody>
                {activeHit.fields.length === 0 ? (
                  <tr>
                    <td colSpan={2} style={{ padding: 14, color: "#64748b", textAlign: "center" }}>
                      当前要素无属性字段
                    </td>
                  </tr>
                ) : (
                  activeHit.fields.map((field) => {
                    const text = formatAttrVal(activeHit.properties[field]);
                    return (
                      <tr key={field}>
                        <td className="vp-attr-key">{field}</td>
                        <td className="vp-attr-val">
                          <div style={{ display: "flex", justifyContent: "space-between", gap: 6 }}>
                            <span style={{ flex: 1, minWidth: 0 }}>{text}</span>
                            <Tooltip title="复制值">
                              <Button
                                size="small"
                                type="text"
                                icon={<Copy size={11} />}
                                style={{ height: 18, width: 18, minWidth: 18, padding: 0 }}
                                onClick={() => {
                                  void navigator.clipboard?.writeText(text);
                                  message.success("已复制");
                                }}
                              />
                            </Tooltip>
                          </div>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </aside>
      )}
    </div>
  );
}
