/**
 * Pure TypeScript parity kernel for GIS Exchange Layer Editing, Georeferencing & Snapping.
 *
 * Browser/WebView2-safe (zero `node:*` imports). Mirrors
 * `crates/gis-core/src/{snapping,georef,layer_edit}.rs` for 60fps synchronous UI
 * execution and `DBSTUDIO_GIS_ENGINE=cli` parity.
 */

// ---------------------------------------------------------------------------
// GeoJSON Geometry Helpers
// ---------------------------------------------------------------------------

export type GeoJsonGeometry =
  | { type: "Point"; coordinates: number[] }
  | { type: "MultiPoint"; coordinates: number[][] }
  | { type: "LineString"; coordinates: number[][] }
  | { type: "MultiLineString"; coordinates: number[][][] }
  | { type: "Polygon"; coordinates: number[][][] }
  | { type: "MultiPolygon"; coordinates: number[][][][] }
  | { type: "GeometryCollection"; geometries: GeoJsonGeometry[] };

// ---------------------------------------------------------------------------
// R4: ArcMap-Style Snapping Engine
// ---------------------------------------------------------------------------

export interface SnapConfig {
  enabled: boolean;
  endpoint: boolean;
  vertex: boolean;
  edge: boolean;
  tolerancePx: number;
}

export const DEFAULT_SNAP_CONFIG: SnapConfig = {
  enabled: true,
  endpoint: true,
  vertex: true,
  edge: true,
  tolerancePx: 12,
};

export type SnapKind = "endpoint" | "vertex" | "edge";

export interface SnapResult {
  snapped: boolean;
  kind: SnapKind | null;
  point: [number, number];
  distanceWorld: number;
  distancePx: number;
  layerIndex: number | null;
  featureIndex: number | null;
  partIndex: number | null;
  vertexIndex: number | null;
}

export interface SnapExcludeVertex {
  layerIndex?: number | null;
  featureIndex: number;
  partIndex: number;
  vertexIndex: number;
}

interface SnapBBox {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

interface SnapPart {
  layerIndex: number;
  featureIndex: number;
  partIndex: number;
  coords: Array<[number, number]>;
  hasEndpoints: boolean;
  isClosedRing: boolean;
  isPoint: boolean;
  bbox: SnapBBox;
}

function clampTolerancePx(tolerancePx: number): number {
  if (!Number.isFinite(tolerancePx)) return 12;
  return Math.max(1, Math.min(100, tolerancePx));
}

function computePartBBox(coords: ReadonlyArray<[number, number]>): SnapBBox | null {
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;
  let any = false;
  for (const [x, y] of coords) {
    if (Number.isFinite(x) && Number.isFinite(y)) {
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (x > maxX) maxX = x;
      if (y > maxY) maxY = y;
      any = true;
    }
  }
  return any ? { minX, minY, maxX, maxY } : null;
}

function extractXy(raw: unknown): [number, number] | null {
  if (!Array.isArray(raw) || raw.length < 2) return null;
  const x = Number(raw[0]);
  const y = Number(raw[1]);
  return Number.isFinite(x) && Number.isFinite(y) ? [x, y] : null;
}

function extractCoordSeq(raw: unknown): Array<[number, number]> {
  if (!Array.isArray(raw)) return [];
  const out: Array<[number, number]> = [];
  for (const item of raw) {
    const xy = extractXy(item);
    if (xy) out.push(xy);
  }
  return out;
}

function pushGeoJsonSnapParts(
  geom: GeoJsonGeometry | Record<string, unknown>,
  layerIndex: number,
  featureIndex: number,
  counter: { part: number },
  out: SnapPart[],
): void {
  const gtype = typeof geom.type === "string" ? geom.type : "";
  switch (gtype) {
    case "Point": {
      const xy = extractXy((geom as { coordinates?: unknown }).coordinates);
      if (xy) {
        out.push({
          layerIndex,
          featureIndex,
          partIndex: counter.part++,
          coords: [xy],
          hasEndpoints: true,
          isClosedRing: false,
          isPoint: true,
          bbox: { minX: xy[0], minY: xy[1], maxX: xy[0], maxY: xy[1] },
        });
      }
      break;
    }
    case "MultiPoint": {
      const raw = (geom as { coordinates?: unknown }).coordinates;
      if (Array.isArray(raw)) {
        for (const item of raw) {
          const xy = extractXy(item);
          if (xy) {
            out.push({
              layerIndex,
              featureIndex,
              partIndex: counter.part++,
              coords: [xy],
              hasEndpoints: true,
              isClosedRing: false,
              isPoint: true,
              bbox: { minX: xy[0], minY: xy[1], maxX: xy[0], maxY: xy[1] },
            });
          }
        }
      }
      break;
    }
    case "LineString": {
      const coords = extractCoordSeq((geom as { coordinates?: unknown }).coordinates);
      const bbox = computePartBBox(coords);
      if (bbox) {
        out.push({
          layerIndex,
          featureIndex,
          partIndex: counter.part++,
          coords,
          hasEndpoints: true,
          isClosedRing: false,
          isPoint: false,
          bbox,
        });
      }
      break;
    }
    case "MultiLineString": {
      const lines = (geom as { coordinates?: unknown }).coordinates;
      if (Array.isArray(lines)) {
        for (const line of lines) {
          const coords = extractCoordSeq(line);
          const bbox = computePartBBox(coords);
          if (bbox) {
            out.push({
              layerIndex,
              featureIndex,
              partIndex: counter.part++,
              coords,
              hasEndpoints: true,
              isClosedRing: false,
              isPoint: false,
              bbox,
            });
          }
        }
      }
      break;
    }
    case "Polygon": {
      const rings = (geom as { coordinates?: unknown }).coordinates;
      if (Array.isArray(rings)) {
        for (const ring of rings) {
          const coords = extractCoordSeq(ring);
          const bbox = computePartBBox(coords);
          if (bbox) {
            const last = coords[coords.length - 1];
            const first = coords[0];
            const isClosed = coords.length >= 2 && Boolean(first && last && first[0] === last[0] && first[1] === last[1]);
            out.push({
              layerIndex,
              featureIndex,
              partIndex: counter.part++,
              coords,
              hasEndpoints: false,
              isClosedRing: isClosed,
              isPoint: false,
              bbox,
            });
          }
        }
      }
      break;
    }
    case "MultiPolygon": {
      const polys = (geom as { coordinates?: unknown }).coordinates;
      if (Array.isArray(polys)) {
        for (const poly of polys) {
          if (!Array.isArray(poly)) continue;
          for (const ring of poly) {
            const coords = extractCoordSeq(ring);
            const bbox = computePartBBox(coords);
            if (bbox) {
              const last = coords[coords.length - 1];
              const first = coords[0];
              const isClosed = coords.length >= 2 && Boolean(first && last && first[0] === last[0] && first[1] === last[1]);
              out.push({
                layerIndex,
                featureIndex,
                partIndex: counter.part++,
                coords,
                hasEndpoints: false,
                isClosedRing: isClosed,
                isPoint: false,
                bbox,
              });
            }
          }
        }
      }
      break;
    }
    case "GeometryCollection": {
      const geoms = (geom as { geometries?: unknown }).geometries;
      if (Array.isArray(geoms)) {
        for (const sub of geoms) {
          if (sub && typeof sub === "object") {
            pushGeoJsonSnapParts(sub as Record<string, unknown>, layerIndex, featureIndex, counter, out);
          }
        }
      }
      break;
    }
  }
}

export class SnapIndex {
  private constructor(private readonly parts: SnapPart[]) {}

  static fromGeometries(geometries: ReadonlyArray<GeoJsonGeometry | Record<string, unknown> | null | undefined>): SnapIndex {
    return SnapIndex.fromLayeredGeometries([{ layerIndex: 0, geometries }]);
  }

  static fromLayeredGeometries(
    layers: ReadonlyArray<{ layerIndex: number; geometries: ReadonlyArray<GeoJsonGeometry | Record<string, unknown> | null | undefined> }>,
  ): SnapIndex {
    const parts: SnapPart[] = [];
    for (const layer of layers) {
      for (let fIdx = 0; fIdx < layer.geometries.length; fIdx += 1) {
        const g = layer.geometries[fIdx];
        if (!g) continue;
        pushGeoJsonSnapParts(g, layer.layerIndex, fIdx, { part: 0 }, parts);
      }
    }
    return new SnapIndex(parts);
  }

