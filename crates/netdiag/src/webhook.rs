//! 本地 Webhook Echo Server：接收所有入站请求并记录，返回可配置固定响应。

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, State};
use axum::http::{Request, Response};
use axum::routing::any;
use axum::Router;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::models::{WebhookRecord, WebhookStatus};

#[derive(Clone)]
struct WebhookState {
    records: Arc<Mutex<Vec<WebhookRecord>>>,
    events: mpsc::Sender<WebhookRecord>,
    status_code: u16,
    body: String,
}

async fn catch_all(
    State(state): State<WebhookState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    request: Request<Body>,
) -> Response<Body> {
    let method = request.method().to_string();
    let uri = request.uri().clone();
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value.to_str().ok().map(|value| (name.as_str().to_owned(), value.to_owned()))
        })
        .collect();
    let (_parts, body) = request.into_parts();
    let bytes = to_bytes(body, 5 * 1024 * 1024).await.unwrap_or_default();
    let body_text = String::from_utf8_lossy(&bytes).into_owned();

    let record = WebhookRecord {
        id: Uuid::new_v4().to_string(),
        timestamp: chrono::Utc::now().timestamp(),
        method,
        path: uri.path().to_owned(),
        query: uri.query().unwrap_or("").to_owned(),
        headers,
        body: body_text,
        remote_addr: remote.to_string(),
    };
    {
        let mut records = state.records.lock().unwrap();
        records.push(record.clone());
        if records.len() > 1000 {
            records.remove(0);
        }
    }
    let _ = state.events.try_send(record);

    Response::builder()
        .status(state.status_code)
        .header("content-type", "application/json")
        .body(Body::from(state.body.clone()))
        .unwrap_or_else(|_| Response::new(Body::from(state.body.clone())))
}

pub struct WebhookHandle {
    port: u16,
    status_code: u16,
    body: String,
    records: Arc<Mutex<Vec<WebhookRecord>>>,
    pub events: Option<mpsc::Receiver<WebhookRecord>>,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl WebhookHandle {
    pub fn status(&self) -> WebhookStatus {
        WebhookStatus {
            running: self.task.as_ref().map(|task| !task.is_finished()).unwrap_or(false),
            port: self.port,
            status_code: self.status_code,
            body: self.body.clone(),
            records: self.records.lock().unwrap().clone(),
        }
    }

    pub fn records(&self) -> Vec<WebhookRecord> {
        self.records.lock().unwrap().clone()
    }

    pub fn clear(&self) {
        self.records.lock().unwrap().clear();
    }

    pub async fn stop(&mut self) -> Result<()> {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        Ok(())
    }
}

impl Drop for WebhookHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// 默认仅绑定 `127.0.0.1`。
pub async fn start_webhook(port: u16, status_code: u16, body: String) -> Result<WebhookHandle> {
    start_webhook_on("127.0.0.1", port, status_code, body).await
}

pub async fn start_webhook_on(
    bind_addr: &str,
    port: u16,
    status_code: u16,
    body: String,
) -> Result<WebhookHandle> {
    let listener = tokio::net::TcpListener::bind((bind_addr, port))
        .await
        .with_context(|| format!("failed to bind webhook {bind_addr}:{port}"))?;
    let (event_tx, event_rx) = mpsc::channel(256);
    let state = WebhookState {
        records: Arc::new(Mutex::new(Vec::new())),
        events: event_tx,
        status_code,
        body: body.clone(),
    };
    let app = Router::new().fallback(any(catch_all)).with_state(state.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await
        .ok();
    });
    Ok(WebhookHandle {
        port,
        status_code,
        body,
        records: state.records,
        events: Some(event_rx),
        shutdown: Some(shutdown_tx),
        task: Some(task),
    })
}

/// CLI/UI 共用的轻量状态快照（便于 JSON 输出）。
#[derive(Debug, Serialize)]
pub struct WebhookView {
    pub status: WebhookStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn receives_and_echoes_webhook() {
        let port = find_free_port();
        let mut handle = start_webhook(port, 201, r#"{"ok":true}"#.to_owned())
            .await
            .unwrap();

        let client = reqwest::Client::new();
        let response = client
            .post(format!("http://127.0.0.1:{port}/callback?x=1"))
            .header("X-Test", "dbstudio")
            .body("hello webhook")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        assert_eq!(response.text().await.unwrap(), r#"{"ok":true}"#);

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let records = handle.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].method, "POST");
        assert_eq!(records[0].path, "/callback");
        assert_eq!(records[0].query, "x=1");
        assert_eq!(records[0].body, "hello webhook");
        assert!(records[0].headers.iter().any(|(k, v)| k == "x-test" && v == "dbstudio"));

        handle.clear();
        assert!(handle.records().is_empty());
        handle.stop().await.unwrap();
        assert!(!handle.status().running);
    }

    fn find_free_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }
}
