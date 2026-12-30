import { describe, expect, it } from "vitest";
import {
  basemapToTileUrls,
  buildGeoJsonFeatureCollection,
  computeGeoJsonBounds,
  geometryToWgs84,
  mergeBounds,
} from "./maplibre-helpers";

describe("maplibre-helpers", () => {
  it("expands {s} subdomains into tile url templates", () => {
    const urls = basemapToTileUrls({
      id: "bm-1",
      name: "AutoNavi",
      urlTemplate: "https://webrd0{s}.is.autonavi.com/tile/{z}/{x}/{y}.png",
      subdomains: "1,2,3,4",
      enabled: true,
    });
    expect(urls).toEqual([
      "https://webrd01.is.autonavi.com/tile/{z}/{x}/{y}.png",
      "https://webrd02.is.autonavi.com/tile/{z}/{x}/{y}.png",
      "https://webrd03.is.autonavi.com/tile/{z}/{x}/{y}.png",
      "https://webrd04.is.autonavi.com/tile/{z}/{x}/{y}.png",
    ]);
  });

  it("keeps single url templates unchanged when no {s} placeholder", () => {
    const urls = basemapToTileUrls({
      id: "osm",
      name: "OSM",
      urlTemplate: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
      enabled: true,
    });
    expect(urls).toEqual(["https://tile.openstreetmap.org/{z}/{x}/{y}.png"]);
  });

  it("reprojects EPSG:3857 point coordinates to WGS84 lon/lat", () => {
    const geom = geometryToWgs84({ type: "Point", coordinates: [0, 0] }, "3857") as {
      type: string;
      coordinates: number[];
    };
    expect(geom.type).toBe("Point");
    expect(geom.coordinates[0]).toBeCloseTo(0, 5);
    expect(geom.coordinates[1]).toBeCloseTo(0, 5);
  });

  it("builds FeatureCollection with stable __wb_idx property", () => {
    const fc = buildGeoJsonFeatureCollection(
      [
        { geometry: { type: "Point", coordinates: [116.4, 39.9] }, properties: { name: "Beijing" } },
        { geometry: { type: "Point", coordinates: [121.5, 31.2] }, properties: { name: "Shanghai" } },
      ],
      "4326",
    );
    expect(fc.type).toBe("FeatureCollection");
    expect(fc.features).toHaveLength(2);
    expect(fc.features[0]?.properties?.__wb_idx).toBe(0);
    expect(fc.features[1]?.properties?.__wb_idx).toBe(1);
    const bounds = computeGeoJsonBounds(fc.features);
    expect(bounds).toEqual([
      [116.4, 31.2],
      [121.5, 39.9],
    ]);
  });

  it("ignores isolated Null Island (0, 0) outliers when real features exist", () => {
    const bounds = computeGeoJsonBounds([
      { geometry: { type: "Point", coordinates: [0, 0] } },
      { geometry: { type: "Point", coordinates: [104.06, 30.67] } },
      { geometry: { type: "Point", coordinates: [105.05, 30.05] } },
    ]);
    expect(bounds).toEqual([
      [104.06, 30.05],
      [105.05, 30.67],
    ]);

    // Still fits (0, 0) when all features are at (0, 0)
    expect(computeGeoJsonBounds([{ geometry: { type: "Point", coordinates: [0, 0] } }])).toEqual([
      [0, 0],
      [0, 0],
    ]);
  });

  it("merges multiple layer bounds accurately", () => {
    expect(
      mergeBounds([
        [[110, 30], [115, 35]],
        null,
        [[112, 28], [120, 40]],
      ]),
    ).toEqual([
      [110, 28],
      [120, 40],
    ]);
  });
});
