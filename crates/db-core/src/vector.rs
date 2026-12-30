//! Parameterized PostgreSQL pgvector retrieval. No vector values enter SQL text.
use crate::{
    query_builder::quote_ident, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result,
};
use std::time::Instant;
use storage_core::{ConnectionProfile, DatabaseEngine};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Distance {
    Cosine,
    L2,
    InnerProduct,
}
impl Distance {
    pub fn operator(self) -> &'static str {
        match self {
            Self::Cosine => "<=>",
            Self::L2 => "<->",
            Self::InnerProduct => "<#>",
        }
    }
}

/// Return None for a non-vector, Some(None) for an unconstrained vector.
pub fn dimension(data_type: &str) -> Option<Option<usize>> {
    let lower = data_type.trim().rsplit('.').next()?.to_ascii_lowercase();
    if lower == "vector" {
        return Some(None);
    }
    let n = lower
        .strip_prefix("vector(")?
        .strip_suffix(')')?
        .parse::<usize>()
        .ok()?;
    (1..=16_000).contains(&n).then_some(Some(n))
}

pub fn summary(text: &str) -> Option<String> {
    let elements = text.trim().strip_prefix('[')?.strip_suffix(']')?;
    let n = elements.as_bytes().iter().filter(|&&b| b == b',').count() + 1;
    let first = elements
        .split(',')
        .take(3)
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(", ");
    let suffix = if n > 3 { ", …" } else { "" };
    Some(format!("[{first}{suffix}] ({n}d)"))
}

pub fn validate(values: &[f32], expected: Option<usize>, metric: Distance, k: usize) -> Result<()> {
    if !(1..=1000).contains(&k)
        || !(1..=16000).contains(&values.len())
        || values.iter().any(|n| !n.is_finite())
    {
        return Err(DbError::Query(
            "Top-K 应为 1–1000，向量应包含 1–16000 个有限数".into(),
        ));
    }
    if let Some(dim) = expected {
        if dim != values.len() {
            return Err(DbError::Query(format!(
                "向量维度不匹配，列为 {dim} 维，模型返回 {} 维",
                values.len()
            )));
        }
    }
    if metric == Distance::Cosine && values.iter().all(|&n| n == 0.0) {
        return Err(DbError::Query("零向量不能计算余弦距离".into()));
    }
    Ok(())
}

pub async fn search(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    column: &ColumnInfo,
    values: &[f32],
    metric: Distance,
    k: usize,
) -> Result<QueryResult> {
    if profile.engine != DatabaseEngine::Postgres {
        return Err(DbError::Unsupported("pgvector requires PostgreSQL".into()));
    }
    let expected =
        dimension(&column.data_type).ok_or_else(|| DbError::Query("目标列不是 vector".into()))?;
    validate(values, expected, metric, k)?;
    let start = Instant::now();
    let tunnel = crate::ssh_tunnel::open_if_configured(profile).await?;
    let client = crate::postgres::connect_pg(&tunnel.effective_profile).await?;
    let q = |s: &str| quote_ident(DatabaseEngine::Postgres, s);
    let target = format!("{}.{}", q(schema), q(table));
    // Describe without reading any data. Cast to text to match the existing
    // PostgreSQL grid for extension types and avoid a binary pgvector dependency.
    let describe = client
        .prepare(&format!("SELECT * FROM {target} LIMIT 0"))
        .await?;
    let typ = describe
        .columns()
        .iter()
        .find(|c| c.name() == column.name && c.type_().name() == "vector")
        .ok_or_else(|| DbError::Query("目标向量列已变更，请刷新".into()))?
        .type_();
    let vector_type = format!("{}.{}", q(typ.schema()), q(typ.name()));
    let fields = describe
        .columns()
        .iter()
        .map(|c| format!("t.{}::text", q(c.name())))
        .collect::<Vec<_>>()
        .join(", ");
    let vector_columns = describe
        .columns()
        .iter()
        .filter(|c| c.type_().name() == "vector")
        .map(|c| c.name().to_string())
        .collect();
    let mut names = vec!["__vector_distance".to_string()];
    names.extend(describe.columns().iter().map(|c| c.name().to_string()));
    let columns = crate::unique_columns(names);
    let field = q(&column.name);
    let op = metric.operator();
    let ns = q(typ.schema());
    let sql=format!("SELECT t.{field} OPERATOR({ns}.{op}) $1::text::{vector_type} AS __vector_distance, {fields} FROM {target} AS t WHERE t.{field} IS NOT NULL ORDER BY 1 LIMIT $2");
    let vector = serde_json::to_string(values).map_err(|e| DbError::Query(e.to_string()))?;
    let records = client.query(&sql, &[&vector, &(k as i64)]).await?;
    let row_count = records.len();
    let mut rows = Vec::new();
    let mut total_bytes = 0;
    for record in records {
        let mut row = serde_json::Map::new();
        row.insert(
            columns[0].clone(),
            serde_json::Value::from(record.try_get::<_, Option<f64>>(0)?),
        );
        for (i, c) in columns.iter().enumerate().skip(1) {
            let value = record.try_get::<_, Option<&str>>(i)?;
            total_bytes += value.map_or(4, str::len) + c.len() + 3;
            row.insert(c.clone(), serde_json::Value::from(value));
        }
        if total_bytes > crate::PREVIEW_MAX_BYTES {
            break;
        }
        rows.push(row);
    }
    let omitted_rows = row_count - rows.len();
    Ok(QueryResult {
        columns,
        vector_columns,
        rows,
        row_count,
        duration_ms: start.elapsed().as_millis() as u64,
        command: "SELECT".into(),
        preview: (omitted_rows > 0).then_some(QueryPreviewMeta {
            has_more: true,
            omitted_rows,
            omitted_cells: 0,
            total_bytes,
        }),
        graph: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn types_summary_and_metrics() {
        assert_eq!(dimension("public.vector(1536)"), Some(Some(1536)));
        assert_eq!(dimension("VECTOR"), Some(None));
        assert_eq!(dimension("vector[]"), None);
        assert_eq!(summary("[1,2,3,4]").unwrap(), "[1, 2, 3, …] (4d)");
        assert_eq!(
            [Distance::Cosine, Distance::L2, Distance::InnerProduct].map(Distance::operator),
            ["<=>", "<->", "<#>"]
        );
    }
    #[test]
    fn invalid_queries_are_rejected() {
        assert!(validate(&[0.], None, Distance::Cosine, 1).is_err());
        assert!(validate(&[0.], Some(1), Distance::L2, 1).is_ok());
        assert!(validate(&[f32::NAN], None, Distance::L2, 1).is_err());
        assert!(validate(&[1.], Some(2), Distance::L2, 1).is_err());
        assert!(validate(&[1.], None, Distance::L2, 1001).is_err());
    }
}
