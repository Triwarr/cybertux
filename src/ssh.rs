//! Reaching an SSH server and logging in: directly or through other servers (jump hosts), with
//! what ~/.ssh/config says about it, and becoming root there with sudo.

use crate::known_hosts::{self, Verdict};
use crate::model::{Bookmark, SshAuth};
use crate::net::{is_connection_error, lost, KeyLocked, LoginRefused};
use crate::sftp::{expand_tilde, HostKeyIssue};
use crate::ssh_config::{self, HostConfig};
use anyhow::{anyhow, bail, Context, Result};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::ChannelMsg;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

// ------------------------------------------------------------------ other passwords

/// A password besides the one of the bookmark.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Extra {
    /// For a server on the way: `user@host:port`.
    Jump(String),
    /// For sudo: `user@host`.
    Sudo(String),
}

impl Extra {
    fn key(&self) -> String {
        match self {
            Extra::Jump(s) => format!("jump:{s}"),
            Extra::Sudo(s) => format!("sudo:{s}"),
        }
    }

    /// Where it's kept in the system keyring.
    pub fn id(&self) -> uuid::Uuid {
        let h = ring::digest::digest(&ring::digest::SHA256, self.key().as_bytes());
        uuid::Uuid::from_bytes(h.as_ref()[..16].try_into().unwrap())
    }
}

static GIVEN: Mutex<Option<HashMap<Extra, String>>> = Mutex::new(None);

/// Use this password from now on.
pub fn give(what: &Extra, password: String) {
    GIVEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(what.clone(), password);
}

fn forget(what: &Extra) {
    GIVEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().remove(what);
}

/// The one that was typed before, or that's kept in the keyring.
async fn given(what: &Extra) -> Option<String> {
    if let Some(p) = GIVEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|g| g.get(what).cloned()) {
        return Some(p);
    }
    let id = what.id();
    tokio::task::spawn_blocking(move || crate::store::get_secret(id)).await.ok().flatten()
}

/// Another password has to be entered first.
#[derive(Debug, Clone)]
pub struct NeedsPassword {
    pub what: Extra,
    /// The last one wasn't right.
    pub wrong: bool,
}

impl std::fmt::Display for NeedsPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let wrong = if self.wrong { "Login failed. " } else { "" };
        match &self.what {
            Extra::Jump(s) => write!(f, "{wrong}Password for {s}, the server in between"),
            Extra::Sudo(s) => write!(f, "{wrong}Password that sudo asks {s} for, to work as root"),
        }
    }
}

impl std::error::Error for NeedsPassword {}

// ------------------------------------------------------------------ host keys

