use ai_core::{EmbeddingProbeConfig, RerankProbeConfig};
use storage_core::AiModelSettings;

fn load_settings() -> AiModelSettings {
    let dir = std::env::var("APPDATA").unwrap_or_default();
    let path = std::path::Path::new(&dir).join("db-studio-next").join("ai-settings.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[tokio::test]
async fn live_chat_embedding_rerank_probes() {
    let settings = load_settings();
    if settings.api_key.trim().is_empty() {
        eprintln!("skip: ai-settings.json has no api key");
        return;
    }

    let chat = ai_core::test_chat_connection(&settings)
        .await
        .expect("configured chat model probe must succeed");
    eprintln!("chat probe: {chat}");
    assert!(chat.contains("连接成功"));

    let emb_key = if settings.emb_api_key.trim().is_empty() {
        settings.api_key.clone()
    } else {
        settings.emb_api_key.clone()
    };
    let emb_cfg = EmbeddingProbeConfig {
        provider: settings.emb_provider.clone(),
        base_url: settings.emb_base_url.clone(),
        model: settings.emb_model.clone(),
        api_key: emb_key,
        dimensions: settings.emb_dimensions,
        timeout_ms: settings.emb_timeout_ms,
    };
    let emb = ai_core::test_embedding_connection(&emb_cfg)
        .await
        .expect("embedding probe must succeed");
    eprintln!("embedding probe: {emb}");
    assert!(emb.contains("维向量"));

    let rerank_key = if settings.rerank_api_key.trim().is_empty() {
        settings.api_key.clone()
    } else {
        settings.rerank_api_key.clone()
    };
    let rerank_cfg = RerankProbeConfig {
        provider: settings.rerank_provider.clone(),
        base_url: settings.rerank_base_url.clone(),
        model: settings.rerank_model.clone(),
        api_key: rerank_key,
        timeout_ms: settings.rerank_timeout_ms,
    };
    let rerank = ai_core::test_rerank_connection(&rerank_cfg)
        .await
        .expect("rerank probe must succeed");
    eprintln!("rerank probe: {rerank}");
    assert!(rerank.contains("首条得分"));
}
