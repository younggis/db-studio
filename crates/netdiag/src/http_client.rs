//! 基于 reqwest(rustls) 的 HTTP / SSE 调试发送器。
//! 增强：对二进制响应（如 MVT / PBF / 图片 / octet-stream）与畸形 Content-Encoding 响应
//! 做安全解码与 Hex 预览，避免出现 `error decoding response body`。

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE, SET_COOKIE},
    redirect::Policy,
    Method, Request,
};
use tokio::sync::mpsc;

use crate::http_model::{
    AuthIR, BodyIR, KeyValueItem, RequestIR, RequestOptions, ResponseMeta, ResponseSnapshot,
    SseEvent, VirtualHostRule,
};
use crate::http_vars::render_request;

const HEX_PREVIEW_LIMIT: usize = 512;

pub fn client_for(
    options: &RequestOptions,
    virtual_hosts: &[VirtualHostRule],
) -> Result<reqwest::Client> {
    let timeout = Duration::from_millis(options.timeout_ms.max(100));
    let mut builder = reqwest::Client::builder().timeout(timeout);
    builder = if options.follow_redirects {
        builder.redirect(Policy::limited(10))
    } else {
        builder.redirect(Policy::none())
    };
    builder = builder.danger_accept_invalid_certs(!options.verify_ssl);
    if let Some(proxy) = options.proxy_url.as_ref().filter(|p| !p.trim().is_empty()) {
        builder = builder.proxy(reqwest::Proxy::all(proxy)?);
    }
    for rule in virtual_hosts {
        if !rule.enabled || rule.domain.trim().is_empty() {
            continue;
        }
        let addr: std::net::IpAddr = rule.ip.trim().parse().with_context(|| {
            format!("invalid virtual host IP for {}: {}", rule.domain, rule.ip)
        })?;
        builder = builder.resolve_to_addrs(&rule.domain, &[std::net::SocketAddr::new(addr, 0)]);
    }
    builder.build().context("failed to build HTTP client")
}

fn append_query(url: &str, pairs: &[KeyValueItem]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    let mut count = 0usize;
    for item in pairs {
        if item.enabled && !item.key.is_empty() {
            serializer.append_pair(&item.key, &item.value);
            count += 1;
        }
    }
    if count == 0 {
        return url.to_owned();
    }
    let query = serializer.finish();
    if url.contains('?') {
        if url.ends_with('?') || url.ends_with('&') {
            format!("{url}{query}")
        } else {
            format!("{url}&{query}")
        }
    } else {
        format!("{url}?{query}")
    }
}

fn has_header(ir: &RequestIR, name: &str) -> bool {
    ir.headers
        .iter()
        .any(|h| h.enabled && h.key.eq_ignore_ascii_case(name))
}

fn apply_headers(
    mut builder: reqwest::RequestBuilder,
    headers: &[KeyValueItem],
) -> Result<reqwest::RequestBuilder> {
    for item in headers {
        if !item.enabled || item.key.trim().is_empty() {
            continue;
        }
        let name = HeaderName::from_bytes(item.key.trim().as_bytes())
            .with_context(|| format!("invalid header name: {}", item.key))?;
        let value = HeaderValue::from_str(&item.value)
            .with_context(|| format!("invalid value for header: {}", item.key))?;
        builder = builder.header(name, value);
    }
    Ok(builder)
}