  get isEmpty(): boolean {
    return this.parts.length === 0;
  }

  snap(
    cursor: [number, number],
    scalePxPerWorld = 1,
    config: SnapConfig = DEFAULT_SNAP_CONFIG,
    excludeVertex?: SnapExcludeVertex | null,
  ): SnapResult {
    const none: SnapResult = {
      snapped: false,
      kind: null,
      point: [cursor[0], cursor[1]],
      distanceWorld: 0,
      distancePx: 0,
      layerIndex: null,
      featureIndex: null,
      partIndex: null,
      vertexIndex: null,
    };
    if (
      !config.enabled
      || (!config.endpoint && !config.vertex && !config.edge)
      || this.parts.length === 0
      || !Number.isFinite(cursor[0])
      || !Number.isFinite(cursor[1])
      || !Number.isFinite(scalePxPerWorld)
      || scalePxPerWorld <= 0
    ) {
      return none;
    }

    const tolPx = clampTolerancePx(config.tolerancePx);
    const tolWorld = tolPx / scalePxPerWorld;
    const tolSq = tolWorld * tolWorld;
    const qMinX = cursor[0] - tolWorld;
    const qMinY = cursor[1] - tolWorld;
    const qMaxX = cursor[0] + tolWorld;
    const qMaxY = cursor[1] + tolWorld;

    const isExcludedVertex = (part: SnapPart, vIdx: number): boolean => {
      if (!excludeVertex) return false;
      if (excludeVertex.layerIndex !== undefined && excludeVertex.layerIndex !== null) {
        if (part.layerIndex !== excludeVertex.layerIndex) return false;
      }
      if (part.featureIndex !== excludeVertex.featureIndex || part.partIndex !== excludeVertex.partIndex) {
        return false;
      }
      if (vIdx === excludeVertex.vertexIndex) return true;
      if (part.isClosedRing && part.coords.length >= 2) {
        const last = part.coords.length - 1;
        if ((excludeVertex.vertexIndex === 0 && vIdx === last) || (excludeVertex.vertexIndex === last && vIdx === 0)) {
          return true;
        }
      }
      return false;
    };

    const isExcludedEdge = (part: SnapPart, segStartIdx: number): boolean => {
      if (!excludeVertex) return false;
      if (excludeVertex.layerIndex !== undefined && excludeVertex.layerIndex !== null) {
        if (part.layerIndex !== excludeVertex.layerIndex) return false;
      }
      if (part.featureIndex !== excludeVertex.featureIndex || part.partIndex !== excludeVertex.partIndex) {
        return false;
      }
      return isExcludedVertex(part, segStartIdx) || isExcludedVertex(part, segStartIdx + 1);
    };

    type Candidate = {
      d2: number;
      pt: [number, number];
      layerIndex: number;
      featureIndex: number;
      partIndex: number;
      vertexIndex: number;
    };
    let bestEndpoint: Candidate | null = null;
    let bestVertex: Candidate | null = null;
    let bestEdge: Candidate | null = null;

    for (const part of this.parts) {
      if (
        part.bbox.maxX < qMinX
        || part.bbox.minX > qMaxX
        || part.bbox.maxY < qMinY
        || part.bbox.minY > qMaxY
      ) {
        continue;
      }
      if (part.coords.length === 0) continue;

      if (config.endpoint && part.hasEndpoints) {
        const lastIdx = part.coords.length - 1;
        const epIndices = lastIdx === 0 ? [0] : [0, lastIdx];
        for (const vIdx of epIndices) {
          if (isExcludedVertex(part, vIdx)) continue;
          const pt = part.coords[vIdx]!;
          const dx = cursor[0] - pt[0];
          const dy = cursor[1] - pt[1];
          const d2 = dx * dx + dy * dy;
          if (d2 <= tolSq && (!bestEndpoint || d2 < bestEndpoint.d2)) {
            bestEndpoint = {
              d2,
              pt,
              layerIndex: part.layerIndex,
              featureIndex: part.featureIndex,
              partIndex: part.partIndex,
              vertexIndex: vIdx,
            };
          }
        }
      }

      if (config.vertex) {
        for (let vIdx = 0; vIdx < part.coords.length; vIdx += 1) {
          if (isExcludedVertex(part, vIdx)) continue;
          const pt = part.coords[vIdx]!;
          const dx = cursor[0] - pt[0];
          const dy = cursor[1] - pt[1];
          const d2 = dx * dx + dy * dy;
          if (d2 <= tolSq && (!bestVertex || d2 < bestVertex.d2)) {
            bestVertex = {
              d2,
              pt,
              layerIndex: part.layerIndex,
              featureIndex: part.featureIndex,
              partIndex: part.partIndex,
              vertexIndex: vIdx,
            };
          }
        }
      }

      if (config.edge && !part.isPoint && part.coords.length >= 2) {
        for (let segIdx = 0; segIdx < part.coords.length - 1; segIdx += 1) {
          if (isExcludedEdge(part, segIdx)) continue;
          const a = part.coords[segIdx]!;
          const b = part.coords[segIdx + 1]!;
          const abx = b[0] - a[0];
          const aby = b[1] - a[1];
          const len2 = abx * abx + aby * aby;
          const proj: [number, number] = len2 > 0
            ? (() => {
              const t = Math.max(0, Math.min(1, ((cursor[0] - a[0]) * abx + (cursor[1] - a[1]) * aby) / len2));
              return [a[0] + abx * t, a[1] + aby * t];
            })()
            : [a[0], a[1]];
          const dx = cursor[0] - proj[0];
          const dy = cursor[1] - proj[1];
          const d2 = dx * dx + dy * dy;
          if (d2 <= tolSq && (!bestEdge || d2 < bestEdge.d2)) {
            bestEdge = {
              d2,
              pt: proj,
              layerIndex: part.layerIndex,
              featureIndex: part.featureIndex,
              partIndex: part.partIndex,
              vertexIndex: segIdx,
            };
          }
        }
      }
    }

    const chosen: [SnapKind, Candidate] | null = bestEndpoint
      ? ["endpoint", bestEndpoint]
      : bestVertex
        ? ["vertex", bestVertex]
        : bestEdge
          ? ["edge", bestEdge]
          : null;

    if (!chosen) return none;
    const [kind, hit] = chosen;
    const distanceWorld = Math.sqrt(hit.d2);
    return {
      snapped: true,
      kind,
      point: [hit.pt[0], hit.pt[1]],
      distanceWorld,
      distancePx: distanceWorld * scalePxPerWorld,
      layerIndex: hit.layerIndex,
      featureIndex: hit.featureIndex,
      partIndex: hit.partIndex,
      vertexIndex: hit.vertexIndex,
    };
  }
}

// ---------------------------------------------------------------------------
// R2: Reference Image Georeferencing Solver
// ---------------------------------------------------------------------------

export interface GroundControlPoint {
  id: string;
  pixelX: number;
  pixelY: number;
  mapX: number;
  mapY: number;
  enabled: boolean;
}

export type GeorefTransformMode = "affine" | "polynomial2";

export interface AffineCoeffs {
  a: [number, number, number];
  b: [number, number, number];
  invA: [number, number, number];
  invB: [number, number, number];
}

export interface Poly2Coeffs {
  a: [number, number, number, number, number, number];
  b: [number, number, number, number, number, number];
  seedInvA: [number, number, number];
  seedInvB: [number, number, number];
}

export interface GcpResidual {
  id: string;
  dx: number;
  dy: number;
  errorDist: number;
}

export interface GeorefCorners {
  topLeft: [number, number];
  topRight: [number, number];
  bottomRight: [number, number];
  bottomLeft: [number, number];
}

export interface GeorefSolution {
  mode: GeorefTransformMode;
  enabledCount: number;
  affine?: AffineCoeffs;
  poly2?: Poly2Coeffs;
  residuals: GcpResidual[];
  rmsError: number;
  corners?: GeorefCorners;
}

function solveLinearSystem(a: number[][], b: number[]): number[] | null {
  const n = b.length;
  const mat = a.map((row) => [...row]);
  const rhs = [...b];
  let maxDiag = 0;
  for (let i = 0; i < n; i += 1) {
    maxDiag = Math.max(maxDiag, Math.abs(mat[i]![i]!));
  }
  if (maxDiag <= 1e-18) return null;

  for (let col = 0; col < n; col += 1) {
    let pivotRow = col;
    let pivotVal = Math.abs(mat[col]![col]!);
    for (let row = col + 1; row < n; row += 1) {
      const v = Math.abs(mat[row]![col]!);
      if (v > pivotVal) {
        pivotVal = v;
        pivotRow = row;
      }
    }
    if (pivotVal <= 1e-12 * Math.max(1, maxDiag) || !Number.isFinite(pivotVal)) return null;
    if (pivotRow !== col) {
      [mat[col], mat[pivotRow]] = [mat[pivotRow]!, mat[col]!];
      [rhs[col], rhs[pivotRow]] = [rhs[pivotRow]!, rhs[col]!];
    }
    const diag = mat[col]![col]!;
    for (let row = col + 1; row < n; row += 1) {
      const factor = mat[row]![col]! / diag;
      if (factor === 0) continue;
      mat[row]![col] = 0;
      for (let k = col + 1; k < n; k += 1) {
        mat[row]![k] = mat[row]![k]! - factor * mat[col]![k]!;
      }
      rhs[row] = rhs[row]! - factor * rhs[col]!;
    }
  }

  const x = new Array<number>(n).fill(0);
  for (let i = n - 1; i >= 0; i -= 1) {
    let sum = rhs[i]!;
    for (let k = i + 1; k < n; k += 1) {
      sum -= mat[i]![k]! * x[k]!;
    }
    const val = sum / mat[i]![i]!;
    if (!Number.isFinite(val)) return null;
    x[i] = val;
  }
  return x;
}

function invertAffine(
  a: [number, number, number],
  b: [number, number, number],
): { invA: [number, number, number]; invB: [number, number, number] } {
  const det = a[1] * b[2] - a[2] * b[1];
  const scale = Math.max(1e-12, Math.abs(a[1]) + Math.abs(a[2])) * Math.max(1e-12, Math.abs(b[1]) + Math.abs(b[2]));
  if (!Number.isFinite(det) || Math.abs(det) <= 1e-14 * Math.min(1, scale) || Math.abs(det) < 1e-18) {
    throw new Error("控制点共线或目标坐标退化，无法求解仿射变换");
  }
  return {
    invA: [(-b[2] * a[0] + a[2] * b[0]) / det, b[2] / det, -a[2] / det],
    invB: [(b[1] * a[0] - a[1] * b[0]) / det, -b[1] / det, a[1] / det],
  };
}

function solveAffineInternal(active: GroundControlPoint[]): AffineCoeffs {
  if (active.length < 3) {
    throw new Error("仿射配准至少需要 3 个已启用的控制点");
  }
  const n = active.length;
  const u0 = active.reduce((s, g) => s + g.pixelX, 0) / n;
  const v0 = active.reduce((s, g) => s + g.pixelY, 0) / n;
  const x0 = active.reduce((s, g) => s + g.mapX, 0) / n;
  const y0 = active.reduce((s, g) => s + g.mapY, 0) / n;

  const scaleU = Math.max(1, ...active.map((g) => Math.abs(g.pixelX - u0)));
  const scaleV = Math.max(1, ...active.map((g) => Math.abs(g.pixelY - v0)));

  const ata = [
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
  ];
  const atx = [0, 0, 0];
  const aty = [0, 0, 0];

  for (const g of active) {
    const du = (g.pixelX - u0) / scaleU;
    const dv = (g.pixelY - v0) / scaleV;
    const dx = g.mapX - x0;
    const dy = g.mapY - y0;
    const row = [1, du, dv];
    for (let i = 0; i < 3; i += 1) {
      for (let j = 0; j < 3; j += 1) {
        ata[i]![j] = ata[i]![j]! + row[i]! * row[j]!;
      }
      atx[i] = atx[i]! + row[i]! * dx;
      aty[i] = aty[i]! + row[i]! * dy;
    }
  }

  const cx = solveLinearSystem(ata, atx);
  const cy = solveLinearSystem(ata, aty);
  if (!cx || !cy) {
    throw new Error("控制点共线或分布退化，无法求解仿射变换");
  }

  const a1 = cx[1]! / scaleU;
  const a2 = cx[2]! / scaleV;
  const a0 = x0 + cx[0]! - a1 * u0 - a2 * v0;

  const b1 = cy[1]! / scaleU;
  const b2 = cy[2]! / scaleV;
  const b0 = y0 + cy[0]! - b1 * u0 - b2 * v0;

  const a: [number, number, number] = [a0, a1, a2];
  const b: [number, number, number] = [b0, b1, b2];
  const { invA, invB } = invertAffine(a, b);
  return { a, b, invA, invB };
}

function expandPoly2(
  c: number[],
  offset: number,
  u0: number,
  v0: number,
  su: number,
  sv: number,
): [number, number, number, number, number, number] {
  const pu = su;
  const qu = -su * u0;
  const pv = sv;
  const qv = -sv * v0;

  return [
    offset + c[0]! + c[1]! * qu + c[2]! * qv + c[3]! * qu * qu + c[4]! * qu * qv + c[5]! * qv * qv,
    c[1]! * pu + c[3]! * 2 * pu * qu + c[4]! * pu * qv,
    c[2]! * pv + c[4]! * qu * pv + c[5]! * 2 * pv * qv,
    c[3]! * pu * pu,
    c[4]! * pu * pv,
    c[5]! * pv * pv,
  ];
}

function solvePoly2Internal(active: GroundControlPoint[]): Poly2Coeffs {
  if (active.length < 6) {
    throw new Error("二阶多项式配准至少需要 6 个已启用的控制点");
  }
  const affineSeed = solveAffineInternal(active);
  const n = active.length;
  const u0 = active.reduce((s, g) => s + g.pixelX, 0) / n;
  const v0 = active.reduce((s, g) => s + g.pixelY, 0) / n;
  const x0 = active.reduce((s, g) => s + g.mapX, 0) / n;
  const y0 = active.reduce((s, g) => s + g.mapY, 0) / n;

  const su = 1 / Math.max(1, ...active.map((g) => Math.abs(g.pixelX - u0)));
  const sv = 1 / Math.max(1, ...active.map((g) => Math.abs(g.pixelY - v0)));

  const ata = Array.from({ length: 6 }, () => new Array<number>(6).fill(0));
  const atx = new Array<number>(6).fill(0);
  const aty = new Array<number>(6).fill(0);

  for (const g of active) {
    const du = (g.pixelX - u0) * su;
    const dv = (g.pixelY - v0) * sv;
    const dx = g.mapX - x0;
    const dy = g.mapY - y0;
    const row = [1, du, dv, du * du, du * dv, dv * dv];
    for (let i = 0; i < 6; i += 1) {
      for (let j = 0; j < 6; j += 1) {
        ata[i]![j] = ata[i]![j]! + row[i]! * row[j]!;
      }
      atx[i] = atx[i]! + row[i]! * dx;
      aty[i] = aty[i]! + row[i]! * dy;
    }
  }

  const cx = solveLinearSystem(ata, atx);
  const cy = solveLinearSystem(ata, aty);
  if (!cx || !cy) {
    throw new Error("控制点分布退化或共线，无法求解二阶多项式变换");
  }

  return {
    a: expandPoly2(cx, x0, u0, v0, su, sv),
    b: expandPoly2(cy, y0, u0, v0, su, sv),
    seedInvA: affineSeed.invA,
    seedInvB: affineSeed.invB,
  };
}

export function pixelToMap(solution: GeorefSolution, pixelX: number, pixelY: number): [number, number] {
  if (!Number.isFinite(pixelX) || !Number.isFinite(pixelY)) {
    throw new Error("像素坐标必须为有限数值");
  }
  if (solution.mode === "affine") {
    const c = solution.affine;
    if (!c) throw new Error("Missing affine coefficients in GeorefSolution");
    return [c.a[0] + c.a[1] * pixelX + c.a[2] * pixelY, c.b[0] + c.b[1] * pixelX + c.b[2] * pixelY];
  }
  const c = solution.poly2;
  if (!c) throw new Error("Missing poly2 coefficients in GeorefSolution");
  const u = pixelX;
  const v = pixelY;
  return [
    c.a[0] + c.a[1] * u + c.a[2] * v + c.a[3] * u * u + c.a[4] * u * v + c.a[5] * v * v,
    c.b[0] + c.b[1] * u + c.b[2] * v + c.b[3] * u * u + c.b[4] * u * v + c.b[5] * v * v,
  ];
}

export function mapToPixel(solution: GeorefSolution, mapX: number, mapY: number): [number, number] {
  if (!Number.isFinite(mapX) || !Number.isFinite(mapY)) {
    throw new Error("地理坐标必须为有限数值");
  }
  if (solution.mode === "affine") {
    const c = solution.affine;
    if (!c) throw new Error("Missing affine coefficients in GeorefSolution");
    return [c.invA[0] + c.invA[1] * mapX + c.invA[2] * mapY, c.invB[0] + c.invB[1] * mapX + c.invB[2] * mapY];
  }
  const c = solution.poly2;
  if (!c) throw new Error("Missing poly2 coefficients in GeorefSolution");
  let u = c.seedInvA[0] + c.seedInvA[1] * mapX + c.seedInvA[2] * mapY;
  let v = c.seedInvB[0] + c.seedInvB[1] * mapX + c.seedInvB[2] * mapY;
  for (let iter = 0; iter < 16; iter += 1) {
    const fx = c.a[0] + c.a[1] * u + c.a[2] * v + c.a[3] * u * u + c.a[4] * u * v + c.a[5] * v * v - mapX;
    const fy = c.b[0] + c.b[1] * u + c.b[2] * v + c.b[3] * u * u + c.b[4] * u * v + c.b[5] * v * v - mapY;
    if (Math.abs(fx) < 1e-12 && Math.abs(fy) < 1e-12) break;
    const j11 = c.a[1] + 2 * c.a[3] * u + c.a[4] * v;
    const j12 = c.a[2] + c.a[4] * u + 2 * c.a[5] * v;
    const j21 = c.b[1] + 2 * c.b[3] * u + c.b[4] * v;
    const j22 = c.b[2] + c.b[4] * u + 2 * c.b[5] * v;
    const det = j11 * j22 - j12 * j21;
    if (Math.abs(det) < 1e-18 || !Number.isFinite(det)) break;
    const du = (j22 * fx - j12 * fy) / det;
    const dv = (-j21 * fx + j11 * fy) / det;
    u -= du;
    v -= dv;
    if (Math.abs(du) < 1e-9 && Math.abs(dv) < 1e-9) break;
  }
  return [u, v];
}

export function solveGeoreference(
  gcps: ReadonlyArray<GroundControlPoint>,
  mode: GeorefTransformMode = "affine",
  imageWidth?: number,
  imageHeight?: number,
): GeorefSolution {
  const active: GroundControlPoint[] = [];
  for (const g of gcps) {
    if (!g.enabled) continue;
    if (![g.pixelX, g.pixelY, g.mapX, g.mapY].every(Number.isFinite)) {
      throw new Error(`控制点 ${g.id} 包含无效坐标`);
    }
    active.push(g);
  }

  const solution: GeorefSolution = {
    mode,
    enabledCount: active.length,
    ...(mode === "affine" ? { affine: solveAffineInternal(active) } : { poly2: solvePoly2Internal(active) }),
    residuals: [],
    rmsError: 0,
  };

  let sumSq = 0;
  for (const g of active) {
    const [predX, predY] = pixelToMap(solution, g.pixelX, g.pixelY);
    const dx = predX - g.mapX;
    const dy = predY - g.mapY;
    const errorDist = Math.hypot(dx, dy);
    sumSq += dx * dx + dy * dy;
    solution.residuals.push({ id: g.id, dx, dy, errorDist });
  }
  solution.rmsError = Math.sqrt(sumSq / active.length);

  if (
    imageWidth !== undefined
    && imageHeight !== undefined
    && Number.isFinite(imageWidth)
    && Number.isFinite(imageHeight)
    && imageWidth > 0
    && imageHeight > 0
  ) {
    solution.corners = {
      topLeft: pixelToMap(solution, 0, 0),
      topRight: pixelToMap(solution, imageWidth, 0),
      bottomRight: pixelToMap(solution, imageWidth, imageHeight),
      bottomLeft: pixelToMap(solution, 0, imageHeight),
    };
  }

  return solution;
}

// ---------------------------------------------------------------------------
// R1 & R3: Layer Schema, Edit Session, Geometry Ops & Validity
// ---------------------------------------------------------------------------

export type EditGeometryType =
  | "Point"
  | "LineString"
  | "Polygon"
  | "MultiPoint"
  | "MultiLineString"
  | "MultiPolygon";

export type FieldDataType =
  | "String"
  | "Integer"
  | "Integer64"
  | "Real"
  | "Boolean"
  | "Date"
  | "DateTime";

export interface EditFieldDef {
  name: string;
  dataType: FieldDataType;
  nullable: boolean;
  defaultValue?: unknown;
  width?: number | null;
  primaryKey?: boolean;
  autoGenerated?: boolean;
}

export type FeatureSyncState = "unchanged" | "inserted" | "updated" | "deleted";

export interface EditFeature {
  clientId: string;
  fid?: number | null;
  primaryKeyValues?: Record<string, unknown> | null;
  geometry: GeoJsonGeometry | null;
  properties: Record<string, unknown>;
  state: FeatureSyncState;
}

export type EditSourceKind =
  | { kind: "newLayer" }
  | { kind: "vectorFile"; path: string; layerName: string; driver: string; encoding?: string | null }
  | {
    kind: "databaseTable";
    connectionId: string;
    schema: string;
    table: string;
    geometryColumn: string;
    primaryKeys: string[];
    srid?: number | null;
  }
  | {
    kind: "databaseQuery";
    connectionId: string;
    sql: string;
    geometryColumn: string;
    srid?: number | null;
  };

type UndoCommand =
  | { kind: "addFeature"; index: number; feature: EditFeature }
  | { kind: "deleteFeature"; index: number; feature: EditFeature; wasTombstoned: boolean }
  | { kind: "replaceFeature"; index: number; before: EditFeature; after: EditFeature }
  | {
    kind: "replaceSchema";
    beforeFields: EditFieldDef[];
    afterFields: EditFieldDef[];
    beforeFeatures: EditFeature[];
    afterFeatures: EditFeature[];
  };

export interface EditLayerSession {
  layerName: string;
  geometryType: EditGeometryType;
  crs: string;
  fields: EditFieldDef[];
  source: EditSourceKind;
  features: EditFeature[];
  deletedFeatures: EditFeature[];
  nextClientSeq: number;
  undoStack: UndoCommand[];
  redoStack: UndoCommand[];
}

export interface EditLayerDiffSummary {
  insertedCount: number;
  updatedCount: number;
  deletedCount: number;
  totalChanges: number;
}

export interface GeometryValidationResult {
  valid: boolean;
  reasons: string[];
  usedGeos: boolean;
  repairedGeometry?: GeoJsonGeometry;
}

const MAX_UNDO_STEPS = 200;

function cloneJson<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function isCompatibleGeoJsonType(expected: EditGeometryType, actual: string): boolean {
  if (expected === "Point" || expected === "MultiPoint") {
    return actual === "Point" || actual === "MultiPoint";
  }
  if (expected === "LineString" || expected === "MultiLineString") {
    return actual === "LineString" || actual === "MultiLineString";
  }
  return actual === "Polygon" || actual === "MultiPolygon";
}

export function validateFieldSchema(fields: ReadonlyArray<EditFieldDef>): void {
  const seen = new Set<string>();
  for (const field of fields) {
    const trimmed = field.name.trim();
    if (!trimmed) {
      throw new Error("属性字段名称不能为空");
    }
    const lower = trimmed.toLowerCase();
    if (lower === "geom" || lower === "geometry") {
      throw new Error(`属性字段名称 "${trimmed}" 与保留几何列名冲突`);
    }
    if (seen.has(lower)) {
      throw new Error(`属性字段名称 "${trimmed}" 重复（不区分大小写）`);
    }
    seen.add(lower);
  }
}

export function coerceValueForField(val: unknown, field: EditFieldDef): unknown {
  if (val === null || val === undefined) return null;
  switch (field.dataType) {
    case "String":
    case "Date":
    case "DateTime":
      if (typeof val === "string") return val;
      if (typeof val === "number" || typeof val === "boolean") return String(val);
      return JSON.stringify(val);
    case "Integer": {
      if (typeof val === "number" && Number.isFinite(val)) {
        const i = Math.trunc(val);
        return Math.max(-2147483648, Math.min(2147483647, i));
      }
      if (typeof val === "boolean") return val ? 1 : 0;
      if (typeof val === "string" && val.trim() !== "") {
        const parsed = Number(val.trim());
        if (Number.isInteger(parsed) && parsed >= -2147483648 && parsed <= 2147483647) return parsed;
      }
      return null;
    }
    case "Integer64": {
      if (typeof val === "number" && Number.isFinite(val)) return Math.trunc(val);
      if (typeof val === "boolean") return val ? 1 : 0;
      if (typeof val === "string" && val.trim() !== "") {
        const parsed = Number(val.trim());
        if (Number.isSafeInteger(parsed)) return parsed;
      }
      return null;
    }
    case "Real": {
      if (typeof val === "number" && Number.isFinite(val)) return val;
      if (typeof val === "boolean") return val ? 1 : 0;
      if (typeof val === "string" && val.trim() !== "") {
        const parsed = Number(val.trim());
        if (Number.isFinite(parsed)) return parsed;
      }
      return null;
    }
    case "Boolean": {
      if (typeof val === "boolean") return val;
      if (typeof val === "number") return val !== 0;
      if (typeof val === "string") {
        const lower = val.trim().toLowerCase();
        if (["true", "1", "yes", "t"].includes(lower)) return true;
        if (["false", "0", "no", "f"].includes(lower)) return false;
      }
      return null;
    }
  }
}

function isNonLiteralDefaultExpression(raw: string, dataType: FieldDataType): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  if (
    /^(current_timestamp|current_date|current_time|localtime|localtimestamp|current_user|session_user|user|sysdate|systimestamp|null)$/i.test(lower)
    || /^[a-z_][a-z0-9_.]*\s*\(.*\)$/i.test(lower)
    || /::\s*[a-z_][a-z0-9_ ]*$/i.test(lower)
    || /^\(.*\)$/.test(lower)
  ) {
    return true;
  }
  if (dataType === "Date") {
    return !/^\d{4}-\d{2}-\d{2}$/.test(trimmed);
  }
  if (dataType === "DateTime") {
    return !/^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?$/i.test(trimmed);
  }
  return false;
}

