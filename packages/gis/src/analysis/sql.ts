import { compileFieldExpression } from "./expression.js";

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

export function buildAttributeJoinSql(options: AttributeJoinSqlOptions): BuiltSql {
  const targetSet = new Set(options.targetFields);
  const joinSet = new Set(options.joinFields);
  if (!targetSet.has(options.targetField)) throw new SqlSafetyError(`Target join field '${options.targetField}' does not exist.`);
  if (!joinSet.has(options.joinField)) throw new SqlSafetyError(`Join field '${options.joinField}' does not exist.`);
  const { columns, expressions, joinExpressions } = outputColumnsList(
    options.targetFields,
    options.joinFields,
    options.joinFieldPrefix ?? "",
  );
  const geometry = `a.${quoteSqlIdentifier(options.targetGeometry)} AS ${quoteSqlIdentifier("geom")}`;
  const joinKeyword = options.joinType === "inner" ? "JOIN" : "LEFT JOIN";
  const sql = `SELECT ${[...expressions, ...joinExpressions, geometry].join(", ")} FROM ${quoteSqlIdentifier(options.targetLayer)} a ${joinKeyword} ${quoteSqlIdentifier(options.joinLayer)} b ON a.${quoteSqlIdentifier(options.targetField)} = b.${quoteSqlIdentifier(options.joinField)}`;
  return { sql, outputColumns: ["geom", ...columns] };
}

export function buildCalculateFieldSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
  fieldName: string;
  expression: string;
}): BuiltSql {
  const fieldName = options.fieldName.trim();
  if (!fieldName) throw new SqlSafetyError("Calculated field name cannot be empty.");
  quoteSqlIdentifier(fieldName);
  if (fieldName.toLocaleLowerCase("en-US") === "geom") {
    throw new SqlSafetyError("Calculated field name cannot be 'geom'; choose another field name.");
  }
  const compiled = compileFieldExpression(options.expression, options.fields);
  const remaining = options.fields.filter((field) => field.toLocaleLowerCase("en-US") !== fieldName.toLocaleLowerCase("en-US"));
  const selections = [
    ...remaining.map((field) => quoteSqlIdentifier(field)),
    `${compiled.sql} AS ${quoteSqlIdentifier(fieldName)}`,
  ];
  const sql = `SELECT ${selections.join(", ")}, ${quoteSqlIdentifier(options.geometry)} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(options.layer)}`;
  return { sql, outputColumns: ["geom", ...remaining, fieldName] };
}

export function buildXyToPointsSql(options: {
  layer: string;
  fields: string[];
  xField: string;
  yField: string;
  srid: number;
}): BuiltSql {
  const fields = new Set(options.fields);
  if (!fields.has(options.xField)) throw new SqlSafetyError(`X field '${options.xField}' does not exist.`);
  if (!fields.has(options.yField)) throw new SqlSafetyError(`Y field '${options.yField}' does not exist.`);
  if (!Number.isInteger(options.srid) || options.srid <= 0) {
    throw new SqlSafetyError("XY coordinates require a positive integer EPSG SRID.");
  }
  const x = quoteSqlIdentifier(options.xField);
  const y = quoteSqlIdentifier(options.yField);
  const columns = options.fields.map((field) => quoteSqlIdentifier(field));
  const sql = `SELECT ${columns.map((column) => `${column}, `).join("")}MakePoint(CAST(${x} AS REAL), CAST(${y} AS REAL), ${options.srid}) AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(options.layer)} WHERE ${x} IS NOT NULL AND ${y} IS NOT NULL AND TRIM(CAST(${x} AS TEXT)) <> '' AND TRIM(CAST(${y} AS TEXT)) <> ''`;
  return { sql, outputColumns: ["geom", ...options.fields] };
}

