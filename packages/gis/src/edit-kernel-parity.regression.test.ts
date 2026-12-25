import { describe, expect, it } from "vitest";
import { performance } from "node:perf_hooks";
import {
  SnapIndex,
  mapToPixel,
  pixelToMap,
  solveGeoreference,
  validateEditGeometry,
  type GeoJsonGeometry,
} from "./edit-kernel.js";
import {
  snapPointWithNativeFallback,
  solveGeorefWithNativeFallback,
  validateEditGeometryWithNativeFallback,
} from "./edit-kernel-native.js";
import { loadGisNativeAddon } from "./native.js";

describe("edit-kernel differential parity & scale probes", () => {
  const nativeAddon = loadGisNativeAddon(process.env);
  const cliEnv = { ...process.env, DBSTUDIO_GIS_ENGINE: "cli" };
  const rustEnv = { ...process.env, DBSTUDIO_GIS_ENGINE: "rust" };

  it("matches Endpoint > Vertex > Edge tie-breaking and tol +/- 1e-9 boundaries between TS and Rust", () => {
    const geoms: GeoJsonGeometry[] = [
      { type: "LineString", coordinates: [[10, 0], [15, 0], [20, 0]] },
      {
        type: "Polygon",
        coordinates: [
          [[30, 0], [40, 0], [40, 10], [30, 10], [30, 0]],
          [[32, 2], [38, 2], [38, 8], [32, 8], [32, 2]],
        ],
      },
    ];
    const config = { enabled: true, endpoint: true, vertex: true, edge: true, tolerancePx: 10 };
    const envs = nativeAddon ? [cliEnv, rustEnv] : [cliEnv];

    for (const env of envs) {
      // Endpoint at dist = 1 - 1e-9 beats Edge at dist = 0
      const epWin = snapPointWithNativeFallback({ cursor: [10.999999999, 0], scale: 10, config, geometries: geoms }, env);
      expect(epWin.snapped).toBe(true);
      expect(epWin.kind).toBe("endpoint");
      expect(epWin.point).toEqual([10, 0]);

      // Endpoint at dist = 1 + 1e-9 loses to Edge at dist = 0
      const edgeWin = snapPointWithNativeFallback({ cursor: [11.000000001, 0], scale: 10, config, geometries: geoms }, env);
      expect(edgeWin.snapped).toBe(true);
      expect(edgeWin.kind).toBe("edge");

      // Vertex at dist = 1 - 1e-9 beats Edge at dist = 0
      const vxWin = snapPointWithNativeFallback({ cursor: [15.999999999, 0], scale: 10, config, geometries: geoms }, env);
      expect(vxWin.snapped).toBe(true);
      expect(vxWin.kind).toBe("vertex");
      expect(vxWin.point).toEqual([15, 0]);

      // Excluding outer ring vertex 0 still allows snapping to polygon hole vertex
      const holeSnap = snapPointWithNativeFallback({
        cursor: [32.1, 2.1],
        scale: 10,
        config,
        geometries: geoms,
        excludeVertex: { featureIndex: 1, partIndex: 0, vertexIndex: 0 },
      }, env);
      expect(holeSnap.snapped).toBe(true);
      expect(holeSnap.kind).toBe("vertex");
      expect(holeSnap.point).toEqual([32, 2]);
    }
  });

  it("handles non-finite cursor consistently between TS fallback and native addon", () => {
    const geoms: GeoJsonGeometry[] = [{ type: "Point", coordinates: [0, 0] }];
    const config = { enabled: true, endpoint: true, vertex: true, edge: true, tolerancePx: 12 };

    const cliRes = snapPointWithNativeFallback({ cursor: [Number.NaN, 0], scale: 10, config, geometries: geoms }, cliEnv);
    expect(cliRes.snapped).toBe(false);

    if (nativeAddon) {
      const rustRes = snapPointWithNativeFallback({ cursor: [Number.NaN, 0], scale: 10, config, geometries: geoms }, rustEnv);
      expect(rustRes.snapped).toBe(false);
    }
  });

  it("throws consistent finite-coordinate validation error for NaN GCPs between TS fallback and native addon", () => {
    const badGcps = [
      { id: "g1", pixelX: Number.NaN, pixelY: 0, mapX: 0, mapY: 0, enabled: true },
      { id: "g2", pixelX: 10, pixelY: 0, mapX: 10, mapY: 0, enabled: true },
      { id: "g3", pixelX: 0, pixelY: 10, mapX: 0, mapY: 10, enabled: true },
    ];
    expect(() => solveGeorefWithNativeFallback(badGcps, "affine", undefined, undefined, cliEnv)).toThrow(/无效坐标/);
    if (nativeAddon) {
      expect(() => solveGeorefWithNativeFallback(badGcps, "affine", undefined, undefined, rustEnv)).toThrow(/无效坐标/);
    }
  });

  it("matches Polynomial2 georeference and structural geometry validation between TS and Rust", () => {
    const gcps = [
      [0, 0], [100, 0], [200, 10], [10, 100], [110, 55], [195, 105], [60, 85],
    ].map(([u, v], i) => ({
      id: `p${i}`,
      pixelX: u!,
      pixelY: v!,
      mapX: 116.3 + 0.0004 * u! - 0.0001 * v! + 1e-7 * u! * u! - 5e-8 * u! * v!,
      mapY: 40.0 - 0.0001 * u! - 0.0004 * v! + 8e-8 * v! * v! + 3e-8 * u! * v!,
      enabled: true,
    }));

    const tsSol = solveGeoreference(gcps, "polynomial2", 200, 110);
    if (nativeAddon) {
      const rsSol = solveGeorefWithNativeFallback(gcps, "polynomial2", 200, 110, rustEnv);
      expect(Math.abs(tsSol.rmsError - rsSol.rmsError)).toBeLessThan(1e-12);
    }
    const mapped = pixelToMap(tsSol, 120, 45);
    const back = mapToPixel(tsSol, mapped[0], mapped[1]);
    expect(Math.hypot(back[0] - 120, back[1] - 45)).toBeLessThan(1e-6);

    // Degenerate / unclosed / tiny polygon parity
    const cases: Array<{ geom: GeoJsonGeometry; expected: "LineString" | "Polygon"; valid: boolean }> = [
      { geom: { type: "LineString", coordinates: [[5, 5], [5, 5]] }, expected: "LineString", valid: false },
      { geom: { type: "Polygon", coordinates: [[[0, 0], [1e-9, 0], [1e-9, 1e-9], [0, 1e-9], [0, 0]]] }, expected: "Polygon", valid: false },
      { geom: { type: "Polygon", coordinates: [[[0, 0], [10, 0], [10, 10], [0, 10]]] }, expected: "Polygon", valid: false },
    ];
    for (const c of cases) {
      expect(validateEditGeometry(c.geom, c.expected).valid).toBe(c.valid);
      if (nativeAddon) {
        expect(validateEditGeometryWithNativeFallback({ geometry: c.geom, expectedType: c.expected, useGeos: false }, rustEnv).valid).toBe(c.valid);
      }
    }
  });

  it("keeps SnapIndex latency bounded for 12,000 vertices / 10,000 segments", () => {
    const bigGeoms: GeoJsonGeometry[] = [];
    for (let i = 0; i < 2000; i += 1) {
      const x = (i % 100) * 10;
      const y = Math.floor(i / 100) * 10;
      bigGeoms.push({
        type: "Polygon",
        coordinates: [[[x, y], [x + 5, y], [x + 5, y + 5], [x + 2, y + 6], [x, y + 5], [x, y]]],
      });
    }
    const t0 = performance.now();
    const idx = SnapIndex.fromGeometries(bigGeoms);
    for (let k = 0; k < 50; k += 1) {
      const hit = idx.snap([502.1, 100.1], 10);
      expect(hit.snapped).toBe(true);
    }
    const elapsedMs = performance.now() - t0;
    expect(elapsedMs).toBeLessThan(1000);
  });
});
