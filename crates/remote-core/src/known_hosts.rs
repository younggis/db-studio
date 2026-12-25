//! TOFU (Trust On First Use) host key fingerprint calculation and verification.

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

use crate::error::RemoteError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyDecision {
    Trusted,
    Unknown { actual: String },
    Mismatch { expected: String, actual: String },
}

/// Computes OpenSSH-style `SHA256:<base64-no-pad>` fingerprint from raw public key wire bytes.
pub fn compute_sha256_fingerprint(public_key_bytes: &[u8]) -> String {
    let digest = Sha256::digest(public_key_bytes);
    format!("SHA256:{}", STANDARD_NO_PAD.encode(digest))
}

/// Evaluates whether a server key fingerprint should be trusted.
pub fn evaluate_host_key(
    expected: Option<&str>,
    actual: &str,
    accept_fingerprint: Option<&str>,
) -> HostKeyDecision {
    if let Some(accepted) = accept_fingerprint {
        if accepted.trim() == actual.trim() {
            return HostKeyDecision::Trusted;
        }
    }
    match expected.map(str::trim).filter(|s| !s.is_empty()) {
        None => HostKeyDecision::Unknown {
            actual: actual.to_string(),
        },
        Some(exp) if exp == actual.trim() => HostKeyDecision::Trusted,
        Some(exp) => HostKeyDecision::Mismatch {
            expected: exp.to_string(),
            actual: actual.to_string(),
        },
    }
}

pub fn decision_to_error(
    host: &str,
    port: u16,
    key_type: &str,
    decision: HostKeyDecision,
) -> Option<RemoteError> {
    match decision {
        HostKeyDecision::Trusted => None,
        HostKeyDecision::Unknown { actual } => Some(RemoteError::HostKeyMismatch {
            host: host.to_string(),
            port,
            key_type: key_type.to_string(),
            expected: None,
            actual,
        }),
        HostKeyDecision::Mismatch { expected, actual } => Some(RemoteError::HostKeyMismatch {
            host: host.to_string(),
            port,
            key_type: key_type.to_string(),
            expected: Some(expected),
            actual,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tofu_unknown_match_mismatch_and_explicit_accept() {
        let fp1 = compute_sha256_fingerprint(b"key-one");
        let fp2 = compute_sha256_fingerprint(b"key-two");
        assert!(fp1.starts_with("SHA256:"));
        assert_ne!(fp1, fp2);

        assert_eq!(
            evaluate_host_key(None, &fp1, None),
            HostKeyDecision::Unknown { actual: fp1.clone() }
        );
        assert_eq!(
            evaluate_host_key(None, &fp1, Some(&fp1)),
            HostKeyDecision::Trusted
        );
        assert_eq!(
            evaluate_host_key(Some(&fp1), &fp1, None),
            HostKeyDecision::Trusted
        );
        assert_eq!(
            evaluate_host_key(Some(&fp1), &fp2, None),
            HostKeyDecision::Mismatch {
                expected: fp1.clone(),
                actual: fp2.clone(),
            }
        );
        assert_eq!(
            evaluate_host_key(Some(&fp1), &fp2, Some(&fp2)),
            HostKeyDecision::Trusted
        );
    }
}
