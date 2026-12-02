import { quoteIdentifier, quoteQualifiedTable } from "./table-data-edit.js";

export type PostgisProcessingOperation =
  | "buffer" | "clip" | "dissolve" | "merge" | "polygonize"
  | "simplify" | "centroid" | "transform" | "validate" | "make-valid";

export type PostgisProcessingColumn = { name: string; dataType: string };
export type PostgisProcessingLayer = {
  schema: string;
  table: string;
  geometryColumn: string;
  geography?: boolean;
  columns?: PostgisProcessingColumn[];
};

export interface PostgisProcessingInput extends PostgisProcessingLayer {
  outputColumn: string;
  operation: PostgisProcessingOperation;
  value?: number;
  groupBy?: string;
  overlay?: PostgisProcessingLayer;
  secondary?: PostgisProcessingLayer;
}

function qualified(layer: PostgisProcessingLayer): string {
  return quoteQualifiedTable("postgres", layer.schema, layer.table);
}

function geometry(alias: string, layer: PostgisProcessingLayer): string {
  const source = `${alias}.${quoteIdentifier("postgres", layer.geometryColumn)}`;
  return layer.geography ? `(${source})::geometry` : source;
}

function requireOutputColumn(input: PostgisProcessingInput): string {
  if (!input.outputColumn.trim()) throw new Error("请输入输出几何列名称。");
  return quoteIdentifier("postgres", input.outputColumn);
}

function requireValue(input: PostgisProcessingInput): number {
  if (!Number.isFinite(input.value)) throw new Error("请输入有效的数值参数。");
  return input.value as number;
}

function commonMergeColumns(left: PostgisProcessingColumn[], right: PostgisProcessingColumn[], leftGeometry: string, rightGeometry: string): string[] {
  const rightByName = new Map(right.map((column) => [column.name, column]));
  return left.filter((column) => {
    const matching = rightByName.get(column.name);
    return column.name !== leftGeometry && column.name !== rightGeometry
      && !/^(geometry|geography)$/i.test(column.dataType.trim())
      && matching !== undefined
      && matching.name !== rightGeometry
      && !/^(geometry|geography)$/i.test(matching.dataType.trim())
      && matching.dataType.trim().toLowerCase() === column.dataType.trim().toLowerCase();
  }).map((column) => column.name);
}

/** Builds a PostGIS analysis query for review in the SQL editor. */
export function buildPostgisProcessingSql(input: PostgisProcessingInput): string {
  if (!input.geometryColumn.trim()) throw new Error("请选择空间字段。");
  const source = qualified(input);
  const sourceGeometry = geometry("src", input);
  const output = input.operation === "validate" ? "" : requireOutputColumn(input);

  switch (input.operation) {
    case "buffer": {
      const distance = requireValue(input);
      const bufferInput = `src.${quoteIdentifier("postgres", input.geometryColumn)}`;
      return `SELECT src.*, ST_Buffer(${bufferInput}, ${distance}) AS ${output}\nFROM ${source} AS src;`;
    }
    case "simplify": {
      const tolerance = requireValue(input);
      if (tolerance < 0) throw new Error("简化容差必须大于或等于 0。");
      return `SELECT src.*, ST_SimplifyPreserveTopology(${sourceGeometry}, ${tolerance}) AS ${output}\nFROM ${source} AS src;`;
    }
    case "centroid":
      return `SELECT src.*, ST_Centroid(${sourceGeometry}) AS ${output}\nFROM ${source} AS src;`;
    case "transform": {
      const srid = requireValue(input);
      if (!Number.isSafeInteger(srid) || srid < 1) throw new Error("目标 SRID 必须是正整数。");
      return `SELECT src.*, ST_Transform(${sourceGeometry}, ${srid}) AS ${output}\nFROM ${source} AS src;`;
    }
    case "clip": {
      const overlay = input.overlay;
      if (!overlay?.geometryColumn.trim()) throw new Error("请选择叠加图层及其空间字段。");
      const overlayGeometry = geometry("mask", overlay);
      const intersection = `ST_Intersection(${sourceGeometry}, ${overlayGeometry})`;
      return [
        `SELECT src.*, ${intersection} AS ${output}`,
        `FROM ${source} AS src`,
        `JOIN ${qualified(overlay)} AS mask ON ST_Intersects(${sourceGeometry}, ${overlayGeometry})`,
        `WHERE NOT ST_IsEmpty(${intersection});`,
      ].join("\n");
    }
    case "dissolve": {
      const groupBy = input.groupBy?.trim();
      const groupExpression = groupBy ? `src.${quoteIdentifier("postgres", groupBy)}` : "";
      const selectGroup = groupExpression ? `${groupExpression}, ` : "";
      const groupClause = groupExpression ? `\nGROUP BY ${groupExpression}` : "";
      return `SELECT ${selectGroup}ST_UnaryUnion(ST_Collect(${sourceGeometry})) AS ${output}\nFROM ${source} AS src${groupClause};`;
    }
    case "merge": {
      const secondary = input.secondary;
      if (!secondary?.geometryColumn.trim()) throw new Error("请选择第二个图层及其空间字段。");
      const columns = commonMergeColumns(input.columns ?? [], secondary.columns ?? [], input.geometryColumn, secondary.geometryColumn);
      const leftFields = columns.map((name) => `src.${quoteIdentifier("postgres", name)}`);
      const rightFields = columns.map((name) => `other.${quoteIdentifier("postgres", name)}`);
      const leftSelect = [...leftFields, `${sourceGeometry} AS ${output}`].join(", ");
      const rightSelect = [...rightFields, `${geometry("other", secondary)} AS ${output}`].join(", ");
      return [
        `SELECT ${leftSelect} FROM ${source} AS src`,
        "UNION ALL",
        `SELECT ${rightSelect} FROM ${qualified(secondary)} AS other;`,
      ].join("\n");
    }
    case "polygonize":
      return `SELECT ST_Polygonize(${sourceGeometry}) AS ${output}\nFROM ${source} AS src;`;
    case "validate":
      return [
        `SELECT src.*, ST_IsValid(${sourceGeometry}) AS is_valid, ST_IsValidReason(${sourceGeometry}) AS validity_reason`,
        `FROM ${source} AS src`,
        `WHERE src.${quoteIdentifier("postgres", input.geometryColumn)} IS NULL OR NOT ST_IsValid(${sourceGeometry});`,
      ].join("\n");
    case "make-valid":
      return `SELECT src.*, ST_MakeValid(${sourceGeometry}) AS ${output}\nFROM ${source} AS src;`;
  }
}
