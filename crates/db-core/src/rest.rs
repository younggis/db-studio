//! Fixed-origin JSON transport for HTTP database engines.
use crate::{DbError, Result};
use reqwest::{Client, RequestBuilder, Url};
use serde_json::Value;
use std::time::Duration;
use storage_core::{ConnectionProfile, TlsMode};

pub(crate) fn request(
    p: &ConnectionProfile,
    path: &[&str],
    body: Option<&Value>,
) -> Result<RequestBuilder> {
    let host = p.host.as_deref().unwrap_or("localhost");
    let mut url = Url::parse(if p.ssl || p.tls_mode != TlsMode::Disable {
        "https://localhost/"
    } else {
        "http://localhost/"
    })
    .unwrap();
    if host.contains(['/', '?', '#', '@', '\\'])
        || host.trim().is_empty()
        || path.iter().any(|s| {
            s.is_empty()
                || matches!(*s, "." | "..")
                || s.contains(['/', '\\', '\0', '?', '#'])
        })
    {
        return Err(DbError::Connection(
            "Invalid database host or object name".into(),
        ));
    }
    url.set_host(Some(host))
        .map_err(|e| DbError::Connection(e.to_string()))?;
    url.set_port(p.port.or(p.engine.default_port()))
        .map_err(|_| DbError::Connection("Invalid database port".into()))?;
    url.path_segments_mut().unwrap().extend(path);
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .danger_accept_invalid_certs(p.tls_mode == TlsMode::Require)
        .danger_accept_invalid_hostnames(p.tls_mode == TlsMode::VerifyCa);
    if let Some(ca) = p.tls_ca_pem.as_ref().filter(|s| !s.is_empty()) {
        builder = builder.add_root_certificate(
            reqwest::Certificate::from_pem(ca.as_bytes()).map_err(transport)?,
        );
    }
    let client = builder.build().map_err(transport)?;
    Ok(match body {
        Some(v) => client.post(url).json(v),
        None => client.get(url),
    })
}

fn transport(e: reqwest::Error) -> DbError {
    DbError::Connection(e.without_url().to_string())
}

pub(crate) async fn send(req: RequestBuilder) -> Result<Value> {
    let mut res = req.send().await.map_err(transport)?;
    if !res.status().is_success() {
        return Err(DbError::Connection(format!("HTTP {}", res.status())));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(transport)? {
        if bytes.len() + chunk.len() > 64 * 1024 * 1024 {
            return Err(DbError::Query(
                "响应超过 64 MiB，请降低请求的 limit 或减少返回字段".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|e| DbError::Query(format!("Invalid JSON: {e}")))
}

#[cfg(test)]
pub(crate) mod mock {
    //! Minimal loopback HTTP/1.1 server for exercising vector REST clients.
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    pub struct Captured {
        pub method: String,
        pub path: String,
        pub authorization: String,
        pub api_key: String,
        pub body: String,
    }

    pub type Handler = dyn Fn(&Captured) -> (&'static str, String) + Send + Sync + 'static;

    pub struct MockServer {
        pub port: u16,
        pub calls: Arc<Mutex<Vec<Captured>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    pub async fn spawn(handler: Arc<Handler>) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let handler = handler.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(header_end) = header_end else { return };
                    let head = String::from_utf8_lossy(&buf[..header_end]);
                    let mut lines = head.lines();
                    let mut parts = lines.next().unwrap_or("").split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    let mut content_length = 0usize;
                    let mut authorization = String::new();
                    let mut api_key = String::new();
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            match k.trim().to_ascii_lowercase().as_str() {
                                "content-length" => {
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                                "authorization" => authorization = v.trim().to_string(),
                                "api-key" => api_key = v.trim().to_string(),
                                _ => {}
                            }
                        }
                    }
                    while buf.len() < header_end + content_length {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let end = (header_end + content_length).min(buf.len());
                    let body =
                        String::from_utf8_lossy(&buf[header_end..end]).to_string();
                    let captured = Captured {
                        method,
                        path,
                        authorization,
                        api_key,
                        body,
                    };
                    let (status, resp_body) = handler(&captured);
                    recorded.lock().unwrap().push(captured);
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        MockServer {
            port,
            calls,
            task,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use storage_core::DatabaseEngine;

    #[tokio::test]
    async fn rejects_non_2xx_and_invalid_json_without_leaking_url() {
        let handler = Arc::new(|c: &mock::Captured| {
            if c.path.contains("bad-json") {
                ("200 OK", "not json".into())
            } else {
                ("401 Unauthorized", "unauthorized".into())
            }
        });
        let server = mock::spawn(handler).await;
        let mut p = ConnectionProfile::new_sqlite("mock", "");
        p.engine = DatabaseEngine::Qdrant;
        p.host = Some("127.0.0.1".into());
        p.port = Some(server.port);
        p.password = Some("top-secret-token".into());

        let err = send(request(&p, &["bad-json"], None).unwrap())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Invalid JSON"), "{err}");
        assert!(!err.contains("top-secret-token"), "{err}");

        let req = request(&p, &["unauthorized"], None).unwrap();
        let err = send(req).await.unwrap_err().to_string();
        assert!(err.contains("401"), "{err}");
        assert!(!err.contains("top-secret-token"), "{err}");
    }

    #[test]
    fn rejects_unsafe_path_segments() {
        let mut p = ConnectionProfile::new_sqlite("mock", "");
        p.engine = DatabaseEngine::Qdrant;
        p.host = Some("127.0.0.1".into());
        for bad in ["..", ".", "a/b", "a?b", "a#b", ""] {
            assert!(request(&p, &[bad], None).is_err(), "{bad}");
        }
    }
}
