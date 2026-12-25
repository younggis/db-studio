//! 原始 TCP 调试客户端（文本/Hex 收发）。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::models::TcpMessage;

pub struct TcpConnection {
    pub id: String,
    pub host: String,
    pub port: u16,
    cancel: CancellationToken,
    outgoing: mpsc::Sender<Vec<u8>>,
    messages: Option<mpsc::Receiver<TcpMessage>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl TcpConnection {
    pub async fn connect(host: impl Into<String>, port: u16, timeout_ms: u64) -> Result<Self> {
        let host = host.into();
        let stream = timeout(
            Duration::from_millis(timeout_ms.max(100)),
            TcpStream::connect(format!("{host}:{port}")),
        )
        .await
        .map_err(|_| anyhow!("TCP connect timeout"))?
        .context("TCP connect failed")?;
        let id = Uuid::new_v4().to_string();
        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
        let (msg_tx, msg_rx) = mpsc::channel::<TcpMessage>(256);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let mut stream = stream;
            let mut buffer = [0u8; 8192];
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    Some(bytes) = out_rx.recv() => {
                        if stream.write_all(&bytes).await.is_err() {
                            let _ = msg_tx.send(TcpMessage::new("error", b"write failed")).await;
                            break;
                        }
                        let _ = msg_tx.send(TcpMessage::new("sent", &bytes)).await;
                    }
                    result = stream.read(&mut buffer) => {
                        match result {
                            Ok(0) => {
                                let _ = msg_tx.send(TcpMessage::new("info", b"connection closed")).await;
                                break;
                            }
                            Ok(len) => {
                                if msg_tx.send(TcpMessage::new("received", &buffer[..len])).await.is_err() {
                                    break;
                                }
                            }
                            Err(err) => {
                                let _ = msg_tx.send(TcpMessage::new("error", err.to_string().as_bytes())).await;
                                break;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            id,
            host,
            port,
            cancel,
            outgoing: out_tx,
            messages: Some(msg_rx),
            task: Some(task),
        })
    }

    pub fn decode_payload(input: &str, is_hex: bool) -> Result<Vec<u8>> {
        if !is_hex {
            return Ok(input.as_bytes().to_vec());
        }
        let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
        if cleaned.len() % 2 != 0 {
            return Err(anyhow!("hex payload must have even length"));
        }
        (0..cleaned.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&cleaned[i..i + 2], 16).context("invalid hex payload"))
            .collect()
    }

    /// 取出消息接收端，供 IPC 层转发为事件；只能调用一次。
    pub fn take_messages(&mut self) -> Option<mpsc::Receiver<TcpMessage>> {
        self.messages.take()
    }

    pub async fn send(&self, payload: &str, is_hex: bool) -> Result<usize> {
        let bytes = Self::decode_payload(payload, is_hex)?;
        self.outgoing.send(bytes.clone()).await.context("connection closed")?;
        Ok(bytes.len())
    }

    pub async fn disconnect(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for TcpConnection {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Clone, Default)]
pub struct TcpClientRegistry {
    connections: Arc<Mutex<HashMap<String, TcpConnection>>>,
}

impl TcpClientRegistry {
    pub fn new() -> Self {
        Self { connections: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub async fn insert(&self, connection: TcpConnection) -> String {
        let id = connection.id.clone();
        self.connections.lock().await.insert(id.clone(), connection);
        id
    }

    pub async fn send(&self, id: &str, payload: &str, is_hex: bool) -> Result<usize> {
        let connections = self.connections.lock().await;
        let connection = connections.get(id).ok_or_else(|| anyhow!("connection {id} not found"))?;
        connection.send(payload, is_hex).await
    }

    pub async fn disconnect(&self, id: &str) -> bool {
        if let Some(connection) = self.connections.lock().await.remove(id) {
            connection.disconnect().await;
            true
        } else {
            false
        }
    }

    pub async fn disconnect_all(&self) {
        let connections: Vec<TcpConnection> = self.connections.lock().await.drain().map(|(_, c)| c).collect();
        for connection in connections {
            connection.disconnect().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn decodes_text_and_hex() {
        assert_eq!(TcpConnection::decode_payload("hi", false).unwrap(), b"hi".to_vec());
        assert_eq!(TcpConnection::decode_payload("68 69", true).unwrap(), b"hi".to_vec());
        assert!(TcpConnection::decode_payload("xyz", true).is_err());
    }

    #[tokio::test]
    async fn sends_and_receives_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 128];
            let len = socket.read(&mut buf).await.unwrap();
            socket.write_all(&buf[..len]).await.unwrap();
        });

        let mut connection = TcpConnection::connect("127.0.0.1", port, 1000).await.unwrap();
        let sent = connection.send("ping", false).await.unwrap();
        assert_eq!(sent, 4);
        let mut messages = connection.take_messages().unwrap();
        let message = messages.recv().await.unwrap();
        assert!(message.direction == "sent" || message.direction == "received");
        connection.disconnect().await;
    }
}
