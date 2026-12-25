//! CIDR 子网计算（IPv4 / IPv6）。

use anyhow::{anyhow, Result};
use ipnetwork::IpNetwork;

use crate::models::SubnetInfo;

pub fn subnet_calc(cidr: &str) -> Result<SubnetInfo> {
    let network: IpNetwork = cidr.trim().parse().map_err(|err| anyhow!("invalid CIDR: {err}"))?;
    let first = network.network();
    let broadcast = network.broadcast();
    let netmask = network.mask();
    let (first_usable, last_usable, total_hosts, usable_hosts) = match network {
        IpNetwork::V4(v4) => {
            let prefix = v4.prefix();
            let total = 1u64 << (32 - prefix);
            let usable = if prefix >= 31 { 0 } else { total.saturating_sub(2) };
            let start = v4.network();
            let end = v4.broadcast();
            let start = if prefix >= 31 {
                std::net::IpAddr::V4(start)
            } else {
                std::net::IpAddr::V4(u32::from(start).saturating_add(1).into())
            };
            let end = if prefix >= 31 {
                std::net::IpAddr::V4(end)
            } else {
                std::net::IpAddr::V4(u32::from(end).saturating_sub(1).into())
            };
            (start, end, total, usable)
        }
        IpNetwork::V6(v6) => {
            let prefix = v6.prefix();
            let total_bits = 128u32 - prefix as u32;
            let total = if total_bits >= 64 { u64::MAX } else { 1u64 << total_bits };
            let usable = if prefix >= 127 { 0 } else { total.saturating_sub(2) };
            let mut start = v6.network().octets();
            start[15] = start[15].saturating_add(1);
            let mut end = v6.broadcast().octets();
            end[15] = end[15].saturating_sub(1);
            (
                std::net::IpAddr::V6(start.into()),
                std::net::IpAddr::V6(end.into()),
                total,
                usable,
            )
        }
    };

    Ok(SubnetInfo {
        cidr: network.to_string(),
        network: first.to_string(),
        netmask: netmask.to_string(),
        broadcast: broadcast.to_string(),
        first_usable: first_usable.to_string(),
        last_usable: last_usable.to_string(),
        total_hosts,
        usable_hosts,
    })
}

/// 展开 CIDR 中的 IP 列表，支持上限保护，避免超大网段耗尽内存。
pub fn expand_hosts(cidr: &str, limit: usize) -> Result<Vec<String>> {
    let network: IpNetwork = cidr.trim().parse().map_err(|err| anyhow!("invalid CIDR: {err}"))?;
    let mut hosts = Vec::new();
    for ip in network.iter().skip(1) {
        if hosts.len() >= limit {
            break;
        }
        // 跳过广播地址（仅 IPv4）
        if let IpNetwork::V4(v4) = network {
            if ip == std::net::IpAddr::V4(v4.broadcast()) && v4.prefix() < 31 {
                continue;
            }
        }
        hosts.push(ip.to_string());
    }
    Ok(hosts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_ipv4_subnet() {
        let info = subnet_calc("192.168.1.0/24").unwrap();
        assert_eq!(info.network, "192.168.1.0");
        assert_eq!(info.netmask, "255.255.255.0");
        assert_eq!(info.broadcast, "192.168.1.255");
        assert_eq!(info.first_usable, "192.168.1.1");
        assert_eq!(info.last_usable, "192.168.1.254");
        assert_eq!(info.total_hosts, 256);
        assert_eq!(info.usable_hosts, 254);
    }

    #[test]
    fn computes_small_and_ipv6_subnets() {
        let small = subnet_calc("10.0.0.0/31").unwrap();
        assert_eq!(small.usable_hosts, 0);
        let slash32 = subnet_calc("10.0.0.5/32").unwrap();
        assert_eq!(slash32.total_hosts, 1);
        assert_eq!(slash32.usable_hosts, 0);
        let v6 = subnet_calc("2001:db8::/126").unwrap();
        assert_eq!(v6.total_hosts, 4);
        assert_eq!(v6.usable_hosts, 2);
    }

    #[test]
    fn expands_hosts_with_limit() {
        let hosts = expand_hosts("192.168.1.0/30", 10).unwrap();
        assert_eq!(hosts, vec!["192.168.1.1", "192.168.1.2"]);
        let limited = expand_hosts("10.0.0.0/16", 5).unwrap();
        assert_eq!(limited.len(), 5);
    }

    #[test]
    fn rejects_invalid_cidr() {
        assert!(subnet_calc("not-a-cidr").is_err());
        assert!(expand_hosts("300.1.1.1/24", 5).is_err());
    }
}
