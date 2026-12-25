//! HTTP 链路 5 阶段耗时（DNS / TCP / TLS / TTFB / Transfer）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use hickory_resolver::TokioResolver;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::{client::TlsStream, TlsConnector};

use crate::models::HttpTimingWaterfall;

trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}
type Stream = Box<dyn AsyncStream>;

fn status_code_from_head(head: &[u8]) -> u16 {
    let text = String::from_utf8_lossy(head);
    text.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0)
}

pub async fn http_waterfall(url: &str, timeout_ms: u64) -> Result<HttpTimingWaterfall> {
    let parsed = url::Url::parse(url).context("invalid URL")?;
    let host = parsed.host_str().ok_or_else(|| anyhow!("URL has no host"))?.to_owned();
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(anyhow!("unsupported scheme: {scheme}"));
    }
    let port = parsed.port_or_known_default().unwrap_or(if scheme == "https" { 443 } else { 80 });
    let path = {
        let mut p = parsed.path().to_owned();
        if let Some(query) = parsed.query() {
            p.push('?');
            p.push_str(query);
        }
        if p.is_empty() { "/".to_owned() } else { p }
    };

    let started = Instant::now();

    // DNS
    let dns_start = Instant::now();
    let resolved_ip = if host.parse::<std::net::IpAddr>().is_ok() {
        host.clone()
    } else {
        let resolver = TokioResolver::builder_tokio()
            .map_err(|err| anyhow!("failed to build resolver: {err}"))?
            .build()
            .map_err(|err| anyhow!("failed to build resolver: {err}"))?;
        tokio::time::timeout(
            Duration::from_millis(timeout_ms.max(100)),
            resolver.lookup_ip(&host),
        )
        .await
        .map_err(|_| anyhow!("DNS timeout"))?
        .map_err(|err| anyhow!("DNS lookup failed: {err}"))?
        .iter()
        .find(|ip| scheme == "https" || ip.is_ipv4())
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| host.clone())
    };
    let dns_ms = dns_start.elapsed().as_secs_f64() * 1000.0;

    // TCP
    let tcp_start = Instant::now();
    let connect_addr = if resolved_ip.parse::<std::net::IpAddr>().is_ok() {
        format!("{resolved_ip}:{port}")
    } else {
        format!("{host}:{port}")
    };
    let tcp = timeout(
        Duration::from_millis(timeout_ms.max(100)),
        TcpStream::connect(&connect_addr),
    )
    .await
    .map_err(|_| anyhow!("TCP connect timeout"))?
    .map_err(|err| anyhow!("TCP connect failed: {err}"))?;
    let tcp_ms = tcp_start.elapsed().as_secs_f64() * 1000.0;

    // TLS
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut tls_ms: Option<f64> = None;
    let mut stream: Stream = if scheme == "https" {
        let tls_start = Instant::now();
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(config));
        let name = rustls::pki_types::ServerName::try_from(host.clone())
            .map_err(|err| anyhow!("invalid TLS server name: {err}"))?;
        let tls: TlsStream<TcpStream> = timeout(
            Duration::from_millis(timeout_ms.max(100)),
            connector.connect(name, tcp),
        )
        .await
        .map_err(|_| anyhow!("TLS handshake timeout"))?
        .map_err(|err| anyhow!("TLS handshake failed: {err}"))?;
        tls_ms = Some(tls_start.elapsed().as_secs_f64() * 1000.0);
        Box::new(tls)
    } else {
        Box::new(tcp)
    };

    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUser-Agent: DB-Studio-NetDiag/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    let ttfb_start = Instant::now();
    stream.write_all(request.as_bytes()).await.context("failed to send request")?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut head_end = None;
    loop {
        let read = timeout(Duration::from_millis(timeout_ms.max(100)), stream.read(&mut chunk))
            .await
            .map_err(|_| anyhow!("read timeout"))?
            .context("read failed")?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if head_end.is_none() {
            if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                head_end = Some(pos + 4);
            }
        }
        if head_end.is_some() {
            break;
        }
    }
    let ttfb_ms = ttfb_start.elapsed().as_secs_f64() * 1000.0;
    let status_code = head_end.map(|end| status_code_from_head(&buffer[..end])).unwrap_or(0);

    let transfer_start = Instant::now();
    loop {
        let read = timeout(Duration::from_millis(timeout_ms.max(100)), stream.read(&mut chunk))
            .await
            .map_err(|_| anyhow!("transfer timeout"))?
            .context("transfer read failed")?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let transfer_ms = transfer_start.elapsed().as_secs_f64() * 1000.0;

    Ok(HttpTimingWaterfall {
        dns_ms,
        tcp_ms,
        tls_ms,
        ttfb_ms,
        transfer_ms,
        total_ms: started.elapsed().as_secs_f64() * 1000.0,
        resolved_ip,
        status_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn parses_status_code() {
        assert_eq!(status_code_from_head(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"), 200);
        assert_eq!(status_code_from_head(b"garbage"), 0);
    }

    #[tokio::test]
    async fn traces_plain_http_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    let body = "hello";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(), body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        let report = http_waterfall(&format!("http://127.0.0.1:{port}/test"), 2000)
            .await
            .unwrap();
        assert_eq!(report.status_code, 200);
        assert!(report.dns_ms >= 0.0);
        assert!(report.total_ms > 0.0);
        assert!(report.ttfb_ms > 0.0);
    }
}
