const POSTGIS_GEOMETRY_TYPES = [
  "POINT",
  "LINESTRING",
  "POLYGON",
  "MULTIPOINT",
  "MULTILINESTRING",
  "MULTIPOLYGON",
  "GEOMETRYCOLLECTION",
] as const;

export type PostgisGeometryType = typeof POSTGIS_GEOMETRY_TYPES[number];
export type PostgisConstraintKind = "primary-key" | "unique";
export { POSTGIS_GEOMETRY_TYPES };

function quoteIdentifier(value: string): string {
  const trimmed = value.trim();
  if (!trimmed || trimmed.includes("\0")) throw new Error("对象名称不能为空。");
  return `"${trimmed.replaceAll('"', '""')}"`;
}

function quoteLiteral(value: string): string {
  return `'${value.replaceAll("'", "''")}'`;
}

function validateGeometry(geometryType: string, srid: number, dimension: number): asserts geometryType is PostgisGeometryType {
  if (!POSTGIS_GEOMETRY_TYPES.includes(geometryType as PostgisGeometryType)) {
    throw new Error("不支持的几何类型。");
  }
  if (!Number.isInteger(srid) || srid < 0) throw new Error("SRID 必须是非负整数。");
  if (![2, 3, 4].includes(dimension)) throw new Error("几何维度必须为 2、3 或 4。");
}

export function buildPostgisSpatialTableSql(input: {
  schema: string;
  table: string;
  geometryColumn: string;
  geometryType: PostgisGeometryType;
  srid: number;
  dimension: number;
  spatialIndex: boolean;
}): string[] {
  validateGeometry(input.geometryType, input.srid, input.dimension);
  const table = quoteIdentifier(input.table);
  const schema = quoteIdentifier(input.schema);
  const geometryColumn = quoteIdentifier(input.geometryColumn);
  if (input.geometryColumn.trim().toLowerCase() === "id") throw new Error("几何列名不能与默认主键 id 重复。");
  const qualified = `${schema}.${table}`;
  const statements = [
    `CREATE TABLE ${qualified} ("id" BIGSERIAL PRIMARY KEY);`,
    `SELECT AddGeometryColumn(${quoteLiteral(input.schema.trim())}, ${quoteLiteral(input.table.trim())}, ${quoteLiteral(input.geometryColumn.trim())}, ${input.srid}, ${quoteLiteral(input.geometryType)}, ${input.dimension});`,
  ];
  if (input.spatialIndex) statements.push(buildPostgisSpatialIndexSql(input.schema, input.table, input.geometryColumn));
  return statements;
}

export function buildPostgisAddGeometryColumnSql(input: {
  schema: string;
  table: string;
  geometryColumn: string;
  geometryType: PostgisGeometryType;
  srid: number;
  dimension: number;
  spatialIndex: boolean;
}): string[] {
  validateGeometry(input.geometryType, input.srid, input.dimension);
  quoteIdentifier(input.schema);
  quoteIdentifier(input.table);
  quoteIdentifier(input.geometryColumn);
  const statements = [
    `SELECT AddGeometryColumn(${quoteLiteral(input.schema.trim())}, ${quoteLiteral(input.table.trim())}, ${quoteLiteral(input.geometryColumn.trim())}, ${input.srid}, ${quoteLiteral(input.geometryType)}, ${input.dimension});`,
  ];
  if (input.spatialIndex) statements.push(buildPostgisSpatialIndexSql(input.schema, input.table, input.geometryColumn));
  return statements;
}

export function buildPostgisSpatialIndexSql(schema: string, table: string, geometryColumn: string): string {
  const name = `sidx_${table.trim()}_${geometryColumn.trim()}`;
  return `CREATE INDEX ${quoteIdentifier(name)} ON ${quoteIdentifier(schema)}.${quoteIdentifier(table)} USING GIST (${quoteIdentifier(geometryColumn)});`;
}

export function buildPostgisConstraintSql(
  schema: string,
  table: string,
  column: string,
  kind: PostgisConstraintKind,
): string {
  const constraint = kind === "primary-key" ? "PRIMARY KEY" : "UNIQUE";
  return `ALTER TABLE ${quoteIdentifier(schema)}.${quoteIdentifier(table)} ADD ${constraint} (${quoteIdentifier(column)});`;
}
