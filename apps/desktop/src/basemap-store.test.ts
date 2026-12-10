import { describe, expect, it } from "vitest";
import {
  BASEMAP_EXAMPLES,
  computeVisibleXyzTiles,
  detectMapCrsKind,
  formatXyzTileUrl,
  lonLatToMercator,
  mercatorToLonLat,
  validateXyzUrlTemplate,
  type BasemapLayerConfig,
} from "./basemap-store";

describe("basemap-store Web Mercator & Google XYZ tiling", () => {
  it("round-trips WGS84 lon/lat and EPSG:3857 Web Mercator accurately", () => {
    const m = lonLatToMercator(104.0668, 30.5728); // Chengdu
    expect(m.x).toBeCloseTo(11584663.18, 1);
    expect(m.y).toBeCloseTo(3577392.49, 1);
    const ll = mercatorToLonLat(m.x, m.y);
    expect(ll.lon).toBeCloseTo(104.0668, 5);
    expect(ll.lat).toBeCloseTo(30.5728, 5);
  });

  it("validates XYZ tile URL templates and formats subdomains", () => {
    expect(validateXyzUrlTemplate(BASEMAP_EXAMPLES[0]!.urlTemplate)).toBeNull();
    expect(validateXyzUrlTemplate("ftp://example.com/{z}/{x}/{y}.png")).toContain("http");
    expect(validateXyzUrlTemplate("https://tile.openstreetmap.org/{z}/{x}.png")).toContain("{y}");

    const cfg: BasemapLayerConfig = {
      id: "osm",
      name: "OSM",
      urlTemplate: "https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png",
      subdomains: "a,b,c",
      enabled: true,
    };
    expect(formatXyzTileUrl(cfg, 5, 25, 13)).toBe("https://c.tile.openstreetmap.org/5/25/13.png");
  });

  it("detects 4326, 3857, and non-matching CRS cleanly", () => {
    expect(detectMapCrsKind({ srid: 4326 })).toBe("4326");
    expect(detectMapCrsKind({ srid: 3857 })).toBe("3857");
    expect(detectMapCrsKind({ crsText: "EPSG:4490" })).toBe("4326");
    expect(detectMapCrsKind({ crsText: "EPSG:3857" })).toBe("3857");
    expect(detectMapCrsKind({ bounds: { minX: 100, minY: 28, maxX: 108, maxY: 34 } })).toBe("4326");
    expect(detectMapCrsKind({ srid: 4544 })).toBe("other");
  });

  it("computes Google XYZ tiles covering the viewport in Web Mercator", () => {
    const cfg: BasemapLayerConfig = {
      id: "osm",
      name: "OSM",
      urlTemplate: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
      minZoom: 0,
      maxZoom: 19,
      enabled: true,
    };
    const sw = lonLatToMercator(103.5, 30.2);
    const ne = lonLatToMercator(104.5, 31.0);
    const tiles = computeVisibleXyzTiles(cfg, { minX: sw.x, minY: sw.y, maxX: ne.x, maxY: ne.y }, 800, 600);
    expect(tiles.length).toBeGreaterThan(0);
    expect(tiles.length).toBeLessThanOrEqual(96);
    expect(tiles[0]!.url).toMatch(/^https:\/\/tile\.openstreetmap\.org\/\d+\/\d+\/\d+\.png$/);
    // Google XYZ north-to-south ordering: maxMy > minMy
    expect(tiles[0]!.maxMy).toBeGreaterThan(tiles[0]!.minMy);
  });
});
