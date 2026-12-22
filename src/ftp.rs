//! FTP and FTPS.
//!
//! Keeps a few logged-in connections, so browsing and several transfers can go on at the
//! same time.

use crate::clock::{Clock, Zone};
use crate::ftp_conn::{refused, Conn, Refused, Tls};
use crate::ftp_list::{self, Item, Kind, Line};
use crate::limits;
use crate::model::{file_name, join_path, norm_path, parent_path, Bookmark, Protocol, RemoteEntry};
use crate::names::Names;
use crate::net::{is_connection_error, LoginRefused};
use crate::remote::{guard, Progress, SendError, Version, STALL};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls::{self, pki_types::ServerName, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

const CHUNK: usize = 256 * 1024;
/// How many connections to keep for later.
const KEEP: usize = 6;

/// What the server says it can do (FEAT).
#[derive(Debug, Clone, Copy, Default)]
struct Can {
    mlst: bool,
    mfmt: bool,
    utf8: bool,
    /// MLST can tell permissions, but has to be asked for it.
    ask_mode: bool,
}

pub struct FtpRemote {
    host: String,
    port: u16,
    user: String,
    password: String,
    /// With TLS 1.2, and for servers that only know the newer one.
    tls: Option<([ClientConfig; 2], ServerName<'static>)>,
    tls13: AtomicBool,
    names: Arc<Names>,
    can: Can,
    /// Connections that aren't being used right now.
    idle: Mutex<Vec<(Conn, Instant)>>,
    /// How many are being used.
    busy: AtomicUsize,
    freed: tokio::sync::Notify,
    clock: Mutex<Clock>,
    /// Setting dates: refused this many times in a row, or not possible at all.
    date_trouble: AtomicU8,
    /// Files can't be renamed after uploading them here.
    pub no_temp: AtomicBool,
    /// Whether LIST understands "-a" (show hidden files): 0 = not known yet, 1 = yes, 2 = no.
    list_all: AtomicU8,
    /// MLSD tells which items are links.
    tells_links: AtomicBool,
    pub home: String,
}

/// A connection in use. It goes back when it's in order, and is closed otherwise.
struct Lease<'a> {
    ftp: &'a FtpRemote,
    conn: Option<Conn>,
    /// It was idle before, so the server may have closed it.
    used_before: bool,
}

impl Deref for Lease<'_> {
    type Target = Conn;
    fn deref(&self) -> &Conn {
        self.conn.as_ref().unwrap()
    }
}

impl DerefMut for Lease<'_> {
    fn deref_mut(&mut self) -> &mut Conn {
        self.conn.as_mut().unwrap()
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take().filter(|c| !c.broken) {
            let mut idle = self.ftp.idle.lock().unwrap();
            if idle.len() < KEEP {
                idle.push((c, Instant::now()));
            }
        }
        self.ftp.busy.fetch_sub(1, Ordering::SeqCst);
        self.ftp.freed.notify_one();
    }
}

impl FtpRemote {
    pub async fn connect(bm: &Bookmark, secret: Option<&str>) -> Result<FtpRemote> {
        let anonymous = bm.username.trim().is_empty() || bm.username.trim() == "anonymous";
        let host = bm.host.trim().trim_matches(['[', ']']).to_string();
        let tls = if bm.protocol == Protocol::Ftps {
            let name = ServerName::try_from(host.clone()).map_err(|_| anyhow!("“{host}” isn't a valid server name"))?;
            // Many servers want every data connection to continue the TLS session of the
            // control connection. With TLS 1.3 a session can only be continued once.
            let config = |v| tls_config(bm.accept_invalid_certs, v);
            Some(([config(&rustls::version::TLS12)?, config(&rustls::version::TLS13)?], name))
        } else {
            None
        };
        let mut r = FtpRemote {
            port: if bm.port == 0 { 21 } else { bm.port },
            user: if anonymous { "anonymous".into() } else { bm.username.trim().to_string() },
            password: match secret {
                Some(s) if !s.is_empty() => s.to_string(),
                _ if anonymous => "anonymous@".into(),
                _ => String::new(),
            },
            host,
            tls,
            tls13: Default::default(),
            names: Default::default(),
            can: Can::default(),
            idle: Default::default(),
            busy: Default::default(),
            freed: Default::default(),
            clock: Default::default(),
            date_trouble: Default::default(),
            no_temp: Default::default(),
            list_all: Default::default(),
            tells_links: Default::default(),
            home: "/".into(),
        };
        let mut c = r.log_in().await?;
        let f = c.cmd("FEAT").await?;
        if f.ok() {
            r.can = features(&f.lines);
        }
        r.prepare(&mut c).await?;
        let pwd = c.cmd("PWD").await?;
        if let Some(home) = quoted(&pwd.lines.join("\n")).filter(|h| h.starts_with('/')) {
            r.home = home;
        }
        *r.clock.lock().unwrap() = Clock::for_server(&r.id(), &bm.timezone);
        r.idle.lock().unwrap().push((c, Instant::now()));
        Ok(r)
    }

