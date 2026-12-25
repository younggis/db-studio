import { isCollectionEngine } from "./collection-browser";
import type { ColumnInfo, DatabaseEngine, TableRowChange } from "@db-studio/shared";

const nonEditableDataType = /(?:array|binary|blob|bytea|clob|geography|geometry|image|json|large\s+object|object|raster|raw|variant|xml)/i;
const booleanDataType = /(?:^|\b)(?:bool(?:ean)?|bit)(?:\b|$)/i;
const numericDataType = /(?:int|decimal|numeric|real|float|double|number|money)/i;

export function isEditableColumn(column: ColumnInfo): boolean {
  return !column.primaryKey && !nonEditableDataType.test(column.dataType);
}

export function isSupportedPrimaryKey(column: ColumnInfo): boolean {
  return !nonEditableDataType.test(column.dataType);
}

export function quoteIdentifier(engine: DatabaseEngine, identifier: string): string {
  if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tdengine") {
    return "`" + identifier.replaceAll("`", "``") + "`";
  }
  if (engine === "sqlserver") {
    const escapedIdentifier = identifier.replaceAll("]", "]]");
    return `[${escapedIdentifier}]`;
  }
  return `"${identifier.replaceAll('"', '""')}"`;
}

export function quoteQualifiedTable(engine: DatabaseEngine, schema: string, table: string): string {
  return `${quoteIdentifier(engine, schema)}.${quoteIdentifier(engine, table)}`;
}

export function buildViewDefinitionQuery(engine: Exclude<DatabaseEngine, "mongodb">, schema: string, view: string) {
  switch (engine) {
    case "sqlite":
      return { sql: `SELECT sql AS definition FROM ${quoteIdentifier(engine, schema)}.sqlite_schema WHERE type = 'view' AND name = ?`, parameters: [view] };
    case "postgres":
    case "greenplum":
      return { sql: "SELECT definition FROM pg_catalog.pg_views WHERE schemaname = $1 AND viewname = $2", parameters: [schema, view] };
    case "mysql":
    case "oceanbase":
    case "mariadb":
      return { sql: "SELECT VIEW_DEFINITION AS definition FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", parameters: [schema, view] };
    case "sqlserver":
      return {
        sql: "SELECT m.definition FROM sys.views v JOIN sys.schemas s ON s.schema_id = v.schema_id JOIN sys.sql_modules m ON m.object_id = v.object_id WHERE s.name = @p1 AND v.name = @p2",
        parameters: [schema, view],
      };
    case "oracle":
      return { sql: 'SELECT TEXT AS "definition" FROM ALL_VIEWS WHERE OWNER = :1 AND VIEW_NAME = :2', parameters: [schema, view] };
  }
}

export function buildRenameTableSql(
  engine: Exclude<DatabaseEngine, "mongodb">,
  schema: string,
  table: string,
  newName: string,
): string {
  if (engine === "redis") throw new Error("Redis keys cannot be renamed via SQL ALTER TABLE.");
  if (engine === "duckdb") throw new Error("DuckDB CLI bridge does not support SQL ALTER TABLE rename in this editor.");
  const source = quoteQualifiedTable(engine, schema, table);
  if (engine === "sqlserver") {
    return `EXEC sys.sp_rename @objname = N'${source.replaceAll("'", "''")}', @newname = N'${newName.replaceAll("'", "''")}', @objtype = 'OBJECT';`;
  }
  if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase") {
    return `RENAME TABLE ${source} TO ${quoteQualifiedTable(engine, schema, newName)};`;
  }
  return `ALTER TABLE ${source} RENAME TO ${quoteIdentifier(engine, newName)};`;
}

