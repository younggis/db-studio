export type SpatialDialect = "spatialite" | "postgis";

export type SpatialPredicateName =
  | "intersects"
  | "within"
  | "contains"
  | "crosses"
  | "overlaps"
  | "touches"
  | "dwithin";

export interface SqlDialectOptions {
  dialect?: SpatialDialect;
}

const FORBIDDEN_SQL_WORDS = new Set([
  "drop", "delete", "insert", "update", "alter", "create", "attach", "detach", "pragma",
  "vacuum", "replace", "truncate", "grant", "revoke", "exec", "execute", "load_extension",
  "readfile", "writefile", "select", "union", "intersect", "except", "from", "join", "table",
  "trigger", "view", "index", "sqlite_master", "sqlite_schema", "gpkg_contents", "spatial_ref_sys",
]);

export class SqlSafetyError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "SqlSafetyError";
  }
}

/** Quotes a single SQL identifier after rejecting control characters and empty names. */
export function quoteSqlIdentifier(name: string): string {
  if (typeof name !== "string") throw new SqlSafetyError("SQL identifier must be a string.");
  const trimmed = name.trim();
  if (!trimmed || trimmed.length > 128) throw new SqlSafetyError("SQL identifier must be 1-128 characters.");
  if (/[\u0000-\u001f\u007f\u2028\u2029]/.test(trimmed)) {
    throw new SqlSafetyError("SQL identifier contains control characters.");
  }
  return `"${trimmed.replaceAll('"', '""')}"`;
}

