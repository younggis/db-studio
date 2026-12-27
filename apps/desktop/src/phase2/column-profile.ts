// B2: Column Profiling & Quick Charts
// Computes missing rate, distinct count, top frequent values, numeric quantiles,
// histogram bins, and time distribution buckets while explicitly tracking statistical scope.

export type ProfileScope = "current-result" | "sampled-preview" | "full-table";

export interface ValueFrequency {
  value: string;
  count: number;
  ratio: number;
}

export interface NumericQuantiles {
  min: number;
  p25: number;
  p50: number;
  p75: number;
  max: number;
  mean: number;
}

export interface HistogramBin {
  label: string;
  min: number;
  max: number;
  count: number;
}

export interface ColumnProfile {
  column: string;
  scope: ProfileScope;
  totalRows: number;
  nonNullCount: number;
  nullCount: number;
  missingRate: number; // 0..1
  distinctCount: number;
  topValues: ValueFrequency[];
  quantiles?: NumericQuantiles;
  histogram?: HistogramBin[];
  timeDistribution?: Array<{ bucket: string; count: number }>;
}

function percentile(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0;
  const idx = (sorted.length - 1) * p;
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return sorted[lo]!;
  return sorted[lo]! + (sorted[hi]! - sorted[lo]!) * (idx - lo);
}

export function profileColumn(
  rows: Record<string, unknown>[],
  column: string,
  options?: { scope?: ProfileScope; topK?: number; histogramBins?: number },
): ColumnProfile {
  const scope: ProfileScope = options?.scope ?? "current-result";
  const topK = options?.topK ?? 8;
  const binCount = Math.max(2, options?.histogramBins ?? 10);

  const totalRows = rows.length;
  let nullCount = 0;
  const freqMap = new Map<string, number>();
  const numericValues: number[] = [];
  const timeBuckets = new Map<string, number>();

  for (const row of rows) {
    const val = row[column];
    if (val === null || val === undefined) {
      nullCount += 1;
      continue;
    }
    const strKey = typeof val === "object" ? JSON.stringify(val) : String(val);
    freqMap.set(strKey, (freqMap.get(strKey) ?? 0) + 1);

    if (typeof val === "number" && Number.isFinite(val)) {
      numericValues.push(val);
    } else if (typeof val === "string" && val.trim() !== "") {
      const asNum = Number(val);
      if (Number.isFinite(asNum) && !Number.isNaN(asNum) && /^-?\d+(\.\d+)?$/.test(val.trim())) {
        numericValues.push(asNum);
      } else if (/^\d{4}-\d{2}-\d{2}/.test(val)) {
        const day = val.slice(0, 10);
        timeBuckets.set(day, (timeBuckets.get(day) ?? 0) + 1);
      }
    }
  }

  const nonNullCount = totalRows - nullCount;
  const missingRate = totalRows > 0 ? nullCount / totalRows : 0;

  const topValues: ValueFrequency[] = Array.from(freqMap.entries())
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .slice(0, topK)
    .map(([value, count]) => ({
      value,
      count,
      ratio: nonNullCount > 0 ? count / nonNullCount : 0,
    }));

  let quantiles: NumericQuantiles | undefined;
  let histogram: HistogramBin[] | undefined;

  if (numericValues.length > 0 && numericValues.length >= nonNullCount * 0.8) {
    const sorted = [...numericValues].sort((a, b) => a - b);
    const sum = sorted.reduce((acc, v) => acc + v, 0);
    const min = sorted[0]!;
    const max = sorted[sorted.length - 1]!;
    quantiles = {
      min,
      p25: percentile(sorted, 0.25),
      p50: percentile(sorted, 0.5),
      p75: percentile(sorted, 0.75),
      max,
      mean: sum / sorted.length,
    };

    if (max > min) {
      const step = (max - min) / binCount;
      const bins: HistogramBin[] = Array.from({ length: binCount }, (_, i) => {
        const bMin = min + i * step;
        const bMax = i === binCount - 1 ? max : min + (i + 1) * step;
        return {
          label: `${bMin.toFixed(1)}–${bMax.toFixed(1)}`,
          min: bMin,
          max: bMax,
          count: 0,
        };
      });
      for (const v of sorted) {
        const idx = Math.min(binCount - 1, Math.floor((v - min) / step));
        bins[idx]!.count += 1;
      }
      histogram = bins;
    } else {
      histogram = [{ label: String(min), min, max, count: sorted.length }];
    }
  }

  const timeDistribution =
    timeBuckets.size > 0
      ? Array.from(timeBuckets.entries())
          .sort((a, b) => a[0].localeCompare(b[0]))
          .map(([bucket, count]) => ({ bucket, count }))
      : undefined;

  return {
    column,
    scope,
    totalRows,
    nonNullCount,
    nullCount,
    missingRate,
    distinctCount: freqMap.size,
    topValues,
    quantiles,
    histogram,
    timeDistribution,
  };
}

export const PROFILE_SCOPE_LABELS: Record<ProfileScope, string> = {
  "current-result": "当前查询结果统计",
  "sampled-preview": "截断/抽样预览统计",
  "full-table": "全表显式统计",
};
