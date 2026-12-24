//! Telling a lost connection (trying again may help) from an answer nobody wants to hear.
//!
//! Decided by the type of an error, never by searching its text: messages can contain file
//! names, and a file called "reset.css" isn't a connection reset.

use std::io::ErrorKind;

/// The connection is gone, or nothing moves over it anymore.
#[derive(Debug)]
pub struct Lost(pub String);

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Lost {}

/// The username, password or key isn't right.
#[derive(Debug)]
pub struct LoginRefused(pub String);

impl std::fmt::Display for LoginRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoginRefused {}

/// The private key file needs a passphrase, or another one.
#[derive(Debug)]
pub struct KeyLocked(pub String);

impl std::fmt::Display for KeyLocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyLocked {}

pub fn is_login_error(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<LoginRefused>())
}

pub fn lost(msg: impl Into<String>) -> anyhow::Error {
    Lost(msg.into()).into()
}

/// An error with what's behind it, in plain words.
pub fn plain(e: &anyhow::Error) -> String {
    let mut out: Vec<String> = Vec::new();
    for c in e.chain() {
        let cloud = c.downcast_ref::<opendal::Error>().or_else(|| wrapped(c));
        let text = match cloud {
            Some(o) if std::error::Error::source(o).is_some() => root_cause(o),
            Some(o) => cloud_answer(o),
            None => once(&os_text(&c.to_string())),
        };
        // Many errors mention what's behind them in their own text.
        if !text.is_empty() && !out.iter().any(|o| o.contains(&text)) {
            out.push(text);
        }
        if cloud.is_some() {
            break;
        }
    }
    out.join(": ")
}

/// "Permission denied: Permission denied" is what an SFTP error says when the server's
/// message is just the name of its code.
fn once(s: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for part in s.split(": ") {
        if !out.last().is_some_and(|l| l.eq_ignore_ascii_case(part)) {
            out.push(part);
        }
    }
    out.join(": ")
}

/// What it really was, when a network library has wrapped an error several times.
pub fn root_cause(e: &(dyn std::error::Error + 'static)) -> String {
    let mut e = e;
    loop {
        let inside = e.downcast_ref::<std::io::Error>().and_then(|i| i.get_ref()).map(|i| i as &(dyn std::error::Error + 'static));
        match inside.or_else(|| e.source()) {
            Some(i) => e = i,
            None if matches!(e.downcast_ref(), Some(rustls::Error::InvalidMessage(_))) => {
                return "the server doesn't answer with TLS. Is the port right, and is the connection meant to be encrypted?".into();
            }
            None => return cause(&e.to_string()),
        }
    }
}

/// The usual reasons for not getting through, in words that help.
fn cause(s: &str) -> String {
    let l = s.to_lowercase();
    if l.contains("failed to lookup address") || l.contains("no such host") || l.contains("dns error") || l.contains("name or service not known") {
        return "there's no server with this name. Check it for typing mistakes, and whether you're online.".into();
    }
    if l.starts_with("connection refused") {
        return "nothing answers there. Check the server name and the port.".into();
    }
    os_text(s)
}

/// What a cloud service said, without the technical details of the request.
fn cloud_answer(e: &opendal::Error) -> String {
    use opendal::ErrorKind::*;
    let kind = match e.kind() {
        NotFound => "not found",
        PermissionDenied => "permission denied",
        RateLimited => "too many requests at once",
        AlreadyExists => "it exists already",
        ConditionNotMatch => "it changed in the meantime",
        Unsupported => "not supported by this server",
        _ => "",
    };
    // `S3Error { code: "AccessDenied", message: "Access Denied", … }`
    let field = |name: &str| {
        let at = e.message().find(&format!("{name}: \""))? + name.len() + 3;
        let (mut text, mut chars) = (String::new(), e.message()[at..].chars());
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => text.extend(chars.next()),
                c => text.push(c),
            }
        }
        (!text.trim().is_empty()).then(|| text.trim().to_string())
    };
    let said = match (field("message"), field("code")) {
        (Some(m), Some(c)) => format!("{m} ({c})"),
        (m, c) => match m.or(c) {
            Some(t) => t,
            // An error page, or a message of the library itself.
            None => e.message().split(['<', '\n']).next().unwrap_or("").trim().chars().take(200).collect(),
        },
    };
    match (kind, said.as_str()) {
        ("", "") => "the server gave an unknown answer".into(),
        ("", s) => s.into(),
        (k, "") => k.into(),
        (k, s) => format!("{k}: {s}"),
    }
}

/// Is this error about the connection, rather than about the file or folder?
pub fn is_connection_error(e: &anyhow::Error) -> bool {
    // A certificate that isn't trusted stops the connection too, but trying again won't help.
    if e.chain().any(|c| c.is::<rustls::Error>() || wrapped::<rustls::Error>(c).is_some()) {
        return false;
    }
    e.chain().any(is_lost)
}

/// Did the connection fail because the server's certificate isn't trusted?
pub fn untrusted_certificate(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(e);
    while let Some(c) = next {
        if let Some(rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented) = c.downcast_ref().or_else(|| wrapped(c)) {
            return true;
        }
        next = c.source();
    }
    false
}

/// A certificate the user has to look at, somewhere behind an error.
pub fn cert_issue(e: &(dyn std::error::Error + 'static)) -> Option<crate::cert::CertIssue> {
    let mut next = Some(e);
    while let Some(c) = next {
        if let Some(rustls::Error::Other(o)) = c.downcast_ref().or_else(|| wrapped(c)) {
            return o.0.downcast_ref().cloned();
        }
        next = c.source();
    }
    None
}

/// The error inside an `io::Error` (`source()` skips it), or inside one in there.
fn wrapped<'a, T: std::error::Error + 'static>(e: &'a (dyn std::error::Error + 'static)) -> Option<&'a T> {
    let inside = e.downcast_ref::<std::io::Error>()?.get_ref()?;
    inside.downcast_ref::<T>().or_else(|| wrapped(inside))
}

