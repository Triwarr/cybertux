//! SFTP backend built on russh + russh-sftp.
//!
//! Supports password, keyboard-interactive (password), private key (with optional
//! passphrase) and ssh-agent authentication, with known_hosts verification.

use crate::model::{Bookmark, SshAuth};
use crate::store;
use anyhow::{anyhow, bail, Result};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Host key problems surfaced to the UI so the user can decide.
#[derive(Debug, Clone)]
pub enum HostKeyIssue {
    Unknown { host: String, port: u16, fingerprint: String, key: PublicKey },
    Changed { host: String, port: u16, fingerprint: String, key: PublicKey },
}

impl std::fmt::Display for HostKeyIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostKeyIssue::Unknown { host, fingerprint, .. } => {
                write!(f, "Unknown host key for {host} ({fingerprint})")
            }
            HostKeyIssue::Changed { host, fingerprint, .. } => write!(
                f,
                "WARNING: the host key for {host} has CHANGED ({fingerprint}). \
                 This could mean someone is intercepting the connection."
            ),
        }
    }
}

impl std::error::Error for HostKeyIssue {}

struct Handler {
    host: String,
    port: u16,
    /// When set, accept exactly this key (user just approved it).
    trusted: Option<PublicKey>,
    issue: Arc<Mutex<Option<HostKeyIssue>>>,
}

impl client::Handler for Handler {
    type Error = anyhow::Error;

    async fn check_server_key(
        &mut self,
        server: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = match server {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        if let Some(t) = &self.trusted {
            if *t == key {
                return Ok(true);
            }
        }
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        // System ~/.ssh/known_hosts first (read only), then Teal's own file.
        let mut changed = false;
        match keys::check_known_hosts(&self.host, self.port, &key) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(keys::Error::KeyChanged { .. }) => changed = true,
            Err(_) => {}
        }
        if !changed {
            match keys::check_known_hosts_path(
                &self.host,
                self.port,
                &key,
                store::known_hosts_path(),
            ) {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(keys::Error::KeyChanged { .. }) => changed = true,
                Err(_) => {}
            }
        }
        let (host, port) = (self.host.clone(), self.port);
        *self.issue.lock().unwrap() = Some(if changed {
            HostKeyIssue::Changed { host, port, fingerprint, key }
        } else {
            HostKeyIssue::Unknown { host, port, fingerprint, key }
        });
        Ok(false)
    }
}

/// Remember a host key in Teal's known_hosts, replacing any old entry for that host.
pub fn trust_host_key(host: &str, port: u16, key: &PublicKey) -> Result<()> {
    let path = store::known_hosts_path();
    let pattern = if port == 22 { host.to_string() } else { format!("[{host}]:{port}") };
    if let Ok(content) = std::fs::read_to_string(&path) {
        let kept: Vec<&str> = content
            .lines()
            .filter(|l| l.split_whitespace().next().map(|h| h.split(',').all(|x| x != pattern)).unwrap_or(true))
            .collect();
        std::fs::write(&path, if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" })?;
    }
    keys::known_hosts::learn_known_hosts_path(host, port, key, &path)?;
    Ok(())
}

pub struct SftpRemote {
    pub sftp: SftpSession,
    _handle: Handle<Handler>,
    pub home: String,
}

pub async fn connect(bm: &Bookmark, secret: Option<&str>, trusted: Option<PublicKey>) -> Result<SftpRemote> {
    let host = bm.host.trim().to_string();
    let port = if bm.port == 0 { 22 } else { bm.port };
    let config = client::Config {
        inactivity_timeout: Some(Duration::from_secs(600)),
        keepalive_interval: Some(Duration::from_secs(30)),
        ..Default::default()
    };
    let issue = Arc::new(Mutex::new(None));
    let handler = Handler { host: host.clone(), port, trusted, issue: issue.clone() };

    let connect = client::connect(Arc::new(config), (host.as_str(), port), handler);
    let mut handle = match tokio::time::timeout(Duration::from_secs(20), connect).await {
        Err(_) => bail!("Connection to {host}:{port} timed out"),
        Ok(Err(e)) => {
            if let Some(i) = issue.lock().unwrap().take() {
                return Err(i.into());
            }
            return Err(anyhow!("Could not connect to {host}:{port}: {e}"));
        }
        Ok(Ok(h)) => h,
    };

    let user = if bm.username.trim().is_empty() {
        std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "root".into())
    } else {
        bm.username.trim().to_string()
    };

    let ok = match bm.ssh_auth {
        SshAuth::Password => {
            let pw = secret.unwrap_or("");
            auth_password(&mut handle, &user, pw).await?
        }
        SshAuth::PrivateKey => {
            let path = expand_tilde(bm.key_path.trim());
            let passphrase = secret.filter(|s| !s.is_empty());
            let key = keys::load_secret_key(&path, passphrase).map_err(|e| match e {
                keys::Error::KeyIsEncrypted => anyhow!("The private key is encrypted: enter its passphrase"),
                other => anyhow!("Could not load private key {path}: {other}"),
            })?;
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            handle
                .authenticate_publickey(&user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?
                .success()
        }
        SshAuth::Agent => auth_agent(&mut handle, &user).await?,
    };
    if !ok {
        bail!("Authentication failed for {user}@{host}: check your {}", match bm.ssh_auth {
            SshAuth::Password => "username and password",
            SshAuth::PrivateKey => "key file and passphrase",
            SshAuth::Agent => "ssh-agent keys",
        });
    }

    let channel = handle.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| anyhow!("The server did not start SFTP: {e}"))?;
    sftp.set_timeout(120);
    let home = sftp
        .canonicalize(".".to_string())
        .await
        
        .unwrap_or_else(|_| "/".into());
    Ok(SftpRemote { sftp, _handle: handle, home })
}

