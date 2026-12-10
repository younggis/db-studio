// Browser- and Node-safe Mapbox Vector Tile (MVT v2.1) protobuf decoder and
// tile-to-Web-Mercator (EPSG:3857) projection helpers.

import type { GeoJSONGeometry } from "./index.js";

const WEB_MERCATOR_HALF_WORLD = 20037508.342789244;

export interface MvtDecodedFeature {
  id?: number | string;
  layer: string;
  extent: number;
  geometry: GeoJSONGeometry;
  properties: Record<string, string | number | boolean>;
}

export interface MvtDecodedLayer {
  name: string;
  version: number;
  extent: number;
  features: MvtDecodedFeature[];
}

export interface MvtDecodedTile {
  layers: MvtDecodedLayer[];
  featureCount: number;
}

export interface MvtPreviewValue {
  __dbStudioMvtPreview: true;
  base64: string;
  byteLength: number;
  layerCount: number;
  featureCount: number;
  layers: string[];
  summary: string;
}

export function isMvtPreviewValue(value: unknown): value is MvtPreviewValue {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<MvtPreviewValue>;
  return candidate.__dbStudioMvtPreview === true
    && typeof candidate.base64 === "string"
    && Array.isArray(candidate.layers);
}

export function extractMvtBytes(value: unknown): Uint8Array | undefined {
  if (isMvtPreviewValue(value)) {
    return base64ToBytes(value.base64);
  }
  if (value instanceof Uint8Array) {
    return value.byteLength >= 4 ? value : undefined;
  }
  if (value && typeof value === "object") {
    const wrapped = value as { type?: string; data?: unknown };
    if (wrapped.type === "Buffer" && Array.isArray(wrapped.data) && wrapped.data.length >= 4) {
      return Uint8Array.from(wrapped.data as number[]);
    }
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    const hex = trimmed.startsWith("\\x") || trimmed.startsWith("0x") || trimmed.startsWith("0X")
      ? trimmed.slice(2)
      : trimmed;
    if (hex.length >= 8 && hex.length % 2 === 0 && /^[0-9a-fA-F]+$/.test(hex)) {
      // Quick reject: WKB always starts with 00 or 01 followed by geometry type;
      // MVT protobuf top-level Layer field is tag 3 wire-type 2 => 0x1a (26).
      if (!hex.toLowerCase().startsWith("1a")) return undefined;
      const bytes = new Uint8Array(hex.length / 2);
      for (let i = 0; i < bytes.length; i += 1) {
        bytes[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
      }
      return bytes;
    }
  }
  return undefined;
}

export function bytesToBase64(bytes: Uint8Array): string {
  if (typeof Buffer !== "undefined") {
    return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64");
  }
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export function base64ToBytes(base64: string): Uint8Array | undefined {
  try {
    if (typeof Buffer !== "undefined") {
      const buf = Buffer.from(base64, "base64");
      return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
    }
    const binary = atob(base64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return bytes;
  } catch {
    return undefined;
  }
}

class ProtobufReader {
  readonly view: DataView;
  pos: number;
  readonly end: number;

  constructor(readonly bytes: Uint8Array, start = 0, end = bytes.byteLength) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.pos = start;
    this.end = end;
  }

  readVarint(): number {
    let result = 0;
    let shift = 0;
    while (this.pos < this.end) {
      const byte = this.bytes[this.pos++]!;
      if (shift < 35) {
        result += (byte & 0x7f) * (2 ** shift);
      } else {
        result += (byte & 0x7f) * (2 ** shift);
      }
      if ((byte & 0x80) === 0) return result;
      shift += 7;
      if (shift > 63) throw new Error("Varint overflow");
    }
    throw new Error("Truncated varint");
  }

  readSVarint(): number {
    const n = this.readVarint();
    return (n % 2 === 1) ? -(Math.floor(n / 2) + 1) : Math.floor(n / 2);
  }

  readFloat(): number {
    if (this.pos + 4 > this.end) throw new Error("Truncated float");
    const v = this.view.getFloat32(this.pos, true);
    this.pos += 4;
    return v;
  }

  readDouble(): number {
    if (this.pos + 8 > this.end) throw new Error("Truncated double");
    const v = this.view.getFloat64(this.pos, true);
    this.pos += 8;
    return v;
  }

  readString(): string {
    const len = this.readVarint();
    if (len < 0 || this.pos + len > this.end) throw new Error("Truncated string");
    const slice = this.bytes.subarray(this.pos, this.pos + len);
    this.pos += len;
    return new TextDecoder("utf-8", { fatal: false }).decode(slice);
  }

  readPackedVarints(): number[] {
    const len = this.readVarint();
    const limit = this.pos + len;
    if (len < 0 || limit > this.end) throw new Error("Truncated packed varints");
    const out: number[] = [];
    while (this.pos < limit) out.push(this.readVarint());
    return out;
  }

  skip(wireType: number): void {
    switch (wireType) {
      case 0:
        this.readVarint();
        return;
      case 1:
        this.pos += 8;
        if (this.pos > this.end) throw new Error("Truncated fixed64");
        return;
      case 2: {
        const len = this.readVarint();
        this.pos += len;
        if (len < 0 || this.pos > this.end) throw new Error("Truncated length-delimited");
        return;
      }
      case 5:
        this.pos += 4;
        if (this.pos > this.end) throw new Error("Truncated fixed32");
        return;
      default:
        throw new Error(`Unsupported wire type ${wireType}`);
    }
  }
}

function zigzag32(n: number): number {
  return (n >>> 1) ^ -(n & 1);
}

function signedRingArea(ring: number[][]): number {
  let area = 0;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    area += (ring[j]![0]! - ring[i]![0]!) * (ring[j]![1]! + ring[i]![1]!);
  }
  return area;
}

function decodeMvtGeometry(geomType: number, cmds: number[]): GeoJSONGeometry | undefined {
  if (geomType !== 1 && geomType !== 2 && geomType !== 3) return undefined;
  let x = 0;
  let y = 0;
  let i = 0;
  const lines: number[][][] = [];
  let current: number[][] | null = null;

  while (i < cmds.length) {
    const cmdInt = cmds[i++]!;
    const cmd = cmdInt & 0x7;
    const count = cmdInt >>> 3;
    if (cmd === 1) {
      // MoveTo
      for (let k = 0; k < count; k += 1) {
        if (i + 1 >= cmds.length) return undefined;
        x += zigzag32(cmds[i++]!);
        y += zigzag32(cmds[i++]!);
        if (geomType === 1) {
          lines.push([[x, y]]);
        } else {
          if (current && current.length > 0) lines.push(current);
          current = [[x, y]];
        }
      }
    } else if (cmd === 2) {
      // LineTo
      if (!current) current = [];
      for (let k = 0; k < count; k += 1) {
        if (i + 1 >= cmds.length) return undefined;
        x += zigzag32(cmds[i++]!);
        y += zigzag32(cmds[i++]!);
        current.push([x, y]);
      }
    } else if (cmd === 7) {
      // ClosePath
      if (current && current.length > 0) {
        const first = current[0]!;
        const last = current[current.length - 1]!;
        if (first[0] !== last[0] || first[1] !== last[1]) {
          current.push([first[0]!, first[1]!]);
        }
      }
    } else {
      return undefined;
    }
  }
  if (current && current.length > 0) lines.push(current);
  if (lines.length === 0) return undefined;

  if (geomType === 1) {
    const pts = lines.map((l) => l[0]!);
    return pts.length === 1
      ? { type: "Point", coordinates: pts[0]! }
      : { type: "MultiPoint", coordinates: pts };
  }
  if (geomType === 2) {
    return lines.length === 1
      ? { type: "LineString", coordinates: lines[0]! }
      : { type: "MultiLineString", coordinates: lines };
  }

  // Polygon (MVT uses shoelace winding in Y-down space: positive signed area = exterior ring, negative = hole)
  const polygons: number[][][][] = [];
  for (const ring of lines) {
    if (ring.length < 4) continue;
    const area = signedRingArea(ring);
    if (area === 0) continue;
    if (area > 0 || polygons.length === 0) {
      polygons.push([ring]);
    } else {
      polygons[polygons.length - 1]!.push(ring);
    }
  }
  if (polygons.length === 0) return undefined;
  return polygons.length === 1
    ? { type: "Polygon", coordinates: polygons[0]! }
    : { type: "MultiPolygon", coordinates: polygons };
}

function readMvtValue(reader: ProtobufReader, end: number): string | number | boolean {
  let result: string | number | boolean = "";
  while (reader.pos < end) {
    const tag = reader.readVarint();
    const field = tag >>> 3;
    const wire = tag & 0x7;
    if (field === 1 && wire === 2) result = reader.readString();
    else if (field === 2 && wire === 5) result = reader.readFloat();
    else if (field === 3 && wire === 1) result = reader.readDouble();
    else if (field === 4 && wire === 0) result = reader.readVarint();
    else if (field === 5 && wire === 0) result = reader.readVarint();
    else if (field === 6 && wire === 0) result = reader.readSVarint();
    else if (field === 7 && wire === 0) result = reader.readVarint() !== 0;
    else reader.skip(wire);
  }
  return result;
}

function readMvtLayer(bytes: Uint8Array, start: number, end: number): MvtDecodedLayer | undefined {
  const reader = new ProtobufReader(bytes, start, end);
  let name = "";
  let version = 1;
  let extent = 4096;
  const keys: string[] = [];
  const values: Array<string | number | boolean> = [];
  const rawFeatures: Array<{ start: number; end: number }> = [];

  while (reader.pos < end) {
    const tag = reader.readVarint();
    const field = tag >>> 3;
    const wire = tag & 0x7;
    if (field === 1 && wire === 2) {
      name = reader.readString();
    } else if (field === 2 && wire === 2) {
      const len = reader.readVarint();
      const fEnd = reader.pos + len;
      if (len < 0 || fEnd > end) return undefined;
      rawFeatures.push({ start: reader.pos, end: fEnd });
      reader.pos = fEnd;
    } else if (field === 3 && wire === 2) {
      keys.push(reader.readString());
    } else if (field === 4 && wire === 2) {
      const len = reader.readVarint();
      const vEnd = reader.pos + len;
      if (len < 0 || vEnd > end) return undefined;
      values.push(readMvtValue(reader, vEnd));
      reader.pos = vEnd;
    } else if (field === 5 && wire === 0) {
      extent = reader.readVarint();
    } else if (field === 15 && wire === 0) {
      version = reader.readVarint();
    } else {
      reader.skip(wire);
    }
  }

  if (!name || extent <= 0 || extent > 65536 || (version !== 1 && version !== 2)) {
    return undefined;
  }

  const features: MvtDecodedFeature[] = [];
  for (const slice of rawFeatures) {
    const fr = new ProtobufReader(bytes, slice.start, slice.end);
    let id: number | undefined;
    let geomType = 0;
    let tags: number[] = [];
    let geomCmds: number[] = [];
    while (fr.pos < slice.end) {
      const tag = fr.readVarint();
      const field = tag >>> 3;
      const wire = tag & 0x7;
      if (field === 1 && wire === 0) id = fr.readVarint();
      else if (field === 2 && wire === 2) tags = fr.readPackedVarints();
      else if (field === 3 && wire === 0) geomType = fr.readVarint();
      else if (field === 4 && wire === 2) geomCmds = fr.readPackedVarints();
      else fr.skip(wire);
    }
    const geometry = decodeMvtGeometry(geomType, geomCmds);
    if (!geometry) continue;
    const properties: Record<string, string | number | boolean> = {};
    for (let t = 0; t + 1 < tags.length; t += 2) {
      const k = keys[tags[t]!];
      const v = values[tags[t + 1]!];
      if (k !== undefined && v !== undefined) properties[k] = v;
    }
    features.push({ id, layer: name, extent, geometry, properties });
  }

  return { name, version, extent, features };
}

/**
 * Decode an uncompressed Mapbox Vector Tile (MVT v2.1) from Uint8Array,
 * serialized Node Buffer, hex string, or MvtPreviewValue.
 * Returns undefined if the payload is not a valid MVT tile.
 */
export function parseMvtTile(value: unknown): MvtDecodedTile | undefined {
  const bytes = extractMvtBytes(value);
  if (!bytes || bytes.byteLength < 4) return undefined;
  // Reject obvious non-MVT magic headers (PNG, JPEG, PDF, ZIP, GZIP, WKB little/big endian)
  const first = bytes[0]!;
  if (first !== 0x1a) {
    // Allow unknown top-level protobuf fields only if wire type is valid, but
    // reject known binary formats immediately.
    if (first === 0x00 || first === 0x01 || first === 0x1f || first === 0x89 || first === 0xff || first === 0x25 || first === 0x50) {
      return undefined;
    }
  }
  try {
    const reader = new ProtobufReader(bytes, 0, bytes.byteLength);
    const layers: MvtDecodedLayer[] = [];
    while (reader.pos < bytes.byteLength) {
      const tag = reader.readVarint();
      const field = tag >>> 3;
      const wire = tag & 0x7;
      if (field === 3 && wire === 2) {
        const len = reader.readVarint();
        const layerEnd = reader.pos + len;
        if (len <= 0 || layerEnd > bytes.byteLength) return undefined;
        const layer = readMvtLayer(bytes, reader.pos, layerEnd);
        if (!layer) return undefined;
        layers.push(layer);
        reader.pos = layerEnd;
      } else {
        reader.skip(wire);
      }
    }
    if (layers.length === 0) return undefined;
    const featureCount = layers.reduce((sum, l) => sum + l.features.length, 0);
    return { layers, featureCount };
  } catch {
    return undefined;
  }
}

export function createMvtPreviewValue(bytes: Uint8Array): MvtPreviewValue | undefined {
  const decoded = parseMvtTile(bytes);
  if (!decoded) return undefined;
  const layers = decoded.layers.map((l) => l.name);
  const kb = (bytes.byteLength / 1024).toFixed(1);
  return {
    __dbStudioMvtPreview: true,
    base64: bytesToBase64(bytes),
    byteLength: bytes.byteLength,
    layerCount: layers.length,
    featureCount: decoded.featureCount,
    layers,
    summary: `MVT 切片（${layers.length} 图层 · ${decoded.featureCount} 要素 · ${kb} KB）`,
  };
}

/**
 * Project a tile-local MVT coordinate (0..extent, Y-down) into Web Mercator
 * (EPSG:3857) meters given Google XYZ tile coordinates (z, tileX, tileY).
 */
export function mvtCoordToMercator(
  x: number,
  y: number,
  extent: number,
  z: number,
  tileX: number,
  tileY: number,
): [number, number] {
  const n = 2 ** z;
  const worldSize = WEB_MERCATOR_HALF_WORLD * 2;
  const tileSpan = worldSize / n;
  const minMx = -WEB_MERCATOR_HALF_WORLD + tileX * tileSpan;
  const maxMy = WEB_MERCATOR_HALF_WORLD - tileY * tileSpan;
  const mx = minMx + (x / extent) * tileSpan;
  const my = maxMy - (y / extent) * tileSpan;
  return [mx, my];
}

function mapGeometryCoords(geometry: GeoJSONGeometry, fn: (x: number, y: number) => [number, number]): GeoJSONGeometry {
  const mapPoint = (pt: number[]) => fn(pt[0]!, pt[1]!);
  switch (geometry.type) {
    case "Point":
      return { type: "Point", coordinates: mapPoint(geometry.coordinates as number[]) };
    case "MultiPoint":
    case "LineString":
      return { type: geometry.type, coordinates: (geometry.coordinates as number[][]).map(mapPoint) };
    case "MultiLineString":
    case "Polygon":
      return { type: geometry.type, coordinates: (geometry.coordinates as number[][][]).map((ring) => ring.map(mapPoint)) };
    case "MultiPolygon":
      return {
        type: "MultiPolygon",
        coordinates: (geometry.coordinates as number[][][][]).map((poly) => poly.map((ring) => ring.map(mapPoint))),
      };
    default:
      return geometry;
  }
}

/**
 * Transform an MVT feature geometry either into Web Mercator EPSG:3857 (when z/x/y
 * is provided) or into Y-up tile-local coordinates (0..extent) for standalone preview.
 */
export function projectMvtGeometry(
  geometry: GeoJSONGeometry,
  extent: number,
  zxy?: { z: number; x: number; y: number },
): GeoJSONGeometry {
  if (zxy) {
    return mapGeometryCoords(geometry, (x, y) => mvtCoordToMercator(x, y, extent, zxy.z, zxy.x, zxy.y));
  }
  // Flip Y so tile-local (0,0) top-left renders upright on Y-up map canvas.
  return mapGeometryCoords(geometry, (x, y) => [x, extent - y]);
}

/** Extract constant ST_TileEnvelope(z, x, y) coordinates from SQL text if present. */
export function extractTileZxyFromSql(sql?: string): { z: number; x: number; y: number } | undefined {
  if (!sql) return undefined;
  const match = /\bST_TileEnvelope\s*\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i.exec(sql);
  if (!match) return undefined;
  const z = Number(match[1]);
  const x = Number(match[2]);
  const y = Number(match[3]);
  if (!Number.isInteger(z) || z < 0 || z > 22) return undefined;
  const maxIndex = 2 ** z;
  if (!Number.isInteger(x) || !Number.isInteger(y) || x < 0 || y < 0 || x >= maxIndex || y >= maxIndex) {
    return undefined;
  }
  return { z, x, y };
}