    pub fn id(&self) -> String {
        format!("ftp://{}@{}:{}", self.user, self.host, self.port)
    }

    async fn dial(&self) -> Result<Conn> {
        loop {
            let newer = self.tls13.load(Ordering::Relaxed);
            let tls = self.tls.as_ref().map(|(c, n)| {
                let mut config = c[newer as usize].clone();
                // The data connections have to continue the session of their own control
                // connection, not one of an earlier control connection.
                config.resumption = rustls::client::Resumption::in_memory_sessions(8);
                (Tls { connector: TlsConnector::from(Arc::new(config)), name: n.clone() }, self.port == 990)
            });
            match Conn::connect(&self.host, self.port, tls, self.names.clone()).await {
                Err(e) if self.tls.is_some() && !newer && e.chain().any(|c| matches!(c.downcast_ref(), Some(rustls::Error::AlertReceived(_) | rustls::Error::PeerIncompatible(_)))) => {
                    self.tls13.store(true, Ordering::Relaxed);
                }
                r => return r,
            }
        }
    }

    async fn log_in(&self) -> Result<Conn> {
        let mut c = self.dial().await?;
        if self.password.contains(['\r', '\n']) {
            bail!("The password has a line break in it");
        }
        let mut r = c.cmd(&format!("USER {}", self.user)).await?;
        if r.code == 331 {
            r = c.cmd(&format!("PASS {}", self.password)).await?;
        }
        if r.code == 332 {
            bail!("This server asks for an “account” besides the username and password. CyberTux doesn't support that.");
        }
        if !r.ok() {
            let msg = format!("Authentication failed for {}@{}", self.user, self.host);
            return Err(anyhow::Error::from(LoginRefused(msg.clone())).context(Refused(r)).context(msg));
        }
        Ok(c)
    }

    /// Settings every connection needs.
    async fn prepare(&self, c: &mut Conn) -> Result<()> {
        if self.can.utf8 {
            c.cmd("OPTS UTF8 ON").await?;
        }
        if self.can.ask_mode {
            c.cmd("OPTS MLST type;size;modify;UNIX.mode;").await?;
        }
        c.ok("TYPE I").await?;
        Ok(())
    }

    async fn open(&self) -> Result<Conn> {
        let mut c = self.log_in().await?;
        self.prepare(&mut c).await?;
        Ok(c)
    }

