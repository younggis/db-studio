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
    #[error("Model does not support native tool calling: {0}")]
    UnsupportedTools(String),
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

fn default_function_type() -> String {
    "function".to_string()
}

/// OpenAI-compatible function tool schema definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolFunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCallFunction {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type", default = "default_function_type")]
    pub call_type: String,
    pub function: ToolCallFunction,
}

/// Multi-turn ReAct conversation message supporting system/user/assistant/tool roles
/// plus optional `reasoning_content` (DeepSeek R1/V3/V4, Qwen3) and `tool_calls`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl AgentChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn assistant(
        content: Option<String>,
        reasoning_content: Option<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Self {
            role: "assistant".into(),
            content,
            reasoning_content,
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            tool_call_id: None,
        }
    }

    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentTurnResponse {
    pub content: String,
    pub reasoning_content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
}

fn looks_like_unsupported_tools(status: u16, body: &str) -> bool {
    if status != 400 && status != 422 && status != 501 {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    (lower.contains("tool") || lower.contains("function"))
        && (lower.contains("not support")
            || lower.contains("unsupported")
            || lower.contains("does not support")
            || lower.contains("not allowed")
            || lower.contains("unrecognized request argument"))
}

/// Calls an OpenAI-compatible `/chat/completions` endpoint with native `tools` support
/// and parses `tool_calls` plus optional `reasoning_content` (DeepSeek / Qwen3).
pub async fn chat_completion_with_tools(
    settings: &AiModelSettings,
    messages: &[AgentChatMessage],
    tools: &[ToolFunctionDef],
) -> Result<AgentTurnResponse> {
    if settings.api_key.trim().is_empty() {
        return Err(AiError::Config("API Key is not configured.".into()));
    }
    let base = settings.base_url.trim_end_matches('/');
    let url = format!("{base}/chat/completions");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(settings.timeout_ms.max(15_000)))
        .build()?;

    let mut payload = serde_json::json!({
        "model": settings.model,
        "messages": messages,
        "temperature": settings.temperature,
        "max_tokens": settings.max_output_tokens.max(1024),
    });
    if !tools.is_empty() {
        let wrapped: Vec<serde_json::Value> = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        payload["tools"] = serde_json::Value::Array(wrapped);
        payload["tool_choice"] = serde_json::json!("auto");
    }

    let resp = client
        .post(&url)
        .bearer_auth(settings.api_key.trim())
        .json(&payload)
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        if !tools.is_empty() && looks_like_unsupported_tools(status.as_u16(), &body) {
            return Err(AiError::UnsupportedTools(body));
        }
        return Err(AiError::Api {
            status: status.as_u16(),
            body,
        });
    }

    let json: serde_json::Value = resp.json().await?;
    let msg = &json["choices"][0]["message"];
    let content = msg["content"].as_str().unwrap_or("").to_string();
    let reasoning_content = msg["reasoning_content"]
        .as_str()
        .or_else(|| msg["reasoning"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let mut tool_calls = Vec::new();
    if let Some(arr) = msg["tool_calls"].as_array() {
        for (idx, tc) in arr.iter().enumerate() {
            let name = tc["function"]["name"].as_str().unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let id = tc["id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("call_{}", idx + 1));
            let arguments = match &tc["function"]["arguments"] {
                serde_json::Value::String(s) => s.clone(),
                other if !other.is_null() => other.to_string(),
                _ => "{}".to_string(),
            };
            tool_calls.push(ToolCall {
                id,
                call_type: "function".into(),
                function: ToolCallFunction {
                    name: name.to_string(),
                    arguments,
                },
            });
        }
    }

    Ok(AgentTurnResponse {
        content,
        reasoning_content,
        tool_calls,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingProbeConfig {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub dimensions: u32,
    #[serde(default = "default_probe_timeout")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RerankProbeConfig {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    #[serde(default = "default_probe_timeout")]
    pub timeout_ms: u64,
}

fn default_probe_timeout() -> u64 {
    60_000
}

fn probe_client(timeout_ms: u64) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms.max(1_000)))
        .build()?)
}

fn require_probe_key(key: &str) -> Result<()> {
    if key.trim().is_empty() {
        return Err(AiError::Config("API Key is not configured.".into()));
    }
    Ok(())
}

/// Real connectivity probe for an OpenAI-compatible Chat Completions model.
pub async fn test_chat_connection(settings: &AiModelSettings) -> Result<String> {
    require_probe_key(&settings.api_key)?;
    let messages = [ChatMessage {
        role: "user".into(),
        content: "ping".into(),
    }];
    let reply = chat_completion(settings, &messages).await?;
    let summary: String = reply.trim().chars().take(40).collect();
    Ok(format!(
        "Chat 连接成功：{} 返回 {} 字符{}",
        settings.model,
        reply.chars().count(),
        if summary.is_empty() { String::new() } else { format!("（{summary}）") }
    ))
}

/// Real connectivity probe for an OpenAI-compatible / DashScope Embeddings model.
pub async fn test_embedding_connection(cfg: &EmbeddingProbeConfig) -> Result<String> {
    let dim = embed_text(cfg, "ping").await?.len();
    Ok(format!("Embedding 连接成功：{} 返回 {dim} 维向量", cfg.model))
}

/// Generate a single embedding with the same endpoint used by the settings probe.
pub async fn embed_text(cfg: &EmbeddingProbeConfig, text: &str) -> Result<Vec<f32>> {
    if text.trim().is_empty() || cfg.model.trim().is_empty() {
        return Err(AiError::Config("请指定模型和检索文本".into()));
    }
    require_probe_key(&cfg.api_key)?;
    let base = cfg.base_url.trim_end_matches('/');
    let url = format!("{base}/embeddings");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(cfg.timeout_ms.max(1_000)))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut payload = serde_json::json!({
        "model": cfg.model,
        "input": [text],
    });
    if cfg.dimensions > 0 {
        payload["dimensions"] = serde_json::json!(cfg.dimensions);
    }
    let resp = client
        .post(&url)
        .bearer_auth(cfg.api_key.trim())
        .json(&payload)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = "Embedding request failed".to_owned();
        return Err(AiError::Api { status: status.as_u16(), body });
    }
    let json: serde_json::Value = resp.json().await?;
    let values = json["data"][0]["embedding"].as_array()
        .filter(|v| !v.is_empty() && (cfg.dimensions == 0 || v.len() == cfg.dimensions as usize))
        .ok_or_else(|| AiError::Config("Embedding 未返回有效向量或维度与配置不符".into()))?;
    values.iter().map(|v| {
        v.as_f64().map(|x| x as f32).filter(|x| x.is_finite())
            .ok_or_else(|| AiError::Config("Embedding 返回非数值或数值超界".into()))
    }).collect()
}

