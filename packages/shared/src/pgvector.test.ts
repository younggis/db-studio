import { expect, it } from "vitest";
import { buildPgvectorQuery, pgvectorDimensions, type PgvectorSearchInput } from "./pgvector.js";

const input: PgvectorSearchInput = {
  schema: "public", table: 'a"b', column: "embedding", metric: "cosine",
  topK: 25, dimensions: 2, vector: [0.1, -0.5],
};

it("quotes identifiers and binds the embedding and row limit", () => {
  const query = buildPgvectorQuery(input);
  expect(query.sql).toContain('"public"."a""b"');
  expect(query.sql).toContain('ORDER BY t."embedding" <=> $1::vector LIMIT $2');
  expect(query.parameters).toEqual(["[0.1,-0.5]", 25]);
  expect(buildPgvectorQuery({ ...input, metric: "l2" }).sql).toContain(" <-> ");
  expect(buildPgvectorQuery({ ...input, metric: "inner-product" }).sql).toContain(" <#> ");
});

it("checks dimensions, finite floats, cosine zero vectors and the row limit", () => {
  expect(pgvectorDimensions("vector(1536)")).toBe(1536);
  expect(pgvectorDimensions("integer[]")).toBeUndefined();
  for (const vector of [[1], [0, 0], [NaN, 1], [1e100, 1]]) {
    expect(() => buildPgvectorQuery({ ...input, vector })).toThrow();
  }
  expect(() => buildPgvectorQuery({ ...input, topK: 1001 })).toThrow();
});
