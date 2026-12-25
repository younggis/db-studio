//! 统一网络诊断后台任务管理器（供 src-tauri 与 app-native 共享）。

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::tcp_client::TcpClientRegistry;
use crate::tcping::MonitorRegistry;
use crate::trace::TraceHandle;
#[cfg(feature = "webhook")]
use crate::webhook::WebhookHandle;

#[derive(Clone, Default)]
pub struct NetDiagManager {
    pub monitors: MonitorRegistry,
    pub scans: Arc<Mutex<HashMap<String, CancellationToken>>>,
    pub traces: Arc<Mutex<HashMap<String, TraceHandle>>>,
    pub tcp_clients: TcpClientRegistry,
    #[cfg(feature = "webhook")]
    pub webhook: Arc<Mutex<Option<WebhookHandle>>>,
}

impl NetDiagManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn register_scan(&self, id: String, cancel: CancellationToken) {
        self.scans.lock().await.insert(id, cancel);
    }

    pub async fn finish_scan(&self, id: &str) {
        self.scans.lock().await.remove(id);
    }

    pub async fn insert_trace(&self, id: String, handle: TraceHandle) {
        self.traces.lock().await.insert(id, handle);
    }

    pub async fn stop_task(&self, id: &str) -> bool {
        if let Some(cancel) = self.scans.lock().await.remove(id) {
            cancel.cancel();
            return true;
        }
        if self.traces.lock().await.remove(id).is_some() {
            return true;
        }
        if self.monitors.stop(id).await {
            return true;
        }
        self.tcp_clients.disconnect(id).await
    }

    pub async fn stop_all(&self) {
        {
            let scans: Vec<CancellationToken> =
                self.scans.lock().await.drain().map(|(_, token)| token).collect();
            for token in scans {
                token.cancel();
            }
        }
        {
            let traces: Vec<TraceHandle> =
                self.traces.lock().await.drain().map(|(_, handle)| handle).collect();
            drop(traces);
        }
        self.monitors.stop_all().await;
        self.tcp_clients.disconnect_all().await;
        #[cfg(feature = "webhook")]
        {
            let server = self.webhook.lock().await.take();
            if let Some(mut handle) = server {
                let _ = handle.stop().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stop_task_cancels_registered_scan() {
        let manager = NetDiagManager::new();
        let token = CancellationToken::new();
        manager.register_scan("scan-1".to_owned(), token.clone()).await;
        assert!(!token.is_cancelled());
        assert!(manager.stop_task("scan-1").await);
        assert!(token.is_cancelled());
        assert!(!manager.stop_task("scan-1").await);
    }

    #[tokio::test]
    async fn stop_all_cancels_all_scans() {
        let manager = NetDiagManager::new();
        let t1 = CancellationToken::new();
        let t2 = CancellationToken::new();
        manager.register_scan("a".to_owned(), t1.clone()).await;
        manager.register_scan("b".to_owned(), t2.clone()).await;
        manager.stop_all().await;
        assert!(t1.is_cancelled());
        assert!(t2.is_cancelled());
    }
}
