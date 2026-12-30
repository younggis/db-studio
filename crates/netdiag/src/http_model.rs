//! HTTP 接口调试统一数据模型（RequestIR / ResponseSnapshot / Collection / Environment）。

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

fn enabled_by_default() -> bool {
    true
}

fn default_timeout_ms() -> u64 {
    30_000
}

fn default_true() -> bool {
    true
}

fn default_get() -> String {
    "GET".to_owned()
}

fn default_version() -> u32 {
    1
}

/// 键值对（Header / Query / Param / Cookie 通用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValueItem {
    pub key: String,
    pub value: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl KeyValueItem {
    pub fn new(key: impl Into<String>, value: impl Into<String>, enabled: bool) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            enabled,
            description: None,
        }
    }
}

/// Multipart 字段：`is_file = false` 为文本值，`is_file = true` 为本地文件路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultipartItem {
    pub key: String,
    #[serde(default)]
    pub is_file: bool,
    pub value: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "type", content = "data")]
pub enum BodyIR {
    #[default]
    None,
    Json(String),
    Raw {
        content: String,
        content_type: String,
    },
    FormUrlEncoded(Vec<KeyValueItem>),
    Multipart(Vec<MultipartItem>),
    Binary(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type")]
pub enum AuthIR {
    #[default]
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        password: String,
    },
    ApiKey {
        key: String,
        value: String,
        add_to: String,
    },
}

/// 虚拟 Hosts 规则：仅对工具内请求生效，无需修改系统 hosts 文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualHostRule {
    pub domain: String,
    pub ip: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl VirtualHostRule {
    pub fn new(domain: impl Into<String>, ip: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            ip: ip.into(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestOptions {
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_true")]
    pub follow_redirects: bool,
    #[serde(default = "default_true")]
    pub verify_ssl: bool,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub virtual_hosts: Vec<VirtualHostRule>,
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            timeout_ms: default_timeout_ms(),
            follow_redirects: true,
            verify_ssl: true,
            proxy_url: None,
            virtual_hosts: Vec::new(),
        }
    }
}

/// 统一请求中间表示。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestIR {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_get")]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub query: Vec<KeyValueItem>,
    #[serde(default)]
    pub headers: Vec<KeyValueItem>,
    #[serde(default)]
    pub body: BodyIR,
    #[serde(default)]
    pub auth: AuthIR,
    #[serde(default)]
    pub options: RequestOptions,
}

impl Default for RequestIR {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "New Request".to_owned(),
            method: "GET".to_owned(),
            url: String::new(),
            query: Vec::new(),
            headers: Vec::new(),
            body: BodyIR::None,
            auth: AuthIR::None,
            options: RequestOptions::default(),
        }
    }
}

impl RequestIR {
    pub fn set_header(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        if let Some(item) = self
            .headers
            .iter_mut()
            .find(|h| h.key.eq_ignore_ascii_case(&key))
        {
            item.value = value.into();
            item.enabled = true;
        } else {
            self.headers.push(KeyValueItem::new(key, value, true));
        }
    }