function defaultValueForField(field: EditFieldDef): unknown {
  if (field.defaultValue !== undefined && field.defaultValue !== null) {
    if (typeof field.defaultValue !== "string" || !isNonLiteralDefaultExpression(field.defaultValue, field.dataType)) {
      const coerced = coerceValueForField(field.defaultValue, field);
      if (coerced !== null) return coerced;
    }
  }
  if (field.nullable || field.autoGenerated) return null;
  switch (field.dataType) {
    case "String": return "";
    case "Integer":
    case "Integer64":
    case "Real": return 0;
    case "Boolean": return false;
    case "Date": return "1970-01-01";
    case "DateTime": return "1970-01-01T00:00:00Z";
  }
}

export function createNewEditSession(
  layerName: string,
  geometryType: EditGeometryType,
  crs = "EPSG:4326",
  fields: ReadonlyArray<EditFieldDef> = [],
): EditLayerSession {
  const trimmed = layerName.trim();
  if (!trimmed) throw new Error("图层名称不能为空");
  validateFieldSchema(fields);
  return {
    layerName: trimmed,
    geometryType,
    crs: crs.trim() || "EPSG:4326",
    fields: fields.map((f) => ({ ...f })),
    source: { kind: "newLayer" },
    features: [],
    deletedFeatures: [],
    nextClientSeq: 1,
    undoStack: [],
    redoStack: [],
  };
}

