import { describe, expect, it } from "vitest";
import {
  createMvtPreviewValue,
  extractTileZxyFromSql,
  isMvtPreviewValue,
  mvtCoordToMercator,
  parseMvtTile,
  projectMvtGeometry,
} from "./mvt.js";

function encodeVarint(n: number): number[] {
  const out: number[] = [];
  let v = n >>> 0;
  while (v >= 0x80) {
    out.push((v & 0x7f) | 0x80);
    v >>>= 7;
  }
  out.push(v);
  return out;
}

function zigzag(n: number): number {
  return ((n << 1) ^ (n >> 31)) >>> 0;
}

function encodeFieldBytes(field: number, data: number[]): number[] {
  return [...encodeVarint((field << 3) | 2), ...encodeVarint(data.length), ...data];
}

function encodeFieldVarint(field: number, value: number): number[] {
  return [...encodeVarint((field << 3) | 0), ...encodeVarint(value)];
}

function encodeString(str: string): number[] {
  return Array.from(new TextEncoder().encode(str));
}

function encodePacked(values: number[]): number[] {
  return values.flatMap(encodeVarint);
}

/** Build a valid MVT v2.1 tile containing one LineString and one Point feature. */
function buildSampleMvtTile(): Uint8Array {
  // Feature 1: LineString (10,20) -> (110,120), property name="S217"
  const lineGeom = [
    (1 << 3) | 1, zigzag(10), zigzag(20),
    (1 << 3) | 2, zigzag(100), zigzag(100),
  ];
  const feat1 = [
    ...encodeFieldVarint(1, 101),
    ...encodeFieldBytes(2, encodePacked([0, 0])), // key[0] -> value[0]
    ...encodeFieldVarint(3, 2), // LINESTRING
    ...encodeFieldBytes(4, encodePacked(lineGeom)),
  ];

  // Feature 2: Point (500, 600), property name="S217"
  const pointGeom = [(1 << 3) | 1, zigzag(500), zigzag(600)];
  const feat2 = [
    ...encodeFieldVarint(1, 102),
    ...encodeFieldBytes(2, encodePacked([0, 0])),
    ...encodeFieldVarint(3, 1), // POINT
    ...encodeFieldBytes(4, encodePacked(pointGeom)),
  ];

  const val0 = encodeFieldBytes(1, encodeString("S217"));
  const layer = [
    ...encodeFieldVarint(15, 2), // version = 2
    ...encodeFieldBytes(1, encodeString("roads")), // name
    ...encodeFieldBytes(2, feat1),
    ...encodeFieldBytes(2, feat2),
    ...encodeFieldBytes(3, encodeString("name")), // keys[0]
    ...encodeFieldBytes(4, val0), // values[0]
    ...encodeFieldVarint(5, 4096), // extent
  ];

  return Uint8Array.from(encodeFieldBytes(3, layer));
}

describe("MVT v2.1 decoder and projection", () => {
  it("decodes MVT layers, geometries, and properties cleanly", () => {
    const bytes = buildSampleMvtTile();
    const decoded = parseMvtTile(bytes);
    expect(decoded).toBeDefined();
    expect(decoded?.layers).toHaveLength(1);
    expect(decoded?.layers[0]?.name).toBe("roads");
    expect(decoded?.featureCount).toBe(2);
    expect(decoded?.layers[0]?.features[0]).toMatchObject({
      id: 101,
      layer: "roads",
      properties: { name: "S217" },
      geometry: { type: "LineString", coordinates: [[10, 20], [110, 120]] },
    });
    expect(decoded?.layers[0]?.features[1]).toMatchObject({
      id: 102,
      geometry: { type: "Point", coordinates: [500, 600] },
    });

    const preview = createMvtPreviewValue(bytes);
    expect(isMvtPreviewValue(preview)).toBe(true);
    expect(preview?.layers).toEqual(["roads"]);
    expect(parseMvtTile(preview)?.featureCount).toBe(2);
  });

  it("rejects non-MVT binary payloads such as PNG and WKB", () => {
    expect(parseMvtTile(Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))).toBeUndefined();
    expect(parseMvtTile("0103000020E610000000000000")).toBeUndefined();
    expect(parseMvtTile("not-a-tile")).toBeUndefined();
  });

  it("projects MVT tile-local coordinates to Y-up local or Web Mercator EPSG:3857", () => {
    const [mx, my] = mvtCoordToMercator(2048, 2048, 4096, 0, 0, 0);
    expect(mx).toBeCloseTo(0, 4);
    expect(my).toBeCloseTo(0, 4);

    const local = projectMvtGeometry({ type: "Point", coordinates: [100, 100] }, 4096);
    expect(local).toEqual({ type: "Point", coordinates: [100, 3996] });
  });

  it("extracts constant ST_TileEnvelope(z, x, y) coordinates from SQL", () => {
    expect(extractTileZxyFromSql("SELECT ST_AsMVT(q, 'roads') FROM (SELECT ST_AsMVTGeom(geom, ST_TileEnvelope(12, 3234, 1680)) FROM roads) q"))
      .toEqual({ z: 12, x: 3234, y: 1680 });
    expect(extractTileZxyFromSql("SELECT ST_AsMVTGeom(geom, ST_TileEnvelope($1, $2, $3))")).toBeUndefined();
  });
});