/// Real connectivity probe for Rerank (DashScope text-rerank, or generic /rerank).
pub async fn test_rerank_connection(cfg: &RerankProbeConfig) -> Result<String> {
    require_probe_key(&cfg.api_key)?;
    let client = probe_client(cfg.timeout_ms)?;
    let provider = cfg.provider.trim().to_ascii_lowercase();
    let base = cfg.base_url.trim_end_matches('/');
    let (url, payload) = if provider == "dashscope" || base.contains("dashscope.aliyuncs.com") {
        let host_root = if let Some(idx) = base.find("/compatible-mode") {
            &base[..idx]
        } else if let Some(idx) = base.find("/api/") {
            &base[..idx]
        } else {
            base
        };
        (
            format!("{host_root}/api/v1/services/rerank/text-rerank/text-rerank"),
            serde_json::json!({
                "model": cfg.model,
                "input": {
                    "query": "ping",
                    "documents": ["ping", "pong"],
                },
                "parameters": {
                    "return_documents": false,
                    "top_n": 2,
                }
            }),
        )
    } else {
        (
            format!("{base}/rerank"),
            serde_json::json!({
                "model": cfg.model,
                "query": "ping",
                "documents": ["ping", "pong"],
                "top_n": 2,
            }),
        )
    };
    let resp = client
        .post(&url)
        .bearer_auth(cfg.api_key.trim())
        .json(&payload)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AiError::Api { status: status.as_u16(), body });
    }
    let json: serde_json::Value = resp.json().await?;
    let results = json["output"]["results"]
        .as_array()
        .or_else(|| json["results"].as_array())
        .cloned()
        .unwrap_or_default();
    if results.is_empty() {
        return Err(AiError::Config("Rerank 服务返回结构缺少 results".into()));
    }
    let top = results[0]["relevance_score"]
        .as_f64()
        .unwrap_or(0.0);
    Ok(format!(
        "Rerank 连接成功：{} 返回 {} 条，首条得分 {:.3}",
        cfg.model,
        results.len(),
        top
    ))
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
    fn probe_configs_require_api_key() {
        let settings = AiModelSettings::default();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert!(rt.block_on(test_chat_connection(&settings)).is_err());
        let emb = EmbeddingProbeConfig {
            provider: "openai-compatible".into(),
            base_url: settings.emb_base_url.clone(),
            model: settings.emb_model.clone(),
            api_key: String::new(),
            dimensions: 1024,
            timeout_ms: 5_000,
        };
        assert!(rt.block_on(test_embedding_connection(&emb)).is_err());
        let rerank = RerankProbeConfig {
            provider: "dashscope".into(),
            base_url: settings.rerank_base_url.clone(),
            model: settings.rerank_model.clone(),
            api_key: "  ".into(),
            timeout_ms: 5_000,
        };
        assert!(rt.block_on(test_rerank_connection(&rerank)).is_err());
    }

    #[tokio::test]
    async fn embedding_mock_uses_configured_model_and_text() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = EmbeddingProbeConfig {
            provider: "openai-compatible".into(),
            base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
            model: "mock-vector".into(),
            api_key: "test".into(),
            dimensions: 2,
            timeout_ms: 5000,
        };
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut head).unwrap() > 0);
            }
            let head = head.to_ascii_lowercase();
            assert!(head.starts_with("post /v1/embeddings "));
            assert!(head.contains("authorization: bearer test"));
            let n = head.lines().find_map(|s| s.strip_prefix("content-length: ")).unwrap().parse().unwrap();
            let mut input = vec![0; n];
            reader.read_exact(&mut input).unwrap();
            let request: serde_json::Value = serde_json::from_slice(&input).unwrap();
            assert_eq!(request, serde_json::json!({"model":"mock-vector","dimensions":2,"input":["园区"]}));
            let body = r#"{"data":[{"embedding":[0.25,-0.5]}]}"#;
            write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        });
        assert_eq!(embed_text(&cfg, "园区").await.unwrap(), vec![0.25,-0.5]);
        server.join().unwrap();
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

    #[tokio::test]
    async fn chat_completion_with_tools_parses_tool_calls_and_reasoning() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut settings = AiModelSettings::default();
        settings.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        settings.model = "deepseek-reasoner".into();
        settings.api_key = "test-key".into();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut head).unwrap() > 0);
            }
            let n: usize = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let mut input = vec![0; n];
            reader.read_exact(&mut input).unwrap();
            let req: serde_json::Value = serde_json::from_slice(&input).unwrap();
            assert_eq!(req["tool_choice"], "auto");
            assert_eq!(req["tools"][0]["function"]["name"], "gis_inspect");
            let body = r#"{"choices":[{"message":{"role":"assistant","reasoning_content":"先检查图层字段再决定过滤条件","content":"正在检查图层","tool_calls":[{"id":"call_1","type":"function","function":{"name":"gis_inspect","arguments":"{\"sourceHandle\":\"L1\"}"}}]}}]}"#;
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let msgs = vec![AgentChatMessage::user("检查图层 L1")];
        let tools = vec![ToolFunctionDef {
            name: "gis_inspect".into(),
            description: "Inspect layer".into(),
            parameters: serde_json::json!({"type":"object","properties":{"sourceHandle":{"type":"string"}}}),
        }];
        let resp = chat_completion_with_tools(&settings, &msgs, &tools)
            .await
            .unwrap();
        assert_eq!(
            resp.reasoning_content.as_deref(),
            Some("先检查图层字段再决定过滤条件")
        );
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].function.name, "gis_inspect");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn chat_completion_with_tools_detects_unsupported_tools() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut settings = AiModelSettings::default();
        settings.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        settings.model = "legacy-model".into();
        settings.api_key = "test-key".into();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut head).unwrap() > 0);
            }
            let n: usize = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let mut input = vec![0; n];
            reader.read_exact(&mut input).unwrap();
            let body = r#"{"error":{"message":"This model does not support tools"}}"#;
            write!(
                reader.get_mut(),
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let msgs = vec![AgentChatMessage::user("hi")];
        let tools = vec![ToolFunctionDef {
            name: "gis_inspect".into(),
            description: "Inspect".into(),
            parameters: serde_json::json!({"type":"object"}),
        }];
        let err = chat_completion_with_tools(&settings, &msgs, &tools)
            .await
            .unwrap_err();
        assert!(matches!(err, AiError::UnsupportedTools(_)), "got {err:?}");
        server.join().unwrap();
    }
}
