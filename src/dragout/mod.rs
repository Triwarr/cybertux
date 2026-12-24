//! Dragging files out of the window, to a file manager or another program.
//!
//! What's on a server isn't on this computer yet, so there's nothing that could simply be
//! handed over. Each system has a way for that: the other side is asked for the folder where
//! it's dropped, and the files are downloaded into it.

use std::path::PathBuf;
use std::sync::Arc;

/// What's being dragged.
#[derive(Clone)]
pub struct Offer {
    /// The names of the items, and whether they're folders.
    pub names: Vec<(String, bool)>,
    /// Files on this computer. Empty: they're on a server.
    pub local: Vec<PathBuf>,
    /// Where items from a server are downloaded to for programs that want finished files.
    pub staging: PathBuf,
}

impl Offer {
    /// The files, for a program that takes those.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn files(&self) -> Vec<PathBuf> {
        if self.local.is_empty() { self.names.iter().map(|n| self.staging.join(plain_name(&n.0))).collect() } else { self.local.clone() }
    }
}

/// What the other side did with it.
pub enum Outcome {
    /// Put the items into this folder.
    #[cfg_attr(windows, allow(dead_code))]
    Folder(PathBuf),
    /// The other program only takes finished files. Download them to `staging`, and tell when
    /// that's done (or didn't work).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Fetch(std::sync::mpsc::Sender<bool>),
}

pub type Tell = Arc<dyn Fn(Outcome) + Send + Sync>;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Drag;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Drag;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Drag;

/// A name that's safe to use for a file here.
pub fn plain_name(n: &str) -> String {
    crate::model::local_name(n)
}