pub async fn prepare_request(
    client: &reqwest::Client,
    ir: &RequestIR,
    env: &HashMap<String, String>,
) -> Result<Request> {
    let ir = render_request(ir, env);
    let method = Method::from_bytes(ir.method.trim().to_uppercase().as_bytes())
        .with_context(|| format!("invalid HTTP method: {}", ir.method))?;

    let mut query = ir.query.clone();
    if let AuthIR::ApiKey {
        key,
        value,
        add_to,
    } = &ir.auth
    {
        if add_to.eq_ignore_ascii_case("query") && !key.trim().is_empty() {
            query.push(KeyValueItem::new(key, value, true));
        }
    }
    let url = append_query(&ir.url, &query);
    if url.trim().is_empty() {
        return Err(anyhow!("请求 URL 不能为空"));
    }

    let builder = client.request(method, &url);
    let mut builder = apply_headers(builder, &ir.headers)?;

    match &ir.auth {
        AuthIR::Bearer { token } if !has_header(&ir, AUTHORIZATION.as_str()) => {
            builder = builder.bearer_auth(token);
        }
        AuthIR::Basic { username, password } if !has_header(&ir, AUTHORIZATION.as_str()) => {
            builder = builder.basic_auth(username, Some(password));
        }
        AuthIR::ApiKey {
            key,
            value,
            add_to,
        } if add_to.eq_ignore_ascii_case("header") && !key.trim().is_empty() => {
            if !has_header(&ir, key) {
                builder = builder.header(
                    HeaderName::from_bytes(key.as_bytes())
                        .with_context(|| format!("invalid api key header: {key}"))?,
                    HeaderValue::from_str(value)
                        .with_context(|| format!("invalid api key value for: {key}"))?,
                );
            }
        }
        _ => {}
    }

    match &ir.body {
        BodyIR::None => {}
        BodyIR::Json(content) => {
            if !has_header(&ir, CONTENT_TYPE.as_str()) && !content.trim().is_empty() {
                builder = builder.header(CONTENT_TYPE, "application/json");
            }
            builder = builder.body(content.clone());
        }
        BodyIR::Raw {
            content,
            content_type,
        } => {
            if !has_header(&ir, CONTENT_TYPE.as_str()) && !content_type.trim().is_empty() {
                builder = builder.header(CONTENT_TYPE, content_type.as_str());
            }
            builder = builder.body(content.clone());
        }
        BodyIR::FormUrlEncoded(items) => {
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            for item in items {
                if item.enabled && !item.key.is_empty() {
                    serializer.append_pair(&item.key, &item.value);
                }
            }
            if !has_header(&ir, CONTENT_TYPE.as_str()) {
                builder = builder.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
            }
            builder = builder.body(serializer.finish());
        }
        BodyIR::Multipart(items) => {
            let mut form = reqwest::multipart::Form::new();
            for item in items {
                if !item.enabled || item.key.is_empty() {
                    continue;
                }
                let mut part = if item.is_file {
                    let bytes = tokio::fs::read(&item.value)
                        .await
                        .with_context(|| format!("读取上传文件失败: {}", item.value))?;
                    reqwest::multipart::Part::bytes(bytes)
                } else {
                    reqwest::multipart::Part::text(item.value.clone())
                };
                let filename = item.filename.clone().or_else(|| {
                    if item.is_file {
                        std::path::Path::new(&item.value)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_owned)
                    } else {
                        None
                    }
                });
                if let Some(filename) = filename {
                    part = part.file_name(filename);
                }
                if let Some(mime) = item.content_type.as_ref() {
                    part = part
                        .mime_str(mime)
                        .with_context(|| format!("invalid multipart MIME type: {mime}"))?;
                }
                form = form.part(item.key.clone(), part);
            }
            builder = builder.multipart(form);
        }
        BodyIR::Binary(path) => {
            let bytes = tokio::fs::read(path)
                .await
                .with_context(|| format!("读取二进制文件失败: {path}"))?;
            builder = builder.body(bytes);
        }
    }

    builder.build().context("构造 HTTP 请求失败")
}

fn response_meta(response: &reqwest::Response) -> ResponseMeta {
    let headers: Vec<KeyValueItem> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            KeyValueItem::new(
                name.as_str(),
                value.to_str().unwrap_or("<binary>").to_owned(),
                true,
            )
        })
        .collect();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    ResponseMeta {
        status: response.status().as_u16(),
        status_text: response.status().canonical_reason().unwrap_or("").to_owned(),
        headers,
        content_type,
    }
}

