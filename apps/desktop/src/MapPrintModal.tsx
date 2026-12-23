import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Button,
  Checkbox,
  Collapse,
  Input,
  InputNumber,
  Modal,
  Progress,
  Select,
  Slider,
  Space,
  Switch,
  Tabs,
  Tag,
  Tooltip,
  message,
} from "antd";
import {
  ArrowDown,
  ArrowUp,
  Eye,
  EyeOff,
  FileJson,
  FolderOpen,
  Image as ImageIcon,
  Layers,
  MapPin,
  Play,
  Plus,
  Printer,
  RefreshCw,
  Save,
  Sparkles,
  Square,
  Trash2,
} from "lucide-react";
import {
  loadActiveBasemapId,
  loadBasemaps,
  lonLatToMercator,
  mercatorToLonLat,
  type BasemapLayerConfig,
} from "./basemap-store";
import type {
  CornerPosition,
  ExtentCrs,
  ExtentMode,
  GeoTiffCompression,
  GraduatedMethod,
  LayerFieldSummary,
  LineCapStyle,
  LineJoinStyle,
  MapPrintLaunchContext,
  NorthArrowPosition,
  OutputFormat,
  PointShape,
  PreviewSampleFeature,
  PrintEstimateResult,
  PrintJobProgressEvent,
  PrintJobSpec,
  PrintLayerSpec,
  PrintSymbolSpec,
  ScaleBarPosition,
  StyleKind,
} from "./map-print-types";
import {
  basemapConfigToPrintSpec,
  computeBboxFromCenterScale,
  computeCenterScaleFromBbox,
  computeUnionBounds,
  createDefaultLayerSpec,
  createDefaultPrintJobSpec,
  createDefaultSymbol,
  detectPaperPresetId,
  DPI_PRESETS,
  extractSamplesFromGeometry,
  extractViewfinderSamplesFromGeoJson,
  findMissingAssetsFromEstimate,
  formatBytes,
  formatDurationMs,
  LINE_DASH_PRESETS,
  mmToPx,
  normalizeExtentToWgs84,
  normalizeOutputPathExtension,
  PAPER_PRESETS,
  parseLoadedTemplateJson,
  pxToDpi,
  pxToMm,
  reverseLayersForSpec,
  reverseLayersForUi,
  SCALE_PRESETS,
} from "./map-print-utils";
import "./map-print.css";

interface MapPrintModalProps {
  open: boolean;
  onClose: () => void;
  launchContext?: MapPrintLaunchContext | null;
}

const VIEWFINDER_W = 520;
const VIEWFINDER_H = 360;
const VIEWFINDER_PAD = 28;

