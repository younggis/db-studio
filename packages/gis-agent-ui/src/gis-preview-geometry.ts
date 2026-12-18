export interface PreviewPoint { x: number; y: number }
export interface PreviewExtent { minX: number; minY: number; maxX: number; maxY: number }
export interface PreviewMapFeature {
  geometry?: unknown;
  properties?: Record<string, unknown>;
}
export interface PreviewMapShape { kind: "point" | "line" | "polygon"; featureIndex: number; paths: PreviewPoint[][] }
export interface PreviewProjection {
  scale: number;
  toSvg(point: PreviewPoint): PreviewPoint;
  toWorld(point: PreviewPoint): PreviewPoint;
}

const WIDTH = 640;
const HEIGHT = 320;
const VERTEX_BUDGET = 2_000_000;
const FEATURE_VERTEX_BUDGET = 500_000;

function asObject(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : {};
}

function readPoint(value: unknown): PreviewPoint | undefined {
  if (!Array.isArray(value) || value.length < 2) return undefined;
  const x = value[0], y = value[1];
  return typeof x === "number" && Number.isFinite(x) && typeof y === "number" && Number.isFinite(y)
    ? { x, y }
    : undefined;
}

function sampledIndices(total: number, count: number): number[] {
  if (count <= 0) return [];
  if (count >= total) return Array.from({ length: total }, (_, index) => index);
  if (count === 1) return [Math.floor((total - 1) / 2)];
  return Array.from({ length: count }, (_, index) => Math.round(index * (total - 1) / (count - 1)));
}

function readPoints(value: unknown, budget: { remaining: number; truncated: boolean }, maximumPoints = Number.MAX_SAFE_INTEGER): PreviewPoint[] {
  if (!Array.isArray(value)) return [];
  const count = Math.min(value.length, budget.remaining, maximumPoints);
  if (count === 0) {
    if (value.length > 0) budget.truncated = true;
    return [];
  }
  const points: PreviewPoint[] = [];
  for (const sampleIndex of sampledIndices(value.length, count)) {
    const point = readPoint(value[sampleIndex]);
    if (!point) return [];
    points.push(point);
  }
  budget.remaining -= points.length;
  if (points.length < value.length) budget.truncated = true;
  return points;
}