export function createLoadedEditSession(
  layerName: string,
  geometryType: EditGeometryType,
  crs: string,
  fields: ReadonlyArray<EditFieldDef>,
  source: EditSourceKind,
  features: ReadonlyArray<EditFeature>,
): EditLayerSession {
  const trimmed = layerName.trim();
  if (!trimmed) throw new Error("图层名称不能为空");
  validateFieldSchema(fields);
  return {
    layerName: trimmed,
    geometryType,
    crs: crs.trim() || "EPSG:4326",
    fields: fields.map((f) => ({ ...f })),
    source: cloneJson(source),
    features: features.map((f) => cloneJson(f)),
    deletedFeatures: [],
    nextClientSeq: features.length + 1,
    undoStack: [],
    redoStack: [],
  };
}

export function canWriteBackSession(session: EditLayerSession): { allowed: boolean; reason?: string } {
  switch (session.source.kind) {
    case "databaseTable":
      if (session.source.primaryKeys.length === 0) {
        return {
          allowed: false,
          reason: "当前数据库表缺少主键，无法写回原表；请使用「另存为新表」或「导出矢量文件」",
        };
      }
      if (!session.source.geometryColumn.trim()) {
        return {
          allowed: false,
          reason: "未能识别原表几何列名，无法写回原表；请使用「另存为新表」",
        };
      }
      return { allowed: true };
    case "newLayer":
      return {
        allowed: false,
        reason: "新建图层无对应原表，请使用「另存为新表」或「导出矢量文件」",
      };
    case "vectorFile":
      return {
        allowed: false,
        reason: "矢量文件来源不支持直接写回数据库原表，请使用「另存为新表」或「导出矢量文件」",
      };
    case "databaseQuery":
      return {
        allowed: false,
        reason: "SQL 查询结果集无单一可写回基表，请使用「另存为新表」或「导出矢量文件」",
      };
  }
}

