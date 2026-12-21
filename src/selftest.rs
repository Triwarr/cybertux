//! `cybertux --selftest <url> [password]`: exercises every file operation against a
//! live server (connect, mkdir, upload, list, download, rename, chmod, delete).

use crate::model::{join_path, parse_quick_connect};
use crate::remote::{Progress, Remote};
use anyhow::{bail, Context, Result};
use std::sync::atomic::Ordering;

pub async fn run(url: &str, secret: Option<String>, extra: &[(String, String)]) -> Result<()> {
    let mut bm = parse_quick_connect(url).context("bad url")?;
    // nochmod=1: the server can't store Unix permissions (e.g. it runs on Windows),
    // so only check that the request is accepted.
    let check_chmod = !extra.iter().any(|(k, v)| k == "nochmod" && v == "1");
    for (k, v) in extra {
        match k.as_str() {
            "auth" => bm.ssh_auth = match v.as_str() { "key" => crate::model::SshAuth::PrivateKey, "agent" => crate::model::SshAuth::Agent, _ => crate::model::SshAuth::Password },
            "key" => bm.key_path = v.clone(),
            "endpoint" => bm.host = v.clone(),
            "region" => bm.region = v.clone(),
            "user" => bm.username = v.clone(),
            "insecure" => bm.accept_invalid_certs = v == "1",
            _ => {}
        }
    }
    let trusted = None;
    let (remote, start) = match Remote::connect(&bm, secret.clone(), trusted).await {
        Err(e) => match e.downcast_ref::<crate::sftp::HostKeyIssue>() {
            Some(crate::sftp::HostKeyIssue::Unknown { key, fingerprint, .. }) => {
                println!("host key {fingerprint} unknown -> trusting for test");
                Remote::connect(&bm, secret, Some(key.clone())).await?
            }
            _ => return Err(e),
        },
        Ok(v) => v,
    };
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
