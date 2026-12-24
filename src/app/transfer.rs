//! Starting transfers and other work on the server.

use super::*;

impl CyberTuxApp {
    /// Where downloads go: the folder shown in the local pane, else the download folder.
    pub(super) fn download_dir(&self) -> PathBuf {
        if self.two_sides() { self.local.dir.clone() } else { self.settings.download_dir.clone() }
    }

    /// Do something on a server, then refresh the list and select what's new.
    pub(super) fn run_op<F>(&mut self, remote: SharedRemote, select: Vec<String>, f: F)
    where
        F: FnOnce(SharedRemote) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<String>> + Send>> + Send + 'static,
    {
        let send = self.send();
        self.busy_ops += 1;
        let was = self.session.as_ref().map(|s| s.selected.clone()).unwrap_or_default();
        let told = self.undo_next.take();
        self.rt.spawn(async move {
            let result = async { f(remote.fresh(true).await?).await }.await.map_err(Into::into);
            send(Event::OpDone { remote, result, select, was, told });
        });
    }

    pub(super) fn queue_job(&mut self, remote: SharedRemote, job: Job, on_done: Option<Box<dyn FnOnce() + Send>>) {
        let req = self.request(remote, job);
        self.queue.push(&self.rt, Request { on_done, ..req });
        self.transfers_open |= self.settings.open_transfers;
    }

    /// Tells the window that a transfer has finished.
    pub(super) fn notifier(&self) -> Notify {
        let send = self.send();
        Arc::new(move |t: &Transfer, _| {
            let made = match &t.job {
                Job::Copy(c) => c.places.lock().unwrap().values().cloned().collect(),
                _ => vec![],
            };
            let changed = t.job.changes_remote().then(|| t.job.remote_dir());
            send(Event::TransferDone { remote: t.remote.clone(), noun: t.job.noun(), result: t.status(), skipped: t.all_skipped(), changed, local: t.job.local_dir(), made, source: if let Job::Relay(r) = &t.job { Some(r.from.clone()) } else { None }, id: t.id });
        })
    }

    /// A transfer with the current settings.
    pub(super) fn request(&self, remote: SharedRemote, job: Job) -> Request {
        Request {
            remote,
            job,
            overwrite: self.settings.overwrite,
            answers: self.answers(1),
            keep_dates: self.settings.keep_dates,
            temp: self.settings.temp_names,
            retries: self.settings.retries,
            done: Default::default(),
            partials: Default::default(),
            start_over: false,
            base: None,
            on_done: None,
            notify: self.notifier(),
        }
    }

    pub(super) fn download(&mut self, entries: Vec<RemoteEntry>, dir: PathBuf) {
        if let Some(r) = self.session.as_ref().map(|s| s.remote.clone()) {
            self.download_from(r, entries, dir);
        }
    }

    pub(super) fn download_from(&mut self, remote: SharedRemote, entries: Vec<RemoteEntry>, dir: PathBuf) {
        // Search results can have the same name.
        let mut used = HashSet::new();
        let mut jobs = Vec::new();
        for e in entries {
            let name = local_name(&e.name);
            let again = !used.insert(crate::files::name_key(&name));
            let mut job = Job::download(&e, &dir);
            if let Job::Download { numbered, .. } = &mut job {
                *numbered = again;
            }
            jobs.push(job);
        }
        self.queue_jobs(&remote, jobs);
    }

    pub(super) fn upload(&mut self, files: Vec<PathBuf>, remote_dir: String) {
        if let Some(r) = self.session.as_ref().map(|s| s.remote.clone()) {
            self.upload_to(r, files, remote_dir);
        }
    }

    pub(super) fn upload_to(&mut self, remote: SharedRemote, files: Vec<PathBuf>, remote_dir: String) {
        if let (Remote::Cloud(c), "/") = (&*remote, remote_dir.as_str()) {
            let what = c.bucket_word();
            self.error = Some((format!("Open a {what} first: files can't be uploaded to the top level. Double-click a {what}, or drop onto one."), false));
            return;
        }
        let mut used = HashSet::new();
        let mut jobs = Vec::new();
        for f in files {
            let again = !used.insert(f.file_name().map(|n| n.to_os_string()));
            let mut job = Job::upload(&f, &remote_dir);
            if let Job::Upload { numbered, .. } = &mut job {
                *numbered = again;
            }
            jobs.push(job);
        }
        self.queue_jobs(&remote, jobs);
    }

    pub(super) fn pick_files(&self, folder: bool, remote_dir: String) {
        let send = self.send();
        let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
        std::thread::spawn(move || {
            let d = rfd::FileDialog::new().set_title(if folder { "Upload Folder" } else { "Upload" });
            let picked = if folder { d.pick_folders() } else { d.pick_files() };
            if let Some(p) = picked {
                send(Event::PickedUpload(remote, p, remote_dir));
            }
        });
    }

    /// Something on a server has finished: tell how it went, and show what's there now.
    pub(super) fn op_ended(&mut self, remote: &SharedRemote, result: Result<String, Problem>) {
        match result {
            Ok(msg) if msg.is_empty() => {}
            Ok(msg) => self.say(msg),
            Err(e) => {
                self.status = "Not everything worked".into();
                self.tell(e);
            }
        }
        if self.session.as_ref().is_some_and(|s| Arc::ptr_eq(&s.remote, remote)) {
            self.refresh();
        } else {
            self.hang_up(remote);
        }
    }

    pub(super) fn do_delete(&mut self, a: About<Vec<RemoteEntry>>) {
        let About { remote, what: v } = a;
        let n = v.len();
        self.status = format!("Deleting {n} item(s)…");
        self.run_op(remote, vec![], move |r| {
            Box::pin(async move { future::delete_all(&r, &v).await })
        });
    }
}
