import { type SpatialPredicateName } from "./sql.js";
export interface PostgisTableRef {
    schema: string;
    table: string;
    geometryColumn?: string;
    fields?: string[];
}
export interface PostgisPushdownOptions {
    dialect: "postgis";
    /** SQL used to produce the mask geometry set, e.g. SELECT geom FROM mask_schema.mask_table. */
    maskSql: string;
}
/**
 * Builds PostGIS-native spatial SQL so analysis can be pushed down to the
 * database when all input handles share one authorized PostGIS connection.
 */
export declare class PostgisSqlBuilder {
    static quoteIdentifier(name: string): string;
    static clip(input: PostgisTableRef, options: PostgisPushdownOptions): string;
    static intersect(left: PostgisTableRef, right: PostgisTableRef, keepFields?: string[]): string;
    static difference(input: PostgisTableRef, erase: PostgisTableRef, fields?: string[]): string;
    static spatialFilter(target: PostgisTableRef, predicateTable: PostgisTableRef, predicate: SpatialPredicateName, distanceMeters?: number): string;
    static spatialJoin(target: PostgisTableRef, join: PostgisTableRef, predicate: SpatialPredicateName, distanceMeters?: number, options?: {
        joinFields?: string[];
        prefix?: string;
        oneToOne?: boolean;
    }): string;
    static nearestNeighbor(target: PostgisTableRef & {
        targetGeometryColumn?: string;
    }, near: PostgisTableRef, k: number, maxDistanceMeters?: number): string;
}
//# sourceMappingURL=postgis-pushdown.d.ts.map