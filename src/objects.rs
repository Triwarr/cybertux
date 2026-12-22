//! Files in cloud storage (objects in a bucket), through OpenDAL.

use crate::cloud::CloudRemote;
use crate::download::Changed;
use crate::limits;
use crate::model::{file_name, join_path, norm_path, RemoteEntry};
use crate::remote::{guard, Progress, SendError, Version, STALL};
use anyhow::{anyhow, bail, Context, Result};
use futures::{StreamExt, TryStreamExt};
use opendal::{Buffer, EntryMode, ErrorKind, HttpBody, HttpTransport, HttpTransporter, Metadata, OperationContext, Operator};
use std::future::{Future, IntoFuture};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

const MB: u64 = 1024 * 1024;
/// Services copy files up to this size (5 GB) in one go.
const ONE_COPY: u64 = 5 * 1024 * MB;

/// Build the OpenDAL path for a path inside a bucket.
fn dal(path: &str, dir: bool) -> String {
    let p = norm_path(path);
    let p = p.trim_start_matches('/');
    if dir {
        if p.is_empty() { "/".into() } else { format!("{p}/") }
    } else {
        p.to_string()
    }
}

/// Whether `path` is a bucket itself (`/name`).
pub fn is_bucket(path: &str) -> bool {
    matches!(CloudRemote::split(path), Some((_, inner)) if inner == "/")
}

fn missing(e: &opendal::Error) -> bool {
    e.kind() == ErrorKind::NotFound
}

/// How to send a file of this size: the size of the parts, and how many at once. There can
/// be 10,000 parts at most.
fn parts(size: u64) -> (usize, usize) {
    let part = (size / 9_000).max(8 * MB).div_ceil(MB) * MB;
    let at_once = if limits::UPLOAD.get() > 0 { 1 } else if part > 64 * MB { 2 } else { 4 };
    (part as usize, at_once)
}

/// Ends the requests that are on their way when asked. A file that's sent in parts can't
/// simply be dropped halfway: then the parts that have arrived could no longer be removed.
struct Brake(watch::Sender<bool>);

/// Sends requests as long as the brake is off.
struct Braked {
    on: watch::Receiver<bool>,
    inner: HttpTransporter,
}

impl HttpTransport for Braked {
    async fn fetch(&self, req: http::Request<Buffer>) -> opendal::Result<http::Response<HttpBody>> {
        let mut on = self.on.clone();
        tokio::select! {
            biased;
            Ok(_) = on.wait_for(|on| *on) => Err(opendal::Error::new(ErrorKind::Unexpected, "Cancelled")),
            r = self.inner.fetch(req) => r,
        }
    }
}

impl Brake {
    fn fit(op: Operator) -> (Operator, Brake) {
        let (brake, on) = watch::channel(false);
        let transport = HttpTransporter::new(Braked { on, inner: HttpTransporter::default() });
        (op.with_context(OperationContext::new().with_http_transport(transport)), Brake(brake))
    }

    /// Like `guard`, but what was going on has really ended afterwards.
    async fn guard<T>(&self, prog: &Progress, limit: u64, f: impl Future<Output = opendal::Result<T>>) -> Result<T> {
        tokio::pin!(f);
        let mut over = false;
        let res = guard(prog, limit, async {
            let r = f.as_mut().await;
            over = true;
            r
        })
        .await;
        if !over {
            self.0.send_replace(true);
            let _ = tokio::time::timeout(Duration::from_secs(10), f).await;
            self.0.send_replace(false);
        }
        res
    }
}

impl CloudRemote {
    /// The bucket and the path inside it.
    async fn at(&self, path: &str) -> Result<(Operator, String)> {
        let (bucket, inner) = Self::split(path).ok_or_else(|| anyhow!("Open a {} first: files can't be stored at the top level", self.bucket_word()))?;
        Ok((self.op(&bucket).await?, inner))
    }

