//! Pure-Rust PKCS#12 (`.p12` / `.pfx`) in-memory PEM unpacker and `trust_server_cert` leaf-certificate probe.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use p12_keystore::Pkcs12Archive;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Wraps DER bytes into a standard 64-column PEM block (`-----BEGIN <label>-----`).
pub fn der_to_pem(label: &str, der: &[u8]) -> String {
    let encoded = B64.encode(der);
    let mut out = String::with_capacity(encoded.len() + 96);
    out.push_str("-----BEGIN ");
    out.push_str(label);
    out.push_str("-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
    out
}

/// Extracts all X.509 certificates from a `.p12`/`.pfx` archive into a concatenated PEM string.
pub fn extract_ca_pem_from_p12(path: &Path, password: &str) -> io::Result<String> {
    let bytes = fs::read(path)?;
    let archive = Pkcs12Archive::from_pkcs12(&bytes, password).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("PKCS#12 truststore parse failed ({}): {e}", path.display()),
        )
    })?;
    if archive.certs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("No X.509 certificates found in PKCS#12 file: {}", path.display()),
        ));
    }
    let mut pem = String::new();
    for bag in &archive.certs {
        pem.push_str(&der_to_pem("CERTIFICATE", bag.cert.as_der()));
    }
    Ok(pem)
}

/// Extracts `(cert_chain_pem, pkcs8_private_key_pem)` from a `.p12`/`.pfx` client identity bundle.
pub fn extract_client_identity_pem_from_p12(
    path: &Path,
    password: &str,
) -> io::Result<(String, String)> {
    let bytes = fs::read(path)?;
    let archive = Pkcs12Archive::from_pkcs12(&bytes, password).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("PKCS#12 keystore parse failed ({}): {e}", path.display()),
        )
    })?;
    let key_bag = archive.keys.first().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("No private key found in PKCS#12 file: {}", path.display()),
        )
    })?;
    if archive.certs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("No client certificate found in PKCS#12 file: {}", path.display()),
        ));
    }

    let key_pem = der_to_pem("PRIVATE KEY", key_bag.key.as_der());
    let mut certs_pem = String::new();
    // Place matching local_key_id leaf certificate first, followed only by intermediate CAs
    // (never include self-signed Root CAs where subject == issuer, which rustls WebPkiClientVerifier rejects as UnknownIssuer).
    if let Some(ref kid) = key_bag.local_key_id {
        for bag in &archive.certs {
            if bag.local_key_id.as_deref() == Some(kid.as_ref()) {
                certs_pem.push_str(&der_to_pem("CERTIFICATE", bag.cert.as_der()));
            }
        }
        for bag in &archive.certs {
            if bag.local_key_id.as_deref() != Some(kid.as_ref())
                && bag.cert.subject() != bag.cert.issuer()
            {
                certs_pem.push_str(&der_to_pem("CERTIFICATE", bag.cert.as_der()));
            }
        }
    } else {
        for bag in &archive.certs {
            if bag.cert.subject() != bag.cert.issuer() || archive.certs.len() == 1 {
                certs_pem.push_str(&der_to_pem("CERTIFICATE", bag.cert.as_der()));
            }
        }
    }
    if certs_pem.is_empty() {
        certs_pem.push_str(&der_to_pem("CERTIFICATE", archive.certs[0].cert.as_der()));
    }
    Ok((certs_pem, key_pem))
}

#[derive(Debug)]
struct LeafCertCaptureVerifier {
    captured: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl ServerCertVerifier for LeafCertCaptureVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if let Ok(mut guard) = self.captured.lock() {
            guard.clear();
            guard.push(end_entity.as_ref().to_vec());
            for ic in intermediates {
                guard.push(ic.as_ref().to_vec());
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Probes the remote TLS server when `trust_server_cert == true` (dev / tactical VPN self-signed mode)
/// and returns its presented X.509 certificate chain as PEM so Zenoh's TLS transport trusts it for this session.
#[allow(deprecated)]
pub fn probe_server_cert_chain_pem(host: &str, port: u16, timeout_ms: u64) -> io::Result<String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let captured: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured);

    let host_owned = host.to_string();
    let join = std::thread::spawn(move || -> io::Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        rt.block_on(async move {
            let verifier = Arc::new(LeafCertCaptureVerifier {
                captured: captured_clone,
            });
            let cfg = rustls::ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth();
            let connector = tokio_rustls::TlsConnector::from(Arc::new(cfg));
            let sname = ServerName::try_from(host_owned.clone())
                .unwrap_or_else(|_| ServerName::try_from("localhost".to_string()).unwrap());

            let addr_str = format!("{host_owned}:{port}");
            let tcp = tokio::time::timeout(
                Duration::from_millis(timeout_ms.max(1_000)),
                tokio::net::TcpStream::connect(&addr_str),
            )
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TLS probe connect timeout"))??;

            // Even if the server immediately aborts after ServerHello/Certificate because no client cert was sent in the probe,
            // `verify_server_cert` has already captured the server's X.509 chain!
            let _ = tokio::time::timeout(
                Duration::from_millis(timeout_ms.max(1_000)),
                connector.connect(sname, tcp),
            )
            .await;
            Ok(())
        })
    });

    let _ = join.join().map_err(|_| io::Error::other("TLS probe thread panicked"))?;
    let chain = captured.lock().unwrap();
    if chain.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("Unable to capture server certificate from {host}:{port}"),
        ));
    }
    let mut pem = String::new();
    for der in chain.iter() {
        pem.push_str(&der_to_pem("CERTIFICATE", der));
    }
    Ok(pem)
}