async fn auth_password(handle: &mut Handle<Handler>, user: &str, pw: &str) -> Result<bool> {
    match handle.authenticate_password(user, pw).await? {
        AuthResult::Success => return Ok(true),
        AuthResult::Failure { .. } => {}
    }
    // Many servers (PAM) only allow keyboard-interactive: answer every prompt with the password.
    let mut resp = match handle.authenticate_keyboard_interactive_start(user, None).await {
        Ok(r) => r,
        Err(_) => return Ok(false),
    };
    for _ in 0..5 {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = prompts.iter().map(|_| pw.to_string()).collect();
                resp = handle.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    Ok(false)
}

#[cfg(unix)]
async fn connect_agent() -> Result<keys::agent::client::AgentClient<Box<dyn keys::agent::client::AgentStream + Send + Unpin>>> {
    Ok(keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|e| anyhow!("Could not reach ssh-agent (is SSH_AUTH_SOCK set?): {e}"))?
        .dynamic())
}

/// Windows: the OpenSSH agent service (named pipe) first, then PuTTY's Pageant.
#[cfg(windows)]
async fn connect_agent() -> Result<keys::agent::client::AgentClient<Box<dyn keys::agent::client::AgentStream + Send + Unpin>>> {
    use keys::agent::client::AgentClient;
    let pipe = std::env::var("SSH_AUTH_SOCK").unwrap_or_else(|_| r"\\.\pipe\openssh-ssh-agent".into());
    if let Ok(a) = AgentClient::connect_named_pipe(&pipe).await {
        if a_has_keys(a.dynamic()).await.is_some() {
            return Ok(AgentClient::connect_named_pipe(&pipe).await.map_err(|e| anyhow!("{e}"))?.dynamic());
        }
    }
    match AgentClient::connect_pageant().await {
        Ok(a) => Ok(a.dynamic()),
        Err(e) => bail!("Could not reach an SSH agent (Windows OpenSSH agent service or Pageant): {e}"),
    }
}

#[cfg(windows)]
async fn a_has_keys(mut a: keys::agent::client::AgentClient<Box<dyn keys::agent::client::AgentStream + Send + Unpin>>) -> Option<()> {
    match a.request_identities().await {
        Ok(ids) if !ids.is_empty() => Some(()),
        _ => None,
    }
}

async fn auth_agent(handle: &mut Handle<Handler>, user: &str) -> Result<bool> {
    let mut agent = connect_agent().await?;
    let ids = agent.request_identities().await?;
    if ids.is_empty() {
        bail!("ssh-agent has no keys loaded (run ssh-add)");
    }
    let hash = handle.best_supported_rsa_hash().await?.flatten();
    for id in ids {
        let key = match id {
            keys::agent::AgentIdentity::PublicKey { key, .. } => key,
            _ => continue,
        };
        if let Ok(r) = handle.authenticate_publickey_with(user, key, hash, &mut agent).await {
            if r.success() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(b) = directories::BaseDirs::new() {
            return b.home_dir().join(rest).to_string_lossy().into_owned();
        }
    }
    p.to_string()
}