export function getEditDiffSummary(session: EditLayerSession): EditLayerDiffSummary {
  let insertedCount = 0;
  let updatedCount = 0;
  for (const f of session.features) {
    if (f.state === "inserted") insertedCount += 1;
    else if (f.state === "updated") updatedCount += 1;
  }
  const deletedCount = session.deletedFeatures.length;
  return {
    insertedCount,
    updatedCount,
    deletedCount,
    totalChanges: insertedCount + updatedCount + deletedCount,
  };
}

function pushUndo(session: EditLayerSession, cmd: UndoCommand): void {
  if (session.undoStack.length >= MAX_UNDO_STEPS) {
    session.undoStack.shift();
  }
  session.undoStack.push(cmd);
  session.redoStack = [];
}

export function undoEditSession(session: EditLayerSession): boolean {
  const cmd = session.undoStack.pop();
  if (!cmd) return false;
  switch (cmd.kind) {
    case "addFeature":
      if (cmd.index >= 0 && cmd.index < session.features.length) {
        session.features.splice(cmd.index, 1);
      }
      break;
    case "deleteFeature":
      if (cmd.wasTombstoned) {
        for (let i = session.deletedFeatures.length - 1; i >= 0; i -= 1) {
          if (session.deletedFeatures[i]?.clientId === cmd.feature.clientId) {
            session.deletedFeatures.splice(i, 1);
            break;
          }
        }
      }
      session.features.splice(Math.min(cmd.index, session.features.length), 0, cloneJson(cmd.feature));
      break;
    case "replaceFeature":
      if (cmd.index >= 0 && cmd.index < session.features.length) {
        session.features[cmd.index] = cloneJson(cmd.before);
      }
      break;
    case "replaceSchema":
      session.fields = cloneJson(cmd.beforeFields);
      session.features = cloneJson(cmd.beforeFeatures);
      break;
  }
  session.redoStack.push(cmd);
  return true;
}

