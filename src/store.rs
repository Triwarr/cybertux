//! Persistence: bookmarks and settings as JSON, secrets in the system keyring.

use crate::model::Bookmark;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

const KEYRING_SERVICE: &str = "cybertux";

/// Where passwords are kept, as it's called on this computer.
pub const KEYRING: &str = if cfg!(target_os = "macos") { "the Keychain" } else { "the system keyring" };

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub download_dir: PathBuf,
    pub max_parallel_transfers: usize,
    pub show_hidden: bool,
    pub confirm_delete: bool,
    /// What to do when a file already exists at the destination.
    #[serde(default)]
    pub overwrite: OverwriteMode,
    /// These settings know "Ask". Before 0.8.0 everything was overwritten unless the user chose
    /// something else, so that wasn't a choice.
    #[serde(default)]
    pub asks: bool,
    /// Light / dark theme.
    #[serde(default)]
    pub appearance: Appearance,
    /// Preserve modification date: copies get the date of the original.
    #[serde(default = "yes")]
    pub keep_dates: bool,
    /// Show the Transfers window when a transfer starts.
    #[serde(default = "yes")]
    pub open_transfers: bool,
    /// Upload with a temporary name, and rename the file when it's complete.
    #[serde(default = "yes")]
    pub temp_names: bool,
    /// Bandwidth limits in bytes per second (0 = unlimited).
    #[serde(default)]
    pub limit_up: u64,
    #[serde(default)]
    pub limit_down: u64,
    /// Repeat failed networking tasks: how often.
    #[serde(default = "five")]
    pub retries: u32,
    /// Show local files next to the server's (two panes), and which folder.
    #[serde(default)]
    pub local_pane: bool,
    #[serde(default)]
    pub local_dir: PathBuf,
    /// Column widths: size, modified, permissions, folder (search results).
    #[serde(default = "columns")]
    pub columns: [f32; 4],
    #[serde(default = "local_columns")]
    pub local_columns: [f32; 2],
    /// Folders synchronized before, most recent first.
    #[serde(default)]
    pub sync: Vec<SyncPair>,
    /// Look for a newer version at the start, and which one the user doesn't want.
    #[serde(default = "yes")]
    pub check_updates: bool,
    #[serde(default)]
    pub skip_update: String,
    /// The program for editing files. Empty: the one that belongs to the file.
    #[serde(default)]
    pub editor: String,
    /// How large everything is shown.
    #[serde(default = "normal")]
    pub text_size: f32,
    /// Folders in the list of bookmarks that are closed.
    #[serde(default)]
    pub folded: Vec<String>,
    #[serde(default)]
    pub theme: Theme,
    /// "Welcome to the Future": the warehouse, whichever theme there is otherwise.
    #[serde(default)]
    pub hall: bool,
    /// How much detail the warehouse has, 0 to 4. None: not measured yet.
    #[serde(default)]
    pub hall_detail: Option<u8>,
    /// The user chose that himself.
    #[serde(default)]
    pub hall_chosen: bool,
    #[serde(default)]
    pub less_motion: bool,
}

fn normal() -> f32 {
    1.0
}

pub const TEXT_SIZES: std::ops::RangeInclusive<f32> = 0.7..=2.0;

fn yes() -> bool {
    true
}

fn columns() -> [f32; 4] {
    [90.0, 130.0, 95.0, 300.0]
}

fn local_columns() -> [f32; 2] {
    [74.0, 124.0]
}

fn five() -> u32 {
    5
}

/// Settings of an earlier Synchronize, offered again for the same folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncPair {
    pub server: String,
    pub remote: String,
    pub local: PathBuf,
    pub direction: crate::sync::Direction,
    #[serde(default)]
    pub delete: bool,
    #[serde(default)]
    pub skip: String,
    #[serde(default)]
    pub trash: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Appearance {
    /// Follow the desktop's light/dark setting.
    #[default]
    System,
    Light,
    Dark,
}

