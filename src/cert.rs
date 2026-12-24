//! TLS certificates: those of well-known authorities are fine, as in a browser. Any other one
//! is shown to the user once, and from then on it has to stay that same one.

use anyhow::{anyhow, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::sync::Arc;

/// A certificate the user has to look at.
#[derive(Debug, Clone, PartialEq)]
pub struct CertIssue {
    pub host: String,
    /// SHA-256 of the certificate, as in `openssl x509 -fingerprint -sha256`.
    pub fingerprint: String,
    /// The one that was trusted before, if there was one.
    pub before: Option<String>,
    /// Why it isn't trusted by itself. Empty: a well-known authority vouches for it.
    pub why: String,
}

impl std::fmt::Display for CertIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.before {
            None => write!(f, "The certificate of {} isn't trusted: {} (SHA-256 {})", self.host, self.why, self.fingerprint),
            Some(old) => write!(
                f,
                "The certificate of {} has CHANGED. Someone could be intercepting the connection, or the server got a new one. Connect again to see both.\nNow: {}\nBefore: {old}",
                self.host, self.fingerprint
            ),
        }
    }
}

impl std::error::Error for CertIssue {}

/// "AB:CD:…"
pub fn fingerprint(cert: &[u8]) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, cert);
    d.as_ref().iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// What's wrong with it, for people.
fn reason(e: &rustls::Error) -> String {
    use CertificateError::*;
    match e {
        rustls::Error::InvalidCertificate(c) => match c {
            UnknownIssuer => "it's self-signed, or signed by an authority this computer doesn't know".into(),
            Expired | ExpiredContext { .. } => "it has expired".into(),
            NotValidYet | NotValidYetContext { .. } => "it isn't valid yet; is the clock right?".into(),
            NotValidForName | NotValidForNameContext { .. } => "it belongs to another server name".into(),
            Revoked => "it was revoked by the authority that signed it".into(),
            // The verifier of the system tells only this about a certificate that signs itself.
            Other(o) if o.to_string().contains("CaUsedAsEndEntity") => "it's self-signed".into(),
            BadEncoding => "it isn't a proper certificate".into(),
            o => format!("the check says “{o}”"),
        },
        e => format!("the check says “{e}”"),
    }
}

#[derive(Debug)]
struct Pinned {
    usual: Arc<dyn ServerCertVerifier>,
    host: String,
    pin: Option<String>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, more: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let fingerprint = fingerprint(cert);
        if self.pin.as_ref() == Some(&fingerprint) {
            return Ok(ServerCertVerified::assertion());
        }
        let why = match self.usual.verify_server_cert(cert, more, name, ocsp, now) {
            Ok(v) if self.pin.is_none() => return Ok(v),
            Ok(_) => String::new(),
            Err(e) => reason(&e),
        };
        let issue = CertIssue { host: self.host.clone(), fingerprint, before: self.pin.clone(), why };
        Err(rustls::Error::Other(rustls::OtherError(Arc::new(issue))))
    }

    // Whoever is on the other side has to have the private key of the certificate, also of a pinned one.
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.usual.supported_verify_schemes()
    }
}

/// TLS for one server. `pin`: the fingerprint of the certificate the user trusts.
pub fn config(host: &str, pin: Option<String>, versions: &[&'static rustls::SupportedProtocolVersion]) -> Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone()).with_protocol_versions(versions).map_err(|e| anyhow!("TLS setup failed: {e}"))?;
    let usual = rustls_platform_verifier::Verifier::new(provider).map_err(|e| anyhow!("The trusted certificates of this computer can't be read: {e}"))?;
    let check = Pinned { usual: Arc::new(usual), host: host.to_string(), pin };
    Ok(builder.dangerous().with_custom_certificate_verifier(Arc::new(check)).with_no_client_auth())
}

/// The certificate that an error is about.
pub fn issue_of(e: &anyhow::Error) -> Option<CertIssue> {
    e.chain().find_map(|c| c.downcast_ref::<CertIssue>().cloned().or_else(|| crate::net::cert_issue(c)))
}
