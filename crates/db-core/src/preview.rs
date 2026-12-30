use super::{DbError, QueryPreviewMeta, QueryResult, Result, PREVIEW_MAX_BYTES};
use std::io::{self, Write};

#[derive(Clone, Copy)]
pub struct PreviewBudget {
    pub rows: usize,
    pub bytes: usize,
    /// Upper bound allowed when keeping row 0 intact (e.g. a single 9–30 MiB
    /// `ST_AsMVT` vector tile or large geometry row) so single-row queries
    /// never silently collapse to `0 rows / No data`.
    pub single_row_max_bytes: usize,
}

#[derive(Default)]
struct Count(usize);
impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PreviewBudget {
    pub const WEB: Self = Self {
        rows: 1_000,
        bytes: 16 * 1024 * 1024,
        single_row_max_bytes: 64 * 1024 * 1024,
    };
    pub const fn native(rows: usize) -> Self {
        Self {
            rows,
            bytes: PREVIEW_MAX_BYTES,
            single_row_max_bytes: PREVIEW_MAX_BYTES,
        }
    }

    // Driver estimates need not match escaped JSON. Enforce a prefix of the original
    // result at the transport boundary without allocating an extra JSON string.
    pub(super) fn cap_serialized_rows(self, result: &mut QueryResult) -> Result<()> {
        let mut bytes = 2usize;
        let mut kept = 0;
        let mut omitted_cells = 0usize;
        for row in result.rows.iter().take(self.rows) {
            let mut count = Count::default();
            serde_json::to_writer(&mut count, row).map_err(|e| DbError::Query(e.to_string()))?;
            let next = bytes
                .saturating_add(count.0)
                .saturating_add(usize::from(kept > 0));
            let limit = if kept == 0 {
                self.bytes.max(self.single_row_max_bytes)
            } else {
                self.bytes
            };
            if next > limit {
                break;
            }
            bytes = next;
            kept += 1;
        }
        // If even row 0 exceeds single_row_max_bytes (e.g. >64 MiB serialized),
        // keep row 0 with oversized cell(s) replaced by a clear placeholder
        // rather than returning 0 rows ("No data") in production budgets.
        if kept == 0 && !result.rows.is_empty() && self.single_row_max_bytes >= 1024 * 1024 {
            if let Some(first) = result.rows.first_mut() {
                for val in first.values_mut() {
                    if let serde_json::Value::String(s) = val {
                        if s.len() > 256 * 1024 {
                            let mb = (s.len() as f64) / (1024.0 * 1024.0);
                            *val = serde_json::Value::String(format!(
                                "<大字段 {:.1} MB，超出预览上限，请使用查询导出>",
                                mb
                            ));
                            omitted_cells += 1;
                        }
                    }
                }
                let mut count = Count::default();
                let _ = serde_json::to_writer(&mut count, first);
                bytes = 2usize.saturating_add(count.0);
                kept = 1;
            }
        }
        let omitted = result.rows.len() - kept;
        if omitted > 0 || omitted_cells > 0 {
            result.rows.truncate(kept);
            let previous = result.preview.as_ref().map_or(0, |p| p.omitted_rows);
            let prev_cells = result.preview.as_ref().map_or(0, |p| p.omitted_cells);
            result.preview = Some(QueryPreviewMeta {
                has_more: omitted > 0 || result.preview.as_ref().is_some_and(|p| p.has_more),
                omitted_rows: previous + omitted,
                omitted_cells: prev_cells + omitted_cells,
                total_bytes: bytes,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute_preview;
    #[tokio::test]
    async fn oversized_row_preserves_prefix_and_exact_omissions() {
        let profile = storage_core::ConnectionProfile::new_sqlite("small", ":memory:");
        let budget = PreviewBudget {
            rows: 10,
            bytes: 64,
            single_row_max_bytes: 64,
        };
        for large in [
            "printf('%1000s',1)",
            "replace(printf('%30s',1),' ',char(10))",
        ] {
            let sql = format!("SELECT 'x' AS v UNION ALL SELECT {large} UNION ALL SELECT 'last'");
            let r = execute_preview(&profile, &sql, budget).await.unwrap();
            assert_eq!(r.rows.len(), 1);
            assert_eq!(r.row_count, 3);
            assert_eq!(r.preview.unwrap().omitted_rows, 2);
        }
        let r = execute_preview(&profile, "SELECT printf('%1000s',1) AS v", budget)
            .await
            .unwrap();
        assert!(r.rows.is_empty());
        assert_eq!(r.preview.unwrap().omitted_rows, 1);
    }

    #[tokio::test]
    async fn web_budget_keeps_single_large_mvt_row_intact() {
        let profile = storage_core::ConnectionProfile::new_sqlite("mvt", ":memory:");
        // Simulate a single ~20 MiB hex-encoded MVT row (9.5 MiB raw bytea)
        let mut r = execute_preview(&profile, "SELECT 'x' AS st_asmvt", PreviewBudget::WEB)
            .await
            .unwrap();
        r.rows[0].insert(
            "st_asmvt".into(),
            serde_json::Value::String("a".repeat(20 * 1024 * 1024)),
        );
        PreviewBudget::WEB.cap_serialized_rows(&mut r).unwrap();
        assert_eq!(r.rows.len(), 1, "single large MVT row must not be dropped to No data");
        assert!(r.preview.is_none());
    }
}
