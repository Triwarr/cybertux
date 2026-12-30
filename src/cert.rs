//! TLS certificates: those of well-known authorities are fine, as in a browser. Any other one
//! is shown to the user once, and from then on it has to stay that same one.

use anyhow::{anyhow, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::sync::Arc;

/// What can be wrong with the dates of a certificate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trouble {
    Expired,
    /// It isn't valid yet. Often that's the clock of this computer.
    Early,
    Unreadable,
}

impl Trouble {
    const ALL: [Trouble; 3] = [Trouble::Expired, Trouble::Early, Trouble::Unreadable];

    /// As it's kept with the bookmark.
    pub fn word(self) -> &'static str {
        match self {
            Trouble::Expired => "expired",
            Trouble::Early => "early",
            Trouble::Unreadable => "no-dates",
        }
    }

    pub fn from_word(w: &str) -> Option<Trouble> {
        Trouble::ALL.into_iter().find(|t| t.word() == w)
    }
}

/// The certificate the user trusts for a server.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub fingerprint: String,
    /// He also accepted this about its dates, and nothing else: who agreed because the clock was
    /// wrong, still hears about it when the certificate expires.
    pub despite: Option<Trouble>,
}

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
    /// What's wrong with its dates.
    pub trouble: Option<Trouble>,
}

impl CertIssue {
    /// It's the one that was trusted, but its time is over.
    pub fn only_date(&self) -> bool {
        self.trouble.is_some() && self.before.as_ref() == Some(&self.fingerprint)
    }

    /// What to remember when the user trusts it.
    pub fn pin(&self) -> Pin {
        Pin { fingerprint: self.fingerprint.clone(), despite: self.trouble }
    }
}

impl std::fmt::Display for CertIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.before {
            None => write!(f, "The certificate of {} isn't trusted: {} (SHA-256 {})", self.host, self.why, self.fingerprint),
            Some(_) if self.only_date() => write!(f, "The certificate of {} is no longer good: {}. Connect again to decide what to do.", self.host, self.why),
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

/// One element of DER: its tag, what's in it, and what comes after it.
fn der(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&n, b) = b.split_first()?;
    let (len, b) = match n {
        0..=0x7f => (n as usize, b),
        0x81..=0x84 => {
            let (l, b) = b.split_at_checked(n as usize & 0x7f)?;
            (l.iter().fold(0, |a, x| a << 8 | *x as usize), b)
        }
        _ => return None,
    };
    let (inside, after) = b.split_at_checked(len)?;
    Some((tag, inside, after))
}

fn time(tag: u8, b: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(b).ok()?;
    let full = match tag {
        // UTCTime has two digits for the year: 50 is 1950, 49 is 2049.
        0x17 => format!("{}{s}", if s.get(..2)?.parse::<u8>().ok()? < 50 { "20" } else { "19" }),
        0x18 => s.to_string(),
        _ => return None,
    };
    chrono::NaiveDateTime::parse_from_str(&full, "%Y%m%d%H%M%SZ").ok().map(|t| t.and_utc().timestamp())
}

/// From when until when a certificate is valid (RFC 5280), in seconds since 1970.
fn dates(cert: &[u8]) -> Option<(i64, i64)> {
    let (_, cert, _) = der(cert)?;
    let (_, tbs, _) = der(cert)?;
    // The version may be missing. Then: serial number, algorithm, who signed it, the dates.
    let mut rest = match der(tbs)? {
        (0xA0, _, after) => after,
        _ => tbs,
    };
    for _ in 0..3 {
        rest = der(rest)?.2;
    }
    let (_, both, _) = der(rest).filter(|d| d.0 == 0x30)?;
    let (t1, from, more) = der(both)?;
    let (t2, until, _) = der(more)?;
    Some((time(t1, from)?, time(t2, until)?))
}