export function buildPointsAlongLinesSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
  fidColumn: string;
  intervalMeters: number;
  includeEndpoints?: boolean;
  distanceFieldName: string;
  indexFieldName: string;
}): BuiltSql {
  const interval = Number(options.intervalMeters);
  if (!Number.isFinite(interval) || interval <= 0) {
    throw new SqlSafetyError("Point interval must be a positive finite number of meters.");
  }
  const layer = quoteSqlIdentifier(options.layer);
  const geometry = quoteSqlIdentifier(options.geometry);
  const fidColumn = quoteSqlIdentifier(options.fidColumn);
  const fields = options.fields.map((field) => quoteSqlIdentifier(field));
  const selectFields = fields.length > 0 ? fields.join(", ") : "";
  const prefixFields = fields.length > 0 ? `${selectFields}, ` : "";
  const fromFields = fields.length > 0 ? `${fields.map((field) => `m.${field}`).join(", ")}, ` : "";
  const includeEndpoints = options.includeEndpoints !== false;
  const startN = includeEndpoints ? "0" : "1";
  const endN = includeEndpoints
    ? "CAST(CEIL(ST_Length(__line) / " + interval + " - 0.000000001) AS INTEGER)"
    : "MAX(0, CAST(CEIL(ST_Length(__line) / " + interval + " - 0.000000001) AS INTEGER) - 1)";
  const distanceExpr = `CASE WHEN n.__n * ${interval} > m.__len THEN m.__len ELSE n.__n * ${interval} END`;
  const sql = `WITH RECURSIVE
  __base AS (SELECT ${fidColumn} AS __key, ${prefixFields}${geometry} AS __geom FROM ${layer}),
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
      ${startN} AS __start_n, ${endN} AS __end_n
    FROM __lines
    WHERE __line IS NOT NULL AND NOT ST_IsEmpty(__line) AND ST_GeometryType(__line) IN ('LINESTRING', 'LINEARRING') AND ST_Length(__line) > 0
  ),
  __numbers(__key, __part, __n) AS (
    SELECT __key, __part, __start_n FROM __measured WHERE __end_n >= __start_n
    UNION ALL
    SELECT n.__key, n.__part, n.__n + 1 FROM __numbers n JOIN __measured m ON m.__key = n.__key AND m.__part = n.__part WHERE n.__n < m.__end_n
  )
  SELECT ${fromFields}${distanceExpr} AS ${quoteSqlIdentifier(options.distanceFieldName)}, n.__n + 1 AS ${quoteSqlIdentifier(options.indexFieldName)},
    ST_Line_Interpolate_Point(m.__line, ${distanceExpr} / m.__len) AS ${quoteSqlIdentifier("geom")}
  FROM __measured m JOIN __numbers n ON m.__key = n.__key AND m.__part = n.__part`;
  return { sql, outputColumns: ["geom", ...options.fields, options.distanceFieldName, options.indexFieldName] };
}

export function buildCreateGridSql(options: {
  rows: number;
  columns: number;
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
  cellWidth: number;
  cellHeight: number;
  srid: number;
}): BuiltSql {
  const values = [options.minX, options.minY, options.maxX, options.maxY, options.cellWidth, options.cellHeight];
  if (!values.every(Number.isFinite)) throw new SqlSafetyError("Grid extent and cell size must be finite numbers.");
  if (!Number.isInteger(options.rows) || options.rows < 1 || !Number.isInteger(options.columns) || options.columns < 1) {
    throw new SqlSafetyError("Grid rows and columns must be positive integers.");
  }
  if (options.cellWidth <= 0 || options.cellHeight <= 0) throw new SqlSafetyError("Grid cell size must be positive.");
  if (!Number.isInteger(options.srid) || options.srid <= 0) throw new SqlSafetyError("Grid requires a positive integer EPSG SRID.");
  const sql = `WITH RECURSIVE
  __rows(r) AS (SELECT 0 UNION ALL SELECT r + 1 FROM __rows WHERE r + 1 < ${options.rows}),
  __cols(c) AS (SELECT 0 UNION ALL SELECT c + 1 FROM __cols WHERE c + 1 < ${options.columns}),
  __cells AS (
    SELECT r, c,
      ${options.minX} + c * ${options.cellWidth} AS x0,
      MIN(${options.maxX}, ${options.minX} + (c + 1) * ${options.cellWidth}) AS x1,
      ${options.maxY} - (r + 1) * ${options.cellHeight} AS y0,
      MAX(${options.minY}, ${options.maxY} - r * ${options.cellHeight}) AS y1
    FROM __rows CROSS JOIN __cols
  )
  SELECT r + 1 AS row_index, c + 1 AS col_index,
    ST_GeomFromText('POLYGON((' || x0 || ' ' || y0 || ',' || x1 || ' ' || y0 || ',' || x1 || ' ' || y1 || ',' || x0 || ' ' || y1 || ',' || x0 || ' ' || y0 || '))', ${options.srid}) AS ${quoteSqlIdentifier("geom")}
  FROM __cells`;
  return { sql, outputColumns: ["geom", "row_index", "col_index"] };
}

