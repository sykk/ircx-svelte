//! Opening the TCP or TLS stream.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::WebPkiServerVerifier;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{
    CryptoProvider, verify_tls12_signature, verify_tls13_signature,
};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, DigitallySignedStruct, RootCertStore, SignatureScheme};

use crate::{Config, Error};

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Io for T {}

pub async fn open(config: &Config) -> Result<Box<dyn Io>, Error> {
    let tcp = TcpStream::connect((config.host.as_str(), config.port)).await?;
    tcp.set_nodelay(true)?;
    if !config.tls {
        return Ok(Box::new(tcp));
    }

    // Pick the provider explicitly so it doesn't matter which rustls crypto
    // features other crates in the build enable. `ring` is deprecated in
    // favour of aws-lc-rs (post-quantum key exchange); switch once we're
    // happy with aws-lc-rs's build requirements.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string()))?;

    let pinning = if config.tls_verify {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|e| Error::Tls(e.to_string()))?;
        Some(Arc::new(PinningVerifier {
            webpki,
            pin: config.tls_pin.as_ref().map(|p| p.to_ascii_lowercase()),
            rejected: Mutex::new(None),
        }))
    } else {
        None
    };
    let verifier: Arc<dyn ServerCertVerifier> = match &pinning {
        Some(v) => v.clone(),
        None => Arc::new(AcceptAnyCert(provider)),
    };
    let builder = builder
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let tls = match &config.client_cert {
        Some(path) => {
            let (certs, key) = load_client_cert(path)?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| Error::ClientCert(e.to_string()))?
        }
        None => builder.with_no_client_auth(),
    };

    let name = ServerName::try_from(config.host.clone())
        .map_err(|_| Error::InvalidServerName(config.host.clone()))?;
    match TlsConnector::from(Arc::new(tls)).connect(name, tcp).await {
        Ok(stream) => Ok(Box::new(stream)),
        Err(e) => {
            if let Some((fingerprint, reason)) =
                pinning.and_then(|p| p.rejected.lock().unwrap().take())
            {
                return Err(Error::UntrustedCert {
                    fingerprint,
                    reason,
                });
            }
            Err(Error::Tls(e.to_string()))
        }
    }
}

/// SHA-256 of a DER certificate, as lowercase hex.
pub fn fingerprint(cert: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, cert)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn load_client_cert(
    path: &std::path::Path,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), Error> {
    let pem =
        std::fs::read(path).map_err(|e| Error::ClientCert(format!("{}: {e}", path.display())))?;
    let certs: Vec<_> = CertificateDer::pem_slice_iter(&pem)
        .collect::<Result<_, _>>()
        .map_err(|e| Error::ClientCert(e.to_string()))?;
    if certs.is_empty() {
        return Err(Error::ClientCert(format!(
            "no certificate in {}",
            path.display()
        )));
    }
    let key = PrivateKeyDer::from_pem_slice(&pem)
        .map_err(|_| Error::ClientCert(format!("no private key in {}", path.display())))?;
    Ok((certs, key))
}

/// Normal web PKI verification, except that a certificate whose fingerprint
/// the user pinned is accepted. Remembers why a certificate was rejected so
/// the caller can offer to pin it.
#[derive(Debug)]
struct PinningVerifier {
    webpki: Arc<WebPkiServerVerifier>,
    pin: Option<String>,
    rejected: Mutex<Option<(String, String)>>,
}

impl ServerCertVerifier for PinningVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.webpki.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(ok) => Ok(ok),
            Err(e) => {
                let fp = fingerprint(end_entity);
                if self.pin.as_deref() == Some(fp.as_str()) {
                    return Ok(ServerCertVerified::assertion());
                }
                *self.rejected.lock().unwrap() = Some((fp, describe(&e)));
                Err(e)
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

fn describe(e: &rustls::Error) -> String {
    use rustls::CertificateError as C;
    match e {
        rustls::Error::InvalidCertificate(C::UnknownIssuer) => {
            "self-signed or unknown issuer".into()
        }
        rustls::Error::InvalidCertificate(C::Expired | C::ExpiredContext { .. }) => {
            "expired".into()
        }
        rustls::Error::InvalidCertificate(
            C::NotValidForName | C::NotValidForNameContext { .. },
        ) => "issued for a different host name".into(),
        other => other.to_string(),
    }
}

/// Accepts any certificate (for self-signed servers), but still checks that
/// the handshake is signed by the certificate's key.
#[derive(Debug)]
struct AcceptAnyCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