/// What the whole window looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Classic,
    /// Two shores, with files crossing from one to the other.
    Ocean,
}

impl Theme {
    pub const ALL: [Theme; 2] = [Theme::Classic, Theme::Ocean];

    pub fn label(self) -> &'static str {
        match self {
            Theme::Classic => "Classic",
            Theme::Ocean => "Ocean",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Theme::Classic => "The layout you know from Cyberduck",
            Theme::Ocean => "Your files on one shore, the server on the other",
        }
    }
}

impl Settings {
    pub fn look(&self) -> crate::icons::pal::Look {
        use crate::icons::pal::Look;
        match self.theme {
            _ if self.hall => Look::Hall,
            Theme::Ocean => Look::Ocean,
            Theme::Classic => Look::Classic,
        }
    }

    pub fn ocean(&self) -> bool {
        self.theme == Theme::Ocean && !self.hall
    }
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
    /// Ask for each file, showing both.
    #[default]
    Ask,
    Overwrite,
    Skip,
    Rename,
}

impl OverwriteMode {
    pub fn label(self) -> &'static str {
        match self {
            OverwriteMode::Ask => "Ask",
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
            overwrite: OverwriteMode::Ask,
            asks: true,
            appearance: Appearance::System,
            keep_dates: true,
            open_transfers: true,
            temp_names: true,
            limit_up: 0,
            limit_down: 0,
            retries: 5,
            local_pane: false,
            local_dir: PathBuf::new(),
            columns: columns(),
            local_columns: local_columns(),
            sync: Vec::new(),
            check_updates: true,
            skip_update: String::new(),
            editor: String::new(),
            text_size: normal(),
            folded: Vec::new(),
            theme: Theme::Classic,
            hall: false,
            hall_detail: None,
            hall_chosen: false,
            less_motion: false,
        }
    }
}

pub fn dirs_home() -> PathBuf {
    directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Portable mode: a file named `portable.txt` next to the program keeps all
/// settings, bookmarks and history in a `data` folder beside it (for USB sticks).
/// Passwords stay in the system keyring, Windows Credential Manager or the macOS Keychain.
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

fn read_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Read a file when the program starts. If it can't be understood, a copy is kept, because
/// the next change would overwrite it.
fn load_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    let v = read_json(path.clone());
    if v.is_none() && path.exists() {
        let _ = std::fs::copy(&path, path.with_extension("json.unreadable"));
    }
    v
}

fn read_list(path: PathBuf, first: bool) -> Option<Vec<Bookmark>> {
    let mut v: Vec<Bookmark> = if first { load_json(path)? } else { read_json(path)? };
    v.iter_mut().for_each(Bookmark::migrate);
    Some(v)
}

/// When the bookmarks, history and settings were last changed.
pub type Stamps = [Option<std::time::SystemTime>; 3];

