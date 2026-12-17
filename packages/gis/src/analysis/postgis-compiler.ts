import {
  PostgisPushdownError,
  type PostgisAnalysisOperation,
  type PostgisPushdownTableRef,
} from "./postgis-executor.js";
import {
  quoteSqlIdentifier,
  spatialPredicateSql,
  validateWhereClause,
  type SpatialPredicateName,
} from "./sql.js";

export interface CompiledPostgisColumn {
  name: string;
  geometry?: boolean;
}

export interface CompiledPostgisQuery {
  sql: string;
  columns: CompiledPostgisColumn[];
  geometryColumn: string | null;
}

const IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_$]*$/;
const PREDICATES: SpatialPredicateName[] = ["intersects", "within", "contains", "crosses", "overlaps", "touches", "dwithin"];

function relation(table: PostgisPushdownTableRef): string {
  if (!IDENTIFIER.test(table.schema) || !IDENTIFIER.test(table.table)) {
    throw new PostgisPushdownError("PostGIS schema/table must be plain SQL identifiers.", "INVALID_IDENTIFIER");
  }
  return `${quoteSqlIdentifier(table.schema)}.${quoteSqlIdentifier(table.table)}`;
}

function geometry(table: PostgisPushdownTableRef, alias: string, column = table.geometryColumn): string {
  if (!column?.trim()) throw new PostgisPushdownError("PostGIS geometry column is required.", "INVALID_IDENTIFIER");
  return `${alias}.${quoteSqlIdentifier(column)}`;
}

function fieldColumns(
  table: PostgisPushdownTableRef,
  alias: string,
  fields: string[],
  used: Set<string>,
  prefix = "",
): { selects: string[]; columns: string[] } {
  const selects: string[] = [];
  const columns: string[] = [];
  for (const field of fields) {
    if (!table.fields.includes(field)) {
      throw new PostgisPushdownError(`字段 '${field}' 不存在于 ${table.schema}.${table.table}。`, "UNKNOWN_FIELD");
    }
    let output = `${prefix}${field}`;
    let suffix = 1;
    while (used.has(output.toLowerCase())) output = `${prefix}${field}_${suffix++}`;
    used.add(output.toLowerCase());
    selects.push(`${alias}.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(output)}`);
    columns.push(output);
  }
  return { selects, columns };
}

function geometryAlias(used: Set<string>): string {
  let alias = "geom";
  let suffix = 1;
  while (used.has(alias.toLowerCase())) alias = `geom_${suffix++}`;
  used.add(alias.toLowerCase());
  return alias;
}

function numberArg(value: unknown, label: string, options: { min?: number; max?: number; integer?: boolean } = {}): number | undefined {
  if (value === undefined || value === null || value === "") return undefined;
  const numeric = Number(value);
  if (!Number.isFinite(numeric)) throw new PostgisPushdownError(`${label} must be a finite number.`, "INVALID_ARGUMENT");
  if (options.integer && !Number.isInteger(numeric)) throw new PostgisPushdownError(`${label} must be an integer.`, "INVALID_ARGUMENT");
  if (options.min !== undefined && numeric < options.min) throw new PostgisPushdownError(`${label} must be >= ${options.min}.`, "INVALID_ARGUMENT");
  if (options.max !== undefined && numeric > options.max) throw new PostgisPushdownError(`${label} must be <= ${options.max}.`, "INVALID_ARGUMENT");
  return numeric;
}

function stringArrayArg(value: unknown, label: string): string[] {
  if (value === undefined || value === null) return [];
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string" || !item.trim())) {
    throw new PostgisPushdownError(`${label} 必须是字符串数组。`, "INVALID_ARGUMENT");
  }
  return value.map((item) => (item as string).trim());
}

function predicateArg(value: unknown): SpatialPredicateName {
  if (typeof value !== "string" || !PREDICATES.includes(value as SpatialPredicateName)) {
    throw new PostgisPushdownError(`空间谓词必须是 ${PREDICATES.join(", ")} 之一。`, "INVALID_ARGUMENT");
  }
  return value as SpatialPredicateName;
}

