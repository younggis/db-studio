import { describe, expect, it } from "vitest";
import {
  boundsOfPreviewShapes,
  buildPreviewShapes,
  createPreviewProjection,
  identifyPreviewFeature,
  translatePreviewExtent,
  zoomPreviewExtent,
} from "./gis-preview-geometry";

describe("GIS exchange preview geometry", () => {
  it("keeps map geometry associated with its preview row", () => {
    const { shapes, truncated } = buildPreviewShapes([
      { geometry: { type: "Point", coordinates: [1, 2] } },
      { geometry: { type: "LineString", coordinates: [[0, 0], [3, 3]] } },
    ]);

    expect(truncated).toBe(false);
    expect(shapes.map((shape) => shape.featureIndex)).toEqual([0, 1]);
    expect(boundsOfPreviewShapes(shapes)).toMatchObject({ minX: -0.18, minY: -0.18, maxX: 3.18, maxY: 3.18 });
  });

  it("keeps a one-hundred-thousand point layer within the map preview vertex budget", () => {
    const { shapes, truncated } = buildPreviewShapes(Array.from({ length: 100_000 }, (_, index) => ({
      geometry: { type: "Point", coordinates: [index, index % 97] },
    })));

    expect(shapes).toHaveLength(100_000);
    expect(truncated).toBe(false);
  });

  it("identifies polygon interiors while respecting holes", () => {
    const { shapes } = buildPreviewShapes([{
      geometry: {
        type: "Polygon",
        coordinates: [
          [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]],
          [[4, 4], [6, 4], [6, 6], [4, 6], [4, 4]],
        ],
      },
    }]);
    const extent = boundsOfPreviewShapes(shapes)!;
    const projection = createPreviewProjection(extent);

    expect(identifyPreviewFeature(projection.toSvg({ x: 2, y: 2 }), shapes, projection)).toBe(0);
    expect(identifyPreviewFeature(projection.toSvg({ x: 5, y: 5 }), shapes, projection)).toBeNull();
  });

  it("zooms around an anchor and pans in map coordinates", () => {
    const extent = { minX: 0, minY: 0, maxX: 10, maxY: 10 };
    expect(zoomPreviewExtent(extent, extent, 0.5, { x: 2, y: 2 })).toEqual({ minX: 1, minY: 1, maxX: 6, maxY: 6 });
    expect(translatePreviewExtent(extent, 10, 6, 2)).toEqual({ minX: -5, minY: 3, maxX: 5, maxY: 13 });
  });
});
