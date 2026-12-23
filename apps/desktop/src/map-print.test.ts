import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  basemapConfigToPrintSpec,
  computeBboxFromCenterScale,
  computeCenterScaleFromBbox,
  computeUnionBounds,
  createDefaultLayerSpec,
  createDefaultPrintJobSpec,
  detectPaperPresetId,
  extractViewfinderSamplesFromGeoJson,
  findMissingAssetsFromEstimate,
  MAX_VIEWFINDER_SAMPLES,
  mmToPx,
  normalizeOutputPathExtension,
  parseLoadedTemplateJson,
  pxToDpi,
  pxToMm,
  reverseLayersForSpec,
  reverseLayersForUi,
  WEB_INLINE_MAX_BYTES,
  WEB_INLINE_MAX_FEATURES,
} from "./map-print-utils";
import type { PrintEstimateResult } from "./map-print-types";

describe("map-print utilities & Web safety guardrails (TC-MP-04 / TC-MP-10 / TC-MP-14)", () => {
  it("computes bidirectional mm <-> px <-> DPI linkage accurately (TC-MP-04)", () => {
    // 1000mm x 1000mm @ 254 DPI == 10,000 x 10,000 px
    expect(mmToPx(1000, 254)).toBe(10_000);
    expect(mmToPx(210, 300)).toBe(2480);
    expect(mmToPx(297, 300)).toBe(3508);

    // Edit px with fixed DPI -> back-computes mm
    expect(pxToMm(6000, 300)).toBe(508);
    expect(pxToMm(10_000, 254)).toBe(1000);

    // Lock physical size, edit px -> back-computes DPI
    expect(pxToDpi(10_000, 1000)).toBe(254);
    expect(pxToDpi(3508, 297)).toBe(300);

    // Paper preset detection (including landscape/portrait orientation swap)
    expect(detectPaperPresetId(1000, 1000)).toBe("wall_1m");
    expect(detectPaperPresetId(420, 297)).toBe("a3");
    expect(detectPaperPresetId(500, 700)).toBe("custom");
  });

  it("reverses layer order cleanly between UI (top-first) and spec (bottom-first)", () => {
    const poly = createDefaultLayerSpec(
      { kind: "localFile", path: "/data/poly.shp" },
      "底面图层",
      "polygon",
    );
    const line = createDefaultLayerSpec(
      { kind: "localFile", path: "/data/road.shp" },
      "路网图层",
      "line",
    );
    const poi = createDefaultLayerSpec(
      { kind: "localFile", path: "/data/poi.shp" },
      "顶层兴趣点",
      "point",
    );

    // Spec order: layers[0] is bottom-most, layers[n-1] is top-most
    const specLayers = [poly, line, poi];
    const uiOrder = reverseLayersForUi(specLayers);
    expect(uiOrder.map((l) => l.name)).toEqual(["顶层兴趣点", "路网图层", "底面图层"]);
    expect(reverseLayersForSpec(uiOrder).map((l) => l.id)).toEqual(specLayers.map((l) => l.id));
  });

  it("converts between centerScale and bbox consistently and computes union bounds", () => {
    const bbox = computeBboxFromCenterScale(116.4, 39.9, 50_000, 1000, 1000);
    expect(bbox[0]).toBeLessThan(116.4);
    expect(bbox[2]).toBeGreaterThan(116.4);
    expect(bbox[1]).toBeLessThan(39.9);
    expect(bbox[3]).toBeGreaterThan(39.9);

    const cs = computeCenterScaleFromBbox(bbox[0], bbox[1], bbox[2], bbox[3], 1000);
    expect(cs.centerLon).toBeCloseTo(116.4, 3);
    expect(cs.centerLat).toBeCloseTo(39.9, 3);
    expect(cs.scaleDenominator).toBeGreaterThan(48_000);
    expect(cs.scaleDenominator).toBeLessThan(52_000);

    const union = computeUnionBounds([
      [116.0, 39.0, 116.5, 39.5],
      [116.2, 39.2, 117.0, 40.0],
    ], 0.05);
    expect(union).toEqual([115.95, 38.95, 117.05, 40.05]);
  });

  it("round-trips templates and flags missing local files / custom icons from estimate (TC-MP-10)", () => {
    const spec = createDefaultPrintJobSpec(
      {
        id: "osm",
        name: "OSM",
        urlTemplate: "https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png",
        subdomains: "a,b,c",
        enabled: true,
      },
    );
    spec.title = "规划挂图";
    spec.basemap.headers = { Referer: "https://dbstudio.local" };
    const layer = createDefaultLayerSpec(
      { kind: "localFile", path: "/missing/roads.shp", sourceCrs: "EPSG:4326" },
      "缺失道路",
      "point",
    );
    if (layer.style.defaultSymbol.type === "point") {
      layer.style.defaultSymbol.iconPath = "/missing/icon.svg";
    }
    spec.layers.push(layer);

    const raw = JSON.stringify(spec);
    const { spec: parsed, warnings } = parseLoadedTemplateJson(raw);
    expect(warnings).toEqual([]);
    expect(parsed.title).toBe("规划挂图");
    expect(parsed.basemap.enabled).toBe(true);
    expect(parsed.basemap.subdomains).toEqual(["a", "b", "c"]);
    expect(parsed.layers).toHaveLength(1);

    const mockEstimate: PrintEstimateResult = {
      valid: false,
      widthPx: 10_000,
      heightPx: 10_000,
      mapWidthPx: 9_622,
      mapHeightPx: 9_622,
      fittedBbox4326: [116.2, 39.8, 116.5, 40.0],
      fittedExtent3857: [0, 0, 1, 1],
      resolvedZoom: 15,
      idealZoom: 15.1,
      tilesX: 10,
      tilesY: 10,
      tilesTotal: 100,
      estimatedPeakMemoryMiB: 130,
      estimatedFileSizeMinBytes: 60_000_000,
      estimatedFileSizeMaxBytes: 240_000_000,
      availableDiskBytes: 10_000_000_000,
      issues: [
        {
          code: "ERR_SOURCE_FILE_MISSING",
          severity: "error",
          message: "图层「缺失道路」引用的文件不存在：/missing/roads.shp",
          field: "layers[0].source.path",
        },
        {
          code: "ERR_SOURCE_FILE_MISSING",
          severity: "error",
          message: "图层「缺失道路」引用的文件不存在：/missing/icon.svg",
          field: "layers[0].style.defaultSymbol.iconPath",
        },
      ],
    };

    const missing = findMissingAssetsFromEstimate(parsed, mockEstimate);
    expect(missing.missingSourceLayerIds.has(layer.id)).toBe(true);
    expect(missing.missingIconLayerIds.has(layer.id)).toBe(true);
  });

  it("enforces conservative Web inline thresholds, output extensions, and capped viewfinder sampling (TC-MP-14)", () => {
    expect(WEB_INLINE_MAX_FEATURES).toBe(2_000);
    expect(WEB_INLINE_MAX_BYTES).toBe(4 * 1024 * 1024);
    expect(MAX_VIEWFINDER_SAMPLES).toBe(200);

    // 15,000 SQL points are capped to <= 200 samples in the lightweight browser viewfinder
    const largeCollection = {
      type: "FeatureCollection",
      features: Array.from({ length: 15_000 }, (_, i) => ({
        type: "Feature",
        properties: { id: i },
        geometry: { type: "Point", coordinates: [116.3 + (i % 100) * 0.001, 39.8 + Math.floor(i / 100) * 0.001] },
      })),
    };
    const sampled = extractViewfinderSamplesFromGeoJson(largeCollection);
    expect(sampled.samples.length).toBeLessThanOrEqual(200);
    expect(sampled.bounds).toBeDefined();

    // Extension normalization
    expect(normalizeOutputPathExtension("C:\\out\\wall", "geotiff")).toBe("C:\\out\\wall.tif");
    expect(normalizeOutputPathExtension("C:\\out\\wall.png", "pdf")).toBe("C:\\out\\wall.pdf");
    expect(normalizeOutputPathExtension("C:\\out\\wall.jpeg", "jpeg")).toBe("C:\\out\\wall.jpeg");

    // Basemap import defaults empty headers
    const bm = basemapConfigToPrintSpec({
      id: "tdt",
      name: "天地图",
      urlTemplate: "https://t{s}.tianditu.gov.cn/{z}/{x}/{y}.png",
      subdomains: "0,1,2",
      enabled: true,
    });
    expect(bm.headers).toEqual({});
    expect(bm.subdomains).toEqual(["0", "1", "2"]);
  });

  it("verifies MapPrintModal.tsx never renders large canvases or dynamic high-res SVGs (TC-MP-14 redline)", () => {
    const modalSource = fs.readFileSync(
      path.resolve(import.meta.dirname, "MapPrintModal.tsx"),
      "utf8",
    );
    expect(modalSource).not.toMatch(/<canvas/i);
    expect(modalSource).not.toMatch(/createElement\s*\(\s*["']canvas["']\s*\)/i);
    expect(modalSource).toContain("VIEWFINDER_W = 520");
    expect(modalSource).toContain("VIEWFINDER_H = 360");
    expect(modalSource).toContain("viewBox={`0 0 ${VIEWFINDER_W} ${VIEWFINDER_H}`}");
    expect(modalSource).not.toMatch(/viewBox=.*widthPx/);
  });
});
