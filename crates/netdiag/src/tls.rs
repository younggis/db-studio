//! TLS 证书链、有效期、SAN、协议与 ALPN 探测。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring::default_provider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as RustlsError, SignatureScheme};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::{client::TlsStream, TlsConnector};
use x509_parser::extensions::{GeneralName, ParsedExtension};

use crate::models::TlsCertReport;

fn ensure_crypto_provider() {
    use std::sync::OnceLock;
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug)]
struct CaptureVerifier {
    chain: Mutex<Vec<Vec<u8>>>,
}

impl ServerCertVerifier for CaptureVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let mut chain = self.chain.lock().unwrap();
        chain.clear();
        chain.push(end_entity.as_ref().to_vec());
        for cert in intermediates {
            chain.push(cert.as_ref().to_vec());
        }
        // 诊断工具需要检查自签名/过期证书，因此这里仅采集而不拒绝。
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider().signature_verification_algorithms.supported_schemes()
    }
}

fn split_host_port(target: &str) -> (String, u16) {
    if let Some((host, port)) = target.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            return (host.trim_matches(['[', ']']).to_owned(), port);
        }
    }
    (target.trim().to_owned(), 443)
}

async fn connect_tls(
    host: &str,
    port: u16,
    timeout_ms: u64,
) -> Result<(TlsStream<TcpStream>, Arc<CaptureVerifier>)> {
    ensure_crypto_provider();
    let capture = Arc::new(CaptureVerifier { chain: Mutex::new(Vec::new()) });
    let mut config = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(capture.clone())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let connector = TlsConnector::from(Arc::new(config));
    let addr = format!("{host}:{port}");
    let stream = timeout(
        Duration::from_millis(timeout_ms.max(100)),
        TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| anyhow!("TCP connect timeout"))?
    .map_err(|err| anyhow!("TCP connect failed: {err}"))?;
    let server_name = ServerName::try_from(host.to_owned())
        .map_err(|err| anyhow!("invalid TLS server name: {err}"))?;
    let tls = timeout(
        Duration::from_millis(timeout_ms.max(100)),
        connector.connect(server_name, stream),
    )
    .await
    .map_err(|_| anyhow!("TLS handshake timeout"))?
    .map_err(|err| anyhow!("TLS handshake failed: {err}"))?;
    Ok((tls, capture))
}

pub async fn inspect_tls(target: &str, timeout_ms: u64) -> Result<TlsCertReport> {
    let (host, port) = split_host_port(target);
    let (stream, capture) = connect_tls(&host, port, timeout_ms).await?;
    let (_, connection) = stream.get_ref();
    let protocol = match connection.protocol_version() {
        Some(rustls::ProtocolVersion::TLSv1_3) => "TLS 1.3",
        Some(rustls::ProtocolVersion::TLSv1_2) => "TLS 1.2",
        Some(rustls::ProtocolVersion::TLSv1_1) => "TLS 1.1",
        Some(rustls::ProtocolVersion::TLSv1_0) => "TLS 1.0",
        _ => "Unknown",
    }
    .to_owned();
    let alpn = connection
        .alpn_protocol()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned());

    let cert_der = {
        let chain = capture.chain.lock().unwrap();
        chain
            .first()
            .cloned()
            .context("server did not provide a certificate")?
    };
    let (_, cert) = x509_parser::parse_x509_certificate(&cert_der)
        .map_err(|err| anyhow!("failed to parse X.509 certificate: {err}"))?;

    let not_after = cert.validity().not_after.timestamp();
    let days_remaining = (not_after - Utc::now().timestamp()) / 86_400;

    let mut san_domains = Vec::new();
    for extension in cert.extensions() {
        if let ParsedExtension::SubjectAlternativeName(san) = extension.parsed_extension() {
            for name in &san.general_names {
                if let GeneralName::DNSName(dns) = name {
                    san_domains.push((*dns).to_owned());
                }
            }
        }
    }

    Ok(TlsCertReport {
        subject: cert.subject().to_string(),
        issuer: cert.issuer().to_string(),
        valid_from: cert.validity().not_before.to_string(),
        valid_until: cert.validity().not_after.to_string(),
        days_remaining,
        san_domains,
        negotiated_protocol: protocol,
        alpn,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_host_and_port() {
        assert_eq!(split_host_port("example.com"), ("example.com".to_owned(), 443));
        assert_eq!(split_host_port("example.com:8443"), ("example.com".to_owned(), 8443));
        assert_eq!(split_host_port("[::1]:443"), ("::1".to_owned(), 443));
    }

    #[tokio::test]
    async fn rejects_unreachable_tls_target() {
        let result = inspect_tls("127.0.0.1:1", 200).await;
        assert!(result.is_err());
    }
}
