//! `cybertux --selftest <url> [password]`: exercises every file operation against a
//! live server (connect, mkdir, upload, list, download, rename, chmod, delete).

use crate::files::is_temp_name;
use crate::limits;
use crate::model::{join_path, parse_quick_connect};
use crate::model::RemoteEntry;
use crate::remote::{Progress, Remote, SharedRemote};
use crate::resume::{mtime, system_time};
use crate::store::OverwriteMode;
use crate::upload::Base;
use crate::sync::{self, Direction, Filter, Roots};
use crate::transfers::{Answer, Answers, Question, CopyJob, Job, Queue, RelayJob, Request, Status, SyncJob, Transfer};
use anyhow::{bail, ensure, Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub async fn run(url: &str, secret: Option<String>, extra: &[(String, String)]) -> Result<()> {
    let mut bm = parse_quick_connect(url).context("bad url")?;
    // nochmod=1: the server can't store Unix permissions (e.g. it runs on Windows),
    // so only check that the request is accepted.
    let check_chmod = !extra.iter().any(|(k, v)| k == "nochmod" && v == "1");
    for (k, v) in extra {
        match k.as_str() {
            "jump" => bm.jump = v.clone(),
            "jumppw" => crate::ssh::give(&crate::ssh::Extra::Jump(bm.jump.clone()), v.clone()),
            "root" => bm.root = v == "1",
            "auth" => bm.ssh_auth = match v.as_str() { "key" => crate::model::SshAuth::PrivateKey, "agent" => crate::model::SshAuth::Agent, "auto" => crate::model::SshAuth::Auto, _ => crate::model::SshAuth::Password },
            "key" => bm.key_path = v.clone(),
            "endpoint" => bm.host = v.clone(),
            "region" => bm.region = v.clone(),
            "user" => bm.username = v.clone(),
            // An untrusted certificate is always pinned for the test, see log_in().
            "insecure" => {}
            _ => {}
        }
    }
    let (remote, start) = log_in(&bm, secret).await?;
    let remote: SharedRemote = Arc::new(remote);
    println!("connected, start dir = {start}");
    if start == "/" {
        let top = remote.list("/").await.context("list top level")?;
        println!("top level: {:?}", top.iter().map(|e| (&e.name, e.is_dir)).collect::<Vec<_>>());
    }
    let base = join_path(&start, "cybertux-selftest");
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), remote.delete(&base, true, false)).await;
    remote.mkdir(&base).await.context("mkdir")?;
    println!("mkdir ok");

    let tmp = std::env::temp_dir().join(format!("cybertux-st-{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("folder/sub"))?;
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(tmp.join("big.bin"), &data)?;
    std::fs::write(tmp.join("folder/a.txt"), b"hello")?;
    std::fs::write(tmp.join("folder/sub/b.txt"), b"world")?;

    let p = std::sync::Arc::new(Progress::default());
    remote.upload(&tmp.join("big.bin"), &join_path(&base, "big.bin"), &p).await.context("upload")?;
    println!("upload ok ({} bytes)", p.done.load(Ordering::Relaxed));

    let list = remote.list(&base).await.context("list")?;
    let e = list.iter().find(|e| e.name == "big.bin").context("uploaded file missing from listing")?;
    if e.size != Some(data.len() as u64) {
        bail!("size mismatch in listing: {:?}", e.size);
    }
    println!("list ok: {:?}", list.iter().map(|e| (&e.name, e.size, e.is_dir)).collect::<Vec<_>>());

    let dl = tmp.join("down.bin");
    remote.download(&join_path(&base, "big.bin"), &dl, &Progress::default()).await.context("download")?;
    if std::fs::read(&dl)? != data {
        bail!("downloaded content differs");
    }
    println!("download ok (content identical)");

    remote.rename(&join_path(&base, "big.bin"), &join_path(&base, "renamed.bin"), false).await.context("rename")?;
    let list = remote.list(&base).await?;
    if !list.iter().any(|e| e.name == "renamed.bin") || list.iter().any(|e| e.name == "big.bin") {
        bail!("rename not reflected");
    }
    println!("rename ok");

    if remote.supports_permissions() {
        remote.chmod(&join_path(&base, "renamed.bin"), 0o600).await.context("chmod")?;
        let list = remote.list(&base).await?;
        let perm = list.iter().find(|e| e.name == "renamed.bin").and_then(|e| e.permissions);
        if check_chmod && perm != Some(0o600) {
            bail!("chmod not applied: {perm:?}");
        }
        println!("{}", if check_chmod { "chmod ok" } else { "chmod accepted (not checked)" });
    }

    // Folder upload + walk + folder download via the transfer engine paths.
    let folder_remote = join_path(&base, "folder");
    remote.mkdir(&folder_remote).await?;
    remote.mkdir(&join_path(&folder_remote, "sub")).await?;
    remote.upload(&tmp.join("folder/a.txt"), &join_path(&folder_remote, "a.txt"), &std::sync::Arc::new(Progress::default())).await?;
    remote.upload(&tmp.join("folder/sub/b.txt"), &join_path(&folder_remote, "sub/b.txt"), &std::sync::Arc::new(Progress::default())).await?;
    let walked = remote.walk(&folder_remote).await.context("walk")?;
    let mut rels: Vec<_> = walked.iter().filter(|w| w.2.is_some()).map(|w| w.1.clone()).collect();
    rels.sort();
    if rels != vec!["a.txt".to_string(), "sub/b.txt".to_string()] {
        bail!("walk mismatch: {rels:?}");
    }
    println!("folder walk ok: {rels:?}");

    // Moving (drag and drop / cut and paste inside the app).
    let mv = join_path(&base, "mv");
    let dest = join_path(&mv, "dest");
    let small = tmp.join("folder/a.txt");
    remote.mkdir(&mv).await?;
    remote.mkdir(&dest).await?;
    remote.mkdir(&join_path(&mv, "sub")).await?;
    remote.upload(&small, &join_path(&mv, "one.txt"), &std::sync::Arc::new(Progress::default())).await?;
    remote.upload(&small, &join_path(&mv, "sub/inner.txt"), &std::sync::Arc::new(Progress::default())).await?;
    let items: Vec<_> = remote.list(&mv).await?.into_iter().filter(|e| e.name == "one.txt" || e.name == "sub").collect();
    let (moved, skipped) = remote.move_items(&items, &dest).await.context("move")?;
    let left: Vec<String> = remote.list(&mv).await?.into_iter().map(|e| e.name).collect();
    let mut arrived: Vec<String> = remote.list(&dest).await?.into_iter().map(|e| e.name).collect();
    arrived.sort();
    let inner: Vec<String> = remote.list(&join_path(&dest, "sub")).await?.into_iter().map(|e| e.name).collect();
    if moved != 2 || !skipped.is_empty() || left != vec!["dest".to_string()] || arrived != vec!["one.txt".to_string(), "sub".to_string()] || inner != vec!["inner.txt".to_string()] {
        bail!("move mismatch: moved={moved} skipped={skipped:?} left={left:?} arrived={arrived:?} inner={inner:?}");
    }
    println!("move file + folder ok");
    // A folder can't go into its own subfolder.
    let dest_entry = remote.list(&mv).await?.into_iter().find(|e| e.name == "dest").context("dest missing")?;
    let (moved, skipped) = remote.move_items(&[dest_entry], &join_path(&dest, "sub")).await?;
    if moved != 0 || skipped.len() != 1 {
        bail!("moving a folder into itself was not refused: moved={moved} skipped={skipped:?}");
    }
    println!("move into itself refused ok");
    // Never overwrite: same name at the destination is skipped, both copies untouched.
    std::fs::write(tmp.join("other.txt"), b"different content")?;
    remote.upload(&tmp.join("other.txt"), &join_path(&mv, "one.txt"), &std::sync::Arc::new(Progress::default())).await?;
    let one = remote.list(&mv).await?.into_iter().find(|e| e.name == "one.txt").context("one.txt missing")?;
    let (moved, skipped) = remote.move_items(&[one], &dest).await?;
    let src_size = remote.list(&mv).await?.into_iter().find(|e| e.name == "one.txt").and_then(|e| e.size);
    let dst_size = remote.list(&dest).await?.into_iter().find(|e| e.name == "one.txt").and_then(|e| e.size);
    if moved != 0 || skipped.len() != 1 || src_size != Some(17) || dst_size != Some(5) {
        bail!("name clash not handled safely: moved={moved} skipped={skipped:?} src={src_size:?} dst={dst_size:?}");
    }
    println!("move onto existing name skipped ok");

    engine(&remote, &join_path(&base, "engine"), &tmp.join("engine")).await?;
    if extra.iter().any(|(k, v)| k == "drop" && v == "1") {
        drop_test(&remote, &join_path(&base, "drop"), &tmp.join("drop")).await?;
    }
    if let Some(mb) = extra.iter().find(|(k, _)| k == "bigcopy").and_then(|(_, v)| v.parse().ok()) {
        big_copy(&remote, &join_path(&base, "bigcopy"), &tmp.join("bigcopy"), mb).await?;
    }
    let get = |n: &str| extra.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    if let Some(url) = get("to") {
        let mut bm = parse_quick_connect(&url).context("bad url")?;
        if let Some(u) = get("touser") {
            bm.username = u;
        }
        let (other, start) = log_in(&bm, get("topw")).await.context("the second server")?;
        relay_test(&remote, &Arc::new(other), &join_path(&base, "relay"), &join_path(&start, "cybertux-relay"), &tmp.join("relay")).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        ensure!(std::fs::read_dir(crate::copy::copies_dir()).map(|d| d.count()).unwrap_or(0) == 0, "temporary files were left on this computer");
    }
    let remote = remote.fresh(true).await?;

    remote.delete(&join_path(&base, "renamed.bin"), false, false).await.context("delete file")?;
    remote.delete(&base, true, false).await.context("delete folder recursively")?;
    let root = remote.list(&start).await?;
    if root.iter().any(|e| e.name == "cybertux-selftest") {
        bail!("recursive delete left the folder behind");
    }
    println!("recursive delete ok");
    let _ = std::fs::remove_dir_all(&tmp);
    println!("ALL OK");
    Ok(())
}

async fn log_in(bm: &crate::model::Bookmark, secret: Option<String>) -> Result<(Remote, String)> {
    match Remote::connect(bm, secret.clone(), None).await {
        Err(e) => match e.downcast_ref::<crate::sftp::HostKeyIssue>() {
            Some(crate::sftp::HostKeyIssue::Unknown { key, fingerprint, .. }) => {
                println!("host key {fingerprint} unknown -> trusting for test");
                Remote::connect(bm, secret, Some(key.clone())).await
            }
            _ => match crate::cert::issue_of(&e) {
                Some(i) if i.before.is_none() && !i.why.is_empty() => {
                    println!("certificate {} not trusted ({}) -> pinning it for the test", i.fingerprint, i.why);
                    let mut bm = bm.clone();
                    bm.pin_cert(&crate::cert::Pin { fingerprint: "00:".repeat(32).trim_end_matches(':').to_string(), despite: Some(crate::cert::Trouble::Expired) });
                    let refused = Remote::connect(&bm, secret.clone(), None).await.err().and_then(|e| crate::cert::issue_of(&e));
                    ensure!(refused.is_some_and(|r| r.before.is_some() && r.fingerprint == i.fingerprint), "another pinned certificate wasn't refused");
                    println!("another pinned certificate is refused ok");
                    if i.trouble.is_some() {
                        // The right one, but trusted when it was still valid.
                        bm.pin_cert(&crate::cert::Pin { despite: None, ..i.pin() });
                        let refused = Remote::connect(&bm, secret.clone(), None).await.err().and_then(|e| crate::cert::issue_of(&e));
                        ensure!(refused.is_some_and(|r| r.only_date()), "a pinned certificate that is out of date wasn't refused");
                        println!("a pinned certificate that is out of date is refused ok");
                    }
                    bm.pin_cert(&i.pin());
                    Remote::connect(&bm, secret, None).await
                }
                _ => Err(e),
            },
        },
        ok => ok,
    }
}

// ---------------------------------------------------------------- transfer engine, sync, watching

/// Runs jobs through the real transfer queue.
struct Bench<'a> {
    remote: &'a SharedRemote,
    queue: Mutex<Queue>,
    answers: Mutex<Arc<Answers>>,
}

