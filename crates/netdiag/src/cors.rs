//! CORS 跨域预检诊断（OPTIONS）。

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::header::{HeaderMap, ACCESS_CONTROL_REQUEST_HEADERS, ACCESS_CONTROL_REQUEST_METHOD, ORIGIN};

use crate::models::CorsDiagnoseReport;

pub async fn cors_check(
    url: &str,
    origin: &str,
    method: &str,
    headers: &[String],
    timeout_ms: u64,
) -> Result<CorsDiagnoseReport> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms.max(100)))
        .danger_accept_invalid_certs(true)
        .build()
        .context("failed to build HTTP client")?;

    let mut request = client
        .request(reqwest::Method::OPTIONS, url)
        .header(ORIGIN, origin)
        .header(ACCESS_CONTROL_REQUEST_METHOD, method);
    if !headers.is_empty() {
        request = request.header(ACCESS_CONTROL_REQUEST_HEADERS, headers.join(", "));
    }

    let response = request.send().await.context("CORS preflight request failed")?;
    let response_headers: HeaderMap = response.headers().clone();
    let status = response.status().as_u16();
    Ok(judge_headers(origin, method, headers, status, &response_headers))
}

/// 供单元测试使用的纯逻辑判定，避免依赖网络。
pub fn judge_headers(
    origin: &str,
    method: &str,
    headers: &[String],
    status: u16,
    response: &HeaderMap,
) -> CorsDiagnoseReport {
    let get = |name: &str| {
        response
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let allow_origin = get("access-control-allow-origin");
    let allow_methods = get("access-control-allow-methods");
    let allow_headers = get("access-control-allow-headers");
    let allow_credentials = get("access-control-allow-credentials")
        .map(|value| value.trim().eq_ignore_ascii_case("true"));
    let mut issues = Vec::new();
    match &allow_origin {
        None => issues.push("响应缺少 Access-Control-Allow-Origin 头".to_owned()),
        Some(value) if value == "*" && allow_credentials == Some(true) => issues.push(
            "Access-Control-Allow-Origin 为 * 时不能同时设置 Access-Control-Allow-Credentials: true".to_owned(),
        ),
        Some(value) if value != "*" && !value.eq_ignore_ascii_case(origin) => issues.push(format!(
            "Access-Control-Allow-Origin ({value}) 与请求 Origin ({origin}) 不匹配"
        )),
        _ => {}
    }
    if !(200..400).contains(&status) {
        issues.push(format!("预检请求返回 HTTP {status}，期望 2xx"));
    }
    match &allow_methods {
        None => issues.push("响应缺少 Access-Control-Allow-Methods 头".to_owned()),
        Some(value)
            if !value.to_ascii_uppercase().contains(&method.to_ascii_uppercase())
                && !value.contains('*') =>
        {
            issues.push(format!(
                "Access-Control-Allow-Methods ({value}) 不包含请求方法 {method}"
            ))
        }
        _ => {}
    }
    if !headers.is_empty() {
        match &allow_headers {
            None => issues.push("请求携带自定义 Header，但响应缺少 Access-Control-Allow-Headers".to_owned()),
            Some(value) => {
                for requested in headers {
                    if !value.to_ascii_lowercase().contains(&requested.to_ascii_lowercase())
                        && !value.contains('*')
                    {
                        issues.push(format!(
                            "Access-Control-Allow-Headers ({value}) 不包含 {requested}"
                        ));
                    }
                }
            }
        }
    }
    CorsDiagnoseReport {
        allowed: issues.is_empty(),
        allow_origin,
        allow_methods,
        allow_headers,
        allow_credentials,
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderMap;

    fn headers() -> HeaderMap {
        let mut map = HeaderMap::new();
        map.insert("access-control-allow-origin", "https://app.example".parse().unwrap());
        map.insert("access-control-allow-methods", "GET, POST, OPTIONS".parse().unwrap());
        map.insert("access-control-allow-headers", "content-type, x-token".parse().unwrap());
        map.insert("access-control-allow-credentials", "true".parse().unwrap());
        map
    }

    #[test]
    fn detects_valid_preflight() {
        let report = judge_headers(
            "https://app.example",
            "POST",
            &["x-token".to_owned()],
            204,
            &headers(),
        );
        assert!(report.allowed);
        assert!(report.issues.is_empty());
        assert_eq!(report.allow_credentials, Some(true));
    }

    #[test]
    fn detects_missing_and_conflicting_headers() {
        let mut map = headers();
        map.remove("access-control-allow-origin");
        let report = judge_headers("https://app.example", "PUT", &[], 403, &map);
        assert!(!report.allowed);
        assert!(report.issues.iter().any(|i| i.contains("Allow-Origin")));
        assert!(report.issues.iter().any(|i| i.contains("HTTP 403")));
        assert!(report.issues.iter().any(|i| i.contains("PUT")));

        let mut wildcard = headers();
        wildcard.insert("access-control-allow-origin", "*".parse().unwrap());
        let report = judge_headers("https://app.example", "GET", &[], 200, &wildcard);
        assert!(!report.allowed);
        assert!(report.issues.iter().any(|i| i.contains("Credentials")));
    }
}
