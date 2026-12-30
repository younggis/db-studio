import { describe, expect, it } from "vitest";
import { isEmptyWkbBrowser, parseWkbBrowser } from "./wkb-browser";

function lineStringWkb(count: number): Uint8Array {
  const bytes = new Uint8Array(9 + count * 16);
  const view = new DataView(bytes.buffer);
  view.setUint8(0, 1);
  view.setUint32(1, 2, true);
  view.setUint32(5, count, true);
  for (let index = 0; index < count; index += 1) {
    view.setFloat64(9 + index * 16, index, true);
    view.setFloat64(17 + index * 16, index % 7, true);
  }
  return bytes;
}

function polygonWkb(count: number): Uint8Array {
  const bytes = new Uint8Array(13 + count * 16);
  const view = new DataView(bytes.buffer);
  view.setUint8(0, 1);
  view.setUint32(1, 3, true);
  view.setUint32(5, 1, true);
  view.setUint32(9, count, true);
  for (let index = 0; index < count; index += 1) {
    const closedIndex = index === count - 1 ? 0 : index;
    view.setFloat64(13 + index * 16, closedIndex, true);
    view.setFloat64(21 + index * 16, closedIndex % 5, true);
  }
  return bytes;
}

function polygonWithHolesWkb(): Uint8Array {
  const rings = [1_000, 5, 5];
  const byteLength = 9 + rings.reduce((total, count) => total + 4 + count * 16, 0);
  const bytes = new Uint8Array(byteLength);
  const view = new DataView(bytes.buffer);
  view.setUint8(0, 1);
  view.setUint32(1, 3, true);
  view.setUint32(5, rings.length, true);
  let offset = 9;
  for (const count of rings) {
    view.setUint32(offset, count, true);
    offset += 4;
    for (let index = 0; index < count; index += 1) {
      const closedIndex = index === count - 1 ? 0 : index;
      view.setFloat64(offset, closedIndex, true);
      view.setFloat64(offset + 8, closedIndex % 7, true);
      offset += 16;
    }
  }
  return bytes;
}

function multiPolygonWkb(count: number): Uint8Array {
  const pointsPerRing = 5;
  const polygonBytes = 13 + pointsPerRing * 16;
  const bytes = new Uint8Array(9 + count * polygonBytes);
  const view = new DataView(bytes.buffer);
  view.setUint8(0, 1);
  view.setUint32(1, 6, true);
  view.setUint32(5, count, true);
  let offset = 9;
  for (let polygon = 0; polygon < count; polygon += 1) {
    view.setUint8(offset, 1);
    view.setUint32(offset + 1, 3, true);
    view.setUint32(offset + 5, 1, true);
    view.setUint32(offset + 9, pointsPerRing, true);
    offset += 13;
    for (let point = 0; point < pointsPerRing; point += 1) {
      const x = point === pointsPerRing - 1 ? 0 : point;
      view.setFloat64(offset, polygon * 100 + x, true);
      view.setFloat64(offset + 8, point === pointsPerRing - 1 ? 0 : point % 3, true);
      offset += 16;
    }
  }
  return bytes;
}