pub fn stamps() -> Stamps {
    [bookmarks_path(), history_path(), settings_path()].map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

pub fn load_bookmarks() -> Vec<Bookmark> {
    read_list(bookmarks_path(), true).unwrap_or_default()
}

/// None if they can't be read.
pub fn read_bookmarks() -> Option<Vec<Bookmark>> {
    read_list(bookmarks_path(), false)
}

pub fn save_bookmarks(list: &[Bookmark]) -> Result<()> {
    write_atomic(bookmarks_path(), &serde_json::to_string_pretty(list)?)
}

pub fn load_settings() -> Settings {
    read_settings().or_else(|| load_json(settings_path()).map(asking)).unwrap_or_default()
}

fn asking(s: Settings) -> Settings {
    let overwrite = if !s.asks && s.overwrite == OverwriteMode::Overwrite { OverwriteMode::Ask } else { s.overwrite };
    // Not every build has the datacenter.
    Settings { overwrite, asks: true, hall: s.hall && cfg!(feature = "datacenter"), ..s }
}

pub fn read_settings() -> Option<Settings> {
    read_json(settings_path()).map(asking)
}

pub fn save_settings(s: &Settings) -> Result<()> {
    write_atomic(settings_path(), &settings_text(s, read_json(settings_path()), cfg!(feature = "datacenter"))?)
}

/// `there`: what's in the file now. A build without the datacenter can't show it, but the wish
/// stays in the file for one that can.
fn settings_text(s: &Settings, there: Option<Settings>, datacenter: bool) -> Result<String> {
    let hall = if datacenter { s.hall } else { there.is_some_and(|t| t.hall) };
    Ok(serde_json::to_string_pretty(&Settings { hall, ..s.clone() })?)
}

/// `ours`, with everything we didn't change (compared with `before`) from `theirs`.
pub fn merge_settings(ours: &Settings, before: &Settings, theirs: Settings) -> Settings {
    use serde_json::{to_value, Value};
    let (Ok(Value::Object(mut o)), Ok(Value::Object(b)), Ok(Value::Object(t))) = (to_value(ours), to_value(before), to_value(&theirs)) else { return ours.clone() };
    for (k, v) in &mut o {
        if Some(&*v) == b.get(k) {
            if let Some(x) = t.get(k) {
                *v = x.clone();
            }
        }
    }
    serde_json::from_value(Value::Object(o)).unwrap_or_else(|_| ours.clone())
}

pub fn write_atomic(path: PathBuf, content: &str) -> Result<()> {
    // Several windows can be open, each a program of its own.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        f.write_all(content.as_bytes())?;
        // On the disk before it gets its name: otherwise a power cut could leave an empty file.
        f.sync_all()
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", tmp.display()));
    }
    std::fs::rename(&tmp, &path)?;
    sync_folder(path.parent());
    Ok(())
}

/// Make sure a new name is on the disk too. (Windows does that by itself.)
fn sync_folder(dir: Option<&std::path::Path>) {
    #[cfg(unix)]
    if let Some(d) = dir.and_then(|d| std::fs::File::open(d).ok()) {
        // Some network disks can't do this; the file itself is there anyway.
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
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
        .map_err(|e| match e {
            keyring::Error::NoStorageAccess(_) | keyring::Error::PlatformFailure(_) => {
                format!("The password wasn't saved: {KEYRING} isn't available{}", if cfg!(target_os = "linux") { " (is GNOME Keyring or KWallet running?)" } else { "" })
            }
            e => format!("The password wasn't saved in {KEYRING}: {e}"),
        })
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
    read_list(history_path(), true).unwrap_or_default()
}

pub fn read_history() -> Option<Vec<Bookmark>> {
    read_list(history_path(), false)
}

pub fn save_history(list: &[Bookmark]) -> Result<()> {
    write_atomic(history_path(), &serde_json::to_string_pretty(list)?)
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn the_datacenter_is_remembered() {
        let there = Settings { hall: true, ..Default::default() };
        let hall = |s: &Settings, there: Option<Settings>, full: bool| serde_json::from_str::<Settings>(&settings_text(s, there, full).unwrap()).unwrap().hall;
        // Without the datacenter `hall` is always off, and that isn't what the user chose.
        assert!(hall(&Settings::default(), Some(there.clone()), false));
        assert!(!hall(&Settings::default(), None, false));
        // With it, it is.
        assert!(!hall(&Settings::default(), Some(there.clone()), true));
        assert!(hall(&there, None, true));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn passwords_in_the_keychain() {
        let id = Uuid::new_v4();
        assert_eq!(get_secret(id), None);
        set_secret(id, "pässword 1").unwrap();
        set_secret(id, "pässword 2").unwrap();
        assert_eq!(get_secret(id).as_deref(), Some("pässword 2"));
        delete_secret(id);
        assert_eq!(get_secret(id), None);
    }
}