pub struct Handler {
    /// As it's called in known_hosts.
    host: String,
    port: u16,
    /// When set, accept exactly this key (user just approved it).
    trusted: Option<PublicKey>,
    issue: Arc<Mutex<Option<HostKeyIssue>>>,
    /// Why it's not to be trusted at all.
    refused: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Handler {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, server: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key = match server {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        if let Some(t) = &self.trusted {
            if *t == key {
                return Ok(true);
            }
        }
        if let PublicKeyOrCertificate::Certificate(c) = server {
            if let Some(ok) = known_hosts::check_certificate(&self.host, self.port, c) {
                let Err(e) = ok else { return Ok(true) };
                *self.refused.lock().unwrap() = Some(e.to_string());
                return Ok(false);
            }
        }
        let changed = match known_hosts::check(&self.host, self.port, &key) {
            Verdict::Known => return Ok(true),
            Verdict::Revoked => {
                *self.refused.lock().unwrap() = Some(format!("The key of {} is marked as revoked in known_hosts: it's no longer to be trusted.", self.host));
                return Ok(false);
            }
            Verdict::Changed => true,
            Verdict::Unknown => false,
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let (host, port) = (self.host.clone(), self.port);
        *self.issue.lock().unwrap() = Some(if changed {
            HostKeyIssue::Changed { before: known_hosts::before(&host, port), host, port, fingerprint, key }
        } else {
            HostKeyIssue::Unknown { host, port, fingerprint, key }
        });
        Ok(false)
    }
}

// ------------------------------------------------------------------ getting there

/// A server that's logged in to, with everything the connection goes through.
pub struct Line {
    pub handle: Handle<Handler>,
    /// Servers in between. The connection ends when these are dropped.
    pub hops: Vec<Handle<Handler>>,
    /// The program of a ProxyCommand.
    pub child: Option<tokio::process::Child>,
    pub user: String,
}

/// Where to go, as the user gave it.
struct Target {
    host: String,
    /// None: what the configuration says, or 22.
    port: Option<u16>,
    user: String,
    /// Servers to go through ("a,b"). None: what the configuration says.
    jump: Option<String>,
}

/// How long one server may take to answer.
const CONNECT: Duration = Duration::from_secs(20);

/// Connected, but not logged in yet.
struct Reached {
    handle: Handle<Handler>,
    hops: Vec<Handle<Handler>>,
    child: Option<tokio::process::Child>,
    conf: HostConfig,
    host: String,
    port: u16,
    user: String,
}

fn reach(t: Target, trusted: Option<PublicKey>, depth: usize) -> Pin<Box<dyn Future<Output = Result<Reached>> + Send>> {
    Box::pin(async move {
        if depth > 6 {
            bail!("The jump hosts in ~/.ssh/config lead back to each other");
        }
        let (name, user) = (t.host.clone(), t.user.clone());
        let conf = tokio::task::spawn_blocking(move || ssh_config::lookup(&name, &user)).await?;
        let host = conf.host_name.clone().unwrap_or_else(|| t.host.clone());
        let port = t.port.or(conf.port).unwrap_or(22);
        let user = [Some(t.user.clone()), conf.user.clone()].into_iter().flatten().find(|u| !u.is_empty()).unwrap_or_else(ssh_config::me);
        let jump = match &t.jump {
            Some(j) => Some(j.trim().to_string()).filter(|j| !j.is_empty() && !j.eq_ignore_ascii_case("none")),
            None => conf.proxy_jump.clone(),
        };
        let (mut hops, mut child) = (Vec::new(), None);
        let stream: Box<dyn Io> = if let Some(j) = jump {
            // The last one connects to the server; it's reached through those before it.
            let (before, last) = match j.rsplit_once(',') {
                Some((b, l)) => (Some(b.to_string()), l.to_string()),
                None => (None, j.clone()),
            };
            let (u, h, p) = ssh_config::parse_hop(&last).ok_or_else(|| anyhow!("“{last}” isn't a jump host. Use user@server or user@server:port"))?;
            let hop = through(Target { host: h.clone(), port: p, user: u, jump: before }, depth + 1).await?;
            let channel = match tokio::time::timeout(CONNECT, hop.handle.channel_open_direct_tcpip(host.clone(), port as u32, "127.0.0.1", 0)).await {
                Err(_) => return Err(lost(format!("{h}, the server in between, gets no answer from {host} on port {port}"))),
                Ok(Err(e)) if hop.handle.is_closed() => return Err(lost(format!("The connection to {h}, the server in between, was lost: {e}"))),
                Ok(Err(e)) => bail!("{h}, the server in between, can't connect to {host} on port {port} ({e})"),
                Ok(Ok(c)) => c,
            };
            hops = hop.hops;
            hops.push(hop.handle);
            child = hop.child;
            Box::new(channel.into_stream())
        } else if let Some(cmd) = &conf.proxy_command {
            let mut c = if cfg!(windows) { tokio::process::Command::new("cmd") } else { tokio::process::Command::new("/bin/sh") };
            c.arg(if cfg!(windows) { "/C" } else { "-c" }).arg(if cfg!(windows) { cmd.clone() } else { format!("exec {cmd}") });
            #[cfg(windows)]
            c.creation_flags(0x0800_0000); // no console window
            c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
            let mut p = c.spawn().map_err(|e| anyhow!("Can't start the ProxyCommand from ~/.ssh/config: {e}"))?;
            let (Some(out), Some(into)) = (p.stdout.take(), p.stdin.take()) else { bail!("Can't use the ProxyCommand") };
            let stream = tokio::io::join(out, into);
            child = Some(p);
            Box::new(stream)
        } else {
            Box::new(crate::net::dial(&host, port, "SFTP").await?.0)
        };

        let alias = conf.host_key_alias.clone();
        let known = (alias.clone().unwrap_or_else(|| host.clone()), if alias.is_some() { 22 } else { port });
        let mut preferred = russh::Preferred::default();
        preferred.key = known_hosts::preferred(&known.0, known.1, &preferred.key).into();
        // Only for someone whose signature we know.
        if known_hosts::has_authority(&known.0, known.1) {
            preferred.host_key_certificates = preferred.key.clone();
        }
        let config = client::Config {
            inactivity_timeout: Some(Duration::from_secs(600)),
            keepalive_interval: Some(Duration::from_secs(30)),
            preferred,
            ..Default::default()
        };
        let (issue, refused) = (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
        let handler = Handler { host: known.0, port: known.1, trusted, issue: issue.clone(), refused: refused.clone() };
        let handle = match tokio::time::timeout(CONNECT, client::connect_stream(Arc::new(config), stream, handler)).await {
            Err(_) => return Err(lost(format!("{host} accepted the connection on port {port}, but then said nothing. Is that really an SSH server?"))),
            Ok(Err(e)) => {
                if let Some(i) = issue.lock().unwrap().take() {
                    return Err(i.into());
                }
                if let Some(why) = refused.lock().unwrap().take() {
                    bail!(why);
                }
                let network = is_connection_error(&e) || e.chain().any(|c| matches!(c.downcast_ref(), Some(russh::Error::IO(_))));
                return Err(if network { lost(format!("{host} closed the connection on port {port} before the login: {e}")) } else { e.context(format!("Could not connect to {host} on port {port}. Is that really an SSH server?")) });
            }
            Ok(Ok(h)) => h,
        };
        Ok(Reached { handle, hops, child, conf, host, port, user })
    })
}

/// Log in to a server in between, with a key or a password of its own.
async fn through(t: Target, depth: usize) -> Result<Line> {
    let mut r = reach(t, None, depth).await?;
    let what = Extra::Jump(format!("{}@{}:{}", r.user, r.host, r.port));
    let password = given(&what).await;
    let ok = auto(&mut r.handle, &r.user, password.as_deref(), &r.conf).await;
    if !matches!(ok, Ok(true)) {
        if let Err(e) = ok {
            // An agent that isn't there is no reason to stop.
            if !e.is::<KeyLocked>() && !r.handle.is_closed() {
                return Err(e.context(format!("Can't log in to {}, the server in between", r.host)));
            }
        }
        forget(&what);
        return Err(NeedsPassword { what, wrong: password.is_some() }.into());
    }
    Ok(Line { handle: r.handle, hops: r.hops, child: r.child, user: r.user })
}

/// Connect to the server of a bookmark, and log in.
pub async fn open(bm: &Bookmark, secret: Option<&str>, trusted: Option<PublicKey>) -> Result<Line> {
    let jump = Some(bm.jump.trim().to_string()).filter(|j| !j.is_empty());
    // 22 is what's filled in when nobody chose a port, so the configuration can say otherwise.
    let port = Some(bm.port).filter(|p| *p != 0 && *p != 22);
    let mut r = reach(Target { host: bm.host.trim().into(), port, user: bm.username.trim().into(), jump }, trusted, 0).await?;
    let (host, user) = (r.host.clone(), r.user.clone());
    let h = &mut r.handle;
    let ok = match bm.ssh_auth {
        SshAuth::Auto => auto(h, &user, secret, &r.conf).await,
        SshAuth::Password => password(h, &user, secret.unwrap_or("")).await,
        SshAuth::PrivateKey => key_file(h, &user, bm.key_path.trim(), secret, &r.conf).await,
        SshAuth::Agent => agent(h, &user, &r.conf, usize::MAX).await,
    };
    // A connection that's lost at this point looks like a refusal. (With `Auto` it is one:
    // servers hang up after too many tries.)
    if !matches!(ok, Ok(true)) && r.handle.is_closed() && bm.ssh_auth != SshAuth::Auto {
        return Err(lost(format!("{host} closed the connection during login")));
    }
    if !(if bm.ssh_auth == SshAuth::Auto && r.handle.is_closed() { false } else { ok? }) {
        let why = match bm.ssh_auth {
            SshAuth::Auto | SshAuth::Password => "check your username and password",
            SshAuth::PrivateKey => "the server doesn't accept this key",
            SshAuth::Agent => "the server doesn't accept any key of the SSH agent",
        };
        return Err(LoginRefused(format!("Authentication failed for {user}@{host}: {why}")).into());
    }
    Ok(Line { handle: r.handle, hops: r.hops, child: r.child, user })
}

// ------------------------------------------------------------------ logging in

/// Like `ssh`: keys first, then the password. But if there is a password, start with that:
/// servers only allow a few tries.
async fn auto(h: &mut Handle<Handler>, user: &str, secret: Option<&str>, conf: &HostConfig) -> Result<bool> {
    let secret = secret.filter(|s| !s.is_empty());
    if let Some(p) = secret {
        if password(h, user, p).await? {
            return Ok(true);
        }
    }
    let own = !conf.identity_files.is_empty();
    // Keys of the agent. (Without one, that's fine.)
    if matches!(agent(h, user, conf, if secret.is_some() { 2 } else { 4 }).await, Ok(true)) {
        return Ok(true);
    }
    let files = if own { conf.identity_files.clone() } else { ["id_ed25519", "id_ecdsa", "id_rsa"].iter().map(|n| format!("~/.ssh/{n}")).collect() };
    let mut locked = None;
    for f in files.iter().filter(|f| std::path::Path::new(&expand_tilde(f)).is_file()).take(3) {
        if h.is_closed() {
            return Ok(false);
        }
        match key_file(h, user, f, secret, conf).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) if e.is::<KeyLocked>() => {
                locked.get_or_insert(e);
            }
            Err(e) => crate::app::dbg_log(&format!("{f}: {e:#}")),
        }
    }
    match locked {
        // The configuration says that this server needs this key.
        Some(e) if own && secret.is_none() => Err(e),
        _ => Ok(false),
    }
}

async fn key_file(h: &mut Handle<Handler>, user: &str, path: &str, secret: Option<&str>, conf: &HostConfig) -> Result<bool> {
    let path = expand_tilde(path);
    let passphrase = secret.filter(|s| !s.is_empty());
    let key = match keys::load_secret_key(&path, None).or_else(|e| match (e, passphrase) {
        (keys::Error::KeyIsEncrypted, Some(p)) => keys::load_secret_key(&path, Some(p)).map_err(|e| (e, true)),
        (e, _) => Err((e, false)),
    }) {
        Ok(k) => k,
        Err((keys::Error::KeyIsEncrypted, _)) => return Err(KeyLocked(format!("The private key {} is protected. Enter its passphrase.", short(&path))).into()),
        Err((e @ keys::Error::IO(_), _)) => bail!("Could not load private key {path}: {e}"),
        Err((_, true)) => return Err(KeyLocked("The passphrase of the private key isn't right.".into()).into()),
        Err((e, _)) => bail!("Could not load private key {path}: {e}"),
    };
    let key = Arc::new(key);
    // A certificate for it, if there is one.
    let certs = conf.certificate_files.iter().map(|c| expand_tilde(c)).chain([format!("{path}-cert.pub")]);
    for c in certs.filter(|c| std::path::Path::new(c).is_file()) {
        match keys::load_openssh_certificate(&c) {
            Ok(c) if c.public_key() == key.public_key().key_data() => {
                if h.authenticate_openssh_cert(user, key.clone(), c).await?.success() {
                    return Ok(true);
                }
            }
            Ok(_) => {}
            Err(e) => crate::app::dbg_log(&format!("{c}: {e}")),
        }
    }
    let hash = h.best_supported_rsa_hash().await?.flatten();
    Ok(h.authenticate_publickey(user, PrivateKeyWithHashAlg::new(key, hash)).await?.success())
}

fn short(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

async fn password(h: &mut Handle<Handler>, user: &str, pw: &str) -> Result<bool> {
    match h.authenticate_password(user, pw).await? {
        AuthResult::Success => return Ok(true),
        AuthResult::Failure { .. } => {}
    }
    // Many servers (PAM) only allow keyboard-interactive: answer every prompt with the password.
    let mut resp = match h.authenticate_keyboard_interactive_start(user, None).await {
        Ok(r) => r,
        Err(_) => return Ok(false),
    };
    for _ in 0..5 {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = prompts.iter().map(|_| pw.to_string()).collect();
                resp = h.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    Ok(false)
}

type Agent = keys::agent::client::AgentClient<Box<dyn keys::agent::client::AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn connect_agent(socket: Option<&str>) -> Result<Agent> {
    use keys::agent::client::AgentClient;
    if let Some(s) = socket {
        return Ok(AgentClient::connect_uds(s).await.map_err(|e| anyhow!("Could not reach the SSH agent {s}: {e}"))?.dynamic());
    }
    Ok(AgentClient::connect_env().await.map_err(|e| anyhow!("Could not reach ssh-agent (is SSH_AUTH_SOCK set?): {e}"))?.dynamic())
}

/// Windows: the OpenSSH agent service (named pipe) first, then PuTTY's Pageant.
#[cfg(windows)]
async fn connect_agent(socket: Option<&str>) -> Result<Agent> {
    use keys::agent::client::AgentClient;
    let pipe = socket.map(String::from).or_else(|| std::env::var("SSH_AUTH_SOCK").ok()).unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into());
    if let Ok(a) = AgentClient::connect_named_pipe(&pipe).await {
        if a.dynamic().request_identities().await.is_ok_and(|ids| !ids.is_empty()) {
            return Ok(AgentClient::connect_named_pipe(&pipe).await.map_err(|e| anyhow!("{e}"))?.dynamic());
        }
    }
    match AgentClient::connect_pageant().await {
        Ok(a) => Ok(a.dynamic()),
        Err(e) => bail!("Could not reach an SSH agent (Windows OpenSSH agent service or Pageant): {e}"),
    }
}

/// Try the keys of the SSH agent, at most `limit`.
async fn agent(h: &mut Handle<Handler>, user: &str, conf: &HostConfig, limit: usize) -> Result<bool> {
    let socket = match conf.identity_agent.as_deref() {
        Some(s) if s.eq_ignore_ascii_case("none") => bail!("~/.ssh/config says not to use an SSH agent for this server"),
        Some("SSH_AUTH_SOCK") | None => None,
        Some(s) => Some(match s.strip_prefix('$') {
            Some(var) => std::env::var(var.trim_matches(['{', '}'])).unwrap_or_default(),
            None => expand_tilde(s),
        }),
    };
    let mut agent = connect_agent(socket.as_deref()).await?;
    let mut ids = agent.request_identities().await?;
    if ids.is_empty() {
        bail!("ssh-agent has no keys loaded (run ssh-add)");
    }
    // The keys that the configuration names go first, or are the only ones.
    let named: Vec<PublicKey> = conf.identity_files.iter().filter_map(|f| public_key(&expand_tilde(f))).collect();
    let is_named = |i: &AgentIdentity| {
        let data = match i {
            AgentIdentity::PublicKey { key, .. } => key.key_data(),
            AgentIdentity::Certificate { certificate, .. } => certificate.public_key(),
        };
        named.iter().any(|n| n.key_data() == data)
    };
    if conf.identities_only && !conf.identity_files.is_empty() {
        ids.retain(is_named);
    }
    ids.sort_by_key(|i| !is_named(i));
    let hash = h.best_supported_rsa_hash().await?.flatten();
    for id in ids.into_iter().take(limit) {
        let r = match id {
            AgentIdentity::PublicKey { key, .. } => h.authenticate_publickey_with(user, key, hash, &mut agent).await,
            AgentIdentity::Certificate { certificate, .. } => h.authenticate_certificate_with(user, certificate, hash, &mut agent).await,
        };
        if r.is_ok_and(|r| r.success()) {
            return Ok(true);
        }
        if h.is_closed() {
            break;
        }
    }
    Ok(false)
}

fn public_key(private: &str) -> Option<PublicKey> {
    let text = std::fs::read_to_string(format!("{private}.pub")).or_else(|_| std::fs::read_to_string(private)).ok()?;
    PublicKey::from_openssh(text.trim()).ok()
}

// ------------------------------------------------------------------ root

/// Where the program is that serves files over SFTP: every distribution has its own idea.
const SERVER: &str = r#"for p in /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server /usr/libexec/sftp-server /usr/lib/ssh/sftp-server /usr/lib/misc/sftp-server /usr/local/libexec/sftp-server; do [ -x "$p" ] && exec "$p"; done; exit 127"#;

/// Run a command. Gives how it ended (None: it didn't say), and what it printed.
async fn run(h: &Handle<Handler>, cmd: &str, input: Option<&str>) -> Result<(Option<u32>, String)> {
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, cmd).await?;
    if let Some(i) = input {
        ch.data(i.as_bytes()).await?;
    }
    ch.eof().await?;
    let (mut status, mut out) = (None, Vec::new());
    let all = async {
        while let Some(m) = ch.wait().await {
            match m {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } if out.len() < 10_000 => out.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Failure => bail!("the server doesn't allow running commands"),
                _ => {}
            }
        }
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(20), all).await.map_err(|_| anyhow!("no answer to “{cmd}”"))??;
    Ok((status, String::from_utf8_lossy(&out).trim().to_string()))
}