    /// Get a connection: an idle one, or a new one. If the server doesn't accept more
    /// connections, wait until one is free: for a while, or with `prog` until it's stopped.
    async fn lease(&self, fresh: bool, prog: Option<&Progress>) -> Result<Lease<'_>> {
        let since = Instant::now();
        // Counts as busy from here on, also when this is given up halfway.
        self.busy.fetch_add(1, Ordering::SeqCst);
        let mut l = Lease { ftp: self, conn: None, used_before: false };
        loop {
            while !fresh {
                let Some((mut c, at)) = self.idle.lock().unwrap().pop() else { break };
                let alive = at.elapsed() < Duration::from_secs(3) || matches!(tokio::time::timeout(Duration::from_secs(10), c.cmd("NOOP")).await, Ok(Ok(_)));
                if alive {
                    (l.conn, l.used_before) = (Some(c), true);
                    return Ok(l);
                }
            }
            let e = match self.open().await {
                Ok(c) => {
                    l.conn = Some(c);
                    return Ok(l);
                }
                Err(e) => e,
            };
            // The same login worked before, so this must be about the number of connections.
            let full = refused(&e).is_some() && self.busy.load(Ordering::SeqCst) > 1;
            if !full || prog.is_none() && since.elapsed() > Duration::from_secs(30) {
                return Err(if full { e.context("The server doesn't accept more connections at the same time") } else { e });
            }
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                if prog.is_some_and(|p| p.cancelled()) {
                    bail!("Cancelled");
                }
                if tokio::time::timeout(Duration::from_millis(200), self.freed.notified()).await.is_ok() {
                    break;
                }
            }
        }
    }

    /// Run a command that has to succeed.
    async fn run(&self, line: &str) -> Result<()> {
        self.lease(false, None).await?.ok(line).await.map(|_| ())
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = norm_path(dir);
        let mut c = self.lease(false, None).await?;
        match self.list_on(&mut c, &dir).await {
            Err(e) if c.used_before && is_connection_error(&e) => {
                drop(c);
                let mut c = self.lease(true, None).await?;
                self.list_on(&mut c, &dir).await
            }
            r => r,
        }
    }

    async fn list_on(&self, c: &mut Conn, dir: &str) -> Result<Vec<RemoteEntry>> {
        // Without going there first, many servers answer for a missing folder that it's empty,
        // and split a name with spaces in two.
        c.ok(&format!("CWD {dir}")).await.with_context(|| format!("Cannot open {dir}"))?;
        let mut exact = None;
        if self.can.mlst {
            match c.lines("MLSD").await {
                Ok((lines, _)) => exact = Some(parse(&lines, ftp_list::parse_mlsd)),
                Err(e) if refused(&e).is_some_and(|r| matches!(r.code, 500 | 501 | 502 | 504)) => {}
                Err(e) => return Err(e.context(format!("Cannot list {dir}"))),
            }
        }
        // MLSD has exact dates, but often doesn't tell what's a link, or the permissions.
        let complete = |v: &[Item]| self.tells_links.load(Ordering::Relaxed) && v.iter().all(|i| i.mode.is_some() || i.kind == Kind::Link);
        if exact.as_ref().is_some_and(|r| r.as_ref().is_ok_and(|v| v.iter().any(|i| i.kind == Kind::Link))) {
            self.tells_links.store(true, Ordering::Relaxed);
        }
        let mut listed = None;
        if !matches!(&exact, Some(Ok(v)) if complete(v)) {
            let now = chrono::Utc::now().timestamp();
            match self.raw_list(c).await {
                Ok(lines) => listed = Some(parse(&lines, |l| ftp_list::parse_list(l, now))),
                Err(e) if refused(&e).is_some() && matches!(exact, Some(Ok(_))) => {}
                Err(e) => return Err(e.context(format!("Cannot list {dir}"))),
            }
        }
        let (exact, listed) = match (exact, listed) {
            (Some(Ok(e)), Some(Ok(l))) => (e, l),
            (Some(Ok(e)), _) => (e, vec![]),
            (_, Some(Ok(l))) => (vec![], l),
            (_, Some(Err(e))) | (Some(Err(e)), None) => return Err(e.context(format!("Cannot list {dir}"))),
            (None, None) => unreachable!(),
        };
        self.merge(c, dir, exact, listed).await
    }

    /// The lines of LIST, with hidden files if the server can show them.
    async fn raw_list(&self, c: &mut Conn) -> Result<Vec<Vec<u8>>> {
        let unreadable = |t: &str| t.to_ascii_lowercase().contains("failed to open directory");
        let known = self.list_all.load(Ordering::Relaxed);
        if known != 2 {
            match c.lines("LIST -a").await {
                Ok((_, r)) if unreadable(r.text()) => bail!("permission denied"),
                // The folder itself (".") is always listed.
                Ok((l, _)) if l.iter().any(|l| l.ends_with(b" .")) => {
                    self.list_all.store(1, Ordering::Relaxed);
                    return Ok(l);
                }
                Ok((l, _)) if known == 1 && l.is_empty() => bail!("the folder can't be read (permission denied?)"),
                Ok(_) => {}
                Err(e) if refused(&e).is_some() => {}
                Err(e) => return Err(e),
            }
        }
        let (l, r) = c.lines("LIST").await?;
        if unreadable(r.text()) {
            bail!("permission denied");
        }
        if known == 0 && !l.is_empty() {
            self.list_all.store(2, Ordering::Relaxed);
        }
        Ok(l)
    }

    /// Combine what MLSD and LIST told.
    async fn merge(&self, c: &mut Conn, dir: &str, exact: Vec<Item>, listed: Vec<Item>) -> Result<Vec<RemoteEntry>> {
        // LIST has the server's own time: compare it with the exact time of the same file.
        self.set_clock(c, dir, &exact, &listed).await?;
        let clock = self.clock.lock().unwrap().clone();
        let mut by_name: HashMap<Vec<u8>, Item> = listed.into_iter().map(|i| (i.name.clone(), i)).collect();
        let mut all = Vec::with_capacity(exact.len() + by_name.len());
        for mut i in exact {
            if let Some(l) = by_name.remove(&i.name) {
                i.mode = i.mode.or(l.mode);
                if l.kind == Kind::Link {
                    (i.kind, i.link_to) = (Kind::Link, l.link_to);
                }
            }
            all.push(i);
        }
        all.extend(by_name.into_values().map(|mut i| {
            i.time = i.time.map(|t| clock.listed_to_utc(t));
            i
        }));
        let mut out = Vec::with_capacity(all.len());
        for i in all {
            let name = self.names.decode(&i.name);
            let mut e = RemoteEntry {
                path: join_path(dir, &name),
                name,
                is_dir: i.kind == Kind::Dir,
                size: if i.kind == Kind::Dir { None } else { i.size },
                modified: i.time,
                permissions: i.mode,
                is_link: i.kind == Kind::Link,
                prec: i.prec,
            };
            if e.is_link {
                // Show what it points to.
                self.follow(c, &mut e).await?;
            }
            out.push(e);
        }
        Ok(out)
    }

    /// Fill in what a link points to.
    async fn follow(&self, c: &mut Conn, e: &mut RemoteEntry) -> Result<()> {
        e.is_dir = c.cmd(&format!("CWD {}", e.path)).await?.ok();
        e.size = None;
        e.permissions = None;
        if !e.is_dir {
            e.size = self.size_on(c, &e.path).await?;
            if let Some(t) = self.mdtm_on(c, &e.path).await? {
                (e.modified, e.prec) = (Some(t), 1);
            }
        }
        Ok(())
    }

    /// Work out the time zone of the times in LIST, once per session.
    async fn set_clock(&self, c: &mut Conn, dir: &str, exact: &[Item], listed: &[Item]) -> Result<()> {
        if self.clock.lock().unwrap().list.is_some() {
            return Ok(());
        }
        let files: Vec<&Item> = listed.iter().filter(|i| i.kind == Kind::File && i.prec <= 60 && i.time.is_some()).collect();
        let times: HashMap<&[u8], i64> = exact.iter().filter_map(|i| Some((&i.name[..], i.time?))).collect();
        let mut known: Vec<(i64, i64)> = files.iter().filter_map(|i| Some((i.time?, *times.get(&i.name[..])?))).collect();
        if known.is_empty() {
            // One file of the summer and one of the winter tell the most.
            let mut picked: Vec<&Item> = files.first().copied().into_iter().collect();
            let season = |i: &Item| Zone::Here.offset_at(i.time.unwrap_or(0));
            if let Some(first) = picked.first().map(|i| season(i)) {
                picked.extend(files.iter().copied().find(|i| season(i) != first));
            }
            for i in picked {
                if let Some(t) = self.mdtm_on(c, &join_path(dir, &self.names.decode(&i.name))).await? {
                    known.push((i.time.unwrap_or(0), t));
                }
            }
        }
        self.clock.lock().unwrap().compare(&known);
        Ok(())
    }

    /// Exact modification date (UTC) of a file, if the server tells.
    pub async fn mdtm(&self, path: &str) -> Result<Option<i64>> {
        let mut c = self.lease(false, None).await?;
        self.mdtm_on(&mut c, &norm_path(path)).await
    }

    async fn mdtm_on(&self, c: &mut Conn, path: &str) -> Result<Option<i64>> {
        let r = c.cmd(&format!("MDTM {path}")).await?;
        let t = if r.code == 213 { ftp_list::parse_stamp(r.text()) } else { None };
        Ok(t.map(|t| self.clock.lock().unwrap().told_to_utc(t)))
    }

    async fn size_on(&self, c: &mut Conn, path: &str) -> Result<Option<u64>> {
        let r = c.cmd(&format!("SIZE {path}")).await?;
        Ok(if r.code == 213 { r.text().trim().parse().ok() } else { None })
    }

    /// Give a file a modification date: MFMT, or the kind of MDTM that vsftpd and others
    /// accept. Returns whether that worked.
    pub async fn set_modified(&self, path: &str, t: i64) -> bool {
        const NEVER: u8 = 200;
        if !self.keeps_dates() {
            return false;
        }
        let Ok(mut c) = self.lease(false, None).await else { return false };
        let told = if self.can.mfmt { t } else { self.clock.lock().unwrap().told_from_utc(t) };
        let Some(stamp) = chrono::DateTime::from_timestamp(told, 0).map(|d| d.format("%Y%m%d%H%M%S").to_string()) else { return false };
        match c.cmd(&format!("{} {stamp} {}", if self.can.mfmt { "MFMT" } else { "MDTM" }, norm_path(path))).await {
            Ok(r) if r.ok() => {
                self.date_trouble.store(0, Ordering::Relaxed);
                return true;
            }
            // Not known here, or (MDTM) taken for a question about a file with a strange name.
            Ok(r) if matches!(r.code, 500..=504) || !self.can.mfmt => self.date_trouble.store(NEVER, Ordering::Relaxed),
            // Maybe just this file.
            Ok(_) => {
                self.date_trouble.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {}
        }
        false
    }

    pub fn keeps_dates(&self) -> bool {
        self.date_trouble.load(Ordering::Relaxed) < 5
    }

    /// Learn how the server tells the time from a file that was written just now.
    pub async fn learn_clock(&self, path: &str) {
        if self.can.mlst || self.clock.lock().unwrap().told_known {
            return;
        }
        let Ok(mut c) = self.lease(false, None).await else { return };
        let Ok(r) = c.cmd(&format!("MDTM {}", norm_path(path))).await else { return };
        if let (213, Some(t)) = (r.code, ftp_list::parse_stamp(r.text())) {
            self.clock.lock().unwrap().measured(&self.id(), t, chrono::Utc::now().timestamp());
        }
    }

    pub fn clock_known(&self) -> bool {
        self.can.mlst || self.clock.lock().unwrap().told_known
    }

    /// Find out how the server tells the time, with a file that's created just for that.
    pub async fn measure_clock(&self, dir: &str) {
        if self.clock_known() {
            return;
        }
        let place = join_path(dir, &crate::files::temp_name("clock"));
        let write = async {
            let mut c = self.lease(false, None).await?;
            let mut data = c.open(&format!("STOR {place}"), 0).await?;
            data.io.write_all(b"CyberTux").await?;
            data.io.shutdown().await?;
            c.finish(data, Duration::from_secs(30)).await
        };
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(40), write).await {
            self.learn_clock(&place).await;
            let _ = self.remove_file(&place).await;
        }
    }

    /// What's there with this exact path. Not being able to tell is an error.
    pub async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>> {
        let path = norm_path(path);
        if self.can.mlst {
            let mut c = self.lease(false, None).await?;
            let r = c.cmd(&format!("MLST {path}")).await?;
            if r.ok() {
                let item = r.lines.iter().find_map(|l| match ftp_list::parse_mlsd(l.trim_start().as_bytes()) {
                    Line::Item(i) => Some(i),
                    _ => None,
                });
                // The answer has the path instead of a name; a link is better looked up.
                if let Some(i) = item.filter(|i| i.kind != Kind::Link) {
                    return Ok(Some(RemoteEntry {
                        name: file_name(&path),
                        path,
                        is_dir: i.kind == Kind::Dir,
                        size: i.size,
                        modified: i.time,
                        permissions: i.mode,
                        is_link: false,
                        prec: i.prec,
                    }));
                }
            }
        }
        // Some servers ignore the difference between a and A: ask for just this name too.
        let there = self.list(&parent_path(&path)).await?;
        if let Some(e) = there.iter().find(|e| e.path == path) {
            return Ok(Some(e.clone()));
        }
        let low = path.to_lowercase();
        if let Some(e) = there.iter().find(|e| e.path.to_lowercase() == low) {
            if self.in_use(&path).await? {
                return Ok(Some(e.clone()));
            }
        }
        Ok(None)
    }

    /// Quick check for one name, right before something is given that name.
    pub async fn in_use(&self, path: &str) -> Result<bool> {
        let path = norm_path(path);
        let mut c = self.lease(false, None).await?;
        if self.can.mlst {
            let r = c.cmd(&format!("MLST {path}")).await?;
            if r.ok() {
                return Ok(true);
            }
            if r.code == 550 {
                return Ok(false);
            }
        }
        let r = c.cmd(&format!("SIZE {path}")).await?;
        if r.code == 213 {
            return Ok(true);
        }
        if c.cmd(&format!("CWD {path}")).await?.ok() {
            return Ok(true);
        }
        if matches!(r.code, 500..=504) {
            drop(c);
            return Ok(self.list(&parent_path(&path)).await?.iter().any(|e| e.path == path));
        }
        Ok(false)
    }

    pub async fn size(&self, path: &str) -> Result<Option<u64>> {
        let path = norm_path(path);
        {
            let mut c = self.lease(false, None).await?;
            if let Some(n) = self.size_on(&mut c, &path).await? {
                return Ok(Some(n));
            }
        }
        Ok(self.stat(&path).await?.and_then(|e| e.size))
    }

    /// The version of a file there is now.
    pub async fn version(&self, path: &str) -> Result<Option<Version>> {
        let path = norm_path(path);
        {
            let mut c = self.lease(false, None).await?;
            if let Some(size) = self.size_on(&mut c, &path).await? {
                if let Some(t) = self.mdtm_on(&mut c, &path).await? {
                    return Ok(Some(Version { size: Some(size), modified: Some(t), prec: 1, tag: String::new() }));
                }
            }
        }
        Ok(self.stat(&path).await?.filter(|e| !e.is_dir).map(|e| Version::of(&e)))
    }

    pub fn close_idle(&self) {
        self.idle.lock().unwrap().clear();
    }

    /// The real place of a linked file, as far as the server tells.
    pub async fn link_target(&self, path: &str) -> Result<Option<String>> {
        let path = norm_path(path);
        let dir = parent_path(&path);
        let mut c = self.lease(false, None).await?;
        c.ok(&format!("CWD {dir}")).await?;
        let now = chrono::Utc::now().timestamp();
        let lines = self.raw_list(&mut c).await?;
        let name = file_name(&path);
        let to = lines.iter().find_map(|l| match ftp_list::parse_list(l, now) {
            Line::Item(i) if i.kind == Kind::Link && self.names.decode(&i.name) == name => i.link_to,
            _ => None,
        });
        let Some(to) = to.map(|t| self.names.decode(&t)) else { return Ok(None) };
        let real = if to.starts_with('/') { norm_path(&to) } else { norm_path(&format!("{dir}/{to}")) };
        // Only if that's the same file as seen from here.
        let same = self.size_on(&mut c, &real).await?.is_some_and(|_| true)
            && self.size_on(&mut c, &real).await? == self.size_on(&mut c, &path).await?
            && self.mdtm_on(&mut c, &real).await? == self.mdtm_on(&mut c, &path).await?;
        Ok(same.then_some(real))
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.run(&format!("MKD {}", norm_path(path))).await
    }

    /// Rename. Most servers replace a file that has the new name.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let mut c = self.lease(false, None).await?;
        let r = c.cmd(&format!("RNFR {}", norm_path(from))).await?;
        if r.code != 350 {
            return Err(Refused(r).into());
        }
        c.ok(&format!("RNTO {}", norm_path(to))).await.map(|_| ())
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.run(&format!("DELE {}", norm_path(path))).await
    }

    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        self.run(&format!("RMD {}", norm_path(path))).await
    }

    /// Delete a folder with everything in it, without following links.
    pub async fn remove_dir_recursive(&self, path: &str) -> Result<()> {
        let path = norm_path(path);
        let real = self.real_dir(&path).await?;
        // Files first, then the folders from the deepest up.
        let mut dirs = vec![(path, real)];
        let mut i = 0;
        while i < dirs.len() {
            let (dir, real) = dirs[i].clone();
            for e in self.list(&dir).await? {
                if !e.is_dir || e.is_link {
                    self.remove_file(&e.path).await.with_context(|| format!("Cannot delete {}", e.path))?;
                    continue;
                }
                // Not every server tells that something is a link. Then the folder has
                // another path once we're in it.
                let inside = self.real_dir(&e.path).await?;
                if let (Some(r), Some(i)) = (&real, &inside) {
                    if *i != join_path(r, &e.name) {
                        bail!("{} is a link to {i}: nothing more was deleted", e.path);
                    }
                }
                dirs.push((e.path, inside));
            }
            i += 1;
        }
        for (d, _) in dirs.into_iter().rev() {
            let Err(e) = self.remove_dir(&d).await else { continue };
            // ProFTPD doesn't mention links to nothing in the precise list.
            if is_connection_error(&e) || !self.remove_unlisted(&d).await? {
                return Err(e.context(format!("Cannot delete the folder {d}")));
            }
            self.remove_dir(&d).await.with_context(|| format!("Cannot delete the folder {d}"))?;
        }
        Ok(())
    }

    /// Delete files and links that only the plain list of a folder shows. Returns whether
    /// there were any.
    async fn remove_unlisted(&self, dir: &str) -> Result<bool> {
        let lines = {
            let mut c = self.lease(false, None).await?;
            c.ok(&format!("CWD {dir}")).await.with_context(|| format!("Cannot open {dir}"))?;
            self.raw_list(&mut c).await?
        };
        let now = chrono::Utc::now().timestamp();
        let items = parse(&lines, |l| ftp_list::parse_list(l, now))?;
        let mut any = false;
        for i in items.iter().filter(|i| i.kind != Kind::Dir) {
            let path = join_path(dir, &self.names.decode(&i.name));
            self.remove_file(&path).await.with_context(|| format!("Cannot delete {path}"))?;
            any = true;
        }
        Ok(any)
    }

    /// The path the server shows for a folder once inside.
    async fn real_dir(&self, dir: &str) -> Result<Option<String>> {
        let mut c = self.lease(false, None).await?;
        c.ok(&format!("CWD {dir}")).await.with_context(|| format!("Cannot open {dir}"))?;
        let r = c.cmd("PWD").await?;
        Ok(if r.code == 257 { quoted(&r.lines.join("\n")).map(|p| norm_path(&p)) } else { None })
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        self.run(&format!("SITE CHMOD {:o} {}", mode & 0o7777, norm_path(path))).await.context("The server doesn't change permissions")
    }

    /// Receive a file from `offset` on.
    pub async fn fetch(&self, remote: &str, out: &mut tokio::fs::File, offset: u64, prog: &Progress) -> Result<()> {
        let mut c = self.lease(false, Some(prog)).await?;
        let mut data = guard(prog, STALL, c.open(&format!("RETR {}", norm_path(remote)), offset)).await?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if prog.cancelled() {
                bail!("Cancelled"); // closing the connection stops the server
            }
            let piece = limits::DOWNLOAD.piece(CHUNK);
            let read = guard(prog, STALL, async {
                match data.io.read(&mut buf[..piece]).await {
                    // Closed without a TLS goodbye. Whether it's complete, the answer tells.
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
                    r => r,
                }
            });
            let n = match read.await {
                Ok(n) => n,
                Err(e) if prog.cancelled() => return Err(e),
                Err(e) => return Err(c.why(e).await),
            };
            if n == 0 {
                break;
            }
            limits::DOWNLOAD.wait(n, prog).await;
            out.write_all(&buf[..n]).await.context("Cannot write the file")?;
            prog.add(n as u64);
        }
        guard(prog, STALL, c.finish(data, Duration::from_secs(STALL))).await?;
        Ok(())
    }

    /// Send `len` bytes of a file: as a new one, or (`offset`) to the end of what's there.
    pub async fn send(&self, file: &mut tokio::fs::File, remote: &str, offset: u64, len: u64, prog: &Progress) -> std::result::Result<(), SendError> {
        let early = |err: anyhow::Error| SendError { started: false, err };
        let mut c = self.lease(false, Some(prog)).await.map_err(early)?;
        let command = format!("{} {}", if offset > 0 { "APPE" } else { "STOR" }, norm_path(remote));
        let data = guard(prog, STALL, c.open(&command, 0)).await.map_err(early)?;
        self.send_data(&mut c, data, file, len, prog).await.map_err(|err| SendError { started: true, err })
    }

    async fn send_data(&self, c: &mut Conn, mut data: crate::ftp_conn::Data, file: &mut tokio::fs::File, len: u64, prog: &Progress) -> Result<()> {
        let mut left = len;
        let mut buf = vec![0u8; CHUNK];
        while left > 0 {
            if prog.cancelled() {
                bail!("Cancelled");
            }
            let piece = (limits::UPLOAD.piece(CHUNK) as u64).min(left) as usize;
            let n = file.read(&mut buf[..piece]).await.context("Cannot read the file")?;
            if n == 0 {
                break; // got shorter: that's noticed afterwards
            }
            limits::UPLOAD.wait(n, prog).await;
            if let Err(e) = guard(prog, STALL, data.io.write_all(&buf[..n])).await {
                return Err(if prog.cancelled() { e } else { c.why(e).await });
            }
            left -= n as u64;
            prog.add(n as u64);
        }
        // Say goodbye, then read whatever the server still sends (TLS 1.3 session tickets):
        // closing with unread data makes the kernel send a reset, and servers then lose the
        // end of the file.
        let end = guard(prog, STALL, async {
            data.io.flush().await?;
            data.io.shutdown().await
        });
        if let Err(e) = end.await {
            return Err(if prog.cancelled() { e } else { c.why(e).await });
        }
        let mut sink = [0u8; 4096];
        while let Ok(Ok(1..)) = tokio::time::timeout(Duration::from_secs(10), data.io.read(&mut sink)).await {}
        guard(prog, 600, c.finish(data, Duration::from_secs(600))).await?;
        Ok(())
    }
}