export function buildRenameColumnSql(
  engine: Exclude<DatabaseEngine, "mongodb">,
  schema: string,
  table: string,
  column: string,
  newName: string,
): string {
  if (engine === "redis") throw new Error("Redis keys do not support SQL column renaming.");
  if (engine === "duckdb") throw new Error("DuckDB CLI bridge does not support SQL column renaming in this editor.");
  if (!column.trim() || !newName.trim()) throw new Error("字段名称不能为空。");
  const source = quoteQualifiedTable(engine, schema, table);
  if (engine === "sqlserver") {
    const qualifiedColumn = `${source}.${quoteIdentifier(engine, column)}`;
    return `EXEC sys.sp_rename @objname = N'${qualifiedColumn.replaceAll("'", "''")}', @newname = N'${newName.replaceAll("'", "''")}', @objtype = 'COLUMN';`;
  }
  return `ALTER TABLE ${source} RENAME COLUMN ${quoteIdentifier(engine, column)} TO ${quoteIdentifier(engine, newName)};`;
}

/** Only append a single catalog policy, never arbitrary SQL from metadata. */
export function greenplumCreateStatement(statement: string, distribution?: string): string {
  if (!distribution || !/^\s*CREATE\s+TABLE\b/i.test(statement) || !/\)\s*;?\s*$/.test(statement)) return statement;
  const identifier = /(?:[\p{L}_][\p{L}\p{N}_$]*|"(?:[^"\0]|"")+")/u.source;
  const policy = new RegExp(
    String.raw`^DISTRIBUTED\s+(?:RANDOMLY|REPLICATED|BY\s*\(\s*${identifier}(?:\s*,\s*${identifier})*\s*\))$`, "iu",
  );
  if (!policy.test(distribution.trim())) throw new Error("分布策略包含未知表达式，请手动检查 DDL。");
  return statement.trimEnd().replace(/;$/, "") + "\n" + distribution.trim() + ";";
}

export function buildDuplicateTableSql(
  engine: Exclude<DatabaseEngine, "mongodb">,
  schema: string,
  sourceName: string,
  targetName: string,
): string {
  if (isCollectionEngine(engine)) throw new Error("向量集合不支持 SQL 复制表模板。");
  if (engine === "tdengine") throw new Error("TDengine 不支持此复制表模板。");
  if (engine === "redis") throw new Error("Redis keys cannot be duplicated via SQL CREATE TABLE.");
  if (engine === "duckdb") throw new Error("DuckDB CLI bridge does not support table duplication in this editor.");
  if (engine === "neo4j") throw new Error("Neo4j 标签不支持 SQL 复制表模板；请使用 Cypher。");
  const source = quoteQualifiedTable(engine, schema, sourceName);
  const target = quoteQualifiedTable(engine, schema, targetName);
  switch (engine) {
    case "postgres":
    case "greenplum":
    case "kingbase":
    case "opengauss":
      return `CREATE TABLE ${target} (LIKE ${source} INCLUDING ALL);\nINSERT INTO ${target} SELECT * FROM ${source};`;
    case "mysql":
    case "oceanbase":
    case "mariadb":
    case "tidb":
      return `CREATE TABLE ${target} LIKE ${source};\nINSERT INTO ${target} SELECT * FROM ${source};`;
    case "sqlserver":
      return `SELECT * INTO ${target} FROM ${source};`;
    case "sqlite":
    case "oracle":
    case "dm8":
    case "doris":
    case "starrocks":
    case "clickhouse":
    case "trino":
    case "hive":
    case "elasticsearch":
      return `CREATE TABLE ${target} AS SELECT * FROM ${source};`;
  }
}

