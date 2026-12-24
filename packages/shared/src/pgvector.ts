export type VectorMetric = "cosine" | "l2" | "inner-product";

export interface PgvectorSearchInput {
  schema: string;
  table: string;
  column: string;
  metric: VectorMetric;
  topK: number;
  dimensions?: number;
  vector: readonly number[];
}

export function pgvectorDimensions(dataType: string): number | undefined {
  const match = /^vector\(([1-9]\d*)\)$/i.exec(dataType.trim());
  if (!match) return undefined;
  const dimensions = Number(match[1]);
  return Number.isSafeInteger(dimensions) ? dimensions : undefined;
}

export function buildPgvectorQuery(input: PgvectorSearchInput) {
  const operators: Record<VectorMetric, string> = {
    cosine: "<=>", l2: "<->", "inner-product": "<#>",
  };
  if (!Object.hasOwn(operators, input.metric)) throw new Error("Invalid vector metric");
  if (!Number.isInteger(input.topK) || input.topK < 1 || input.topK > 1000) {
    throw new Error("Top-K must be between 1 and 1000");
  }
  if (!input.vector.length || input.vector.length > 16000 ||
      Array.from(input.vector).some(value => !Number.isFinite(value) || !Number.isFinite(Math.fround(value)))) {
    throw new Error("The embedding must contain finite float32 values");
  }
  if (input.dimensions !== undefined && input.vector.length !== input.dimensions) {
    throw new Error("Embedding dimension does not match the vector column");
  }
  if (input.metric === "cosine" && input.vector.every(value => Math.fround(value) === 0)) {
    throw new Error("Cosine distance requires a nonzero embedding");
  }
  const quote = (value: string) => {
    if (!value.trim() || value.includes("\0")) throw new Error("Invalid PostgreSQL identifier");
    return '"' + value.replaceAll('"', '""') + '"';
  };
  const column = "t." + quote(input.column);
  const distance = column + " " + operators[input.metric] + " $1::vector";
  return {
    sql: "SELECT t.*, " + distance + ' AS "__vector_distance" FROM ' +
      quote(input.schema) + "." + quote(input.table) + " AS t WHERE " + column +
      " IS NOT NULL ORDER BY " + distance + " LIMIT $2",
    parameters: ["[" + input.vector.join(",") + "]", input.topK],
  };
}