describe("browser WKB preview vertex budget", () => {
  it("samples a long line while preserving its endpoints", () => {
    const parsed = parseWkbBrowser(lineStringWkb(100), { maxVertices: 10 });
    const coordinates = parsed?.geometry.coordinates as number[][];
    expect(coordinates).toHaveLength(10);
    expect(coordinates[0]).toEqual([0, 0]);
    expect(coordinates.at(-1)).toEqual([99, 1]);
    expect(parsed?.truncated).toBe(true);
  });

  it("preserves the closing coordinate while simplifying a large polygon ring", () => {
    const parsed = parseWkbBrowser(polygonWkb(1_000), { maxVertices: 12 });
    const rings = parsed?.geometry.coordinates as number[][][];
    expect(rings[0]).toHaveLength(12);
    expect(rings[0]?.[0]).toEqual(rings[0]?.at(-1));
    expect(parsed?.truncated).toBe(true);
  });

  it("reserves enough vertices for polygon holes when simplifying the exterior ring", () => {
    const parsed = parseWkbBrowser(polygonWithHolesWkb(), { maxVertices: 12 });
    const rings = parsed?.geometry.coordinates as number[][][];
    expect(rings).toHaveLength(3);
    expect(rings.map((ring) => ring.length)).toEqual([4, 4, 4]);
  });

  it("samples multipart polygon components across the geometry instead of keeping only the first parts", () => {
    const parsed = parseWkbBrowser(multiPolygonWkb(10), { maxVertices: 12 });
    const polygons = parsed?.geometry.coordinates as number[][][][];
    expect(polygons).toHaveLength(3);
    expect(polygons.map((polygon) => polygon[0]?.[0]?.[0])).toEqual([0, 500, 900]);
    expect(parsed?.truncated).toBe(true);
  });

  it("detects empty EWKB geometries such as POLYGON EMPTY", () => {
    expect(isEmptyWkbBrowser("0103000020E610000000000000")).toBe(true);
    expect(isEmptyWkbBrowser("010300000000000000")).toBe(true);
    expect(isEmptyWkbBrowser(polygonWkb(5))).toBe(false);
    expect(isEmptyWkbBrowser("hello")).toBe(false);
  });

  it("parses SQL Server CLR geography/geometry binary (MS-SSCLRT) hex strings including SRID=0 polygons", () => {
    const parsed = parseWkbBrowser("0xe6100000010ccdcccccccc0c3e403333333333435a40");
    expect(parsed?.srid).toBe(4326);
    expect(parsed?.geometry.type).toBe("Point");
    const coords = parsed?.geometry.coordinates as [number, number];
    expect(coords[0]).toBeCloseTo(105.05, 5);
    expect(coords[1]).toBeCloseTo(30.05, 5);

    // SQL Server CLR Polygon with SRID=0 (0x00000000 01 04 05000000 ...) must NOT be
    // hijacked as Big-Endian OGC WKB Point(0, 0).
    const srid0Poly = new Uint8Array(4 + 1 + 1 + 4 + 5 * 16 + 4 + 5 + 4 + 9);
    const dv = new DataView(srid0Poly.buffer);
    dv.setInt32(0, 0, true); // SRID = 0
    dv.setUint8(4, 1); // version = 1
    dv.setUint8(5, 0x04); // IsValid
    dv.setUint32(6, 5, true); // 5 points
    const pts: Array<[number, number]> = [[104, 30], [104.1, 30], [104.1, 30.1], [104, 30.1], [104, 30]];
    let off = 10;
    for (const [x, y] of pts) {
      dv.setFloat64(off, x, true);
      dv.setFloat64(off + 8, y, true);
      off += 16;
    }
    dv.setUint32(off, 1, true); off += 4; // 1 figure
    dv.setUint8(off, 2); dv.setUint32(off + 1, 0, true); off += 5; // exterior ring @ 0
    dv.setUint32(off, 1, true); off += 4; // 1 shape
    dv.setInt32(off, -1, true); dv.setInt32(off + 4, 0, true); dv.setUint8(off + 8, 3); // Polygon
    const parsedSrid0 = parseWkbBrowser(srid0Poly);
    expect(parsedSrid0?.srid).toBe(0);
    expect(parsedSrid0?.geometry.type).toBe("Polygon");
    const ring = (parsedSrid0?.geometry.coordinates as number[][][])[0]!;
    expect(ring).toHaveLength(5);
    expect(ring[0]![0]).toBeCloseTo(104, 5);
    expect(ring[0]![1]).toBeCloseTo(30, 5);
  });

  it("parses MySQL/MariaDB 4-byte SRID-prefixed WKB hex strings", () => {
    const mysqlPolygonHex = "0xe6100000010300000001000000050000000000000000405a400000000000003e406666666666465a400000000000003e406666666666465a409a99999999193e400000000000405a409a99999999193e400000000000405a400000000000003e40";
    const parsed = parseWkbBrowser(mysqlPolygonHex);
    expect(parsed?.srid).toBe(4326);
    expect(parsed?.geometry.type).toBe("Polygon");
    const rings = parsed?.geometry.coordinates as number[][][];
    expect(rings[0]).toHaveLength(5);
  });
});