export function buildFindDuplicatesSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
  outputFields?: string[];
  countField: string;
}): BuiltSql {
  if (options.fields.length === 0) throw new SqlSafetyError("Duplicate detection requires at least one field.");
  const outputFields = options.outputFields ?? options.fields;
  const partition = options.fields.map((field) => quoteSqlIdentifier(field)).join(", ");
  const columns = outputFields.map((field) => quoteSqlIdentifier(field)).join(", ");
  const sql = `SELECT ${columns}, ${quoteSqlIdentifier("geom")}, __dup_count AS ${quoteSqlIdentifier(options.countField)} FROM (SELECT ${columns}, ${quoteSqlIdentifier(options.geometry)} AS ${quoteSqlIdentifier("geom")}, COUNT(*) OVER (PARTITION BY ${partition}) AS __dup_count FROM ${quoteSqlIdentifier(options.layer)}) WHERE __dup_count > 1`;
  return { sql, outputColumns: ["geom", ...outputFields, options.countField] };
}

export function buildDeleteDuplicatesSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
  outputFields?: string[];
  fidColumn: string;
  keep?: "first" | "last";
}): BuiltSql {
  if (options.fields.length === 0) throw new SqlSafetyError("Duplicate removal requires at least one field.");
  const outputFields = options.outputFields ?? options.fields;
  const partition = options.fields.map((field) => quoteSqlIdentifier(field)).join(", ");
  const columns = outputFields.map((field) => quoteSqlIdentifier(field)).join(", ");
  const order = options.keep === "last" ? "DESC" : "ASC";
  const sql = `SELECT ${columns}, ${quoteSqlIdentifier("geom")} FROM (SELECT ${columns}, ${quoteSqlIdentifier(options.geometry)} AS ${quoteSqlIdentifier("geom")}, ROW_NUMBER() OVER (PARTITION BY ${partition} ORDER BY ${quoteSqlIdentifier(options.fidColumn)} ${order}) AS __rn FROM ${quoteSqlIdentifier(options.layer)}) WHERE __rn = 1`;
  return { sql, outputColumns: ["geom", ...outputFields] };
}

export function buildIdentitySql(options: {
  inputLayer: string;
  inputGeometry: string;
  inputFields: string[];
  identityLayer: string;
  identityGeometry: string;
  identityFields: string[];
  joinFieldPrefix?: string;
}): BuiltSql {
  const { columns, expressions, joinExpressions } = outputColumnsList(
    options.inputFields,
    options.identityFields,
    options.joinFieldPrefix ?? "",
  );
  const inputGeometry = quoteSqlIdentifier(options.inputGeometry);
  const identityGeometry = quoteSqlIdentifier(options.identityGeometry);
  const geometryAlias = quoteSqlIdentifier("geom");
  const joinAliases = columns.slice(options.inputFields.length);
  const nullJoin = joinAliases.map((alias) => `NULL AS ${quoteSqlIdentifier(alias)}`).join(", ");
  const insideSelection = [...expressions, ...joinExpressions, `ST_Intersection(a.${inputGeometry}, b.${identityGeometry}) AS ${geometryAlias}`];
  const inside = `SELECT ${insideSelection.join(", ")} FROM ${quoteSqlIdentifier(options.inputLayer)} a JOIN ${quoteSqlIdentifier(options.identityLayer)} b ON ST_Intersects(a.${inputGeometry}, b.${identityGeometry}) WHERE NOT ST_IsEmpty(ST_Intersection(a.${inputGeometry}, b.${identityGeometry}))`;
  const difference = `CASE WHEN NOT EXISTS (SELECT 1 FROM ${quoteSqlIdentifier(options.identityLayer)}) THEN a.${inputGeometry} ELSE ST_Difference(a.${inputGeometry}, (SELECT ST_Union(b.${identityGeometry}) FROM ${quoteSqlIdentifier(options.identityLayer)} b)) END`;
  const outsideSelection = [...expressions, nullJoin, `${difference} AS ${geometryAlias}`].filter(Boolean);
  const outside = `SELECT ${outsideSelection.join(", ")} FROM ${quoteSqlIdentifier(options.inputLayer)} a WHERE NOT ST_IsEmpty(${difference})`;
  return {
    sql: `${inside} UNION ALL ${outside}`,
    outputColumns: ["geom", ...columns],
  };
}