impl Bench<'_> {
    fn start(&self, job: Job, overwrite: OverwriteMode, from: Option<&Transfer>) -> Arc<Transfer> {
        self.start_edited(job, overwrite, from, None)
    }

    fn start_edited(&self, job: Job, overwrite: OverwriteMode, from: Option<&Transfer>, base: Option<Arc<Base>>) -> Arc<Transfer> {
        let req = Request {
            remote: self.remote.clone(),
            job,
            overwrite,
            answers: self.answers.lock().unwrap().clone(),
            keep_dates: true,
            temp: true,
            retries: 2,
            done: from.map(|t| t.done()).unwrap_or_default(),
            partials: from.map(|t| t.partials()).unwrap_or_default(),
            start_over: false,
            base,
            on_done: None,
            notify: Arc::new(|_, _| {}),
        };
        self.queue.lock().unwrap().push(&tokio::runtime::Handle::current(), req)
    }

    async fn wait(&self, t: &Transfer) -> Status {
        while t.is_active() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        t.status()
    }

    async fn run(&self, job: Job) -> Result<Arc<Transfer>> {
        let t = self.start(job, OverwriteMode::Overwrite, None);
        match self.wait(&t).await {
            Status::Done => Ok(t),
            s => bail!("{}: {s:?}", t.job.label()),
        }
    }

    /// Start a job with a speed limit and stop it when part of it is done.
    async fn stop_halfway(&self, job: Job, size: u64) -> Result<Arc<Transfer>> {
        limits::UPLOAD.set(size / 2);
        limits::DOWNLOAD.set(size / 2);
        let t = self.start(job, OverwriteMode::Overwrite, None);
        let t0 = Instant::now();
        while t.progress.done.load(Ordering::Relaxed) < size * 2 / 5 && t.is_active() && t0.elapsed() < Duration::from_secs(20) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        t.progress.cancel.store(true, Ordering::Relaxed);
        let st = self.wait(&t).await;
        limits::UPLOAD.set(0);
        limits::DOWNLOAD.set(0);
        ensure!(st == Status::Cancelled, "expected a stopped transfer, got {st:?}");
        Ok(t)
    }

    async fn resume(&self, t: &Transfer) -> Result<Arc<Transfer>> {
        let t = self.start(t.job.clone(), OverwriteMode::Overwrite, Some(t));
        match self.wait(&t).await {
            Status::Done => Ok(t),
            s => bail!("resuming {}: {s:?}", t.job.label()),
        }
    }

    async fn find(&self, path: &str) -> Result<Option<RemoteEntry>> {
        Ok(self.remote.list_raw(&crate::model::parent_path(path)).await?.into_iter().find(|e| e.path == path))
    }

    /// Unfinished uploads of a file, in its folder on the server.
    async fn parts(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        let name = format!("{}.", crate::model::file_name(path));
        let all = self.remote.list_raw(&crate::model::parent_path(path)).await?;
        Ok(all.into_iter().filter(|e| e.name.starts_with(&name) && is_temp_name(&e.name)).collect())
    }

    /// The contents of a file on the server.
    async fn read(&self, path: &str, tmp: &Path) -> Result<Vec<u8>> {
        let to = tmp.join("check.bin");
        self.remote.download(path, &to, &Progress::default()).await.with_context(|| format!("reading back {path}"))?;
        Ok(std::fs::read(&to)?)
    }

    async fn sync(&self, roots: (&Path, &str), dir: Direction, delete: bool, skip: &str) -> Result<Vec<String>> {
        let plan = self.plan(roots, dir, delete, skip).await?;
        let names = describe(&plan.items);
        let items: Vec<_> = plan.items.into_iter().filter(|i| i.on).collect();
        if !items.is_empty() {
            let job = SyncJob { local: roots.0.to_path_buf(), remote: roots.1.to_string(), items, remote_dirs: plan.remote_dirs, watch: None, trash: None };
            self.run(Job::Sync(Arc::new(job))).await?;
        }
        Ok(names)
    }

    async fn plan(&self, roots: (&Path, &str), dir: Direction, delete: bool, skip: &str) -> Result<sync::Plan> {
        let r = Roots { local: roots.0.to_path_buf(), remote: roots.1.to_string() };
        let (plan, _) = sync::plan(self.remote.clone(), r, dir, delete, Filter::new(skip), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0))).await?;
        Ok(plan)
    }
}

/// Unfinished downloads of a file, in its folder on this computer.
fn local_parts(path: &Path) -> Vec<PathBuf> {
    let name = format!("{}.", path.file_name().unwrap().to_string_lossy());
    let ours = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&name) && is_temp_name(&n.to_string_lossy()));
    std::fs::read_dir(path.parent().unwrap()).into_iter().flatten().flatten().map(|e| e.path()).filter(ours).collect()
}

fn describe(items: &[sync::Item]) -> Vec<String> {
    items.iter().map(|i| format!("{}{:?} {}", if i.on { "" } else { "off " }, i.act, i.rel)).collect()
}

fn write(path: &Path, data: &[u8], date: i64) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, data)?;
    std::fs::OpenOptions::new().write(true).open(path)?.set_modified(system_time(date))?;
    Ok(())
}