/// Start the SFTP server as root. Returns the stream to talk to it.
pub async fn as_root(line: &Line, host: &str, secret: Option<&str>) -> Result<Box<dyn Io>> {
    let h = &line.handle;
    let why = "Can't work as root on this server";
    let (me, uid) = run(h, "id -u", None).await.context(why)?;
    if me.is_none() {
        bail!("{why}: it doesn't run commands");
    }
    let mut input = None;
    let cmd = if me == Some(0) && uid == "0" {
        format!("sh -c '{SERVER}'")
    } else {
        if run(h, "command -v sudo", None).await?.0 != Some(0) {
            bail!("{why}: it has no sudo");
        }
        if run(h, "sudo -n -k true", None).await?.0 == Some(0) {
            format!("sudo -n sh -c '{SERVER}'")
        } else {
            // Mostly it's the same password as for logging in.
            let what = Extra::Sudo(format!("{}@{host}", line.user));
            let typed = given(&what).await;
            let mut right = None;
            let mut said = String::new();
            for p in typed.iter().map(String::as_str).chain(secret).filter(|p| !p.is_empty() && !p.contains(['\n', '\r'])) {
                let (st, out) = run(h, "sudo -k -S -p '' true", Some(&format!("{p}\n"))).await?;
                if st == Some(0) {
                    right = Some(p.to_string());
                    break;
                }
                said = out;
            }
            if said.contains("not in the sudoers") || said.contains("may not run") || said.contains("not allowed") {
                bail!("{why}: {} isn't allowed to use sudo there", line.user);
            }
            let Some(p) = right else {
                forget(&what);
                return Err(NeedsPassword { what, wrong: typed.is_some() }.into());
            };
            input = Some(format!("{p}\n"));
            format!("sudo -k -S -p '' sh -c '{SERVER}'")
        }
    };
    let ch = h.channel_open_session().await?;
    ch.exec(true, cmd.as_str()).await?;
    if let Some(i) = input {
        // sudo reads exactly one line; what follows is for the SFTP server.
        ch.data(i.as_bytes()).await?;
    }
    Ok(Box::new(ch.into_stream()))
}