export function buildSymDifferenceSql(options: {
  leftLayer: string;
  leftGeometry: string;
  leftFields: string[];
  rightLayer: string;
  rightGeometry: string;
  rightFields: string[];
  joinFieldPrefix?: string;
}): BuiltSql {
  const { columns, expressions, joinExpressions } = outputColumnsList(
    options.leftFields,
    options.rightFields,
    options.joinFieldPrefix ?? "",
  );
  const leftAliases = columns.slice(0, options.leftFields.length);
  const rightAliases = columns.slice(options.leftFields.length);
  const leftGeometry = quoteSqlIdentifier(options.leftGeometry);
  const rightGeometry = quoteSqlIdentifier(options.rightGeometry);
  const geometryAlias = quoteSqlIdentifier("geom");
  const nullLeft = leftAliases.map((alias) => `NULL AS ${quoteSqlIdentifier(alias)}`).join(", ");
  const nullRight = rightAliases.map((alias) => `NULL AS ${quoteSqlIdentifier(alias)}`).join(", ");
  const leftDifference = `CASE WHEN NOT EXISTS (SELECT 1 FROM ${quoteSqlIdentifier(options.rightLayer)}) THEN a.${leftGeometry} ELSE ST_Difference(a.${leftGeometry}, (SELECT ST_Union(b.${rightGeometry}) FROM ${quoteSqlIdentifier(options.rightLayer)} b)) END`;
  const rightDifference = `CASE WHEN NOT EXISTS (SELECT 1 FROM ${quoteSqlIdentifier(options.leftLayer)}) THEN b.${rightGeometry} ELSE ST_Difference(b.${rightGeometry}, (SELECT ST_Union(a.${leftGeometry}) FROM ${quoteSqlIdentifier(options.leftLayer)} a)) END`;
  const leftPart = `SELECT ${[...expressions, nullRight, `${leftDifference} AS ${geometryAlias}`].filter(Boolean).join(", ")} FROM ${quoteSqlIdentifier(options.leftLayer)} a WHERE NOT ST_IsEmpty(${leftDifference})`;
  const rightPart = `SELECT ${[nullLeft, ...joinExpressions, `${rightDifference} AS ${geometryAlias}`].filter(Boolean).join(", ")} FROM ${quoteSqlIdentifier(options.rightLayer)} b WHERE NOT ST_IsEmpty(${rightDifference})`;
  return {
    sql: `${leftPart} UNION ALL ${rightPart}`,
    outputColumns: ["geom", ...columns],
  };
}

export function buildSplitLineAtPointSql(options: {
  lineLayer: string;
  lineGeometry: string;
  lineFields: string[];
  pointLayer: string;
  pointGeometry: string;
}): BuiltSql {
  const lineFields = options.lineFields.map((field) => quoteSqlIdentifier(field));
  const fieldList = lineFields.length > 0 ? `${lineFields.join(", ")}, ` : "";
  const fieldRefs = lineFields.length > 0 ? `${lineFields.join(", ")}, ` : "";
  const lineGeometry = quoteSqlIdentifier(options.lineGeometry);
  const pointGeometry = quoteSqlIdentifier(options.pointGeometry);
  const sql = `WITH
  __blades AS (
    SELECT a.rowid AS __line_rowid, ST_Collect(b.${pointGeometry}) AS __blade
    FROM ${quoteSqlIdentifier(options.lineLayer)} a JOIN ${quoteSqlIdentifier(options.pointLayer)} b ON ST_Intersects(a.${lineGeometry}, b.${pointGeometry})
    GROUP BY a.rowid
  ),
  __split AS (
    SELECT a.rowid AS __line_rowid, ${fieldRefs}CASE WHEN bl.__blade IS NULL THEN a.${lineGeometry} ELSE ST_Split(a.${lineGeometry}, bl.__blade) END AS __shape
    FROM ${quoteSqlIdentifier(options.lineLayer)} a LEFT JOIN __blades bl ON bl.__line_rowid = a.rowid
  ),
  __counts AS (
    SELECT __line_rowid, ${fieldRefs}__shape, CASE WHEN ST_NumGeometries(__shape) IS NULL OR ST_NumGeometries(__shape) < 1 THEN 1 ELSE ST_NumGeometries(__shape) END AS __count FROM __split
  ),
  __expanded(__line_rowid, __part, __count) AS (
    SELECT __line_rowid, 1, __count FROM __counts
    UNION ALL
    SELECT __line_rowid, __part + 1, __count FROM __expanded WHERE __part < __count
  )
  SELECT ${fieldRefs}CASE WHEN c.__count > 1 THEN ST_GeometryN(c.__shape, e.__part) ELSE c.__shape END AS ${quoteSqlIdentifier("geom")}
  FROM __counts c JOIN __expanded e ON c.__line_rowid = e.__line_rowid`;
  return { sql, outputColumns: ["geom", ...options.lineFields] };
}

