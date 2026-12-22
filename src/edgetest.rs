//! `cybertux --edgetest <url> <password> <fixture-dir>`: regression tests for the
//! dangerous edge cases found in review, run against a live SFTP or FTP server.
//!
//! The fixture folder must be prepared on the server (see tests/edge_fixture.sh):
//!   real/keep.txt            ("KEEP", mode 600)
//!   link -> real             (symlinked folder)
//!   tree/sub/f.txt
//!   tree/up -> ..            (cycle)
//!   tree/outside -> ../real  (link leaving the tree)

use crate::model::{join_path, parse_quick_connect};
use crate::remote::{Progress, Remote};
use anyhow::{bail, Context, Result};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

pub async fn run(url: &str, secret: Option<String>, dir: &str) -> Result<()> {
    let bm = parse_quick_connect(url).context("bad url")?;
    let (remote, _) = match Remote::connect(&bm, secret.clone(), None).await {
        Err(e) => match e.downcast_ref::<crate::sftp::HostKeyIssue>() {
            Some(crate::sftp::HostKeyIssue::Unknown { key, .. }) => Remote::connect(&bm, secret, Some(key.clone())).await?,
            _ => return Err(e),
        },
        Ok(v) => v,
    };
    let remote = Arc::new(remote);
    let keep = join_path(dir, "real/keep.txt");
    let _ = &bm;
    let names = |l: Vec<crate::model::RemoteEntry>| l.into_iter().map(|e| e.name).collect::<Vec<_>>();
    let mut failures = Vec::new();

    // 1. Deleting a symlinked folder removes the link, not the files it points to.
    let listing = remote.list(dir).await?;
    let link = listing.iter().find(|e| e.name == "link").context("fixture: link missing")?;
    println!("listing marks link as link: {}", link.is_link);
    remote.delete(&link.path, link.is_dir, link.is_link).await.context("delete link")?;
    let after = names(remote.list(dir).await?);
    let real = names(remote.list(&join_path(dir, "real")).await?);
    if after.contains(&"link".to_string()) {
        failures.push("symlink was not removed".to_string());
    }
    if !real.contains(&"keep.txt".to_string()) {
        failures.push("DELETING THE SYMLINK DELETED THE REAL FILES".to_string());
    } else {
        println!("ok  delete symlinked folder keeps target files");
    }

    // 2. Folder walk doesn't loop on `up -> ..` or leave the tree via `outside -> ../real`.
    match tokio::time::timeout(Duration::from_secs(20), remote.walk(&join_path(dir, "tree"))).await {
        Err(_) => failures.push("walk of tree with a symlink cycle never finished".into()),
        Ok(Err(e)) => failures.push(format!("walk failed: {e:#}")),
        Ok(Ok(w)) => {
            let rels: Vec<_> = w.iter().filter(|x| x.2.is_some()).map(|x| x.1.clone()).collect();
            if rels.iter().any(|r| r.starts_with("up/") || r.starts_with("outside/")) || rels.len() > 10 {
                failures.push(format!("walk followed symlinks: {rels:?}"));
            } else {
                println!("ok  walk skips linked folders: {rels:?}");
            }
        }
    }

    // 3. Recursive delete of a folder containing links doesn't follow them.
    remote.delete(&join_path(dir, "tree"), true, false).await.context("delete tree")?;
    let real = names(remote.list(&join_path(dir, "real")).await?);
    if !real.contains(&"keep.txt".to_string()) {
        failures.push("DELETING A FOLDER FOLLOWED A NESTED SYMLINK AND DELETED REAL FILES".into());
    } else {
        println!("ok  recursive delete doesn't follow nested links");
    }

    // 4. A stopped overwrite-upload leaves the original file intact and no temp file behind.
    let tmp = std::env::temp_dir().join(format!("cybertux-edge-{}", std::process::id()));
    std::fs::write(&tmp, vec![b'N'; 3_000_000])?;
    let prog = Arc::new(Progress::default());
    prog.cancel.store(true, Ordering::Relaxed);
    let _ = remote.upload(&tmp, &keep, &prog).await;
    let real = remote.list(&join_path(dir, "real")).await?;
    let k = real.iter().find(|e| e.name == "keep.txt");
    if k.and_then(|e| e.size) != Some(4) {
        failures.push(format!("STOPPED UPLOAD DAMAGED THE ORIGINAL FILE (size now {:?})", k.and_then(|e| e.size)));
    } else {
        println!("ok  stopped upload keeps the original file");
    }
    if real.iter().any(|e| e.name.ends_with(".cybertux-part")) {
        failures.push("stopped upload left a .cybertux-part file".into());
    }

    // 5. A completed overwrite keeps the file's permissions (where the protocol reports them).
    let before = k.and_then(|e| e.permissions);
    if let Err(e) = remote.upload(&tmp, &keep, &Arc::new(Progress::default())).await {
        // A server that refuses renames: the overwrite may fail, but must never lose data.
        let real = remote.list(&join_path(dir, "real")).await?;
        let k = real.iter().find(|e| e.name == "keep.txt");
        if k.and_then(|e| e.size) == Some(4) {
            println!("ok  server refused the overwrite and the original is intact ({})", format!("{e:#}").lines().next().unwrap_or(""));
        } else {
            failures.push(format!("FAILED OVERWRITE LOST THE ORIGINAL (keep.txt now {:?}): {e:#}", k.and_then(|e| e.size)));
        }
        let _ = std::fs::remove_file(&tmp);
        return finish(failures);
    }
    let real = remote.list(&join_path(dir, "real")).await?;
    let k = real.iter().find(|e| e.name == "keep.txt").context("keep.txt missing after overwrite")?;
    if k.size != Some(3_000_000) {
        failures.push(format!("overwrite upload has wrong size {:?}", k.size));
    } else if bm.protocol == crate::model::Protocol::Sftp && k.permissions != before {
        failures.push(format!("overwrite changed permissions {before:?} -> {:?}", k.permissions));
    } else {
        println!("ok  overwrite upload replaced the file (permissions {:?})", k.permissions.map(|p| format!("{p:o}")));
    }
    if real.iter().any(|e| e.name.ends_with(".cybertux-part")) {
        failures.push("overwrite upload left a .cybertux-part file".into());
    }

    // 6. Uploading onto a symlinked file updates the real file and keeps the link (SFTP).
    if bm.protocol == crate::model::Protocol::Sftp {
        std::fs::write(&tmp, b"VIA-LINK")?;
        remote.upload(&tmp, &join_path(dir, "keeplink"), &Arc::new(Progress::default())).await.context("upload via link")?;
        let top = remote.list(dir).await?;
        let link_ok = top.iter().any(|e| e.name == "keeplink" && e.is_link);
        let real = remote.list(&join_path(dir, "real")).await?;
        let size = real.iter().find(|e| e.name == "keep.txt").and_then(|e| e.size);
        if link_ok && size == Some(8) {
            println!("ok  upload onto a symlinked file keeps the link and updates the real file");
        } else {
            failures.push(format!("upload via symlink: link kept={link_ok}, real size={size:?}"));
        }
    }
    let _ = std::fs::remove_file(&tmp);
    finish(failures)
}

fn finish(failures: Vec<String>) -> Result<()> {
    if failures.is_empty() {
        println!("EDGE OK");
        Ok(())
    } else {
        for f in &failures {
            println!("FAIL {f}");
        }
        bail!("{} edge case(s) failed", failures.len())
    }
}