fn collect_cookies(headers: &HeaderMap) -> Vec<KeyValueItem> {
    let mut out = Vec::new();
    for value in headers.get_all(SET_COOKIE) {
        let Ok(text) = value.to_str() else { continue };
        if let Some(pair) = text.split(';').next() {
            if let Some((key, value)) = pair.split_once('=') {
                out.push(KeyValueItem::new(key.trim(), value.trim(), true));
            }
        }
    }
    out
}

fn is_probably_binary(content_type: &str, bytes: &[u8]) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("protobuf")
        || ct.contains("vnd.mapbox-vector-tile")
        || ct.contains("octet-stream")
        || ct.starts_with("image/")
        || ct.starts_with("audio/")
        || ct.starts_with("video/")
        || ct.contains("application/pdf")
        || ct.contains("application/zip")
        || ct.contains("application/gzip")
    {
        return true;
    }
    if bytes.is_empty() {
        return false;
    }
    if std::str::from_utf8(bytes).is_err() {
        return true;
    }
    bytes.contains(&0)
}

fn format_hex_preview(bytes: &[u8]) -> String {
    let slice = &bytes[..bytes.len().min(HEX_PREVIEW_LIMIT)];
    let mut lines = Vec::new();
    for (row_idx, chunk) in slice.chunks(16).enumerate() {
        let offset = row_idx * 16;
        let hex: String = chunk
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        let ascii: String = chunk
            .iter()
            .map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { '.' })
            .collect();
        lines.push(format!("{offset:04x}: {hex:<47}  |{ascii}|"));
    }
    if bytes.len() > HEX_PREVIEW_LIMIT {
        lines.push(format!("... (共 {} 字节，仅展示前 {} 字节)", bytes.len(), HEX_PREVIEW_LIMIT));
    }
    lines.join("\n")
}

/// 统一的发送入口（非流式）。网络异常会被记录为 `ResponseSnapshot::error`，而不是 panic。
pub async fn send_request(ir: &RequestIR, env: &HashMap<String, String>) -> ResponseSnapshot {
    let started = std::time::Instant::now();
    match send_request_checked(ir, env).await {
        Ok(mut snapshot) => {
            snapshot.duration_ms = started.elapsed().as_millis() as u64;
            snapshot
        }
        Err(err) => ResponseSnapshot::failed(
            ir,
            started.elapsed().as_millis() as u64,
            format!("{err:#}"),
        ),
    }
}

