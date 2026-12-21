//! Persistence: bookmarks and settings as JSON, secrets in the system keyring.

use crate::model::Bookmark;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

const KEYRING_SERVICE: &str = "cybertux";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub download_dir: PathBuf,
    pub max_parallel_transfers: usize,
    pub show_hidden: bool,
    pub confirm_delete: bool,
    /// What to do when a file already exists at the destination.
    #[serde(default)]
    pub overwrite: OverwriteMode,
    /// Light / dark theme.
    #[serde(default)]
    pub appearance: Appearance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Appearance {
    /// Follow the desktop's light/dark setting.
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "Same as system",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OverwriteMode {
    #[default]
    Overwrite,
    Skip,
    Rename,
}

impl OverwriteMode {
    pub fn label(self) -> &'static str {
        match self {
            OverwriteMode::Overwrite => "Overwrite",
            OverwriteMode::Skip => "Skip",
            OverwriteMode::Rename => "Keep both (rename)",
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        let download_dir = directories::UserDirs::new()
            .and_then(|u| u.download_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| dirs_home().join("Downloads"));
        Self {
            download_dir,
            max_parallel_transfers: 3,
            show_hidden: false,
            confirm_delete: true,
            overwrite: OverwriteMode::Overwrite,
            appearance: Appearance::System,
        }
    }
}

fn dirs_home() -> PathBuf {
    directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Portable mode: a file named `portable.txt` next to the program keeps all
/// settings, bookmarks and history in a `data` folder beside it (for USB sticks).
/// Passwords stay in the system keyring / Windows Credential Manager.
pub fn portable_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        dir.join("portable.txt").is_file().then(|| dir.join("data"))
    })
    .clone()
}

pub fn config_dir() -> PathBuf {
    if let Some(p) = portable_dir() {
        let dir = p.join("config");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    let dir = directories::ProjectDirs::from("io", "cybertux", "cybertux")
        .map(|p| p.config_dir().to_path_buf())
        .unwrap_or_else(|| dirs_home().join(".config/cybertux"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn cache_dir() -> PathBuf {
    if let Some(p) = portable_dir() {
        let dir = p.join("cache");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    let dir = directories::ProjectDirs::from("io", "cybertux", "cybertux")
        .map(|p| p.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("cybertux"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn known_hosts_path() -> PathBuf {
    config_dir().join("known_hosts")
}

fn bookmarks_path() -> PathBuf {
    config_dir().join("bookmarks.json")
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn load_bookmarks() -> Vec<Bookmark> {
    let mut v: Vec<Bookmark> = std::fs::read_to_string(bookmarks_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    v.iter_mut().for_each(Bookmark::migrate);
    v
}

pub fn save_bookmarks(list: &[Bookmark]) -> Result<()> {
    write_atomic(bookmarks_path(), &serde_json::to_string_pretty(list)?)
}

pub fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(s: &Settings) -> Result<()> {
    write_atomic(settings_path(), &serde_json::to_string_pretty(s)?)
}

fn write_atomic(path: PathBuf, content: &str) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, content).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

// ---------- secrets ----------

fn entry(id: Uuid) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, &id.to_string())
}

/// Read a stored secret. Returns `None` when absent or the keyring is unavailable.
pub fn get_secret(id: Uuid) -> Option<String> {
    entry(id).ok()?.get_password().ok()
}

/// Store a secret. Returns an error message suitable for the UI on failure.
pub fn set_secret(id: Uuid, secret: &str) -> Result<(), String> {
    entry(id)
        .and_then(|e| e.set_password(secret))
        .map_err(|e| format!("Could not save to the system keyring: {e}"))
}

pub fn delete_secret(id: Uuid) {
    if let Ok(e) = entry(id) {
        let _ = e.delete_credential();
    }
}

// ---------- history (recent connections, no secrets) ----------

fn history_path() -> PathBuf {
    config_dir().join("history.json")
}

pub fn load_history() -> Vec<Bookmark> {
    let mut v: Vec<Bookmark> = std::fs::read_to_string(history_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    v.iter_mut().for_each(Bookmark::migrate);
    v
}

pub fn save_history(list: &[Bookmark]) -> Result<()> {
    write_atomic(history_path(), &serde_json::to_string_pretty(list)?)
}