export default function MapPrintModal({ open, onClose, launchContext }: MapPrintModalProps) {
  const [basemapConfigs, setBasemapConfigs] = useState<BasemapLayerConfig[]>([]);
  const [selectedBasemapId, setSelectedBasemapId] = useState<string>("");
  const [spec, setSpec] = useState<PrintJobSpec>(() => createDefaultPrintJobSpec(null));
  const [selectedLayerId, setSelectedLayerId] = useState<string>("");
  const [lockPhysicalSize, setLockPhysicalSize] = useState(false);

  const [layerSamples, setLayerSamples] = useState<Record<string, PreviewSampleFeature[]>>({});
  const [layerBounds, setLayerBounds] = useState<Record<string, [number, number, number, number]>>({});
  const [layerFieldsMap, setLayerFieldsMap] = useState<Record<string, LayerFieldSummary[]>>({});
  const [inspectingLayerId, setInspectingLayerId] = useState<string | null>(null);
  const [classifyingLayerId, setClassifyingLayerId] = useState<string | null>(null);
  const [classCount, setClassCount] = useState<number>(5);

  const [estimate, setEstimate] = useState<PrintEstimateResult | null>(null);
  const [estimating, setEstimating] = useState(false);
  const [estimateError, setEstimateError] = useState<string | null>(null);
  const [warningsAck, setWarningsAck] = useState(false);

  const [activeJobId, setActiveJobId] = useState<string | null>(null);
  const [jobEvent, setJobEvent] = useState<PrintJobProgressEvent | null>(null);
  const [startingJob, setStartingJob] = useState(false);
  const [launchWarnings, setLaunchWarnings] = useState<string[]>([]);
  const [headerDraftKey, setHeaderDraftKey] = useState("");
  const [headerDraftVal, setHeaderDraftVal] = useState("");

  const sessionTempPathsRef = useRef<Set<string>>(new Set());
  const estimateSeqRef = useRef(0);

  // Initialize from launchContext + localStorage basemaps whenever modal opens
  useEffect(() => {
    if (!open) return;
    const savedBasemaps = loadBasemaps().filter((b) => b.enabled);
    const activeId = loadActiveBasemapId();
    const initialBasemap = savedBasemaps.find((b) => b.id === activeId) ?? savedBasemaps[0] ?? null;
    setBasemapConfigs(savedBasemaps);
    setSelectedBasemapId(initialBasemap?.id ?? "");

    const next = createDefaultPrintJobSpec(initialBasemap);
    const nextSamples: Record<string, PreviewSampleFeature[]> = {};
    const nextBounds: Record<string, [number, number, number, number]> = {};
    const tempSet = new Set<string>();

    if (launchContext) {
      if (launchContext.title) next.title = launchContext.title;
      if (launchContext.extent) {
        next.extent = { ...next.extent, ...launchContext.extent };
      }
      if (launchContext.basemap) {
        next.basemap = { ...next.basemap, ...launchContext.basemap };
      }
      if (launchContext.layers && launchContext.layers.length > 0) {
        next.layers = launchContext.layers.map((entry) => {
          const l = entry.layer;
          if (entry.isSessionTemp && (l.source.kind === "geojsonFile" || l.source.kind === "localFile")) {
            tempSet.add(l.source.path);
          }
          if (entry.sampleFeatures && entry.sampleFeatures.length > 0) {
            nextSamples[l.id] = entry.sampleFeatures.slice(0, 200);
          } else if (l.source.kind === "inlineGeojson") {
            const extracted = extractViewfinderSamplesFromGeoJson(l.source.featureCollection);
            if (extracted.samples.length > 0) nextSamples[l.id] = extracted.samples;
            if (extracted.bounds) nextBounds[l.id] = extracted.bounds;
          }
          if (entry.bounds) {
            nextBounds[l.id] = entry.bounds;
          }
          return l;
        });
      }
      setLaunchWarnings(launchContext.warnings ?? []);
    } else {
      setLaunchWarnings([]);
    }

    const previousTemps = Array.from(sessionTempPathsRef.current).filter((p) => !tempSet.has(p));
    if (previousTemps.length > 0 && window.dbStudio?.mapPrint?.cleanupTemp) {
      void window.dbStudio.mapPrint.cleanupTemp(previousTemps).catch(() => undefined);
    }
    sessionTempPathsRef.current = tempSet;
    setSpec(next);
    const initialSelectedLayer = next.layers.at(-1) ?? null;
    setSelectedLayerId(initialSelectedLayer?.id ?? "");
    setLayerSamples(nextSamples);
    setLayerBounds(nextBounds);
    setLayerFieldsMap({});
    setWarningsAck(false);
    setJobEvent(null);
    setActiveJobId(null);

    if (initialSelectedLayer && window.dbStudio?.mapPrint?.inspectFields) {
      void window.dbStudio.mapPrint.inspectFields(initialSelectedLayer.source)
        .then((fields) => {
          setLayerFieldsMap((curr) => ({ ...curr, [initialSelectedLayer.id]: fields }));
        })
        .catch(() => undefined);
    }
  }, [open, launchContext]);

  // Subscribe to progress events from Tauri backend
  useEffect(() => {
    if (!open || !window.dbStudio?.mapPrint?.onProgress) return;
    return window.dbStudio.mapPrint.onProgress((ev) => {
      setJobEvent((prev) => {
        if (activeJobId && ev.jobId !== activeJobId) return prev;
        return ev;
      });
      if (ev.status === "completed" || ev.status === "failed" || ev.status === "cancelled") {
        setActiveJobId((curr) => (curr === ev.jobId ? null : curr));
        if (ev.status === "completed") {
          message.success(`高清地图导出完成：${ev.outputPath ?? ""}`);
        } else if (ev.status === "cancelled") {
          message.info("出图任务已取消，临时文件已清理。");
        } else if (ev.status === "failed") {
          message.error(ev.error || ev.message || "出图任务执行失败。");
        }
      }
    });
  }, [open, activeJobId]);

  // Debounced (300ms) resource & validation estimate via backend
  useEffect(() => {
    if (!open || !window.dbStudio?.mapPrint?.estimate) return;
    const seq = ++estimateSeqRef.current;
    setEstimating(true);
    setEstimateError(null);
    const timer = window.setTimeout(() => {
      void window.dbStudio.mapPrint.estimate(spec)
        .then((res) => {
          if (seq !== estimateSeqRef.current) return;
          setEstimate(res);
          setEstimating(false);
        })
        .catch((err) => {
          if (seq !== estimateSeqRef.current) return;
          setEstimateError(err instanceof Error ? err.message : String(err));
          setEstimating(false);
        });
    }, 300);
    return () => window.clearTimeout(timer);
  }, [open, spec]);

  // Reset warning acknowledgement whenever spec changes
  useEffect(() => {
    setWarningsAck(false);
  }, [spec]);

  const isRunning = Boolean(
    activeJobId
    || (jobEvent && ["queued", "validating", "fetchingTiles", "loadingLayers", "rendering", "finalizing"].includes(jobEvent.status)),
  );

  const handleModalClose = useCallback(() => {
    if (isRunning) {
      message.warning("后台出图正在执行，请先点击「取消出图」或等待任务完成。");
      return;
    }
    const temps = Array.from(sessionTempPathsRef.current);
    sessionTempPathsRef.current.clear();
    if (temps.length > 0 && window.dbStudio?.mapPrint?.cleanupTemp) {
      void window.dbStudio.mapPrint.cleanupTemp(temps).catch(() => undefined);
    }
    onClose();
  }, [isRunning, onClose]);

  const uiLayers = useMemo(() => reverseLayersForUi(spec.layers), [spec.layers]);
  const selectedLayer = useMemo(
    () => spec.layers.find((l) => l.id === selectedLayerId) ?? spec.layers.at(-1) ?? null,
    [spec.layers, selectedLayerId],
  );
  const { missingSourceLayerIds, missingIconLayerIds } = useMemo(
    () => findMissingAssetsFromEstimate(spec, estimate),
    [spec, estimate],
  );

  const widthPx = mmToPx(spec.page.widthMm, spec.page.dpi);
  const heightPx = mmToPx(spec.page.heightMm, spec.page.dpi);
  const paperPresetId = detectPaperPresetId(spec.page.widthMm, spec.page.heightMm);

  const updateLayerById = useCallback((id: string, updater: (layer: PrintLayerSpec) => PrintLayerSpec) => {
    setSpec((curr) => ({
      ...curr,
      layers: curr.layers.map((l) => (l.id === id ? updater(l) : l)),
    }));
  }, []);

  const moveUiLayer = useCallback((uiIndex: number, delta: -1 | 1) => {
    setSpec((curr) => {
      const ui = reverseLayersForUi(curr.layers);
      const targetIndex = uiIndex + delta;
      if (targetIndex < 0 || targetIndex >= ui.length) return curr;
      const copy = [...ui];
      const [moved] = copy.splice(uiIndex, 1);
      copy.splice(targetIndex, 0, moved!);
      return { ...curr, layers: reverseLayersForSpec(copy) };
    });
  }, []);

  const removeLayerById = useCallback((id: string) => {
    setSpec((curr) => {
      const target = curr.layers.find((l) => l.id === id);
      if (
        target
        && (target.source.kind === "geojsonFile" || target.source.kind === "localFile")
        && sessionTempPathsRef.current.has(target.source.path)
      ) {
        const tempPath = target.source.path;
        sessionTempPathsRef.current.delete(tempPath);
        void window.dbStudio?.mapPrint?.cleanupTemp([tempPath]).catch(() => undefined);
      }
      const nextLayers = curr.layers.filter((l) => l.id !== id);
      if (selectedLayerId === id) {
        setSelectedLayerId(nextLayers.at(-1)?.id ?? "");
      }
      return { ...curr, layers: nextLayers };
    });
  }, [selectedLayerId]);

  const resolveLayerBounds = useCallback(async (layer: PrintLayerSpec): Promise<[number, number, number, number] | null> => {
    const cached = layerBounds[layer.id];
    if (cached) return cached;
    if (layer.source.kind === "inlineGeojson") {
      const extracted = extractViewfinderSamplesFromGeoJson(layer.source.featureCollection);
      if (extracted.samples.length > 0) {
        setLayerSamples((curr) => ({ ...curr, [layer.id]: extracted.samples }));
      }
      if (extracted.bounds) {
        const wgs = normalizeExtentToWgs84(
          { minX: extracted.bounds[0], minY: extracted.bounds[1], maxX: extracted.bounds[2], maxY: extracted.bounds[3] },
          layer.source.sourceCrs,
        );
        if (wgs) {
          setLayerBounds((curr) => ({ ...curr, [layer.id]: wgs }));
          return wgs;
        }
      }
      return null;
    }
    try {
      const ds = await window.dbStudio.gis.inspect(layer.source.path);
      const targetLayerName = layer.source.kind === "localFile" ? layer.source.layerName : undefined;
      const matched = (targetLayerName ? ds.layers.find((l) => l.name === targetLayerName) : undefined) ?? ds.layers[0];
      const crsText = layer.source.sourceCrs ?? matched?.crs;
      const wgs = normalizeExtentToWgs84(matched?.extent, crsText);
      if (wgs) {
        setLayerBounds((curr) => ({ ...curr, [layer.id]: wgs }));
        return wgs;
      }
    } catch {
      return null;
    }
    return null;
  }, [layerBounds]);

  const detectGeomKind = (raw?: string | null): "point" | "line" | "polygon" | null => {
    const s = (raw ?? "").trim().toLowerCase();
    if (!s || s === "unknown" || s === "none" || s === "mixed") return null;
    if (s.includes("poly") || s.includes("surface")) return "polygon";
    if (s.includes("line") || s.includes("curve") || s.includes("string")) return "line";
    if (s.includes("point")) return "point";
    return null;
  };

  const handleAddLocalLayer = useCallback(async () => {
    try {
      const path = await window.dbStudio.files.openVector();
      if (!path) return;
      const fileName = path.split(/[\\/]/).pop() || "矢量图层";
      const fileStem = fileName.replace(/\.[^.]+$/, "");
      const wasEmpty = spec.layers.length === 0;
      let inspectedLayers: Array<{ name?: string; crs?: string | null; geometryType?: string | null; extent?: any }> = [];
      try {
        const ds = await window.dbStudio.gis.inspect(path);
        if (Array.isArray(ds?.layers) && ds.layers.length > 0) {
          inspectedLayers = ds.layers;
        }
      } catch { /* fallback to basic file source */ }

      const targets = inspectedLayers.length > 0
        ? inspectedLayers
        : [{ name: undefined, crs: null, geometryType: null, extent: undefined }];
      const multi = targets.length > 1;
      const newLayers: PrintLayerSpec[] = [];
      let firstWgsBounds: [number, number, number, number] | null = null;
      const nextBoundsMap: Record<string, [number, number, number, number]> = {};

      for (const linfo of targets) {
        const layerName = linfo.name || null;
        const sourceCrs = linfo.crs || null;
        const geomKind = detectGeomKind(linfo.geometryType) ?? "point";
        const wgsBounds = normalizeExtentToWgs84(linfo.extent, linfo.crs);
        const layer = createDefaultLayerSpec(
          {
            kind: "localFile",
            path,
            layerName,
            sourceCrs,
            encoding: null,
            openOptions: [],
          },
          multi && layerName ? `${fileStem} · ${layerName}` : (layerName || fileStem),
          geomKind,
        );
        newLayers.push(layer);
        if (wgsBounds) {
          nextBoundsMap[layer.id] = wgsBounds;
          if (!firstWgsBounds) firstWgsBounds = wgsBounds;
        }
      }

      setSpec((curr) => {
        const updatedLayers = [...curr.layers, ...newLayers];
        const nextExtent = wasEmpty && firstWgsBounds
          ? {
            ...curr.extent,
            mode: "bbox" as const,
            crs: "EPSG:4326" as const,
            minX: firstWgsBounds[0],
            minY: firstWgsBounds[1],
            maxX: firstWgsBounds[2],
            maxY: firstWgsBounds[3],
          }
          : curr.extent;
        return { ...curr, extent: nextExtent, layers: updatedLayers };
      });
      setSelectedLayerId(newLayers[newLayers.length - 1].id);
      if (Object.keys(nextBoundsMap).length > 0) {
        setLayerBounds((curr) => ({ ...curr, ...nextBoundsMap }));
      }

      for (const layer of newLayers) {
        const sourceCrs = layer.source.kind === "localFile" ? layer.source.sourceCrs : null;
        const targetLayerName = layer.source.kind === "localFile" ? layer.source.layerName ?? undefined : undefined;
        // Auto-inspect attribute fields & geometry kind via mapPrint backend
        void window.dbStudio.mapPrint.inspectFields(layer.source)
          .then((fields) => {
            setLayerFieldsMap((curr) => ({ ...curr, [layer.id]: fields }));
            const detectedKind = fields
              .map((f) => detectGeomKind(f.geometryKind))
              .find((k): k is "point" | "line" | "polygon" => k !== null);
            if (detectedKind) {
              setSpec((curr) => ({
                ...curr,
                layers: curr.layers.map((item) => {
                  if (item.id !== layer.id || item.style.defaultSymbol.type === detectedKind) return item;
                  return {
                    ...item,
                    style: { ...item.style, defaultSymbol: createDefaultSymbol(detectedKind) },
                  };
                }),
              }));
            }
          })
          .catch(() => undefined);

        // Lightweight viewfinder sample preview (<= 200 items, non-blocking)
        void window.dbStudio.gis.preview(path, {
          sourceLayer: targetLayerName,
          limit: 200,
        }).then((preview) => {
          if (!preview?.features?.length) return;
          const samples: PreviewSampleFeature[] = [];
          const budget = { remaining: 200 };
          const boundsAcc = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity };
          for (const feat of preview.features) {
            if (budget.remaining <= 0) break;
            if (feat?.geometry) extractSamplesFromGeometry(feat.geometry, samples, budget, boundsAcc);
          }
          if (samples.length > 0) {
            if (!sourceCrs || !/3857/.test(sourceCrs)) {
              setLayerSamples((curr) => ({ ...curr, [layer.id]: samples }));
            }
            const firstKind = samples[0]?.kind;
            if (firstKind === "line" || firstKind === "polygon") {
              setSpec((curr) => ({
                ...curr,
                layers: curr.layers.map((item) => {
                  if (item.id !== layer.id || item.style.defaultSymbol.type !== "point") return item;
                  return {
                    ...item,
                    style: { ...item.style, defaultSymbol: createDefaultSymbol(firstKind) },
                  };
                }),
              }));
            }
          }
          if (!nextBoundsMap[layer.id] && Number.isFinite(boundsAcc.minX)) {
            const wgs = normalizeExtentToWgs84(boundsAcc, sourceCrs);
            if (wgs) setLayerBounds((curr) => ({ ...curr, [layer.id]: wgs }));
          }
        }).catch(() => undefined);
      }
    } catch (err) {
      message.error(err instanceof Error ? err.message : "添加本地矢量图层失败。");
    }
  }, [spec.layers.length]);

  const handleRelocateLayerFile = useCallback(async (layer: PrintLayerSpec) => {
    try {
      const path = await window.dbStudio.files.openVector();
      if (!path) return;
      const updatedSource: PrintLayerSpec["source"] = layer.source.kind === "localFile"
        ? { ...layer.source, path }
        : { kind: "geojsonFile", path, sourceCrs: layer.source.sourceCrs ?? null };
      updateLayerById(layer.id, (prev) => ({
        ...prev,
        source: updatedSource,
      }));
      setLayerBounds((curr) => {
        const copy = { ...curr };
        delete copy[layer.id];
        return copy;
      });
      void window.dbStudio.mapPrint.inspectFields(updatedSource)
        .then((fields) => setLayerFieldsMap((curr) => ({ ...curr, [layer.id]: fields })))
        .catch(() => undefined);
      message.success("已更新图层文件路径。");
    } catch (err) {
      message.error(err instanceof Error ? err.message : "重定位文件失败。");
    }
  }, [updateLayerById]);

  const handleRelocateLayerIcon = useCallback(async (layer: PrintLayerSpec) => {
    if (layer.style.defaultSymbol.type !== "point") return;
    try {
      const picked = await window.dbStudio.mapPrint.pickIcon();
      if (!picked) return;
      updateLayerById(layer.id, (prev) => {
        if (prev.style.defaultSymbol.type !== "point") return prev;
        return {
          ...prev,
          style: {
            ...prev.style,
            defaultSymbol: { ...prev.style.defaultSymbol, iconPath: picked },
          },
        };
      });
      message.success("已更新自定义图标路径。");
    } catch (err) {
      message.error(err instanceof Error ? err.message : "重定位图标失败。");
    }
  }, [updateLayerById]);

  const handleInspectFields = useCallback(async (layer: PrintLayerSpec) => {
    setInspectingLayerId(layer.id);
    try {
      const fields = await window.dbStudio.mapPrint.inspectFields(layer.source);
      setLayerFieldsMap((curr) => ({ ...curr, [layer.id]: fields }));
      if (fields.length === 0) {
        message.info("未检测到可用属性字段。");
      }
    } catch (err) {
      message.error(err instanceof Error ? err.message : "读取图层字段失败。");
    } finally {
      setInspectingLayerId(null);
    }
  }, []);

  const handleClassifyLayer = useCallback(async (layer: PrintLayerSpec) => {
    if (layer.style.kind === "single") return;
    const field = layer.style.field?.trim();
    if (!field) {
      message.warning("请先选择分类/分级字段。");
      return;
    }
    setClassifyingLayerId(layer.id);
    try {
      const rules = await window.dbStudio.mapPrint.classifyLayer(
        layer.source,
        field,
        layer.style.kind,
        layer.style.classificationMethod ?? "quantile",
        classCount,
        layer.style.defaultSymbol,
      );
      if (rules.length === 0) {
        message.warning("未能生成分类/分级规则：请检查字段是否存在有效值或确认数据源可读。");
        return;
      }
      updateLayerById(layer.id, (prev) => ({
        ...prev,
        style: { ...prev.style, rules },
      }));
      message.success(`已自动生成 ${rules.length} 条样式规则。`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "生成分类/分级规则失败。");
    } finally {
      setClassifyingLayerId(null);
    }
  }, [classCount, updateLayerById]);

  const handleZoomToLayers = useCallback(async (targetLayerId?: string) => {
    const targets = targetLayerId
      ? spec.layers.filter((l) => l.id === targetLayerId)
      : spec.layers.filter((l) => l.visible);
    if (targets.length === 0) {
      message.info("当前没有可用于缩放的可见图层。");
      return;
    }
    const resolved = await Promise.all(targets.map((l) => resolveLayerBounds(l)));
    const union = computeUnionBounds(resolved, 0.05);
    if (!union) {
      message.info("未能从图层解析到 WGS84/3857 地理范围，请检查坐标系或手动输入范围。");
      return;
    }
    setSpec((curr) => ({
      ...curr,
      extent: {
        ...curr.extent,
        mode: "bbox",
        crs: "EPSG:4326",
        minX: union[0],
        minY: union[1],
        maxX: union[2],
        maxY: union[3],
      },
    }));
  }, [resolveLayerBounds, spec.layers]);

  const handleSaveTemplate = useCallback(async () => {
    try {
      const json = JSON.stringify(spec, null, 2);
      const saved = await window.dbStudio.mapPrint.saveTemplate(
        json,
        spec.title.trim() ? `${spec.title.trim()}.mapprint.json` : "template.mapprint.json",
      );
      if (saved) message.success(`已保存配图模板：${saved}`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "保存模板失败。");
    }
  }, [spec]);

  const handleLoadTemplate = useCallback(async () => {
    try {
      const raw = await window.dbStudio.mapPrint.loadTemplate();
      if (!raw) return;
      const { spec: loaded, warnings } = parseLoadedTemplateJson(raw);
      const temps = Array.from(sessionTempPathsRef.current);
      sessionTempPathsRef.current.clear();
      if (temps.length > 0 && window.dbStudio?.mapPrint?.cleanupTemp) {
        void window.dbStudio.mapPrint.cleanupTemp(temps).catch(() => undefined);
      }
      setSpec(loaded);
      setSelectedLayerId(loaded.layers.at(-1)?.id ?? "");
      setLayerSamples({});
      setLayerBounds({});
      setLayerFieldsMap({});
      if (warnings.length > 0) message.warning(warnings.join("；"));
      else message.success("已加载配图模板。");
    } catch (err) {
      message.error(err instanceof Error ? err.message : "加载配图模板失败。");
    }
  }, []);

  const handlePickOutputPath = useCallback(async () => {
    try {
      const defaultName = `${(spec.title.trim() || "map-export").replace(/[<>:"/\\|?*]/g, "_")}${normalizeOutputPathExtension("x", spec.output.format).slice(1)}`;
      const picked = await window.dbStudio.mapPrint.pickOutputPath(spec.output.format, defaultName);
      if (picked) {
        const normalized = normalizeOutputPathExtension(picked, spec.output.format);
        setSpec((curr) => ({ ...curr, output: { ...curr.output, path: normalized } }));
      }
    } catch (err) {
      message.error(err instanceof Error ? err.message : "选择输出路径失败。");
    }
  }, [spec.output.format, spec.title]);

  const handleStartJob = useCallback(async () => {
    setStartingJob(true);
    try {
      setJobEvent(null);
      const res = await window.dbStudio.mapPrint.start(spec);
      setActiveJobId(res.jobId);
      message.info("已启动后台出图任务。");
    } catch (err) {
      message.error(err instanceof Error ? err.message : "启动后台出图失败。");
    } finally {
      setStartingJob(false);
    }
  }, [spec]);

  const handleCancelJob = useCallback(async () => {
    if (!activeJobId) return;
    try {
      await window.dbStudio.mapPrint.cancel(activeJobId);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "取消任务失败。");
    }
  }, [activeJobId]);

  const blockingErrors = useMemo(
    () => (estimate?.issues ?? []).filter((i) => i.severity === "error"),
    [estimate],
  );
  const riskWarnings = useMemo(
    () => (estimate?.issues ?? []).filter((i) => i.severity === "warning"),
    [estimate],
  );

  // Lightweight fixed-size SVG viewfinder geometry projection (strictly 520x360, never scaled to output pixels)
  const viewfinder = useMemo(() => {
    let userBbox: [number, number, number, number] = [116.2, 39.8, 116.5, 40.0];
    if (spec.extent.mode === "centerScale") {
      userBbox = computeBboxFromCenterScale(
        spec.extent.centerLon ?? 116.35,
        spec.extent.centerLat ?? 39.9,
        spec.extent.scaleDenominator ?? 50_000,
        spec.page.widthMm,
        spec.page.heightMm,
      );
    } else if (
      spec.extent.crs === "EPSG:3857"
      && Number.isFinite(spec.extent.minX)
      && Number.isFinite(spec.extent.minY)
      && Number.isFinite(spec.extent.maxX)
      && Number.isFinite(spec.extent.maxY)
    ) {
      const sw = mercatorToLonLat(spec.extent.minX!, spec.extent.minY!);
      const ne = mercatorToLonLat(spec.extent.maxX!, spec.extent.maxY!);
      userBbox = [sw.lon, sw.lat, ne.lon, ne.lat];
    } else if (
      Number.isFinite(spec.extent.minX)
      && Number.isFinite(spec.extent.minY)
      && Number.isFinite(spec.extent.maxX)
      && Number.isFinite(spec.extent.maxY)
    ) {
      userBbox = [spec.extent.minX!, spec.extent.minY!, spec.extent.maxX!, spec.extent.maxY!];
    }

    const fitted = estimate?.fittedBbox4326;
    const hasValidFitted = Boolean(
      fitted
      && fitted.every(Number.isFinite)
      && fitted[2] > fitted[0]
      && fitted[3] > fitted[1],
    );
    const fittedBbox: [number, number, number, number] = hasValidFitted ? fitted! : userBbox;

    const minLon = Math.min(userBbox[0], fittedBbox[0]);
    const minLat = Math.min(userBbox[1], fittedBbox[1]);
    const maxLon = Math.max(userBbox[2], fittedBbox[2]);
    const maxLat = Math.max(userBbox[3], fittedBbox[3]);

    const sw = lonLatToMercator(minLon, minLat);
    const ne = lonLatToMercator(maxLon, maxLat);
    const spanX = Math.max(ne.x - sw.x, 1);
    const spanY = Math.max(ne.y - sw.y, 1);
    const innerW = VIEWFINDER_W - VIEWFINDER_PAD * 2;
    const innerH = VIEWFINDER_H - VIEWFINDER_PAD * 2;
    const scale = Math.min(innerW / spanX, innerH / spanY) * 0.88;
    const cx = (sw.x + ne.x) / 2;
    const cy = (sw.y + ne.y) / 2;

    const project4326 = (lon: number, lat: number): [number, number] => {
      const m = lonLatToMercator(lon, lat);
      return [
        VIEWFINDER_W / 2 + (m.x - cx) * scale,
        VIEWFINDER_H / 2 - (m.y - cy) * scale,
      ];
    };

    const rectOf = (b: [number, number, number, number]) => {
      const p1 = project4326(b[0], b[3]);
      const p2 = project4326(b[2], b[1]);
      return {
        x: Math.min(p1[0], p2[0]),
        y: Math.min(p1[1], p2[1]),
        w: Math.max(2, Math.abs(p2[0] - p1[0])),
        h: Math.max(2, Math.abs(p2[1] - p1[1])),
      };
    };

    // Collect up to 200 total sample geometries from visible layers
    const renderedSamples: Array<{ key: string; kind: PreviewSampleFeature["kind"]; d: string; cx?: number; cy?: number; color: string }> = [];
    for (const layer of spec.layers) {
      if (!layer.visible) continue;
      const samples = layerSamples[layer.id];
      if (!samples || samples.length === 0) continue;
      const symColor = layer.style.defaultSymbol.type === "polygon"
        ? layer.style.defaultSymbol.strokeColor
        : layer.style.defaultSymbol.color;
      for (let i = 0; i < samples.length && renderedSamples.length < 200; i += 1) {
        const s = samples[i]!;
        if (s.kind === "point" && s.points[0]) {
          const [px, py] = project4326(s.points[0][0], s.points[0][1]);
          renderedSamples.push({ key: `${layer.id}-${i}`, kind: "point", d: "", cx: px, cy: py, color: s.color ?? symColor });
        } else if (s.points.length >= 2) {
          const d = s.points
            .map(([lx, ly], idx) => {
              const [px, py] = project4326(lx, ly);
              return `${idx === 0 ? "M" : "L"}${px.toFixed(1)} ${py.toFixed(1)}`;
            })
            .join(" ") + (s.kind === "polygon" ? " Z" : "");
          renderedSamples.push({ key: `${layer.id}-${i}`, kind: s.kind, d, color: s.color ?? symColor });
        }
      }
    }

    return {
      userRect: rectOf(userBbox),
      fittedRect: rectOf(fittedBbox),
      hasValidFitted,
      userBbox,
      fittedBbox,
      samples: renderedSamples,
    };
  }, [spec.extent, spec.page.widthMm, spec.page.heightMm, spec.layers, estimate?.fittedBbox4326, layerSamples]);

  const progressPercent = jobEvent
    ? Math.max(0, Math.min(100, Math.round(jobEvent.progress <= 1 && jobEvent.status !== "completed" ? jobEvent.progress * 100 : jobEvent.progress)))
    : 0;

  return (
    <Modal
      open={open}
      onCancel={handleModalClose}
      width={1100}
      destroyOnHidden
      maskClosable={!isRunning}
      className="wb-surface map-print-modal"
      footer={null}
      title={
        <div className="map-print-header">
          <span className="map-print-title">
            <Printer size={16} />
            <span>超大幅面高清地图配图与后台出图</span>
            {launchContext?.sourceLabel && <Tag color="blue">{launchContext.sourceLabel}</Tag>}
          </span>
          <Space size={8}>
            <Button size="small" icon={<FileJson size={13} />} disabled={isRunning} onClick={() => void handleLoadTemplate()}>
              加载模板
            </Button>
            <Button size="small" icon={<Save size={13} />} onClick={() => void handleSaveTemplate()}>
              保存模板
            </Button>
          </Space>
        </div>
      }
    >
      {launchWarnings.length > 0 && (
        <Alert
          type="warning"
          showIcon
          closable
          style={{ marginBottom: 10 }}
          message={launchWarnings.join("；")}
        />
      )}

      <div className="map-print-layout">
        {/* Left column: 3 configuration tabs */}
        <div className="map-print-left">
          <Tabs
            size="small"
            defaultActiveKey="extent"
            items={[
              {
                key: "extent",
                label: "1. 范围与纸张",
                children: (
                  <Space direction="vertical" size={12} style={{ width: "100%" }}>
                    <div className="map-print-section-head">
                      <span>出图地理范围（EPSG:4326 / 3857）</span>
                      <Space size={6}>
                        <Button size="small" onClick={() => void handleZoomToLayers()}>缩放至全部图层</Button>
                      </Space>
                    </div>

                    <div className="map-print-grid-2">
                      <div className="map-print-field">
                        <label>范围模式</label>
                        <Select
                          size="small"
                          value={spec.extent.mode}
                          onChange={(mode: ExtentMode) => {
                            setSpec((curr) => {
                              if (mode === "centerScale") {
                                const minX = curr.extent.minX ?? 116.2;
                                const minY = curr.extent.minY ?? 39.8;
                                const maxX = curr.extent.maxX ?? 116.5;
                                const maxY = curr.extent.maxY ?? 40.0;
                                const derived = curr.extent.crs === "EPSG:4326"
                                  ? computeCenterScaleFromBbox(minX, minY, maxX, maxY, curr.page.widthMm)
                                  : { centerLon: curr.extent.centerLon ?? 116.35, centerLat: curr.extent.centerLat ?? 39.9, scaleDenominator: curr.extent.scaleDenominator ?? 50_000 };
                                return {
                                  ...curr,
                                  extent: { ...curr.extent, mode, crs: "EPSG:4326", ...derived },
                                };
                              }
                              const bbox = computeBboxFromCenterScale(
                                curr.extent.centerLon ?? 116.35,
                                curr.extent.centerLat ?? 39.9,
                                curr.extent.scaleDenominator ?? 50_000,
                                curr.page.widthMm,
                                curr.page.heightMm,
                              );
                              return {
                                ...curr,
                                extent: {
                                  ...curr.extent,
                                  mode,
                                  crs: "EPSG:4326",
                                  minX: curr.extent.minX ?? bbox[0],
                                  minY: curr.extent.minY ?? bbox[1],
                                  maxX: curr.extent.maxX ?? bbox[2],
                                  maxY: curr.extent.maxY ?? bbox[3],
                                },
                              };
                            });
                          }}
                          options={[
                            { value: "bbox", label: "外接矩形 (BBox)" },
                            { value: "centerScale", label: "中心点 + 比例尺" },
                          ]}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>坐标参考系</label>
                        <Select
                          size="small"
                          disabled={spec.extent.mode === "centerScale"}
                          value={spec.extent.mode === "centerScale" ? "EPSG:4326" : spec.extent.crs}
                          onChange={(crs: ExtentCrs) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, crs } }))}
                          options={[
                            { value: "EPSG:4326", label: "EPSG:4326 (经纬度)" },
                            { value: "EPSG:3857", label: "EPSG:3857 (Web 墨卡托米)" },
                          ]}
                        />
                      </div>
                    </div>

                    {spec.extent.mode === "bbox" ? (
                      <div className="map-print-grid-2">
                        <div className="map-print-field">
                          <label>西 / MinX</label>
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            step={0.01}
                            value={spec.extent.minX}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, minX: v ?? undefined } }))}
                          />
                        </div>
                        <div className="map-print-field">
                          <label>南 / MinY</label>
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            step={0.01}
                            value={spec.extent.minY}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, minY: v ?? undefined } }))}
                          />
                        </div>
                        <div className="map-print-field">
                          <label>东 / MaxX</label>
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            step={0.01}
                            value={spec.extent.maxX}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, maxX: v ?? undefined } }))}
                          />
                        </div>
                        <div className="map-print-field">
                          <label>北 / MaxY</label>
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            step={0.01}
                            value={spec.extent.maxY}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, maxY: v ?? undefined } }))}
                          />
                        </div>
                      </div>
                    ) : (
                      <div className="map-print-grid-3">
                        <div className="map-print-field">
                          <label>中心经度 (WGS84)</label>
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            step={0.01}
                            value={spec.extent.centerLon}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, centerLon: v ?? undefined } }))}
                          />
                        </div>
                        <div className="map-print-field">
                          <label>中心纬度 (WGS84)</label>
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            step={0.01}
                            value={spec.extent.centerLat}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, centerLat: v ?? undefined } }))}
                          />
                        </div>
                        <div className="map-print-field">
                          <label>比例尺 1 : N</label>
                          <Select
                            size="small"
                            showSearch
                            value={spec.extent.scaleDenominator}
                            onChange={(v) => setSpec((curr) => ({ ...curr, extent: { ...curr.extent, scaleDenominator: Number(v) } }))}
                            options={SCALE_PRESETS.map((s) => ({ value: s, label: `1 : ${s.toLocaleString()}` }))}
                          />
                        </div>
                      </div>
                    )}

                    <div className="map-print-section-head">
                      <span>纸张物理尺寸、DPI 与像素联动</span>
                      <Button
                        size="small"
                        onClick={() => setSpec((curr) => ({
                          ...curr,
                          page: { ...curr.page, widthMm: curr.page.heightMm, heightMm: curr.page.widthMm },
                        }))}
                      >
                        横/纵向互换
                      </Button>
                    </div>

                    <div className="map-print-grid-2">
                      <div className="map-print-field">
                        <label>纸张预设</label>
                        <Select
                          size="small"
                          value={paperPresetId}
                          onChange={(id: string) => {
                            const preset = PAPER_PRESETS.find((p) => p.id === id);
                            if (!preset || preset.id === "custom") return;
                            setSpec((curr) => ({
                              ...curr,
                              page: { ...curr.page, widthMm: preset.widthMm, heightMm: preset.heightMm },
                            }));
                          }}
                          options={PAPER_PRESETS.map((p) => ({ value: p.id, label: p.label }))}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>分辨率 (DPI: 72~1200)</label>
                        <Space.Compact size="small" style={{ width: "100%" }}>
                          <Select
                            size="small"
                            style={{ width: 96 }}
                            value={DPI_PRESETS.includes(spec.page.dpi as (typeof DPI_PRESETS)[number]) ? spec.page.dpi : undefined}
                            placeholder="预设"
                            onChange={(dpi) => setSpec((curr) => ({ ...curr, page: { ...curr.page, dpi: Number(dpi) } }))}
                            options={DPI_PRESETS.map((d) => ({ value: d, label: `${d} DPI` }))}
                          />
                          <InputNumber
                            size="small"
                            style={{ flex: 1 }}
                            min={1}
                            max={2400}
                            value={spec.page.dpi}
                            onChange={(v) => setSpec((curr) => ({ ...curr, page: { ...curr.page, dpi: Math.round(Number(v ?? 254)) } }))}
                          />
                        </Space.Compact>
                      </div>
                    </div>

                    <div className="map-print-grid-3">
                      <div className="map-print-field">
                        <label>宽度 (mm)</label>
                        <InputNumber
                          size="small"
                          style={{ width: "100%" }}
                          min={10}
                          max={5000}
                          value={spec.page.widthMm}
                          onChange={(v) => setSpec((curr) => ({ ...curr, page: { ...curr.page, widthMm: Number(v ?? 1000) } }))}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>高度 (mm)</label>
                        <InputNumber
                          size="small"
                          style={{ width: "100%" }}
                          min={10}
                          max={5000}
                          value={spec.page.heightMm}
                          onChange={(v) => setSpec((curr) => ({ ...curr, page: { ...curr.page, heightMm: Number(v ?? 1000) } }))}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>页边距 (mm)</label>
                        <InputNumber
                          size="small"
                          style={{ width: "100%" }}
                          min={0}
                          max={100}
                          value={spec.page.marginMm}
                          onChange={(v) => setSpec((curr) => ({ ...curr, page: { ...curr.page, marginMm: Number(v ?? 12) } }))}
                        />
                      </div>
                    </div>

                    <div className="map-print-grid-2">
                      <div className="map-print-field">
                        <label>目标宽 (px)</label>
                        <InputNumber
                          size="small"
                          style={{ width: "100%" }}
                          min={50}
                          max={50000}
                          value={widthPx}
                          onChange={(v) => {
                            const nextPx = Number(v ?? 0);
                            if (!Number.isFinite(nextPx) || nextPx <= 0) return;
                            setSpec((curr) => lockPhysicalSize
                              ? { ...curr, page: { ...curr.page, dpi: pxToDpi(nextPx, curr.page.widthMm) } }
                              : { ...curr, page: { ...curr.page, widthMm: pxToMm(nextPx, curr.page.dpi) } });
                          }}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>目标高 (px)</label>
                        <InputNumber
                          size="small"
                          style={{ width: "100%" }}
                          min={50}
                          max={50000}
                          value={heightPx}
                          onChange={(v) => {
                            const nextPx = Number(v ?? 0);
                            if (!Number.isFinite(nextPx) || nextPx <= 0) return;
                            setSpec((curr) => lockPhysicalSize
                              ? { ...curr, page: { ...curr.page, dpi: pxToDpi(nextPx, curr.page.heightMm) } }
                              : { ...curr, page: { ...curr.page, heightMm: pxToMm(nextPx, curr.page.dpi) } });
                          }}
                        />
                      </div>
                    </div>
                    <Checkbox checked={lockPhysicalSize} onChange={(e) => setLockPhysicalSize(e.target.checked)}>
                      锁定物理尺寸（修改像素时反算 DPI，而非调整纸张毫米）
                    </Checkbox>
                  </Space>
                ),
              },
              {
                key: "layers",
                label: `2. 底图与图层 (${spec.layers.length})`,
                children: (
                  <Space direction="vertical" size={12} style={{ width: "100%" }}>
                    {/* Basemap config */}
                    <div className="map-print-section-head">
                      <span>底图选择（复用端内「地图配置」）</span>
                    </div>
                    <Space direction="vertical" size={8} style={{ width: "100%" }}>
                      <div className="map-print-field">
                        <Select
                          size="small"
                          style={{ width: "100%" }}
                          value={!spec.basemap.enabled ? "__none__" : (selectedBasemapId || "__custom__")}
                          placeholder="选择已保存的底图"
                          onChange={(id: string) => {
                            if (id === "__none__") {
                              setSelectedBasemapId("");
                              setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, enabled: false } }));
                              return;
                            }
                            if (id === "__custom__") {
                              setSelectedBasemapId("");
                              setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, enabled: true } }));
                              return;
                            }
                            setSelectedBasemapId(id);
                            const found = basemapConfigs.find((b) => b.id === id);
                            if (found) {
                              setSpec((curr) => ({ ...curr, basemap: basemapConfigToPrintSpec(found) }));
                            }
                          }}
                          options={[
                            { value: "__none__", label: "无底图（仅导出矢量）" },
                            ...basemapConfigs.map((b) => ({ value: b.id, label: b.name })),
                            { value: "__custom__", label: "自定义 XYZ 地址…" },
                          ]}
                        />
                      </div>
                      {spec.basemap.enabled && (
                        <Collapse
                          ghost
                          size="small"
                          defaultActiveKey={selectedBasemapId ? [] : ["basemap-adv"]}
                          items={[{
                            key: "basemap-adv",
                            label: <span style={{ fontSize: 11 }}>高级底图设置（可选：URL / 层级 / Headers / 并发）</span>,
                            children: (
                              <Space direction="vertical" size={8} style={{ width: "100%" }}>
                                <div className="map-print-field">
                                  <label>XYZ URL 模板（须含 {"{z}/{x}/{y}"}）</label>
                                  <Input
                                    size="small"
                                    value={spec.basemap.urlTemplate}
                                    placeholder="https://tile.openstreetmap.org/{z}/{x}/{y}.png"
                                    onChange={(e) => setSpec((curr) => ({
                                      ...curr,
                                      basemap: { ...curr.basemap, urlTemplate: e.target.value },
                                    }))}
                                  />
                                </div>
                                <div className="map-print-grid-3">
                                  <div className="map-print-field">
                                    <label>子域 ({"{s}"})</label>
                                    <Input
                                      size="small"
                                      value={spec.basemap.subdomains.join(",")}
                                      placeholder="a,b,c"
                                      onChange={(e) => setSpec((curr) => ({
                                        ...curr,
                                        basemap: {
                                          ...curr.basemap,
                                          subdomains: e.target.value.split(/[,;\s]+/).map((s) => s.trim()).filter(Boolean),
                                        },
                                      }))}
                                    />
                                  </div>
                                  <div className="map-print-field">
                                    <label>缩放模式</label>
                                    <Select
                                      size="small"
                                      value={spec.basemap.zoomMode}
                                      onChange={(zoomMode) => setSpec((curr) => ({
                                        ...curr,
                                        basemap: {
                                          ...curr.basemap,
                                          zoomMode,
                                          fixedZoom: zoomMode === "fixed" ? (curr.basemap.fixedZoom ?? estimate?.resolvedZoom ?? 15) : null,
                                        },
                                      }))}
                                      options={[
                                        { value: "auto", label: "自动反算 (auto)" },
                                        { value: "fixed", label: "锁定层级 (fixed)" },
                                      ]}
                                    />
                                  </div>
                                  <div className="map-print-field">
                                    <label>{spec.basemap.zoomMode === "fixed" ? "锁定层级 z" : "不透明度"}</label>
                                    {spec.basemap.zoomMode === "fixed" ? (
                                      <InputNumber
                                        size="small"
                                        style={{ width: "100%" }}
                                        min={0}
                                        max={22}
                                        value={spec.basemap.fixedZoom ?? 15}
                                        onChange={(v) => setSpec((curr) => ({
                                          ...curr,
                                          basemap: { ...curr.basemap, fixedZoom: v === null ? null : Math.round(v) },
                                        }))}
                                      />
                                    ) : (
                                      <Slider
                                        min={0}
                                        max={1}
                                        step={0.05}
                                        value={spec.basemap.opacity}
                                        onChange={(opacity) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, opacity } }))}
                                      />
                                    )}
                                  </div>
                                </div>
                                <div className="map-print-grid-3">
                                  <div className="map-print-field">
                                    <label>最小缩放</label>
                                    <InputNumber
                                      size="small"
                                      style={{ width: "100%" }}
                                      min={0}
                                      max={22}
                                      value={spec.basemap.minZoom}
                                      onChange={(v) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, minZoom: Number(v ?? 0) } }))}
                                    />
                                  </div>
                                  <div className="map-print-field">
                                    <label>最大缩放</label>
                                    <InputNumber
                                      size="small"
                                      style={{ width: "100%" }}
                                      min={0}
                                      max={22}
                                      value={spec.basemap.maxZoom}
                                      onChange={(v) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, maxZoom: Number(v ?? 19) } }))}
                                    />
                                  </div>
                                  <div className="map-print-field">
                                    <label>底图不透明度</label>
                                    <InputNumber
                                      size="small"
                                      style={{ width: "100%" }}
                                      min={0}
                                      max={1}
                                      step={0.1}
                                      value={spec.basemap.opacity}
                                      onChange={(v) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, opacity: Number(v ?? 1) } }))}
                                    />
                                  </div>
                                </div>
                                <div className="map-print-grid-3">
                                  <div className="map-print-field">
                                    <label>并发数 (1~16)</label>
                                    <InputNumber
                                      size="small"
                                      style={{ width: "100%" }}
                                      min={1}
                                      max={16}
                                      value={spec.basemap.maxConcurrency}
                                      onChange={(v) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, maxConcurrency: Number(v ?? 6) } }))}
                                    />
                                  </div>
                                  <div className="map-print-field">
                                    <label>超时 (秒)</label>
                                    <InputNumber
                                      size="small"
                                      style={{ width: "100%" }}
                                      min={3}
                                      max={120}
                                      value={spec.basemap.timeoutSec}
                                      onChange={(v) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, timeoutSec: Number(v ?? 15) } }))}
                                    />
                                  </div>
                                  <div className="map-print-field">
                                    <label>重试次数</label>
                                    <InputNumber
                                      size="small"
                                      style={{ width: "100%" }}
                                      min={0}
                                      max={5}
                                      value={spec.basemap.retries}
                                      onChange={(v) => setSpec((curr) => ({ ...curr, basemap: { ...curr.basemap, retries: Number(v ?? 2) } }))}
                                    />
                                  </div>
                                </div>
                                <div className="map-print-field">
                                  <label>自定义 HTTP Headers (如 Referer / Authorization)</label>
                                  {Object.entries(spec.basemap.headers).map(([hk, hv]) => (
                                    <div key={hk} className="map-print-header-row">
                                      <Input size="small" value={hk} readOnly />
                                      <Input
                                        size="small"
                                        value={hv}
                                        onChange={(e) => setSpec((curr) => ({
                                          ...curr,
                                          basemap: {
                                            ...curr.basemap,
                                            headers: { ...curr.basemap.headers, [hk]: e.target.value },
                                          },
                                        }))}
                                      />
                                      <Button
                                        size="small"
                                        type="text"
                                        danger
                                        icon={<Trash2 size={12} />}
                                        onClick={() => setSpec((curr) => {
                                          const nextHeaders = { ...curr.basemap.headers };
                                          delete nextHeaders[hk];
                                          return { ...curr, basemap: { ...curr.basemap, headers: nextHeaders } };
                                        })}
                                      />
                                    </div>
                                  ))}
                                  <div className="map-print-header-row">
                                    <Input size="small" placeholder="Header 名称" value={headerDraftKey} onChange={(e) => setHeaderDraftKey(e.target.value)} />
                                    <Input size="small" placeholder="Header 值" value={headerDraftVal} onChange={(e) => setHeaderDraftVal(e.target.value)} />
                                    <Button
                                      size="small"
                                      icon={<Plus size={12} />}
                                      onClick={() => {
                                        const k = headerDraftKey.trim();
                                        if (!k) return;
                                        setSpec((curr) => ({
                                          ...curr,
                                          basemap: { ...curr.basemap, headers: { ...curr.basemap.headers, [k]: headerDraftVal } },
                                        }));
                                        setHeaderDraftKey("");
                                        setHeaderDraftVal("");
                                      }}
                                    />
                                  </div>
                                </div>
                              </Space>
                            ),
                          }]}
                        />
                      )}
                    </Space>

                    {/* Layers list */}
                    <div className="map-print-section-head">
                      <span><Layers size={13} style={{ verticalAlign: -2, marginRight: 4 }} />矢量图层（上方图层覆盖下方）</span>
                      <Button size="small" type="primary" ghost icon={<Plus size={12} />} onClick={() => void handleAddLocalLayer()}>
                        添加本地矢量
                      </Button>
                    </div>

                    {uiLayers.length === 0 ? (
                      <Alert
                        type="info"
                        showIcon
                        message="尚未添加矢量图层（可仅导出底图，或点击右上角添加本地矢量文件）"
                      />
                    ) : (
                      <Space direction="vertical" size={6} style={{ width: "100%" }}>
                        {uiLayers.map((layer, uiIdx) => {
                          const isSelected = selectedLayer?.id === layer.id;
                          const isSourceMissing = missingSourceLayerIds.has(layer.id);
                          const isIconMissing = missingIconLayerIds.has(layer.id);
                          const isMissing = isSourceMissing || isIconMissing;
                          const srcDesc = layer.source.kind === "localFile"
                            ? `${layer.source.path}${layer.source.layerName ? ` (${layer.source.layerName})` : ""}`
                            : layer.source.kind === "geojsonFile"
                              ? `临时 GeoJSONL: ${layer.source.path}`
                              : "内联 GeoJSON";
                          return (
                            <div
                              key={layer.id}
                              className={`map-print-layer-item${isSelected ? " active" : ""}${isMissing ? " missing" : ""}`}
                              onClick={() => setSelectedLayerId(layer.id)}
                            >
                              <div className="map-print-layer-row">
                                <span className="map-print-layer-name" title={layer.name}>
                                  <Tag
                                    color={layer.style.defaultSymbol.type === "polygon" ? "blue" : layer.style.defaultSymbol.type === "line" ? "green" : "orange"}
                                    style={{ marginRight: 6, fontSize: 10, lineHeight: "16px", padding: "0 4px" }}
                                  >
                                    {layer.style.defaultSymbol.type === "polygon" ? "面" : layer.style.defaultSymbol.type === "line" ? "线" : "点"}
                                  </Tag>
                                  {layer.name}
                                  {isSourceMissing && <Tag color="error" style={{ marginLeft: 6 }}>文件缺失</Tag>}
                                  {isIconMissing && <Tag color="error" style={{ marginLeft: 6 }}>图标缺失</Tag>}
                                </span>
                                <Space size={2} onClick={(e) => e.stopPropagation()}>
                                  {isSourceMissing && (
                                    <Button size="small" danger onClick={() => void handleRelocateLayerFile(layer)}>
                                      重定位
                                    </Button>
                                  )}
                                  {isIconMissing && (
                                    <Button size="small" danger onClick={() => void handleRelocateLayerIcon(layer)}>
                                      重定位图标
                                    </Button>
                                  )}
                                  <Tooltip title={layer.visible ? "隐藏图层" : "显示图层"}>
                                    <Button
                                      size="small"
                                      type="text"
                                      icon={layer.visible ? <Eye size={13} /> : <EyeOff size={13} />}
                                      onClick={() => updateLayerById(layer.id, (l) => ({ ...l, visible: !l.visible }))}
                                    />
                                  </Tooltip>
                                  <Tooltip title="上移（置顶方向）">
                                    <Button
                                      size="small"
                                      type="text"
                                      disabled={uiIdx === 0}
                                      icon={<ArrowUp size={13} />}
                                      onClick={() => moveUiLayer(uiIdx, -1)}
                                    />
                                  </Tooltip>
                                  <Tooltip title="下移（置底方向）">
                                    <Button
                                      size="small"
                                      type="text"
                                      disabled={uiIdx === uiLayers.length - 1}
                                      icon={<ArrowDown size={13} />}
                                      onClick={() => moveUiLayer(uiIdx, 1)}
                                    />
                                  </Tooltip>
                                  <Tooltip title="移除图层">
                                    <Button
                                      size="small"
                                      type="text"
                                      danger
                                      icon={<Trash2 size={13} />}
                                      onClick={() => removeLayerById(layer.id)}
                                    />
                                  </Tooltip>
                                </Space>
                              </div>
                              <div className="map-print-layer-meta" title={srcDesc}>{srcDesc}</div>
                            </div>
                          );
                        })}
                      </Space>
                    )}

                    {/* Selected layer style & label editor */}
                    {selectedLayer && (
                      <div className="map-print-card">
                        <div className="map-print-card-title">
                          <span>当前图层配置：{selectedLayer.name}</span>
                          <Space size={6}>
                            <Button
                              size="small"
                              loading={inspectingLayerId === selectedLayer.id}
                              icon={<RefreshCw size={12} />}
                              onClick={() => void handleInspectFields(selectedLayer)}
                            >
                              读取字段
                            </Button>
                            <Button size="small" onClick={() => void handleZoomToLayers(selectedLayer.id)}>缩放到图层</Button>
                          </Space>
                        </div>

                        <div className="map-print-grid-2">
                          <div className="map-print-field">
                            <label>图例显示名称</label>
                            <Input
                              size="small"
                              value={selectedLayer.name}
                              onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({ ...l, name: e.target.value }))}
                            />
                          </div>
                          <div className="map-print-field">
                            <label>图层不透明度 ({Math.round(selectedLayer.opacity * 100)}%)</label>
                            <Slider
                              min={0}
                              max={1}
                              step={0.05}
                              value={selectedLayer.opacity}
                              onChange={(opacity) => updateLayerById(selectedLayer.id, (l) => ({ ...l, opacity }))}
                            />
                          </div>
                        </div>

                        <div className="map-print-grid-2">
                          <div className="map-print-field">
                            <label>渲染模式</label>
                            <Select
                              size="small"
                              value={selectedLayer.style.kind}
                              onChange={(kind: StyleKind) => updateLayerById(selectedLayer.id, (l) => ({
                                ...l,
                                style: { ...l.style, kind },
                              }))}
                              options={[
                                { value: "single", label: "单一符号" },
                                { value: "categorized", label: "分类渲染" },
                                { value: "graduated", label: "分级渲染" },
                              ]}
                            />
                          </div>
                          <div className="map-print-field">
                            <label>符号几何类型</label>
                            <Select
                              size="small"
                              value={selectedLayer.style.defaultSymbol.type}
                              onChange={(symType: "point" | "line" | "polygon") => updateLayerById(selectedLayer.id, (l) => ({
                                ...l,
                                style: { ...l.style, defaultSymbol: createDefaultSymbol(symType) },
                              }))}
                              options={[
                                { value: "point", label: "点符号 (Point)" },
                                { value: "line", label: "线符号 (Line)" },
                                { value: "polygon", label: "面符号 (Polygon)" },
                              ]}
                            />
                          </div>
                        </div>

                        {selectedLayer.style.kind !== "single" && (
                          <Space direction="vertical" size={6} style={{ width: "100%" }}>
                            <div className="map-print-grid-3">
                              <div className="map-print-field">
                                <label>专题字段</label>
                                {(layerFieldsMap[selectedLayer.id]?.length ?? 0) > 0 ? (
                                  <Select
                                    size="small"
                                    value={selectedLayer.style.field || undefined}
                                    placeholder="选择字段"
                                    onChange={(field) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      style: { ...l.style, field },
                                    }))}
                                    options={(layerFieldsMap[selectedLayer.id] ?? [])
                                      .filter((f) => selectedLayer.style.kind === "categorized" || f.isNumeric)
                                      .map((f) => ({ value: f.name, label: f.isNumeric ? `${f.name} (数值)` : f.name }))}
                                  />
                                ) : (
                                  <Input
                                    size="small"
                                    placeholder="输入或先读取字段"
                                    value={selectedLayer.style.field ?? ""}
                                    onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      style: { ...l.style, field: e.target.value },
                                    }))}
                                  />
                                )}
                              </div>
                              <div className="map-print-field">
                                <label>{selectedLayer.style.kind === "graduated" ? "分级方法" : "分类数上限"}</label>
                                {selectedLayer.style.kind === "graduated" ? (
                                  <Select
                                    size="small"
                                    value={selectedLayer.style.classificationMethod ?? "quantile"}
                                    onChange={(m: GraduatedMethod) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      style: { ...l.style, classificationMethod: m },
                                    }))}
                                    options={[
                                      { value: "quantile", label: "分位数 (Quantile)" },
                                      { value: "equalInterval", label: "等间距 (Equal Interval)" },
                                    ]}
                                  />
                                ) : (
                                  <InputNumber size="small" style={{ width: "100%" }} min={2} max={16} value={classCount} onChange={(v) => setClassCount(Number(v ?? 5))} />
                                )}
                              </div>
                              <div className="map-print-field">
                                <label>{selectedLayer.style.kind === "graduated" ? "分级数量 (3~9)" : "操作"}</label>
                                <Space size={4}>
                                  {selectedLayer.style.kind === "graduated" && (
                                    <InputNumber size="small" style={{ width: 58 }} min={3} max={9} value={classCount} onChange={(v) => setClassCount(Number(v ?? 5))} />
                                  )}
                                  <Button
                                    size="small"
                                    type="primary"
                                    ghost
                                    icon={<Sparkles size={12} />}
                                    loading={classifyingLayerId === selectedLayer.id}
                                    onClick={() => void handleClassifyLayer(selectedLayer)}
                                  >
                                    生成色板
                                  </Button>
                                </Space>
                              </div>
                            </div>

                            {selectedLayer.style.rules.length > 0 && (
                              <div style={{ maxHeight: 120, overflowY: "auto", display: "flex", flexDirection: "column", gap: 4 }}>
                                {selectedLayer.style.rules.map((rule, rIdx) => {
                                  const ruleColor = rule.symbol.type === "polygon" ? rule.symbol.fillColor : rule.symbol.color;
                                  return (
                                    <div key={`${rule.label}-${rIdx}`} className="map-print-rule-row">
                                      <Input
                                        size="small"
                                        value={rule.label}
                                        onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({
                                          ...l,
                                          style: {
                                            ...l.style,
                                            rules: l.style.rules.map((r, idx) => idx === rIdx ? { ...r, label: e.target.value } : r),
                                          },
                                        }))}
                                      />
                                      <Input
                                        size="small"
                                        type="color"
                                        value={ruleColor}
                                        onChange={(e) => {
                                          const c = e.target.value;
                                          updateLayerById(selectedLayer.id, (l) => ({
                                            ...l,
                                            style: {
                                              ...l.style,
                                              rules: l.style.rules.map((r, idx) => {
                                                if (idx !== rIdx) return r;
                                                const sym: PrintSymbolSpec = r.symbol.type === "polygon"
                                                  ? { ...r.symbol, fillColor: c }
                                                  : { ...r.symbol, color: c };
                                                return { ...r, symbol: sym };
                                              }),
                                            },
                                          }));
                                        }}
                                      />
                                      <Button
                                        size="small"
                                        type="text"
                                        danger
                                        onClick={() => updateLayerById(selectedLayer.id, (l) => ({
                                          ...l,
                                          style: { ...l.style, rules: l.style.rules.filter((_, idx) => idx !== rIdx) },
                                        }))}
                                      >
                                        移除
                                      </Button>
                                    </div>
                                  );
                                })}
                              </div>
                            )}
                          </Space>
                        )}

                        {/* Default symbol editor */}
                        <SymbolEditor
                          symbol={selectedLayer.style.defaultSymbol}
                          iconMissing={missingIconLayerIds.has(selectedLayer.id)}
                          onChange={(sym) => updateLayerById(selectedLayer.id, (l) => ({
                            ...l,
                            style: { ...l.style, defaultSymbol: sym },
                          }))}
                          onPickIcon={() => void handleRelocateLayerIcon(selectedLayer)}
                        />

                        {/* Label configuration */}
                        <div className="map-print-section-head" style={{ marginTop: 4 }}>
                          <span>中文标注与防重叠</span>
                          <Switch
                            size="small"
                            checked={selectedLayer.label.enabled}
                            onChange={(enabled) => updateLayerById(selectedLayer.id, (l) => ({
                              ...l,
                              label: { ...l.label, enabled },
                            }))}
                          />
                        </div>
                        {selectedLayer.label.enabled && (
                          <Space direction="vertical" size={6} style={{ width: "100%" }}>
                            <div className="map-print-grid-3">
                              <div className="map-print-field">
                                <label>标注字段</label>
                                {(layerFieldsMap[selectedLayer.id]?.length ?? 0) > 0 ? (
                                  <Select
                                    size="small"
                                    value={selectedLayer.label.field || undefined}
                                    placeholder="选择字段"
                                    onChange={(field) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      label: { ...l.label, field },
                                    }))}
                                    options={(layerFieldsMap[selectedLayer.id] ?? []).map((f) => ({ value: f.name, label: f.name }))}
                                  />
                                ) : (
                                  <Input
                                    size="small"
                                    value={selectedLayer.label.field}
                                    placeholder="字段名 (如 name)"
                                    onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      label: { ...l.label, field: e.target.value },
                                    }))}
                                  />
                                )}
                              </div>
                              <div className="map-print-field">
                                <label>字号 (pt)</label>
                                <InputNumber
                                  size="small"
                                  style={{ width: "100%" }}
                                  min={4}
                                  max={144}
                                  value={selectedLayer.label.fontSizePt}
                                  onChange={(v) => updateLayerById(selectedLayer.id, (l) => ({
                                    ...l,
                                    label: { ...l.label, fontSizePt: Number(v ?? 10) },
                                  }))}
                                />
                              </div>
                              <div className="map-print-field">
                                <label>Halo 宽度 (mm)</label>
                                <InputNumber
                                  size="small"
                                  style={{ width: "100%" }}
                                  min={0}
                                  max={5}
                                  step={0.1}
                                  value={selectedLayer.label.haloWidthMm}
                                  onChange={(v) => updateLayerById(selectedLayer.id, (l) => ({
                                    ...l,
                                    label: { ...l.label, haloWidthMm: Number(v ?? 0.5) },
                                  }))}
                                />
                              </div>
                            </div>
                            <div className="map-print-grid-3">
                              <div className="map-print-field">
                                <label>文字颜色</label>
                                <Input
                                  size="small"
                                  type="color"
                                  value={selectedLayer.label.color}
                                  onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({
                                    ...l,
                                    label: { ...l.label, color: e.target.value },
                                  }))}
                                />
                              </div>
                              <div className="map-print-field">
                                <label>光晕颜色</label>
                                <Input
                                  size="small"
                                  type="color"
                                  value={selectedLayer.label.haloColor}
                                  onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({
                                    ...l,
                                    label: { ...l.label, haloColor: e.target.value },
                                  }))}
                                />
                              </div>
                              <div className="map-print-field">
                                <label>偏移 X / Y (mm)</label>
                                <Space.Compact size="small">
                                  <InputNumber
                                    size="small"
                                    value={selectedLayer.label.offsetXMm}
                                    onChange={(v) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      label: { ...l.label, offsetXMm: Number(v ?? 0) },
                                    }))}
                                  />
                                  <InputNumber
                                    size="small"
                                    value={selectedLayer.label.offsetYMm}
                                    onChange={(v) => updateLayerById(selectedLayer.id, (l) => ({
                                      ...l,
                                      label: { ...l.label, offsetYMm: Number(v ?? 0) },
                                    }))}
                                  />
                                </Space.Compact>
                              </div>
                            </div>
                            <Checkbox
                              checked={selectedLayer.label.allowOverlap}
                              onChange={(e) => updateLayerById(selectedLayer.id, (l) => ({
                                ...l,
                                label: { ...l.label, allowOverlap: e.target.checked },
                              }))}
                            >
                              允许标注重叠（默认关闭以自动避让）
                            </Checkbox>
                          </Space>
                        )}
                      </div>
                    )}
                  </Space>
                ),
              },
              {
                key: "layout",
                label: "3. 整饰与输出",
                children: (
                  <Space direction="vertical" size={12} style={{ width: "100%" }}>
                    <div className="map-print-section-head">
                      <span>制图整饰要素（6 项）</span>
                      <Switch
                        size="small"
                        checked={spec.layout.showTitle}
                        onChange={(showTitle) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, showTitle } }))}
                        checkedChildren="显示标题"
                        unCheckedChildren="隐藏标题"
                      />
                    </div>

                    <div className="map-print-grid-2">
                      <div className="map-print-field">
                        <label>主标题</label>
                        <Input
                          size="small"
                          disabled={!spec.layout.showTitle}
                          placeholder="留空时不预留标题区"
                          value={spec.title}
                          onChange={(e) => setSpec((curr) => ({ ...curr, title: e.target.value }))}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>副标题</label>
                        <Input
                          size="small"
                          disabled={!spec.layout.showTitle}
                          placeholder="可选，如比例尺/制图时间"
                          value={spec.subtitle}
                          onChange={(e) => setSpec((curr) => ({ ...curr, subtitle: e.target.value }))}
                        />
                      </div>
                    </div>

                    <div className="map-print-grid-3">
                      <div className="map-print-field">
                        <label>
                          <span>自动图例</span>
                          <Switch size="small" checked={spec.layout.showLegend} onChange={(showLegend) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, showLegend } }))} />
                        </label>
                        <Select
                          size="small"
                          disabled={!spec.layout.showLegend}
                          value={spec.layout.legendPosition}
                          onChange={(legendPosition: CornerPosition) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, legendPosition } }))}
                          options={[
                            { value: "bottom-right", label: "右下角" },
                            { value: "bottom-left", label: "左下角" },
                            { value: "top-right", label: "右上角" },
                            { value: "top-left", label: "左上角" },
                          ]}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>
                          <span>比例尺</span>
                          <Switch size="small" checked={spec.layout.showScaleBar} onChange={(showScaleBar) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, showScaleBar } }))} />
                        </label>
                        <Select
                          size="small"
                          disabled={!spec.layout.showScaleBar}
                          value={spec.layout.scaleBarPosition}
                          onChange={(scaleBarPosition: ScaleBarPosition) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, scaleBarPosition } }))}
                          options={[
                            { value: "bottom-left", label: "左下角" },
                            { value: "bottom-right", label: "右下角" },
                          ]}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>
                          <span>指北针</span>
                          <Switch size="small" checked={spec.layout.showNorthArrow} onChange={(showNorthArrow) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, showNorthArrow } }))} />
                        </label>
                        <Select
                          size="small"
                          disabled={!spec.layout.showNorthArrow}
                          value={spec.layout.northArrowPosition}
                          onChange={(northArrowPosition: NorthArrowPosition) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, northArrowPosition } }))}
                          options={[
                            { value: "top-right", label: "右上角" },
                            { value: "top-left", label: "左上角" },
                          ]}
                        />
                      </div>
                    </div>

                    <Space size={16}>
                      <Checkbox checked={spec.layout.showBorder} onChange={(e) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, showBorder: e.target.checked } }))}>
                        内外图廓边框
                      </Checkbox>
                      <Checkbox checked={spec.layout.showGraticule} onChange={(e) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, showGraticule: e.target.checked } }))}>
                        经纬网与坐标注记
                      </Checkbox>
                    </Space>

                    <Collapse
                      ghost
                      size="small"
                      items={[{
                        key: "layout-more-style",
                        label: <span style={{ fontSize: 11 }}>更多样式配置（字体大小 / 颜色 / 部件缩放 / 距边框距离）</span>,
                        children: (
                          <Space direction="vertical" size={8} style={{ width: "100%" }}>
                            <div className="map-print-grid-2">
                              <div className="map-print-field">
                                <label>主标题字号 ({spec.layout.titleFontSizePt ?? 18} pt)</label>
                                <Slider min={8} max={48} value={spec.layout.titleFontSizePt ?? 18} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, titleFontSizePt: v } }))} />
                              </div>
                              <div className="map-print-field">
                                <label>主标题颜色</label>
                                <Input size="small" value={spec.layout.titleColor ?? "#111827"} onChange={(e) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, titleColor: e.target.value } }))} />
                              </div>
                            </div>
                            <div className="map-print-grid-2">
                              <div className="map-print-field">
                                <label>副标题字号 ({spec.layout.subtitleFontSizePt ?? 11} pt)</label>
                                <Slider min={6} max={28} value={spec.layout.subtitleFontSizePt ?? 11} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, subtitleFontSizePt: v } }))} />
                              </div>
                              <div className="map-print-field">
                                <label>副标题颜色</label>
                                <Input size="small" value={spec.layout.subtitleColor ?? "#4b5563"} onChange={(e) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, subtitleColor: e.target.value } }))} />
                              </div>
                            </div>
                            <div className="map-print-grid-2">
                              <div className="map-print-field">
                                <label>图例缩放 ({(spec.layout.legendScale ?? 1).toFixed(1)}×)</label>
                                <Slider min={0.5} max={2.5} step={0.1} value={spec.layout.legendScale ?? 1} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, legendScale: v } }))} />
                              </div>
                              <div className="map-print-field">
                                <label>图例距边框 ({(spec.layout.legendOffsetMm ?? 4).toFixed(1)} mm)</label>
                                <Slider min={0} max={40} step={0.5} value={spec.layout.legendOffsetMm ?? 4} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, legendOffsetMm: v } }))} />
                              </div>
                            </div>
                            <div className="map-print-grid-2">
                              <div className="map-print-field">
                                <label>比例尺缩放 ({(spec.layout.scaleBarScale ?? 1).toFixed(1)}×)</label>
                                <Slider min={0.5} max={2.5} step={0.1} value={spec.layout.scaleBarScale ?? 1} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, scaleBarScale: v } }))} />
                              </div>
                              <div className="map-print-field">
                                <label>比例尺距边框 ({(spec.layout.scaleBarOffsetMm ?? 4).toFixed(1)} mm)</label>
                                <Slider min={0} max={40} step={0.5} value={spec.layout.scaleBarOffsetMm ?? 4} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, scaleBarOffsetMm: v } }))} />
                              </div>
                            </div>
                            <div className="map-print-grid-2">
                              <div className="map-print-field">
                                <label>指北针缩放 ({(spec.layout.northArrowScale ?? 1).toFixed(1)}×)</label>
                                <Slider min={0.5} max={2.5} step={0.1} value={spec.layout.northArrowScale ?? 1} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, northArrowScale: v } }))} />
                              </div>
                              <div className="map-print-field">
                                <label>指北针距边框 ({(spec.layout.northArrowOffsetMm ?? 4).toFixed(1)} mm)</label>
                                <Slider min={0} max={40} step={0.5} value={spec.layout.northArrowOffsetMm ?? 4} onChange={(v) => setSpec((curr) => ({ ...curr, layout: { ...curr.layout, northArrowOffsetMm: v } }))} />
                              </div>
                            </div>
                          </Space>
                        ),
                      }]}
                    />

                    <div className="map-print-section-head">
                      <span>输出格式与文件路径</span>
                    </div>

                    <div className="map-print-grid-2">
                      <div className="map-print-field">
                        <label>输出格式</label>
                        <Select
                          size="small"
                          value={spec.output.format}
                          onChange={(format: OutputFormat) => setSpec((curr) => ({
                            ...curr,
                            output: {
                              ...curr.output,
                              format,
                              path: curr.output.path ? normalizeOutputPathExtension(curr.output.path, format) : "",
                            },
                          }))}
                          options={[
                            { value: "png", label: "PNG (无损 / 支持透明)" },
                            { value: "jpeg", label: "JPEG (体积小)" },
                            { value: "geotiff", label: "GeoTIFF (EPSG:3857 空间参考)" },
                            { value: "pdf", label: "PDF (1:1 物理尺寸印刷)" },
                          ]}
                        />
                      </div>
                      <div className="map-print-field">
                        <label>
                          {spec.output.format === "geotiff"
                            ? "GeoTIFF 压缩"
                            : (spec.output.format === "jpeg" || spec.output.format === "pdf")
                              ? "JPEG 质量 (1~100)"
                              : "背景色"}
                        </label>
                        {spec.output.format === "geotiff" ? (
                          <Select
                            size="small"
                            value={spec.output.geotiffCompression}
                            onChange={(geotiffCompression: GeoTiffCompression) => setSpec((curr) => ({
                              ...curr,
                              output: { ...curr.output, geotiffCompression },
                            }))}
                            options={[
                              { value: "lzw", label: "LZW（推荐）" },
                              { value: "deflate", label: "Deflate" },
                              { value: "none", label: "无压缩 (None)" },
                            ]}
                          />
                        ) : (spec.output.format === "jpeg" || spec.output.format === "pdf") ? (
                          <InputNumber
                            size="small"
                            style={{ width: "100%" }}
                            min={1}
                            max={100}
                            value={spec.output.jpegQuality}
                            onChange={(v) => setSpec((curr) => ({ ...curr, output: { ...curr.output, jpegQuality: Number(v ?? 90) } }))}
                          />
                        ) : (
                          <Input
                            size="small"
                            type="color"
                            value={spec.output.backgroundColor}
                            onChange={(e) => setSpec((curr) => ({ ...curr, output: { ...curr.output, backgroundColor: e.target.value } }))}
                          />
                        )}
                      </div>
                    </div>

                    <div className="map-print-field">
                      <label>输出文件路径</label>
                      <Space.Compact size="small" style={{ width: "100%" }}>
                        <Input
                          size="small"
                          placeholder="请选择或输入导出文件路径…"
                          value={spec.output.path}
                          onChange={(e) => setSpec((curr) => ({ ...curr, output: { ...curr.output, path: e.target.value } }))}
                        />
                        <Button size="small" icon={<FolderOpen size={13} />} onClick={() => void handlePickOutputPath()}>
                          选择路径
                        </Button>
                      </Space.Compact>
                    </div>

                    {(spec.output.format === "png" || spec.output.format === "geotiff") && (
                      <Space size={16} align="center">
                        <Checkbox
                          checked={spec.output.transparentBackground}
                          disabled={spec.basemap.enabled}
                          onChange={(e) => setSpec((curr) => ({
                            ...curr,
                            output: { ...curr.output, transparentBackground: e.target.checked },
                          }))}
                        >
                          透明背景（仅未启用底图时生效）
                        </Checkbox>
                        {spec.output.format === "geotiff" && (
                          <Space size={6}>
                            <span style={{ fontSize: 11, color: "var(--wb-text-muted)" }}>底色</span>
                            <Input
                              size="small"
                              type="color"
                              style={{ width: 42 }}
                              value={spec.output.backgroundColor}
                              onChange={(e) => setSpec((curr) => ({ ...curr, output: { ...curr.output, backgroundColor: e.target.value } }))}
                            />
                          </Space>
                        )}
                      </Space>
                    )}
                  </Space>
                ),
              },
            ]}
          />
        </div>

        {/* Right column: Fixed-size lightweight SVG viewfinder + Estimate + Job Controls */}
        <div className="map-print-right">
          {/* Lightweight SVG Viewfinder (NEVER scales with output pixels) */}
          <div className="map-print-card">
            <div className="map-print-card-title">
              <span><MapPin size={13} style={{ verticalAlign: -2, marginRight: 4 }} />轻量取景框（后台流式光栅化）</span>
              <Tag>{widthPx.toLocaleString()} × {heightPx.toLocaleString()} px</Tag>
            </div>
            <svg
              className="map-print-viewfinder"
              viewBox={`0 0 ${VIEWFINDER_W} ${VIEWFINDER_H}`}
              preserveAspectRatio="xMidYMid meet"
              aria-label="地图打印范围轻量取景器"
            >
              {/* Reference grid */}
              {Array.from({ length: 7 }, (_, i) => {
                const x = (VIEWFINDER_W / 8) * (i + 1);
                return <line key={`gx-${i}`} x1={x} y1={0} x2={x} y2={VIEWFINDER_H} stroke="#e2e8f0" strokeWidth={1} />;
              })}
              {Array.from({ length: 5 }, (_, i) => {
                const y = (VIEWFINDER_H / 6) * (i + 1);
                return <line key={`gy-${i}`} x1={0} y1={y} x2={VIEWFINDER_W} y2={y} stroke="#e2e8f0" strokeWidth={1} />;
              })}

              {/* Lightweight sampled geometries (<= 200 items) */}
              {viewfinder.samples.map((s) => (
                s.kind === "point"
                  ? <circle key={s.key} cx={s.cx} cy={s.cy} r={2.5} fill={s.color} fillOpacity={0.85} />
                  : <path key={s.key} d={s.d} fill={s.kind === "polygon" ? s.color : "none"} fillOpacity={0.18} stroke={s.color} strokeWidth={1.2} />
              ))}

              {/* Fitted actual extent (dashed) */}
              {viewfinder.hasValidFitted && (
                <rect
                  x={viewfinder.fittedRect.x}
                  y={viewfinder.fittedRect.y}
                  width={viewfinder.fittedRect.w}
                  height={viewfinder.fittedRect.h}
                  fill="rgba(245, 158, 11, 0.06)"
                  stroke="#d97706"
                  strokeWidth={1.5}
                  strokeDasharray="6 4"
                />
              )}

              {/* User requested bbox (solid) */}
              <rect
                x={viewfinder.userRect.x}
                y={viewfinder.userRect.y}
                width={viewfinder.userRect.w}
                height={viewfinder.userRect.h}
                fill="rgba(22, 119, 255, 0.08)"
                stroke="#1677ff"
                strokeWidth={2}
              />
            </svg>
            <div className="map-print-viewfinder-legend">
              <Space size={12}>
                <span className="map-print-legend-swatch">
                  <i style={{ display: "inline-block", width: 12, height: 2, background: "#1677ff" }} />用户范围
                </span>
                <span className="map-print-legend-swatch">
                  <i style={{ display: "inline-block", width: 12, borderTop: "2px dashed #d97706" }} />实际等比拓展区
                </span>
              </Space>
              <span>样本预览上限 200 要素（严禁大图渲染）</span>
            </div>
          </div>

          {/* Pre-export Resource Estimate */}
          <div className="map-print-card">
            <div className="map-print-card-title">
              <span>出图资源预估与校验</span>
              {estimating && <Tag color="processing">预估中…</Tag>}
            </div>

            {estimateError && (
              <Alert type="error" showIcon message={`预估服务异常：${estimateError}`} />
            )}

            <div className="map-print-metrics">
              <div className="map-print-metric">
                <span>输出像素</span>
                <b>{(estimate?.widthPx ?? widthPx).toLocaleString()} × {(estimate?.heightPx ?? heightPx).toLocaleString()} px</b>
              </div>
              <div className="map-print-metric">
                <span>瓦片层级 / 数量</span>
                <b>
                  {spec.basemap.enabled
                    ? `z=${estimate?.resolvedZoom ?? "—"} · ${(estimate?.tilesTotal ?? 0).toLocaleString()} 张`
                    : "未启用底图"}
                </b>
              </div>
              <div className="map-print-metric">
                <span>峰值内存预估</span>
                <b>{estimate ? `~${estimate.estimatedPeakMemoryMiB} MiB` : "—"}</b>
              </div>
              <div className="map-print-metric">
                <span>预计体积</span>
                <b>
                  {estimate && estimate.estimatedFileSizeMaxBytes > 0
                    ? `${formatBytes(estimate.estimatedFileSizeMinBytes)} ~ ${formatBytes(estimate.estimatedFileSizeMaxBytes)}`
                    : "—"}
                </b>
              </div>
              <div className="map-print-metric" style={{ gridColumn: "1 / -1" }}>
                <span>目标磁盘可用空间</span>
                <b>{estimate?.availableDiskBytes != null ? formatBytes(estimate.availableDiskBytes) : "待选择输出路径后检查"}</b>
              </div>
            </div>

            {(blockingErrors.length > 0 || riskWarnings.length > 0) && (
              <div className="map-print-issues">
                {blockingErrors.map((issue, idx) => (
                  <Alert
                    key={`err-${issue.code}-${idx}`}
                    type="error"
                    showIcon
                    message={issue.message}
                  />
                ))}
                {riskWarnings.map((issue, idx) => (
                  <Alert
                    key={`warn-${issue.code}-${idx}`}
                    type="warning"
                    showIcon
                    message={issue.message}
                  />
                ))}
              </div>
            )}

            {blockingErrors.length === 0 && riskWarnings.length > 0 && (
              <Checkbox checked={warningsAck} onChange={(e) => setWarningsAck(e.target.checked)}>
                我已知晓以上风险告警，确认继续后台出图
              </Checkbox>
            )}
          </div>

          {/* Execution & Progress Card */}
          <div className="map-print-card">
            <div className="map-print-card-title">
              <span>后台任务控制</span>
              {jobEvent?.status === "completed" && <Tag color="success">已完成</Tag>}
              {jobEvent?.status === "cancelled" && <Tag color="warning">已取消</Tag>}
              {jobEvent?.status === "failed" && <Tag color="error">失败</Tag>}
            </div>

            {jobEvent && (
              <Space direction="vertical" size={6} style={{ width: "100%" }}>
                <Progress
                  percent={jobEvent.status === "completed" ? 100 : progressPercent}
                  size="small"
                  status={jobEvent.status === "failed" ? "exception" : jobEvent.status === "completed" ? "success" : "active"}
                />
                <div style={{ fontSize: 12, color: "var(--wb-text, #202b38)" }}>
                  {jobEvent.message}
                </div>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 10, fontSize: 11, color: "var(--wb-text-muted, #64748b)" }}>
                  {jobEvent.tilesTotal > 0 && <span>瓦片: {jobEvent.tilesDone}/{jobEvent.tilesTotal} (失败 {jobEvent.failedTiles})</span>}
                  {jobEvent.bandsTotal > 0 && <span>条带: {jobEvent.bandsDone}/{jobEvent.bandsTotal}</span>}
                  {jobEvent.skippedGeometries > 0 && <span>跳过无效几何: {jobEvent.skippedGeometries}</span>}
                  {jobEvent.durationMs != null && <span>耗时: {formatDurationMs(jobEvent.durationMs)}</span>}
                  {jobEvent.outputBytes != null && <span>大小: {formatBytes(jobEvent.outputBytes)}</span>}
                </div>
                {jobEvent.warnings.length > 0 && (
                  <Alert type="warning" showIcon message={jobEvent.warnings.join("；")} />
                )}
              </Space>
            )}

            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <Space size={6}>
                {jobEvent?.status === "completed" && jobEvent.outputPath && (
                  <>
                    <Button
                      size="small"
                      onClick={() => void window.dbStudio.mapPrint.openOutput(jobEvent.outputPath!, false)}
                    >
                      打开文件
                    </Button>
                    <Button
                      size="small"
                      icon={<FolderOpen size={12} />}
                      onClick={() => void window.dbStudio.mapPrint.openOutput(jobEvent.outputPath!, true)}
                    >
                      打开所在目录
                    </Button>
                  </>
                )}
              </Space>

              <Space size={8}>
                <Button onClick={handleModalClose} disabled={isRunning}>关闭</Button>
                {isRunning ? (
                  <Button danger icon={<Square size={13} />} onClick={() => void handleCancelJob()}>
                    取消出图
                  </Button>
                ) : (
                  <Button
                    type="primary"
                    icon={<Play size={13} />}
                    loading={startingJob}
                    disabled={!estimate?.valid || (riskWarnings.length > 0 && !warningsAck)}
                    onClick={() => void handleStartJob()}
                  >
                    开始出图
                  </Button>
                )}
              </Space>
            </div>
          </div>
        </div>
      </div>
    </Modal>
  );
}