fn pattern(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

async fn engine(remote: &SharedRemote, base: &str, tmp: &Path) -> Result<()> {
    let _ = std::fs::remove_dir_all(tmp);
    std::fs::create_dir_all(tmp)?;
    remote.mkdir(base).await?;
    let b = Bench { remote, queue: Mutex::new(Queue::new(3)), answers: Default::default() };
    let resumes_uploads = matches!(**remote, Remote::Sftp(_) | Remote::Ftp(_));
    let old = 1_600_000_000; // September 2020
    const BIG: usize = 6_000_000;

    // ---- dates
    write(&tmp.join("dated.txt"), b"from 2020", old)?;
    b.run(Job::Upload { local: tmp.join("dated.txt"), remote_dir: base.into(), exact: None, numbered: false }).await?;
    let there = b.find(&join_path(base, "dated.txt")).await?.context("dated.txt missing")?;
    let kept = there.modified.is_some_and(|m| (m - old).abs() <= there.prec.max(2) as i64);
    ensure!(kept == remote.keeps_dates(), "date on the server is {:?}, but keeps_dates() says {}", there.modified, remote.keeps_dates());
    println!("upload keeps the modification date: {}", if kept { "yes" } else { "no (the server sets its own)" });
    let down = tmp.join("down");
    b.run(Job::Download { remote: there.path.clone(), is_dir: false, local_dir: down.clone(), exact: None, known: None, numbered: false }).await?;
    let got = mtime(&std::fs::metadata(down.join("dated.txt"))?);
    ensure!(got.zip(there.modified).is_some_and(|(a, b)| (a - b).abs() <= there.prec as i64), "downloaded file has date {got:?} instead of {:?}", there.modified);
    println!("download keeps the modification date ok");

    // ---- speed limit
    let (one, two) = (pattern(BIG, 1), pattern(BIG, 2));
    write(&tmp.join("big.bin"), &one, old)?;
    limits::UPLOAD.set(3_000_000);
    let t0 = Instant::now();
    b.run(Job::Upload { local: tmp.join("big.bin"), remote_dir: base.into(), exact: None, numbered: false }).await?;
    let up = t0.elapsed().as_secs_f64();
    limits::UPLOAD.set(0);
    limits::DOWNLOAD.set(3_000_000);
    let big = join_path(base, "big.bin");
    let t0 = Instant::now();
    b.run(Job::Download { remote: big.clone(), is_dir: false, local_dir: down.clone(), exact: None, known: None, numbered: false }).await?;
    let dl = t0.elapsed().as_secs_f64();
    limits::DOWNLOAD.set(0);
    ensure!((1.8..6.0).contains(&up) && (1.8..6.0).contains(&dl), "6 MB at 3 MB/s took {up:.1} s up, {dl:.1} s down");
    ensure!(std::fs::read(down.join("big.bin"))? == one, "content differs after limited transfers");
    println!("speed limit ok (6 MB at 3 MB/s: {up:.1} s up, {dl:.1} s down)");

    // ---- stop and resume a download
    std::fs::remove_file(down.join("big.bin"))?;
    let job = Job::Download { remote: big.clone(), is_dir: false, local_dir: down.clone(), exact: None, known: None, numbered: false };
    let t = b.stop_halfway(job.clone(), BIG as u64).await?;
    ensure!(!down.join("big.bin").exists(), "a stopped download left a file under its real name");
    let part = std::fs::metadata(local_parts(&down.join("big.bin")).first().context("the unfinished download wasn't kept")?)?.len();
    let t = b.resume(&t).await?;
    let skipped = t.progress.skipped.load(Ordering::Relaxed);
    ensure!(std::fs::read(down.join("big.bin"))? == one, "content differs after resuming a download");
    ensure!(skipped == part && part > 0, "resumed at {skipped}, but {part} bytes were there");
    ensure!(local_parts(&down.join("big.bin")).is_empty(), "unfinished file left behind");
    println!("download resumed at {skipped} of {BIG} ok");

    // The file changed on the server in between: must not mix old and new.
    std::fs::remove_file(down.join("big.bin"))?;
    let t = b.stop_halfway(job.clone(), BIG as u64).await?;
    write(&tmp.join("other/big.bin"), &two, old + 5000)?;
    b.run(Job::Upload { local: tmp.join("other/big.bin"), remote_dir: base.into(), exact: None, numbered: false }).await?;
    b.resume(&t).await?;
    ensure!(std::fs::read(down.join("big.bin"))? == two, "RESUMING MIXED TWO VERSIONS OF A FILE");
    println!("download starts over when the file on the server changed ok");

    // ---- stop and resume an upload of a new file
    write(&tmp.join("up.bin"), &one, old)?;
    let up_path = join_path(base, "up.bin");
    let job = Job::Upload { local: tmp.join("up.bin"), remote_dir: base.into(), exact: None, numbered: false };
    let t = b.stop_halfway(job.clone(), BIG as u64).await?;
    if resumes_uploads {
        ensure!(b.find(&up_path).await?.is_none(), "a stopped upload left half a file under its real name");
        ensure!(b.parts(&up_path).await?.len() == 1, "the unfinished upload wasn't kept");
        ensure!(!remote.list(base).await?.iter().any(|e| e.name.contains("cybertux-part")), "unfinished file is visible");
    }
    let t = b.resume(&t).await?;
    let skipped = t.progress.skipped.load(Ordering::Relaxed);
    ensure!(b.read(&up_path, tmp).await? == one, "content differs after resuming an upload");
    ensure!((skipped > 0) == resumes_uploads, "resumed upload skipped {skipped} bytes");
    ensure!(b.parts(&up_path).await?.is_empty(), "unfinished upload left behind");
    println!("{}", if skipped > 0 { format!("upload resumed at {skipped} of {BIG} ok") } else { "upload started over after a stop ok".into() });

    // Overwriting: the original stays until the new version is complete.
    write(&tmp.join("up.bin"), &two, old + 100)?;
    let t = b.stop_halfway(job.clone(), BIG as u64).await?;
    if resumes_uploads {
        ensure!(b.read(&up_path, tmp).await? == one, "A STOPPED UPLOAD DAMAGED THE ORIGINAL");
    }
    b.resume(&t).await?;
    ensure!(b.read(&up_path, tmp).await? == two, "content differs after resuming an overwrite");
    println!("overwrite stopped and resumed ok");

    // The local file changed in between.
    write(&tmp.join("up.bin"), &one, old + 200)?;
    let t = b.stop_halfway(job.clone(), BIG as u64).await?;
    let three = pattern(BIG, 3);
    write(&tmp.join("up.bin"), &three, old + 300)?;
    b.resume(&t).await?;
    ensure!(b.read(&up_path, tmp).await? == three, "RESUMING MIXED TWO VERSIONS OF A FILE");
    println!("upload starts over when the local file changed ok");

    // Removing a stopped transfer cleans up what it left.
    write(&tmp.join("junk.bin"), &one, old)?;
    let t = b.stop_halfway(Job::Upload { local: tmp.join("junk.bin"), remote_dir: base.into(), exact: None, numbered: false }, BIG as u64).await?;
    t.discard().await;
    ensure!(!remote.list_raw(base).await?.iter().any(|e| e.name.starts_with("junk.bin")), "discarding left the unfinished upload on the server");
    let t = b.stop_halfway(Job::Download { remote: big.clone(), is_dir: false, local_dir: down.join("d"), exact: None, known: None, numbered: false }, BIG as u64).await?;
    t.discard().await;
    ensure!(std::fs::read_dir(down.join("d"))?.next().is_none(), "discarding left the unfinished download");
    println!("removing stopped transfers cleans up ok");

    // ---- folders: many files, odd names
    let tree = tmp.join("tree");
    let mut names = vec!["with space.txt", "ünïcode ✓.txt", "a#b.txt", "100%.txt", "x&y=z+1.txt", "deep/er/est/file.txt", "deep/other.txt", "empty.txt"].into_iter().map(String::from).collect::<Vec<_>>();
    names.extend((0..60).map(|i| format!("many/{i:03}.txt")));
    for (i, n) in names.iter().enumerate() {
        write(&tree.join(n), if n == "empty.txt" { b"" } else { n.as_bytes() }, old + i as i64)?;
    }
    std::fs::create_dir_all(tree.join("empty folder"))?;
    let t0 = Instant::now();
    b.run(Job::Upload { local: tree.clone(), remote_dir: base.into(), exact: None, numbered: false }).await?;
    let took = t0.elapsed().as_secs_f64();
    let back = tmp.join("back");
    b.run(Job::Download { remote: join_path(base, "tree"), is_dir: true, local_dir: back.clone(), exact: None, known: None, numbered: false }).await?;
    for n in &names {
        let want = if n == "empty.txt" { "" } else { n };
        ensure!(std::fs::read(back.join("tree").join(n)).with_context(|| n.clone())? == want.as_bytes(), "{n} came back different");
    }
    ensure!(back.join("tree/empty folder").is_dir(), "the empty folder got lost");
    println!("folder with {} files up and down ok ({took:.1} s up)", names.len());

    // Skip and rename when files exist.
    let t = b.start(Job::Upload { local: tree.join("deep"), remote_dir: join_path(base, "tree"), exact: None, numbered: false }, OverwriteMode::Rename, None);
    ensure!(b.wait(&t).await == Status::Done, "keep both: {:?}", t.status());
    let deep: HashSet<String> = remote.list(&join_path(base, "tree/deep")).await?.into_iter().map(|e| e.name).collect();
    ensure!(deep.contains("other.txt") && deep.contains("other (1).txt"), "keep both: {deep:?}");
    let t = b.start(Job::Download { remote: join_path(base, "tree/deep"), is_dir: true, local_dir: back.join("tree"), exact: None, known: None, numbered: false }, OverwriteMode::Skip, None);
    ensure!(b.wait(&t).await == Status::Done, "skip: {:?}", t.status());
    ensure!(back.join("tree/deep/other (1).txt").is_file(), "skip: a new file was skipped too");
    println!("keep both / skip ok");

    ask_test(&b, base, tmp, old).await?;
    edit_test(&b, &join_path(base, "edited"), &tmp.join("edited"), old).await?;

    // A folder with a file that can't be read: the rest still goes through, and it says so.
    #[cfg(unix)]
    {
        write(&tmp.join("partly/good.txt"), b"good", old)?;
        write(&tmp.join("partly/zgood.txt"), b"good", old)?;
        write(&tmp.join("partly/locked.txt"), b"secret", old)?;
        std::fs::remove_file(tmp.join("partly/locked.txt"))?;
        std::os::unix::fs::symlink("/proc/self/mem", tmp.join("partly/locked.txt"))?; // opens, can't be read
        let t = b.start(Job::Upload { local: tmp.join("partly"), remote_dir: base.into(), exact: None, numbered: false }, OverwriteMode::Overwrite, None);
        let st = b.wait(&t).await;
        let got: HashSet<String> = remote.list(&join_path(base, "partly")).await?.into_iter().map(|e| e.name).collect();
        ensure!(got.contains("good.txt") && got.contains("zgood.txt"), "one bad file stopped the rest: {got:?}, {st:?}");
        println!("one unreadable file doesn't stop the others ok ({})", if let Status::Failed(e) = &st { e.lines().next().unwrap_or("").to_string() } else { "read as empty".into() });
    }

    copy_tests(&b, base, tmp, &names, old).await?;
    together_test(&b, &join_path(base, "together"), &tmp.join("together"), old).await?;
    sync_tests(&b, &join_path(base, "synced"), &tmp.join("synced"), old).await?;
    stale_test(&b, &join_path(base, "stale"), &tmp.join("stale"), old).await?;
    watch_test(&b, &join_path(base, "watched"), &tmp.join("watched")).await?;
    Ok(())
}

/// "Ask" when files exist: each file gets its own answer, or one for all of them.
async fn ask_test(b: &Bench<'_>, base: &str, tmp: &Path, old: i64) -> Result<()> {
    let (here, back) = (tmp.join("asked"), tmp.join("asked back"));
    let there = join_path(base, "asked");
    let names = ["a.txt", "b.txt", "c.txt", "new.txt"];
    let fill = |dir: &Path, text: &str, n: usize| names[..n].iter().try_for_each(|n| write(&dir.join(n), format!("{text} {n}").as_bytes(), old));
    let up = || Job::Upload { local: here.clone(), remote_dir: base.into(), exact: None, numbered: false };
    let down = || Job::Download { remote: there.clone(), is_dir: true, local_dir: back.clone(), exact: None, known: None, numbered: false };
    let asked: Arc<Mutex<Vec<String>>> = Default::default();
    let asker = |all: Option<OverwriteMode>| {
        let asked = asked.clone();
        asked.lock().unwrap().clear();
        *b.answers.lock().unwrap() = Answers::new(
            Arc::new(move |q: Question| {
                asked.lock().unwrap().push(q.name.clone());
                assert!(q.there.size.is_some() && q.new.size.is_some() && q.more, "{:?} {:?}", q.there, q.new);
                let mode = all.unwrap_or(match q.name.as_str() {
                    "a.txt" => OverwriteMode::Overwrite,
                    "b.txt" => OverwriteMode::Skip,
                    _ => OverwriteMode::Rename,
                });
                let _ = q.answer.send(Answer { mode, all: all.is_some() });
            }),
            1,
        );
    };
    let sorted = || {
        let mut v = asked.lock().unwrap().clone();
        v.sort();
        v
    };
    fill(&here, "first", 3)?;
    b.run(up()).await?;
    fill(&here, "second", 4)?;
    asker(None);
    let t = b.start(up(), OverwriteMode::Ask, None);
    ensure!(b.wait(&t).await == Status::Done, "asking: {:?}", t.status());
    ensure!(sorted() == ["a.txt", "b.txt", "c.txt"], "asked about {:?}", sorted());
    let read = |n: &str| { let (p, tmp) = (join_path(&there, n), tmp.to_path_buf()); async move { Ok::<_, anyhow::Error>(String::from_utf8(b.read(&p, &tmp).await?)?) } };
    for (n, want) in [("a.txt", "second a.txt"), ("b.txt", "first b.txt"), ("c.txt", "first c.txt"), ("c (1).txt", "second c.txt"), ("new.txt", "second new.txt")] {
        let got = read(n).await?;
        ensure!(got == want, "asking: {n} on the server is “{got}”");
    }
    // One answer for all of them.
    fill(&here, "third", 4)?;
    asker(Some(OverwriteMode::Overwrite));
    let t = b.start(up(), OverwriteMode::Ask, None);
    ensure!(b.wait(&t).await == Status::Done && sorted().len() == 1, "for all: {:?}, asked about {:?}", t.status(), sorted());
    ensure!(read("b.txt").await? == "third b.txt", "for all: b.txt wasn't replaced");
    // Downloads.
    fill(&back.join("asked"), "mine", 3)?;
    asker(None);
    let t = b.start(down(), OverwriteMode::Ask, None);
    ensure!(b.wait(&t).await == Status::Done, "asking: {:?}", t.status());
    ensure!(sorted() == ["a.txt", "b.txt", "c.txt"], "asked about {:?}", sorted());
    let local = |n: &str| std::fs::read_to_string(back.join("asked").join(n)).with_context(|| n.to_string());
    ensure!(local("a.txt")? == "third a.txt" && local("b.txt")? == "mine b.txt" && local("c.txt")? == "mine c.txt" && local("new.txt")? == "third new.txt", "asking: the wrong files were replaced");
    ensure!(std::fs::read_dir(back.join("asked"))?.filter(|e| e.as_ref().is_ok_and(|e| e.file_name().to_string_lossy().starts_with("c ("))).count() == 2, "keep both: no second c.txt");
    // Stop while it's waiting for the answer.
    let kept: Arc<Mutex<Vec<Question>>> = Default::default();
    let k = kept.clone();
    *b.answers.lock().unwrap() = Answers::new(Arc::new(move |q| k.lock().unwrap().push(q)), 1);
    let t = b.start(up(), OverwriteMode::Ask, None);
    let t0 = Instant::now();
    while kept.lock().unwrap().is_empty() && t0.elapsed() < Duration::from_secs(20) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    t.stop();
    ensure!(b.wait(&t).await == Status::Cancelled, "stopping at a question: {:?}", t.status());
    ensure!(kept.lock().unwrap().iter().all(|q| q.answer.is_closed()) && !kept.lock().unwrap().is_empty(), "the question stays open");
    *b.answers.lock().unwrap() = Default::default();
    println!("ask before overwriting ok");
    Ok(())
}

fn copy(items: Vec<RemoteEntry>, dest: &str, name: Option<&str>) -> Job {
    Job::Copy(Arc::new(CopyJob { items, dest: dest.into(), name: name.map(String::from), ..Default::default() }))
}

/// Copy, Paste and Duplicate. `names` are the files in the folder "tree".
/// A file that's being edited here is changed by someone else on the server.
async fn edit_test(b: &Bench<'_>, dir: &str, tmp: &Path, old: i64) -> Result<()> {
    std::fs::create_dir_all(tmp)?;
    b.remote.mkdir(dir).await?;
    let there = join_path(dir, "page.html");
    let (mine, theirs) = (tmp.join("page.html"), tmp.join("theirs.html"));
    let put = |base: &Arc<Base>| b.start_edited(Job::Upload { local: mine.clone(), remote_dir: dir.into(), exact: Some(there.clone()), numbered: false }, OverwriteMode::Overwrite, None, Some(base.clone()));
    let refused = |s: Status, t: &Transfer, what: &str| -> Result<crate::upload::ChangedThere> {
        ensure!(matches!(s, Status::Failed(_)), "{what}: expected a refusal, got {s:?}");
        t.changed_there().with_context(|| format!("{what}: refused for another reason: {s:?}"))
    };
    write(&mine, b"the page as it was", old)?;
    b.remote.upload(&mine, &there, &Arc::default()).await?;
    let base = Base::new(b.remote.version(&there).await?);
    ensure!(base.get().is_some(), "no version of the file");

    // Nobody else touched it: every save arrives, also when they come quickly after each other.
    for i in 0..3 {
        write(&mine, format!("my change {i} {}", "x".repeat(i)).as_bytes(), old + 100 + i as i64)?;
        let t = put(&base);
        let s = b.wait(&t).await;
        ensure!(s == Status::Done, "saving {i}: {s:?}");
    }
    write(&mine, b"two saves", old + 200)?;
    let (t1, t2) = (put(&base), put(&base));
    ensure!(b.wait(&t1).await == Status::Done && b.wait(&t2).await == Status::Done, "two saves at once: {:?} {:?}", t1.status(), t2.status());
    ensure!(b.read(&there, tmp).await? == b"two saves", "the last save isn't there");

    // Someone else changed it: that stays, also after another attempt.
    write(&theirs, b"changed by someone else", old + 300)?;
    b.remote.upload(&theirs, &there, &Arc::default()).await?;
    write(&mine, b"my own idea", old + 400)?;
    let mut now = None;
    for _ in 0..2 {
        let t = put(&base);
        now = refused(b.wait(&t).await, &t, "a change on the server")?.now;
        ensure!(b.read(&there, tmp).await? == b"changed by someone else", "someone else's change was overwritten");
    }
    ensure!(b.parts(&there).await?.is_empty(), "an unfinished upload was left behind");
    // "Overwrite" is about what was shown.
    base.set(now);
    let t = put(&base);
    ensure!(b.wait(&t).await == Status::Done && b.read(&there, tmp).await? == b"my own idea", "Overwrite: {:?}", t.status());

    // It changes while a big version is on its way.
    if !matches!(**b.remote, Remote::Cloud(_)) {
        const BIG: usize = 3_000_000;
        write(&mine, &pattern(BIG, 5), old + 500)?;
        let aside = join_path(dir, "aside.html");
        b.remote.upload(&theirs, &aside, &Arc::default()).await?;
        limits::UPLOAD.set(BIG as u64);
        let t = put(&base);
        let t0 = Instant::now();
        while t.progress.done.load(Ordering::Relaxed) < BIG as u64 / 3 && t.is_active() && t0.elapsed() < Duration::from_secs(20) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let swapped = b.remote.rename_over(&aside, &there).await;
        let s = b.wait(&t).await;
        limits::UPLOAD.set(0);
        if swapped? {
            refused(s, &t, "a change during the upload")?;
            ensure!(b.read(&there, tmp).await? == b"changed by someone else", "a change during the upload was overwritten");
        } else {
            println!("edited: this server can't replace a file by renaming, so a change during the upload wasn't tested");
        }
        base.set(b.remote.version(&there).await?);
        write(&mine, b"small again", old + 600)?;
    }

    // It's deleted there: it doesn't come back by itself.
    b.remote.delete(&there, false, false).await?;
    let t = put(&base);
    ensure!(refused(b.wait(&t).await, &t, "a deleted file")?.now.is_none(), "a deleted file: it's still there?");
    ensure!(b.remote.version(&there).await?.is_none(), "a deleted file came back");
    base.set(None);
    let t = put(&base);
    ensure!(b.wait(&t).await == Status::Done, "uploading it again: {:?}", t.status());
    // A new name that's in use after all.
    let t = put(&Base::new(None));
    ensure!(refused(b.wait(&t).await, &t, "a name in use")?.now.is_some(), "a name in use: which version is it?");
    println!("edited files never overwrite someone else's change ok");
    b.remote.delete(dir, true, false).await
}

async fn copy_tests(b: &Bench<'_>, base: &str, tmp: &Path, names: &[String], old: i64) -> Result<()> {
    let remote = b.remote;
    let itself = remote.copies_by_itself().await;
    let dir = join_path(base, "copies");
    remote.mkdir(&dir).await?;
    let data = pattern(5_000_000, 21);
    write(&tmp.join("song.mp3"), &data, old)?;
    b.run(Job::Upload { local: tmp.join("song.mp3"), remote_dir: dir.clone(), exact: None, numbered: false }).await?;
    if remote.supports_permissions() {
        remote.chmod(&join_path(&dir, "song.mp3"), 0o640).await?;
    }
    let song = b.find(&join_path(&dir, "song.mp3")).await?.context("song.mp3 missing")?;

    // In the same folder, twice.
    for n in ["song (1).mp3", "song (2).mp3"] {
        b.run(copy(vec![song.clone()], &dir, None)).await?;
        let made = b.find(&join_path(&dir, n)).await?.with_context(|| format!("no copy named {n}"))?;
        ensure!(b.read(&made.path, tmp).await? == data, "{n} is different");
        if remote.keeps_dates() {
            ensure!(made.modified.zip(song.modified).is_some_and(|(a, b)| (a - b).abs() <= made.prec.max(2) as i64), "{n} has date {:?} instead of {:?}", made.modified, song.modified);
        }
        if let Remote::Sftp(_) = **remote {
            ensure!(made.permissions == song.permissions, "{n} has permissions {:?} instead of {:?}", made.permissions, song.permissions);
        }
    }
    ensure!(b.read(&song.path, tmp).await? == data, "THE ORIGINAL CHANGED");
    println!("copy in the same folder ok ({})", if itself { "made by the server" } else { "through this computer" });

    // With a name, and with a name that's in use.
    b.run(copy(vec![song.clone()], &dir, Some("hymn #1.mp3"))).await?;
    ensure!(b.read(&join_path(&dir, "hymn #1.mp3"), tmp).await? == data, "the copy with a name is different");
    write(&tmp.join("precious.txt"), b"precious", old)?;
    b.run(Job::Upload { local: tmp.join("precious.txt"), remote_dir: dir.clone(), exact: None, numbered: false }).await?;
    let t = b.start(copy(vec![song.clone()], &dir, Some("precious.txt")), OverwriteMode::Overwrite, None);
    ensure!(matches!(b.wait(&t).await, Status::Failed(e) if e.contains("already exists")), "copy onto another file: {:?}", t.status());
    ensure!(b.read(&join_path(&dir, "precious.txt"), tmp).await? == b"precious", "A COPY OVERWROTE ANOTHER FILE");
    println!("duplicate with a name ok, never overwrites");

    // A folder and a file together, into another folder.
    let tree = b.find(&join_path(base, "tree")).await?.context("tree missing")?;
    b.run(copy(vec![tree.clone(), song.clone()], &dir, None)).await?;
    ensure!(b.find(&join_path(&dir, "song (3).mp3")).await?.is_some(), "the file next to the folder wasn't copied");
    let back = tmp.join("copied");
    b.run(Job::Download { remote: join_path(&dir, "tree"), is_dir: true, local_dir: back.clone(), exact: None, known: None, numbered: false }).await?;
    for n in names {
        let want = if n == "empty.txt" { "" } else { n };
        ensure!(std::fs::read(back.join("tree").join(n)).with_context(|| n.clone())? == want.as_bytes(), "{n} differs in the copied folder");
    }
    ensure!(back.join("tree/empty folder").is_dir(), "the empty folder wasn't copied");
    // Beside itself, and into itself.
    b.run(copy(vec![tree.clone()], base, None)).await?;
    let (one, two) = (remote.walk(&tree.path).await?.len(), remote.walk(&join_path(base, "tree (1)")).await?.len());
    ensure!(one == two, "{one} items in the folder, {two} in the copy");
    let t = b.start(copy(vec![tree.clone()], &join_path(&tree.path, "deep"), None), OverwriteMode::Overwrite, None);
    ensure!(matches!(b.wait(&t).await, Status::Failed(e) if e.contains("into itself")), "copy into itself: {:?}", t.status());
    println!("copy a folder ok");

    // Stopping. On the server itself it's done too quickly for that.
    let left = |all: Vec<RemoteEntry>| all.into_iter().map(|e| e.name).filter(|n| n.starts_with("stopped") || n.contains("cybertux")).collect::<Vec<_>>();
    if !itself {
        // Through this computer it goes over the line twice: stop on the way here and back.
        let twice = matches!(**remote, Remote::Ftp(_));
        for (n, size) in [("stopped 1.mp3", 5_000_000), ("stopped 2.mp3", 15_000_000)] {
            if size > 5_000_000 && !twice {
                continue;
            }
            let t = b.stop_halfway(copy(vec![song.clone()], &dir, Some(n)), size).await?;
            let l = left(remote.list_raw(&dir).await?);
            ensure!(l.is_empty(), "a stopped copy left {l:?}");
            b.resume(&t).await?;
            ensure!(left(remote.list_raw(&dir).await?) == [n], "after resuming: {:?}", left(remote.list_raw(&dir).await?));
            ensure!(b.read(&join_path(&dir, n), tmp).await? == data, "the resumed copy is different");
            remote.delete(&join_path(&dir, n), false, false).await?;
        }
        ensure!(std::fs::read_dir(crate::copy::copies_dir()).map(|d| d.count()).unwrap_or(0) == 0, "temporary files were left on this computer");
        println!("copy stopped and resumed ok");
    }
    let l = left(remote.list_raw(&dir).await?);
    ensure!(l.is_empty(), "left behind: {l:?}");
    Ok(())
}

/// Files with the same name from different places, all at the same time: "Keep both" has to
/// keep every one of them, and so does copying.
/// Copying from one server to another, and moving.
async fn relay_test(from: &SharedRemote, to: &SharedRemote, a: &str, z: &str, tmp: &Path) -> Result<()> {
    let bench = |remote| Bench { remote, queue: Mutex::new(Queue::new(2)), answers: Default::default() };
    let (here, there) = (bench(from), bench(to));
    let old = 1_600_000_000;
    let _ = to.delete(z, true, false).await;
    from.mkdir(a).await?;
    to.mkdir(z).await?;
    let data = pattern(6_000_000, 33);
    write(&tmp.join("set/film.bin"), &data, old)?;
    write(&tmp.join("set/deep/er/näme #1.txt"), b"one", old)?;
    write(&tmp.join("set/.hidden"), b"two", old)?;
    std::fs::create_dir_all(tmp.join("set/empty"))?;
    here.run(Job::Upload { local: tmp.join("set"), remote_dir: a.into(), exact: None, numbered: false }).await?;
    let set = here.find(&join_path(a, "set")).await?.context("set missing")?;
    let job = |items: Vec<RemoteEntry>, cut| Job::Relay(Arc::new(RelayJob::new(from.clone(), "the first server".into(), items, z.into(), cut)));
    let check = || async {
        let back = tmp.join("back");
        let _ = std::fs::remove_dir_all(&back);
        there.run(Job::Download { remote: join_path(z, "set"), is_dir: true, local_dir: back.clone(), exact: None, known: None, numbered: false }).await?;
        ensure!(std::fs::read(back.join("set/film.bin"))? == data, "the film is different");
        ensure!(std::fs::read(back.join("set/deep/er/näme #1.txt"))? == b"one" && std::fs::read(back.join("set/.hidden"))? == b"two", "small files are different");
        ensure!(back.join("set/empty").is_dir(), "the empty folder is missing");
        Ok(())
    };
    let t = there.run(job(vec![set.clone()], false)).await?;
    ensure!(t.bytes() == (6_000_006, 6_000_006), "counted {:?}", t.bytes());
    check().await?;
    let film = there.find(&join_path(z, "set/film.bin")).await?.context("film missing")?;
    if to.keeps_dates() && from.keeps_dates() {
        ensure!(film.modified.is_some_and(|m| (m - old).abs() <= film.prec.max(2) as i64), "the date is {:?}", film.modified);
    }
    println!("copy to another server ok");
    // Files that exist: skipping doesn't fetch them.
    let t = there.start(job(vec![set.clone()], false), OverwriteMode::Skip, None);
    ensure!(there.wait(&t).await == Status::Done && t.all_skipped() && t.moved() == 0, "skipping: {:?}, moved {}", t.status(), t.moved());
    // Stop on the way here, and on the way there.
    let film = here.find(&join_path(a, "set/film.bin")).await?.context("film missing")?;
    for part in [4_000_000, 20_000_000] {
        to.delete(&join_path(z, "set"), true, false).await?;
        let t = there.stop_halfway(job(vec![film.clone()], false), part).await?;
        ensure!(there.find(&join_path(z, "film.bin")).await?.is_none(), "a stopped copy has its name already");
        there.resume(&t).await?;
        ensure!(there.read(&join_path(z, "film.bin"), tmp).await? == data, "the resumed copy is different");
        to.delete(&join_path(z, "film.bin"), false, false).await?;
        to.mkdir(&join_path(z, "set")).await?;
    }
    println!("stopping and resuming a copy to another server ok");
    // Moving: the originals go, but not those that were left out.
    to.mkdir(&join_path(z, "set")).await.ok();
    write(&tmp.join("film.bin"), b"mine", old)?;
    there.run(Job::Upload { local: tmp.join("film.bin"), remote_dir: join_path(z, "set"), exact: None, numbered: false }).await?;
    let t = there.start(job(vec![set.clone()], true), OverwriteMode::Skip, None);
    ensure!(there.wait(&t).await == Status::Done, "moving: {:?}", t.status());
    ensure!(there.read(&join_path(z, "set/film.bin"), tmp).await? == b"mine", "A FILE WAS REPLACED");
    let left: Vec<String> = from.walk(&set.path).await?.into_iter().filter(|w| w.2.is_some()).map(|w| w.1).collect();
    ensure!(left == ["film.bin"], "left on the first server: {left:?}");
    there.run(job(vec![set.clone()], true)).await?;
    ensure!(here.find(&set.path).await?.is_none(), "the moved folder is still there");
    check().await?;
    println!("move to another server ok");
    drop(t);
    to.delete(z, true, false).await?;
    from.delete(a, true, false).await?;
    Ok(())
}

async fn together_test(b: &Bench<'_>, there: &str, here: &Path, old: i64) -> Result<()> {
    let n = 6usize;
    let content = |i: usize| pattern(300_000 + i * 1000, 100 + i as u64);
    b.remote.mkdir(there).await?;
    for i in 0..n {
        write(&here.join(format!("{i}/same.txt")), &content(i), old)?;
    }
    let finish = |started: Vec<Arc<Transfer>>, what: &'static str| async move {
        for t in started {
            ensure!(b.wait(&t).await == Status::Done, "{what}: {:?}", t.status());
        }
        Ok(())
    };
    // Whatever order they got their names in: every version must be there once.
    let check = |mut got: Vec<Vec<u8>>, what: &str| {
        let mut want: Vec<Vec<u8>> = (0..n).map(content).collect();
        got.sort();
        want.sort();
        ensure!(got == want, "{what}: SOME OF {n} FILES WITH THE SAME NAME WERE LOST ({} left)", got.len());
        Ok(())
    };
    let ups = (0..n).map(|i| b.start(Job::Upload { local: here.join(format!("{i}/same.txt")), remote_dir: there.into(), exact: None, numbered: false }, OverwriteMode::Rename, None)).collect();
    finish(ups, "uploads").await?;
    let list = b.remote.list(there).await?;
    let mut got = Vec::new();
    for e in &list {
        got.push(b.read(&e.path, here).await?);
    }
    check(got, "uploads")?;

    // The same files, now in folders of their own on the server.
    b.run(Job::Upload { local: here.join("0"), remote_dir: there.into(), exact: None, numbered: false }).await?;
    for i in 1..n {
        b.run(Job::Upload { local: here.join(i.to_string()), remote_dir: there.into(), exact: None, numbered: false }).await?;
    }
    let down = here.join("down");
    let downs = (0..n).map(|i| b.start(Job::Download { remote: join_path(there, &format!("{i}/same.txt")), is_dir: false, local_dir: down.clone(), exact: None, known: None, numbered: false }, OverwriteMode::Rename, None)).collect();
    finish(downs, "downloads").await?;
    let got = std::fs::read_dir(&down)?.map(|e| Ok(std::fs::read(e?.path())?)).collect::<Result<Vec<_>>>()?;
    check(got, "downloads")?;

    let dest = join_path(there, "all");
    b.remote.mkdir(&dest).await?;
    let mut copies = Vec::new();
    for i in 0..n {
        let e = b.find(&join_path(there, &format!("{i}/same.txt"))).await?.context("same.txt missing")?;
        copies.push(e);
    }
    let copies = copies.into_iter().map(|e| b.start(copy(vec![e], &dest, None), OverwriteMode::Overwrite, None)).collect();
    finish(copies, "copies").await?;
    let mut got = Vec::new();
    for e in b.remote.list_raw(&dest).await? {
        got.push(b.read(&e.path, here).await?);
    }
    check(got, "copies")?;

    // Several files of one action that happen to have the same name. "Overwrite" is about
    // what was there before, not about each other.
    let one = join_path(there, "one action");
    b.remote.mkdir(&one).await?;
    write(&here.join("before.txt"), b"was here before", old)?;
    b.remote.upload(&here.join("before.txt"), &join_path(&one, "same.txt"), &Arc::new(Progress::default())).await?;
    let ups = (0..n).map(|i| b.start(Job::Upload { local: here.join(format!("{i}/same.txt")), remote_dir: one.clone(), exact: None, numbered: i > 0 }, OverwriteMode::Overwrite, None)).collect();
    finish(ups, "uploads in one action").await?;
    let mut got = Vec::new();
    for e in b.remote.list_raw(&one).await? {
        got.push(b.read(&e.path, here).await?);
    }
    check(got, "uploads in one action")?;
    let down = here.join("down one");
    std::fs::create_dir_all(&down)?;
    std::fs::write(down.join("same.txt"), "was here before")?;
    let downs = (0..n).map(|i| b.start(Job::Download { remote: join_path(there, &format!("{i}/same.txt")), is_dir: false, local_dir: down.clone(), exact: None, known: None, numbered: i > 0 }, OverwriteMode::Overwrite, None)).collect();
    finish(downs, "downloads in one action").await?;
    let got = std::fs::read_dir(&down)?.map(|e| Ok(std::fs::read(e?.path())?)).collect::<Result<Vec<_>>>()?;
    check(got, "downloads in one action")?;
    println!("same names at the same time ok");
    Ok(())
}

