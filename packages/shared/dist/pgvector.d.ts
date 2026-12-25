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
export declare function pgvectorDimensions(dataType: string): number | undefined;
export declare function buildPgvectorQuery(input: PgvectorSearchInput): {
    sql: string;
    parameters: (string | number)[];
};
//# sourceMappingURL=pgvector.d.ts.map