export function redoEditSession(session: EditLayerSession): boolean {
  const cmd = session.redoStack.pop();
  if (!cmd) return false;
  switch (cmd.kind) {
    case "addFeature":
      session.features.splice(Math.min(cmd.index, session.features.length), 0, cloneJson(cmd.feature));
      break;
    case "deleteFeature": {
      if (cmd.index >= 0 && cmd.index < session.features.length) {
        const [removed] = session.features.splice(cmd.index, 1);
        if (cmd.wasTombstoned && removed) {
          session.deletedFeatures.push({ ...removed, state: "deleted" });
        }
      } else if (cmd.wasTombstoned) {
        session.deletedFeatures.push({ ...cloneJson(cmd.feature), state: "deleted" });
      }
      break;
    }
    case "replaceFeature":
      if (cmd.index >= 0 && cmd.index < session.features.length) {
        session.features[cmd.index] = cloneJson(cmd.after);
      }
      break;
    case "replaceSchema":
      session.fields = cloneJson(cmd.afterFields);
      session.features = cloneJson(cmd.afterFeatures);
      break;
  }
  session.undoStack.push(cmd);
  return true;
}

export function addEditFeature(
  session: EditLayerSession,
  geometry: GeoJsonGeometry,
  properties: Record<string, unknown> = {},
): number {
  const validation = validateEditGeometry(geometry, session.geometryType);
  if (!validation.valid) {
    throw new Error(`新建几何无效: ${validation.reasons.join("; ")}`);
  }
  const props: Record<string, unknown> = {};
  for (const field of session.fields) {
    const raw = properties[field.name];
    props[field.name] = raw !== undefined && raw !== null ? coerceValueForField(raw, field) : defaultValueForField(field);
  }
  const feature: EditFeature = {
    clientId: `f_${session.nextClientSeq++}`,
    fid: null,
    primaryKeyValues: null,
    geometry: cloneJson(geometry),
    properties: props,
    state: "inserted",
  };
  const idx = session.features.length;
  session.features.push(cloneJson(feature));
  pushUndo(session, { kind: "addFeature", index: idx, feature });
  return idx;
}

export function deleteEditFeature(session: EditLayerSession, featureIndex: number): void {
  if (featureIndex < 0 || featureIndex >= session.features.length) {
    throw new Error(`要素索引 ${featureIndex} 超出范围`);
  }
  const [original] = session.features.splice(featureIndex, 1);
  if (!original) return;
  const wasTombstoned = original.state !== "inserted";
  if (wasTombstoned) {
    session.deletedFeatures.push({ ...cloneJson(original), state: "deleted" });
  }
  pushUndo(session, { kind: "deleteFeature", index: featureIndex, feature: original, wasTombstoned });
}

function applyFeatureMutation(
  session: EditLayerSession,
  featureIndex: number,
  nextGeom: GeoJsonGeometry | null,
  nextProps: Record<string, unknown> | null,
): void {
  const current = session.features[featureIndex];
  if (!current) throw new Error(`要素索引 ${featureIndex} 超出范围`);
  if (nextGeom) {
    const validation = validateEditGeometry(nextGeom, session.geometryType);
    if (!validation.valid) {
      throw new Error(`编辑后几何无效: ${validation.reasons.join("; ")}`);
    }
  }
  const before = cloneJson(current);
  const after = cloneJson(current);
  if (nextGeom) after.geometry = cloneJson(nextGeom);
  if (nextProps) after.properties = cloneJson(nextProps);
  if (after.state === "unchanged") after.state = "updated";
  session.features[featureIndex] = after;
  pushUndo(session, { kind: "replaceFeature", index: featureIndex, before, after: cloneJson(after) });
}

function translateCoord(coord: number[], dx: number, dy: number): number[] {
  return [coord[0]! + dx, coord[1]! + dy, ...coord.slice(2)];
}

export function translateGeoJsonGeometry(geom: GeoJsonGeometry, dx: number, dy: number): GeoJsonGeometry {
  switch (geom.type) {
    case "Point":
      return { type: "Point", coordinates: translateCoord(geom.coordinates, dx, dy) };
    case "LineString":
      return { type: "LineString", coordinates: geom.coordinates.map((c) => translateCoord(c, dx, dy)) };
    case "Polygon":
      return { type: "Polygon", coordinates: geom.coordinates.map((r) => r.map((c) => translateCoord(c, dx, dy))) };
    case "MultiPoint":
      return { type: "MultiPoint", coordinates: geom.coordinates.map((c) => translateCoord(c, dx, dy)) };
    case "MultiLineString":
      return { type: "MultiLineString", coordinates: geom.coordinates.map((l) => l.map((c) => translateCoord(c, dx, dy))) };
    case "MultiPolygon":
      return { type: "MultiPolygon", coordinates: geom.coordinates.map((p) => p.map((r) => r.map((c) => translateCoord(c, dx, dy)))) };
    case "GeometryCollection":
      return { type: "GeometryCollection", geometries: geom.geometries.map((g) => translateGeoJsonGeometry(g, dx, dy)) };
  }
}

export function moveEditFeature(session: EditLayerSession, featureIndex: number, dx: number, dy: number): void {
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) throw new Error("平移量必须为有限数值");
  const feat = session.features[featureIndex];
  if (!feat?.geometry) throw new Error("目标要素缺少几何");
  const moved = translateGeoJsonGeometry(feat.geometry, dx, dy);
  applyFeatureMutation(session, featureIndex, moved, null);
}

type VertexMutation =
  | { kind: "move"; vertexIndex: number; newXy: [number, number] }
  | { kind: "insert"; segmentIndex: number; newXy: [number, number] }
  | { kind: "delete"; vertexIndex: number }
  | { kind: "adjustEdge"; segmentIndex: number; dx: number; dy: number };

function replaceCoordXy(existing: number[], newXy: [number, number]): number[] {
  return [newXy[0], newXy[1], ...existing.slice(2)];
}

function mutateSequence(pts: number[][], isRing: boolean, op: VertexMutation): number[][] {
  const out = pts.map((c) => [...c]);
  switch (op.kind) {
    case "move": {
      if (op.vertexIndex < 0 || op.vertexIndex >= out.length) throw new Error("节点索引超出范围");
      const updated = replaceCoordXy(out[op.vertexIndex]!, op.newXy);
      out[op.vertexIndex] = updated;
      if (isRing && out.length >= 2) {
        const last = out.length - 1;
        if (op.vertexIndex === 0) out[last] = [...updated];
        else if (op.vertexIndex === last) out[0] = [...updated];
      }
      return out;
    }
    case "insert": {
      if (out.length < 2 || op.segmentIndex < 0 || op.segmentIndex >= out.length - 1) {
        throw new Error("线段索引超出范围");
      }
      out.splice(op.segmentIndex + 1, 0, [op.newXy[0], op.newXy[1]]);
      return out;
    }
    case "delete": {
      const minPts = isRing ? 4 : 2;
      if (out.length <= minPts) {
        throw new Error(isRing ? "多边形环至少需要保留 3 个独立顶点（4 个闭合节点）" : "线要素至少需要保留 2 个节点");
      }
      if (op.vertexIndex < 0 || op.vertexIndex >= out.length) throw new Error("节点索引超出范围");
      const last = out.length - 1;
      if (isRing && (op.vertexIndex === 0 || op.vertexIndex === last)) {
        out.shift();
        out[out.length - 1] = [...out[0]!];
      } else {
        out.splice(op.vertexIndex, 1);
      }
      return out;
    }
    case "adjustEdge": {
      if (out.length < 2 || op.segmentIndex < 0 || op.segmentIndex >= out.length - 1) {
        throw new Error("边界线段索引超出范围");
      }
      const p0 = translateCoord(out[op.segmentIndex]!, op.dx, op.dy);
      const p1 = translateCoord(out[op.segmentIndex + 1]!, op.dx, op.dy);
      out[op.segmentIndex] = p0;
      out[op.segmentIndex + 1] = p1;
      if (isRing && out.length >= 2) {
        const last = out.length - 1;
        if (op.segmentIndex === 0) out[last] = [...p0];
        if (op.segmentIndex + 1 === last) out[0] = [...p1];
      }
      return out;
    }
  }
}