export function buildSplitPolygonByLineSql(options: {
  polygonLayer: string;
  polygonGeometry: string;
  polygonFields: string[];
  lineLayer: string;
  lineGeometry: string;
}): BuiltSql {
  const polygonFields = options.polygonFields.map((field) => quoteSqlIdentifier(field));
  const fieldRefsFromP = polygonFields.length > 0 ? polygonFields.map((field) => `p.${field}`).join(", ") + ", " : "";
  const fieldNames = polygonFields.length > 0 ? `${polygonFields.join(", ")}, ` : "";
  const polygonGeometry = quoteSqlIdentifier(options.polygonGeometry);
  const lineGeometry = quoteSqlIdentifier(options.lineGeometry);
  const sql = `WITH
  __lines AS (
    SELECT p.rowid AS __poly_rowid, ${fieldRefsFromP}p.${polygonGeometry} AS __poly,
      (SELECT ST_Node(ST_Collect(__blade)) FROM (
        SELECT ST_Boundary(p.${polygonGeometry}) AS __blade
        UNION ALL
        SELECT l.${lineGeometry} AS __blade FROM ${quoteSqlIdentifier(options.lineLayer)} l WHERE ST_Intersects(p.${polygonGeometry}, l.${lineGeometry})
      ) AS __blade_rows) AS __noded
    FROM ${quoteSqlIdentifier(options.polygonLayer)} p
  ),
  __pieces AS (
    SELECT __poly_rowid, ${fieldNames}__poly, ST_Polygonize(__noded) AS __shapes FROM __lines GROUP BY __poly_rowid
  ),
  __counts AS (
    SELECT __poly_rowid, ${fieldNames}__poly, __shapes, CASE WHEN ST_NumGeometries(__shapes) IS NULL OR ST_NumGeometries(__shapes) < 1 THEN 0 ELSE ST_NumGeometries(__shapes) END AS __count FROM __pieces
  ),
  __expanded(__poly_rowid, __part, __count) AS (
    SELECT __poly_rowid, 1, __count FROM __counts WHERE __count > 0
    UNION ALL
    SELECT __poly_rowid, __part + 1, __count FROM __expanded WHERE __part < __count
  ),
  __piece_rows AS (
    SELECT ${polygonFields.length > 0 ? `${polygonFields.map((field) => `c.${field} AS ${field}`).join(", ")}, ` : ""}c.__poly,
      CASE WHEN c.__count > 1 THEN ST_GeometryN(c.__shapes, e.__part) ELSE c.__shapes END AS __piece
    FROM __counts c JOIN __expanded e ON c.__poly_rowid = e.__poly_rowid
  )
  SELECT ${fieldNames}__piece AS ${quoteSqlIdentifier("geom")}
  FROM __piece_rows
  WHERE NOT ST_IsEmpty(__piece) AND ST_Intersects(ST_PointOnSurface(__piece), __poly)`;
  return { sql, outputColumns: ["geom", ...options.polygonFields] };
}

export function buildDelaunayTriangulationSql(options: {
  layer: string;
  geometry: string;
}): BuiltSql {
  const layer = quoteSqlIdentifier(options.layer);
  const geometry = quoteSqlIdentifier(options.geometry);
  const sql = `WITH RECURSIVE
  __uniq AS (
    SELECT DISTINCT ST_AsBinary(ST_Centroid(${geometry})) AS __wkb
    FROM ${layer}
    WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry})
  ),
  __tri AS (
    SELECT ST_DelaunayTriangulation(ST_Collect(ST_GeomFromWKB(__wkb))) AS __geom FROM __uniq
  ),
  __count AS (SELECT __geom, ST_NumGeometries(__geom) AS __n FROM __tri),
  __parts(k) AS (
    SELECT 1
    UNION ALL
    SELECT k + 1 FROM __parts WHERE k < (SELECT __n FROM __count)
  )
  SELECT k AS tri_id,
    ST_GeometryN(c.__geom, k) AS ${quoteSqlIdentifier("geom")},
    ST_Area(ST_GeometryN(c.__geom, k)) AS area_sq
  FROM __parts CROSS JOIN __count c
  WHERE c.__n IS NOT NULL AND k <= c.__n`;
  return { sql, outputColumns: ["geom", "tri_id", "area_sq"] };
}