function SymbolEditor({
  symbol,
  iconMissing = false,
  onChange,
  onPickIcon,
}: {
  symbol: PrintSymbolSpec;
  iconMissing?: boolean;
  onChange: (next: PrintSymbolSpec) => void;
  onPickIcon: () => void;
}) {
  if (symbol.type === "point") {
    return (
      <Space direction="vertical" size={6} style={{ width: "100%" }}>
        <div className="map-print-grid-3">
          <div className="map-print-field">
            <label>点符号形态</label>
            <Select
              size="small"
              value={symbol.shape}
              onChange={(shape: PointShape) => onChange({ ...symbol, shape })}
              options={[
                { value: "circle", label: "圆形 (Circle)" },
                { value: "square", label: "方形 (Square)" },
                { value: "diamond", label: "菱形 (Diamond)" },
                { value: "triangle", label: "三角形 (Triangle)" },
                { value: "star", label: "星形 (Star)" },
                { value: "cross", label: "十字 (Cross)" },
              ]}
            />
          </div>
          <div className="map-print-field">
            <label>大小 (mm)</label>
            <InputNumber
              size="small"
              style={{ width: "100%" }}
              min={0.5}
              max={50}
              step={0.5}
              value={symbol.sizeMm}
              onChange={(v) => onChange({ ...symbol, sizeMm: Number(v ?? 4) })}
            />
          </div>
          <div className="map-print-field">
            <label>旋转角 (°)</label>
            <InputNumber
              size="small"
              style={{ width: "100%" }}
              min={-360}
              max={360}
              value={symbol.rotationDeg}
              onChange={(v) => onChange({ ...symbol, rotationDeg: Number(v ?? 0) })}
            />
          </div>
        </div>
        <div className="map-print-grid-3">
          <div className="map-print-field">
            <label>填充色</label>
            <Input size="small" type="color" value={symbol.color} onChange={(e) => onChange({ ...symbol, color: e.target.value })} />
          </div>
          <div className="map-print-field">
            <label>描边色</label>
            <Input size="small" type="color" value={symbol.strokeColor} onChange={(e) => onChange({ ...symbol, strokeColor: e.target.value })} />
          </div>
          <div className="map-print-field">
            <label>描边宽 (mm)</label>
            <InputNumber
              size="small"
              style={{ width: "100%" }}
              min={0}
              max={10}
              step={0.1}
              value={symbol.strokeWidthMm}
              onChange={(v) => onChange({ ...symbol, strokeWidthMm: Number(v ?? 0.4) })}
            />
          </div>
        </div>
        <div className="map-print-field">
          <label>
            <span>自定义图标 (PNG / SVG，留空使用内置符号)</span>
            {iconMissing && <Tag color="error">文件不存在</Tag>}
          </label>
          <Space.Compact size="small" style={{ width: "100%" }}>
            <Input
              size="small"
              status={iconMissing ? "error" : undefined}
              placeholder="可选本地 .png 或 .svg 图标路径"
              value={symbol.iconPath ?? ""}
              onChange={(e) => onChange({ ...symbol, iconPath: e.target.value.trim() || null })}
            />
            <Button size="small" danger={iconMissing} icon={<ImageIcon size={12} />} onClick={onPickIcon}>
              {iconMissing ? "重新定位" : "选择图标"}
            </Button>
          </Space.Compact>
        </div>
      </Space>
    );
  }

  if (symbol.type === "line") {
    const dashKey = LINE_DASH_PRESETS.find(
      (p) => JSON.stringify(p.dashArrayMm) === JSON.stringify(symbol.dashArrayMm),
    )?.id ?? "solid";
    return (
      <Space direction="vertical" size={6} style={{ width: "100%" }}>
        <div className="map-print-grid-3">
          <div className="map-print-field">
            <label>线条颜色</label>
            <Input size="small" type="color" value={symbol.color} onChange={(e) => onChange({ ...symbol, color: e.target.value })} />
          </div>
          <div className="map-print-field">
            <label>线宽 (mm)</label>
            <InputNumber
              size="small"
              style={{ width: "100%" }}
              min={0.05}
              max={20}
              step={0.1}
              value={symbol.widthMm}
              onChange={(v) => onChange({ ...symbol, widthMm: Number(v ?? 0.6) })}
            />
          </div>
          <div className="map-print-field">
            <label>线型预设</label>
            <Select
              size="small"
              value={dashKey}
              onChange={(id) => {
                const preset = LINE_DASH_PRESETS.find((p) => p.id === id);
                if (preset) onChange({ ...symbol, dashArrayMm: [...preset.dashArrayMm] });
              }}
              options={LINE_DASH_PRESETS.map((p) => ({ value: p.id, label: p.label }))}
            />
          </div>
        </div>
        <div className="map-print-grid-2">
          <div className="map-print-field">
            <label>端点样式</label>
            <Select
              size="small"
              value={symbol.lineCap}
              onChange={(lineCap: LineCapStyle) => onChange({ ...symbol, lineCap })}
              options={[
                { value: "round", label: "圆头 (Round)" },
                { value: "butt", label: "平头 (Butt)" },
                { value: "square", label: "方头 (Square)" },
              ]}
            />
          </div>
          <div className="map-print-field">
            <label>拐角样式</label>
            <Select
              size="small"
              value={symbol.lineJoin}
              onChange={(lineJoin: LineJoinStyle) => onChange({ ...symbol, lineJoin })}
              options={[
                { value: "round", label: "圆角 (Round)" },
                { value: "miter", label: "尖角 (Miter)" },
                { value: "bevel", label: "斜角 (Bevel)" },
              ]}
            />
          </div>
        </div>
      </Space>
    );
  }

  return (
    <Space direction="vertical" size={6} style={{ width: "100%" }}>
      <div className="map-print-grid-3">
        <div className="map-print-field">
          <label>填充色</label>
          <Input size="small" type="color" value={symbol.fillColor} onChange={(e) => onChange({ ...symbol, fillColor: e.target.value })} />
        </div>
        <div className="map-print-field">
          <label>填充透明度</label>
          <InputNumber
            size="small"
            style={{ width: "100%" }}
            min={0}
            max={1}
            step={0.05}
            value={symbol.fillOpacity}
            onChange={(v) => onChange({ ...symbol, fillOpacity: Number(v ?? 0.35) })}
          />
        </div>
        <div className="map-print-field">
          <label>边界颜色</label>
          <Input size="small" type="color" value={symbol.strokeColor} onChange={(e) => onChange({ ...symbol, strokeColor: e.target.value })} />
        </div>
      </div>
      <div className="map-print-grid-2">
        <div className="map-print-field">
          <label>边界线宽 (mm)</label>
          <InputNumber
            size="small"
            style={{ width: "100%" }}
            min={0}
            max={20}
            step={0.1}
            value={symbol.strokeWidthMm}
            onChange={(v) => onChange({ ...symbol, strokeWidthMm: Number(v ?? 0.5) })}
          />
        </div>
        <div className="map-print-field">
          <label>边界线型</label>
          <Select
            size="small"
            value={LINE_DASH_PRESETS.find((p) => JSON.stringify(p.dashArrayMm) === JSON.stringify(symbol.dashArrayMm))?.id ?? "solid"}
            onChange={(id) => {
              const preset = LINE_DASH_PRESETS.find((p) => p.id === id);
              if (preset) onChange({ ...symbol, dashArrayMm: [...preset.dashArrayMm] });
            }}
            options={LINE_DASH_PRESETS.map((p) => ({ value: p.id, label: p.label }))}
          />
        </div>
      </div>
    </Space>
  );
}