async fn send_request_checked(
    ir: &RequestIR,
    env: &HashMap<String, String>,
) -> Result<ResponseSnapshot> {
    let client = client_for(&ir.options, &ir.options.virtual_hosts)?;
    let request = prepare_request(&client, ir, env).await?;
    let response = client.execute(request).await.context("请求发送失败")?;
    let meta = response_meta(&response);
    let cookies = collect_cookies(response.headers());
    let mut snapshot = ResponseSnapshot::new(meta.clone(), ir, 0, String::new());
    snapshot.cookies = cookies;

    match response.bytes().await {
        Ok(bytes) => {
            snapshot.size_bytes = bytes.len() as u64;
            if is_probably_binary(&snapshot.content_type, &bytes) {
                snapshot.is_binary = true;
                snapshot.body_hex_preview = Some(format_hex_preview(&bytes));
                snapshot.body = format!(
                    "[二进制响应] Content-Type: {} | 大小: {} 字节\n\n{}",
                    if snapshot.content_type.is_empty() {
                        "<未声明>"
                    } else {
                        &snapshot.content_type
                    },
                    bytes.len(),
                    snapshot.body_hex_preview.as_deref().unwrap_or("")
                );
            } else {
                snapshot.body = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        Err(err) => {
            snapshot.decode_warning = Some(format!(
                "响应体解码失败（可能 Content-Encoding 与实际字节不匹配，如服务端返回了未压缩或截断的 MVT/GZIP 流）: {err}"
            ));
            snapshot.body = snapshot.decode_warning.clone().unwrap_or_default();
        }
    }

    Ok(snapshot)
}

pub struct SseStream {
    pub meta: ResponseMeta,
    pub events: mpsc::Receiver<SseEvent>,
}

async fn dispatch_sse_frame(
    data_lines: &mut Vec<String>,
    event_name: &mut Option<String>,
    event_id: &mut Option<String>,
    tx: &mpsc::Sender<SseEvent>,
) -> bool {
    if data_lines.is_empty() {
        return true;
    }
    let event = SseEvent {
        event: event_name.take(),
        data: data_lines.join("\n"),
        id: event_id.take(),
    };
    data_lines.clear();
    tx.send(event).await.is_ok()
}

pub async fn send_sse(ir: &RequestIR, env: &HashMap<String, String>) -> Result<SseStream> {
    let client = client_for(&ir.options, &ir.options.virtual_hosts)?;
    let request = prepare_request(&client, ir, env).await?;
    let response = client.execute(request).await.context("SSE 请求发送失败")?;
    let meta = response_meta(&response);
    let is_sse = meta
        .content_type
        .to_ascii_lowercase()
        .contains("text/event-stream");
    let (tx, rx) = mpsc::channel::<SseEvent>(256);

    tokio::spawn(async move {
        let mut stream = response.bytes_stream();
        if !is_sse {
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(chunk) => bytes.extend_from_slice(&chunk),
                    Err(err) => {
                        let _ = tx
                            .send(SseEvent {
                                event: Some("error".to_owned()),
                                data: err.to_string(),
                                id: None,
                            })
                            .await;
                        return;
                    }
                }
            }
            let _ = tx
                .send(SseEvent {
                    event: Some("raw".to_owned()),
                    data: String::from_utf8_lossy(&bytes).into_owned(),
                    id: None,
                })
                .await;
            return;
        }

        let mut pending = String::new();
        let mut data_lines = Vec::new();
        let mut event_name = None;
        let mut event_id = None;
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => pending.push_str(&String::from_utf8_lossy(&bytes)),
                Err(err) => {
                    let _ = tx
                        .send(SseEvent {
                            event: Some("error".to_owned()),
                            data: err.to_string(),
                            id: None,
                        })
                        .await;
                    break;
                }
            }
            while let Some(pos) = pending.find('\n') {
                let line = pending[..pos].trim_end_matches('\r').to_owned();
                pending = pending[pos + 1..].to_owned();
                if line.is_empty() {
                    if !dispatch_sse_frame(&mut data_lines, &mut event_name, &mut event_id, &tx)
                        .await
                    {
                        return;
                    }
                    continue;
                }
                if line.starts_with(':') {
                    continue;
                }
                let (field, value) = line.split_once(':').unwrap_or((&line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "data" => data_lines.push(value.to_owned()),
                    "event" => event_name = Some(value.to_owned()),
                    "id" => event_id = Some(value.to_owned()),
                    _ => {}
                }
            }
        }
        let _ = dispatch_sse_frame(&mut data_lines, &mut event_name, &mut event_id, &tx).await;
    });

    Ok(SseStream { meta, events: rx })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn one_shot_raw(response: Vec<u8>) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut captured = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = socket.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                captured.extend_from_slice(&tmp[..n]);
                if captured.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = socket.write_all(&response).await;
            let _ = socket.flush().await;
            captured
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn handles_binary_mvt_response_safely() {
        let body = vec![0x1a, 0x05, 0x08, 0x01, 0x00, 0xff, 0xfe];
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.mapbox-vector-tile\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        resp.extend_from_slice(&body);

        let (base, _h) = one_shot_raw(resp).await;
        let mut ir = RequestIR::default();
        ir.url = format!("{base}/tile.mvt");
        let snap = send_request(&ir, &HashMap::new()).await;
        assert_eq!(snap.status, 200);
        assert!(snap.is_binary);
        assert_eq!(snap.size_bytes, body.len() as u64);
        assert!(snap.body_hex_preview.as_deref().unwrap().contains("1a 05 08 01"));
    }

    #[test]
    fn hex_preview_formats_offset_and_ascii() {
        let out = format_hex_preview(b"hello world");
        assert!(out.contains("0000:"));
        assert!(out.contains("|hello world|"));
    }
}