function collectGeometry(
  geometry: unknown,
  featureIndex: number,
  shapes: PreviewMapShape[],
  budget: { remaining: number; truncated: boolean },
  depth = 0,
): void {
  if (depth > 8 || budget.remaining <= 0) {
    if (budget.remaining <= 0) budget.truncated = true;
    return;
  }
  const object = asObject(geometry);
  const type = typeof object.type === "string" ? object.type : "";
  const coordinates = object.coordinates;
  if (type === "GeometryCollection") {
    if (Array.isArray(object.geometries)) {
      for (const child of object.geometries) {
        collectGeometry(child, featureIndex, shapes, budget, depth + 1);
        if (budget.remaining <= 0) break;
      }
    }
    return;
  }

  const addPath = (raw: unknown, kind: "line" | "polygon", maximumPoints = budget.remaining) => {
    const points = readPoints(raw, budget, maximumPoints);
    if (points.length > 0) shapes.push({ kind, featureIndex, paths: [points] });
  };
  const addPolygon = (raw: unknown, maximumVertices = budget.remaining) => {
    if (!Array.isArray(raw)) return;
    const rings: PreviewPoint[][] = [];
    const minimumSuffix = new Array<number>(raw.length + 1).fill(0);
    for (let ring = raw.length - 1; ring >= 0; ring -= 1) {
      const points = raw[ring];
      minimumSuffix[ring] = minimumSuffix[ring + 1]! + Math.min(4, Array.isArray(points) ? points.length : 0);
    }
    let localRemaining = Math.min(maximumVertices, budget.remaining);
    for (let ring = 0; ring < raw.length; ring += 1) {
      const ringValue = raw[ring];
      const canKeepAllRings = localRemaining >= minimumSuffix[ring]!;
      const futureMinimum = canKeepAllRings ? minimumSuffix[ring + 1]! : 0;
      const points = readPoints(ringValue, budget, Math.max(0, localRemaining - futureMinimum));
      if (points.length > 0) rings.push(points);
      localRemaining -= points.length;
      if (localRemaining <= 0) break;
    }
    if (rings.length > 0) shapes.push({ kind: "polygon", featureIndex, paths: rings });
  };

  if (type === "Point") {
    const point = readPoint(coordinates);
    if (point) {
      if (budget.remaining <= 0) budget.truncated = true;
      else { shapes.push({ kind: "point", featureIndex, paths: [[point]] }); budget.remaining -= 1; }
    }
  } else if (type === "MultiPoint") {
    for (const point of readPoints(coordinates, budget)) shapes.push({ kind: "point", featureIndex, paths: [[point]] });
  } else if (type === "LineString") {
    addPath(coordinates, "line");
  } else if (type === "MultiLineString") {
    if (Array.isArray(coordinates)) {
      const lines = coordinates;
      const selectedCount = Math.min(lines.length, Math.floor(budget.remaining / 2));
      const selected = sampledIndices(lines.length, selectedCount);
      if (selectedCount < lines.length) budget.truncated = true;
      let selectedRemaining = selected.length;
      for (const lineIndex of selected) {
        const maximumPoints = Math.max(2, Math.floor(budget.remaining / selectedRemaining));
        addPath(lines[lineIndex], "line", maximumPoints);
        selectedRemaining -= 1;
      }
    }
  } else if (type === "Polygon") {
    addPolygon(coordinates);
  } else if (type === "MultiPolygon" && Array.isArray(coordinates)) {
    const polygons = coordinates;
    const selectedCount = Math.min(polygons.length, Math.floor(budget.remaining / 4));
    const selected = sampledIndices(polygons.length, selectedCount);
    if (selectedCount < polygons.length) budget.truncated = true;
    let selectedRemaining = selected.length;
    for (const polygonIndex of selected) {
      const maximumVertices = Math.max(4, Math.floor(budget.remaining / selectedRemaining));
      addPolygon(polygons[polygonIndex], maximumVertices);
      selectedRemaining -= 1;
    }
  }
}

export function buildPreviewShapes(features: PreviewMapFeature[]) {
  let remainingVertices = VERTEX_BUDGET;
  let truncated = false;
  const shapes: PreviewMapShape[] = [];
  for (let index = 0; index < features.length; index += 1) {
    if (remainingVertices <= 0) {
      if (index < features.length) truncated = true;
      break;
    }
    const fairShare = Math.max(1, Math.ceil(remainingVertices / (features.length - index)));
    const allocated = Math.min(FEATURE_VERTEX_BUDGET, fairShare);
    const featureBudget = { remaining: allocated, truncated: false };
    collectGeometry(features[index]?.geometry, index, shapes, featureBudget);
    remainingVertices -= allocated - featureBudget.remaining;
    truncated ||= featureBudget.truncated;
  }
  return { shapes, truncated };
}

export function boundsOfPreviewShapes(shapes: PreviewMapShape[]): PreviewExtent | undefined {
  const points = shapes.flatMap((shape) => shape.paths.flat());
  if (points.length === 0) return undefined;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const point of points) {
    minX = Math.min(minX, point.x);
    minY = Math.min(minY, point.y);
    maxX = Math.max(maxX, point.x);
    maxY = Math.max(maxY, point.y);
  }
  const dx = maxX - minX, dy = maxY - minY;
  const padX = dx === 0 ? 0.5 : dx * 0.06;
  const padY = dy === 0 ? 0.5 : dy * 0.06;
  return { minX: minX - padX, minY: minY - padY, maxX: maxX + padX, maxY: maxY + padY };
}

