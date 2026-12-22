//! One FTP control connection and the data connections that belong to it.
//!
//! The server's answers are read while anything else is going on, so a refusal is heard right
//! away and with its own words, and nothing is ever waited for without a time limit.

use crate::names::Names;
use crate::net::lost;
use crate::remote::NoResume;
use anyhow::{anyhow, bail, Context, Result};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

/// How long to wait for an answer.
const ANSWER: Duration = Duration::from_secs(60);
const CONNECT: Duration = Duration::from_secs(20);

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> Io for T {}

#[derive(Debug, Clone)]
pub struct Reply {
    pub code: u16,
    /// All lines, without the code.
    pub lines: Vec<String>,
}

impl Reply {
    pub fn text(&self) -> &str {
        self.lines.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("")
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.code)
    }
}

/// The server said no.
#[derive(Debug)]
pub struct Refused(pub Reply);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (the server answered {})", self.0.text().trim_end_matches('.'), self.0.code)
    }
}

impl std::error::Error for Refused {}

pub fn refused(e: &anyhow::Error) -> Option<&Reply> {
    e.chain().find_map(|c| c.downcast_ref::<Refused>()).map(|r| &r.0)
}

pub struct Tls {
    pub connector: TlsConnector,
    pub name: ServerName<'static>,
}

pub struct Conn {
    io: BufReader<Box<dyn Io>>,
    peer: IpAddr,
    tls: Option<Tls>,
    names: Arc<Names>,
    /// An answer is still to come, or was missed: this connection can't be used for anything
    /// else.
    pub broken: bool,
    epsv: bool,
}

/// A data connection.
pub struct Data {
    pub io: Box<dyn Io>,
    /// The final answer, when it came right away.
    done: Option<Reply>,
}

async fn tcp(addr: SocketAddr, what: &str) -> Result<TcpStream> {
    let s = match timeout(CONNECT, TcpStream::connect(addr)).await {
        Err(_) => return Err(lost(format!("{what} {addr} timed out"))),
        Ok(Err(e)) => return Err(lost(format!("{what} {addr} failed: {e}"))),
        Ok(Ok(s)) => s,
    };
    let _ = s.set_nodelay(true);
    Ok(s)
}

impl Conn {
    /// Connect and read the greeting. `tls`: start with TLS right away (port 990) or ask for
    /// it (AUTH TLS).
    pub async fn connect(host: &str, port: u16, tls: Option<(Tls, bool)>, names: Arc<Names>) -> Result<Conn> {
        let addrs: Vec<SocketAddr> = match timeout(CONNECT, tokio::net::lookup_host((host, port))).await {
            Err(_) => return Err(lost(format!("Looking up {host} timed out"))),
            Ok(Err(e)) => return Err(lost(format!("Could not find the server {host}: {e}"))),
            Ok(Ok(a)) => a.collect(),
        };
        let mut last = lost(format!("Could not find the server {host}"));
        let mut found = None;
        for a in addrs {
            match tcp(a, "Connecting to").await {
                Ok(s) => {
                    found = Some((s, a.ip()));
                    break;
                }
                Err(e) => last = e,
            }
        }
        let Some((s, peer)) = found else { return Err(last) };
        let implicit = matches!(&tls, Some((_, true)));
        let (tls, explicit) = match tls {
            Some((t, implicit)) => (Some(t), !implicit),
            None => (None, false),
        };
        let io: Box<dyn Io> = if implicit { handshake(tls.as_ref().unwrap(), s).await? } else { Box::new(s) };
        let mut c = Conn { io: BufReader::with_capacity(16 * 1024, io), peer, tls, names, broken: true, epsv: peer.is_ipv6() };
        let hello = loop {
            let r = c.reply(ANSWER).await?;
            if r.code != 120 {
                break r; // 120: "ready in n minutes"
            }
        };
        if !hello.ok() {
            return Err(Refused(hello).into());
        }
        if explicit {
            c.ok("AUTH TLS").await.context("This server doesn't offer encrypted FTP (FTPS)")?;
            let plain = std::mem::replace(&mut c.io, BufReader::new(Box::new(tokio::io::empty())));
            let io = handshake(c.tls.as_ref().unwrap(), plain.into_inner()).await?;
            c.io = BufReader::with_capacity(16 * 1024, io);
        }
        if c.tls.is_some() {
            let _ = c.cmd("PBSZ 0").await?;
            c.ok("PROT P").await.context("The server doesn't encrypt files")?;
        }
        Ok(c)
    }

    /// Send a command. Its answer has to be read next.
    async fn send(&mut self, line: &str) -> Result<()> {
        if line.contains(['\r', '\n', '\0']) {
            bail!("names with a line break can't be used over FTP");
        }
        let mut b = self.names.encode(line);
        b.extend(b"\r\n");
        self.broken = true;
        let io = self.io.get_mut();
        let sent = timeout(ANSWER, async {
            io.write_all(&b).await?;
            io.flush().await
        });
        match sent.await {
            Err(_) => Err(lost("The FTP server doesn't react")),
            Ok(Err(e)) => Err(lost(format!("The connection to the FTP server was lost: {e}"))),
            Ok(Ok(())) => Ok(()),
        }
    }

