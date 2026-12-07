// Pure chart data preparation for the BI panel. No React or DOM dependency.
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

const COLORS = ["#0f766e", "#2563eb", "#d97706", "#7c3aed", "#be123c", "#0891b2", "#65a30d", "#c026d3"];

export function numeric(value: unknown): number | null {
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

interface Group {
  rowCount: number;
  fields: { first: number; sum: number; count: number }[];
}

export function createChartAccumulator(xField: string, yFields: readonly string[], aggregation: Aggregation) {
  const groups = new Map<string, Group>();
  return {
    reset() { groups.clear(); },
    add(row: Record<string, unknown>) {
      const label = String(row[xField] ?? "(空)");
      let group = groups.get(label);
      if (!group) {
        if (groups.size >= 200) return;
        if (label.length > 4_096) throw new Error("图表分类值过长，请选择较短的分类字段。");
        group = { rowCount: 0, fields: yFields.map(() => ({ first: 0, sum: 0, count: 0 })) };
        groups.set(label, group);
      }
      group.rowCount++;
      if (aggregation === "count") return;
      for (const [index, field] of yFields.entries()) {
        const stats = group.fields[index]!;
        if (aggregation === "none" && stats.count) continue;
        const value = numeric(row[field]);
        if (value === null) continue;
        if (!stats.count) stats.first = value;
        stats.sum += value;
        stats.count++;
      }
    },
    finish(): ChartData {
      return {
        labels: [...groups.keys()],
        series: yFields.map((field, index) => ({
          name: field,
          color: COLORS[index % COLORS.length]!,
          values: [...groups.values()].map((group) => {
            const { first, sum, count } = group.fields[index]!;
            switch (aggregation) {
              case "count": return group.rowCount;
              case "sum": return sum;
              case "avg": return count ? sum / count : 0;
              default: return first;
            }
          }),
        })),
      };
    },
  };
}

export function prepareChartData(
  rows: readonly Record<string, unknown>[], xField: string, yFields: string[], aggregation: Aggregation = "none",
): ChartData {
  const chart = createChartAccumulator(xField, yFields, aggregation);
  for (const row of rows) chart.add(row);
  return chart.finish();
}