function editGeometryVertex(geom: GeoJsonGeometry, partIndex: number, op: VertexMutation): GeoJsonGeometry {
  switch (geom.type) {
    case "Point":
      if (partIndex !== 0) throw new Error("Part index out of range");
      if (op.kind !== "move" || op.vertexIndex !== 0) throw new Error("点要素仅支持移动节点");
      return { type: "Point", coordinates: replaceCoordXy(geom.coordinates, op.newXy) };
    case "MultiPoint": {
      if (partIndex < 0 || partIndex >= geom.coordinates.length) throw new Error("Part index out of range");
      if (op.kind !== "move" || op.vertexIndex !== 0) throw new Error("多点要素仅支持移动节点");
      const next = geom.coordinates.map((c, idx) => (idx === partIndex ? replaceCoordXy(c, op.newXy) : [...c]));
      return { type: "MultiPoint", coordinates: next };
    }
    case "LineString":
      if (partIndex !== 0) throw new Error("Part index out of range");
      return { type: "LineString", coordinates: mutateSequence(geom.coordinates, false, op) };
    case "MultiLineString": {
      if (partIndex < 0 || partIndex >= geom.coordinates.length) throw new Error("Part index out of range");
      const next = geom.coordinates.map((l, idx) => (idx === partIndex ? mutateSequence(l, false, op) : l.map((c) => [...c])));
      return { type: "MultiLineString", coordinates: next };
    }
    case "Polygon": {
      if (partIndex < 0 || partIndex >= geom.coordinates.length) throw new Error("Ring index out of range");
      const next = geom.coordinates.map((r, idx) => (idx === partIndex ? mutateSequence(r, true, op) : r.map((c) => [...c])));
      return { type: "Polygon", coordinates: next };
    }
    case "MultiPolygon": {
      let cursor = 0;
      let matched = false;
      const next = geom.coordinates.map((poly) => {
        const rings = poly.map((r) => {
          const idx = cursor++;
          if (idx === partIndex) {
            matched = true;
            return mutateSequence(r, true, op);
          }
          return r.map((c) => [...c]);
        });
        return rings;
      });
      if (!matched) throw new Error("Part index out of range");
      return { type: "MultiPolygon", coordinates: next };
    }
    default:
      throw new Error(`Unsupported geometry type for vertex edit: ${geom.type}`);
  }
}

export function moveEditVertex(
  session: EditLayerSession,
  featureIndex: number,
  partIndex: number,
  vertexIndex: number,
  newXy: [number, number],
): void {
  if (!Number.isFinite(newXy[0]) || !Number.isFinite(newXy[1])) throw new Error("节点坐标必须为有限数值");
  const feat = session.features[featureIndex];
  if (!feat?.geometry) throw new Error("目标要素缺少几何");
  const updated = editGeometryVertex(feat.geometry, partIndex, { kind: "move", vertexIndex, newXy });
  applyFeatureMutation(session, featureIndex, updated, null);
}

export function insertEditVertex(
  session: EditLayerSession,
  featureIndex: number,
  partIndex: number,
  segmentIndex: number,
  newXy: [number, number],
): void {
  if (!Number.isFinite(newXy[0]) || !Number.isFinite(newXy[1])) throw new Error("节点坐标必须为有限数值");
  const feat = session.features[featureIndex];
  if (!feat?.geometry) throw new Error("目标要素缺少几何");
  const updated = editGeometryVertex(feat.geometry, partIndex, { kind: "insert", segmentIndex, newXy });
  applyFeatureMutation(session, featureIndex, updated, null);
}

export function deleteEditVertex(
  session: EditLayerSession,
  featureIndex: number,
  partIndex: number,
  vertexIndex: number,
): void {
  const feat = session.features[featureIndex];
  if (!feat?.geometry) throw new Error("目标要素缺少几何");
  const updated = editGeometryVertex(feat.geometry, partIndex, { kind: "delete", vertexIndex });
  applyFeatureMutation(session, featureIndex, updated, null);
}

export function adjustEditEdge(
  session: EditLayerSession,
  featureIndex: number,
  partIndex: number,
  segmentIndex: number,
  dx: number,
  dy: number,
): void {
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) throw new Error("边界平移量必须为有限数值");
  const feat = session.features[featureIndex];
  if (!feat?.geometry) throw new Error("目标要素缺少几何");
  const updated = editGeometryVertex(feat.geometry, partIndex, { kind: "adjustEdge", segmentIndex, dx, dy });
  applyFeatureMutation(session, featureIndex, updated, null);
}

export function updateEditAttributes(
  session: EditLayerSession,
  featureIndex: number,
  updates: Record<string, unknown>,
): void {
  const feat = session.features[featureIndex];
  if (!feat) throw new Error(`要素索引 ${featureIndex} 超出范围`);
  const nextProps = { ...feat.properties };
  for (const [key, val] of Object.entries(updates)) {
    const field = session.fields.find((f) => f.name === key);
    if (field) {
      const coerced = coerceValueForField(val, field);
      if (coerced === null && !field.nullable && !field.autoGenerated) {
        throw new Error(`字段 "${field.name}" 不能为空`);
      }
      nextProps[key] = coerced;
    } else {
      nextProps[key] = val;
    }
  }
  applyFeatureMutation(session, featureIndex, null, nextProps);
}

export function updateEditFieldSchema(
  session: EditLayerSession,
  newFields: ReadonlyArray<EditFieldDef>,
): void {
  validateFieldSchema(newFields);
  const beforeFields = cloneJson(session.fields);
  const beforeFeatures = cloneJson(session.features);
  const afterFields = newFields.map((f) => ({ ...f }));
  const afterFeatures = session.features.map((feat) => {
    const nextProps: Record<string, unknown> = {};
    for (const field of afterFields) {
      const cur = feat.properties[field.name];
      nextProps[field.name] = cur !== undefined && cur !== null ? coerceValueForField(cur, field) : defaultValueForField(field);
    }
    return {
      ...cloneJson(feat),
      properties: nextProps,
      state: feat.state === "unchanged" ? ("updated" as const) : feat.state,
    };
  });
  session.fields = afterFields;
  session.features = afterFeatures;
  pushUndo(session, {
    kind: "replaceSchema",
    beforeFields,
    afterFields: cloneJson(afterFields),
    beforeFeatures,
    afterFeatures: cloneJson(afterFeatures),
  });
}

// ---------------------------------------------------------------------------
// Structural Geometry Validity
// ---------------------------------------------------------------------------

function orient2d(a: [number, number], b: [number, number], c: [number, number]): number {
  return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
}

function onSegment2d(a: [number, number], b: [number, number], p: [number, number]): boolean {
  const eps = 1e-12;
  return (
    p[0] >= Math.min(a[0], b[0]) - eps
    && p[0] <= Math.max(a[0], b[0]) + eps
    && p[1] >= Math.min(a[1], b[1]) - eps
    && p[1] <= Math.max(a[1], b[1]) + eps
  );
}

function segmentsIntersect2d(a1: [number, number], a2: [number, number], b1: [number, number], b2: [number, number]): boolean {
  if (
    Math.max(a1[0], a2[0]) < Math.min(b1[0], b2[0])
    || Math.max(b1[0], b2[0]) < Math.min(a1[0], a2[0])
    || Math.max(a1[1], a2[1]) < Math.min(b1[1], b2[1])
    || Math.max(b1[1], b2[1]) < Math.min(a1[1], a2[1])
  ) {
    return false;
  }
  const o1 = orient2d(a1, a2, b1);
  const o2 = orient2d(a1, a2, b2);
  const o3 = orient2d(b1, b2, a1);
  const o4 = orient2d(b1, b2, a2);
  const eps = 1e-12;

  if (((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps)) && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))) {
    return true;
  }
  if (Math.abs(o1) <= eps && onSegment2d(a1, a2, b1)) return true;
  if (Math.abs(o2) <= eps && onSegment2d(a1, a2, b2)) return true;
  if (Math.abs(o3) <= eps && onSegment2d(b1, b2, a1)) return true;
  if (Math.abs(o4) <= eps && onSegment2d(b1, b2, a2)) return true;
  return false;
}

function parseFiniteSeq(coords: unknown, reasons: string[]): Array<[number, number]> | null {
  if (!Array.isArray(coords)) {
    reasons.push("坐标序列格式非法");
    return null;
  }
  const out: Array<[number, number]> = [];
  for (const c of coords) {
    if (!Array.isArray(c) || c.length < 2) {
      reasons.push("坐标维度不足 2 维");
      return null;
    }
    const x = Number(c[0]);
    const y = Number(c[1]);
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
      reasons.push("坐标包含 NaN 或 Infinity");
      return null;
    }
    out.push([x, y]);
  }
  return out;
}