fn is_lost(e: &(dyn std::error::Error + 'static)) -> bool {
    if e.is::<Lost>() || wrapped::<Lost>(e).is_some() {
        return true;
    }
    if let Some(s) = e.downcast_ref::<russh_sftp::client::error::Error>().or_else(|| wrapped(e)) {
        return sftp_lost(s);
    }
    if let Some(io) = e.downcast_ref::<std::io::Error>() {
        return io_lost(io);
    }
    if let Some(s) = e.downcast_ref::<russh::Error>() {
        use russh::Error::*;
        return match s {
            Disconnect | HUP | ConnectionTimeout | KeepaliveTimeout | InactivityTimeout | SendError | Elapsed(_) => true,
            IO(io) => io_lost(io) || wrapped::<Lost>(io).is_some(), // `source()` skips it
            _ => false,
        };
    }
    if let Some(r) = e.downcast_ref::<reqwest::Error>() {
        return r.is_connect() || r.is_timeout() || (r.is_request() && !r.is_builder()) || r.is_body();
    }
    if let Some(o) = e.downcast_ref::<opendal::Error>() {
        // After its own retries it isn't called temporary anymore.
        return o.is_temporary() || o.message().contains("timeout reached");
    }
    false
}

fn io_lost(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected
            | ErrorKind::BrokenPipe
            | ErrorKind::TimedOut
            | ErrorKind::UnexpectedEof
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
    )
}

/// Connect to a server, trying all its addresses. What goes wrong is said in a way that tells
/// what to check.
pub async fn dial(host: &str, port: u16, what: &str) -> anyhow::Result<(tokio::net::TcpStream, std::net::IpAddr)> {
    use tokio::time::timeout;
    let limit = std::time::Duration::from_secs(20);
    let addrs: Vec<std::net::SocketAddr> = match timeout(limit, tokio::net::lookup_host((host, port))).await {
        Err(_) => return Err(lost(format!("Looking up “{host}” takes too long. Are you online?"))),
        Ok(Err(e)) => {
            crate::app::dbg_log(&format!("{host}: {e}"));
            return Err(lost(no_such_server(host)));
        }
        Ok(Ok(a)) => a.collect(),
    };
    let mut last = lost(no_such_server(host));
    for a in addrs {
        last = match timeout(limit, tokio::net::TcpStream::connect(a)).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok((s, a.ip()));
            }
            Err(_) => lost(format!("{host} doesn't answer on port {port}. Check the server name and the port. A firewall can also be in the way.")),
            Ok(Err(e)) => lost(match e.kind() {
                ErrorKind::ConnectionRefused => format!("{host} is there, but nothing answers on port {port}. Check the port, and whether {what} is running on the server."),
                ErrorKind::TimedOut => format!("{host} doesn't answer on port {port}. Check the server name and the port. A firewall can also be in the way."),
                ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable | ErrorKind::NetworkDown => format!("{host} can't be reached from here. Are you online?"),
                _ => format!("Can't connect to {host} on port {port}: {}", os_text(&e.to_string())),
            }),
        };
    }
    Err(last)
}

