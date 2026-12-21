//! Sanitized team configuration bundle (export / import) and diagnostics helpers.
//!
//! Mirrors the legacy `team-bundle.ts` behavior:
//! - Export never includes database passwords, MongoDB URIs, SSH private keys,
//!   TLS client key material or AI API keys.
//! - Import validates `schemaVersion === 1`, then applies connection safety
//!   labels (read-only) and basemap preferences locally.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use storage_core::{BasemapConfig, ConnectionProfile};

pub const TEAM_BUNDLE_SCHEMA_VERSION: u32 = 1;
pub const TEAM_BUNDLE_NOTE: &str =
    "已自动脱敏：不包含任何数据库密码、SSH 私钥、连接 URI 或大模型 API Key。";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSafetyLabel {
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedConnectionShare {
    pub id: String,
    pub name: String,
    pub engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safety: Option<ConnectionSafetyLabel>,
}

/// Build a single sanitized connection descriptor. Only whitelisted fields are
/// copied; password / URI / SSH / TLS secrets are structurally excluded.
pub fn sanitize_connection(profile: &ConnectionProfile) -> SanitizedConnectionShare {
    let engine = serde_json::to_value(profile.engine)
        .ok()
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| format!("{:?}", profile.engine).to_ascii_lowercase());
    let endpoint = if let Some(host) = profile.host.as_deref().filter(|h| !h.trim().is_empty()) {
        Some(match profile.port {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        })
    } else {
        profile.path.clone().filter(|p| !p.trim().is_empty())
    };
    SanitizedConnectionShare {
        id: profile.id.clone(),
        name: profile.name.clone(),
        engine,
        host: profile.host.clone().filter(|h| !h.trim().is_empty()),
        port: profile.port,
        database: profile.database.clone().filter(|d| !d.trim().is_empty()),
        user: profile.user.clone().filter(|u| !u.trim().is_empty()),
        endpoint,
        safety: Some(ConnectionSafetyLabel {
            environment: "default".into(),
            read_only: profile.read_only,
        }),
    }
}

/// Build the full sanitized team bundle (`schemaVersion: 1`).
pub fn build_team_bundle(
    connections: &[ConnectionProfile],
    basemaps: &[BasemapConfig],
    gis_templates: &[Value],
) -> Value {
    let shared: Vec<SanitizedConnectionShare> =
        connections.iter().map(sanitize_connection).collect();
    let mut safety = serde_json::Map::new();
    for conn in &shared {
        if let Some(s) = &conn.safety {
            safety.insert(
                conn.id.clone(),
                json!({
                    "environment": s.environment,
                    "readOnly": s.read_only,
                }),
            );
        }
    }
    json!({
        "schemaVersion": TEAM_BUNDLE_SCHEMA_VERSION,
        "exportedAt": Utc::now().to_rfc3339(),
        "note": TEAM_BUNDLE_NOTE,
        "connections": shared,
        "connectionSafety": Value::Object(safety),
        "basemaps": basemaps,
        "gisTemplates": gis_templates,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamBundleImport {
    pub imported_safety_count: usize,
    pub imported_basemaps: bool,
    pub connection_count: usize,
}

fn validate_basemaps(items: &[BasemapConfig]) -> Result<(), String> {
    for (idx, bm) in items.iter().enumerate() {
        if bm.name.trim().is_empty() {
            return Err(format!("底图配置第 {} 项缺少名称", idx + 1));
        }
        let u = bm.url_template.trim();
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err(format!("底图「{}」URL 模板必须以 http:// 或 https:// 开头", bm.name));
        }
        for ph in ["{z}", "{x}", "{y}"] {
            if !u.contains(ph) {
                return Err(format!("底图「{}」URL 模板缺少占位符 {ph}", bm.name));
            }
        }
        if bm.min_zoom > bm.max_zoom {
            return Err(format!("底图「{}」最小层级不能大于最大层级", bm.name));
        }
        if !(0.1..=1.0).contains(&bm.opacity) {
            return Err(format!("底图「{}」不透明度必须在 0.1–1.0 之间", bm.name));
        }
    }
    Ok(())
}

/// Parse a sanitized team bundle and apply its safety labels + basemaps locally.
/// Connection metadata (hosts/ports/users) is informational only and is not
/// imported as new connections because secrets are intentionally absent.
pub fn apply_team_bundle(
    raw_json: &str,
    connections: &mut [ConnectionProfile],
    basemaps: &mut Vec<BasemapConfig>,
) -> Result<TeamBundleImport, String> {
    let parsed: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("无效的团队配置包 JSON：{e}"))?;
    let version = parsed.get("schemaVersion").and_then(|v| v.as_u64()).unwrap_or(0);
    if version != TEAM_BUNDLE_SCHEMA_VERSION as u64 {
        return Err(format!(
            "无效的 DB Studio 团队配置包（schemaVersion 不匹配，期望 {TEAM_BUNDLE_SCHEMA_VERSION}）"
        ));
    }

    let mut imported_safety_count = 0usize;
    if let Some(map) = parsed.get("connectionSafety").and_then(|v| v.as_object()) {
        for (id, profile) in map {
            let Some(obj) = profile.as_object() else { continue; };
            let read_only = obj.get("readOnly").and_then(|v| v.as_bool()).unwrap_or(false);
            let environment = obj
                .get("environment")
                .and_then(|v| v.as_str())
                .unwrap_or("default")
                .to_string();
            if environment != "default" && environment != "prod" && environment != "staging" && environment != "dev" {
                // Unknown environment labels are normalized to default but the
                // read-only safety flag is still applied.
            }
            if let Some(conn) = connections.iter_mut().find(|c| &c.id == id) {
                conn.read_only = read_only;
                imported_safety_count += 1;
            }
        }
    }

    let mut imported_basemaps = false;
    if let Some(value) = parsed.get("basemaps").filter(|v| !v.is_null()) {
        let list: Vec<BasemapConfig> = serde_json::from_value(value.clone())
            .map_err(|e| format!("团队配置包中的底图配置无效：{e}"))?;
        validate_basemaps(&list)?;
        *basemaps = list;
        imported_basemaps = true;
    }

    let connection_count = parsed
        .get("connections")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);

    Ok(TeamBundleImport {
        imported_safety_count,
        imported_basemaps,
        connection_count,
    })
}

