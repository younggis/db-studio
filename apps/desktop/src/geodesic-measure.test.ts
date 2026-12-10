import { describe, expect, it } from "vitest";
import { lonLatToMercator } from "./basemap-store";
import {
  formatGeodesicArea,
  formatGeodesicDistance,
  geodesicPolygonAreaSqMeters,
  geodesicPolylineMeters,
  geodesicSegmentMeters,
} from "./geodesic-measure";

describe("geodesic-measure", () => {
  it("computes WGS-84 ellipsoidal distance along the equator accurately", () => {
    // 1 degree along the WGS-84 equator is 111,319.4908 m
    const d = geodesicSegmentMeters(0, 0, 1, 0);
    expect(d).toBeCloseTo(111319.49, 0);
  });

  it("computes Beijing to Shanghai geodesic distance (~1068 km)", () => {
    // Beijing (116.4074, 39.9042) to Shanghai (121.4737, 31.2304)
    const d = geodesicSegmentMeters(116.4074, 39.9042, 121.4737, 31.2304);
    expect(d).toBeGreaterThan(1_065_000);
    expect(d).toBeLessThan(1_071_000);
  });

  it("unprojects EPSG:3857 points so Mercator projection distortion is eliminated", () => {
    // At 60°N, Web Mercator stretches horizontal distances by 2x (sec 60° = 2).
    // Geodesic distance between (0, 60) and (1, 60) is ~55.8 km, NOT ~111.3 km.
    const p1 = lonLatToMercator(0, 60);
    const p2 = lonLatToMercator(1, 60);
    const d4326 = geodesicPolylineMeters([{ x: 0, y: 60 }, { x: 1, y: 60 }], "4326");
    const d3857 = geodesicPolylineMeters([p1, p2], "3857");
    expect(d3857).toBeCloseTo(d4326, 0);
    expect(d3857).toBeGreaterThan(55_500);
    expect(d3857).toBeLessThan(56_100);
  });

  it("computes WGS-84 ellipsoidal area for a 1° x 1° equatorial cell (~12,308 km²)", () => {
    const cell = [
      { x: 0, y: 0 },
      { x: 1, y: 0 },
      { x: 1, y: 1 },
      { x: 0, y: 1 },
    ];
    const area4326 = geodesicPolygonAreaSqMeters(cell, "4326");
    // Exact WGS-84 1°x1° equatorial cell area is ~12,308.778 km²
    expect(area4326 / 1_000_000).toBeCloseTo(12308.78, 0);

    const mercCell = cell.map((p) => lonLatToMercator(p.x, p.y));
    const area3857 = geodesicPolygonAreaSqMeters(mercCell, "3857");
    expect(area3857 / 1_000_000).toBeCloseTo(area4326 / 1_000_000, 1);
  });

  it("formats distances and areas in m/km and m²/km²", () => {
    expect(formatGeodesicDistance(425.678)).toBe("425.68 m");
    expect(formatGeodesicDistance(12345.6)).toBe("12.346 km");
    expect(formatGeodesicArea(8500.25)).toBe("8,500.25 m²");
    expect(formatGeodesicArea(2_500_000)).toBe("2.5 km²");
  });
});
