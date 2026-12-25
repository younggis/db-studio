//! 本机网卡 IP、公网出口 IP、IP 归属地（离线库优雅降级）与 CIDR 子网计算。

use std::net::IpAddr;
use std::time::Duration;

use anyhow::Result;

use crate::cidr::subnet_calc;
use crate::models::{IpInfoReport, LocalInterface, SubnetInfo};

pub fn local_interfaces() -> Result<Vec<LocalInterface>> {
    let interfaces = if_addrs::get_if_addrs()?;
    let mut out: Vec<LocalInterface> = Vec::new();
    for interface in interfaces {
        let addresses: Vec<String> = match interface.addr {
            if_addrs::IfAddr::V4(v4) => vec![v4.ip.to_string()],
            if_addrs::IfAddr::V6(v6) => vec![v6.ip.to_string()],
        };
        if let Some(existing) = out.iter_mut().find(|item| item.name == interface.name) {
            existing.addresses.extend(addresses);
        } else {
            out.push(LocalInterface { name: interface.name, addresses });
        }
    }
    Ok(out)
}

pub async fn public_ip(timeout_ms: u64) -> (Option<String>, Option<String>) {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms.max(500)))
        .build()
    {
        Ok(client) => client,
        Err(err) => return (None, Some(format!("HTTP 客户端初始化失败: {err}"))),
    };
    for url in ["https://api.ipify.org", "https://ifconfig.me/ip"] {
        match client.get(url).send().await {
            Ok(response) if response.status().is_success() => {
                if let Ok(text) = response.text().await {
                    let trimmed = text.trim();
                    if let Ok(ip) = trimmed.parse::<IpAddr>() {
                        return (Some(ip.to_string()), None);
                    }
                }
            }
            Ok(_) | Err(_) => {}
        }
    }
    (None, Some("无法获取公网 IP（网络不可用或所有服务均未响应）".to_owned()))
}

/// 离线 IP 归属地：若未部署离线库则明确提示，不返回伪造数据。
pub fn ip_location(ip: &str) -> Option<String> {
    if ip.parse::<IpAddr>().is_err() {
        return Some("无效的 IP 地址".to_owned());
    }
    let offline_db = std::env::var_os("DBSTUDIO_IP2REGION_DB")
        .or_else(|| std::env::var_os("APIFORGE_IP2REGION_DB"));
    match offline_db {
        Some(path) => Some(format!("已配置离线库 {}，但未加载解析器", path.to_string_lossy())),
        None => Some("未配置离线 IP 库（设置 DBSTUDIO_IP2REGION_DB 后可启用）".to_owned()),
    }
}

pub async fn ip_info(timeout_ms: u64) -> IpInfoReport {
    let local = local_interfaces().unwrap_or_default();
    let (public_ip, error) = public_ip(timeout_ms).await;
    IpInfoReport {
        local_interfaces: local,
        public_ip,
        public_ip_error: error,
    }
}

pub fn subnet(cidr: &str) -> Result<SubnetInfo> {
    subnet_calc(cidr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_local_interfaces() {
        let interfaces = local_interfaces().unwrap();
        assert!(!interfaces.is_empty());
        assert!(interfaces.iter().any(|item| item.addresses.iter().any(|ip| ip.parse::<IpAddr>().is_ok())));
    }

    #[test]
    fn ip_location_degrades_gracefully() {
        assert!(ip_location("not-an-ip").unwrap().contains("无效"));
        let result = ip_location("8.8.8.8").unwrap();
        assert!(result.contains("离线") || result.contains("offline"));
    }

    #[test]
    fn subnet_helper_delegates() {
        assert_eq!(subnet("192.168.1.0/24").unwrap().usable_hosts, 254);
        assert!(subnet("bad").is_err());
    }
}
