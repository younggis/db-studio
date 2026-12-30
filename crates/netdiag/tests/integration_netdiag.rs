//! 离线本地回环集成测试：验证 crates/netdiag 全部核心链路（不依赖外部公网）。

use std::time::Duration;

use netdiag::{
    batch_tcping, cors_check, http_waterfall, list_local_ports, local_interfaces,
    quick_diagnose_host_port, send_request, send_sse, start_monitor, start_webhook, subnet_calc,
    tcping, udp_probe, AuthIR, BodyIR, HttpEnvironmentFile, HttpEnvVar, HttpWorkspaceStore,
    KeyValueItem, NetDiagManager, RequestIR, StoredHttpRequest, TcpConnection,
};
use std::collections::HashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;

#[tokio::test]
async fn loopback_tcping_batch_and_monitor() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let single = tcping("127.0.0.1", port, 500).await;
    assert!(single.reachable);
    assert!(single.latency_ms.is_some());

    let (tx, mut rx) = mpsc::channel(8);
    let batch = batch_tcping(
        vec![("127.0.0.1".to_owned(), port), ("127.0.0.1".to_owned(), 1)],
        2,
        300,
        Some(tx),
    )
    .await;
    assert_eq!(batch.len(), 2);
    assert!(rx.recv().await.is_some());

    let manager = NetDiagManager::new();
    let (mtx, mut mrx) = mpsc::channel(8);
    let handle = start_monitor("127.0.0.1".to_owned(), port, 500, 100, mtx);
    manager.monitors.insert("mon-1".to_owned(), handle).await;
    let tick = tokio::time::timeout(Duration::from_secs(2), mrx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(tick.reachable);
    assert!(manager.stop_task("mon-1").await);
}

#[tokio::test]
async fn loopback_http_waterfall_and_cors() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let response = if req.starts_with("OPTIONS ") {
                    if req.contains("/deny") {
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    } else {
                        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: https://db.local\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type, x-token\r\nAccess-Control-Allow-Credentials: true\r\nConnection: close\r\n\r\n"
                    }
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });

    let waterfall = http_waterfall(&format!("http://127.0.0.1:{port}/health"), 2000)
        .await
        .unwrap();
    assert_eq!(waterfall.status_code, 200);
    assert!(waterfall.total_ms >= 0.0);
    assert!(waterfall.ttfb_ms >= 0.0);

    let ok_cors = cors_check(
        &format!("http://127.0.0.1:{port}/api"),
        "https://db.local",
        "POST",
        &["x-token".to_owned()],
        2000,
    )
    .await
    .unwrap();
    assert!(ok_cors.allowed);

    let deny_cors = cors_check(
        &format!("http://127.0.0.1:{port}/deny"),
        "https://db.local",
        "DELETE",
        &[],
        2000,
    )
    .await
    .unwrap();
    assert!(!deny_cors.allowed);
    assert!(!deny_cors.issues.is_empty());
}

#[tokio::test]
async fn loopback_udp_and_tcp_client() {
    let udp_server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let udp_addr = udp_server.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        if let Ok((len, peer)) = udp_server.recv_from(&mut buf).await {
            let _ = udp_server.send_to(&buf[..len], peer).await;
        }
    });
    let udp = udp_probe(&udp_addr.to_string(), "64 62", true, 1000)
        .await
        .unwrap();
    assert_eq!(udp.reply.as_deref(), Some("db"));
    assert_eq!(udp.reply_hex.as_deref(), Some("64 62"));

    let tcp_server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tcp_port = tcp_server.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = tcp_server.accept().await {
            let mut buf = [0u8; 1024];
            if let Ok(len) = socket.read(&mut buf).await {
                let _ = socket.write_all(&buf[..len]).await;
            }
        }
    });
    let mut conn = TcpConnection::connect("127.0.0.1", tcp_port, 1000)
        .await
        .unwrap();
    let mut rx = conn.take_messages().unwrap();
    assert_eq!(conn.send("hello", false).await.unwrap(), 5);
    let first = rx.recv().await.unwrap();
    assert!(first.direction == "sent" || first.direction == "received");
    conn.disconnect().await;
}