/// What's wrong with the dates of a certificate, if anything.
fn date_trouble(cert: &[u8], now: i64) -> Option<(Trouble, String)> {
    let day = |t: i64| chrono::DateTime::from_timestamp(t, 0).map_or("an unknown day".into(), |d| d.format("%-d %B %Y").to_string());
    match dates(cert) {
        None => Some((Trouble::Unreadable, "it can't be read until when it's valid".into())),
        Some((_, until)) if now > until => Some((Trouble::Expired, format!("it expired on {}", day(until)))),
        Some((from, _)) if now < from => Some((Trouble::Early, format!("it isn't valid until {}; is the clock of this computer right?", day(from)))),
        Some(_) => None,
    }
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

fn about_dates(e: &rustls::Error) -> bool {
    use CertificateError::*;
    matches!(e, rustls::Error::InvalidCertificate(Expired | ExpiredContext { .. } | NotValidYet | NotValidYetContext { .. }))
}

/// An error that the window turns into a question.
fn asked(issue: CertIssue) -> rustls::Error {
    rustls::Error::Other(rustls::OtherError(Arc::new(issue)))
}

#[derive(Debug)]
struct Pinned {
    usual: Arc<dyn ServerCertVerifier>,
    host: String,
    pin: Option<Pin>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, more: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let fingerprint = fingerprint(cert);
        let late = date_trouble(cert, now.as_secs() as i64);
        let before = self.pin.as_ref().map(|p| p.fingerprint.clone());
        if let Some(pin) = self.pin.as_ref().filter(|p| p.fingerprint == fingerprint) {
            // The user knows this one. But a certificate is for a limited time, and so is his trust in it.
            return match late.filter(|(t, _)| pin.despite != Some(*t)) {
                None => Ok(ServerCertVerified::assertion()),
                Some((t, why)) => Err(asked(CertIssue { host: self.host.clone(), fingerprint, before, why, trouble: Some(t) })),
            };
        }
        let trouble = late.as_ref().map(|l| l.0);
        let why = match self.usual.verify_server_cert(cert, more, name, ocsp, now) {
            Ok(v) if self.pin.is_none() => return Ok(v),
            Ok(_) => String::new(),
            // The usual check only tells the first thing that's wrong. Would it have been good in its time?
            Err(e) => match (late.map(|l| l.1), dates(cert)) {
                (Some(late), Some((from, until))) => {
                    let then = UnixTime::since_unix_epoch(std::time::Duration::from_secs((from + (until - from) / 2).max(0) as u64));
                    match self.usual.verify_server_cert(cert, more, name, ocsp, then) {
                        Err(e) if !about_dates(&e) => format!("{}, and {late}", reason(&e)),
                        _ => late,
                    }
                }
                (Some(late), None) => late,
                (None, _) => reason(&e),
            },
        };
        let issue = CertIssue { host: self.host.clone(), fingerprint, before, why, trouble };
        Err(asked(issue))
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

/// TLS for one server. `pin`: the certificate the user trusts.
pub fn config(host: &str, pin: Option<Pin>, versions: &[&'static rustls::SupportedProtocolVersion]) -> Result<ClientConfig> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    // Made with openssl. The private key is gone.
    /// 1 January 2020 until 31 December 2099 (written with four digits, as after 2049).
    const GOOD: &str = "MIIBUDCB+KADAgECAgEBMAoGCCqGSM49BAMCMBIxEDAOBgNVBAMMB25hcy5sYW4wIBcNMjAwMTAxMDAwMDAwWhgPMjA5OTEyMzEyMzU5NTlaMBIxEDAOBgNVBAMMB25hcy5sYW4wWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAATbpxmvcllmVdmJ0bfCxG4Zgbb5TrmWYN2FuahcHF6Yl9AwPdkcF5V9R3tGz5uMBg7/cNMIF0GwamnHlwXndD56oz0wOzAaBgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEwHQYDVR0OBBYEFFbWFUrn+IgIlSbisv8luSZMOrKlMAoGCCqGSM49BAMCA0cAMEQCIFNO1azyXDR1QIB0dXfe8Cl80QZjy63eo/d6piZGb6u/AiA1weuF768M6YCEkoNsjDMoUZ3fUG+MVgtREWsa8cCRgg==";
    /// Until 3 March 2021.
    const OLD: &str = "MIIBUDCB9qADAgECAgECMAoGCCqGSM49BAMCMBIxEDAOBgNVBAMMB25hcy5sYW4wHhcNMjAwMTAxMDAwMDAwWhcNMjEwMzAzMTIwMDAwWjASMRAwDgYDVQQDDAduYXMubGFuMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE26cZr3JZZlXZidG3wsRuGYG2+U65lmDdhbmoXBxemJfQMD3ZHBeVfUd7Rs+bjAYO/3DTCBdBsGppx5cF53Q+eqM9MDswGgYDVR0RBBMwEYIJbG9jYWxob3N0hwR/AAABMB0GA1UdDgQWBBRW1hVK5/iICJUm4rL/JbkmTDqypTAKBggqhkjOPQQDAgNJADBGAiEA3fPS5r6DtJuiT6pJwu4qtM31+iUPgHhL13MSaJrrwbACIQCopb84WVcvQ+J6n0htQJBa9IApCwNGmpU37U9p88wFcA==";
    /// From 1 January 2090.
    const EARLY: &str = "MIIBUzCB+qADAgECAgEDMAoGCCqGSM49BAMCMBIxEDAOBgNVBAMMB25hcy5sYW4wIhgPMjA5MDAxMDEwMDAwMDBaGA8yMDk5MTIzMTIzNTk1OVowEjEQMA4GA1UEAwwHbmFzLmxhbjBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABNunGa9yWWZV2YnRt8LEbhmBtvlOuZZg3YW5qFwcXpiX0DA92RwXlX1He0bPm4wGDv9w0wgXQbBqaceXBed0PnqjPTA7MBoGA1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAAATAdBgNVHQ4EFgQUVtYVSuf4iAiVJuKy/yW5Jkw6sqUwCgYIKoZIzj0EAwIDSAAwRQIgXkrepQlJ95fwSG/94IPk7aHdI4OLSKiyjY6sGYcEMQ0CIQCNiAwvz7n1P8ixDXh0KL9ir8wIDAARnsAOfFRN000LRA==";
    /// Version 1: without the number of the version in it.
    const V1: &str = "MIIBHjCBxQIUBcarpW+5ApyzydfF+oOGgZ+6TNswCgYIKoZIzj0EAwIwEjEQMA4GA1UEAwwHbmFzLmxhbjAeFw0yNjEyMzAxNDA4NTFaFw0zNTAzMTgxNDA4NTFaMBIxEDAOBgNVBAMMB25hcy5sYW4wWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAATbpxmvcllmVdmJ0bfCxG4Zgbb5TrmWYN2FuahcHF6Yl9AwPdkcF5V9R3tGz5uMBg7/cNMIF0GwamnHlwXndD56MAoGCCqGSM49BAMCA0gAMEUCIBs7rs5XV5gxSy2aBetq/d7VAjKATOaeOsmBnfNiBiP0AiEAkh4ksI7JR0xnt2JxuvGMzNG4URyZgW3SV0lE6TSQ0nc=";

    /// 1 January 2027.
    const NOW: i64 = 1_798_761_600;

    fn raw(s: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD.decode(s).unwrap()
    }

    #[test]
    fn reads_the_dates() {
        assert_eq!(dates(&raw(GOOD)), Some((1_577_836_800, 4_102_444_799)));
        assert_eq!(dates(&raw(OLD)), Some((1_577_836_800, 1_614_772_800)));
        let (from, until) = dates(&raw(V1)).unwrap();
        assert_eq!(until - from, 3000 * 86400);
        assert_eq!(date_trouble(&raw(GOOD), NOW), None);
        assert_eq!(date_trouble(&raw(OLD), NOW).unwrap(), (Trouble::Expired, "it expired on 3 March 2021".to_string()));
        assert!(date_trouble(&raw(EARLY), NOW).unwrap().1.starts_with("it isn't valid until 1 January 2090"));
        // Not a certificate, or half of one: never good, and no panic.
        let whole = raw(GOOD);
        assert!(date_trouble(b"hello", NOW).is_some());
        for n in 0..whole.len() {
            assert_eq!(dates(&whole[..n]), None);
        }
        let mut odd = whole.clone();
        for i in 0..odd.len() {
            odd[i] ^= 0xff;
            let _ = date_trouble(&odd, NOW);
            odd[i] ^= 0xff;
        }
    }

    fn ask(cert: &str, pin: Option<Pin>) -> Result<(), CertIssue> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let usual = Arc::new(rustls_platform_verifier::Verifier::new(provider).unwrap());
        let der = CertificateDer::from(raw(cert));
        let now = UnixTime::since_unix_epoch(std::time::Duration::from_secs(NOW as u64));
        let r = Pinned { usual, host: "nas.lan".into(), pin }.verify_server_cert(&der, &[], &ServerName::try_from("nas.lan").unwrap(), &[], now);
        match r {
            Ok(_) => Ok(()),
            Err(rustls::Error::Other(o)) => Err(o.0.downcast_ref::<CertIssue>().unwrap().clone()),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn a_trusted_one_has_to_be_in_date_too() {
        // The first time: always a question, that also tells about the date.
        let i = ask(GOOD, None).unwrap_err();
        assert!(i.before.is_none() && i.trouble.is_none() && !i.why.is_empty());
        assert_eq!(ask(GOOD, Some(i.pin())), Ok(()));
        let i = ask(OLD, None).unwrap_err();
        assert!(i.trouble == Some(Trouble::Expired) && i.why.ends_with(", and it expired on 3 March 2021"), "{}", i.why);
        // Accepted with its date: fine from then on. Trusted when it was still valid: asked again.
        assert_eq!(ask(OLD, Some(i.pin())), Ok(()));
        for c in [OLD, EARLY] {
            let pin = Pin { fingerprint: fingerprint(&raw(c)), despite: None };
            let i = ask(c, Some(pin)).unwrap_err();
            assert!(i.only_date() && i.to_string().contains("no longer good"), "{i}");
        }
        // Accepted because the clock was wrong: that's all it's about.
        let early = |c| Some(Pin { fingerprint: fingerprint(&raw(c)), despite: Some(Trouble::Early) });
        assert_eq!(ask(EARLY, early(EARLY)), Ok(()));
        assert_eq!(ask(GOOD, early(GOOD)), Ok(()));
        assert_eq!(ask(OLD, early(OLD)).unwrap_err().trouble, Some(Trouble::Expired));
        // Accepting the date is only about that one certificate.
        let i = ask(GOOD, Some(Pin { fingerprint: fingerprint(&raw(OLD)), despite: Some(Trouble::Expired) })).unwrap_err();
        assert!(!i.only_date() && i.before.is_some() && i.to_string().contains("CHANGED"));
    }

    #[test]
    fn kept_with_the_bookmark() {
        let mut b = crate::model::Bookmark { host: "NAS.lan".into(), port: 21, ..Default::default() };
        // As 0.10 wrote it.
        b.cert = "nas.lan:21 AB:CD".into();
        assert_eq!(b.pinned_cert(), Some(Pin { fingerprint: "AB:CD".into(), despite: None }));
        for despite in [None, Some(Trouble::Expired), Some(Trouble::Early), Some(Trouble::Unreadable)] {
            let p = Pin { fingerprint: "12:34".into(), despite };
            b.pin_cert(&p);
            assert_eq!(b.pinned_cert(), Some(p));
        }
        // 0.10.2 didn't write down what was accepted: ask once more.
        b.cert = "nas.lan:21 AB:CD any-date".into();
        assert_eq!(b.pinned_cert(), Some(Pin { fingerprint: "AB:CD".into(), despite: None }));
        b.host = "other.lan".into();
        assert_eq!(b.pinned_cert(), None);
    }
}
