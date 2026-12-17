import {
  buildPostgisClipSql,
  buildPostgisNearestSql,
  buildPostgisSpatialFilterSql,
  quoteSqlIdentifier,
  spatialPredicateSql,
  type SpatialPredicateName,
} from "./sql.js";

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
export class PostgisSqlBuilder {
  static quoteIdentifier(name: string): string {
    return quoteSqlIdentifier(name);
  }

  static clip(input: PostgisTableRef, options: PostgisPushdownOptions): string {
    return buildPostgisClipSql({
      schema: input.schema,
      table: input.table,
      geometryColumn: input.geometryColumn ?? "geom",
      fields: input.fields ?? [],
      maskSql: options.maskSql,
    });
  }

  static intersect(left: PostgisTableRef, right: PostgisTableRef, keepFields?: string[]): string {
    const leftFields = (left.fields ?? []).filter((field) => !keepFields || keepFields.includes(field));
    const rightFields = (right.fields ?? []).filter((field) => !keepFields || keepFields.includes(field));
    const used = new Set<string>(["geom"]);
    const selections: string[] = [];
    for (const field of leftFields) {
      const alias = used.has(field.toLowerCase()) ? `${field}_left` : field;
      used.add(alias.toLowerCase());
      selections.push(`a.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
    }
    for (const field of rightFields) {
      let alias = field;
      let suffix = 1;
      while (used.has(alias.toLowerCase())) alias = `${field}_${suffix++}`;
      used.add(alias.toLowerCase());
      selections.push(`b.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
    }
    const leftGeom = `a.${quoteSqlIdentifier(left.geometryColumn ?? "geom")}`;
    const rightGeom = `b.${quoteSqlIdentifier(right.geometryColumn ?? "geom")}`;
    const leftTable = `${quoteSqlIdentifier(left.schema)}.${quoteSqlIdentifier(left.table)}`;
    const rightTable = `${quoteSqlIdentifier(right.schema)}.${quoteSqlIdentifier(right.table)}`;
    return `SELECT ${selections.length ? `${selections.join(", ")}, ` : ""}ST_Intersection(${leftGeom}, ${rightGeom}) AS geom FROM ${leftTable} a JOIN ${rightTable} b ON ST_Intersects(${leftGeom}, ${rightGeom}) WHERE NOT ST_IsEmpty(ST_Intersection(${leftGeom}, ${rightGeom}))`;
  }

  static difference(input: PostgisTableRef, erase: PostgisTableRef, fields?: string[]): string {
    const selected = (fields ?? input.fields ?? []).map((field) => `a.${quoteSqlIdentifier(field)}`).join(", ");
    const geom = `a.${quoteSqlIdentifier(input.geometryColumn ?? "geom")}`;
    const eraseTable = `${quoteSqlIdentifier(erase.schema)}.${quoteSqlIdentifier(erase.table)}`;
    const eraseGeom = quoteSqlIdentifier(erase.geometryColumn ?? "geom");
    return `SELECT ${selected ? `${selected}, ` : ""}ST_Difference(${geom}, e.geom) AS geom FROM ${quoteSqlIdentifier(input.schema)}.${quoteSqlIdentifier(input.table)} a CROSS JOIN (SELECT ST_Union(${eraseGeom}) AS geom FROM ${eraseTable}) e WHERE NOT ST_IsEmpty(ST_Difference(${geom}, e.geom))`;
  }

  static spatialFilter(
    target: PostgisTableRef,
    predicateTable: PostgisTableRef,
    predicate: SpatialPredicateName,
    distanceMeters?: number,
  ): string {
    return buildPostgisSpatialFilterSql({
      schema: target.schema,
      table: target.table,
      geometryColumn: target.geometryColumn ?? "geom",
      fields: target.fields ?? [],
      predicateSchema: predicateTable.schema,
      predicateTable: predicateTable.table,
      predicateGeometryColumn: predicateTable.geometryColumn ?? "geom",
      predicate,
      distance: distanceMeters,
    });
  }

  static spatialJoin(
    target: PostgisTableRef,
    join: PostgisTableRef,
    predicate: SpatialPredicateName,
    distanceMeters?: number,
    options: { joinFields?: string[]; prefix?: string; oneToOne?: boolean } = {},
  ): string {
    const targetFields = target.fields ?? [];
    const joinFields = (join.fields ?? []).filter((field) => !options.joinFields || options.joinFields.includes(field));
    const prefix = options.prefix ?? "";
    const used = new Set<string>(["geom"]);
    const selections: string[] = [];
    for (const field of targetFields) {
      let alias = field;
      let suffix = 1;
      while (used.has(alias.toLowerCase())) alias = `${field}_${suffix++}`;
      used.add(alias.toLowerCase());
      selections.push(`a.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
    }
    for (const field of joinFields) {
      let alias = `${prefix}${field}`;
      let suffix = 1;
      while (used.has(alias.toLowerCase())) alias = `${prefix}${field}_${suffix++}`;
      used.add(alias.toLowerCase());
      selections.push(`b.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
    }
    const targetGeom = `a.${quoteSqlIdentifier(target.geometryColumn ?? "geom")}`;
    const joinGeom = `b.${quoteSqlIdentifier(join.geometryColumn ?? "geom")}`;
    const condition = spatialPredicateSql(targetGeom, joinGeom, predicate, distanceMeters, { dialect: "postgis" });
    const targetTable = `${quoteSqlIdentifier(target.schema)}.${quoteSqlIdentifier(target.table)}`;
    const joinTable = `${quoteSqlIdentifier(join.schema)}.${quoteSqlIdentifier(join.table)}`;
    if (options.oneToOne) {
      return `SELECT ${selections.join(", ")}, ${targetGeom} AS geom FROM (SELECT ${selections.join(", ")}, ${targetGeom} AS geom, ROW_NUMBER() OVER (PARTITION BY a.ctid ORDER BY b.ctid) AS __rn FROM ${targetTable} a JOIN ${joinTable} b ON ${condition}) WHERE __rn = 1`;
    }
    return `SELECT ${selections.join(", ")}, ${targetGeom} AS geom FROM ${targetTable} a JOIN ${joinTable} b ON ${condition}`;
  }

  static nearestNeighbor(
    target: PostgisTableRef & { targetGeometryColumn?: string },
    near: PostgisTableRef,
    k: number,
    maxDistanceMeters?: number,
  ): string {
    return buildPostgisNearestSql({
      schema: near.schema,
      table: near.table,
      geometryColumn: near.geometryColumn ?? "geom",
      targetSchema: target.schema,
      targetTable: target.table,
      targetGeometryColumn: target.targetGeometryColumn ?? target.geometryColumn ?? "geom",
      k,
      maxDistance: maxDistanceMeters,
    });
  }
}