    async fn line(&mut self) -> Result<Vec<u8>> {
        let mut b = Vec::new();
        match (&mut self.io).take(64 * 1024).read_until(b'\n', &mut b).await {
            Err(e) => return Err(lost(format!("The connection to the FTP server was lost: {e}"))),
            Ok(0) => return Err(lost("The FTP server closed the connection")),
            Ok(_) => {}
        }
        while matches!(b.last(), Some(b'\n' | b'\r')) {
            b.pop();
        }
        Ok(b)
    }

    /// Read one answer (which can have several lines).
    pub async fn reply(&mut self, limit: Duration) -> Result<Reply> {
        let read = async {
            let first = self.line().await?;
            let code = std::str::from_utf8(first.get(..3).unwrap_or_default()).ok().and_then(|c| c.parse::<u16>().ok()).filter(|c| (100..700).contains(c));
            let Some(code) = code else { bail!("Unexpected answer from the FTP server: {}", String::from_utf8_lossy(&first)) };
            let mut lines = vec![self.names.decode(first.get(4..).unwrap_or_default())];
            if first.get(3) == Some(&b'-') {
                let end = format!("{code} ");
                loop {
                    let l = self.line().await?;
                    let last = l.starts_with(end.as_bytes()) || l == end.trim_end().as_bytes();
                    let l = if last { l.get(4..).unwrap_or_default() } else { &l };
                    if lines.len() < 10_000 {
                        lines.push(self.names.decode(l));
                    }
                    if last {
                        break;
                    }
                }
            }
            Ok(Reply { code, lines })
        };
        let r = timeout(limit, read).await.map_err(|_| lost("The FTP server doesn't answer"))??;
        if r.code == 421 {
            return Err(lost(format!("The FTP server closed the connection: {}", r.text())).context(Refused(r)));
        }
        // 1xx: the real answer is still to come.
        self.broken = r.code < 200;
        Ok(r)
    }

    /// Send a command and get the answer, whatever it is.
    pub async fn cmd(&mut self, line: &str) -> Result<Reply> {
        self.send(line).await?;
        self.reply(ANSWER).await
    }

    /// Send a command that has to succeed.
    pub async fn ok(&mut self, line: &str) -> Result<Reply> {
        let r = self.cmd(line).await?;
        if r.ok() { Ok(r) } else { Err(Refused(r).into()) }
    }

    /// Where to connect for data.
    async fn passive(&mut self) -> Result<Vec<SocketAddr>> {
        if !self.epsv {
            let r = self.cmd("PASV").await?;
            if r.code == 227 {
                let (ip, port) = parse_pasv(r.text()).ok_or_else(|| anyhow!("Unexpected answer to PASV: {}", r.text()))?;
                // Servers behind a router often tell their internal address, so try the one
                // that's known to work first.
                let mut v = vec![SocketAddr::new(self.peer, port)];
                if ip != self.peer && public(ip) {
                    v.push(SocketAddr::new(ip, port));
                }
                return Ok(v);
            }
            self.epsv = true;
        }
        let r = self.cmd("EPSV").await?;
        if r.code != 229 {
            return Err(Refused(r).into());
        }
        let port = parse_epsv(r.text()).ok_or_else(|| anyhow!("Unexpected answer to EPSV: {}", r.text()))?;
        Ok(vec![SocketAddr::new(self.peer, port)])
    }

    /// Start a command that sends or receives data: RETR, STOR, APPE, LIST or MLSD.
    pub async fn open(&mut self, command: &str, offset: u64) -> Result<Data> {
        let addrs = self.passive().await?;
        let mut data = Err(lost("no address"));
        for a in addrs {
            data = tcp(a, "The data connection to").await;
            if data.is_ok() {
                break;
            }
        }
        let data = data.context("The server's data connection can't be reached (is a firewall in the way?)")?;
        if offset > 0 && self.cmd(&format!("REST {offset}")).await?.code != 350 {
            return Err(NoResume.into());
        }
        self.send(command).await?;
        // Some servers answer first and then start TLS, others the other way around. When they
        // refuse, TLS never starts. So do both at once.
        let tls = self.tls.take();
        let res = self.answer_and_handshake(data, tls.as_ref()).await;
        self.tls = tls;
        res
    }