    pub fn header_value(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.enabled && h.key.eq_ignore_ascii_case(key))
            .map(|h| h.value.as_str())
    }

    pub fn set_query(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        if let Some(item) = self.query.iter_mut().find(|q| q.key == key) {
            item.value = value.into();
            item.enabled = true;
        } else {
            self.query.push(KeyValueItem::new(key, value, true));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseMeta {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<KeyValueItem>,
    pub content_type: String,
}

/// 一次完整 HTTP 响应的快照（持久化 / IPC 传输）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseSnapshot {
    pub id: String,
    pub request_id: String,
    pub request_name: String,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub headers: Vec<KeyValueItem>,
    pub cookies: Vec<KeyValueItem>,
    pub body: String,
    pub content_type: String,
    pub created_at: String,
    #[serde(default)]
    pub error: Option<String>,
    /// 响应是否为二进制（如 MVT / PBF / 图片 / 压缩流）
    #[serde(default)]
    pub is_binary: bool,
    /// 二进制响应前 512 字节十六进制预览
    #[serde(default)]
    pub body_hex_preview: Option<String>,
    /// 非致命解码提示（如 Content-Encoding 与正文不匹配时已按原始字节回退）
    #[serde(default)]
    pub decode_warning: Option<String>,
}

impl ResponseSnapshot {
    pub fn new(meta: ResponseMeta, request: &RequestIR, duration_ms: u64, body: String) -> Self {
        let size_bytes = body.len() as u64;
        Self {
            id: Uuid::new_v4().to_string(),
            request_id: request.id.clone(),
            request_name: request.name.clone(),
            method: request.method.clone(),
            url: request.url.clone(),
            status: meta.status,
            status_text: meta.status_text,
            duration_ms,
            size_bytes,
            headers: meta.headers,
            cookies: Vec::new(),
            body,
            content_type: meta.content_type,
            created_at: Utc::now().to_rfc3339(),
            error: None,
            is_binary: false,
            body_hex_preview: None,
            decode_warning: None,
        }
    }

    pub fn failed(request: &RequestIR, duration_ms: u64, error: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            request_id: request.id.clone(),
            request_name: request.name.clone(),
            method: request.method.clone(),
            url: request.url.clone(),
            status: 0,
            status_text: "Network Error".to_owned(),
            duration_ms,
            size_bytes: 0,
            headers: Vec::new(),
            cookies: Vec::new(),
            body: String::new(),
            content_type: String::new(),
            created_at: Utc::now().to_rfc3339(),
            error: Some(error.into()),
            is_binary: false,
            body_hex_preview: None,
            decode_warning: None,
        }
    }

    pub fn is_success(&self) -> bool {
        (200..400).contains(&self.status) && self.error.is_none()
    }
}

/// SSE 事件帧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

// ---- Collections / Environments 持久化模型 ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpFolder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredHttpRequest {
    pub id: String,
    #[serde(default)]
    pub folder_id: String,
    pub name: String,
    pub ir_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpCollection {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_collection_name")]
    pub name: String,
    #[serde(default)]
    pub folders: Vec<HttpFolder>,
    #[serde(default)]
    pub requests: Vec<StoredHttpRequest>,
}

fn default_collection_name() -> String {
    "默认集合".to_owned()
}

impl Default for HttpCollection {
    fn default() -> Self {
        Self {
            version: 1,
            name: default_collection_name(),
            folders: Vec::new(),
            requests: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpEnvVar {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpEnvironment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<HttpEnvVar>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpEnvironmentFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub active_id: String,
    #[serde(default)]
    pub environments: Vec<HttpEnvironment>,
}

impl Default for HttpEnvironmentFile {
    fn default() -> Self {
        let default_id = "default".to_owned();
        Self {
            version: 1,
            active_id: default_id.clone(),
            environments: vec![HttpEnvironment {
                id: default_id,
                name: "DEFAULT".to_owned(),
                variables: Vec::new(),
            }],
        }
    }
}

impl HttpEnvironmentFile {
    pub fn active_map(&self) -> std::collections::HashMap<String, String> {
        self.environments
            .iter()
            .find(|e| e.id == self.active_id)
            .or_else(|| self.environments.first())
            .map(|env| {
                env.variables
                    .iter()
                    .filter(|v| !v.key.trim().is_empty())
                    .map(|v| (v.key.trim().to_owned(), v.value.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpWorkspaceSnapshot {
    pub workspace_dir: String,
    pub collection: HttpCollection,
    pub environments: HttpEnvironmentFile,
    pub history: Vec<ResponseSnapshot>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ir_roundtrip_and_compat() {
        let mut ir = RequestIR::default();
        ir.method = "POST".into();
        ir.url = "https://example.com/api".into();
        ir.body = BodyIR::Json(r#"{"x":1}"#.into());
        ir.auth = AuthIR::Bearer { token: "t".into() };
        let json = serde_json::to_string(&ir).unwrap();
        let back: RequestIR = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ir);

        let minimal: RequestIR =
            serde_json::from_str(r#"{"method":"GET","url":"http://127.0.0.1"}"#).unwrap();
        assert_eq!(minimal.options.timeout_ms, 30_000);
        assert!(minimal.options.follow_redirects);
    }

    #[test]
    fn env_file_active_map() {
        let mut envs = HttpEnvironmentFile::default();
        envs.environments[0].variables.push(HttpEnvVar {
            key: "BASE".into(),
            value: "http://127.0.0.1:8080".into(),
            secret: false,
        });
        let map = envs.active_map();
        assert_eq!(map.get("BASE").map(String::as_str), Some("http://127.0.0.1:8080"));
    }
}
