//! Pure Rust AI assistant core for DB Studio Next:
//! - OpenAI-compatible chat completions client (`reqwest` + `rustls`, zero OpenSSL)
//! - Schema RAG keyword/BM25-lite table retriever
//! - Read-only SQL validator & risk classifier

use std::time::Duration;

use serde::{Deserialize, Serialize};
use storage_core::AiModelSettings;

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Configuration error: {0}")]
    Config(String),
    #[error("API error ({status}): {body}")]
    Api { status: u16, body: String },
}

pub type Result<T> = std::result::Result<T, AiError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaDoc {
    pub table: String,
    pub schema: String,
    pub columns: Vec<String>,
}

/// Lightweight in-memory Schema RAG retriever.
pub fn retrieve_relevant_tables<'a>(
    docs: &'a [SchemaDoc],
    question: &str,
    top_k: usize,
) -> Vec<&'a SchemaDoc> {
    let q_lower = question.to_ascii_lowercase();
    let tokens: Vec<&str> = q_lower
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| t.len() >= 2)
        .collect();
    if tokens.is_empty() {
        return docs.iter().take(top_k).collect();
    }

    let mut scored: Vec<(usize, &SchemaDoc)> = docs
        .iter()
        .map(|doc| {
            let tbl = doc.table.to_ascii_lowercase();
            let cols = doc.columns.join(" ").to_ascii_lowercase();
            let mut score = 0usize;
            for tok in &tokens {
                if tbl.contains(tok) {
                    score += 5;
                }
                if cols.contains(tok) {
                    score += 2;
                }
            }
            (score, doc)
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored
        .into_iter()
        .filter(|(s, _)| *s > 0)
        .take(top_k)
        .map(|(_, d)| d)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlRisk {
    ReadOnly,
    Write,
    Destructive,
}

/// Classifies SQL risk before AI executes or recommends a statement.
pub fn classify_sql_risk(sql: &str) -> SqlRisk {
    let upper = sql.trim().to_ascii_uppercase();
    if upper.contains("DROP ")
        || upper.contains("TRUNCATE ")
        || upper.contains("ALTER ")
        || (upper.contains("DELETE ") && !upper.contains("WHERE "))
    {
        return SqlRisk::Destructive;
    }
    if upper.starts_with("INSERT")
        || upper.starts_with("UPDATE")
        || upper.starts_with("DELETE")
        || upper.starts_with("CREATE")
        || upper.starts_with("REPLACE")
    {
        return SqlRisk::Write;
    }
    SqlRisk::ReadOnly
}

pub async fn chat_completion(
    settings: &AiModelSettings,
    messages: &[ChatMessage],
) -> Result<String> {
    if settings.api_key.trim().is_empty() {
        return Err(AiError::Config("API Key is not configured.".into()));
    }
    let base = settings.base_url.trim_end_matches('/');
    let url = format!("{base}/chat/completions");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(settings.timeout_ms.max(5_000)))
        .build()?;

    let payload = serde_json::json!({
        "model": settings.model,
        "messages": messages,
        "temperature": settings.temperature,
        "max_tokens": settings.max_output_tokens,
    });

    let resp = client
        .post(&url)
        .bearer_auth(settings.api_key.trim())
        .json(&payload)
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AiError::Api {
            status: status.as_u16(),
            body,
        });
    }

    let json: serde_json::Value = resp.json().await?;
    let content = json["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sql_risk_accurately() {
        assert_eq!(classify_sql_risk("SELECT * FROM roads"), SqlRisk::ReadOnly);
        assert_eq!(classify_sql_risk("INSERT INTO a VALUES (1)"), SqlRisk::Write);
        assert_eq!(classify_sql_risk("DROP TABLE a"), SqlRisk::Destructive);
        assert_eq!(classify_sql_risk("DELETE FROM a"), SqlRisk::Destructive);
        assert_eq!(classify_sql_risk("DELETE FROM a WHERE id = 1"), SqlRisk::Write);
    }

    #[test]
    fn retrieves_relevant_schema_tables() {
        let docs = vec![
            SchemaDoc { schema: "public".into(), table: "roads".into(), columns: vec!["id".into(), "geom".into()] },
            SchemaDoc { schema: "public".into(), table: "orders".into(), columns: vec!["id".into(), "total".into()] },
        ];
        let hits = retrieve_relevant_tables(&docs, "query roads geometry", 2);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].table, "roads");
    }
}