export function buildTableGrantSql(
  engine: Exclude<DatabaseEngine, "mongodb" | "sqlite">,
  schema: string,
  table: string,
  role: string,
): string {
  if (engine === "redis") throw new Error("Redis does not support SQL table GRANT statements.");
  if (engine === "duckdb") throw new Error("DuckDB does not support SQL table GRANT statements.");
  const target = quoteQualifiedTable(engine, schema, table);
  const privileges = "SELECT, INSERT, UPDATE, DELETE";
  if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase") {
    const account = `'${role.replaceAll("'", "''")}'@'%'`;
    return `GRANT ${privileges} ON ${target} TO ${account};`;
  }
  if (engine === "sqlserver") {
    return `GRANT ${privileges}, REFERENCES ON OBJECT::${target} TO ${quoteIdentifier(engine, role)};`;
  }
  if (engine === "oracle") {
    return `GRANT ${privileges}, REFERENCES ON ${target} TO ${quoteIdentifier(engine, role)};`;
  }
  return `GRANT ${privileges}, TRUNCATE, REFERENCES, TRIGGER ON TABLE ${target} TO ${quoteIdentifier(engine, role)};`;
}

export interface TableMaintenanceDraft {
  key: string;
  label: string;
  sql: string;
}

export function buildTableMaintenanceDrafts(
  engine: Exclude<DatabaseEngine, "mongodb">,
  schema: string,
  table: string,
): TableMaintenanceDraft[] {
  const target = quoteQualifiedTable(engine, schema, table);
  const sqlString = (value: string) => `'${value.replaceAll("'", "''")}'`;
  switch (engine) {
    case "postgres":
    case "greenplum":
    case "kingbase":
    case "opengauss":
      return [
        { key: "analyze", label: "ANALYZE", sql: `ANALYZE ${target};` },
        { key: "vacuum", label: "VACUUM", sql: `VACUUM ${target};` },
        { key: "reindex", label: "REINDEX TABLE", sql: `REINDEX TABLE ${target};` },
      ];
    case "mysql":
    case "oceanbase":
    case "mariadb":
    case "doris":
    case "starrocks":
    case "tidb":
      return ["ANALYZE", "OPTIMIZE", "CHECK", "REPAIR"].map((operation) => ({
        key: operation.toLowerCase(),
        label: `${operation} TABLE`,
        sql: `${operation} TABLE ${target};`,
      }));
    case "clickhouse":
      return [
        { key: "optimize", label: "OPTIMIZE TABLE", sql: `OPTIMIZE TABLE ${target};` },
      ];
    case "sqlserver":
      return [
        { key: "update-statistics", label: "UPDATE STATISTICS", sql: `UPDATE STATISTICS ${target};` },
        {
          key: "check-table",
          label: "DBCC CHECKTABLE",
          sql: `DBCC CHECKTABLE (N${sqlString(`${schema}.${table}`)}) WITH NO_INFOMSGS;`,
        },
      ];
    case "oracle":
    case "dm8":
      return [{
        key: "gather-statistics",
        label: "收集表统计信息",
        sql: `BEGIN\n  DBMS_STATS.GATHER_TABLE_STATS(ownname => ${sqlString(schema)}, tabname => ${sqlString(table)}, estimate_percent => DBMS_STATS.AUTO_SAMPLE_SIZE, cascade => TRUE);\nEND;\n/`,
      }];
    case "sqlite":
      return [
        { key: "analyze", label: "ANALYZE", sql: `ANALYZE ${target};` },
        { key: "reindex", label: "REINDEX", sql: `REINDEX ${target};` },
      ];
    case "trino":
    case "hive":
    case "elasticsearch":
    case "redis":
    case "duckdb":
    case "tdengine":
    case "qdrant":
    case "milvus":
    case "neo4j":
      return [];
  }
}

export function buildTablePreviewSql(
  engine: DatabaseEngine,
  schema: string,
  table: string,
  limit = 100,
): string {
  const safeLimit = Math.max(1, Math.min(1000, Math.floor(limit)));
  if (isCollectionEngine(engine)) return JSON.stringify({ collection: table, limit: safeLimit });
  const qualifiedTable = quoteQualifiedTable(engine, schema, table);
  if (engine === "sqlserver") return `SELECT TOP (${safeLimit}) *\nFROM ${qualifiedTable};`;
  if (engine === "oracle") return `SELECT *\nFROM ${qualifiedTable}\nWHERE ROWNUM <= ${safeLimit};`;
  return `SELECT *\nFROM ${qualifiedTable}\nLIMIT ${safeLimit};`;
}