export function createPreviewProjection(extent: PreviewExtent): PreviewProjection {
  const scale = Math.min((WIDTH - 36) / (extent.maxX - extent.minX), (HEIGHT - 36) / (extent.maxY - extent.minY));
  const offsetX = (WIDTH - (extent.maxX - extent.minX) * scale) / 2;
  const offsetY = (HEIGHT - (extent.maxY - extent.minY) * scale) / 2;
  return {
    scale,
    toSvg(point: PreviewPoint): PreviewPoint {
      return { x: offsetX + (point.x - extent.minX) * scale, y: offsetY + (extent.maxY - point.y) * scale };
    },
    toWorld(point: PreviewPoint): PreviewPoint {
      return { x: extent.minX + (point.x - offsetX) / scale, y: extent.maxY - (point.y - offsetY) / scale };
    },
  };
}

function distanceToSegment(point: PreviewPoint, start: PreviewPoint, end: PreviewPoint): number {
  const dx = end.x - start.x, dy = end.y - start.y;
  const lengthSquared = dx * dx + dy * dy;
  if (lengthSquared === 0) return Math.hypot(point.x - start.x, point.y - start.y);
  const t = Math.max(0, Math.min(1, ((point.x - start.x) * dx + (point.y - start.y) * dy) / lengthSquared));
  return Math.hypot(point.x - (start.x + t * dx), point.y - (start.y + t * dy));
}

function pointInRing(point: PreviewPoint, ring: PreviewPoint[]): boolean {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const a = ring[i]!, b = ring[j]!;
    if ((a.y > point.y) !== (b.y > point.y)
      && point.x < ((b.x - a.x) * (point.y - a.y)) / ((b.y - a.y) || Number.EPSILON) + a.x) inside = !inside;
  }
  return inside;
}

export function identifyPreviewFeature(
  point: PreviewPoint,
  shapes: PreviewMapShape[],
  view: PreviewProjection,
  hitTolerance = 11,
): number | null {
  let closestFeature: number | null = null;
  let closestDistance = Infinity;
  for (const shape of shapes) {
    const paths = shape.paths.map((path) => path.map((world) => view.toSvg(world)));
    let distance = Infinity;
    if (shape.kind === "polygon" && paths[0] && pointInRing(point, paths[0])
      && !paths.slice(1).some((ring) => pointInRing(point, ring))) distance = 0;
    for (const path of paths) {
      if (shape.kind === "point" || path.length === 1) {
        const target = path[0];
        if (target) distance = Math.min(distance, Math.hypot(point.x - target.x, point.y - target.y));
        continue;
      }
      const segmentCount = shape.kind === "polygon" ? path.length : path.length - 1;
      for (let i = 0; i < segmentCount; i += 1) {
        const start = path[i], end = path[(i + 1) % path.length];
        if (start && end) distance = Math.min(distance, distanceToSegment(point, start, end));
      }
    }
    if (distance < closestDistance) { closestDistance = distance; closestFeature = shape.featureIndex; }
  }
  return closestDistance <= hitTolerance ? closestFeature : null;
}

export function zoomPreviewExtent(base: PreviewExtent, full: PreviewExtent, factor: number, anchor?: PreviewPoint): PreviewExtent {
  const fullWidth = full.maxX - full.minX, fullHeight = full.maxY - full.minY;
  const width = base.maxX - base.minX, height = base.maxY - base.minY;
  const minimumFactor = Math.max(fullWidth / 262_144 / width, fullHeight / 262_144 / height);
  const maximumFactor = Math.min(fullWidth * 64 / width, fullHeight * 64 / height);
  const scaleFactor = Math.max(minimumFactor, Math.min(maximumFactor, factor));
  const center = anchor ?? { x: (base.minX + base.maxX) / 2, y: (base.minY + base.maxY) / 2 };
  return {
    minX: center.x - (center.x - base.minX) * scaleFactor,
    maxX: center.x + (base.maxX - center.x) * scaleFactor,
    minY: center.y - (center.y - base.minY) * scaleFactor,
    maxY: center.y + (base.maxY - center.y) * scaleFactor,
  };
}

export function translatePreviewExtent(extent: PreviewExtent, dx: number, dy: number, projectionScale: number): PreviewExtent {
  const worldX = dx / projectionScale;
  const worldY = dy / projectionScale;
  return {
    minX: extent.minX - worldX, maxX: extent.maxX - worldX,
    minY: extent.minY + worldY, maxY: extent.maxY + worldY,
  };
}
