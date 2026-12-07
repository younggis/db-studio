import { describe, expect, it } from "vitest";
import {
  createSpatialPreviewValue,
  isSpatialPreviewValue,
  parseWkbDataView,
  parseWktGeometry,
} from "./spatial-preview.js";

function makeLargeWktPolygon(vertexCount: number): string {
  const coords: string[] = [];
  for (let i = 0; i < vertexCount; i += 1) {
    const angle = (i / vertexCount) * Math.PI * 2;
    const x = (104 + Math.cos(angle)).toFixed(6);
    const y = (30 + Math.sin(angle)).toFixed(6);
    coords.push(`${x} ${y}`);
  }
  coords.push(coords[0]!);
  return `SRID=4326;POLYGON ((${coords.join(", ")}))`;
}

function makeLargeWkbPolygonHex(vertexCount: number): string {
  const ringCount = vertexCount + 1;
  const buf = new ArrayBuffer(1 + 4 + 4 + 4 + 4 + ringCount * 16);
  const view = new DataView(buf);
  let offset = 0;
  view.setUint8(offset, 1); offset += 1; // little-endian
  view.setUint32(offset, 0x20000003, true); offset += 4; // EWKB Polygon + SRID
  view.setInt32(offset, 4326, true); offset += 4;
  view.setUint32(offset, 1, true); offset += 4; // 1 ring
  view.setUint32(offset, ringCount, true); offset += 4;
  for (let i = 0; i < ringCount; i += 1) {
    const angle = ((i % vertexCount) / vertexCount) * Math.PI * 2;
    view.setFloat64(offset, 104 + Math.cos(angle), true); offset += 8;
    view.setFloat64(offset, 30 + Math.sin(angle), true); offset += 8;
  }
  return Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");
}

describe("spatial-preview", () => {
  it("parses and downsamples large EWKT polygons into SpatialPreviewValue", () => {
    const wkt = makeLargeWktPolygon(4_000);
    expect(wkt.length).toBeGreaterThan(64 * 1024);
    const preview = createSpatialPreviewValue(wkt, 256);
    expect(isSpatialPreviewValue(preview)).toBe(true);
    expect(preview!.geometryType).toBe("Polygon");
    expect(preview!.srid).toBe(4326);
    expect(preview!.sourceFormat).toBe("wkt");
    expect(preview!.wktExcerpt).toContain("POLYGON");
    const ring = (preview!.geometry.coordinates as number[][][])[0]!;
    expect(ring.length).toBeLessThanOrEqual(256);
    expect(ring.length).toBeGreaterThanOrEqual(4);
    expect(ring[0]).toEqual(ring[ring.length - 1]);
  });

  it("parses and downsamples large EWKB hex polygons into SpatialPreviewValue", () => {
    const hex = makeLargeWkbPolygonHex(3_000);
    expect(hex.length).toBeGreaterThan(64 * 1024);
    const preview = createSpatialPreviewValue(hex, 256);
    expect(isSpatialPreviewValue(preview)).toBe(true);
    expect(preview!.geometryType).toBe("Polygon");
    expect(preview!.srid).toBe(4326);
    expect(preview!.sourceFormat).toBe("wkb");
    const ring = (preview!.geometry.coordinates as number[][][])[0]!;
    expect(ring.length).toBeLessThanOrEqual(256);
    expect(ring.length).toBeGreaterThanOrEqual(4);
  });

  it("returns undefined for non-spatial large strings", () => {
    expect(createSpatialPreviewValue("x".repeat(20_000), 256)).toBeUndefined();
    expect(parseWktGeometry("not a geometry")).toBeUndefined();
    expect(parseWkbDataView("not hex")).toBeUndefined();
  });
});
