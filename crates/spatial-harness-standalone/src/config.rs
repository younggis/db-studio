//! Reads the independent Web host's config, never the DB Studio profile.
use serde_json::Value;
use std::{env, fs, path::PathBuf};
use storage_core::AiModelSettings;

fn var(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

pub fn data_dir() -> Option<PathBuf> {
    var("GIS_AGENT_DATA_DIR").map(PathBuf::from).or_else(|| {
        var("USERPROFILE")
            .or_else(|| var("HOME"))
            .map(|p| PathBuf::from(p).join(".gis-agent"))
    })
}

pub fn load() -> Result<AiModelSettings, String> {
    let root = data_dir();
    let mut file = Value::Null;
    if let Some(dir) = root {
        match fs::read(dir.join("config.json")) {
            Ok(bytes) => {
                file = serde_json::from_slice(&bytes).map_err(|_| "模型配置文件格式错误")?;
                if !file.is_object() {
                    return Err("模型配置必须为对象".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("无法读取独立模型配置：{e}")),
        }
    }
    let get = |key: &str| {
        file[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let gis_key = var("GIS_AGENT_API_KEY");
    let open_key = var("OPENAI_API_KEY");
    let open_url = var("OPENAI_BASE_URL");
    let default_url = var("GIS_AGENT_BASE_URL")
        .or_else(|| open_url.clone())
        .unwrap_or_else(|| {
            if gis_key.is_none() && open_key.is_some() {
                "https://api.openai.com/v1".into()
            } else {
                "https://dashscope.aliyuncs.com/compatible-mode/v1".into()
            }
        });
    let base_url = get("baseURL").unwrap_or_else(|| default_url.clone());
    let api_key = get("apiKey")
        .or_else(|| {
            if base_url != default_url {
                return None;
            }
            gis_key.or_else(|| {
                if default_url == open_url.as_deref().unwrap_or("https://api.openai.com/v1") {
                    open_key
                } else {
                    None
                }
            })
        })
        .unwrap_or_default();
    let model = get("model")
        .or_else(|| var("GIS_AGENT_MODEL"))
        .or_else(|| var("OPENAI_MODEL"))
        .unwrap_or_else(|| "qwen3.6-flash".into());
    let temperature = file["temperature"]
        .as_f64()
        .or_else(|| var("GIS_AGENT_TEMPERATURE")?.parse().ok())
        .filter(|x| x.is_finite())
        .unwrap_or(0.2) as f32;
    let positive = |key: &str, env_key: &str, default: u64| {
        file[key]
            .as_u64()
            .or_else(|| var(env_key)?.parse().ok())
            .filter(|n| *n > 0)
            .unwrap_or(default)
    };
    Ok(AiModelSettings {
        base_url,
        model,
        api_key,
        temperature,
        max_output_tokens: positive("maxOutputTokens", "GIS_AGENT_MAX_TOKENS", 2048)
            .min(u32::MAX as u64) as u32,
        timeout_ms: positive("timeoutMs", "GIS_AGENT_TIMEOUT_MS", 60000),
        ..Default::default()
    })
}