    async fn file(&self, path: &str) -> Result<(Operator, String)> {
        let (op, inner) = self.at(path).await?;
        if inner == "/" {
            bail!("Open a {} first: files can't be stored at the top level", self.bucket_word());
        }
        Ok((op, dal(&inner, false)))
    }

    pub async fn list_dir(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        if dir == "/" {
            return self.list_buckets().await;
        }
        let (op, inner) = self.at(dir).await?;
        let base = dal(&inner, true);
        let mut out = Vec::new();
        for e in op.list(&base).await? {
            let p = e.path();
            if p == base || p.is_empty() || p == "/" {
                continue;
            }
            let md = e.metadata();
            let is_dir = md.mode() == EntryMode::DIR || p.ends_with('/');
            let name = p.strip_prefix(&base).unwrap_or(e.name());
            let name = name.strip_suffix('/').unwrap_or(name).to_string();
            out.push(RemoteEntry {
                path: join_path(dir, &name),
                name,
                is_dir,
                size: if is_dir { None } else { Some(md.content_length()) },
                modified: md.last_modified().map(|t| t.into_inner().as_second()),
                permissions: None,
                is_link: false,
                prec: 1,
            });
        }
        Ok(out)
    }

    async fn head(&self, path: &str) -> Result<Option<Metadata>> {
        let (op, p) = self.file(path).await?;
        match op.stat(&p).await {
            Ok(m) => Ok(Some(m)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn stat_object(&self, path: &str) -> Result<Option<RemoteEntry>> {
        let path = norm_path(path);
        if is_bucket(&path) {
            return Ok(self.list_buckets().await?.into_iter().find(|b| b.path == path));
        }
        let entry = |is_dir, m: Option<&Metadata>| RemoteEntry {
            name: file_name(&path),
            path: path.clone(),
            is_dir,
            size: m.map(|m| m.content_length()),
            modified: m.and_then(|m| m.last_modified()).map(|t| t.into_inner().as_second()),
            permissions: None,
            is_link: false,
            prec: 1,
        };
        if let Some(m) = self.head(&path).await? {
            return Ok(Some(entry(false, Some(&m))));
        }
        Ok(if self.anything_in(&path).await? { Some(entry(true, None)) } else { None })
    }

    /// Does this "folder" exist, that is: is there anything whose name starts with it?
    async fn anything_in(&self, path: &str) -> Result<bool> {
        let (op, inner) = self.at(path).await?;
        let mut l = op.lister_with(&dal(&inner, true)).limit(1).await?;
        Ok(l.try_next().await?.is_some())
    }

    pub async fn version(&self, path: &str) -> Result<Option<Version>> {
        let m = self.head(path).await?;
        Ok(m.map(|m| Version {
            size: Some(m.content_length()),
            modified: m.last_modified().map(|t| t.into_inner().as_second()),
            prec: 1,
            tag: m.etag().unwrap_or("").to_string(),
        }))
    }

    pub async fn object_exists(&self, path: &str) -> Result<bool> {
        let (op, p) = self.file(path).await?;
        Ok(op.exists(&p).await?)
    }

    /// Create a folder. (That's an empty object whose name ends in a slash.)
    pub async fn make_dir(&self, path: &str) -> Result<()> {
        let (op, inner) = self.at(path).await?;
        Ok(op.create_dir(&dal(&inner, true)).await?)
    }

    pub async fn delete_object(&self, path: &str, is_dir: bool) -> Result<()> {
        let (op, inner) = self.at(path).await?;
        if inner == "/" {
            bail!("“{}” is a {}", file_name(path), self.bucket_word());
        }
        if is_dir {
            op.delete_with(&dal(&inner, true)).recursive(true).await?;
        } else {
            op.delete(&dal(&inner, false)).await?;
        }
        Ok(())
    }

    /// Delete the object that stands for an empty folder.
    pub async fn remove_empty_dir(&self, path: &str) -> Result<()> {
        let (op, inner) = self.at(path).await?;
        if inner == "/" {
            bail!("“{}” is a {}", file_name(path), self.bucket_word());
        }
        Ok(op.delete(&dal(&inner, true)).await?)
    }

    pub async fn signed(&self, path: &str, valid: Duration) -> Result<String> {
        let (op, p) = self.file(path).await?;
        if !op.info().capability().presign_read {
            bail!("This server or login doesn't support links like that");
        }
        Ok(op.presign_read(&p, valid).await?.uri().to_string())
    }

    /// Receive a file from `offset` on, but only this version of it.
    pub async fn fetch(&self, remote: &str, out: &mut tokio::fs::File, offset: u64, v: &Version, prog: &Progress) -> Result<()> {
        let (op, p) = self.file(remote).await?;
        let size = v.size.unwrap_or(0);
        if offset >= size {
            return Ok(());
        }
        // Fetch in small steps when the speed is limited, large parallel ones otherwise.
        let (chunk, parallel) = if limits::DOWNLOAD.get() > 0 { (MB, 1) } else { (8 * MB, 4) };
        let mut rd = op.reader_with(&p).chunk(chunk as usize).concurrent(parallel);
        if op.info().capability().read_with_if_match && !v.tag.is_empty() {
            rd = rd.if_match(&v.tag);
        }
        // A file comes in several pieces: they all have to be of the same version.
        let changed = |e: opendal::Error| if e.kind() == ErrorKind::ConditionNotMatch { Changed.into() } else { anyhow::Error::from(e) };
        let mut stream = guard(prog, STALL, async { rd.await.map_err(changed)?.into_bytes_stream(offset..size).await.map_err(changed) }).await?;
        loop {
            let next = guard(prog, 600, async { stream.next().await.transpose().map_err(|e| unwrap(e, changed)) });
            let Some(data) = next.await? else { return Ok(()) };
            let mut rest = &data[..];
            while !rest.is_empty() {
                if prog.cancelled() {
                    bail!("Cancelled");
                }
                let n = limits::DOWNLOAD.piece(rest.len()).min(rest.len());
                limits::DOWNLOAD.wait(n, prog).await;
                out.write_all(&rest[..n]).await.context("Cannot write the file")?;
                prog.add(n as u64);
                rest = &rest[n..];
            }
        }
    }

    /// Send a file. The object only comes into being when all of it has arrived, so nothing
    /// is left when this fails. With `new`, false means that the name is in use.
    pub async fn send_file(&self, file: &mut tokio::fs::File, size: u64, remote: &str, new: bool, known_new: bool, prog: &Progress) -> std::result::Result<bool, SendError> {
        let err = |err: anyhow::Error| SendError { started: false, err };
        let (op, p) = self.file(remote).await.map_err(err)?;
        let (op, brake) = Brake::fit(op);
        let old = if known_new { None } else { guard(prog, STALL, self.head(remote)).await.map_err(err)? };
        if new && old.is_some() {
            return Ok(false);
        }
        let cap = op.info().capability();
        let (part, at_once) = parts(size);
        let mut w = op.writer_with(&p).chunk(part).concurrent(at_once);
        // What browsers are told about the file stays as it was.
        let mut kind = crate::mime::of(remote).to_string();
        if let Some(o) = &old {
            if let Some(t) = o.content_type().filter(|t| !t.is_empty() && !t.ends_with("/octet-stream")) {
                kind = t.to_string();
            }
            if let (true, Some(v)) = (cap.write_with_cache_control, o.cache_control()) {
                w = w.cache_control(v);
            }
            if let (true, Some(v)) = (cap.write_with_content_disposition, o.content_disposition()) {
                w = w.content_disposition(v);
            }
            let packed = packed(file).await.map_err(err)?;
            if let (true, Some(v)) = (cap.write_with_content_encoding && packed, o.content_encoding()) {
                w = w.content_encoding(v);
            }
            if let (true, Some(m)) = (cap.write_with_user_metadata, o.user_metadata()) {
                w = w.user_metadata(m.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>());
            }
        }
        if cap.write_with_content_type {
            w = w.content_type(&kind);
        }
        let mut w = guard(prog, STALL, w.into_future()).await.map_err(err)?;
        let sent = async {
            let mut buf = vec![0u8; 256 * 1024];
            let mut left = size;
            while left > 0 {
                let piece = (limits::UPLOAD.piece(buf.len()) as u64).min(left) as usize;
                let n = file.read(&mut buf[..piece]).await.context("Cannot read the file")?;
                if n == 0 {
                    break; // got shorter; that's noticed afterwards
                }
                limits::UPLOAD.wait(n, prog).await;
                brake.guard(prog, 1800, w.write(buf[..n].to_vec())).await?;
                prog.add(n as u64);
                left -= n as u64;
            }
            if new && guard(prog, STALL, op.exists(&p)).await? {
                return Ok(false);
            }
            brake.guard(prog, 1800, w.close()).await?;
            Ok(true)
        };
        let res: Result<bool> = sent.await;
        if !matches!(res, Ok(true)) {
            // Parts that have arrived cost money until they're removed.
            let _ = tokio::time::timeout(Duration::from_secs(10), w.abort()).await;
        }
        res.map_err(|err| SendError { started: true, err })
    }

    /// Copy a file in the same bucket, on the server itself. Returns false if it can't do
    /// that. The copy only comes into being when it's complete.
    pub async fn copy_object(&self, from: &str, to: &str, prog: &Progress) -> Result<bool> {
        let (Some((a, _)), Some((b, _))) = (Self::split(from), Self::split(to)) else { return Ok(false) };
        if a != b {
            return Ok(false);
        }
        let op = self.patient_op(&a).await?;
        if !op.info().capability().copy {
            return Ok(false);
        }
        let ((_, src), (_, dst)) = (self.file(from).await?, self.file(to).await?);
        let size = guard(prog, STALL, op.stat(&src)).await?.content_length();
        copy(&op, &src, &dst, size, prog).await?;
        Ok(true)
    }

    /// Rename a file or folder, to a name that isn't in use.
    pub async fn move_object(&self, from: &str, to: &str, is_dir: bool) -> Result<bool> {
        if is_bucket(from) {
            bail!("{}s can't be renamed", self.bucket_word());
        }
        let ((op, src), (_, dst)) = (self.file(from).await?, self.file(to).await?);
        let (bucket, _) = Self::split(from).unwrap_or_default();
        if bucket != Self::split(to).unwrap_or_default().0 {
            bail!("Moving between {}s isn't supported. Copy it instead, then delete the original.", self.bucket_word());
        }
        if op.exists(&dst).await? || self.anything_in(to).await? {
            return Ok(false);
        }
        let op = self.patient_op(&bucket).await?;
        let cap = op.info().capability();
        let prog = Progress::default();
        if cap.rename {
            let slash = if is_dir { "/" } else { "" };
            op.rename(&format!("{src}{slash}"), &format!("{dst}{slash}")).await?;
            return Ok(true);
        }
        if !cap.copy {
            bail!("This server does not support renaming or moving");
        }
        if !is_dir {
            let size = op.stat(&src).await?.content_length();
            copy(&op, &src, &dst, size, &prog).await?;
            op.delete(&src).await.context("The copy is complete, but the original couldn't be deleted")?;
            return Ok(true);
        }
        // There are no real folders: copy everything in it, then delete exactly what was
        // copied. Anything added to the folder meanwhile is left alone, and if a copy fails
        // the others are removed again, so nothing is lost.
        let (src, dst) = (format!("{src}/"), format!("{dst}/"));
        let all: Vec<(String, u64)> = op.lister_with(&src).recursive(true).await?.map_ok(|e| (e.path().to_string(), e.metadata().content_length())).try_collect().await?;
        if let Some((p, _)) = all.iter().find(|(p, _)| p.trim_end_matches('/').split('/').any(|s| matches!(s, "" | "." | ".."))) {
            bail!("“{p}” has a name that can't be used here, so the folder can't be moved");
        }
        let mut copied: Vec<(String, String)> = Vec::new();
        for (p, size) in &all {
            let to = format!("{dst}{}", &p[src.len().min(p.len())..]);
            let done = if p.ends_with('/') { op.create_dir(&to).await.map_err(Into::into) } else { copy(&op, p, &to, *size, &prog).await };
            if let Err(e) = done {
                for (_, c) in &copied {
                    let _ = op.delete(c).await;
                }
                return Err(e.context(format!("Copying {p} failed (the move was undone, and nothing was deleted)")));
            }
            copied.push((p.clone(), to));
        }
        op.create_dir(&dst).await?;
        for (p, _) in copied.iter().filter(|(p, _)| !p.ends_with('/')).chain(copied.iter().filter(|(p, _)| p.ends_with('/'))) {
            op.delete(p).await.context("Everything was copied, but not all originals could be deleted")?;
        }
        let _ = op.delete(&src).await;
        Ok(true)
    }
}

/// The error inside an `io::Error`, if it's one of OpenDAL.
fn unwrap(e: std::io::Error, f: impl Fn(opendal::Error) -> anyhow::Error) -> anyhow::Error {
    if e.get_ref().is_some_and(|i| i.is::<opendal::Error>()) {
        if let Some(o) = e.into_inner().and_then(|i| i.downcast::<opendal::Error>().ok()) {
            return f(*o);
        }
        return anyhow!("Unknown error");
    }
    e.into()
}

/// Does it start like a gzip, zstd or brotli… file? Only then "Content-Encoding" still fits.
async fn packed(file: &mut tokio::fs::File) -> Result<bool> {
    use tokio::io::AsyncSeekExt;
    let mut head = [0u8; 4];
    let n = file.read(&mut head).await?;
    file.rewind().await?;
    Ok(n >= 2 && (head[..2] == [0x1f, 0x8b] || head == [0x28, 0xb5, 0x2f, 0xfd]))
}

/// Copy an object and make sure that it's complete.
async fn copy(op: &Operator, src: &str, dst: &str, size: u64, prog: &Progress) -> Result<()> {
    let (braked, brake) = Brake::fit(op.clone());
    let mut copier = braked.copier_with(src, dst);
    // In one go it keeps everything that belongs to the file. Only very large ones have to
    // be copied in parts.
    if size > ONE_COPY {
        copier = copier.chunk((256 * MB) as usize).concurrent(4);
    }
    let mut copier = guard(prog, STALL, copier.into_future()).await?;
    loop {
        match brake.guard(prog, 1800, copier.next()).await {
            Ok(Some(n)) => prog.add(n as u64),
            Ok(None) => break,
            Err(e) => {
                let _ = tokio::time::timeout(Duration::from_secs(10), copier.abort()).await;
                return Err(e);
            }
        }
    }
    // Some services (Azure) may finish copies in the background.
    for _ in 0..60 {
        if guard(prog, STALL, op.stat(dst)).await.is_ok_and(|m| m.content_length() == size) {
            // Not every service tells how far it is.
            prog.add(size.saturating_sub(prog.done.load(std::sync::atomic::Ordering::Relaxed)));
            return Ok(());
        }
        if prog.cancelled() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let _ = op.delete(dst).await;
    bail!("the copy of {src} didn't complete; the original was kept")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_sizes() {
        assert_eq!(parts(1).0 as u64, 8 * MB);
        assert_eq!(parts(70 * 1024 * MB).0 as u64, 8 * MB);
        for tb in [1u64, 3, 5] {
            let size = tb << 40;
            assert!(size.div_ceil(parts(size).0 as u64) <= 10_000);
        }
    }
}