/** Validates a field name against an optional whitespace-safe pattern. */
export function assertSafeFieldName(name: string, label = "field"): string {
  if (typeof name !== "string" || !name.trim()) throw new SqlSafetyError(`${label} name cannot be empty.`);
  if (name.length > 128 || /[\u0000-\u001f\u007f\u2028\u2029"';]/.test(name)) {
    throw new SqlSafetyError(`${label} name contains unsupported characters.`);
  }
  return name.trim();
}

/**
 * Validates a model-supplied WHERE expression: only comparison/boolean
 * operators and literals are accepted; DDL/DML, comments, subqueries and
 * stacked statements are rejected.
 */
export function validateWhereClause(whereClause: string): string {
  if (typeof whereClause !== "string") throw new SqlSafetyError("WHERE clause must be a string.");
  const trimmed = whereClause.trim();
  if (!trimmed) throw new SqlSafetyError("WHERE clause cannot be empty.");
  if (trimmed.length > 4_096) throw new SqlSafetyError("WHERE clause exceeds 4096 characters.");
  if (/[\u0000\u0008\u000b\u000c\u001a]/.test(trimmed)) throw new SqlSafetyError("WHERE clause contains control characters.");
  if (/--|\/\*|\*\/|;/.test(trimmed)) throw new SqlSafetyError("WHERE clause cannot contain comments or stacked statements.");
  // Strip quoted literals/identifiers before checking SQL keywords/operators.
  const withoutStrings = trimmed
    .replace(/'(?:''|[^'])*'/g, "'x'")
    .replace(/"(?:""|[^"])*"/g, "__qid__")
    .replace(/\[[^\]]*\]/g, "__qid__");
  if (/['"]/.test(withoutStrings.replace(/'x'/g, ""))) {
    throw new SqlSafetyError("WHERE clause has an unterminated string literal or identifier.");
  }
  const words = withoutStrings.match(/[A-Za-z_][A-Za-z0-9_]*/g) ?? [];
  for (const word of words) {
    if (FORBIDDEN_SQL_WORDS.has(word.toLowerCase())) {
      throw new SqlSafetyError(`WHERE clause contains forbidden SQL keyword '${word}'.`);
    }
  }
  if (/[^A-Za-z0-9_\s.'"()\[\]+\-*/%<>=!,]/u.test(withoutStrings)) {
    throw new SqlSafetyError("WHERE clause contains unsupported characters.");
  }
  if (!/[=<>!]|\b(?:is\s+null|is\s+not\s+null|like|in|between)\b/i.test(trimmed)) {
    throw new SqlSafetyError("WHERE clause must contain a comparison predicate.");
  }
  let parens = 0;
  for (const char of withoutStrings) {
    if (char === "(") parens += 1;
    else if (char === ")") parens -= 1;
    if (parens < 0) throw new SqlSafetyError("WHERE clause has unbalanced parentheses.");
  }
  if (parens !== 0) throw new SqlSafetyError("WHERE clause has unbalanced parentheses.");
  return trimmed;
}

export function spatialPredicateSql(
  leftGeometry: string,
  rightGeometry: string,
  predicate: SpatialPredicateName,
  distance?: number,
  options: SqlDialectOptions = {},
): string {
  const dialect = options.dialect ?? "spatialite";
  const left = /^[A-Za-z0-9_."]+$/.test(leftGeometry) ? leftGeometry : quoteSqlIdentifier(leftGeometry);
  const right = /^[A-Za-z0-9_."]+$/.test(rightGeometry) ? rightGeometry : quoteSqlIdentifier(rightGeometry);
  switch (predicate) {
    case "intersects": return `ST_Intersects(${left}, ${right})`;
    case "within": return `ST_Within(${left}, ${right})`;
    case "contains": return `ST_Contains(${left}, ${right})`;
    case "crosses": return `ST_Crosses(${left}, ${right})`;
    case "overlaps": return `ST_Overlaps(${left}, ${right})`;
    case "touches": return `ST_Touches(${left}, ${right})`;
    case "dwithin": {
      const value = Number(distance);
      if (!Number.isFinite(value) || value < 0) {
        throw new SqlSafetyError("dwithin predicate requires a non-negative finite distance.");
      }
      return dialect === "postgis"
        ? `ST_DWithin(${left}, ${right}, ${value})`
        : `ST_Distance(${left}, ${right}) <= ${value}`;
    }
    default:
      throw new SqlSafetyError(`Unsupported spatial predicate '${String(predicate)}'.`);
  }
}

export function assertSpatialPredicate(value: unknown): SpatialPredicateName {
  const allowed: SpatialPredicateName[] = ["intersects", "within", "contains", "crosses", "overlaps", "touches", "dwithin"];
  if (typeof value !== "string" || !allowed.includes(value as SpatialPredicateName)) {
    throw new SqlSafetyError(`Spatial predicate must be one of: ${allowed.join(", ")}.`);
  }
  return value as SpatialPredicateName;
}

export function buildWhereSql(whereClause: string): string {
  return ` WHERE ${validateWhereClause(whereClause)}`;
}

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

function geoColumn(alias: string, geometry: string): string {
  return `${alias}.${quoteSqlIdentifier(geometry)}`;
}

function outputColumnsList(
  targetFields: string[],
  joinFields: string[],
  prefix: string,
): { columns: string[]; expressions: string[]; joinExpressions: string[] } {
  const used = new Set<string>(["geom"]);
  const columns: string[] = [];
  const expressions: string[] = [];
  for (const field of targetFields) {
    let alias = field;
    let suffix = 1;
    while (used.has(alias.toLowerCase())) alias = `${field}_${suffix++}`;
    used.add(alias.toLowerCase());
    columns.push(alias);
    expressions.push(`a.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
  }
  const joinExpressions: string[] = [];
  for (const field of joinFields) {
    let alias = `${prefix}${field}`;
    let suffix = 1;
    while (used.has(alias.toLowerCase())) alias = `${prefix}${field}_${suffix++}`;
    used.add(alias.toLowerCase());
    columns.push(alias);
    joinExpressions.push(`b.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
  }
  return { columns, expressions, joinExpressions };
}

export function buildSpatialJoinSql(options: SpatialJoinSqlOptions): BuiltSql {
  const { targetLayer, joinLayer, targetGeometry, joinGeometry, predicate, distance } = options;
  const prefix = options.joinFieldPrefix ?? "";
  const condition = spatialPredicateSql(geoColumn("a", targetGeometry), geoColumn("b", joinGeometry), predicate, distance, options);
  const { columns, expressions, joinExpressions } = outputColumnsList(options.targetFields, options.joinFields, prefix);
  const geometry = `${geoColumn("a", targetGeometry)} AS ${quoteSqlIdentifier("geom")}`;
  if (options.joinType === "one_to_one") {
    const targetFid = quoteSqlIdentifier(options.targetFid);
    const outerColumns = [...columns, "geom"].map((column) => quoteSqlIdentifier(column)).join(", ");
    const sql = [
      `SELECT ${outerColumns} FROM (`,
      `  SELECT ${[...expressions, ...joinExpressions, geometry].join(", ")}, ROW_NUMBER() OVER (PARTITION BY a.${targetFid} ORDER BY b.${quoteSqlIdentifier(options.joinFid ?? "fid")}) AS __dbstudio_rn`,
      `  FROM ${quoteSqlIdentifier(targetLayer)} a JOIN ${quoteSqlIdentifier(joinLayer)} b ON ${condition}`,
      `) WHERE __dbstudio_rn = 1`,
    ].join(" ");
    return { sql, outputColumns: ["geom", ...columns] };
  }
  const sql = `SELECT ${[...expressions, ...joinExpressions, geometry].join(", ")} FROM ${quoteSqlIdentifier(targetLayer)} a JOIN ${quoteSqlIdentifier(joinLayer)} b ON ${condition}`;
  return { sql, outputColumns: ["geom", ...columns] };
}

export function buildSpatialFilterSql(options: {
  targetLayer: string;
  targetGeometry: string;
  targetFields: string[];
  predicateLayer: string;
  predicateGeometry: string;
  predicate: SpatialPredicateName;
  distance?: number;
  dialect?: SpatialDialect;
}): BuiltSql {
  const condition = spatialPredicateSql(
    geoColumn("a", options.targetGeometry),
    geoColumn("b", options.predicateGeometry),
    options.predicate,
    options.distance,
    { dialect: options.dialect },
  );
  const columns = options.targetFields.map((field) => quoteSqlIdentifier(field));
  const sql = `SELECT ${columns.map((column) => `a.${column}`).join(", ")}${columns.length ? ", " : ""}${geoColumn("a", options.targetGeometry)} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(options.targetLayer)} a WHERE EXISTS (SELECT 1 FROM ${quoteSqlIdentifier(options.predicateLayer)} b WHERE ${condition})`;
  return { sql, outputColumns: ["geom", ...options.targetFields] };
}

export function buildNearestNeighborSql(options: {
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
}): BuiltSql {
  const k = Math.max(1, Math.min(100, Math.trunc(options.k)));
  const prefix = options.nearPrefix ?? "near_";
  const { columns, expressions, joinExpressions } = outputColumnsList(options.targetFields, options.nearFields, prefix);
  const distanceExpr = `ST_Distance(${geoColumn("a", options.targetGeometry)}, ${geoColumn("b", options.nearGeometry)})`;
  const geometry = `${geoColumn("a", options.targetGeometry)} AS ${quoteSqlIdentifier("geom")}`;
  const maxFilter = options.maxDistance !== undefined
    ? ` AND __dbstudio_dist <= ${Number(options.maxDistance)}`
    : "";
  if (options.dialect === "postgis") {
    const sql = [
      `SELECT ${[...expressions, ...joinExpressions, geometry].join(", ")} FROM ${quoteSqlIdentifier(options.targetLayer)} a`,
      `CROSS JOIN LATERAL (`,
      `  SELECT b.*, ${distanceExpr} AS __dbstudio_dist FROM ${quoteSqlIdentifier(options.nearLayer)} b`,
      `  ORDER BY ${geoColumn("b", options.nearGeometry)} <-> ${geoColumn("a", options.targetGeometry)} LIMIT ${k}`,
      `) b`,
      options.maxDistance !== undefined ? `WHERE ${distanceExpr} <= ${Number(options.maxDistance)}` : "",
    ].filter(Boolean).join(" ");
    return { sql, outputColumns: ["geom", ...columns] };
  }
  const innerFields = [
    ...expressions,
    ...joinExpressions,
    `${geoColumn("a", options.targetGeometry)} AS ${quoteSqlIdentifier("geom")}`,
    `${distanceExpr} AS __dbstudio_dist`,
    `ROW_NUMBER() OVER (PARTITION BY a.${quoteSqlIdentifier(options.targetFid)} ORDER BY ${distanceExpr}, b.${quoteSqlIdentifier(options.nearFid)}) AS __dbstudio_rn`,
  ];
  const outerColumns = [
    ...columns.map((column) => quoteSqlIdentifier(column)),
    quoteSqlIdentifier("geom"),
    `__dbstudio_dist AS ${quoteSqlIdentifier("distance")}`,
  ];
  const sql = `SELECT ${outerColumns.join(", ")} FROM (SELECT ${innerFields.join(", ")} FROM ${quoteSqlIdentifier(options.targetLayer)} a CROSS JOIN ${quoteSqlIdentifier(options.nearLayer)} b) AS __dbstudio_knn WHERE __dbstudio_rn <= ${k}${maxFilter}`;
  return { sql, outputColumns: ["geom", "distance", ...columns] };
}

export type BufferCapStyle = "round" | "flat" | "square";

export function buildBufferSql(options: {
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
}): BuiltSql {
  const quadSegs = Math.max(1, Math.min(64, Math.trunc(options.quadSegs ?? 8)));
  const distanceExpression = options.distanceField
    ? `CAST(${quoteSqlIdentifier(options.distanceField)} AS REAL)`
    : String(Number(options.distance));
  if (options.distance !== undefined && (!Number.isFinite(options.distance) || options.distance < 0)) {
    throw new SqlSafetyError("Buffer distance must be a non-negative finite number.");
  }
  const capStyle = options.capStyle ?? "round";
  if (!["round", "flat", "square"].includes(capStyle)) {
    throw new SqlSafetyError(`Unsupported buffer capStyle '${String(options.capStyle)}'.`);
  }
  const styled = capStyle !== "round";
  const bufferPrefix = styled
    ? `WITH __dbstudio_buffer_opts AS (SELECT bufferoptions_setendcapstyle('${capStyle.toUpperCase()}') AS __set) `
    : "";
  const fromClause = styled
    ? `${quoteSqlIdentifier(options.layer)} CROSS JOIN __dbstudio_buffer_opts WHERE __dbstudio_buffer_opts.__set >= 0`
    : quoteSqlIdentifier(options.layer);
  const bufferExpr = `ST_Buffer(${quoteSqlIdentifier(options.geometry)}, ${distanceExpression}, ${quadSegs})`;
  if (options.dissolve) {
    const groupFields = options.groupByFields ?? [];
    if (groupFields.length > 0) {
      const groups = groupFields.map((field) => `${quoteSqlIdentifier(field)}, `).join("");
      const sql = `${bufferPrefix}SELECT ${groups}ST_Union(ST_Buffer(${quoteSqlIdentifier(options.geometry)}, ${distanceExpression}, ${quadSegs})) AS ${quoteSqlIdentifier("geom")} FROM ${fromClause} GROUP BY ${groupFields.map((field) => quoteSqlIdentifier(field)).join(", ")}`;
      return { sql, outputColumns: ["geom", ...groupFields] };
    }
    const sql = `${bufferPrefix}SELECT ST_Union(${bufferExpr}) AS ${quoteSqlIdentifier("geom")} FROM ${fromClause}`;
    return { sql, outputColumns: ["geom"] };
  }
  const columns = options.fields.map((field) => quoteSqlIdentifier(field));
  const sql = `${bufferPrefix}SELECT ${columns.map((column) => `${column}, `).join("")}${bufferExpr} AS ${quoteSqlIdentifier("geom")} FROM ${fromClause}`;
  return { sql, outputColumns: ["geom", ...options.fields] };
}

export function buildSplitLinesSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
  fidColumn?: string;
  segmentLengthMeters: number;
}): BuiltSql {
  const segmentLength = Number(options.segmentLengthMeters);
  if (!Number.isFinite(segmentLength) || segmentLength <= 0) {
    throw new SqlSafetyError("Segment length must be a positive finite number of meters.");
  }
  const layer = quoteSqlIdentifier(options.layer);
  const geometry = quoteSqlIdentifier(options.geometry);
  const fidColumn = quoteSqlIdentifier(options.fidColumn ?? "fid");
  const fields = options.fields.map((field) => quoteSqlIdentifier(field));
  const fieldList = fields.length > 0 ? `${fields.join(", ")}, ` : "";
  const selectFields = fields.length > 0 ? fields.join(", ") : "";
  const resultFields = fields.length > 0 ? `${selectFields}, ` : "";
  const sql = `WITH RECURSIVE
  __base AS (SELECT ${fidColumn} AS __key, ${fieldList}${geometry} AS __geom FROM ${layer}),
  __parts(__key, __part, __count) AS (
    SELECT __key, 1,
      CASE WHEN ST_GeometryType(__geom) IN ('MULTILINESTRING', 'GEOMETRYCOLLECTION')
        THEN COALESCE(ST_NumGeometries(__geom), 1) ELSE 1 END
    FROM __base
    UNION ALL
    SELECT __key, __part + 1, __count FROM __parts WHERE __part < __count
  ),
  __lines AS (
    SELECT s.__key, p.__part AS __part, ${selectFields}${selectFields ? ", " : ""}CASE WHEN p.__count > 1 THEN ST_GeometryN(s.__geom, p.__part) ELSE s.__geom END AS __line
    FROM __base s JOIN __parts p ON s.__key = p.__key
  ),
  __measured AS (
    SELECT __key, __part, ${selectFields}${selectFields ? ", " : ""}__line, ST_Length(__line) AS __len,
      CAST(MAX(1, CEIL(ST_Length(__line) / ${segmentLength} - 0.000000001)) AS INTEGER) AS __segments
    FROM __lines
    WHERE __line IS NOT NULL AND NOT ST_IsEmpty(__line) AND ST_Length(__line) > 0
  ),
  __numbers(__key, __part, __n) AS (
    SELECT __key, __part, 1 FROM __measured
    UNION ALL
    SELECT n.__key, n.__part, n.__n + 1 FROM __numbers n JOIN __measured m ON m.__key = n.__key AND m.__part = n.__part WHERE n.__n < m.__segments
  )
  SELECT ${resultFields}ST_Line_Substring(m.__line, (n.__n - 1) * ${segmentLength} / m.__len, MIN(1.0, n.__n * ${segmentLength} / m.__len)) AS ${quoteSqlIdentifier("geom")}
  FROM __measured m JOIN __numbers n ON m.__key = n.__key AND m.__part = n.__part`;
  return { sql, outputColumns: ["geom", ...options.fields] };
}

export function buildDissolveSql(options: {
  layer: string;
  geometry: string;
  groupByFields: string[];
  aggregations?: DissolveAggregation[];
  fields: string[];
  dialect?: SpatialDialect;
}): BuiltSql {
  const dialect = options.dialect ?? "spatialite";
  const validFields = new Set(options.fields);
  const groupBy = options.groupByFields.map((field) => {
    if (!validFields.has(field)) throw new SqlSafetyError(`Dissolve group field '${field}' does not exist.`);
    return field;
  });
  const selections: string[] = groupBy.map((field) => quoteSqlIdentifier(field));
  const outputColumns = [...groupBy];
  for (const aggregation of options.aggregations ?? []) {
    if (!["count", "sum", "avg", "min", "max"].includes(aggregation.op)) {
      throw new SqlSafetyError(`Unsupported aggregation '${aggregation.op}'.`);
    }
    if (aggregation.op !== "count" && !aggregation.field) {
      throw new SqlSafetyError(`Aggregation '${aggregation.op}' requires a field.`);
    }
    if (aggregation.field && !validFields.has(aggregation.field)) {
      throw new SqlSafetyError(`Aggregation field '${aggregation.field}' does not exist.`);
    }
    const alias = aggregation.alias?.trim() || (aggregation.op === "count" && !aggregation.field ? "count" : `${aggregation.op}_${aggregation.field}`);
    const argument = aggregation.field ? quoteSqlIdentifier(aggregation.field) : "*";
    selections.push(`${aggregation.op.toUpperCase()}(${argument}) AS ${quoteSqlIdentifier(alias)}`);
    outputColumns.push(alias);
  }
  const geometry = quoteSqlIdentifier(options.geometry);
  const union = dialect === "postgis"
    ? `ST_UnaryUnion(ST_Collect(${geometry}))`
    : `ST_Union(${geometry})`;
  selections.push(`${union} AS ${quoteSqlIdentifier("geom")}`);
  outputColumns.unshift("geom");
  const groupClause = groupBy.length > 0
    ? ` GROUP BY ${groupBy.map((field) => quoteSqlIdentifier(field)).join(", ")}`
    : "";
  return {
    sql: `SELECT ${selections.join(", ")} FROM ${quoteSqlIdentifier(options.layer)}${groupClause}`,
    outputColumns,
  };
}

export function buildCalcGeometrySql(options: {
  layer: string;
  geometry: string;
  fields: string[];
  metrics: Array<"area_m2" | "area_km2" | "length_m" | "perimeter_m">;
  outputFields?: Record<string, string>;
}): BuiltSql {
  const expressions: Record<string, string> = {
    area_m2: `ST_Area(${quoteSqlIdentifier(options.geometry)})`,
    area_km2: `(ST_Area(${quoteSqlIdentifier(options.geometry)}) / 1000000.0)`,
    length_m: `ST_Length(${quoteSqlIdentifier(options.geometry)})`,
    perimeter_m: `ST_Perimeter(${quoteSqlIdentifier(options.geometry)})`,
  };
  const columns = options.fields.map((field) => quoteSqlIdentifier(field));
  const outputColumns: string[] = ["geom", ...options.fields];
  const metricSelections: string[] = [];
  for (const metric of options.metrics) {
    const expression = expressions[metric];
    if (!expression) throw new SqlSafetyError(`Unsupported geometry metric '${metric}'.`);
    const alias = options.outputFields?.[metric]?.trim() || metric;
    metricSelections.push(`${expression} AS ${quoteSqlIdentifier(alias)}`);
    outputColumns.push(alias);
  }
  const sql = `SELECT ${columns.map((column) => `${column}, `).join("")}${metricSelections.join(", ")}, ${quoteSqlIdentifier(options.geometry)} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(options.layer)}`;
  return { sql, outputColumns };
}

export function buildGroupStatsSql(options: {
  layer: string;
  fields: string[];
  groupByFields: string[];
  metrics: Array<{ op: "count" | "sum" | "avg" | "min" | "max"; field?: string; alias?: string }>;
}): string {
  const validFields = new Set(options.fields);
  const groupBy = options.groupByFields.map((field) => {
    if (!validFields.has(field)) throw new SqlSafetyError(`Group field '${field}' does not exist.`);
    return quoteSqlIdentifier(field);
  });
  const selections = [...groupBy];
  const usedAliases = new Set(options.groupByFields);
  for (const metric of options.metrics) {
    if (!["count", "sum", "avg", "min", "max"].includes(metric.op)) {
      throw new SqlSafetyError(`Unsupported statistic '${metric.op}'.`);
    }
    if (metric.op !== "count" && !metric.field) {
      throw new SqlSafetyError(`Statistic '${metric.op}' requires a field.`);
    }
    if (metric.field && !validFields.has(metric.field)) {
      throw new SqlSafetyError(`Statistic field '${metric.field}' does not exist.`);
    }
    const baseAlias = metric.op === "count" && !metric.field ? "count" : `${metric.op}_${metric.field}`;
    let alias = metric.alias?.trim() || baseAlias;
    if (usedAliases.has(alias)) alias = `${alias}_2`;
    usedAliases.add(alias);
    const argument = metric.field ? quoteSqlIdentifier(metric.field) : "*";
    selections.push(`${metric.op.toUpperCase()}(${argument}) AS ${quoteSqlIdentifier(alias)}`);
  }
  if (selections.length === 0) throw new SqlSafetyError("Group stats requires at least one group field or metric.");
  const groupClause = groupBy.length > 0 ? ` GROUP BY ${groupBy.join(", ")}` : "";
  return `SELECT ${selections.join(", ")} FROM ${quoteSqlIdentifier(options.layer)}${groupClause}`;
}

export function buildPostgisClipSql(options: {
  schema: string;
  table: string;
  geometryColumn: string;
  fields: string[];
  maskSql: string;
}): string {
  const relation = `${quoteSqlIdentifier(options.schema)}.${quoteSqlIdentifier(options.table)}`;
  const fields = options.fields.map((field) => `a.${quoteSqlIdentifier(field)}`).join(", ");
  const geom = `a.${quoteSqlIdentifier(options.geometryColumn)}`;
  const intersection = `ST_Intersection(${geom}, m.geom)`;
  return `SELECT ${fields ? `${fields}, ` : ""}${intersection} AS geom FROM ${relation} a CROSS JOIN (${options.maskSql}) m WHERE ST_Intersects(${geom}, m.geom)`;
}

/** Builds a PostGIS-side spatial filter using an EXISTS semi-join. */
export function buildPostgisSpatialFilterSql(options: {
  schema: string;
  table: string;
  geometryColumn: string;
  fields: string[];
  predicateTable: string;
  predicateSchema?: string;
  predicateGeometryColumn?: string;
  predicate: SpatialPredicateName;
  distance?: number;
}): string {
  const relation = `${quoteSqlIdentifier(options.schema)}.${quoteSqlIdentifier(options.table)}`;
  const predicateRelation = `${quoteSqlIdentifier(options.predicateSchema ?? options.schema)}.${quoteSqlIdentifier(options.predicateTable)}`;
  const condition = spatialPredicateSql(
    `a.${quoteSqlIdentifier(options.geometryColumn)}`,
    `b.${quoteSqlIdentifier(options.predicateGeometryColumn ?? "geom")}`,
    options.predicate,
    options.distance,
    { dialect: "postgis" },
  );
  const fields = options.fields.map((field) => `a.${quoteSqlIdentifier(field)}`).join(", ");
  return `SELECT ${fields ? `${fields}, ` : ""}a.${quoteSqlIdentifier(options.geometryColumn)} AS geom FROM ${relation} a WHERE EXISTS (SELECT 1 FROM ${predicateRelation} b WHERE ${condition})`;
}

/** Builds a PostGIS KNN query using the <-> operator and LATERAL LIMIT k. */
export function buildPostgisNearestSql(options: {
  schema: string;
  table: string;
  geometryColumn: string;
  targetTable: string;
  targetSchema?: string;
  targetGeometryColumn?: string;
  k: number;
  maxDistance?: number;
}): string {
  const target = `${quoteSqlIdentifier(options.schema)}.${quoteSqlIdentifier(options.targetTable)}`;
  const near = `${quoteSqlIdentifier(options.targetSchema ?? options.schema)}.${quoteSqlIdentifier(options.table)}`;
  const k = Math.max(1, Math.min(100, Math.trunc(options.k)));
  const distance = `ST_Distance(a.${quoteSqlIdentifier(options.targetGeometryColumn ?? "geom")}, b.${quoteSqlIdentifier(options.geometryColumn)})`;
  const maxClause = options.maxDistance !== undefined
    ? ` AND ${distance} <= ${Number(options.maxDistance)}`
    : "";
  return `SELECT a.fid AS target_fid, b.fid AS near_fid FROM ${target} a CROSS JOIN LATERAL (SELECT * FROM ${near} b ORDER BY b.${quoteSqlIdentifier(options.geometryColumn)} <-> a.${quoteSqlIdentifier(options.targetGeometryColumn ?? "geom")} LIMIT ${k}) b WHERE ${distance} >= 0${maxClause}`;
}
