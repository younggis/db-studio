//! UDP 自定义文本/Hex 载荷探测。

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tokio::net::UdpSocket;
use tokio::time::timeout;

use crate::models::UdpProbeResult;

fn decode_payload(input: &str, is_hex: bool) -> Result<Vec<u8>> {
    if !is_hex {
        return Ok(input.as_bytes().to_vec());
    }
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.len() % 2 != 0 {
        return Err(anyhow!("hex payload must have even length"));
    }
    (0..cleaned.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&cleaned[i..i + 2], 16)
                .map_err(|err| anyhow!("invalid hex payload: {err}"))
        })
        .collect()
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

pub async fn udp_probe(
    target: &str,
    payload: &str,
    is_hex: bool,
    timeout_ms: u64,
) -> Result<UdpProbeResult> {
    let bytes = decode_payload(payload, is_hex)?;
    let socket = UdpSocket::bind("0.0.0.0:0").await.context("failed to bind UDP socket")?;
    let started = std::time::Instant::now();
    socket.send_to(&bytes, target).await.context("failed to send UDP datagram")?;

    let mut buffer = [0u8; 4096];
    match timeout(Duration::from_millis(timeout_ms.max(100)), socket.recv_from(&mut buffer)).await {
        Ok(Ok((len, remote))) => Ok(UdpProbeResult {
            target: format!("{target} <- {remote}"),
            sent_bytes: bytes.len(),
            reply: Some(String::from_utf8_lossy(&buffer[..len]).into_owned()),
            reply_hex: Some(bytes_to_hex(&buffer[..len])),
            latency_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
            error: None,
        }),
        Ok(Err(err)) => Err(anyhow!("UDP receive failed: {err}")),
        Err(_) => Ok(UdpProbeResult {
            target: target.to_owned(),
            sent_bytes: bytes.len(),
            reply: None,
            reply_hex: None,
            latency_ms: None,
            error: Some("UDP reply timeout".to_owned()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_text_and_hex_payloads() {
        assert_eq!(decode_payload("hello", false).unwrap(), b"hello".to_vec());
        assert_eq!(decode_payload("68 65 6c 6c 6f", true).unwrap(), b"hello".to_vec());
        assert!(decode_payload("abc", true).is_err());
        assert!(decode_payload("zz", true).is_err());
    }

    #[tokio::test]
    async fn echoes_udp_datagram() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            let (len, peer) = server.recv_from(&mut buf).await.unwrap();
            server.send_to(&buf[..len], peer).await.unwrap();
        });
        let result = udp_probe(&addr.to_string(), "ping", false, 1000).await.unwrap();
        assert_eq!(result.reply.as_deref(), Some("ping"));
        assert_eq!(result.reply_hex.as_deref(), Some("70 69 6e 67"));
        assert!(result.latency_ms.is_some());
    }

    #[tokio::test]
    async fn reports_timeout_without_reply() {
        let result = udp_probe("127.0.0.1:9", "x", false, 120).await.unwrap();
        assert!(result.reply.is_none());
        assert!(result.error.is_some());
    }
}
