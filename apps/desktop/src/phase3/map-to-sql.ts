// C2: Map-to-SQL Spatial Query Draft Generator (PostGIS first)
// - Generates ST_Contains, ST_Intersects, or ST_DWithin drafts from drawn bbox/polygon/point+radius
// - Displays target table, geometry column, SRID, and distance unit
// - BLOCKS generation if SRID is unknown (prevents silent wrong-unit / wrong-CRS queries)
// - Output is ALWAYS a draft for user review; NEVER auto-executes.

export type SpatialPredicate = "contains" | "intersects" | "dwithin";

export type DrawnShape =
  | { kind: "bbox"; minX: number; minY: number; maxX: number; maxY: number }
  | { kind: "polygon"; wkt: string }
  | { kind: "point-radius"; x: number; y: number; radiusMeters: number };

export interface MapToSqlRequest {
  schema: string;
  table: string;
  geomColumn: string;
  srid: number | null | undefined;
  predicate: SpatialPredicate;
  shape: DrawnShape;
  limit?: number;
}

export interface MapToSqlDraft {
  sql: string;
  targetTable: string;
  geomColumn: string;
  srid: number;
  distanceUnit: string;
  autoExecute: false;
}

function quotePgIdent(name: string): string {
  return `"${name.replaceAll('"', '""')}"`;
}

export function generatePostgisSpatialSqlDraft(req: MapToSqlRequest): MapToSqlDraft {
  if (req.srid === null || req.srid === undefined || !Number.isInteger(req.srid) || req.srid <= 0) {
    throw new Error("目标几何列坐标系 (SRID) 未知，已阻止生成有歧义的空间查询条件。请先确认图层 SRID（例如 4326 或 3857）。");
  }
  const srid = req.srid;
  const targetTable = `${quotePgIdent(req.schema || "public")}.${quotePgIdent(req.table)}`;
  const geomCol = quotePgIdent(req.geomColumn || "geom");
  const limit = Math.max(1, Math.min(10_000, req.limit ?? 500));

  let shapeExpr: string;
  let distanceUnit = srid === 4326 ? "米 (geography)" : "投影坐标单位";

  if (req.shape.kind === "bbox") {
    const { minX, minY, maxX, maxY } = req.shape;
    shapeExpr = `ST_MakeEnvelope(${minX}, ${minY}, ${maxX}, ${maxY}, ${srid})`;
  } else if (req.shape.kind === "polygon") {
    const wkt = req.shape.wkt.trim();
    if (!/^POLYGON\s*\(/i.test(wkt) && !/^MULTIPOLYGON\s*\(/i.test(wkt)) {
      throw new Error("无效的多边形 WKT 表达式");
    }
    shapeExpr = `ST_GeomFromText('${wkt.replaceAll("'", "''")}', ${srid})`;
  } else {
    const { x, y, radiusMeters } = req.shape;
    if (!Number.isFinite(radiusMeters) || radiusMeters <= 0) {
      throw new Error("距离查询半径必须为大于 0 的数值");
    }
    shapeExpr = `ST_SetSRID(ST_MakePoint(${x}, ${y}), ${srid})`;
  }

  let whereClause: string;
  if (req.predicate === "contains") {
    whereClause = `ST_Contains(${shapeExpr}, ${geomCol})`;
  } else if (req.predicate === "intersects") {
    whereClause = `ST_Intersects(${geomCol}, ${shapeExpr})`;
  } else {
    // dwithin
    const radius = req.shape.kind === "point-radius" ? req.shape.radiusMeters : 100;
    if (srid === 4326) {
      distanceUnit = "米 (geography)";
      whereClause = `ST_DWithin(${geomCol}::geography, ${shapeExpr}::geography, ${radius})`;
    } else {
      distanceUnit = "米 (投影坐标系)";
      whereClause = `ST_DWithin(${geomCol}, ${shapeExpr}, ${radius})`;
    }
  }

  const sql = [
    `-- 地图空间查询草稿（由地图范围生成，请确认后手动执行）`,
    `-- 目标表: ${targetTable} | 几何列: ${geomCol} | SRID: ${srid} | 单位: ${distanceUnit}`,
    `SELECT *`,
    `FROM ${targetTable}`,
    `WHERE ${whereClause}`,
    `LIMIT ${limit};`,
  ].join("\n");

  return {
    sql,
    targetTable,
    geomColumn: geomCol,
    srid,
    distanceUnit,
    autoExecute: false,
  };
}
