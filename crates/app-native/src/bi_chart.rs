//! BI chart data preparation shared by the BI drawer and persistence tests.

use db_core::QueryResult;
use serde_json::Value;

fn value_to_f64(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

fn value_to_label(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "null".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartPoint {
    pub label: String,
    pub x: f64,
    pub y: f64,
}

/// Computes chart points from a query result, applying X grouping and aggregation.
/// Aggregation values: `none` / `原始值`, `sum` / `求和 (SUM)`, `avg` / `平均 (AVG)`, `count` / `计数 (COUNT)`.
pub fn compute_points(
    qr: &QueryResult,
    x_col: &str,
    y_col: &str,
    aggregation: &str,
) -> Vec<ChartPoint> {
    if qr.columns.is_empty() || qr.rows.is_empty() {
        return Vec::new();
    }
    let x_name = if !x_col.is_empty() && qr.columns.iter().any(|c| c == x_col) {
        x_col
    } else {
        qr.columns[0].as_str()
    };
    let y_name = if !y_col.is_empty() && qr.columns.iter().any(|c| c == y_col) {
        y_col
    } else {
        qr.columns
            .iter()
            .find(|c| {
                qr.rows
                    .iter()
                    .take(20)
                    .any(|r| value_to_f64(r.get(c.as_str())).is_some())
            })
            .map(|s| s.as_str())
            .unwrap_or_else(|| qr.columns.get(1).unwrap_or(&qr.columns[0]).as_str())
    };

    let agg_norm = aggregation.to_ascii_lowercase();
    if agg_norm.is_empty() || agg_norm.contains("原始") || agg_norm == "none" || agg_norm == "raw" {
        let mut out = Vec::new();
        for (idx, row) in qr.rows.iter().take(500).enumerate() {
            let Some(y) = value_to_f64(row.get(y_name)) else { continue };
            let label = value_to_label(row.get(x_name));
            let x = value_to_f64(row.get(x_name))
                .map(|v| v)
                .unwrap_or((idx + 1) as f64);
            out.push(ChartPoint { label, x, y });
        }
        return out;
    }

    let mut order: Vec<String> = Vec::new();
    let mut acc: std::collections::BTreeMap<String, (f64, f64)> = std::collections::BTreeMap::new();
    for row in qr.rows.iter() {
        if agg_norm.contains("count") || agg_norm.contains("计数") {
            let label = value_to_label(row.get(x_name));
            if !acc.contains_key(&label) {
                order.push(label.clone());
            }
            let e = acc.entry(label).or_insert((0.0, 0.0));
            e.0 += 1.0;
            e.1 = 0.0;
        } else {
            let Some(y) = value_to_f64(row.get(y_name)) else { continue };
            let label = value_to_label(row.get(x_name));
            if !acc.contains_key(&label) {
                order.push(label.clone());
            }
            let e = acc.entry(label).or_insert((0.0, 0.0));
            e.0 += y;
            e.1 += 1.0;
        }
    }
    let avg = agg_norm.contains("avg") || agg_norm.contains("平均");
    order
        .into_iter()
        .enumerate()
        .map(|(i, label)| {
            let (sum, count) = acc.get(&label).copied().unwrap_or((0.0, 0.0));
            let y = if agg_norm.contains("count") || agg_norm.contains("计数") {
                sum
            } else if avg && count > 0.0 {
                sum / count
            } else {
                sum
            };
            ChartPoint { label, x: (i + 1) as f64, y }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> QueryResult {
        let mut rows = Vec::new();
        for (cat, val) in [("A", 10.0), ("A", 20.0), ("B", 5.0)] {
            let mut m = serde_json::Map::new();
            m.insert("cat".into(), json!(cat));
            m.insert("val".into(), json!(val));
            rows.push(m);
        }
        QueryResult {
            vector_columns: Vec::new(),
            columns: vec!["cat".into(), "val".into()],
            row_count: rows.len(),
            rows,
            duration_ms: 1,
            command: "SELECT".into(),
            preview: None,
            graph: None,
        }
    }

    #[test]
    fn computes_raw_sum_avg_count() {
        let qr = sample();
        assert_eq!(compute_points(&qr, "cat", "val", "原始值").len(), 3);
        let sum = compute_points(&qr, "cat", "val", "求和 (SUM)");
        assert_eq!(sum.len(), 2);
        assert_eq!(sum[0].label, "A");
        assert_eq!(sum[0].y, 30.0);
        let avg = compute_points(&qr, "cat", "val", "平均 (AVG)");
        assert_eq!(avg[0].y, 15.0);
        let cnt = compute_points(&qr, "cat", "val", "计数 (COUNT)");
        assert_eq!(cnt[0].y, 2.0);
    }

    #[test]
    fn default_columns_are_detected() {
        let qr = sample();
        let pts = compute_points(&qr, "", "", "原始值");
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[2].label, "B");
    }
}