    async fn answer_and_handshake(&mut self, data: TcpStream, tls: Option<&Tls>) -> Result<Data> {
        let shake = async {
            match tls {
                Some(t) => handshake(t, data).await,
                None => Ok(Box::new(data) as Box<dyn Io>),
            }
        };
        let mut done = None;
        let mut io = None;
        {
            let answer = self.reply(ANSWER);
            tokio::pin!(shake, answer);
            let mut answered = false;
            while !answered || io.is_none() {
                tokio::select! {
                    biased;
                    r = &mut answer, if !answered => {
                        let r = r?;
                        match r.code {
                            100..=199 => {}
                            200..=299 => done = Some(r),
                            _ => return Err(Refused(r).into()),
                        }
                        answered = true;
                        if done.is_some() && io.is_none() {
                            // Finished already: nothing came over the data connection.
                            io = Some(Box::new(tokio::io::empty()) as Box<dyn Io>);
                        }
                    }
                    s = &mut shake, if io.is_none() => match s {
                        Ok(s) => io = Some(s),
                        // The answer tells more than a broken-off handshake.
                        Err(e) if !answered => {
                            let r = timeout(Duration::from_secs(10), &mut answer).await;
                            return Err(match r {
                                Ok(Ok(r)) if r.code >= 400 => Refused(r).into(),
                                _ => e,
                            });
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(Data { io: io.unwrap(), done })
    }

    /// The final answer after the data connection has been closed.
    pub async fn finish(&mut self, data: Data, limit: Duration) -> Result<Reply> {
        let Data { io, done } = data;
        drop(io);
        let r = match done {
            Some(r) => r,
            None => self.reply(limit).await?,
        };
        if r.ok() { Ok(r) } else { Err(Refused(r).into()) }
    }

    /// Sending or receiving failed: maybe the server has said why.
    pub async fn why(&mut self, err: anyhow::Error) -> anyhow::Error {
        match timeout(Duration::from_secs(5), self.reply(ANSWER)).await {
            Ok(Ok(r)) if (425..=426).contains(&r.code) => lost(format!("The transfer was interrupted: {}", r.text())),
            Ok(Ok(r)) if r.code >= 400 => Refused(r).into(),
            _ => err,
        }
    }

    /// Read a listing: the raw lines.
    pub async fn lines(&mut self, command: &str) -> Result<(Vec<Vec<u8>>, Reply)> {
        let mut data = self.open(command, 0).await?;
        let mut all = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match timeout(ANSWER, data.io.read(&mut buf)).await {
                Err(_) => return Err(lost("The FTP server stopped sending the listing")),
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break, // closed without goodbye
                Ok(Err(e)) => return Err(self.why(lost(format!("The connection was lost: {e}"))).await),
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => all.extend_from_slice(&buf[..n]),
            }
        }
        let r = self.finish(data, ANSWER).await?;
        let lines = all.split(|b| *b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l).to_vec()).filter(|l| !l.is_empty()).collect();
        Ok((lines, r))
    }
}

async fn handshake(t: &Tls, s: impl Io + 'static) -> Result<Box<dyn Io>> {
    match timeout(Duration::from_secs(30), t.connector.connect(t.name.clone(), s)).await {
        Err(_) => Err(lost("The TLS negotiation timed out")),
        Ok(Ok(s)) => Ok(Box::new(s)),
        Ok(Err(e)) => {
            let tls = e.get_ref().and_then(|e| e.downcast_ref::<tokio_rustls::rustls::Error>()).cloned();
            let m = e.to_string();
            Err(match tls {
                Some(t @ (tokio_rustls::rustls::Error::InvalidCertificate(_) | tokio_rustls::rustls::Error::NoCertificatesPresented)) => {
                    anyhow::Error::new(t).context(format!("The server's TLS certificate is not trusted ({m}). If you trust this server, enable “Accept untrusted certificates” under More Options."))
                }
                Some(t) => anyhow::Error::new(t).context(format!("TLS negotiation failed: {m}")),
                None => lost(format!("TLS negotiation failed: {m}")),
            })
        }
    }
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_broadcast()),
        IpAddr::V6(_) => false,
    }
}

/// "Entering Passive Mode (192,168,1,2,197,143)"
fn parse_pasv(s: &str) -> Option<(IpAddr, u16)> {
    let from = s.find(|c: char| c.is_ascii_digit())?;
    let n: Vec<u8> = s[from..].split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).take(6).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [a, b, c, d, hi, lo] = n[..] else { return None };
    Some((IpAddr::from([a, b, c, d]), u16::from(hi) * 256 + u16::from(lo)))
}

/// "Entering Extended Passive Mode (|||50571|)"
fn parse_epsv(s: &str) -> Option<u16> {
    let inside = &s[s.find('(')? + 1..s.rfind(')')?];
    let sep = inside.chars().next()?;
    inside.split(sep).filter(|x| !x.is_empty()).next_back()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_answers() {
        let ip = |a, b, c, d| IpAddr::from([a, b, c, d]);
        assert_eq!(parse_pasv("Entering Passive Mode (192,168,1,2,197,143)."), Some((ip(192, 168, 1, 2), 50575)));
        assert_eq!(parse_pasv("Entering Passive Mode 10,0,0,1,4,1"), Some((ip(10, 0, 0, 1), 1025)));
        assert_eq!(parse_pasv("Entering Passive Mode (300,1,1,1,1,1)"), None);
        assert_eq!(parse_pasv("ok"), None);
        assert_eq!(parse_epsv("Entering Extended Passive Mode (|||50571|)"), Some(50571));
        assert_eq!(parse_epsv("Entering Extended Passive Mode (!!!6446!)"), Some(6446));
        assert_eq!(parse_epsv("nonsense"), None);
    }
}
