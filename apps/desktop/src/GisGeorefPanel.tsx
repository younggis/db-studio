import { useEffect, useMemo, useRef, useState } from "react";
import { Alert, Button, Checkbox, InputNumber, Segmented, Slider, Space, Tag, Tooltip, message } from "antd";
import { Crosshair, Eye, EyeOff, Hand, ImagePlus, LocateFixed, Minus, Plus, Scan, Trash2 } from "lucide-react";
import type { GeorefState, GeorefTransformMode, GroundControlPoint } from "./gis-edit-state";

interface GisGeorefPanelProps {
  georef: GeorefState;
  layerCrs: string;
  isMapPickActive: boolean;
  onLoadReferenceImage: (image: NonNullable<GeorefState["referenceImage"]>) => void;
  onClearReferenceImage: () => void;
  onAddGcp: (initial?: Partial<Omit<GroundControlPoint, "id">>) => void;
  onAddGcpAndStartMapPick: (initial?: Partial<Omit<GroundControlPoint, "id">>) => void;
  onUpdateGcp: (id: string, patch: Partial<Omit<GroundControlPoint, "id">>) => void;
  onDeleteGcp: (id: string) => void;
  onChangeMode: (mode: GeorefTransformMode) => void;
  onChangeOverlay: (patch: {
    overlayOpacity?: number;
    overlayVisible?: boolean;
    pickingGcpId?: string | null;
    pickingImageGcpId?: string | null;
  }) => void;
  onRequestMapPick: (gcpId: string) => void;
  onZoomToGeoref: () => void;
}

interface ImageViewBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

function fmtNum(val: number, digits = 2): string {
  if (!Number.isFinite(val)) return "—";
  return Number(val.toFixed(digits)).toString();
}

