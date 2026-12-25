//! 本机监听端口与进程信息（需要系统权限时未知进程显示 Unknown）。

use anyhow::Result;
use netstat2::{get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo};
use sysinfo::{Pid, System};

use crate::models::LocalPort;

pub fn list_local_ports(filter: &str) -> Result<Vec<LocalPort>> {
    let flags = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
    let protocols = ProtocolFlags::TCP | ProtocolFlags::UDP;
    let sockets = get_sockets_info(flags, protocols)?;

    let mut system = System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);

    let keyword = filter.trim().to_ascii_lowercase();
    let mut results: Vec<LocalPort> = sockets
        .into_iter()
        .map(|socket| {
            let (protocol, state) = match &socket.protocol_socket_info {
                ProtocolSocketInfo::Tcp(tcp) => ("TCP".to_owned(), format!("{:?}", tcp.state)),
                ProtocolSocketInfo::Udp(_) => ("UDP".to_owned(), "Listen".to_owned()),
            };
            let pid = socket.associated_pids.first().copied();
            let process = pid
                .and_then(|pid| system.process(Pid::from_u32(pid)))
                .map(|process| process.name().to_string_lossy().into_owned())
                .unwrap_or_else(|| "Unknown".to_owned());
            LocalPort {
                protocol,
                address: socket.local_addr().to_string(),
                port: socket.local_port(),
                state,
                pid,
                process,
            }
        })
        .filter(|item| {
            keyword.is_empty()
                || item.process.to_ascii_lowercase().contains(&keyword)
                || item.port.to_string().contains(&keyword)
                || item.address.contains(&keyword)
                || item.protocol.to_ascii_lowercase().contains(&keyword)
        })
        .collect();
    results.sort_by(|a, b| a.port.cmp(&b.port).then(a.protocol.cmp(&b.protocol)));
    results.dedup_by(|a, b| {
        a.protocol == b.protocol && a.port == b.port && a.address == b.address && a.pid == b.pid
    });
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn lists_our_own_listening_port() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let ports = list_local_ports(&port.to_string()).unwrap();
        assert!(ports.iter().any(|item| item.port == port && item.protocol == "TCP"));
    }

    #[test]
    fn empty_filter_returns_results() {
        assert!(!list_local_ports("").unwrap().is_empty());
    }
}
