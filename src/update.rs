//! Getting the latest version from GitHub, when the user wants it.
//!
//! Checking asks GitHub which release is the latest; nothing else is sent. A download is only
//! used when it matches the checksum that's published with the release, and when that has the
//! right signature (see `signing`). How it's installed
//! depends on how this copy was installed (see `Way`).

use crate::net::root_cause;
use crate::signing;
use anyhow::{anyhow, bail, ensure, Context, Result};
use futures::StreamExt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

/// A release that's newer than this program.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    /// What to download for this computer, and its SHA-256.
    file: &'static str,
    sha256: String,
}

/// How this copy of the program can be replaced by a newer one.
// (No system has all of them.)
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub enum Way {
    /// The AppImage is one file.
    AppImage(PathBuf),
    /// From the .tar.gz or the portable .zip: only the program itself is replaced.
    Program(PathBuf),
    /// The whole CyberTux.app on macOS.
    App(PathBuf),
    /// Installed with the Windows installer: that also does the update. (True: for all users.)
    Setup(bool),
    /// By a package manager, or where the user can't write: the new version is only downloaded.
    Download,
}

/// What became of a download.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    /// The new version is in place, and used from the next start.
    Installed,
    /// This installer has to run when the program has ended.
    Setup(PathBuf),
    /// It's in this file, for the user to install.
    Saved(PathBuf),
}

#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub stop: AtomicBool,
}

/// This program's file, as it was at the start. (After an update, the system would give the
/// name of the old one.)
pub fn program() -> Option<PathBuf> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| std::env::current_exe().ok()).clone()
}

/// The AppImage that this program runs from. (The variable can also be there because another
/// AppImage started us.)
pub fn appimage() -> Option<PathBuf> {
    let (file, dir) = (PathBuf::from(std::env::var_os("APPIMAGE")?), std::env::var_os("APPDIR")?);
    (file.is_file() && program()?.starts_with(Path::new(&dir))).then_some(file)
}

/// How to start this program again.
pub fn start_command() -> Option<Command> {
    let mut c = Command::new(appimage().or_else(program)?);
    for v in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        c.env_remove(v);
    }
    Some(c)
}

fn can_write(dir: &Path) -> bool {
    let probe = dir.join(format!(".cybertux-{}", uuid::Uuid::new_v4().simple()));
    let ok = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

/// This looks at the disk, so not for the window's thread.
#[cfg(target_os = "macos")]
pub fn way() -> Way {
    // A Mac runs an app that wasn't moved out of the downloads from a read-only place.
    match crate::mac::bundle() {
        Some(app) if app.parent().is_some_and(can_write) => Way::App(app),
        _ => Way::Download,
    }
}

/// This looks at the disk, so not for the window's thread.
#[cfg(not(target_os = "macos"))]
pub fn way() -> Way {
    // The releases are for this kind of processor only.
    let (Some(exe), true) = (program(), cfg!(target_arch = "x86_64")) else { return Way::Download };
    let Some(dir) = exe.parent() else { return Way::Download };
    if let Some(f) = appimage() {
        return if f.parent().is_some_and(can_write) { Way::AppImage(f) } else { Way::Download };
    }
    if cfg!(windows) && dir.join("unins000.exe").is_file() {
        let everyone = ["ProgramFiles", "ProgramW6432"].iter().filter_map(std::env::var_os).any(|p| dir.starts_with(p));
        return Way::Setup(everyone);
    }
    // What's in /usr belongs to the package manager (also if we're root).
    if cfg!(unix) && dir.starts_with("/usr") && !dir.starts_with("/usr/local") || !can_write(dir) {
        return Way::Download;
    }
    Way::Program(exe)
}

fn file_for(way: &Way) -> &'static str {
    match way {
        Way::App(_) => "CyberTux-macOS.zip",
        Way::Download if cfg!(target_os = "macos") => "CyberTux-macOS.dmg",
        Way::Setup(_) => "CyberTux-Setup.exe",
        Way::Program(_) if cfg!(windows) => "CyberTux-Windows-Portable.zip",
        Way::Program(_) => "CyberTux-linux-x86_64.tar.gz",
        Way::Download if cfg!(windows) => "CyberTux-Setup.exe",
        _ => "CyberTux-x86_64.AppImage",
    }
}