export default function GisGeorefPanel({
  georef,
  layerCrs,
  isMapPickActive,
  onLoadReferenceImage,
  onClearReferenceImage,
  onAddGcp,
  onAddGcpAndStartMapPick,
  onUpdateGcp,
  onDeleteGcp,
  onChangeMode,
  onChangeOverlay,
  onRequestMapPick,
  onZoomToGeoref,
}: GisGeorefPanelProps) {
  const [loadingImage, setLoadingImage] = useState(false);
  const [imgTool, setImgTool] = useState<"pick" | "pan">("pick");
  const [imgView, setImgView] = useState<ImageViewBox | null>(null);
  const [cursorPixel, setCursorPixel] = useState<{ x: number; y: number } | null>(null);
  const [nudgeStep, setNudgeStep] = useState<number>(0.0005);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const panRef = useRef<{
    pointerId: number;
    startClientX: number;
    startClientY: number;
    startView: ImageViewBox;
    moved: boolean;
  } | null>(null);

  const img = georef.referenceImage;

  useEffect(() => {
    if (!img) {
      setImgView(null);
      return;
    }
    setImgView({ x: 0, y: 0, w: img.width, h: img.height });
  }, [img?.path, img?.width, img?.height]);

  const residualMap = useMemo(() => {
    const map = new Map<string, { dx: number; dy: number; errorDist: number }>();
    if (georef.solution) {
      for (const r of georef.solution.residuals) {
        map.set(r.id, r);
      }
    }
    return map;
  }, [georef.solution]);

  async function pickReferenceImage() {
    setLoadingImage(true);
    try {
      const filePath = await window.dbStudio.files.openImage();
      if (!filePath) return;
      const loaded = await window.dbStudio.gis.editLoadReferenceImage(filePath, { maxDimension: 4096 });
      onLoadReferenceImage(loaded);
      message.success(`已加载参考图 ${loaded.width}×${loaded.height}`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : "加载参考图片失败");
    } finally {
      setLoadingImage(false);
    }
  }

  function svgToImageCoords(clientX: number, clientY: number): { x: number; y: number } | null {
    const svg = svgRef.current;
    if (!svg || !imgView) return null;
    const rect = svg.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const scale = Math.min(rect.width / imgView.w, rect.height / imgView.h);
    const renderedW = imgView.w * scale;
    const renderedH = imgView.h * scale;
    const padX = (rect.width - renderedW) / 2;
    const padY = (rect.height - renderedH) / 2;
    const px = imgView.x + (clientX - rect.left - padX) / scale;
    const py = imgView.y + (clientY - rect.top - padY) / scale;
    return { x: px, y: py };
  }

  function zoomImage(factor: number, anchor?: { x: number; y: number }) {
    if (!img || !imgView) return;
    const minW = Math.max(8, img.width * 0.02);
    const maxW = img.width * 4;
    const nextW = Math.max(minW, Math.min(maxW, imgView.w * factor));
    const ratio = nextW / imgView.w;
    const nextH = imgView.h * ratio;
    const cx = anchor ? anchor.x : imgView.x + imgView.w / 2;
    const cy = anchor ? anchor.y : imgView.y + imgView.h / 2;
    setImgView({
      x: cx - (cx - imgView.x) * ratio,
      y: cy - (cy - imgView.y) * ratio,
      w: nextW,
      h: nextH,
    });
  }

  const wheelRef = useRef<(e: WheelEvent) => void>(() => undefined);
  wheelRef.current = (e) => {
    if (!img || !imgView) return;
    e.preventDefault();
    const anchor = svgToImageCoords(e.clientX, e.clientY) ?? undefined;
    zoomImage(e.deltaY < 0 ? 0.78 : 1.28, anchor);
  };
  useEffect(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const handler = (e: WheelEvent) => wheelRef.current(e);
    svg.addEventListener("wheel", handler, { passive: false });
    return () => svg.removeEventListener("wheel", handler);
  }, [Boolean(img)]);

  function handleImagePointerDown(e: React.PointerEvent<SVGSVGElement>) {
    if (!img || !imgView) return;
    if (e.button === 1 || (e.button === 0 && imgTool === "pan")) {
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      panRef.current = {
        pointerId: e.pointerId,
        startClientX: e.clientX,
        startClientY: e.clientY,
        startView: { ...imgView },
        moved: false,
      };
    }
  }

  function handleImagePointerMove(e: React.PointerEvent<SVGSVGElement>) {
    const pt = svgToImageCoords(e.clientX, e.clientY);
    setCursorPixel(pt);
    const active = panRef.current;
    if (!active || active.pointerId !== e.pointerId || !svgRef.current) return;
    const dxClient = e.clientX - active.startClientX;
    const dyClient = e.clientY - active.startClientY;
    if (Math.hypot(dxClient, dyClient) >= 3) active.moved = true;
    const rect = svgRef.current.getBoundingClientRect();
    const scale = Math.min(rect.width / active.startView.w, rect.height / active.startView.h);
    if (scale <= 0) return;
    setImgView({
      ...active.startView,
      x: active.startView.x - dxClient / scale,
      y: active.startView.y - dyClient / scale,
    });
  }

  function handleImagePointerUp(e: React.PointerEvent<SVGSVGElement>) {
    const active = panRef.current;
    if (active && active.pointerId === e.pointerId) {
      panRef.current = null;
      if (active.moved || e.button === 1 || imgTool === "pan") return;
    }
    if (e.button !== 0 || imgTool !== "pick" || !img) return;
    const pt = svgToImageCoords(e.clientX, e.clientY);
    if (!pt) return;
    const px = Number(Math.max(0, Math.min(img.width, pt.x)).toFixed(2));
    const py = Number(Math.max(0, Math.min(img.height, pt.y)).toFixed(2));
    if (georef.pickingImageGcpId) {
      onUpdateGcp(georef.pickingImageGcpId, { pixelX: px, pixelY: py });
      onChangeOverlay({ pickingImageGcpId: null });
    } else {
      onAddGcpAndStartMapPick({ pixelX: px, pixelY: py });
    }
  }

  const markerScale = img && imgView ? imgView.w / 320 : 1;

  return (
    <div className="gxe-georef-panel" data-testid="gis-georef-panel">
      <div className="gxe-georef-top-actions">
        <Space wrap size={6}>
          <Button
            size="small"
            type="primary"
            icon={<ImagePlus size={13} />}
            loading={loadingImage}
            onClick={() => void pickReferenceImage()}
          >
            {img ? "更换参考图" : "选择参考图"}
          </Button>
          {img && (
            <Button size="small" danger onClick={onClearReferenceImage}>
              移除参考图
            </Button>
          )}
          <Button
            size="small"
            icon={<LocateFixed size={13} />}
            disabled={!georef.solution}
            onClick={onZoomToGeoref}
          >
            缩放至参考图
          </Button>
        </Space>
        <div className="gxe-georef-overlay-controls">
          <Checkbox
            checked={georef.overlayVisible}
            disabled={!georef.solution}
            onChange={(e) => onChangeOverlay({ overlayVisible: e.target.checked })}
          >
            {georef.overlayVisible ? <Eye size={12} /> : <EyeOff size={12} />} 显示叠加
          </Checkbox>
          <span className="gxe-georef-opacity-label">透明度 {Math.round(georef.overlayOpacity * 100)}%</span>
          <Slider
            min={0}
            max={100}
            value={Math.round(georef.overlayOpacity * 100)}
            disabled={!georef.solution}
            onChange={(val) => onChangeOverlay({ overlayOpacity: val / 100 })}
            style={{ width: 96, margin: "0 4px" }}
          />
        </div>
      </div>

      {img ? (
        <div className="gxe-georef-viewer-box">
          <div className="gxe-georef-viewer-bar">
            <Space size={4}>
              <Button
                size="small"
                type={imgTool === "pick" ? "primary" : "default"}
                icon={<Crosshair size={12} />}
                onClick={() => setImgTool("pick")}
              >
                拾取像素点
              </Button>
              <Button
                size="small"
                type={imgTool === "pan" ? "primary" : "default"}
                icon={<Hand size={12} />}
                onClick={() => setImgTool("pan")}
              >
                平移图像
              </Button>
              <Button size="small" icon={<Plus size={12} />} onClick={() => zoomImage(0.75)} title="放大参考图" />
              <Button size="small" icon={<Minus size={12} />} onClick={() => zoomImage(1.33)} title="缩小参考图" />
              <Button
                size="small"
                icon={<Scan size={12} />}
                onClick={() => setImgView({ x: 0, y: 0, w: img.width, h: img.height })}
                title="适配参考图全幅"
              />
            </Space>
            <span className="gxe-georef-img-meta">
              {img.width}×{img.height} px
              {cursorPixel ? ` · (u=${fmtNum(cursorPixel.x, 1)}, v=${fmtNum(cursorPixel.y, 1)})` : ""}
            </span>
          </div>
          {imgView && (
            <svg
              ref={svgRef}
              className={`gxe-georef-svg ${imgTool === "pan" ? "is-pan" : "is-pick"}`}
              viewBox={`${imgView.x} ${imgView.y} ${imgView.w} ${imgView.h}`}
              onPointerDown={handleImagePointerDown}
              onPointerMove={handleImagePointerMove}
              onPointerUp={handleImagePointerUp}
              onPointerLeave={() => setCursorPixel(null)}
            >
              <image
                href={img.dataUrl}
                x={0}
                y={0}
                width={img.width}
                height={img.height}
                preserveAspectRatio="none"
              />
              {georef.gcps.map((gcp, idx) => {
                const active = georef.pickingImageGcpId === gcp.id || (isMapPickActive && georef.pickingGcpId === gcp.id);
                const r = 6 * markerScale;
                const sw = 1.6 * markerScale;
                const fontSize = 11 * markerScale;
                const color = !gcp.enabled ? "#94a3b8" : active ? "#f59e0b" : "#ef4444";
                return (
                  <g key={gcp.id} pointerEvents="none">
                    <circle cx={gcp.pixelX} cy={gcp.pixelY} r={r} fill="rgba(255,255,255,0.8)" stroke={color} strokeWidth={sw} />
                    <line x1={gcp.pixelX - r * 1.4} y1={gcp.pixelY} x2={gcp.pixelX + r * 1.4} y2={gcp.pixelY} stroke={color} strokeWidth={sw} />
                    <line x1={gcp.pixelX} y1={gcp.pixelY - r * 1.4} x2={gcp.pixelX} y2={gcp.pixelY + r * 1.4} stroke={color} strokeWidth={sw} />
                    <text x={gcp.pixelX + r * 1.4} y={gcp.pixelY - r * 0.6} fill={color} fontSize={fontSize} fontWeight={700}>
                      #{idx + 1}
                    </text>
                  </g>
                );
              })}
            </svg>
          )}
          <div className="gxe-georef-hint">
            {georef.pickingImageGcpId
              ? "点击参考图设置该控制点的像素坐标"
              : "在参考图上点击可直接新增控制点并切换到「地图拾取」"}
          </div>
        </div>
      ) : (
        <div className="gxe-georef-empty">
          请上传 PNG / JPEG / WebP / BMP / GeoTIFF 参考图片，随后在参考图与底图上选取至少 3 对控制点进行配准。
        </div>
      )}

      <div className="gxe-georef-solver-bar">
        <Segmented
          size="small"
          value={georef.mode}
          onChange={(val) => onChangeMode(val as GeorefTransformMode)}
          options={[
            { value: "affine", label: "仿射变换 (≥3点)" },
            { value: "polynomial2", label: "二阶多项式 (≥6点)" },
          ]}
        />
        <Space size={8}>
          {georef.solution ? (
            <Tag color="green">
              配准已求解 · RMS {georef.solution.rmsError.toExponential(3)} ({layerCrs})
            </Tag>
          ) : (
            <Tag color="default">未求解（需 ≥{georef.mode === "polynomial2" ? 6 : 3} 点）</Tag>
          )}
          <Button size="small" icon={<Plus size={12} />} onClick={() => onAddGcp()}>
            添加控制点
          </Button>
        </Space>
      </div>

      {georef.gcps.length > 0 && (
        <Space wrap size={6} style={{ marginBottom: 6, fontSize: 11 }}>
          <span style={{ color: "var(--ds-ink-3)" }}>微调平移:</span>
          <InputNumber
            size="small"
            min={0.000001}
            step={0.0001}
            value={nudgeStep}
            onChange={(v) => { if (typeof v === "number" && Number.isFinite(v) && v > 0) setNudgeStep(v); }}
            style={{ width: 92 }}
            title="微调步长（当前地图坐标单位）"
          />
          <Button
            size="small"
            title="整体左移"
            onClick={() => georef.gcps.filter((g) => g.enabled).forEach((g) => onUpdateGcp(g.id, { mapX: g.mapX - nudgeStep }))}
          >
            ←
          </Button>
          <Button
            size="small"
            title="整体右移"
            onClick={() => georef.gcps.filter((g) => g.enabled).forEach((g) => onUpdateGcp(g.id, { mapX: g.mapX + nudgeStep }))}
          >
            →
          </Button>
          <Button
            size="small"
            title="整体上移"
            onClick={() => georef.gcps.filter((g) => g.enabled).forEach((g) => onUpdateGcp(g.id, { mapY: g.mapY + nudgeStep }))}
          >
            ↑
          </Button>
          <Button
            size="small"
            title="整体下移"
            onClick={() => georef.gcps.filter((g) => g.enabled).forEach((g) => onUpdateGcp(g.id, { mapY: g.mapY - nudgeStep }))}
          >
            ↓
          </Button>
        </Space>
      )}

      {georef.error && (
        <Alert type="warning" showIcon message={georef.error} style={{ marginBottom: 8 }} />
      )}

      <div className="gxe-gcp-table-wrap">
        <table className="gxe-gcp-table">
          <thead>
            <tr>
              <th>启用</th>
              <th>#</th>
              <th>像素 X (u)</th>
              <th>像素 Y (v)</th>
              <th>地图 X</th>
              <th>地图 Y</th>
              <th>残差</th>
              <th>拾取 / 删除</th>
            </tr>
          </thead>
          <tbody>
            {georef.gcps.length === 0 ? (
              <tr>
                <td colSpan={8} style={{ textAlign: "center", color: "var(--ds-ink-3)", padding: 12 }}>
                  暂无控制点。点击参考图或点击「添加控制点」。
                </td>
              </tr>
            ) : (
              georef.gcps.map((gcp, idx) => {
                const res = residualMap.get(gcp.id);
                const pickingMap = isMapPickActive && georef.pickingGcpId === gcp.id;
                const pickingImg = georef.pickingImageGcpId === gcp.id;
                return (
                  <tr key={gcp.id} className={pickingMap || pickingImg ? "is-picking" : ""}>
                    <td>
                      <Checkbox
                        checked={gcp.enabled}
                        onChange={(e) => onUpdateGcp(gcp.id, { enabled: e.target.checked })}
                      />
                    </td>
                    <td><b>#{idx + 1}</b></td>
                    <td>
                      <InputNumber
                        size="small"
                        value={gcp.pixelX}
                        step={1}
                        onChange={(v) => { if (typeof v === "number" && Number.isFinite(v)) onUpdateGcp(gcp.id, { pixelX: v }); }}
                        style={{ width: 74 }}
                      />
                    </td>
                    <td>
                      <InputNumber
                        size="small"
                        value={gcp.pixelY}
                        step={1}
                        onChange={(v) => { if (typeof v === "number" && Number.isFinite(v)) onUpdateGcp(gcp.id, { pixelY: v }); }}
                        style={{ width: 74 }}
                      />
                    </td>
                    <td>
                      <InputNumber
                        size="small"
                        value={gcp.mapX}
                        step={0.0001}
                        onChange={(v) => { if (typeof v === "number" && Number.isFinite(v)) onUpdateGcp(gcp.id, { mapX: v }); }}
                        style={{ width: 92 }}
                      />
                    </td>
                    <td>
                      <InputNumber
                        size="small"
                        value={gcp.mapY}
                        step={0.0001}
                        onChange={(v) => { if (typeof v === "number" && Number.isFinite(v)) onUpdateGcp(gcp.id, { mapY: v }); }}
                        style={{ width: 92 }}
                      />
                    </td>
                    <td className="gxe-gcp-residual">
                      {res ? res.errorDist.toExponential(2) : "—"}
                    </td>
                    <td>
                      <Space size={4}>
                        <Tooltip title="点击后在参考图上点选像素坐标">
                          <Button
                            size="small"
                            type={pickingImg ? "primary" : "default"}
                            disabled={!img}
                            onClick={() => {
                              setImgTool("pick");
                              onChangeOverlay({ pickingImageGcpId: pickingImg ? null : gcp.id });
                            }}
                          >
                            图
                          </Button>
                        </Tooltip>
                        <Tooltip title="点击后在主编辑地图上点选地理坐标">
                          <Button
                            size="small"
                            type={pickingMap ? "primary" : "default"}
                            onClick={() => onRequestMapPick(gcp.id)}
                          >
                            在地图拾取
                          </Button>
                        </Tooltip>
                        <Button
                          size="small"
                          danger
                          icon={<Trash2 size={12} />}
                          aria-label={`删除控制点 ${idx + 1}`}
                          onClick={() => onDeleteGcp(gcp.id)}
                        />
                      </Space>
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
