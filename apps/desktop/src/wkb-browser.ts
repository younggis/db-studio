// Browser-safe WKB / EWKB reader. The shared parser is Node-only (uses Buffer),
// but query results arrive in the renderer as hex strings or Uint8Array.
// Only the first two ordinates are kept — the map is a 2D viewer.

export type BrowserGeometry = { type: string; coordinates: unknown };

export type BrowserWkbResult = {
  geometry: BrowserGeometry;
  srid?: number | null;
  hasZ: boolean;
  hasM: boolean;
  truncated: boolean;
};

function toBytes(value: unknown): Uint8Array | undefined {
  if (typeof value === "string") {
    const text = value.trim().replace(/^0x/i, "");
    if (!/^[0-9a-fA-F]+$/.test(text) || text.length < 20 || text.length % 2 !== 0) return undefined;
    const bytes = new Uint8Array(text.length / 2);
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = Number.parseInt(text.slice(index * 2, index * 2 + 2), 16);
    }
    return bytes;
  }
  if (value instanceof Uint8Array) return value;
  const wrapped = value as { type?: string; data?: number[] };
  if (wrapped && wrapped.type === "Buffer" && Array.isArray(wrapped.data)) {
    return Uint8Array.from(wrapped.data);
  }
  return undefined;
}

/** Parse OGC WKB or PostGIS EWKB without Node Buffer, optionally sampling coordinates to a hard budget. */
export function parseWkbBrowser(value: unknown, options: { maxVertices?: number } = {}): BrowserWkbResult | undefined {
  const bytes = toBytes(value);
  if (!bytes || bytes.byteLength < 8) return undefined;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let offset = 0;
  let topSrid: number | null | undefined;
  const vertexBudget = {
    remaining: options.maxVertices === undefined ? Number.MAX_SAFE_INTEGER : Math.max(0, Math.floor(options.maxVertices)),
    truncated: false,
  };

  function evenlySampledIndexes(total: number, selected: number): Set<number> {
    if (selected >= total) return new Set(Array.from({ length: total }, (_, index) => index));
    if (selected <= 0) return new Set();
    if (selected === 1) return new Set([Math.floor((total - 1) / 2)]);
    return new Set(Array.from({ length: selected }, (_, index) => Math.round(index * (total - 1) / (selected - 1))));
  }

  function readPoint(little: boolean, dimension: number): number[] | undefined {
    const byteLength = dimension * 8;
    if (offset + byteLength > view.byteLength) throw new Error("WKB coordinate is truncated");
    if (vertexBudget.remaining <= 0) {
      offset += byteLength;
      vertexBudget.truncated = true;
      return undefined;
    }
    const point: number[] = [];
    for (let index = 0; index < dimension; index += 1) {
      point.push(view.getFloat64(offset, little));
      offset += 8;
    }
    vertexBudget.remaining -= 1;
    return point.slice(0, 2);
  }

  function readCoordinateSequence(
    count: number,
    little: boolean,
    dimension: number,
    minimumPoints: number,
    maximumPoints = Number.MAX_SAFE_INTEGER,
  ): number[][] {
    const start = offset;
    const coordinateBytes = dimension * 8;
    const totalBytes = count * coordinateBytes;
    if (!Number.isSafeInteger(totalBytes) || offset + totalBytes > view.byteLength) throw new Error("WKB coordinate sequence is truncated");
    const selectedCount = Math.min(count, vertexBudget.remaining, maximumPoints);
    if (selectedCount < count) vertexBudget.truncated = true;
    offset = start + totalBytes;
    if (selectedCount === 0 || selectedCount < minimumPoints) return [];

    const points: number[][] = [];
    for (let index = 0; index < selectedCount; index += 1) {
      const sampleIndex = selectedCount === count ? index : selectedCount === 1
        ? Math.floor((count - 1) / 2)
        : Math.round(index * (count - 1) / (selectedCount - 1));
      const pointOffset = start + sampleIndex * coordinateBytes;
      const point: number[] = [];
      for (let ordinate = 0; ordinate < dimension; ordinate += 1) {
        point.push(view.getFloat64(pointOffset + ordinate * 8, little));
      }
      points.push(point.slice(0, 2));
    }
    vertexBudget.remaining -= points.length;
    return points;
  }

  function readCount(little: boolean): number {
    const count = view.getUint32(offset, little);
    offset += 4;
    return count;
  }

  function readGeometryBody(depth: number): BrowserGeometry | undefined {
    if (depth > 24 || offset + 5 > view.byteLength) throw new Error("WKB too deep or truncated");
    const byteOrder = view.getUint8(offset++);
    if (byteOrder !== 0 && byteOrder !== 1) throw new Error("Invalid WKB byte order");
    const little = byteOrder === 1;
    const rawType = view.getUint32(offset, little);
    offset += 4;

    let hasZ = (rawType & 0x80000000) !== 0;
    let hasM = (rawType & 0x40000000) !== 0;
    const hasSrid = (rawType & 0x20000000) !== 0;
    let type = rawType & 0x1fffffff;
    if (!hasZ && !hasM) {
      if (type >= 3000 && type < 4000) { hasZ = true; hasM = true; type -= 3000; }
      else if (type >= 2000 && type < 3000) { hasM = true; type -= 2000; }
    }
    const dimension = 2 + (hasZ ? 1 : 0) + (hasM ? 1 : 0);
    if (hasSrid) {
      const srid = view.getInt32(offset, little);
      offset += 4;
      if (topSrid === undefined) topSrid = srid;
    }

    switch (type) {
      case 1: // Point
        return { type: "Point", coordinates: readPoint(little, dimension) ?? [] };
      case 2: { // LineString
        const count = readCount(little);
        const coordinates = readCoordinateSequence(count, little, dimension, Math.min(2, count));
        if (coordinates.length === 0) return undefined;
        return { type: "LineString", coordinates };
      }
      case 3: { // Polygon
        const rings = readCount(little);
        const ringCounts: number[] = [];
        const ringOffsets: number[] = [];
        for (let ring = 0; ring < rings; ring += 1) {
          const count = readCount(little);
          const byteLength = count * dimension * 8;
          if (!Number.isSafeInteger(byteLength) || offset + byteLength > view.byteLength) throw new Error("WKB polygon ring is truncated");
          ringCounts.push(count);
          ringOffsets.push(offset);
          offset += byteLength;
        }
        const polygonEnd = offset;
        const coordinates: number[][][] = [];
        const ringMinimumSuffix = new Array<number>(ringCounts.length + 1).fill(0);
        for (let ring = ringCounts.length - 1; ring >= 0; ring -= 1) {
          ringMinimumSuffix[ring] = ringMinimumSuffix[ring + 1]! + Math.min(4, ringCounts[ring]!);
        }
        for (let ring = 0; ring < ringCounts.length; ring += 1) {
          const count = ringCounts[ring]!;
          const minimumPoints = Math.min(4, count);
          const canKeepAllRings = vertexBudget.remaining >= ringMinimumSuffix[ring]!;
          const futureMinimum = canKeepAllRings ? ringMinimumSuffix[ring + 1]! : 0;
          const maximumPoints = Math.max(0, vertexBudget.remaining - futureMinimum);
          offset = ringOffsets[ring]!;
          const points = readCoordinateSequence(count, little, dimension, minimumPoints, maximumPoints);
          if (points.length > 0) coordinates.push(points);
        }
        offset = polygonEnd;
        if (coordinates.length === 0) return undefined;
        return { type: "Polygon", coordinates };
      }
      case 4: { // MultiPoint
        const count = readCount(little);
        const coordinates: number[][] = [];
        const selectedIndexes = evenlySampledIndexes(count, Math.min(count, vertexBudget.remaining));
        let selectedRemaining = selectedIndexes.size;
        for (let index = 0; index < count; index += 1) {
          const selected = selectedIndexes.has(index);
          const childLimit = selected ? Math.max(1, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
          const child = readGeometry(depth + 1, childLimit);
          if (child?.type === "Point" && Array.isArray(child.coordinates) && child.coordinates.length >= 2) {
            coordinates.push(child.coordinates as number[]);
          }
          if (selected) selectedRemaining -= 1;
        }
        if (count > coordinates.length) vertexBudget.truncated = true;
        if (coordinates.length === 0) return undefined;
        return { type: "MultiPoint", coordinates };
      }
      case 5: { // MultiLineString
        const count = readCount(little);
        const coordinates: number[][][] = [];
        const selectedCount = Math.min(count, Math.floor(vertexBudget.remaining / 2));
        const selectedIndexes = evenlySampledIndexes(count, selectedCount);
        let selectedRemaining = selectedIndexes.size;
        for (let index = 0; index < count; index += 1) {
          const selected = selectedIndexes.has(index);
          const childLimit = selected ? Math.max(2, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
          const child = readGeometry(depth + 1, childLimit);
          if (child?.type === "LineString") coordinates.push(child.coordinates as number[][]);
          if (selected) selectedRemaining -= 1;
        }
        if (count > coordinates.length) vertexBudget.truncated = true;
        if (coordinates.length === 0) return undefined;
        return { type: "MultiLineString", coordinates };
      }
      case 6: { // MultiPolygon
        const count = readCount(little);
        const coordinates: number[][][][] = [];
        const selectedCount = Math.min(count, Math.floor(vertexBudget.remaining / 4));
        const selectedIndexes = evenlySampledIndexes(count, selectedCount);
        let selectedRemaining = selectedIndexes.size;
        for (let index = 0; index < count; index += 1) {
          const selected = selectedIndexes.has(index);
          const childLimit = selected ? Math.max(4, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
          const child = readGeometry(depth + 1, childLimit);
          if (child?.type === "Polygon") coordinates.push(child.coordinates as number[][][]);
          if (selected) selectedRemaining -= 1;
        }
        if (count > coordinates.length) vertexBudget.truncated = true;
        if (coordinates.length === 0) return undefined;
        return { type: "MultiPolygon", coordinates };
      }
      case 7: { // GeometryCollection
        const count = readCount(little);
        const geometries: BrowserGeometry[] = [];
        const selectedCount = Math.min(count, Math.floor(vertexBudget.remaining / 4));
        const selectedIndexes = evenlySampledIndexes(count, selectedCount);
        let selectedRemaining = selectedIndexes.size;
        for (let index = 0; index < count; index += 1) {
          const selected = selectedIndexes.has(index);
          const childLimit = selected ? Math.max(4, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
          const child = readGeometry(depth + 1, childLimit);
          if (child) geometries.push(child);
          if (selected) selectedRemaining -= 1;
        }
        if (count > geometries.length) vertexBudget.truncated = true;
        if (geometries.length === 0) return undefined;
        return { type: "GeometryCollection", coordinates: geometries as unknown };
      }
      default:
        throw new Error(`Unsupported WKB type ${type}`);
    }
  }

  function readGeometry(depth: number, maxVertices = vertexBudget.remaining): BrowserGeometry | undefined {
    const available = vertexBudget.remaining;
    const allocated = Math.min(available, Math.max(0, Math.floor(maxVertices)));
    vertexBudget.remaining = allocated;
    try {
      return readGeometryBody(depth);
    } finally {
      const consumed = allocated - vertexBudget.remaining;
      vertexBudget.remaining = available - consumed;
    }
  }

  try {
    const geometry = readGeometry(0);
    // Standard OGC WKB / PostGIS EWKB must consume the entire byte buffer.
    // Requiring exact length prevents SQL Server MS-SSCLRT with SRID=0
    // (0x00000000 01 ...) from being misparsed as a 21-byte Big-Endian WKB Point(0, 0).
    if (geometry && offset === view.byteLength) {
      return { geometry, srid: topSrid, hasZ: false, hasM: false, truncated: vertexBudget.truncated };
    }
  } catch {
    // Fall through to MySQL/MariaDB SRID-prefixed WKB and SQL Server CLR (MS-SSCLRT).
  }
  // MySQL / MariaDB internal GEOMETRY format: 4-byte LE SRID + standard OGC WKB.
  if (bytes.byteLength >= 13 && (bytes[4] === 0 || bytes[4] === 1)) {
    const inner = parseWkbBrowser(bytes.subarray(4), options);
    if (inner) {
      const mysqlSrid = view.getUint32(0, true);
      return { ...inner, srid: inner.srid ?? (mysqlSrid || null) };
    }
  }
  return parseSqlServerClrGeometry(bytes, options.maxVertices);
}

/**
 * Parse Microsoft SQL Server CLR geometry/geography binary format ([MS-SSCLRT]),
 * e.g. `0xE6100000010408000000...`, so raw `SELECT *` / `SELECT Shape` results
 * render directly in Spatial Preview without rewriting user SQL.
 */
function parseSqlServerClrGeometry(bytes: Uint8Array, maxVertices?: number): BrowserWkbResult | undefined {
  if (bytes.byteLength < 6) return undefined;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const srid = view.getInt32(0, true);
  const version = view.getUint8(4);
  if (version !== 1 && version !== 2) return undefined;
  const props = view.getUint8(5);
  const hasZ = (props & 0x01) !== 0;
  const hasM = (props & 0x02) !== 0;
  const isSinglePoint = (props & 0x08) !== 0;
  const isSingleLine = (props & 0x10) !== 0;
  let offset = 6;

  const orient = (a: number, b: number): [number, number] =>
    (Math.abs(a) <= 90 && Math.abs(b) > 90 && Math.abs(b) <= 180) ? [b, a] : [a, b];

  if (isSinglePoint) {
    if (offset + 16 > view.byteLength) return undefined;
    const x = view.getFloat64(offset, true);
    const y = view.getFloat64(offset + 8, true);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return undefined;
    return {
      geometry: { type: "Point", coordinates: orient(x, y) },
      srid,
      hasZ,
      hasM,
      truncated: false,
    };
  }
  if (isSingleLine) {
    if (offset + 32 > view.byteLength) return undefined;
    const p1 = orient(view.getFloat64(offset, true), view.getFloat64(offset + 8, true));
    const p2 = orient(view.getFloat64(offset + 16, true), view.getFloat64(offset + 24, true));
    return {
      geometry: { type: "LineString", coordinates: [p1, p2] },
      srid,
      hasZ,
      hasM,
      truncated: false,
    };
  }

  if (offset + 4 > view.byteLength) return undefined;
  const numPoints = view.getUint32(offset, true);
  offset += 4;
  if (numPoints === 0 || numPoints > 2_000_000) return undefined;
  const pointsByteLen = numPoints * 16;
  const extraByteLen = (hasZ ? numPoints * 8 : 0) + (hasM ? numPoints * 8 : 0);
  if (offset + pointsByteLen + extraByteLen + 8 > view.byteLength) return undefined;

  const points: Array<[number, number]> = new Array(numPoints);
  for (let i = 0; i < numPoints; i += 1) {
    const a = view.getFloat64(offset, true);
    const b = view.getFloat64(offset + 8, true);
    offset += 16;
    points[i] = orient(a, b);
  }
  offset += extraByteLen;

  const numFigures = view.getUint32(offset, true);
  offset += 4;
  if (offset + numFigures * 5 + 4 > view.byteLength) return undefined;
  const figures: Array<{ attr: number; pointOffset: number }> = new Array(numFigures);
  for (let i = 0; i < numFigures; i += 1) {
    const attr = view.getUint8(offset);
    const pointOffset = view.getUint32(offset + 1, true);
    offset += 5;
    figures[i] = { attr, pointOffset };
  }

  const numShapes = view.getUint32(offset, true);
  offset += 4;
  if (numShapes === 0 || offset + numShapes * 9 > view.byteLength) return undefined;
  const shapes: Array<{ parentOffset: number; figureOffset: number; openGisType: number }> = new Array(numShapes);
  for (let i = 0; i < numShapes; i += 1) {
    const parentOffset = view.getInt32(offset, true);
    const figureOffset = view.getInt32(offset + 4, true);
    const openGisType = view.getUint8(offset + 8);
    offset += 9;
    shapes[i] = { parentOffset, figureOffset, openGisType };
  }

  let truncated = false;
  const budget = maxVertices === undefined ? Number.MAX_SAFE_INTEGER : Math.max(4, Math.floor(maxVertices));
  const sliceFigure = (figIdx: number): Array<[number, number]> => {
    const start = figures[figIdx]?.pointOffset ?? 0;
    const end = figIdx + 1 < numFigures ? (figures[figIdx + 1]?.pointOffset ?? numPoints) : numPoints;
    const raw = points.slice(start, Math.max(start, Math.min(end, numPoints)));
    if (raw.length <= budget) return raw;
    truncated = true;
    const step = (raw.length - 1) / (budget - 1);
    const sampled: Array<[number, number]> = [];
    for (let i = 0; i < budget; i += 1) sampled.push(raw[Math.round(i * step)]!);
    return sampled;
  };

  const figureEndForShape = (shapeIdx: number): number => {
    for (let j = shapeIdx + 1; j < numShapes; j += 1) {
      if (shapes[j]!.figureOffset >= 0) return shapes[j]!.figureOffset;
    }
    return numFigures;
  };

  const root = shapes[0]!;
  if (root.openGisType === 1) {
    return { geometry: { type: "Point", coordinates: points[0]! }, srid, hasZ, hasM, truncated };
  }
  if (root.openGisType === 2 && root.figureOffset >= 0) {
    return { geometry: { type: "LineString", coordinates: sliceFigure(root.figureOffset) }, srid, hasZ, hasM, truncated };
  }
  if (root.openGisType === 3 && root.figureOffset >= 0) {
    const endFig = figureEndForShape(0);
    const rings: Array<Array<[number, number]>> = [];
    for (let f = root.figureOffset; f < endFig; f += 1) {
      const ring = sliceFigure(f);
      if (ring.length >= 3) rings.push(ring);
    }
    return rings.length
      ? { geometry: { type: "Polygon", coordinates: rings }, srid, hasZ, hasM, truncated }
      : undefined;
  }
  if (root.openGisType === 4) {
    return { geometry: { type: "MultiPoint", coordinates: points }, srid, hasZ, hasM, truncated };
  }
  if (root.openGisType === 5) {
    const lines: Array<Array<[number, number]>> = [];
    for (let f = 0; f < numFigures; f += 1) {
      const line = sliceFigure(f);
      if (line.length >= 2) lines.push(line);
    }
    return lines.length
      ? { geometry: { type: "MultiLineString", coordinates: lines }, srid, hasZ, hasM, truncated }
      : undefined;
  }
  if (root.openGisType === 6) {
    const polys: Array<Array<Array<[number, number]>>> = [];
    for (let s = 1; s < numShapes; s += 1) {
      const sh = shapes[s]!;
      if (sh.openGisType !== 3 || sh.figureOffset < 0) continue;
      const endFig = figureEndForShape(s);
      const rings: Array<Array<[number, number]>> = [];
      for (let f = sh.figureOffset; f < endFig; f += 1) {
        const ring = sliceFigure(f);
        if (ring.length >= 3) rings.push(ring);
      }
      if (rings.length) polys.push(rings);
    }
    return polys.length
      ? { geometry: { type: "MultiPolygon", coordinates: polys }, srid, hasZ, hasM, truncated }
      : undefined;
  }
  if (root.openGisType === 7) {
    const geometries: BrowserGeometry[] = [];
    for (let s = 1; s < numShapes; s += 1) {
      const sh = shapes[s]!;
      if (sh.figureOffset < 0) continue;
      if (sh.openGisType === 1) {
        const pts = sliceFigure(sh.figureOffset);
        if (pts.length > 0) geometries.push({ type: "Point", coordinates: pts[0]! });
      } else if (sh.openGisType === 2) {
        const line = sliceFigure(sh.figureOffset);
        if (line.length >= 2) geometries.push({ type: "LineString", coordinates: line });
      } else if (sh.openGisType === 3) {
        const endFig = figureEndForShape(s);
        const rings: Array<Array<[number, number]>> = [];
        for (let f = sh.figureOffset; f < endFig; f += 1) {
          const ring = sliceFigure(f);
          if (ring.length >= 3) rings.push(ring);
        }
        if (rings.length) geometries.push({ type: "Polygon", coordinates: rings });
      }
    }
    return geometries.length
      ? { geometry: { type: "GeometryCollection", coordinates: geometries }, srid, hasZ, hasM, truncated }
      : undefined;
  }
  return undefined;
}

/** Detect valid WKB / EWKB empty geometries (e.g. POLYGON EMPTY: 0103000020E610000000000000). */
export function isEmptyWkbBrowser(value: unknown): boolean {
  let bytes: Uint8Array | undefined;
  if (typeof value === "string") {
    const text = value.trim().replace(/^0x/i, "");
    if (!/^[0-9a-fA-F]+$/.test(text) || text.length < 18 || text.length % 2 !== 0) return false;
    bytes = new Uint8Array(text.length / 2);
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = Number.parseInt(text.slice(index * 2, index * 2 + 2), 16);
    }
  } else {
    bytes = toBytes(value);
  }
  if (!bytes || bytes.byteLength < 9) return false;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const endian = view.getUint8(0);
  if (endian !== 0 && endian !== 1) return false;
  const little = endian === 1;
  const rawType = view.getUint32(1, little);
  const hasSrid = (rawType & 0x20000000) !== 0;
  let type = rawType & 0x1fffffff;
  if (type >= 3000 && type < 4000) type -= 3000;
  else if (type >= 2000 && type < 3000) type -= 2000;
  else if (type >= 1000 && type < 2000) type -= 1000;
  const bodyOffset = hasSrid ? 9 : 5;
  if (type === 1) {
    if (bytes.byteLength < bodyOffset + 16) return false;
    return Number.isNaN(view.getFloat64(bodyOffset, little)) && Number.isNaN(view.getFloat64(bodyOffset + 8, little));
  }
  if (type >= 2 && type <= 7) {
    if (bytes.byteLength < bodyOffset + 4) return false;
    return view.getUint32(bodyOffset, little) === 0;
  }
  return false;
}
