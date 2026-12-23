//! Files on this computer: names for unfinished files, and giving a file its real name
//! without ever replacing something by accident.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Names CyberTux uses for its own unfinished files; hidden from listings and transfers.
pub fn is_temp_name(name: &str) -> bool {
    name.ends_with(PART) || name.contains(OLD)
}

const PART: &str = ".cybertux-part";
const OLD: &str = ".cybertux-old-";

fn random() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

/// The start of a name: with what's added to it, it has to fit everywhere (255 bytes).
fn start(name: &str) -> &str {
    let mut n = name.len().min(100);
    while !name.is_char_boundary(n) {
        n -= 1;
    }
    &name[..n]
}

/// A name for the unfinished version of a file. Always a new one, so that two transfers
/// (also in different windows, or of different people) never write to the same file.
pub fn temp_name(name: &str) -> String {
    format!("{}.{}{PART}", start(name), random())
}

/// A name to put a file away for a moment while it's being replaced.
pub fn aside_name(name: &str) -> String {
    format!("{}{OLD}{}", start(name), random())
}

/// Create the unfinished version of a file, next to where it will be.
pub fn create_part(target: &Path) -> Result<(PathBuf, File)> {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    loop {
        let p = target.with_file_name(temp_name(&name));
        match OpenOptions::new().read(true).write(true).create_new(true).open(&p) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            r => return r.map(|f| (p, f)),
        }
    }
}

/// Is there something with this name? A link to nothing counts too.
pub fn in_use(p: &Path) -> bool {
    !matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == ErrorKind::NotFound)
}

/// The name of a file on this computer. Many Mac programs save an accent as a character of its
/// own; on a server that would be another name than the same one typed anywhere else.
pub fn name_of(p: &Path) -> String {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if cfg!(target_os = "macos") && !name.is_ascii() {
        let usual = crate::sync::compose(&name);
        if usual != name && in_use(&p.with_file_name(&usual)) {
            return usual;
        }
    }
    name
}

/// Two names (or paths) with the same key are the same file on this computer. Windows and
/// macOS don't tell a.txt and A.txt apart, and macOS also not the two ways to store an accent.
pub fn name_key(name: &str) -> String {
    if cfg!(target_os = "macos") {
        crate::sync::fold(name)
    } else if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// Rename, but only if the new name isn't in use: otherwise nothing happens and the answer
/// is false.
pub fn rename_new(from: &Path, to: &Path) -> Result<bool> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        use rustix::io::Errno;
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(true),
            Err(Errno::EXIST) => return Ok(false),
            // Not every file system can do this in one step.
            Err(e) if [Errno::INVAL, Errno::NOSYS, Errno::OPNOTSUPP, Errno::NOTSUP].contains(&e) => {}
            Err(e) => return Err(e.into()),
        }
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => {
            let _ = std::fs::remove_file(from);
            return Ok(true);
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => {}
    }
    if in_use(to) {
        return Ok(false);
    }
    replace(from, to).map(|_| true)
}

/// Rename, replacing what has that name.
pub fn replace(from: &Path, to: &Path) -> Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            // On Windows a virus scanner often has a new file open for a moment.
            Err(e) if cfg!(windows) && tries < 10 && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// Where a file really is: a link stays a link, and the file it points to gets replaced.
pub fn real_place(p: &Path) -> PathBuf {
    let mut p = p.to_path_buf();
    for _ in 0..20 {
        let Ok(to) = std::fs::read_link(&p) else { break };
        p = match p.parent() {
            Some(dir) => dir.join(to),
            None => to,
        };
    }
    p
}

/// Give a file the permissions the one it replaces had.
pub fn like(old: &Path, new: &File) {
    #[cfg(unix)]
    if let Ok(m) = std::fs::metadata(old) {
        let _ = new.set_permissions(m.permissions());
    }
    #[cfg(not(unix))]
    let _ = (old, new);
}

pub fn no_space(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_names() {
        assert!(is_temp_name(&temp_name("a.txt")) && is_temp_name(&aside_name("a.txt")));
        assert!(!is_temp_name("a.txt") && !is_temp_name("part"));
        let long = "日本語".repeat(30);
        assert!(temp_name(&long).len() < 130 && aside_name(&long).len() < 130);
        assert_ne!(temp_name("a"), temp_name("a"));
    }

    #[test]
    fn names_that_are_the_same_file() {
        let same = |a: &str, b: &str| name_key(a) == name_key(b);
        assert_eq!(same("A.txt", "a.txt"), cfg!(any(windows, target_os = "macos")));
        assert_eq!(same("Caf\u{e9}", "Cafe\u{301}"), cfg!(target_os = "macos"));
        assert!(!same("a.txt", "b.txt"));
        // What a Mac program calls Cafe\u{301} gets the usual name on the server.
        let d = std::env::temp_dir().join(format!("cybertux-accents-{}", random()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Cafe\u{301}.txt"), "x").unwrap();
        let there = std::fs::read_dir(&d).unwrap().next().unwrap().unwrap().path();
        assert_eq!(name_of(&there), if cfg!(target_os = "macos") { "Caf\u{e9}.txt" } else { "Cafe\u{301}.txt" });
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn never_replaces_by_accident() {
        let d = std::env::temp_dir().join(format!("cybertux-files-{}", random()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(!rename_new(&a, &b).unwrap());
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        assert!(rename_new(&a, &c).unwrap());
        assert_eq!(std::fs::read(&c).unwrap(), b"a");
        assert!(!a.exists());
        assert!(rename_new(&a, &d.join("e")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nowhere", d.join("l")).unwrap();
            assert!(in_use(&d.join("l")) && !rename_new(&c, &d.join("l")).unwrap());
            assert_eq!(real_place(&d.join("l")), d.join("nowhere"));
        }
        let (p, _f) = create_part(&b).unwrap();
        assert!(is_temp_name(&p.file_name().unwrap().to_string_lossy()));
        std::fs::remove_dir_all(d).unwrap();
    }
}
