use super::{DbError, QueryPreviewMeta, QueryResult, Result, PREVIEW_MAX_BYTES};
use std::io::{self, Write};

#[derive(Clone, Copy)]
pub struct PreviewBudget {
    pub rows: usize,
    pub bytes: usize,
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
    };
    pub const fn native(rows: usize) -> Self {
        Self {
            rows,
            bytes: PREVIEW_MAX_BYTES,
        }
    }

    // Driver estimates need not match escaped JSON. Enforce a prefix of the original
    // result at the transport boundary without allocating an extra JSON string.
    pub(super) fn cap_serialized_rows(self, result: &mut QueryResult) -> Result<()> {
        let mut bytes = 2usize;
        let mut kept = 0;
        for row in result.rows.iter().take(self.rows) {
            let mut count = Count::default();
            serde_json::to_writer(&mut count, row).map_err(|e| DbError::Query(e.to_string()))?;
            let next = bytes
                .saturating_add(count.0)
                .saturating_add(usize::from(kept > 0));
            if next > self.bytes {
                break;
            }
            bytes = next;
            kept += 1;
        }
        let omitted = result.rows.len() - kept;
        if omitted > 0 {
            result.rows.truncate(kept);
            let previous = result.preview.as_ref().map_or(0, |p| p.omitted_rows);
            result.preview = Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows: previous + omitted,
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
}