function validateLineSeq(pts: Array<[number, number]>, reasons: string[]): void {
  if (pts.length < 2) {
    reasons.push("线要素至少需要 2 个顶点");
    return;
  }
  let len = 0;
  for (let i = 0; i < pts.length - 1; i += 1) {
    len += Math.hypot(pts[i + 1]![0] - pts[i]![0], pts[i + 1]![1] - pts[i]![1]);
  }
  if (len <= 1e-15) reasons.push("线要素总长度为零");
}

function validateRingSeq(pts: Array<[number, number]>, reasons: string[]): void {
  if (pts.length < 4) {
    reasons.push(`多边形环点数不足（当前 ${pts.length}，至少需要 4 个闭合点）`);
    return;
  }
  const first = pts[0]!;
  const last = pts[pts.length - 1]!;
  if (Math.abs(first[0] - last[0]) > 1e-11 || Math.abs(first[1] - last[1]) > 1e-11) {
    reasons.push("多边形环首尾未闭合");
    return;
  }
  let area2 = 0;
  for (let i = 0; i < pts.length - 1; i += 1) {
    area2 += pts[i]![0] * pts[i + 1]![1] - pts[i + 1]![0] * pts[i]![1];
  }
  if (Math.abs(area2) <= 1e-16) {
    reasons.push("多边形环面积为零（退化环）");
  }
  const segCount = pts.length - 1;
  if (segCount <= 2000) {
    for (let i = 0; i < segCount; i += 1) {
      for (let j = i + 1; j < segCount; j += 1) {
        if (j === i + 1 || (i === 0 && j === segCount - 1)) continue;
        if (segmentsIntersect2d(pts[i]!, pts[i + 1]!, pts[j]!, pts[j + 1]!)) {
          reasons.push("多边形边界存在自相交");
          return;
        }
      }
    }
  }
}

export function validateEditGeometry(
  geom: GeoJsonGeometry | Record<string, unknown> | null | undefined,
  expectedType?: EditGeometryType,
): GeometryValidationResult {
  const reasons: string[] = [];
  if (!geom || typeof geom.type !== "string") {
    return { valid: false, reasons: ["几何对象缺少 type 字段"], usedGeos: false };
  }
  if (expectedType && !isCompatibleGeoJsonType(expectedType, geom.type)) {
    reasons.push(`几何类型 ${geom.type} 与图层类型 ${expectedType} 不匹配`);
  }
  switch (geom.type) {
    case "Point":
      parseFiniteSeq([(geom as { coordinates?: unknown }).coordinates], reasons);
      break;
    case "MultiPoint": {
      const pts = parseFiniteSeq((geom as { coordinates?: unknown }).coordinates, reasons);
      if (pts && pts.length === 0) reasons.push("MultiPoint 不能为空");
      break;
    }
    case "LineString": {
      const pts = parseFiniteSeq((geom as { coordinates?: unknown }).coordinates, reasons);
      if (pts) validateLineSeq(pts, reasons);
      break;
    }
    case "MultiLineString": {
      const lines = (geom as { coordinates?: unknown }).coordinates;
      if (!Array.isArray(lines) || lines.length === 0) {
        reasons.push("MultiLineString 不能为空");
      } else {
        for (const line of lines) {
          const pts = parseFiniteSeq(line, reasons);
          if (pts) validateLineSeq(pts, reasons);
        }
      }
      break;
    }
    case "Polygon": {
      const rings = (geom as { coordinates?: unknown }).coordinates;
      if (!Array.isArray(rings) || rings.length === 0) {
        reasons.push("Polygon 至少需要 1 个外环");
      } else {
        for (const ring of rings) {
          const pts = parseFiniteSeq(ring, reasons);
          if (pts) validateRingSeq(pts, reasons);
        }
      }
      break;
    }
    case "MultiPolygon": {
      const polys = (geom as { coordinates?: unknown }).coordinates;
      if (!Array.isArray(polys) || polys.length === 0) {
        reasons.push("MultiPolygon 不能为空");
      } else {
        for (const poly of polys) {
          if (!Array.isArray(poly) || poly.length === 0) {
            reasons.push("MultiPolygon 子多边形缺少外环");
          } else {
            for (const ring of poly) {
              const pts = parseFiniteSeq(ring, reasons);
              if (pts) validateRingSeq(pts, reasons);
            }
          }
        }
      }
      break;
    }
    default:
      reasons.push(`不支持的几何类型: ${geom.type}`);
  }
  return { valid: reasons.length === 0, reasons, usedGeos: false };
}

// ---------------------------------------------------------------------------
// Deterministic GeoJSON Staging Serializer
// ---------------------------------------------------------------------------

function buildGeoJsonCrsObject(crs: string): Record<string, unknown> | null {
  const trimmed = crs.trim();
  if (!trimmed) return null;
  const epsgMatch = trimmed.match(/^epsg:(\d+)$/i);
  if (epsgMatch) {
    return {
      type: "name",
      properties: { name: `urn:ogc:def:crs:EPSG::${epsgMatch[1]}` },
    };
  }
  return { type: "name", properties: { name: trimmed } };
}

export function serializeEditedLayerToGeoJson(session: Pick<EditLayerSession, "layerName" | "crs" | "fields" | "features">): string {
  const featuresJson: Array<Record<string, unknown>> = [];
  for (const feat of session.features) {
    if (feat.state === "deleted") continue;
    const props: Record<string, unknown> = {};
    for (const field of session.fields) {
      const raw = feat.properties[field.name];
      props[field.name] = raw !== undefined ? coerceValueForField(raw, field) : null;
    }
    const obj: Record<string, unknown> = { type: "Feature" };
    if (feat.fid !== undefined && feat.fid !== null) obj.id = feat.fid;
    obj.properties = props;
    obj.geometry = feat.geometry ?? null;
    featuresJson.push(obj);
  }
  const crsObj = buildGeoJsonCrsObject(session.crs);
  return JSON.stringify({
    type: "FeatureCollection",
    name: session.layerName,
    ...(crsObj ? { crs: crsObj } : {}),
    features: featuresJson,
  }, null, 2);
}

function prototypeGeometryFor(geomType: EditGeometryType): GeoJsonGeometry {
  switch (geomType) {
    case "Point": return { type: "Point", coordinates: [0, 0] };
    case "MultiPoint": return { type: "MultiPoint", coordinates: [[0, 0]] };
    case "LineString": return { type: "LineString", coordinates: [[0, 0], [1, 1]] };
    case "MultiLineString": return { type: "MultiLineString", coordinates: [[[0, 0], [1, 1]]] };
    case "Polygon": return { type: "Polygon", coordinates: [[[0, 0], [1, 0], [1, 1], [0, 0]]] };
    case "MultiPolygon": return { type: "MultiPolygon", coordinates: [[[[0, 0], [1, 0], [1, 1], [0, 0]]]] };
  }
}

function prototypeValueFor(field: EditFieldDef): unknown {
  switch (field.dataType) {
    case "String": return "";
    case "Integer":
    case "Integer64": return 0;
    case "Real": return 0.0;
    case "Boolean": return false;
    case "Date": return "2000-01-01";
    case "DateTime": return "2000-01-01T00:00:00Z";
  }
}

/**
 * Produces a 1-prototype-feature GeoJSON string so `GdalService.convert(..., "-where", "1=0")`
 * preserves custom attribute field types, geometry type, and CRS when exporting 0-feature layers.
 */
export function serializeEmptyPrototypeGeoJson(
  session: Pick<EditLayerSession, "layerName" | "geometryType" | "crs" | "fields">,
): string {
  const props: Record<string, unknown> = {};
  for (const field of session.fields) {
    props[field.name] = prototypeValueFor(field);
  }
  const crsObj = buildGeoJsonCrsObject(session.crs);
  return JSON.stringify({
    type: "FeatureCollection",
    name: session.layerName,
    ...(crsObj ? { crs: crsObj } : {}),
    features: [{
      type: "Feature",
      properties: props,
      geometry: prototypeGeometryFor(session.geometryType),
    }],
  });
}
