//! Tauri IPC commands.
//!
//! Each command mirrors one channel of the Electron preload bridge. The
//! bodies start in Rust only when their behavior is small and testable;
//! larger units stay on the Node side until rust-anything records and gates
//! their port.

use serde::Serialize;

/// Basic identity the renderer asks for on boot, mirroring the compiled
/// shell's expectations.
#[derive(Serialize)]
pub struct AppInfo {
    pub version: String,
    pub platform: String,
    pub engine: String,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        #[cfg(target_os = "windows")]
        platform: "win32".to_string(),
        #[cfg(target_os = "macos")]
        platform: "darwin".to_string(),
        #[cfg(all(unix, not(target_os = "macos")))]
        platform: "linux".to_string(),
        engine: "tauri".to_string(),
    }
}

/// TLS modes a connection profile may carry.
///
/// Mirrors `TlsMode` in `@db-studio/shared`; the object flows over IPC as a
/// plain string so the renderer contract does not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    Disable,
    Require,
    VerifyCa,
    VerifyFull,
}

impl TlsMode {
    fn parse(value: Option<&str>) -> Option<TlsMode> {
        match value? {
            "disable" => Some(TlsMode::Disable),
            "require" => Some(TlsMode::Require),
            "verify-ca" => Some(TlsMode::VerifyCa),
            "verify-full" => Some(TlsMode::VerifyFull),
            _ => None,
        }
    }
}

/// Resolves the effective TLS mode for a saved profile.
///
/// Profiles saved before the TLS mode existed carry only the boolean `ssl`
/// flag: `ssl: true` meant "encrypt, do not verify", which is exactly the
/// `require` mode. This is the same mapping the Electron main process
/// applies, kept byte-for-byte in sync so a profile resolves identically in
/// both shells.
#[tauri::command]
pub fn tls_mode_for_profile(
    tls_mode: Option<String>,
    ssl: Option<bool>,
) -> Option<TlsMode> {
    TlsMode::parse(tls_mode.as_deref()).or_else(|| match ssl {
        Some(true) => Some(TlsMode::Require),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_tls_mode_wins() {
        assert_eq!(
            tls_mode_for_profile(Some("verify-full".into()), Some(true)),
            Some(TlsMode::VerifyFull)
        );
    }

    #[test]
    fn legacy_ssl_boolean_maps_to_require() {
        assert_eq!(tls_mode_for_profile(None, Some(true)), Some(TlsMode::Require));
        assert_eq!(tls_mode_for_profile(None, Some(false)), None);
        assert_eq!(tls_mode_for_profile(None, None), None);
    }

    #[test]
    fn unknown_mode_is_rejected() {
        assert_eq!(tls_mode_for_profile(Some("nonsense".into()), None), None);
    }

    #[test]
    fn every_mode_parses() {
        for value in ["disable", "require", "verify-ca", "verify-full"] {
            assert_eq!(TlsMode::parse(Some(value)), TlsMode::parse(Some(value)));
            assert!(TlsMode::parse(Some(value)).is_some());
        }
    }
}