/// Where releases come from: GitHub, or for tests a server on this same computer.
fn base() -> String {
    std::env::var("CYBERTUX_UPDATE_SERVER").ok().filter(|s| s.starts_with("http://127.0.0.1:")).unwrap_or_else(|| RELEASES.into())
}

/// The key that a release has to be signed with. (A test server on this computer has its own.)
fn key() -> Option<String> {
    match std::env::var("CYBERTUX_UPDATE_TEST_KEY") {
        Ok(k) if base() != RELEASES => Some(k),
        _ => signing::key().map(String::from),
    }
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("CyberTux/", env!("CARGO_PKG_VERSION")))
        .https_only(base().starts_with("https://"))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(45))
        .build()?)
}

fn unreachable(e: reqwest::Error) -> anyhow::Error {
    match e.status() {
        Some(s) => anyhow!("GitHub answered {s}"),
        None if e.is_timeout() => anyhow!("GitHub doesn't answer"),
        None => anyhow!("Can't reach GitHub: {}", root_cause(&e)),
    }
}

/// 1.2.3 as numbers. Anything else isn't a finished release.
fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.split('.').map(|p| p.parse::<u32>().ok().filter(|_| p.bytes().all(|b| b.is_ascii_digit())));
    let n = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(n)
}

pub fn is_newer(v: &str, than: &str) -> bool {
    matches!((numbers(v), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// The checksum of a file, from the list made by `sha256sum`.
fn checksum(list: &str, file: &str) -> Option<String> {
    list.lines().find_map(|l| {
        let (sum, name) = l.split_once(char::is_whitespace)?;
        let ok = name.trim_start().trim_start_matches('*').trim_end() == file && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        ok.then(|| sum.to_ascii_lowercase())
    })
}

/// The latest release, if that's newer than this program.
pub async fn check() -> Result<Option<Release>> {
    let http = client()?;
    // This page forwards to the one of the latest release: …/releases/tag/v1.2.3
    let page = http.head(format!("{}/latest", base())).send().await.and_then(|r| r.error_for_status()).map_err(unreachable)?;
    let last = page.url().path_segments().and_then(|mut s| s.next_back()).unwrap_or_default();
    let version = last.strip_prefix('v').filter(|v| numbers(v).is_some()).context("GitHub didn't tell which version is the latest")?.to_string();
    if !is_newer(&version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let file = file_for(&tokio::task::spawn_blocking(way).await?);
    let sums = http.get(format!("{}/download/v{version}/SHA256SUMS.txt", base())).send().await.map_err(unreachable)?;
    // Right after publishing, the files can still be on their way.
    let sums = match sums.status() {
        reqwest::StatusCode::NOT_FOUND => String::new(),
        _ => sums.error_for_status().map_err(unreachable)?.text().await.map_err(unreachable)?,
    };
    if let Some(key) = key().filter(|_| !sums.is_empty()) {
        let sig = http.get(format!("{}/download/v{version}/{}", base(), signing::FILE)).send().await.map_err(unreachable)?;
        let sig = match sig.status() {
            reqwest::StatusCode::NOT_FOUND => bail!("CyberTux {version} isn't signed, so it can't be installed. If it was published just now, try again in a few minutes."),
            _ => sig.error_for_status().map_err(unreachable)?.text().await.map_err(unreachable)?,
        };
        signing::check(&key, &version, &sums, &sig)?;
    }
    let sha256 = checksum(&sums, file).with_context(|| format!("CyberTux {version} isn't complete yet. Try again in a few minutes."))?;
    Ok(Some(Release { version, file, sha256 }))
}

/// What changed up to a version, in the words of its CHANGELOG.md.
pub async fn changelog(version: &str) -> Result<String> {
    let resp = client()?.get(format!("{}/download/v{version}/CHANGELOG.md", base())).send().await.and_then(|r| r.error_for_status()).map_err(unreachable)?;
    let mut text = Vec::new();
    let mut body = resp.bytes_stream();
    while let Some(piece) = body.next().await {
        text.extend_from_slice(&piece.map_err(unreachable)?);
        ensure!(text.len() < 1 << 20, "it's too long");
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

fn sha256(p: &Path) -> Result<String> {
    let mut h = ring::digest::Context::new(&ring::digest::SHA256);
    let (mut f, mut buf) = (std::fs::File::open(p)?, vec![0; 1 << 18]);
    loop {
        match std::io::Read::read(&mut f, &mut buf)? {
            0 => break,
            n => h.update(&buf[..n]),
        }
    }
    Ok(h.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

fn dir() -> PathBuf {
    crate::store::cache_dir().join("update")
}

/// Download a release and install it, as far as that's possible while the program runs.
/// `downloads`: the user's folder for downloads.
pub async fn get(r: Release, prog: &Progress, downloads: PathBuf) -> Result<Done> {
    let way = tokio::task::spawn_blocking(way).await?;
    ensure!(file_for(&way) == r.file, "CyberTux was moved or changed. Start it again to update.");
    // A folder of its own: another window can be doing the same.
    let place = dir().join(format!("{}-{}", r.version, uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&place)?;
    let file = place.join(r.file);
    let done = async {
        download(&r, &file, prog).await?;
        ensure!(!prog.stop.load(Ordering::Relaxed), "Cancelled");
        let f = file.clone();
        tokio::task::spawn_blocking(move || install(&r, &way, &f, &downloads)).await?
    }
    .await;
    if !matches!(done, Ok(Done::Setup(_))) {
        let _ = std::fs::remove_dir_all(place);
    }
    done
}

async fn download(r: &Release, to: &Path, prog: &Progress) -> Result<()> {
    let url = format!("{}/download/v{}/{}", base(), r.version, r.file);
    let resp = client()?.get(url).send().await.and_then(|r| r.error_for_status()).map_err(unreachable)?;
    prog.total.store(resp.content_length().unwrap_or(0), Ordering::Relaxed);
    let mut f = std::fs::File::create(to)?;
    let mut body = resp.bytes_stream();
    while let Some(piece) = body.next().await {
        if prog.stop.load(Ordering::Relaxed) {
            bail!("Cancelled");
        }
        let piece = piece.map_err(unreachable)?;
        f.write_all(&piece).context("Can't save the download")?;
        prog.done.fetch_add(piece.len() as u64, Ordering::Relaxed);
    }
    f.sync_all()?;
    drop(f);
    ensure!(sha256(to)? == r.sha256, "The download is damaged: it doesn't match the checksum of the release. Try again.");
    Ok(())
}

fn install(r: &Release, way: &Way, file: &Path, downloads: &Path) -> Result<Done> {
    match way {
        Way::AppImage(old) => replace(old, |new| std::fs::copy(file, new).map(|_| ()).map_err(Into::into))?,
        Way::Program(old) => replace(old, |new| unpack(file, new))?,
        Way::App(old) => replace_app(old, file)?,
        Way::Setup(_) => return Ok(Done::Setup(file.to_path_buf())),
        Way::Download => {
            std::fs::create_dir_all(downloads)?;
            let (stem, ext) = r.file.rsplit_once('.').unwrap_or((r.file, ""));
            let names = (0..).map(|n| if n == 0 { format!("{stem}-{}.{ext}", r.version) } else { format!("{stem}-{} ({n}).{ext}", r.version) });
            let to = names.map(|n| downloads.join(n)).find(|p| !p.exists()).unwrap();
            std::fs::copy(file, &to).with_context(|| format!("Can't save it in {}", downloads.display()))?;
            if cfg!(target_os = "linux") {
                make_runnable(&to)?;
            }
            return Ok(Done::Saved(to));
        }
    }
    Ok(Done::Installed)
}

fn make_runnable(_p: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::set_permissions(_p, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(())
}

/// Put a new file in the place of `old`. If anything goes wrong, the old one stays.
fn replace(old: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    // (A link to the program stays a link.)
    let old = &old.canonicalize()?;
    let name = old.file_name().context("no name")?.to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let new = old.with_file_name(format!(".{name}.{}.new", &id[..8]));
    let placed: Result<()> = (|| {
        write(&new)?;
        make_runnable(&new)?;
        #[cfg(unix)]
        std::fs::set_permissions(&new, std::fs::metadata(old)?.permissions())?;
        std::fs::OpenOptions::new().write(true).open(&new)?.sync_all()?;
        // Windows doesn't let go of a program that's running, but it can get another name.
        #[cfg(windows)]
        {
            let away = old.with_file_name(format!("{name}.{}{OLD}", &id[..8]));
            std::fs::rename(old, &away)?;
            if let Err(e) = std::fs::rename(&new, old) {
                std::fs::rename(&away, old)?;
                return Err(e.into());
            }
            return Ok(());
        }
        #[cfg(not(windows))]
        Ok(std::fs::rename(&new, old)?)
    })();
    if placed.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    placed.with_context(|| format!("Can't replace {}", old.display()))
}

/// Put the app from a .zip in the place of `old`. If anything goes wrong, the old one stays.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn replace_app(old: &Path, zip: &Path) -> Result<()> {
    let old = &old.canonicalize()?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    // On the same disk, so that putting it in place is only a change of names.
    let work = old.with_file_name(format!(".CyberTux.{}.new", &id[..8]));
    std::fs::create_dir(&work).with_context(|| format!("Can't replace {}", old.display()))?;
    let placed: Result<()> = (|| {
        // Apple's own tool keeps everything that belongs to an app (its signature too).
        let out = Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(zip).arg(&work).output()?;
        ensure!(out.status.success(), "can't unpack it: {}", String::from_utf8_lossy(&out.stderr).trim());
        let (new, away) = (work.join("CyberTux.app"), work.join("old.app"));
        ensure!(new.join("Contents/MacOS/cybertux").is_file(), "the program isn't in the download");
        std::fs::rename(old, &away)?;
        if let Err(e) = std::fs::rename(&new, old) {
            std::fs::rename(&away, old)?;
            return Err(e.into());
        }
        Ok(())
    })();
    // (With the old one in it. This program keeps running without its file.)
    if old.exists() {
        let _ = std::fs::remove_dir_all(&work);
    }
    placed.with_context(|| format!("Can't replace {}", old.display()))
}

/// The end of the name that a running program gets when it's replaced.
#[cfg(windows)]
const OLD: &str = ".old";

/// Take the program out of the .tar.gz or .zip.
#[cfg(not(windows))]
fn unpack(file: &Path, to: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(file)?));
    for e in tar.entries()? {
        let mut e = e?;
        if e.header().entry_type().is_file() && *e.path()? == *Path::new("cybertux/cybertux") {
            std::io::copy(&mut e, &mut std::fs::File::create_new(to)?)?;
            return Ok(());
        }
    }
    bail!("the program isn't in the download")
}

#[cfg(windows)]
fn unpack(file: &Path, to: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(file)?)?;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        if e.name()?.replace('\\', "/") == "CyberTux/CyberTux.exe" {
            std::io::copy(&mut e, &mut std::fs::File::create_new(to)?)?;
            return Ok(());
        }
    }
    bail!("the program isn't in the download")
}

/// Remove what earlier updates left behind.
pub fn clean() {
    let old = |p: &Path, age: u64| p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() > age);
    for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
        // Another window can be downloading.
        if old(&e.path(), 86_400) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    #[cfg(windows)]
    if let Some(exe) = program() {
        let start = format!("{}.", exe.file_name().unwrap_or_default().to_string_lossy());
        for e in exe.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            // (Fails for one that's still running.)
            if n.strip_prefix(&start).and_then(|r| r.strip_suffix(OLD)).is_some_and(|id| id.len() == 8) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// What to start when the program has ended.
static NEXT: Mutex<Option<Command>> = Mutex::new(None);

/// `again`: start CyberTux again when it's updated.
pub fn at_exit(done: &Done, again: bool) {
    let next = match done {
        // macOS starts apps itself, also when the one that asks for it is just ending.
        #[cfg(target_os = "macos")]
        Done::Installed => crate::mac::bundle().filter(|_| again).map(|app| {
            let mut c = Command::new("/usr/bin/open");
            c.arg("-n").arg(app);
            c
        }),
        #[cfg(not(target_os = "macos"))]
        Done::Installed => start_command().filter(|_| again),
        Done::Setup(file) => {
            let mut c = Command::new(file);
            // `/relaunch` is for our own script (see packaging/windows/cybertux.iss).
            c.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]);
            c.args(again.then_some("/relaunch=1"));
            c.arg(if way() == Way::Setup(true) { "/ALLUSERS" } else { "/CURRENTUSER" });
            Some(c)
        }
        Done::Saved(_) => None,
    };
    *NEXT.lock().unwrap() = next;
}

pub fn not_at_exit() {
    *NEXT.lock().unwrap() = None;
}

/// `cybertux --update`: the same without a window.
pub async fn in_terminal() -> Result<()> {
    println!("CyberTux {}: looking for a newer version…", env!("CARGO_PKG_VERSION"));
    let Some(r) = check().await? else {
        println!("This is the latest version.");
        return Ok(());
    };
    println!("Downloading CyberTux {}…", r.version);
    let version = r.version.clone();
    let done = get(r, &Progress::default(), crate::store::load_settings().download_dir).await?;
    match &done {
        Done::Installed => println!("CyberTux {version} is installed."),
        Done::Setup(_) => println!("Starting the installer of CyberTux {version}."),
        Done::Saved(p) => println!("This copy can't replace itself. CyberTux {version} was saved as {}", p.display()),
    }
    at_exit(&done, false);
    Ok(())
}

/// The very last thing this program does.
pub fn start_next() {
    if let Some(mut c) = NEXT.lock().unwrap().take() {
        use std::process::Stdio;
        #[cfg(target_os = "linux")]
        keep_files();
        if let Err(e) = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            eprintln!("CyberTux: could not start the new version: {e}");
        }
    }
}

/// Don't pass on what's open. An AppImage stays mounted as long as anyone has a certain pipe.
#[cfg(target_os = "linux")]
fn keep_files() {
    let open = std::fs::read_dir("/proc/self/fd").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok());
    for fd in open.collect::<Vec<_>>().into_iter().filter(|fd| *fd > 2) {
        // SAFETY: only a flag is set, and it does no harm if this number isn't in use any more.
        let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
        let _ = rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.6.10", "0.6.9") && is_newer("0.10.0", "0.9.9") && is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.6.1", "0.6.1") && !is_newer("0.6.0", "0.6.1"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.3-rc1", "1.2.+3", "latest", "1..3"] {
            assert!(!is_newer(bad, "0.0.1"), "{bad}");
        }
    }

    #[test]
    fn checksums() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let list = format!("{a}  one.zip\n{b} *two.zip\r\nshort  three.zip\n");
        assert_eq!(checksum(&list, "one.zip"), Some(a));
        assert_eq!(checksum(&list, "two.zip"), Some("b".repeat(64)));
        assert_eq!((checksum(&list, "three.zip"), checksum(&list, "zip")), (None, None));
    }

    #[test]
    fn replacing() {
        let d = std::env::temp_dir().join(format!("cybertux-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("prog");
        std::fs::write(&f, "old").unwrap();
        assert!(replace(&f, |new| Ok(std::fs::write(new, "half").and(Err(std::io::Error::other("full disk")))?)).is_err());
        assert_eq!((std::fs::read(&f).unwrap(), std::fs::read_dir(&d).unwrap().count()), (b"old".to_vec(), 1));
        replace(&f, |new| Ok(std::fs::write(new, "new")?)).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        std::fs::remove_dir_all(d).unwrap();
    }
}