/// `bigcopy=<MB>`: copy one big file.
async fn big_copy(remote: &SharedRemote, base: &str, tmp: &Path, mb: usize) -> Result<()> {
    std::fs::create_dir_all(tmp)?;
    remote.mkdir(base).await?;
    let b = Bench { remote, queue: Mutex::new(Queue::new(3)), answers: Default::default() };
    let data = pattern(mb * 1_000_000 + 12_345, 5);
    write(&tmp.join("huge.bin"), &data, 1_650_000_000)?;
    b.run(Job::Upload { local: tmp.join("huge.bin"), remote_dir: base.into(), exact: None, numbered: false }).await?;
    let e = b.find(&join_path(base, "huge.bin")).await?.context("huge.bin missing")?;
    let t0 = Instant::now();
    let t = b.start(copy(vec![e], base, None), OverwriteMode::Overwrite, None);
    let mut steps = Vec::new();
    while t.is_active() {
        let d = t.progress.done.load(Ordering::Relaxed);
        if steps.last() != Some(&d) {
            steps.push(d);
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    ensure!(t.status() == Status::Done, "{:?}", t.status());
    let (done, total) = (t.progress.done.load(Ordering::Relaxed), t.progress.total.load(Ordering::Relaxed));
    println!("copied {mb} MB in {:.1} s, {} progress steps, {done} of {total}", t0.elapsed().as_secs_f64(), steps.len());
    ensure!(done == total, "the progress doesn't add up");
    ensure!(b.read(&join_path(base, "huge (1).bin"), tmp).await? == data, "the copy of a big file is different");
    println!("big copy ok");
    Ok(())
}

/// `drop=1`: something else cuts the connection whenever this prints "CUT NOW".
async fn drop_test(remote: &SharedRemote, base: &str, tmp: &Path) -> Result<()> {
    std::fs::create_dir_all(tmp)?;
    remote.mkdir(base).await?;
    let b = Bench { remote, queue: Mutex::new(Queue::new(3)), answers: Default::default() };
    let data = pattern(16_000_000, 9);
    write(&tmp.join("long.bin"), &data, 1_650_000_000)?;
    write(&tmp.join("set/a.bin"), &data[..4_000_000], 1_650_000_000)?;
    write(&tmp.join("set/b.bin"), &data[4_000_000..12_000_000], 1_650_000_000)?;
    write(&tmp.join("set/c.bin"), &data[12_000_000..], 1_650_000_000)?;
    // What copies go by, when they go through this computer.
    let entry = |name: &str, is_dir: bool| RemoteEntry {
        name: name.into(),
        path: join_path(base, name),
        is_dir,
        size: (!is_dir).then_some(16_000_000),
        modified: Some(1_650_000_000),
        permissions: None,
        is_link: false,
        prec: 86_400,
    };
    let mut jobs = vec![
        ("upload", Job::Upload { local: tmp.join("long.bin"), remote_dir: base.into(), exact: None, numbered: false }, 16_000_000u64),
        ("download", Job::Download { remote: join_path(base, "long.bin"), is_dir: false, local_dir: tmp.join("down"), exact: None, known: None, numbered: false }, 16_000_000),
        ("folder upload", Job::Upload { local: tmp.join("set"), remote_dir: base.into(), exact: None, numbered: false }, 16_000_000),
        ("folder download", Job::Download { remote: join_path(base, "set"), is_dir: true, local_dir: tmp.join("down"), exact: None, known: None, numbered: false }, 16_000_000),
    ];
    let through = !remote.copies_by_itself().await;
    if through {
        jobs.push(("copy", copy(vec![entry("long.bin", false)], base, None), 16_000_000));
        jobs.push(("folder copy", copy(vec![entry("set", true)], base, None), 16_000_000));
        if let Remote::Ftp(_) = **remote {
            jobs.push(("copy on its way back", copy(vec![entry("long.bin", false)], base, None), 48_000_000));
        }
    }
    for (what, job, size) in jobs {
        limits::UPLOAD.set(size / 6);
        limits::DOWNLOAD.set(size / 6);
        let t0 = Instant::now();
        let t = b.start(job, OverwriteMode::Overwrite, None);
        while t.progress.done.load(Ordering::Relaxed) < size / 2 && t.is_active() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        println!("CUT NOW ({what})");
        let mut seen = String::new();
        while t.is_active() {
            if let Some(n) = t.note().filter(|n| *n != seen) {
                println!("   {n}");
                seen = n;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        limits::UPLOAD.set(0);
        limits::DOWNLOAD.set(0);
        ensure!(t.status() == Status::Done, "{what}: {:?}", t.status());
        println!("{what} survived ({:.0} s, {} bytes didn't have to be sent again)", t0.elapsed().as_secs_f64(), t.progress.skipped.load(Ordering::Relaxed));
    }
    let now = remote.fresh(true).await?;
    let b = Bench { remote: &now, queue: Mutex::new(Queue::new(3)), answers: Default::default() };
    ensure!(b.read(&join_path(base, "long.bin"), tmp).await? == data, "content differs on the server");
    ensure!(std::fs::read(tmp.join("down/long.bin"))? == data, "content differs here");
    let mut all = Vec::new();
    for n in ["a", "b", "c"] {
        ensure!(b.read(&join_path(base, &format!("set/{n}.bin")), tmp).await? == std::fs::read(tmp.join(format!("set/{n}.bin")))?, "{n}.bin differs on the server");
        all.extend(std::fs::read(tmp.join(format!("down/set/{n}.bin")))?);
    }
    ensure!(all == data, "folder differs here");
    if through {
        ensure!(b.read(&join_path(base, "long (1).bin"), tmp).await? == data, "the copy differs");
        for n in ["a", "b", "c"] {
            ensure!(b.read(&join_path(base, &format!("set (1)/{n}.bin")), tmp).await? == std::fs::read(tmp.join(format!("set/{n}.bin")))?, "{n}.bin differs in the copied folder");
        }
        let mut names: Vec<String> = now.list_raw(base).await?.into_iter().map(|e| e.name).collect();
        names.sort();
        let mut want = vec!["long (1).bin", "long.bin", "set", "set (1)"];
        if let Remote::Ftp(_) = *now {
            want.insert(1, "long (2).bin");
            ensure!(b.read(&join_path(base, "long (2).bin"), tmp).await? == data, "the second copy differs");
        }
        ensure!(names == want, "left on the server: {names:?}");
    }
    println!("lost connections ok");
    Ok(())
}

async fn sync_tests(b: &Bench<'_>, there: &str, here: &Path, old: i64) -> Result<()> {
    let roots = (here, there);
    b.remote.mkdir(there).await?;
    for (n, d) in [("index.html", 0), ("css/style.css", 10), ("img/logo.png", 20), ("notes.tmp", 30)] {
        write(&here.join(n), n.as_bytes(), old + d)?;
    }
    std::fs::create_dir_all(here.join("uploads"))?;
    let all = [Direction::Upload, Direction::Download, Direction::Mirror];
    let did = b.sync(roots, Direction::Upload, false, "*.tmp").await?;
    ensure!(did == ["Upload css/style.css", "Upload img/logo.png", "Upload index.html", "MkdirRemote uploads"], "first sync: {did:?}");
    for d in all {
        let p = b.plan(roots, d, false, "*.tmp").await?;
        ensure!(p.items.is_empty() && p.same == 3, "right after synchronizing, {d:?} wants {:?} (same: {})", describe(&p.items), p.same);
    }
    println!("sync: upload, then nothing left to do ok");

    // The same number of bytes, but edited later.
    // (Days later: some FTP servers only list the day for older files.)
    write(&here.join("index.html"), b"INDEX.HTML", old + 3 * 86_400)?;
    let did = b.sync(roots, Direction::Mirror, false, "*.tmp").await?;
    ensure!(did == ["Upload index.html"], "edited here: {did:?}");
    ensure!(b.read(&join_path(there, "index.html"), here.parent().unwrap()).await? == b"INDEX.HTML", "edit didn't arrive");

    // Someone else changes and adds files on the server (dated now).
    let other = here.parent().unwrap().join("elsewhere");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
    write(&other.join("style.css"), b"css/STYLE.css", now)?;
    write(&other.join("new.txt"), b"new", now)?;
    let vague = b.remote.list_raw(there).await?.iter().any(|e| e.prec > 1);
    // Past the 2 s tolerance on servers with their own dates, or past the minute if that's
    // all they tell.
    tokio::time::sleep(Duration::from_millis(if vague { 61_000 - now as u64 % 60 * 1000 } else { 2500 })).await;
    b.remote.upload(&other.join("style.css"), &join_path(there, "css/style.css"), &Arc::new(Progress::default())).await?;
    b.remote.upload(&other.join("new.txt"), &join_path(there, "new.txt"), &Arc::new(Progress::default())).await?;
    let p = b.plan(roots, Direction::Upload, false, "*.tmp").await?;
    ensure!(p.items.iter().all(|i| !i.on), "uploading would overwrite newer files: {:?}", describe(&p.items));
    let did = b.sync(roots, Direction::Mirror, false, "*.tmp").await?;
    ensure!(did == ["Download css/style.css", "Download new.txt"], "changed there: {did:?}");
    ensure!(std::fs::read(here.join("css/style.css"))? == b"css/STYLE.css", "change didn't arrive here");
    let p = b.plan(roots, Direction::Mirror, false, "*.tmp").await?;
    ensure!(p.items.is_empty(), "after mirroring: {:?}", describe(&p.items));
    println!("sync: mirror both ways ok");

    // Deleting, only when asked, and never what's left out.
    std::fs::remove_dir_all(here.join("img"))?;
    b.remote.upload(&other.join("new.txt"), &join_path(there, "keep.tmp"), &Arc::new(Progress::default())).await?;
    let did = b.sync(roots, Direction::Upload, false, "*.tmp").await?;
    ensure!(did.is_empty(), "nothing should happen without Delete: {did:?}");
    let did = b.sync(roots, Direction::Upload, true, "*.tmp").await?;
    let want: &[&str] = if matches!(**b.remote, Remote::Cloud(_)) && did.len() == 1 { &["DeleteRemote img/logo.png"] } else { &["DeleteRemote img", "DeleteRemote img/logo.png"] };
    ensure!(did == want, "delete on the server: {did:?}");
    let left: HashSet<String> = b.remote.list(there).await?.into_iter().map(|e| e.name).collect();
    ensure!(!left.contains("img") && left.contains("keep.tmp") && left.contains("index.html"), "after deleting: {left:?}");
    println!("sync: deletes only what it should ok");

    // Into the trash folder on the server, next to the synchronized one.
    let cloud = matches!(**b.remote, Remote::Cloud(_));
    for (round, inside) in [(1, false), (2, true)] {
        write(&here.join("old/a.txt"), b"from here", old)?;
        write(&here.join("b.txt"), format!("round {round}").as_bytes(), old + round)?;
        b.sync(roots, Direction::Upload, true, "*.tmp").await?;
        std::fs::remove_dir_all(here.join("old"))?;
        std::fs::remove_file(here.join("b.txt"))?;
        let plan = b.plan(roots, Direction::Upload, true, "*.tmp").await?;
        ensure!(plan.items.iter().all(|i| i.act.is_delete()) && plan.items.len() >= 2, "before the trash: {:?}", describe(&plan.items));
        // The second time, nothing can be made beside it: a file is in the way.
        let mut place = sync::trash_place(there, cloud);
        if inside {
            place = join_path(&join_path(there, "index.html"), "x");
        }
        if inside && cloud {
            continue; // there, any name will do
        }
        let job = SyncJob { local: here.to_path_buf(), remote: there.to_string(), items: plan.items, remote_dirs: plan.remote_dirs, watch: None, trash: Some(place.clone()) };
        b.run(Job::Sync(Arc::new(job))).await?;
        let place = if inside { sync::trash_inside(there, &place) } else { place };
        ensure!(b.read(&join_path(&place, "old/a.txt"), tmp_of(here)).await? == b"from here", "old/a.txt isn't in the trash");
        ensure!(b.read(&join_path(&place, "b.txt"), tmp_of(here)).await? == format!("round {round}").as_bytes(), "b.txt isn't in the trash");
        let left: HashSet<String> = b.remote.list(there).await?.into_iter().map(|e| e.name).collect();
        ensure!(!left.contains("b.txt") && !left.contains("old"), "still there after moving to the trash: {left:?}");
        let p = b.plan(roots, Direction::Mirror, false, "*.tmp").await?;
        ensure!(p.items.is_empty(), "the trash folder is synchronized too: {:?}", describe(&p.items));
    }
    b.remote.delete(&join_path(&crate::model::parent_path(there), sync::TRASH), true, false).await?;
    println!("sync: the trash folder on the server ok");
    Ok(())
}

fn tmp_of(here: &Path) -> &Path {
    here.parent().unwrap()
}

/// Some time can pass between comparing and starting. Whatever changed meanwhile isn't
/// replaced or deleted.
async fn stale_test(b: &Bench<'_>, there: &str, here: &Path, old: i64) -> Result<()> {
    let roots = (here, there);
    let tmp = here.parent().unwrap();
    b.remote.mkdir(there).await?;
    let later = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64 + 3 * 86_400;
    let put = |name: &'static str, text: &'static [u8]| async move {
        write(&tmp.join("put.txt"), text, old)?;
        b.remote.upload(&tmp.join("put.txt"), &join_path(there, name), &Arc::new(Progress::default())).await
    };
    let start = |plan: sync::Plan| {
        let items = plan.items.into_iter().map(|i| sync::Item { on: true, ..i }).collect();
        let job = SyncJob { local: here.to_path_buf(), remote: there.to_string(), items, remote_dirs: plan.remote_dirs, watch: None, trash: None };
        b.start(Job::Sync(Arc::new(job)), OverwriteMode::Overwrite, None)
    };
    for (direction, want) in [(Direction::Upload, ["DeleteRemote gone.txt", "Upload both.txt"]), (Direction::Download, ["DeleteLocal gone.txt", "Download both.txt"])] {
        let up = direction == Direction::Upload;
        // (What's uploaded here gets the server's own date: now.)
        write(&here.join("both.txt"), b"mine", if up { later } else { old })?;
        put("both.txt", b"theirs!").await?;
        if up {
            put("gone.txt", b"only there").await?;
        } else {
            b.remote.delete(&join_path(there, "gone.txt"), false, false).await?;
            write(&here.join("gone.txt"), b"only here", old)?;
        }
        let plan = b.plan(roots, direction, true, "").await?;
        let mut names = describe(&plan.items);
        names.sort();
        ensure!(names == want, "comparing before a change: {names:?}");
        // Now both are edited where they'd be replaced or deleted.
        if up {
            put("both.txt", b"theirs, edited").await?;
            put("gone.txt", b"only there, edited").await?;
        } else {
            write(&here.join("both.txt"), b"mine, edited", old + 86_400)?;
            write(&here.join("gone.txt"), b"only here, edited", old + 86_400)?;
        }
        let t = start(plan);
        ensure!(matches!(b.wait(&t).await, Status::Failed(_)), "nobody was told that the files had changed: {:?}", t.status());
        for (name, there_now, here_now) in [("both.txt", &b"theirs, edited"[..], &b"mine, edited"[..]), ("gone.txt", b"only there, edited", b"only here, edited")] {
            let now = if up { b.read(&join_path(there, name), tmp).await? } else { std::fs::read(here.join(name))? };
            ensure!(now == if up { there_now } else { here_now }, "{name} WAS REPLACED ALTHOUGH IT HAD CHANGED: {:?}", String::from_utf8_lossy(&now));
        }
    }
    println!("sync: leaves alone what changed after comparing ok");
    Ok(())
}

async fn watch_test(b: &Bench<'_>, there: &str, here: &Path) -> Result<()> {
    b.remote.mkdir(there).await?;
    let start = 1_700_000_000;
    write(&here.join("first.txt"), b"first", start)?;
    let roots = || Roots { local: here.to_path_buf(), remote: there.to_string() };
    let (plan, scan) = sync::plan(b.remote.clone(), roots(), Direction::Upload, true, Filter::default(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0))).await?;
    let (stop, status) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(String::new())));
    let setup = sync::WatchSetup { roots: roots(), filter: Filter::default(), delete: true, scan, first: plan.items };
    // What the window does with each batch of changes.
    let batches = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let submit = {
        let (batches, remote, here, there) = (batches.clone(), b.remote.clone(), here.to_path_buf(), there.to_string());
        let rt = tokio::runtime::Handle::current();
        let queue = Mutex::new(Queue::new(2));
        move |items: Vec<sync::Item>| {
            batches.lock().unwrap().push(describe(&items));
            let (tx, rx) = tokio::sync::oneshot::channel();
            let tx = Mutex::new(Some(tx));
            let job = Job::Sync(Arc::new(SyncJob { local: here.clone(), remote: there.clone(), items, remote_dirs: HashSet::new(), watch: Some(1), trash: None }));
            let req = Request {
                remote: remote.clone(),
                job,
                overwrite: OverwriteMode::Overwrite,
                answers: Default::default(),
                keep_dates: true,
                temp: true,
                retries: 1,
                done: Default::default(),
                partials: HashSet::new(),
                start_over: false,
                base: None,
                on_done: None,
                notify: Arc::new(move |t: &Transfer, _| {
                    if let Some(tx) = tx.lock().unwrap().take() {
                        let _ = tx.send(sync::Outcome { done: t.done_items(), stopped: false });
                    }
                }),
            };
            queue.lock().unwrap().push(&rt, req);
            rx
        }
    };
    let ask: Arc<Mutex<sync::Ask>> = Default::default();
    let task = tokio::spawn(sync::watch(setup, stop.clone(), status.clone(), ask.clone(), submit));
    let look = || async { b.remote.list(there).await.map(|l| l.into_iter().map(|e| (e.name, e.size.unwrap_or(0))).collect::<HashSet<_>>()) };
    let expect = |what: &'static str, want: Vec<(&'static str, u64)>| {
        let status = status.clone();
        let batches = batches.clone();
        async move {
            let want: HashSet<(String, u64)> = want.into_iter().map(|(n, s)| (n.to_string(), s)).collect();
            let t0 = Instant::now();
            loop {
                // (A server on Windows can refuse this while something in there is being deleted.)
                let got = match look().await {
                    Err(e) if t0.elapsed() > Duration::from_secs(25) => return Err(e),
                    got => got.unwrap_or_default(),
                };
                if got == want && *status.lock().unwrap() == "Up to date" {
                    return Ok(());
                }
                if t0.elapsed() > Duration::from_secs(25) {
                    bail!("keep up to date, {what}: server has {got:?}, status “{}”, batches {:?}", status.lock().unwrap(), batches.lock().unwrap());
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
    };
    expect("first upload", vec![("first.txt", 5)]).await?;
    std::fs::write(here.join("second.txt"), b"second!")?;
    std::fs::create_dir_all(here.join("sub"))?;
    std::fs::write(here.join("sub/third.txt"), b"3")?;
    expect("new files", vec![("first.txt", 5), ("second.txt", 7), ("sub", 0)]).await?;
    std::fs::write(here.join("first.txt"), b"first, edited")?;
    expect("edited file", vec![("first.txt", 13), ("second.txt", 7), ("sub", 0)]).await?;
    std::fs::rename(here.join("second.txt"), here.join("renamed.txt"))?;
    expect("renamed file", vec![("first.txt", 13), ("renamed.txt", 7), ("sub", 0)]).await?;
    std::fs::remove_file(here.join("renamed.txt"))?;
    expect("deleted file", vec![("first.txt", 13), ("sub", 0)]).await?;
    ensure!(b.remote.list(&join_path(there, "sub")).await?.iter().any(|e| e.name == "third.txt"), "file in a new subfolder missing");
    // The whole folder disappears, like an unmounted disk: the server's files must survive.
    let away: PathBuf = here.with_extension("away");
    std::fs::rename(here, &away)?;
    std::fs::create_dir_all(here)?;
    tokio::time::sleep(Duration::from_secs(7)).await;
    let got = look().await?;
    ensure!(got.contains(&("first.txt".to_string(), 13)), "AN EMPTY FOLDER MADE IT DELETE THE SERVER'S FILES: {got:?}");
    ensure!(ask.lock().unwrap().vanished == Some(2), "no question about files that disappeared: {:?}", ask.lock().unwrap());
    // Everything is back: nothing to ask anymore.
    for f in std::fs::read_dir(&away)? {
        let f = f?;
        std::fs::rename(f.path(), here.join(f.file_name()))?;
    }
    tokio::time::sleep(Duration::from_secs(7)).await;
    ensure!(ask.lock().unwrap().vanished.is_none(), "still asking about files that are back");
    expect("files that came back", vec![("first.txt", 13), ("sub", 0)]).await?;
    // The folder is another one now than at the start, and changes in it are still noticed.
    std::fs::write(here.join("later.txt"), b"later")?;
    expect("new file after that", vec![("first.txt", 13), ("later.txt", 5), ("sub", 0)]).await?;
    std::fs::remove_file(here.join("later.txt"))?;
    expect("and deleted", vec![("first.txt", 13), ("sub", 0)]).await?;
    // They were really deleted, and the user says so.
    std::fs::remove_file(here.join("first.txt"))?;
    std::fs::remove_dir_all(here.join("sub"))?;
    let t0 = Instant::now();
    while ask.lock().unwrap().vanished.is_none() {
        ensure!(t0.elapsed() < Duration::from_secs(15), "no question about deleted files");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    ask.lock().unwrap().answer = Some(true);
    expect("files deleted after asking", vec![]).await?;
    let n = batches.lock().unwrap().len();
    ensure!(n <= 11, "{n} uploads for 8 changes: {:?}", batches.lock().unwrap());
    stop.store(true, Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(10), task).await.context("the watcher doesn't stop")??;
    println!("keep the server up to date ok ({n} uploads)");
    Ok(())
}