export function buildPolygonsToLinesSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
}): BuiltSql {
  const layer = quoteSqlIdentifier(options.layer);
  const geometry = quoteSqlIdentifier(options.geometry);
  const fields = options.fields.map((field) => quoteSqlIdentifier(field));
  const fieldList = fields.length > 0 ? `${fields.join(", ")}, ` : "";
  const fieldRefs = fields.length > 0 ? `${fields.map((field) => `c.${field}`).join(", ")}, ` : "";
  const sql = `WITH RECURSIVE
  __base AS (
    SELECT rowid AS __rowid, ${fieldList}${geometry} AS __geom
    FROM ${layer}
    WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry})
  ),
  __bounds AS (
    SELECT __rowid, ${fieldList}CASE
      WHEN ST_GeometryType(__geom) IN ('POLYGON', 'MULTIPOLYGON') THEN ST_Boundary(__geom)
      ELSE NULL
    END AS __bounds
    FROM __base
  ),
  __counts AS (
    SELECT __rowid, ${fieldList}__bounds,
      CASE
        WHEN __bounds IS NULL THEN 0
        WHEN ST_NumGeometries(__bounds) IS NULL OR ST_NumGeometries(__bounds) < 1 THEN 1
        ELSE ST_NumGeometries(__bounds)
      END AS __count
    FROM __bounds
  ),
  __parts(__rowid, __part, __count) AS (
    SELECT __rowid, 1, __count FROM __counts WHERE __count > 0
    UNION ALL
    SELECT __rowid, __part + 1, __count FROM __parts WHERE __part < __count
  )
  SELECT ${fieldRefs}p.__part - 1 AS ${quoteSqlIdentifier("_ring_index")},
    CASE WHEN c.__count > 1 THEN ST_GeometryN(c.__bounds, p.__part) ELSE c.__bounds END AS ${quoteSqlIdentifier("geom")}
  FROM __counts c JOIN __parts p ON c.__rowid = p.__rowid`;
  return { sql, outputColumns: ["geom", ...options.fields, "_ring_index"] };
}

export function buildLinesToPolygonsSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
}): BuiltSql {
  const layer = quoteSqlIdentifier(options.layer);
  const geometry = quoteSqlIdentifier(options.geometry);
  const fields = options.fields.map((field) => quoteSqlIdentifier(field));
  const fieldList = fields.length > 0 ? `${fields.join(", ")}, ` : "";
  const closed = `ST_Equals(ST_StartPoint(${geometry}), ST_EndPoint(${geometry}))`;
  const eligible = `ST_GeometryType(${geometry}) IN ('LINESTRING', 'LINEARRING')
    AND (ST_NumPoints(${geometry}) >= 4 OR (ST_NumPoints(${geometry}) = 3 AND NOT ${closed}))`;
  const sql = `SELECT ${fieldList}CASE
    WHEN ${eligible}
    THEN ST_MakePolygon(CASE WHEN ${closed} THEN ${geometry} ELSE ST_AddPoint(${geometry}, ST_StartPoint(${geometry})) END)
  END AS ${quoteSqlIdentifier("geom")}
  FROM ${layer}
  WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry}) AND ${eligible}`;
  return { sql, outputColumns: ["geom", ...options.fields] };
}

export function buildMinimumBoundingBoxSql(options: {
  layer: string;
  geometry: string;
  fields: string[];
}): BuiltSql {
  const layer = quoteSqlIdentifier(options.layer);
  const geometry = quoteSqlIdentifier(options.geometry);
  const fields = options.fields.map((field) => quoteSqlIdentifier(field));
  const fieldList = fields.length > 0 ? `${fields.join(", ")}, ` : "";
  const width = `(ST_MaxX(${geometry}) - ST_MinX(${geometry}))`;
  const height = `(ST_MaxY(${geometry}) - ST_MinY(${geometry}))`;
  const sql = `SELECT ${fieldList}${width} AS mb_width,
    ${height} AS mb_height,
    ${width} * ${height} AS mb_area,
    ST_Envelope(${geometry}) AS ${quoteSqlIdentifier("geom")}
  FROM ${layer}
  WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry})`;
  return { sql, outputColumns: ["geom", ...options.fields, "mb_width", "mb_height", "mb_area"] };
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