function requireInputs(inputs: PostgisPushdownTableRef[], count: number, operation: string): PostgisPushdownTableRef[] {
  if (!Array.isArray(inputs) || inputs.length < count) {
    throw new PostgisPushdownError(`PostGIS 下推算子 ${operation} 需要至少 ${count} 个表输入。`, "INVALID_INPUT");
  }
  return inputs;
}

function buildFieldSelect(
  table: PostgisPushdownTableRef,
  alias: string,
  fields: string[] | undefined,
  used: Set<string>,
): { selects: string[]; columns: string[]; fields: string[] } {
  const selected = fields ?? table.fields;
  const result = fieldColumns(table, alias, selected, used);
  return { ...result, fields: selected };
}

function geometryResult(used: Set<string>, geometrySelect: string, selects: string[], columns: string[]): CompiledPostgisQuery {
  const geomAlias = geometryAlias(used);
  return {
    sql: `SELECT ${[...selects, `${geometrySelect} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")}`,
    columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileClip(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [input, mask] = requireInputs(inputs, 2, "clip");
  const used = new Set<string>();
  const { selects, columns } = buildFieldSelect(input!, "a", undefined, used);
  const maskUnion = `(SELECT ST_Union(${quoteSqlIdentifier(mask!.geometryColumn)}) AS geom FROM ${relation(mask!)}) m`;
  const aGeom = geometry(input!, "a");
  const intersection = `ST_Intersection(${aGeom}, m.geom)`;
  const geomAlias = geometryAlias(used);
  const sql = `SELECT ${[...selects, `${intersection} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(input!)} a CROSS JOIN ${maskUnion} WHERE ST_Intersects(${aGeom}, m.geom) AND NOT ST_IsEmpty(${intersection})`;
  void args;
  return { sql, columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }], geometryColumn: geomAlias };
}

function compileIntersect(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [left, right] = requireInputs(inputs, 2, "intersect");
  const keep = stringArrayArg(args.keepFields, "keepFields");
  const prefix = typeof args.joinFieldPrefix === "string" ? args.joinFieldPrefix : "";
  const used = new Set<string>();
  const leftFields = keep.length ? left!.fields.filter((field) => keep.includes(field)) : left!.fields;
  const rightFields = keep.length ? right!.fields.filter((field) => keep.includes(field)) : right!.fields;
  const leftSelect = fieldColumns(left!, "a", leftFields, used);
  const rightSelect = fieldColumns(right!, "b", rightFields, used, prefix);
  const leftGeom = geometry(left!, "a");
  const rightGeom = geometry(right!, "b");
  const intersection = `ST_Intersection(${leftGeom}, ${rightGeom})`;
  const geomAlias = geometryAlias(used);
  const sql = `SELECT ${[...leftSelect.selects, ...rightSelect.selects, `${intersection} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(left!)} a JOIN ${relation(right!)} b ON ST_Intersects(${leftGeom}, ${rightGeom}) WHERE NOT ST_IsEmpty(${intersection})`;
  return {
    sql,
    columns: [...[...leftSelect.columns, ...rightSelect.columns].map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileDifference(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [input, erase] = requireInputs(inputs, 2, "difference");
  const used = new Set<string>();
  const { selects, columns } = buildFieldSelect(input!, "a", undefined, used);
  const aGeom = geometry(input!, "a");
  const eraseUnion = `(SELECT ST_Union(${quoteSqlIdentifier(erase!.geometryColumn)}) AS geom FROM ${relation(erase!)}) e`;
  const subtracted = `CASE WHEN e.geom IS NULL THEN ${aGeom} ELSE ST_Difference(${aGeom}, e.geom) END`;
  const geomAlias = geometryAlias(used);
  const sql = `SELECT ${[...selects, `${subtracted} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(input!)} a CROSS JOIN ${eraseUnion} WHERE e.geom IS NULL OR NOT ST_IsEmpty(ST_Difference(${aGeom}, e.geom))`;
  void args;
  return { sql, columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }], geometryColumn: geomAlias };
}

function compileUnion(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [left, right] = requireInputs(inputs, 2, "union");
  const geomAlias = geometryAlias(new Set());
  const sql = `SELECT ST_Union(geom) AS ${quoteSqlIdentifier(geomAlias)} FROM (SELECT ${quoteSqlIdentifier(left!.geometryColumn)} AS geom FROM ${relation(left!)} UNION ALL SELECT ${quoteSqlIdentifier(right!.geometryColumn)} AS geom FROM ${relation(right!)}) u`;
  void args;
  return { sql, columns: [{ name: geomAlias, geometry: true }], geometryColumn: geomAlias };
}

function compileDissolve(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "dissolve");
  const groupBy = stringArrayArg(args.groupByFields, "groupByFields");
  const used = new Set<string>();
  const columns: CompiledPostgisColumn[] = [];
  const selects: string[] = [];
  for (const field of groupBy) {
    if (!source!.fields.includes(field)) throw new PostgisPushdownError(`字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
    used.add(field.toLowerCase());
    columns.push({ name: field });
    selects.push(quoteSqlIdentifier(field));
  }
  const aggregations = Array.isArray(args.aggregations) ? args.aggregations : [];
  for (const entry of aggregations) {
    if (!entry || typeof entry !== "object") throw new PostgisPushdownError("aggregations 格式无效。", "INVALID_ARGUMENT");
    const agg = entry as Record<string, unknown>;
    const op = String(agg.op ?? "");
    if (!["count", "sum", "avg", "min", "max"].includes(op)) throw new PostgisPushdownError(`不支持的聚合 ${op}。`, "INVALID_ARGUMENT");
    const field = typeof agg.field === "string" ? agg.field : undefined;
    if (op !== "count" && !field) throw new PostgisPushdownError(`聚合 ${op} 需要 field。`, "INVALID_ARGUMENT");
    if (field && !source!.fields.includes(field)) throw new PostgisPushdownError(`字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
    let alias = typeof agg.alias === "string" && agg.alias.trim() ? agg.alias.trim() : (op === "count" && !field ? "count" : `${op}_${field}`);
    while (used.has(alias.toLowerCase())) alias = `${alias}_2`;
    used.add(alias.toLowerCase());
    columns.push({ name: alias });
    selects.push(`${op.toUpperCase()}(${field ? quoteSqlIdentifier(field) : "*"}) AS ${quoteSqlIdentifier(alias)}`);
  }
  const geomAlias = geometryAlias(used);
  selects.push(`ST_UnaryUnion(ST_Collect(${geometry(source!, "s")})) AS ${quoteSqlIdentifier(geomAlias)}`);
  columns.push({ name: geomAlias, geometry: true });
  const groupClause = groupBy.length ? ` GROUP BY ${groupBy.map((field) => quoteSqlIdentifier(field)).join(", ")}` : "";
  return {
    sql: `SELECT ${selects.join(", ")} FROM ${relation(source!)} s${groupClause}`,
    columns,
    geometryColumn: geomAlias,
  };
}

function compileBuffer(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "buffer");
  const geom = geometry(source!, "s");
  const distanceField = typeof args.distanceField === "string" && args.distanceField.trim() ? args.distanceField.trim() : undefined;
  if (distanceField && !source!.fields.includes(distanceField)) {
    throw new PostgisPushdownError(`distanceField '${distanceField}' 不存在。`, "UNKNOWN_FIELD");
  }
  const distanceMeters = numberArg(args.distanceMeters, "distanceMeters", { min: 0 });
  if (distanceMeters === undefined && !distanceField) {
    throw new PostgisPushdownError("缓冲区需要 distanceMeters 或 distanceField。", "INVALID_ARGUMENT");
  }
  const quadSegs = numberArg(args.quadSegs, "quadSegs", { min: 1, max: 64, integer: true }) ?? 8;
  const distanceExpr = distanceField ? `CAST(${quoteSqlIdentifier(distanceField)} AS double precision)` : String(distanceMeters);
  const bufferExpr = `ST_Buffer(${geom}, ${distanceExpr}, ${quadSegs})`;
  const dissolve = args.dissolve === true;
  const groupBy = stringArrayArg(args.groupByFields, "groupByFields");
  const used = new Set<string>();
  if (dissolve) {
    const columns: CompiledPostgisColumn[] = [];
    const selects: string[] = [];
    for (const field of groupBy) {
      if (!source!.fields.includes(field)) throw new PostgisPushdownError(`字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
      used.add(field.toLowerCase());
      columns.push({ name: field });
      selects.push(quoteSqlIdentifier(field));
    }
    const geomAlias = geometryAlias(used);
    const union = groupBy.length > 0
      ? `ST_UnaryUnion(ST_Collect(${bufferExpr}))`
      : `ST_UnaryUnion(ST_Collect(${bufferExpr}))`;
    selects.push(`${union} AS ${quoteSqlIdentifier(geomAlias)}`);
    columns.push({ name: geomAlias, geometry: true });
    const groupClause = groupBy.length ? ` GROUP BY ${groupBy.map((field) => quoteSqlIdentifier(field)).join(", ")}` : "";
    return {
      sql: `SELECT ${selects.join(", ")} FROM ${relation(source!)} s${groupClause}`,
      columns,
      geometryColumn: geomAlias,
    };
  }
  const { selects, columns } = buildFieldSelect(source!, "s", undefined, used);
  const geomAlias = geometryAlias(used);
  return {
    sql: `SELECT ${[...selects, `${bufferExpr} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(source!)} s`,
    columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileCentroid(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "centroid");
  const used = new Set<string>();
  const { selects, columns } = buildFieldSelect(source!, "s", undefined, used);
  const expression = args.pointOnSurface === true
    ? `ST_PointOnSurface(${geometry(source!, "s")})`
    : `ST_Centroid(${geometry(source!, "s")})`;
  const geomAlias = geometryAlias(used);
  return {
    sql: `SELECT ${[...selects, `${expression} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(source!)} s`,
    columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileConvexHull(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "convex_hull");
  const groupBy = typeof args.groupByField === "string" && args.groupByField.trim() ? args.groupByField.trim() : undefined;
  const used = new Set<string>();
  const columns: CompiledPostgisColumn[] = [];
  const selects: string[] = [];
  if (groupBy) {
    if (!source!.fields.includes(groupBy)) throw new PostgisPushdownError(`字段 '${groupBy}' 不存在。`, "UNKNOWN_FIELD");
    used.add(groupBy.toLowerCase());
    columns.push({ name: groupBy });
    selects.push(quoteSqlIdentifier(groupBy));
  }
  const geomAlias = geometryAlias(used);
  selects.push(`ST_ConvexHull(ST_Collect(${geometry(source!, "s")})) AS ${quoteSqlIdentifier(geomAlias)}`);
  columns.push({ name: geomAlias, geometry: true });
  const groupClause = groupBy ? ` GROUP BY ${quoteSqlIdentifier(groupBy)}` : "";
  return {
    sql: `SELECT ${selects.join(", ")} FROM ${relation(source!)} s${groupClause}`,
    columns,
    geometryColumn: geomAlias,
  };
}

function compileCalcGeometry(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "calc_geometry");
  const metrics = stringArrayArg(args.metrics, "metrics");
  if (metrics.length === 0) throw new PostgisPushdownError("至少需要一个几何指标。", "INVALID_ARGUMENT");
  const outputFields = args.outputFields && typeof args.outputFields === "object" && !Array.isArray(args.outputFields)
    ? args.outputFields as Record<string, string>
    : {};
  const used = new Set<string>();
  const { selects, columns } = buildFieldSelect(source!, "s", undefined, used);
  const geom = geometry(source!, "s");
  const expressions: Record<string, string> = {
    area_m2: `ST_Area(${geom})`,
    area_km2: `(ST_Area(${geom}) / 1000000.0)`,
    length_m: `ST_Length(${geom})`,
    perimeter_m: `ST_Perimeter(${geom})`,
  };
  const metricSelects: string[] = [];
  const metricColumns: CompiledPostgisColumn[] = [];
  for (const metric of metrics) {
    const expression = expressions[metric];
    if (!expression) throw new PostgisPushdownError(`不支持的几何指标 '${metric}'。`, "INVALID_ARGUMENT");
    let alias = outputFields[metric]?.trim() || metric;
    while (used.has(alias.toLowerCase())) alias = `${alias}_2`;
    used.add(alias.toLowerCase());
    metricSelects.push(`${expression} AS ${quoteSqlIdentifier(alias)}`);
    metricColumns.push({ name: alias });
  }
  const geomAlias = geometryAlias(used);
  return {
    sql: `SELECT ${[...selects, ...metricSelects, `${geom} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(source!)} s`,
    columns: [...columns.map((name) => ({ name })), ...metricColumns, { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileAttributeFilter(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "attribute_filter");
  const where = validateWhereClause(typeof args.whereClause === "string" ? args.whereClause : "");
  const used = new Set<string>();
  const { selects, columns } = buildFieldSelect(source!, "s", undefined, used);
  const geomAlias = geometryAlias(used);
  return {
    sql: `SELECT ${[...selects, `${geometry(source!, "s")} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(source!)} s WHERE ${where}`,
    columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileSpatialFilter(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [target, predicateTable] = requireInputs(inputs, 2, "spatial_filter");
  const predicate = predicateArg(args.predicate);
  const distance = numberArg(args.distanceMeters, "distanceMeters", { min: 0 });
  if (predicate === "dwithin" && distance === undefined) {
    throw new PostgisPushdownError("dwithin 空间筛选需要非负 distanceMeters。", "INVALID_ARGUMENT");
  }
  const used = new Set<string>();
  const { selects, columns } = buildFieldSelect(target!, "a", undefined, used);
  const condition = spatialPredicateSql(geometry(target!, "a"), geometry(predicateTable!, "b"), predicate, distance, { dialect: "postgis" });
  const geomAlias = geometryAlias(used);
  return {
    sql: `SELECT ${[...selects, `${geometry(target!, "a")} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(target!)} a WHERE EXISTS (SELECT 1 FROM ${relation(predicateTable!)} b WHERE ${condition})`,
    columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileSpatialJoin(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [target, join] = requireInputs(inputs, 2, "spatial_join");
  const predicate = predicateArg(args.predicate);
  const distance = numberArg(args.distanceMeters, "distanceMeters", { min: 0 });
  if (predicate === "dwithin" && distance === undefined) {
    throw new PostgisPushdownError("dwithin 空间连接需要非负 distanceMeters。", "INVALID_ARGUMENT");
  }
  const joinType = typeof args.joinType === "string" ? args.joinType : "one_to_many";
  if (!["one_to_one", "one_to_many"].includes(joinType)) {
    throw new PostgisPushdownError("joinType 必须是 one_to_one 或 one_to_many。", "INVALID_ARGUMENT");
  }
  const joinFieldsArg = stringArrayArg(args.joinFields, "joinFields");
  const joinFields = joinFieldsArg.length ? joinFieldsArg : join!.fields;
  for (const field of joinFields) {
    if (!join!.fields.includes(field)) throw new PostgisPushdownError(`join 字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
  }
  const prefix = typeof args.joinFieldPrefix === "string" ? args.joinFieldPrefix : "";
  const used = new Set<string>();
  const targetSelect = fieldColumns(target!, "a", target!.fields, used);
  const joinSelect = fieldColumns(join!, "b", joinFields, used, prefix);
  const joinSelects = joinSelect.selects;
  const joinColumns = joinSelect.columns;
  const condition = spatialPredicateSql(geometry(target!, "a"), geometry(join!, "b"), predicate, distance, { dialect: "postgis" });
  const geomAlias = geometryAlias(used);
  const geometrySelect = `${geometry(target!, "a")} AS ${quoteSqlIdentifier(geomAlias)}`;
  const columns = [...targetSelect.columns, ...joinColumns];
  if (joinType === "one_to_one") {
    const innerSelects = [...targetSelect.selects, ...joinSelects, geometrySelect].join(", ");
    const inner = `SELECT ${innerSelects}, ROW_NUMBER() OVER (PARTITION BY a.ctid ORDER BY b.ctid) AS __dbstudio_rn FROM ${relation(target!)} a JOIN ${relation(join!)} b ON ${condition}`;
    return {
      sql: `SELECT ${[...columns, geomAlias].map((name) => quoteSqlIdentifier(name)).join(", ")} FROM (${inner}) q WHERE __dbstudio_rn = 1`,
      columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
      geometryColumn: geomAlias,
    };
  }
  return {
    sql: `SELECT ${[...targetSelect.selects, ...joinSelects, geometrySelect].join(", ")} FROM ${relation(target!)} a JOIN ${relation(join!)} b ON ${condition}`,
    columns: [...columns.map((name) => ({ name })), { name: geomAlias, geometry: true }],
    geometryColumn: geomAlias,
  };
}

function compileNearestNeighbor(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [target, near] = requireInputs(inputs, 2, "nearest_neighbor");
  const k = numberArg(args.k, "k", { min: 1, max: 100, integer: true }) ?? 1;
  const maxDistance = numberArg(args.maxDistanceMeters, "maxDistanceMeters", { min: 0 });
  const nearFieldsArg = stringArrayArg(args.nearFields, "nearFields");
  const nearFields = nearFieldsArg.length ? nearFieldsArg : near!.fields;
  for (const field of nearFields) {
    if (!near!.fields.includes(field)) throw new PostgisPushdownError(`near 字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
  }
  const used = new Set<string>();
  const targetSelect = fieldColumns(target!, "a", target!.fields, used);
  const nearSelect = fieldColumns(near!, "b", nearFields, used, "near_");
  const nearColumns = nearSelect.columns;
  const distance = `ST_Distance(${geometry(target!, "a")}, ${geometry(near!, "b")})`;
  const geomAlias = geometryAlias(used);
  let distAlias = "distance";
  let distSuffix = 1;
  while (used.has(distAlias.toLowerCase())) distAlias = `distance_${distSuffix++}`;
  used.add(distAlias.toLowerCase());
  const maxClause = maxDistance !== undefined ? ` AND ${distance} <= ${maxDistance}` : "";
  const sql = [
    `SELECT ${[...targetSelect.selects, ...nearSelect.selects, `${geometry(target!, "a")} AS ${quoteSqlIdentifier(geomAlias)}`, `${distance} AS ${quoteSqlIdentifier(distAlias)}`].join(", ")}`,
    `FROM ${relation(target!)} a`,
    `CROSS JOIN LATERAL (`,
    `  SELECT b.*, ${distance} AS __dbstudio_dist FROM ${relation(near!)} b`,
    `  ORDER BY ${geometry(near!, "b")} <-> ${geometry(target!, "a")} LIMIT ${k}`,
    `) b`,
    maxDistance !== undefined ? `WHERE ${distance} <= ${maxDistance}` : "",
  ].filter(Boolean).join(" ");
  return {
    sql,
    columns: [
      ...targetSelect.columns.map((name) => ({ name })),
      ...nearColumns.map((name) => ({ name })),
      { name: geomAlias, geometry: true },
      { name: distAlias },
    ],
    geometryColumn: geomAlias,
  };
}

function compileGroupStats(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  const [source] = requireInputs(inputs, 1, "group_stats");
  const groupBy = stringArrayArg(args.groupByFields, "groupByFields");
  const metrics = Array.isArray(args.metrics) ? args.metrics : [];
  if (groupBy.length === 0 && metrics.length === 0) {
    throw new PostgisPushdownError("分组统计至少需要一个分组字段或统计指标。", "INVALID_ARGUMENT");
  }
  const used = new Set<string>();
  const selects: string[] = [];
  const columns: CompiledPostgisColumn[] = [];
  for (const field of groupBy) {
    if (!source!.fields.includes(field)) throw new PostgisPushdownError(`字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
    used.add(field.toLowerCase());
    selects.push(quoteSqlIdentifier(field));
    columns.push({ name: field });
  }
  for (const entry of metrics) {
    if (!entry || typeof entry !== "object") throw new PostgisPushdownError("metrics 格式无效。", "INVALID_ARGUMENT");
    const metric = entry as Record<string, unknown>;
    const op = String(metric.op ?? "");
    if (!["count", "sum", "avg", "min", "max"].includes(op)) throw new PostgisPushdownError(`不支持的统计 ${op}。`, "INVALID_ARGUMENT");
    const field = typeof metric.field === "string" ? metric.field : undefined;
    if (op !== "count" && !field) throw new PostgisPushdownError(`统计 ${op} 需要 field。`, "INVALID_ARGUMENT");
    if (field && !source!.fields.includes(field)) throw new PostgisPushdownError(`字段 '${field}' 不存在。`, "UNKNOWN_FIELD");
    let alias = typeof metric.alias === "string" && metric.alias.trim()
      ? metric.alias.trim()
      : (op === "count" && !field ? "count" : `${op}_${field}`);
    while (used.has(alias.toLowerCase())) alias = `${alias}_2`;
    used.add(alias.toLowerCase());
    selects.push(`${op.toUpperCase()}(${field ? quoteSqlIdentifier(field) : "*"}) AS ${quoteSqlIdentifier(alias)}`);
    columns.push({ name: alias });
  }
  const groupClause = groupBy.length ? ` GROUP BY ${groupBy.map((field) => quoteSqlIdentifier(field)).join(", ")}` : "";
  return {
    sql: `SELECT ${selects.join(", ")} FROM ${relation(source!)} s${groupClause}`,
    columns,
    geometryColumn: null,
  };
}

function compileMergeLayers(inputs: PostgisPushdownTableRef[], args: Record<string, unknown>): CompiledPostgisQuery {
  if (inputs.length < 2) throw new PostgisPushdownError("merge_layers 至少需要两个输入表。", "INVALID_INPUT");
  const mode = typeof args.fieldUnionMode === "string" ? args.fieldUnionMode : "union";
  if (!["union", "intersection", "first"].includes(mode)) {
    throw new PostgisPushdownError("fieldUnionMode 必须是 union、intersection 或 first。", "INVALID_ARGUMENT");
  }
  let fields: string[];
  if (mode === "first") fields = [...inputs[0]!.fields];
  else if (mode === "intersection") fields = inputs[0]!.fields.filter((field) => inputs.slice(1).every((table) => table.fields.includes(field)));
  else {
    const seen = new Set<string>();
    fields = [];
    for (const table of inputs) for (const field of table.fields) if (!seen.has(field)) { seen.add(field); fields.push(field); }
  }
  const used = new Set<string>();
  const columns: CompiledPostgisColumn[] = fields.map((field) => ({ name: field }));
  const geomAlias = geometryAlias(used);
  columns.push({ name: geomAlias, geometry: true });
  const selects = inputs.map((table, index) => {
    const alias = `s${index + 1}`;
    const expressions = fields.map((field) => table.fields.includes(field)
      ? `${alias}.${quoteSqlIdentifier(field)}`
      : `NULL AS ${quoteSqlIdentifier(field)}`);
    return `SELECT ${[...expressions, `${geometry(table, alias)} AS ${quoteSqlIdentifier(geomAlias)}`].join(", ")} FROM ${relation(table)} ${alias}`;
  });
  return { sql: selects.join(" UNION ALL "), columns, geometryColumn: geomAlias };
}

/**
 * Compiles a spatial analysis operation into PostGIS-native SQL. All table and
 * field identifiers are validated/quoted; the caller executes the SQL through a
 * credential-bound PostgisQueryExecutor.
 */
export function compilePostgisOperation(
  operation: PostgisAnalysisOperation,
  inputs: PostgisPushdownTableRef[],
  args: Record<string, unknown> = {},
): CompiledPostgisQuery {
  switch (operation) {
    case "clip": return compileClip(inputs, args);
    case "intersect": return compileIntersect(inputs, args);
    case "difference": return compileDifference(inputs, args);
    case "union": return compileUnion(inputs, args);
    case "dissolve": return compileDissolve(inputs, args);
    case "buffer": return compileBuffer(inputs, args);
    case "centroid": return compileCentroid(inputs, args);
    case "convex_hull": return compileConvexHull(inputs, args);
    case "calc_geometry": return compileCalcGeometry(inputs, args);
    case "attribute_filter": return compileAttributeFilter(inputs, args);
    case "spatial_filter": return compileSpatialFilter(inputs, args);
    case "spatial_join": return compileSpatialJoin(inputs, args);
    case "nearest_neighbor": return compileNearestNeighbor(inputs, args);
    case "group_stats": return compileGroupStats(inputs, args);
    case "merge_layers": return compileMergeLayers(inputs, args);
    default:
      throw new PostgisPushdownError(`不支持 PostGIS 下推的算子：${String(operation)}`, "UNSUPPORTED_OPERATION");
  }
}
