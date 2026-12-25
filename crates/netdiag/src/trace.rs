//! 路由追踪（封装系统 tracert / traceroute，流式逐跳输出）。

use std::process::Stdio;

use anyhow::Result;
use regex::Regex;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::models::TraceHop;

pub struct TraceHandle {
    pub cancel: CancellationToken,
    rx: Option<mpsc::Receiver<TraceHop>>,
    pub task: tokio::task::JoinHandle<()>,
}

impl TraceHandle {
    pub fn take_rx(&mut self) -> Option<mpsc::Receiver<TraceHop>> {
        self.rx.take()
    }
}

impl Drop for TraceHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

fn parse_hop(line: &str, hop: usize) -> TraceHop {
    let ip_re = Regex::new(r"(?:\d{1,3}\.){3}\d{1,3}|(?:[0-9a-fA-F]{1,4}:){2,}[0-9a-fA-F:]+").unwrap();
    let time_re = Regex::new(r"(\d+(?:\.\d+)?)\s*ms").unwrap();
    let ip = ip_re.find(line).map(|m| m.as_str().to_owned()).unwrap_or_default();
    let latency_ms = time_re
        .captures_iter(line)
        .filter_map(|caps| caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok()))
        .fold(None::<f64>, |acc, value| Some(acc.map_or(value, |min| min.min(value))));
    TraceHop { hop, ip, latency_ms, raw: line.trim_end().to_owned() }
}

fn spawn_command(host: &str, max_hops: usize) -> Result<Child> {
    let mut command = if cfg!(target_os = "windows") {
        let mut cmd = Command::new("tracert");
        cmd.args(["-d", "-h", &max_hops.to_string(), host]);
        cmd
    } else {
        let mut cmd = Command::new("traceroute");
        cmd.args(["-n", "-m", &max_hops.to_string(), host]);
        cmd
    };
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    Ok(command.spawn()?)
}

pub fn start_traceroute(host: &str, max_hops: usize) -> Result<TraceHandle> {
    let mut child = spawn_command(host, max_hops.max(1))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("tracert stdout unavailable"))?;
    let (tx, rx) = mpsc::channel(64);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        let mut hop = 0usize;
        loop {
            tokio::select! {
                _ = token.cancelled() => {
                    let _ = child.kill().await;
                    break;
                }
                line = lines.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            let first = line.trim_start().chars().next().and_then(|c| c.to_digit(10));
                            if let Some(number) = first {
                                hop = number as usize;
                            } else if !line.trim().is_empty() {
                                hop += 1;
                            }
                            if hop > 0 && !line.trim().is_empty() {
                                let parsed = parse_hop(&line, hop);
                                if tx.send(parsed).await.is_err() {
                                    let _ = child.kill().await;
                                    break;
                                }
                            }
                        }
                        _ => break,
                    }
                }
            }
        }
        let _ = child.wait().await;
    });
    Ok(TraceHandle { cancel, rx: Some(rx), task })
}

pub async fn traceroute_once(host: &str, max_hops: usize) -> Result<Vec<TraceHop>> {
    let mut handle = start_traceroute(host, max_hops)?;
    let mut rx = handle.take_rx().ok_or_else(|| anyhow::anyhow!("trace stream already consumed"))?;
    let mut hops = Vec::new();
    while let Some(hop) = rx.recv().await {
        hops.push(hop);
    }
    Ok(hops)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_and_linux_hops() {
        let windows = "  1     1 ms    <1 ms     1 ms  192.168.1.1";
        let hop = parse_hop(windows, 1);
        assert_eq!(hop.ip, "192.168.1.1");
        assert_eq!(hop.latency_ms, Some(1.0));
        let linux = " 2  10.0.0.1  1.234 ms  0.987 ms  1.001 ms";
        let hop = parse_hop(linux, 2);
        assert_eq!(hop.ip, "10.0.0.1");
        assert_eq!(hop.latency_ms, Some(0.987));
    }

    #[tokio::test]
    async fn traceroute_command_can_be_spawned() {
        let _ = start_traceroute("127.0.0.1", 3);
    }
}