#[tokio::test]
async fn loopback_webhook_lifecycle_and_local_ports() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut wh = start_webhook(port, 200, r#"{"echo":true}"#.to_owned())
        .await
        .unwrap();
    let ports = list_local_ports(&port.to_string()).unwrap();
    assert!(ports.iter().any(|p| p.port == port && p.protocol == "TCP"));

    let resp = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/hook?env=test"))
        .body("payload")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(wh.records().len(), 1);
    assert_eq!(wh.records()[0].body, "payload");

    wh.stop().await.unwrap();
    assert!(!wh.status().running);

    // 端口应已释放，可立即重新绑定。
    let rebound_listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("webhook port should be released after stop()");

    let ifaces = local_interfaces().unwrap();
    assert!(!ifaces.is_empty());
    let sub = subnet_calc("10.1.0.0/24").unwrap();
    assert_eq!(sub.usable_hosts, 254);

    let diag_port = rebound_listener.local_addr().unwrap().port();
    let report = quick_diagnose_host_port("127.0.0.1", diag_port, 500)
        .await
        .unwrap();
    assert!(report.tcp_check.reachable);
    drop(rebound_listener);
}

#[tokio::test]
async fn loopback_http_debugger_full_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = req.lines().next().unwrap_or("");

                let resp_bytes = if first_line.starts_with("GET /mvt") {
                    let body = vec![0x1a, 0x05, 0x08, 0x01, 0x00, 0xfe, 0xff];
                    let mut out = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.mapbox-vector-tile\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    out.extend_from_slice(&body);
                    out
                } else if first_line.starts_with("GET /events") {
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: tick\ndata: {\"n\":1}\n\n".to_vec()
                } else {
                    let body = format!(r#"{{"line":"{first_line}","has_auth":{}}}"#, req.to_ascii_lowercase().contains("authorization: bearer t-ok"));
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: sid=xyz; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .into_bytes()
                };
                let _ = socket.write_all(&resp_bytes).await;
            });
        }
    });

    // 1. Variable interpolation + Bearer Auth + Query + Cookies
    let mut env_file = HttpEnvironmentFile::default();
    env_file.environments[0].variables.push(HttpEnvVar {
        key: "BASE".into(),
        value: format!("http://127.0.0.1:{port}"),
        secret: false,
    });
    env_file.environments[0].variables.push(HttpEnvVar {
        key: "TOK".into(),
        value: "t-ok".into(),
        secret: true,
    });
    let env_map: HashMap<String, String> = env_file.active_map();

    let mut ir = RequestIR::default();
    ir.name = "Echo".into();
    ir.method = "POST".into();
    ir.url = "{{BASE}}/echo".into();
    ir.query.push(KeyValueItem::new("q", "hello", true));
    ir.auth = AuthIR::Bearer {
        token: "{{TOK}}".into(),
    };
    ir.body = BodyIR::Json(r#"{"a":1}"#.into());

    let snap = send_request(&ir, &env_map).await;
    assert_eq!(snap.status, 200);
    assert!(!snap.is_binary);
    assert!(snap.body.contains("POST /echo?q=hello"));
    assert!(snap.body.contains(r#""has_auth":true"#));
    assert!(snap.cookies.iter().any(|c| c.key == "sid" && c.value == "xyz"));

    // 2. Binary MVT safe decoding & hex preview
    let mut mvt_ir = RequestIR::default();
    mvt_ir.url = format!("http://127.0.0.1:{port}/mvt");
    let mvt_snap = send_request(&mvt_ir, &env_map).await;
    assert_eq!(mvt_snap.status, 200);
    assert!(mvt_snap.is_binary);
    assert!(mvt_snap.body_hex_preview.as_deref().unwrap().contains("1a 05 08 01"));

    // 3. SSE streaming
    let mut sse_ir = RequestIR::default();
    sse_ir.url = format!("http://127.0.0.1:{port}/events");
    let mut sse = send_sse(&sse_ir, &env_map).await.unwrap();
    let ev = sse.events.recv().await.unwrap();
    assert_eq!(ev.event.as_deref(), Some("tick"));
    assert_eq!(ev.data, r#"{"n":1}"#);

    // 4. Persistence store roundtrip
    let dir = std::env::temp_dir().join(format!("dbstudio-http-it-{}", uuid::Uuid::new_v4()));
    let store = HttpWorkspaceStore::open(&dir).unwrap();
    store.save_environments(&env_file).unwrap();
    store
        .upsert_request(StoredHttpRequest {
            id: ir.id.clone(),
            folder_id: String::new(),
            name: ir.name.clone(),
            ir_json: serde_json::to_string(&ir).unwrap(),
        })
        .unwrap();
    store.append_history(snap).unwrap();
    let loaded = store.load_snapshot();
    assert_eq!(loaded.collection.requests.len(), 1);
    assert_eq!(loaded.history.len(), 1);
    assert_eq!(loaded.environments.environments[0].variables.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