pub fn no_such_server(host: &str) -> String {
    format!("There's no server called “{host}”. Check the name for typing mistakes, and whether you're online.")
}

/// Without "(os error 111)".
fn os_text(s: &str) -> String {
    match s.rfind(" (os error ") {
        Some(i) if s.ends_with(')') => s[..i].to_string(),
        _ => s.to_string(),
    }
}

/// Everything but a clear answer means that the SFTP session is no longer usable.
fn sftp_lost(e: &russh_sftp::client::error::Error) -> bool {
    use russh_sftp::client::error::Error::*;
    use russh_sftp::protocol::StatusCode;
    match e {
        Status(s) => matches!(s.status_code, StatusCode::ConnectionLost | StatusCode::NoConnection),
        IO(_) | Timeout | UnexpectedBehavior(_) => true,
        Limited(_) | UnexpectedPacket => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};
    use russh_sftp::client::error::Error as Sftp;
    use russh_sftp::protocol::{Status, StatusCode};

    #[test]
    fn cloud_messages() {
        use opendal::{Error, ErrorKind::*};
        let e = |k, m: &str| anyhow::Error::from(Error::new(k, m).with_context("uri", "http://secret/")).context("reset.css");
        let s3 = r#"S3Error { code: "AccessDenied", message: "You \"can't\" do that", resource: "", request_id: "" }"#;
        assert_eq!(plain(&e(PermissionDenied, s3)), "reset.css: permission denied: You \"can't\" do that (AccessDenied)");
        assert_eq!(plain(&e(NotFound, "")), "reset.css: not found");
        assert_eq!(plain(&e(Unexpected, "<html>oops")), "reset.css: the server gave an unknown answer");
        assert_eq!(plain(&e(Unexpected, r#"GcsError { code: 400, message: "Bad name", errors: [] }"#)), "reset.css: Bad name");
        let refused = std::io::Error::other(std::io::Error::other("Connection refused"));
        let e: anyhow::Error = Error::new(Unexpected, "send http request").set_source(refused).into();
        assert_eq!(plain(&e.context("Could not connect")), "Could not connect: nothing answers there. Check the server name and the port.");
        assert_eq!(plain(&anyhow!("a").context("b: a")), "b: a");
        assert_eq!(plain(&anyhow!("a").context("b")), "b: a");
    }

    #[test]
    fn by_type() {
        let status = |c| Sftp::Status(Status { id: 1, status_code: c, error_message: "connection reset".into(), language_tag: "en".into() });
        let yes: Vec<anyhow::Error> = vec![
            lost("Nothing moves"),
            lost("x").context("RETR /a"),
            std::io::Error::from(ErrorKind::ConnectionReset).into(),
            std::io::Error::other(Lost("inside".into())).into(),
            std::io::Error::other(std::io::Error::other(Lost("deeper".into()))).into(),
            Sftp::Timeout.into(),
            Sftp::UnexpectedBehavior("RecvError: sender dropped".into()).into(),
            std::io::Error::from(Sftp::IO("session closed".into())).into(),
            status(StatusCode::ConnectionLost).into(),
            russh::Error::HUP.into(),
            russh::Error::IO(ErrorKind::ConnectionRefused.into()).into(),
        ];
        for e in yes {
            assert!(is_connection_error(&e), "{e:?}");
        }
        let no: Vec<anyhow::Error> = vec![
            anyhow!("550 /css/reset.css: Permission denied"),
            anyhow!("channel closed timeout eof"),
            status(StatusCode::PermissionDenied).into(),
            std::io::Error::from(status(StatusCode::Failure)).into(),
            std::io::Error::from(ErrorKind::PermissionDenied).into(),
            std::io::Error::from(ErrorKind::NotFound).into(),
            russh::Error::IO(ErrorKind::PermissionDenied.into()).into(),
        ];
        for e in no {
            assert!(!is_connection_error(&e), "{e:?}");
        }
        let r: Result<(), std::io::Error> = Err(ErrorKind::TimedOut.into());
        assert!(is_connection_error(&r.context("Listing /timeout").unwrap_err()));
    }
}
