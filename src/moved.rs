//! What was transferred, for the graphs in the warehouse. It's kept on this computer only, and
//! goes with "Clear History".

use crate::store;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// This many files are kept.
const KEEP: usize = 5000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    #[serde(rename = "n")]
    pub name: String,
    /// The folder it went to.
    #[serde(rename = "f")]
    pub folder: String,
    #[serde(rename = "b")]
    pub bytes: u64,
    /// How long it took, if that was measured for this file.
    #[serde(rename = "s", default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<f32>,
    /// When it was done, in unix seconds.
    #[serde(rename = "t")]
    pub at: i64,
    /// To the server.
    #[serde(rename = "u")]
    pub sent: bool,
    #[serde(rename = "h")]
    pub server: String,
}

fn path() -> PathBuf {
    store::config_dir().join("transferred.jsonl")
}

pub fn load() -> Vec<Moved> {
    load_from(&path())
}

/// One file per line. A line that was only written half is left out.
fn load_from(p: &Path) -> Vec<Moved> {
    let Ok(f) = std::fs::File::open(p) else { return vec![] };
    let mut all: Vec<Moved> = std::io::BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str(&l).ok()).collect();
    if all.len() > KEEP + KEEP / 5 {
        all.drain(..all.len() - KEEP);
        let text: String = all.iter().filter_map(|m| serde_json::to_string(m).ok()).map(|l| l + "\n").collect();
        let _ = store::write_atomic(p.to_path_buf(), &text);
    }
    all
}

pub fn add(v: &[Moved]) {
    let _ = add_to(&path(), v);
}

fn add_to(p: &Path, v: &[Moved]) -> std::io::Result<()> {
    let text: String = v.iter().filter_map(|m| serde_json::to_string(m).ok()).map(|l| l + "\n").collect();
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(p)?.write_all(text.as_bytes())
}

pub fn clear() {
    let _ = std::fs::remove_file(path());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_ones() {
        let dir = std::env::temp_dir().join(format!("cybertux-moved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.jsonl");
        assert!(load_from(&p).is_empty());
        let one = |k: i64| Moved { name: format!("{k}.jpg"), folder: "a “b”".into(), bytes: 7, secs: (k % 2 == 0).then_some(0.5), at: k, sent: true, server: "x".into() };
        add_to(&p, &[one(1), one(2)]).unwrap();
        assert_eq!(load_from(&p), vec![one(1), one(2)]);
        // The computer went off while writing.
        std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"{\"n\":\"ha\n").unwrap();
        add_to(&p, &(3..7000).map(one).collect::<Vec<_>>()).unwrap();
        let all = load_from(&p);
        assert_eq!((all.len(), all[0].at, all[KEEP - 1].at), (KEEP, 2000, 6999));
        assert_eq!(load_from(&p).len(), KEEP);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