/// Parse all lines. One that isn't understood makes the listing useless: better to say so
/// than to hide a file or to show one that doesn't exist.
fn parse(lines: &[Vec<u8>], f: impl Fn(&[u8]) -> Line) -> Result<Vec<Item>> {
    let mut v = Vec::with_capacity(lines.len());
    for l in lines {
        match f(l) {
            Line::Item(i) => v.push(i),
            Line::Other => {}
            Line::Unknown => bail!("the server's list of files can't be understood: “{}”", String::from_utf8_lossy(l).trim()),
        }
    }
    Ok(v)
}

fn features(lines: &[String]) -> Can {
    let mut can = Can::default();
    for l in lines.iter().skip(1) {
        let l = l.trim();
        let (cmd, args) = l.split_once(' ').unwrap_or((l, ""));
        match cmd.to_ascii_uppercase().as_str() {
            "MLST" | "MLSD" => {
                can.mlst = true;
                can.ask_mode |= args.split(';').any(|f| f.trim().eq_ignore_ascii_case("unix.mode"));
            }
            "MFMT" => can.mfmt = true,
            "UTF8" => can.utf8 = true,
            _ => {}
        }
    }
    can
}

/// The path in `257 "/some ""dir""" is the current directory`.
fn quoted(s: &str) -> Option<String> {
    let from = s.find('"')? + 1;
    let mut out = String::new();
    let mut it = s[from..].chars().peekable();
    while let Some(c) = it.next() {
        if c == '"' && it.next_if_eq(&'"').is_none() {
            return Some(out);
        }
        out.push(c);
    }
    None
}

fn tls_config(insecure: bool, version: &'static rustls::SupportedProtocolVersion) -> Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[version])
        .map_err(|e| anyhow!("TLS setup failed: {e}"))?;
    if insecure {
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
            .with_no_client_auth());
    }
    let mut roots = RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// Certificate verifier used only when the user explicitly accepts untrusted certificates.
#[derive(Debug)]
struct AcceptAny(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(quoted("\"/home/a\" is the current directory").as_deref(), Some("/home/a"));
        assert_eq!(quoted("\"/a \"\"b\"\"\" is it").as_deref(), Some("/a \"b\""));
        assert_eq!(quoted("none"), None);
        let f = |s: &str| features(&s.lines().map(String::from).collect::<Vec<_>>());
        let c = f("Features:\n MDTM\n MLST type*;size*;modify*;unix.mode;\n UTF8\n MFMT\nEnd");
        assert!(c.mlst && c.mfmt && c.utf8 && c.ask_mode);
        let c = f("Features:\n MLST Type*;Size*;UNIX.mode*;\nEnd");
        assert!(c.mlst && !c.ask_mode && !c.utf8);
        assert!(!f("No features").mlst);
    }
}