function compareValue(value: unknown, column: ColumnInfo): string | number | boolean | null {
  if (value === null || value === undefined) return null;
  if (booleanDataType.test(column.dataType)) {
    if (typeof value === "boolean") return value;
    const normalized = String(value).trim().toLocaleLowerCase();
    if (["true", "1", "yes", "y"].includes(normalized)) return true;
    if (["false", "0", "no", "n"].includes(normalized)) return false;
  }
  if (numericDataType.test(column.dataType) && typeof value === "number") return value;
  if (value instanceof Date) return value.toISOString();
  return String(value);
}

function valuesEqual(left: unknown, right: unknown, column: ColumnInfo): boolean {
  const normalizedLeft = compareValue(left, column);
  const normalizedRight = compareValue(right, column);
  if (Object.is(normalizedLeft, normalizedRight)) return true;
  if (numericDataType.test(column.dataType)) {
    const leftText = String(normalizedLeft ?? "").trim();
    const rightText = String(normalizedRight ?? "").trim();
    if (leftText === rightText) return true;
    if (typeof left === "number" && typeof right === "string") {
      return Number.isFinite(Number(rightText)) && left === Number(rightText);
    }
    if (typeof right === "number" && typeof left === "string") {
      return Number.isFinite(Number(leftText)) && right === Number(leftText);
    }
  }
  return false;
}

export function changedEditableColumns(
  columns: ColumnInfo[],
  originalRow: Record<string, unknown>,
  editedRow: Record<string, unknown>,
): ColumnInfo[] {
  return columns.filter((column) => isEditableColumn(column)
    && Object.hasOwn(editedRow, column.name)
    && !valuesEqual(originalRow[column.name], editedRow[column.name], column));
}

export function serializeEditedValue(value: unknown, column: ColumnInfo): unknown {
  if (value === null || value === undefined) {
    if (!column.nullable) throw new Error(`${column.name} 不允许为空`);
    return null;
  }
  if (typeof value !== "string") return value;

  if (booleanDataType.test(column.dataType)) {
    const normalized = value.trim().toLocaleLowerCase();
    if (["true", "1", "yes", "y"].includes(normalized)) return true;
    if (["false", "0", "no", "n"].includes(normalized)) return false;
    throw new Error(`${column.name} 请输入 true/false 或 1/0`);
  }
  if (numericDataType.test(column.dataType)) {
    const normalized = value.trim();
    if (!/^[+-]?(?:(?:\d+(?:\.\d*)?)|(?:\.\d+))(?:e[+-]?\d+)?$/i.test(normalized)) {
      throw new Error(`${column.name} 需要有效的数值`);
    }
    return normalized;
  }
  return value;
}

export function buildTableRowChange(
  columns: ColumnInfo[],
  originalRow: Record<string, unknown>,
  editedRow: Record<string, unknown>,
): TableRowChange | undefined {
  const primaryKeys = columns.filter((column) => column.primaryKey);
  if (!primaryKeys.length) throw new Error("此表没有主键，无法安全定位要更新的行");
  for (const key of primaryKeys) {
    if (!Object.hasOwn(originalRow, key.name) || originalRow[key.name] === undefined) {
      throw new Error(`查询结果缺少主键字段 ${key.name}`);
    }
  }

  const changed = changedEditableColumns(columns, originalRow, editedRow);
  if (!changed.length) return undefined;

  return {
    primaryKeyValues: Object.fromEntries(primaryKeys.map((column) => [column.name, originalRow[column.name]])),
    values: Object.fromEntries(changed.map((column) => [column.name, serializeEditedValue(editedRow[column.name], column)])),
  };
}