/// Build a sanitized diagnostics report for bug reports / ops tickets.
pub fn build_diagnostics_report(
    engine_name: &str,
    engine_version: &str,
    rayon_threads: usize,
    platform: &str,
    arch: &str,
    startup_ms: u64,
    gis_agent_enabled: bool,
    gdal_info: Value,
    connections: &[ConnectionProfile],
    recent_audit: &[Value],
) -> Value {
    let mut by_engine = serde_json::Map::new();
    for conn in connections {
        let engine = serde_json::to_value(conn.engine)
            .ok()
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_else(|| format!("{:?}", conn.engine).to_ascii_lowercase());
        let count = by_engine
            .get(&engine)
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            + 1;
        by_engine.insert(engine, json!(count));
    }
    json!({
        "generatedAt": Utc::now().to_rfc3339(),
        "engine": engine_name,
        "engineVersion": engine_version,
        "rayonThreads": rayon_threads,
        "platform": platform,
        "arch": arch,
        "startupMs": startup_ms,
        "gisAgentPluginEnabled": gis_agent_enabled,
        "gdalRuntime": gdal_info,
        "connectionSummary": {
            "total": connections.len(),
            "byEngine": Value::Object(by_engine),
        },
        "recentAuditLogs": recent_audit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage_core::DatabaseEngine;

    fn sample_profile() -> ConnectionProfile {
        let mut p = ConnectionProfile::new_sqlite("本地分析库", "F:/data/analytics.sqlite");
        p.id = "pg-prod".into();
        p.name = "Production PostGIS".into();
        p.engine = DatabaseEngine::Postgres;
        p.host = Some("10.0.0.5".into());
        p.port = Some(5432);
        p.database = Some("gis".into());
        p.user = Some("analyst".into());
        p.password = Some("super-secret-password".into());
        p.uri = Some("postgres://analyst:super-secret-password@10.0.0.5:5432/gis".into());
        p.ssh = Some(storage_core::SshTunnelConfig {
            enabled: true,
            host: "bastion.example.com".into(),
            port: 22,
            username: "ops".into(),
            private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\nsecret".into()),
            ..Default::default()
        });
        p
    }

    #[test]
    fn bundle_strips_all_secrets_and_includes_metadata() {
        let profile = sample_profile();
        let basemaps = BasemapConfig::defaults();
        let bundle = build_team_bundle(&[profile], &basemaps, &[]);
        let text = serde_json::to_string(&bundle).unwrap();
        assert!(!text.contains("super-secret-password"));
        assert!(!text.contains("PRIVATE KEY"));
        assert!(!text.contains("postgres://analyst"));
        assert_eq!(bundle["schemaVersion"], 1);
        assert_eq!(bundle["note"], TEAM_BUNDLE_NOTE);
        assert_eq!(bundle["connections"][0]["name"], "Production PostGIS");
        assert_eq!(bundle["connections"][0]["host"], "10.0.0.5");
        assert_eq!(bundle["connections"][0]["port"], 5432);
        assert_eq!(bundle["connections"][0]["engine"], "postgres");
        assert_eq!(bundle["connectionSafety"]["pg-prod"]["readOnly"], false);
        assert!(bundle["connections"][0].get("password").is_none());
        assert!(bundle["connections"][0].get("uri").is_none());
        assert!(bundle["connections"][0].get("ssh").is_none());
        assert_eq!(bundle["basemaps"].as_array().map(|a| a.len()), Some(basemaps.len()));
    }

    #[test]
    fn import_applies_safety_and_basemaps_and_rejects_bad_version() {
        let mut local = sample_profile();
        let mut basemaps = BasemapConfig::defaults();
        let bundle = json!({
            "schemaVersion": 1,
            "connections": [{ "id": "pg-prod", "name": "Production PostGIS", "engine": "postgres" }],
            "connectionSafety": {
                "pg-prod": { "environment": "prod", "readOnly": true }
            },
            "basemaps": [{
                "id": "custom",
                "name": "自定义底图",
                "urlTemplate": "https://{s}.tiles.example.com/{z}/{x}/{y}.png",
                "crs": "EPSG:3857",
                "minZoom": 2,
                "maxZoom": 18,
                "opacity": 0.6,
                "subdomains": "a,b,c",
                "enabled": true
            }]
        });
        let summary = apply_team_bundle(&bundle.to_string(), std::slice::from_mut(&mut local), &mut basemaps).unwrap();
        assert_eq!(summary.imported_safety_count, 1);
        assert!(summary.imported_basemaps);
        assert_eq!(summary.connection_count, 1);
        assert!(local.read_only);
        assert_eq!(basemaps.len(), 1);
        assert_eq!(basemaps[0].subdomains, "a,b,c");
        assert!((basemaps[0].opacity - 0.6).abs() < 1e-6);

        let bad = json!({ "schemaVersion": 99 }).to_string();
        assert!(apply_team_bundle(&bad, std::slice::from_mut(&mut local), &mut basemaps).is_err());

        let bad_basemap = json!({
            "schemaVersion": 1,
            "basemaps": [{ "id": "bad", "name": "Bad", "urlTemplate": "ftp://x", "crs": "EPSG:3857", "maxZoom": 18, "enabled": true }]
        })
        .to_string();
        assert!(apply_team_bundle(&bad_basemap, std::slice::from_mut(&mut local), &mut basemaps).is_err());
    }

    #[test]
    fn diagnostics_report_is_sanitized_and_summarizes() {
        let profile = sample_profile();
        let report = build_diagnostics_report(
            "db-studio-next",
            "0.1.0",
            8,
            "windows",
            "x86_64",
            120,
            true,
            json!({ "gdal": "3.9" }),
            &[profile],
            &[json!({ "action": "执行 SQL", "outcome": "success" })],
        );
        let text = serde_json::to_string(&report).unwrap();
        assert!(!text.contains("super-secret-password"));
        assert!(!text.contains("10.0.0.5"));
        assert_eq!(report["connectionSummary"]["total"], 1);
        assert_eq!(report["connectionSummary"]["byEngine"]["postgres"], 1);
        assert_eq!(report["recentAuditLogs"].as_array().unwrap().len(), 1);
        assert_eq!(report["gisAgentPluginEnabled"], true);
    }
}
