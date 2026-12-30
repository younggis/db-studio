//! 动态变量引擎：内置变量（`$uuid` / `$timestamp` / `$randomInt` 等）+ 环境变量渲染。

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use uuid::Uuid;

use crate::http_model::{AuthIR, BodyIR, KeyValueItem, MultipartItem, RequestIR};

fn placeholder_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{\{\s*([^{}]+?)\s*\}\}").unwrap())
}

fn random_u64() -> u64 {
    Uuid::new_v4().as_u128() as u64
}

fn random_in_range(min: i64, max: i64) -> i64 {
    if max <= min {
        return min;
    }
    min + (random_u64() % (max - min + 1) as u64) as i64
}

fn builtin(token: &str) -> Option<String> {
    let (name, args) = match token.split_once(':') {
        Some((n, a)) => (n.trim(), Some(a.trim())),
        None => (token.trim(), None),
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    match name {
        "$uuid" => Some(Uuid::new_v4().to_string()),
        "$timestamp" => Some((now_ms / 1000).to_string()),
        "$timestampMs" | "$timestamp_ms" => Some(now_ms.to_string()),
        "$randomInt" | "$random_int" => {
            let (min, max) = args
                .and_then(|a| a.split_once(','))
                .and_then(|(a, b)| {
                    Some((a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?))
                })
                .unwrap_or((0, 10_000));
            Some(random_in_range(min, max).to_string())
        }
        "$randomEmail" | "$random_email" => {
            let n = random_u64() % 1_000_000;
            Some(format!("user{n:06}@example.com"))
        }
        "$randomString" | "$random_string" => {
            const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
            let len = args
                .and_then(|a| a.parse::<usize>().ok())
                .unwrap_or(12)
                .clamp(1, 128);
            let value: String = (0..len)
                .map(|_| CHARS[(random_u64() % CHARS.len() as u64) as usize] as char)
                .collect();
            Some(value)
        }
        _ => None,
    }
}

fn resolve(token: &str, env: &HashMap<String, String>, original: &str) -> String {
    if let Some(value) = builtin(token) {
        return value;
    }
    let (name, default) = match token.split_once(':') {
        Some((n, d)) => (n.trim(), Some(d.trim().to_owned())),
        None => (token.trim(), None),
    };
    if let Some(value) = env.get(name) {
        return value.clone();
    }
    if let Some(default) = default {
        return default;
    }
    original.to_owned()
}

pub fn render_str(input: &str, env: &HashMap<String, String>) -> String {
    placeholder_re()
        .replace_all(input, |caps: &regex::Captures| {
            let original = caps.get(0).unwrap().as_str();
            let token = caps.get(1).unwrap().as_str();
            resolve(token, env, original)
        })
        .into_owned()
}

pub fn unresolved_vars(input: &str, env: &HashMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    for caps in placeholder_re().captures_iter(input) {
        let token = caps.get(1).unwrap().as_str().trim();
        let name = token.split_once(':').map(|(n, _)| n.trim()).unwrap_or(token);
        if builtin(token).is_none() && !env.contains_key(name) && !out.contains(&name.to_owned()) {
            out.push(name.to_owned());
        }
    }
    out
}

fn render_kv(items: &[KeyValueItem], env: &HashMap<String, String>) -> Vec<KeyValueItem> {
    items
        .iter()
        .map(|item| KeyValueItem {
            key: render_str(&item.key, env),
            value: render_str(&item.value, env),
            enabled: item.enabled,
            description: item.description.clone(),
        })
        .collect()
}

fn render_multipart(items: &[MultipartItem], env: &HashMap<String, String>) -> Vec<MultipartItem> {
    items
        .iter()
        .map(|item| MultipartItem {
            key: render_str(&item.key, env),
            is_file: item.is_file,
            value: render_str(&item.value, env),
            enabled: item.enabled,
            content_type: item.content_type.as_ref().map(|v| render_str(v, env)),
            filename: item.filename.as_ref().map(|v| render_str(v, env)),
        })
        .collect()
}

pub fn render_request(ir: &RequestIR, env: &HashMap<String, String>) -> RequestIR {
    let mut rendered = ir.clone();
    rendered.name = render_str(&ir.name, env);
    rendered.method = render_str(&ir.method, env).to_uppercase();
    rendered.url = render_str(&ir.url, env);
    rendered.query = render_kv(&ir.query, env);
    rendered.headers = render_kv(&ir.headers, env);
    rendered.body = match &ir.body {
        BodyIR::None => BodyIR::None,
        BodyIR::Json(v) => BodyIR::Json(render_str(v, env)),
        BodyIR::Raw {
            content,
            content_type,
        } => BodyIR::Raw {
            content: render_str(content, env),
            content_type: render_str(content_type, env),
        },
        BodyIR::FormUrlEncoded(items) => BodyIR::FormUrlEncoded(render_kv(items, env)),
        BodyIR::Multipart(items) => BodyIR::Multipart(render_multipart(items, env)),
        BodyIR::Binary(path) => BodyIR::Binary(render_str(path, env)),
    };
    rendered.auth = match &ir.auth {
        AuthIR::None => AuthIR::None,
        AuthIR::Bearer { token } => AuthIR::Bearer {
            token: render_str(token, env),
        },
        AuthIR::Basic { username, password } => AuthIR::Basic {
            username: render_str(username, env),
            password: render_str(password, env),
        },
        AuthIR::ApiKey {
            key,
            value,
            add_to,
        } => AuthIR::ApiKey {
            key: render_str(key, env),
            value: render_str(value, env),
            add_to: render_str(add_to, env),
        },
    };
    rendered.options.proxy_url = ir.options.proxy_url.as_ref().map(|v| render_str(v, env));
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_env_and_defaults() {
        let env = HashMap::from([("HOST".to_owned(), "http://127.0.0.1:8080".to_owned())]);
        assert_eq!(
            render_str("{{HOST}}/api/{{MISSING:v1}}", &env),
            "http://127.0.0.1:8080/api/v1"
        );
        assert_eq!(
            unresolved_vars("{{HOST}}/{{MISSING}}/{{$uuid}}", &env),
            vec!["MISSING".to_owned()]
        );
    }

    #[test]
    fn renders_builtins() {
        let empty = HashMap::new();
        assert!(Uuid::parse_str(&render_str("{{$uuid}}", &empty)).is_ok());
        let ts: u64 = render_str("{{$timestamp}}", &empty).parse().unwrap();
        assert!(ts > 1_600_000_000);
        let r: i64 = render_str("{{$randomInt:5,7}}", &empty).parse().unwrap();
        assert!((5..=7).contains(&r));
    }
}
