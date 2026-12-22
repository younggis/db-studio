export type SpatialDialect = "spatialite" | "postgis";
export type SpatialPredicateName = "intersects" | "within" | "contains" | "crosses" | "overlaps" | "touches" | "dwithin";
export interface SqlDialectOptions {
    dialect?: SpatialDialect;
}
export declare class SqlSafetyError extends Error {
    constructor(message: string);
}
/** Quotes a single SQL identifier after rejecting control characters and empty names. */
export declare function quoteSqlIdentifier(name: string): string;
/** Validates a field name against an optional whitespace-safe pattern. */
export declare function assertSafeFieldName(name: string, label?: string): string;
/**
 * Validates a model-supplied WHERE expression: only comparison/boolean
 * operators and literals are accepted; DDL/DML, comments, subqueries and
 * stacked statements are rejected.
 */
export declare function validateWhereClause(whereClause: string): string;
export declare function spatialPredicateSql(leftGeometry: string, rightGeometry: string, predicate: SpatialPredicateName, distance?: number, options?: SqlDialectOptions): string;
export declare function assertSpatialPredicate(value: unknown): SpatialPredicateName;
export declare function buildWhereSql(whereClause: string): string;
export interface DissolveAggregation {
    op: "count" | "sum" | "avg" | "min" | "max";
    field?: string;
    alias?: string;
}
export interface SpatialJoinSqlOptions extends SqlDialectOptions {
    targetLayer: string;
    targetGeometry: string;
    targetFields: string[];
    targetFid: string;
    joinLayer: string;
    joinGeometry: string;
    joinFields: string[];
    joinFid?: string;
    joinFieldPrefix?: string;
    predicate: SpatialPredicateName;
    distance?: number;
    joinType?: "one_to_one" | "one_to_many";
}
export interface BuiltSql {
    sql: string;
    outputColumns: string[];
}
export declare function buildSpatialJoinSql(options: SpatialJoinSqlOptions): BuiltSql;
export declare function buildSpatialFilterSql(options: {
    targetLayer: string;
    targetGeometry: string;
    targetFields: string[];
    predicateLayer: string;
    predicateGeometry: string;
    predicate: SpatialPredicateName;
    distance?: number;
    dialect?: SpatialDialect;
}): BuiltSql;
export declare function buildNearestNeighborSql(options: {
    targetLayer: string;
    targetGeometry: string;
    targetFields: string[];
    targetFid: string;
    nearLayer: string;
    nearGeometry: string;
    nearFields: string[];
    nearFid: string;
    k: number;
    maxDistance?: number;
    nearPrefix?: string;
    dialect?: SpatialDialect;
}): BuiltSql;
export type BufferCapStyle = "round" | "flat" | "square";
export declare function buildBufferSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    distance?: number;
    distanceField?: string;
    quadSegs?: number;
    dissolve?: boolean;
    groupByFields?: string[];
    capStyle?: BufferCapStyle;
    dialect?: SpatialDialect;
}): BuiltSql;
export declare function buildSplitLinesSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    fidColumn?: string;
    segmentLengthMeters: number;
}): BuiltSql;
export declare function buildDissolveSql(options: {
    layer: string;
    geometry: string;
    groupByFields: string[];
    aggregations?: DissolveAggregation[];
    fields: string[];
    dialect?: SpatialDialect;
}): BuiltSql;
export declare function buildCalcGeometrySql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    metrics: Array<"area_m2" | "area_km2" | "length_m" | "perimeter_m">;
    outputFields?: Record<string, string>;
}): BuiltSql;
export declare function buildGroupStatsSql(options: {
    layer: string;
    fields: string[];
    groupByFields: string[];
    metrics: Array<{
        op: "count" | "sum" | "avg" | "min" | "max";
        field?: string;
        alias?: string;
    }>;
}): string;
export interface AttributeJoinSqlOptions {
    targetLayer: string;
    targetGeometry: string;
    targetFields: string[];
    joinLayer: string;
    joinGeometry: string;
    joinFields: string[];
    targetField: string;
    joinField: string;
    joinFieldPrefix?: string;
    joinType?: "left" | "inner";
}
export declare function buildAttributeJoinSql(options: AttributeJoinSqlOptions): BuiltSql;
export declare function buildCalculateFieldSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    fieldName: string;
    expression: string;
}): BuiltSql;
export declare function buildXyToPointsSql(options: {
    layer: string;
    fields: string[];
    xField: string;
    yField: string;
    srid: number;
}): BuiltSql;
export declare function buildPointsAlongLinesSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    fidColumn: string;
    intervalMeters: number;
    includeEndpoints?: boolean;
    distanceFieldName: string;
    indexFieldName: string;
}): BuiltSql;
export declare function buildCreateGridSql(options: {
    rows: number;
    columns: number;
    minX: number;
    minY: number;
    maxX: number;
    maxY: number;
    cellWidth: number;
    cellHeight: number;
    srid: number;
}): BuiltSql;
export declare function buildFindDuplicatesSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    outputFields?: string[];
    countField: string;
}): BuiltSql;
export declare function buildDeleteDuplicatesSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
    outputFields?: string[];
    fidColumn: string;
    keep?: "first" | "last";
}): BuiltSql;
export declare function buildIdentitySql(options: {
    inputLayer: string;
    inputGeometry: string;
    inputFields: string[];
    identityLayer: string;
    identityGeometry: string;
    identityFields: string[];
    joinFieldPrefix?: string;
}): BuiltSql;
export declare function buildSymDifferenceSql(options: {
    leftLayer: string;
    leftGeometry: string;
    leftFields: string[];
    rightLayer: string;
    rightGeometry: string;
    rightFields: string[];
    joinFieldPrefix?: string;
}): BuiltSql;
export declare function buildSplitLineAtPointSql(options: {
    lineLayer: string;
    lineGeometry: string;
    lineFields: string[];
    pointLayer: string;
    pointGeometry: string;
}): BuiltSql;
export declare function buildSplitPolygonByLineSql(options: {
    polygonLayer: string;
    polygonGeometry: string;
    polygonFields: string[];
    lineLayer: string;
    lineGeometry: string;
}): BuiltSql;
export declare function buildDelaunayTriangulationSql(options: {
    layer: string;
    geometry: string;
}): BuiltSql;
export declare function buildPolygonsToLinesSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
}): BuiltSql;
export declare function buildLinesToPolygonsSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
}): BuiltSql;
export declare function buildMinimumBoundingBoxSql(options: {
    layer: string;
    geometry: string;
    fields: string[];
}): BuiltSql;
export declare function buildPostgisClipSql(options: {
    schema: string;
    table: string;
    geometryColumn: string;
    fields: string[];
    maskSql: string;
}): string;
/** Builds a PostGIS-side spatial filter using an EXISTS semi-join. */
export declare function buildPostgisSpatialFilterSql(options: {
    schema: string;
    table: string;
    geometryColumn: string;
    fields: string[];
    predicateTable: string;
    predicateSchema?: string;
    predicateGeometryColumn?: string;
    predicate: SpatialPredicateName;
    distance?: number;
}): string;
/** Builds a PostGIS KNN query using the <-> operator and LATERAL LIMIT k. */
export declare function buildPostgisNearestSql(options: {
    schema: string;
    table: string;
    geometryColumn: string;
    targetTable: string;
    targetSchema?: string;
    targetGeometryColumn?: string;
    k: number;
    maxDistance?: number;
}): string;
//# sourceMappingURL=sql.d.ts.map