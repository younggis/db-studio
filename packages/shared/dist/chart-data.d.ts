export type ChartType = "bar" | "line" | "area" | "pie" | "scatter";
export type Aggregation = "none" | "sum" | "count" | "avg";
export interface ChartSeries {
    name: string;
    values: number[];
    color: string;
}
export interface ChartData {
    labels: string[];
    series: ChartSeries[];
}
export declare function numeric(value: unknown): number | null;
export declare function createChartAccumulator(xField: string, yFields: readonly string[], aggregation: Aggregation): {
    reset(): void;
    add(row: Record<string, unknown>): void;
    finish(): ChartData;
};
export declare function prepareChartData(rows: readonly Record<string, unknown>[], xField: string, yFields: string[], aggregation?: Aggregation): ChartData;
//# sourceMappingURL=chart-data.d.ts.map